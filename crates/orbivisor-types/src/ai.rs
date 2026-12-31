//! AI 운영 도우미(계획 84 §3): 싱글턴 리소스 `AiAssistant`(이름 `default`)에 공급자 연결·모델·도구 묶음·가리기·한도·보존을
//! 둔다. `SettingsSpec`은 `deny_unknown_fields`라 옛 노드가 풀지 못하고 키가 `cluster.read`의 `GET /settings`에 섞이므로
//! 계획 82 `NodeHardware`처럼 따로 둔다. API 키는 비밀이다 — Raft에만, 응답은 `has_api_key`, watch는 칸을 빼고
//! ([`redact_json`]), `Debug`는 `***`, 설정 이력은 `$secret`. 대화·제안·흐름 이벤트 타입도 여기 둔다(84-4·84-5가 쓴다).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};

pub type AiAssistant = Resource<AiAssistantSpec, AiAssistantStatus>;

/// 싱글턴 리소스의 이름
pub const AI_ASSISTANT_NAME: &str = "default";
/// 기본 모델
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// OpenAI 호환 공급자를 고를 때 웹이 넣어 주는 모델(계획 125 — Ollama의 로컬 모델)
pub const SUGGESTED_LOCAL_MODEL: &str = "qwen3:30b-a3b-instruct-2507-q4_K_M";
/// `base_url`이 없을 때의 공급자 주소
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// 응답 하나(생각 + 글)의 토큰 범위
pub const MAX_TOKENS_RANGE: std::ops::RangeInclusive<u32> = 1024..=64000;
/// 대화 보존 일수 범위
pub const RETENTION_RANGE: std::ops::RangeInclusive<u16> = 1..=365;
/// 공개 문구의 최대 글자 수
pub const MAX_NOTICE_CHARS: usize = 2000;
/// CA PEM의 최대 바이트
pub const MAX_CA_PEM: usize = 64 << 10;
/// API 키의 최대 바이트
pub const MAX_API_KEY: usize = 512;
/// 모델 이름의 최대 바이트
pub const MAX_MODEL: usize = 128;
/// egress 노드 수의 상한
pub const MAX_EGRESS_NODES: usize = 64;
/// 등록할 수 있는 바깥 MCP 서버 수(계획 125-3)
pub const MAX_MCP_SERVERS: usize = 16;
/// 서버 하나에서 허용할 수 있는 도구 수
pub const MAX_MCP_TOOLS: usize = 64;
/// MCP 서버 비밀(인증 머리 값)의 상한
pub const MAX_MCP_SECRET: usize = 4096;
/// 바깥 MCP 서버가 받지 못하는 인증 머리 이름(요청의 꼴·세션을 바꾸는 것)
const RESERVED_HEADERS: &[&str] = &[
    "host",
    "content-type",
    "content-length",
    "accept",
    "connection",
    "transfer-encoding",
    "te",
    "upgrade",
    "cookie",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

/// 도우미 설정(관리자만 읽고 쓴다)
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AiAssistantSpec {
    /// 거짓(기본)이면 어떤 노드도 바깥에 연결하지 않는다.
    pub enabled: bool,
    pub provider: AiProvider,
    /// 공급자 주소(https — 사내 게이트웨이·프록시). Anthropic은 없으면 `https://api.anthropic.com`, OpenAI 호환은 꼭 있어야
    /// 하고 `/v1`까지 준다(`http://127.0.0.1:11434/v1`). http는 `allow_http`일 때 루프백·사설 IP만([`check_endpoint`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub base_url: Option<String>,
    /// 참이면 `base_url`에 http를 받는다 — 루프백·사설 IP만, 키는 루프백에만 보낸다(계획 125, 기본 거짓).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub allow_http: bool,
    /// 게이트웨이의 사설 CA(PEM)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_pem: Option<String>,
    /// API 키(쓰기 전용 — 응답에는 `has_api_key`만). `PUT`에서 빼거나 빈 글이면 저장된 키를 둔다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, write_only, default))]
    pub api_key: Option<String>,
    pub model: String,
    pub effort: AiEffort,
    /// 응답 하나(생각 + 글)의 최대 토큰(1024–64000)
    pub max_tokens: u32,
    /// 공급자 쪽 대체 모델(`fallbacks: "default"`). 게이트웨이가 모르면 끈다.
    pub server_fallback: bool,
    /// 허용할 도구 묶음(기본: `audit` 빼고 모두)
    pub tools: Vec<AiToolGroup>,
    pub redaction: AiRedaction,
    pub limits: AiLimits,
    /// 대화 보존 일수(1–365)
    pub retention_days: u16,
    /// 참이면 admin이 남의 대화 내용도 읽는다(기본 거짓 — 메타·감사만).
    pub admin_transcripts: bool,
    /// 바깥에 연결할 노드 이름(비면 아무 노드)
    pub egress_nodes: Vec<String>,
    /// 관리자가 쓰는 공개 문구(2000자까지)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub notice: Option<String>,
    /// 참이면 MCP 서버 `POST /api/v1/mcp`를 연다(계획 125-2, 기본 거짓 — API 토큰만, 도구는 토큰 주인의 권한).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mcp_server: bool,
    /// 도우미가 부를 바깥 MCP 서버(계획 125-3 — HTTP만, 허용한 도구만 모델에 보인다)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<AiMcpServer>,
    /// 서버 이름 → 인증 머리 값(쓰기 전용 — 응답에는 `mcp_secrets_set`만). `PUT`에서 빼면 저장된 값을 두고, 빈 글이면 지운다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(write_only))]
    pub mcp_secrets: BTreeMap<String, String>,
}

/// 도우미가 부를 바깥 MCP 서버 하나(계획 125-3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AiMcpServer {
    /// 이름(`[a-z0-9-]` 1–16자) — 모델에는 도구가 `<이름>__<도구>`로 보인다.
    pub name: String,
    /// Streamable HTTP 주소(https, http는 `allow_http`일 때 루프백·사설 IP만 — [`check_endpoint`])
    pub url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_http: bool,
    /// 비밀을 실을 머리 이름(기본 `Authorization` — 값은 `Bearer …`처럼 통째로 준다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub header: Option<String>,
    /// 모델에 보일 도구 이름(허용 목록 — 비면 아무것도 보이지 않는다)
    #[serde(default)]
    pub tools: Vec<String>,
}

impl AiMcpServer {
    /// 비밀을 실을 머리 이름
    pub fn header(&self) -> &str {
        self.header.as_deref().unwrap_or("Authorization")
    }

