//! 가리기(계획 84 §5.4): 대화마다 가명 표([`Pseudonyms`])를 두고, 공급자에게 가는 글(질문·도구 결과)의 IP·MAC·사용자 이름
//! (켰으면 객체 이름)을 일관된 가명(`ip-1`·`mac-1`·`user-1`·`vm-a1`)으로 바꾼다. 모델이 도구 입력에 가명을 쓰면 실행 전에
//! 진짜 값으로 풀고([`Pseudonyms::restore_value`]), 모델의 답은 사용자에게 보낼 때 다시 진짜 이름으로 바꾼다
//! ([`Pseudonyms::restore_text`]·[`StreamRestorer`]). 표는 데몬에만 있다.
//!
//! 이름·사용자는 **낱말 경계**에서만 바꾼다(긴 것부터). 낱말 글자는 글자·숫자·`_`·`-`라서 `web`은 `webserver`·`web-01`
//! 안에서는 바뀌지 않는다. 흔한 낱말인 이름은 다른 글 속 같은 낱말도 바뀐다(덜 보내는 쪽으로 틀린다).

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use orbivisor_types::ai::{AiFreeText, AiRedaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 남이 쓴 자유 글이 드는 칸(도구 결과의 투영이 쓰는 이름): VM 설명·감사 `detail`·Task 오류·경보 글·게스트 문자열.
/// 이 칸의 글은 `free_text` 규칙(줄이기·빼기)을 먼저 받고 `untrusted_text`로 옮겨진다(§5.6).
pub const FREE_TEXT_FIELDS: &[&str] = &[
    "description",
    "detail",
    "error",
    "guest_os",
    "hostname",
    "last_error",
    "message",
    "notes",
    "reason",
    "text",
    "warnings",
];

/// `free_text: truncate`가 남기는 글자 수
pub const FREE_TEXT_MAX: usize = 256;

/// 값이 사용자 이름인 칸
const USER_FIELDS: &[&str] = &["user", "username", "requested_by", "owner"];

/// 값이 객체 이름인 칸(값이 UUID면 배우지 않는다)
const NAME_FIELDS: &[(&str, NameKind)] = &[
    ("node", NameKind::Node),
    ("node_name", NameKind::Node),
    ("from_name", NameKind::Node),
    ("to_name", NameKind::Node),
    ("leader", NameKind::Node),
    ("vm", NameKind::Vm),
    ("vm_name", NameKind::Vm),
    ("pool", NameKind::Pool),
    ("network", NameKind::Network),
];

/// 가명의 종류 접두어를 정하는 객체 종류(접두어를 남겨 모델이 "같은 노드의 두 VM"을 추론한다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKind {
    Vm,
    Node,
    Pool,
    Network,
    Folder,
    Group,
    Other,
}

impl NameKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Vm => "vm-a",
            Self::Node => "node-b",
            Self::Pool => "pool-c",
            Self::Network => "net-d",
            Self::Folder => "folder-e",
            Self::Group => "group-f",
            Self::Other => "obj-g",
        }
    }

    /// API의 종류 이름(`vm`·`storage-pool`·…)에서
    pub fn of(kind: &str) -> Self {
        match kind {
            "vm" | "template" => Self::Vm,
            "node" => Self::Node,
            "storage-pool" | "storage_pool" | "pool" => Self::Pool,
            "network" => Self::Network,
            "folder" => Self::Folder,
            "ha-group" | "ha_group" => Self::Group,
            _ => Self::Other,
        }
    }
}

const NAME_PREFIXES: [&str; 7] = [
    "vm-a", "node-b", "pool-c", "net-d", "folder-e", "group-f", "obj-g",
];

/// 대화 하나의 가명 표. 같은 값은 대화 내내 같은 가명이다. 집 노드의 대화 파일에만 적는다(바깥으로 나가지 않는다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pseudonyms {
    /// 낱말 경계로 찾는 값(사용자·객체 이름) → 가명
    words: BTreeMap<String, String>,
    /// 주소(정규화한 IP·소문자 MAC) → 가명
    addrs: BTreeMap<String, String>,
    /// 가명 → 진짜 값
    back: BTreeMap<String, String>,
    /// 접두어마다 마지막 번호
    counters: BTreeMap<String, u32>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn is_uuid(s: &str) -> bool {
    uuid::Uuid::try_parse(s).is_ok()
}

