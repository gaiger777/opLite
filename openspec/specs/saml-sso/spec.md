# saml-sso

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 193 · 안내서 `docs/guide/access.md#saml-영역`

## Purpose

관리자는 회사의 SAML 2.0 인증 제공자(IdP)를 인증 영역으로 등록한다. 사용자는 브라우저에서 IdP로 로그인하고, Orbivisor는 응답을 받는 주소(ACS)에서 사용자와 역할을 확인한 뒤 세션을 만든다.

## Requirements

### Requirement: 모든 노드가 SAML을 지원해야 영역을 저장한다

API는 관리자가 `backend.kind`를 `saml`로 지정해 영역을 만들거나 설정을 바꿀 때 모든 노드가 `saml-scim`을 알릴 때만 저장해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** 루트 `cluster.admin` 권한으로 유효한 `POST /realms`를 보낸다
- **THEN** 409 `cluster_upgrading`이다. 모든 노드가 같은 판에서 기능을 알린 뒤 다시 보내면 201이다

#### Scenario: 변경과 그대로 저장

- **WHEN** 기능을 알리지 않는 노드가 남은 동안 `PUT /realms/{key}`로 표시 이름을 바꾼다
- **THEN** 409 `cluster_upgrading`이다. 기존 설정과 같은 값은 변경 없이 200으로 답한다

### Requirement: IdP 메타데이터는 비어 있는 설정만 채운다

API는 `metadata_xml`에서 IdP 하나의 식별자와 HTTP-Redirect 주소, 서명 인증서를 읽어 비어 있는 칸에만 넣고 원문은 저장하지 않아야 한다(SHALL).

#### Scenario: 직접 지정한 값이 있다

- **WHEN** 한 IdP의 메타데이터와 별도로 `certificates` 두 개를 준다
- **THEN** `idp_entity_id`와 `sso_url`은 XML에서 채우고 인증서는 직접 준 두 개다. 메타데이터의 인증서는 용도가 `signing`이거나 없는 것만 중복 없이 읽는다

#### Scenario: 메타데이터를 읽을 수 없다

- **WHEN** XML이 262144바이트를 넘거나 IdP가 둘이거나 HTTP-Redirect 주소나 서명용 인증서가 없다
- **THEN** 400 `invalid_request`다. 직접 입력한 칸이 있어도 XML을 먼저 검사한다

### Requirement: 영역의 식별자와 로그인 주소와 인증서 수를 제한한다

API는 앞뒤 공백을 다듬은 뒤 식별자·로그인 주소·인증서·그룹 속성 중 하나라도 유효하지 않으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 유효한 영역

- **WHEN** `idp_entity_id`에 제어 문자 없는 1~1024자, `sso_url`에 `https://idp.example/sso?idpid=1`, `certificates`에 읽을 수 있는 서명용 PEM 1~4개를 준다
- **THEN** `groups_attribute`는 생략하면 `groups`이고 빈 `username_attribute`와 `sp_entity_id`는 지정하지 않은 것으로 본다

#### Scenario: 잘못된 칸

- **WHEN** `sp_entity_id`가 1025자이거나 로그인 주소에 호스트가 없거나 HTTP·공백·조각을 쓰거나 인증서가 5개이거나 `groups_attribute`가 공백뿐이다
- **THEN** 저장하지 않고 400으로 답한다

### Requirement: 조회는 IdP에 등록할 식별자와 인증서별 기한을 보인다

API는 `GET /realms/{key}`의 `backend`에 실제 쓰는 SP 식별자와 등록 순서대로 인증서의 만료 시각을 알려야 한다(SHALL).

#### Scenario: 직접 지정한 식별자가 없다

- **WHEN** 서로 다른 영역을 하나씩 읽는다
- **THEN** `effective_sp_entity_id`는 각각 `urn:orbivisor:<영역 id>`이고 `certificates_expire_at`은 인증서마다 유닉스 초를 담는다

#### Scenario: 지정한 식별자

- **WHEN** `sp_entity_id`에 앞뒤 공백을 두고 `https://sp.example`을 지정한다
- **THEN** `effective_sp_entity_id`는 `https://sp.example`이다

### Requirement: 영역 시험은 인증서만 확인한다

API는 `POST /realms/{key}/actions/test`에서 IdP에 접속하지 않고 등록된 인증서의 키와 기한을 `certificates` 한 단계로 보고해야 한다(SHALL).

#### Scenario: 키와 기한을 읽을 수 있다

- **WHEN** 관리자가 `{}`로 시험한다
- **THEN** 200이고 `steps[0].ok`는 `true`다. 만료일이 지났으면 `expired on`, 남았으면 `valid until`과 날짜를 적는다

