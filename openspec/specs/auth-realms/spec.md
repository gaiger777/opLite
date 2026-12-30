# auth-realms

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 35·36·62, 151, 172, 193 · 안내서 `docs/guide/access.md#외부-인증ldap` `docs/guide/access.md#ssooidc`

## Purpose

인증 영역(`realm`)은 로컬 사용자 말고 바깥 디렉터리나 IdP의 계정으로 로그인하게 하는 설정이다. 이 스펙은 영역을 만들고 고치고 지우고
시험하는 API·CLI·웹과, LDAP 영역의 로그인이 디렉터리에서 사용자를 확인해 외부 사용자와 역할을 정하는 규칙을 적는다. 클러스터 관리자가
사내 디렉터리를 연결할 때 쓰고, 그 디렉터리의 사용자는 `<사용자>@<영역>` 이름의 사용자로 일한다.

## Requirements

### Requirement: 영역은 클러스터 관리자만 읽고 바꾸고 시험한다

API는 `GET /realms`, `GET /realms/{key}`, `POST /realms`, `PUT /realms/{key}`, `DELETE /realms/{key}`, `POST /realms/{key}/actions/test`에
루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: operator와 viewer

- **GIVEN** 영역 `corp`가 있고 부른 사용자의 역할이 `operator`나 `viewer`다
- **WHEN** 위 경로를 부른다
- **THEN** 읽기까지 모두 403 `forbidden`이고 영역은 그대로다
- **AND** 거절된 시험 요청은 디렉터리에 연결하지 않는다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 `GET /realms`를 부른다
- **THEN** 401 `unauthorized`다

### Requirement: 영역의 비밀은 있는지만 보인다

API·CLI·웹은 영역의 비밀(LDAP의 `bind_password`, OIDC의 `client_secret`)을 응답·화면·감사 기록에 싣지 않고 저장된 것이 있는지만
`has_bind_password`·`has_client_secret`으로 알려야 한다(SHALL).

#### Scenario: 만들기와 읽기의 응답

- **WHEN** 서비스 계정이 있는 영역 `corp`를 `POST /realms`로 만들고 이름과 id로 읽는다
- **THEN** 201과 200이고 두 응답의 `backend`에 `bind_password`가 없으며 `has_bind_password`는 `true`다
- **AND** `GET /realms`의 `items`도 같은 모양이다

#### Scenario: 감사 기록

- **WHEN** 관리자가 영역을 만들고 지운다
- **THEN** 감사 로그에 `POST /realms`(201)와 `DELETE /realms/{key}`(204, 대상 `corp`)가 남고 비밀번호는 어디에도 없다

#### Scenario: CLI로 본다

- **WHEN** `orbivisorctl realm show corp`를 부른다
- **THEN** `bind password: set`(없으면 `none`)과 `ca: system roots`(`ca_pem`이 있으면 `custom (PEM)`)가 나온다
- **AND** `orbivisorctl realm list`는 `NAME`, `DISPLAY`, `KIND`, `URL` 네 칸만 보인다

#### Scenario: CLI로 OIDC 영역을 본다

- **WHEN** OIDC 영역 `okta`에 `orbivisorctl realm show okta`를 부른다
- **THEN** `issuer`, `client id`, `client secret: set`(없으면 `none`)과 IdP에 등록할 주소의 경로 `callback path: /api/v1/auth/oidc/callback`이 나온다
- **AND** `orbivisorctl realm list`의 `URL` 칸은 `issuer`다

#### Scenario: CLI로 SAML 영역을 본다

- **WHEN** SCIM을 켠 SAML 영역 `corp`에 `orbivisorctl realm show corp`를 부른다
- **THEN** `sp entity id`, `acs path`, `metadata path`, `certificates expire`, `scim: enabled`가 보이고 토큰은 없다
- **AND** `orbivisorctl realm list`의 `URL` 칸은 `sso_url`이다

#### Scenario: 웹의 요청 보기

- **WHEN** 웹의 영역 작성기에 새 비밀번호나 클라이언트 비밀을 넣고 보낼 요청을 펼쳐 본다
- **THEN** `bind_password`와 `client_secret`의 값은 `••••••`로 보인다

### Requirement: 영역 이름은 리소스 이름이고 바꿀 수 없다

API는 영역의 `name`이 없거나 리소스 이름 규칙에 어긋나거나 `local`이거나 UUID로 읽히면, 그리고 바꾸기의 `name`이 지금 이름과 다르면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 예약된 이름

- **WHEN** `"name": "local"`로 `POST /realms`를 부른다
- **THEN** 400 `invalid_request`이고 메시지는 `the realm name "local" is reserved for local users`다

#### Scenario: 이름이 없거나 형식이 아니다

- **WHEN** `name`을 빼거나, `Corp`나 UUID 꼴의 이름으로 만든다
- **THEN** 모두 400 `invalid_request`이고, 뺀 때의 메시지는 `name is required`다

#### Scenario: 바꾸기에 다른 이름을 적는다

- **WHEN** `"name": "other"`로 `PUT /realms/corp`를 부른다
- **THEN** 400 `invalid_request`다. `"name": "corp"`는 받는다

#### Scenario: 이미 있는 이름

- **WHEN** 영역 `corp`가 있는데 같은 이름으로 만든다
- **THEN** 409 `name_taken`이다

### Requirement: LDAP 칸과 그룹 매핑은 저장하기 전에 검사한다

API는 영역을 만들거나 바꿀 때 LDAP의 `url`, `base_dn`, `user_filter`, `group_attr`, `bind_dn`·`bind_password`의 짝, `timeout_secs`나 영역의 종류와
관계없이 쓰는 `roles.groups[].group`이 규칙에 맞지 않으면 아무것도 저장하지 않고 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 형식이 아닌 URL

- **WHEN** `url`이 `https://ldap.example.com`이나 `ldap://`(호스트 없음)이다
- **THEN** 400이고 메시지는 `url must be ldap://host[:port] or ldaps://host[:port]`다

#### Scenario: 사용자 필터

- **WHEN** `user_filter`에 `{username}`이 없거나 두 번 나온다
- **THEN** 400이고 메시지는 `user_filter must contain {username} exactly once`다

#### Scenario: 서비스 계정의 짝

- **WHEN** `bind_dn`에 비밀번호가 없거나 빈 글이고, 또는 `bind_dn` 없이 `bind_password`만 있다
- **THEN** 각각 `bind_dn needs bind_password; remove bind_dn for an anonymous search`와 `bind_password needs bind_dn`으로 400이다
- **AND** 둘 다 없으면 익명으로 찾는 영역으로 저장한다

#### Scenario: 시간 제한과 빈 값

- **WHEN** `timeout_secs`가 0이나 31이거나, `base_dn`·`group_attr`·그룹 매핑의 `group`이 비었다
- **THEN** 400이다. `timeout_secs`는 1과 30을 받는다

#### Scenario: OIDC 영역의 그룹 매핑

- **WHEN** OIDC 영역의 `roles.groups[].group`이 비었거나 공백뿐이다
- **THEN** 400이고 메시지는 `roles.groups[].group must not be empty`다

#### Scenario: 모르는 칸과 종류

- **WHEN** 본문이나 `backend`에 모르는 칸이 있거나 `backend.kind`가 `saml`이다
- **THEN** 400 `invalid_request`다

### Requirement: 주지 않은 LDAP 설정은 기본값으로 채운다

API는 LDAP 영역의 본문에 `user_filter`, `group_attr`, `timeout_secs`가 없으면 각각 `(&(objectClass=person)(uid={username}))`, `memberOf`,
10초로 저장해야 한다(SHALL).

#### Scenario: 꼭 있어야 하는 값만 준다

- **WHEN** `kind`, `url`, `base_dn`과 서비스 계정만 적어 영역을 만든다
- **THEN** 201이고 응답의 `backend`에 세 기본값이 들어 있다
- **AND** `ca_pem`은 응답에 없다(시스템 루트를 쓴다)

### Requirement: 저장된 비밀번호는 연결 대상이 그대로일 때만 이어 쓴다

API는 `PUT /realms/{key}`의 LDAP 본문에 `bind_password`가 없으면 `url`, `bind_dn`, `ca_pem`이 모두 저장된 값과 같을 때만 저장된 비밀번호를
두고, 하나라도 다르면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 표시 이름만 바꾼다

- **WHEN** 비밀번호를 빼고 `display`만 바꿔 `PUT`을 부른다
- **THEN** 200이고 `has_bind_password`는 `true`이며 저장된 비밀번호는 그대로다

#### Scenario: 서버를 바꾸면서 비밀번호를 뺀다

- **WHEN** `url`이나 `bind_dn`이나 `ca_pem`을 바꾸거나 `bind_dn`을 빼면서 비밀번호를 주지 않는다
- **THEN** 400이고 메시지는 `bind_password must be given again when url, bind_dn or ca_pem changes`다
- **AND** 영역은 바뀌지 않는다

#### Scenario: 비밀번호를 지운다

- **WHEN** `bind_password`를 빈 글로 주고 `bind_dn`도 뺀다
- **THEN** 200이고 `has_bind_password`는 `false`다
- **AND** `bind_dn`을 남기고 빈 글을 주면 400이다

#### Scenario: 저장된 비밀번호가 없다

- **GIVEN** 익명으로 찾는 영역
- **WHEN** 비밀번호 없이 `url`을 바꾼다
- **THEN** 200이고 익명으로 남는다

