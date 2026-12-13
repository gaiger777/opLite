//! KMIP 클라이언트(계획 103-4, 설계 §3): KMIP 1.4의 작은 부분만 — TTLV 부호화([`ttlv`])와 동작 `Create`(AES-256 대칭 키)·
//! `Activate`·`Get`(Raw). 의존성을 더하지 않는다. 연결은 TLS 1.2 이상 + 클라이언트 인증서(rustls, ring)이고 서버는 공급자
//! 설정의 CA가 서명한 것만 믿는다. 주소는 앞부터 차례로 시도한다(연결·TLS 맺기에 실패할 때만 다음으로 — KMS가 답한 오류는
//! 그대로 돌려준다). 연결과 요청마다 10초 제한. 사용자 이름이 있으면 암호 없는 Username and Password 자격(KMIP 1.4 표 4 —
//! 암호는 선택)으로 보낸다.

use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::disk_key::{KEY_BYTES, Kek};
use orbivisor_types::key_provider::KmipConfig;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{PrivateKeyDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use zeroize::Zeroizing;

use ttlv::{Item, Value, tag};

/// KMIP 기본 포트
pub const DEFAULT_PORT: u16 = 5696;
/// 주소마다 연결(TCP·TLS) 제한, 요청마다 답 제한
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// 받는 메시지 한도
const MAX_MESSAGE: usize = 1 << 20;

/// TTLV(Tag-Type-Length-Value, KMIP 1.4 §9.1): 꼬리표 3바이트·형 1바이트·길이 4바이트(빅 엔디언), 값은 8바이트 경계까지 0으로
/// 채운다.
pub mod ttlv {
    /// 꼬리표(KMIP 1.4 §9.1.3.1 중 쓰는 것)
    pub mod tag {
        pub const ATTRIBUTE: u32 = 0x42_0008;
        pub const ATTRIBUTE_NAME: u32 = 0x42_000A;
        pub const ATTRIBUTE_VALUE: u32 = 0x42_000B;
        pub const AUTHENTICATION: u32 = 0x42_000C;
        pub const BATCH_COUNT: u32 = 0x42_000D;
        pub const BATCH_ITEM: u32 = 0x42_000F;
        pub const CREDENTIAL: u32 = 0x42_0023;
        pub const CREDENTIAL_TYPE: u32 = 0x42_0024;
        pub const CREDENTIAL_VALUE: u32 = 0x42_0025;
        pub const CRYPTOGRAPHIC_ALGORITHM: u32 = 0x42_0028;
        pub const CRYPTOGRAPHIC_LENGTH: u32 = 0x42_002A;
        pub const CRYPTOGRAPHIC_USAGE_MASK: u32 = 0x42_002C;
        pub const KEY: u32 = 0x42_003F;
        pub const KEY_BLOCK: u32 = 0x42_0040;
        pub const KEY_FORMAT_TYPE: u32 = 0x42_0042;
        pub const KEY_MATERIAL: u32 = 0x42_0043;
        pub const KEY_VALUE: u32 = 0x42_0045;
        pub const KEY_WRAPPING_DATA: u32 = 0x42_0046;
        pub const NAME: u32 = 0x42_0053;
        pub const NAME_TYPE: u32 = 0x42_0054;
        pub const NAME_VALUE: u32 = 0x42_0055;
        pub const OBJECT_TYPE: u32 = 0x42_0057;
        pub const OPERATION: u32 = 0x42_005C;
        pub const PROTOCOL_VERSION: u32 = 0x42_0069;
        pub const PROTOCOL_VERSION_MAJOR: u32 = 0x42_006A;
        pub const PROTOCOL_VERSION_MINOR: u32 = 0x42_006B;
        pub const REQUEST_HEADER: u32 = 0x42_0077;
        pub const REQUEST_MESSAGE: u32 = 0x42_0078;
        pub const REQUEST_PAYLOAD: u32 = 0x42_0079;
        pub const RESPONSE_HEADER: u32 = 0x42_007A;
        pub const RESPONSE_MESSAGE: u32 = 0x42_007B;
        pub const RESPONSE_PAYLOAD: u32 = 0x42_007C;
        pub const RESULT_MESSAGE: u32 = 0x42_007D;
        pub const RESULT_REASON: u32 = 0x42_007E;
        pub const RESULT_STATUS: u32 = 0x42_007F;
        pub const SYMMETRIC_KEY: u32 = 0x42_008F;
        pub const TEMPLATE_ATTRIBUTE: u32 = 0x42_0091;
        pub const TIME_STAMP: u32 = 0x42_0092;
        pub const UNIQUE_IDENTIFIER: u32 = 0x42_0094;
        pub const USERNAME: u32 = 0x42_0099;
    }

    /// 값. `BigInteger`는 날 바이트(8의 배수)로 둔다.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Value {
        Structure(Vec<Item>),
        Integer(i32),
        LongInteger(i64),
        BigInteger(Vec<u8>),
        Enumeration(u32),
        Boolean(bool),
        TextString(String),
        ByteString(Vec<u8>),
        /// 유닉스 초
        DateTime(i64),
        Interval(u32),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Item {
        pub tag: u32,
        pub value: Value,
    }

    #[derive(Debug, thiserror::Error, PartialEq, Eq)]
    #[error("TTLV at byte {at}: {what}")]
    pub struct DecodeError {
        pub at: usize,
        pub what: &'static str,
    }

    /// 구조 깊이 한도(답 하나에 이보다 깊은 것은 없다)
    const MAX_DEPTH: usize = 16;

    impl Item {
        pub fn new(tag: u32, value: Value) -> Item {
            Item { tag, value }
        }
        pub fn structure(tag: u32, items: Vec<Item>) -> Item {
            Item::new(tag, Value::Structure(items))
        }
        pub fn integer(tag: u32, v: i32) -> Item {
            Item::new(tag, Value::Integer(v))
        }
        pub fn enumeration(tag: u32, v: u32) -> Item {
            Item::new(tag, Value::Enumeration(v))
        }
        pub fn text(tag: u32, v: impl Into<String>) -> Item {
            Item::new(tag, Value::TextString(v.into()))
        }
        pub fn bytes(tag: u32, v: impl Into<Vec<u8>>) -> Item {
            Item::new(tag, Value::ByteString(v.into()))
        }

        /// 구조의 자식(구조가 아니면 빈 조각)
        pub fn children(&self) -> &[Item] {
            match &self.value {
                Value::Structure(items) => items,
                _ => &[],
            }
        }

        /// 꼬리표가 `tag`인 첫 자식
        pub fn child(&self, tag: u32) -> Option<&Item> {
            self.children().iter().find(|i| i.tag == tag)
        }

        pub fn as_enum(&self) -> Option<u32> {
            match self.value {
                Value::Enumeration(v) => Some(v),
                _ => None,
            }
        }

        pub fn as_text(&self) -> Option<&str> {
            match &self.value {
                Value::TextString(v) => Some(v),
                _ => None,
            }
        }

        pub fn as_bytes(&self) -> Option<&[u8]> {
            match &self.value {
                Value::ByteString(v) => Some(v),
                _ => None,
            }
        }

        /// 부호화(값을 8바이트 경계까지 채움)
        pub fn encode(&self) -> Vec<u8> {
            let mut out = Vec::new();
            self.encode_into(&mut out);
            out
        }

        fn encode_into(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&self.tag.to_be_bytes()[1..]);
            let (ty, body): (u8, Vec<u8>) = match &self.value {
                Value::Structure(items) => {
                    let mut b = Vec::new();
                    for i in items {
                        i.encode_into(&mut b);
                    }
                    (0x01, b)
                }
                Value::Integer(v) => (0x02, v.to_be_bytes().to_vec()),
                Value::LongInteger(v) => (0x03, v.to_be_bytes().to_vec()),
                Value::BigInteger(v) => (0x04, v.clone()),
                Value::Enumeration(v) => (0x05, v.to_be_bytes().to_vec()),
                Value::Boolean(v) => (0x06, u64::from(*v).to_be_bytes().to_vec()),
                Value::TextString(v) => (0x07, v.as_bytes().to_vec()),
                Value::ByteString(v) => (0x08, v.clone()),
                Value::DateTime(v) => (0x09, v.to_be_bytes().to_vec()),
                Value::Interval(v) => (0x0A, v.to_be_bytes().to_vec()),
            };
            out.push(ty);
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(&body);
            out.resize(out.len() + (8 - body.len() % 8) % 8, 0);
        }

        /// 꼭 하나인 항목을 푼다(뒤에 남는 바이트는 오류).
        pub fn decode(buf: &[u8]) -> Result<Item, DecodeError> {
            let (item, used) = decode_at(buf, 0, 0)?;
            if used != buf.len() {
                return Err(DecodeError {
                    at: used,
                    what: "trailing bytes",
                });
            }
            Ok(item)
        }
    }

    /// 머리(8바이트)에서 읽은 메시지 전체 길이(채움 포함)
    pub fn message_len(header: &[u8; 8]) -> usize {
        let len = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
        8 + len.div_ceil(8) * 8
    }

    fn decode_at(buf: &[u8], at: usize, depth: usize) -> Result<(Item, usize), DecodeError> {
        let err = |what| DecodeError { at, what };
        if depth > MAX_DEPTH {
            return Err(err("nested too deeply"));
        }
        let head = buf.get(at..at + 8).ok_or(err("truncated header"))?;
        let tag = u32::from_be_bytes([0, head[0], head[1], head[2]]);
        let ty = head[3];
        let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let body_at = at + 8;
        let body = buf
            .get(body_at..body_at.checked_add(len).ok_or(err("length overflow"))?)
            .ok_or(err("truncated value"))?;
        let padded = len.div_ceil(8) * 8;
        if buf.len() < body_at + padded {
            return Err(err("truncated padding"));
        }
        let fixed = |n: usize| -> Result<&[u8], DecodeError> {
            if len == n {
                Ok(body)
            } else {
                Err(err("wrong length"))
            }
        };
        let value = match ty {
            0x01 => {
                let mut items = Vec::new();
                let mut p = body_at;
                while p < body_at + len {
                    let (item, next) = decode_at(&buf[..body_at + len], p, depth + 1)?;
                    items.push(item);
                    p = next;
                }
                Value::Structure(items)
            }
            0x02 => Value::Integer(i32::from_be_bytes(fixed(4)?.try_into().unwrap())),
            0x03 => Value::LongInteger(i64::from_be_bytes(fixed(8)?.try_into().unwrap())),
            0x04 if len.is_multiple_of(8) => Value::BigInteger(body.to_vec()),
            0x05 => Value::Enumeration(u32::from_be_bytes(fixed(4)?.try_into().unwrap())),
            0x06 => match u64::from_be_bytes(fixed(8)?.try_into().unwrap()) {
                0 => Value::Boolean(false),
                1 => Value::Boolean(true),
                _ => return Err(err("bad boolean")),
            },
            0x07 => Value::TextString(
                String::from_utf8(body.to_vec()).map_err(|_| err("text is not UTF-8"))?,
            ),
            0x08 => Value::ByteString(body.to_vec()),
            0x09 => Value::DateTime(i64::from_be_bytes(fixed(8)?.try_into().unwrap())),
            0x0A => Value::Interval(u32::from_be_bytes(fixed(4)?.try_into().unwrap())),
            _ => return Err(err("unknown type")),
        };
        Ok((Item { tag, value }, body_at + padded))
    }
}

