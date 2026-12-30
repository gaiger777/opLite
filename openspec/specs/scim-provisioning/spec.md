# scim-provisioning

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 193 · 안내서 `docs/guide/access.md#scim-프로비저닝`

## Purpose

IdP가 영역별 SCIM 2.0 경로로 사용자와 그룹을 등록하고 관리한다. API는 사용자별 소속에서 전역 역할과 로컬 그룹 연결에 쓸 외부 그룹을 계산한다.

경로표의 `* /scim/v2/{realm}/Users`, `* /scim/v2/{realm}/Users/{id}`, `* /scim/v2/{realm}/Groups`, `* /scim/v2/{realm}/Groups/{id}`, `* /scim/v2/{realm}/ServiceProviderConfig`, `* /scim/v2/{realm}/ResourceTypes`, `* /scim/v2/{realm}/Schemas`, `* /scim/v2/{realm}/{*path}`는 인증 규칙이다. 실제 메서드는 다음 시나리오에 적었다.

## Requirements

### Requirement: SCIM 인증은 경로의 영역에 묶인다

API는 `/api/v1` 아래의 SCIM 경로에 해당 영역에 등록된 유효한 Bearer 토큰만 받아야 한다(SHALL).

#### Scenario: 일반 인증 수단

- **WHEN** 관리자 세션 또는 사용자의 API 토큰으로 `GET /scim/v2/{realm}/Users`를 요청한다
- **THEN** 401이고 `application/scim+json` 본문에 오류 `schemas`와 문자열 `status="401"`, `detail`이 있다

#### Scenario: 영역과 기한

- **WHEN** 다른 영역의 SCIM 토큰이나 `expires_at`이 지난 토큰을 보낸다
- **THEN** 똑같이 401이고 반대로 SCIM 토큰으로 `GET /auth/whoami`를 호출해도 401이다

### Requirement: 인증된 변경은 영역 이름으로 감사한다

API는 SCIM 쓰기의 감사 주체를 `scim:<영역>`과 토큰 id로 기록하고 감사 실패 시 차단 정책을 따라야 한다(SHALL).

#### Scenario: 변경 내용

- **WHEN** `corp`에서 그룹에 멤버 한 명을 넣고 사용자를 비활성화했다가 다시 활성화한다
- **THEN** 감사 로그에 `scim:corp`, `+1 members`, `turned off`, `turned on`이 남는다

#### Scenario: 감사 장애

- **WHEN** 감사 기록이 실패 중이고 정책이 `block`일 때 사용자 생성을 요청한다
- **THEN** 핸들러에 넘기지 않고 SCIM 오류 `status="503"`을 반환한다

### Requirement: 지원하는 리소스와 기능을 공개한다

API는 인증된 IdP에 사용자와 그룹의 스키마 및 지원하는 동작을 알려야 한다(SHALL).

#### Scenario: 서버 기능

- **WHEN** `GET /scim/v2/{realm}/ServiceProviderConfig`를 호출한다
- **THEN** 200이고 PATCH와 필터는 지원하며 `filter.maxResults=200`이고 `bulk`·`sort`·`changePassword`·`etag`는 지원하지 않는다

#### Scenario: 리소스 두 가지

- **WHEN** `GET /scim/v2/{realm}/ResourceTypes`와 `GET /scim/v2/{realm}/Schemas`를 호출한다
- **THEN** `User`와 `Group`을 반환한다. 사용자 `userName`은 필수·불변이고 `groups`는 읽기 전용이다

#### Scenario: 지원하지 않는 경로

- **WHEN** `POST /scim/v2/corp/Bulk`를 호출한다
- **THEN** 501이다

### Requirement: 단건 조회와 변경은 한 영역에 한정한다

API는 사용자와 그룹의 id를 경로의 영역 안에서만 찾고 사용자는 SCIM으로 등록한 계정만 보여야 한다(SHALL).

#### Scenario: 사용자 경계

- **WHEN** `GET /scim/v2/{realm}/Users/{id}`에 로컬 사용자, 다른 영역의 사용자 또는 로그인만 했던 미등록 사용자의 id를 넣는다
- **THEN** 404이고 미등록 사용자는 `Users` 목록에도 없다

#### Scenario: 그룹 경계

