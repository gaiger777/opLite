//! 스마트 랙 PDU(계획 123): 클러스터 수준 종류 `Pdu`(이름·주소·프로토콜·자격 증명·제조사 프로필)와 노드 ↔ 콘센트 매핑
//! (`PowerMeterConfig.outlets`), 리더가 PDU를 읽어 노드에 보내는 `pdu` 원천의 순수한 몫 — 누적 카운터 차이([`counter_delta`]),
//! 카운터로 W 맞춤([`EnergyTrack`]), 잘못 꽂은 콘센트 판정([`judge_pdu`]·[`MismatchWatch`]).
//!
//! 비밀(`read`·`control`의 비밀번호)은 BMC·펜싱 비밀과 같은 길이다 — Raft에만 있고, API 보기는 `has_password`만, watch로 내보내지
//! 않으며 설정 이력은 가린다. `Debug`도 가린다.

use serde::{Deserialize, Serialize};

use crate::power::PowerSource;
use crate::resource::{Kind, Resource, ResourceSpec};

pub type Pdu = Resource<PduSpec, PduStatus>;

/// 폴링 간격(초)의 범위와 기본
pub const MIN_POLL_SECS: u32 = 15;
pub const MAX_POLL_SECS: u32 = 30;
pub const DEFAULT_POLL_SECS: u32 = 20;
/// 노드 하나에 매핑하는 콘센트 수의 상한
pub const MAX_NODE_OUTLETS: usize = 8;
/// 콘센트·Redfish id의 최대 길이
pub const MAX_ID_LEN: usize = 32;
/// 주소의 최대 길이(DNS 이름)
pub const MAX_ADDRESS_LEN: usize = 253;
/// SNMPv3 비밀번호 길이(RFC 3414 — 8자 이상)
pub const MIN_SNMP_PASSWORD: usize = 8;
pub const MAX_PASSWORD: usize = 128;
/// 콘센트 W로 받는 범위(밖이면 버림)
pub const MAX_OUTLET_WATTS: f64 = 100_000.0;
/// 어긋남이 이만큼 이어져야 알리고, 맞음이 이만큼 이어져야 지운다(초)
pub const MISMATCH_SECS: u64 = 300;
/// 카운터 맞춤이 어긋남을 갚는 시간(초)
pub const CORRECTION_TAU_SECS: f64 = 900.0;
/// 카운터 맞춤의 상한(순간 W의 몫)
pub const CORRECTION_LIMIT: f64 = 0.10;

/// PDU 하나(설계 §3.1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PduSpec {
    /// 호스트 이름이나 IP(`:포트` 가능 — SNMP 161, Redfish 443). 스킴·경로·사용자 정보는 받지 않는다.
    pub address: String,
    pub protocol: PduProtocol,
    /// 제조사 프로필(SNMP — `auto`는 sysObjectID로 찾음). Redfish는 쓰지 않는다.
    #[serde(default, skip_serializing_if = "PduVendor::is_auto")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vendor: PduVendor,
    /// SNMP 판(기본 v3 — v2c는 `allow_legacy`가 있어야 한다)
    #[serde(default, skip_serializing_if = "SnmpVersion::is_v3")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub snmp_version: SnmpVersion,
    /// SNMPv3 인증 방식(기본 SHA-256 — SHA-1은 `allow_legacy`). 암호는 늘 AES-128이다.
    #[serde(default, skip_serializing_if = "SnmpAuthProtocol::is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub auth: SnmpAuthProtocol,
    /// 읽기 자격 증명(SNMPv3 사용자·인증·암호 비밀번호, Redfish 계정, v2c면 `password`가 커뮤니티)
    pub read: PduCredential,
    /// Redfish 서버 인증서의 SHA-256 지문(대문자 콜론 구분). Redfish에 꼭 있어야 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fingerprint: Option<String>,
    /// Redfish `RackPDUs/{id}`의 id(없으면 첫 멤버)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rack_pdu: Option<String>,
    /// SNMP v2c 커뮤니티·SHA-1 인증을 받는다(평문·약한 해시 — 보안 점검이 경고한다).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_legacy: bool,
    /// 리더가 읽는 간격(15~30초, 기본 20)
    #[serde(default = "default_poll", skip_serializing_if = "is_default_poll")]
    #[cfg_attr(feature = "openapi", schema(default = 20))]
    pub poll_secs: u32,
    /// 콘센트 켜기·끄기에 쓰는 쓰기 자격 증명(`read`와 같은 꼴). 없으면 제어하지 않는다(기본) — 깨우기 방법 `pdu`가 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub control: Option<PduCredential>,
}