    fn validate(&self, secret: bool) -> Result<(), String> {
        let at = |what: String| format!("mcp_servers[{}]: {what}", self.name);
        if self.name.is_empty()
            || self.name.len() > 16
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err("mcp_servers: a name is 1-16 characters of a-z, 0-9 and -".into());
        }
        let plain =
            check_endpoint(&self.url, self.allow_http).map_err(|e| at(format!("url: {e}")))?;
        if secret
            && plain.is_some()
            && url::Url::parse(&self.url)
                .ok()
                .as_ref()
                .and_then(http_host_kind)
                != Some(true)
        {
            return Err(at(
                "the secret is only sent over http to a loopback address; use https or remove the secret".into(),
            ));
        }
        if let Some(header) = &self.header {
            let lower = header.to_ascii_lowercase();
            if header.is_empty()
                || header.len() > 64
                || !header
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                || RESERVED_HEADERS.contains(&lower.as_str())
            {
                return Err(at(
                    "header must be a plain header name such as Authorization or X-Api-Key".into(),
                ));
            }
        }
        if self.tools.len() > MAX_MCP_TOOLS {
            return Err(at(format!("allow at most {MAX_MCP_TOOLS} tools")));
        }
        for tool in &self.tools {
            if tool.is_empty()
                || tool.len() + self.name.len() + 2 > 64
                || !tool
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(at(format!(
                    "tool {:?}: a tool name is letters, digits, _ and - (the server name, __ and the tool fit in 64)",
                    tool.chars().take(80).collect::<String>()
                )));
            }
        }
        Ok(())
    }
}

impl Default for AiAssistantSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: AiProvider::Anthropic,
            base_url: None,
            allow_http: false,
            ca_pem: None,
            api_key: None,
            model: DEFAULT_MODEL.into(),
            effort: AiEffort::Medium,
            max_tokens: 16000,
            server_fallback: true,
            tools: AiToolGroup::defaults(),
            redaction: AiRedaction::default(),
            limits: AiLimits::default(),
            retention_days: 30,
            admin_transcripts: false,
            egress_nodes: Vec::new(),
            notice: None,
            mcp_server: false,
            mcp_servers: Vec::new(),
            mcp_secrets: BTreeMap::new(),
        }
    }
}

impl fmt::Debug for AiAssistantSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiAssistantSpec")
            .field("enabled", &self.enabled)
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("allow_http", &self.allow_http)
            .field("ca_pem", &self.ca_pem)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("max_tokens", &self.max_tokens)
            .field("server_fallback", &self.server_fallback)
            .field("tools", &self.tools)
            .field("redaction", &self.redaction)
            .field("limits", &self.limits)
            .field("retention_days", &self.retention_days)
            .field("admin_transcripts", &self.admin_transcripts)
            .field("egress_nodes", &self.egress_nodes)
            .field("notice", &self.notice)
            .field("mcp_server", &self.mcp_server)
            .field("mcp_servers", &self.mcp_servers)
            .field("mcp_secrets", &self.mcp_secrets.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl ResourceSpec for AiAssistantSpec {
    const KIND: Kind = Kind::AiAssistant;
    type Status = AiAssistantStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AiAssistantStatus {}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

impl AiAssistantSpec {
    /// 공급자 주소(없으면 기본)
    pub fn base_url(&self) -> &str {
        self.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL)
    }

    /// API 키가 꼭 있어야 하나(Anthropic). OpenAI 호환은 키가 선택이다(로컬 모델 — 계획 125).
    pub fn needs_api_key(&self) -> bool {
        self.provider == AiProvider::Anthropic
    }

    /// 형식만 본다(egress 노드가 있는지는 API가 본다).
    pub fn validate(&self) -> Result<(), String> {
        if let Some(raw) = &self.base_url {
            let plain =
                check_endpoint(raw, self.allow_http).map_err(|e| format!("base_url: {e}"))?;
            if plain == Some(false) && self.api_key.is_some() {
                return Err(
                    "api_key: the key is only sent over http to a loopback address; use https or remove the key".into(),
                );
            }
        }
        if self.provider == AiProvider::OpenaiCompatible && self.base_url.is_none() {
            return Err("base_url: an OpenAI-compatible provider needs its address (for example http://127.0.0.1:11434/v1)".into());
        }
        if let Some(pem) = &self.ca_pem
            && (pem.len() > MAX_CA_PEM || !pem.contains("-----BEGIN CERTIFICATE-----"))
        {
            return Err("ca_pem must hold a PEM certificate (at most 64 KiB)".into());
        }
        if let Some(key) = &self.api_key
            && (key.len() > MAX_API_KEY || has_control(key) || key.trim() != key)
        {
            return Err(format!(
                "api_key must be at most {MAX_API_KEY} bytes without spaces at the ends or control characters"
            ));
        }
        if self.model.is_empty()
            || self.model.len() > MAX_MODEL
            || self
                .model
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(format!(
                "model must be 1-{MAX_MODEL} bytes without spaces or control characters"
            ));
        }
        if !MAX_TOKENS_RANGE.contains(&self.max_tokens) {
            return Err(format!(
                "max_tokens must be {}-{}",
                MAX_TOKENS_RANGE.start(),
                MAX_TOKENS_RANGE.end()
            ));
        }
        if !RETENTION_RANGE.contains(&self.retention_days) {
            return Err(format!(
                "retention_days must be {}-{}",
                RETENTION_RANGE.start(),
                RETENTION_RANGE.end()
            ));
        }
        if self.egress_nodes.len() > MAX_EGRESS_NODES {
            return Err(format!(
                "egress_nodes: give at most {MAX_EGRESS_NODES} nodes"
            ));
        }
        if let Some(notice) = &self.notice
            && (notice.chars().count() > MAX_NOTICE_CHARS
                || notice.chars().any(|c| c.is_control() && c != '\n'))
        {
            return Err(format!(
                "notice must be at most {MAX_NOTICE_CHARS} characters without control characters other than newlines"
            ));
        }
        if self.mcp_servers.len() > MAX_MCP_SERVERS {
            return Err(format!(
                "mcp_servers: register at most {MAX_MCP_SERVERS} servers"
            ));
        }
        for (i, server) in self.mcp_servers.iter().enumerate() {
            server.validate(self.mcp_secrets.contains_key(&server.name))?;
            if self.mcp_servers[..i].iter().any(|s| s.name == server.name) {
                return Err(format!(
                    "mcp_servers: the name {} is used twice",
                    server.name
                ));
            }
        }
        for (name, secret) in &self.mcp_secrets {
            if !self.mcp_servers.iter().any(|s| &s.name == name) {
                return Err(format!("mcp_secrets: there is no server named {name:?}"));
            }
            if secret.is_empty() || secret.len() > MAX_MCP_SECRET || has_control(secret) {
                return Err(format!(
                    "mcp_secrets[{name}] must be 1-{MAX_MCP_SECRET} bytes without control characters"
                ));
            }
        }
        self.limits.validate()
    }
}

/// http를 받아도 되는 호스트(계획 125): 루프백(`localhost`·`127/8`·`::1`)이면 `Some(true)`, 사설(`10/8`·`172.16/12`·
/// `192.168/16`·ULA `fc00::/7`)이면 `Some(false)`, 그 밖은 None. 링크 로컬(`169.254/16` — 클라우드 메타데이터)·CGNAT·공인
/// 주소와 `localhost` 밖의 이름은 받지 않는다(이름은 풀이가 바뀔 수 있다).
pub fn http_host_kind(url: &url::Url) -> Option<bool> {
    use std::net::IpAddr;
    let ip: IpAddr = match url.host()? {
        url::Host::Domain(d) => return d.eq_ignore_ascii_case("localhost").then_some(true),
        url::Host::Ipv4(v4) => v4.into(),
        url::Host::Ipv6(v6) => v6.into(),
    };
    if ip.is_loopback() {
        return Some(true);
    }
    let private = match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    };
    private.then_some(false)
}

