# user-preferences

> 기준 main `1100a375` (2026-12-31) · 도메인 web · 계보 계획 161, 200 · 안내서 `docs/guide/web-ui.md#내-화면-설정`

## Purpose

사용자는 다른 노드나 브라우저로 로그인해도 테마와 홈 배치, 표의 열 설정을 이어 쓴다. 웹은 클러스터에 저장한 값과 브라우저 사본을 맞추고 전송하지 못한 변경을 사용자별로 관리한다.

## Requirements

### Requirement: 본인 세션으로만 화면 설정을 다룬다

API는 로그인한 사용자의 설정만 읽고 변경 요청의 `user`가 세션의 사용자와 일치할 때만 쓰기를 허용해야 한다(SHALL).

#### Scenario: 처음 읽기

- **WHEN** 아직 설정이 없는 사용자가 `GET /auth/preferences`를 호출한다
- **THEN** 200으로 자신의 UUID와 빈 `values` 객체를 받는다

#### Scenario: 토큰과 익명 요청

- **WHEN** API 토큰으로 조회하거나 변경한다
- **THEN** 403이고 인증 없이 조회하면 401이다

#### Scenario: 다른 탭에서 계정 전환

- **WHEN** 이전 사용자의 UUID로 `PATCH /auth/preferences`를 보낸다
- **THEN** 409 `user_changed`이고 어느 쪽 설정도 바뀌지 않는다

### Requirement: 쓰기는 기능이 보급된 뒤 사용자별로 제한한다

API는 모든 노드가 `user-prefs`를 지원할 때 사용자마다 60초에 최대 60번의 변경 요청을 받아야 한다(SHALL).

#### Scenario: 옛 판과 함께 운영

- **WHEN** 기능을 알리지 않는 노드가 있을 때 본인이 설정을 바꾼다
- **THEN** 409 `cluster_upgrading`이고 조회는 200이다

#### Scenario: 같은 값 반복 전송

- **WHEN** 한 사용자가 60초 안에 같은 테마를 61번 보낸다
- **THEN** 61번째에 429 `rate_limited`를 받는다

### Requirement: 지정한 항목만 바꾼다

API는 `values`에 있는 문자열 값을 덮어쓰고 `null`인 이름을 지운 뒤 전체 설정을 돌려줘야 한다(SHALL).

#### Scenario: 삭제와 추가

- **GIVEN** 테마와 언어가 저장돼 있다
- **WHEN** 테마에 `null`, 밀도에 `compact`를 보낸다
- **THEN** 200 응답의 `values`에는 기존 언어와 새 밀도만 있다

### Requirement: 크기는 UTF-8 바이트로 잰다

API는 이름을 제어 문자 없는 1~200바이트, 값 하나를 16 KiB로 제한하고 이름과 값의 합이 종전보다 늘면서 64 KiB를 넘는 변경을 거절해야 한다(SHALL).

#### Scenario: 금지한 이름

- **WHEN** 빈 이름이나 줄바꿈을 넣은 이름으로 요청한다
- **THEN** 400 `bad_request`다

#### Scenario: 단일 값 상한

- **WHEN** 값 하나가 16,385바이트다
- **THEN** 400 `preferences_too_large`다

#### Scenario: 이름까지 센 합계

- **WHEN** 빈 설정에 한 바이트 이름 넷과 각각 16 KiB인 값을 보낸다
- **THEN** 65,540바이트이므로 400 `preferences_too_large`로 거절하고 일부만 저장하지 않는다

### Requirement: 같은 값은 다시 쓰지 않는다

API는 변경 뒤의 값이 이전과 같으면 저장소의 리비전을 올리지 않아야 한다(SHALL).

#### Scenario: 이미 적용된 테마

- **WHEN** 저장된 `dark`를 다시 보낸다
- **THEN** 200이고 리비전이 그대로다

#### Scenario: 빈 설정 삭제

- **WHEN** 리소스가 없는 사용자가 없는 이름을 지운다
- **THEN** 빈 설정을 돌려주고 리소스를 만들지 않는다

