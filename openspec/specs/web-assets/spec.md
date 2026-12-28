# web-assets

> 기준 main `6f633c4b` (2026-12-24) · 도메인 web · 계보 계획 8, 14, 43 · 안내서 `docs/guide/access.md#웹-ui`

## Purpose

orbivisord가 바이너리에 넣은 웹 UI 빌드 결과를 API와 같은 주소에서 브라우저에 내준다. 따로 웹 서버를 두지 않고 노드 주소로 화면을 여는
운영자가 쓰며, 이 스펙은 어떤 경로에 무엇을 주는지, 브라우저가 무엇을 얼마나 캐시하는지, 어떤 보안 헤더가 붙는지를 정한다.
모든 요구사항은 설정 `[web] enabled`가 `true`(기본)인 노드의 동작이다.

## Requirements

### Requirement: 화면 주소에는 `index.html`을 준다

orbivisord는 `/api`와 `/assets/` 아래가 아닌 경로의 읽기 요청에 그 경로의 빌드 결과 파일이 있으면 그 파일을, 없으면 `index.html`을 줘야 한다(SHALL).

#### Scenario: 첫 화면

- **WHEN** `GET /`를 부른다
- **THEN** 200이고 본문은 `index.html`이며 `Content-Type`은 `text/html; charset=utf-8`이다

#### Scenario: 화면 주소를 새로 고친다

- **WHEN** 빌드 결과에 없는 화면 주소 `GET /vms/web-01`을 부른다
- **THEN** 200이고 본문과 `ETag`가 `/`의 것과 같다(어느 화면인지는 브라우저가 주소로 고른다)

#### Scenario: 쿼리가 붙은 화면 주소

- **WHEN** `GET /?map=1`을 부른다
- **THEN** 쿼리를 보지 않고 `/`와 같은 답을 준다

#### Scenario: `/assets/` 밖에 있는 파일

- **GIVEN** 빌드 결과에 `favicon.svg`가 있다
- **WHEN** `GET /favicon.svg`를 부른다
- **THEN** `index.html`이 아니라 그 파일을 준다

#### Scenario: `/assets/` 밖의 없는 파일

- **WHEN** 빌드 결과에 없는 `GET /robots.txt`를 부른다
- **THEN** 404가 아니라 200과 `index.html`이다

#### Scenario: 끝에 빗금이 없는 `/assets`

- **WHEN** `GET /assets`를 부른다
- **THEN** `/assets/` 아래가 아니라 화면 주소로 보아 200과 `index.html`이다

### Requirement: 없는 빌드 결과는 `index.html`로 대신하지 않는다

orbivisord는 `/assets/` 아래의 읽기 요청에 맞는 파일이 없으면 `index.html` 대신 404로 답해야 한다(SHALL).

#### Scenario: 이 빌드에 없는 스크립트

- **WHEN** 다른 판의 화면이 가리키던 `GET /assets/gone-000.js`를 부른다
- **THEN** 404이고 본문은 비어 있다

#### Scenario: 이 빌드에 있는 스크립트

- **WHEN** 빌드 결과에 있는 `GET /assets/app-1a2b3c.js`를 부른다
- **THEN** 200이고 그 파일이며 `Content-Type`은 `text/javascript`다

### Requirement: 웹 UI가 켜진 노드는 없는 API에 API 오류로 답한다

웹 UI를 여는 orbivisord는 `/api`이거나 `/api/`로 시작하는 경로가 API에 없으면 메서드와 관계없이 404 `not_found`인 JSON 오류로 답해야 한다(SHALL).

#### Scenario: 없는 API

- **WHEN** `GET /api/v1/nope`를 부른다
- **THEN** 404이고 `Content-Type`은 `application/json`, `code`는 `not_found`, `message`는 `no API at /api/v1/nope`다

#### Scenario: 없는 API에 쓴다

- **WHEN** `POST /api/v2/x`를 부른다
- **THEN** 405가 아니라 같은 꼴의 404 `not_found`다

#### Scenario: 끝에 빗금이 없는 `/api`

- **WHEN** `GET /api`를 부른다
- **THEN** 404 `not_found`인 JSON이다

#### Scenario: 이름만 비슷한 경로

- **WHEN** `GET /apix`를 부른다
- **THEN** 화면 주소로 보고 `index.html`을 준다