- **WHEN** `GET /scim/v2/{realm}/Groups/{id}`에 다른 영역의 그룹 id를 넣는다
- **THEN** 404다

#### Scenario: 그룹을 가진 사용자

- **WHEN** 등록한 사용자를 id로 조회한다
- **THEN** 200이고 `groups`에는 그룹별 `value`와 `display`가, `meta`에는 `resourceType=User`와 `location`이 있다

### Requirement: 목록 필터는 등식의 교집합이다

API는 `filter`의 `eq` 조건을 `and`로 연결해 모두 일치하는 항목만 남기고 지원하지 않는 조건은 400 `invalidFilter`로 거절해야 한다(SHALL).

#### Scenario: 사용자 속성

- **WHEN** `userName eq "USER1" and active eq true`로 찾는다
- **THEN** 활성 `user1`이 일치하며 `id`·`displayName`·`emails.value`도 ASCII 대소문자를 구별하지 않고 `externalId`는 정확히 비교한다

#### Scenario: 그룹 속성

- **WHEN** `GET /scim/v2/{realm}/Groups`에 `members eq "<사용자 id>"` 필터와 `excludedAttributes=members`를 함께 준다
- **THEN** 멤버로 걸러 내되 결과의 `members`는 생략한다
- **AND** `members.value`·`displayName`·`id`·`externalId`로도 찾을 수 있다

#### Scenario: 지원하지 않는 조건

- **WHEN** 사용자 `title`을 비교하거나 `sw`나 `or`를 쓴다
- **THEN** 400 `invalidFilter`다

### Requirement: 목록은 id 순서로 쪽을 나눈다

API는 사용자와 그룹의 필터 결과를 id 순으로 정렬하고 `startIndex`는 최소 1, `count`는 기본 100과 범위 0~200을 적용해야 한다(SHALL).

#### Scenario: 둘째 항목

- **WHEN** 일치하는 사용자 2명에 `startIndex=2&count=1`을 준다
- **THEN** `totalResults=2`, `itemsPerPage=1`이고 `Resources`에 둘째 한 명만 있다

#### Scenario: 개수만 조회

- **WHEN** `count=0`을 준다
- **THEN** `Resources=[]`이고 `totalResults`는 필터 결과 전체 수다

#### Scenario: 상한과 시작점

- **WHEN** 그룹이 210개일 때 `startIndex=0&count=300`을 준다
- **THEN** `startIndex=1`이고 처음 200개를 돌려준다

### Requirement: 문자열은 공백을 다듬고 길이를 제한한다

API는 프로필과 그룹의 문자열 값을 앞뒤 공백 제거 후 256자 이하로 제한하고 제어 문자를 거절해야 한다(SHALL).

#### Scenario: 문자열 제한

- **WHEN** 표시 이름이 257자이거나 가운데 줄바꿈이 있다
- **THEN** 400 `invalidValue`다

#### Scenario: 빈 문자열

- **WHEN** 그룹 `displayName`으로 공백만 보낸다
- **THEN** 400 `invalidValue`이며 선택 속성인 `externalId`의 빈 문자열은 값 없음으로 처리한다

### Requirement: PATCH는 연산 배열을 차례로 적용한다

API는 JSON 객체의 `Operations` 배열에서 대소문자를 구별하지 않고 `add`·`replace`·`remove`를 읽어 경로와 값을 검증해야 한다(SHALL).

#### Scenario: 경로가 없는 교체

- **WHEN** `op=Replace`에 `path` 없이 `value={"active":false}`를 준다
- **THEN** `active`가 `false`로 바뀌고 객체 대신 참·거짓만 주면 400 `invalidValue`다

#### Scenario: 연산 형식 오류

- **WHEN** `Operations`가 배열이 아니거나 `op=move`를 보낸다
- **THEN** 400 `invalidSyntax`이고 `remove`에 경로가 없으면 400 `noTarget`이다

### Requirement: 사용자 이름은 영역에 맞춰 저장하고 등록 후 고정한다

API는 `POST /scim/v2/{realm}/Users`에서 `userName`을 외부 사용자 이름으로 변환하고 등록 뒤에는 다른 이름으로 바꾸지 못하게 해야 한다(SHALL).

#### Scenario: 새 계정