/// `text[at..]` 앞이 낱말 경계인가(앞 글자가 낱말 글자가 아니다)
fn starts_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(|c| !is_word(c))
}

/// `rest`의 앞 `len` 바이트 뒤가 낱말 경계인가
fn ends_word(rest: &str, len: usize) -> bool {
    rest[len..].chars().next().is_none_or(|c| !is_word(c))
}

/// 앞에서부터 이어지는 낱말 글자들
fn leading_word(rest: &str) -> &str {
    let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    &rest[..end]
}

/// 주소 후보를 이루는 글자(16진수·`:`·`.`)
fn is_addr_char(c: char) -> bool {
    c.is_ascii_hexdigit() || c == ':' || c == '.'
}

enum Addr {
    Ip(String),
    Mac(String),
}

/// `run`(주소 글자만)의 앞부분이 주소면 (바이트 길이, 주소). 끝의 `.`·`:`(문장 부호)과 IPv4 뒤 `:포트`는 뺀다.
fn leading_addr(run: &str) -> Option<(usize, Addr)> {
    let trimmed = run.trim_end_matches(['.', ':']);
    let bytes = trimmed.as_bytes();
    if bytes.len() == 17
        && bytes.iter().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                *b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Some((17, Addr::Mac(trimmed.to_ascii_lowercase())));
    }
    if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
        return Some((trimmed.len(), Addr::Ip(ip.to_string())));
    }
    if let Some((host, _port)) = trimmed.split_once(':')
        && let Ok(ip) = host.parse::<Ipv4Addr>()
    {
        return Some((host.len(), Addr::Ip(ip.to_string())));
    }
    if trimmed.matches(':').count() >= 2
        && let Ok(ip) = trimmed.parse::<Ipv6Addr>()
        && !ip.is_unspecified()
    {
        return Some((trimmed.len(), Addr::Ip(ip.to_string())));
    }
    None
}

/// `rest`가 하이픈 꼴 MAC(`52-54-00-ab-cd-01`)으로 시작하면 콜론 꼴 소문자로(같은 MAC은 꼴이 달라도 같은 가명). 뒤에
/// 글자·숫자·`_`·`-`가 이어지면(더 긴 하이픈 묶음) MAC이 아니다.
fn hyphen_mac(rest: &str) -> Option<String> {
    let bytes = rest.as_bytes();
    let head = bytes.get(..17)?;
    let shaped = head.iter().enumerate().all(|(i, b)| {
        if i % 3 == 2 {
            *b == b'-'
        } else {
            b.is_ascii_hexdigit()
        }
    });
    let ends = rest[17..]
        .chars()
        .next()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-'));
    (shaped && ends).then(|| rest[..17].replace('-', ":").to_ascii_lowercase())
}

/// `word@host.tld` 꼴인가
fn is_email(token: &str) -> bool {
    let Some((local, host)) = token.split_once('@') else {
        return false;
    };
    let ok =
        |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "._+-".contains(c));
    ok(local) && ok(host) && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
}