#### Scenario: 영역의 종류를 바꾼다

- **WHEN** 비밀번호가 저장된 LDAP 영역을 `client_secret` 없는 OIDC 본문으로, 또는 비밀이 저장된 OIDC 영역을 `bind_dn`만 있는 LDAP 본문으로 바꾼다
- **THEN** 저장된 비밀을 이어 쓰지 않는다. 앞은 200이고 `has_client_secret`이 `false`이며, 뒤는 400
  `bind_dn needs bind_password; remove bind_dn for an anonymous search`다

### Requirement: 연결 대상은 다듬은 값으로 저장하고 비교한다

API는 `url`과 `bind_dn`의 앞뒤 공백을 떼고 `ca_pem`은 CRLF를 LF로 바꿔 앞뒤 공백을 뗀 값으로 저장하고 비교해야 한다(SHALL).

#### Scenario: 끝 줄바꿈이 있는 CA

- **GIVEN** CRLF 줄과 끝 줄바꿈이 있는 CA로 만든 영역
- **WHEN** 다듬은 같은 CA로, 비밀번호를 빼고 `PUT`을 부른다
- **THEN** 200이고 저장된 비밀번호가 남는다

### Requirement: 영역 변경은 SCIM 설정을 유지하고 revision을 확인한다

API는 `PUT /realms/{key}`의 본문으로 표시 이름·인증 설정·역할 매핑을 바꾸되 기존 SCIM 설정은 유지하고, `PUT`과 `DELETE`의 `If-Match`가 지금 revision과 다르면 412 `revision_mismatch`로
거절해야 한다(SHALL).

#### Scenario: 읽은 revision으로 바꾼다

- **WHEN** 읽은 revision을 `If-Match`로 주고 `roles`를 `{"groups": []}`로 바꾼다
- **THEN** 200이고 revision이 커지며 옛 그룹 매핑과 기본 역할은 남지 않는다

#### Scenario: SCIM을 켠 영역의 역할 매핑을 바꾼다

- **GIVEN** SAML 영역 `corp`의 SCIM 그룹 `platform`에 두 사용자가 있다
- **WHEN** 관리자가 `Platform`을 `operator`에 연결하는 매핑을 저장한다
- **THEN** 200이고 `scim_enabled`는 `true`로 남으며 영역 조회에 토큰 값이나 해시가 없다
- **AND** 저장 직후 두 사용자의 역할을 다시 계산해 다음 로그인 전에 `operator`로 바꾼다. 재계산이 실패하면 경고를 남기고 저장한 영역은 그대로 둔다

#### Scenario: SCIM을 켠 채 LDAP로 바꾼다

- **WHEN** SCIM을 켠 `corp`에 유효한 LDAP 설정을 담아 `PUT /realms/corp`를 부른다
- **THEN** LDAP 영역은 SCIM을 쓸 수 없어 400 `invalid_request`이고 영역은 그대로다

#### Scenario: 옛 revision

- **WHEN** 이미 바뀐 영역에 옛 revision을 `If-Match`로 주고 `PUT`을 부른다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 옛 revision으로 지운다

- **WHEN** 이미 바뀐 영역에 옛 revision을 `If-Match`로 주고 `DELETE /realms/corp`를 부른다
- **THEN** 412 `revision_mismatch`이고 영역은 남는다

#### Scenario: 빈 표시 이름

- **WHEN** `display`를 빈 글이나 공백만으로 준다
- **THEN** 표시 이름이 없는 영역으로 저장하고 응답에 `display`가 없다

#### Scenario: 바뀐 것이 없다

- **WHEN** 다듬은 결과가 저장된 값과 같은 본문을 보낸다
- **THEN** 200이고 아무것도 쓰지 않아 revision이 그대로다

#### Scenario: If-Match 없이 겹친다

- **WHEN** `If-Match` 없는 `PUT`이 쓰는 사이 영역이 바뀐다
- **THEN** 다시 읽어 바꾸고, 10번 모두 겹치면 409 `busy`다

#### Scenario: 없는 영역

- **WHEN** 없는 이름으로 `GET`, `PUT`, `DELETE`를 부른다
- **THEN** 404 `not_found`다

### Requirement: 영역 쓰기는 모든 노드가 이 빌드의 판일 때만 한다

API는 이 빌드보다 낮은 판이거나 판을 적지 않은 노드가 하나라도 있으면 영역을 만들거나 지우는 요청과 저장된 값을 바꾸는 `PUT`을 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 낮은 판의 노드가 남아 있다

- **GIVEN** 롤링 업그레이드 중이라 낮은 판의 노드(위트니스 포함)가 있다
- **WHEN** `POST /realms`, 표시 이름을 바꾼 `PUT /realms/corp`, `DELETE /realms/corp`를 부른다
- **THEN** 셋 다 409 `cluster_upgrading`이고 영역은 그대로다
- **AND** `GET /realms`와 `GET /realms/corp`, 그리고 저장된 값과 같은 본문의 `PUT /realms/corp`는 200이다

### Requirement: 영역의 역할 매핑은 모든 노드가 지원해야 한다

API는 영역의 기본 역할과 그룹별 역할을 저장할 때 모든 노드가 `none`에는 `folders`를, `auditor`에는 `audit-hardening`을 지원하고 내장 감사자 이름과 충돌이 없는지 확인해야 한다(SHALL).

#### Scenario: 감사자 매핑

- **WHEN** `audit-hardening`을 알리지 않은 노드가 있을 때 `roles.default` 또는 `roles.groups[].role`에 `auditor`를 넣어 저장한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 사용자 정의 역할과 충돌

- **WHEN** 모든 노드가 지원해도 같은 이름의 사용자 정의 역할이 있는 상태에서 `auditor`를 매핑한다
- **THEN** 409 `role_name_taken`이다

#### Scenario: 기본 역할을 none으로 만든다

- **GIVEN** 모든 노드의 판은 이 빌드 이상이지만 `folders`를 알리지 않은 노드가 있다
- **WHEN** `roles.default`가 `none`인 영역을 만들거나, 있는 영역에 `none` 그룹 매핑을 넣는다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `none`이 없는 같은 영역은 만들 수 있다

### Requirement: 로그인하기 전에 영역 목록을 읽을 수 있다

API는 인증 없는 `GET /auth/realms`에 이름·표시 이름·종류만 담아, `local`을 맨 앞에 두고 나머지를 이름 순으로 답해야 한다(SHALL).

#### Scenario: 영역이 없다

- **WHEN** 영역이 없는 클러스터에서 부른다
- **THEN** 200이고 `[{"name": "local", "display": null, "kind": "local"}]`이다

#### Scenario: 영역이 여럿이다

- **GIVEN** LDAP 영역 `zeta`(표시 이름 `Zeta`), `corp`(표시 이름 없음), `ad`(표시 이름 `AD`)
- **WHEN** 로그인하지 않고 부른다
- **THEN** `local`, `ad`, `corp`, `zeta` 차례이고 `corp`의 `display`는 `null`이며 종류는 `ldap`이다

#### Scenario: SAML 영역의 공개 목록과 관리자 조회

- **WHEN** 로그인 전에 SAML 영역 `corp`를 `GET /auth/realms`에서 찾는다
- **THEN** `kind`는 `saml`이고 `backend`와 `scim_enabled`는 보이지 않는다
- **AND** 관리자의 `GET /realms/corp`에는 `backend.kind`가 `saml`이고 SCIM을 켜지 않았으면 `scim_enabled`가 `false`다

### Requirement: 비밀번호 로그인은 있는 LDAP 영역에만 된다

API는 `POST /auth/login`의 `realm`이 `local`이 아니면 그 이름의 LDAP 영역으로 확인하고, OIDC·SAML 영역이거나 사용자와 영역의 이름 형식은 맞는데 그런
영역이 없으면 시도로 세지 않고 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 없는 영역

- **WHEN** `{"username": "alice", "password": "<비밀번호>", "realm": "nowhere"}`로 로그인한다
- **THEN** 400 `invalid_request`이고 메시지는 `unknown realm "nowhere"`다

#### Scenario: OIDC 영역

- **WHEN** OIDC 영역 `okta`에 비밀번호로 21번 로그인한다
- **THEN** 모두 400이고 메시지는 `realm okta signs in through its identity provider`다
- **AND** 같은 주소에서 하는 로컬 로그인은 막히지 않는다

#### Scenario: SAML 영역

- **WHEN** `realm`을 `corp`로 지정해 SAML 영역에 비밀번호 로그인을 요청한다
- **THEN** 400 `invalid_request`이고 메시지는 `realm corp signs in through its identity provider`다

#### Scenario: 로컬 로그인으로 외부 사용자 이름을 쓴다

- **GIVEN** 한 번 로그인한 외부 사용자 `alice@corp`
- **WHEN** `realm` 없이, 또는 `"realm": "local"`로 `alice@corp`에 로그인한다
- **THEN** 401 `invalid_credentials`다

### Requirement: 외부 사용자의 이름은 `<사용자>@<영역>`이다

API는 LDAP 로그인 이름의 사용자 부분을 소문자로 바꿔 디렉터리에 묻고 `<사용자>@<영역>`을 사용자 이름으로 쓰며, 사용자 부분이 1~64자의
`a-z`·`0-9`·`.`·`_`·`-`가 아니면 401 `invalid_credentials`로 거절해야 한다(SHALL).