/// 바깥 주소(공급자 `base_url`·MCP 서버) 검사: https에 호스트, 자격 증명·질의·조각 없음. http는 `allow_http`이고
/// [`http_host_kind`]가 받는 호스트일 때만. https면 None, http면 `Some(루프백인가)`를 돌려준다.
pub fn check_endpoint(raw: &str, allow_http: bool) -> Result<Option<bool>, String> {
    let url = url::Url::parse(raw).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none_or(str::is_empty)
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("use https:// with a host (no credentials, query or fragment)".into());
    }
    if url.scheme() == "https" {
        return Ok(None);
    }
    if !allow_http {
        return Err("use https://, or allow http for a loopback or private address".into());
    }
    match http_host_kind(&url) {
        Some(loopback) => Ok(Some(loopback)),
        None => Err(
            "http is only allowed to localhost or a loopback or private IP address (10/8, 172.16/12, 192.168/16, fc00::/7)"
                .into(),
        ),
    }
}

/// watch 이벤트·보기에서 비밀(API 키)을 뺀다.
pub fn redact_json(spec: &mut serde_json::Value) {
    if let Some(s) = spec.as_object_mut() {
        s.remove("api_key");
        s.remove("mcp_secrets");
    }
}

/// 모델 공급자
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    /// Anthropic Messages API(또는 호환 게이트웨이)
    #[default]
    Anthropic,
    /// OpenAI 호환 `/v1/chat/completions`(Ollama·vLLM·LM Studio·TGI — 계획 125, 기능 `ai-openai-compatible`)
    OpenaiCompatible,
}

/// 생각의 깊이(`output_config.effort`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiEffort {
    Low,
    #[default]
    Medium,
    High,
    Xhigh,
}

/// 도구 묶음(허용 목록 단위, §5.1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiToolGroup {
    Inventory,
    Metrics,
    Alerts,
    Tasks,
    Audit,
    Capacity,
    Topology,
    Hardware,
    History,
    BackupDr,
    Proposals,
    /// 원인 찾기와 로그 줄(계획 138-4 — 기본으로 끔, 기능 `ai-log-tools`)
    Logs,
}

impl AiToolGroup {
    pub const ALL: [AiToolGroup; 12] = [
        AiToolGroup::Inventory,
        AiToolGroup::Metrics,
        AiToolGroup::Alerts,
        AiToolGroup::Tasks,
        AiToolGroup::Audit,
        AiToolGroup::Capacity,
        AiToolGroup::Topology,
        AiToolGroup::Hardware,
        AiToolGroup::History,
        AiToolGroup::BackupDr,
        AiToolGroup::Proposals,
        AiToolGroup::Logs,
    ];

    /// 기본 허용 묶음: 감사 로그(`audit`)와 로그 줄(`logs` — 계획 138-4, 관리자가 켜야 공급자에게 로그가 간다)을 뺀다.
    pub fn defaults() -> Vec<AiToolGroup> {
        Self::ALL
            .into_iter()
            .filter(|g| !matches!(g, AiToolGroup::Audit | AiToolGroup::Logs))
            .collect()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Metrics => "metrics",
            Self::Alerts => "alerts",
            Self::Tasks => "tasks",
            Self::Audit => "audit",
            Self::Capacity => "capacity",
            Self::Topology => "topology",
            Self::Hardware => "hardware",
            Self::History => "history",
            Self::BackupDr => "backup_dr",
            Self::Proposals => "proposals",
            Self::Logs => "logs",
        }
    }

    /// 이 묶음의 도구가 공급자에게 보내는 자료(공개 화면 — 웹은 묶음 이름으로 번역한다)
    pub fn sends(self) -> &'static str {
        match self {
            Self::Inventory => {
                "Names, states, placement and configuration summaries of nodes, VMs, pools, networks and HA groups you can see"
            }
            Self::Metrics => {
                "Summaries of CPU, memory, disk and network metrics (min, mean, max, p95, change points) of objects you can see"
            }
            Self::Alerts => "Active alerts and alert history: rule, target, severity, time",
            Self::Tasks => {
                "Tasks: kind, target, requester, times, result and the first line of an error"
            }
            Self::Audit => {
                "Audit log entries: time, user, action, target, status (details shortened)"
            }
            Self::Capacity => "Capacity forecasts, N+1 readiness and simulation results",
            Self::Topology => "Physical and network topology: racks, switch ports, links, bonds",
            Self::Hardware => "Hardware health of nodes per part, with reasons",
            Self::History => "Configuration history: who changed what, when and from where",
            Self::BackupDr => "Backups, backup jobs and DR plans: last success, failures, RPO/RTO",
            Self::Proposals => {
                "Server previews (dry runs) of changes the assistant proposes; nothing is applied without your approval"
            }
            Self::Logs => {
                "Diagnoses (checks and timeline) and log lines with secrets masked: node error lines (administrators) and the QEMU log of VMs you may open the console of"
            }
        }
    }
}

/// 자유 글 칸(VM 설명·감사 `detail`·Task 오류·경보 메시지·게스트 문자열)을 어떻게 보내나
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiFreeText {
    Keep,
    /// 256자로 줄인다(기본).
    #[default]
    Truncate,
    Drop,
}

/// 가리기(§5.4): 켠 값은 대화마다 일관된 가명(`ip-1`·`mac-1`·`user-1`·`vm-a1`)으로 바꿔 보낸다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AiRedaction {
    /// IPv4·IPv6 주소(기본 켬)
    pub ip: bool,
    /// MAC 주소(기본 켬)
    pub mac: bool,
    /// VM·노드·풀·네트워크·폴더 이름(기본 끔)
    pub names: bool,
    /// 사용자 이름·이메일(기본 켬)
    pub users: bool,
    pub free_text: AiFreeText,
}

impl Default for AiRedaction {
    fn default() -> Self {
        Self {
            ip: true,
            mac: true,
            names: false,
            users: true,
            free_text: AiFreeText::Truncate,
        }
    }
}

/// 사용량 한도(§4.5). 토큰 = 입력 + 캐시 쓰기 입력 + 출력, 하루는 UTC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AiLimits {
    /// 사용자 하나의 하루 토큰(기본 2,000,000)
    pub daily_tokens_per_user: u64,
    /// 클러스터 전체의 하루 토큰(기본 20,000,000)
    pub daily_tokens_cluster: u64,
    /// 질문 하나의 모델 호출 수(기본 12)
    pub max_calls: u32,
    /// 질문 하나의 도구 호출 수(기본 30)
    pub max_tool_calls: u32,
    /// 대화 하나의 누적 입력 토큰(기본 300,000)
    pub max_context_tokens: u32,
    /// 도구 결과 하나의 바이트(기본 16 KiB)
    pub max_tool_result_bytes: u32,
    /// 질문 하나의 도구 결과 합 바이트(기본 128 KiB)
    pub max_turn_tool_bytes: u32,
    /// 사용자 하나가 둘 수 있는 대화 수(기본 200 — 넘으면 새 대화가 409 `ai_too_many_conversations`, 사용자가 옛 것을
    /// 지운다)
    pub max_conversations_per_user: u32,
}

