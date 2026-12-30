# oidc-sso

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 36, 62, 74, 77, 127, 193 · 안내서 `docs/guide/access.md#ssooidc`

## Purpose

OIDC 로그인(SSO)은 사용자가 회사의 OpenID Connect 제공자(IdP)에서 로그인하고 Orbivisor 웹으로 돌아오게 한다. 노드는 인가 코드 흐름과 PKCE로
IdP와 이야기하고, ID 토큰을 확인해 외부 사용자 `<이름>@<영역>`의 세션을 만든다. 관리자는 CLI로 OIDC 영역을 만들고 고치며, 사용자는 로그인
화면의 링크로 들어온다.

## Requirements

### Requirement: 시작은 state·nonce·PKCE를 실어 IdP로 보낸다

API는 `GET /auth/oidc/{realm}/start`를 인증 없이 받아, 새로 만든 무작위 `state`·`nonce`·PKCE 검증자로 만든 인가 요청을 실은 IdP의
authorization endpoint로 302해야 한다(SHALL).

#### Scenario: 로그인을 시작한다

- **GIVEN** OIDC 영역 `okta`의 scope가 기본값이다
- **WHEN** `GET /auth/oidc/okta/start`를 부른다
- **THEN** 302이고 `Location`은 discovery 문서의 `authorization_endpoint`다
- **AND** 쿼리는 `response_type=code`, 영역의 `client_id`, `redirect_uri`, `scope=openid profile email`, `state`, `nonce`, `code_challenge`,
  `code_challenge_method=S256`이다
- **AND** `state`·`nonce`·`code_challenge`는 32바이트를 base64url로 적은 43자이고 `state`와 `nonce`는 서로 다르다

#### Scenario: authorization endpoint에 쿼리가 있다

- **GIVEN** discovery 문서의 `authorization_endpoint`가 `…/authorize?tenant=t1`이다
- **WHEN** 로그인을 시작한다
- **THEN** `Location`은 `…/authorize?tenant=t1&response_type=code&`로 시작한다

### Requirement: 로그인 상태는 서명한 쿠키에 담아 어느 노드나 끝낼 수 있다

API는 영역 이름·`state`·`nonce`·PKCE 검증자·리디렉트 URI·만든 시각을 서버에 저장하지 않고 클러스터의 공용 비밀(`shared_key`, 없으면 CA 개인키)에서 뽑은 키로 서명한 쿠키에 담고,
콜백은 요청의 `Host`가 아니라 그 쿠키의 값으로 로그인을 끝내야 한다(SHALL).

#### Scenario: 쿠키의 속성

- **WHEN** 로그인을 시작한다
- **THEN** 응답은 쿠키 `orbivisor_oidc`와 옛 이름 `opl_oidc`를 같은 값으로 놓는다
- **AND** 속성은 둘 다 `Path=/api/v1/auth/oidc; HttpOnly; SameSite=Lax; Max-Age=600`이고, orbivisord가 여는 API에서는 `Secure`도 붙는다

#### Scenario: 다른 노드가 콜백을 받는다

- **GIVEN** 노드 A에서 로그인을 시작했다
- **WHEN** 콜백이 같은 클러스터의 노드 B로 온다
- **THEN** B가 로그인을 끝내 `/`로 302한다

#### Scenario: 다른 Host로 온 콜백

- **WHEN** 콜백 요청의 `Host`가 시작할 때와 다르거나 없다
- **THEN** 그 때문에 거절하지 않고, 토큰 끝점에는 시작할 때의 리디렉트 URI를 보낸다

### Requirement: 리디렉트 URI는 시작 요청의 주소로 만든다

API는 시작 요청의 호스트에 `/api/v1/auth/oidc/callback`을 붙여 리디렉트 URI를 만들고, `Host`가 없거나 영문자·숫자·`.`·`-`·`:`·`[`·`]` 밖의
글자가 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 노드 주소로 연다

- **WHEN** `Host: 10.0.0.11:8006`으로 orbivisord의 시작 끝점을 부른다
- **THEN** `redirect_uri`는 `https://10.0.0.11:8006/api/v1/auth/oidc/callback`이다

#### Scenario: 쓸 수 없는 Host

- **WHEN** `Host` 헤더 없이, 또는 `Host: evil.example.com/x?`로 시작 끝점을 부른다
- **THEN** 400이다

#### Scenario: 믿는 프록시 뒤

- **GIVEN** 믿는 프록시가 `X-Forwarded-Host: orbivisor.example.com`과 `X-Forwarded-Proto: https`를 붙인다
- **WHEN** 로그인을 시작한다
- **THEN** `redirect_uri`는 `https://orbivisor.example.com/api/v1/auth/oidc/callback`이다
- **AND** 믿지 않는 연결이 보낸 같은 헤더는 보지 않는다

### Requirement: 시작할 수 없으면 코드와 함께 로그인 화면으로 돌려보낸다

API는 시작할 때 이름의 OIDC 영역이 없으면 `/login?error=sso_failed`로, IdP의 discovery 문서를 받지 못하거나 문서가 맞지 않으면
`/login?error=realm_unavailable`로 302하고 로그인 상태 쿠키를 놓지 않아야 한다(SHALL).

#### Scenario: OIDC 영역이 아니다

- **WHEN** 없는 영역 `nowhere`나 LDAP·SAML 영역으로 시작한다
- **THEN** `/login?error=sso_failed`로 302하고 쿠키 `orbivisor_oidc`·`opl_oidc`가 없다

#### Scenario: IdP를 쓸 수 없다

- **WHEN** IdP에 닿지 않거나, discovery 문서의 `issuer`가 영역의 값과 다르다
- **THEN** `/login?error=realm_unavailable`로 302한다
- **AND** 까닭은 orbivisord 로그의 경고 `cannot start an OIDC login`에만 남는다

### Requirement: 콜백은 서명이 맞고 10분 안이며 state가 같은 쿠키만 받는다

API는 `GET /auth/oidc/callback`에서 로그인 상태 쿠키의 서명이 맞고, 만든 지 600초를 넘지 않았고, 쿼리의 `state`가 쿠키의 것과 같을 때만
토큰 끝점으로 가고, 아니면 `sso_failed`로 끝내야 한다(SHALL).

#### Scenario: 받지 않는 쿠키

- **WHEN** 쿠키가 없거나, `state`가 다르거나, 값이 한 글자라도 바뀌었거나, 다른 클러스터의 키로 서명했거나, 만든 지 601초가 지났다
- **THEN** `/login?error=sso_failed`로 302하고 IdP의 토큰 끝점을 부르지 않는다

#### Scenario: 만든 시각이 앞선 쿠키

- **WHEN** 쿠키를 만든 시각이 콜백을 받은 노드의 시계보다 300초 넘게 앞서 있다
- **THEN** 만료로 보아 `sso_failed`다

#### Scenario: 옛 판의 노드가 시작한 로그인

- **WHEN** 콜백에 옛 이름의 쿠키 `opl_oidc`만 있다
- **THEN** 그 쿠키로 로그인을 끝낸다

#### Scenario: 두 이름의 값이 다르다

- **GIVEN** `orbivisor_oidc`는 다른 로그인의 낡은 값이고 `opl_oidc`가 이번 로그인의 값이다
- **WHEN** 콜백이 온다
- **THEN** 새 이름을 먼저 보고, 맞지 않으므로 옛 이름으로 로그인을 끝낸다
- **AND** 둘 다 맞지 않으면 `sso_failed`다

### Requirement: 인가 응답의 발급자를 확인한다

API는 콜백의 `iss`가 영역의 `issuer`와 글자 그대로 같지 않거나, discovery 문서가 `authorization_response_iss_parameter_supported: true`인데
`iss`가 없으면 토큰 끝점을 부르지 않고 `sso_failed`로 끝내야 한다(SHALL).

#### Scenario: 지원한다고 알리지 않은 IdP

- **WHEN** 콜백에 `iss`가 없다
- **THEN** 로그인을 이어 간다
- **AND** `iss`가 다른 발급자의 주소면 `sso_failed`다

#### Scenario: 지원한다고 알린 IdP

- **WHEN** 콜백에 `iss`가 없거나 다른 발급자의 주소다
- **THEN** `sso_failed`이고 토큰 끝점을 부르지 않는다

### Requirement: 코드는 PKCE 검증자와 함께 토큰으로 바꾼다

API는 토큰 끝점에 `grant_type=authorization_code`, 코드, 상태 쿠키의 리디렉트 URI와 `code_verifier`, `client_id`를 폼으로 보내고, 영역에
클라이언트 비밀이 있을 때만 `client_secret_basic` 인증을 더해야 한다(SHALL).

#### Scenario: 기밀 클라이언트

- **GIVEN** 영역에 클라이언트 비밀이 있다
- **WHEN** 콜백이 코드를 바꾼다
- **THEN** `Authorization`은 `client_id`와 비밀을 각각 form-urlencode해 `:`으로 이은 값의 `Basic` 인증이다

#### Scenario: 공개 클라이언트