#### Scenario: 대문자로 로그인한다

- **GIVEN** `alice`로 로그인한 적이 있는 영역 `corp`
- **WHEN** `Alice`로 로그인한다
- **THEN** 200이고 이름은 `alice@corp`이며 새 사용자를 만들지 않는다

#### Scenario: 이름이 될 수 없는 글

- **WHEN** `no one`, `a@b`, 빈 글로 로그인한다
- **THEN** 401 `invalid_credentials`이고 디렉터리에 묻지 않는다
- **AND** 시도는 주소로만 센다

### Requirement: 디렉터리와는 TLS로만 말한다

노드는 `ldaps://`는 처음부터 TLS로, `ldap://`는 StartTLS로 연결하고, 서버 인증서를 `ca_pem`(없으면 시스템 루트)과 URL의 호스트 이름으로
확인하지 못하면 바인드하지 않아야 한다(SHALL).

#### Scenario: 두 방식의 연결

- **WHEN** `ldaps://`와 `ldap://` 영역으로 같은 사용자가 로그인한다
- **THEN** 둘 다 TLS 안에서 서비스 계정 바인드·검색·사용자 바인드를 하고 성공한다

#### Scenario: StartTLS를 거절하는 서버

- **WHEN** `ldap://` 서버가 StartTLS를 받지 않는다
- **THEN** 어떤 바인드도 보내지 않고 디렉터리를 쓸 수 없는 것으로 끝난다

#### Scenario: 이름이 다른 인증서

- **GIVEN** 인증서는 `127.0.0.1`의 것인데 URL의 호스트는 `localhost`다
- **WHEN** 로그인한다
- **THEN** 바인드 없이 실패한다

#### Scenario: `ca_pem`이 믿지 않는 CA

- **WHEN** `ca_pem`이 서버 인증서를 서명하지 않은 CA다
- **THEN** 시스템 루트를 보지 않고 실패한다

### Requirement: 필터에 맞는 항목이 하나일 때만 그 항목으로 바인드한다

노드는 서비스 계정(없으면 익명)으로 `base_dn` 아래에서 로그인 이름을 LDAP 필터 규칙으로 이스케이프해 넣은 `user_filter`를 찾고, 맞는
항목이 정확히 하나일 때만 그 DN과 받은 비밀번호로 바인드해야 한다(SHALL).

#### Scenario: 서비스 계정의 비밀을 풀지 못한다

- **GIVEN** 서비스 계정 `bind_dn`을 지정했다
- **WHEN** 이 노드에서 `bind_password`가 없거나 빈 글자로 읽힌다
- **THEN** 바인드를 한 번도 보내지 않고 `LdapError::Unavailable`로 끝난다

#### Scenario: 한 명을 찾는다

- **WHEN** `alice`로 로그인한다
- **THEN** 서비스 계정 바인드, 검색 한 번, 사용자 바인드를 차례로 하고 찾은 항목의 `group_attr` 값을 그룹으로 읽는다

#### Scenario: 같은 이름이 둘 이상이다

- **WHEN** 필터에 항목이 둘 이상 맞거나 서버가 크기 제한 초과(결과 4)로 답한다
- **THEN** 사용자 바인드를 하지 않고 자격 증명 실패로 끝난다
- **AND** 크기 제한 2로 묻고, 서버가 더 보내도 둘째 항목에서 검색을 버린다

#### Scenario: 이름에 든 특수 문자

- **WHEN** 디렉터리 확인에 `*`나 `)`가 든 이름을 넘긴다
- **THEN** 서버는 그 글자 그대로의 값을 받고 다른 사용자와 맞지 않는다

#### Scenario: 서비스 계정이 없는 영역

- **WHEN** `bind_dn`이 없는 영역으로 로그인한다
- **THEN** 바인드 없이 익명으로 찾고 사용자 바인드만 한다

#### Scenario: 속성 이름의 대소문자와 검색 참조

- **WHEN** 서버가 `memberOf`를 `memberof`로 돌려주고 항목과 함께 검색 참조(referral)를 보낸다
- **THEN** 그 속성의 값을 그룹으로 읽고, 참조는 따라가지도 항목으로 세지도 않는다

### Requirement: 자격 증명 실패는 까닭을 구별해 알리지 않는다

API는 없는 사용자, 여러 항목, 틀린 비밀번호, 빈 비밀번호를 모두 로컬 로그인과 같은 401 `invalid_credentials`로 답하고, 디렉터리 확인의
이 실패는 시작한 지 적어도 300ms 뒤에 끝내야 한다(SHALL).

#### Scenario: 틀린 비밀번호와 없는 사용자

- **WHEN** 틀린 비밀번호로, 그리고 디렉터리에 없는 이름으로 로그인한다
- **THEN** 둘 다 401이고 메시지는 `wrong username or password`다
- **AND** 확인은 300ms보다 빨리 끝나지 않는다

#### Scenario: 빈 비밀번호

- **WHEN** 비밀번호를 빈 글로 보낸다
- **THEN** 디렉터리에 연결하지 않고 실패한다

### Requirement: 디렉터리를 쓸 수 없으면 503으로 답한다

API는 연결·TLS·서비스 계정 바인드·검색이 실패하거나 사용자 바인드가 틀린 비밀번호(결과 49)가 아닌 까닭으로 실패하면 503
`realm_unavailable`로 답하고 까닭은 노드의 로그에만 남겨야 한다(SHALL).

#### Scenario: 디렉터리가 꺼져 있다

- **WHEN** 닿지 않는 디렉터리의 영역 `corp`로 로그인한다
- **THEN** 503 `realm_unavailable`이고 메시지는 `the directory of realm corp is unavailable`이다

#### Scenario: 서비스 계정 비밀번호가 틀렸다

- **WHEN** 저장된 서비스 계정 비밀번호로 바인드하지 못한다
- **THEN** 사용자의 잘못이 아니므로 401이 아니라 503이다

### Requirement: 디렉터리 확인은 정해진 시간 안에 끝난다

노드는 연결(TLS까지), 바인드, 검색의 응답 하나하나를 기다리는 시간은 `timeout_secs`를, 확인 전체는 `timeout_secs × 4 + 1`초를 넘기지 않고, 넘으면
디렉터리를 쓸 수 없는 것으로 끝내야 한다(SHALL).

#### Scenario: 답을 끝없이 보내는 서버

- **GIVEN** `timeout_secs`가 1이고 서버가 검색 참조를 끝없이 보낸다
- **WHEN** 로그인을 확인한다
- **THEN** 5초에 `timed out`으로 끝난다

#### Scenario: 답하지 않는 서버

- **WHEN** 연결만 받고 답하지 않는 서버에 `timeout_secs` 1로 묻는다
- **THEN** 5초 안에 디렉터리를 쓸 수 없는 것으로 끝난다

### Requirement: 역할은 맞는 그룹 매핑 가운데 가장 높은 것이다

API는 외부 사용자의 역할을 `roles.groups` 가운데 사용자의 그룹과 맞는 것 중 가장 높은 역할(`admin` > `operator` > `auditor` > `viewer` > `none`)로, 맞는
것이 없으면 `roles.default`로 정하고, 기본 역할도 없는 LDAP 로그인은 사용자를 만들지 않고 403 `no_role`로 거절해야 한다(SHALL).

#### Scenario: 그룹이 여럿 맞는다

- **GIVEN** 직원 그룹은 `viewer`, 관리자 그룹은 `admin`으로 매핑했다
- **WHEN** 두 그룹에 든 `alice`가 로그인한다
- **THEN** 역할은 `admin`이다

#### Scenario: 감사자와 다른 그룹이 같이 맞는다

- **WHEN** `auditor`와 `viewer`가 함께 맞는 사용자와 `auditor`와 `operator`가 함께 맞는 사용자의 역할을 정한다
- **THEN** 앞은 `auditor`, 뒤는 `operator`다

#### Scenario: 그룹 이름의 비교

- **WHEN** 디렉터리의 그룹 값이 매핑과 ASCII 대소문자나 앞뒤 공백만 다르다
- **THEN** 맞는 것으로 본다
- **AND** 그 밖에는 DN을 풀지 않고 글자로 비교하므로, 일부만 같은 값이나 ASCII 밖 글자의 대소문자가 다른 값(`É`와 `é`)은 맞지 않는다

#### Scenario: 맞는 매핑이 기본 역할보다 낮다

- **GIVEN** 기본 역할이 `admin`이고 사용자는 `viewer` 그룹에만 든다
- **WHEN** 로그인한다
- **THEN** 역할은 `viewer`다

#### Scenario: 맞는 것이 없다

- **GIVEN** 기본 역할이 없는 영역
- **WHEN** 매핑한 그룹에 들지 않은 `carol`이 맞는 비밀번호로 로그인한다
- **THEN** 403 `no_role`이고 `carol@corp` 사용자는 생기지 않는다

#### Scenario: 기본 역할이 none이다

- **WHEN** 기본 역할이 `none`인 영역에 맞는 그룹이 없는 사용자가 로그인한다
- **THEN** 로그인은 되고 전역 역할은 `none`이다

### Requirement: 로그인은 외부 사용자를 만들고 역할이 바뀌면 옛 세션을 끝낸다