#### Scenario: 웹 UI가 들지 않은 빌드

- **GIVEN** 웹 UI가 들지 않은 빌드다
- **WHEN** `GET /api/v1/nope`를 부른다
- **THEN** 안내 HTML이 아니라 같은 JSON 오류다

### Requirement: 웹 경로는 읽기만 받는다

orbivisord는 `/api` 아래가 아닌 경로의 요청이 `GET`이나 `HEAD`가 아니면 405와 `Allow: GET, HEAD`로 답해야 한다(SHALL).

#### Scenario: 화면 주소에 쓴다

- **WHEN** `POST /vms`를 부른다
- **THEN** 405이고 `Allow`는 `GET, HEAD`다

#### Scenario: 파일이 있는 경로에 쓴다

- **WHEN** 빌드 결과에 있는 `/assets/app-1a2b3c.js`에 `PUT`을 보낸다
- **THEN** 파일을 찾지 않고 405다

#### Scenario: HEAD

- **WHEN** `HEAD /`를 부른다
- **THEN** 200이고 본문은 비어 있으며 `GET /`와 같은 `ETag`, `Cache-Control: no-cache`, 보안 헤더가 붙는다
- **AND** `If-None-Match`가 그 `ETag`와 맞으면 `HEAD`도 304다

### Requirement: 이름에 해시가 든 빌드 결과만 오래 캐시하게 한다

orbivisord는 `/assets/` 아래의 파일에는 `Cache-Control: public, max-age=31536000, immutable`을, 그 밖의 파일에는 `Cache-Control: no-cache`를 붙여야 한다(SHALL).

#### Scenario: 스크립트

- **WHEN** `GET /assets/app-1a2b3c.js`를 부른다
- **THEN** `Cache-Control`은 `public, max-age=31536000, immutable`이다(1년 동안 다시 묻지 않는다)

#### Scenario: 첫 화면과 화면 주소

- **WHEN** `GET /`나 `GET /vms/web-01`을 부른다
- **THEN** `Cache-Control`은 `no-cache`다(쓰기 전에 매번 다시 확인한다)

#### Scenario: 파일이 아닌 답

- **WHEN** 없는 `/assets/` 파일의 404, 웹 UI가 들지 않은 빌드의 안내, 웹 경로의 405 가운데 하나를 받는다
- **THEN** `Cache-Control`도 `ETag`도 붙지 않는다

### Requirement: 바뀌지 않은 파일은 본문 없이 304로 답한다

orbivisord는 파일을 주는 답마다 파일 내용의 SHA-256을 16진수로 적은 강한 `ETag`를 붙이고 요청의 `If-None-Match`가 그 값과 맞으면 본문 없이 304로 답해야 한다(SHALL).

#### Scenario: ETag의 값

- **WHEN** `GET /`를 부른다
- **THEN** `ETag`는 `index.html` 내용의 SHA-256 16진수를 큰따옴표로 감싼 값이다
- **AND** 내용이 다른 `/assets/app-1a2b3c.js`의 `ETag`와 다르다

#### Scenario: 바뀌지 않았다

- **GIVEN** 브라우저가 `index.html`의 `ETag`를 가지고 있다
- **WHEN** 그 값을 `If-None-Match`에 담아 `GET /`나 `GET /vms/web-01`을 부른다
- **THEN** 304이고 본문은 비어 있다
- **AND** 200일 때와 같은 `ETag`, `Cache-Control: no-cache`, 보안 헤더가 붙는다

#### Scenario: 바뀌지 않은 스크립트

- **WHEN** `/assets/app-1a2b3c.js`의 `ETag`를 `If-None-Match`에 담아 그 파일을 다시 부른다
- **THEN** 304이고 `Cache-Control`은 200일 때와 같은 `public, max-age=31536000, immutable`이다

#### Scenario: 목록, 별표, 약한 ETag

- **WHEN** `If-None-Match`가 `"other", <ETag>`이거나 `*`이거나 `W/<ETag>`다
- **THEN** 셋 모두 304다
- **AND** `If-None-Match` 헤더가 여러 줄이면 어느 한 줄만 맞아도 304다

#### Scenario: 바뀌었다

- **WHEN** `If-None-Match: "other"`로 `GET /`를 부른다
- **THEN** 200이고 본문과 지금의 `ETag`를 준다

