use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz::TokenScope;
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};
use crate::two_factor::PendingLogin;

/// 사용자. 리소스 이름이 로그인 이름이다. 외부 사용자는 `<사용자>@<영역>`이다.
pub type User = Resource<UserSpec, UserStatus>;
/// API 토큰. 리소스 이름은 사용자가 붙인 이름이다. 비밀 값은 해시만 저장한다.
pub type ApiToken = Resource<ApiTokenSpec, ApiTokenStatus>;
/// 로그인 세션(웹 UI의 쿠키). 리소스 이름은 쿠키 값의 SHA-256(16진수)이라 원문은 저장하지 않는다.
/// 모든 노드가 같은 세션을 본다(앞단 프록시가 어느 노드로 보내도 이어진다).
pub type Session = Resource<SessionSpec, SessionStatus>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// 모든 작업
    Admin,
    /// VM과 볼륨을 만들고 다룬다.
    Operator,
    /// 읽기만 한다.
    Viewer,
    /// 읽기와 감사 로그 읽기(계획 151). 옛 노드는 풀지 못하므로 기능 `audit-hardening` 뒤에만 쓴다.
    Auditor,
    /// 전역 역할 없음(계획 62). 권한은 폴더·객체 grant로만 받는다. 옛 노드는 풀지 못하므로 기능 `folders` 뒤에만 쓴다.
    None,
}

impl Role {
    /// 이름표(`admin`·`operator`·`viewer`·`auditor`·`none`). 사용자 정의 역할 이름은 이것과 겹치지 못한다.
    pub const ALL: [Role; 5] = [
        Role::Admin,
        Role::Operator,
        Role::Viewer,
        Role::Auditor,
        Role::None,
    ];
    /// 권한이 있는 내장 역할(`none` 빼고). grant와 역할 목록이 쓴다.
    pub const BUILTIN: [Role; 4] = [Role::Admin, Role::Operator, Role::Viewer, Role::Auditor];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Operator => "operator",
            Role::Viewer => "viewer",
            Role::Auditor => "auditor",
            Role::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSpec {
    /// argon2 PHC 문자열. 외부 사용자는 빈 문자열이다.
    pub password_hash: String,
    pub role: Role,
    /// 비밀번호가 바뀔 때마다 1 올린다. 세션은 만들 때의 값과 다르면 끊긴다.
    /// 0이면 쓰지 않는다(이 필드를 모르는 옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub session_epoch: u64,
    /// 외부 사용자의 영역 이름. 로컬 사용자는 None이고 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm: Option<String>,
    /// OIDC 외부 사용자를 처음 만든 IdP의 사용자: `"<iss> <sub>"`(공백 하나로 이음). 같은 이름으로 다른
    /// 사람이 로그인하지 못하게 한다. 그 밖의 사용자는 None이고 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// 외부 사용자가 마지막 로그인 때 받은 디렉터리 그룹(LDAP DN·OIDC `groups` 값, 계획 62). 로컬 그룹
    /// `GroupSpec.external`과 맞춰 그룹 grant를 준다. 비면 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_groups: Vec<String>,
    /// 로컬 비밀번호 정책의 상태(계획 127): 바꾼 때·이력·다음 로그인에 바꾸기. 비면 쓰지 않는다(옛 노드가 읽을 수 있게 —
    /// 채우는 쓰기는 모든 노드가 `login-policy`를 알 때만).
    #[serde(default, skip_serializing_if = "PasswordState::is_empty")]
    pub password: PasswordState,
    /// SCIM으로 프로비저닝한 외부 사용자(계획 193). 그 밖의 사용자는 None이고 쓰지 않는다(옛 노드가 읽을 수 있게 — 기능
    /// `saml-scim`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scim: Option<ScimUser>,
}

impl UserSpec {
    /// 쓸 수 있는 계정인가. IdP가 끈 SCIM 사용자는 거짓이다: 로그인·세션·API 토큰·권한이 모두 멈춘다.
    pub fn active(&self) -> bool {
        self.scim.as_ref().is_none_or(|s| s.active)
    }
}

/// IdP가 SCIM으로 넣은 사용자(계획 193). `external_groups`와 `role`은 여기의 그룹과 영역의 역할 매핑에서 끌어낸 값이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScimUser {
    pub active: bool,
    /// IdP가 붙인 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// 든 SCIM 그룹(`ScimGroup` id, 순서대로 겹침 없이). 멤버십은 여기에만 있다 — 사용자 기록 하나를 쓰면 멤버십과 권한이 함께
    /// 바뀐다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Uuid>,
}