#### Scenario: 검사 실패

- **WHEN** 등록된 인증서 중 하나의 키나 기한을 읽을 수 없다
- **THEN** `certificates` 단계의 `ok`가 `false`이고 `message`에 까닭이 있다

### Requirement: SP 메타데이터는 로그인 없이 읽는다

API는 `GET /auth/saml/{realm}/metadata`에 요청 주소로 만든 ACS와 영역의 SP 식별자를 담은 XML을 보내야 한다(SHALL).

#### Scenario: 노드 주소로 조회

- **WHEN** `https://node.example`에서 영역 `corp`의 메타데이터를 읽는다
- **THEN** 200 `application/samlmetadata+xml`이고 `entityID`는 실제 SP 식별자, 기본 HTTP-POST 주소는 `https://node.example/api/v1/auth/saml/corp/acs`다
- **AND** `AuthnRequestsSigned`는 `false`, `WantAssertionsSigned`는 `true`다

#### Scenario: 해당 SAML 영역이 없다

- **WHEN** LDAP 영역 `ad`나 없는 영역을 지정한다
- **THEN** 모두 404 `not_found`다

### Requirement: 로그인 시작은 브라우저를 IdP로 보낸다

API는 `GET /auth/saml/{realm}/start`에서 경고문 동의와 요청 주소와 영역을 확인한 뒤 로그인 요청을 IdP 주소에 붙여 302로 보내야 한다(SHALL).

#### Scenario: 주소에 기존 쿼리가 있다

- **WHEN** 영역 `corp`의 `sso_url`이 `https://idp.example/sso?idpid=1`이고 동의를 마쳤다
- **THEN** `idpid=1`을 유지하고 `SAMLRequest`에 DEFLATE로 압축한 `AuthnRequest`를 base64로 넣는다
- **AND** 발급자는 영역의 SP 식별자, 응답 방식은 HTTP-POST, ACS 경로는 `/api/v1/auth/saml/corp/acs`다

#### Scenario: 시작 거절

- **WHEN** 동의가 필요한데 `ack=1`이 없거나, 동의를 마쳤지만 SAML 영역이 없다
- **THEN** 앞은 `/login?error=notice_not_acknowledged`, 뒤는 `/login?error=sso_failed`로 302한다

#### Scenario: 주소를 만들 수 없다

- **WHEN** 경고문 조건을 통과한 요청의 `Host`가 없거나 유효하지 않다
- **THEN** 400 `invalid_request`다

### Requirement: ACS는 로그인을 시작한 브라우저와 영역을 확인한다

API는 요청 번호가 있는 `POST /auth/saml/{realm}/acs`에서 서명한 상태 쿠키의 기한·영역·요청 번호가 모두 맞을 때만 응답 확인을 이어 가야 한다(SHALL).

#### Scenario: 로그인을 시작했다

- **WHEN** `corp`에서 시작한 브라우저가 쿠키를 받는다
- **THEN** `orbivisor_saml`은 `Path=/api/v1/auth/saml`, `HttpOnly`, `SameSite=None`, `Secure`, `Max-Age=600`이다. ACS는 시작 당시 주소를 쿠키에서 읽는다

#### Scenario: 상태 불일치

- **WHEN** 쿠키가 없거나 다른 요청이나 영역의 쿠키이거나 만든 지 601초가 지났거나 생성 시각이 지금보다 301초 뒤다
- **THEN** 세션을 만들지 않고 `/login?error=sso_failed`로 303한다

### Requirement: IdP에서 시작한 로그인은 한 번만 다시 시작한다

API는 응답과 `SubjectConfirmationData` 어디에도 `InResponseTo`가 없으면 그 응답으로 로그인하지 않고 한 번만 시작 주소로 돌려보내야 한다(SHALL).

#### Scenario: 처음 받은 요청 번호 없는 응답

- **WHEN** `corp`의 ACS에 요청 번호 없는 응답이 온다
- **THEN** 303으로 `/api/v1/auth/saml/corp/start`에 보내고 `orbivisor_saml_restarted`를 600초 동안 둔다. 세션은 없다

#### Scenario: 다시 시작해도 번호가 없다

- **WHEN** 재시작 쿠키가 있는 동안 또 요청 번호 없는 응답이 온다
- **THEN** `/login?error=sso_failed`로 303하고 재시작 쿠키를 지운다

### Requirement: ACS는 크기와 형식이 맞는 로그인 응답만 읽는다

API는 폼의 `SAMLResponse`가 262144바이트 이하이고 base64로 푼 UTF-8 XML이 SAML 2.0 성공 응답이며 암호화하지 않은 Assertion이 하나일 때만 요청에 대한 로그인을 처리해야 한다(SHALL).