- **GIVEN** 영역에 클라이언트 비밀이 없다
- **WHEN** 콜백이 코드를 바꾼다
- **THEN** `Authorization` 헤더와 폼의 `client_secret`이 없고 `code_verifier`는 있다

### Requirement: ID 토큰은 IdP의 RS256·ES256 키로 서명한 것만 받는다

API는 ID 토큰의 `alg`가 `RS256`이나 `ES256`이고, 헤더에 `crit`가 없고, IdP의 JWKS에 있는 같은 알고리즘의 서명 키로 서명이 맞을 때만
받아야 한다(SHALL).

#### Scenario: 다른 알고리즘

- **WHEN** ID 토큰의 `alg`가 `none`이나 `HS256`이거나 점으로 나눈 조각이 셋이 아니다
- **THEN** 토큰을 거절한다

#### Scenario: 클레임이나 서명을 바꿨다

- **WHEN** 서명한 뒤 클레임이나 서명의 바이트를 바꿨거나 다른 키로 서명했다
- **THEN** 토큰을 거절한다

#### Scenario: kid로 키를 고른다

- **WHEN** 헤더에 `kid`가 있다
- **THEN** JWKS에서 그 `kid`의 키만 쓰고, 그 `kid`가 없으면 `kid` 없이 내보인 같은 알고리즘의 키로 확인한다
- **AND** 헤더에 `kid`가 없으면 같은 알고리즘의 키를 모두 시도한다

#### Scenario: JWKS에서 쓰지 않는 키

- **WHEN** JWKS에 `use`가 `sig`가 아닌 키, `alg`가 `PS256`인 키, `P-384` 곡선의 키, `oct` 키, 읽을 수 없는 키가 있다
- **THEN** 그 키들은 건너뛴다

#### Scenario: 짧은 RSA 키

- **WHEN** ID 토큰을 JWKS에 있는 1024비트 RSA 키로 서명했다
- **THEN** 서명이 맞아도 토큰을 거절한다(RSA 키는 2048~8192비트만 받는다)

### Requirement: ID 토큰의 클레임은 이 로그인의 것이어야 한다

API는 ID 토큰의 `iss`가 영역의 `issuer`와 글자 그대로 같고, `aud`에 `client_id`가 있고, `nonce`가 상태 쿠키의 것과 같고, `sub`가 비어 있지 않고,
시각 클레임이 300초 오차 안에서 맞을 때만 받아야 한다(SHALL).

#### Scenario: nonce가 다르다

- **WHEN** ID 토큰의 `nonce`가 없거나 상태 쿠키의 것과 다르다
- **THEN** `sso_failed`이고 사용자를 만들지 않는다

#### Scenario: 대상이 여럿이다

- **WHEN** `aud`가 여럿이거나 `azp`가 있다
- **THEN** `azp`가 `client_id`와 같아야 받는다

#### Scenario: 시각의 오차

- **WHEN** `exp`가 지금보다 299초 앞이거나, `iat`나 `nbf`가 지금보다 300초 뒤다
- **THEN** 받는다
- **AND** `exp`가 300초 앞이거나 `iat`·`nbf`가 301초 뒤면 거절하고, `exp`나 `iat`가 없거나 숫자가 아니어도 거절한다(`nbf`는 없어도 된다)

### Requirement: ID 토큰에 없는 이름·그룹은 userinfo에서 채운다

API는 영역의 `username_claim`이나 `groups_claim`이 ID 토큰에 없고 IdP에 userinfo 끝점과 액세스 토큰이 있으면 userinfo를 한 번 읽어 빈 클레임만
채우고, userinfo의 `sub`가 ID 토큰의 것과 다르면 `sso_failed`로 끝내야 한다(SHALL).

#### Scenario: 둘 다 ID 토큰에 있다

- **WHEN** ID 토큰에 이름과 그룹이 모두 있다
- **THEN** userinfo를 부르지 않는다
- **AND** 그룹만 없어도 userinfo를 읽고, 그 읽기가 실패하면 이름이 있어도 로그인은 실패한다

#### Scenario: 이름만 없다

- **GIVEN** ID 토큰의 `groups`는 `opl-admins`이고 userinfo의 `groups`는 `opl-viewers`다
- **WHEN** ID 토큰에 이름이 없어 userinfo를 읽는다
- **THEN** 이름은 userinfo의 것을, 그룹은 ID 토큰의 것을 쓴다

#### Scenario: 다른 사람의 userinfo

- **WHEN** userinfo의 `sub`가 ID 토큰의 `sub`와 다르다
- **THEN** `sso_failed`다

#### Scenario: 채울 곳이 없다

- **WHEN** ID 토큰에 이름이 없고 discovery 문서에 `userinfo_endpoint`가 없다
- **THEN** `sso_failed`다

### Requirement: 이름 클레임은 외부 사용자의 이름이 된다

API는 `username_claim`의 문자열을 소문자로 바꾼 외부 사용자 `<이름>@<영역>`을 찾고 SCIM을 끈 영역에서만 새 사용자를 만들며, 이름이 1~128자의 `a-z`·`0-9`·`.`·`_`·`+`·`-`와
안쪽 `@` 하나까지가 아니면 `sso_failed`로 끝내야 한다(SHALL).

#### Scenario: 처음 로그인한다

- **WHEN** `preferred_username`이 `Alice`인 사용자가 SCIM을 끈 영역 `okta`로 처음 로그인한다
- **THEN** 사용자 `alice@okta`가 생기고 `realm`은 `okta`, 비밀번호 해시는 빈 문자열이다

#### Scenario: 이메일 모양의 이름

- **WHEN** 이름 클레임이 `Alice.Smith+ops@Corp.com`이다
- **THEN** 사용자는 `alice.smith+ops@corp.com@okta`다

#### Scenario: 쓸 수 없는 이름

- **WHEN** 이름 클레임이 `alice smith`, `a@b@c`, `@corp.com`, `a/b`, 빈 문자열이거나 숫자다
- **THEN** `sso_failed`다

#### Scenario: 바뀐 것 없이 다시 로그인한다

- **WHEN** 역할·그룹·IdP 사용자가 그대로인 사용자가 다시 로그인한다
- **THEN** 사용자의 스펙을 다시 쓰지 않는다

### Requirement: SCIM 설정에 따라 역할을 정할 그룹을 고른다

API는 SCIM이 켜져 있으면 프로비저닝된 활성 사용자의 SCIM 그룹으로 역할을 정하고, 꺼져 있으면 `groups_claim`을 영역의 매핑에 맞춰 역할을 정하되 매핑과 기본 역할이 모두 없으면 `no_role`로 끝내야 한다(SHALL).

#### Scenario: 맞는 매핑이 없다

- **GIVEN** SCIM을 켜지 않은 영역에 기본 역할이 없다
- **WHEN** 그룹이 `nobody`뿐이거나, 그룹 클레임이 ID 토큰과 userinfo 어디에도 없다
- **THEN** `/login?error=no_role`로 302하고 사용자를 만들지 않는다

#### Scenario: 문자열 배열이 아니다

- **WHEN** 그룹 클레임이 배열이 아닌 문자열 `opl-admins`이거나, 배열에 문자열이 아닌 값이 하나라도 있다
- **THEN** `no_role`이 아니라 `sso_failed`다

#### Scenario: IdP에서 그룹이 바뀌었다

- **GIVEN** `viewer`로 로그인한 세션이 있다
- **WHEN** SCIM을 켜지 않은 영역에서 관리자 그룹을 더 받은 뒤 다시 로그인한다
- **THEN** 사용자의 역할은 `admin`이 되고, 앞의 세션은 401이다

#### Scenario: IdP에서만 바뀌었다

- **GIVEN** `admin`으로 로그인한 `alice@okta`의 세션과 API 토큰이 있다
- **WHEN** SCIM을 켜지 않은 영역의 IdP에서 그 계정을 막거나 관리자 그룹을 뺀다
- **THEN** 다시 로그인할 때까지 앞의 세션과 토큰은 통하고, 역할과 적어 둔 그룹 값은 그대로다

#### Scenario: 받은 그룹을 적는다

- **WHEN** 모든 노드가 기능 `folders`를 알리는 클러스터에서 SCIM을 끈 영역으로 로그인한다
- **THEN** 그룹 값의 앞뒤 공백과 빈 값·겹친 값을 빼고 정렬해 사용자의 `external_groups`에 적는다
- **AND** 그룹만 바뀌고 역할이 같으면 다른 세션을 끝내지 않는다

#### Scenario: 감사자 역할을 쓴다

- **WHEN** SCIM을 끈 영역의 로그인에서 외부 사용자 생성이나 역할 변경으로 내장 `auditor`를 부여한다
- **THEN** 역할 확인은 `audit-hardening`을 모르는 노드가 있으면 409 `cluster_upgrading`, 모두 알아도 같은 이름의 사용자 정의 역할이 있으면 409 `role_name_taken`으로 실패한다. 두 경우 모두 콜백은 `/login?error=sso_failed`로 302한다