/// 동작 번호(KMIP 1.4 §9.1.3.2.27)
pub mod operation {
    pub const CREATE: u32 = 0x01;
    pub const GET: u32 = 0x0A;
    pub const ACTIVATE: u32 = 0x12;
}

const OBJECT_SYMMETRIC_KEY: u32 = 0x02;
const ALGORITHM_AES: u32 = 0x03;
/// Encrypt | Decrypt — KEK로 DEK를 노드에서 AES-GCM 감싸고 푼다.
const USAGE_ENCRYPT_DECRYPT: i32 = 0x04 | 0x08;
const NAME_UNINTERPRETED_TEXT: u32 = 0x01;
const KEY_FORMAT_RAW: u32 = 0x01;
const CREDENTIAL_USERNAME_PASSWORD: u32 = 0x01;
const RESULT_SUCCESS: u32 = 0x00;

#[derive(Debug, thiserror::Error)]
pub enum KmipError {
    /// 공급자 설정(PEM·주소)이 틀림
    #[error("kmip settings: {0}")]
    Config(String),
    /// 어느 주소에도 닿지 못함(연결·TLS·시간 초과)
    #[error("cannot reach the KMS: {0}")]
    Unreachable(String),
    /// KMS가 실패로 답함
    #[error("the KMS refused {operation}: {status} ({reason}){message}")]
    Failed {
        operation: &'static str,
        status: String,
        reason: String,
        message: String,
    },
    /// 답을 알아듣지 못함
    #[error("unexpected KMS reply: {0}")]
    Protocol(String),
}