- **WHEN** `corp`에 `userName=User1@dept.example`로 등록한다
- **THEN** 201이고 저장 이름은 `user1@dept.example@corp`, 응답 이름은 `user1@dept.example`이며 `meta.location`에 새 id가 붙는다
- **AND** 기본 `active=true`이고 같은 이름을 다시 등록하면 409 `uniqueness`다

#### Scenario: 이름 제한

- **WHEN** 빈 이름, 공백이 섞인 이름, `@`가 두 개인 이름 또는 128바이트를 넘는 이름을 보낸다
- **THEN** 400 `invalidValue`다

#### Scenario: 개명 요청

- **WHEN** 등록한 `user1`의 `userName`을 `user2`로 바꾼다
- **THEN** 409 `mutability`다

### Requirement: 영역별 등록 수에 상한을 둔다

API는 등록 요청을 받을 때 해당 영역의 SCIM 사용자 수가 10,000명 또는 그룹 수가 1,000개에 이르렀으면 해당 종류의 추가 등록을 거절해야 한다(SHALL).

#### Scenario: 비활성 포함

- **WHEN** 비활성 1명을 포함해 10,000명이 등록된 영역에 사용자를 추가한다
- **THEN** 400 `invalidValue`다

#### Scenario: 그룹 상한

- **WHEN** 그룹 1,000개가 있는 영역에 새 그룹을 추가한다
- **THEN** 400 `invalidValue`다

### Requirement: 로그인한 적 있는 계정은 이어받는다

API는 같은 이름의 미등록 외부 사용자를 프로비저닝하면 기존 id와 `subject`를 유지하고 SCIM 그룹에 맞춰 역할을 다시 계산해야 한다(SHALL).

#### Scenario: 미등록 사용자를 등록한다

- **WHEN** SSO 이력이 있는 `user1@corp`를 `userName=user1`로 등록한다
- **THEN** 기존 id로 201을 반환하고 원래의 `subject`와 그 id를 참조하는 API 토큰은 유지한다
- **AND** 감사 내역의 `adopted`에 유지한 토큰 수를 남긴다

### Requirement: 사용자 프로필은 이메일 하나를 보관한다

API는 `emails` 배열 중 기본 주소, 직장 주소, 첫 객체 순으로 한 항목을 선택해야 한다(SHALL).

#### Scenario: 여러 주소

- **WHEN** `type=work`와 `primary=true` 주소가 서로 다르다
- **THEN** 기본 주소를 골라 `type=work`와 `primary=true`를 붙여 한 건으로 돌려준다

#### Scenario: 기본 주소가 없다

- **WHEN** 첫 항목이 `home`이고 두 번째가 `work`다
- **THEN** 두 번째를 선택하며 직장 주소도 없으면 첫 항목을 쓴다

### Requirement: 사용자 교체와 부분 변경은 다른 칸을 유지하는 범위가 다르다

API는 사용자 PUT에서는 프로필을 교체하되 그룹과 생략한 활성 상태를 유지하고 PATCH에서는 지정한 속성만 변경해야 한다(SHALL).

#### Scenario: 비활성 사용자 교체

- **WHEN** `PUT /scim/v2/{realm}/Users/{id}`로 `userName`과 `displayName`만 보낸다
- **THEN** 200이고 `active=false`가 유지되며 기존 `emails`는 사라진다

#### Scenario: 부분 변경

- **WHEN** `PATCH /scim/v2/{realm}/Users/{id}`로 `active`에 문자열 `"False"`를 보낸다
- **THEN** 200이고 `active=false`다. `"no"`는 400 `invalidValue`이고 `active` 제거 연산은 상태를 바꾸지 않는다

#### Scenario: 이름과 확장 필드

- **WHEN** `name.givenName`과 `name.familyName`, 기업 확장의 `department`를 보낸다
- **THEN** 두 이름만 보존하고 지원하지 않는 속성은 무시한다

### Requirement: 비활성 계정의 기존 외부 id를 지킨다

API는 비활성 계정에 저장된 `externalId`가 있으면 비활성 상태를 유지하는 요청에서 생략한 값을 보존하고 다른 id로 바꾸는 요청은 거절해야 한다(SHALL).

#### Scenario: 다른 id로 재활성화

