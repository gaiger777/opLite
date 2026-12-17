//! SNMP 클라이언트(계획 123 §4): BER 부호화, SNMPv3 USM(RFC 3414 키 지역화, RFC 7860 HMAC-SHA-2, RFC 3826 AES-128-CFB)과
//! 레거시 v2c 커뮤니티, `GET`·`GETBULK` 열 걷기·`SET`. 바깥 명령(`snmpget`)을 쓰지 않는다 — 비밀번호가 명령 인자로 프로세스
//! 목록에 보이지 않고 패키지 의존이 없다. 보안 수준은 authPriv만이다(noAuthNoPriv·authNoPriv·DES 없음).
//!
//! 받은 v3 메시지는 HMAC을 확인한 뒤에만 풀고 해석한다. 메시지 id·요청 id를 대조하고 답은 64 KiB까지만 받는다. 오류 글은
//! 일반 이유만이다(주소·비밀 없음).

use std::time::{Duration, Instant};

use aes::cipher::{BlockEncrypt, KeyInit};
use orbivisor_types::pdu::SnmpAuthProtocol;
use ring::{digest, hmac, rand::SecureRandom};
use tokio::net::UdpSocket;

/// UDP 요청 하나를 기다리는 시간
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
/// 답이 없으면 다시 보내는 수(처음 빼고)
pub const RETRIES: usize = 2;
/// 받는 메시지의 최대 크기
pub const MAX_MESSAGE: usize = 65_536;
/// 열 걷기 한 번의 최대 요청 수
pub const MAX_WALK_REQUESTS: usize = 32;
/// GETBULK max-repetitions
pub const MAX_REPETITIONS: i64 = 64;
/// 열 하나의 최대 행 수
pub const MAX_ROWS: usize = 2048;

pub type Oid = Vec<u32>;

/// 점 꼴 OID(`1.3.6.1.2.1.1.2.0`)를 숫자로. 시험·프로필의 상수에만 쓴다(잘못된 글은 빈 OID).
pub fn oid(text: &str) -> Oid {
    text.trim_start_matches('.')
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

pub fn oid_text(o: &[u32]) -> String {
    o.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
}

/// 값 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Str(Vec<u8>),
    Null,
    Oid(Oid),
    IpAddress([u8; 4]),
    Counter32(u32),
    Gauge32(u32),
    TimeTicks(u32),
    Opaque(Vec<u8>),
    Counter64(u64),
    NoSuchObject,
    NoSuchInstance,
    EndOfMibView,
}

impl Value {
    /// 정수 꼴 값(INTEGER·Counter·Gauge·TimeTicks)
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Counter32(v) | Value::Gauge32(v) | Value::TimeTicks(v) => Some(i64::from(*v)),
            Value::Counter64(v) => i64::try_from(*v).ok(),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::Str(b) => Some(String::from_utf8_lossy(b).trim().to_string()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SnmpError(pub String);

fn err(text: impl Into<String>) -> SnmpError {
    SnmpError(text.into())
}

// ---------------------------------------------------------------------------------------------------------------------
// BER

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
const OCTET_STRING: u8 = 0x04;
const NULL: u8 = 0x05;
const OBJECT_ID: u8 = 0x06;
const IP_ADDRESS: u8 = 0x40;
const COUNTER32: u8 = 0x41;
const GAUGE32: u8 = 0x42;
const TIME_TICKS: u8 = 0x43;
const OPAQUE: u8 = 0x44;
const COUNTER64: u8 = 0x46;
const NO_SUCH_OBJECT: u8 = 0x80;
const NO_SUCH_INSTANCE: u8 = 0x81;
const END_OF_MIB_VIEW: u8 = 0x82;

/// PDU 종류
pub const GET: u8 = 0xA0;
pub const GET_NEXT: u8 = 0xA1;
pub const RESPONSE: u8 = 0xA2;
pub const SET: u8 = 0xA3;
pub const GET_BULK: u8 = 0xA5;
pub const REPORT: u8 = 0xA8;

fn put_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
}

pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    put_len(&mut out, content.len());
    out.extend_from_slice(content);
    out
}

fn int_bytes(v: i64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let mut start = 0;
    while start < 7 {
        let (b, next) = (bytes[start], bytes[start + 1]);
        if (b == 0 && next & 0x80 == 0) || (b == 0xff && next & 0x80 != 0) {
            start += 1;
        } else {
            break;
        }
    }
    bytes[start..].to_vec()
}

fn uint_bytes(v: u64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count().min(7);
    let mut out = bytes[skip..].to_vec();
    if out[0] & 0x80 != 0 {
        out.insert(0, 0);
    }
    out
}

pub fn integer(v: i64) -> Vec<u8> {
    tlv(INTEGER, &int_bytes(v))
}

pub fn octets(v: &[u8]) -> Vec<u8> {
    tlv(OCTET_STRING, v)
}

fn oid_bytes(o: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    let (first, rest) = match o {
        [a, b, rest @ ..] => (a * 40 + b, rest),
        [a] => (a * 40, &[][..]),
        [] => (0, &[][..]),
    };
    for arc in std::iter::once(first).chain(rest.iter().copied()) {
        let mut chunk = vec![(arc & 0x7f) as u8];
        let mut v = arc >> 7;
        while v > 0 {
            chunk.push(((v & 0x7f) as u8) | 0x80);
            v >>= 7;
        }
        chunk.reverse();
        out.extend(chunk);
    }
    out
}