fn op_name(op: u32) -> &'static str {
    match op {
        operation::CREATE => "Create",
        operation::GET => "Get",
        operation::ACTIVATE => "Activate",
        _ => "an operation",
    }
}

fn status_name(v: u32) -> String {
    match v {
        0x01 => "Operation Failed".into(),
        0x02 => "Operation Pending".into(),
        0x03 => "Operation Undone".into(),
        v => format!("status {v:#x}"),
    }
}

fn reason_name(v: Option<u32>) -> String {
    let Some(v) = v else {
        return "no reason".into();
    };
    match v {
        0x01 => "Item Not Found",
        0x02 => "Response Too Large",
        0x03 => "Authentication Not Successful",
        0x04 => "Invalid Message",
        0x05 => "Operation Not Supported",
        0x06 => "Missing Data",
        0x07 => "Invalid Field",
        0x08 => "Feature Not Supported",
        0x0A => "Cryptographic Failure",
        0x0B => "Illegal Operation",
        0x0C => "Permission Denied",
        0x0D => "Object Archived",
        0x10 => "Key Format Type Not Supported",
        0x100 => "General Failure",
        _ => return format!("reason {v:#x}"),
    }
    .into()
}

/// 요청 메시지(KMIP 1.4, 묶음 하나)
pub fn request(op: u32, payload: Vec<Item>, username: Option<&str>) -> Item {
    let mut header = vec![Item::structure(
        tag::PROTOCOL_VERSION,
        vec![
            Item::integer(tag::PROTOCOL_VERSION_MAJOR, 1),
            Item::integer(tag::PROTOCOL_VERSION_MINOR, 4),
        ],
    )];
    if let Some(user) = username {
        header.push(Item::structure(
            tag::AUTHENTICATION,
            vec![Item::structure(
                tag::CREDENTIAL,
                vec![
                    Item::enumeration(tag::CREDENTIAL_TYPE, CREDENTIAL_USERNAME_PASSWORD),
                    Item::structure(tag::CREDENTIAL_VALUE, vec![Item::text(tag::USERNAME, user)]),
                ],
            )],
        ));
    }
    header.push(Item::integer(tag::BATCH_COUNT, 1));
    Item::structure(
        tag::REQUEST_MESSAGE,
        vec![
            Item::structure(tag::REQUEST_HEADER, header),
            Item::structure(
                tag::BATCH_ITEM,
                vec![
                    Item::enumeration(tag::OPERATION, op),
                    Item::structure(tag::REQUEST_PAYLOAD, payload),
                ],
            ),
        ],
    )
}