/// 가명 꼴이면 그 종류가 켜져 있는지(모르는 가명을 가려내려고). 가명 꼴이 아니면 None.
fn alias_enabled(rules: &AiRedaction, s: &str) -> Option<bool> {
    let numbered = |prefix: &str| {
        s.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if numbered("ip-") {
        Some(rules.ip)
    } else if numbered("mac-") {
        Some(rules.mac)
    } else if numbered("user-") {
        Some(rules.users)
    } else if NAME_PREFIXES.iter().any(|p| numbered(p)) {
        Some(rules.names)
    } else {
        None
    }
}

impl Pseudonyms {
    /// 가명 수(대화 파일에 더해진 것만 적을 때 견준다)
    pub fn len(&self) -> usize {
        self.back.len()
    }

    pub fn is_empty(&self) -> bool {
        self.back.is_empty()
    }

    /// (가명, 진짜 값) 모두
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.back.iter().map(|(a, r)| (a.as_str(), r.as_str()))
    }

    fn next_alias(&mut self, prefix: &str) -> String {
        let n = self.counters.entry(prefix.to_string()).or_insert(0);
        *n += 1;
        format!("{prefix}{n}")
    }

    fn word_alias(&mut self, prefix: &str, real: &str) -> String {
        if let Some(alias) = self.words.get(real) {
            return alias.clone();
        }
        let alias = self.next_alias(prefix);
        self.words.insert(real.to_string(), alias.clone());
        self.back.insert(alias.clone(), real.to_string());
        alias
    }

    fn addr_alias(&mut self, prefix: &str, real: String) -> String {
        if let Some(alias) = self.addrs.get(&real) {
            return alias.clone();
        }
        let alias = self.next_alias(prefix);
        self.back.insert(alias.clone(), real.clone());
        self.addrs.insert(real, alias.clone());
        alias
    }

    /// 사용자 이름을 배운다(`users`가 켜져 있을 때만). 글 속 같은 낱말이 가명으로 바뀐다.
    pub fn learn_user(&mut self, rules: &AiRedaction, name: &str) {
        if rules.users && learnable(name) {
            self.word_alias("user-", name);
        }
    }

    /// 객체 이름을 배운다(`names`가 켜져 있을 때만).
    pub fn learn_name(&mut self, rules: &AiRedaction, kind: NameKind, name: &str) {
        if rules.names && learnable(name) {
            self.word_alias(kind.prefix(), name);
        }
    }

    /// 공급자에게 보낼 글 하나를 가린다: 배운 이름·사용자(낱말 경계, 긴 것부터), 그다음 IP·MAC·이메일.
    pub fn redact_text(&mut self, rules: &AiRedaction, text: &str) -> String {
        let named = self.replace_words(text);
        self.replace_addrs(rules, &named)
    }

    fn replace_words(&self, text: &str) -> String {
        if self.words.is_empty() {
            return text.to_string();
        }
        // 낱말 글자만이 아닌 이름(`a.b`·이메일·빈칸)은 앞머리 견주기로 찾는다(긴 것부터).
        let mut complex: Vec<(&str, &str)> = self
            .words
            .iter()
            .filter(|(real, _)| !real.chars().all(is_word))
            .map(|(r, a)| (r.as_str(), a.as_str()))
            .collect();
        complex.sort_by_key(|(real, _)| std::cmp::Reverse(real.len()));
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            if starts_word(text, at) {
                let found = complex
                    .iter()
                    .find(|(real, _)| rest.starts_with(real) && ends_word(rest, real.len()))
                    .map(|(real, alias)| (real.len(), *alias))
                    .or_else(|| {
                        let word = leading_word(rest);
                        self.words.get(word).map(|a| (word.len(), a.as_str()))
                    });
                if let Some((len, alias)) = found {
                    out.push_str(alias);
                    at += len;
                    continue;
                }
            }
            let c = rest.chars().next().unwrap();
            out.push(c);
            at += c.len_utf8();
        }
        out
    }

    fn replace_addrs(&mut self, rules: &AiRedaction, text: &str) -> String {
        if !(rules.ip || rules.mac || rules.users) {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let boundary = text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            if boundary {
                if rules.users {
                    let end = rest
                        .find(|c: char| !(c.is_alphanumeric() || "._+-@".contains(c)))
                        .unwrap_or(rest.len());
                    let token = rest[..end].trim_end_matches('.');
                    if is_email(token) {
                        out.push_str(&self.word_alias("user-", token));
                        at += token.len();
                        continue;
                    }
                }
                if rules.mac
                    && !text[..at].ends_with('-')
                    && let Some(mac) = hyphen_mac(rest)
                {
                    out.push_str(&self.addr_alias("mac-", mac));
                    at += 17;
                    continue;
                }
                let end = rest.find(|c| !is_addr_char(c)).unwrap_or(rest.len());
                if let Some((len, addr)) = leading_addr(&rest[..end])
                    && rest[len..]
                        .chars()
                        .next()
                        .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
                {
                    let alias = match addr {
                        Addr::Ip(ip) if rules.ip => Some(self.addr_alias("ip-", ip)),
                        Addr::Mac(mac) if rules.mac => Some(self.addr_alias("mac-", mac)),
                        _ => None,
                    };
                    match alias {
                        Some(alias) => out.push_str(&alias),
                        None => out.push_str(&rest[..len]),
                    }
                    at += len;
                    continue;
                }
            }
            let c = rest.chars().next().unwrap();
            out.push(c);
            at += c.len_utf8();
        }
        out
    }

    /// 도구 결과 전체를 가린다(투영 뒤, 기록에 넣기 전): 이름·사용자 칸에서 먼저 배우고, 모든 글과 객체 열쇠를 바꾼다.
    pub fn redact_value(&mut self, rules: &AiRedaction, value: &mut Value) {
        self.learn(rules, value);
        self.rewrite(rules, value);
    }

    fn learn(&mut self, rules: &AiRedaction, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|v| self.learn(rules, v)),
            Value::Object(map) => {
                if let (Some(Value::String(kind)), Some(Value::String(name))) =
                    (map.get("kind"), map.get("name"))
                {
                    self.learn_name(rules, NameKind::of(kind), name);
                }
                for (key, v) in map {
                    let strings: Vec<&str> = match v {
                        Value::String(s) => vec![s.as_str()],
                        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                        _ => Vec::new(),
                    };
                    if USER_FIELDS.contains(&key.as_str()) {
                        strings.iter().for_each(|s| self.learn_user(rules, s));
                    } else if key == "folder_path" {
                        for segment in strings.iter().flat_map(|s| s.split('/')) {
                            self.learn_name(rules, NameKind::Folder, segment);
                        }
                    } else if let Some((_, kind)) = NAME_FIELDS.iter().find(|(k, _)| k == key) {
                        strings
                            .iter()
                            .for_each(|s| self.learn_name(rules, *kind, s));
                    }
                    self.learn(rules, v);
                }
            }
            _ => {}
        }
    }

    fn rewrite(&mut self, rules: &AiRedaction, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.redact_text(rules, s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.rewrite(rules, v)),
            Value::Object(map) => {
                let old = std::mem::take(map);
                for (key, mut v) in old {
                    self.rewrite(rules, &mut v);
                    map.insert(self.redact_text(rules, &key), v);
                }
            }
            _ => {}
        }
    }

    /// 글 속 가명을 진짜 값으로(모델의 답·진행 요약을 사용자에게 보낼 때). 가명은 낱말 전체일 때만 푼다(`ip-1`은
    /// `ip-10` 안에서 풀리지 않는다).
    pub fn restore_text(&self, text: &str) -> String {
        if self.back.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let word = leading_word(rest);
            if !word.is_empty() && starts_word(text, at) {
                out.push_str(self.back.get(word).map_or(word, String::as_str));
                at += word.len();
                continue;
            }
            let c = rest.chars().next().unwrap();
            out.push(c);
            at += c.len_utf8();
        }
        out
    }

    /// 모델이 낸 도구 입력의 가명을 진짜 값으로 푼다. 값 전체가 켜진 종류의 가명 꼴인데 표에 없으면 오류다(모델이 지어낸
    /// 가명으로 엉뚱한 객체를 찾지 않게).
    pub fn restore_value(&self, rules: &AiRedaction, value: &mut Value) -> Result<(), String> {
        match value {
            Value::String(s) => {
                if alias_enabled(rules, s) == Some(true) && !self.back.contains_key(s.as_str()) {
                    return Err(format!("unknown pseudonym {s:?}"));
                }
                *s = self.restore_text(s);
                Ok(())
            }
            Value::Array(items) => items
                .iter_mut()
                .try_for_each(|v| self.restore_value(rules, v)),
            Value::Object(map) => map
                .values_mut()
                .try_for_each(|v| self.restore_value(rules, v)),
            _ => Ok(()),
        }
    }
}