pub fn encode_value(v: &Value) -> Vec<u8> {
    match v {
        Value::Int(i) => integer(*i),
        Value::Str(s) => octets(s),
        Value::Null => tlv(NULL, &[]),
        Value::Oid(o) => tlv(OBJECT_ID, &oid_bytes(o)),
        Value::IpAddress(a) => tlv(IP_ADDRESS, a),
        Value::Counter32(c) => tlv(COUNTER32, &uint_bytes(u64::from(*c))),
        Value::Gauge32(c) => tlv(GAUGE32, &uint_bytes(u64::from(*c))),
        Value::TimeTicks(c) => tlv(TIME_TICKS, &uint_bytes(u64::from(*c))),
        Value::Opaque(b) => tlv(OPAQUE, b),
        Value::Counter64(c) => tlv(COUNTER64, &uint_bytes(*c)),
        Value::NoSuchObject => tlv(NO_SUCH_OBJECT, &[]),
        Value::NoSuchInstance => tlv(NO_SUCH_INSTANCE, &[]),
        Value::EndOfMibView => tlv(END_OF_MIB_VIEW, &[]),
    }
}

/// BER 읽기
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn done(&self) -> bool {
        self.pos >= self.buf.len()
    }

    /// 태그와 내용(원래 버퍼의 조각)
    pub fn tlv(&mut self) -> Result<(u8, &'a [u8]), SnmpError> {
        let bad = || err("malformed SNMP message");
        let tag = *self.buf.get(self.pos).ok_or_else(bad)?;
        let first = *self.buf.get(self.pos + 1).ok_or_else(bad)?;
        let mut at = self.pos + 2;
        let len = if first & 0x80 == 0 {
            usize::from(first)
        } else {
            let n = usize::from(first & 0x7f);
            if n == 0 || n > 4 {
                return Err(bad());
            }
            let bytes = self.buf.get(at..at + n).ok_or_else(bad)?;
            at += n;
            bytes.iter().fold(0usize, |a, b| (a << 8) | usize::from(*b))
        };
        let end = at.checked_add(len).ok_or_else(bad)?;
        let content = self.buf.get(at..end).ok_or_else(bad)?;
        self.pos = end;
        Ok((tag, content))
    }

    /// 태그·내용과 태그·길이까지 포함한 조각
    pub fn tlv_raw(&mut self) -> Result<(u8, &'a [u8], &'a [u8]), SnmpError> {
        let start = self.pos;
        let (tag, content) = self.tlv()?;
        Ok((tag, content, &self.buf[start..self.pos]))
    }

    pub fn expect(&mut self, want: u8) -> Result<&'a [u8], SnmpError> {
        let (tag, content) = self.tlv()?;
        if tag != want {
            return Err(err("malformed SNMP message"));
        }
        Ok(content)
    }

    pub fn integer(&mut self) -> Result<i64, SnmpError> {
        decode_int(self.expect(INTEGER)?)
    }

    pub fn octets(&mut self) -> Result<&'a [u8], SnmpError> {
        self.expect(OCTET_STRING)
    }
}

fn decode_int(b: &[u8]) -> Result<i64, SnmpError> {
    if b.is_empty() || b.len() > 8 {
        return Err(err("malformed SNMP integer"));
    }
    let mut v: i64 = if b[0] & 0x80 != 0 { -1 } else { 0 };
    for x in b {
        v = (v << 8) | i64::from(*x);
    }
    Ok(v)
}

fn decode_uint(b: &[u8]) -> Result<u64, SnmpError> {
    let b = match b {
        [0, rest @ ..] if !rest.is_empty() => rest,
        b => b,
    };
    if b.is_empty() || b.len() > 8 {
        return Err(err("malformed SNMP counter"));
    }
    Ok(b.iter().fold(0u64, |a, x| (a << 8) | u64::from(*x)))
}

fn decode_oid(b: &[u8]) -> Result<Oid, SnmpError> {
    let mut arcs = Vec::new();
    let mut v: u64 = 0;
    for (i, x) in b.iter().enumerate() {
        v = (v << 7) | u64::from(x & 0x7f);
        if v > u64::from(u32::MAX) {
            return Err(err("malformed SNMP OID"));
        }
        if x & 0x80 == 0 {
            if arcs.is_empty() {
                let first = v.min(80) / 40;
                arcs.push(first as u32);
                arcs.push((v - first * 40) as u32);
            } else {
                arcs.push(v as u32);
            }
            v = 0;
        } else if i + 1 == b.len() {
            return Err(err("malformed SNMP OID"));
        }
        if arcs.len() > 128 {
            return Err(err("SNMP OID too long"));
        }
    }
    Ok(arcs)
}

fn decode_value(tag: u8, b: &[u8]) -> Result<Value, SnmpError> {
    let small = |v: u64| u32::try_from(v).map_err(|_| err("malformed SNMP counter"));
    Ok(match tag {
        INTEGER => Value::Int(decode_int(b)?),
        OCTET_STRING => Value::Str(b.to_vec()),
        NULL => Value::Null,
        OBJECT_ID => Value::Oid(decode_oid(b)?),
        IP_ADDRESS => Value::IpAddress(b.try_into().map_err(|_| err("malformed IP address"))?),
        COUNTER32 => Value::Counter32(small(decode_uint(b)?)?),
        GAUGE32 => Value::Gauge32(small(decode_uint(b)?)?),
        TIME_TICKS => Value::TimeTicks(small(decode_uint(b)?)?),
        OPAQUE => Value::Opaque(b.to_vec()),
        COUNTER64 => Value::Counter64(decode_uint(b)?),
        NO_SUCH_OBJECT => Value::NoSuchObject,
        NO_SUCH_INSTANCE => Value::NoSuchInstance,
        END_OF_MIB_VIEW => Value::EndOfMibView,
        _ => Value::Opaque(b.to_vec()),
    })
}

