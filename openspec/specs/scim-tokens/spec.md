# scim-tokens

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 193 · 안내서 `docs/guide/access.md#scim-프로비저닝`

## Purpose

클러스터 관리자는 OIDC·SAML 영역마다 SCIM 프로비저닝을 켜고 IdP에 넣을 주소와 토큰을 받는다. 두 토큰의 기한을 겹쳐 교체할 수 있고 미등록 사용자 수로 전환의 영향을 살핀다.

## Requirements

### Requirement: 영역의 SCIM 설정에는 루트 관리 권한이 필요하다

API는 SCIM 상태 조회와 토큰 발급·삭제에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 상태와 자격 관리

- **WHEN** 관리 권한이 없는 `viewer`가 `GET /realms/{key}/scim`, `POST /realms/{key}/scim-tokens` 또는 `DELETE /realms/{key}/scim-tokens/{id}`를 호출한다
- **THEN** 403 `forbidden`이다

### Requirement: 지원 영역에 로컬 관리자를 남기고 발급한다

API는 모든 노드가 `saml-scim`을 알리고 로컬 관리자가 한 명 이상 있을 때 OIDC·SAML 영역의 SCIM 토큰 발급을 허용해야 한다(SHALL).

#### Scenario: 섞인 판

- **WHEN** 노드 하나가 `saml-scim`을 알리지 않을 때 발급한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: LDAP 영역

- **WHEN** LDAP 영역에 첫 토큰을 발급한다
- **THEN** 400 `invalid_request`다

#### Scenario: 외부 관리자만 남았다

- **WHEN** 로컬 `admin`이 없는 상태에서 두 번째 토큰을 요청한다
- **THEN** 409 `local_admin_required`다

### Requirement: 토큰의 기한은 클러스터 정책을 따른다

API는 `expires_at`을 유닉스 초로 받고 생략하면 365일과 `api_tokens.max_days` 중 짧은 기한을 쓰며 명시한 기한은 현재 시각 뒤부터 정책 상한에 하루를 더한 시각까지 허용해야 한다(SHALL).

#### Scenario: 정책이 기본 기한보다 짧다

- **WHEN** `max_days=7`에서 빈 객체를 보낸다
- **THEN** 만료 시각은 발급 시각에서 604,800초 뒤다

#### Scenario: 명시한 기한이 범위 밖이다

- **WHEN** 현재 시각 이하 또는 정책 상한에 하루를 더한 시각보다 늦은 `expires_at`을 보낸다
- **THEN** 앞은 400 `invalid_request`, 뒤는 400 `token_expiry_too_long`이다

### Requirement: 첫 발급부터 SCIM이 켜지고 비밀은 발급 응답에서만 보인다

API는 발급할 때 비밀의 해시를 영역에 저장하고 201 응답에서만 `secret`을 알려야 한다(SHALL).

#### Scenario: 첫 발급

- **WHEN** `POST /realms/{key}/scim-tokens`로 첫 토큰을 만든다
- **THEN** 201에 `secret` 및 `token.id`·`token.created_at`·`token.expires_at`이 있고 상태의 `enabled`가 `true`다
- **AND** 영역 목록·상세와 SCIM 상태 응답은 비밀과 해시를 모두 생략한다

#### Scenario: 전환 직후

- **WHEN** 기존 사용자가 로그인해 있는 영역에서 첫 토큰을 발급한다
- **THEN** 기존 세션은 유지되고 새 로그인은 프로비저닝을 거쳐야 한다

#### Scenario: 영역의 다른 설정 변경

- **WHEN** 토큰 발급 뒤 `PUT /realms/{key}`로 영역을 수정한다
- **THEN** 기존 SCIM 토큰은 여전히 유효하다

### Requirement: 최대 두 토큰을 겹쳐 교체하고 마지막을 지우면 끈다

API는 영역에 저장한 토큰을 두 개로 제한하고 마지막 토큰을 지우면 SCIM 설정을 제거하되 사용자와 그룹은 보존해야 한다(SHALL).

#### Scenario: 세 번째 발급

- **WHEN** 토큰 두 개가 등록된 영역에 하나 더 요청한다
- **THEN** 409 `too_many_scim_tokens`다

#### Scenario: 만료와 삭제

- **WHEN** 두 토큰 중 한 개가 만료된다
- **THEN** 여전히 두 개로 세며 `enabled=true`다
- **AND** `DELETE /realms/{key}/scim-tokens/{id}`로 하나를 지우면 204이고 같은 id를 또 지우면 404 `not_found`다

#### Scenario: 마지막 삭제

- **WHEN** 마지막 토큰을 지운다
- **THEN** 204이고 상태의 `enabled`와 영역의 `scim_enabled`가 `false`다
- **AND** 다음 로그인부터 활성 사용자는 로그인 때 받은 그룹으로 역할을 정하고 IdP가 비활성화한 사용자는 그대로 차단된다