/// 배울 만한 이름: 두 글자 이상이고 UUID가 아니다(한 글자 이름은 글을 온통 바꾼다).
fn learnable(name: &str) -> bool {
    name.chars().count() >= 2 && !is_uuid(name)
}

/// 자유 글 칸(`FREE_TEXT_FIELDS`)의 글에 `free_text` 규칙을 적용해 `data`에서 꺼낸다(§5.6 — 자료와 남이 쓴 글을 따로 둔다).
/// 꺼낸 자리에는 `untrusted_text[n]`을 남기고, `drop`이면 칸을 지운다. 돌려주는 것이 `untrusted_text` 목록이다.
pub fn split_free_text(rule: AiFreeText, data: &mut Value) -> Vec<String> {
    let mut texts = Vec::new();
    split(rule, data, false, &mut texts);
    texts
}

fn split(rule: AiFreeText, value: &mut Value, free: bool, texts: &mut Vec<String>) {
    match value {
        Value::String(s) if free => {
            let text = match rule {
                AiFreeText::Keep => std::mem::take(s),
                AiFreeText::Truncate | AiFreeText::Drop => truncate_chars(s, FREE_TEXT_MAX),
            };
            *s = format!("untrusted_text[{}]", texts.len());
            texts.push(text);
        }
        Value::Array(items) => items.iter_mut().for_each(|v| split(rule, v, free, texts)),
        Value::Object(map) => {
            if rule == AiFreeText::Drop {
                map.retain(|key, _| !FREE_TEXT_FIELDS.contains(&key.as_str()));
            }
            for (key, v) in map.iter_mut() {
                split(
                    rule,
                    v,
                    free || FREE_TEXT_FIELDS.contains(&key.as_str()),
                    texts,
                );
            }
        }
        _ => {}
    }
}