fn attribute(name: &str, value: Value) -> Item {
    Item::structure(
        tag::ATTRIBUTE,
        vec![
            Item::text(tag::ATTRIBUTE_NAME, name),
            Item::new(tag::ATTRIBUTE_VALUE, value),
        ],
    )
}

/// `Create` 요청 본문: AES-256 대칭 키, 쓰임 Encrypt|Decrypt, 이름 `name`
pub fn create_payload(name: &str) -> Vec<Item> {
    vec![
        Item::enumeration(tag::OBJECT_TYPE, OBJECT_SYMMETRIC_KEY),
        Item::structure(
            tag::TEMPLATE_ATTRIBUTE,
            vec![
                attribute("Cryptographic Algorithm", Value::Enumeration(ALGORITHM_AES)),
                attribute("Cryptographic Length", Value::Integer(256)),
                attribute(
                    "Cryptographic Usage Mask",
                    Value::Integer(USAGE_ENCRYPT_DECRYPT),
                ),
                attribute(
                    "Name",
                    Value::Structure(vec![
                        Item::text(tag::NAME_VALUE, name),
                        Item::enumeration(tag::NAME_TYPE, NAME_UNINTERPRETED_TEXT),
                    ]),
                ),
            ],
        ),
    ]
}

/// `Activate` 요청 본문
pub fn activate_payload(key_id: &str) -> Vec<Item> {
    vec![Item::text(tag::UNIQUE_IDENTIFIER, key_id)]
}

/// `Get` 요청 본문(Raw 형식)
pub fn get_payload(key_id: &str) -> Vec<Item> {
    vec![
        Item::text(tag::UNIQUE_IDENTIFIER, key_id),
        Item::enumeration(tag::KEY_FORMAT_TYPE, KEY_FORMAT_RAW),
    ]
}

/// 답 메시지에서 묶음 항목의 본문을 꺼낸다. 실패 답은 상태·까닭·글을 담은 [`KmipError::Failed`]다.
pub fn response_payload(msg: &Item, op: u32) -> Result<Item, KmipError> {
    let bad = |what: &str| KmipError::Protocol(format!("{} reply: {what}", op_name(op)));
    if msg.tag != tag::RESPONSE_MESSAGE {
        return Err(bad("not a response message"));
    }
    let batch = msg
        .child(tag::BATCH_ITEM)
        .ok_or_else(|| bad("no batch item"))?;
    let status = batch
        .child(tag::RESULT_STATUS)
        .and_then(Item::as_enum)
        .ok_or_else(|| bad("no result status"))?;
    if status != RESULT_SUCCESS {
        return Err(KmipError::Failed {
            operation: op_name(op),
            status: status_name(status),
            reason: reason_name(batch.child(tag::RESULT_REASON).and_then(Item::as_enum)),
            message: batch
                .child(tag::RESULT_MESSAGE)
                .and_then(Item::as_text)
                .map(|m| format!(": {m}"))
                .unwrap_or_default(),
        });
    }
    if let Some(got) = batch.child(tag::OPERATION).and_then(Item::as_enum)
        && got != op
    {
        return Err(bad("answers another operation"));
    }
    batch
        .child(tag::RESPONSE_PAYLOAD)
        .cloned()
        .ok_or_else(|| bad("no payload"))
}

