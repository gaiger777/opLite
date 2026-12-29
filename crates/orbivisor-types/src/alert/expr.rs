//! 경보 조건 식 언어(계획 82 §5.3): CLI `--when`과 목록·웹 "CLI로 보기"가 같이 쓰는 짧은 문법. 파서와 출력기를 여기 한 곳에
//! 둔다. 웹의 출력기(`web/src/rules/expr.ts`)는 같은 시험 표(`crates/orbivisor-types/tests/fixtures/rule-expr.json`)로
//! 같은 글을 내는지 묶는다.
//!
//! ```text
//! expr   := or
//! or     := and ("or" and)*
//! and    := unary ("and" unary)*
//! unary  := "not" unary | "(" expr ")" [for] | leaf [for] [within]
//! leaf   := ("node" | "vm" | "host" | "pool") "." metric (">" | "<") number unit?   # node.cpu > 90, vm.mem_rss > 4GiB
//!         | ["host" "."] kind ["(" key "=" value ("," key "=" value)* ")"]       # node_offline, task_failed(ops=[vm-start])
//! value  := number | "string" | word | "[" value ("," value)* "]"
//! for    := "for" duration          # for 5m, for 90s, for 1h30m
//! within := "within" duration       # task_failed within 10m
//! ```
//!
//! 출력기의 정한 꼴: 지표·풀 잎은 점 꼴(`node.cpu > 90`, 호스트 잎은 `host.cpu > 80`, 풀은 `pool.usage > 85`), 다른 잎은
//! 조건 종류 이름과 칸(이름 순, 기본값을 뺀 JSON 칸 그대로 — `node_link_down(role=uplink)`), 안쪽 묶음은 늘 괄호,
//! 지속 시간은 나누어떨어지는 가장 큰 단위 하나(`90s`·`5m`·`2h`·`1d`), 수는 가장 짧은 표기(`90`·`95.5`).

use std::fmt;

use serde_json::{Map, Value};

use super::tree::{Term, TermOn, TermRef};
use super::{AlertCondition, AlertOp, NodeAlertMetric, VmAlertMetric};

/// 식 오류: 글자 위치(1부터)와 이유
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprError {
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ExprError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at column {}: {}", self.column, self.message)
    }
}

impl std::error::Error for ExprError {}

// ---- 출력기 ----

/// 항 하나를 식으로(맨 위)
pub fn print(t: &Term) -> String {
    print_term(t.as_ref(), false)
}

/// 규칙의 조건과 `for_secs`(맨 위 항의 지속 시간)를 식 한 줄로 — `alert rule list`의 조건 열, API `expression`
pub fn print_rule(condition: &AlertCondition, for_secs: u32) -> String {
    let mut t = TermRef::top(condition);
    t.for_secs = for_secs;
    print_term(t, false)
}

/// `nested`면 묶음을 괄호로 감싼다.
pub(super) fn print_term(t: TermRef<'_>, nested: bool) -> String {
    let c = t.condition;
    let mut s = match c {
        AlertCondition::All { of } | AlertCondition::Any { of } => {
            let sep = if matches!(c, AlertCondition::All { .. }) {
                " and "
            } else {
                " or "
            };
            let inner = of
                .iter()
                .map(|t| print_term(t.as_ref(), true))
                .collect::<Vec<_>>()
                .join(sep);
            if nested || t.for_secs > 0 {
                format!("({inner})")
            } else {
                inner
            }
        }
        AlertCondition::Not { of } => {
            let inner = of
                .iter()
                .map(|t| print_term(t.as_ref(), true))
                .collect::<Vec<_>>()
                .join(", ");
            if t.for_secs > 0 {
                format!("(not {inner})")
            } else {
                format!("not {inner}")
            }
        }
        _ => print_leaf(t),
    };
    if t.for_secs > 0 {
        s.push_str(" for ");
        s.push_str(&duration(t.for_secs));
    }
    if let Some(w) = t.within_secs {
        s.push_str(" within ");
        s.push_str(&duration(w));
    }
    s
}