/// 앞 `max` 글자만(잘랐으면 `…`)
pub fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.to_string(),
    }
}

/// 흐름 조각의 가명 풀기(§8.1 `text`): 가명이 조각 경계에 걸릴 수 있으니 끝의 덜 끝난 낱말을 붙잡아 둔다.
#[derive(Debug, Default)]
pub struct StreamRestorer {
    held: String,
}

/// 이보다 긴 낱말은 가명일 수 없으니 붙잡지 않는다.
const MAX_HELD: usize = 64;

impl StreamRestorer {
    /// 조각을 받고, 지금 내보내도 되는 글(가명을 푼 것)을 돌려준다.
    pub fn push(&mut self, table: &Pseudonyms, chunk: &str) -> String {
        self.held.push_str(chunk);
        let tail = self
            .held
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_word(*c))
            .last()
            .map_or(self.held.len(), |(i, _)| i);
        if self.held.len() - tail > MAX_HELD {
            return table.restore_text(&std::mem::take(&mut self.held));
        }
        let rest = self.held.split_off(tail);
        let ready = std::mem::replace(&mut self.held, rest);
        table.restore_text(&ready)
    }

    /// 흐름이 끝났다: 붙잡아 둔 낱말을 내보낸다.
    pub fn finish(&mut self, table: &Pseudonyms) -> String {
        table.restore_text(&std::mem::take(&mut self.held))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn all() -> AiRedaction {
        AiRedaction {
            names: true,
            ..AiRedaction::default()
        }
    }

    #[test]
    fn addresses_get_stable_pseudonyms() {
        let rules = AiRedaction::default();
        let mut p = Pseudonyms::default();
        let out = p.redact_text(
            &rules,
            "nic 52:54:00:AB:cd:01 has 10.0.0.5/24 and fe80::1; peer 10.0.0.5:8080, gw 10.0.0.1.",
        );
        assert_eq!(
            out,
            "nic mac-1 has ip-1/24 and ip-2; peer ip-1:8080, gw ip-3."
        );
        // 하이픈 꼴 MAC도 가리고, 같은 MAC이면 같은 가명이다. 더 긴 하이픈 묶음(UUID 등)은 MAC이 아니다.
        assert_eq!(
            p.redact_text(
                &rules,
                "52-54-00-ab-CD-01, 52-54-00-ab-cd-02. 52-54-00-ab-cd-01-ff x52-54-00-ab-cd-01"
            ),
            "mac-1, mac-2. 52-54-00-ab-cd-01-ff x52-54-00-ab-cd-01"
        );
        // 같은 값은 대화 내내 같은 가명이고, IPv6는 정규화해 같은 주소로 본다.
        assert_eq!(
            p.redact_text(&rules, "FE80:0:0:0:0:0:0:1 x:10.0.0.1"),
            "ip-2 x:ip-3"
        );
        // 주소가 아닌 것: 시각·UUID·버전 둘째 자리까지·코드의 `::`.
        let plain = "at 10:30:00 on 2026-12-02T10:30:00Z id 0199c0de-0000-7000-8000-00000000abcd v1.2 std::fmt ::";
        assert_eq!(p.redact_text(&rules, plain), plain);
        assert_eq!(
            p.restore_text("ip-1 and mac-1, not ip-10 or xip-1"),
            "10.0.0.5 and 52:54:00:ab:cd:01, not ip-10 or xip-1"
        );
    }

    #[test]
    fn switched_off_kinds_pass_through() {
        let rules = AiRedaction {
            ip: false,
            mac: false,
            users: false,
            ..AiRedaction::default()
        };
        let mut p = Pseudonyms::default();
        p.learn_user(&rules, "alice");
        p.learn_name(&rules, NameKind::Vm, "web");
        let text = "alice@example.com on 10.0.0.5 52:54:00:ab:cd:01 web";
        assert_eq!(p.redact_text(&rules, text), text);
        assert!(p.is_empty());
    }

    #[test]
    fn names_match_on_word_boundaries_longest_first() {
        let rules = all();
        let mut p = Pseudonyms::default();
        p.learn_name(&rules, NameKind::Vm, "web");
        p.learn_name(&rules, NameKind::Vm, "web-01");
        p.learn_name(&rules, NameKind::Node, "svc01.lab");
        p.learn_user(&rules, "alice");
        let out = p.redact_text(
            &rules,
            "web, web-01 and webserver on svc01.lab (not svc01.labs); alice's vm, malice, web_1, /web/",
        );
        assert_eq!(
            out,
            "vm-a1, vm-a2 and webserver on node-b1 (not svc01.labs); user-1's vm, malice, web_1, /vm-a1/"
        );
        assert_eq!(
            p.restore_text("vm-a2 runs on node-b1; vm-a20 and vm-a1x are unknown"),
            "web-01 runs on svc01.lab; vm-a20 and vm-a1x are unknown"
        );
        // 한 글자 이름·UUID는 배우지 않는다.
        p.learn_name(&rules, NameKind::Vm, "a");
        p.learn_name(&rules, NameKind::Vm, "0199c0de-0000-7000-8000-00000000abcd");
        assert_eq!(p.len(), 4);
    }

    #[test]
    fn emails_become_users() {
        let rules = AiRedaction::default();
        let mut p = Pseudonyms::default();
        let out = p.redact_text(&rules, "mail bob.k+ops@example.co.kr. then a@b and x@y.z");
        assert_eq!(out, "mail user-1. then a@b and user-2");
        assert_eq!(p.restore_text("user-1"), "bob.k+ops@example.co.kr");
    }

    #[test]
    fn tool_results_learn_from_name_and_user_fields() {
        let rules = all();
        let mut p = Pseudonyms::default();
        let mut v = json!({
            "items": [
                { "kind": "vm", "name": "db-1", "node": "svc02", "folder_path": "/team-a/prod",
                  "id": "0199c0de-0000-7000-8000-00000000abcd" },
            ],
            "user": "carol",
            "pools": { "fast": { "ready": true } },
            "note": "db-1 moved off svc02 by carol to 192.168.0.9 in team-a; fast pool",
        });
        // 풀 이름은 다른 결과에서 배웠다.
        p.learn_name(&rules, NameKind::Pool, "fast");
        p.redact_value(&rules, &mut v);
        assert_eq!(
            v,
            json!({
                "items": [
                    { "kind": "vm", "name": "vm-a1", "node": "node-b1",
                      "folder_path": "/folder-e1/folder-e2",
                      "id": "0199c0de-0000-7000-8000-00000000abcd" },
                ],
                "user": "user-1",
                "pools": { "pool-c1": { "ready": true } },
                "note": "vm-a1 moved off node-b1 by user-1 to ip-1 in folder-e1; pool-c1 pool",
            })
        );
        let sent = v.to_string();
        for real in [
            "db-1",
            "svc02",
            "carol",
            "192.168.0.9",
            "team-a",
            "prod",
            "fast",
        ] {
            assert!(!sent.contains(real), "{real} in {sent}");
        }
    }

    #[test]
    fn tool_inputs_round_trip() {
        let rules = all();
        let mut p = Pseudonyms::default();
        p.learn_name(&rules, NameKind::Vm, "db-1");
        p.learn_user(&rules, "carol");
        let ip = p.redact_text(&rules, "172.16.0.4");
        assert_eq!(ip, "ip-1");
        let mut input = json!({ "kind": "vm", "name": "vm-a1", "user": "user-1",
            "filters": ["ip-1", "plain"], "limit": 5 });
        p.restore_value(&rules, &mut input).unwrap();
        assert_eq!(
            input,
            json!({ "kind": "vm", "name": "db-1", "user": "carol",
                "filters": ["172.16.0.4", "plain"], "limit": 5 })
        );
        // 표에 없는 가명은 오류다 — 켜진 종류만.
        for unknown in ["vm-a9", "ip-7", "user-3", "mac-1"] {
            let err = p
                .restore_value(&rules, &mut json!({ "name": unknown }))
                .unwrap_err();
            assert!(err.contains(unknown), "{err}");
        }
        // 이름 가리기가 꺼져 있으면 `vm-a9`는 진짜 이름일 수 있다. `vm-3` 같은 이름은 가명 꼴이 아니다.
        let off = AiRedaction::default();
        let mut real = json!({ "name": "vm-a9", "other": "vm-3" });
        p.restore_value(&off, &mut real).unwrap();
        assert_eq!(real, json!({ "name": "vm-a9", "other": "vm-3" }));
    }

    #[test]
    fn the_table_survives_a_round_trip_through_the_conversation_file() {
        let rules = all();
        let mut p = Pseudonyms::default();
        p.learn_name(&rules, NameKind::Vm, "db-1");
        p.redact_text(&rules, "10.1.1.1");
        let mut again: Pseudonyms =
            serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(again, p);
        assert_eq!(
            again.redact_text(&rules, "db-1 10.1.1.1 10.1.1.2"),
            "vm-a1 ip-1 ip-2"
        );
        assert_eq!(
            p.entries().collect::<Vec<_>>(),
            vec![("ip-1", "10.1.1.1"), ("vm-a1", "db-1")]
        );
    }

    #[test]
    fn free_text_is_moved_out_and_shortened() {
        let long = "x".repeat(300);
        let data = || {
            json!({
                "name": "db-1",
                "detail": long,
                "inner": [{ "error": "boom", "state": "failed", "warnings": ["w1", "w2"] }],
                "guest_os": { "pretty": "Ubuntu" },
            })
        };
        let mut v = data();
        let texts = split_free_text(AiFreeText::Truncate, &mut v);
        assert_eq!(
            v,
            json!({
                "name": "db-1",
                "detail": "untrusted_text[0]",
                "guest_os": { "pretty": "untrusted_text[1]" },
                "inner": [{ "error": "untrusted_text[2]", "state": "failed",
                    "warnings": ["untrusted_text[3]", "untrusted_text[4]"] }],
            })
        );
        assert_eq!(texts[0].chars().count(), FREE_TEXT_MAX + 1);
        assert!(texts[0].ends_with('…'));
        assert_eq!(&texts[1..], ["Ubuntu", "boom", "w1", "w2"]);

        let mut v = data();
        assert_eq!(split_free_text(AiFreeText::Keep, &mut v)[0], long);

        let mut v = data();
        assert!(split_free_text(AiFreeText::Drop, &mut v).is_empty());
        assert_eq!(
            v,
            json!({ "name": "db-1", "inner": [{ "state": "failed" }] })
        );
    }

    /// 어떻게 쪼개 보내든 한 번에 푼 것과 같다(가명이 조각 경계에 걸려도).
    #[test]
    fn stream_chunks_restore_like_the_whole_text() {
        let rules = all();
        let mut p = Pseudonyms::default();
        p.learn_name(&rules, NameKind::Vm, "db-1");
        p.learn_name(&rules, NameKind::Node, "svc02");
        p.redact_text(&rules, "10.0.0.5");
        let text = "vm-a1 is slow because node-b1 (ip-1) is busy; vm-a10 is fine. 한글 vm-a1";
        let whole = p.restore_text(text);
        assert_eq!(
            whole,
            "db-1 is slow because svc02 (10.0.0.5) is busy; vm-a10 is fine. 한글 db-1"
        );
        let chars: Vec<char> = text.chars().collect();
        for size in 1..=7 {
            let mut stream = StreamRestorer::default();
            let mut out = String::new();
            for chunk in chars.chunks(size) {
                out.push_str(&stream.push(&p, &chunk.iter().collect::<String>()));
            }
            out.push_str(&stream.finish(&p));
            assert_eq!(out, whole, "chunks of {size}");
        }
        // 가명일 수 없는 긴 낱말은 붙잡지 않는다.
        let mut stream = StreamRestorer::default();
        let long = "a".repeat(200);
        assert_eq!(stream.push(&p, &long), long);
    }
}