/// IdP가 SCIM으로 넣은 그룹(계획 193). 리소스 이름은 그 id다(IdP의 이름은 이름 규칙에 맞지 않고 바뀐다).
pub type ScimGroup = Resource<ScimGroupSpec, ScimGroupStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScimGroupSpec {
    /// 영역(Realm id)
    pub realm: Uuid,
    pub display_name: String,
    /// IdP가 붙인 id(Entra ID면 개체 ID)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScimGroupStatus {}

impl ResourceSpec for ScimGroupSpec {
    const KIND: Kind = Kind::ScimGroup;
    type Status = ScimGroupStatus;
}

/// 로컬 사용자의 비밀번호 정책 상태(계획 127)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordState {
    /// 비밀번호를 마지막으로 정한 때(유닉스 초). 0이면 모른다(계획 127 전에 정했다 — 첫 로그인 때 적어 사용 기간을 센다).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changed_at: u64,
    /// 앞서 쓴 비밀번호의 argon2 해시(새 것부터, 정책 `history`개까지). 재사용을 막는 데만 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<String>,
    /// 다음 로그인에 비밀번호를 바꿔야 한다(관리자가 남의 비밀번호를 정했다).
    #[serde(default, skip_serializing_if = "is_false")]
    pub must_change: bool,
}