API는 LDAP 로그인에 성공하면 `<사용자>@<영역>` 사용자가 없을 때 비밀번호 없이 만들고, 있으면 역할이 달라졌을 때 역할을 고치며 그 사용자의 앞선
세션을 끝내야 한다(SHALL).

#### Scenario: 첫 로그인

- **WHEN** `alice`가 영역 `corp`로 처음 로그인한다
- **THEN** 200이고 본문의 `name`은 `alice@corp`, `realm`은 `corp`다
- **AND** 사용자 목록에 `realm`이 `corp`인 사용자로 보인다

#### Scenario: 다시 로그인한다

- **WHEN** 그룹이 그대로인 `alice`가 다시 로그인한다
- **THEN** 사용자의 스펙은 바뀌지 않고 상태의 로그인 때만 옮긴다

#### Scenario: 그룹이 바뀌었다

- **GIVEN** `viewer`로 로그인해 둔 `bob`
- **WHEN** 디렉터리에서 관리자 그룹으로 옮긴 뒤 다시 로그인한다
- **THEN** 새 세션의 역할은 `admin`이고 앞선 세션들은 다음 요청부터 401이다

#### Scenario: 관리자가 역할을 바꿔 두었다

- **GIVEN** 관리자가 `bob@corp`의 역할을 `operator`로 바꿨다
- **WHEN** `bob`이 다시 로그인한다
- **THEN** 역할은 매핑이 정한 `viewer`로 돌아간다

#### Scenario: 첫 로그인이 겹친다

- **WHEN** 같은 사용자의 첫 로그인 넷이 한꺼번에 온다
- **THEN** 모두 200이고 사용자는 하나만 생긴다

#### Scenario: 디렉터리나 매핑만 바뀌었다

- **GIVEN** `viewer`로 로그인해 둔 `bob`
- **WHEN** 디렉터리에서 `bob`의 계정을 막거나 그룹을 바꾸거나, 관리자가 영역의 그룹 매핑을 바꾼다
- **THEN** `bob`이 다시 로그인할 때까지 앞선 세션은 통하고 역할과 적어 둔 그룹 값은 그대로다

#### Scenario: 로그인할 때 감사자 역할을 다시 확인한다

- **WHEN** 외부 사용자를 처음 만들거나 이전 역할을 `auditor`로 바꾼다
- **THEN** `audit-hardening` 지원을 확인하고 같은 이름의 사용자 정의 역할이 있으면 409 `role_name_taken`으로 거절한다
- **AND** 기존 역할이 그대로면 그룹만 바뀌어도 이 검사는 다시 하지 않는다

### Requirement: 로그인 때 본 그룹을 외부 사용자에 적는다

API는 LDAP 로그인 때 읽은 그룹 값을 앞뒤 공백을 떼고 빈 값과 겹친 값을 뺀 뒤 외부 사용자에 적고, 이 값만 바뀌었을 때는 세션을 끝내지 않아야
한다(SHALL).

#### Scenario: 그룹만 바뀌었다

- **GIVEN** 역할은 그대로인 채 디렉터리의 그룹 하나가 늘었다
- **WHEN** 사용자가 다시 로그인한다
- **THEN** 사용자의 그룹 값이 새 목록으로 바뀌고 앞선 세션은 남는다

#### Scenario: 다듬을 값이 있다

- **WHEN** 디렉터리가 그룹 값으로 `cn=b`, ` cn=a `, `cn=a`, 빈 글을 돌려준다
- **THEN** 사용자에 적는 값은 `cn=a`, `cn=b` 둘이다

### Requirement: 섞인 판에서는 영역 로그인을 거절한다

API는 이 빌드보다 낮은 판이거나 판을 적지 않은 노드가 하나라도 있으면, 디렉터리와 역할을 확인한 LDAP 로그인을 외부 사용자를 만들거나 고치지
않고 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 업그레이드 중의 첫 로그인

- **GIVEN** 낮은 판의 노드가 남아 있다
- **WHEN** `alice`가 올린 노드에서 영역 `corp`로 로그인한다
- **THEN** 409 `cluster_upgrading`이고 `alice@corp`는 생기지 않는다

#### Scenario: 이미 있는 외부 사용자

- **GIVEN** 업그레이드 전에 로그인한 적이 있고 역할과 그룹이 그대로인 사용자
- **WHEN** 업그레이드 중에 올린 노드에서 다시 로그인한다
- **THEN** 쓸 것이 없어도 409 `cluster_upgrading`이다

#### Scenario: 틀린 비밀번호

- **WHEN** 업그레이드 중에 틀린 비밀번호로 로그인한다
- **THEN** 판보다 디렉터리를 먼저 보므로 401 `invalid_credentials`다

### Requirement: 끝까지 성공하지 못한 영역 로그인은 실패로 센다

API는 있는 LDAP 영역에 형식이 맞는 이름으로 온 로그인을 외부 사용자 이름과 주소로 시도 제한에 세고, 세션을 만들 사용자를 정했을 때만 그 시도를
실패에서 빼야 한다(SHALL).

#### Scenario: 틀린 비밀번호가 이어진다

- **WHEN** `alice`가 `corp`에 틀린 비밀번호로 5번 로그인한다
- **THEN** 여섯째는 맞는 비밀번호여도, 이름을 `ALICE`로 적어도 429 `too_many_attempts`다
- **AND** `bob`의 영역 로그인과 로컬 사용자의 로그인은 막히지 않는다

#### Scenario: 역할이 없는 사용자

- **WHEN** 매핑되는 역할이 없는 `carol`이 맞는 비밀번호로 5번 로그인해 403을 받는다
- **THEN** 여섯째는 429 `too_many_attempts`다

#### Scenario: 503과 409

- **WHEN** 디렉터리가 꺼졌거나 섞인 판이라 503이나 409를 받는다
- **THEN** 그 시도도 실패로 남는다

### Requirement: 영역 로그인의 감사 기록에 이름과 영역을 적는다

API는 LDAP 로그인마다 감사 기록의 설명을 `username=<이름> realm=<영역>`으로 적되 형식이 맞지 않는 부분은 `<invalid>`로 바꿔야 한다(SHALL).

#### Scenario: 성공과 실패

- **WHEN** `alice`가 `corp`에 로그인하고 `bob`이 틀린 비밀번호로 로그인한다
- **THEN** 200의 설명은 `username=alice realm=corp`이고 주체는 `alice@corp`이며, 401의 설명은 `username=bob realm=corp`다

#### Scenario: 영역 이름이 형식에 맞지 않는다

- **WHEN** `realm`에 `Bad Realm`을 적는다
- **THEN** 401 `invalid_credentials`이고 설명은 `username=bob realm=<invalid>`다

### Requirement: 영역을 지우면 그 사용자의 세션이 멈추고 사용자는 남는다

API는 `DELETE /realms/{key}`로 영역이 없어진 뒤 그 영역에 속한 사용자의 요청을 401로 거절하되 사용자와 세션 기록은 지우지 않아야 한다(SHALL).

#### Scenario: 영역을 지운다

- **GIVEN** `alice@corp`가 로그인해 있다
- **WHEN** 관리자가 `DELETE /realms/corp`를 부르거나 `orbivisorctl realm remove corp`를 쓴다
- **THEN** 204이고 `alice@corp`의 세션은 다음 요청부터 401이며 사용자는 남는다

#### Scenario: 같은 이름으로 다시 만든다

- **WHEN** 끝나지 않은 세션이 남은 동안 같은 이름의 영역을 다시 만든다
- **THEN** 그 세션이 다시 통한다

#### Scenario: 웹에서 지운다

- **WHEN** 관리자가 웹에서 영역 `lab`의 삭제를 고른다
- **THEN** 확인 창에서 삭제를 누른 뒤에만 `DELETE /realms/lab`을 부른다

### Requirement: 영역 시험은 디렉터리 확인을 단계로 보인다

API는 LDAP 영역의 `POST /realms/{key}/actions/test`에서 디렉터리 확인을 `connect`, `service_bind`, `search`, `user_bind`, `groups` 차례로 해 실패한
단계에서 멈춘 결과를 200으로 답하고 사용자도 세션도 만들지 않아야 한다(SHALL).

#### Scenario: 모두 성공한다

- **WHEN** 관리자가 `alice`의 이름과 비밀번호로 시험한다
- **THEN** 다섯 단계가 모두 `ok`이고 `dn`, `groups`, 정해질 `role`이 나온다
- **AND** 응답에 사용자 비밀번호와 서비스 계정 비밀번호가 없다

#### Scenario: 틀린 비밀번호

- **WHEN** `bob`의 틀린 비밀번호로 시험한다
- **THEN** 200이고 마지막 단계는 실패한 `user_bind`이며 `dn`은 찾은 항목, `groups`는 빈 배열, `role`은 `null`이다

#### Scenario: 없는 사용자와 꺼진 디렉터리

- **WHEN** 없는 사용자로, 그리고 닿지 않는 디렉터리로 시험한다
- **THEN** 각각 `search`와 `connect`에서 멈추고 `dn`은 `null`이다

#### Scenario: 이름이나 비밀번호가 없다

- **WHEN** 본문을 비우거나 `username`만 준다
- **THEN** 400이고 메시지는 `username and password are required to test an LDAP realm`이다

#### Scenario: 로그인의 제한을 받지 않는다