/// PDU 하나. GETBULK는 `error_status`·`error_index` 자리에 non-repeaters·max-repetitions를 둔다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pdu {
    pub kind: u8,
    pub request_id: i32,
    pub error_status: i64,
    pub error_index: i64,
    pub varbinds: Vec<(Oid, Value)>,
}

pub fn encode_pdu(p: &Pdu) -> Vec<u8> {
    let mut binds = Vec::new();
    for (o, v) in &p.varbinds {
        let mut b = tlv(OBJECT_ID, &oid_bytes(o));
        b.extend(encode_value(v));
        binds.extend(tlv(SEQUENCE, &b));
    }
    let mut body = integer(i64::from(p.request_id));
    body.extend(integer(p.error_status));
    body.extend(integer(p.error_index));
    body.extend(tlv(SEQUENCE, &binds));
    tlv(p.kind, &body)
}

pub fn decode_pdu(tag: u8, b: &[u8]) -> Result<Pdu, SnmpError> {
    let mut r = Reader::new(b);
    let request_id = i32::try_from(r.integer()?).map_err(|_| err("malformed SNMP request id"))?;
    let error_status = r.integer()?;
    let error_index = r.integer()?;
    let mut list = Reader::new(r.expect(SEQUENCE)?);
    let mut varbinds = Vec::new();
    while !list.done() {
        let mut vb = Reader::new(list.expect(SEQUENCE)?);
        let o = decode_oid(vb.expect(OBJECT_ID)?)?;
        let (t, c) = vb.tlv()?;
        varbinds.push((o, decode_value(t, c)?));
        if varbinds.len() > 4096 {
            return Err(err("too many SNMP varbinds"));
        }
    }
    Ok(Pdu {
        kind: tag,
        request_id,
        error_status,
        error_index,
        varbinds,
    })
}

/// SNMP 오류 상태의 이름
pub fn error_status_name(status: i64) -> &'static str {
    match status {
        1 => "tooBig",
        2 => "noSuchName",
        3 => "badValue",
        4 => "readOnly",
        5 => "genErr",
        6 => "noAccess",
        7 => "wrongType",
        8 => "wrongLength",
        9 => "wrongEncoding",
        10 => "wrongValue",
        11 => "noCreation",
        12 => "inconsistentValue",
        13 => "resourceUnavailable",
        14 => "commitFailed",
        15 => "undoFailed",
        16 => "authorizationError",
        17 => "notWritable",
        18 => "inconsistentName",
        _ => "error",
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// USM

const MSG_FLAG_AUTH: u8 = 0x01;
const MSG_FLAG_PRIV: u8 = 0x02;
const MSG_FLAG_REPORTABLE: u8 = 0x04;
/// USM 보안 모델
const USM: i64 = 3;
/// 우리가 받는 최대 메시지(알리는 값)
const MSG_MAX_SIZE: i64 = 65_507;

/// usmStats 보고 OID(`1.3.6.1.6.3.15.1.1.N.0`)의 N
fn report_reason(o: &[u32]) -> &'static str {
    match o {
        [1, 3, 6, 1, 6, 3, 15, 1, 1, n, 0] => match n {
            1 => "the PDU does not support this security level",
            2 => "not in time window",
            3 => "unknown user",
            4 => "unknown engine",
            5 => "authentication failed (wrong digest)",
            6 => "decryption failed",
            _ => "the PDU reported an SNMP error",
        },
        _ => "the PDU reported an SNMP error",
    }
}

fn hash_alg(p: SnmpAuthProtocol) -> &'static digest::Algorithm {
    match p {
        SnmpAuthProtocol::Sha1 => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        SnmpAuthProtocol::Sha256 => &digest::SHA256,
        SnmpAuthProtocol::Sha384 => &digest::SHA384,
        SnmpAuthProtocol::Sha512 => &digest::SHA512,
    }
}

fn hmac_alg(p: SnmpAuthProtocol) -> hmac::Algorithm {
    match p {
        SnmpAuthProtocol::Sha1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        SnmpAuthProtocol::Sha256 => hmac::HMAC_SHA256,
        SnmpAuthProtocol::Sha384 => hmac::HMAC_SHA384,
        SnmpAuthProtocol::Sha512 => hmac::HMAC_SHA512,
    }
}

/// `msgAuthenticationParameters`의 길이(RFC 3414 HMAC-SHA-96 12, RFC 7860 24·32·48)
pub fn auth_len(p: SnmpAuthProtocol) -> usize {
    match p {
        SnmpAuthProtocol::Sha1 => 12,
        SnmpAuthProtocol::Sha256 => 24,
        SnmpAuthProtocol::Sha384 => 32,
        SnmpAuthProtocol::Sha512 => 48,
    }
}

/// 비밀번호를 1 MiB로 늘려 해시한 Ku(RFC 3414 A.2)
pub fn password_to_key(p: SnmpAuthProtocol, password: &[u8]) -> Vec<u8> {
    let mut ctx = digest::Context::new(hash_alg(p));
    if password.is_empty() {
        return ctx.finish().as_ref().to_vec();
    }
    let mut chunk = [0u8; 64];
    let mut index = 0usize;
    for _ in 0..(1_048_576 / 64) {
        for b in &mut chunk {
            *b = password[index % password.len()];
            index += 1;
        }
        ctx.update(&chunk);
    }
    ctx.finish().as_ref().to_vec()
}