### Requirement: 동시 변경은 최신 값과 다시 합친다

API는 리비전 불일치나 생성 시 이름 충돌, 갱신 대상 소실로 쓰기가 엇갈리면 설정을 다시 읽어 변경을 적용하되 다섯 번의 시도 안에 끝내야 한다(SHALL).

#### Scenario: 리비전 충돌이 계속됨

- **WHEN** 다섯 번째 쓰기까지 리비전이 맞지 않는다
- **THEN** 409 `busy`를 돌려준다

### Requirement: 감사 기록에서 화면 설정을 제외한다

API는 화면 설정 경로의 요청을 감사 로그에서 제외해야 한다(SHALL).

#### Scenario: 테마 변경

- **WHEN** 로그인 뒤 테마를 바꾸고 감사 로그를 조회한다
- **THEN** 로그인 기록은 있고 `/auth/preferences` 기록은 없다

### Requirement: 사용자 삭제 뒤 설정을 정리한다

API는 사용자를 지울 때 그 설정도 삭제하고 남아 있는 주인 없는 설정은 리더가 정리해야 한다(SHALL).

#### Scenario: 계정 삭제

- **WHEN** 설정이 있는 사용자를 지워 204를 받는다
- **THEN** 정상 처리된 경우 그 UUID에 해당하는 설정도 사라진다

#### Scenario: 삭제와 쓰기 경합

- **WHEN** 리더가 소유자 없는 `user-prefs` 리소스를 정리한다
- **THEN** 이미 삭제된 경우도 성공으로 처리한다

### Requirement: 처음 동기화할 때만 기존 사본을 가져온다

웹은 첫 동기화에서 서버에 없는 로컬 설정을 올리고 이후 서버에서 사라진 항목은 미전송 변경이 없으면 사본에서도 지워야 한다(SHALL).

#### Scenario: 옛 브라우저에서 처음 로그인

- **GIVEN** 사본에는 표 설정과 밝은 테마가 있고 서버에는 어두운 테마만 있다
- **WHEN** 로그인해 두 설정을 합친다
- **THEN** 어두운 테마를 적용하고 표 설정만 보낸다

#### Scenario: 다른 브라우저에서 삭제

- **WHEN** 동기화가 끝난 뒤 서버에서 표 설정을 지우고 다시 로그인한다
- **THEN** 사본에서도 표 설정을 지운다

#### Scenario: 로그인 직전 선택

- **WHEN** 로그인 화면에서 서버와 다른 언어를 선택한다
- **THEN** 방금 고른 언어가 우선한다

### Requirement: 다른 계정의 사본을 보호한다

웹은 서버의 사용자와 현재 계정이 다르면 응답을 무시하고 공용 설정의 소유자가 바뀐 이전 탭에서는 변경 전송을 멈춰야 한다(SHALL).

#### Scenario: 서로 다른 계정의 탭

- **GIVEN** 다른 탭이 두 번째 사용자의 사본을 저장한다
- **WHEN** 첫 번째 탭에서 테마를 바꾸고 전송을 시도한다
- **THEN** 두 번째 사용자의 공용 테마를 덮지 않고 PATCH를 보내지 않는다

### Requirement: 미전송 변경은 서버가 그대로일 때 재시도한다

웹은 서버에 닿지 않으면 사본을 쓰고 다음 동기화 때 미전송 변경 전의 값과 서버 값이 같을 때만 그 변경을 다시 보내야 한다(SHALL).

#### Scenario: 서버가 거절한 두 항목

- **GIVEN** 테마와 밀도 변경이 409로 실패했고 다른 브라우저가 테마만 바꿨다
- **WHEN** 다시 로그인한다
- **THEN** 서버의 새 테마를 따르고 밀도만 다시 보낸다

#### Scenario: 조회 실패

- **WHEN** 서버가 503을 돌려준다
- **THEN** 브라우저에 저장된 테마를 유지한다

### Requirement: 전송할 수 있는 변경만 묶어 보낸다

