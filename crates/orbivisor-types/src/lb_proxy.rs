//! 부하 분산기의 `proxy` 방식(계획 178-2). 노드의 OVN이 멤버로 바로 나누는 대신, HAProxy가 든 작은 VM 둘 이상이 VIP 뒤에서 모두
//! 일한다. HTTP 규칙(호스트·경로)과 HTTP 건강 검사는 이 방식에서만 된다.
//!
//! 스펙은 두 겹이다. [`LoadBalancer::effective_spec`]은 진짜 멤버이고 HAProxy 설정([`haproxy_config`])과 자동 확장이 쓴다.
//! [`LoadBalancer::front_spec`]은 OVN이 보는 것이고 멤버가 프록시들이다.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::load_balancer::{
    LbHealth, LbListener, LbMember, LbProtocol, LoadBalancer, LoadBalancerSpec, MAX_MEMBERS,
    MemberNic, member_addrs,
};
use crate::vm::MacAddr;

/// 프록시 수
pub const MIN_PROXIES: u8 = 2;
pub const MAX_PROXIES: u8 = 4;
/// 프록시 하나의 크기
pub const MAX_PROXY_VCPUS: u16 = 8;
pub const MIN_PROXY_MEMORY_MIB: u32 = 256;
pub const MAX_PROXY_MEMORY_MIB: u32 = 8192;
/// 리스너 하나의 규칙 수, 규칙 하나의 호스트 수
pub const MAX_RULES: usize = 32;
pub const MAX_HOSTS: usize = 16;
/// 부하 분산기 하나의 규칙에 든 멤버의 합. 자동 확장이 붙일 수 있는 복제까지 센다(HAProxy 설정과 통계의 크기를 묶는다).
pub const MAX_RULE_MEMBERS: usize = 1024;
/// 자동 확장의 복제가 모두 붙었을 때의 설정 길이 상한(프록시는 480KiB까지 받는다)
pub const MAX_CONFIG: usize = 256 << 10;
/// 리스너 하나의 인증서 수
pub const MAX_CERTIFICATES: usize = 16;
/// 경로의 길이 상한
pub const MAX_PATH: usize = 256;

/// 프록시 VM들의 크기와 자리
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LbProxy {
    /// 프록시 수(2~4). 모두 함께 일하고 서로 다른 노드에 놓는다.
    #[serde(default = "default_count")]
    #[cfg_attr(feature = "openapi", schema(default = 2))]
    pub count: u8,
    /// 프록시 하나의 vCPU(1~8)
    #[serde(default = "default_vcpus")]
    #[cfg_attr(feature = "openapi", schema(default = 1))]
    pub vcpus: u16,
    /// 프록시 하나의 메모리(MiB, 256~8192)
    #[serde(default = "default_memory")]
    #[cfg_attr(feature = "openapi", schema(default = 256))]
    pub memory_mib: u32,
    /// 프록시 VM이 드는 VM 폴더. 없으면 VM 트리의 루트다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
}

fn default_count() -> u8 {
    MIN_PROXIES
}
fn default_vcpus() -> u16 {
    1
}
fn default_memory() -> u32 {
    MIN_PROXY_MEMORY_MIB
}

/// 리스너를 HTTP로 읽는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LbHttp {
    /// 차례대로 보고 처음 맞는 것을 쓴다(0~32개). 맞는 것이 없으면 리스너의 멤버로 간다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub rules: Vec<LbHttpRule>,
    /// 모든 요청을 `https://`의 같은 주소로 보낸다(308). 포트 443에 `tls` 리스너가 있어야 하고, 이 리스너에는 규칙·멤버·`tls`를 두지
    /// 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub redirect_https: bool,
}

/// 리스너의 TLS
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LbTls {
    /// 인증서(1~16개). 클라이언트가 부른 이름(SNI)에 맞는 것을 쓰고, 맞는 것이 없으면 첫째를 쓴다.
    pub certificates: Vec<LbCertRef>,
    /// 받는 가장 낮은 버전
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub min_version: TlsVersion,
}

/// 인증서의 출처와 id
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LbCertRef {
    /// 올린 인증서(`tls-certificate`)
    Uploaded(Uuid),
    /// ACME로 받는 공유 인증서(`certificate`, `install`이 `load_balancer`)
    Acme(Uuid),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum TlsVersion {
    #[default]
    #[serde(rename = "1.2")]
    Tls12,
    #[serde(rename = "1.3")]
    Tls13,
}

/// 설정이 가리키는 TLS 자료. 키는 들지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyTls {
    /// 지금 쓸 수 있는 인증서와 프록시 안의 파일 이름. 여기 없는 인증서는 설정에서 빠진다(아직 받지 못했다).
    pub files: HashMap<LbCertRef, String>,
    /// HTTP-01 도전에 답할 ACME 계정 키의 지문
    pub acme_thumbprint: Option<String>,
}

/// 호스트와 경로 가운데 준 것이 모두 맞아야 한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LbHttpRule {
    /// 이 가운데 하나(0~16개). `*.example.com`은 그 아래 모든 이름이다. 대소문자와 포트는 보지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hosts: Vec<String>,
    /// 이 경로와 그 아래(`/api`는 `/api`·`/api/x`에 맞고 `/apix`에는 맞지 않는다). 요청의 `%61` 같은 표기는 풀고 이어진 `/`는 하나로
    /// 보므로, 여기에는 `%`·`//`·`.`이나 `..`뿐인 마디를 쓸 수 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub path_prefix: Option<String>,
    /// 맞는 요청을 받는 멤버(0~64개). 없으면 503으로 답한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub members: Vec<LbMember>,
}