/// 지역화한 키 `H(Ku ‖ engineID ‖ Ku)`
pub fn localize(p: SnmpAuthProtocol, ku: &[u8], engine_id: &[u8]) -> Vec<u8> {
    let mut ctx = digest::Context::new(hash_alg(p));
    ctx.update(ku);
    ctx.update(engine_id);
    ctx.update(ku);
    ctx.finish().as_ref().to_vec()
}

/// AES-128-CFB(RFC 3826): 키는 지역화 키의 앞 16바이트, IV = boots(4) ‖ time(4) ‖ salt(8)
pub fn aes_cfb(key: &[u8], iv: [u8; 16], data: &[u8], encrypt: bool) -> Vec<u8> {
    let cipher = aes::Aes128::new_from_slice(&key[..16]).expect("16-byte AES key");
    let mut feedback = iv;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = aes::Block::from(feedback);
        cipher.encrypt_block(&mut block);
        let mut next = [0u8; 16];
        for (i, b) in chunk.iter().enumerate() {
            let c = b ^ block[i];
            out.push(c);
            next[i] = if encrypt { c } else { *b };
        }
        feedback = next;
    }
    out
}

pub fn aes_iv(boots: i64, time: i64, salt: &[u8; 8]) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&(boots as u32).to_be_bytes());
    iv[4..8].copy_from_slice(&(time as u32).to_be_bytes());
    iv[8..].copy_from_slice(salt);
    iv
}

/// USM 보안 매개변수
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsmParams {
    pub engine_id: Vec<u8>,
    pub boots: i64,
    pub time: i64,
    pub user: Vec<u8>,
    pub auth: Vec<u8>,
    pub privacy: Vec<u8>,
}

fn encode_usm(u: &UsmParams) -> Vec<u8> {
    let mut b = octets(&u.engine_id);
    b.extend(integer(u.boots));
    b.extend(integer(u.time));
    b.extend(octets(&u.user));
    b.extend(octets(&u.auth));
    b.extend(octets(&u.privacy));
    tlv(SEQUENCE, &b)
}

/// v3 메시지(서명 전 — `auth`는 0으로 채운 자리)
pub fn encode_v3(
    msg_id: i32,
    flags: u8,
    usm: &UsmParams,
    scoped: &[u8],
    encrypted: bool,
) -> Vec<u8> {
    let mut global = integer(i64::from(msg_id));
    global.extend(integer(MSG_MAX_SIZE));
    global.extend(octets(&[flags]));
    global.extend(integer(USM));
    let mut body = integer(3);
    body.extend(tlv(SEQUENCE, &global));
    body.extend(octets(&encode_usm(usm)));
    if encrypted {
        body.extend(octets(scoped));
    } else {
        body.extend_from_slice(scoped);
    }
    tlv(SEQUENCE, &body)
}

/// scopedPDU(평문)
pub fn encode_scoped(context_engine: &[u8], pdu: &Pdu) -> Vec<u8> {
    let mut b = octets(context_engine);
    b.extend(octets(b""));
    b.extend(encode_pdu(pdu));
    tlv(SEQUENCE, &b)
}

/// 풀어 본 v3 메시지
#[derive(Debug, Clone)]
pub struct V3Message<'a> {
    pub msg_id: i32,
    pub flags: u8,
    pub usm: UsmParams,
    /// 받은 메시지 안의 `msgAuthenticationParameters` 내용 자리(시작, 길이)
    pub auth_at: (usize, usize),
    /// scopedPDU 자리: 평문(SEQUENCE 전체)이거나 암호문(OCTET STRING 내용)
    pub data: &'a [u8],
}

fn offset_in(whole: &[u8], part: &[u8]) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

pub fn decode_v3(buf: &[u8]) -> Result<V3Message<'_>, SnmpError> {
    let mut outer = Reader::new(buf);
    let mut r = Reader::new(outer.expect(SEQUENCE)?);
    if r.integer()? != 3 {
        return Err(err("not an SNMPv3 message"));
    }
    let mut g = Reader::new(r.expect(SEQUENCE)?);
    let msg_id = i32::try_from(g.integer()?).map_err(|_| err("malformed SNMP message id"))?;
    let _max = g.integer()?;
    let flags = *g
        .octets()?
        .first()
        .ok_or_else(|| err("malformed SNMP flags"))?;
    if g.integer()? != USM {
        return Err(err("unsupported SNMP security model"));
    }
    let sec = r.octets()?;
    let mut s = Reader::new(Reader::new(sec).expect(SEQUENCE)?);
    let engine_id = s.octets()?.to_vec();
    let boots = s.integer()?;
    let time = s.integer()?;
    // RFC 3414: 0..2147483647 — 인증 전에 읽는 값이라 넘치는 값을 막는다
    if !(0..=i64::from(i32::MAX)).contains(&boots) || !(0..=i64::from(i32::MAX)).contains(&time) {
        return Err(err("malformed SNMP engine time"));
    }
    let user = s.octets()?.to_vec();
    let auth = s.octets()?;
    let auth_at = (offset_in(buf, auth), auth.len());
    let privacy = s.octets()?.to_vec();
    let (tag, content, whole) = r.tlv_raw()?;
    let data = match tag {
        OCTET_STRING => content,
        // 평문 scopedPDU: 태그·길이까지 포함한 조각
        SEQUENCE => whole,
        _ => return Err(err("malformed SNMP message")),
    };
    Ok(V3Message {
        msg_id,
        flags,
        usm: UsmParams {
            engine_id,
            boots,
            time,
            user,
            auth: auth.to_vec(),
            privacy,
        },
        auth_at,
        data,
    })
}