impl ResourceSpec for PduSpec {
    const KIND: Kind = Kind::Pdu;
    type Status = PduStatus;
}

/// 리더가 바뀔 때만 쓰는 상태(W 값은 없다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PduStatus {
    /// 마지막 회차를 읽었다(없으면 아직 읽지 않음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reachable: Option<bool>,
    /// 찾은 제조사 프로필(Redfish면 `redfish`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub vendor: Option<PduVendor>,
    /// 모델(sysDescr·Redfish `Model` 앞 64자)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub model: Option<String>,
    /// 읽은 콘센트 수
    #[serde(skip_serializing_if = "is_zero")]
    pub outlets: u32,
    /// 읽지 못한 까닭(일반 이유만 — 주소·비밀 없음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// 프로토콜
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PduProtocol {
    Snmp,
    Redfish,
}

impl PduProtocol {
    pub fn default_port(self) -> u16 {
        match self {
            PduProtocol::Snmp => 161,
            PduProtocol::Redfish => 443,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PduProtocol::Snmp => "snmp",
            PduProtocol::Redfish => "redfish",
        }
    }
}

/// 제조사 프로필
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PduVendor {
    #[default]
    Auto,
    /// APC PowerNet-MIB rPDU2
    Apc,
    /// Raritan PDU2-MIB
    Raritan,
    /// Eaton EATON-EPDU-MIB
    Eaton,
    /// Vertiv VERTIV-V5-MIB
    Vertiv,
    /// DMTF Redfish `PowerEquipment`(상태에만)
    Redfish,
}

impl PduVendor {
    pub fn is_auto(&self) -> bool {
        *self == PduVendor::Auto
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PduVendor::Auto => "auto",
            PduVendor::Apc => "apc",
            PduVendor::Raritan => "raritan",
            PduVendor::Eaton => "eaton",
            PduVendor::Vertiv => "vertiv",
            PduVendor::Redfish => "redfish",
        }
    }
}

/// SNMP 판
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SnmpVersion {
    #[default]
    V3,
    /// 평문 커뮤니티(`allow_legacy`만)
    V2c,
}

impl SnmpVersion {
    pub fn is_v3(&self) -> bool {
        *self == SnmpVersion::V3
    }
}

/// SNMPv3 인증 방식(RFC 7860 HMAC-SHA-2, 레거시 HMAC-SHA-96)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SnmpAuthProtocol {
    #[default]
    Sha256,
    Sha384,
    Sha512,
    /// `allow_legacy`만
    Sha1,
}

impl SnmpAuthProtocol {
    pub fn is_default(&self) -> bool {
        *self == SnmpAuthProtocol::Sha256
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SnmpAuthProtocol::Sha256 => "sha256",
            SnmpAuthProtocol::Sha384 => "sha384",
            SnmpAuthProtocol::Sha512 => "sha512",
            SnmpAuthProtocol::Sha1 => "sha1",
        }
    }
}

/// 자격 증명 하나. SNMPv3: `user` + `password`(인증) + `priv_password`(AES), v2c: `password`가 커뮤니티, Redfish: `user` + `password`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PduCredential {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub user: String,
    /// API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub password: Option<String>,
    /// SNMPv3 암호(AES) 비밀번호. API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub priv_password: Option<String>,
}

// 비밀번호가 로그에 나가지 않게 가린다.
impl std::fmt::Debug for PduCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PduCredential")
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("priv_password", &self.priv_password.as_ref().map(|_| "***"))
            .finish()
    }
}

/// 노드에 전원을 주는 콘센트 하나(`PowerMeterConfig.outlets`)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OutletRef {
    /// PDU 이름
    pub pdu: String,
    /// 콘센트 id(PDU가 주는 번호 — Raritan·Eaton의 둘째 장치는 `2.7`처럼, Redfish는 `Outlets/{id}`)
    pub outlet: String,
}

impl std::fmt::Display for OutletRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.pdu, self.outlet)
    }
}

/// PDU 값이 다른 원천과 어긋남(`NodePowerInfo.pdu_check`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PduMismatch {
    /// 어긋남이 시작될 때의 PDU W
    pub pdu_w: u32,
    /// 견준 원천(없으면 0 W에 가까운 PDU 값 — 켜진 노드인데 빈 콘센트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub other: Option<PowerSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub other_w: Option<u32>,
    /// 어긋남이 시작된 때(유닉스 초)
    pub since: u64,
}

/// 리더가 노드에 보내는 PDU 전력(노드 사이 RPC `PduPower`, 계획 123 §6). 매핑한 콘센트의 합(카운터 맞춤 뒤)이다.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PduPowerReading {
    /// 노드 W
    pub watts: f64,
    /// 가장 오래된 콘센트 읽기의 나이(ms)
    pub age_ms: u64,
    /// 더한 콘센트 수
    pub outlets: u32,
}