impl Default for AiLimits {
    fn default() -> Self {
        Self {
            daily_tokens_per_user: 2_000_000,
            daily_tokens_cluster: 20_000_000,
            max_calls: 12,
            max_tool_calls: 30,
            max_context_tokens: 300_000,
            max_tool_result_bytes: 16 << 10,
            max_turn_tool_bytes: 128 << 10,
            max_conversations_per_user: 200,
        }
    }
}

impl AiLimits {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("daily_tokens_per_user", self.daily_tokens_per_user),
            ("daily_tokens_cluster", self.daily_tokens_cluster),
            ("max_calls", self.max_calls.into()),
            ("max_tool_calls", self.max_tool_calls.into()),
            ("max_context_tokens", self.max_context_tokens.into()),
            ("max_tool_result_bytes", self.max_tool_result_bytes.into()),
            ("max_turn_tool_bytes", self.max_turn_tool_bytes.into()),
            (
                "max_conversations_per_user",
                self.max_conversations_per_user.into(),
            ),
        ] {
            if value == 0 {
                return Err(format!("limits.{name} must be at least 1"));
            }
        }
        Ok(())
    }
}

// ---- 보기 ----

/// `GET/PUT /ai/settings`의 응답: 설정에서 API 키를 빼고 `has_api_key`만
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiSettingsView {
    /// 저장된 설정의 리비전(없으면 둔 적 없음 — 기본값)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub revision: Option<u64>,
    pub enabled: bool,
    pub provider: AiProvider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub base_url: Option<String>,
    pub allow_http: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ca_pem: Option<String>,
    /// API 키가 저장되어 있다.
    pub has_api_key: bool,
    pub model: String,
    pub effort: AiEffort,
    pub max_tokens: u32,
    pub server_fallback: bool,
    pub tools: Vec<AiToolGroup>,
    pub redaction: AiRedaction,
    pub limits: AiLimits,
    pub retention_days: u16,
    pub admin_transcripts: bool,
    pub egress_nodes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub notice: Option<String>,
    pub mcp_server: bool,
    #[serde(default)]
    pub mcp_servers: Vec<AiMcpServer>,
    /// 비밀이 저장된 서버 이름
    #[serde(default)]
    pub mcp_secrets_set: Vec<String>,
}

impl AiSettingsView {
    pub fn new(spec: &AiAssistantSpec, revision: Option<u64>) -> Self {
        let s = spec.clone();
        Self {
            revision,
            enabled: s.enabled,
            provider: s.provider,
            base_url: s.base_url,
            allow_http: s.allow_http,
            ca_pem: s.ca_pem,
            has_api_key: s.api_key.is_some(),
            model: s.model,
            effort: s.effort,
            max_tokens: s.max_tokens,
            server_fallback: s.server_fallback,
            tools: s.tools,
            redaction: s.redaction,
            limits: s.limits,
            retention_days: s.retention_days,
            admin_transcripts: s.admin_transcripts,
            egress_nodes: s.egress_nodes,
            notice: s.notice,
            mcp_server: s.mcp_server,
            mcp_secrets_set: s.mcp_secrets.keys().cloned().collect(),
            mcp_servers: s.mcp_servers,
        }
    }
}

/// 공급자 호출의 실패(관리자에게 보이는 꼴)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiProviderError {
    /// `ai_provider_auth`(키·권한)·`ai_provider_request`(주소·모델·요청 모양)·`ai_provider_unavailable`(연결·한도·장애)·
    /// `ai_response_too_large`(응답이 크기 상한을 넘음)
    pub code: String,
    /// 공급자의 HTTP 상태(응답을 받았으면)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub status: Option<u16>,
    /// 분류마다 서버가 쓴 문구(공급자의 응답 글은 넣지 않는다)
    pub message: String,
}

/// `POST /ai/settings/test`의 결과: 저장된 설정으로 작은 요청 하나를 보내 본 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiSettingsTest {
    pub ok: bool,
    /// 답한 모델
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub model: Option<String>,
    /// 답(또는 오류)까지 걸린 시간
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<AiProviderError>,
    /// OpenAI 호환 공급자가 Ollama면 그 모델이 올라간 문맥 길이(토큰 — `GET /api/ps`). 읽지 못하면 없다(계획 125).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub context_tokens: Option<u64>,
}

/// `POST /ai/mcp-servers/test`의 결과: 등록한 서버를 열고 도구 목록을 읽어 본 것(계획 125-3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiMcpTest {
    pub ok: bool,
    pub latency_ms: u64,
    /// 서버가 내놓은 도구 이름(허용 목록을 고를 때 본다)
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// 공개 화면의 도구 묶음 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiToolDisclosure {
    pub group: AiToolGroup,
    /// 이 묶음이 보내는 자료(영어 — 웹은 묶음 이름으로 번역한다)
    pub sends: String,
}

/// 공급자에게 보내지 않는 것(공개 화면)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiNotSent {
    /// 비밀(API가 이미 가린다 — 비밀번호·키·토큰)
    Secrets,
    /// 콘솔 화면
    Console,
    /// 디스크·게스트 파일 내용
    DiskContents,
    /// 백업 내용
    BackupContents,
}

/// `GET /ai/disclosure`: 무엇이 어디로 나가는지(`assistant.use`가 있는 누구나)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiDisclosure {
    pub enabled: bool,
    pub provider: AiProvider,
    /// 공급자 호스트(`api.anthropic.com` 또는 게이트웨이)
    pub host: String,
    pub model: String,
    /// 켠 도구 묶음과 묶음마다 보내는 자료
    pub tools: Vec<AiToolDisclosure>,
    pub redaction: AiRedaction,
    pub retention_days: u16,
    /// 참이면 관리자가 대화 내용을 읽을 수 있다.
    pub admin_transcripts: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub notice: Option<String>,
    pub not_sent: Vec<AiNotSent>,
    /// 바깥 MCP 서버(계획 125-3): 도우미가 고른 도구의 인자가 이 호스트로 간다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<AiMcpDisclosure>,
}

/// 공개 내용의 바깥 MCP 서버 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiMcpDisclosure {
    pub name: String,
    /// 호스트(포트 포함)
    pub host: String,
    /// 허용한 도구
    pub tools: Vec<String>,
}

/// 주소의 `호스트[:포트]`(못 읽으면 빈 글)
fn host_port(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_string(),
            })
        })
        .unwrap_or_default()
}

impl AiDisclosure {
    pub fn new(spec: &AiAssistantSpec) -> Self {
        let host = host_port(spec.base_url());
        Self {
            enabled: spec.enabled,
            provider: spec.provider,
            host,
            model: spec.model.clone(),
            tools: spec
                .tools
                .iter()
                .map(|g| AiToolDisclosure {
                    group: *g,
                    sends: g.sends().into(),
                })
                .collect(),
            redaction: spec.redaction.clone(),
            retention_days: spec.retention_days,
            admin_transcripts: spec.admin_transcripts,
            notice: spec.notice.clone(),
            not_sent: vec![
                AiNotSent::Secrets,
                AiNotSent::Console,
                AiNotSent::DiskContents,
                AiNotSent::BackupContents,
            ],
            mcp_servers: spec
                .mcp_servers
                .iter()
                .map(|m| AiMcpDisclosure {
                    name: m.name.clone(),
                    host: host_port(&m.url),
                    tools: m.tools.clone(),
                })
                .collect(),
        }
    }
}