#### Scenario: 폼이나 XML 오류

- **WHEN** `SAMLResponse`가 없거나 262145바이트이거나 XML에 DTD가 있다
- **THEN** `/login?error=sso_failed`로 303한다

#### Scenario: XML의 크기와 깊이

- **WHEN** XML의 노드 수가 파서 한도 10000개를 넘거나 깊이가 65에 이른다
- **THEN** 응답을 읽지 않고 `sso_failed`로 끝낸다
- **AND** 이름공간 접두사를 64종보다 많이 선언하거나 한 접두사가 64바이트를 넘어도 거절한다. 속성 수 한도는 128개로 잡아 `<`로 나눈 각 조각에 따옴표가 합쳐서 256개를 넘으면 거절한다

#### Scenario: 서명 정보의 입력 한도

- **WHEN** 검사할 `SignedInfo`가 자체 노드를 포함해 101개 노드이거나 `PrefixList`에 접두사가 65개 있다
- **THEN** `sso_failed`로 끝난다

#### Scenario: IdP가 거절했거나 지원하지 않는 내용이다

- **WHEN** 상태가 `Success`가 아니거나 `EncryptedAssertion`이 있거나 `Assertion`이 두 개다
- **THEN** 로그인에 실패하고 세션을 만들지 않는다

### Requirement: 영역에 등록한 인증서로 서명을 확인한다

API는 Response에 서명이 있으면 그 서명을, 없으면 Assertion의 서명을 등록한 인증서 중 하나로 확인한 뒤 확인된 내용에서 사용자 정보를 읽어야 한다(SHALL).

#### Scenario: 인증서 교체 기간

- **WHEN** 영역에 기존 인증서와 새 인증서를 함께 등록한다
- **THEN** 어느 한쪽 서명이 맞으면 된다. 지원하는 서명은 RSA의 SHA-256·384·512, ECDSA의 P-256과 SHA-256 또는 P-384와 SHA-384 조합이다

#### Scenario: 서명을 확인할 수 없다

- **WHEN** 두 서명이 모두 없거나 다른 인증서로 서명했거나 SHA-1을 사용했다
- **THEN** `sso_failed`로 끝난다. RSA 1024비트 인증서는 영역 등록 단계에서 거절한다

### Requirement: 발급자와 수신자는 이번 로그인에 맞아야 한다

API는 Assertion의 발급자·대상·bearer 확인 정보가 모두 현재 영역과 로그인 요청에 맞을 때만 받아야 한다(SHALL).

#### Scenario: 다른 영역에 보낸 응답

- **WHEN** `Issuer`가 `idp_entity_id`와 다르거나 `AudienceRestriction`이 없거나 그중 하나에 이 영역의 SP 식별자가 없다
- **THEN** `sso_failed`다. Response의 `Destination`이 있으면 시작 당시 ACS와 같아야 한다

#### Scenario: 지원하지 않는 조건이 있다

- **WHEN** `Conditions` 안에 유효한 `AudienceRestriction`과 함께 지원하지 않는 `Other` 요소가 있다
- **THEN** `sso_failed`다. `OneTimeUse`와 `ProxyRestriction`은 허용한다

#### Scenario: 수신 정보가 맞지 않는다

- **WHEN** `Recipient`가 시작 당시 ACS이고 `InResponseTo`가 요청 번호이며 만료 시각이 있는 유효한 bearer 확인 정보가 하나도 없다
- **THEN** `sso_failed`다

### Requirement: 시각 조건은 180초의 차이를 허용한다

API는 `Conditions`의 시작과 끝, bearer 확인의 끝을 검사할 때 시계 차이 180초를 반영해야 한다(SHALL).

#### Scenario: 유효 기간 시작 전

- **WHEN** `NotBefore`가 지금보다 180초 또는 181초 뒤다
- **THEN** 앞은 통과하고 뒤는 실패한다

#### Scenario: 만료 시각을 지났다

- **WHEN** `NotOnOrAfter`가 지금보다 179초 또는 180초 전이다
- **THEN** 앞은 통과하고 뒤는 실패한다. bearer 확인에는 `NotBefore`를 허용하지 않는다

### Requirement: 이름과 그룹은 영역의 속성 설정을 따른다

API는 비어 있지 않고 `transient`가 아닌 NameID를 요구하며 사용자 이름 속성을 지정하면 그 값 하나를 이름으로 쓰고 그룹 속성의 값은 2000개까지 받아야 한다(SHALL).

#### Scenario: 속성의 별칭을 지정했다