/// 답 본문의 고유 식별자
fn unique_id(payload: &Item, op: u32) -> Result<String, KmipError> {
    payload
        .child(tag::UNIQUE_IDENTIFIER)
        .and_then(Item::as_text)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| KmipError::Protocol(format!("{} reply: no unique identifier", op_name(op))))
}

/// `Get` 답 본문의 키(Symmetric Key › Key Block › Key Value › Key Material — 바이트, 또는 Transparent 형식의 Key)
pub fn key_from_get(payload: &Item) -> Result<Kek, KmipError> {
    let bad = |what: &str| KmipError::Protocol(format!("Get reply: {what}"));
    let block = payload
        .child(tag::SYMMETRIC_KEY)
        .and_then(|k| k.child(tag::KEY_BLOCK))
        .ok_or_else(|| bad("not a symmetric key"))?;
    let value = block
        .child(tag::KEY_VALUE)
        .ok_or_else(|| bad("no key value"))?;
    if block.child(tag::KEY_WRAPPING_DATA).is_some() || value.as_bytes().is_some() {
        return Err(bad("the key is wrapped"));
    }
    let material = value
        .child(tag::KEY_MATERIAL)
        .ok_or_else(|| bad("no key material"))?;
    let bytes = material
        .as_bytes()
        .or_else(|| material.child(tag::KEY).and_then(Item::as_bytes))
        .ok_or_else(|| bad("key material is not bytes"))?;
    let arr: [u8; KEY_BYTES] = bytes
        .try_into()
        .map_err(|_| bad(&format!("the key is {} bytes, not 32", bytes.len())))?;
    Ok(Kek::from_bytes(arr))
}

/// `host:port`·`host`·`[v6]:port`·`v6` → (호스트, 포트). 포트가 없으면 5696.
fn split_address(addr: &str) -> Result<(String, u16), KmipError> {
    let bad = || KmipError::Config(format!("address {addr:?} is not host:port"));
    let (host, port) = if let Some(rest) = addr.strip_prefix('[') {
        let (h, tail) = rest.split_once(']').ok_or_else(bad)?;
        match tail {
            "" => (h, None),
            t => (h, Some(t.strip_prefix(':').ok_or_else(bad)?)),
        }
    } else {
        match addr.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h, Some(p)),
            _ => (addr, None),
        }
    };
    if host.is_empty() {
        return Err(bad());
    }
    let port = match port {
        Some(p) => p.parse().map_err(|_| bad())?,
        None => DEFAULT_PORT,
    };
    Ok((host.to_string(), port))
}

/// KMIP 서버 연결 설정(주소들·TLS)
pub struct Client {
    tls: Arc<ClientConfig>,
    addresses: Vec<(String, u16)>,
    username: Option<String>,
    timeout: Duration,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("addresses", &self.addresses)
            .field("username", &self.username)
            .finish()
    }
}