// ---- 대화·근거·제안·흐름 이벤트(84-4·84-5) ----

/// 근거 하나(§5.5): 도구 결과마다 `e{n}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiEvidence {
    /// `e1`, `e2`, …
    pub id: String,
    pub tool: String,
    /// 영어 이름(API·CLI 사용자, 모르는 `code`를 만난 화면이 그대로 보인다)
    pub label: String,
    /// 화면·CLI가 번역할 이름의 종류(`metrics`·`history`·`object` …). 옛 노드의 근거에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub code: Option<String>,
    /// 이름에 넣을 값(`kind`·`name`·`node`·`id`·`revision`·`sort`·`plan`)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    /// 부른 API(메서드·경로·질의)
    pub api: String,
    /// 근거 화면의 웹 경로(같은 출처 상대 경로)
    pub href: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub until: Option<u64>,
    /// 관련 객체 id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// 목록 도구의 결과를 서버가 지은 표(계획 146). 사용자에게만 보이고 모델에게는 가지 않는다. 옛 노드의 근거에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub table: Option<AiTable>,
}

/// 근거 표(계획 146): 도구가 그 사용자의 권한으로 읽은 목록의 줄. 값은 글자로만 그린다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiTable {
    pub columns: Vec<AiTableColumn>,
    pub rows: Vec<AiTableRow>,
    /// 표에 넣지 못한 줄 수(도구가 자른 것 + 표 상한으로 자른 것)
    #[serde(default)]
    pub more: u64,
}

/// 표의 칸 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiTableColumn {
    /// 칸 이름의 종류(화면이 번역한다 — `name`·`phase`·`node`·`state` …)
    pub code: String,
    /// 영어 이름(모르는 `code`를 만난 화면·CLI)
    pub label: String,
    pub kind: AiCellKind,
}

/// 칸 값의 종류: 화면이 값을 어떻게 보일지(번역할 낱말 묶음·시각)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiCellKind {
    Text,
    Number,
    /// 유닉스 밀리초
    Time,
    /// 객체 종류(`vm`·`node`·`storage-pool` …)
    ObjectKind,
    VmPhase,
    /// 노드 상태(`online`·`offline`·`maintenance`·`witness`)
    NodeState,
    TaskState,
    AlertSeverity,
    /// 경보 상태(`pending`·`firing`)나 알림 상태(`firing`·`resolved`·`event`·`test`)
    AlertState,
}

/// 표의 줄 하나: 칸 순서대로의 값(없으면 `null`)과 누르면 가는 화면(같은 출처 상대 경로)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiTableRow {
    pub cells: Vec<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub href: Option<String>,
}

/// 제안 종류(§6.1). 삭제·권한·비밀·설정 바꾸기는 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiProposalKind {
    Apply,
    HistoryRestore,
    VmAction,
    NodeDrain,
    /// 만들기 초안(만들기 개편 CX-12): 서버는 만들기 요청 꼴로 검사(미리 보기가 있는 것은 미리 보기)만 한다. 승인·실행은
    /// 없다 — 사람이 웹 작성기에서 열어 고치고 만든다.
    CreateDraft,
}

/// 제안 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiProposalState {
    Pending,
    Applied,
    Failed,
    Rejected,
    Expired,
    /// 승인 직전 미리 보기가 달라졌다(새 차이로 다시 승인)
    Stale,
}

/// 승인 때 부를 요청
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiProposalRequest {
    pub method: String,
    /// `/api/v1` 아래 경로
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub body: Option<serde_json::Value>,
}

/// 서버가 쓴 경고·덧말 하나(계획 카드, `dry_run` 미리 보기): 화면·CLI가 번역할 `code`와 그 글에 넣을 값(`params`), 그리고
/// 같은 내용의 영어 문구(`message` — API·CLI 사용자, 모르는 `code`를 만난 화면이 그대로 보인다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiWarning {
    /// 제안: `vm_force_stop`·`vm_shutdown`·`vm_reboot`·`node_drain`·`folder_changes`·`folder_inherit`·
    /// `hardware_running`·`vm_state_stopped`·`vm_power_changes`·`folder_quota`·`backup_keep`·`backup_keep_fewer`·
    /// `backup_disabled`·`backup_target`·`ha_check_acts`·`ha_check_observe_off`·`target_without_alert`. 미리 보기: `already_in_state`·
    /// `ha_not_restarted`·`force_stop_data_loss`·`placement_rules_overridden`·`cpu_differs`.
    pub code: String,
    /// 글에 넣을 값(`object` — "Vm web", `folder`, `field`, `effect`, `power`, `rules` …)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    pub message: String,
}

impl AiWarning {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            params: BTreeMap::new(),
            message: message.into(),
        }
    }

    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }
}

/// 제안 보기(계획 카드)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiProposalView {
    pub id: String,
    pub conversation: Uuid,
    pub kind: AiProposalKind,
    pub state: AiProposalState,
    pub request: AiProposalRequest,
    /// 대상의 이름(서버가 찾은 것 — VM·노드 이름, 되돌리기는 `종류 이름`). `apply`는 비어 있다(미리 보기의 단계가 대상이다).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// `vm_action`의 동작(`start`·`shutdown`·`stop`·`reboot`·`migrate`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub action: Option<String>,
    /// `create_draft`의 만들 종류(웹 만들기 판의 id — `network`·`load-balancer`·`ha-group`·`ha-check`·`backup-job`·
    /// `alert-rule`·`placement-rule`). `request.body`가 그 만들기 요청이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub resource: Option<String>,
    /// 서버가 계산한 미리 보기(dry run 응답 그대로): `apply`·`history_restore`는 계획(`PlanView` — 경보 규칙·HA 검사
    /// 문서가 있으면 `extra`에 지금 울릴 대상), `vm_action`은 `VmActionPreview`나 `VmMigratePreview`, `node_drain`은
    /// 시뮬레이션(`SimulateResponse`). 검사에서 걸렸으면 `{"error": {"code", "message"}}`(`blocked`).
    pub preview: serde_json::Value,
    /// 미리 보기가 막혔다(승인 단추 흐림)
    #[serde(default)]
    pub blocked: bool,
    /// 이 미리 보기의 지문. 승인 요청(`AiApprove`)에 그대로 돌려보낸다 — 서버는 사람이 본 카드와 지금 것이 같을 때만
    /// 적용한다.
    #[serde(default)]
    pub preview_hash: String,
    /// 서버가 요청과 미리 보기에서 계산한 경고(모델의 글이 아니다): 전원 끄기, 폴더 옮기기(물려받는 권한이 바뀐다),
    /// 백업 보존 줄이기, 노드를 끌 수 있는 HA 검사 … 화면은 `code`로 제 언어의 글을 그린다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<AiWarning>,
    pub created: u64,
    pub expires: u64,
    /// 적용 결과(상태·Task id)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub result: Option<serde_json::Value>,
}