#### Scenario: 프로비저닝한 사용자와 로그인 그룹이 다르다

- **GIVEN** `alice@okta`는 SCIM 그룹으로 `viewer`를 받았고 `subject`는 이번 IdP 사용자와 같다
- **WHEN** ID 토큰이 `admin`에 매핑된 그룹만 담아도 나머지 검사가 모두 맞는다
- **THEN** 로그인은 성공하고 역할은 `viewer`로 남는다. SCIM 그룹과 기본 역할에서 모두 역할을 받지 못한 경우는 `none`이다
- **AND** SCIM을 켜도 `groups_claim`이 문자열 배열이나 `null`이 아닌 값이면 사용자 조회에 앞서 `sso_failed`로 끝난다

### Requirement: 외부 사용자는 처음 로그인한 IdP 사용자에 묶인다

API는 OIDC로 만든 사용자에 `<issuer> <sub>`를 `subject`로 적고, 같은 이름의 다음 로그인에서 그 값이 다르면 사용자를 바꾸지 않고 `sso_failed`로
끝내야 한다(SHALL).

#### Scenario: 이름을 다른 사람이 다시 쓴다

- **GIVEN** `alice@okta`가 이미 있다
- **WHEN** 이름은 `Alice`지만 `sub`가 다른 사람이 로그인한다
- **THEN** `sso_failed`이고 사용자 기록은 그대로다

#### Scenario: subject가 없는 사용자

- **GIVEN** `subject` 없이 만들어진 `alice@okta`가 있다
- **WHEN** 그 이름으로 OIDC 로그인을 한다
- **THEN** 이번 로그인의 `subject`를 적고, 역할이 같으면 세션 세대를 올리지 않는다

#### Scenario: 영역의 issuer를 바꿨다

- **GIVEN** 영역의 `issuer`가 `https://idp.example.com`일 때 `alice@okta`가 처음 로그인했다
- **WHEN** 관리자가 `issuer`를 `https://sso.example.com`으로 바꾼 뒤 `sub`가 같은 그 사람이 로그인한다
- **THEN** `sso_failed`이고, 앞선 `issuer`로 `subject`를 적어 둔 그 영역의 사용자는 모두 그렇다
- **AND** `alice@okta`를 지운 뒤 SCIM을 끈 영역에서 역할을 받으면 다음 로그인 때 새 `subject`로 사용자를 다시 만든다. SCIM을 켠 영역에서는 다시 프로비저닝되기 전까지 `not_provisioned`다

### Requirement: 확인을 마친 로그인은 세션 쿠키를 받고 첫 화면으로 간다

API는 콜백의 확인이 모두 끝나면 세션을 만들어 그 쿠키를 놓고, 로그인 상태 쿠키를 지우고, `/`로 302해야 한다(SHALL).

#### Scenario: 로그인에 성공한다

- **WHEN** IdP에서 돌아온 콜백의 확인이 모두 맞는다
- **THEN** `/`로 302하고 세션 쿠키 `orbivisor_session`과 `opl_session`은 같은 값에 `Path=/; HttpOnly; SameSite=Strict; Max-Age=43200`이고,
  orbivisord가 여는 API에서는 `Secure`도 붙는다
- **AND** `orbivisor_oidc`와 `opl_oidc`를 `Max-Age=0`의 빈 값으로 지운다

#### Scenario: 다른 호스트의 포털에서 시작한다

- **GIVEN** API는 `https://orbivisor.example.com`에 있고 허용 출처는 `https://portal.example.com`이다
- **WHEN** 포털의 페이지가 브라우저를 API 호스트의 시작 끝점으로 보내 로그인을 마친다
- **THEN** `Location`이 `/`라서 브라우저는 포털로 돌아가지 않고 `https://orbivisor.example.com/`으로 간다
- **AND** 세션 쿠키는 포털에서 한 비밀번호 로그인의 `SameSite=None`과 달리 `SameSite=Strict`다

#### Scenario: 과반수를 잃은 노드로 로그인한다

- **GIVEN** 콜백을 받은 노드가 과반수를 잃었지만 IdP에는 닿는다
- **WHEN** 역할·그룹·IdP 사용자가 그대로인 `alice@okta`가 로그인한다
- **THEN** `/`로 302하고 그 세션은 그 노드에서만 통한다
- **AND** 처음 로그인하거나 역할이나 그룹이 바뀌어 사용자를 써야 하면 `/login?error=sso_failed`다

### Requirement: 콜백의 실패는 코드만 알리고 까닭은 로그에 남긴다

API는 콜백의 확인이 실패하면 로그인 상태 쿠키를 지우고 `/login?error=<코드>`로 302하며, IdP를 쓸 수 없으면(닿지 못함, 이 로그인을 거절한 것이 아닌
1 MiB 이하의 오류 응답, 맞지 않는 discovery 문서) `realm_unavailable`, SCIM 등록이나 활성 상태 때문에 로그인이 거절되면 `not_provisioned`, 역할 매핑에 실패하면 `no_role`, 그 밖은 `sso_failed`를 써야 한다(SHALL).

#### Scenario: 아직 프로비저닝되지 않은 사용자

- **WHEN** SCIM을 켠 영역에 `alice@okta`가 없거나 SCIM 등록이 없거나 비활성이다
- **THEN** 사용자를 만들지 않고 `/login?error=not_provisioned`로 302한다
- **AND** SCIM을 끈 뒤에도 이미 꺼 둔 사용자는 같은 IdP 사용자에게 매핑된 역할이 있어도 `not_provisioned`다

#### Scenario: IdP가 로그인을 거절했다

- **WHEN** 콜백이 `error=access_denied`로 오거나, 토큰 끝점이 400 `invalid_grant`로 답하거나, userinfo가 401·403으로 답한다
- **THEN** `/login?error=sso_failed`다

#### Scenario: IdP를 쓸 수 없다

- **WHEN** 토큰 끝점이 500이나 401 `invalid_client`나 400 `invalid_request`로 답하거나, userinfo가 500으로 답하거나, IdP에 연결하지 못한다
- **THEN** `/login?error=realm_unavailable`이다

#### Scenario: 읽을 수 없는 응답

- **WHEN** 토큰 끝점·JWKS·userinfo의 응답 본문이 HTTP 상태와 관계없이 1 MiB를 넘거나, 200인데 JSON이 아니거나, 토큰 응답에 `id_token`이 없다
- **THEN** `/login?error=sso_failed`다

#### Scenario: 콜백에서 discovery 문서가 맞지 않는다

- **GIVEN** 시작한 뒤 영역을 고쳐 콜백이 discovery 문서를 새로 받는다
- **WHEN** 새 문서의 `issuer`가 다르다
- **THEN** 토큰 끝점을 부르지 않고 `/login?error=realm_unavailable`이다

#### Scenario: 코드가 없거나 쿼리를 읽을 수 없다

- **WHEN** 쿠키와 `state`는 맞지만 콜백에 `code`가 없거나 비었다
- **THEN** 토큰 끝점을 부르지 않고 `/login?error=sso_failed`다
- **AND** `state`가 두 번 있는 것처럼 쿼리를 읽을 수 없을 때도 400이 아니라 `/login?error=sso_failed`로 302한다

#### Scenario: 시작한 뒤 영역이 없어졌다

- **WHEN** 로그인을 시작한 뒤 관리자가 그 영역을 지웠거나 LDAP 영역으로 바꿨다
- **THEN** 토큰 끝점을 부르지 않고 `/login?error=sso_failed`다

#### Scenario: 까닭은 로그에만 있다

- **WHEN** 콜백이 실패한다
- **THEN** orbivisord 로그의 경고 `an OIDC login failed`에 영역·코드·까닭이 남고, 주소에는 코드만 있다

### Requirement: SCIM을 끈 영역은 낮은 판의 노드가 남은 동안 sso_failed로 끝낸다

API는 SCIM을 끈 영역에서 자기 빌드보다 판이 낮거나 판을 적지 않은 노드(위트니스 포함)가 하나라도 있으면 역할까지 정한 콜백을 사용자를 만들거나 고치기 앞에서
멈추고 `/login?error=sso_failed`로 302해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중에 올린 노드로 로그인한다

- **GIVEN** 노드 `old`의 판이 콜백을 받은 노드의 빌드보다 낮다
- **WHEN** 확인이 모두 맞는 콜백이 온다
- **THEN** 409가 아니라 `/login?error=sso_failed`로 302한다
- **AND** 까닭 `some nodes run an older Orbivisor (old); finish the upgrade on every node first`는 orbivisord 로그에만 남는다

#### Scenario: 이미 있는 사용자

- **GIVEN** 같은 클러스터에 `alice@okta`가 이미 있고 바꿀 것이 없다
- **WHEN** 그 사용자가 올린 노드로 로그인한다
- **THEN** 이때도 `sso_failed`다

### Requirement: discovery 문서는 영역의 issuer와 https 끝점이어야 한다