- **WHEN** `username_attribute`가 `uid`이고 `FriendlyName`이 `uid`인 속성에 `alice`가 있다
- **THEN** 이름은 `alice`다. 지정하지 않으면 NameID를 쓰고 지정한 속성에 빈 값 제외 0개나 2개가 있으면 실패한다

#### Scenario: 그룹이 빠지거나 많다

- **WHEN** `groups`가 없고 `/claims/groups.link`로 끝나는 속성만 있다
- **THEN** 그룹은 빈 목록이며 SCIM을 끈 영역이면 경고를 남긴다. 비어 있지 않은 그룹 값이 2001개면 로그인에 실패한다

### Requirement: 확인한 요청 번호는 한 번만 사용한다

API는 응답 확인 뒤 사용자 처리에 앞서 요청 번호의 사용을 기록하고 중복 사용을 거절해야 한다(SHALL).

#### Scenario: 같은 응답을 다시 보낸다

- **WHEN** 로그인에 성공한 응답과 같은 상태 쿠키를 다시 제출한다
- **THEN** `sso_failed`다. 서명이나 영역 확인에서 실패한 응답은 요청 번호를 소비하지 않는다

#### Scenario: 기록 범위

- **WHEN** 사용 표시를 기록할 때 클러스터에 정족수가 있다
- **THEN** 노드 메모리와 클러스터의 `Session` 표시를 사용하며 보관 기간으로 1200초를 지정한다
- **AND** 정족수가 없거나 쓰기가 `Timeout`·`Unreachable`·`NotLeader`로 실패하면 이 노드 메모리만 확인한다

### Requirement: 외부 사용자는 처음 확인한 IdP 사용자에 묶인다

API는 사용자 이름을 소문자로 바꿔 `<이름>@<영역>`으로 찾되 `subject`는 IdP 식별자와 원래 NameID를 공백으로 이어 같은 사람인지 확인해야 한다(SHALL).

#### Scenario: 메일 주소 형태의 이름

- **WHEN** `corp`에서 `Alice@Corp.Example`로 로그인한다
- **THEN** 사용자는 `alice@corp.example@corp`이고 `subject`의 NameID는 대소문자를 보존한다

#### Scenario: 사용할 수 없는 이름

- **WHEN** IdP가 보낸 사용자 이름이 `a b` 또는 `a@b@c`이거나 129자다
- **THEN** `sso_failed`다. 영역을 붙이기 전 사용자 이름은 소문자로 바꾼 뒤 1~128자의 `a-z`·`0-9`·`.`·`_`·`+`·`-`를 받으며 `@`는 양쪽이 비어 있지 않을 때 하나까지 허용한다

#### Scenario: 같은 이름의 다른 사용자

- **WHEN** 같은 외부 사용자 이름인데 저장된 `subject`와 이번 값이 다르다
- **THEN** 내부 `subject_mismatch`는 브라우저에서 `sso_failed`가 된다

### Requirement: 역할은 SCIM 사용 여부에 따라 정한다

API는 SCIM을 끈 영역에서는 로그인 그룹을 역할에 매핑하고 켠 영역에서는 프로비저닝된 활성 사용자의 SCIM 그룹을 적용해야 한다(SHALL).

#### Scenario: SCIM을 쓰지 않는다

- **WHEN** `viewer` 사용자가 다음 로그인에서 `admin` 그룹에 매핑된다
- **THEN** 역할이 `admin`으로 바뀌며 옛 세션은 401이다. 매핑과 기본 역할이 모두 없으면 `/login?error=no_role`로 303한다

#### Scenario: SCIM을 켰다

- **WHEN** 사용자가 아직 등록되지 않았거나 비활성이다
- **THEN** `/login?error=not_provisioned`로 303한다. 활성 사용자의 역할은 로그인 그룹으로 덮어쓰지 않는다

#### Scenario: SCIM을 껐다

- **GIVEN** IdP가 `bob@corp`를 비활성으로 바꾼 뒤 마지막 SCIM 토큰을 지웠고 모든 노드가 현재 판이다
- **WHEN** `bob`과 활성 사용자 `alice`가 각자의 기존 계정으로 `admin`에 매핑된 그룹을 받아 로그인한다
- **THEN** `bob`은 `/login?error=not_provisioned`로 303하고 `alice`는 `admin`이 된다

#### Scenario: SCIM을 쓰지 않는 영역에 낮은 판의 노드가 남았다

- **WHEN** 역할을 정했지만 위트니스를 포함해 한 노드라도 판을 알리지 않았거나 이 빌드보다 낮은 판이다
- **THEN** 사용자를 만들거나 고치기 전에 `/login?error=sso_failed`로 303한다