/// 잎 하나(지속 시간·창 없이)
pub(super) fn print_leaf(t: TermRef<'_>) -> String {
    let host = t.on == TermOn::Host;
    let cmp = |subject: &str, metric: &str, op: AlertOp, v: f64| {
        let op = match op {
            AlertOp::Gt => ">",
            AlertOp::Lt => "<",
        };
        format!("{subject}.{metric} {op} {}", number(v))
    };
    match t.condition {
        AlertCondition::NodeMetric { metric, op, value } => cmp(
            if host { "host" } else { "node" },
            metric.as_str(),
            *op,
            *value,
        ),
        AlertCondition::VmMetric { metric, op, value } => cmp("vm", metric.as_str(), *op, *value),
        AlertCondition::PoolUsage { percent } => cmp("pool", "usage", AlertOp::Gt, *percent),
        c => {
            let mut s = String::new();
            if host {
                s.push_str("host.");
            }
            // 하드웨어 잎은 `hw.` 꼴(계획 82 §5.3 — `hw.psu_redundancy_lost`)
            match c.kind().strip_prefix("hw_") {
                Some(rest) if c.is_hw() => {
                    s.push_str("hw.");
                    s.push_str(rest);
                }
                _ => s.push_str(c.kind()),
            }
            let Ok(Value::Object(mut fields)) = serde_json::to_value(c) else {
                return s;
            };
            fields.remove("kind");
            if !fields.is_empty() {
                let args = fields
                    .iter()
                    .map(|(k, v)| format!("{k}={}", value(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                s.push('(');
                s.push_str(&args);
                s.push(')');
            }
            s
        }
    }
}

/// 가장 짧은 수 표기(`90`, `95.5`)
fn number(v: f64) -> String {
    format!("{v}")
}

fn value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(f)) => number(f),
            _ => n.to_string(),
        },
        Value::String(s) if is_word(s) => s.clone(),
        Value::String(s) => quote(s),
        Value::Array(a) => format!("[{}]", a.iter().map(value).collect::<Vec<_>>().join(", ")),
        Value::Object(_) => quote(&v.to_string()),
    }
}

const KEYWORDS: [&str; 8] = ["and", "or", "not", "for", "within", "true", "false", "null"];

/// 따옴표 없이 쓸 수 있는 낱말(`any`, `vm-start`)
pub(crate) fn is_word(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !KEYWORDS.contains(&s)
}