- **GIVEN** 낮은 판의 노드가 남아 있다
- **WHEN** 관리자가 틀린 비밀번호로 여섯 번 이어서 시험한다
- **THEN** 409나 429가 아니라 모두 200이고, 로그인 시도로 세지 않는다
- **AND** 실패한 결과도 300ms를 기다리지 않고 답한다

#### Scenario: 빈 비밀번호로 시험한다

- **WHEN** 있는 사용자의 이름과 빈 글 비밀번호로 시험한다
- **THEN** 로그인과 달리 연결해 사용자를 찾고, 사용자 바인드는 보내지 않은 채 `user_bind`가 실패한 결과로 끝난다

#### Scenario: 시험이 마감에 걸린다

- **WHEN** `timeout_secs`가 1인 영역의 서버가 검색 참조를 끝없이 보낸다
- **THEN** 마지막 단계는 `timed out`으로 실패한 `search`다

#### Scenario: 웹에서 시험한다

- **WHEN** 관리자가 웹에서 LDAP 영역의 시험에 이름과 비밀번호를 넣는다
- **THEN** 단계 표와 찾은 DN, 그룹, 정해질 역할을 보이고, 역할이 없으면 로그인이 거절된다고 알린다
- **AND** OIDC·SAML 영역이면 입력 칸 없이 시험하고 단계 표만 보인다. SAML은 `certificates` 한 단계다

### Requirement: CLI의 `set-ldap`은 준 것만 바꾼다

CLI는 `orbivisorctl realm set-ldap`에서 영역을 읽어 준 값만 바꾼 본문을 읽은 revision의 `If-Match`로 보내고, 비밀번호는 주지 않으면 본문에서
빼야 한다(SHALL).

#### Scenario: 시간 제한만 바꾼다

- **WHEN** `orbivisorctl realm set-ldap corp --timeout 3`을 부른다
- **THEN** `timeout_secs`만 다른 `PUT`을 보내고 `bind_password`와 `has_bind_password`는 싣지 않는다

#### Scenario: 만들 때

- **WHEN** `orbivisorctl realm add-ldap corp --url … --base-dn …`만 준다
- **THEN** `backend`에는 `kind`, `url`, `base_dn`만 있고 나머지는 서버의 기본값을 쓴다
- **AND** `--group`을 주지 않아도 `roles`는 빈 그룹 표 `{"groups": []}`로 보낸다

#### Scenario: 그룹 매핑

- **WHEN** `--group cn=admins,dc=example,dc=com=admin`을 준다
- **THEN** 마지막 `=`에서 나누고, `set-ldap`이면 주어진 것으로 표 전체를 바꾼다

#### Scenario: 지우는 선택

- **WHEN** `--clear-bind-dn`을 준다
- **THEN** `bind_dn`을 빼고 `bind_password`를 빈 글로 보낸다
- **AND** `--clear-*`와 같은 값을 정하는 선택을 함께 주면 명령을 받지 않는다
- **AND** 바인드 DN이 남는데 `--clear-bind-password`만 주면 보내지 않고 오류로 끝난다

#### Scenario: 비밀번호는 파일에서 읽는다

- **WHEN** `add-ldap`이나 `set-ldap`에 `--bind-password-file <파일>`을 준다
- **THEN** 끝의 줄바꿈을 뗀 내용을 `bind_password`로 보낸다. `-`를 주면 표준 입력에서 읽고, 비밀번호를 인자로 받는 선택은 없다

#### Scenario: OIDC 영역이다

- **WHEN** OIDC 영역 `corp`에 `orbivisorctl realm set-ldap corp`를 쓴다
- **THEN** 바꾸는 요청을 보내지 않고 `realm corp is not an LDAP realm (its kind is oidc)`로 끝난다

### Requirement: CLI의 `realm test`는 실패한 단계가 있으면 오류로 끝난다

CLI는 `orbivisorctl realm test`의 단계 표를 보인 뒤 실패한 단계가 있으면 그 단계의 이름을 담은 오류로 끝나야 한다(SHALL).

#### Scenario: 연결하지 못한다

- **WHEN** `orbivisorctl realm test broken --user a --password-file <파일>`의 `connect`가 실패한다
- **THEN** 오류는 `realm broken: the connect step failed`다

#### Scenario: 역할만 없다

- **WHEN** 모든 단계가 성공했지만 정해질 역할이 없다
- **THEN** `role: none`을 보이고 성공으로 끝난다

#### Scenario: OIDC 영역을 시험한다

- **WHEN** `orbivisorctl realm test okta --user alice`를 부른다
- **THEN** 비밀번호를 묻지 않고 빈 본문으로 시험을 불러 단계 표만 보이며, `dn`·`groups`·`role` 줄은 없다
- **AND** 표준 오류에 `warning: --user is ignored for an OIDC realm`을 남긴다

#### Scenario: SAML 영역을 시험한다

- **WHEN** `orbivisorctl realm test corp --user alice`를 부른다
- **THEN** `warning: --user is ignored for an SAML realm`을 표준 오류에 남기고 `{}`로 시험을 요청해 `certificates` 단계를 보인다

#### Scenario: 비밀번호를 주지 않는다

- **WHEN** LDAP 영역에 `--user alice`만 준다
- **THEN** 비밀번호를 터미널에서 묻는다. `--user` 없이 `--password-file`을 주면 명령을 받지 않는다

### Requirement: 웹의 영역 화면은 서버와 같은 규칙으로 먼저 막는다

웹의 `/settings/realms` 화면은 관리자에게만 영역을 읽어 보이고, 서버가 400으로 거절할 LDAP·OIDC 칸의 값과 비밀 빠짐을 보내기 전에 알려야 한다(SHALL).

#### Scenario: 관리자가 아니다

- **WHEN** `operator`가 주소로 바로 들어온다
- **THEN** 관리자만 다룬다는 안내를 보이고 `GET /realms`를 부르지 않는다

#### Scenario: 서버 주소만 바꾼다

- **GIVEN** 비밀번호가 저장된 영역
- **WHEN** URL이나 CA를 바꾸거나 바인드 DN을 다른 값으로 바꾸고 비밀번호를 비운 채 저장한다
- **THEN** 비밀번호를 다시 넣으라고 알리고 요청을 보내지 않는다
- **AND** 바인드 DN을 비웠으면 다시 넣으라는 글 대신 저장된 비밀번호 지우기를 고르라고 알리고 보내지 않는다

#### Scenario: 고쳐서 저장한다

- **GIVEN** revision 7이고 비밀번호가 저장된 영역 `corp`
- **WHEN** 비밀번호를 비워 둔 채 표시 이름만 바꿔 저장한다
- **THEN** `If-Match: 7`인 `PUT /realms/corp`를 보내고 본문에 `bind_password`가 없다
- **AND** 저장된 비밀번호 지우기를 고르면 바인드 DN도 비워야 빈 글 `bind_password`를 보낸다
- **AND** 고칠 때 이름은 읽기 전용이고 종류를 고르는 칸은 없다

#### Scenario: OIDC 영역의 칸

- **WHEN** `https://`가 아니거나 쿼리가 든 issuer, 빈 클라이언트 ID나 클레임, `openid`가 빠진 scope로 저장한다
- **THEN** 그 칸의 오류를 알리고 요청을 보내지 않는다
- **AND** 비밀이 저장된 영역의 issuer·클라이언트 ID·CA를 바꾸고 비밀을 비우면 다시 넣으라고 알리고, 비밀이 없는 공개 클라이언트에는 묻지 않는다

#### Scenario: 비슷하게 만든다

- **WHEN** `corp`에서 "비슷하게 만들기"를 고른다
- **THEN** 이름은 `corp-2`이고 나머지 설정은 같으며 비밀번호는 비어 있다

### Requirement: 웹은 IdP에 등록할 리디렉트 URI를 보인다

웹의 영역 작성기는 영역의 종류가 OIDC이면 지금 연 주소로 만든 리디렉트 URI를 읽기 전용으로 보이고 복사할 수 있게 해야 한다(SHALL).

#### Scenario: OIDC 영역을 만든다