API는 `<issuer>/.well-known/openid-configuration`에서 받은 문서의 `issuer`가 영역의 값과 글자 그대로 같고 `authorization_endpoint`·
`token_endpoint`·`jwks_uri`(있으면 `userinfo_endpoint`도)가 `https://` 주소일 때만 써야 한다(SHALL).

#### Scenario: issuer 끝의 빗금

- **GIVEN** 영역의 `issuer`가 `/`로 끝나고 문서의 `issuer`는 `/` 없이 끝난다
- **WHEN** 문서를 읽는다
- **THEN** 주소는 빗금 하나로 이어 받지만 `issuer`가 다르므로 문서를 거절한다

#### Scenario: http 끝점

- **WHEN** 네 끝점 가운데 하나가 `http://` 주소다
- **THEN** 문서를 거절한다

#### Scenario: 빠진 끝점

- **WHEN** 문서에 `userinfo_endpoint`가 없다
- **THEN** 받는다
- **AND** `jwks_uri`가 없으면 거절한다

### Requirement: IdP에는 믿는 인증서의 https로만 닿는다

API는 IdP로 보내는 요청에 `https`만 쓰고, 리다이렉트를 따르지 않고, 영역에 `ca_pem`이 있으면 그 인증서만, 없으면 시스템 루트만 믿고,
응답 본문을 1 MiB까지만 읽어야 한다(SHALL).

#### Scenario: 사설 CA의 IdP

- **GIVEN** IdP의 인증서를 노드의 시스템 루트가 믿지 않는 사설 CA가 서명했다
- **WHEN** 영역에 `ca_pem`이 없거나 다른 CA의 인증서가 있다
- **THEN** 연결이 실패하고 IdP에는 요청이 닿지 않는다

#### Scenario: 인증서를 읽을 수 없는 `ca_pem`

- **GIVEN** 저장된 `ca_pem`이 빈 글이거나 인증서로 읽을 수 없다
- **WHEN** 그 영역으로 로그인을 시작하거나 영역을 시험한다
- **THEN** 시스템 루트로 대신하지 않고, 로그인은 `/login?error=realm_unavailable`, 시험은 `discovery` 단계의 실패로 끝난다

#### Scenario: 큰 응답

- **WHEN** JWKS 응답이 2 MiB다
- **THEN** `Content-Length`가 크면 바로, 청크 응답이면 1 MiB를 넘을 때 읽기를 멈추고 실패한다

#### Scenario: 시간 제한

- **WHEN** IdP가 영역의 `timeout_secs`(기본 10초) 안에 답하지 않는다
- **THEN** 그 요청은 닿지 못한 것으로 실패한다

### Requirement: discovery 문서와 서명 키는 노드 메모리에 10분 둔다

API는 받은 discovery 문서와 JWKS를 영역의 id와 revision마다 노드 메모리에 600초 두고 다시 쓰며, 캐시에 없는 `kid`를 만나면 마지막으로 받은 지
10초가 지났을 때만 JWKS를 다시 받아야 한다(SHALL).

#### Scenario: 잇달아 로그인한다

- **WHEN** 10분 안에 같은 영역으로 두 번 로그인한다
- **THEN** discovery 문서와 JWKS는 한 번씩만 받는다

#### Scenario: 영역을 고쳤다

- **WHEN** 영역의 revision이 바뀐 뒤 로그인한다
- **THEN** 두 문서를 새로 받는다
- **AND** 옛 revision을 읽은 요청이 늦게 끝나도 새 revision의 캐시를 지우지 않는다

#### Scenario: IdP가 서명 키를 바꿨다

- **WHEN** 캐시에 없는 `kid`의 ID 토큰이 온다
- **THEN** 마지막으로 받은 지 10초가 지났으면 JWKS를 한 번 다시 받아 확인하고, 지나지 않았으면 다시 받지 않고 캐시의 키로만 확인한다
- **AND** 그 `kid`의 키도, `kid` 없이 내보인 같은 알고리즘의 키도 없으면 거절한다

### Requirement: 받기 실패는 15초 기억하고 같은 영역은 한 번만 받는다

API는 discovery 문서나 JWKS를 받지 못하면 같은 영역의 같은 revision에서 쓸 수 있는 캐시가 없는 요청에 15초 동안 같은 오류를 돌려주고, 동시에 온
요청들은 IdP에서 한 번만 받아 결과를 나눠 써야 한다(SHALL).

#### Scenario: IdP가 곧 고쳐졌다

- **GIVEN** discovery 문서 받기가 방금 실패했다
- **WHEN** 15초가 지나기 전에 다시 시작한다
- **THEN** IdP를 부르지 않고 같은 오류다
- **AND** 영역을 고쳐 revision이 바뀌면 바로 새로 받는다

#### Scenario: 서명 키를 다시 받다가 실패했다

- **GIVEN** JWKS 캐시에 `rsa-1` 키가 있고, 모르는 `kid` 때문에 JWKS를 다시 받다가 방금 실패했다
- **WHEN** 15초가 지나기 전에 `rsa-1`로 서명한 ID 토큰이 온다
- **THEN** 캐시의 키로 확인해 받는다

#### Scenario: 여럿이 함께 로그인한다

- **WHEN** 캐시가 빈 영역의 discovery 문서를 요청 8개가 동시에 찾는다
- **THEN** IdP에는 요청이 한 번만 가고, 실패했을 때도 한 번이다

### Requirement: OIDC 로그인은 로그인 시도 제한에 세지 않는다

API는 OIDC 로그인의 시작과 콜백이 실패해도 로그인 시도 제한의 실패로 세지 않아야 한다(SHALL).

#### Scenario: 콜백이 여러 번 실패한다

- **WHEN** 같은 IP에서 콜백이 25번 실패한다
- **THEN** 25번 모두 `/login?error=sso_failed`이고, 이어서 같은 IP에서 한 OIDC 로그인과 비밀번호 로그인은 성공한다

### Requirement: 콜백은 감사 로그에 로그인 결과와 프로비저닝 실패 사유를 남긴다

API는 콜백의 감사 줄 `GET /auth/oidc/callback`에 설명으로 영역과 이름 또는 실패 코드를 적되 `not_provisioned`일 때만 이름을 포함한 사유를 덧붙이고 인가 코드·`state`·쿠키·토큰은 적지 않아야
한다(SHALL).

#### Scenario: 성공

- **WHEN** `alice@okta`가 로그인한다
- **THEN** 감사 줄의 사용자는 `alice@okta`, 설명은 `realm=okta username=alice`, 상태는 302다

#### Scenario: 실패

- **WHEN** 맞는 역할이 없어 실패한다
- **THEN** 설명은 `realm=okta error=no_role`이고 결과는 실패, 사용자는 비어 있다
- **AND** 상태 쿠키를 확인하기 전에 실패했으면 설명은 `realm=<unknown> error=sso_failed`다
- **AND** 실패한 콜백은 사용자를 모르는 요청이라, 같은 IP(IPv6는 `/64`)의 다른 그런 요청과 합쳐 1분에 60줄까지만 남는다

#### Scenario: SCIM에 사용자가 없다

- **WHEN** `okta`가 보낸 사용자 `alice`가 아직 프로비저닝되지 않았다
- **THEN** 감사 설명에는 `realm=okta error=not_provisioned: alice@okta is not provisioned by the identity provider`가 남는다

#### Scenario: 시작

- **WHEN** 로그인을 시작한다
- **THEN** 감사 줄이 없다

### Requirement: 로그아웃은 IdP의 로그인을 끝내지 않는다

API는 OIDC 사용자가 로그아웃해도 Orbivisor의 세션만 끝내고 IdP에 요청을 보내거나 IdP의 로그아웃 주소로 보내지 않아야 한다(SHALL).

#### Scenario: 로그아웃하고 다시 누른다

- **GIVEN** 브라우저가 IdP에 아직 로그인되어 있다
- **WHEN** `POST /auth/logout`으로 로그아웃한다
- **THEN** 204이고 세션 쿠키가 지워지며 IdP로 가는 `Location`이 없다

### Requirement: OIDC 영역의 칸은 저장하기 전에 검사한다

API는 `backend.kind`가 `oidc`인 영역을 만들거나 바꿀 때 `issuer`·`client_id`의 앞뒤 공백을 떼고, 칸의 값이 규칙에 맞지 않으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** `issuer`와 `client_id`만 준다
- **THEN** `scopes`는 `openid`·`profile`·`email`, `username_claim`은 `preferred_username`, `groups_claim`은 `groups`, `timeout_secs`는 10이다

#### Scenario: 맞지 않는 issuer

- **WHEN** `issuer`가 `https://`가 아니거나, 호스트가 없거나, 쿼리·조각·사용자 정보·공백이 있다
- **THEN** 400 `invalid_request`다

#### Scenario: 맞지 않는 나머지 칸

- **WHEN** `client_id`·`username_claim`·`groups_claim`이 비었거나, `scopes`에 `openid`가 없거나 빈 값이나 공백이 든 값이 있거나, `timeout_secs`가 1~30
  밖이다
- **THEN** 400 `invalid_request`다