impl PasswordState {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl ResourceSpec for UserSpec {
    const KIND: Kind = Kind::User;
    type Status = UserStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UserStatus {
    /// 로컬 로그인 연속 실패와 계정 잠금(계획 127). 없으면 실패가 없다(옛 노드는 이 칸을 버리고 읽는다 — 쓰기는 모든 노드가
    /// `login-policy`를 알 때만).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockout: Option<Lockout>,
    /// 마지막으로 대화형 로그인(비밀번호·LDAP·OIDC, 2단계까지 마침)을 한 때(유닉스 초). API 토큰 사용은 세지 않는다.
    /// 옛 노드는 이 칸을 버리고 읽는다(`UserStatus`는 처음부터 모르는 칸을 받았다).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_login_at: Option<u64>,
    /// 그 앞 로그인 때 — 지금 세션이 "마지막 접속 이후"를 셀 기준이다(로그인할 때 `last_login_at`을 여기로 옮긴다).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_login_at: Option<u64>,
}

/// 계정 잠금 상태(계획 127)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Lockout {
    /// 마지막 성공 뒤 연속 실패 수
    pub failures: u32,
    /// 잠근 때(유닉스 초). 없으면 잠기지 않았다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_at: Option<u64>,
}

impl Lockout {
    /// `now`에 잠겨 있나. `minutes`가 0이면 관리자가 풀 때까지다.
    pub fn locked(&self, now: u64, minutes: u32) -> bool {
        self.locked_at
            .is_some_and(|at| minutes == 0 || now < at + u64::from(minutes) * 60)
    }
}

/// LDAP 영역의 외부 사용자 이름 규칙: `<사용자>@<영역>`. 마지막 `@`에서 나눈다(영역 이름에는 `@`가
/// 없다). 사용자 부분은 1~64자의 영문 소문자, 숫자, `.`, `_`, `-`이고 영역 부분은 리소스 이름 규칙이다.
pub fn validate_external_name(name: &str) -> Result<(), NameError> {
    validate_with(name, valid_external_user)
}

/// OIDC 영역의 외부 사용자 이름 규칙. 사용자 부분은 1~128자의 영문 소문자, 숫자, `.`, `_`, `+`, `-`와
/// 안쪽 `@` 하나까지다(이메일 모양 `alice@corp.com@okta` — 앞뒤가 비어 있지 않음).
pub fn validate_oidc_external_name(name: &str) -> Result<(), NameError> {
    validate_with(name, valid_oidc_user)
}

fn validate_with(name: &str, valid_user: fn(&str) -> bool) -> Result<(), NameError> {
    let ok = name
        .rsplit_once('@')
        .is_some_and(|(user, realm)| valid_user(user) && validate_name(realm).is_ok());
    if ok {
        Ok(())
    } else {
        Err(NameError::new(name))
    }
}

/// LDAP 영역 로그인 이름으로 외부 사용자 이름을 만든다. 사용자 부분은 소문자로 바꾼 뒤 검사한다.
pub fn external_name(user: &str, realm: &str) -> Result<String, NameError> {
    let name = format!("{}@{realm}", user.to_ascii_lowercase());
    validate_external_name(&name)?;
    Ok(name)
}

/// OIDC 이름 클레임으로 외부 사용자 이름을 만든다. 사용자 부분은 소문자로 바꾼 뒤 검사한다.
pub fn external_name_oidc(user: &str, realm: &str) -> Result<String, NameError> {
    let name = format!("{}@{realm}", user.to_ascii_lowercase());
    validate_oidc_external_name(&name)?;
    Ok(name)
}

fn valid_external_user(user: &str) -> bool {
    (1..=64).contains(&user.len())
        && user.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

fn valid_oidc_user(user: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.bytes().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, b'.' | b'_' | b'+' | b'-')
            })
    };
    (1..=128).contains(&user.len())
        && match user.split_once('@') {
            Some((local, domain)) => part(local) && part(domain),
            None => part(user),
        }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiTokenSpec {
    /// 토큰 주인(User id). 권한은 주인의 역할을 따른다.
    pub user: Uuid,
    /// 비밀 값의 SHA-256 (16진수)
    pub secret_hash: String,
    /// 권한 범위(계획 62). 있으면 토큰 권한 = 주인 권한 ∩ 범위다. 없으면 주인과 같고 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<TokenScope>,
    /// 만료 시각(유닉스 초, 계획 88 §7.5 — 기능 `k8s-integration`). 지나면 401 `token_expired`이고 리더의 정리 작업이 지운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// 자동 교체(계획 122 §3 — 기능 `api-token-policy`). 있으면 이 토큰은 `POST /auth/tokens/self/rotate`로 스스로 바꿀 수 있다.
    /// 없으면 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<TokenRotation>,
}

/// 교체된 토큰을 계속 쓸 수 있는 유예(초, 계획 122 §3.1) — 다른 노드에서 진행 중인 요청
pub const ROTATION_GRACE_SECS: u64 = 600;
/// 재사용 표시가 있는 토큰을 기한과 관계없이 남겨 두는 기간(초, 경보 대상)
pub const REUSE_KEEP_SECS: u64 = 30 * 86_400;

/// 자동 교체 계열(계획 122 §3). 계열의 토큰은 모두 같은 `family`·`family_started_at`·`bound_cluster`를 갖는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TokenRotation {
    /// 계열 id(첫 토큰의 id)
    pub family: Uuid,
    /// 계열의 첫 발급 시각(유닉스 초). 정책 `rotation_max_days`가 이때부터 센다.
    pub family_started_at: u64,
    /// 교체를 요청할 수 있는 클러스터 ID(CA 지문 16진수 — 심층 방어, 인증 아님). 없으면 첫 교체 때 묶는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub bound_cluster: Option<String>,
    /// 이 토큰을 바꾼 새 토큰. 있으면 이 토큰은 [`ROTATION_GRACE_SECS`] 뒤에 쓰면 재사용이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub rotated_to: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub rotated_at: Option<u64>,
    /// 계열이 폐기된 시각(재사용을 알아챔). 있으면 401 `token_revoked`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub revoked_at: Option<u64>,
    /// 이 토큰이 유예 뒤에 다시 쓰여 계열을 폐기한 시각(경보 `token_reuse_detected`의 대상)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reused_at: Option<u64>,
}