- **WHEN** `externalId=a2`인 비활성 사용자를 PUT으로 `active=true`로 바꾸면서 id를 생략하거나 `b1`을 준다
- **THEN** 409 `uniqueness`이며 다른 id와 활성화를 함께 보낸 PATCH도 같다

#### Scenario: 기존 id 보존

- **GIVEN** `externalId=a2`인 사용자가 이미 `active=false`다
- **WHEN** `active=false`만 PUT한 뒤 `active=true`만 PATCH한다
- **THEN** PUT 응답의 `externalId=a2`가 유지되고 PATCH로 다시 활성화된다

### Requirement: 비활성화는 옛 세션을 끝내고 권한 사용을 멈춘다

API는 활성에서 비활성으로 바뀌면 `session_epoch`를 올리고 사용자를 권한 색인에서 제외해야 한다(SHALL).

#### Scenario: 접근 중단

- **WHEN** `active=false` 변경이 해당 노드에 적용된다
- **THEN** 세션과 API 토큰 모두 401이고 새 권한 스냅샷에 해당 사용자가 없다

#### Scenario: 재활성화

- **WHEN** `active=true`로 되돌린다
- **THEN** 기존 세션은 401이며 만료되지 않은 API 토큰은 현재 역할로 다시 쓸 수 있다

### Requirement: 사용자 삭제는 연결된 자격을 정리한다

API는 `DELETE /scim/v2/{realm}/Users/{id}`로 해당 영역의 등록 사용자를 지울 때 관리자의 사용자 삭제와 같은 정리를 수행해야 한다(SHALL).

#### Scenario: 계정 삭제

- **WHEN** 토큰을 가진 사용자를 삭제한다
- **THEN** 204이며 그 사용자를 다시 조회하면 404다
- **AND** 사용자 토큰이 목록에서 사라지고 같은 토큰으로 보낸 요청은 401이다

### Requirement: 그룹 표시 이름과 외부 id는 같은 영역에서 중복될 수 없다

API는 `scim-group`의 필수 `displayName`과 선택 `externalId`를 다른 그룹의 두 이름 모두와 앞뒤 공백 및 ASCII 대소문자를 무시하고 비교해야 한다(SHALL).

#### Scenario: 그룹 생성

- **WHEN** `POST /scim/v2/{realm}/Groups`에 `displayName=Ops`를 준다
- **THEN** 201이고 이름을 주지 않으면 400 `invalidValue`다

#### Scenario: 기존 별칭

- **WHEN** 같은 영역의 다른 그룹이 `externalId=id-1`을 쓸 때 `displayName=ID-1`로 만들거나 바꾼다
- **THEN** 409 `uniqueness`다

### Requirement: 멤버를 추가하기 전에 소속을 확인한다

API는 그룹에 넣을 `members.value`가 같은 영역에 등록된 사용자 UUID인지 확인한 뒤에만 그룹을 저장해야 한다(SHALL).

#### Scenario: 다른 소속

- **WHEN** 로컬 사용자 또는 다른 영역의 사용자 id를 멤버로 넣는다
- **THEN** 400 `invalidValue`이고 새 그룹 요청이라면 빈 그룹도 만들지 않는다

#### Scenario: id 형식

- **WHEN** 멤버의 `value`에 UUID 대신 사용자 이름을 준다
- **THEN** 400 `invalidValue`다

### Requirement: 그룹에서 명시한 속성과 멤버만 바꾼다

API는 그룹을 바꿀 때 생략한 속성을 유지하고 `members`를 주면 요청에 적힌 순서대로 추가·제거·교체를 적용해 최종 구성원 집합을 계산해야 한다(SHALL).

#### Scenario: 그룹 PUT

- **WHEN** `PUT /scim/v2/{realm}/Groups/{id}`로 `displayName`만 바꾼다
- **THEN** 200과 그룹을 반환하고 기존 멤버를 유지한다. `members=[]`도 주면 전부 뺀다

#### Scenario: 그룹 PATCH

- **WHEN** `PATCH /scim/v2/{realm}/Groups/{id}`에서 `members`에 추가 후 `members[value eq "<id>"]`로 한 명을 뺀다
- **THEN** 204이며 `remove`에서 `members`만 주고 값을 생략하면 전부 뺀다

#### Scenario: 잘못된 멤버 선택