- **GIVEN** 웹을 `https://10.0.0.11:8006`으로 열었다
- **WHEN** 관리자가 종류를 OIDC로 고르고 연결 칸들을 연다
- **THEN** 리디렉트 URI 칸은 `https://10.0.0.11:8006/api/v1/auth/oidc/callback`이고 고칠 수 없다
- **AND** 복사 단추를 누르면 같은 글이 클립보드에 담긴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 영역은 클러스터 관리자만 읽고 바꾸고 시험한다 | `crates/orbivisor-api/src/realms.rs::list_realms` `crates/orbivisor-api/src/realms.rs::test_realm` `crates/orbivisor-types/src/authz.rs::is_account_kind` | `crates/orbivisor-api/tests/realms.rs::only_admins_read_or_change_realms` `crates/orbivisor-api/tests/ldap.rs::only_admins_can_test_a_realm` | 시험 |
| 영역의 비밀은 있는지만 보인다 | `crates/orbivisor-api/src/realms.rs::LdapRealmView` `crates/orbivisorctl/src/cli.rs::realm_lines` `crates/orbivisor-api/src/realms.rs::OidcRealmView` `web/src/realms/create/realm.tsx::maskRealm` | `crates/orbivisor-api/tests/realms.rs::realms_are_created_read_updated_and_deleted` `crates/orbivisor-api/tests/realms.rs::realm_changes_are_audited` `crates/orbivisorctl/src/cli.rs::realm_show_lines` `crates/orbivisorctl/src/cli.rs::realm_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::realm_show_lines_for_oidc` `crates/orbivisorctl/src/cli.rs::saml_realm_bodies` `crates/orbivisorctl/src/cli.rs::realm_oidc_commands_call_the_api` `web/src/realms/RealmsPage.test.tsx` | 시험 |
| 영역 이름은 리소스 이름이고 바꿀 수 없다 | `crates/orbivisor-api/src/realms.rs::create_realm` `crates/orbivisor-api/src/realms.rs::update_realm` `crates/orbivisor-types/src/realm.rs::validate_realm_name` | `crates/orbivisor-api/tests/realms.rs::bad_realms_are_rejected` `crates/orbivisor-types/src/realm.rs::validates_realm_names` `crates/orbivisor-api/tests/realms.rs::realms_are_created_read_updated_and_deleted` | 시험 |
| LDAP 칸과 그룹 매핑은 저장하기 전에 검사한다 | `crates/orbivisor-types/src/realm.rs::RealmSpec` `crates/orbivisor-types/src/realm.rs::ldap_url_has_host` `crates/orbivisor-api/src/realms.rs::spec_of` | `crates/orbivisor-types/src/realm.rs::validates_ldap_realms` `crates/orbivisor-api/tests/realms.rs::bad_realms_are_rejected` | 시험 |
| 주지 않은 LDAP 설정은 기본값으로 채운다 | `crates/orbivisor-types/src/realm.rs::DEFAULT_USER_FILTER` `crates/orbivisor-types/src/realm.rs::DEFAULT_GROUP_ATTR` `crates/orbivisor-types/src/realm.rs::DEFAULT_TIMEOUT_SECS` | `crates/orbivisor-types/src/realm.rs::ldap_fields_have_defaults` `crates/orbivisor-api/tests/realms.rs::realms_are_created_read_updated_and_deleted` | 시험 |
| 저장된 비밀번호는 연결 대상이 그대로일 때만 이어 쓴다 | `crates/orbivisor-api/src/realms.rs::ldap_of` `crates/orbivisor-api/src/realms.rs::oidc_of` | `crates/orbivisor-api/tests/realms.rs::the_bind_password_is_kept_replaced_or_cleared` | 시험 |
| 연결 대상은 다듬은 값으로 저장하고 비교한다 | `crates/orbivisor-api/src/realms.rs::ldap_of` `crates/orbivisor-api/src/realms.rs::trim_pem` | `crates/orbivisor-api/tests/realms.rs::urls_dns_and_cas_are_trimmed_before_they_are_kept_or_compared` | 시험 |
| 영역 변경은 SCIM 설정을 유지하고 revision을 확인한다 | `crates/orbivisor-api/src/realms.rs::update_realm` `crates/orbivisor-api/src/realms.rs::delete_realm` `crates/orbivisor-api/src/realms.rs::spec_of` `crates/orbivisor-api/src/scim_sync.rs::settle_all` | `crates/orbivisor-api/tests/realms.rs::realms_are_created_read_updated_and_deleted` `crates/orbivisor-api/tests/realms.rs::bad_realms_are_rejected` `crates/orbivisor-types/src/realm.rs::scim_needs_a_single_sign_on_realm` `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` | 시험 |
| 영역 쓰기는 모든 노드가 이 빌드의 판일 때만 한다 | `crates/orbivisor-api/src/realms.rs::create_realm` `crates/orbivisor-api/src/realms.rs::delete_realm` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/realms.rs::update_realm` | `crates/orbivisor-api/tests/realms.rs::realms_wait_until_every_node_runs_this_build` | 시험 |
| 영역의 역할 매핑은 모든 노드가 지원해야 한다 | `crates/orbivisor-api/src/realms.rs::require_role_features` `crates/orbivisor-api/src/permissions.rs::check_auditor` | `crates/orbivisor-api/tests/realms.rs::mapping_to_none_waits_for_folders` `crates/orbivisor-api/tests/permissions.rs::auditor_needs_every_node_to_know_the_feature` `crates/orbivisor-api/tests/permissions.rs::a_custom_role_named_auditor_blocks_the_builtin` | 시험 |
| 로그인하기 전에 영역 목록을 읽을 수 있다 | `crates/orbivisor-api/src/realms.rs::list_login_realms` `crates/orbivisor-api/src/realms.rs::RealmView` | `crates/orbivisor-api/tests/realms.rs::the_login_screen_lists_realms_without_login` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| 비밀번호 로그인은 있는 LDAP 영역에만 된다 | `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-api/tests/ldap_login.rs::failed_realm_logins_give_distinct_errors` `crates/orbivisor-api/tests/realms.rs::oidc_realms_are_listed_for_the_login_screen_but_reject_password_logins` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| 외부 사용자의 이름은 `<사용자>@<영역>`이다 | `crates/orbivisor-types/src/auth.rs::external_name` `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-api/tests/ldap_login.rs::the_first_login_creates_the_external_user_and_later_logins_do_not_write` `crates/orbivisor-api/tests/ldap_login.rs::failed_realm_logins_give_distinct_errors` | 시험 |
| 디렉터리와는 TLS로만 말한다 | `crates/orbivisor-api/src/ldap.rs::connect` `crates/orbivisor-api/src/ldap.rs::client_config` | `crates/orbivisor-api/tests/ldap.rs::a_user_is_found_and_bound_over_ldaps_and_starttls` `crates/orbivisor-api/tests/ldap.rs::the_host_name_and_starttls_are_required` `crates/orbivisor-api/tests/ldap.rs::an_unreachable_directory_is_unavailable` | 시험 |
| 필터에 맞는 항목이 하나일 때만 그 항목으로 바인드한다 | `crates/orbivisor-api/src/ldap.rs::steps` | `crates/orbivisor-api/tests/ldap.rs::an_empty_service_password_is_never_sent` `crates/orbivisor-api/tests/ldap.rs::special_characters_in_the_user_name_are_escaped` `crates/orbivisor-api/tests/ldap.rs::the_search_stops_at_two_entries` `crates/orbivisor-api/tests/ldap.rs::wrong_credentials_are_invalid` `crates/orbivisor-api/tests/ldap.rs::without_a_service_account_the_search_is_anonymous` `crates/orbivisor-api/tests/ldap.rs::a_user_is_found_and_bound_over_ldaps_and_starttls` | 시험 |
| 자격 증명 실패는 까닭을 구별해 알리지 않는다 | `crates/orbivisor-api/src/ldap.rs::authenticate` `crates/orbivisor-api/src/ldap.rs::MIN_FAILURE` `crates/orbivisor-api/src/users.rs::wrong_credentials` | `crates/orbivisor-api/tests/ldap.rs::wrong_credentials_are_invalid` `crates/orbivisor-api/tests/ldap.rs::invalid_credentials_take_at_least_300ms` `crates/orbivisor-api/tests/ldap_login.rs::failed_realm_logins_give_distinct_errors` | 시험 |
| 디렉터리를 쓸 수 없으면 503으로 답한다 | `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-api/src/ldap.rs::steps` | `crates/orbivisor-api/tests/ldap_login.rs::failed_realm_logins_give_distinct_errors` `crates/orbivisor-api/tests/ldap.rs::an_unreachable_directory_is_unavailable` | 시험 |
| 디렉터리 확인은 정해진 시간 안에 끝난다 | `crates/orbivisor-api/src/ldap.rs::deadline` `crates/orbivisor-api/src/ldap.rs::authenticate` | `crates/orbivisor-api/tests/ldap.rs::the_whole_check_has_a_deadline` `crates/orbivisor-api/tests/ldap.rs::an_unreachable_directory_is_unavailable` | 시험 |
| 역할은 맞는 그룹 매핑 가운데 가장 높은 것이다 | `crates/orbivisor-types/src/realm.rs::RoleMapping` `crates/orbivisor-types/src/realm.rs::same_group` `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-types/src/realm.rs::mapping_prefers_operator_over_auditor_over_viewer` `crates/orbivisor-types/src/realm.rs::role_for_picks_the_highest_matching_role` `crates/orbivisor-types/src/realm.rs::role_for_ignores_ascii_case_and_surrounding_spaces` `crates/orbivisor-types/src/realm.rs::role_for_falls_back_to_default_or_none` `crates/orbivisor-types/src/realm.rs::role_for_accepts_none` `crates/orbivisor-api/tests/ldap_login.rs::failed_realm_logins_give_distinct_errors` | 시험 |
| 로그인은 외부 사용자를 만들고 역할이 바뀌면 옛 세션을 끝낸다 | `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-api/src/auth.rs::principal_for` `crates/orbivisor-api/src/permissions.rs::check_auditor` | `crates/orbivisor-api/tests/ldap_login.rs::the_first_login_creates_the_external_user_and_later_logins_do_not_write` `crates/orbivisor-api/tests/ldap_login.rs::a_changed_group_changes_the_role_and_ends_old_sessions` `crates/orbivisor-api/tests/ldap_login.rs::concurrent_first_logins_make_one_user` `crates/orbivisor-api/tests/ldap_login.rs::the_password_of_an_external_user_cannot_be_changed` | 시험 |
| 로그인 때 본 그룹을 외부 사용자에 적는다 | `crates/orbivisor-api/src/users.rs::upsert_external` | — | 코드 |
| 섞인 판에서는 영역 로그인을 거절한다 | `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-api/src/cluster.rs::require_current` | `crates/orbivisor-api/tests/ldap_login.rs::realm_logins_wait_until_every_node_runs_this_build` | 시험 |
| 끝까지 성공하지 못한 영역 로그인은 실패로 센다 | `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-api/src/limit.rs::AttemptLimiter` | `crates/orbivisor-api/tests/ldap_login.rs::realm_logins_are_throttled_by_the_external_name` `crates/orbivisor-api/tests/ldap_login.rs::logins_without_a_role_are_throttled` | 시험 |
| 영역 로그인의 감사 기록에 이름과 영역을 적는다 | `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-api/tests/ldap_login.rs::realm_logins_are_audited_with_the_realm` | 시험 |
| 영역을 지우면 그 사용자의 세션이 멈추고 사용자는 남는다 | `crates/orbivisor-api/src/realms.rs::delete_realm` `crates/orbivisor-api/src/auth.rs::realm_exists` `web/src/realms/RealmsPage.tsx::RealmsPage` | `crates/orbivisor-api/tests/ldap_login.rs::external_users_use_api_tokens_until_their_realm_is_deleted` `web/src/realms/RealmsPage.test.tsx` | 시험 |
| 영역 시험은 디렉터리 확인을 단계로 보인다 | `crates/orbivisor-api/src/realms.rs::test_realm` `crates/orbivisor-api/src/ldap.rs::test` `crates/orbivisor-api/src/ldap.rs::steps` `web/src/realms/RealmsPage.tsx::TestDialog` `crates/orbivisor-api/src/saml.rs::test` | `crates/orbivisor-api/tests/ldap.rs::the_test_action_reports_each_step` `crates/orbivisor-api/tests/ldap.rs::the_whole_check_has_a_deadline` `web/src/realms/RealmsPage.test.tsx` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| CLI의 `set-ldap`은 준 것만 바꾼다 | `crates/orbivisorctl/src/cli.rs::realm_set_body` `crates/orbivisorctl/src/cli.rs::realm_add_body` `crates/orbivisorctl/src/cli.rs::parse_group_role` `crates/orbivisorctl/src/cli.rs::ensure_kind` `crates/orbivisorctl/src/cli.rs::read_secret_file` | `crates/orbivisorctl/src/cli.rs::realm_set_body_changes_only_what_is_given` `crates/orbivisorctl/src/cli.rs::realm_add_body_sends_only_what_is_given` `crates/orbivisorctl/src/cli.rs::parses_realm_commands` `crates/orbivisorctl/src/cli.rs::realm_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::realm_set_oidc_body_changes_only_what_is_given` | 시험 |
| CLI의 `realm test`는 실패한 단계가 있으면 오류로 끝난다 | `crates/orbivisorctl/src/cli.rs::RealmCmd` `crates/orbivisorctl/src/cli.rs::realm` | `crates/orbivisorctl/src/cli.rs::realm_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::realm_oidc_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::parses_realm_commands` | 시험 |
| 웹의 영역 화면은 서버와 같은 규칙으로 먼저 막는다 | `web/src/realms/RealmsPage.tsx::RealmsPage` `web/src/realms/realms.ts::checkForm` `web/src/realms/realms.ts::similarForm` `web/src/realms/realms.ts::checkOidc` `web/src/realms/realms.ts::requestOf` `web/src/realms/create/realm.tsx::realmSpec` | `web/src/realms/RealmsPage.test.tsx` | 시험 |
| 웹은 IdP에 등록할 리디렉트 URI를 보인다 | `web/src/realms/realms.ts::redirectUri` `web/src/realms/create/realm.tsx::realmSpec` | `web/src/realms/RealmsPage.test.tsx` | 시험 |

## 확인 메모

- **증분 계보**: 계획 151의 감사자 역할과 172의 빈 비밀번호 차단을 대조했다. LDAP·OIDC 비밀 칸의 저장은 `stored-secrets`가 다룬다.
- **계보**:
  - 계획 193의 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md` 3·6절이 SAML 영역과 영역별 SCIM 설정을 더했다.
  - 설계 `docs/superpowers/specs/2026-11-06-enterprise-design.md` 3장과 계획 35가 영역 리소스, LDAP 확인, 외부 사용자, 시험 동작, CLI·웹을 만들었다.
  - 같은 설계 4장과 계획 36이 영역 화면과 `realm show`·`list`·`test`에 OIDC 영역을 더했다.
  - 역할 `none` 매핑과 로그인 때 본 그룹의 기록은 계획 62(폴더와 권한)에서 더해졌다.