### Requirement: 영역 리비전 충돌 시 토큰 목록을 다시 읽는다

API는 토큰 추가·삭제 중 영역 리비전이 달라지면 최신 목록에 요청을 다시 적용하고 열 번 연속 충돌하면 실패해야 한다(SHALL).

#### Scenario: 연속 변경

- **WHEN** 영역 갱신 시도 10회 모두 `RevisionMismatch`가 난다
- **THEN** 409 `busy`다

### Requirement: 상태에는 등록 여부와 그룹별 매핑을 구분해 보인다

API는 영역 이름 또는 id로 상태를 조회하면 SCIM 경로·토큰 목록·마지막 요청 시각과 사용자 및 그룹 집계를 돌려줘야 한다(SHALL).

#### Scenario: 기존 사용자만 한 명

- **WHEN** 영역 `corp`에 로그인한 적이 있는 미등록 사용자가 한 명일 때 `GET /realms/{key}/scim`을 호출한다
- **THEN** 200이고 `path=/api/v1/scim/v2/corp`, `users=0`이며 `unprovisioned`에 그 사용자 이름이 있다

#### Scenario: 미등록 이름의 상한

- **WHEN** 등록 3명 중 비활성 1명, 미등록 101명인 영역의 상태를 조회한다
- **THEN** `users=3`, `disabled_users=1`, `unprovisioned_users=101`이고 `unprovisioned`에는 이름순으로 100명만 담긴다

#### Scenario: 기본 역할만 둔 영역

- **WHEN** 멤버가 2명인 그룹을 특정한 매핑 없이 기본 역할만 `viewer`로 둔다
- **THEN** 그룹의 `members=2`이며 `role=null`이다

### Requirement: 마지막 요청 시각은 600초 간격으로 갱신한다

API는 유효한 SCIM 요청을 인증할 때 마지막 기록이 없거나 600초 이상 지났으면 영역 상태의 시각을 비동기로 갱신 시도해야 한다(SHALL).

#### Scenario: 처음과 다음 요청

- **WHEN** `last_request_at=null`인 상태에서 요청을 인증하고 기록에 성공한 지 599초 뒤 다시 인증한다
- **THEN** 첫 인증 시각이 남고 600초째부터 다시 갱신 대상이다

#### Scenario: 시각 기록에 실패했다

- **WHEN** 영역 리비전이 바뀌어 상태 쓰기가 실패한다
- **THEN** 해당 요청 처리는 계속하고 다음 인증에서 `last_request_at`을 다시 검사한다

### Requirement: CLI로 상태를 보고 토큰을 교체한다

CLI는 `realm scim` 하위 명령으로 상태를 조회하고 만료 기한이 있는 토큰을 발급하거나 id로 삭제해야 한다(SHALL).

#### Scenario: 동기화 전

- **WHEN** `realm scim status`로 아직 요청이 없는 영역을 조회한다
- **THEN** 텍스트에 `last request: never`와 경로·사용자 수·비활성 수·토큰 기한·그룹별 매핑을 표시하며 JSON 출력은 상태 객체를 보인다

#### Scenario: 발급과 삭제

- **WHEN** `realm scim create-token`에 `--expires 2027-06-01T00:00:00Z`를 주고 이후 `realm scim delete-token`에 영역 이름과 토큰 id를 준다
- **THEN** `expires_at=1811808000`으로 요청하고 발급 비밀만 한 줄로 출력하며 삭제는 해당 id 경로로 보낸다

#### Scenario: 무기한 발급

- **WHEN** 발급할 때 `--expires never`를 준다
- **THEN** POST를 보내지 않고 오류로 끝난다

### Requirement: 웹에서 SCIM 전환의 영향을 확인한다

웹 영역 화면은 OIDC·SAML에 SCIM 대화상자를 제공하고 미등록 사용자 및 그룹별 역할과 토큰 변경의 영향을 표시해야 한다(SHALL).

#### Scenario: 영역별 메뉴

- **WHEN** LDAP와 SAML 영역의 메뉴를 연다
- **THEN** SAML 쪽에만 SCIM 메뉴가 있고 주소는 브라우저의 `origin`에 응답의 `path`를 붙인 값이다
- **AND** 꺼진 상태에 미등록 사용자가 1명이면 켠 뒤 로그인할 수 없다고 알리며 매핑이 없는 그룹을 구분한다

#### Scenario: 발급

- **WHEN** 토큰 만들기를 누른다
- **THEN** 빈 객체를 보내고 반환된 비밀을 복사할 수 있게 보이며 상태와 영역 목록을 다시 조회한다
- **AND** 발급 중이거나 저장된 토큰이 2개이면 만들기를 비활성화한다

#### Scenario: 마지막 토큰 삭제