웹은 이름이나 값의 개별 상한을 넘은 항목을 건너뛰고 여러 항목의 전송이 `preferences_too_large`로 실패하면 이름별로 나누어 보내야 한다(SHALL).

#### Scenario: 서랍 폭과 설명 표시의 소유자를 구분한다

- **WHEN** 로그인한 사용자가 도우미, 알림 센터, 작업 상세의 폭을 바꾸거나 설명 표시를 전환한다
- **THEN** 브라우저의 사용자별 키에서 사용자 접두어를 뗀 `sheet.assistant`, `sheet.center`, `sheet.task`를 동기화한다. 폭을 초기화하면 해당 값만 지운다
- **AND** `guides`는 공용 사본이지만 다른 사용자의 값이 넘어가지 않게 소유자를 확인한다. 화면 안내와 사용자 메뉴가 같은 변경을 구독한다

#### Scenario: 큰 항목 하나와 테마

- **WHEN** 두 항목의 전송이 400 `preferences_too_large`로 실패하고 개별 전송에서 테마만 성공한다
- **THEN** 다음 전송에는 실패한 항목만 남는다

#### Scenario: 단일 값 초과

- **WHEN** 값 하나가 16 KiB를 넘는다
- **THEN** 그 값은 사본에 남기고 나머지 변경을 보낸다

### Requirement: 전송 시점을 제한한다

웹은 일반 변경을 마지막 변경 후 1초 동안 모아 순서대로 보내고 로그아웃할 때는 전송을 최대 1초만 기다려야 한다(SHALL).

#### Scenario: 화면을 떠남

- **WHEN** 문서가 `hidden` 상태가 된다
- **THEN** 타이머를 취소하고 `keepalive`로 즉시 보내기를 시도한다

#### Scenario: 서버 응답 지연

- **WHEN** 화면 설정 조회나 쓰기 응답이 늦어진다
- **THEN** 조회에 2초, 각 쓰기에 5초의 시간 제한을 둔다

#### Scenario: 보내는 동안 같은 항목을 다시 수정한다

- **WHEN** 단독 전송이 성공했으나 현재 사본이 방금 보낸 값과 다르다
- **THEN** 미전송 표시를 지우지 않고 방금 보낸 값을 다음 동기화에서 비교할 기준으로 삼는다

#### Scenario: 숨김 전송과 기존 전송이 겹친다