pub(crate) fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// 나누어떨어지는 가장 큰 단위 하나로(`90s`, `5m`, `2h`, `1d`)
fn duration(secs: u32) -> String {
    match secs {
        0 => "0s".into(),
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

// ---- 파서 ----

/// 식을 항 하나로(맨 위의 `for`는 항의 `for_secs`). 형식 검증(한도·대상 …)은 규칙의 `validate`가 한다.
pub fn parse(src: &str) -> Result<Term, ExprError> {
    let tokens = lex(src)?;
    let mut p = Parser { tokens, pos: 0 };
    let t = p.or()?;
    match p.peek() {
        Tok::Eof => Ok(t),
        _ => Err(p.error("expected and, or or the end")),
    }
}

/// 식을 규칙의 조건과 `for_secs`로(CLI `--when`). 맨 위의 `on: host`·`within`은 규칙에서 뜻이 없어 거절한다.
pub fn parse_rule(src: &str) -> Result<(AlertCondition, u32), ExprError> {
    let t = parse(src)?;
    if t.on == TermOn::Host || t.within_secs.is_some() {
        return Err(ExprError {
            column: 1,
            message: "host. and within need an and/or group around them".into(),
        });
    }
    Ok((t.condition, t.for_secs))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    Word(String),
    /// 수(원문)와 바로 붙은 단위(`5m`의 `m`, `90%`의 `%`)
    Num(String, String),
    Str(String),
    Sym(char),
    Eof,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) tok: Tok,
    pub(crate) column: usize,
}

pub(crate) fn lex(src: &str) -> Result<Vec<Token>, ExprError> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let column = i + 1;
        let err = |message: &str| ExprError {
            column,
            message: message.into(),
        };
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let tok = if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '-')
            {
                i += 1;
            }
            Tok::Word(chars[start..i].iter().collect())
        } else if c.is_ascii_digit()
            || (c == '-' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let num: String = chars[start..i].iter().collect();
            let ustart = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphabetic() || chars[i] == '%' || chars[i] == '/')
            {
                i += 1;
            }
            Tok::Num(num, chars[ustart..i].iter().collect())
        } else if c == '"' {
            let mut s = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err(err("the string is not closed")),
                    Some('"') => break,
                    Some('\\') => {
                        let Some(&e) = chars.get(i + 1) else {
                            return Err(err("the string is not closed"));
                        };
                        s.push(e);
                        i += 2;
                    }
                    Some(&ch) => {
                        s.push(ch);
                        i += 1;
                    }
                }
            }
            i += 1;
            Tok::Str(s)
        } else if "()[],.=><".contains(c) {
            i += 1;
            Tok::Sym(c)
        } else {
            return Err(err(&format!("unexpected {c:?}")));
        };
        out.push(Token { tok, column });
    }
    out.push(Token {
        tok: Tok::Eof,
        column: chars.len() + 1,
    });
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].tok
    }

    fn column(&self) -> usize {
        self.tokens[self.pos].column
    }

    fn next(&mut self) -> Tok {
        let t = self.tokens[self.pos].tok.clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn error(&self, message: &str) -> ExprError {
        let found = match self.peek() {
            Tok::Word(w) => format!("{w:?}"),
            Tok::Num(n, u) => format!("{:?}", format!("{n}{u}")),
            Tok::Str(s) => format!("\"{s}\""),
            Tok::Sym(c) => format!("{:?}", c.to_string()),
            Tok::Eof => "the end".into(),
        };
        ExprError {
            column: self.column(),
            message: format!("{message}, found {found}"),
        }
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Word(x) if x == w)
    }

    fn expect(&mut self, c: char) -> Result<(), ExprError> {
        if *self.peek() == Tok::Sym(c) {
            self.next();
            Ok(())
        } else {
            Err(self.error(&format!("expected {c:?}")))
        }
    }

    fn or(&mut self) -> Result<Term, ExprError> {
        self.group("or", Self::and, |of| AlertCondition::Any { of })
    }

    fn and(&mut self) -> Result<Term, ExprError> {
        self.group("and", Self::unary, |of| AlertCondition::All { of })
    }

    /// `a op b op c`를 묶음 하나로. 괄호로 감싼 같은 종류 묶음(지속 시간 없음)은 편다.
    fn group(
        &mut self,
        word: &str,
        item: fn(&mut Self) -> Result<Term, ExprError>,
        make: fn(Vec<Term>) -> AlertCondition,
    ) -> Result<Term, ExprError> {
        let first = item(self)?;
        if !self.is_word(word) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.is_word(word) {
            self.next();
            items.push(item(self)?);
        }
        let probe = make(Vec::new());
        let mut of = Vec::new();
        for t in items {
            let same = std::mem::discriminant(&t.condition) == std::mem::discriminant(&probe);
            if same && t.for_secs == 0 && t.on == TermOn::Subject && t.within_secs.is_none() {
                let (AlertCondition::All { of: inner } | AlertCondition::Any { of: inner }) =
                    t.condition
                else {
                    unreachable!()
                };
                of.extend(inner);
            } else {
                of.push(t);
            }
        }
        Ok(Term::new(make(of)))
    }

    fn unary(&mut self) -> Result<Term, ExprError> {
        if self.is_word("not") {
            self.next();
            let inner = self.unary()?;
            return Ok(Term::new(AlertCondition::Not { of: vec![inner] }));
        }
        if *self.peek() == Tok::Sym('(') {
            self.next();
            let mut t = self.or()?;
            self.expect(')')?;
            if self.is_word("for") {
                let column = self.column();
                self.next();
                let secs = self.duration()?;
                if t.for_secs != 0 {
                    return Err(ExprError {
                        column,
                        message: "for is given twice".into(),
                    });
                }
                t.for_secs = secs;
            }
            return Ok(t);
        }
        let mut t = self.leaf()?;
        if self.is_word("for") {
            self.next();
            t.for_secs = self.duration()?;
        }
        if self.is_word("within") {
            self.next();
            t.within_secs = Some(self.duration()?);
        }
        Ok(t)
    }

    /// 지속 시간: `5m`, `90s`, `1h30m`(이어 쓴 조각의 합)
    fn duration(&mut self) -> Result<u32, ExprError> {
        let mut total: u64 = 0;
        let mut any = false;
        while let Tok::Num(n, unit) = self.peek().clone() {
            let mult = match unit.as_str() {
                "s" => 1,
                "m" => 60,
                "h" => 3600,
                "d" => 86_400,
                "" if !any => return Err(self.error("give a unit: 90s, 5m, 1h or 1d")),
                _ if !any => return Err(self.error("use a duration like 90s, 5m, 1h or 1d")),
                _ => break,
            };
            let Ok(n) = n.parse::<u64>() else {
                return Err(self.error("use a whole number in a duration"));
            };
            total = total.saturating_add(n.saturating_mul(mult));
            any = true;
            self.next();
        }
        if !any {
            return Err(self.error("expected a duration like 5m"));
        }
        u32::try_from(total).map_err(|_| self.error("the duration is too long"))
    }

    fn word(&mut self, what: &str) -> Result<(String, usize), ExprError> {
        let column = self.column();
        match self.peek() {
            Tok::Word(w) if !KEYWORDS.contains(&w.as_str()) => {
                let w = w.clone();
                self.next();
                Ok((w, column))
            }
            _ => Err(self.error(&format!("expected {what}"))),
        }
    }

    fn leaf(&mut self) -> Result<Term, ExprError> {
        let (name, column) = self.word("a condition")?;
        if *self.peek() != Tok::Sym('.') {
            return self.generic(name, column, TermOn::Subject);
        }
        self.next();
        let (sub, sub_column) = self.word("a metric or condition name")?;
        // 하드웨어 잎 `hw.psu_failed`(= `hw_psu_failed`)
        if name == "hw" {
            return self.generic(format!("hw_{sub}"), column, TermOn::Subject);
        }
        let op = match self.peek() {
            Tok::Sym('>') => Some(AlertOp::Gt),
            Tok::Sym('<') => Some(AlertOp::Lt),
            _ => None,
        };
        let Some(op) = op else {
            if name == "host" && sub == "hw" && *self.peek() == Tok::Sym('.') {
                self.next();
                let (rest, _) = self.word("a hardware condition name")?;
                return self.generic(format!("hw_{rest}"), sub_column, TermOn::Host);
            }
            if name == "host" {
                return self.generic(sub, sub_column, TermOn::Host);
            }
            return Err(self.error("expected > or <"));
        };
        self.next();
        let num_column = self.column();
        let Tok::Num(n, unit) = self.next() else {
            return Err(ExprError {
                column: num_column,
                message: "expected a number".into(),
            });
        };
        let bad = |message: String| ExprError {
            column: sub_column,
            message,
        };
        let v: f64 = n.parse().map_err(|_| ExprError {
            column: num_column,
            message: format!("invalid number {n:?}"),
        })?;
        let unit_err = |kind: &str| ExprError {
            column: num_column,
            message: format!("unit {unit:?} does not fit {kind}"),
        };
        let mut t = match name.as_str() {
            "node" | "host" => {
                let metric: NodeAlertMetric = serde_json::from_value(Value::String(sub.clone()))
                    .map_err(|_| bad(format!(
                        "unknown node metric {sub:?}: use cpu, mem_percent, fs_percent, disk_read, disk_write, net_rx, net_tx, temp_max, net_errors or power_w"
                    )))?;
                let kind = match metric {
                    NodeAlertMetric::Cpu
                    | NodeAlertMetric::MemPercent
                    | NodeAlertMetric::FsPercent => Unit::Percent,
                    NodeAlertMetric::TempMax => Unit::Celsius,
                    NodeAlertMetric::NetErrors => Unit::Plain,
                    NodeAlertMetric::PowerW => Unit::Watts,
                    _ => Unit::Rate,
                };
                let value = kind
                    .apply(&unit, v)
                    .ok_or_else(|| unit_err(metric.as_str()))?;
                Term::new(AlertCondition::NodeMetric { metric, op, value })
            }
            "vm" => {
                let metric: VmAlertMetric = serde_json::from_value(Value::String(sub.clone()))
                    .map_err(|_| bad(format!(
                        "unknown vm metric {sub:?}: use cpu, mem_rss, disk_read, disk_write, disk_read_iops, disk_write_iops, net_rx, net_tx or mem_refault"
                    )))?;
                let kind = match metric {
                    VmAlertMetric::Cpu => Unit::Percent,
                    VmAlertMetric::MemRss => Unit::Mib,
                    VmAlertMetric::DiskReadIops | VmAlertMetric::DiskWriteIops => Unit::Plain,
                    _ => Unit::Rate,
                };
                let value = kind
                    .apply(&unit, v)
                    .ok_or_else(|| unit_err(metric.as_str()))?;
                Term::new(AlertCondition::VmMetric { metric, op, value })
            }
            "pool" => {
                if sub != "usage" {
                    return Err(bad(format!("unknown pool metric {sub:?}: use usage")));
                }
                if op != AlertOp::Gt {
                    return Err(bad("pool.usage only takes >".into()));
                }
                let percent = Unit::Percent
                    .apply(&unit, v)
                    .ok_or_else(|| unit_err("usage"))?;
                Term::new(AlertCondition::PoolUsage { percent })
            }
            _ => {
                return Err(ExprError {
                    column,
                    message: format!("unknown subject {name:?}: use node, vm, host or pool"),
                });
            }
        };
        if name == "host" {
            t.on = TermOn::Host;
        }
        Ok(t)
    }

    /// `kind` 또는 `kind(key=value, …)` — 칸을 JSON으로 모아 조건으로 푼다.
    fn generic(&mut self, name: String, column: usize, on: TermOn) -> Result<Term, ExprError> {
        if matches!(name.as_str(), "all" | "any") {
            return Err(ExprError {
                column,
                message: format!("{name} is not a condition: use and, or and not"),
            });
        }
        let mut fields = Map::new();
        fields.insert("kind".into(), Value::String(name.clone()));
        if *self.peek() == Tok::Sym('(') {
            self.next();
            if *self.peek() != Tok::Sym(')') {
                loop {
                    let (key, key_column) = self.word("a field name")?;
                    self.expect('=')?;
                    let v = self.value()?;
                    if key == "kind" || fields.insert(key.clone(), v).is_some() {
                        return Err(ExprError {
                            column: key_column,
                            message: format!("{key} is given twice"),
                        });
                    }
                    if *self.peek() == Tok::Sym(',') {
                        self.next();
                        continue;
                    }
                    break;
                }
            }
            self.expect(')')?;
        }
        let shown = match name.strip_prefix("hw_") {
            Some(rest) => format!("hw.{rest}"),
            None => name.clone(),
        };
        let condition: AlertCondition =
            serde_json::from_value(Value::Object(fields)).map_err(|e| ExprError {
                column,
                message: if e
                    .to_string()
                    .starts_with(&format!("unknown variant `{name}`"))
                {
                    format!("unknown condition {shown:?}")
                } else {
                    format!("{shown}: {e}")
                },
            })?;
        let mut t = Term::new(condition);
        t.on = on;
        Ok(t)
    }

    fn value(&mut self) -> Result<Value, ExprError> {
        let column = self.column();
        match self.next() {
            Tok::Num(n, unit) if unit.is_empty() => {
                if let Ok(i) = n.parse::<i64>() {
                    return Ok(Value::from(i));
                }
                n.parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .ok_or_else(|| ExprError {
                        column,
                        message: format!("invalid number {n:?}"),
                    })
            }
            Tok::Str(s) => Ok(Value::String(s)),
            Tok::Word(w) => Ok(match w.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "null" => Value::Null,
                _ => Value::String(w),
            }),
            Tok::Sym('[') => {
                let mut items = Vec::new();
                if *self.peek() != Tok::Sym(']') {
                    loop {
                        items.push(self.value()?);
                        if *self.peek() == Tok::Sym(',') {
                            self.next();
                            continue;
                        }
                        break;
                    }
                }
                self.expect(']')?;
                Ok(Value::Array(items))
            }
            _ => {
                self.pos = self.pos.saturating_sub(1);
                Err(self.error("expected a value"))
            }
        }
    }
}