impl Client {
    /// 설정을 확인한다(주소 하나 이상, CA·클라이언트 인증서·키 PEM). 연결은 하지 않는다.
    pub fn new(cfg: &KmipConfig) -> Result<Client, KmipError> {
        if cfg.addresses.is_empty() {
            return Err(KmipError::Config("give at least one address".into()));
        }
        let addresses = cfg
            .addresses
            .iter()
            .map(|a| split_address(a))
            .collect::<Result<Vec<_>, _>>()?;
        let mut roots = RootCertStore::empty();
        for cert in orbivisor_peer::pki::certs(&cfg.ca_pem)
            .map_err(|e| KmipError::Config(format!("ca_pem: {e}")))?
        {
            roots
                .add(cert)
                .map_err(|e| KmipError::Config(format!("ca_pem: {e}")))?;
        }
        let chain = orbivisor_peer::pki::certs(&cfg.client_cert_pem)
            .map_err(|e| KmipError::Config(format!("client_cert_pem: {e}")))?;
        if cfg.client_key.is_empty() {
            return Err(KmipError::Config("client_key is empty".into()));
        }
        let key = PrivateKeyDer::from_pem_slice(cfg.client_key.expose().as_bytes())
            .map_err(|e| KmipError::Config(format!("client_key: {e}")))?;
        let tls =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|e| KmipError::Config(e.to_string()))?
                .with_root_certificates(roots)
                .with_client_auth_cert(chain, key)
                .map_err(|e| KmipError::Config(format!("client certificate and key: {e}")))?;
        Ok(Client {
            tls: Arc::new(tls),
            addresses,
            username: cfg.username.clone().filter(|u| !u.is_empty()),
            timeout: TIMEOUT,
        })
    }

    /// 제한 시간을 바꾼다(시험).
    pub fn with_timeout(mut self, timeout: Duration) -> Client {
        self.timeout = timeout;
        self
    }

    /// 새 KEK: `Create`(이름 `name`) → `Activate` → `Get`. 돌려주는 것은 (KMIP 고유 식별자, 키)다.
    pub async fn create_key(&self, name: &str) -> Result<(String, Kek), KmipError> {
        let mut s = self.connect().await?;
        let created = s.call(operation::CREATE, create_payload(name)).await?;
        let key_id = unique_id(&created, operation::CREATE)?;
        s.call(operation::ACTIVATE, activate_payload(&key_id))
            .await?;
        let got = s.call(operation::GET, get_payload(&key_id)).await?;
        Ok((key_id, key_from_get(&got)?))
    }

    /// KMIP 키 `key_id`를 받는다.
    pub async fn get_key(&self, key_id: &str) -> Result<Kek, KmipError> {
        let mut s = self.connect().await?;
        let got = s.call(operation::GET, get_payload(key_id)).await?;
        key_from_get(&got)
    }

    /// 주소를 차례로 TCP·TLS 맺기까지 해 본다.
    async fn connect(&self) -> Result<Session<'_>, KmipError> {
        let connector = TlsConnector::from(self.tls.clone());
        let mut errors = Vec::new();
        for (host, port) in &self.addresses {
            let name = match ServerName::try_from(host.clone()) {
                Ok(n) => n,
                Err(e) => {
                    errors.push(format!("{host}:{port}: {e}"));
                    continue;
                }
            };
            let attempt = async {
                let tcp = TcpStream::connect((host.as_str(), *port)).await?;
                connector.connect(name, tcp).await
            };
            match tokio::time::timeout(self.timeout, attempt).await {
                Ok(Ok(stream)) => {
                    return Ok(Session {
                        stream,
                        client: self,
                        peer: format!("{host}:{port}"),
                    });
                }
                Ok(Err(e)) => errors.push(format!("{host}:{port}: {e}")),
                Err(_) => errors.push(format!("{host}:{port}: timed out")),
            }
        }
        Err(KmipError::Unreachable(errors.join("; ")))
    }
}

struct Session<'a> {
    stream: TlsStream<TcpStream>,
    client: &'a Client,
    peer: String,
}

impl Session<'_> {
    /// 요청 하나를 보내고 답 본문을 받는다.
    async fn call(&mut self, op: u32, payload: Vec<Item>) -> Result<Item, KmipError> {
        let msg = request(op, payload, self.client.username.as_deref()).encode();
        let reply = tokio::time::timeout(self.client.timeout, async {
            self.stream.write_all(&msg).await?;
            self.stream.flush().await?;
            read_message(&mut self.stream).await
        })
        .await
        .map_err(|_| KmipError::Unreachable(format!("{}: {} timed out", self.peer, op_name(op))))?
        .map_err(|e| KmipError::Unreachable(format!("{}: {}: {e}", self.peer, op_name(op))))?;
        let item = Item::decode(&reply).map_err(|e| KmipError::Protocol(e.to_string()))?;
        response_payload(&item, op)
    }
}