- **실기 확인**: 계획 35와 설계는 실제 OpenLDAP(slapd) 시험을 CI 작업 `ldap`(`crates/orbivisor-api/tests/ldap_it.rs`, 기능 `ldap-it`)로 두고, 계획 35의 실행 기록은 그 작업이
  통과했다고 적었다. Active Directory로 확인했다는 기록도, 실제 장비로 확인하지 못했다고 밝힌 곳도 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 외부 인증(LDAP) "오류" — 모르는 영역은 400이다 — 영역 이름이 리소스 이름 형식이 아니면 400이 아니라 401
    `invalid_credentials`이고 주소의 시도로 센다. 설계 §3.6은 이 차례를 적었고 안내서만 줄여 썼다. `crates/orbivisor-api/src/users.rs::login_realm`
  - 같은 절 "시도 제한" — 401 말고 403 `no_role`과 503 `realm_unavailable`도 실패로 센다 — 섞인 판의 409 `cluster_upgrading`도 실패로 남는다(설계 §3.6은
    409까지 적었다). `crates/orbivisor-api/src/users.rs::login_realm`
  - 같은 절 "역할 매핑" — 매핑이나 기본 역할에 `none`을 줄 수 있다 — API와 CLI는 받지만 웹 작성기는 둘 다 `admin`·`operator`·`auditor`·`viewer`만 고르게 한다(아래 첫 결함
    의심과 뿌리가 같다). `web/src/realms/create/realm.tsx::ROLES`
  - 같은 절 "역할 매핑" — 정해진 역할이 지금과 같으면 아무것도 쓰지 않는다 — 역할이 같아도 그룹 값이 달라졌으면 사용자를 쓴다(바로 다음 "그룹 연결"은 맞게 적었다).
    `crates/orbivisor-api/src/users.rs::upsert_external`
  - 같은 절 "웹" — "인증 영역" 메뉴는 사용자 다음이다 — 사용자·그룹 다음이다. `web/src/layout/nav.ts`
  - 설계 §3.6 — 웹의 영역 화면은 `/realms`다 — 지금은 `/settings/realms`이고 옛 주소는 그리로 옮긴다. `web/src/layout/nav.ts`
  - `crates/orbivisor-api/src/users.rs`의 `upsert_external` 주석 — `folders`를 모르는 노드가 있으면 그룹을 적지 않는다 — 빈 목록으로 적으므로 앞서 적어 둔 그룹 값이 지워진다. 앞에서
    모든 노드의 판을 보고 지금 빌드는 `folders`를 늘 알리므로, 판은 이 빌드 이상인데 `folders`만 알리지 않은 노드가 있을 때만 닿는다.
    `crates/orbivisor-api/src/users.rs::upsert_external`
  - `web/src/realms/realms.ts`의 `checkForm` 주석 — 서버의 검사와 같다 — `ldaps://[]:636`처럼 대괄호 안이 빈 URL은 웹을 지나고 서버가 400으로 거절한다.
    `web/src/realms/realms.ts::checkLdap`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - SAML 목록 주소와 메타데이터 경로, SCIM 재계산 실패와 LDAP 전환의 HTTP 응답, SAML 비밀번호 거절의 정확한 코드·문구, 웹과 CLI의 SAML 시험 요청·경고는 코드로 확인했다.
  - 로그인할 때 새 사용자 및 역할 변경에만 적용하는 감사자 재검사는 코드로 확인했다.
  - 영역의 비밀은 있는지만 보인다: "웹의 요청 보기"의 `client_secret`(시험은 `bind_password`만 본다).
  - 영역 이름은 리소스 이름이고 바꿀 수 없다: "이미 있는 이름"은 상태 409만 단언하고 코드 `name_taken`은 보지 않는다.
  - LDAP 칸과 그룹 매핑은 저장하기 전에 검사한다: "OIDC 영역의 그룹 매핑"(시험은 LDAP 영역으로 한다).
  - 저장된 비밀번호는 연결 대상이 그대로일 때만 이어 쓴다: "영역의 종류를 바꾼다".
  - 영역 변경은 SCIM 설정을 유지하고 revision을 확인한다: "옛 revision으로 지운다", "빈 표시 이름", "바뀐 것이 없다", "If-Match 없이 겹친다".
  - 영역 쓰기는 모든 노드가 이 빌드의 판일 때만 한다: 판을 적지 않은 노드, 저장된 값과 같은 본문의 200.
  - 비밀번호 로그인은 있는 LDAP 영역에만 된다: "없는 영역"의 메시지와 그 시도를 세지 않는 것(되풀이 시험은 OIDC 영역만 한다).
  - 외부 사용자의 이름은 `<사용자>@<영역>`이다: "이름이 될 수 없는 글"에서 디렉터리에 묻지 않는 것과 주소로만 세는 것.
  - 디렉터리와는 TLS로만 말한다: "`ca_pem`이 믿지 않는 CA"에서 시스템 루트를 보지 않는 것.
  - 필터에 맞는 항목이 하나일 때만 그 항목으로 바인드한다: "속성 이름의 대소문자와 검색 참조"(참조는 끝없이 보내는 서버의 마감만 시험이 있다).
  - 디렉터리를 쓸 수 없으면 503으로 답한다: "서비스 계정 비밀번호가 틀렸다"는 확인 함수의 결과만 시험이 있고 로그인의 503은 꺼진 디렉터리로만 본다.
    사용자 바인드의 49가 아닌 실패와 까닭을 로그에만 남기는 것도 시험이 없다.
  - 역할은 맞는 그룹 매핑 가운데 가장 높은 것이다: "기본 역할이 none이다"의 로그인(역할 셈만 시험이 있다), "그룹 이름의 비교"의 ASCII 밖 글자.
  - 로그인은 외부 사용자를 만들고 역할이 바뀌면 옛 세션을 끝낸다: "디렉터리나 매핑만 바뀌었다".
  - 섞인 판에서는 영역 로그인을 거절한다: 판을 적지 않은 노드, "이미 있는 외부 사용자", "틀린 비밀번호".
  - 끝까지 성공하지 못한 영역 로그인은 실패로 센다: "503과 409".
  - 영역을 지우면 그 사용자의 세션이 멈추고 사용자는 남는다: CLI의 `realm remove`는 `DELETE`를 부르는 것만 시험이 있다.
  - 영역 시험은 디렉터리 확인을 단계로 보인다: "로그인의 제한을 받지 않는다", "빈 비밀번호로 시험한다", 닿지 않는 디렉터리의 `dn`이 `null`인 것, 세션을 만들지 않는 것(사용자가
    늘지 않는 것은 시험이 있다).
  - CLI의 `set-ldap`은 준 것만 바꾼다: "비밀번호는 파일에서 읽는다"의 표준 입력.
  - CLI의 `realm test`는 실패한 단계가 있으면 오류로 끝난다: "역할만 없다", "OIDC 영역을 시험한다"의 경고 글, "비밀번호를 주지 않는다"의 터미널에서 묻는 것.