/// 프록시 VM의 레이블: 그 부하 분산기의 id. 서로 다른 노드에 놓는 규칙이 본다.
pub const PROXY_LABEL: &str = "orbivisor.io/lb-proxy";

/// 시스템이 만들고 지우는 VM. 사람은 고칠 수 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmAppliance {
    /// 이 부하 분산기의 프록시다.
    pub load_balancer: Uuid,
}

/// 프록시가 마지막으로 알린 모습. 프록시를 돌리는 노드가 바뀔 때만 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct LbProxyReport {
    /// 설정을 받았고 HAProxy가 돈다.
    pub ready: bool,
    /// 프록시가 켜진 이미지의 버전
    pub image: String,
    /// 새 설정을 거절했거나 HAProxy를 다시 띄운 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 프록시들의 지금 모습(리더만 쓴다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct LbProxyState {
    /// 만든 프록시 VM. 이 목록에 있는 VM만 지운다.
    pub vms: Vec<LbProxyVm>,
    /// VIP가 프록시로 간다. 처음에 모두 건강해지면 켜지고, 그 뒤로 꺼지지 않는다.
    pub serving: bool,
    /// 이어진 실패의 수와, 그 뒤 다시 만들어 볼 때(유닉스 초)
    pub failures: u32,
    pub retry_at: u64,
    /// 프록시를 만들거나 지우지 못하는 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LbProxyVm {
    /// VM id와 그 NIC(만들기 전에 정한다)
    pub vm: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub mac: MacAddr,
    pub phase: ProxyPhase,
    /// 이 단계가 시작한 때(유닉스 초)
    pub since: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ProxyPhase {
    /// 만들고 켜는 중
    Starting,
    /// VIP 뒤에 있다.
    InService,
    /// 떼었고 하던 연결이 끝나기를 기다린다.
    Draining,
    /// 지우는 중
    Deleting,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LbProxyError {
    #[error("proxy: count must be {MIN_PROXIES}-{MAX_PROXIES}")]
    Count,
    #[error(
        "proxy: vcpus must be 1-{MAX_PROXY_VCPUS} and memory_mib {MIN_PROXY_MEMORY_MIB}-{MAX_PROXY_MEMORY_MIB}"
    )]
    Size,
    #[error("listener {0}/{1}: the proxy mode only carries TCP")]
    Udp(LbProtocol, u16),
    #[error("listener {0}/{1}: http, tls and health.http_path need the proxy mode (set proxy)")]
    NeedsProxy(LbProtocol, u16),
    #[error("listener {0}/{1} can have at most {MAX_RULES} HTTP rules")]
    TooManyRules(LbProtocol, u16),
    #[error("the HTTP rules can have at most {MAX_RULE_MEMBERS} members in total")]
    TooManyRuleMembers,
    #[error("listener {0}/{1}: give 1-{MAX_CERTIFICATES} certificates, each once")]
    Certificates(LbProtocol, u16),
    #[error(
        "listener {0}/{1}: redirect_https needs a listener with tls on port 443, and no rules, members or tls of its own"
    )]
    Redirect(LbProtocol, u16),
    #[error("the HTTP rules are too long; use fewer or shorter hosts and paths")]
    TooLong,
    #[error("listener {0}/{1}, rule {2}: give hosts (at most {MAX_HOSTS}), path_prefix or both")]
    RuleMatch(LbProtocol, u16, usize),
    #[error("{0:?} is not a host name (example: www.example.com or *.example.com)")]
    Host(String),
    #[error(
        "{0:?} is not a path: start with /, use letters, digits and -._~%/@:+= only, at most {MAX_PATH} characters"
    )]
    Path(String),
    #[error("path_prefix {0:?}: write it decoded, without %, // or . and .. segments")]
    PathForm(String),
}

/// 호스트 이름이거나 `*.` 뒤의 호스트 이름
fn valid_host(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

/// HAProxy 설정에 따옴표 없이 적어도 한 낱말인 경로
fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= MAX_PATH
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~%/@:+=".contains(&b))
}

/// 요청의 경로를 푼 꼴([`haproxy_config`])과 견줄 수 있는 경로
fn decoded_path(path: &str) -> bool {
    !path.contains('%') && !path.contains("//") && !path.split('/').any(|s| s == "." || s == "..")
}

/// 자동 확장이 복제를 가장 많이 붙였을 때의 스펙(수와 길이만 맞다). [`LoadBalancer::effective_spec`]처럼 목록마다 원본의 NIC를
/// 복제 수만큼 더한다.
fn fully_scaled(spec: &LoadBalancerSpec) -> Cow<'_, LoadBalancerSpec> {
    let Some(a) = &spec.autoscale else {
        return Cow::Borrowed(spec);
    };
    let mut spec = spec.clone();
    for members in (spec.listeners.iter_mut()).flat_map(LbListener::member_lists_mut) {
        let source = |m: &&LbMember| m.nic().is_some_and(|(vm, _)| vm == a.source);
        let clones: Vec<LbMember> = members.iter().filter(source).copied().collect();
        for _ in 0..a.max_clones {
            members.extend(&clones);
        }
        members.truncate(MAX_MEMBERS);
    }
    Cow::Owned(spec)
}