- **WHEN** 전송이 끝나기 전에 다른 요청이 시작되거나 이미 진행 중인 요청이 있을 때 보낸다
- **THEN** 응답이 성공해도 반영 순서를 정하지 않고 미전송 표시를 남겨 다시 전송하도록 예약한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 본인 세션으로만 화면 설정을 다룬다 | `crates/orbivisor-api/src/user_prefs.rs::session_only` `crates/orbivisor-api/src/user_prefs.rs::get_preferences` `crates/orbivisor-api/src/user_prefs.rs::update_preferences` | `crates/orbivisor-api/tests/user_prefs.rs::tokens_and_strangers_are_refused` `crates/orbivisor-api/tests/user_prefs.rs::each_user_keeps_their_own_preferences` | 시험 |
| 쓰기는 기능이 보급된 뒤 사용자별로 제한한다 | `crates/orbivisor-api/src/user_prefs.rs::update_preferences` | `crates/orbivisor-api/tests/user_prefs.rs::limits_and_mixed_versions` `crates/orbivisor-api/tests/user_prefs.rs::writes_are_limited_per_user` | 시험 |
| 지정한 항목만 바꾼다 | `crates/orbivisor-api/src/user_prefs.rs::update_preferences` `crates/orbivisor-types/src/user_prefs.rs::apply` | `crates/orbivisor-types/src/user_prefs.rs::apply_changes_only_the_named_values` `crates/orbivisor-api/tests/user_prefs.rs::each_user_keeps_their_own_preferences` | 시험 |
| 크기는 UTF-8 바이트로 잰다 | `crates/orbivisor-types/src/user_prefs.rs::apply` `crates/orbivisor-types/src/user_prefs.rs::bytes` `crates/orbivisor-api/src/user_prefs.rs::update_preferences` | `crates/orbivisor-types/src/user_prefs.rs::apply_checks_names_and_sizes` `crates/orbivisor-api/tests/user_prefs.rs::limits_and_mixed_versions` | 시험 |
| 같은 값은 다시 쓰지 않는다 | `crates/orbivisor-api/src/user_prefs.rs::update_preferences` | `crates/orbivisor-api/tests/user_prefs.rs::an_unchanged_patch_is_not_written` | 시험 |
| 동시 변경은 최신 값과 다시 합친다 | `crates/orbivisor-api/src/user_prefs.rs::update_preferences` | — | 코드 |
| 감사 기록에서 화면 설정을 제외한다 | `crates/orbivisor-api/src/audit.rs::quiet_route` `crates/orbivisor-api/src/audit.rs::layer` | `crates/orbivisor-api/tests/user_prefs.rs::preferences_are_not_audited` | 시험 |
| 사용자 삭제 뒤 설정을 정리한다 | `crates/orbivisor-api/src/users.rs::delete_user` `crates/orbivisor-api/src/user_prefs.rs::delete_of` `crates/orbivisor-api/src/user_prefs.rs::drop_ownerless` `crates/orbivisor-api/src/janitor.rs::tick` | `crates/orbivisor-api/tests/user_prefs.rs::each_user_keeps_their_own_preferences` | 시험 |
| 처음 동기화할 때만 기존 사본을 가져온다 | `web/src/auth/AuthProvider.tsx::loadMe` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::merge` | `web/src/lib/prefsSync.test.ts` | 시험 |
| 다른 계정의 사본을 보호한다 | `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::send` | `web/src/lib/prefsSync.test.ts` | 시험 |
| 미전송 변경은 서버가 그대로일 때 재시도한다 | `web/src/lib/prefsSync.ts::fetchPrefs` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::merge` `web/src/lib/prefsSync.ts::settle` | `web/src/lib/prefsSync.test.ts` | 시험 |
| 전송할 수 있는 변경만 묶어 보낸다 | `web/src/lib/prefsSync.ts::send` `web/src/lib/prefsSync.ts::fits` `web/src/lib/prefsSync.ts::flushPrefs` `web/src/lib/prefsSync.ts::settle` `web/src/components/ResizableSheet.tsx::ResizableSheetContent` `web/src/components/ResizableSheet.tsx::Edge` `web/src/lib/guides.ts::useGuides` `web/src/lib/prefsSync.ts` | `web/src/lib/prefsSync.test.ts` `web/src/components/ResizableSheet.test.tsx` `web/src/lib/guides.test.tsx` | 시험 |
| 전송 시점을 제한한다 | `web/src/lib/prefsSync.ts::schedule` `web/src/lib/prefsSync.ts::flushPrefs` `web/src/lib/prefsSync.ts::send` `web/src/lib/prefsSync.ts::fetchPrefs` `web/src/auth/AuthProvider.tsx::logout` `web/src/lib/prefsSync.ts::settle` | — | 코드 |

## 확인 메모

- **1100a375 대조** — 서랍 폭과 설명 표시의 저장 키 및 동기화 조건을 대조했다. 서랍을 다른 장치에서 다시 여는 과정은 확인하지 않았다.

- **계보** — 계획 161로 브라우저의 화면 설정을 사용자별 클러스터 리소스와 동기화한다.
- **문서와 코드의 차이** — 안내서의 ‘내 화면 설정’에서 추가 차이를 찾지 못했다.
- **시험이 없는 시나리오** — 빈 설정 삭제, 삭제와 쓰기 경합은 코드로 확인했다.
- **다루지 않는 것** — 로그인과 세션 만료는 `login-sessions`, 테마 적용은 `web-shell`, 홈 배치 형식은 `home-dashboard`, 저장한 보기는 `data-table`이 다룬다.
- **남은 의문** — 실제 두 브라우저에서 동시에 편집할 때의 전송 순서는 재현하지 않았다.