#### Scenario: 없는 빌드 결과

- **WHEN** `If-None-Match: *`로 없는 `GET /assets/gone-000.js`를 부른다
- **THEN** 304가 아니라 404다

### Requirement: 웹 파일의 답에는 보안 헤더 셋을 붙인다

orbivisord는 웹 파일, 304, 없는 `/assets/` 파일의 404, 웹 UI가 들지 않은 빌드의 안내에 `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`를 붙여야 한다(SHALL).

#### Scenario: 헤더의 값

- **WHEN** `GET /`를 부른다
- **THEN** `Content-Security-Policy`는 `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'`다
- **AND** `X-Content-Type-Options`는 `nosniff`, `Referrer-Policy`는 `no-referrer`다

#### Scenario: 304

- **WHEN** 바뀌지 않은 `index.html`을 `If-None-Match`로 다시 확인한다
- **THEN** 304에도 같은 세 헤더가 붙는다

#### Scenario: 없는 빌드 결과

- **WHEN** 없는 `GET /assets/gone-000.js`를 부른다
- **THEN** 404에도 같은 세 헤더가 붙는다

### Requirement: 웹 UI가 들지 않은 빌드는 빌드하는 법을 안내한다

orbivisord는 `index.html`을 찾지 못하면(`web-ui` 기능 없이 빌드했거나 디버그 빌드가 `web/dist`를 찾지 못한 때) 화면 주소에 404와 짧은 HTML 안내로 답해야 한다(SHALL).

#### Scenario: `web-ui` 없이 빌드했다

- **GIVEN** `web-ui` 기능 없이 빌드한 orbivisord다
- **WHEN** `GET /vms`를 부른다
- **THEN** 404이고 HTML에 `This orbivisord was built without the web UI`가 있다
- **AND** 빌드 명령 `pnpm -C web build`와 `web-ui` 기능, API의 위치 `/api/v1`을 적는다

#### Scenario: 빌드 결과를 찾는다

- **GIVEN** 웹 UI가 들지 않은 빌드다
- **WHEN** `GET /assets/app-1a2b3c.js`를 부른다
- **THEN** 안내가 아니라 본문이 빈 404다

### Requirement: 웹 파일은 로그인 없이 준다

orbivisord는 웹 파일과 없는 API의 404에 세션이나 API 토큰을 요구하지 않아야 한다(SHALL).

#### Scenario: 로그인하기 전의 브라우저

- **GIVEN** 세션 쿠키가 없는 브라우저다
- **WHEN** `GET /login`과 그 화면의 `/assets/` 파일을 부른다
- **THEN** 401 없이 `index.html`과 파일을 준다

#### Scenario: 로그인하지 않고 없는 API를 부른다