### Requirement: 저장된 클라이언트 비밀은 같은 IdP와 클라이언트에만 쓴다

API는 영역을 바꾸는 요청에 `client_secret`이 없으면 `issuer`·`client_id`·`ca_pem`이 모두 그대로일 때만 저장된 비밀을 두고, 하나라도 바뀌었으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 비밀을 빼고 다른 칸을 바꾼다

- **WHEN** 세 칸을 그대로 두고 `client_secret` 없이 영역을 바꾼다
- **THEN** 200이고 저장된 비밀이 남는다
- **AND** `ca_pem`은 줄 끝(CRLF·LF)과 앞뒤 공백만 다르면 같은 값으로 본다

#### Scenario: 비밀을 빼고 issuer를 바꾼다

- **WHEN** 저장된 비밀이 있는 영역의 `issuer`를 `client_secret` 없이 바꾼다
- **THEN** 400이고 메시지는 `client_secret must be given again when issuer, client_id or ca_pem changes`다
- **AND** 저장된 비밀이 없는 공개 클라이언트면 받는다

#### Scenario: 비밀을 지운다

- **WHEN** `client_secret`을 빈 문자열로 보낸다
- **THEN** 비밀을 지워 공개 클라이언트가 된다

#### Scenario: 영역을 읽는다

- **WHEN** 영역을 읽는다
- **THEN** 응답에 `client_secret`이 없고 `has_client_secret`으로 있는지만 보인다

### Requirement: OIDC 영역의 시험은 discovery 문서와 서명 키만 본다

API는 OIDC 영역의 시험을 받으면 캐시를 쓰지 않고 `discovery`, `jwks` 단계를 차례로 돌려 실패한 단계에서 멈추고, 요청의 사용자와 비밀번호를 쓰지
않아야 한다(SHALL).

#### Scenario: 모두 맞다

- **WHEN** 본문 없이 `POST /realms/okta/actions/test`를 부른다
- **THEN** 200이고 두 단계의 `ok`가 `true`이며 `jwks`의 메시지는 `1 RS256 and 1 ES256 signing keys`처럼 JWKS에서 고른 키의 수다
- **AND** `dn`과 `role`은 null이고 `groups`는 비어 있다

#### Scenario: 쓸 수 있는 키가 없다

- **WHEN** JWKS에 RS256·ES256 서명 키가 없다
- **THEN** 200이고 `discovery`는 성공, `jwks`는 실패다

#### Scenario: issuer가 다르다

- **WHEN** discovery 문서의 `issuer`가 다르거나 IdP에 닿지 않는다
- **THEN** 200이고 `steps`에는 실패한 `discovery` 하나만 있다

### Requirement: CLI는 준 값만 담아 OIDC 영역을 만든다

CLI는 `realm add-oidc`에서 이름과 `--issuer`·`--client-id`를 꼭 받고, 나머지는 준 것만 요청에 담아 서버의 기본값에 맡겨야 한다(SHALL).

#### Scenario: 꼭 필요한 것만 준다

- **WHEN** `realm add-oidc okta --issuer https://idp.example.com --client-id <클라이언트 ID>`를 실행한다
- **THEN** `POST /realms`의 `backend`에는 `kind` `oidc`, `issuer`, `client_id`만 있고 `realm okta created`를 찍는다

#### Scenario: 파일에서 읽는 값

- **WHEN** `--client-secret-file`과 `--ca-file`을 준다
- **THEN** 비밀은 끝의 줄바꿈을 떼고, CA는 파일 그대로 본문에 담는다
- **AND** `--client-secret-file -`는 비밀을 표준 입력에서 읽는다

#### Scenario: 빠진 값

- **WHEN** `--issuer`나 `--client-id` 없이 실행한다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

### Requirement: CLI는 읽은 판의 OIDC 영역에서 준 것만 바꾼다

CLI는 `realm set-oidc`에서 지금 영역을 읽어 준 칸만 바꾼 전체를 읽은 revision의 `If-Match`로 보내고, OIDC 영역이 아니면 보내지 않고 실패해야
한다(SHALL).

#### Scenario: 시간 제한만 바꾼다

- **WHEN** `realm set-oidc okta --timeout 3`을 실행한다
- **THEN** `PUT /realms/okta`의 `timeout_secs`만 3이고 나머지는 읽은 값이다
- **AND** 클라이언트 비밀은 본문에 넣지 않는다(서버가 저장된 값을 둘지 정한다)

#### Scenario: 목록을 바꾼다

- **WHEN** `--scope`나 `--group`을 준다
- **THEN** 더하는 것이 아니라 그 목록 전체를 준 것으로 바꾼다

#### Scenario: 값을 지운다

- **WHEN** `--clear-client-secret`, `--clear-ca`, `--clear-default-role`, `--clear-groups`를 준다
- **THEN** 비밀은 빈 문자열로 보내고, CA와 기본 역할은 빼고, 그룹 표는 비운다
- **AND** 같은 값을 정하는 옵션과 함께 주면 인자 오류다

#### Scenario: LDAP 영역이다

- **WHEN** LDAP 영역 `corp`에 `realm set-oidc`를 실행한다
- **THEN** `realm corp is not an OIDC realm (its kind is ldap)`로 실패한다

### Requirement: 로그인 화면은 OIDC 영역을 IdP로 가는 링크로 보인다

웹 로그인 화면은 OIDC 영역을 영역마다 시작 끝점으로 가는 링크로 보여야 한다(SHALL).

#### Scenario: 영역이 섞여 있다

- **GIVEN** 영역이 로컬, LDAP `corp`, 표시 이름이 `Okta`인 OIDC `okta`, 표시 이름이 없는 OIDC `keycloak`이다
- **WHEN** 로그인 화면을 연다
- **THEN** 표시 이름(없으면 영역 이름)을 단 링크 둘이 `/api/v1/auth/oidc/okta/start`와 `/api/v1/auth/oidc/keycloak/start`로 간다

### Requirement: 로그인 화면은 돌아온 실패 코드를 문구로 알린다

웹 로그인 화면은 주소의 `error` 코드를 정해 둔 문구로 한 번 보이고 주소에서 지우며, 모르는 코드는 받은 글을 보이지 않고 `sso_failed`의 문구로
보여야 한다(SHALL).

#### Scenario: 역할이 없어 돌아왔다

- **WHEN** `/login?next=%2Fvms&error=no_role`을 연다
- **THEN** IdP 계정에 Orbivisor 역할이 없다는 알림이 보이고 주소는 `/login?next=%2Fvms`가 된다

#### Scenario: 프로비저닝이 필요하다

- **WHEN** `/login?next=%2Fvms&error=not_provisioned`를 연다
- **THEN** IdP가 계정을 추가하지 않았거나 껐다는 알림을 보이고 주소에서 `error`만 지운다

#### Scenario: 모르는 코드

- **WHEN** `error`에 정해 두지 않은 글이 있다
- **THEN** 그 글이 아니라 SSO 로그인에 실패했다는 일반 문구가 보인다

#### Scenario: 비밀번호로 다시 로그인한다