impl LbProxy {
    fn validate(&self) -> Result<(), LbProxyError> {
        if !(MIN_PROXIES..=MAX_PROXIES).contains(&self.count) {
            return Err(LbProxyError::Count);
        }
        if !(1..=MAX_PROXY_VCPUS).contains(&self.vcpus)
            || !(MIN_PROXY_MEMORY_MIB..=MAX_PROXY_MEMORY_MIB).contains(&self.memory_mib)
        {
            return Err(LbProxyError::Size);
        }
        Ok(())
    }
}

/// 규칙의 멤버를 뺀 검사(멤버는 [`LoadBalancerSpec::validate`]가 리스너의 것과 함께 본다)
pub(crate) fn validate(spec: &LoadBalancerSpec) -> Result<(), LbProxyError> {
    if let Some(p) = &spec.proxy {
        p.validate()?;
    }
    for l in &spec.listeners {
        let (proto, port) = (l.protocol, l.port);
        let http_path = l.health.as_ref().and_then(|h| h.http_path.as_ref());
        if spec.proxy.is_none() {
            if l.http.is_some() || l.tls.is_some() || http_path.is_some() {
                return Err(LbProxyError::NeedsProxy(proto, port));
            }
            continue;
        }
        if proto != LbProtocol::Tcp {
            return Err(LbProxyError::Udp(proto, port));
        }
        if let Some(tls) = &l.tls {
            let certs = &tls.certificates;
            let twice = (certs.iter().enumerate()).any(|(i, c)| certs[..i].contains(c));
            if certs.is_empty() || certs.len() > MAX_CERTIFICATES || twice {
                return Err(LbProxyError::Certificates(proto, port));
            }
        }
        let rules = l.http.as_ref().map_or(&[][..], |h| &h.rules);
        if l.http.as_ref().is_some_and(|h| h.redirect_https) {
            let https = spec
                .listeners
                .iter()
                .any(|o| o.port == 443 && o.tls.is_some());
            if !https || l.tls.is_some() || !rules.is_empty() || !l.members.is_empty() {
                return Err(LbProxyError::Redirect(proto, port));
            }
        }
        if rules.len() > MAX_RULES {
            return Err(LbProxyError::TooManyRules(proto, port));
        }
        for (i, r) in rules.iter().enumerate() {
            if r.hosts.len() > MAX_HOSTS || (r.hosts.is_empty() && r.path_prefix.is_none()) {
                return Err(LbProxyError::RuleMatch(proto, port, i + 1));
            }
            if let Some(h) = r.hosts.iter().find(|h| !valid_host(h)) {
                return Err(LbProxyError::Host(h.clone()));
            }
        }
        let mut prefixes = rules.iter().filter_map(|r| r.path_prefix.as_ref());
        if let Some(p) = prefixes.find(|p| valid_path(p) && !decoded_path(p)) {
            return Err(LbProxyError::PathForm(p.clone()));
        }
        let paths = rules.iter().filter_map(|r| r.path_prefix.as_ref());
        if let Some(p) = paths.chain(http_path).find(|p| !valid_path(p)) {
            return Err(LbProxyError::Path(p.clone()));
        }
    }
    if spec.proxy.is_none() {
        return Ok(());
    }
    let spec = fully_scaled(spec);
    let rules = (spec.listeners.iter()).flat_map(|l| l.http.iter().flat_map(|h| &h.rules));
    if rules.map(|r| r.members.len()).sum::<usize>() > MAX_RULE_MEMBERS {
        return Err(LbProxyError::TooManyRuleMembers);
    }
    // 멤버마다 다른 주소를 가장 긴 글로 센다.
    let seen = std::cell::Cell::new(0u32);
    let longest = |_, _| {
        let n = seen.replace(seen.get() + 1);
        Some(MemberNic {
            ip: std::net::Ipv4Addr::new(
                255,
                255,
                100 + (n / 100 % 100) as u8,
                100 + (n % 100) as u8,
            ),
            network: String::new(),
        })
    };
    let certs = (spec.listeners.iter()).flat_map(|l| l.tls.iter().flat_map(|t| &t.certificates));
    let tls = ProxyTls {
        files: certs.map(|c| (*c, "f".repeat(64))).collect(),
        acme_thumbprint: Some("t".repeat(43)),
    };
    if haproxy_config(&spec, &tls, longest).len() > MAX_CONFIG {
        return Err(LbProxyError::TooLong);
    }
    Ok(())
}

/// OVN이 프록시를 검사하는 값: 죽은 프록시를 3초 남짓에 뺀다(설계 §5에 잰 값).
fn front_health() -> LbHealth {
    LbHealth {
        interval_secs: 1,
        timeout_secs: 1,
        rise: 2,
        fall: 2,
        http_path: None,
    }
}

impl LoadBalancer {
    /// OVN이 보는 스펙. `proxy` 방식이면 멤버가 프록시들이다. 프록시가 아직 준비되지 않았으면 전처럼 진짜 멤버로 바로 보내되, HTTP
    /// 규칙이나 TLS가 있는 리스너는 그것을 건너뛰게 되므로 비운다(연결을 거절한다).
    pub fn front_spec(&self) -> Cow<'_, LoadBalancerSpec> {
        let spec = self.effective_spec();
        if spec.proxy.is_none() {
            return spec;
        }
        let mut spec = spec.into_owned();
        spec.proxy = None;
        let state = self.status.proxy.as_ref().filter(|s| s.serving);
        for l in &mut spec.listeners {
            let only_proxy = l.http.take().is_some() | l.tls.take().is_some();
            if let Some(state) = state {
                l.members = state
                    .vms
                    .iter()
                    .filter(|p| p.phase == ProxyPhase::InService)
                    .map(|p| LbMember {
                        vm: Some(p.vm),
                        mac: Some(p.mac),
                        ip: None,
                        port: l.port,
                    })
                    .collect();
                l.health = Some(front_health());
            } else {
                if only_proxy {
                    l.members.clear();
                }
                if let Some(h) = &mut l.health {
                    h.http_path = None;
                }
            }
        }
        Cow::Owned(spec)
    }
}