- **WHEN** 인증 정보 없이 `GET /api/v1/nope`를 부른다
- **THEN** 401이 아니라 404 `not_found`다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 화면 주소에는 `index.html`을 준다 | `crates/orbivisord/src/web.rs::serve` `crates/orbivisord/src/web.rs::file_response` | `crates/orbivisord/src/web.rs::serves_files_and_falls_back_to_index_for_screens` `crates/orbivisord/src/web.rs::etag_revalidation_answers_not_modified` | 시험 |
| 없는 빌드 결과는 `index.html`로 대신하지 않는다 | `crates/orbivisord/src/web.rs::serve` `crates/orbivisord/src/web.rs::ASSETS` | `crates/orbivisord/src/web.rs::serves_files_and_falls_back_to_index_for_screens` | 시험 |
| 웹 UI가 켜진 노드는 없는 API에 API 오류로 답한다 | `crates/orbivisord/src/web.rs::reject` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisord/src/web.rs::api_paths_and_writes_are_not_served_as_the_ui` `crates/orbivisord/src/web.rs::without_a_built_ui_explains_the_build` | 시험 |
| 웹 경로는 읽기만 받는다 | `crates/orbivisord/src/web.rs::reject` | `crates/orbivisord/src/web.rs::api_paths_and_writes_are_not_served_as_the_ui` | 시험 |
| 이름에 해시가 든 빌드 결과만 오래 캐시하게 한다 | `crates/orbivisord/src/web.rs::file_response` `crates/orbivisord/src/web.rs::ASSETS` | `crates/orbivisord/src/web.rs::serves_files_and_falls_back_to_index_for_screens` | 시험 |
| 바뀌지 않은 파일은 본문 없이 304로 답한다 | `crates/orbivisord/src/web.rs::file_response` `crates/orbivisord/src/web.rs::matches` | `crates/orbivisord/src/web.rs::etag_revalidation_answers_not_modified` | 시험 |
| 웹 파일의 답에는 보안 헤더 셋을 붙인다 | `crates/orbivisord/src/web.rs::CSP` `crates/orbivisord/src/web.rs::secure` `crates/orbivisord/src/web.rs::serve` | `crates/orbivisord/src/web.rs::serves_files_and_falls_back_to_index_for_screens` `crates/orbivisord/src/web.rs::etag_revalidation_answers_not_modified` | 시험 (실기 미확인) |
| 웹 UI가 들지 않은 빌드는 빌드하는 법을 안내한다 | `crates/orbivisord/src/web.rs::not_built` `crates/orbivisord/src/web.rs::router` `crates/orbivisord/src/web.rs::Dist` | `crates/orbivisord/src/web.rs::without_a_built_ui_explains_the_build` `crates/orbivisord/tests/cluster.rs::the_built_in_web_ui_can_be_turned_off` | 시험 |
| 웹 파일은 로그인 없이 준다 | `crates/orbivisord/src/web.rs::serve` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-api/src/lib.rs::router` | — | 코드 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-10-23-web-ui-design.md` §3·§6과 계획 8이 웹 UI를 바이너리에 넣어 API와 같은 출처에서 주는 길, 캐시, 보안 헤더를
    만들었다. 없는 `/assets/` 파일의 404는 계획 8의 "설계 결정"이, 405의 `Allow`와 HTML의 `charset`은 같은 계획의 Task 3 리뷰가 더했다.
  - 설계 `docs/superpowers/specs/2026-10-28-web-cleanup-design.md` §3과 계획 14가 `ETag`와 304를 더했다.
  - 웹 UI가 들지 않은 빌드의 영어 안내는 계획 8부터 있었고, 설계 `docs/superpowers/specs/2026-11-10-rename-orbivisor-design.md` §3.8과 계획 43은 그 안의 제품
    이름과 데몬 이름을 바꿨다.
  - `docs/architecture.md` 7.7절의 "빌드와 내장"·"응답"이 지금 동작을 요약한다. `ETag`는 `assets/` 밖의 파일에만 붙는 것처럼 읽히지만 모든 파일에 붙는다.
    웹 파일을 압축하거나 일부만(`Range`) 보내거나 `Last-Modified`를 붙이는 코드는 없고, 압축한다고 적은 문서도 없다.
- **실기 확인**: 계획 8의 "알고 받아들인 동작"이 같은 출처의 `wss:`(실시간 연결과 콘솔)가 `connect-src 'self'`에 드는지는 Chromium으로만 확인했다고 적었다. 뒤의
  계획과 안내서에서 다른 브라우저로 확인한 기록을 찾지 못해 보안 헤더 요구사항에 `(실기 미확인)`을 붙였다. 헤더가 붙는 것과 값은 시험과 코드로 확인했다.
- **문서와 코드의 차이**:
  - 설계 2026-10-23 §3 — `/api/` 밖의 경로는 파일이 없으면 `index.html`이다 — `/assets/` 아래의 없는 파일은 404다.
  - 같은 절, 계획 8 Task 3("모든 UI 응답") — 보안 헤더를 비 API 응답에 붙인다 — 웹 경로의 405에는 붙지 않는다. (웹 라우터가 내는 없는
    API의 404에도 없지만, 문서가 비 API 응답만 말하므로 차이가 아니다.)
  - `docs/architecture.md` 7.7절 — 웹 포털(`packaging/portal/`)이 같은 캐시 규칙을 쓴다 — `packaging/portal/nginx.conf`는 `/assets/`에 `expires max`만 두고
    `immutable`과 1년(`max-age=31536000`)을 정하지 않는다.
  - `docs/guide/cluster.md` "믿는 프록시와 허용 출처", `docs/architecture.md` 7.7절, `packaging/portal/nginx.conf`의 머리 주석 — 웹 포털을 API와 다른 호스트 이름에
    두면 그 출처를 `web_origins`에 적는다 — 이 저장소의 웹은 늘 화면을 연 출처의 `/api/v1`을 부르고 API 주소를 바꾸는 설정이 없으며, 포털의 `/api/`는 404다. 그래서
    포털 호스트의 `/api/`를 앞단이 노드로 넘기지 않으면 `web_origins`를 적어도 그 화면은 API에 닿지 못한다. 앵커 — `web/src/api/client.ts::api`,
    `web/src/api/client.ts::wsUrl`, `packaging/portal/nginx.conf`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 화면 주소에는 `index.html`을 준다: "쿼리가 붙은 화면 주소", "`/assets/` 밖에 있는 파일", "`/assets/` 밖의 없는 파일", "끝에 빗금이 없는 `/assets`".
  - 없는 빌드 결과는 `index.html`로 대신하지 않는다: 404의 빈 본문(시험은 상태만 본다).
  - 웹 UI가 켜진 노드는 없는 API에 API 오류로 답한다: `message`의 글, "이름만 비슷한 경로". 시험은 웹 라우터만 띄우므로 API 라우터와 합친 뒤에도 같은지는
    코드로 확인했다. "웹 UI가 들지 않은 빌드"는 `Content-Type`만 본다.
  - 웹 경로는 읽기만 받는다: "파일이 있는 경로에 쓴다". "HEAD"는 200과 `Content-Security-Policy`만 본다(본문을 빼는 것은 `axum`이다).
  - 이름에 해시가 든 빌드 결과만 오래 캐시하게 한다: "파일이 아닌 답", `/vms/web-01`의 200(시험은 304의 `no-cache`를 본다).
  - 바뀌지 않은 파일은 본문 없이 304로 답한다: "바뀌지 않은 스크립트", 헤더가 여러 줄인 때, "없는 빌드 결과".
  - 웹 파일의 답에는 보안 헤더 셋을 붙인다: "없는 빌드 결과", `Content-Security-Policy`의 글자 값(시험은 제품 코드의 상수와 견준다). 안내에는 시험이
    `Content-Security-Policy`만 본다.
  - 웹 UI가 들지 않은 빌드는 빌드하는 법을 안내한다: 안내에 적힌 명령·기능·API 위치, "빌드 결과를 찾는다", 디버그 빌드가 `web/dist`를 찾지 못한 때.
  - 근거가 `코드`인 "웹 파일은 로그인 없이 준다"도 일부는 시험이 지난다: `crates/orbivisord/tests/cluster.rs::the_built_in_web_ui_can_be_turned_off`가 API와 합친 데몬의 `/`를 인증
    정보 없이 불러 401이 아닌 답을 받는다.
- **다루지 않는 것**:
  - 설정 `[web] enabled = false`로 웹 UI를 끄는 것, 허용 출처의 CORS, HTTP/2, API 인증서 — `api-availability`
  - 웹 파일과 없는 API의 요청이 감사에 남지 않는 것, 경로는 있고 메서드가 없는 API 요청의 403 — `audit-recording`
  - 화면 조각을 받지 못했을 때의 안내, 없는 화면 주소의 화면, 옛 주소 넘기기 — `web-shell`
  - 로그인과 세션 쿠키 — `login-sessions`, 원격 클러스터 중계 답의 보안 헤더 — `remote-proxy`
  - 서버의 404 `no API at …`을 읽어 옛 서버로 알리는 것 — `vm-create-check`(CLI), `vm-create-wizard`, `flow-observe`, `usage-reports`
  - 따로 띄우는 웹 포털(`packaging/portal/`) — 지도에 주인이 없다(대장 `Q-28`)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 웹 UI를 끈 노드는 없는 API에 JSON 오류로 답하지 않는다. 지금 동작 — `no API at …`을 만드는 곳은 웹 라우터뿐이라 `[web] enabled = false`면 라우터의 기본 답인
    본문 없는 404가 나간다. 웹은 이것을 `HTTP 404`로 읽는다. VM 만들기의 미리 확인과 흐름 화면은 노드 목록에서 옛 노드를 먼저 가리므로 노드를 읽을 권한이 없는
    사용자에게만(흐름 화면은 목록 읽기가 실패한 때도), 기능을 먼저 보지 않는 흐름 제안 상세(`/flow-suggestions/:name`)는 누구에게나 "옛 서버"가 아닌 오류로 보인다. 사용량 화면, 전체 클러스터, `vm create --dry-run`은 본문 없는 404도 옛 서버로
    읽어 영향이 없다. 의심하는 까닭 — 웹이 `no API at`으로 옛 서버를 가리고, 웹 UI를 끄는 설정은 API를 그대로 여는 것이라고 한다. 포털을 쓰는 클러스터를 한 노드씩 올리는
    동안 만날 수 있다. 앵커 — `crates/orbivisord/src/member.rs::start_inner`, `crates/orbivisord/src/web.rs::reject`, `web/src/composer/useServerCheck.ts::noRoute`,
    `web/src/flows/api.ts::isOldServer`, `web/src/flows/SuggestionPage.tsx::SuggestionPage`, `web/src/api/client.ts::toApiError`.
  - 결함 의심: 빗금 둘로 시작하는 `//api/…`는 API 오류가 아니라 화면을 받는다. 지금 동작 — API 라우터에 맞지 않아 웹 라우터로 오고, `reject`는 받은 경로 그대로 `/api/`로 시작하는지
    보아 지나치며, `serve`가 앞의 빗금을 모두 떼어 화면 주소로 다뤄 200과 `index.html`을 준다. 의심하는 까닭 — 같은 파일이 API인지는 떼기 전의 경로로, 파일은 뗀 경로로 가린다. 설계는 API
    경로를 `index.html`로 대신하지 않는다고 한다. 끝에 빗금이 붙은 노드 주소에 `/api/v1/health`를 이어 붙인 헬스 체크는 노드의 상태와 상관없이 200을 받는다(`orbivisorctl`은 끝의
    빗금을 뗀다). 앵커 — `crates/orbivisord/src/web.rs::serve`, `crates/orbivisord/src/web.rs::reject`.
  - 의문: 웹 UI가 켜진 노드의 없는 API 404에는 CORS 헤더가 붙지 않는다. 지금 동작 — CORS 층은 API 라우터에만 걸리고 웹 라우터는 그 뒤에 합쳐져, 허용 출처(`web_origins`)에서 없는
    API를 부르면 preflight도 404다. 이 저장소의 웹은 같은 출처만 부르므로 해당하지 않고, 노드 주소를 직접 부르는 다른 웹 앱만 만난다. 묻는 까닭 — 라우터의 주석은 허용
    출처를 라우트를 찾기 전에 본다고 하고, 웹 UI를 끄면 같은 404에 CORS 헤더가 붙는다. 앵커 — `crates/orbivisor-api/src/lib.rs::router`, `crates/orbivisor-api/src/proxy.rs::layer`,
    `crates/orbivisord/src/member.rs::start_inner`.
  - 의문: 노드의 판이 섞인 동안 앞단이 요청을 여러 노드로 나누면 화면이 열리지 않을 수 있다. 지금 동작 — 노드는 자기 바이너리에 든 파일만 주므로 한 판의 `index.html`이 가리키는
    `/assets/` 파일을 다른 판의 노드에 물으면 404다. 첫 스크립트가 404면 새 버전 안내를 그릴 코드도 받지 못한다. 묻는 까닭 — `docs/guide/cluster.md`는 고정 연결이 필요 없다고 하고
    HAProxy 예는 `balance leastconn`인데, 업그레이드 중의 웹 파일을 말한 글을 찾지 못했다. 앵커 — `crates/orbivisord/src/web.rs::serve`,
    `web/src/layout/RouteError.tsx::isChunkError`.
- **확인하지 못한 것**: `rust-embed`와 `mime_guess`의 원본을 읽지 못했다. 그래서 배포(릴리스) 빌드에서 `web/dist`가 없으면 컴파일이 실패하는지, 디버그 빌드가 파일을 실행 중에 디스크에서
  읽는지는 `crates/orbivisord/src/web.rs::Dist`의 `allow_missing` 조건과 `crates/orbivisord/build.rs`가 넘기는 경로까지만 확인했다. `ETag`가 내용의 SHA-256이라는 것은
  `sha256_hash()`의 이름에 기대고(시험도 같은 함수의 값과 견준다), 파일 종류(`Content-Type`)는 시험이 본 둘만 적었다.