/// `POST /ai/proposals/{id}/approve`의 몸: 사람이 본 카드의 `preview_hash`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AiApprove {
    /// 승인하는 카드(`AiProposalView`)의 `preview_hash`. 지금 제안의 것과 다르면 409 `proposal_stale`.
    pub preview_hash: String,
}

/// 대화의 제안 상태별 수
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct AiProposalCounts {
    pub pending: u32,
    pub applied: u32,
    pub failed: u32,
    pub rejected: u32,
    pub expired: u32,
}

/// 대화 메타(목록용, §7) — admin은 남의 대화를 이것만 본다(`admin_transcripts`가 꺼져 있으면).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationMeta {
    pub id: Uuid,
    /// 첫 질문 앞 80자
    pub title: String,
    /// 주인 사용자 이름
    pub owner: String,
    /// 대화 파일이 있는 노드
    pub home_node: String,
    pub created: u64,
    pub updated: u64,
    pub tokens: u64,
    pub tool_calls: u32,
    #[serde(default)]
    pub proposals: AiProposalCounts,
    /// 대체 모델이 답한 적이 있다.
    #[serde(default)]
    pub fallback_used: bool,
    /// 대화를 만든 자격 증명: `session`이나 `token:<토큰 id>`. API 토큰은 그 토큰이 만든 대화만 본다(세션은 그
    /// 사용자의 대화를 모두 본다).
    #[serde(default = "session_created")]
    pub created_by: String,
}

fn session_created() -> String {
    "session".into()
}

/// 도구 호출 결과의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AiToolStatus {
    Ok,
    /// 없음 또는 볼 권한 없음
    NotFound,
    Forbidden,
    Error,
}

/// 모델 호출 하나의 토큰
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct AiUsage {
    pub input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub output_tokens: u64,
}

impl AiUsage {
    /// 예산에 셈하는 토큰(캐시 읽기는 뺀다)
    pub fn counted(&self) -> u64 {
        self.input_tokens + self.cache_creation_input_tokens + self.output_tokens
    }
}

/// 대화 흐름(SSE)의 이벤트(§8.1). 이벤트 이름은 `type`이고 SSE `id:`는 대화 파일의 `seq`다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AiEvent {
    TurnStart {
        turn: u32,
    },
    /// 사용자의 질문(차례의 첫 이벤트 다음)
    User {
        text: String,
    },
    /// 생각 요약 조각
    Progress {
        text: String,
    },
    /// 답 조각(가명을 푼 글)
    Text {
        text: String,
    },
    ToolCall {
        id: String,
        tool: String,
        summary: String,
    },
    ToolResult {
        id: String,
        status: AiToolStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false))]
        evidence: Option<String>,
        bytes: u64,
    },
    Evidence {
        evidence: AiEvidence,
    },
    Proposal {
        proposal: AiProposalView,
    },
    ProposalUpdate {
        proposal: AiProposalView,
    },
    /// 대체 모델·잘림·근거 없음 같은 알림
    Notice {
        code: String,
        message: String,
    },
    Usage {
        usage: AiUsage,
    },
    TurnEnd {
        stop_reason: String,
    },
    Error {
        code: String,
        message: String,
    },
}

/// 화면 맥락: 웹이 보낸 "지금 보는 객체"(질문 앞머리에 한 줄로 들어간다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AiContextRef {
    /// `vm`·`node`·`storage_pool`·`network`·`alert` …(영문 소문자·숫자·`_`·`-`, 32자까지)
    pub kind: String,
    /// 이름 또는 id(128자까지)
    pub name: String,
}

/// 질문 글의 최대 글자 수
pub const MAX_QUESTION_CHARS: usize = 8000;

impl AiContextRef {
    pub fn validate(&self) -> Result<(), String> {
        let kind_ok = !self.kind.is_empty()
            && self.kind.len() <= 32
            && self
                .kind
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !kind_ok {
            return Err("context.kind must be 1-32 lowercase letters, digits, '_' or '-'".into());
        }
        if self.name.is_empty()
            || self.name.chars().count() > 128
            || self.name.chars().any(char::is_control)
        {
            return Err("context.name must be 1-128 characters without control characters".into());
        }
        Ok(())
    }
}

/// `POST /ai/conversations`: 새 대화의 첫 질문
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AiAsk {
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub context: Option<AiContextRef>,
}

/// `POST /ai/conversations/{id}/messages`: 이어 묻기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AiMessage {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub context: Option<AiContextRef>,
}

/// 질문을 받았다(202): 차례는 집 노드에서 돌고 결과는 `stream`으로 온다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiAccepted {
    /// 대화 id
    pub id: Uuid,
    pub turn: u32,
}

/// `POST …/cancel`의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiCancelled {
    /// 돌던 차례가 있어 멈췄다.
    pub cancelled: bool,
}

/// `GET /ai/conversations`: 대화 메타(고친 시각이 새 것부터)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationList {
    pub conversations: Vec<AiConversationMeta>,
    /// 답하지 않은 노드(그 노드의 대화는 빠져 있다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable: Vec<String>,
}

/// 번호가 붙은 흐름 이벤트(`seq` = 대화 파일의 줄 번호 = SSE `id:`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiSeqEvent {
    pub seq: u64,
    pub event: AiEvent,
}

/// `GET /ai/conversations/{id}`: 화면 기록(가명을 푼 글). 흐름(`stream`)과 같은 이벤트열이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiConversationView {
    pub meta: AiConversationMeta,
    /// 지금 차례가 돌고 있다.
    pub running: bool,
    /// 참이면 내용 없이 메타만이다(admin이 남의 대화를 볼 때 — `admin_transcripts`가 꺼져 있음).
    #[serde(default)]
    pub meta_only: bool,
    pub events: Vec<AiSeqEvent>,
    /// 마지막 이벤트의 `seq`(흐름을 `?after=`로 이을 자리)
    pub last_seq: u64,
}

/// `GET /ai/conversations/{id}/sent`: 이 대화에서 공급자에 실제로 보낸 요청 몸들(가린 뒤, API 키 없음), 보낸 차례대로
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiSentView {
    pub requests: Vec<serde_json::Value>,
    /// 너무 커서 앞쪽(오래된) 요청을 뺐다.
    #[serde(default)]
    pub truncated: bool,
}

/// 사용량 표의 한 줄(admin)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiUserUsage {
    pub user: Uuid,
    /// 사용자 이름(지워진 사용자는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub name: Option<String>,
    pub tokens: u64,
    /// 노드 이름 → 토큰
    pub nodes: std::collections::BTreeMap<String, u64>,
}