- **GIVEN** `/login?error=sso_failed`로 돌아와 알림이 보이고, 비밀번호 칸은 오류로 표시되지 않았다
- **WHEN** 비밀번호로 로그인하다 틀린다
- **THEN** SSO 알림은 사라지고 비밀번호 로그인의 오류만 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 시작은 state·nonce·PKCE를 실어 IdP로 보낸다 | `crates/orbivisor-api/src/oidc_login.rs::oidc_start` `crates/orbivisor-api/src/oidc_login.rs::begin` `crates/orbivisor-api/src/oidc.rs::random_value` `crates/orbivisor-api/src/oidc.rs::code_challenge` | `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/oidc_login.rs::the_authorization_endpoint_keeps_its_query` | 시험 |
| 로그인 상태는 서명한 쿠키에 담아 어느 노드나 끝낼 수 있다 | `crates/orbivisor-api/src/oidc.rs::LoginState` `crates/orbivisor-api/src/oidc.rs::state_key` `crates/orbivisor-api/src/oidc_login.rs::state_cookie` `crates/orbivisor-api/src/oidc_login.rs::state_key` `crates/orbivisor-api/src/cluster.rs::shared_secret` `crates/orbivisor-types/src/cluster.rs::shared_secret` | `crates/orbivisor-api/tests/two_nodes.rs::an_oidc_login_started_on_one_node_finishes_on_the_other` `crates/orbivisor-api/tests/oidc_login.rs::the_callback_uses_the_redirect_uri_from_the_state` `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| 리디렉트 URI는 시작 요청의 주소로 만든다 | `crates/orbivisor-api/src/oidc_login.rs::own_uri` `crates/orbivisor-api/src/oidc_login.rs::no_host` `crates/orbivisor-api/src/proxy.rs::valid_host` | `crates/orbivisor-api/tests/oidc_login.rs::start_needs_a_valid_host_and_the_callback_does_not` `crates/orbivisor-api/tests/oidc_login.rs::behind_a_trusted_proxy_the_callback_uses_the_forwarded_host` | 시험 |
| 시작할 수 없으면 코드와 함께 로그인 화면으로 돌려보낸다 | `crates/orbivisor-api/src/oidc_login.rs::oidc_start` `crates/orbivisor-api/src/oidc_login.rs::oidc_realm` `crates/orbivisor-api/src/oidc_login.rs::begin` | `crates/orbivisor-api/tests/oidc_login.rs::starting_fails_for_other_realms_and_unreachable_providers` | 시험 |
| 콜백은 서명이 맞고 10분 안이며 state가 같은 쿠키만 받는다 | `crates/orbivisor-api/src/oidc_login.rs::open_state` `crates/orbivisor-api/src/oidc.rs::LoginState` `crates/orbivisor-api/src/oidc.rs::STATE_TTL_SECS` | `crates/orbivisor-api/tests/oidc_login.rs::the_state_cookie_must_be_present_signed_fresh_and_match` `crates/orbivisor-api/tests/oidc_login.rs::the_callback_accepts_the_legacy_state_cookie` `crates/orbivisor-api/src/oidc.rs::state_cookies_are_signed_and_expire` | 시험 |
| 인가 응답의 발급자를 확인한다 | `crates/orbivisor-api/src/oidc_login.rs::complete` | `crates/orbivisor-api/tests/oidc_login.rs::the_authorization_response_issuer_is_checked` | 시험 |
| 코드는 PKCE 검증자와 함께 토큰으로 바꾼다 | `crates/orbivisor-api/src/oidc.rs::exchange_code` `crates/orbivisor-api/src/oidc.rs::form_encode` | `crates/orbivisor-api/tests/oidc_login.rs::public_clients_sign_in_with_pkce_only` `crates/orbivisor-api/tests/oidc_login.rs::client_secret_basic_encodes_the_id_and_the_secret` `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| ID 토큰은 IdP의 RS256·ES256 키로 서명한 것만 받는다 | `crates/orbivisor-api/src/oidc.rs::verify_id_token` `crates/orbivisor-api/src/oidc.rs::parse_jwks` | `crates/orbivisor-api/src/oidc.rs::rs256_and_es256_tokens_are_verified` `crates/orbivisor-api/src/oidc.rs::other_algorithms_are_rejected` `crates/orbivisor-api/src/oidc.rs::signatures_and_keys_must_match` `crates/orbivisor-api/src/oidc.rs::crit_headers_and_future_nbf_are_rejected` `crates/orbivisor-api/src/oidc.rs::an_unknown_kid_falls_back_to_keys_without_a_kid` `crates/orbivisor-api/src/oidc.rs::jwks_keeps_only_rs256_and_es256_signing_keys` | 시험 |
| ID 토큰의 클레임은 이 로그인의 것이어야 한다 | `crates/orbivisor-api/src/oidc.rs::check_claims` `crates/orbivisor-api/src/oidc.rs::CLOCK_SKEW_SECS` | `crates/orbivisor-api/src/oidc.rs::claims_are_checked` `crates/orbivisor-api/src/oidc.rs::crit_headers_and_future_nbf_are_rejected` `crates/orbivisor-api/tests/oidc_login.rs::the_id_token_must_carry_the_nonce` | 시험 |
| ID 토큰에 없는 이름·그룹은 userinfo에서 채운다 | `crates/orbivisor-api/src/oidc_login.rs::complete` `crates/orbivisor-api/src/oidc.rs::get_json` | `crates/orbivisor-api/tests/oidc_login.rs::missing_claims_are_read_from_userinfo` `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| 이름 클레임은 외부 사용자의 이름이 된다 | `crates/orbivisor-types/src/auth.rs::external_name_oidc` `crates/orbivisor-types/src/auth.rs::validate_oidc_external_name` `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/scim_sync.rs::login` | `crates/orbivisor-api/tests/oidc_login.rs::usernames_must_follow_the_external_name_rules` `crates/orbivisor-types/src/auth.rs::validates_oidc_external_names` `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| SCIM 설정에 따라 역할을 정할 그룹을 고른다 | `crates/orbivisor-api/src/oidc_login.rs::complete` `crates/orbivisor-types/src/realm.rs::RoleMapping` `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-api/src/auth.rs::principal_for` `crates/orbivisor-api/src/permissions.rs::check_auditor` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/scim_sync.rs::login` | `crates/orbivisor-api/tests/oidc_login.rs::groups_without_a_role_fail_with_no_role` `crates/orbivisor-api/tests/oidc_login.rs::a_changed_group_changes_the_role_and_ends_old_sessions` | 시험 |
| 외부 사용자는 처음 로그인한 IdP 사용자에 묶인다 | `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-types/src/auth.rs::UserSpec` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/scim_sync.rs::login` | `crates/orbivisor-api/tests/oidc_login.rs::users_are_bound_to_their_subject` `crates/orbivisor-api/tests/oidc_login.rs::users_without_a_subject_get_one` | 시험 |
| 확인을 마친 로그인은 세션 쿠키를 받고 첫 화면으로 간다 | `crates/orbivisor-api/src/oidc_login.rs::oidc_callback` `crates/orbivisor-api/src/users.rs::new_session` `crates/orbivisor-api/src/users.rs::session_set_cookie` `crates/orbivisor-api/src/auth.rs::create_session_for` `crates/orbivisor-api/src/users.rs::upsert_external` | `crates/orbivisor-api/tests/oidc_login.rs::a_login_goes_through_the_identity_provider` | 시험 |
| 콜백의 실패는 코드만 알리고 까닭은 로그에 남긴다 | `crates/orbivisor-api/src/oidc_login.rs::failure` `crates/orbivisor-api/src/oidc_login.rs::Failed` `crates/orbivisor-api/src/oidc_login.rs::open_state` `crates/orbivisor-api/src/oidc_login.rs::complete` `crates/orbivisor-api/src/oidc_login.rs::oidc_realm` `crates/orbivisor-api/src/oidc.rs::read_json` `crates/orbivisor-api/src/oidc.rs::OidcError` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/scim_sync.rs::login` | `crates/orbivisor-api/tests/oidc_login.rs::token_endpoint_failures` `crates/orbivisor-api/tests/oidc_login.rs::userinfo_failures` `crates/orbivisor-api/tests/oidc_login.rs::an_error_from_the_identity_provider_fails_the_login` `crates/orbivisor-api/tests/oidc_login.rs::discovery_failures_at_the_callback_mean_the_realm_is_unavailable` | 시험 |
| SCIM을 끈 영역은 낮은 판의 노드가 남은 동안 sso_failed로 끝낸다 | `crates/orbivisor-api/src/oidc_login.rs::complete` `crates/orbivisor-api/src/oidc_login.rs::Failed` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/users.rs::external_login` | — | 코드 |
| discovery 문서는 영역의 issuer와 https 끝점이어야 한다 | `crates/orbivisor-api/src/oidc.rs::fetch_discovery` `crates/orbivisor-api/src/oidc.rs::discovery_url` `crates/orbivisor-api/src/oidc.rs::is_https` | `crates/orbivisor-api/tests/oidc.rs::bad_discovery_documents_are_rejected` `crates/orbivisor-api/tests/oidc.rs::discovery_is_checked_and_cached` | 시험 |
| IdP에는 믿는 인증서의 https로만 닿는다 | `crates/orbivisor-api/src/oidc.rs::client` `crates/orbivisor-api/src/oidc.rs::read_json` `crates/orbivisor-api/src/oidc.rs::MAX_BODY` | `crates/orbivisor-api/tests/oidc.rs::idps_are_reached_only_with_a_trusted_certificate` `crates/orbivisor-api/tests/oidc.rs::large_responses_are_refused_while_reading` | 시험 |
| discovery 문서와 서명 키는 노드 메모리에 10분 둔다 | `crates/orbivisor-api/src/oidc.rs::OidcCache` `crates/orbivisor-api/src/oidc.rs::CACHE_TTL` `crates/orbivisor-api/src/oidc.rs::MIN_REFETCH` | `crates/orbivisor-api/tests/oidc.rs::discovery_is_checked_and_cached` `crates/orbivisor-api/tests/oidc.rs::unknown_key_ids_refetch_the_jwks_at_most_every_ten_seconds` `crates/orbivisor-api/tests/oidc.rs::the_cache_keeps_the_highest_revision` | 시험 |
| 받기 실패는 15초 기억하고 같은 영역은 한 번만 받는다 | `crates/orbivisor-api/src/oidc.rs::Cached` `crates/orbivisor-api/src/oidc.rs::FAILURE_TTL` | `crates/orbivisor-api/tests/oidc.rs::fetch_failures_are_remembered` `crates/orbivisor-api/tests/oidc.rs::concurrent_requests_fetch_once` | 시험 |
| OIDC 로그인은 로그인 시도 제한에 세지 않는다 | `crates/orbivisor-api/src/oidc_login.rs::oidc_start` `crates/orbivisor-api/src/oidc_login.rs::oidc_callback` | `crates/orbivisor-api/tests/oidc_login.rs::failed_callbacks_do_not_block_logins` | 시험 |
| 콜백은 감사 로그에 로그인 결과와 프로비저닝 실패 사유를 남긴다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::record_at` `crates/orbivisor-api/src/oidc_login.rs::oidc_callback` `crates/orbivisor-api/src/oidc_login.rs::failure` `crates/orbivisor-api/src/oidc_login.rs::audit_detail` `crates/orbivisor-api/src/scim_sync.rs::not_provisioned` | `crates/orbivisor-api/tests/oidc_login.rs::callbacks_are_audited` | 시험 |
| 로그아웃은 IdP의 로그인을 끝내지 않는다 | `crates/orbivisor-api/src/users.rs::logout` `crates/orbivisor-api/src/oidc.rs::Discovery` | — | 코드 |
| OIDC 영역의 칸은 저장하기 전에 검사한다 | `crates/orbivisor-types/src/realm.rs::OidcRealm` `crates/orbivisor-types/src/realm.rs::https_url_has_host` `crates/orbivisor-api/src/realms.rs::oidc_of` | `crates/orbivisor-types/src/realm.rs::validates_oidc_realms` `crates/orbivisor-types/src/realm.rs::oidc_fields_have_defaults` `crates/orbivisor-api/tests/realms.rs::bad_oidc_realms_are_rejected` | 시험 |
| 저장된 클라이언트 비밀은 같은 IdP와 클라이언트에만 쓴다 | `crates/orbivisor-api/src/realms.rs::oidc_of` `crates/orbivisor-api/src/realms.rs::trim_pem` `crates/orbivisor-api/src/realms.rs::OidcRealmView` | `crates/orbivisor-api/tests/realms.rs::the_client_secret_is_kept_replaced_or_cleared` `crates/orbivisor-api/tests/realms.rs::public_oidc_clients_have_no_secret` `crates/orbivisor-api/tests/realms.rs::oidc_realms_are_created_without_showing_the_client_secret` | 시험 |
| OIDC 영역의 시험은 discovery 문서와 서명 키만 본다 | `crates/orbivisor-api/src/oidc.rs::test` `crates/orbivisor-api/src/realms.rs::test_realm` | `crates/orbivisor-api/tests/oidc.rs::the_test_action_checks_discovery_and_jwks` | 시험 |
| CLI는 준 값만 담아 OIDC 영역을 만든다 | `crates/orbivisorctl/src/cli.rs::RealmAddOidc` `crates/orbivisorctl/src/cli.rs::realm_add_oidc_body` `crates/orbivisorctl/src/cli.rs::OidcFiles` `crates/orbivisorctl/src/cli.rs::read_secret_file` | `crates/orbivisorctl/src/cli.rs::realm_add_oidc_body_sends_only_what_is_given` `crates/orbivisorctl/src/cli.rs::parses_oidc_realm_commands` `crates/orbivisorctl/src/cli.rs::realm_oidc_commands_call_the_api` | 시험 |
| CLI는 읽은 판의 OIDC 영역에서 준 것만 바꾼다 | `crates/orbivisorctl/src/cli.rs::RealmSetOidc` `crates/orbivisorctl/src/cli.rs::realm_set_oidc_body` `crates/orbivisorctl/src/cli.rs::ensure_kind` | `crates/orbivisorctl/src/cli.rs::realm_set_oidc_body_changes_only_what_is_given` `crates/orbivisorctl/src/cli.rs::parses_oidc_realm_commands` `crates/orbivisorctl/src/cli.rs::realm_oidc_commands_call_the_api` | 시험 |
| 로그인 화면은 OIDC 영역을 IdP로 가는 링크로 보인다 | `web/src/pages/LoginPage.tsx::LoginPage` | `web/src/App.test.tsx` | 시험 |
| 로그인 화면은 돌아온 실패 코드를 문구로 알린다 | `web/src/pages/LoginPage.tsx::SSO_ERRORS` `web/src/pages/LoginPage.tsx::LoginPage` | `web/src/App.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193의 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md` 3·5절이 SAML과 공통으로 쓰는 SCIM 로그인과 역할 동기화를 더했다.
  - 설계 `docs/superpowers/specs/2026-11-06-enterprise-design.md` 4절과 계획 36(`docs/superpowers/plans/2026-11-07-plan36-oidc-sso.md`)이 OIDC 영역, 로그인 흐름,
    ID 토큰 확인, `subject` 묶기, CLI와 로그인 화면을 만들었다. 리디렉트 URI를 상태에 넣은 것, 시도 제한을 쓰지 않는 것, 이메일 모양 이름은 같은 계획의
    리뷰에서 바뀌었다.
  - 계획 62가 로그인 때 받은 그룹을 사용자에 적게 했고 OIDC 사용자를 2단계 인증에서 뺐다. 계획 74가 쿠키의 새 이름과 옛 이름을 함께 쓰게 했다.
  - 계획 77이 실패한 콜백의 감사 줄에 결과를 적게 했다. 계획 127이 시작에 경고문 동의(`ack`)를 더했다.
  - 설계 4.2절이 말한 콜백 실패의 시도 제한과 감사 설명의 까닭은 같은 설계의 4.5절이 "설계와 다른 점"으로 바로잡았다. 낮은 판의 노드가 남은 동안 OIDC 로그인이 409가
    아니라 `sso_failed`인 것도 4.5절과 9절이 의도로 적었다(LDAP은 409).
- **실기 확인**: 실제 IdP와의 로그인은 프로젝트 문서에 확인 기록이 없다. 설계 4.5절의 시험 항목은 "실제 IdP 시험 없음 — 가짜 IdP만"이라고, 계획 36은 OIDC 시험을 가짜
  IdP로 하고 Keycloak·Okta·Entra ID의 설정 메모는 각 제품 문서로 확인해야 한다고 적었다. 시험의 범위를 말한 글이고 특정 동작을 확인하지 못했다는 글이 아니라서
  요구사항에 `(실기 미확인)`은 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md`의 OIDC 오류 목록에는 SCIM 로그인 거절인 `not_provisioned`가 빠졌다. SCIM 절에는 설명이 있다.
  - `docs/guide/access.md` SSO(OIDC)의 "IdP에 등록"과 "한계", 설계 `2026-11-06-enterprise-design.md` 9절 — 리버스 프록시 뒤에서는 프록시가 넘기는 `Host`의 주소이고 scheme은 늘
    `https`다 — 믿는 프록시면 `X-Forwarded-Host`가 호스트이고 `X-Forwarded-Proto: http`면 `http`다(`docs/guide/cluster.md`는 맞게 적었다). 앵커
    `crates/orbivisor-api/src/oidc_login.rs::own_uri`.
  - `docs/guide/getting-started.md`의 옛 이름 표와 설계 `docs/superpowers/specs/2026-11-26-naming-orbivisor-design.md` 앞의 표 — `opl_session`·`opl_oidc`는 값이 다르면 옛
    이름을 먼저 읽는다 — 세션 쿠키만 그렇고 로그인 상태 쿠키는 새 이름을 먼저 본다(같은 설계의 3.6절은 맞게 적었다). 앵커
    `crates/orbivisor-api/src/oidc_login.rs::open_state`.
  - `crates/orbivisor-api/src/oidc_login.rs::open_state`의 주석 — 새 이름을 먼저 보는 것이 세션 쿠키와 같은 규칙이다 — 세션 쿠키(`crates/orbivisor-api/src/auth.rs::session_cookies`)는 값이
    다르면 옛 이름이 먼저다.
  - `web/src/pages/LoginPage.tsx::SSO_ERRORS`의 주석 — 콜백이 돌려보내는 코드다 — `too_many_attempts`는 서버의 OIDC 로그인이 보내지 않고, `notice_not_acknowledged`는 콜백이 아니라
    시작이 보낸다.
  - `GET /auth/oidc/{realm}/start`의 API 설명 — 400은 `Host` 헤더가 맞지 않을 때이고 본문은 `ErrorBody`다 — `ack`가 0~255의 정수가 아니어도 400이고, 이때 본문은 API 오류 JSON이
    아니라 `Failed to deserialize query string`으로 시작하는 글이다. 앵커 `crates/orbivisor-api/src/oidc_login.rs::oidc_start`.
  - `docs/guide/access.md` SSO(OIDC)의 "오류" — 영역이 없거나 OIDC가 아닌 `sso_failed`는 시작할 때 난다 — 콜백도 영역을 다시 읽어 같고, 목록에 없는 `code` 빠짐과 과반수가 없어
    사용자를 쓰지 못한 때도 `sso_failed`다. 앵커 `crates/orbivisor-api/src/oidc_login.rs::complete`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - SAML 영역으로 OIDC 시작, SCIM을 켠 OIDC 콜백의 그룹 처리·접근 거절·감사 설명과 끈 뒤 비활성 계정은 코드로 확인했다. `crates/orbivisor-api/tests/scim.rs`의 로그인 시험은 SAML을 쓴다.
  - 로그인 상태는 서명한 쿠키에 담아 어느 노드나 끝낼 수 있다: orbivisord의 `Secure`. `Host`가 없는 콜백은 302인 것만 시험이 본다.
  - 리디렉트 URI는 시작 요청의 주소로 만든다: orbivisord의 `https`(시험의 서버는 `http`다), 400의 코드 `invalid_request`.
  - 시작할 수 없으면 코드와 함께 로그인 화면으로 돌려보낸다: 로그의 경고, IdP에 닿지 않는 시작(시험의 둘째 실패는 앞 실패를 15초 기억한 답이다).
  - 콜백은 서명이 맞고 10분 안이며 state가 같은 쿠키만 받는다: "만든 시각이 앞선 쿠키".
  - ID 토큰은 IdP의 RS256·ES256 키로 서명한 것만 받는다: "짧은 RSA 키".
  - ID 토큰의 클레임은 이 로그인의 것이어야 한다: `aud`가 하나인데 `azp`가 다른 토큰.
  - SCIM 설정에 따라 역할을 정할 그룹을 고른다: "받은 그룹을 적는다", "IdP에서만 바뀌었다", 배열에 문자열이 아닌 값이 든 것.
  - 외부 사용자는 처음 로그인한 IdP 사용자에 묶인다: "영역의 issuer를 바꿨다"(시험은 `sub`가 다른 경우만 본다).
  - 확인을 마친 로그인은 세션 쿠키를 받고 첫 화면으로 간다: `Secure`, "다른 호스트의 포털에서 시작한다"(시험은 포털 없이 `/`와 `SameSite=Strict`를 본다), "과반수를 잃은
    노드로 로그인한다".
  - 콜백의 실패는 코드만 알리고 까닭은 로그에 남긴다: "읽을 수 없는 응답"(큰 JWKS를 거절하는 것은 캐시 시험이 보지만 코드는 보지 않는다), "까닭은 로그에만 있다"의 로그,
    "코드가 없거나 쿼리를 읽을 수 없다", "시작한 뒤 영역이 없어졌다".
  - IdP에는 믿는 인증서의 https로만 닿는다: 리다이렉트를 따르지 않는 것, "시간 제한", "인증서를 읽을 수 없는 `ca_pem`".
  - discovery 문서와 서명 키는 노드 메모리에 10분 둔다: 600초와 10초의 값. 시험은 시간을 0초나 3600초로 바꾼 캐시로 다시 받는 조건을 본다. revision이
    바뀐 뒤 JWKS를 새로 받는 것도 같은 코드로만 확인했다(시험은 discovery 문서만 본다).
  - 받기 실패는 15초 기억하고 같은 영역은 한 번만 받는다: 15초가 지난 뒤 다시 받는 것, "서명 키를 다시 받다가 실패했다".
  - 콜백은 감사 로그에 로그인 결과와 프로비저닝 실패 사유를 남긴다: 콜백으로 본 1분 60줄(공통 상한의 시험은 `audit-recording`에 있다).
  - OIDC 로그인은 로그인 시도 제한에 세지 않는다: 시작의 실패.
  - CLI는 준 값만 담아 OIDC 영역을 만든다: 표준 입력.
  - CLI는 읽은 판의 OIDC 영역에서 준 것만 바꾼다: 시험은 LDAP 영역의 자료에 이름 `okta`로 거절을 본다.