- **WHEN** `members[display eq "Ops"]`로 제거를 요청한다
- **THEN** 400 `invalidPath`다

### Requirement: 멤버 변경은 사용자 단위로 저장한다

API는 멤버 차이를 사용자별로 최대 8건씩 병렬로 반영하고 각 사용자의 그룹 수를 200개로 제한해야 한다(SHALL).

#### Scenario: 201번째 그룹

- **WHEN** 이미 그룹 200개에 속한 사용자를 한 그룹에 더 넣는다
- **THEN** 400 `invalidValue`다. 이미 저장한 다른 사용자 변경은 되돌리지 않는다

#### Scenario: 리비전 충돌

- **WHEN** 사용자 변경 중 `RevisionMismatch`가 발생한다
- **THEN** 최대 10회 다시 읽어 계산하며 결과가 저장된 값과 같으면 쓰지 않는다

### Requirement: 소속 그룹에서 외부 그룹과 전역 역할을 계산한다

API는 없는 그룹과 중복 id를 빼고 그룹별 표시 이름과 외부 id에서 `external_groups`와 전역 역할을 계산하여 역할이 달라지면 세션 세대를 올려야 한다(SHALL).

#### Scenario: 여러 역할

- **WHEN** `Ops` 그룹의 `externalId`가 `ID-OPS`이고 이에 `operator`가 매핑된다
- **THEN** `external_groups`는 `ID-OPS`와 `Ops`이고 세대 3은 4가 된다
- **AND** `admin` 그룹에도 들면 더 높은 `admin`이 되고 세대는 5다

#### Scenario: 매핑이 없다

- **WHEN** 마지막 그룹에서 빠진다
- **THEN** 영역 기본 역할을 쓰고 그마저 없으면 `none`이다. 역할을 잃은 사용자의 옛 세션은 401이다

#### Scenario: 동일한 별칭이 저장돼 있다

- **WHEN** 두 그룹의 별칭이 앞뒤 공백과 ASCII 대소문자만 다르다
- **THEN** 그룹 id 오름차순으로 앞선 그룹만 그 별칭을 쓴다

### Requirement: 그룹과 매핑 변경은 다음 로그인 전에 반영한다

API는 그룹 이름·외부 id 또는 영역 매핑을 바꾸면 해당 영역의 SCIM 사용자 역할을 다시 맞추고 그룹 삭제 시에는 멤버부터 빼야 한다(SHALL).

#### Scenario: 이름과 매핑 변경

- **WHEN** 관리자 그룹 이름을 `platform`으로 바꿔 기존 매핑에서 빠진 뒤 영역에서 새 이름을 `operator`로 연결한다
- **THEN** 기본 역할이 없으면 멤버 역할은 `none`을 거쳐 `operator`로 바뀐다

#### Scenario: 그룹 삭제

- **WHEN** `DELETE /scim/v2/{realm}/Groups/{id}`를 요청한다
- **THEN** 204이고 멤버의 그룹 목록에서 해당 id가 사라지며 역할도 다시 계산된다

### Requirement: 로그인은 프로비저닝된 활성 사용자에게 한정한다

API는 SCIM을 켠 영역에서 OIDC·SAML 인증 후 활성 사용자와 `subject`를 확인하고 로그인 응답의 그룹 대신 저장한 소속을 사용해야 한다(SHALL).

#### Scenario: 등록되지 않았거나 비활성이다

- **WHEN** IdP가 인증했지만 해당 이름이 미등록이거나 `active=false`다
- **THEN** 내부 오류는 403 `not_provisioned`이고 SAML 브라우저는 `/login?error=not_provisioned`로 이동한다

#### Scenario: 이미 연결된 다른 주체

- **WHEN** 첫 로그인으로 `subject`를 연결한 뒤 같은 이름에 다른 주체가 로그인한다
- **THEN** 내부 오류는 403 `subject_mismatch`이고 SAML 브라우저는 `/login?error=sso_failed`로 이동한다

#### Scenario: 로그인 그룹이 다르다

- **WHEN** SCIM에서 `admin`인 사용자가 로그인 시 `viewer` 그룹만 받는다
- **THEN** 세션으로 조회한 `role`은 `admin`이다

### Requirement: 리더가 역할과 지운 영역의 그룹을 정리한다