impl TokenRotation {
    /// 새 계열(첫 토큰 `id`, 발급 `now`)
    pub fn start(id: Uuid, now: u64, bound_cluster: Option<String>) -> Self {
        Self {
            family: id,
            family_started_at: now,
            bound_cluster,
            rotated_to: None,
            rotated_at: None,
            revoked_at: None,
            reused_at: None,
        }
    }

    /// 교체된 뒤 유예가 지났는지 — 지금 쓰면 재사용이다.
    pub fn past_grace(&self, now: u64) -> bool {
        self.rotated_at
            .is_some_and(|at| self.rotated_to.is_some() && now > at + ROTATION_GRACE_SECS)
    }

    /// 계열이 끝나는 시각(`max_days`가 0이면 없음)
    pub fn ends_at(&self, max_days: u32) -> Option<u64> {
        (max_days > 0).then(|| self.family_started_at + u64::from(max_days) * 86_400)
    }
}

/// 교체한 새 토큰의 이름(계획 122 §3.1): 옛 이름 끝의 `-r<숫자 10자>`를 떼고 `-r<YYMMDDHHMM>`을 붙인다(63자에 맞게 앞을 자름).
pub fn rotation_name(old: &str, stamp: &str) -> String {
    let stem = match old.rsplit_once("-r") {
        Some((stem, tail)) if tail.len() == 10 && tail.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => old,
    };
    let suffix = format!("-r{stamp}");
    let room = 63 - suffix.len();
    let stem = stem[..stem.len().min(room)].trim_end_matches('-');
    format!("{stem}{suffix}")
}

impl ApiTokenSpec {
    /// `now`(유닉스 초)에 만료됐는지
    pub fn expired(&self, now: u64) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }

    /// `now`에 쓸 수 있는지: 만료 전이고, 폐기되지 않았고(계획 122 재사용 감지), 교체된 토큰이면 유예 안. 폐기·교체된 토큰은
    /// 재사용 감지를 위해 지우지 않고 남으므로 인증 밖에서 토큰을 읽는 곳(권한 색인·AI 차례)도 이것으로 본다.
    pub fn usable(&self, now: u64) -> bool {
        !self.expired(now)
            && self
                .rotation
                .as_ref()
                .is_none_or(|r| r.revoked_at.is_none() && !r.past_grace(now))
    }
}