/// `GET /ai/usage`: 오늘(UTC)의 토큰(입력 + 캐시 쓰기 입력 + 출력)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiUsageView {
    /// `YYYY-MM-DD`(UTC)
    pub day: String,
    /// 내가 오늘 쓴 토큰(모든 노드 합)
    pub tokens: u64,
    pub daily_tokens_per_user: u64,
    /// 클러스터가 오늘 쓴 토큰
    pub cluster_tokens: u64,
    pub daily_tokens_cluster: u64,
    /// 사용자별·노드별 표(admin만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub users: Option<Vec<AiUserUsage>>,
    /// 사용량을 지금 읽지 못한 노드(일부 노드 사용량을 읽지 못함): 그 노드는 마지막으로 읽은 값으로 세고, 읽은 적이
    /// 없으면 0으로 센다 — 합이 실제보다 작을 수 있다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable: Vec<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn kind_and_defaults() {
        assert_eq!(AiAssistantSpec::KIND, Kind::AiAssistant);
        assert_eq!(Kind::AiAssistant.as_str(), "ai-assistant");
        let s: AiAssistantSpec = serde_json::from_value(json!({})).unwrap();
        assert_eq!(s, AiAssistantSpec::default());
        assert!(!s.enabled);
        assert_eq!(s.model, "claude-opus-5-5");
        assert_eq!(s.effort, AiEffort::Medium);
        assert_eq!(s.max_tokens, 16000);
        assert!(s.server_fallback);
        assert!(!s.tools.contains(&AiToolGroup::Audit));
        // 계획 138-4: 로그 묶음도 기본으로 끔
        assert!(!s.tools.contains(&AiToolGroup::Logs));
        assert_eq!(s.tools.len(), AiToolGroup::ALL.len() - 2);
        assert_eq!(
            s.redaction,
            AiRedaction {
                ip: true,
                mac: true,
                names: false,
                users: true,
                free_text: AiFreeText::Truncate
            }
        );
        assert_eq!(s.limits.daily_tokens_per_user, 2_000_000);
        assert_eq!(s.limits.daily_tokens_cluster, 20_000_000);
        assert_eq!(s.limits.max_tool_result_bytes, 16384);
        assert_eq!(s.limits.max_turn_tool_bytes, 131072);
        assert_eq!(s.retention_days, 30);
        assert!(!s.admin_transcripts);
        assert_eq!(s.base_url(), "https://api.anthropic.com");
        assert!(s.validate().is_ok());
        assert!(serde_json::from_value::<AiAssistantSpec>(json!({ "nope": 1 })).is_err());
        assert!(
            serde_json::from_value::<AiAssistantSpec>(json!({ "limits": { "nope": 1 } })).is_err()
        );
        assert!(
            serde_json::from_value::<AiAssistantSpec>(json!({ "redaction": { "nope": 1 } }))
                .is_err()
        );
    }

    #[test]
    fn spec_round_trips() {
        let s: AiAssistantSpec = serde_json::from_value(json!({
            "enabled": true,
            "base_url": "https://gw.example:8443/anthropic",
            "api_key": "sk-ant-xyz",
            "effort": "xhigh",
            "max_tokens": 32000,
            "server_fallback": false,
            "tools": ["inventory", "backup_dr", "audit"],
            "redaction": { "names": true, "free_text": "drop" },
            "limits": { "max_calls": 5 },
            "retention_days": 7,
            "admin_transcripts": true,
            "egress_nodes": ["node1"],
            "notice": "line\nline"
        }))
        .unwrap();
        assert_eq!(s.effort, AiEffort::Xhigh);
        assert_eq!(s.tools[1], AiToolGroup::BackupDr);
        assert!(s.redaction.ip && s.redaction.names);
        assert_eq!(s.redaction.free_text, AiFreeText::Drop);
        assert_eq!(s.limits.max_calls, 5);
        assert_eq!(s.limits.max_tool_calls, 30);
        assert!(s.validate().is_ok());
        let back: AiAssistantSpec =
            serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        // 없는 선택 칸은 쓰지 않는다
        let plain = serde_json::to_value(AiAssistantSpec::default()).unwrap();
        for k in ["base_url", "ca_pem", "api_key", "notice"] {
            assert!(plain.get(k).is_none(), "{k}: {plain}");
        }
        for g in AiToolGroup::ALL {
            assert_eq!(serde_json::to_value(g).unwrap(), g.as_str());
            assert!(!g.sends().is_empty());
        }
    }

    #[test]
    fn the_api_key_never_shows_in_debug_views_or_redacted_json() {
        let s = AiAssistantSpec {
            api_key: Some("sk-ant-s3cret".into()),
            ..Default::default()
        };
        let debug = format!("{s:?}");
        assert!(
            !debug.contains("s3cret") && debug.contains("***"),
            "{debug}"
        );
        let view = AiSettingsView::new(&s, Some(3));
        assert!(view.has_api_key);
        let text = serde_json::to_string(&view).unwrap();
        assert!(
            !text.contains("s3cret") && !text.contains("\"api_key\""),
            "{text}"
        );
        assert!(!AiSettingsView::new(&AiAssistantSpec::default(), None).has_api_key);
        let mut raw = serde_json::to_value(&s).unwrap();
        redact_json(&mut raw);
        assert!(!raw.to_string().contains("s3cret"));
        let disclosure = serde_json::to_string(&AiDisclosure::new(&s)).unwrap();
        assert!(!disclosure.contains("s3cret"));
    }

    #[test]
    fn validation() {
        let ok = AiAssistantSpec::default();
        let bad = [
            AiAssistantSpec {
                base_url: Some("http://gw.example".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                base_url: Some("https://u:p@gw.example".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                base_url: Some("https://gw.example/?x=1".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                ca_pem: Some("junk".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                api_key: Some("sk\nx".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                model: String::new(),
                ..ok.clone()
            },
            AiAssistantSpec {
                model: "claude opus".into(),
                ..ok.clone()
            },
            AiAssistantSpec {
                max_tokens: 1023,
                ..ok.clone()
            },
            AiAssistantSpec {
                max_tokens: 64001,
                ..ok.clone()
            },
            AiAssistantSpec {
                retention_days: 0,
                ..ok.clone()
            },
            AiAssistantSpec {
                retention_days: 366,
                ..ok.clone()
            },
            AiAssistantSpec {
                notice: Some("x".repeat(2001)),
                ..ok.clone()
            },
            AiAssistantSpec {
                notice: Some("bell\u{7}".into()),
                ..ok.clone()
            },
            AiAssistantSpec {
                limits: AiLimits {
                    max_calls: 0,
                    ..Default::default()
                },
                ..ok.clone()
            },
        ];
        for s in bad {
            assert!(s.validate().is_err(), "{s:?}");
        }
        let good = AiAssistantSpec {
            base_url: Some("https://gw.example:8443/v".into()),
            ca_pem: Some("-----BEGIN CERTIFICATE-----\nAAAA\n".into()),
            notice: Some("x".repeat(2000)),
            ..ok
        };
        assert!(good.validate().is_ok(), "{:?}", good.validate());
    }

    /// 계획 125: http는 `allow_http`이고 루프백·사설 IP일 때만, 키는 http로 루프백에만. OpenAI 호환은 주소가 꼭 있다.
    #[test]
    fn http_is_only_for_loopback_and_private_addresses() {
        let local = |url: &str, allow_http: bool, key: Option<&str>| AiAssistantSpec {
            provider: AiProvider::OpenaiCompatible,
            base_url: Some(url.into()),
            allow_http,
            api_key: key.map(Into::into),
            model: SUGGESTED_LOCAL_MODEL.into(),
            ..Default::default()
        };
        for url in [
            "http://127.0.0.1:11434/v1",
            "http://localhost:11434/v1",
            "http://[::1]:8000/v1",
            "http://10.1.2.3/v1",
            "http://172.16.0.9/v1",
            "http://192.168.0.10:11434/v1",
            "http://[fd00::5]/v1",
        ] {
            assert!(local(url, true, None).validate().is_ok(), "{url}");
            assert!(local(url, false, None).validate().is_err(), "{url}");
        }
        for url in [
            "http://169.254.169.254/v1",
            "http://[fe80::1]/v1",
            "http://100.64.0.1/v1",
            "http://8.8.8.8/v1",
            "http://ollama.lan/v1",
            "http://172.32.0.1/v1",
            "ftp://127.0.0.1/v1",
        ] {
            assert!(local(url, true, None).validate().is_err(), "{url}");
        }
        // 키: http는 루프백에만, https는 어디든
        assert!(
            local("http://127.0.0.1:11434/v1", true, Some("k"))
                .validate()
                .is_ok()
        );
        assert!(
            local("http://localhost:11434/v1", true, Some("k"))
                .validate()
                .is_ok()
        );
        assert!(
            local("http://10.0.0.5/v1", true, Some("k"))
                .validate()
                .is_err()
        );
        assert!(
            local("https://llm.corp/v1", false, Some("k"))
                .validate()
                .is_ok()
        );
        // OpenAI 호환은 주소가 있어야 하고 키는 없어도 된다
        let no_url = AiAssistantSpec {
            base_url: None,
            ..local("https://llm.corp/v1", false, None)
        };
        assert!(no_url.validate().is_err());
        assert!(!local("https://llm.corp/v1", false, None).needs_api_key());
        assert!(AiAssistantSpec::default().needs_api_key());
        // 새 칸은 기본값이면 쓰지 않는다(옛 노드가 그대로 읽는다)
        let plain = serde_json::to_value(AiAssistantSpec::default()).unwrap();
        assert!(plain.get("allow_http").is_none());
        let v = serde_json::to_value(local("http://127.0.0.1:11434/v1", true, None)).unwrap();
        assert_eq!(v["provider"], "openai_compatible");
        assert_eq!(v["allow_http"], true);
    }

    #[test]
    fn disclosure_names_the_host_and_tools() {
        let s = AiAssistantSpec {
            enabled: true,
            base_url: Some("https://gw.example:8443/anthropic".into()),
            tools: vec![AiToolGroup::Metrics],
            ..Default::default()
        };
        let d = serde_json::to_value(AiDisclosure::new(&s)).unwrap();
        assert_eq!(d["host"], "gw.example:8443");
        assert_eq!(d["tools"][0]["group"], "metrics");
        assert_eq!(d["tools"].as_array().unwrap().len(), 1);
        assert_eq!(
            d["not_sent"],
            json!(["secrets", "console", "disk_contents", "backup_contents"])
        );
        assert!(d.get("mcp_servers").is_none());
        let d = AiDisclosure::new(&AiAssistantSpec::default());
        assert_eq!(d.host, "api.anthropic.com");
    }

    /// 계획 125-3: 바깥 MCP 서버도 어디로 가는지에 들어간다(비밀은 없다).
    #[test]
    fn disclosure_names_external_mcp_servers() {
        let s = AiAssistantSpec {
            mcp_servers: vec![AiMcpServer {
                name: "wiki".into(),
                url: "https://wiki.example:9443/mcp".into(),
                allow_http: false,
                header: Some("Authorization".into()),
                tools: vec!["search".into()],
            }],
            mcp_secrets: [("wiki".to_string(), "Bearer s3cret".to_string())].into(),
            ..Default::default()
        };
        let d = serde_json::to_value(AiDisclosure::new(&s)).unwrap();
        assert_eq!(
            d["mcp_servers"],
            json!([{ "name": "wiki", "host": "wiki.example:9443", "tools": ["search"] }])
        );
        assert!(!d.to_string().contains("s3cret"));
    }

    #[test]
    fn events_and_records_round_trip() {
        let proposal = AiProposalView {
            id: "p-1".into(),
            conversation: Uuid::nil(),
            kind: AiProposalKind::VmAction,
            state: AiProposalState::Pending,
            request: AiProposalRequest {
                method: "POST".into(),
                path: "/vms/web/actions/stop".into(),
                query: None,
                body: None,
            },
            target: "web".into(),
            action: Some("stop".into()),
            resource: None,
            preview: json!({ "checks": [] }),
            blocked: false,
            preview_hash: "abc".into(),
            warnings: Vec::new(),
            created: 1,
            expires: 901,
            result: None,
        };
        let events = vec![
            AiEvent::TurnStart { turn: 1 },
            AiEvent::User { text: "q".into() },
            AiEvent::Progress { text: "…".into() },
            AiEvent::Text { text: "a".into() },
            AiEvent::ToolCall {
                id: "t1".into(),
                tool: "metrics".into(),
                summary: "vm web 24h".into(),
            },
            AiEvent::ToolResult {
                id: "t1".into(),
                status: AiToolStatus::NotFound,
                evidence: Some("e1".into()),
                bytes: 10,
            },
            AiEvent::Evidence {
                evidence: AiEvidence {
                    id: "e1".into(),
                    tool: "metrics".into(),
                    label: "VM web metrics, 24 h".into(),
                    code: None,
                    params: BTreeMap::new(),
                    api: "GET /vms/web/metrics/history".into(),
                    href: "/vms/x?tab=metrics".into(),
                    from: Some(1),
                    until: Some(2),
                    objects: vec!["x".into()],
                    table: None,
                },
            },
            AiEvent::Proposal {
                proposal: proposal.clone(),
            },
            AiEvent::ProposalUpdate { proposal },
            AiEvent::Notice {
                code: "fallback".into(),
                message: "m".into(),
            },
            AiEvent::Usage {
                usage: AiUsage {
                    input_tokens: 1,
                    cache_creation_input_tokens: 2,
                    cache_read_input_tokens: 4,
                    output_tokens: 8,
                },
            },
            AiEvent::TurnEnd {
                stop_reason: "end_turn".into(),
            },
            AiEvent::Error {
                code: "ai_busy".into(),
                message: "m".into(),
            },
        ];
        for e in events {
            let v = serde_json::to_value(&e).unwrap();
            assert!(v["type"].is_string(), "{v}");
            assert_eq!(serde_json::from_value::<AiEvent>(v).unwrap(), e);
        }
        assert_eq!(
            serde_json::to_value(AiEvent::TurnEnd {
                stop_reason: "tool_use".into()
            })
            .unwrap(),
            json!({ "type": "turn_end", "stop_reason": "tool_use" })
        );
        let meta = AiConversationMeta {
            id: Uuid::nil(),
            title: "왜 vm-3이 느려?".into(),
            owner: "alice".into(),
            home_node: "node1".into(),
            created: 1,
            updated: 2,
            tokens: 3,
            tool_calls: 4,
            proposals: AiProposalCounts {
                pending: 1,
                ..Default::default()
            },
            fallback_used: true,
            created_by: "session".into(),
        };
        let back: AiConversationMeta =
            serde_json::from_value(serde_json::to_value(&meta).unwrap()).unwrap();
        assert_eq!(back, meta);
        let usage = AiUsage {
            input_tokens: 1,
            cache_creation_input_tokens: 2,
            cache_read_input_tokens: 100,
            output_tokens: 3,
        };
        assert_eq!(usage.counted(), 6);
    }
}