- **다루지 않는 것**:
  - SAML 설정·로그인과 전용 명령 — `saml-sso`, SCIM 상태·토큰과 영역 행 메뉴 — `scim-tokens`, 사용자와 그룹 동기화 — `scim-provisioning`
  - OIDC 영역의 칸과 클라이언트 비밀의 규칙, IdP 로그인과 그 로그인에 역할이 없을 때, OIDC 영역 시험의 `discovery`·`jwks` 단계, `realm add-oidc`·`set-oidc`, 서버가
    리디렉트 URI를 요청의 주소로 만드는 규칙 — `oidc-sso`
  - `POST /auth/login`의 공통 응답과 세션 쿠키, 로컬 로그인, 로그인 화면의 영역 고르기와 오류 문구, CLI `login --realm`과 CLI `login`이 OIDC·SAML 영역을 거절하는 것 —
    `login-sessions`
  - 시도 제한을 세는 단위와 한도·잠금 시간, 로그인 경고문의 동의, 계정 잠금과 비밀번호 정책(외부 사용자에게는 걸지 않는다) — `login-policy`, 영역에 요구하는 2단계 인증 —
    `two-factor`
  - 외부 사용자의 비밀번호 바꾸기 400 `external_user`, 역할 바꾸기, 지우기 — `users`
  - 적어 둔 외부 그룹을 로컬 그룹에 이어 grant를 주는 것, 403 `no_role`로 거절된 로그인이 적어 둔 그룹 값을 고치지 않는 것에 대한 의문 — `user-groups`, 유효 권한의 셈 —
    `effective-permissions`
  - 바꾸는 요청을 모두 감사 로그에 적는 공통 규칙 — `audit-recording`
  - 영역을 지운 뒤의 API 토큰과 주인의 역할을 따르는 토큰 — `api-tokens`, 이미 열린 콘솔 — `vm-console`
  - 이 빌드의 판을 보는 409의 공통 판정 — `version-compat`, 구독할 수 있는 종류(영역은 없다) — `watch-stream`, 원격 중계가 영역 읽기를 관리자에게만
    여는 것 — `remote-proxy`
  - 매니페스트 `Realm`의 적용 — `declarative-apply`, 그 비밀 칸의 비교와 참조 — `declarative-compare`, 설정 이력에서 가리는 비밀 — `config-history`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 영역의 비밀을 보낼 곳만 바꾸면 막히지 않는다.
  - 결함 의심(코드 확신 높음, 영향 낮음): 웹에서 `none` 그룹 매핑이 있는 영역을 고치면 그 행의 역할이 `admin`으로 보인다. 지금 동작 — 역할 선택 상자의 항목에 `none`이 없고,
    React는 값에 맞는 항목이 없으면 첫 항목을 고른 것으로 보인다. 이미 보이는 `admin`을 다시 골라도 값이 바뀌지 않으며, 손대지 않고 저장하면 `none`이 그대로 간다. 의심하는
    까닭 — API와 CLI는 `none`을 받고 안내서와 계획 62의 설계도 `none` 매핑을 쓰라고 한다. 앵커 — `web/src/realms/create/realm.tsx::GroupRows`,
    `web/src/components/ui/native-select.tsx::commit`.
  - 결함 의심(낮음): CLI가 역할이 없다는 뜻의 `none`과 역할 `none`을 같은 글로 보인다. 지금 동작 — `realm show`의 `default role: none`은 기본 역할이 없을 때와 `none`일 때가
    같고, `realm test`의 `role: none`도 그렇다. 의심하는 까닭 — 앞은 로그인 거절(403 `no_role`), 뒤는 로그인 허용이라 뜻이 반대다. 안내서는 `realm test`에서 역할이 없을 때의
    `role: none`을 적었지만 역할 `none`과 겹치는 것은 적지 않았고, 웹의 시험 대화상자와 `--output json`은 둘을 가른다. 앵커 — `crates/orbivisorctl/src/cli.rs::realm_lines`,
    `crates/orbivisorctl/src/cli.rs::realm`.
  - 결함 의심(낮음): 영역 시험이 모두 성공한 이름으로 로그인하면 401일 수 있다. 지금 동작 — 시험은 받은 이름을 그대로 디렉터리에 묻고, 로그인은 소문자로 바꾼 뒤 1~64자의
    `a-z`·`0-9`·`.`·`_`·`-`가 아니면 디렉터리에 묻지 않고 거절한다. 의심하는 까닭 — 시험은 로그인이 되는지 보려는 것이고, 설계 §3.6이 로그인과 다르다고 적은 것(빈 비밀번호,
    시도 제한, 판, 300ms)에 이름 규칙은 없다. 앵커 — `crates/orbivisor-api/src/realms.rs::test_realm`, `crates/orbivisor-types/src/auth.rs::external_name`.
  - 의문: `PUT /realms/{key}`로 영역의 종류를 LDAP에서 OIDC로(또는 거꾸로) 바꿀 수 있다. CLI와 웹은 막고, API와 같은 처리기를 쓰는 선언형 적용은 막지 않는다. LDAP 로그인은
    사용자에 적힌 IdP 사용자(`subject`)를 보지 않으므로, OIDC였던 영역이 LDAP이 되면 이름이 같은 계정이 앞선 외부 사용자를 이어받는다. 안내서는 LDAP이었던 이름을 OIDC 로그인이
    이어받는 것과 지우고 다시 만든 영역만 적었다. 앵커 — `crates/orbivisor-api/src/realms.rs::spec_of`, `crates/orbivisor-api/src/users.rs::upsert_external`.
  - 의문: `ca_pem`이 인증서인지 저장할 때 보지 않는다. 읽을 수 없는 값도 201이고 로그인은 503, 시험은 `connect` 실패로 드러난다. 빈 글도 "없음"이 아니라 빈 CA로 저장되어 시스템
    루트를 쓰지 않고 모든 연결이 실패한다. OIDC 영역도 같아서 로그인은 `realm_unavailable`, 시험은 `discovery` 실패로 드러난다(대장 `Q-693`). 앵커 —
    `crates/orbivisor-api/src/realms.rs::trim_pem`, `crates/orbivisor-api/src/ldap.rs::client_config`, `crates/orbivisor-api/src/oidc.rs::client`.
  - 의문: 영역을 지울 때 2단계 인증 정책의 `two_factor.realms`나 로컬 그룹의 외부 그룹 연결이 그 영역을 가리키는지 보지 않는다. 남은 것을 화면이 다루는 법은 `two-factor`와
    `user-groups`에 있다. 앵커 — `crates/orbivisor-api/src/realms.rs::delete_realm`.
  - 의문(낮음): 빈 글이거나 공백뿐인 `bind_dn`이 비밀번호와 함께면 검증을 지난다. 빈 DN의 바인드를 서버가 어떻게 받는지는 확인하지 않았다.
    앵커 — `crates/orbivisor-api/src/realms.rs::ldap_of`.
  - 의문(낮음): LDAP `url`은 앞머리와 호스트가 비었는지만 본다. 사용자 정보(`@` 앞)나 경로, 숫자가 아닌 포트가 든 값도 저장되고, `url`은 비밀이 아닌 칸이라 목록과 시험 결과에
    그대로 보인다. OIDC의 `issuer`는 사용자 정보를 거절한다. 앵커 — `crates/orbivisor-types/src/realm.rs::ldap_url_has_host`.