impl ResourceSpec for ApiTokenSpec {
    const KIND: Kind = Kind::ApiToken;
    type Status = ApiTokenStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApiTokenStatus {
    /// 마지막으로 쓴 시각(유닉스 초, 계획 88 — 60초에 한 번만 적는다)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSpec {
    /// 세션 주인(User id)
    pub user: Uuid,
    /// 만들 때 사용자의 `session_epoch`. 다르면 세션이 끊긴다.
    pub epoch: u64,
    /// 끝나는 시각(유닉스 초). 지나면 쓸 수 없고 리더의 정리 작업이 지운다.
    pub expires_at: u64,
    /// 둘째 단계를 기다리는 로그인(계획 62). 있으면 이 세션으로는 둘째 단계·등록 경로만 쓴다. 없으면 정식 세션이고
    /// 쓰지 않는다(옛 노드가 읽을 수 있게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingLogin>,
}

impl ResourceSpec for SessionSpec {
    const KIND: Kind = Kind::Session;
    type Status = SessionStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SessionStatus {
    /// 마지막으로 쓴 시각(유닉스 초). 노드가 가끔(최대 1분에 한 번) 적으므로 그만큼 늦을 수 있다.
    pub last_used: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 122: 교체 계열은 비면 쓰지 않고, 유예·계열 끝·새 이름 규칙을 지킨다.
    #[test]
    fn usable_tokens_are_live_unrevoked_and_within_grace() {
        let mut t: ApiTokenSpec = serde_json::from_value(
            serde_json::json!({ "user": Uuid::from_u128(1).to_string(), "secret_hash": "ab", "expires_at": 5_000 }),
        )
        .unwrap();
        assert!(t.usable(4_999) && !t.usable(5_000));
        let mut r = TokenRotation::start(Uuid::from_u128(7), 1_000, None);
        r.rotated_to = Some(Uuid::from_u128(8));
        r.rotated_at = Some(1_000);
        t.rotation = Some(r);
        assert!(t.usable(1_000 + ROTATION_GRACE_SECS));
        assert!(!t.usable(1_001 + ROTATION_GRACE_SECS));
        t.rotation.as_mut().unwrap().rotated_to = None;
        t.rotation.as_mut().unwrap().revoked_at = Some(1_000);
        assert!(!t.usable(1_001));
    }

    #[test]
    fn token_rotation_rules() {
        let owner = Uuid::from_u128(1);
        let old = serde_json::json!({ "user": owner.to_string(), "secret_hash": "ab" });
        let token: ApiTokenSpec = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(token.rotation, None);
        assert_eq!(serde_json::to_value(&token).unwrap(), old);
        let mut r = TokenRotation::start(Uuid::from_u128(7), 1_000, Some("ab".into()));
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "family": Uuid::from_u128(7).to_string(), "family_started_at": 1000, "bound_cluster": "ab" })
        );
        assert!(!r.past_grace(1_000_000));
        r.rotated_to = Some(Uuid::from_u128(8));
        r.rotated_at = Some(2_000);
        assert!(!r.past_grace(2_000 + ROTATION_GRACE_SECS));
        assert!(r.past_grace(2_001 + ROTATION_GRACE_SECS));
        assert_eq!(r.ends_at(0), None);
        assert_eq!(r.ends_at(2), Some(1_000 + 2 * 86_400));
        assert!(serde_json::from_value::<TokenRotation>(serde_json::json!({"family": Uuid::nil().to_string(), "family_started_at": 1, "x": 1})).is_err());