pub fn decode_scoped(b: &[u8]) -> Result<(Vec<u8>, Pdu), SnmpError> {
    let mut outer = Reader::new(b);
    let mut r = Reader::new(outer.expect(SEQUENCE)?);
    let engine = r.octets()?.to_vec();
    let _context = r.octets()?;
    let (tag, content) = r.tlv()?;
    Ok((engine, decode_pdu(tag, content)?))
}

/// 메시지에 서명한다: `auth` 자리(0으로 채운 길이 `auth_len`)를 HMAC 앞부분으로 바꾼다.
pub fn sign(message: &mut [u8], at: (usize, usize), proto: SnmpAuthProtocol, key: &[u8]) {
    let tag = hmac::sign(&hmac::Key::new(hmac_alg(proto), key), message);
    message[at.0..at.0 + at.1].copy_from_slice(&tag.as_ref()[..at.1]);
}

/// 받은 메시지의 서명을 확인한다(`auth` 자리를 0으로 두고 셈 — 고정 시간 비교).
pub fn verify(message: &[u8], at: (usize, usize), proto: SnmpAuthProtocol, key: &[u8]) -> bool {
    if at.1 != auth_len(proto) || at.0 + at.1 > message.len() {
        return false;
    }
    let mut zeroed = message.to_vec();
    let got = zeroed[at.0..at.0 + at.1].to_vec();
    zeroed[at.0..at.0 + at.1].fill(0);
    let want = hmac::sign(&hmac::Key::new(hmac_alg(proto), key), &zeroed);
    // 고정 시간 비교
    want.as_ref()[..at.1]
        .iter()
        .zip(&got)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// 서명할 자리를 찾는다(방금 만든 메시지 — 0으로 채운 auth 칸)
pub fn auth_position(message: &[u8]) -> Result<(usize, usize), SnmpError> {
    Ok(decode_v3(message)?.auth_at)
}

// ---------------------------------------------------------------------------------------------------------------------
// 클라이언트

/// 자격 증명
#[derive(Clone)]
pub enum Credentials {
    V3 {
        user: String,
        auth: SnmpAuthProtocol,
        auth_password: String,
        priv_password: String,
    },
    V2c {
        community: String,
    },
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credentials::V3 { user, auth, .. } => f
                .debug_struct("V3")
                .field("user", user)
                .field("auth", auth)
                .finish_non_exhaustive(),
            Credentials::V2c { .. } => f.write_str("V2c"),
        }
    }
}

/// 찾은 엔진과 지역화한 키
struct Engine {
    id: Vec<u8>,
    boots: i64,
    time: i64,
    at: Instant,
    auth_key: Vec<u8>,
    priv_key: Vec<u8>,
}

/// PDU 하나로 가는 SNMP 클라이언트. 엔진 id·boots·time과 지역화 키를 기억한다(회차마다 찾지 않음).
pub struct SnmpClient {
    host: String,
    port: u16,
    credentials: Credentials,
    /// Ku(비밀번호 → 키, 엔진과 상관없음) — 1 MiB 해시를 한 번만
    ku: Option<(Vec<u8>, Vec<u8>)>,
    engine: Option<Engine>,
    timeout: Duration,
}

impl std::fmt::Debug for SnmpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnmpClient")
            .field("port", &self.port)
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

fn random_i32() -> Result<i32, SnmpError> {
    let mut b = [0u8; 4];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| err("no random numbers"))?;
    Ok((u32::from_be_bytes(b) & 0x7fff_ffff) as i32)
}

impl SnmpClient {
    pub fn new(host: &str, port: u16, credentials: Credentials) -> Self {
        Self {
            host: host.to_string(),
            port,
            credentials,
            ku: None,
            engine: None,
            timeout: REQUEST_TIMEOUT,
        }
    }