### Requirement: 세션 수명은 IdP 기한과 12시간 중 짧은 쪽이다

API는 `AuthnStatement`가 있어야 로그인시키고 명시된 `SessionNotOnOrAfter` 중 가장 이른 시각까지 남은 시간과 43200초 중 짧은 값을 세션과 쿠키의 수명으로 써야 한다(SHALL).

#### Scenario: 기한을 정하지 않거나 길게 정했다

- **WHEN** IdP 세션 기한이 없거나 48시간 뒤다
- **THEN** `Max-Age=43200`이다. 600초 뒤라면 600초 이하로 줄인다

#### Scenario: IdP 세션이 이미 끝났다

- **WHEN** `SessionNotOnOrAfter`가 1초 전이다
- **THEN** 시계 차이 180초를 적용하지 않고 로그인을 거절한다

### Requirement: ACS는 처리 결과에 따라 브라우저를 돌려보낸다

API는 ACS에서 세션을 발급하면 `/`로, 로그인 확인에 실패하면 `/login?error=<코드>`로 303하고 두 임시 쿠키를 지워야 한다(SHALL).

#### Scenario: 로그인 성공

- **WHEN** 폼에 `RelayState`가 있어도 세션 발급이 끝났다
- **THEN** 항상 `/`로 가며 `orbivisor_session`과 `opl_session`을 `SameSite=Strict`로 설정한다

#### Scenario: 로그인 실패

- **WHEN** 잘못된 응답으로 확인에 실패한다
- **THEN** 세션을 발급하지 않고 `orbivisor_saml`과 `orbivisor_saml_restarted`를 `Max-Age=0`으로 지운다

### Requirement: 감사 기록은 응답 원문을 남기지 않는다

API는 ACS의 감사 설명에 영역과 함께 성공하면 사용자 이름을, 실패하면 오류 코드를, IdP에서 시작해 다시 보내면 시작 경위를 적고 `not_provisioned`에는 사용자 이름을 담은 사유도 덧붙여야 한다(SHALL).

#### Scenario: 성공과 거절

- **WHEN** `corp`에서 로그인에 성공하거나 역할이 없어 실패한다
- **THEN** 설명은 각각 `realm=corp username=alice`와 `realm=corp error=no_role` 형태이며 `SAMLResponse`는 담지 않는다

#### Scenario: IdP에서 시작해 다시 보낸다

- **WHEN** `corp`의 ACS가 요청 번호 없는 첫 응답을 받고 로그인 시작 주소로 303한다
- **THEN** 감사 설명은 `realm=corp started at the identity provider`다

#### Scenario: 비활성 사용자

- **WHEN** `alice@corp`를 IdP에서 껐다
- **THEN** 감사 설명에 `error=not_provisioned: alice@corp is turned off at the identity provider`가 포함된다

### Requirement: CLI는 메타데이터와 직접 지정한 값으로 영역을 만든다

CLI는 `realm add-saml`에서 메타데이터와 인증서 파일 내용을 읽어 직접 지정한 값과 역할 매핑을 담은 `POST /realms`를 보내야 한다(SHALL).

#### Scenario: 메타데이터 파일을 지정한다

- **WHEN** `realm add-saml corp --metadata-file idp.xml --group admins=admin`을 실행한다
- **THEN** `metadata_xml`에 파일 내용을 담고 `idp_entity_id`와 `sso_url`은 빈 문자열, `certificates`는 빈 배열로 보낸다. `admins`의 역할은 `admin`이다

### Requirement: CLI는 읽은 revision의 SAML 설정만 바꾼다

CLI는 `realm set-saml`에서 현재 영역이 SAML이면 지정한 값만 바꾸고 조회 전용 칸을 뺀 뒤 읽은 revision을 `If-Match`에 넣어 PUT을 보내야 한다(SHALL).

#### Scenario: 인증서를 교체한다

- **WHEN** `realm set-saml corp --certificate-file new.pem --clear-sp-entity-id`를 실행한다
- **THEN** 인증서 목록은 새 파일 하나로 바뀌며 `sp_entity_id`, `effective_sp_entity_id`, `certificates_expire_at`, `scim_enabled`는 보내지 않는다

#### Scenario: 메타데이터를 다시 읽는다

- **WHEN** `--metadata-file idp.xml --sso-url https://new.example/sso`를 준다
- **THEN** 기존 IdP 식별자와 인증서 목록을 비워 XML에서 채우게 하고 로그인 주소는 직접 준 값을 보낸다. LDAP 영역이면 PUT 전에 중단한다

### Requirement: 웹은 메타데이터를 붙인 경우 수동 입력을 생략한다