        assert_eq!(
            rotation_name("remote-lab", "2612171030"),
            "remote-lab-r2612171030"
        );
        assert_eq!(
            rotation_name("remote-lab-r2612171030", "2612181030"),
            "remote-lab-r2612181030"
        );
        assert_eq!(rotation_name("a-r12", "2612181030"), "a-r12-r2612181030");
        let long = rotation_name(&"x".repeat(63), "2612181030");
        assert_eq!(long.len(), 63);
        assert!(validate_name(&long).is_ok());
        assert!(
            validate_name(&rotation_name(
                &format!("{}-x", "y".repeat(49)),
                "2612181030"
            ))
            .is_ok()
        );
    }

    #[test]
    fn session_storage_format_is_stable() {
        let user = Uuid::from_u128(1);
        let spec = SessionSpec {
            user,
            epoch: 2,
            expires_at: 100,
            pending: None,
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "user": user.to_string(), "epoch": 2, "expires_at": 100 })
        );
        assert_eq!(serde_json::from_value::<SessionSpec>(json).unwrap(), spec);
        assert_eq!(SessionSpec::KIND, Kind::Session);
        assert_eq!(serde_json::to_value(Kind::Session).unwrap(), "session");
        let status: SessionStatus = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(status.last_used, 0);
    }

    #[test]
    fn user_session_epoch_defaults_to_zero() {
        // 옛 사용자에는 session_epoch가 없다.
        let old: UserSpec = serde_json::from_value(serde_json::json!({
            "password_hash": "h",
            "role": "admin"
        }))
        .unwrap();
        assert_eq!(old.session_epoch, 0);
        let user = UserSpec {
            session_epoch: 3,
            ..old
        };
        let json = serde_json::to_value(&user).unwrap();
        assert_eq!(json["session_epoch"], 3);
        assert_eq!(serde_json::from_value::<UserSpec>(json).unwrap(), user);
    }

    #[test]
    fn zero_session_epoch_is_not_written() {
        // 옛 노드의 UserSpec은 모르는 필드를 거절하므로, 세대가 0이면 쓰지 않는다.
        let user = UserSpec {
            password_hash: "h".into(),
            role: Role::Admin,
            session_epoch: 0,
            realm: None,
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        };
        let json = serde_json::to_value(&user).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "password_hash": "h", "role": "admin" })
        );
    }

    #[test]
    fn local_user_json_keeps_the_old_shape() {
        // 영역이 없는 사용자는 계획 34 모양 그대로다(옛 노드는 모르는 필드를 거절한다).
        let old = serde_json::json!({ "password_hash": "h", "role": "viewer", "session_epoch": 2 });
        let user: UserSpec = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(user.realm, None);
        assert_eq!(serde_json::to_value(&user).unwrap(), old);
    }

    #[test]
    fn external_user_round_trips_with_its_realm() {
        let user = UserSpec {
            password_hash: String::new(),
            role: Role::Operator,
            session_epoch: 0,
            realm: Some("corp".into()),
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        };
        let json = serde_json::to_value(&user).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "password_hash": "", "role": "operator", "realm": "corp" })
        );
        assert_eq!(serde_json::from_value::<UserSpec>(json).unwrap(), user);
    }

    #[test]
    fn oidc_user_round_trips_with_its_subject() {
        let user = UserSpec {
            password_hash: String::new(),
            role: Role::Viewer,
            session_epoch: 0,
            realm: Some("okta".into()),
            subject: Some("https://idp.example.com u-1".into()),
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        };
        let json = serde_json::to_value(&user).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "password_hash": "", "role": "viewer", "realm": "okta",
                                "subject": "https://idp.example.com u-1" })
        );
        assert_eq!(serde_json::from_value::<UserSpec>(json).unwrap(), user);
    }

    /// 계획 62: 새 칸이 비면 옛 모양 그대로 쓰고(옛 노드는 모르는 필드를 거절한다), 있으면 왕복한다.
    #[test]
    fn plan62_fields_are_written_only_when_set() {
        let old = serde_json::json!({ "password_hash": "", "role": "viewer", "realm": "corp" });
        let user: UserSpec = serde_json::from_value(old.clone()).unwrap();
        assert!(user.external_groups.is_empty());
        assert_eq!(serde_json::to_value(&user).unwrap(), old);
        let user = UserSpec {
            role: Role::None,
            external_groups: vec!["cn=team-a,dc=corp".into()],
            ..user
        };
        let json = serde_json::to_value(&user).unwrap();
        assert_eq!(json["role"], "none");
        assert_eq!(json["external_groups"][0], "cn=team-a,dc=corp");
        assert_eq!(serde_json::from_value::<UserSpec>(json).unwrap(), user);

        let owner = Uuid::from_u128(1);
        let old = serde_json::json!({ "user": owner.to_string(), "secret_hash": "ab" });
        let token: ApiTokenSpec = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(token.scope, None);
        assert_eq!(serde_json::to_value(&token).unwrap(), old);
        let token = ApiTokenSpec {
            scope: Some(TokenScope {
                privileges: vec!["vm.power".into()],
                targets: vec![crate::authz::GrantTarget::Root],
                fence: None,
            }),
            ..token
        };
        let json = serde_json::to_value(&token).unwrap();
        assert_eq!(
            json["scope"],
            serde_json::json!({ "privileges": ["vm.power"], "targets": [{ "type": "root" }] })
        );
        assert_eq!(serde_json::from_value::<ApiTokenSpec>(json).unwrap(), token);

        let session = SessionSpec {
            user: owner,
            epoch: 0,
            expires_at: 9,
            pending: Some(PendingLogin {
                expires_at: 5,
                enroll: true,
                challenge: None,
            }),
        };
        let json = serde_json::to_value(&session).unwrap();
        assert_eq!(
            json["pending"],
            serde_json::json!({ "expires_at": 5, "enroll": true })
        );
        assert_eq!(
            serde_json::from_value::<SessionSpec>(json).unwrap(),
            session
        );
    }

    #[test]
    fn role_names() {
        for role in Role::ALL {
            assert_eq!(serde_json::to_value(role).unwrap(), role.as_str());
        }
        assert_eq!(Role::None.as_str(), "none");
    }

    #[test]
    fn validates_external_names() {
        let long = format!("{}@corp", "a".repeat(64));
        for ok in ["alice@corp", "a.b_c-d@ad-01", "0@a", long.as_str()] {
            assert_eq!(validate_external_name(ok), Ok(()), "{ok}");
        }
        let too_long = format!("{}@corp", "a".repeat(65));
        for bad in [
            "",
            "alice",
            "@corp",
            "alice@",
            "Alice@corp",
            "alice@Corp",
            "al ice@corp",
            "al*ce@corp",
            "a@b@corp",
            "alice@corp.com@okta",
            "alice@co.rp",
            "alice@-corp",
            too_long.as_str(),
        ] {
            assert!(validate_external_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn validates_oidc_external_names() {
        let long = format!("{}@okta", "a".repeat(128));
        let long_email = format!("{}@corp.com@okta", "a".repeat(119));
        for ok in [
            "alice@okta",
            "alice@corp.com@okta",
            "a.b_c-d+e@sub.corp-1.com@okta",
            "0@a",
            long.as_str(),
            long_email.as_str(),
        ] {
            assert_eq!(validate_oidc_external_name(ok), Ok(()), "{ok}");
        }
        let too_long = format!("{}@okta", "a".repeat(129));
        let too_long_email = format!("{}@corp.com@okta", "a".repeat(120));
        for bad in [
            "",
            "alice",
            "@okta",
            "alice@",
            "Alice@okta",
            "alice@Okta",
            "@corp.com@okta",
            "alice@@okta",
            "a@b@c@okta",
            "al ice@okta",
            "a/b@okta",
            "a:b@okta",
            "a=b@okta",
            "a%40b@okta",
            "alice@corp%2ecom@okta",
            "alice@corp com@okta",
            "é@okta",
            too_long.as_str(),
            too_long_email.as_str(),
        ] {
            assert!(validate_oidc_external_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn external_names_split_at_the_last_at_sign() {
        // OIDC: 이메일 모양 이름의 사용자 부분은 `alice@corp.com`, 영역은 `okta`
        assert_eq!(
            external_name_oidc("Alice@Corp.com", "okta").unwrap(),
            "alice@corp.com@okta"
        );
        assert_eq!(
            "alice@corp.com@okta".rsplit_once('@'),
            Some(("alice@corp.com", "okta"))
        );
        assert_eq!(
            external_name_oidc("Bob+ops", "okta").unwrap(),
            "bob+ops@okta"
        );
        for bad in [
            "",
            "a b",
            "a@",
            "@b",
            "a@b@c",
            "a%40b",
            "é",
            &"a".repeat(129),
        ] {
            assert!(external_name_oidc(bad, "okta").is_err(), "{bad}");
        }
        assert!(external_name_oidc("alice", "Okta").is_err());
        // LDAP 영역에서는 `@`·`+`가 든 이름을 거절한다.
        for bad in ["alice@corp.com", "bob+ops"] {
            assert!(external_name(bad, "corp").is_err(), "{bad}");
        }
    }

    #[test]
    fn external_name_lowercases_the_user_part() {
        assert_eq!(external_name("Alice", "corp").unwrap(), "alice@corp");
        assert_eq!(external_name("j.doe_2", "ad").unwrap(), "j.doe_2@ad");
        // 영역 이름은 바꾸지 않는다.
        assert!(external_name("alice", "Corp").is_err());
        for bad in ["", "a@b", "a*", "a)", "a b", "é", &"a".repeat(65)] {
            assert!(external_name(bad, "corp").is_err(), "{bad}");
        }
    }
}