impl PduPowerReading {
    /// 받을 만한 값인가(유한, 0~콘센트 상한 × 8, 나이 5분 안)
    pub fn plausible(&self) -> bool {
        self.watts.is_finite()
            && (0.0..=MAX_OUTLET_WATTS * MAX_NODE_OUTLETS as f64).contains(&self.watts)
            && self.age_ms <= 300_000
            && (1..=MAX_NODE_OUTLETS as u32).contains(&self.outlets)
    }
}

fn default_poll() -> u32 {
    DEFAULT_POLL_SECS
}

fn is_default_poll(v: &u32) -> bool {
    *v == DEFAULT_POLL_SECS
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// 콘센트·Redfish id: 1~32자 `[A-Za-z0-9._-]`(경로·OID에 그대로 넣어도 안전한 글자만)
pub fn safe_id(id: &str) -> bool {
    (1..=MAX_ID_LEN).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 주소를 호스트와 포트로(설계 §9 — SSRF: 스킴·경로·사용자 정보·공백·제어 문자 없음). IPv6는 `[::1]:161` 또는 괄호 없이 포트 없이.
pub fn split_address(address: &str) -> Result<(String, Option<u16>), String> {
    let bad = || {
        format!(
            "address must be a host name or IP with an optional :port (no scheme, path or spaces, at most {MAX_ADDRESS_LEN} characters)"
        )
    };
    if address.is_empty()
        || address.len() > MAX_ADDRESS_LEN
        || address.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '@' | '\\')
        })
    {
        return Err(bad());
    }
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(bad)?;
        let port = match tail {
            "" => None,
            t => Some(t.strip_prefix(':').ok_or_else(bad)?),
        };
        host.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        (host.to_string(), port)
    } else if address.matches(':').count() > 1 {
        address.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        (address.to_string(), None)
    } else {
        match address.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (address.to_string(), None),
        }
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'_'))
    {
        return Err(bad());
    }
    let port = match port {
        None => None,
        Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad)?),
    };
    Ok((host, port))
}