리더는 읽기 장벽을 통과한 정리 주기에 SCIM을 켠 영역의 저장된 소속을 기준으로 역할을 다시 맞추고 사라진 영역의 그룹을 지워야 한다(SHALL).

#### Scenario: 영역 삭제

- **WHEN** 영역을 삭제한 뒤 리더의 정리가 돈다
- **THEN** 해당 영역 id의 `scim-group`이 사라진다

#### Scenario: 매핑 반영 중단

- **WHEN** 영역 저장 뒤 역할 재계산에서 오류가 났다
- **THEN** 영역 변경은 유지되고 리더가 첫 정리 및 이후 60초 간격의 정리 시점에 저장된 소속에서 다시 계산한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| SCIM 인증은 경로의 영역에 묶인다 | `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/authz_routes.rs::scim_caller` `crates/orbivisor-api/src/scim.rs::routes` `crates/orbivisor-api/src/scim.rs::authenticate` `crates/orbivisor-api/src/scim.rs::into_response` `crates/orbivisor-api/src/scim.rs::scim_json` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/scim.rs::expired_tokens_and_missing_local_admins` | 시험 |
| 인증된 변경은 영역 이름으로 감사한다 | `crates/orbivisor-api/src/scim.rs::authenticate` `crates/orbivisor-api/src/scim.rs::create_user` `crates/orbivisor-api/src/scim.rs::write_user` `crates/orbivisor-api/src/scim.rs::write_group` `crates/orbivisor-api/src/authz_routes.rs::scim_caller` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` | `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 지원하는 리소스와 기능을 공개한다 | `crates/orbivisor-api/src/scim.rs::service_provider_config` `crates/orbivisor-api/src/scim.rs::resource_types` `crates/orbivisor-api/src/scim.rs::schemas` `crates/orbivisor-api/src/scim.rs::unsupported` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` | 시험 (실기 미확인) |
| 단건 조회와 변경은 한 영역에 한정한다 | `crates/orbivisor-api/src/scim.rs::user_of` `crates/orbivisor-api/src/scim.rs::get_user` `crates/orbivisor-api/src/scim.rs::group_of` `crates/orbivisor-api/src/scim.rs::get_group` `crates/orbivisor-api/src/scim.rs::show_user` `crates/orbivisor-api/src/scim.rs::show_group` `crates/orbivisor-api/src/scim_sync.rs::users_of` `crates/orbivisor-api/src/scim_sync.rs::groups_of` | `crates/orbivisor-api/tests/scim.rs::other_users_are_out_of_reach` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 목록 필터는 등식의 교집합이다 | `crates/orbivisor-api/src/scim.rs::conditions` `crates/orbivisor-api/src/scim.rs::list_users` `crates/orbivisor-api/src/scim.rs::list_groups` `crates/orbivisor-api/src/scim.rs::unsupported_filter` | `crates/orbivisor-api/src/scim_tests.rs::reads_filters` `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 (실기 미확인) |
| 목록은 id 순서로 쪽을 나눈다 | `crates/orbivisor-api/src/scim.rs::page` `crates/orbivisor-api/src/scim.rs::list_users` `crates/orbivisor-api/src/scim.rs::list_groups` `crates/orbivisor-api/src/scim_sync.rs::groups_of` | `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 |
| 문자열은 공백을 다듬고 길이를 제한한다 | `crates/orbivisor-api/src/scim.rs::text` `crates/orbivisor-api/src/scim.rs::set_user` `crates/orbivisor-api/src/scim.rs::set` | `crates/orbivisor-api/src/scim_tests.rs::refuses_bad_patches` `crates/orbivisor-api/src/scim_tests.rs::reads_group_changes` | 시험 |
| PATCH는 연산 배열을 차례로 적용한다 | `crates/orbivisor-api/src/scim.rs::body` `crates/orbivisor-api/src/scim.rs::operations` `crates/orbivisor-api/src/scim.rs::strip_schema` `crates/orbivisor-api/src/scim.rs::patch_user` `crates/orbivisor-api/src/scim.rs::from_patch` | `crates/orbivisor-api/src/scim_tests.rs::refuses_bad_patches` `crates/orbivisor-api/src/scim_tests.rs::patches_users_the_way_identity_providers_send_them` | 시험 (실기 미확인) |
| 사용자 이름은 영역에 맞춰 저장하고 등록 후 고정한다 | `crates/orbivisor-api/src/scim.rs::create_user` `crates/orbivisor-api/src/scim.rs::set_user` `crates/orbivisor-api/src/scim.rs::created` `crates/orbivisor-types/src/auth.rs::external_name_oidc` `crates/orbivisor-types/src/auth.rs::valid_oidc_user` | `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/tests/scim.rs::other_users_are_out_of_reach` `crates/orbivisor-api/src/scim_tests.rs::refuses_bad_patches` | 시험 (실기 미확인) |
| 영역별 등록 수에 상한을 둔다 | `crates/orbivisor-api/src/scim.rs::create_user` `crates/orbivisor-api/src/scim.rs::create_group` `crates/orbivisor-api/src/scim.rs::MAX_USERS` `crates/orbivisor-api/src/scim.rs::MAX_GROUPS` | — | 코드 |
| 로그인한 적 있는 계정은 이어받는다 | `crates/orbivisor-api/src/scim.rs::create_user` `crates/orbivisor-api/src/scim.rs::turn` `crates/orbivisor-api/src/scim_sync.rs::change_user` `crates/orbivisor-api/src/scim_sync.rs::settle` | `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` | 시험 |
| 사용자 프로필은 이메일 하나를 보관한다 | `crates/orbivisor-api/src/scim.rs::email` `crates/orbivisor-api/src/scim.rs::set_user` `crates/orbivisor-api/src/scim.rs::show_user` | `crates/orbivisor-api/src/scim_tests.rs::chooses_one_email` | 시험 |
| 사용자 교체와 부분 변경은 다른 칸을 유지하는 범위가 다르다 | `crates/orbivisor-api/src/scim.rs::put_user` `crates/orbivisor-api/src/scim.rs::patch_user_route` `crates/orbivisor-api/src/scim.rs::patch_user` `crates/orbivisor-api/src/scim.rs::set_user` `crates/orbivisor-api/src/scim.rs::boolean` | `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/src/scim_tests.rs::patches_users_the_way_identity_providers_send_them` `crates/orbivisor-api/src/scim_tests.rs::refuses_bad_patches` | 시험 |
| 비활성 계정의 기존 외부 id를 지킨다 | `crates/orbivisor-api/src/scim.rs::write_user` `crates/orbivisor-api/src/scim.rs::put_user` `crates/orbivisor-api/src/scim.rs::patch_user_route` | `crates/orbivisor-api/tests/scim.rs::a_reused_name_does_not_get_the_old_account` | 시험 |
| 비활성화는 옛 세션을 끝내고 권한 사용을 멈춘다 | `crates/orbivisor-api/src/scim.rs::turn` `crates/orbivisor-api/src/scim.rs::write_user` `crates/orbivisor-api/src/auth.rs::principal_for` `crates/orbivisor-api/src/auth.rs::session_login` `crates/orbivisor-api/src/authz/mod.rs::load` `crates/orbivisor-types/src/auth.rs::active` | `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/tests/two_nodes.rs::turning_a_scim_user_off_on_one_node_ends_access_on_the_other` | 시험 |
| 사용자 삭제는 연결된 자격을 정리한다 | `crates/orbivisor-api/src/scim.rs::delete_user` `crates/orbivisor-api/src/users.rs::remove_user` | `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 그룹 표시 이름과 외부 id는 같은 영역에서 중복될 수 없다 | `crates/orbivisor-api/src/scim.rs::check_names` `crates/orbivisor-api/src/scim.rs::create_group` `crates/orbivisor-api/src/scim.rs::write_group` `crates/orbivisor-types/src/auth.rs::ScimGroupSpec` `crates/orbivisor-types/src/realm.rs::same_group` | `crates/orbivisor-api/src/scim_tests.rs::group_names_are_unique_across_names_and_ids` `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 |
| 멤버를 추가하기 전에 소속을 확인한다 | `crates/orbivisor-api/src/scim.rs::member_ids` `crates/orbivisor-api/src/scim.rs::resolve` `crates/orbivisor-api/src/scim.rs::create_group` `crates/orbivisor-api/src/scim.rs::write_group` | `crates/orbivisor-api/tests/scim.rs::other_users_are_out_of_reach` `crates/orbivisor-api/src/scim_tests.rs::reads_group_changes` | 시험 |
| 그룹에서 명시한 속성과 멤버만 바꾼다 | `crates/orbivisor-api/src/scim.rs::put_group` `crates/orbivisor-api/src/scim.rs::patch_group` `crates/orbivisor-api/src/scim.rs::write_group` `crates/orbivisor-api/src/scim.rs::from_patch` `crates/orbivisor-api/src/scim.rs::resolve` | `crates/orbivisor-api/src/scim_tests.rs::reads_group_changes` `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 |
| 멤버 변경은 사용자 단위로 저장한다 | `crates/orbivisor-api/src/scim.rs::write_members` `crates/orbivisor-api/src/scim.rs::PARALLEL` `crates/orbivisor-api/src/scim.rs::MAX_USER_GROUPS` `crates/orbivisor-api/src/scim_sync.rs::change_user` | — | 코드 |
| 소속 그룹에서 외부 그룹과 전역 역할을 계산한다 | `crates/orbivisor-api/src/scim_sync.rs::new` `crates/orbivisor-api/src/scim_sync.rs::derive` `crates/orbivisor-api/src/scim_sync.rs::settle` `crates/orbivisor-types/src/realm.rs::role_for` `crates/orbivisor-types/src/realm.rs::rank` | `crates/orbivisor-api/src/scim_sync.rs::role_and_groups_follow_the_membership` `crates/orbivisor-api/src/scim_sync.rs::a_later_group_cannot_take_a_name` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 그룹과 매핑 변경은 다음 로그인 전에 반영한다 | `crates/orbivisor-api/src/scim.rs::write_group` `crates/orbivisor-api/src/scim.rs::delete_group` `crates/orbivisor-api/src/realms.rs::update_realm` `crates/orbivisor-api/src/scim_sync.rs::settle_all` | `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 |
| 로그인은 프로비저닝된 활성 사용자에게 한정한다 | `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/users.rs::subject_mismatch` `crates/orbivisor-api/src/scim_sync.rs::login` `crates/orbivisor-api/src/scim_sync.rs::not_provisioned` | `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 리더가 역할과 지운 영역의 그룹을 정리한다 | `crates/orbivisor-api/src/janitor.rs::tick` `crates/orbivisor-api/src/janitor.rs::GRANT_SWEEP_EVERY` `crates/orbivisor-api/src/scim_sync.rs::upkeep` `crates/orbivisor-api/src/scim_sync.rs::settle_all` | `crates/orbivisor-api/tests/scim.rs::other_users_are_out_of_reach` | 시험 |

## 확인 메모

- **U-171** — 실기 미확인 표시는 Entra ID·Okta·ADFS 실제 연동에 한정한다. 설계의 Keycloak 26 실험은 이번 검토의 실행 집계에서 제외했다.

- **계보** 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`의 3·5·7·10절을 참조했다.
- **문서와 코드의 차이** 안내서는 비활성화 응답 시 모든 노드에서 세션과 토큰이 끊긴다고 설명한다. 각 노드는 사용자 변경을 적용한 뒤 인증을 거절한다. 설계 10절은 두 노드에서 12ms 뒤 401을 관측한 기록이다.
- **시험이 없는 시나리오** 감사 실패 차단, 기능별 플래그, 다른 영역의 그룹 단건, 필터별 비교 방식, 쪽 상한, 128바이트 한도, 기본 활성 상태, 계정 인수 시 토큰 보존과 감사 수, 이메일 응답 형식, 그룹 PUT 생략 처리, 기본 역할 대체, OIDC 연결과 로그인 내부 상태 코드, 정리 주기와 매핑 복구는 코드로 확인했다.
- **다루지 않는 것** 설정과 토큰은 `scim-tokens`, 외부 인증은 `oidc-sso`·`saml-sso`, 로컬 그룹은 `user-groups`, 사용자 삭제 정리는 `users`, 세션과 토큰은 `login-sessions`·`api-tokens`, 감사 정책은 `audit-policy`에서 다룬다.
- **남은 의문** 설계 10절에서 Entra ID·Okta·ADFS 실물은 확인하지 못했다. 요청 형태를 흉내 낸 시험과 실물 연동을 구분한다.