웹은 `/settings/realms`에서 SAML 영역을 만들 때 XML을 붙이면 IdP의 식별자·주소·인증서 입력을 숨기고 영역 이름으로 ACS와 메타데이터 주소를 보여야 한다(SHALL).

#### Scenario: 영역 이름이 sso다

- **WHEN** 현재 사이트에서 `sso`의 XML을 붙여 넣는다
- **THEN** 현재 주소 뒤에 `/api/v1/auth/saml/sso/acs`와 `/api/v1/auth/saml/sso/metadata`를 붙인다. 요청은 `metadata_xml`과 기본 `groups_attribute`인 `groups`를 담는다

#### Scenario: XML을 주지 않았다

- **WHEN** `sso_url`이 `https://`로 시작하지 않거나 인증서가 없다
- **THEN** 입력 오류로 전송을 막는다

### Requirement: 웹 로그인은 SAML 영역마다 시작 링크를 보인다

웹은 `GET /auth/realms`에서 받은 SAML 영역을 로그인 화면의 별도 링크로 보여야 한다(SHALL).

#### Scenario: 표시 이름이 있는 영역

- **WHEN** `kind`가 `saml`이고 이름이 `adfs`, 표시 이름이 `AD FS`다
- **THEN** `AD FS` 링크가 `/api/v1/auth/saml/adfs/start`로 이어지고 비밀번호 영역 목록에서는 빠진다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 SAML을 지원해야 영역을 저장한다 | `crates/orbivisor-api/src/realms.rs::create_realm` `crates/orbivisor-api/src/realms.rs::update_realm` `crates/orbivisor-api/src/realms.rs::require_role_features` | `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| IdP 메타데이터는 비어 있는 설정만 채운다 | `crates/orbivisor-api/src/realms.rs::saml_of` `crates/orbivisor-api/src/saml.rs::idp_metadata` | `crates/orbivisor-api/src/saml_tests.rs::reads_idp_metadata` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 (실기 미확인) |
| 영역의 식별자와 로그인 주소와 인증서 수를 제한한다 | `crates/orbivisor-types/src/realm.rs::SamlRealm` `crates/orbivisor-api/src/realms.rs::saml_of` `crates/orbivisor-api/src/realms.rs::spec_of` `crates/orbivisor-api/src/saml_xml.rs::VerifyKey` | `crates/orbivisor-types/src/realm.rs::validates_saml_realms` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| 조회는 IdP에 등록할 식별자와 인증서별 기한을 보인다 | `crates/orbivisor-api/src/realms.rs::RealmView` `crates/orbivisor-api/src/realms.rs::SamlRealmView` `crates/orbivisor-types/src/realm.rs::sp_entity_id` `crates/orbivisor-api/src/saml.rs::certificate_expiry` | `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` `crates/orbivisor-types/src/realm.rs::saml_realm_round_trips_as_tagged_json` | 시험 |
| 영역 시험은 인증서만 확인한다 | `crates/orbivisor-api/src/realms.rs::test_realm` `crates/orbivisor-api/src/saml.rs::test` | `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| SP 메타데이터는 로그인 없이 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/saml_login.rs::saml_metadata` `crates/orbivisor-api/src/oidc_login.rs::own_uri` `crates/orbivisor-api/src/saml.rs::sp_metadata` | `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| 로그인 시작은 브라우저를 IdP로 보낸다 | `crates/orbivisor-api/src/saml_login.rs::saml_start` `crates/orbivisor-api/src/saml_login.rs::begin` `crates/orbivisor-api/src/saml.rs::redirect_url` `crates/orbivisor-api/src/oidc_login.rs::own_uri` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` `crates/orbivisor-api/src/saml_tests.rs::the_request_carries_our_addresses` `crates/orbivisor-api/tests/saml_login.rs::the_login_notice_must_be_acknowledged` | 시험 (실기 미확인) |
| ACS는 로그인을 시작한 브라우저와 영역을 확인한다 | `crates/orbivisor-api/src/saml_login.rs::login_cookie` `crates/orbivisor-api/src/saml_login.rs::read` `crates/orbivisor-api/src/saml_login.rs::state_key` `crates/orbivisor-api/src/oidc.rs::LoginState` `crates/orbivisor-api/src/oidc.rs::saml_state_key` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/saml_login.rs::responses_must_answer_this_browser` `crates/orbivisor-api/src/oidc.rs::state_cookies_are_signed_and_expire` | 시험 (실기 미확인) |
| IdP에서 시작한 로그인은 한 번만 다시 시작한다 | `crates/orbivisor-api/src/saml.rs::in_response_to` `crates/orbivisor-api/src/saml_login.rs::complete` `crates/orbivisor-api/src/saml_login.rs::saml_acs` | `crates/orbivisor-api/tests/saml_login.rs::responses_must_answer_this_browser` `crates/orbivisor-api/src/saml_tests.rs::unsolicited_responses_have_no_request` | 시험 (실기 미확인) |
| ACS는 크기와 형식이 맞는 로그인 응답만 읽는다 | `crates/orbivisor-api/src/saml_login.rs::AcsForm` `crates/orbivisor-api/src/saml.rs::decode` `crates/orbivisor-api/src/saml.rs::check` `crates/orbivisor-api/src/saml_xml.rs::parse` `crates/orbivisor-api/src/saml_xml.rs::check_names` `crates/orbivisor-api/src/saml_xml.rs::verified` `crates/orbivisor-api/src/saml_xml.rs::inclusive_prefixes` | `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` `crates/orbivisor-api/src/saml_tests.rs::unsolicited_responses_have_no_request` `crates/orbivisor-api/src/saml_xml_tests.rs::refuses_dtds_and_huge_documents` `crates/orbivisor-api/src/saml_xml_tests.rs::refuses_what_would_take_minutes` | 시험 |
| 영역에 등록한 인증서로 서명을 확인한다 | `crates/orbivisor-api/src/saml.rs::check` `crates/orbivisor-api/src/saml_xml.rs::verified` `crates/orbivisor-api/src/saml_xml.rs::VerifyKey` `crates/orbivisor-api/src/saml_xml.rs::SIGNATURE_ALGORITHMS` | `crates/orbivisor-api/src/saml_tests.rs::reads_the_user_from_a_signed_assertion` `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` `crates/orbivisor-api/src/saml_xml_tests.rs::accepts_what_xmlsec1_signed` `crates/orbivisor-api/src/saml_xml_tests.rs::refuses_weak_algorithms_and_keys` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` | 시험 |
| 발급자와 수신자는 이번 로그인에 맞아야 한다 | `crates/orbivisor-api/src/saml.rs::response_attributes` `crates/orbivisor-api/src/saml.rs::read` `crates/orbivisor-api/src/saml.rs::conditions` `crates/orbivisor-api/src/saml.rs::confirmation` | `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` `crates/orbivisor-api/tests/saml_login.rs::responses_must_answer_this_browser` | 시험 |
| 시각 조건은 180초의 차이를 허용한다 | `crates/orbivisor-api/src/saml.rs::conditions` `crates/orbivisor-api/src/saml.rs::confirmation` | `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` | 시험 |
| 이름과 그룹은 영역의 속성 설정을 따른다 | `crates/orbivisor-api/src/saml.rs::read` `crates/orbivisor-api/src/saml_login.rs::complete` | `crates/orbivisor-api/src/saml_tests.rs::reads_the_user_from_a_signed_assertion` `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` `crates/orbivisor-api/src/saml_tests.rs::session_end_and_omitted_groups` | 시험 |
| 확인한 요청 번호는 한 번만 사용한다 | `crates/orbivisor-api/src/saml_login.rs::complete` `crates/orbivisor-api/src/auth.rs::use_once` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/saml_login.rs::responses_must_answer_this_browser` | 시험 |
| 외부 사용자는 처음 확인한 IdP 사용자에 묶인다 | `crates/orbivisor-types/src/auth.rs::external_name_oidc` `crates/orbivisor-types/src/auth.rs::valid_oidc_user` `crates/orbivisor-api/src/saml_login.rs::complete` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-api/src/scim_sync.rs::login` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` `crates/orbivisor-types/src/auth.rs::validates_oidc_external_names` | 시험 |
| 역할은 SCIM 사용 여부에 따라 정한다 | `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/oidc_login.rs::Failed` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/users.rs::upsert_external` `crates/orbivisor-api/src/scim_sync.rs::login` `crates/orbivisor-api/src/scim_sync.rs::settle` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 세션 수명은 IdP 기한과 12시간 중 짧은 쪽이다 | `crates/orbivisor-api/src/saml.rs::read` `crates/orbivisor-api/src/saml_login.rs::complete` `crates/orbivisor-api/src/users.rs::new_session` `crates/orbivisor-api/src/auth.rs::create_session_for` | `crates/orbivisor-api/tests/saml_login.rs::a_session_ends_with_the_one_at_the_identity_provider` `crates/orbivisor-api/src/saml_tests.rs::refuses_what_does_not_match` | 시험 |
| ACS는 처리 결과에 따라 브라우저를 돌려보낸다 | `crates/orbivisor-api/src/saml_login.rs::saml_acs` `crates/orbivisor-api/src/saml_login.rs::clear_cookies` `crates/orbivisor-api/src/users.rs::session_set_cookie` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/saml_login.rs::responses_must_answer_this_browser` | 시험 |
| 감사 기록은 응답 원문을 남기지 않는다 | `crates/orbivisor-api/src/saml_login.rs::saml_acs` `crates/orbivisor-api/src/oidc_login.rs::audit_detail` | `crates/orbivisor-api/tests/saml_login.rs::a_login_goes_through_the_identity_provider` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| CLI는 메타데이터와 직접 지정한 값으로 영역을 만든다 | `crates/orbivisorctl/src/cli.rs::saml_options` `crates/orbivisorctl/src/cli.rs::realm_add_saml_body` `crates/orbivisorctl/src/cli.rs::realm` | `crates/orbivisorctl/src/cli.rs::saml_realm_bodies` | 시험 |
| CLI는 읽은 revision의 SAML 설정만 바꾼다 | `crates/orbivisorctl/src/cli.rs::realm_set_saml_body` `crates/orbivisorctl/src/cli.rs::saml_options` `crates/orbivisorctl/src/cli.rs::realm` | `crates/orbivisorctl/src/cli.rs::saml_realm_bodies` | 시험 |
| 웹은 메타데이터를 붙인 경우 수동 입력을 생략한다 | `web/src/realms/realms.ts::samlBackend` `web/src/realms/realms.ts::checkSaml` `web/src/realms/create/realm.tsx::realmSpec` | `web/src/realms/RealmsPage.test.tsx` | 시험 |
| 웹 로그인은 SAML 영역마다 시작 링크를 보인다 | `web/src/pages/LoginPage.tsx::LoginPage` `web/src/pages/LoginPage.tsx::isSso` | `web/src/App.test.tsx` | 시험 |