- **WHEN** 남은 토큰 1개를 삭제한다
- **THEN** SCIM이 꺼진다는 확인을 받은 뒤 삭제하고 갱신한 상태에서 꺼짐을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 영역의 SCIM 설정에는 루트 관리 권한이 필요하다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/scim_tokens.rs::get_scim` `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::delete_scim_token` | — | 코드 |
| 지원 영역에 로컬 관리자를 남기고 발급한다 | `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::require_local_admin` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/scim.rs::expired_tokens_and_missing_local_admins` | 시험 |
| 토큰의 기한은 클러스터 정책을 따른다 | `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::DEFAULT_DAYS` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` | 시험 |
| 첫 발급부터 SCIM이 켜지고 비밀은 발급 응답에서만 보인다 | `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::ScimTokenView` `crates/orbivisor-api/src/scim_tokens.rs::get_scim` `crates/orbivisor-api/src/realms.rs::update_realm` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` | 시험 |
| 최대 두 토큰을 겹쳐 교체하고 마지막을 지우면 끈다 | `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::delete_scim_token` `crates/orbivisor-api/src/scim_tokens.rs::change_tokens` `crates/orbivisor-api/src/users.rs::external_login` `crates/orbivisor-api/src/users.rs::upsert_external` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` | 시험 |
| 영역 리비전 충돌 시 토큰 목록을 다시 읽는다 | `crates/orbivisor-api/src/scim_tokens.rs::change_tokens` | — | 코드 |
| 상태에는 등록 여부와 그룹별 매핑을 구분해 보인다 | `crates/orbivisor-api/src/scim_tokens.rs::get_scim` `crates/orbivisor-api/src/scim_tokens.rs::mapped_role` `crates/orbivisor-api/src/scim_tokens.rs::MAX_NAMES` `crates/orbivisor-api/src/scim.rs::base_path` | `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/scim.rs::existing_users_are_adopted` `crates/orbivisor-api/tests/scim.rs::groups_give_roles_and_keep_unique_names` | 시험 |
| 마지막 요청 시각은 600초 간격으로 갱신한다 | `crates/orbivisor-api/src/scim.rs::authenticate` `crates/orbivisor-api/src/scim.rs::touch` `crates/orbivisor-api/src/scim.rs::TOUCH_SECS` `crates/orbivisor-api/src/scim_tokens.rs::get_scim` | — | 코드 |
| CLI로 상태를 보고 토큰을 교체한다 | `crates/orbivisorctl/src/cli.rs::RealmScimCmd` `crates/orbivisorctl/src/cli.rs::realm_scim` `crates/orbivisorctl/src/cli.rs::scim_lines` | `crates/orbivisorctl/src/cli.rs::scim_commands_call_the_api` | 시험 |
| 웹에서 SCIM 전환의 영향을 확인한다 | `web/src/realms/RealmsPage.tsx::RealmsPage` `web/src/realms/ScimDialog.tsx::ScimDialog` `web/src/accounts/create/load.ts::scimDialog` | `web/src/realms/RealmsPage.test.tsx` | 시험 |

## 확인 메모

- **369fe894 추가 시험** — 7일 정책에서 기한 생략 시 604,800초, 7일 12시간 뒤로 지정하면 201, 8일 1시간 뒤로 지정하면 400 `token_expiry_too_long`을 확인했다. [재현 조건](../../reviews/369fe894/reproduction.md#d-1466과-d-1467)

- **계보** 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`의 5·6절에서 영역별 발급과 상태 조회를 다룬다.
- **문서와 코드의 차이** 설계 5절은 정책 최대 기한을 넘지 못한다고 설명한다. `scim_tokens.rs`의 `create_scim_token`은 날짜로 지정한 만료를 위해 명시한 값에 하루의 여유를 둔다. 안내서의 기본 365일도 정책이 짧으면 줄어든다.
- **시험이 없는 시나리오** 현재 시각 이하와 정확한 상한, 만료 후 목록 수, 마지막 삭제 뒤 그룹 보존, 응답의 발급·만료 시각, 미등록 이름 상한, 기본 역할 제외, CLI JSON 출력과 정확한 DELETE 경로, 웹의 OIDC 메뉴·발급 상한·전송 본문은 코드로 확인했다.
- **다루지 않는 것** IdP 요청·사용자 동기화는 `scim-provisioning`, 로컬 관리자 보호는 `users`, 영역과 SSO는 `auth-realms`·`oidc-sso`·`saml-sso`, API 토큰 정책은 `api-tokens`, `realm_credential_expiring`은 `alert-rules`에서 다룬다.
- **남은 의문** 설계 10절의 실험실 결과에는 Keycloak과 SCIM 요청이 있다. Entra ID·Okta·ADFS 실물과의 연동은 확인하지 못했다고 기록했다.
