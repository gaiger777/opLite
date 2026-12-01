//! HA 검사 조건 식(계획 82 §5.3·§8.5): CLI `ha-check create --when`·`preview --when`과 `ha-check list`의 조건 열이 쓰는
//! 짧은 문법. 낱말 나누기는 경보 식([`crate::alert::expr`])과 같다.
//!
//! ```text
//! expr  := or
//! or    := and ("or" and)*
//! and   := unary ("and" unary)*
//! unary := "not" unary | "(" expr ")" | leaf
//! leaf  := "power_off"
//!        | "link" "(" name ")"                                   # link(bond0)
//!        | "pool" "(" name ["," "degraded" ["=" bool]] ")"         # pool(ceph-rbd), pool(nas, degraded=true)
//!        | "cluster_link" "(" n ")"                               # cluster_link(1)
//!        | "ping" "(" addr ("," addr)* ["," "need" "=" n] ["," "via" "=" name] ")"
//!        | "hw" "." part ["(" "level" "=" ("warning" | "critical") ")"]   # hw.psu_redundancy, hw.fan(level=warning)
//! ```
//!
//! 출력기의 정한 꼴: 기본값은 빼고(`need=1`·`level=critical`·`degraded=false`), 안쪽 묶음은 늘 괄호, 낱말로 쓸 수 없는
//! 이름·IPv6 주소는 따옴표.

use std::net::IpAddr;

use super::tree::{HaCondition, HaHardwareLevel, HaHardwarePart};
use crate::alert::expr::{ExprError, Tok, Token, is_word, lex, quote};

// ---- 출력기 ----

/// 조건을 식 한 줄로
pub fn print(c: &HaCondition) -> String {
    print_at(c, false)
}

fn print_at(c: &HaCondition, nested: bool) -> String {
    match c {
        HaCondition::All { of } | HaCondition::Any { of } => {
            let sep = if matches!(c, HaCondition::All { .. }) {
                " and "
            } else {
                " or "
            };
            let inner = of
                .iter()
                .map(|t| print_at(t, true))
                .collect::<Vec<_>>()
                .join(sep);
            if nested { format!("({inner})") } else { inner }
        }
        HaCondition::Not { of } => {
            let inner = of
                .iter()
                .map(|t| print_at(t, true))
                .collect::<Vec<_>>()
                .join(", ");
            format!("not {inner}")
        }
        leaf => print_leaf(leaf),
    }
}

fn name(s: &str) -> String {
    if is_word(s) { s.to_string() } else { quote(s) }
}

/// 잎 하나
pub fn print_leaf(c: &HaCondition) -> String {
    match c {
        HaCondition::PowerOff => "power_off".into(),
        HaCondition::Link { iface } => format!("link({})", name(iface)),
        HaCondition::Pool { name: n, degraded } => {
            if *degraded {
                format!("pool({}, degraded=true)", name(n))
            } else {
                format!("pool({})", name(n))
            }
        }
        HaCondition::ClusterLink { n } => format!("cluster_link({n})"),
        HaCondition::Ping {
            addresses,
            via,
            need,
        } => {
            let mut args: Vec<String> = addresses
                .iter()
                .map(|a| match a {
                    IpAddr::V4(v4) => v4.to_string(),
                    IpAddr::V6(v6) => quote(&v6.to_string()),
                })
                .collect();
            if *need != 1 {
                args.push(format!("need={need}"));
            }
            if let Some(v) = via {
                args.push(format!("via={}", name(v)));
            }
            format!("ping({})", args.join(", "))
        }
        HaCondition::Hardware { component, level } => {
            let mut s = format!("hw.{}", part_name(*component));
            if *level == HaHardwareLevel::Warning {
                s.push_str("(level=warning)");
            }
            s
        }
        HaCondition::All { .. } | HaCondition::Any { .. } | HaCondition::Not { .. } => print(c),
    }
}

/// 부품 이름(`psu_redundancy`·`fan` …)
pub fn part_name(p: HaHardwarePart) -> &'static str {
    match p {
        HaHardwarePart::PsuRedundancy => "psu_redundancy",
        HaHardwarePart::Psu => "psu",
        HaHardwarePart::Fan => "fan",
        HaHardwarePart::Temperature => "temperature",
        HaHardwarePart::Disk => "disk",
        HaHardwarePart::Memory => "memory",
        HaHardwarePart::Raid => "raid",
    }
}

fn part_of(s: &str) -> Option<HaHardwarePart> {
    Some(match s {
        "psu_redundancy" => HaHardwarePart::PsuRedundancy,
        "psu" => HaHardwarePart::Psu,
        "fan" => HaHardwarePart::Fan,
        "temperature" => HaHardwarePart::Temperature,
        "disk" => HaHardwarePart::Disk,
        "memory" => HaHardwarePart::Memory,
        "raid" => HaHardwarePart::Raid,
        _ => return None,
    })
}