/// TTLV 메시지 하나를 읽는다(머리의 길이만큼, 1 MiB까지). 키가 든 답이라 버릴 때 지운다.
pub async fn read_message<R: AsyncReadExt + Unpin>(
    r: &mut R,
) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header).await?;
    let len = ttlv::message_len(&header);
    if len > MAX_MESSAGE || header[3] != 0x01 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "not a KMIP message",
        ));
    }
    let mut buf = Zeroizing::new(vec![0u8; len]);
    buf[..8].copy_from_slice(&header);
    r.read_exact(&mut buf[8..]).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '|')
            .collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// KMIP 1.4 §9.1.2의 부호화 예문(꼬리표 0x420020) — 바이트까지 같고 되풀 수 있다.
    #[test]
    fn spec_examples_encode_byte_exactly() {
        let t = 0x42_0020;
        let cases = [
            (
                Item::integer(t, 8),
                "42 00 20 | 02 | 00 00 00 04 | 00 00 00 08 00 00 00 00",
            ),
            (
                Item::new(t, Value::LongInteger(123_456_789_000_000_000)),
                "42 00 20 | 03 | 00 00 00 08 | 01 B6 9B 4B A5 74 92 00",
            ),
            (
                Item::new(
                    t,
                    Value::BigInteger(hex("00 00 00 00 03 FD 35 EB 6B C2 DF 46 18 08 00 00")),
                ),
                "42 00 20 | 04 | 00 00 00 10 | 00 00 00 00 03 FD 35 EB 6B C2 DF 46 18 08 00 00",
            ),
            (
                Item::enumeration(t, 255),
                "42 00 20 | 05 | 00 00 00 04 | 00 00 00 FF 00 00 00 00",
            ),
            (
                Item::new(t, Value::Boolean(true)),
                "42 00 20 | 06 | 00 00 00 08 | 00 00 00 00 00 00 00 01",
            ),
            (
                Item::text(t, "Hello World"),
                "42 00 20 | 07 | 00 00 00 0B | 48 65 6C 6C 6F 20 57 6F 72 6C 64 00 00 00 00 00",
            ),
            (
                Item::bytes(t, [1u8, 2, 3]),
                "42 00 20 | 08 | 00 00 00 03 | 01 02 03 00 00 00 00 00",
            ),
            (
                // Friday, March 14, 2008, 11:56:40 GMT
                Item::new(t, Value::DateTime(0x47DA_67F8)),
                "42 00 20 | 09 | 00 00 00 08 | 00 00 00 00 47 DA 67 F8",
            ),
            (
                // 10 days
                Item::new(t, Value::Interval(864_000)),
                "42 00 20 | 0A | 00 00 00 04 | 00 0D 2F 00 00 00 00 00",
            ),
            (
                Item::structure(
                    t,
                    vec![
                        Item::enumeration(0x42_0004, 254),
                        Item::integer(0x42_0005, 255),
                    ],
                ),
                "42 00 20 | 01 | 00 00 00 20 | 42 00 04 | 05 | 00 00 00 04 | 00 00 00 FE 00 00 00 00 \
                 | 42 00 05 | 02 | 00 00 00 04 | 00 00 00 FF 00 00 00 00",
            ),
        ];
        for (item, want) in cases {
            let bytes = item.encode();
            assert_eq!(bytes, hex(want), "{item:?}");
            assert_eq!(Item::decode(&bytes).unwrap(), item);
        }
    }

    #[test]
    fn malformed_input_is_refused() {
        let good = Item::text(0x42_0020, "Hello World").encode();
        assert!(Item::decode(&good[..good.len() - 1]).is_err(), "padding");
        assert!(Item::decode(&good[..7]).is_err(), "header");
        let mut extra = good.clone();
        extra.extend_from_slice(&[0; 8]);
        assert_eq!(Item::decode(&extra).unwrap_err().what, "trailing bytes");
        // 정수 길이가 4가 아니면 오류
        let bad = hex("42 00 20 | 02 | 00 00 00 08 | 00 00 00 08 00 00 00 00");
        assert_eq!(Item::decode(&bad).unwrap_err().what, "wrong length");
        // 모르는 형
        let bad = hex("42 00 20 | 0F | 00 00 00 00");
        assert_eq!(Item::decode(&bad).unwrap_err().what, "unknown type");
        // 구조 길이가 자식 밖으로 넘음
        let bad = hex(
            "42 00 20 | 01 | 00 00 00 08 | 42 00 04 | 05 | 00 00 00 04 | 00 00 00 FE 00 00 00 00",
        );
        assert!(Item::decode(&bad).is_err());
        // 너무 깊은 구조
        let mut deep = Item::integer(0x42_0020, 1);
        for _ in 0..20 {
            deep = Item::structure(0x42_0020, vec![deep]);
        }
        assert_eq!(
            Item::decode(&deep.encode()).unwrap_err().what,
            "nested too deeply"
        );
    }

    #[test]
    fn requests_carry_version_1_4_and_one_batch_item() {
        let msg = request(operation::GET, get_payload("uid-1"), None);
        let bytes = msg.encode();
        assert_eq!(bytes.len() % 8, 0);
        let back = Item::decode(&bytes).unwrap();
        assert_eq!(back, msg);
        let header = back.child(tag::REQUEST_HEADER).unwrap();
        let version = header.child(tag::PROTOCOL_VERSION).unwrap();
        assert_eq!(
            version.child(tag::PROTOCOL_VERSION_MINOR).unwrap().value,
            Value::Integer(4)
        );
        assert_eq!(
            header.child(tag::BATCH_COUNT).unwrap().value,
            Value::Integer(1)
        );
        assert!(header.child(tag::AUTHENTICATION).is_none());
        let batch = back.child(tag::BATCH_ITEM).unwrap();
        assert_eq!(
            batch.child(tag::OPERATION).unwrap().as_enum(),
            Some(operation::GET)
        );
        let payload = batch.child(tag::REQUEST_PAYLOAD).unwrap();
        assert_eq!(
            payload.child(tag::UNIQUE_IDENTIFIER).unwrap().as_text(),
            Some("uid-1")
        );
        assert_eq!(
            payload.child(tag::KEY_FORMAT_TYPE).unwrap().as_enum(),
            Some(KEY_FORMAT_RAW)
        );
        // 사용자 이름은 암호 없는 자격으로
        let msg = request(operation::CREATE, create_payload("n"), Some("ops"));
        let cred = msg
            .child(tag::REQUEST_HEADER)
            .and_then(|h| h.child(tag::AUTHENTICATION))
            .and_then(|a| a.child(tag::CREDENTIAL))
            .unwrap();
        assert_eq!(cred.child(tag::CREDENTIAL_TYPE).unwrap().as_enum(), Some(1));
        let value = cred.child(tag::CREDENTIAL_VALUE).unwrap();
        assert_eq!(value.children().len(), 1);
        assert_eq!(value.child(tag::USERNAME).unwrap().as_text(), Some("ops"));
    }

    fn reply(op: u32, status: u32, rest: Vec<Item>) -> Item {
        let mut batch = vec![
            Item::enumeration(tag::OPERATION, op),
            Item::enumeration(tag::RESULT_STATUS, status),
        ];
        batch.extend(rest);
        Item::structure(
            tag::RESPONSE_MESSAGE,
            vec![
                Item::structure(
                    tag::RESPONSE_HEADER,
                    vec![
                        Item::new(tag::TIME_STAMP, Value::DateTime(0x47DA_67F8)),
                        Item::integer(tag::BATCH_COUNT, 1),
                    ],
                ),
                Item::structure(tag::BATCH_ITEM, batch),
            ],
        )
    }

    #[test]
    fn replies_give_the_payload_or_a_readable_failure() {
        let key = [7u8; 32];
        let get = reply(
            operation::GET,
            0,
            vec![Item::structure(
                tag::RESPONSE_PAYLOAD,
                vec![
                    Item::enumeration(tag::OBJECT_TYPE, OBJECT_SYMMETRIC_KEY),
                    Item::text(tag::UNIQUE_IDENTIFIER, "uid-1"),
                    Item::structure(
                        tag::SYMMETRIC_KEY,
                        vec![Item::structure(
                            tag::KEY_BLOCK,
                            vec![
                                Item::enumeration(tag::KEY_FORMAT_TYPE, KEY_FORMAT_RAW),
                                Item::structure(
                                    tag::KEY_VALUE,
                                    vec![Item::bytes(tag::KEY_MATERIAL, key)],
                                ),
                                Item::enumeration(tag::CRYPTOGRAPHIC_ALGORITHM, ALGORITHM_AES),
                                Item::integer(tag::CRYPTOGRAPHIC_LENGTH, 256),
                            ],
                        )],
                    ),
                ],
            )],
        );
        let round = Item::decode(&get.encode()).unwrap();
        let payload = response_payload(&round, operation::GET).unwrap();
        assert_eq!(key_from_get(&payload).unwrap(), Kek::from_bytes(key));
        // 다른 동작의 답
        assert!(matches!(
            response_payload(&round, operation::CREATE),
            Err(KmipError::Protocol(_))
        ));

        let failed = reply(
            operation::GET,
            1,
            vec![
                Item::enumeration(tag::RESULT_REASON, 0x01),
                Item::text(tag::RESULT_MESSAGE, "no such object"),
            ],
        );
        let e = response_payload(&failed, operation::GET).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the KMS refused Get: Operation Failed (Item Not Found): no such object"
        );

        // 짧은 키·감싼 키는 받지 않는다.
        let short = Item::structure(
            tag::RESPONSE_PAYLOAD,
            vec![Item::structure(
                tag::SYMMETRIC_KEY,
                vec![Item::structure(
                    tag::KEY_BLOCK,
                    vec![Item::structure(
                        tag::KEY_VALUE,
                        vec![Item::bytes(tag::KEY_MATERIAL, [1u8; 16])],
                    )],
                )],
            )],
        );
        assert!(
            key_from_get(&short)
                .unwrap_err()
                .to_string()
                .contains("16 bytes")
        );
        let wrapped = Item::structure(
            tag::RESPONSE_PAYLOAD,
            vec![Item::structure(
                tag::SYMMETRIC_KEY,
                vec![Item::structure(
                    tag::KEY_BLOCK,
                    vec![Item::bytes(tag::KEY_VALUE, [1u8; 40])],
                )],
            )],
        );
        assert!(
            key_from_get(&wrapped)
                .unwrap_err()
                .to_string()
                .contains("wrapped")
        );
    }

    #[test]
    fn addresses_default_to_port_5696() {
        assert_eq!(split_address("kms").unwrap(), ("kms".into(), 5696));
        assert_eq!(split_address("kms:7000").unwrap(), ("kms".into(), 7000));
        assert_eq!(split_address("[::1]:7000").unwrap(), ("::1".into(), 7000));
        assert_eq!(split_address("[::1]").unwrap(), ("::1".into(), 5696));
        assert_eq!(split_address("fe80::1").unwrap(), ("fe80::1".into(), 5696));
        assert!(split_address("kms:x").is_err());
        assert!(split_address(":5696").is_err());
    }
}
