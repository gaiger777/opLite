//! 인증 영역. 로컬 사용자 말고 바깥 디렉터리(LDAP)나 OIDC·SAML 제공자로 로그인하게 한다. 리소스 이름이 영역 이름이고,
//! 그 영역으로 로그인한 사용자는 `<사용자>@<영역>` 이름의 외부 사용자가 된다.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::auth::Role;
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};

pub type Realm = Resource<RealmSpec, RealmStatus>;

/// 로컬 사용자의 영역 이름. 리소스로 만들 수 없다.
pub const LOCAL_REALM: &str = "local";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealmSpec {
    /// 로그인 화면에 보일 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    pub backend: RealmBackend,
    /// 그룹에서 역할 정하기
    #[serde(default)]
    pub roles: RoleMapping,
    /// SCIM 프로비저닝(계획 193). 있으면 켜져 있다. 없으면 쓰지 않는다(옛 노드가 읽을 수 있게 — 기능 `saml-scim`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scim: Option<ScimAccess>,
}

impl ResourceSpec for RealmSpec {
    const KIND: Kind = Kind::Realm;
    type Status = RealmStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RealmStatus {
    /// SCIM 요청을 마지막으로 받은 때(유닉스 초, 60초에 한 번까지 적는다)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scim_last_request_at: Option<u64>,
}

/// 영역이 사용자를 확인하는 방법
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RealmBackend {
    Ldap(LdapRealm),
    Oidc(OidcRealm),
    Saml(SamlRealm),
}

/// LDAP 디렉터리. `ldap://`는 StartTLS를 반드시 쓰고, `ldaps://`는 처음부터 TLS다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LdapRealm {
    /// `ldap://host[:port]` 또는 `ldaps://host[:port]`
    pub url: String,
    /// 사용자를 찾을 때 바인드할 서비스 계정. 없으면 익명으로 찾는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bind_dn: Option<String>,
    /// 서비스 계정 비밀번호. API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bind_password: Option<String>,
    /// 사용자를 찾을 기준 DN(subtree)
    pub base_dn: String,
    /// 사용자 찾기 필터. `{username}`이 이스케이프된 로그인 이름으로 바뀐다.
    #[serde(default = "default_user_filter")]
    pub user_filter: String,
    /// 그룹 DN을 담은 사용자 항목의 속성
    #[serde(default = "default_group_attr")]
    pub group_attr: String,
    /// 서버 인증서를 확인할 CA(PEM). 없으면 시스템 루트
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_pem: Option<String>,
    /// 연결과 작업마다의 시간 제한(초)
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

// 서비스 계정 비밀번호가 로그에 나가지 않게 가린다.
impl std::fmt::Debug for LdapRealm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LdapRealm")
            .field("url", &self.url)
            .field("bind_dn", &self.bind_dn)
            .field("bind_password", &self.bind_password.as_ref().map(|_| "***"))
            .field("base_dn", &self.base_dn)
            .field("user_filter", &self.user_filter)
            .field("group_attr", &self.group_attr)
            .field("ca_pem", &self.ca_pem)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

/// 사용자 찾기 필터의 기본값
pub const DEFAULT_USER_FILTER: &str = "(&(objectClass=person)(uid={username}))";
/// 그룹 속성의 기본값
pub const DEFAULT_GROUP_ATTR: &str = "memberOf";
/// 시간 제한의 기본값(초)
pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// OpenID Connect 제공자(IdP). 브라우저가 IdP에서 로그인하고(인증 코드 흐름과 PKCE) 돌아온다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OidcRealm {
    /// `https://host[:port][/path]`. discovery 문서의 `issuer`와 글자 그대로 같아야 한다.
    pub issuer: String,
    pub client_id: String,
    /// 기밀 클라이언트의 비밀. 공개 클라이언트면 없다. API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub client_secret: Option<String>,
    /// 요청할 scope. `openid`가 있어야 한다.
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    /// 사용자 이름을 담은 클레임
    #[serde(default = "default_username_claim")]
    pub username_claim: String,
    /// 그룹(문자열 배열)을 담은 클레임
    #[serde(default = "default_groups_claim")]
    pub groups_claim: String,
    /// IdP 인증서를 확인할 CA(PEM). 없으면 시스템 루트
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_pem: Option<String>,
    /// IdP 요청마다의 시간 제한(초)
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

// 클라이언트 비밀이 로그에 나가지 않게 가린다.
impl std::fmt::Debug for OidcRealm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcRealm")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "***"))
            .field("scopes", &self.scopes)
            .field("username_claim", &self.username_claim)
            .field("groups_claim", &self.groups_claim)
            .field("ca_pem", &self.ca_pem)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

/// OIDC scope의 기본값
pub const DEFAULT_SCOPES: [&str; 3] = ["openid", "profile", "email"];
/// 사용자 이름 클레임의 기본값
pub const DEFAULT_USERNAME_CLAIM: &str = "preferred_username";
/// 그룹 클레임의 기본값
pub const DEFAULT_GROUPS_CLAIM: &str = "groups";

fn default_scopes() -> Vec<String> {
    DEFAULT_SCOPES.iter().map(|s| s.to_string()).collect()
}

fn default_username_claim() -> String {
    DEFAULT_USERNAME_CLAIM.into()
}

fn default_groups_claim() -> String {
    DEFAULT_GROUPS_CLAIM.into()
}

fn default_user_filter() -> String {
    DEFAULT_USER_FILTER.into()
}

fn default_group_attr() -> String {
    DEFAULT_GROUP_ATTR.into()
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

/// SAML 2.0 제공자(IdP, 계획 193). 브라우저가 IdP에서 로그인하고 서명한 응답을 가지고 돌아온다. 비밀이 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SamlRealm {
    /// IdP의 entityID. 응답의 `Issuer`와 글자 그대로 같아야 한다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub idp_entity_id: String,
    /// 로그인 요청을 보낼 IdP 주소(HTTP-Redirect 바인딩, `https://`)
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub sso_url: String,
    /// IdP의 서명 인증서(PEM) 1~[`MAX_SAML_CERTIFICATES`]개. 이 키로 한 서명만 받는다. 새 인증서로 바꾸기 전에 함께 넣어 둘 수 있다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub certificates: Vec<String>,
    /// 우리 쪽 entityID(IdP에 등록하는 이름). 없으면 [`SamlRealm::sp_entity_id`]의 기본값
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sp_entity_id: Option<String>,
    /// 사용자 이름을 담은 속성(`Name`이나 `FriendlyName`). 없으면 NameID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub username_attribute: Option<String>,
    /// 그룹을 담은 속성(`Name`이나 `FriendlyName`)
    #[serde(default = "default_groups_claim")]
    pub groups_attribute: String,
    /// IdP 메타데이터(XML). 요청에만 있고 저장하지 않는다: 서버가 `idp_entity_id`·`sso_url`·`certificates` 가운데 빈 것을 채운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metadata_xml: Option<String>,
}

/// 영역 하나에 등록할 IdP 서명 인증서의 최대 수
pub const MAX_SAML_CERTIFICATES: usize = 4;
/// SAML entityID의 최대 길이(SAML 2.0 core §8.3.6)
pub const MAX_ENTITY_ID: usize = 1024;

impl SamlRealm {
    /// 영역 `id`의 우리 쪽 entityID. 기본값은 영역마다 달라서 다른 영역·클러스터에 준 응답이 통하지 않는다.
    pub fn sp_entity_id(&self, id: Uuid) -> String {
        self.sp_entity_id
            .clone()
            .unwrap_or_else(|| format!("urn:orbivisor:{id}"))
    }
}

/// SCIM 프로비저닝(계획 193): IdP가 이 영역의 사용자와 그룹을 넣고 빼는 데 쓰는 토큰들
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScimAccess {
    /// 1~[`MAX_SCIM_TOKENS`]개. 둘이면 하나를 바꾸는 중이다.
    pub tokens: Vec<ScimToken>,
}

/// 영역의 SCIM 토큰. 비밀 값은 해시만 저장한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScimToken {
    pub id: Uuid,
    /// 비밀 값의 SHA-256 (16진수)
    pub secret_hash: String,
    /// 만든 때(유닉스 초)
    pub created_at: u64,
    /// 만료 시각(유닉스 초)
    pub expires_at: u64,
}