/// SHA-256 지문을 대문자 콜론 꼴로(콜론·공백 없이 64자도 받음). 아니면 None.
pub fn normalize_fingerprint(text: &str) -> Option<String> {
    let hex: String = text
        .chars()
        .filter(|c| !matches!(c, ':' | ' '))
        .collect::<String>()
        .to_ascii_uppercase();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(
        hex.as_bytes()
            .chunks(2)
            .map(|p| std::str::from_utf8(p).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(":"),
    )
}

fn text_ok(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

impl PduSpec {
    /// 포트(주소에 없으면 프로토콜 기본)
    pub fn host_port(&self) -> Result<(String, u16), String> {
        let (host, port) = split_address(&self.address)?;
        Ok((host, port.unwrap_or(self.protocol.default_port())))
    }

    /// 평문 커뮤니티·SHA-1을 쓴다(보안 점검 `pdu-legacy`).
    pub fn legacy(&self) -> bool {
        self.protocol == PduProtocol::Snmp
            && (self.snmp_version == SnmpVersion::V2c || self.auth == SnmpAuthProtocol::Sha1)
    }

    /// 다듬기: 주소 앞뒤 공백, 지문 꼴, 빈 `rack_pdu`.
    pub fn tidy(&mut self) {
        self.address = self.address.trim().to_string();
        if let Some(f) = &self.fingerprint
            && let Some(n) = normalize_fingerprint(f)
        {
            self.fingerprint = Some(n);
        }
        if self
            .rack_pdu
            .as_deref()
            .is_some_and(|r| r.trim().is_empty())
        {
            self.rack_pdu = None;
        }
    }

    /// 형식(비밀번호가 채워진 뒤 — API는 저장된 비밀을 넣고 부른다)
    pub fn validate(&self) -> Result<(), String> {
        split_address(&self.address)?;
        if !(MIN_POLL_SECS..=MAX_POLL_SECS).contains(&self.poll_secs) {
            return Err(format!("poll_secs must be {MIN_POLL_SECS}-{MAX_POLL_SECS}"));
        }
        match self.protocol {
            PduProtocol::Snmp => {
                if self.fingerprint.is_some() || self.rack_pdu.is_some() {
                    return Err("fingerprint and rack_pdu are for redfish only".into());
                }
                if self.snmp_version == SnmpVersion::V2c && !self.allow_legacy {
                    return Err(
                        "snmp v2c sends the community in clear text; use v3 or set allow_legacy"
                            .into(),
                    );
                }
                if self.snmp_version == SnmpVersion::V3
                    && self.auth == SnmpAuthProtocol::Sha1
                    && !self.allow_legacy
                {
                    return Err(
                        "SHA-1 authentication is weak; use sha256 or stronger, or set allow_legacy"
                            .into(),
                    );
                }
            }
            PduProtocol::Redfish => {
                if self.vendor != PduVendor::Auto && self.vendor != PduVendor::Redfish {
                    return Err("vendor is for snmp only".into());
                }
                if self.snmp_version != SnmpVersion::V3 || self.allow_legacy {
                    return Err("snmp_version and allow_legacy are for snmp only".into());
                }
                match &self.fingerprint {
                    Some(f) if normalize_fingerprint(f).is_some() => {}
                    Some(_) => {
                        return Err(
                            "fingerprint must be a SHA-256 fingerprint (64 hex digits)".into()
                        );
                    }
                    None => return Err("redfish needs the server certificate fingerprint".into()),
                }
                if let Some(r) = &self.rack_pdu
                    && !safe_id(r)
                {
                    return Err(format!(
                        "rack_pdu must be 1-{MAX_ID_LEN} characters of letters, digits, '.', '_' or '-'"
                    ));
                }
            }
        }
        self.credential("read", &self.read)?;
        if let Some(c) = &self.control {
            self.credential("control", c)?;
        }
        Ok(())
    }

    fn credential(&self, field: &str, c: &PduCredential) -> Result<(), String> {
        let password = c.password.as_deref().unwrap_or_default();
        match (self.protocol, self.snmp_version) {
            (PduProtocol::Snmp, SnmpVersion::V3) => {
                if !text_ok(&c.user, 32) {
                    return Err(format!("{field}.user must be 1-32 characters"));
                }
                for (name, value) in [
                    ("password", password),
                    (
                        "priv_password",
                        c.priv_password.as_deref().unwrap_or_default(),
                    ),
                ] {
                    if value.chars().count() < MIN_SNMP_PASSWORD
                        || value.len() > MAX_PASSWORD
                        || value.chars().any(char::is_control)
                    {
                        return Err(format!(
                            "{field}.{name} must be {MIN_SNMP_PASSWORD}-{MAX_PASSWORD} characters (SNMPv3 authPriv)"
                        ));
                    }
                }
            }
            (PduProtocol::Snmp, SnmpVersion::V2c) => {
                if !c.user.is_empty() || c.priv_password.is_some() {
                    return Err(format!(
                        "{field}: snmp v2c takes only the community as password"
                    ));
                }
                if !text_ok(password, 64) {
                    return Err(format!(
                        "{field}.password (community) must be 1-64 characters"
                    ));
                }
            }
            (PduProtocol::Redfish, _) => {
                if !text_ok(&c.user, 64) {
                    return Err(format!("{field}.user must be 1-64 characters"));
                }
                if !text_ok(password, MAX_PASSWORD) {
                    return Err(format!(
                        "{field}.password must be 1-{MAX_PASSWORD} characters"
                    ));
                }
                if c.priv_password.is_some() {
                    return Err(format!("{field}.priv_password is for snmp only"));
                }
            }
        }
        Ok(())
    }

    /// 비밀을 보낼 곳이 같다(빠진 비밀번호를 저장된 것으로 채워도 되나): 프로토콜·주소·SNMP 판·인증 방식·지문·사용자
    pub fn same_target(&self, other: &PduSpec, read: bool) -> bool {
        let user = |s: &PduSpec| {
            if read {
                Some(s.read.user.clone())
            } else {
                s.control.as_ref().map(|c| c.user.clone())
            }
        };
        self.protocol == other.protocol
            && self.address == other.address
            && self.snmp_version == other.snmp_version
            && self.auth == other.auth
            && self.fingerprint == other.fingerprint
            && user(self) == user(other)
    }
}

/// 노드 매핑 검사: 1~8개, 같은 콘센트 두 번 없음, 이름·id 꼴
pub fn validate_outlets(outlets: &[OutletRef]) -> Result<(), String> {
    if outlets.len() > MAX_NODE_OUTLETS {
        return Err(format!(
            "power.outlets: give at most {MAX_NODE_OUTLETS} outlets"
        ));
    }
    for (i, o) in outlets.iter().enumerate() {
        if !text_ok(&o.pdu, 63) {
            return Err("power.outlets: pdu must be a PDU name".into());
        }
        if !safe_id(&o.outlet) {
            return Err(format!(
                "power.outlets: outlet {:?} must be 1-{MAX_ID_LEN} characters of letters, digits, '.', '_' or '-'",
                o.outlet
            ));
        }
        if outlets[..i].contains(o) {
            return Err(format!("power.outlets: {o} is given twice"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// 카운터

/// 누적 카운터의 차이(설계 §6.1): 늘었으면 차이, 줄었는데 이전 값이 감김 한계의 90 % 위면 감긴 것, 아니면 초기화(None — 기준만
/// 다시). 차이가 `max_delta`를 넘으면(장치 교체·잘못 읽음) 초기화로 본다.
pub fn counter_delta(prev: f64, now: f64, wrap: Option<f64>, max_delta: f64) -> Option<f64> {
    if !prev.is_finite() || !now.is_finite() || prev < 0.0 || now < 0.0 {
        return None;
    }
    let delta = if now >= prev {
        now - prev
    } else {
        match wrap {
            Some(m) if prev > m * 0.9 && now < m => m - prev + now,
            _ => return None,
        }
    };
    (delta <= max_delta).then_some(delta)
}

/// 노드 하나의 카운터 맞춤(리더 메모리). 매 회차 [`EnergyTrack::next`]가 보낼 W를 준다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnergyTrack {
    /// 맞춤을 시작한 뒤 PDU 카운터가 늘어난 Wh
    pub pdu_wh: f64,
    /// 같은 동안 노드에 보낸 W의 적분(Wh)
    pub sent_wh: f64,
    /// 마지막으로 보낸 (W, 때 ms)
    last: Option<(f64, u64)>,
}

impl EnergyTrack {
    /// 회차 하나: 순간 `watts`, 지난 회차부터 카운터가 늘어난 `delta_wh`(모르면 None — 맞춤 기준을 다시 잡음), 카운터 한 눈금
    /// `resolution_wh`, 지금 `now_ms`. 보낼 W를 돌려준다 — 순간 W + 어긋남 ÷ 15분(눈금 안은 무시, ±10 %까지).
    pub fn next(
        &mut self,
        watts: f64,
        delta_wh: Option<f64>,
        resolution_wh: f64,
        now_ms: u64,
    ) -> f64 {
        if let Some((w, at)) = self.last {
            self.sent_wh += w * now_ms.saturating_sub(at) as f64 / 3_600_000.0;
        }
        match delta_wh {
            Some(d) if self.last.is_some() => self.pdu_wh += d,
            _ => self.pdu_wh = self.sent_wh,
        }
        let error = self.pdu_wh - self.sent_wh;
        let beyond = (error.abs() - resolution_wh.max(0.0)).max(0.0) * error.signum();
        let limit = watts.abs() * CORRECTION_LIMIT;
        let correction = (beyond * 3600.0 / CORRECTION_TAU_SECS).clamp(-limit, limit);
        let sent = (watts + correction).max(0.0);
        self.last = Some((sent, now_ms));
        sent
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 매핑 확인

/// 한 표본의 판정
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PduVerdict {
    /// PDU 값이 없다(판정하지 않음)
    NoData,
    Agree,
    /// 어긋남 — 견준 원천과 그 W(없으면 0 W에 가까운 PDU 값)
    Disagree {
        pdu_w: f64,
        other: Option<(PowerSource, f64)>,
    },
}

/// 벽 전력을 재는 원천(견줄 기준, 차례대로)
const WALL: [PowerSource; 4] = [
    PowerSource::BmcRedfish,
    PowerSource::BmcIpmi,
    PowerSource::IpmiInband,
    PowerSource::HwmonMeter,
];

/// PDU 값과 이 노드의 다른 원천 값(설계 §7): 5 W 아래면 어긋남(켜진 노드인데 빈 콘센트), 벽 원천이 있으면
/// `|pdu − ref| > max(40 W, 30 %)`, 없고 RAPL(덧셈 없이)이 있으면 `pdu + 20 < rapl`. 모델은 견주지 않는다.
pub fn judge_pdu(pdu_w: Option<f64>, others: &[(PowerSource, f64)]) -> PduVerdict {
    let Some(pdu) = pdu_w.filter(|w| w.is_finite()) else {
        return PduVerdict::NoData;
    };
    if pdu < 5.0 {
        return PduVerdict::Disagree {
            pdu_w: pdu,
            other: None,
        };
    }
    let value = |s: PowerSource| {
        others
            .iter()
            .find(|(o, w)| *o == s && w.is_finite() && *w > 0.0)
            .map(|(_, w)| *w)
    };
    if let Some((source, w)) = WALL.iter().find_map(|s| value(*s).map(|w| (*s, w))) {
        let limit = (0.30 * pdu.max(w)).max(40.0);
        return if (pdu - w).abs() > limit {
            PduVerdict::Disagree {
                pdu_w: pdu,
                other: Some((source, w)),
            }
        } else {
            PduVerdict::Agree
        };
    }
    if let Some(rapl) = value(PowerSource::Rapl)
        && pdu + 20.0 < rapl
    {
        return PduVerdict::Disagree {
            pdu_w: pdu,
            other: Some((PowerSource::Rapl, rapl)),
        };
    }
    PduVerdict::Agree
}

/// 어긋남을 처음 본 때·PDU W·견준 원천과 W
type BadSince = (u64, f64, Option<(PowerSource, f64)>);

/// 판정을 5분 이어 볼 때만 바꾼다(설계 §7).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MismatchWatch {
    bad_since: Option<BadSince>,
    good_since: Option<u64>,
    current: Option<PduMismatch>,
}

impl MismatchWatch {
    /// 지금 때 `now`(유닉스 초)의 판정을 넣고 지금 어긋남을 돌려준다.
    pub fn observe(&mut self, now: u64, verdict: PduVerdict) -> Option<&PduMismatch> {
        match verdict {
            PduVerdict::NoData => {}
            PduVerdict::Agree => {
                self.bad_since = None;
                let since = *self.good_since.get_or_insert(now);
                if now.saturating_sub(since) >= MISMATCH_SECS {
                    self.current = None;
                }
            }
            PduVerdict::Disagree { pdu_w, other } => {
                self.good_since = None;
                let (since, w, o) = *self.bad_since.get_or_insert((now, pdu_w, other));
                if self.current.is_none() && now.saturating_sub(since) >= MISMATCH_SECS {
                    self.current = Some(PduMismatch {
                        pdu_w: w.round().clamp(0.0, f64::from(u32::MAX)) as u32,
                        other: o.map(|(s, _)| s),
                        other_w: o.map(|(_, w)| w.round().clamp(0.0, f64::from(u32::MAX)) as u32),
                        since,
                    });
                }
            }
        }
        self.current.as_ref()
    }

    /// 지금 어긋남
    pub fn current(&self) -> Option<&PduMismatch> {
        self.current.as_ref()
    }

    /// 매핑이 사라졌다 — 모두 지운다.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn snmp() -> PduSpec {
        serde_json::from_value(json!({
            "address": "10.0.9.50", "protocol": "snmp",
            "read": { "user": "orbi-ro", "password": "authpass1", "priv_password": "privpass1" }
        }))
        .unwrap()
    }

    fn redfish() -> PduSpec {
        serde_json::from_value(json!({
            "address": "pdu-b.lab:8443", "protocol": "redfish",
            "read": { "user": "ro", "password": "pw" },
            "fingerprint": "ab".repeat(32)
        }))
        .unwrap()
    }

    #[test]
    fn defaults_stay_out_of_the_bytes() {
        let s = snmp();
        assert_eq!(s.poll_secs, 20);
        assert_eq!(s.auth, SnmpAuthProtocol::Sha256);
        assert!(s.validate().is_ok());
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v,
            json!({ "address": "10.0.9.50", "protocol": "snmp",
                "read": { "user": "orbi-ro", "password": "authpass1", "priv_password": "privpass1" } })
        );
        assert!(
            serde_json::from_value::<PduSpec>(
                json!({ "address": "a", "protocol": "snmp", "read": {}, "x": 1 })
            )
            .is_err()
        );
        assert_eq!(s.host_port().unwrap(), ("10.0.9.50".into(), 161));
        let mut r = redfish();
        r.tidy();
        assert!(r.validate().is_ok(), "{:?}", r.validate());
        assert_eq!(r.host_port().unwrap(), ("pdu-b.lab".into(), 8443));
        assert!(r.fingerprint.unwrap().starts_with("AB:AB:"));
    }

    #[test]
    fn secure_defaults_need_an_explicit_opt_in_for_legacy() {
        let mut s = snmp();
        s.auth = SnmpAuthProtocol::Sha1;
        assert!(s.validate().unwrap_err().contains("SHA-1"));
        s.allow_legacy = true;
        assert!(s.validate().is_ok());
        assert!(s.legacy());
        let mut v2: PduSpec = serde_json::from_value(json!({
            "address": "10.0.9.51", "protocol": "snmp", "snmp_version": "v2c",
            "read": { "password": "public" }
        }))
        .unwrap();
        assert!(v2.validate().unwrap_err().contains("clear text"));
        v2.allow_legacy = true;
        assert!(v2.validate().is_ok());
        assert!(v2.legacy());
        assert!(!snmp().legacy() && !redfish().legacy());
        // authPriv만 — 짧은·빈 암호 비밀번호는 거절
        let mut short = snmp();
        short.read.priv_password = None;
        assert!(short.validate().unwrap_err().contains("priv_password"));
        short.read.priv_password = Some("1234567".into());
        assert!(short.validate().is_err());
        // Redfish는 지문 필수
        let mut r = redfish();
        r.fingerprint = None;
        assert!(r.validate().unwrap_err().contains("fingerprint"));
        r.fingerprint = Some("zz".into());
        assert!(r.validate().is_err());
        let mut r = redfish();
        r.rack_pdu = Some("../../Systems".into());
        assert!(r.validate().is_err());
        let mut p = snmp();
        p.poll_secs = 5;
        assert!(p.validate().is_err());
        p.poll_secs = 31;
        assert!(p.validate().is_err());
    }

    #[test]
    fn addresses_have_no_scheme_or_path() {
        for bad in [
            "",
            "http://10.0.0.1",
            "10.0.0.1/x",
            "user@10.0.0.1",
            "10.0.0.1 ",
            "a b",
            "10.0.0.1:0",
            "10.0.0.1:99999",
            "[::1",
            "[zz]:161",
            "host?x",
        ] {
            assert!(split_address(bad).is_err(), "{bad:?}");
        }
        assert_eq!(split_address("pdu1").unwrap(), ("pdu1".into(), None));
        assert_eq!(
            split_address("10.0.0.1:1161").unwrap(),
            ("10.0.0.1".into(), Some(1161))
        );
        assert_eq!(
            split_address("[fd00::5]:161").unwrap(),
            ("fd00::5".into(), Some(161))
        );
        assert_eq!(split_address("fd00::5").unwrap(), ("fd00::5".into(), None));
    }

    #[test]
    fn passwords_never_show_in_debug() {
        let mut s = snmp();
        s.control = Some(PduCredential {
            user: "orbi-rw".into(),
            password: Some("writepass9".into()),
            priv_password: Some("writepriv9".into()),
        });
        let text = format!("{s:?}");
        for secret in ["authpass1", "privpass1", "writepass9", "writepriv9"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(s.validate().is_ok());
    }

    #[test]
    fn same_target_follows_address_user_and_protocol() {
        let a = snmp();
        let mut b = snmp();
        assert!(a.same_target(&b, true));
        b.read.user = "other".into();
        assert!(!a.same_target(&b, true));
        let mut c = snmp();
        c.address = "10.0.9.99".into();
        assert!(!a.same_target(&c, true));
        let mut d = snmp();
        d.auth = SnmpAuthProtocol::Sha512;
        assert!(!a.same_target(&d, true));
        assert!(!a.same_target(&redfish(), true));
    }

    #[test]
    fn outlets_are_checked() {
        let o = |p: &str, n: &str| OutletRef {
            pdu: p.into(),
            outlet: n.into(),
        };
        assert!(validate_outlets(&[o("a", "1"), o("b", "1")]).is_ok());
        assert!(
            validate_outlets(&[o("a", "1"), o("a", "1")])
                .unwrap_err()
                .contains("twice")
        );
        assert!(validate_outlets(&[o("a", "1/../x")]).is_err());
        assert!(validate_outlets(&[o("", "1")]).is_err());
        assert!(
            validate_outlets(&(0..9).map(|i| o("a", &i.to_string())).collect::<Vec<_>>()).is_err()
        );
        assert!(safe_id("2.7") && safe_id("OUTLET_A1") && !safe_id("a b") && !safe_id(""));
    }

    #[test]
    fn counters_handle_wrap_reset_and_jumps() {
        let wrap = Some(4_294_967_296.0);
        assert_eq!(counter_delta(100.0, 130.0, wrap, 1e6), Some(30.0));
        // 감김: 이전이 한계 가까이
        assert_eq!(counter_delta(4_294_967_290.0, 4.0, wrap, 1e6), Some(10.0));
        // 초기화: 이전이 한계 가까이가 아님
        assert_eq!(counter_delta(5000.0, 10.0, wrap, 1e6), None);
        // 감김 없는 카운터(Redfish)
        assert_eq!(counter_delta(5.0, 1.0, None, 1e6), None);
        // 너무 큰 차이 → 초기화로
        assert_eq!(counter_delta(0.0, 2e6, wrap, 1e6), None);
        assert_eq!(counter_delta(f64::NAN, 1.0, wrap, 1e6), None);
    }

    /// 순간값이 5 % 낮아도 긴 시간에 보낸 에너지가 카운터에 맞는다(설계 §6.1).
    #[test]
    fn correction_follows_the_counter() {
        let mut t = EnergyTrack::default();
        let true_w = 300.0;
        let mut counter_exact = 0.0_f64;
        let mut reported = 0.0_f64;
        let mut sent_wh = 0.0;
        let mut last: Option<f64> = None;
        for k in 0..2000u64 {
            let now = k * 20_000;
            if k > 0 {
                counter_exact += true_w * 20.0 / 3600.0;
                sent_wh += last.unwrap() * 20.0 / 3600.0;
            }
            // 1 Wh 눈금으로 내림
            let counter = counter_exact.floor();
            let delta = (k > 0).then_some(counter - reported);
            reported = counter;
            let w = t.next(true_w * 0.95, delta, 1.0, now);
            assert!((w - true_w * 0.95).abs() <= true_w * 0.95 * 0.1 + 1e-9);
            last = Some(w);
        }
        // 비례 맞춤이라 일정한 치우침에는 늘 같은 작은 어긋남(치우침 × 15분 + 눈금 — 여기 15 W × 0.25 h + 1 Wh)이 남고 자라지 않는다.
        assert!(
            (sent_wh - counter_exact).abs() < 6.0,
            "sent {sent_wh} vs counter {counter_exact}"
        );
        // 순간값이 정확하면 눈금 안 흔들림으로 W를 바꾸지 않는다.
        let mut t = EnergyTrack::default();
        let mut counter_exact = 0.0_f64;
        let mut reported = 0.0;
        for k in 0..500u64 {
            if k > 0 {
                counter_exact += 300.0 * 20.0 / 3600.0;
            }
            let counter = (counter_exact / 100.0).floor() * 100.0;
            let delta = (k > 0).then_some(counter - reported);
            reported = counter;
            let w = t.next(300.0, delta, 100.0, k * 20_000);
            assert!((w - 300.0).abs() < 1e-6, "k {k}: {w}");
        }
        // 초기화(None)는 기준만 다시 잡는다.
        let mut t = EnergyTrack::default();
        t.next(100.0, None, 1.0, 0);
        assert_eq!(t.next(100.0, None, 1.0, 36_000), 100.0);
    }

    #[test]
    fn judges_a_wrong_outlet() {
        use PowerSource::*;
        assert_eq!(judge_pdu(None, &[]), PduVerdict::NoData);
        // 빈 콘센트
        assert!(matches!(
            judge_pdu(Some(1.0), &[]),
            PduVerdict::Disagree { other: None, .. }
        ));
        // BMC와 견줌: 300 vs 280 맞음, 300 vs 150 어긋남, 작은 값은 40 W까지
        assert_eq!(
            judge_pdu(Some(300.0), &[(BmcRedfish, 280.0)]),
            PduVerdict::Agree
        );
        assert!(matches!(
            judge_pdu(Some(300.0), &[(BmcRedfish, 150.0)]),
            PduVerdict::Disagree {
                other: Some((BmcRedfish, _)),
                ..
            }
        ));
        assert_eq!(
            judge_pdu(Some(60.0), &[(HwmonMeter, 95.0)]),
            PduVerdict::Agree
        );
        // 벽 원천이 먼저, RAPL은 아래쪽만
        assert_eq!(judge_pdu(Some(300.0), &[(Rapl, 150.0)]), PduVerdict::Agree);
        assert!(matches!(
            judge_pdu(Some(80.0), &[(Rapl, 150.0)]),
            PduVerdict::Disagree {
                other: Some((Rapl, _)),
                ..
            }
        ));
        assert_eq!(judge_pdu(Some(300.0), &[(Model, 50.0)]), PduVerdict::Agree);
    }

    #[test]
    fn mismatch_needs_five_minutes_both_ways() {
        let bad = PduVerdict::Disagree {
            pdu_w: 2.0,
            other: None,
        };
        let mut w = MismatchWatch::default();
        assert!(w.observe(1000, bad).is_none());
        assert!(w.observe(1299, bad).is_none());
        // 판정 없음은 흐름을 끊지 않는다.
        assert!(w.observe(1200, PduVerdict::NoData).is_none());
        let m = w.observe(1300, bad).unwrap().clone();
        assert_eq!((m.pdu_w, m.since, m.other), (2, 1000, None));
        assert!(w.observe(1400, PduVerdict::Agree).is_some());
        assert!(w.observe(1699, PduVerdict::Agree).is_some());
        assert!(w.observe(1700, PduVerdict::Agree).is_none());
        // 한 번 어긋남은 맞음 흐름을 다시 시작한다.
        let mut w = MismatchWatch::default();
        w.observe(0, bad);
        w.observe(300, bad);
        w.observe(400, PduVerdict::Agree);
        w.observe(500, bad);
        assert!(w.observe(750, PduVerdict::Agree).is_some());
        w.reset();
        assert!(w.observe(800, PduVerdict::Agree).is_none());
    }
}