- **다루지 않는 것**:
  - SAML 로그인 — `saml-sso`, SCIM 설정과 토큰 — `scim-tokens`, 사용자·그룹 등록과 역할 동기화 — `scim-provisioning`
  - 영역의 읽기·만들기·고치기·지우기 API의 권한·이름·판 검사, 영역 시험의 권한과 LDAP 단계, `GET /auth/realms`, `realm list`·`realm show`·`realm test`, 영역
    화면과 리디렉트 URI 복사, OIDC 영역을 적은 비밀번호 로그인의 400 — `auth-realms`
  - 역할 매핑에서 그룹을 견주고 가장 높은 역할을 고르는 법, LDAP 로그인과 그 409 `cluster_upgrading` — `auth-realms`
  - 적어 둔 그룹으로 로컬 그룹의 외부 그룹을 연결하는 것 — `user-groups`
  - 세션의 저장·수명·공유와 과반수가 없을 때의 세션, 세션 쿠키 읽는 차례, 로그아웃의 공통 규칙, 마지막 로그인 때의 기록, 로그인 화면의
    영역 고르기, CLI `login`이 OIDC 영역을 거절하는 것과 `login --token-file` — `login-sessions`
  - 로그인 시도 제한, 경고문과 동의(`ack=1`이 없는 시작을 `/login?error=notice_not_acknowledged`로 돌려보내고 화면의 SSO 단추를 막는 것)
    — `login-policy`
  - OIDC 사용자에게 둘째 단계를 묻지 않는 것, 정책에 OIDC 영역을 넣으면 400인 것, OIDC 사용자가 요소를 등록하지 못하는 것 — `two-factor`
  - 외부 사용자의 목록·역할 바꾸기·지우기 — `users`
  - 감사에 남는 요청과 결과 칸, 사용자를 모르는 요청의 1분 60줄 상한과 `audit.suppressed` — `audit-recording`, 감사 로그의 읽기 — `audit-log`
  - 믿는 프록시의 헤더를 읽는 규칙과 HTTP/2의 `:authority` — `api-availability`, 판을 견주는 공통 판정 — `version-compat`
  - 영역을 지운 뒤의 API 토큰 — `api-tokens`, 선언으로 만드는 영역 — `declarative-apply`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 OIDC 클라이언트 비밀을 보낼 곳만 바꾸면 막히지 않는다. 비밀을 넣기 전의 줄로 되돌릴 때의 같은 뿌리는 `Q-1697`(`config-history`)이다.
  - 결함 의심(코드 확신 높음, 영향 낮음): 확인을 마친 뒤 세션을 만들지 못하면 로그인 화면으로 돌아가지 않는다. 지금 동작 — 세션 쓰기가 시간 초과·연결 실패·리더 아님이 아닌
    오류로 실패하면 콜백이 302 대신 그 오류의 JSON 응답을 내고 로그인 상태 쿠키를 지우지 않으며, 감사 설명에는 성공처럼 영역과 이름이 남는다. 의심하는 까닭 — 안내서 SSO의
    "오류"와 "쿠키", 설계 4.5절은 콜백이 늘 302이고 성공과 실패 모두 쿠키를 지운다고 적었고, 콜백의 다른 실패는 모두 `/login?error=<코드>`로 간다. 앵커 —
    `crates/orbivisor-api/src/oidc_login.rs::oidc_callback`, `crates/orbivisor-api/src/auth.rs::create_session_for`.
  - 결함 의심(낮음): 2048비트보다 짧은 RSA 키만 내보이는 IdP도 영역 시험은 성공한다. 지금 동작 — `jwks` 단계는 키의 길이를 보지 않고 세지만, 로그인은 그 키의 서명을 받지 않아
    모두 `sso_failed`다. 의심하는 까닭 — 안내서는 `jwks`가 쓸 수 있는 키의 수라고 했고 서명은 RSA 2048~8192비트만 받는다고 적었다. 앵커 —
    `crates/orbivisor-api/src/oidc.rs::parse_jwk`, `crates/orbivisor-api/src/oidc.rs::test`.
  - 의문(낮음): 낮은 판의 노드가 남은 동안 쓸 것이 없는 기존 사용자의 OIDC 로그인까지 막는 까닭을 찾지 못했다. 결과가 `sso_failed`인 것은 설계가 의도로 적었고, 코드 주석과 설계의
    까닭(옛 노드가 모르는 칸)은 사용자를 쓸 때만 맞는다. 앵커 — `crates/orbivisor-api/src/oidc_login.rs::complete`.
  - 의문(낮음): `username_claim`과 `groups_claim`은 앞뒤 공백을 떼지 않는다. 공백이 든 값도 저장되고 클레임을 찾지 못해, 이름이면 `sso_failed`이고 그룹이면 그룹이 없는 것이 된다.
    `issuer`와 `client_id`는 떼고, 웹은 두 클레임도 떼어 보낸다. 앵커 — `crates/orbivisor-api/src/realms.rs::oidc_of`.
  - 의문(낮음): ID 토큰의 클레임 값이 `null`이면 있는 것으로 보아 userinfo에서 채우지 않는다. 이름이면 `sso_failed`, 그룹이면 그룹 없음이다. 설계 4.5절은 그룹의 `null`을 빈 것으로
    읽는다고만 적었다. 앵커 — `crates/orbivisor-api/src/oidc_login.rs::complete`.
  - 의문(낮음): 사용자에 적는 그룹 값의 수와 길이에 한도가 없다. IdP 응답의 1 MiB 한도만 위를 막고, LDAP 로그인도 같은 함수를 쓴다. 앵커 —
    `crates/orbivisor-api/src/users.rs::upsert_external`.
  - 저장할 때 `ca_pem`이 인증서인지 보지 않는 것은 차이 대장 Q-693(`auth-realms`)에 있다. OIDC 영역도 같다.