/// 지표 값의 단위
#[derive(Clone, Copy)]
enum Unit {
    /// `%`(값 그대로)
    Percent,
    /// 바이트/초: `B/s`·`KiB/s`·`MiB/s`·`GiB/s`
    Rate,
    /// MiB 값: `MiB`·`GiB`·`TiB`
    Mib,
    /// 단위 없음(IOPS·오류/초)
    Plain,
    /// °C: 단위 없음 또는 `C`
    Celsius,
    /// 와트: 단위 없음, `W`·`kW`
    Watts,
}

impl Unit {
    fn apply(self, unit: &str, v: f64) -> Option<f64> {
        if unit.is_empty() {
            return Some(v);
        }
        let mult = match (self, unit) {
            (Self::Percent, "%") => 1.0,
            (Self::Rate, "B/s") => 1.0,
            (Self::Rate, "KiB/s") => 1024.0,
            (Self::Rate, "MiB/s") => 1024.0 * 1024.0,
            (Self::Rate, "GiB/s") => 1024.0 * 1024.0 * 1024.0,
            (Self::Mib, "MiB") => 1.0,
            (Self::Mib, "GiB") => 1024.0,
            (Self::Mib, "TiB") => 1024.0 * 1024.0,
            (Self::Celsius, "C") => 1.0,
            (Self::Watts, "W") => 1.0,
            (Self::Watts, "kW") => 1000.0,
            _ => return None,
        };
        Some(v * mult)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alert::LinkRole;

    fn p(s: &str) -> Term {
        parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn e(s: &str) -> String {
        parse(s).unwrap_err().to_string()
    }

    /// HA 검사 관찰(계획 82-7)은 이름 잎이다(CLI `alert rule create --when ha_check_observed`).
    #[test]
    fn ha_check_observed_is_a_name_leaf() {
        assert_eq!(
            parse_rule("ha_check_observed").unwrap(),
            (AlertCondition::HaCheckObserved, 0)
        );
        assert_eq!(
            print_rule(&AlertCondition::HaCheckObserved, 0),
            "ha_check_observed"
        );
    }

    /// 설계 §4의 예가 그대로 오간다.
    #[test]
    fn design_example() {
        let src = "node.cpu > 90 for 5m and (node.mem_percent > 95 or bond_degraded)";
        let t = p(src);
        let AlertCondition::All { of } = &t.condition else {
            panic!()
        };
        assert_eq!(of[0].for_secs, 300);
        assert!(matches!(of[1].condition, AlertCondition::Any { .. }));
        assert_eq!(print(&t), src);
    }

    /// 정한 꼴이 아닌 입력도 읽고 정한 꼴로 찍는다.
    #[test]
    fn non_canonical_inputs() {
        for (src, want) in [
            ("a_x", ""),
            ("node.cpu>90%", "node.cpu > 90"),
            ("  node.cpu   <  5  ", "node.cpu < 5"),
            ("vm.mem_rss > 4GiB", "vm.mem_rss > 4096"),
            (
                "node.net_rx > 1MiB/s for 1h30m",
                "node.net_rx > 1048576 for 90m",
            ),
            (
                "node.cpu > 1 and (node.cpu > 2 and node.cpu > 3)",
                "node.cpu > 1 and node.cpu > 2 and node.cpu > 3",
            ),
            (
                "(node.cpu > 1 or node_offline) or bond_degraded",
                "node.cpu > 1 or node_offline or bond_degraded",
            ),
            ("(node.cpu > 1) for 60s", "node.cpu > 1 for 1m"),
            (
                "node_link_down(role = any, ports = \"eno*\")",
                "node_link_down(ports=\"eno*\", role=any)",
            ),
            (
                "task_failed(ops=[\"vm-start\"]) within 600s",
                "task_failed(ops=[vm-start]) within 10m",
            ),
            ("node_offline()", "node_offline"),
            ("certificate_expiring", "certificate_expiring(days=14)"),
            ("not not node_offline", "not not node_offline"),
            ("host.node_link_down", "host.node_link_down(role=uplink)"),
            ("hw_psu_failed", "hw.psu_failed"),
            ("host.hw_fan_failed", "host.hw.fan_failed"),
            ("host . hw . fan_failed", "host.hw.fan_failed"),
            ("hw.temperature", "hw.temperature(level=critical)"),
            (
                "hw.disk_failing(wear_percent=80, level=warning)",
                "hw.disk_failing(level=warning, wear_percent=80)",
            ),
            (
                "hw.event within 600s",
                "hw.event(level=critical) within 10m",
            ),
            ("node.temp_max > 80C", "node.temp_max > 80"),
            // 계획 93: 전력은 W·kW만(바이트/초 단위는 거절)
            ("node.power_w > 600W", "node.power_w > 600"),
            ("node.power_w > 1.5kW", "node.power_w > 1500"),
            ("node.power_w > 5MiB/s", ""),
            (
                "node_link_down(speed_drop=false)",
                "node_link_down(role=uplink)",
            ),
        ] {
            if want.is_empty() {
                assert!(parse(src).is_err());
                continue;
            }
            assert_eq!(print(&p(src)), want, "{src}");
        }
        let t = p("node_link_down(ports=\"eno*\", role=any)");
        assert_eq!(
            t.condition,
            AlertCondition::NodeLinkDown {
                ports: Some("eno*".into()),
                role: LinkRole::Any,
                speed_drop: false,
            }
        );
        // and가 or보다 단단하다, not이 가장 단단하다.
        let t = p("node.cpu > 1 or node.cpu > 2 and not node.cpu > 3");
        assert_eq!(
            print(&t),
            "node.cpu > 1 or (node.cpu > 2 and not node.cpu > 3)"
        );
    }

    /// 지속 시간이 붙은 묶음·not·맨 위 for
    #[test]
    fn durations_on_groups() {
        for src in [
            "(node.cpu > 1 and node.cpu > 2) for 5m",
            "node.cpu > 1 and (node.cpu > 2 and node.cpu > 3) for 2h",
            "(not node.cpu > 1) for 1d",
            "not (node.cpu > 1 or node.cpu > 2) for 45s",
            "not node.cpu > 1 for 45s",
        ] {
            assert_eq!(print(&p(src)), src);
        }
        let (c, for_secs) = parse_rule("(node.cpu > 1 and node.cpu > 2) for 5m").unwrap();
        assert_eq!(for_secs, 300);
        assert_eq!(
            print_rule(&c, for_secs),
            "(node.cpu > 1 and node.cpu > 2) for 5m"
        );
        assert_eq!(print_rule(&c, 0), "node.cpu > 1 and node.cpu > 2");
        assert!(parse_rule("host.cpu > 1").is_err());
        assert!(parse_rule("task_failed within 5m").is_err());
    }

    /// 잘못된 식은 위치와 이유를 낸다.
    #[test]
    fn errors_have_columns() {
        assert_eq!(e(""), "at column 1: expected a condition, found the end");
        assert_eq!(e("node.cpu >"), "at column 11: expected a number");
        assert_eq!(
            e("node.cpu > 90 and"),
            "at column 18: expected a condition, found the end"
        );
        assert_eq!(
            e("node.cpux > 90"),
            "at column 6: unknown node metric \"cpux\": use cpu, mem_percent, fs_percent, disk_read, disk_write, net_rx, net_tx, temp_max, net_errors or power_w"
        );
        assert_eq!(e("hw.psu"), "at column 1: unknown condition \"hw.psu\"");
        assert!(
            e("hw.temperature(level=hot)")
                .starts_with("at column 1: hw.temperature: unknown variant `hot`"),
            "{}",
            e("hw.temperature(level=hot)")
        );
        assert_eq!(e("nope"), "at column 1: unknown condition \"nope\"");
        assert_eq!(
            e("node.cpu > 90 for 5"),
            "at column 19: give a unit: 90s, 5m, 1h or 1d, found \"5\""
        );
        assert_eq!(
            e("node.cpu > 90 for 5x"),
            "at column 19: use a duration like 90s, 5m, 1h or 1d, found \"5x\""
        );
        assert_eq!(
            e("(node.cpu > 90"),
            "at column 15: expected ')', found the end"
        );
        assert_eq!(
            e("node.cpu > 90 node_offline"),
            "at column 15: expected and, or or the end, found \"node_offline\""
        );
        assert_eq!(e("node.cpu > 90 # x"), "at column 15: unexpected '#'");
        assert_eq!(
            e("node.cpu > 5GiB"),
            "at column 12: unit \"GiB\" does not fit cpu"
        );
        assert_eq!(e("pool.usage < 5"), "at column 6: pool.usage only takes >");
        assert_eq!(
            e("all(of=[])"),
            "at column 1: all is not a condition: use and, or and not"
        );
        assert_eq!(
            e("task_failed(ops=[a], ops=[b])"),
            "at column 22: ops is given twice"
        );
        assert_eq!(
            e("(node.cpu > 1 for 1m) for 2m"),
            "at column 23: for is given twice"
        );
        assert_eq!(
            e("node.cpu > 1 for 1m for 2m"),
            "at column 21: expected and, or or the end, found \"for\""
        );
        assert!(
            e("node_link_down(speed=1)")
                .starts_with("at column 1: node_link_down: unknown field `speed`")
        );
        assert_eq!(e("\"x"), "at column 1: the string is not closed");
    }

    #[test]
    fn duration_and_number_forms() {
        assert_eq!(duration(90), "90s");
        assert_eq!(duration(300), "5m");
        assert_eq!(duration(7200), "2h");
        assert_eq!(duration(86_400), "1d");
        assert_eq!(duration(5400), "90m");
        assert_eq!(number(90.0), "90");
        assert_eq!(number(95.5), "95.5");
        assert_eq!(number(-0.25), "-0.25");
        assert_eq!(value(&Value::String("eno*".into())), "\"eno*\"");
        assert_eq!(value(&Value::String("a\"b\\".into())), r#""a\"b\\""#);
        assert_eq!(value(&Value::String("and".into())), "\"and\"");
        assert_eq!(value(&Value::String("9x".into())), "\"9x\"");
    }
}