/// 영역 하나의 SCIM 토큰 최대 수
pub const MAX_SCIM_TOKENS: usize = 2;

/// 그룹에서 역할 정하기
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RoleMapping {
    #[serde(default)]
    pub groups: Vec<GroupRole>,
    /// 맞는 그룹이 없을 때의 역할. 없으면 로그인을 거절한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub default: Option<Role>,
}

/// 이 그룹(보통 DN)에 든 사용자는 이 역할
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GroupRole {
    pub group: String,
    pub role: Role,
}

impl RoleMapping {
    /// 사용자 그룹에 맞는 매핑 가운데 가장 높은 역할. 그룹은 앞뒤 공백을 떼고 ASCII 대소문자를
    /// 무시해 비교한다. 맞는 것이 없으면 `default`.
    pub fn role_for(&self, groups: &[String]) -> Option<Role> {
        self.groups
            .iter()
            .filter(|m| groups.iter().any(|g| same_group(g, &m.group)))
            .map(|m| m.role)
            .max_by_key(|r| rank(*r))
            .or(self.default)
    }
}

/// 디렉터리 그룹 이름 비교: 앞뒤 공백을 떼고 ASCII 대소문자를 무시한다. 역할 매핑과 로컬 그룹의 외부 그룹
/// 연결(계획 62)이 같은 규칙을 쓴다.
pub fn same_group(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// 역할의 높이: admin > operator > auditor > viewer > none
fn rank(role: Role) -> u8 {
    match role {
        Role::Admin => 4,
        Role::Operator => 3,
        Role::Auditor => 2,
        Role::Viewer => 1,
        Role::None => 0,
    }
}

impl RealmSpec {
    pub fn validate(&self) -> Result<(), RealmError> {
        match &self.backend {
            RealmBackend::Ldap(ldap) => ldap.validate()?,
            RealmBackend::Oidc(oidc) => oidc.validate()?,
            RealmBackend::Saml(saml) => saml.validate()?,
        }
        // LDAP은 로그인할 때 디렉터리를 바로 본다.
        if self.scim.is_some() && matches!(self.backend, RealmBackend::Ldap(_)) {
            return Err(RealmError::ScimNeedsSso);
        }
        if self.roles.groups.iter().any(|m| m.group.trim().is_empty()) {
            return Err(RealmError::EmptyGroup);
        }
        Ok(())
    }
}

impl LdapRealm {
    fn validate(&self) -> Result<(), RealmError> {
        if !ldap_url_has_host(&self.url) {
            return Err(RealmError::Url);
        }
        if self.base_dn.trim().is_empty() {
            return Err(RealmError::BaseDn);
        }
        if self.user_filter.matches("{username}").count() != 1 {
            return Err(RealmError::UserFilter);
        }
        if self.group_attr.trim().is_empty() {
            return Err(RealmError::GroupAttr);
        }
        if self.bind_password.is_some() && self.bind_dn.is_none() {
            return Err(RealmError::BindPasswordWithoutDn);
        }
        if self.bind_dn.is_some() && self.bind_password.as_deref().unwrap_or("").is_empty() {
            return Err(RealmError::BindDnWithoutPassword);
        }
        if !(1..=30).contains(&self.timeout_secs) {
            return Err(RealmError::Timeout);
        }
        Ok(())
    }
}

impl OidcRealm {
    fn validate(&self) -> Result<(), RealmError> {
        if !https_url_has_host(&self.issuer) {
            return Err(RealmError::Issuer);
        }
        if self.client_id.trim().is_empty() {
            return Err(RealmError::ClientId);
        }
        if !self.scopes.iter().any(|s| s == "openid")
            || self
                .scopes
                .iter()
                .any(|s| s.is_empty() || s.chars().any(char::is_whitespace))
        {
            return Err(RealmError::Scopes);
        }
        if self.username_claim.trim().is_empty() {
            return Err(RealmError::UsernameClaim);
        }
        if self.groups_claim.trim().is_empty() {
            return Err(RealmError::GroupsClaim);
        }
        if !(1..=30).contains(&self.timeout_secs) {
            return Err(RealmError::OidcTimeout);
        }
        Ok(())
    }
}

impl SamlRealm {
    fn validate(&self) -> Result<(), RealmError> {
        let entity_ok = |id: &str| {
            !id.trim().is_empty()
                && id.chars().count() <= MAX_ENTITY_ID
                && !id.chars().any(char::is_control)
        };
        if !entity_ok(&self.idp_entity_id) {
            return Err(RealmError::IdpEntityId);
        }
        if self
            .sp_entity_id
            .as_deref()
            .is_some_and(|id| !entity_ok(id))
        {
            return Err(RealmError::SpEntityId);
        }
        // 구글 같은 IdP의 주소에는 쿼리가 있다.
        if self.sso_url.contains('#')
            || !https_url_has_host(self.sso_url.split('?').next().unwrap_or_default())
            || self.sso_url.chars().any(char::is_whitespace)
        {
            return Err(RealmError::SsoUrl);
        }
        if !(1..=MAX_SAML_CERTIFICATES).contains(&self.certificates.len()) {
            return Err(RealmError::Certificates);
        }
        if self
            .username_attribute
            .as_deref()
            .is_some_and(|a| a.trim().is_empty())
        {
            return Err(RealmError::UsernameAttribute);
        }
        if self.groups_attribute.trim().is_empty() {
            return Err(RealmError::GroupsAttribute);
        }
        Ok(())
    }
}

/// `https://`로 시작하고 호스트가 있으며 쿼리·조각·공백이 없는지
fn https_url_has_host(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if url.contains(['?', '#']) || url.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    // 사용자 정보는 받지 않는다.
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        // [IPv6]:port
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    !host.is_empty()
}

/// `ldap://` 또는 `ldaps://`로 시작하고 호스트가 있는지
fn ldap_url_has_host(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("ldaps://")
        .or_else(|| url.strip_prefix("ldap://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        // [IPv6]:port
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    !host.is_empty()
}

/// 영역 이름 규칙: 리소스 이름 규칙이고 `local`이 아니며 UUID로 풀리지 않는다(API가 id로 읽는다).
pub fn validate_realm_name(name: &str) -> Result<(), RealmError> {
    validate_name(name)?;
    if name == LOCAL_REALM {
        return Err(RealmError::ReservedName);
    }
    if uuid::Uuid::try_parse(name).is_ok() {
        return Err(RealmError::LooksLikeId(name.to_string()));
    }
    Ok(())
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RealmError {
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("the realm name \"local\" is reserved for local users")]
    ReservedName,
    #[error("invalid name {0:?}: names must not look like an id")]
    LooksLikeId(String),
    #[error("url must be ldap://host[:port] or ldaps://host[:port]")]
    Url,
    #[error("base_dn must not be empty")]
    BaseDn,
    #[error("user_filter must contain {{username}} exactly once")]
    UserFilter,
    #[error("group_attr must not be empty")]
    GroupAttr,
    #[error("bind_password needs bind_dn")]
    BindPasswordWithoutDn,
    #[error("bind_dn needs bind_password; remove bind_dn for an anonymous search")]
    BindDnWithoutPassword,
    #[error("timeout_secs must be between 1 and 30")]
    Timeout,
    #[error("issuer must be an https:// URL with a host and no query or fragment")]
    Issuer,
    #[error("client_id must not be empty")]
    ClientId,
    #[error("scopes must include openid, and each scope must be non-empty without spaces")]
    Scopes,
    #[error("username_claim must not be empty")]
    UsernameClaim,
    #[error("groups_claim must not be empty")]
    GroupsClaim,
    #[error("timeout_secs must be between 1 and 30")]
    OidcTimeout,
    #[error("roles.groups[].group must not be empty")]
    EmptyGroup,
    #[error(
        "idp_entity_id must be 1-{MAX_ENTITY_ID} characters (the entityID of the identity provider)"
    )]
    IdpEntityId,
    #[error("sp_entity_id must be 1-{MAX_ENTITY_ID} characters")]
    SpEntityId,
    #[error("sso_url must be an https:// URL with a host and no fragment")]
    SsoUrl,
    #[error("certificates must have 1-{MAX_SAML_CERTIFICATES} PEM certificates")]
    Certificates,
    #[error("username_attribute must not be empty; remove it to use the NameID")]
    UsernameAttribute,
    #[error("groups_attribute must not be empty")]
    GroupsAttribute,
    #[error("SCIM provisioning needs an OIDC or SAML realm")]
    ScimNeedsSso,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ldap() -> LdapRealm {
        serde_json::from_value(json!({
            "url": "ldaps://ldap.example.com",
            "base_dn": "dc=example,dc=com"
        }))
        .unwrap()
    }

    fn spec(ldap: LdapRealm) -> RealmSpec {
        RealmSpec {
            display: None,
            backend: RealmBackend::Ldap(ldap),
            roles: RoleMapping::default(),
            scim: None,
        }
    }

    #[test]
    fn kind_is_realm() {
        assert_eq!(RealmSpec::KIND, Kind::Realm);
        assert_eq!(serde_json::to_value(Kind::Realm).unwrap(), "realm");
    }

    #[test]
    fn ldap_fields_have_defaults() {
        let l = ldap();
        assert_eq!(l.user_filter, "(&(objectClass=person)(uid={username}))");
        assert_eq!(l.group_attr, "memberOf");
        assert_eq!(l.timeout_secs, 10);
        assert_eq!(l.bind_dn, None);
        assert_eq!(l.bind_password, None);
        assert_eq!(l.ca_pem, None);
    }

    #[test]
    fn realm_spec_round_trips_as_tagged_json() {
        let full = json!({
            "display": "Corp",
            "backend": {
                "kind": "ldap",
                "url": "ldap://ldap.example.com:389",
                "bind_dn": "cn=svc,dc=example,dc=com",
                "bind_password": "s3cret",
                "base_dn": "dc=example,dc=com",
                "user_filter": "(sAMAccountName={username})",
                "group_attr": "memberOf",
                "ca_pem": "-----BEGIN CERTIFICATE-----",
                "timeout_secs": 5
            },
            "roles": {
                "groups": [{ "group": "cn=admins,dc=example,dc=com", "role": "admin" }],
                "default": "viewer"
            }
        });
        let s: RealmSpec = serde_json::from_value(full.clone()).unwrap();
        let RealmBackend::Ldap(l) = &s.backend else {
            panic!("not ldap: {s:?}");
        };
        assert_eq!(l.bind_password.as_deref(), Some("s3cret"));
        assert_eq!(l.timeout_secs, 5);
        assert_eq!(s.roles.default, Some(Role::Viewer));
        assert_eq!(serde_json::to_value(&s).unwrap(), full);

        // 없는 선택 필드는 쓰지 않는다.
        let small = spec(ldap());
        let json = serde_json::to_value(&small).unwrap();
        assert_eq!(
            json,
            json!({
                "backend": {
                    "kind": "ldap",
                    "url": "ldaps://ldap.example.com",
                    "base_dn": "dc=example,dc=com",
                    "user_filter": "(&(objectClass=person)(uid={username}))",
                    "group_attr": "memberOf",
                    "timeout_secs": 10
                },
                "roles": { "groups": [] }
            })
        );
        assert_eq!(serde_json::from_value::<RealmSpec>(json).unwrap(), small);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let backend = json!({ "kind": "ldap", "url": "ldaps://h", "base_dn": "dc=x" });
        let ok = json!({ "backend": backend });
        assert!(serde_json::from_value::<RealmSpec>(ok).is_ok());

        let mut extra_spec = json!({ "backend": backend });
        extra_spec["bogus"] = json!(1);
        let mut extra_ldap = backend.clone();
        extra_ldap["bogus"] = json!(1);
        let mut extra_kind = backend.clone();
        extra_kind["kind"] = json!("saml");
        for bad in [
            extra_spec,
            json!({ "backend": extra_ldap }),
            json!({ "backend": extra_kind }),
            json!({ "backend": backend, "roles": { "bogus": [] } }),
            json!({ "backend": backend, "roles": { "groups": [{ "group": "g", "role": "admin", "x": 1 }] } }),
        ] {
            assert!(
                serde_json::from_value::<RealmSpec>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn validates_ldap_realms() {
        assert_eq!(spec(ldap()).validate(), Ok(()));
        for url in [
            "ldap://h",
            "ldaps://h:636",
            "ldap://10.0.0.1:389/",
            "ldaps://[::1]:636",
        ] {
            let l = LdapRealm {
                url: url.into(),
                ..ldap()
            };
            assert_eq!(spec(l).validate(), Ok(()), "{url}");
        }
        for url in [
            "",
            "h",
            "http://h",
            "ldap://",
            "ldaps://:636",
            "ldaps:///dc=x",
            "ldaps://[]:636",
        ] {
            let l = LdapRealm {
                url: url.into(),
                ..ldap()
            };
            assert_eq!(spec(l).validate(), Err(RealmError::Url), "{url}");
        }

        let cases = [
            (
                LdapRealm {
                    base_dn: " ".into(),
                    ..ldap()
                },
                RealmError::BaseDn,
            ),
            (
                LdapRealm {
                    user_filter: "(uid=x)".into(),
                    ..ldap()
                },
                RealmError::UserFilter,
            ),
            (
                LdapRealm {
                    user_filter: "(|(uid={username})(mail={username}))".into(),
                    ..ldap()
                },
                RealmError::UserFilter,
            ),
            (
                LdapRealm {
                    group_attr: "".into(),
                    ..ldap()
                },
                RealmError::GroupAttr,
            ),
            (
                LdapRealm {
                    bind_password: Some("p".into()),
                    ..ldap()
                },
                RealmError::BindPasswordWithoutDn,
            ),
            (
                LdapRealm {
                    timeout_secs: 0,
                    ..ldap()
                },
                RealmError::Timeout,
            ),
            (
                LdapRealm {
                    timeout_secs: 31,
                    ..ldap()
                },
                RealmError::Timeout,
            ),
        ];
        for (l, err) in cases {
            assert_eq!(spec(l.clone()).validate(), Err(err), "{l:?}");
        }

        // 경계값과 서비스 계정
        for timeout_secs in [1, 30] {
            let l = LdapRealm {
                timeout_secs,
                ..ldap()
            };
            assert_eq!(spec(l).validate(), Ok(()));
        }
        // 전체 마감(timeout_secs × 4 + 1초)이 121초를 넘지 않는다.
        assert_eq!(
            RealmError::Timeout.to_string(),
            "timeout_secs must be between 1 and 30"
        );
        let l = LdapRealm {
            bind_dn: Some("cn=svc".into()),
            bind_password: Some("p".into()),
            ..ldap()
        };
        assert_eq!(spec(l).validate(), Ok(()));
        // bind_dn이 있으면 비밀번호도 있어야 한다. 익명 검색은 둘 다 없을 때만이다.
        for bind_password in [None, Some(String::new())] {
            let l = LdapRealm {
                bind_dn: Some("cn=svc".into()),
                bind_password,
                ..ldap()
            };
            assert_eq!(spec(l).validate(), Err(RealmError::BindDnWithoutPassword));
        }
        assert_eq!(
            RealmError::BindDnWithoutPassword.to_string(),
            "bind_dn needs bind_password; remove bind_dn for an anonymous search"
        );

        let mut s = spec(ldap());
        s.roles.groups.push(GroupRole {
            group: "  ".into(),
            role: Role::Admin,
        });
        assert_eq!(s.validate(), Err(RealmError::EmptyGroup));
    }

    fn oidc() -> OidcRealm {
        serde_json::from_value(json!({
            "issuer": "https://idp.example.com/realms/corp",
            "client_id": "oplite"
        }))
        .unwrap()
    }

    fn oidc_spec(oidc: OidcRealm) -> RealmSpec {
        RealmSpec {
            display: None,
            backend: RealmBackend::Oidc(oidc),
            roles: RoleMapping::default(),
            scim: None,
        }
    }

    #[test]
    fn oidc_fields_have_defaults() {
        let o = oidc();
        assert_eq!(o.scopes, ["openid", "profile", "email"]);
        assert_eq!(o.username_claim, "preferred_username");
        assert_eq!(o.groups_claim, "groups");
        assert_eq!(o.timeout_secs, 10);
        assert_eq!(o.client_secret, None);
        assert_eq!(o.ca_pem, None);
    }

    #[test]
    fn oidc_realm_round_trips_as_tagged_json() {
        let full = json!({
            "display": "Okta",
            "backend": {
                "kind": "oidc",
                "issuer": "https://corp.okta.com/",
                "client_id": "0oa1",
                "client_secret": "s3cret",
                "scopes": ["openid", "groups"],
                "username_claim": "email",
                "groups_claim": "roles",
                "ca_pem": "-----BEGIN CERTIFICATE-----",
                "timeout_secs": 60
            },
            "roles": {
                "groups": [{ "group": "opl-admins", "role": "admin" }]
            }
        });
        let s: RealmSpec = serde_json::from_value(full.clone()).unwrap();
        let RealmBackend::Oidc(o) = &s.backend else {
            panic!("not oidc: {s:?}");
        };
        assert_eq!(o.client_secret.as_deref(), Some("s3cret"));
        assert_eq!(o.issuer, "https://corp.okta.com/");
        assert_eq!(serde_json::to_value(&s).unwrap(), full);

        // 없는 선택 필드는 쓰지 않는다.
        let small = oidc_spec(oidc());
        let json = serde_json::to_value(&small).unwrap();
        assert_eq!(
            json,
            json!({
                "backend": {
                    "kind": "oidc",
                    "issuer": "https://idp.example.com/realms/corp",
                    "client_id": "oplite",
                    "scopes": ["openid", "profile", "email"],
                    "username_claim": "preferred_username",
                    "groups_claim": "groups",
                    "timeout_secs": 10
                },
                "roles": { "groups": [] }
            })
        );
        assert_eq!(serde_json::from_value::<RealmSpec>(json).unwrap(), small);

        // 모르는 필드와 LDAP 필드는 받지 않는다.
        for (field, value) in [("bogus", json!(1)), ("url", json!("ldaps://h"))] {
            let mut bad =
                json!({ "backend": { "kind": "oidc", "issuer": "https://h", "client_id": "c" } });
            bad["backend"][field] = value;
            assert!(
                serde_json::from_value::<RealmSpec>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        for missing in ["issuer", "client_id"] {
            let mut bad =
                json!({ "backend": { "kind": "oidc", "issuer": "https://h", "client_id": "c" } });
            bad["backend"].as_object_mut().unwrap().remove(missing);
            assert!(
                serde_json::from_value::<RealmSpec>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn validates_oidc_realms() {
        assert_eq!(oidc_spec(oidc()).validate(), Ok(()));
        for issuer in [
            "https://h",
            "https://h/",
            "https://h:8443/realms/corp",
            "https://10.0.0.1",
            "https://[::1]:8443/x",
        ] {
            let o = OidcRealm {
                issuer: issuer.into(),
                ..oidc()
            };
            assert_eq!(oidc_spec(o).validate(), Ok(()), "{issuer}");
        }
        for issuer in [
            "",
            "h",
            "http://h",
            "https://",
            "https:///x",
            "https://:443",
            "https://[]:443",
            "https://h?x=1",
            "https://h/#frag",
            "https://u@h",
            "https://h /x",
            " https://h",
        ] {
            let o = OidcRealm {
                issuer: issuer.into(),
                ..oidc()
            };
            assert_eq!(oidc_spec(o).validate(), Err(RealmError::Issuer), "{issuer}");
        }

        let scopes = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for good in [scopes(&["openid"]), scopes(&["email", "openid", "groups"])] {
            let o = OidcRealm {
                scopes: good.clone(),
                ..oidc()
            };
            assert_eq!(oidc_spec(o).validate(), Ok(()), "{good:?}");
        }
        for bad in [
            scopes(&[]),
            scopes(&["profile", "email"]),
            scopes(&["OpenID"]),
            scopes(&["openid", ""]),
            scopes(&["openid", "a b"]),
            scopes(&["openid profile"]),
        ] {
            let o = OidcRealm {
                scopes: bad.clone(),
                ..oidc()
            };
            assert_eq!(oidc_spec(o).validate(), Err(RealmError::Scopes), "{bad:?}");
        }

        let cases = [
            (
                OidcRealm {
                    client_id: " ".into(),
                    ..oidc()
                },
                RealmError::ClientId,
            ),
            (
                OidcRealm {
                    username_claim: "".into(),
                    ..oidc()
                },
                RealmError::UsernameClaim,
            ),
            (
                OidcRealm {
                    groups_claim: " ".into(),
                    ..oidc()
                },
                RealmError::GroupsClaim,
            ),
            (
                OidcRealm {
                    timeout_secs: 0,
                    ..oidc()
                },
                RealmError::OidcTimeout,
            ),
            (
                OidcRealm {
                    timeout_secs: 31,
                    ..oidc()
                },
                RealmError::OidcTimeout,
            ),
        ];
        for (o, err) in cases {
            assert_eq!(oidc_spec(o.clone()).validate(), Err(err), "{o:?}");
        }
        for timeout_secs in [1, 30] {
            let o = OidcRealm {
                timeout_secs,
                ..oidc()
            };
            assert_eq!(oidc_spec(o).validate(), Ok(()));
        }
        assert_eq!(
            RealmError::OidcTimeout.to_string(),
            "timeout_secs must be between 1 and 30"
        );
        // 공개 클라이언트(비밀 없음)와 기밀 클라이언트 모두 된다.
        let o = OidcRealm {
            client_secret: Some("s".into()),
            ..oidc()
        };
        assert_eq!(oidc_spec(o).validate(), Ok(()));

        let mut s = oidc_spec(oidc());
        s.roles.groups.push(GroupRole {
            group: "".into(),
            role: Role::Admin,
        });
        assert_eq!(s.validate(), Err(RealmError::EmptyGroup));
    }

    fn saml() -> SamlRealm {
        serde_json::from_value(json!({
            "idp_entity_id": "https://idp.example.com/saml",
            "sso_url": "https://idp.example.com/sso?idpid=C01",
            "certificates": ["pem"]
        }))
        .unwrap()
    }

    /// 계획 193. SCIM 칸이 없으면 쓰지 않아 옛 노드도 읽는다.
    #[test]
    fn saml_realm_round_trips_as_tagged_json() {
        let min = json!({
            "backend": {
                "kind": "saml",
                "idp_entity_id": "https://idp.example.com/saml",
                "sso_url": "https://idp.example.com/sso?idpid=C01",
                "certificates": ["pem"],
                "groups_attribute": "groups"
            },
            "roles": { "groups": [] }
        });
        let s: RealmSpec = serde_json::from_value(min.clone()).unwrap();
        assert_eq!(s.backend, RealmBackend::Saml(saml()));
        assert_eq!(serde_json::to_value(&s).unwrap(), min);
        // 우리 쪽 이름은 영역마다 다르고, 정하면 그것을 쓴다.
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        assert_eq!(saml().sp_entity_id(a), format!("urn:orbivisor:{a}"));
        assert_ne!(saml().sp_entity_id(a), saml().sp_entity_id(b));
        let own = SamlRealm {
            sp_entity_id: Some("https://sp".into()),
            ..saml()
        };
        assert_eq!(own.sp_entity_id(a), "https://sp");
    }

    #[test]
    fn validates_saml_realms() {
        let check = |change: &dyn Fn(&mut SamlRealm)| {
            let mut s = saml();
            change(&mut s);
            s.validate()
        };
        assert_eq!(check(&|_| {}), Ok(()));
        assert_eq!(
            check(&|s| s.certificates = vec!["pem".into(); MAX_SAML_CERTIFICATES]),
            Ok(())
        );
        for id in ["", " ", "a\nb", &"a".repeat(MAX_ENTITY_ID + 1)] {
            assert_eq!(
                check(&|s| s.idp_entity_id = id.into()),
                Err(RealmError::IdpEntityId),
                "{id:?}"
            );
            assert_eq!(
                check(&|s| s.sp_entity_id = Some(id.into())),
                Err(RealmError::SpEntityId),
                "{id:?}"
            );
        }
        for url in [
            "",
            "http://idp.example.com/sso",
            "https://",
            "https:///sso",
            "https://?x=1",
            "https://idp.example.com/sso#top",
            "https://idp.example.com/s so",
            "javascript:alert(1)",
        ] {
            assert_eq!(
                check(&|s| s.sso_url = url.into()),
                Err(RealmError::SsoUrl),
                "{url:?}"
            );
        }
        for n in [0, MAX_SAML_CERTIFICATES + 1] {
            assert_eq!(
                check(&|s| s.certificates = vec!["pem".into(); n]),
                Err(RealmError::Certificates),
                "{n}"
            );
        }
        assert_eq!(
            check(&|s| s.username_attribute = Some(" ".into())),
            Err(RealmError::UsernameAttribute)
        );
        assert_eq!(
            check(&|s| s.groups_attribute = String::new()),
            Err(RealmError::GroupsAttribute)
        );
    }

    /// LDAP은 로그인할 때 디렉터리를 바로 보므로 SCIM을 켤 수 없다.
    #[test]
    fn scim_needs_a_single_sign_on_realm() {
        let with_scim = |backend: RealmBackend| RealmSpec {
            display: None,
            backend,
            roles: RoleMapping::default(),
            scim: Some(ScimAccess { tokens: Vec::new() }),
        };
        assert_eq!(with_scim(RealmBackend::Saml(saml())).validate(), Ok(()));
        assert_eq!(with_scim(RealmBackend::Oidc(oidc())).validate(), Ok(()));
        assert_eq!(
            with_scim(RealmBackend::Ldap(ldap())).validate(),
            Err(RealmError::ScimNeedsSso)
        );
    }

    #[test]
    fn debug_hides_the_client_secret() {
        let o = OidcRealm {
            client_secret: Some("s3cret".into()),
            ..oidc()
        };
        let shown = format!("{:?}", oidc_spec(o));
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains(r#"client_secret: Some("***")"#), "{shown}");
        assert!(shown.contains(r#"client_id: "oplite""#), "{shown}");
        assert!(format!("{:?}", oidc()).contains("client_secret: None"));
    }

    fn mapping() -> RoleMapping {
        RoleMapping {
            groups: vec![
                GroupRole {
                    group: "cn=viewers,dc=x".into(),
                    role: Role::Viewer,
                },
                GroupRole {
                    group: "cn=Admins,dc=x".into(),
                    role: Role::Admin,
                },
                GroupRole {
                    group: " cn=ops,dc=x ".into(),
                    role: Role::Operator,
                },
            ],
            default: None,
        }
    }

    fn groups(gs: &[&str]) -> Vec<String> {
        gs.iter().map(|g| g.to_string()).collect()
    }

    #[test]
    fn role_for_picks_the_highest_matching_role() {
        let m = mapping();
        assert_eq!(
            m.role_for(&groups(&["cn=viewers,dc=x", "cn=ops,dc=x"])),
            Some(Role::Operator)
        );
        assert_eq!(
            m.role_for(&groups(&[
                "cn=ops,dc=x",
                "cn=admins,dc=x",
                "cn=viewers,dc=x"
            ])),
            Some(Role::Admin)
        );
        assert_eq!(
            m.role_for(&groups(&["cn=viewers,dc=x"])),
            Some(Role::Viewer)
        );
    }

    /// 계획 151: 감사자는 operator보다 낮고 viewer보다 높다.
    #[test]
    fn mapping_prefers_operator_over_auditor_over_viewer() {
        let mut m = mapping();
        m.groups.push(GroupRole {
            group: "cn=audit,dc=x".into(),
            role: Role::Auditor,
        });
        let role = |gs: &[&str]| m.role_for(&groups(gs));
        assert_eq!(
            role(&["cn=audit,dc=x", "cn=ops,dc=x"]),
            Some(Role::Operator)
        );
        assert_eq!(
            role(&["cn=viewers,dc=x", "cn=audit,dc=x"]),
            Some(Role::Auditor)
        );
        assert_eq!(
            role(&["cn=admins,dc=x", "cn=audit,dc=x"]),
            Some(Role::Admin)
        );
    }

    #[test]
    fn role_for_ignores_ascii_case_and_surrounding_spaces() {
        let m = mapping();
        assert_eq!(m.role_for(&groups(&["CN=ADMINS,DC=X"])), Some(Role::Admin));
        assert_eq!(
            m.role_for(&groups(&["  cn=OPS,dc=x"])),
            Some(Role::Operator)
        );
        // 부분 문자열은 맞지 않는다.
        assert_eq!(m.role_for(&groups(&["cn=admins,dc=x,dc=y"])), None);
    }

    #[test]
    fn role_for_falls_back_to_default_or_none() {
        let mut m = mapping();
        assert_eq!(m.role_for(&groups(&["cn=other,dc=x"])), None);
        assert_eq!(m.role_for(&[]), None);
        m.default = Some(Role::Viewer);
        assert_eq!(m.role_for(&groups(&["cn=other,dc=x"])), Some(Role::Viewer));
        // 맞는 그룹이 있으면 default보다 그것이다(낮아도).
        m.default = Some(Role::Admin);
        assert_eq!(
            m.role_for(&groups(&["cn=viewers,dc=x"])),
            Some(Role::Viewer)
        );
    }

    /// 계획 62: `default: none`이면 맞는 그룹이 없는 사용자도 전역 역할 없이 로그인한다(권한은 grant로만).
    /// `none` 매핑은 다른 어떤 역할보다 낮다.
    #[test]
    fn role_for_accepts_none() {
        let mut m = mapping();
        m.default = Some(Role::None);
        assert_eq!(m.role_for(&groups(&["cn=other,dc=x"])), Some(Role::None));
        m.groups.push(GroupRole {
            group: "cn=guests,dc=x".into(),
            role: Role::None,
        });
        assert_eq!(
            m.role_for(&groups(&["cn=guests,dc=x", "cn=viewers,dc=x"])),
            Some(Role::Viewer)
        );
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["default"], "none");
        assert_eq!(serde_json::from_value::<RoleMapping>(json).unwrap(), m);
    }

    #[test]
    fn debug_hides_the_bind_password() {
        let l = LdapRealm {
            bind_dn: Some("cn=svc".into()),
            bind_password: Some("s3cret".into()),
            ..ldap()
        };
        let shown = format!("{l:?}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains(r#"bind_password: Some("***")"#), "{shown}");
        assert!(shown.contains(r#"bind_dn: Some("cn=svc")"#), "{shown}");
        assert!(shown.contains("timeout_secs: 10"), "{shown}");
        let shown = format!("{:?}", spec(l));
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(format!("{:?}", ldap()).contains("bind_password: None"));
    }

    #[test]
    fn validates_realm_names() {
        for ok in ["corp", "ad-01", "a"] {
            assert_eq!(validate_realm_name(ok), Ok(()), "{ok}");
        }
        assert_eq!(validate_realm_name("local"), Err(RealmError::ReservedName));
        // id로 읽히는 이름은 이름으로 부를 수 없다.
        for id in [
            "0192f0c1-5d2e-7000-8000-000000000000",
            "0192f0c15d2e70008000000000000000",
        ] {
            assert_eq!(
                validate_realm_name(id),
                Err(RealmError::LooksLikeId(id.into())),
                "{id}"
            );
        }
        assert_eq!(
            RealmError::LooksLikeId("0192f0c15d2e70008000000000000000".into()).to_string(),
            "invalid name \"0192f0c15d2e70008000000000000000\": names must not look like an id"
        );
        for bad in ["", "Corp", "a@b", "-a", &"a".repeat(64)] {
            assert!(
                matches!(validate_realm_name(bad), Err(RealmError::Name(_))),
                "{bad}"
            );
        }
    }
}