// ---- 파서 ----

/// 식을 조건으로. 형식 검증(한도·역할·안전 규칙)은 `HaCheckSpec::validate`가 한다.
pub fn parse(src: &str) -> Result<HaCondition, ExprError> {
    let tokens = lex(src)?;
    let mut p = Parser { tokens, pos: 0 };
    let c = p.or()?;
    match p.peek() {
        Tok::Eof => Ok(c),
        _ => Err(p.error("expected and, or or the end")),
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].tok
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
            column: self.tokens[self.pos].column,
            message: format!("{message}, found {found}"),
        }
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Word(x) if x == w)
    }

    fn is_sym(&self, c: char) -> bool {
        *self.peek() == Tok::Sym(c)
    }

    fn expect(&mut self, c: char) -> Result<(), ExprError> {
        if self.is_sym(c) {
            self.next();
            Ok(())
        } else {
            Err(self.error(&format!("expected {c:?}")))
        }
    }

    fn or(&mut self) -> Result<HaCondition, ExprError> {
        self.group("or", Self::and, |of| HaCondition::Any { of })
    }

    fn and(&mut self) -> Result<HaCondition, ExprError> {
        self.group("and", Self::unary, |of| HaCondition::All { of })
    }

    /// `a op b op c`를 묶음 하나로. 괄호로 감싼 같은 종류 묶음은 편다.
    fn group(
        &mut self,
        word: &str,
        item: fn(&mut Self) -> Result<HaCondition, ExprError>,
        make: fn(Vec<HaCondition>) -> HaCondition,
    ) -> Result<HaCondition, ExprError> {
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
        for c in items {
            if std::mem::discriminant(&c) == std::mem::discriminant(&probe) {
                let (HaCondition::All { of: inner } | HaCondition::Any { of: inner }) = c else {
                    unreachable!()
                };
                of.extend(inner);
            } else {
                of.push(c);
            }
        }
        Ok(make(of))
    }

    fn unary(&mut self) -> Result<HaCondition, ExprError> {
        if self.is_word("not") {
            self.next();
            let inner = self.unary()?;
            return Ok(HaCondition::Not { of: vec![inner] });
        }
        if self.is_sym('(') {
            self.next();
            let inner = self.or()?;
            self.expect(')')?;
            return Ok(inner);
        }
        self.leaf()
    }

    /// 이름: 낱말·따옴표 글·수로 시작하는 낱말(`1pool`)
    fn name(&mut self) -> Result<String, ExprError> {
        match self.peek().clone() {
            Tok::Word(w) => {
                self.next();
                Ok(w)
            }
            Tok::Str(s) => {
                self.next();
                Ok(s)
            }
            Tok::Num(n, u) => {
                self.next();
                Ok(format!("{n}{u}"))
            }
            _ => Err(self.error("expected a name")),
        }
    }

    fn int<T: TryFrom<u64>>(&mut self) -> Result<T, ExprError> {
        let err = self.error("expected a whole number");
        match self.peek().clone() {
            Tok::Num(n, u) if u.is_empty() => {
                let v: u64 = n.parse().map_err(|_| err.clone())?;
                self.next();
                T::try_from(v).map_err(|_| err)
            }
            _ => Err(err),
        }
    }

    /// `key=` 다음의 낱말
    fn key(&mut self, key: &str) -> Result<(), ExprError> {
        if !self.is_word(key) {
            return Err(self.error(&format!("expected {key}")));
        }
        self.next();
        self.expect('=')
    }

    fn leaf(&mut self) -> Result<HaCondition, ExprError> {
        let Tok::Word(word) = self.peek().clone() else {
            return Err(self.error("expected a condition"));
        };
        let column = self.tokens[self.pos].column;
        self.next();
        match word.as_str() {
            "power_off" => Ok(HaCondition::PowerOff),
            "link" => {
                self.expect('(')?;
                let iface = self.name()?;
                self.expect(')')?;
                Ok(HaCondition::Link { iface })
            }
            "pool" => {
                self.expect('(')?;
                let name = self.name()?;
                let mut degraded = false;
                if self.is_sym(',') {
                    self.next();
                    if !self.is_word("degraded") {
                        return Err(self.error("expected degraded"));
                    }
                    self.next();
                    degraded = true;
                    if self.is_sym('=') {
                        self.next();
                        degraded = match self.peek() {
                            Tok::Word(w) if w == "true" => true,
                            Tok::Word(w) if w == "false" => false,
                            _ => return Err(self.error("expected true or false")),
                        };
                        self.next();
                    }
                }
                self.expect(')')?;
                Ok(HaCondition::Pool { name, degraded })
            }
            "cluster_link" => {
                self.expect('(')?;
                let n = self.int::<u8>()?;
                self.expect(')')?;
                Ok(HaCondition::ClusterLink { n })
            }
            "ping" => {
                self.expect('(')?;
                let mut addresses = Vec::new();
                let mut need = 1;
                let mut via = None;
                loop {
                    if self.is_word("need") {
                        self.key("need")?;
                        need = self.int::<u8>()?;
                    } else if self.is_word("via") {
                        self.key("via")?;
                        via = Some(self.name()?);
                    } else {
                        let err = self.error("expected an IP address");
                        let text = match self.peek().clone() {
                            Tok::Num(n, u) if u.is_empty() => n,
                            Tok::Str(s) => s,
                            _ => return Err(err),
                        };
                        let a: IpAddr = text.parse().map_err(|_| err)?;
                        self.next();
                        addresses.push(a);
                    }
                    if self.is_sym(',') {
                        self.next();
                        continue;
                    }
                    break;
                }
                self.expect(')')?;
                Ok(HaCondition::Ping {
                    addresses,
                    via,
                    need,
                })
            }
            "hw" => {
                self.expect('.')?;
                let err = self.error(
                    "expected a part: psu_redundancy, psu, fan, temperature, disk, memory or raid",
                );
                let Tok::Word(p) = self.peek().clone() else {
                    return Err(err);
                };
                let component = part_of(&p).ok_or(err)?;
                self.next();
                let mut level = HaHardwareLevel::Critical;
                if self.is_sym('(') {
                    self.next();
                    self.key("level")?;
                    level = match self.peek() {
                        Tok::Word(w) if w == "warning" => HaHardwareLevel::Warning,
                        Tok::Word(w) if w == "critical" => HaHardwareLevel::Critical,
                        _ => return Err(self.error("expected warning or critical")),
                    };
                    self.next();
                    self.expect(')')?;
                }
                Ok(HaCondition::Hardware { component, level })
            }
            other => Err(ExprError {
                column,
                message: format!(
                    "unknown condition {other:?}: use power_off, link(...), ping(...), pool(...), cluster_link(n) or hw.<part>"
                ),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn c(j: serde_json::Value) -> HaCondition {
        serde_json::from_value(j).unwrap()
    }

    /// 정한 꼴의 표: 식 ↔ JSON이 오가고, 출력기가 같은 글을 낸다.
    #[test]
    fn round_trips() {
        let table = [
            ("power_off", json!({"kind": "power_off"})),
            (
                "power_off or (link(bond0) and pool(ceph-rbd))",
                json!({"kind": "any", "of": [{"kind": "power_off"}, {"kind": "all", "of": [
                    {"kind": "link", "iface": "bond0"}, {"kind": "pool", "name": "ceph-rbd"}]}]}),
            ),
            (
                "link(\"bond0.100\") and not hw.fan(level=warning)",
                json!({"kind": "all", "of": [{"kind": "link", "iface": "bond0.100"},
                    {"kind": "not", "of": [{"kind": "hardware", "component": "fan", "level": "warning"}]}]}),
            ),
            (
                "ping(10.0.0.1, \"fd00::1\", need=2, via=bond0) or cluster_link(1)",
                json!({"kind": "any", "of": [{"kind": "ping", "addresses": ["10.0.0.1", "fd00::1"], "need": 2, "via": "bond0"},
                    {"kind": "cluster_link", "n": 1}]}),
            ),
            (
                "pool(nas, degraded=true) and hw.psu_redundancy",
                json!({"kind": "all", "of": [{"kind": "pool", "name": "nas", "degraded": true},
                    {"kind": "hardware", "component": "psu_redundancy"}]}),
            ),
        ];
        for (text, j) in table {
            let want = c(j);
            assert_eq!(parse(text).unwrap(), want, "{text}");
            assert_eq!(print(&want), text);
        }
        // 같은 종류 괄호 묶음은 편다, 기본값은 빠진다.
        assert_eq!(
            print(
                &parse(
                    "(link(a) or link(b)) or (pool(p, degraded=false) or hw.disk(level=critical))"
                )
                .unwrap()
            ),
            "link(a) or link(b) or pool(p) or hw.disk"
        );
        assert_eq!(
            print(&parse("ping(10.0.0.9, need=1)").unwrap()),
            "ping(10.0.0.9)"
        );
    }

    #[test]
    fn errors_point_at_the_column() {
        let e = parse("link(bond0) and frob").unwrap_err();
        assert_eq!(e.column, 17);
        assert!(e.message.starts_with("unknown condition \"frob\""), "{e}");
        assert_eq!(
            parse("hw.cpu").unwrap_err().to_string(),
            "at column 4: expected a part: psu_redundancy, psu, fan, temperature, disk, memory or raid, found \"cpu\""
        );
        assert_eq!(
            parse("ping(host)").unwrap_err().to_string(),
            "at column 6: expected an IP address, found \"host\""
        );
        assert_eq!(
            parse("link(a) link(b)").unwrap_err().to_string(),
            "at column 9: expected and, or or the end, found \"link\""
        );
        assert!(parse("cluster_link(300)").is_err());
    }
}