/// 리스너의 frontend와 기본 backend의 이름. 규칙 `i`의 backend는 뒤에 `-r<i>`가 붙는다. 서버의 이름은 `주소:포트`다.
pub fn proxy_name(l: &LbListener) -> String {
    format!("{}-{}", l.protocol, l.port)
}

/// 프록시의 HAProxy 설정(`global`은 프록시 안의 에이전트가 쓴다). `spec`은 [`LoadBalancer::effective_spec`]이다. 사용자가 적은
/// 글은 [`LoadBalancerSpec::validate`]를 지난 호스트와 경로뿐이다. 쓸 수 있는 인증서가 하나도 없는 TLS 리스너는 열지 않는다.
pub fn haproxy_config(
    spec: &LoadBalancerSpec,
    tls: &ProxyTls,
    resolve: impl Fn(Uuid, MacAddr) -> Option<MemberNic>,
) -> String {
    // `contstats`: 긴 연결의 통신량도 끝나기 전에 센다(모니터링).
    // 머리는 10초 안에 다 와야 한다. 놀던 연결은 다시 읽을 때 바로 끊지 않는다(요청과 엇갈린다).
    let mut out = String::from(
        "defaults
  timeout connect 5s
  timeout queue 10s
  timeout client 60s
  timeout server 60s
  timeout client-fin 30s
  timeout http-request 10s
  timeout http-keep-alive 60s
  timeout tunnel 1h
  option redispatch
  option contstats
",
    );
    for l in &spec.listeners {
        let name = proxy_name(l);
        let rules = l.http.as_ref().map_or(&[][..], |h| &h.rules);
        let bind = match &l.tls {
            Some(t) => match tls_bind(t, l.http.is_some(), &tls.files) {
                Some(bind) => bind,
                None => continue,
            },
            None => String::new(),
        };
        let _ = writeln!(out, "\nfrontend {name}\n  bind 0.0.0.0:{}{bind}", l.port);
        if let Some(http) = &l.http {
            out += "  mode http\n  option idle-close-on-response\n";
            // 답은 토큰과 계정 키의 지문이므로 도전마다 설정을 바꾸지 않는다. 규칙과 리다이렉트보다 먼저다.
            if let (80, Some(thumbprint)) = (l.port, &tls.acme_thumbprint) {
                let _ = writeln!(
                    out,
                    "  acl acme path_reg ^/[.]well-known/acme-challenge/[A-Za-z0-9_-]{{1,128}}$
  http-request return status 200 content-type text/plain lf-string %[path,field(4,/)].{thumbprint} if acme"
                );
            }
            if http.redirect_https {
                out += "  http-request redirect scheme https code 308\n";
                continue;
            }
            let proto = if l.tls.is_some() { "https" } else { "http" };
            let _ = writeln!(
                out,
                "  http-request del-header Forwarded
  http-request set-header X-Forwarded-For %[src]
  http-request set-header X-Forwarded-Proto {proto}"
            );
        } else {
            out += "  mode tcp\n  option clitcpka\n  timeout client 1h\n";
        }
        // 같은 곳을 다르게 적은 요청이 규칙을 비켜 가지 않게 푼 꼴로 견준다. 멤버에는 온 그대로 보내므로, 풀 수 없거나 `..`이 있어
        // 멤버가 다르게 읽을 수 있는 경로는 거절한다.
        if rules.iter().any(|r| !r.hosts.is_empty()) {
            out += "  http-request set-var(txn.host) req.hdr(host),host_only,lower,rtrim(.)\n";
        }
        if rules.iter().any(|r| r.path_prefix.is_some()) {
            out += "  http-request set-var(txn.path) path,url_dec,regsub(/+,/,g)
  http-request deny deny_status 400 unless { var(txn.path) -m found }
  http-request deny deny_status 400 if { var(txn.path) -m reg /[.][.]?(/|$) }
";
        }
        for (i, r) in rules.iter().enumerate() {
            let rule = format!("{name}-r{i}");
            let mut when = String::new();
            // 같은 이름의 acl은 하나만 맞아도 된다.
            for h in &r.hosts {
                let h = h.to_ascii_lowercase();
                let (how, h) = match h.strip_prefix('*') {
                    Some(end) => ("end", end),
                    None => ("str", h.as_str()),
                };
                let _ = writeln!(out, "  acl {rule}-host var(txn.host) -m {how} {h}");
            }
            if !r.hosts.is_empty() {
                let _ = write!(when, " {rule}-host");
            }
            if let Some(p) = &r.path_prefix {
                let p = p.trim_end_matches('/');
                if !p.is_empty() {
                    let _ = writeln!(out, "  acl {rule}-path var(txn.path) -m str {p}");
                }
                let _ = writeln!(out, "  acl {rule}-path var(txn.path) -m beg {p}/");
                let _ = write!(when, " {rule}-path");
            }
            let _ = writeln!(out, "  use_backend {rule} if{when}");
        }
        let _ = writeln!(out, "  default_backend {name}");
        backend(&mut out, spec, l, &name, &l.members, None, &resolve);
        for (i, r) in rules.iter().enumerate() {
            let host = r.hosts.iter().find(|h| !h.starts_with('*'));
            let name = format!("{name}-r{i}");
            backend(&mut out, spec, l, &name, &r.members, host, &resolve);
        }
    }
    out
}