    /// 시험이 기다림을 줄인다.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn exchange(&self, message: &[u8]) -> Result<Vec<u8>, SnmpError> {
        let target = tokio::net::lookup_host((self.host.as_str(), self.port))
            .await
            .map_err(|_| err("cannot resolve the PDU address"))?
            .next()
            .ok_or_else(|| err("cannot resolve the PDU address"))?;
        let bind = if target.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(bind)
            .await
            .map_err(|_| err("cannot open a UDP socket"))?;
        socket
            .connect(target)
            .await
            .map_err(|_| err("cannot reach the PDU"))?;
        let mut buf = vec![0u8; MAX_MESSAGE];
        socket
            .send(message)
            .await
            .map_err(|_| err("cannot reach the PDU"))?;
        match tokio::time::timeout(self.timeout, socket.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                buf.truncate(n);
                Ok(buf)
            }
            Ok(Err(_)) => Err(err("cannot reach the PDU")),
            Err(_) => Err(err("timed out")),
        }
    }

    /// 요청 PDU 하나를 보내고 답 PDU를 받는다(시간 넘김이면 두 번 더).
    pub async fn request(&mut self, mut pdu: Pdu) -> Result<Pdu, SnmpError> {
        let mut last = err("timed out");
        for _ in 0..=RETRIES {
            pdu.request_id = random_i32()?;
            let got = match &self.credentials {
                Credentials::V2c { .. } => self.request_v2c(&pdu).await,
                Credentials::V3 { .. } => self.request_v3(&pdu).await,
            };
            match got {
                Err(e) if e.0 == "timed out" => last = e,
                other => return other,
            }
        }
        Err(last)
    }

    async fn request_v2c(&self, pdu: &Pdu) -> Result<Pdu, SnmpError> {
        let Credentials::V2c { community } = &self.credentials else {
            unreachable!()
        };
        let mut body = integer(1);
        body.extend(octets(community.as_bytes()));
        body.extend(encode_pdu(pdu));
        let reply = self.exchange(&tlv(SEQUENCE, &body)).await?;
        let mut outer = Reader::new(&reply);
        let mut r = Reader::new(outer.expect(SEQUENCE)?);
        if r.integer()? != 1 {
            return Err(err("not an SNMP v2c reply"));
        }
        if r.octets()? != community.as_bytes() {
            return Err(err("the reply has another community"));
        }
        let (tag, content) = r.tlv()?;
        let got = decode_pdu(tag, content)?;
        if tag != RESPONSE || got.request_id != pdu.request_id {
            return Err(err("unexpected SNMP reply"));
        }
        Ok(got)
    }

    /// 엔진 찾기: 빈 엔진 id·사용자의 GET → Report(usmStatsUnknownEngineIDs)의 엔진 id·boots·time
    async fn discover(&mut self) -> Result<(), SnmpError> {
        let Credentials::V3 {
            auth,
            auth_password,
            priv_password,
            ..
        } = &self.credentials
        else {
            unreachable!()
        };
        let probe = Pdu {
            kind: GET,
            request_id: random_i32()?,
            error_status: 0,
            error_index: 0,
            varbinds: Vec::new(),
        };
        let msg_id = random_i32()?;
        let message = encode_v3(
            msg_id,
            MSG_FLAG_REPORTABLE,
            &UsmParams::default(),
            &encode_scoped(b"", &probe),
            false,
        );
        let reply = self.exchange(&message).await?;
        let m = decode_v3(&reply)?;
        if m.msg_id != msg_id || m.usm.engine_id.is_empty() || m.usm.engine_id.len() > 32 {
            return Err(err("the PDU did not report its SNMP engine"));
        }
        let (auth, auth_password, priv_password) =
            (*auth, auth_password.clone(), priv_password.clone());
        if self.ku.is_none() {
            // 1 MiB 해시 둘 — 블로킹 스레드에서
            let ku = tokio::task::spawn_blocking(move || {
                (
                    password_to_key(auth, auth_password.as_bytes()),
                    password_to_key(auth, priv_password.as_bytes()),
                )
            })
            .await
            .map_err(|_| err("cannot derive the SNMP keys"))?;
            self.ku = Some(ku);
        }
        let (ku_auth, ku_priv) = self.ku.as_ref().expect("set above");
        self.engine = Some(Engine {
            auth_key: localize(auth, ku_auth, &m.usm.engine_id),
            priv_key: localize(auth, ku_priv, &m.usm.engine_id),
            id: m.usm.engine_id,
            boots: m.usm.boots,
            time: m.usm.time,
            at: Instant::now(),
        });
        Ok(())
    }

    async fn request_v3(&mut self, pdu: &Pdu) -> Result<Pdu, SnmpError> {
        if self.engine.is_none() {
            self.discover().await?;
        }
        match self.request_v3_once(pdu).await {
            // 엔진이 다시 켜졌거나 시계가 어긋남 — 시각을 고쳐(또는 다시 찾아) 한 번 더
            Err(e) if e.0 == "not in time window" => self.request_v3_once(pdu).await,
            Err(e) if e.0 == "unknown engine" => {
                self.engine = None;
                self.discover().await?;
                self.request_v3_once(pdu).await
            }
            other => other,
        }
    }

    async fn request_v3_once(&mut self, pdu: &Pdu) -> Result<Pdu, SnmpError> {
        let Credentials::V3 { user, auth, .. } = &self.credentials else {
            unreachable!()
        };
        let (user, auth) = (user.clone(), *auth);
        let engine = self.engine.as_ref().ok_or_else(|| err("no SNMP engine"))?;
        let elapsed = i64::try_from(engine.at.elapsed().as_secs()).unwrap_or(0);
        let time = engine.time.saturating_add(elapsed).min(i64::from(i32::MAX));
        let mut salt = [0u8; 8];
        ring::rand::SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| err("no random numbers"))?;
        let scoped = encode_scoped(&engine.id, pdu);
        let encrypted = aes_cfb(
            &engine.priv_key,
            aes_iv(engine.boots, time, &salt),
            &scoped,
            true,
        );
        let usm = UsmParams {
            engine_id: engine.id.clone(),
            boots: engine.boots,
            time,
            user: user.into_bytes(),
            auth: vec![0; auth_len(auth)],
            privacy: salt.to_vec(),
        };
        let msg_id = random_i32()?;
        let mut message = encode_v3(
            msg_id,
            MSG_FLAG_AUTH | MSG_FLAG_PRIV | MSG_FLAG_REPORTABLE,
            &usm,
            &encrypted,
            true,
        );
        let at = auth_position(&message)?;
        sign(&mut message, at, auth, &engine.auth_key);
        let reply = self.exchange(&message).await?;
        let m = decode_v3(&reply)?;
        if m.msg_id != msg_id {
            return Err(err("unexpected SNMP reply"));
        }
        let engine = self.engine.as_mut().expect("checked above");
        // 인증되지 않은 Report(알 수 없는 사용자·잘못된 다이제스트 등)는 PDU가 우리를 거절한 것 — 이유만 쓴다.
        if m.flags & MSG_FLAG_AUTH == 0 {
            let (_, report) = decode_scoped(m.data)?;
            let reason = report
                .varbinds
                .first()
                .map_or("the PDU rejected the request", |(o, _)| report_reason(o));
            return Err(err(reason));
        }
        if m.usm.engine_id != engine.id || !verify(&reply, m.auth_at, auth, &engine.auth_key) {
            return Err(err("the reply failed SNMP authentication"));
        }
        // 인증된 답의 boots·time을 믿는다(시계 맞춤).
        engine.boots = m.usm.boots;
        engine.time = m.usm.time;
        engine.at = Instant::now();
        let scoped = if m.flags & MSG_FLAG_PRIV != 0 {
            let salt: [u8; 8] = m
                .usm
                .privacy
                .as_slice()
                .try_into()
                .map_err(|_| err("malformed SNMP privacy parameters"))?;
            aes_cfb(
                &engine.priv_key,
                aes_iv(m.usm.boots, m.usm.time, &salt),
                m.data,
                false,
            )
        } else {
            m.data.to_vec()
        };
        let (_, got) = decode_scoped(&scoped).map_err(|_| err("decryption failed"))?;
        if got.kind == REPORT {
            let reason = got
                .varbinds
                .first()
                .map_or("the PDU rejected the request", |(o, _)| report_reason(o));
            return Err(err(reason));
        }
        if got.kind != RESPONSE || got.request_id != pdu.request_id {
            return Err(err("unexpected SNMP reply"));
        }
        Ok(got)
    }

    /// 값 여럿을 한 번에 읽는다(없는 것은 `NoSuchObject`·`NoSuchInstance`).
    pub async fn get(&mut self, oids: &[Oid]) -> Result<Vec<(Oid, Value)>, SnmpError> {
        let pdu = Pdu {
            kind: GET,
            request_id: 0,
            error_status: 0,
            error_index: 0,
            varbinds: oids.iter().map(|o| (o.clone(), Value::Null)).collect(),
        };
        let got = self.request(pdu).await?;
        if got.error_status != 0 {
            return Err(err(format!(
                "the PDU answered {}",
                error_status_name(got.error_status)
            )));
        }
        Ok(got.varbinds)
    }

    /// 열 여럿을 GETBULK로 함께 걷는다. 열마다 (열 아래 꼬리 OID, 값)을 돌려준다.
    pub async fn walk(&mut self, columns: &[Oid]) -> Result<Vec<Vec<(Oid, Value)>>, SnmpError> {
        let mut rows: Vec<Vec<(Oid, Value)>> = vec![Vec::new(); columns.len()];
        let mut cursor: Vec<Option<Oid>> = columns.iter().cloned().map(Some).collect();
        for _ in 0..MAX_WALK_REQUESTS {
            let active: Vec<usize> = (0..columns.len())
                .filter(|i| cursor[*i].is_some())
                .collect();
            if active.is_empty() {
                return Ok(rows);
            }
            let reps = (MAX_REPETITIONS / active.len() as i64).max(4);
            let pdu = Pdu {
                kind: GET_BULK,
                request_id: 0,
                error_status: 0,
                error_index: reps,
                varbinds: active
                    .iter()
                    .map(|i| (cursor[*i].clone().expect("active"), Value::Null))
                    .collect(),
            };
            let got = self.request(pdu).await?;
            if got.error_status != 0 {
                return Err(err(format!(
                    "the PDU answered {}",
                    error_status_name(got.error_status)
                )));
            }
            if got.varbinds.is_empty() {
                return Ok(rows);
            }
            let mut moved = false;
            for (n, (o, v)) in got.varbinds.into_iter().enumerate() {
                let i = active[n % active.len()];
                let Some(at) = cursor[i].as_ref() else {
                    continue;
                };
                let col = &columns[i];
                let inside = o.len() > col.len() && o.starts_with(col);
                if !inside || v == Value::EndOfMibView || o <= *at {
                    cursor[i] = None;
                    continue;
                }
                moved = true;
                rows[i].push((o[col.len()..].to_vec(), v));
                if rows[i].len() >= MAX_ROWS {
                    cursor[i] = None;
                } else {
                    cursor[i] = Some(o);
                }
            }
            if !moved {
                return Ok(rows);
            }
        }
        Err(err("the SNMP table is too large"))
    }

    /// 값 하나를 쓴다.
    pub async fn set(&mut self, o: &[u32], value: Value) -> Result<(), SnmpError> {
        let pdu = Pdu {
            kind: SET,
            request_id: 0,
            error_status: 0,
            error_index: 0,
            varbinds: vec![(o.to_vec(), value)],
        };
        let got = self.request(pdu).await?;
        if got.error_status != 0 {
            return Err(err(format!(
                "the PDU refused the write ({})",
                error_status_name(got.error_status)
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 3414 A.3.2: "maplesyrup", 엔진 id 000000000000000000000002, SHA-1
    #[test]
    fn localizes_keys_like_rfc_3414() {
        let ku = password_to_key(SnmpAuthProtocol::Sha1, b"maplesyrup");
        assert_eq!(hex::encode(&ku), "9fb5cc0381497b3793528939ff788d5d79145211");
        let engine = hex::decode("000000000000000000000002").unwrap();
        let kul = localize(SnmpAuthProtocol::Sha1, &ku, &engine);
        assert_eq!(hex::encode(kul), "6695febc9288e36282235fc7151f128497b38f3f");
        // SHA-2도 같은 길(길이만 다르다)
        assert_eq!(
            password_to_key(SnmpAuthProtocol::Sha256, b"maplesyrup").len(),
            32
        );
        assert_eq!(
            password_to_key(SnmpAuthProtocol::Sha512, b"maplesyrup").len(),
            64
        );
    }

    #[test]
    fn ber_round_trips() {
        for v in [
            0i64,
            1,
            127,
            128,
            255,
            256,
            -1,
            -128,
            -129,
            i64::from(i32::MAX),
            i64::MIN,
        ] {
            let b = integer(v);
            assert_eq!(Reader::new(&b).integer().unwrap(), v, "{v}");
        }
        assert_eq!(integer(128), [0x02, 0x02, 0x00, 0x80]);
        assert_eq!(integer(-1), [0x02, 0x01, 0xff]);
        let o = oid("1.3.6.1.4.1.318.1.1.26.9.4.3.1.7.24");
        let e = tlv(OBJECT_ID, &oid_bytes(&o));
        let mut r = Reader::new(&e);
        assert_eq!(decode_oid(r.expect(OBJECT_ID).unwrap()).unwrap(), o);
        assert_eq!(
            oid_bytes(&oid("1.3.6.1.2.1.1.2.0")),
            [0x2b, 6, 1, 2, 1, 1, 2, 0]
        );
        // 긴 길이
        let long = octets(&[7u8; 300]);
        assert_eq!(&long[..4], &[0x04, 0x82, 0x01, 0x2c]);
        assert_eq!(Reader::new(&long).octets().unwrap().len(), 300);
        let pdu = Pdu {
            kind: RESPONSE,
            request_id: 42,
            error_status: 0,
            error_index: 0,
            varbinds: vec![
                (
                    oid("1.3.6.1.2.1.1.1.0"),
                    Value::Str(b"APC Web/SNMP".to_vec()),
                ),
                (
                    oid("1.3.6.1.2.1.1.2.0"),
                    Value::Oid(oid("1.3.6.1.4.1.318.1.3.4.6")),
                ),
                (oid("1.3.6.1.4.1.1.1"), Value::Gauge32(u32::MAX)),
                (oid("1.3.6.1.4.1.1.2"), Value::Counter64(u64::MAX)),
                (oid("1.3.6.1.4.1.1.3"), Value::EndOfMibView),
            ],
        };
        let b = encode_pdu(&pdu);
        let (tag, content) = Reader::new(&b).tlv().unwrap();
        assert_eq!(decode_pdu(tag, content).unwrap(), pdu);
    }

    #[test]
    fn rejects_malformed_input() {
        for bad in [
            &[][..],
            &[0x30],
            &[0x30, 0x05, 0x02],
            &[0x30, 0x85, 0, 0, 0, 0, 1],
            &[0x30, 0x84, 0xff, 0xff, 0xff, 0xff],
        ] {
            assert!(decode_v3(bad).is_err(), "{bad:?}");
        }
        assert!(decode_oid(&[0x81]).is_err());
        assert!(decode_int(&[]).is_err());
    }

    #[test]
    fn aes_cfb_round_trips_and_matches_a_known_block() {
        let key = [0x2bu8; 32];
        let iv = aes_iv(7, 1234, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let plain = b"scoped pdu bytes that span more than one AES block!".to_vec();
        let c = aes_cfb(&key, iv, &plain, true);
        assert_ne!(c, plain);
        assert_eq!(c.len(), plain.len());
        assert_eq!(aes_cfb(&key, iv, &c, false), plain);
        // NIST SP 800-38A F.3.13 CFB128-AES128 첫 블록
        let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
        let iv: [u8; 16] = hex::decode("000102030405060708090a0b0c0d0e0f")
            .unwrap()
            .try_into()
            .unwrap();
        let p = hex::decode("6bc1bee22e409f96e93d7e117393172a").unwrap();
        assert_eq!(
            hex::encode(aes_cfb(&key, iv, &p, true)),
            "3b3fd92eb72dad20333449f8e83cfb4a"
        );
    }

    #[test]
    fn signs_and_verifies_messages() {
        let usm = UsmParams {
            engine_id: b"engine".to_vec(),
            boots: 3,
            time: 99,
            user: b"orbi".to_vec(),
            auth: vec![0; 24],
            privacy: vec![9; 8],
        };
        let pdu = Pdu {
            kind: GET,
            request_id: 5,
            error_status: 0,
            error_index: 0,
            varbinds: vec![(oid("1.3.6.1.2.1.1.2.0"), Value::Null)],
        };
        let mut m = encode_v3(77, 0x07, &usm, &encode_scoped(b"engine", &pdu), true);
        let at = auth_position(&m).unwrap();
        assert_eq!(at.1, 24);
        let key = [5u8; 32];
        sign(&mut m, at, SnmpAuthProtocol::Sha256, &key);
        assert!(verify(&m, at, SnmpAuthProtocol::Sha256, &key));
        assert!(!verify(&m, at, SnmpAuthProtocol::Sha256, &[6u8; 32]));
        let last = m.len() - 1;
        m[last] ^= 1;
        assert!(!verify(&m, at, SnmpAuthProtocol::Sha256, &key));
        let d = decode_v3(&m).unwrap();
        assert_eq!((d.msg_id, d.usm.boots, d.usm.time), (77, 3, 99));
        assert_eq!(d.usm.user, b"orbi");
    }

    #[test]
    fn names_reports() {
        assert_eq!(
            report_reason(&oid("1.3.6.1.6.3.15.1.1.3.0")),
            "unknown user"
        );
        assert_eq!(
            report_reason(&oid("1.3.6.1.6.3.15.1.1.5.0")),
            "authentication failed (wrong digest)"
        );
        assert_eq!(error_status_name(17), "notWritable");
    }
}