## 확인 메모

- **U-171** — 실기 미확인 표시는 Entra ID·Okta·ADFS 실제 연동에 한정한다. 설계의 Keycloak 26 실험은 이번 검토의 실행 집계에서 제외했다.

- **계보** — `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md` 3·4·6절이 영역과 로그인, CLI와 화면을 정의한다. 10절은 Keycloak 26과 한 노드·두 노드 실험 기록이다. Entra ID·Okta·ADFS 실물은 확인하지 못했다. 위 요구사항은 특정 제품과의 호환성을 보장하지 않는다.
- **문서와 코드의 차이** — `docs/guide/access.md`의 SAML 절은 감사 로그에 코드만 남는다고 설명한다. `not_provisioned`는 사용자와 사유까지 남는다. 설계 7절의 일반 실패 사유는 노드 로그에 남긴다. 같은 안내서의 한 번만 사용한다는 설명은 정족수가 없을 때 노드별로 적용되고, IdP 기한이 길어도 세션은 12시간을 넘지 않는다.
- **시험이 없는 시나리오** — 기능 누락 중 PUT과 무변경, XML 크기·복수 IdP, 만료 인증서 표시와 읽기 실패, 메타데이터의 MIME·서명 설정, SAML 시작의 Host 오류, 폼 필드 누락, 쿠키 생성 시각의 미래 300초 경계, XML 노드 수·깊이·속성 수의 정확한 경계, `OneTimeUse`·`ProxyRestriction` 허용, bearer 시작 시각 금지, 그룹 2001개와 경고 로그, 사용 표시의 기한과 장애 시 범위, 낮은 판의 노드가 남은 때의 로그인, IdP 재시작 감사 설명, 여러 세션 기한 중 최솟값, 옛 세션 쿠키의 속성, CLI의 If-Match와 LDAP 거절, 웹의 수동 입력 오류와 메타데이터 주소는 코드로 확인했다.
- **다루지 않는 것** — 공통 영역 권한·목록·시험 명령은 `auth-realms`, 경고문 동의는 `login-policy`, 로컬 인증 요소는 `two-factor`, 세션 저장·로그아웃·CLI 로그인은 `login-sessions`, 프로비저닝 설정과 사용자 동기화는 `scim-tokens`·`scim-provisioning`, `realm_credential_expiring`은 `alert-rules`가 다룬다.
- **남은 의문** — `Q-2024`. 설계 4절은 ACS 성공과 실패 모두 303으로 설명한다. 사용자 확인 뒤 세션 저장 자체가 오류를 반환하면 303 응답과 임시 쿠키 정리를 건너뛴다. `crates/orbivisor-api/src/saml_login.rs::saml_acs`, `crates/orbivisor-api/src/users.rs::new_session`, `crates/orbivisor-api/src/auth.rs::create_session_for`. 코드로만 확인, 재현하지 않음.