/// `bind` 줄의 TLS 부분. 쓸 수 있는 인증서가 없으면 `None`이다.
fn tls_bind(tls: &LbTls, http: bool, files: &HashMap<LbCertRef, String>) -> Option<String> {
    let mut certs = (tls.certificates.iter())
        .filter_map(|c| files.get(c))
        .peekable();
    certs.peek()?;
    let mut out = String::from(" ssl");
    for file in certs {
        let _ = write!(out, " crt {file}");
    }
    // 세션 티켓의 키는 앞으로의 비밀을 지키지 못하고 프록시끼리 나누지도 않는다.
    out += match tls.min_version {
        TlsVersion::Tls12 => " ssl-min-ver TLSv1.2 ciphers ECDHE+AESGCM:ECDHE+CHACHA20",
        TlsVersion::Tls13 => " ssl-min-ver TLSv1.3",
    };
    out += " no-tls-tickets";
    if http {
        out += " alpn h2,http/1.1";
    }
    Some(out)
}

fn backend(
    out: &mut String,
    spec: &LoadBalancerSpec,
    l: &LbListener,
    name: &str,
    members: &[LbMember],
    host: Option<&String>,
    resolve: &impl Fn(Uuid, MacAddr) -> Option<MemberNic>,
) {
    let _ = writeln!(out, "\nbackend {name}");
    *out += match l.http {
        Some(_) => "  mode http\n",
        None => "  mode tcp\n  option srvtcpka\n  timeout server 1h\n",
    };
    // 프록시들이 말을 맞추지 않아도, 설정을 다시 읽어도 같은 멤버를 고른다.
    *out += match spec.affinity_secs {
        Some(_) => "  balance source\n  hash-type consistent\n",
        None => "  balance roundrobin\n",
    };
    let mut check = String::new();
    if let Some(h) = &l.health {
        let _ = writeln!(out, "  timeout check {}s", h.timeout_secs);
        if let Some(path) = &h.http_path {
            let host = host.map_or("localhost", String::as_str);
            let _ = writeln!(
                out,
                "  option httpchk\n  http-check send meth GET uri {path} ver HTTP/1.1 hdr Host {host}\n  http-check expect status 200-399"
            );
        }
        check = format!(
            " check inter {}s rise {} fall {}",
            h.interval_secs, h.rise, h.fall
        );
    }
    for addr in member_addrs(members, resolve) {
        let _ = writeln!(out, "  server {addr} {addr}{check}");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::load_balancer::{LoadBalancerError, vips};

    const VM1: &str = "00000000-0000-0000-0000-000000000001";
    const MAC1: &str = "52:54:00:00:00:01";

    fn spec(v: serde_json::Value) -> LoadBalancerSpec {
        serde_json::from_value(v).unwrap()
    }

    fn web(proxy: bool) -> LoadBalancerSpec {
        let mut s = spec(json!({
            "network": "t1", "vip": "10.0.0.5",
            "proxy": {},
            "listeners": [
                { "protocol": "tcp", "port": 80,
                  "members": [{ "vm": VM1, "mac": MAC1, "port": 8080 }],
                  "health": { "http_path": "/up" },
                  "http": { "rules": [
                      { "hosts": ["Api.example.com", "*.api.example.com"], "path_prefix": "/v1/",
                        "members": [{ "ip": "10.0.0.8", "port": 81 }] },
                      { "path_prefix": "/", "members": [] }
                  ] } },
                { "protocol": "tcp", "port": 22, "members": [{ "ip": "10.0.0.9", "port": 22 }], "health": {} }
            ]
        }));
        if !proxy {
            s.proxy = None;
        }
        s
    }

    fn resolve(vm: Uuid, _: MacAddr) -> Option<MemberNic> {
        (vm.to_string() == VM1).then(|| MemberNic {
            ip: "10.0.0.11".parse().unwrap(),
            network: "t1".into(),
        })
    }

    fn lb(spec: LoadBalancerSpec) -> LoadBalancer {
        LoadBalancer::new("web", spec)
    }

    #[test]
    fn defaults_and_the_stored_form() {
        let p = web(true).proxy.unwrap();
        assert_eq!(
            (p.count, p.vcpus, p.memory_mib, p.folder),
            (2, 1, 256, None)
        );
        // 쓰지 않는 칸은 저장하지 않는다(옛 자료와 같은 글).
        let plain = spec(json!({ "network": "t1", "listeners": [
            { "protocol": "tcp", "port": 80, "health": {} }] }));
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("proxy") && !text.contains("http"), "{text}");
    }

    #[test]
    fn http_needs_the_proxy_mode_and_the_proxy_mode_needs_tcp() {
        assert_eq!(web(true).validate(), Ok(()));
        let needs = Err(LbProxyError::NeedsProxy(LbProtocol::Tcp, 80).into());
        assert_eq!(web(false).validate(), needs);
        let mut only_check = web(false);
        only_check.listeners[0].http = None;
        assert_eq!(only_check.validate(), needs);
        let mut udp = web(true);
        udp.listeners[1].protocol = LbProtocol::Udp;
        assert_eq!(
            udp.validate(),
            Err(LbProxyError::Udp(LbProtocol::Udp, 22).into())
        );
        for (count, vcpus, memory_mib) in [(1, 1, 256), (5, 1, 256), (2, 0, 256), (2, 1, 255)] {
            let mut s = web(true);
            s.proxy = Some(LbProxy {
                count,
                vcpus,
                memory_mib,
                folder: None,
            });
            assert!(s.validate().is_err(), "{count} {vcpus} {memory_mib}");
        }
    }

    #[test]
    fn text_that_could_change_the_config_is_refused() {
        let with = |host: &str, path: &str| {
            let mut s = web(true);
            let rule = &mut s.listeners[0].http.as_mut().unwrap().rules[0];
            rule.hosts = vec![host.into()];
            rule.path_prefix = Some(path.into());
            s.validate()
        };
        assert_eq!(with("a", "/"), Ok(()));
        let long = "a".repeat(64);
        for host in [
            "", "*", "*.", "a b", "a\nb", "a\"", "a#", "-a", "a-", "a..b", "a.", "*.*.a", "a:80",
            &long,
        ] {
            assert_eq!(with(host, "/"), Err(LbProxyError::Host(host.into()).into()));
        }
        for path in [
            "", "a", "/a b", "/a\nb", "/a\"", "/a'", "/a#b", "/a\\", "/a$x", "/a?b", "/한",
        ] {
            assert_eq!(with("a", path), Err(LbProxyError::Path(path.into()).into()));
            let mut s = web(true);
            s.listeners[0].health.as_mut().unwrap().http_path = Some(path.into());
            assert!(s.validate().is_err(), "{path:?}");
        }
        // 푼 요청과 견주므로 맞을 수 없는 꼴
        for path in ["/%61", "//a", "/a//", "/a/../b", "/.", "/a/."] {
            let form = LbProxyError::PathForm(path.into());
            assert_eq!(with("a", path), Err(form.into()));
        }
        assert_eq!(with("a", "/.well-known/a..b/"), Ok(()));
    }

    /// 지금은 작아도 자동 확장이 복제를 다 붙이면 프록시가 받지 못할 스펙은 처음부터 거절한다.
    #[test]
    fn the_clones_that_autoscale_may_add_are_counted() {
        let mut s = web(true);
        let source = s.listeners[0].members[0];
        let http = s.listeners[0].http.as_mut().unwrap();
        http.rules[1].members = vec![source];
        http.rules = vec![http.rules[1].clone(); MAX_RULES];
        assert_eq!(s.validate(), Ok(()));
        let scaled = |max: u8| {
            let mut s = s.clone();
            s.autoscale =
                Some(serde_json::from_value(json!({ "source": VM1, "max_clones": max })).unwrap());
            s
        };
        assert_eq!(scaled(31).validate(), Ok(()));
        let over = scaled(32);
        assert_eq!(
            over.validate(),
            Err(LbProxyError::TooManyRuleMembers.into())
        );
        assert_eq!(fully_scaled(&over).listeners[0].members.len(), 33);
        assert_eq!(fully_scaled(&over).listeners[1], over.listeners[1]);
    }

    #[test]
    fn rules_are_bounded_and_their_members_are_checked() {
        let edit = |f: &dyn Fn(&mut Vec<LbHttpRule>)| {
            let mut s = web(true);
            f(&mut s.listeners[0].http.as_mut().unwrap().rules);
            s.validate()
        };
        assert!(edit(&|r| *r = vec![r[1].clone(); MAX_RULES]).is_ok());
        assert!(edit(&|r| *r = vec![r[1].clone(); MAX_RULES + 1]).is_err());
        assert!(edit(&|r| r[1].path_prefix = None).is_err());
        assert!(edit(&|r| r[0].hosts = vec!["a".into(); MAX_HOSTS + 1]).is_err());
        assert_eq!(
            edit(&|r| r[0].members[0].port = 0),
            Err(LoadBalancerError::ZeroPort(LbProtocol::Tcp, 80))
        );
        assert_eq!(
            edit(&|r| r[0].members[0].ip = None),
            Err(LoadBalancerError::MemberShape(LbProtocol::Tcp, 80))
        );
        assert_eq!(
            edit(&|r| {
                let m = r[0].members[0];
                r[0].members.push(m)
            }),
            Err(LoadBalancerError::DuplicateMember(LbProtocol::Tcp, 80))
        );
        let many = |n: u16| {
            (1..=n)
                .map(|port| LbMember {
                    vm: None,
                    mac: None,
                    ip: Some("10.0.0.8".parse().unwrap()),
                    port,
                })
                .collect::<Vec<_>>()
        };
        assert!(edit(&|r| r[0].members = many(65)).is_err());
        assert!(
            edit(&|r| {
                r[1].members = many(64);
                *r = vec![r[1].clone(); 16]
            })
            .is_ok()
        );
        assert!(
            edit(&|r| {
                r[1].members = many(64);
                *r = vec![r[1].clone(); 17]
            })
            .is_err()
        );
    }

    /// 칸마다의 한도 안이어도 모두 채우면 프록시가 받는 크기를 넘는다.
    #[test]
    fn a_config_the_proxy_could_not_take_is_refused() {
        let mut s = web(true);
        let host = ["a".repeat(63), "b".repeat(63), "c".repeat(63)].join(".");
        let rules = &mut s.listeners[0].http.as_mut().unwrap().rules;
        *rules = vec![rules[1].clone(); MAX_RULES];
        for r in rules.iter_mut() {
            r.hosts = vec![host.clone(); MAX_HOSTS];
        }
        assert_eq!(s.validate(), Ok(()));
        for port in [81, 82] {
            let mut l = s.listeners[0].clone();
            l.port = port;
            s.listeners.push(l);
        }
        assert_eq!(s.validate(), Err(LbProxyError::TooLong.into()));
    }

    /// 프록시가 준비되기 전에는 규칙이 있는 리스너만 닫고, 준비된 뒤에는 멤버가 붙어 있는 프록시들이다.
    #[test]
    fn ovn_sees_the_proxies_only_once_they_serve() {
        let mut lb = lb(web(true));
        let vip = |lb: &LoadBalancer| {
            vips(&lb.front_spec(), LbProtocol::Tcp, |vm, mac| {
                resolve(vm, mac).or(Some(MemberNic {
                    ip: format!("10.0.0.{}", 100 + vm.as_u128() as u8)
                        .parse()
                        .unwrap(),
                    network: "t1".into(),
                }))
            })
        };
        let before = vip(&lb);
        assert_eq!(before["10.0.0.5:80"], "");
        assert_eq!(before["10.0.0.5:22"], "10.0.0.9:22");
        assert_eq!(lb.front_spec().validate(), Ok(()));

        let proxy = |n: u128, phase| LbProxyVm {
            vm: Uuid::from_u128(n),
            mac: MAC1.parse().unwrap(),
            phase,
            since: 0,
        };
        lb.status.proxy = Some(LbProxyState {
            vms: vec![
                proxy(20, ProxyPhase::InService),
                proxy(21, ProxyPhase::InService),
                proxy(22, ProxyPhase::Starting),
                proxy(23, ProxyPhase::Draining),
            ],
            serving: false,
            ..Default::default()
        });
        assert_eq!(vip(&lb), before);
        lb.status.proxy.as_mut().unwrap().serving = true;
        let after = vip(&lb);
        assert_eq!(after["10.0.0.5:80"], "10.0.0.120:80,10.0.0.121:80");
        assert_eq!(after["10.0.0.5:22"], "10.0.0.120:22,10.0.0.121:22");
        let front = lb.front_spec();
        assert_eq!(front.validate(), Ok(()));
        assert!(
            front
                .listeners
                .iter()
                .all(|l| l.health == Some(front_health()))
        );
        // 진짜 멤버는 그대로 남아 HAProxy가 쓴다.
        assert_eq!(*lb.effective_spec(), lb.spec);

        // 방식을 되돌리면 프록시가 남아 있어도 곧바로 멤버로 간다.
        let mut s = web(true);
        s.proxy = None;
        s.listeners.remove(0);
        lb.spec = s;
        assert_eq!(vip(&lb)["10.0.0.5:22"], "10.0.0.9:22");
    }

    #[test]
    fn the_config_follows_the_spec() {
        let mut s = web(true);
        let text = haproxy_config(&s, &ProxyTls::default(), resolve);
        let expected = "
frontend tcp-80
  bind 0.0.0.0:80
  mode http
  option idle-close-on-response
  http-request del-header Forwarded
  http-request set-header X-Forwarded-For %[src]
  http-request set-header X-Forwarded-Proto http
  http-request set-var(txn.host) req.hdr(host),host_only,lower,rtrim(.)
  http-request set-var(txn.path) path,url_dec,regsub(/+,/,g)
  http-request deny deny_status 400 unless { var(txn.path) -m found }
  http-request deny deny_status 400 if { var(txn.path) -m reg /[.][.]?(/|$) }
  acl tcp-80-r0-host var(txn.host) -m str api.example.com
  acl tcp-80-r0-host var(txn.host) -m end .api.example.com
  acl tcp-80-r0-path var(txn.path) -m str /v1
  acl tcp-80-r0-path var(txn.path) -m beg /v1/
  use_backend tcp-80-r0 if tcp-80-r0-host tcp-80-r0-path
  acl tcp-80-r1-path var(txn.path) -m beg /
  use_backend tcp-80-r1 if tcp-80-r1-path
  default_backend tcp-80

backend tcp-80
  mode http
  balance roundrobin
  timeout check 3s
  option httpchk
  http-check send meth GET uri /up ver HTTP/1.1 hdr Host localhost
  http-check expect status 200-399
  server 10.0.0.11:8080 10.0.0.11:8080 check inter 5s rise 2 fall 3

backend tcp-80-r0
  mode http
  balance roundrobin
  timeout check 3s
  option httpchk
  http-check send meth GET uri /up ver HTTP/1.1 hdr Host Api.example.com
  http-check expect status 200-399
  server 10.0.0.8:81 10.0.0.8:81 check inter 5s rise 2 fall 3

backend tcp-80-r1
  mode http
  balance roundrobin
  timeout check 3s
  option httpchk
  http-check send meth GET uri /up ver HTTP/1.1 hdr Host localhost
  http-check expect status 200-399

frontend tcp-22
  bind 0.0.0.0:22
  mode tcp
  option clitcpka
  timeout client 1h
  default_backend tcp-22

backend tcp-22
  mode tcp
  option srvtcpka
  timeout server 1h
  balance roundrobin
  timeout check 3s
  server 10.0.0.9:22 10.0.0.9:22 check inter 5s rise 2 fall 3
";
        let (defaults, rest) = text.split_once("\n\n").unwrap();
        assert!(defaults.starts_with("defaults\n"), "{defaults}");
        assert_eq!(format!("\n{rest}"), expected);

        s.affinity_secs = Some(60);
        s.listeners[0].health = None;
        let text = haproxy_config(&s, &ProxyTls::default(), |_, _| None);
        assert!(text.contains("  balance source\n  hash-type consistent\n"));
        // 찾지 못한 NIC는 빠진다.
        assert!(!text.contains("10.0.0.11"));
        assert!(text.contains("  server 10.0.0.8:81 10.0.0.8:81\n"));
    }

    /// 80은 443으로 보내고, 443은 인증서 둘로 TLS를 푼다.
    fn https() -> LoadBalancerSpec {
        let mut s = web(true);
        let certificates = vec![
            LbCertRef::Acme(Uuid::from_u128(1)),
            LbCertRef::Uploaded(Uuid::from_u128(2)),
        ];
        let l = &mut s.listeners;
        l[1] = l[0].clone();
        l[1].port = 443;
        l[1].tls = Some(LbTls {
            certificates,
            min_version: TlsVersion::Tls12,
        });
        l[0].members.clear();
        l[0].health = None;
        l[0].http = Some(LbHttp {
            rules: vec![],
            redirect_https: true,
        });
        s
    }

    #[test]
    fn tls_is_checked() {
        assert_eq!(https().validate(), Ok(()));
        let edit = |f: &dyn Fn(&mut LoadBalancerSpec)| {
            let mut s = https();
            f(&mut s);
            s.validate()
        };
        let certificates = Err(LbProxyError::Certificates(LbProtocol::Tcp, 443).into());
        let certs = |n: u128| {
            (0..n)
                .map(|i| LbCertRef::Acme(Uuid::from_u128(i)))
                .collect()
        };
        for list in [certs(0), certs(17), vec![LbCertRef::Acme(Uuid::nil()); 2]] {
            let got = edit(&|s| s.listeners[1].tls.as_mut().unwrap().certificates = list.clone());
            assert_eq!(got, certificates);
        }
        // 규칙 없이 TLS만 푸는 TCP 리스너
        assert_eq!(edit(&|s| s.listeners[1].http = None), Ok(()));
        let redirect = Err(LbProxyError::Redirect(LbProtocol::Tcp, 80).into());
        assert_eq!(edit(&|s| s.listeners[1].port = 8443), redirect);
        assert_eq!(
            edit(&|s| s.listeners[0].members = s.listeners[1].members.clone()),
            redirect
        );
        assert_eq!(
            edit(
                &|s| s.listeners[0].http = s.listeners[1].http.clone().map(|mut h| {
                    h.redirect_https = true;
                    h
                })
            ),
            redirect
        );
        let mut plain = https();
        plain.listeners.remove(0);
        plain.listeners[0].http = None;
        plain.listeners[0].health = None;
        plain.proxy = None;
        let needs = Err(LbProxyError::NeedsProxy(LbProtocol::Tcp, 443).into());
        assert_eq!(plain.validate(), needs);
    }

    /// 프록시가 준비되기 전에 TLS 리스너의 포트로 멤버의 평문이 나가지 않는다.
    #[test]
    fn a_tls_listener_is_closed_until_the_proxies_serve() {
        let mut lb = lb(https());
        lb.spec.listeners[1].http = None;
        let front = lb.front_spec();
        assert!(
            front
                .listeners
                .iter()
                .all(|l| l.members.is_empty() && l.tls.is_none())
        );
    }

    #[test]
    fn the_config_opens_tls_only_with_a_certificate() {
        let s = https();
        let mut tls = ProxyTls {
            acme_thumbprint: Some("Thumb_-1".into()),
            ..Default::default()
        };
        // 첫 인증서를 받기 전에도 80은 열려 있어 도전에 답한다.
        let text = haproxy_config(&s, &tls, resolve);
        let (_, listeners) = text.split_once("\n\n").unwrap();
        assert_eq!(
            listeners,
            "frontend tcp-80
  bind 0.0.0.0:80
  mode http
  option idle-close-on-response
  acl acme path_reg ^/[.]well-known/acme-challenge/[A-Za-z0-9_-]{1,128}$
  http-request return status 200 content-type text/plain lf-string %[path,field(4,/)].Thumb_-1 if acme
  http-request redirect scheme https code 308
"
        );
        tls.files
            .insert(LbCertRef::Uploaded(Uuid::from_u128(2)), "b.pem".into());
        let bind = |s: &LoadBalancerSpec, tls: &ProxyTls| {
            let text = haproxy_config(s, tls, resolve);
            let line = text.lines().find(|l| l.contains(":443")).unwrap();
            line.trim().to_string()
        };
        assert_eq!(
            bind(&s, &tls),
            "bind 0.0.0.0:443 ssl crt b.pem ssl-min-ver TLSv1.2 ciphers ECDHE+AESGCM:ECDHE+CHACHA20 no-tls-tickets alpn h2,http/1.1"
        );
        tls.files
            .insert(LbCertRef::Acme(Uuid::from_u128(1)), "a.pem".into());
        assert!(bind(&s, &tls).contains(" crt a.pem crt b.pem "));
        let text = haproxy_config(&s, &tls, resolve);
        assert!(
            text.contains("X-Forwarded-Proto https\n") && text.contains("\nbackend tcp-443-r1\n")
        );
        let mut tcp = s.clone();
        tcp.listeners[1].http = None;
        tcp.listeners[1].tls.as_mut().unwrap().min_version = TlsVersion::Tls13;
        assert_eq!(
            bind(&tcp, &tls),
            "bind 0.0.0.0:443 ssl crt a.pem crt b.pem ssl-min-ver TLSv1.3 no-tls-tickets"
        );
    }
}
