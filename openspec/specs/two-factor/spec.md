# two-factor

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 62, 193 · 안내서 `docs/guide/folders.md#2단계-인증`

## Purpose

2단계 인증은 비밀번호(로컬·LDAP)가 맞은 뒤 인증 앱 코드(TOTP), 복구 코드, 패스키(WebAuthn) 가운데 하나를 더 확인해야 로그인을 끝낸다.
사용자는 자기 요소를 웹·CLI로 등록하고 빼며, 관리자는 역할이나 로그인 영역을 골라 모두에게 요구하고, 요소를 잃은 사용자를 초기화한다.

## Requirements

### Requirement: 둘째 단계가 남은 로그인은 5분짜리 대기 세션을 준다

API는 `POST /auth/login`의 비밀번호가 맞고 그 사용자에게 확인된 TOTP나 패스키가 있으면, 300초 안에 끝내야 하는 대기 세션을 쿠키로 주고 남은
단계를 응답의 `second_factor`에 담아야 한다(SHALL).

#### Scenario: 요소가 있는 사용자

- **GIVEN** 사용자 `alice`가 TOTP를 켰고 복구 코드가 남아 있다
- **WHEN** 맞는 비밀번호로 로그인한다
- **THEN** 200이고 `second_factor.methods`는 `["totp", "recovery"]`, `enroll`은 `false`, `expires_at`은 지금부터 300초 뒤의 유닉스 초다
- **AND** `GET /auth/whoami`는 401 `second_factor_required`다

#### Scenario: 요소가 없고 정책도 요구하지 않는다

- **WHEN** 그런 사용자가 로그인한다
- **THEN** 응답에 `second_factor`가 없고 쿠키는 바로 정식 세션이다

#### Scenario: 확인하지 않은 TOTP만 있다

- **GIVEN** TOTP 등록을 시작했지만 첫 코드로 확인하지 않았다
- **WHEN** 로그인한다
- **THEN** 요소가 없는 것으로 보아 `second_factor`가 없다

#### Scenario: 5분이 지났다

- **WHEN** 대기 세션을 만든 지 300초가 지난 뒤 둘째 단계를 보낸다
- **THEN** 401 `unauthorized`이고 비밀번호부터 다시 해야 한다

#### Scenario: LDAP 사용자

- **GIVEN** LDAP 영역 `corp`의 사용자 `alice@corp`가 TOTP를 켰다
- **WHEN** 영역 `corp`로 로그인해 디렉터리가 비밀번호를 받는다
- **THEN** 로컬 사용자와 같이 200과 대기 세션이고 `second_factor.methods`에 `totp`가 있다

### Requirement: 안내에는 그 접속에서 쓸 수 있는 방법만 담는다

API는 `second_factor.methods`에 확인된 TOTP가 있으면 `totp`, 남은 복구 코드가 있으면 `recovery`, 이 접속의 RP ID로 등록한 패스키가 있으면
`webauthn`만 담아야 한다(SHALL).

#### Scenario: 도메인 이름으로 접속한 패스키 사용자

- **GIVEN** 정책에 `rp_id`가 없고, RP ID `localhost`로 등록한 패스키와 복구 코드가 있다
- **WHEN** 호스트 `localhost`로 로그인한다
- **THEN** `methods`는 `["recovery", "webauthn"]`이고 `second_factor.webauthn`에 `challenge`, `rpId`, `allowCredentials`, `timeout` 120000,
  `userVerification` `preferred`가 있다

#### Scenario: IP 주소로 접속한 패스키 사용자

- **GIVEN** 정책에 `rp_id`가 없다
- **WHEN** 같은 사용자가 IP 주소로 로그인한다
- **THEN** `methods`는 `["recovery"]`이고 `webauthn` 칸이 없다

#### Scenario: 쓸 수 있는 방법이 하나도 없다

- **GIVEN** 정책에 `rp_id`가 없고, 패스키만 있으며 복구 코드를 모두 썼다
- **WHEN** 패스키의 RP ID가 아닌 호스트로 로그인한다
- **THEN** 200이고 `methods`는 `[]`, `enroll`은 `false`다(그 접속으로는 로그인을 끝낼 수 없다)

### Requirement: 대기 세션은 둘째 단계와 강제 등록에만 쓴다

API는 대기 세션으로 온 요청을 둘째 단계와 강제 등록 경로, 인증 없이 받는 경로 말고는 401 `second_factor_required`로 거절해야 한다(SHALL).

#### Scenario: 다른 모든 경로

- **GIVEN** 요소가 있는 관리자가 비밀번호만 맞힌 대기 세션을 가졌다
- **WHEN** OpenAPI 문서의 경로 가운데 인증이 필요한 것을 하나씩 부른다
- **THEN** 모두 401 `second_factor_required`다(`GET /auth/2fa`와 요소를 더하고 빼는 경로도 같다)

#### Scenario: 토큰 만들기

- **WHEN** 대기 세션으로 `POST /tokens`를 부른다
- **THEN** 401이다(비밀번호만으로는 API 토큰을 만들지 못한다)

### Requirement: 둘째 단계를 통과하면 같은 쿠키가 정식 세션이 된다

API는 `POST /auth/login/second-factor`로 `totp`, `recovery`, `webauthn` 가운데 꼭 하나를 받아, 맞으면 그 대기 세션을 정식 세션으로 바꾸고
200으로 사용자를 답하며 틀리면 401 `invalid_second_factor`로 거절해야 한다(SHALL).

#### Scenario: 맞는 코드

- **WHEN** 대기 세션으로 맞는 `{"totp": "<코드>"}`를 보낸다
- **THEN** 200이고 본문의 `two_factor`는 `true`다
- **AND** 같은 쿠키로 `GET /auth/whoami`가 200이고, 세션의 수명은 이때부터 12시간이다

#### Scenario: 로그인 때는 둘째 단계 뒤에 적는다

- **WHEN** 비밀번호만 맞히고 둘째 단계를 하지 않았다
- **THEN** 사용자의 `last_login_at`은 바뀌지 않는다

#### Scenario: 둘을 함께 보낸다

- **WHEN** `recovery`와 `totp`를 함께 보내거나 아무것도 보내지 않는다
- **THEN** 400 `invalid_request`이고 복구 코드는 없어지지 않는다

#### Scenario: 이미 끝난 세션과 토큰

- **WHEN** 정식 세션으로 부른다
- **THEN** 409 `already_signed_in`이다
- **AND** API 토큰으로 부르면 401 `unauthorized`다

#### Scenario: 비밀번호도 바꿔야 하는 사용자

- **GIVEN** 요소가 있는 로컬 사용자의 비밀번호를 관리자가 다시 정해 다음 로그인에 바꾸게 했다
- **WHEN** 그 비밀번호로 로그인해 둘째 단계를 마친다
- **THEN** 둘째 단계는 비밀번호를 바꾸기 전에도 200이고, 정식 세션이 된 뒤의 `GET /auth/2fa`는 403 `password_change_required`다

### Requirement: TOTP 코드는 앞뒤 한 칸까지 받고 쓴 칸은 다시 받지 않는다

API는 TOTP(SHA-1, 6자리, 30초 칸)의 코드가 지금 칸이나 앞뒤 한 칸의 것이고 마지막으로 받은 칸보다 뒤일 때만 받고, 받은 칸을 클러스터 전체에서
하나의 요청만 쓰게 해야 한다(SHALL).

#### Scenario: 시계가 어긋났다

- **WHEN** 지금 칸보다 한 칸 앞이나 뒤의 코드를 보낸다
- **THEN** 받는다. 두 칸 떨어진 코드는 받지 않는다
- **AND** 코드 사이의 공백은 무시하고, 숫자 6자리가 아니면 틀린 것이다

#### Scenario: 등록 확인에 쓴 코드

- **WHEN** TOTP를 켤 때 낸 코드로 곧바로 둘째 단계를 한다
- **THEN** 401 `invalid_second_factor`다

#### Scenario: 두 노드에 같은 코드를 동시에 낸다

- **WHEN** 서로 다른 대기 세션 둘이 두 노드에 같은 코드를 동시에 보낸다
- **THEN** 하나는 200, 다른 하나는 401이다

### Requirement: 복구 코드는 한 번만 쓴다

API는 받은 복구 코드가 남은 것과 맞으면 그 코드를 지우고 통과시켜야 한다(SHALL).

#### Scenario: 대소문자와 구분 기호

- **WHEN** 복구 코드를 대문자로, `-` 대신 공백을 넣어 보낸다
- **THEN** 200이다

#### Scenario: 쓴 코드를 다시 쓴다

- **WHEN** 이미 쓴 코드로 다른 로그인의 둘째 단계를 한다
- **THEN** 401 `invalid_second_factor`다

### Requirement: 패스키 응답은 로그인마다 새 챌린지로 확인한다

API는 패스키 응답의 종류, 챌린지, 출처, RP ID 해시, 사용자 있음 표시, 저장한 공개 키로 확인한 서명이 모두 맞고, 저장한 서명 횟수와 보낸 횟수가 모두
0이거나 보낸 횟수가 더 클 때만 받아야 한다(SHALL).

#### Scenario: 지원하는 키

- **WHEN** ES256, EdDSA, RS256 키로 등록하고 로그인한다
- **THEN** 셋 다 통과하고, 서명이 한 바이트라도 다르면 거절한다

#### Scenario: 앞서 쓴 응답

- **WHEN** 한 로그인에서 통과한 패스키 응답을 다른 로그인에 보낸다
- **THEN** 챌린지가 달라 401 `invalid_second_factor`다

#### Scenario: 서명 횟수

- **GIVEN** 저장한 횟수가 5다
- **WHEN** 인증기가 5 이하의 횟수를 보낸다
- **THEN** 복제된 인증기로 보고 거절한다
- **AND** 저장한 값과 보낸 값이 모두 0이면 횟수를 세지 않는 인증기로 보고 받는다

#### Scenario: 다른 출처의 화면 안에서 만든 응답

- **WHEN** 응답의 `crossOrigin`이 `true`다
- **THEN** 거절한다. PIN·생체 확인(UV)은 없어도 받는다

### Requirement: 틀린 시도는 사용자마다 클러스터 전체에서 세어 막는다

API는 둘째 단계와 본인 확인 코드의 시도를 확인하기 전에 사용자마다 모든 노드를 합쳐 세고, 통과하지 못한 시도가 다섯 번에 이르면 30초부터 두 배씩
최대 15분까지 429 `too_many_attempts`로 막아야 한다(SHALL).

#### Scenario: 다섯 번 틀렸다

- **WHEN** 한 대기 세션에서 다섯 번 틀린다
- **THEN** 다섯째 답은 401 `invalid_second_factor`이고 문구에 `sign in again`이 있으며 대기 세션이 끝난다
- **AND** 같은 쿠키로 맞는 코드를 보내도 401이다

#### Scenario: 다른 노드에서 다시 한다

- **WHEN** 막힌 동안 다른 노드에서 새로 로그인해 맞는 코드를 보낸다
- **THEN** 429 `too_many_attempts`이고 `Retry-After`에 남은 초가 있다

#### Scenario: 막힘이 풀렸다

- **GIVEN** 다섯 번 틀려 30초 막혔다가 풀렸고, 마지막 시도에서 15분이 지나지 않았다
- **WHEN** 새로 로그인해 맞는 코드를 보낸다
- **THEN** 200이고 센 횟수는 0이 된다
- **AND** 맞는 코드 대신 틀린 코드를 보내면 한 번만으로 문구에 `sign in again`이 있는 401이고, 그 대기 세션이 끝나며 막히는 시간은 두 배(60초)가 된다

#### Scenario: 조용한 시간

- **WHEN** 막혀 있지 않은 채 마지막 시도에서 15분이 지났다
- **THEN** 앞의 시도를 잊고 다음 시도를 첫 번째로 센다

#### Scenario: 한 노드에서 비밀번호로 하는 본인 확인

- **GIVEN** TOTP를 켠 로컬 사용자다
- **WHEN** 한 노드, 한 주소에서 틀린 비밀번호로 `DELETE /auth/2fa/totp`를 다섯 번 부른 뒤 다시 부른다
- **THEN** 다섯 번은 403 `invalid_second_factor`이고, 여섯째는 로그인과 같은 규칙의 노드 메모리 한도로 429 `too_many_attempts`다
- **AND** 비밀번호 확인과 TOTP 등록 확인은 이 한도에만 걸리고 클러스터 전체의 횟수는 올리지 않는다

#### Scenario: 과반수가 없다

- **GIVEN** 클러스터가 과반수를 잃어, 비밀번호를 맞힌 로그인이 대기 세션을 그 노드의 메모리에만 두었다
- **WHEN** 맞는 코드로 둘째 단계를 한다
- **THEN** 시도를 셀 수 없으므로 코드를 확인하지 않고, 쓰기 제한 시간 10초가 지난 뒤 503 `cluster_no_quorum`이다
- **AND** 강제 등록의 `POST /auth/2fa/totp`도 비밀을 저장할 수 없어 503 `cluster_no_quorum`이다

#### Scenario: 기록이 계속 엇갈린다

- **WHEN** 그 사용자의 요소 기록이 계속 바뀌어 다섯 번 안에 시도를 세지 못한다
- **THEN** 코드를 확인하지 않고 409 `busy`다
- **AND** 요소를 더하거나 빼는 쓰기가 다섯 번 엇갈려도 409 `busy`다

### Requirement: 자기 상태를 비밀 없이 보여 준다

API는 `GET /auth/2fa`에 정식 세션·API 토큰과 강제 등록 중인 대기 세션을 받아, 요청한 사용자의 요소 상태를 비밀 없이 답해야 한다(SHALL).

#### Scenario: 상태의 칸

- **WHEN** TOTP를 켠 사용자가 부른다
- **THEN** 200이고 `totp`는 `true`, `totp_pending`은 `false`, `recovery_codes`는 남은 수, `passkeys`는 `id`·`name`·`rp_id`·`created_at`의 목록이다
- **AND** `required`(정책이 요구함), `enrolling`(강제 등록 중), `available`(모든 노드가 기능을 앎), `rp_id`(이 접속에서 패스키에 쓸 도메인, 없으면 빠짐)가 있다

### Requirement: TOTP는 첫 코드로 확인해야 켜진다

API는 `POST /auth/2fa/totp`로 새 비밀과 `otpauth://` URI를 한 번 주고, `POST /auth/2fa/totp/confirm`으로 그 비밀의 맞는 코드를 받은 뒤에만 TOTP를
로그인의 요소로 써야 한다(SHALL).

#### Scenario: 등록 시작

- **WHEN** `POST /auth/2fa/totp`를 부른다
- **THEN** 200이고 `secret`은 160비트 비밀의 base32, `uri`는 `otpauth://totp/Orbivisor:<사용자>`로 시작한다
- **AND** 확인 전에 다시 부르면 새 비밀로 바뀐다

#### Scenario: 틀린 첫 코드

- **WHEN** 틀린 코드로 확인한다
- **THEN** 403 `invalid_second_factor`이고 상태는 `totp` `false`, `totp_pending` `true`다

#### Scenario: 차례가 맞지 않는다

- **WHEN** 이미 켠 TOTP 위에 등록을 시작한다
- **THEN** 409 `totp_enabled`다
- **AND** 등록을 시작하지 않고 확인하면 409 `no_totp_enrollment`다

### Requirement: 복구 코드는 만들 때 한 번만 보인다

API는 남은 복구 코드가 없는 사용자가 요소를 더할 때와 `POST /auth/2fa/recovery`를 받을 때 복구 코드 10개를 새로 만들어 그 응답에서만 보이고, 다시
만들면 남은 옛 코드를 모두 버려야 한다(SHALL).

#### Scenario: 첫 요소

- **WHEN** 요소가 없던 사용자가 TOTP를 확인하거나 첫 패스키를 등록한다
- **THEN** 응답에 `xxxx-xxxx-xxxx-xxxx` 꼴의 코드 10개가 있다(TOTP는 `codes`, 패스키는 `recovery_codes`)

#### Scenario: 둘째 요소

- **GIVEN** 패스키와 남은 복구 코드가 있다
- **WHEN** TOTP를 더한다
- **THEN** `codes`는 빈 배열이고 있던 코드를 그대로 쓴다
- **AND** 복구 코드를 모두 쓴 사용자가 TOTP를 더하면 `codes`에 새 코드 10개가 있다

#### Scenario: 다시 만든다

- **WHEN** 본인 확인과 함께 `POST /auth/2fa/recovery`를 부른다
- **THEN** 200이고 새 코드 10개다. 옛 코드로 하는 본인 확인은 403이다
- **AND** 요소가 없는 사용자는 409 `no_second_factor`다

### Requirement: 요소가 있으면 본인 확인을 해야 더 넣는다

API는 이미 요소가 있는 사용자의 `POST /auth/2fa/totp/confirm`과 `POST /auth/2fa/webauthn/register/finish`에 `proof`가 없으면 400
`proof_required`로 거절해야 한다(SHALL).

#### Scenario: 확인 없이 더한다

- **GIVEN** 패스키가 있다
- **WHEN** `proof` 없이 새 앱의 맞는 코드로 TOTP를 확인하거나 패스키를 더 등록한다
- **THEN** 400 `proof_required`다

#### Scenario: 새 앱의 코드가 틀렸다

- **WHEN** 틀린 TOTP 코드와 복구 코드 `proof`를 함께 보낸다
- **THEN** 403 `invalid_second_factor`이고 복구 코드는 쓰이지 않는다

#### Scenario: 강제 등록 중에 요소가 생겼다

- **GIVEN** 강제 등록 중인 대기 세션이 있는데 그 사이 같은 사용자가 다른 세션에서 패스키를 등록했다
- **WHEN** 대기 세션으로 등록 중이던 TOTP를 맞는 코드로 확인하거나 패스키 등록을 끝낸다
- **THEN** `proof`가 있어도 409 `already_enrolled`다
- **AND** 다른 세션에서 켠 요소가 TOTP면 대기 세션의 TOTP 확인은 409 `no_totp_enrollment`다

### Requirement: 본인 확인은 코드나 로컬 비밀번호 하나로 한다

API는 본인 확인으로 `code`(TOTP 코드나 복구 코드)와 `password`(로컬 사용자의 비밀번호) 가운데 하나만 받고, 틀리면 403 `invalid_second_factor`로
거절해야 한다(SHALL).

#### Scenario: 아무것도 없거나 둘 다 있다

- **WHEN** 빈 본문이나 두 칸을 모두 채운 본문으로 복구 코드를 다시 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 외부 사용자

- **WHEN** LDAP 사용자가 `password`로 확인한다
- **THEN** 400 `invalid_request`다(코드로만 확인한다)

### Requirement: 요소 빼기는 본인 확인을 받고 정책이 요구하는 마지막 요소는 남긴다

API는 `DELETE /auth/2fa/totp`와 `DELETE /auth/2fa/webauthn/{id}`에서 본인 확인을 받은 뒤 그 요소를 지우되, 남은 요소가 없게 되면 정책이 요구하는
사용자는 409 `two_factor_required`로 거절하고 아니면 복구 코드도 함께 지워야 한다(SHALL).

#### Scenario: 마지막 요소를 뺀다

- **GIVEN** 정책이 요구하지 않는 사용자에게 요소가 하나 있다
- **WHEN** 맞는 본인 확인으로 그 요소를 뺀다
- **THEN** 204이고 `recovery_codes`는 0이며, 다음 로그인은 둘째 단계를 묻지 않는다
- **AND** 그 요소가 패스키이고 등록 중이던 TOTP가 있으면 그 비밀도 지운다

#### Scenario: 정책이 요구한다

- **GIVEN** 정책의 `roles`에 그 사용자의 역할이 있다
- **WHEN** 하나뿐인 TOTP를 끈다
- **THEN** 409 `two_factor_required`이고 TOTP는 켜진 채다

#### Scenario: 확인하지 않은 등록

- **GIVEN** 패스키가 있고 TOTP는 등록 중이다
- **WHEN** 본인 확인 없이 `DELETE /auth/2fa/totp`를 `{}`로 부른다
- **THEN** 204이고 등록 중이던 비밀을 지운다

#### Scenario: 켠 TOTP가 없다

- **GIVEN** 정책이 요구하지 않는 사용자가 TOTP를 등록하지 않았다
- **WHEN** 본인 확인 없이 `DELETE /auth/2fa/totp`를 `{}`로 부른다
- **THEN** 204이고 바뀌는 것이 없다

#### Scenario: 없는 패스키

- **WHEN** 등록하지 않은 id의 패스키를 지운다
- **THEN** 404 `not_found`다

### Requirement: 패스키 등록은 서명한 토큰으로 5분 안에 끝낸다

API는 `POST /auth/2fa/webauthn/register`에 브라우저 옵션과 그 사용자·챌린지·RP ID를 묶어 서명한 토큰을 주고,
`POST /auth/2fa/webauthn/register/finish`에서 300초 안의 자기 토큰과 맞는 응답만 201로 받으며 아니면 400 `invalid_passkey`로 거절해야 한다(SHALL).

#### Scenario: 등록 옵션

- **WHEN** 등록을 시작한다
- **THEN** 200이고 `options.attestation`은 `none`, `pubKeyCredParams`의 `alg`는 -7, -8, -257 차례이며 `excludeCredentials`에 이미 등록한 패스키가 있다

#### Scenario: 맞지 않는 응답

- **WHEN** 다른 출처에서 만든 응답이나 위조한 토큰으로 끝낸다
- **THEN** 400 `invalid_passkey`다
- **AND** 다른 사용자의 토큰, 300초가 지난 토큰, 응답과 다른 자격 id도 같다

#### Scenario: 다른 노드에서 끝낸다

- **WHEN** 등록을 시작한 노드가 아닌 노드에 끝내기를 보낸다
- **THEN** 토큰의 서명 키를 클러스터 공용 비밀(`shared_key`, 없으면 CA 개인키)에서 얻으므로 그대로 받는다

### Requirement: 패스키는 도메인 이름과 그에 맞는 출처에서만 쓴다

API는 패스키의 RP ID로 정책의 `rp_id`를, 없으면 요청한 호스트 이름을 쓰고, 응답의 출처가 요청 호스트나 설정 `web_origins`에 있으면서 호스트가 RP ID와
같거나 그 하위 도메인일 때만 받아야 한다(SHALL).

#### Scenario: IP 주소로 접속했다

- **GIVEN** 정책에 `rp_id`가 없다
- **WHEN** IP 주소로 접속해 `POST /auth/2fa/webauthn/register`를 부른다
- **THEN** 400 `webauthn_unavailable`이고 `GET /auth/2fa`에 `rp_id`가 없다

#### Scenario: 허용 출처의 웹

- **GIVEN** 정책의 `rp_id`가 `example.com`이고 `web_origins`에 `https://portal.example.com`이 있다
- **WHEN** 그 출처에서 만든 응답을 보낸다
- **THEN** 출처를 받는다. `web_origins`에 있어도 `example.com` 밖의 출처면 거절한다

#### Scenario: RP ID를 바꿨다

- **WHEN** 관리자가 정책의 `rp_id`를 바꾼다
- **THEN** 앞의 RP ID로 등록한 패스키는 로그인 안내에 나오지 않는다(지우지는 않는다)

### Requirement: 패스키는 이름을 붙여 열여섯 개까지 둔다

API는 패스키 이름이 1~64자가 아니거나 제어 문자·앞뒤 공백이 있으면 400 `invalid_request`로, 이미 16개면 409 `too_many_passkeys`로, 이미 등록한
패스키면 409 `passkey_exists`로 거절해야 한다(SHALL).

#### Scenario: 같은 패스키를 두 번 넣는다

- **WHEN** 등록한 패스키의 응답을 맞는 `proof`와 함께 다시 보낸다
- **THEN** 409 `passkey_exists`다

#### Scenario: 열일곱째 패스키

- **GIVEN** 패스키가 16개다
- **WHEN** 등록을 시작한다
- **THEN** 409 `too_many_passkeys`다

### Requirement: 정책은 전역 역할과 로그인 영역으로 대상을 정한다

API는 OIDC·SAML 영역의 사용자가 아니면, 설정 `two_factor`의 `roles`에 그 전역 역할이 있거나 `realms`에 그 영역(로컬 사용자는 `local`)이 있을 때 2단계 인증을
요구하고, `roles`에 `admin`이 있으면 grant로 관리 권한을 받은 사용자에게도 요구해야 한다(SHALL).

#### Scenario: 역할이나 영역

- **GIVEN** 정책이 `{"roles": ["admin"], "realms": ["local", "corp"]}`이다
- **WHEN** 사용자가 로그인한다
- **THEN** `viewer`인 로컬 사용자, 역할이 `none`인 `corp` 사용자, 로컬이나 어느 LDAP 영역이든 `admin`에게 요구한다
- **AND** 다른 LDAP 영역의 `operator`에게는 요구하지 않는다

#### Scenario: grant로 받은 관리 권한

- **GIVEN** 정책이 `{"roles": ["admin"]}`이고 세 사용자의 전역 역할은 `none`이다
- **WHEN** 루트의 `admin` grant를 받은 사용자, 폴더 하나의 `permission.modify`를 받은 사용자, 폴더의 `operator` grant를 받은 사용자가 로그인한다
- **THEN** 앞의 둘은 강제 등록이고 셋째는 바로 로그인된다

#### Scenario: 이미 로그인한 사용자

- **WHEN** 정책을 켤 때 요소 없는 정식 세션이 있다
- **THEN** 그 세션은 끊기지 않고, 다음 로그인부터 요구한다

### Requirement: 정책은 통째로 바꾸고 틀린 값을 받지 않는다

API는 `PATCH /settings`의 `two_factor`를 정책 전체로 받아 저장하고, 없는 영역이나 OIDC·SAML 영역, 도메인 이름이 아닌 `rp_id`가 있으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 틀린 값

- **WHEN** `realms`에 없는 영역이나 OIDC·SAML 영역을, 또는 `rp_id`에 `10.0.0.1`, `https://opl.example.com`, `opl.example.com:8006`, 대문자가 든 이름을 넣는다
- **THEN** 400 `invalid_request`다

#### Scenario: 정책을 지운다

- **WHEN** `{"two_factor": {}}`를 보낸다
- **THEN** 200이고 설정에 `two_factor`가 없다(아무에게도 요구하지 않는다)

#### Scenario: 감사자 역할을 쓴다

- **WHEN** `two_factor.roles`에 내장 `auditor`를 넣어 정책을 저장한다
- **THEN** `audit-hardening`을 모르는 노드가 있으면 409 `cluster_upgrading`이다. 모든 노드가 알아도 같은 이름의 사용자 정의 역할이 남아 있으면 409 `role_name_taken`이다

### Requirement: 요구받는데 요소가 없으면 등록해야 로그인이 끝난다

API는 정책이 요구하는데 요소가 없는 사용자가 로그인하면 `second_factor.enroll`이 `true`인 대기 세션을 주고, 그 세션으로 상태 보기와 요소 등록만 받아
등록을 마치면 로그인을 끝내야 한다(SHALL).

#### Scenario: 강제 등록

- **GIVEN** 정책이 `operator`에게 요구하고 `bob`은 요소가 없는 `operator`다
- **WHEN** `bob`이 로그인한다
- **THEN** `enroll`은 `true`, `methods`는 `[]`이고 `GET /auth/2fa`의 `required`와 `enrolling`이 `true`다
- **AND** 같은 쿠키로 TOTP를 등록하고 확인하면 `GET /auth/whoami`가 200이다

#### Scenario: 등록하지 않고 둘째 단계를 한다

- **WHEN** 강제 등록 중인 세션으로 `POST /auth/login/second-factor`를 부른다
- **THEN** 403 `enrollment_required`다

#### Scenario: 등록이 아닌 경로

- **WHEN** 같은 세션으로 `POST /auth/2fa/recovery`나 `POST /tokens`를 부른다
- **THEN** 401 `second_factor_required`다

### Requirement: OIDC·SAML 사용자에게는 로컬 2단계 인증을 쓰지 않는다

API는 OIDC·SAML 영역의 사용자에게 정책의 역할이 맞아도 2단계 인증을 요구하지 않고, 그 사용자의 요소 바꾸기를 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: OIDC 관리자

- **GIVEN** 정책이 `{"roles": ["admin"]}`이고 OIDC 사용자의 역할이 `admin`이다
- **WHEN** IdP로 로그인한다
- **THEN** 둘째 단계 없이 정식 세션을 받는다
- **AND** `POST /auth/2fa/totp`는 400 `invalid_request`다

#### Scenario: SAML 관리자의 등록과 정책

- **GIVEN** 모든 노드가 `two-factor`를 알리고 관리자는 SAML 영역 `corp`로 로그인했다
- **WHEN** `roles`에 `admin`을 넣은 정책에서 `GET /auth/2fa`를 부른다
- **THEN** `required`는 `false`이고 `POST /auth/2fa/totp`로 등록을 시작하면 400 `invalid_request`다
- **AND** 관리자가 `PATCH /settings`의 `two_factor.realms`에 `corp`를 넣어도 400 `invalid_request`다

### Requirement: API 토큰은 둘째 단계를 거치지 않고 범위 토큰은 요소를 바꾸지 못한다

API는 요소가 있는 사용자의 API 토큰 요청을 둘째 단계 없이 받되, 범위가 있는 토큰으로 요소를 더하거나 빼거나 복구 코드를 다시 만들면 403
`forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 요소가 있는 사용자의 토큰

- **WHEN** TOTP를 켠 사용자의 범위 없는 토큰으로 `GET /auth/whoami`와 `GET /auth/2fa`를 부른다
- **THEN** 둘 다 200이다

#### Scenario: 범위 토큰

- **WHEN** 권한 `vm.power`만 있는 범위 토큰으로 `POST /auth/2fa/totp`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 섞인 판에서도 요소가 있는 사용자의 둘째 단계는 지킨다

API는 기능 `two-factor`를 알리지 않은 노드가 있으면 요소와 정책을 바꾸는 요청을 409 `cluster_upgrading`으로 거절하고, 요소가 있는 사용자의 로그인은
그대로 둘째 단계를 묻되 대기 세션을 받은 노드의 메모리에만 두어야 한다(SHALL).

#### Scenario: 요소가 있는 사용자

- **GIVEN** `two-factor`를 알리지 않은 노드가 하나 있다
- **WHEN** TOTP를 켠 사용자가 로그인하고 같은 노드에서 맞는 코드를 낸다
- **THEN** 로그인이 끝나고, 그 사이 Raft에는 대기 세션이 없다
- **AND** `GET /auth/2fa`의 `available`은 `false`다

#### Scenario: 요구받는데 요소가 없는 사용자

- **WHEN** 같은 때 정책이 요구하는데 요소가 없는 사용자가 로그인한다
- **THEN** 등록할 수 없으므로 409 `cluster_upgrading`이다

#### Scenario: 관리자 초기화

- **WHEN** 같은 때 관리자가 요소를 초기화한다
- **THEN** 기능을 보지 않고 받는다

### Requirement: 관리자 초기화는 요소를 지우고 세션을 끊는다

API는 `DELETE /users/{key}/two-factor`를 받으면 `cluster.admin`이 있는 다른 사용자의 요청일 때만 그 사용자의 요소, 복구 코드, 클러스터에 센 시도를
모두 지우고 모든 세션을 끝내야 한다(SHALL).

#### Scenario: 초기화

- **GIVEN** `alice`에게 정식 세션, 대기 세션, API 토큰이 있다
- **WHEN** 관리자가 `DELETE /users/alice/two-factor`를 부른다
- **THEN** 204이고 두 세션은 401이 되며 토큰은 계속 쓴다
- **AND** `alice`의 다음 로그인은 둘째 단계를 묻지 않는다

#### Scenario: 할 수 없는 요청

- **WHEN** 관리자가 자기 자신을 초기화한다
- **THEN** 409 `cannot_reset_self`다
- **AND** `cluster.admin`이 없는 사용자는 403 `forbidden`이다

#### Scenario: 요소가 없는 사용자와 없는 사용자

- **WHEN** 관리자가 요소를 등록하지 않은 `bob`을 초기화한다
- **THEN** 204이고 `bob`의 세션은 모두 끝난다
- **AND** 없는 사용자면 404 `not_found`다

#### Scenario: 세션 세대를 올리지 못했다

- **WHEN** 사용자 기록이 계속 엇갈려 다섯 번 안에 세션 세대를 올리지 못한다
- **THEN** 409 `busy`다(요소는 지웠고 세션은 남았다는 문구)

### Requirement: 비밀은 만들 때의 응답 밖으로 나가지 않는다

API는 TOTP 비밀과 복구 코드를 만들 때의 응답에서만 보이고, 종류 `two-factor`에 저장한 TOTP 비밀, 복구 코드의 해시, 패스키의 공개 키를 다른 응답, `/watch`,
감사 로그에 싣지 않으며, 디버그 출력에서는 TOTP 비밀과 복구 코드의 해시를 가려야 한다(SHALL).

#### Scenario: 상태와 구독

- **WHEN** TOTP를 켠 뒤 `GET /auth/2fa`를 부른다
- **THEN** 본문에 비밀이 없다
- **AND** `/watch`에 `kinds=two-factor`를 주면 400 `invalid_request`다

#### Scenario: 저장하는 꼴

- **WHEN** 요소를 저장한다
- **THEN** 복구 코드는 SHA-256만, 패스키는 공개 키만 두고, TOTP 비밀은 코드를 다시 셈해야 하므로 그대로 둔다
- **AND** 디버그 출력은 TOTP 비밀을 `***`로, 복구 코드를 남은 개수로만 보인다(패스키의 공개 키는 비밀이 아니라 가리지 않는다)

#### Scenario: 감사 로그

- **WHEN** 요소를 바꾸거나 둘째 단계를 한다
- **THEN** 설명은 `2fa totp on`, `2fa totp off`, `2fa recovery regenerate`, `2fa passkey add <이름>`, `2fa passkey remove <이름>`,
  `second factor totp`(`recovery`, `webauthn`), `user 2fa-reset <사용자>`이고 코드와 비밀은 없다
- **AND** 틀린 둘째 단계도 `second factor <방법>`과 상태 401로 남는다

### Requirement: CLI 로그인은 코드로 둘째 단계를 마친다

CLI `login`은 응답에 `second_factor`가 있으면 `--code`의 값이나 터미널에서 물은 코드로 둘째 단계를 마친 뒤에만 토큰을 만들어야 한다(SHALL).

#### Scenario: 코드를 옵션으로 준다

- **WHEN** `--code "123 456"`으로 로그인한다
- **THEN** 공백을 뺀 6~8자리 숫자라 `{"totp": "123456"}`을 보낸다. 그 밖의 값은 `recovery`로 보낸다
- **AND** 틀리면 다시 묻지 않고 실패한다

#### Scenario: 터미널에서 묻는다

- **WHEN** `--code` 없이 로그인해 틀린 코드를 넣는다
- **THEN** `wrong code, try again`을 보이고 모두 세 번까지 묻는다. 터미널이 아니면 묻지 않고 실패한다

#### Scenario: 패스키만 쓸 수 있다

- **WHEN** `methods`에 `totp`와 `recovery`가 없다
- **THEN** 웹에서 토큰을 만들어 `login --token-file`로 들어오라고 알리고 실패한다

#### Scenario: 강제 등록

- **WHEN** `enroll`이 `true`다
- **THEN** TOTP 비밀과 URI를 보이고 앱의 코드를 물어 등록한 뒤 복구 코드를 보인다. `--code`를 주었으면 등록하지 않고 실패한다

### Requirement: CLI는 자기 TOTP와 복구 코드를 다룬다

CLI `2fa`는 상태 보기(`2fa status`), TOTP(`2fa totp`)의 켜기 `2fa totp enable`·확인 `2fa totp confirm`·끄기 `2fa totp disable`, 복구 코드(`2fa recovery`)의
다시 만들기 `2fa recovery regen`을 API로 하고, 끄기와 다시 만들기의 본인 확인을 `--code`나 `--password-file` 하나로 받아야 한다(SHALL).

#### Scenario: 켜기

- **WHEN** `2fa totp enable`을 부른다
- **THEN** 비밀과 URI를 보이고 앱의 코드를 물어 확인한 뒤 `totp turned on`과 복구 코드를 보인다
- **AND** `--no-confirm`이면 묻지 않고 비밀과 URI, 확인 명령의 안내만 보이며, 확인은 `2fa totp confirm <코드>`로 한다

#### Scenario: 상태 보기

- **WHEN** TOTP를 등록하다 만 사용자가 `2fa status`를 부른다
- **THEN** `totp: waiting for confirmation`, `recovery codes left: <수>`, `required by policy: yes`나 `no`, 패스키마다 `passkey: <이름> (<RP ID>, <id>)`를 한 줄씩
  보인다. TOTP를 켰으면 `totp: on`, 없으면 `totp: off`다
- **AND** `available`이 `false`면 `not available until every node is upgraded`를 더한다

#### Scenario: 본인 확인을 주지 않았다

- **WHEN** 두 옵션 없이 `2fa totp disable`을 부른다
- **THEN** 터미널에서 코드를 물어 `{"code": …}`로 보낸다

#### Scenario: 관리자 초기화

- **WHEN** 관리자가 `user 2fa-reset alice`를 부른다
- **THEN** `two-factor authentication of alice reset`을 보인다

### Requirement: 웹 계정 화면은 요소를 더하고 뺄 때 본인 확인을 묻는다

웹 `/settings/account`는 요소를 빼는 요청, 복구 코드를 다시 만드는 요청, 이미 요소가 있는 사용자의 요소 등록을 끝내는 요청을 본인 확인 창에서 받은 코드나
비밀번호와 함께만 보내야 한다(SHALL).

#### Scenario: 패스키 옆에 인증 앱을 더한다

- **GIVEN** 패스키가 있다
- **WHEN** 창 없이 등록을 시작해 QR과 비밀을 받은 뒤, 인증 앱의 코드를 넣고 확인을 누른다
- **THEN** 본인 확인 창이 열리고, 비밀번호를 넣으면 `code`와 `proof`를 함께 보낸다
- **AND** 실패하면 창을 닫고 앱 코드 칸을 비운 뒤 그 자리에 오류를 보인다

#### Scenario: IP 주소로 열었다

- **WHEN** 상태에 `rp_id`가 없다
- **THEN** 패스키 더하기 단추 대신 까닭을 보인다

#### Scenario: 외부 사용자와 섞인 판

- **WHEN** 이름에 `@`가 있는 외부 사용자가 본인 확인 창을 연다
- **THEN** 비밀번호 칸이 없다
- **AND** `available`이 `false`면 더하기·빼기 단추가 없고 쓸 수 없다고 알린다

### Requirement: 웹 로그인은 남은 단계를 이어 보인다

웹 `/login`은 비밀번호가 맞은 뒤 `second_factor`에 따라 코드·복구 코드·패스키 화면이나 강제 등록 화면을 보이고, 다른 요청이 401
`second_factor_required`를 받아도 둘째 단계로 돌아가야 한다(SHALL).

#### Scenario: 강제 등록

- **WHEN** `enroll`이 `true`다
- **THEN** 등록해야 한다는 안내와 인증 앱 설정 단추를 보이고, `GET /auth/2fa`에 `rp_id`가 있으며 브라우저가 패스키를 쓸 수 있으면 패스키 더하기도 보인다
- **AND** 설정 단추를 누르면 QR과 비밀을 보이고, 앱의 코드를 확인하면 복구 코드를 보인 뒤 저장했다고 눌러야 로그인이 이어진다

#### Scenario: 새로 고친 화면

- **WHEN** 대기 세션인 채로 화면을 새로 고친다
- **THEN** 코드 칸과 함께 화면을 새로 고쳤다는 안내와 로그인으로 돌아가는 단추를 보인다

#### Scenario: 다른 탭이 먼저 끝냈다

- **WHEN** 둘째 단계의 답이 409 `already_signed_in`이다
- **THEN** 로그인을 끝낸 것으로 보고 들어간다

#### Scenario: 패스키를 쓸 수 없는 브라우저

- **WHEN** `methods`에 `webauthn`이 있지만 브라우저에 WebAuthn이 없다
- **THEN** 패스키 단추 대신 까닭을 보인다

#### Scenario: 막혔거나 업그레이드 중이다

- **WHEN** 둘째 단계의 답이 429 `too_many_attempts`다
- **THEN** 코드 칸을 둔 채 잠시 기다린 뒤 다시 하라고 알린다
- **AND** 비밀번호 단계의 답이 409 `cluster_upgrading`이면 업그레이드가 끝난 뒤 다시 하라고 알린다

#### Scenario: 복구 코드만 쓸 수 있다

- **WHEN** `methods`가 `["recovery"]`다
- **THEN** 복구 코드 칸과 함께, 패스키는 IP 주소가 아니라 도메인 이름으로 열 때만 쓸 수 있다고 알린다

#### Scenario: 대기 세션이 끝났거나 등록이 먼저다

- **WHEN** 둘째 단계의 답이 `invalid_second_factor`가 아닌 401이다
- **THEN** 로그아웃하고 비밀번호 화면으로 돌아간다
- **AND** 403 `enrollment_required`면 강제 등록 화면으로 바꾼다

### Requirement: 웹 정책 카드는 고를 수 있는 영역만 보인다

웹 `/settings/security`의 2단계 인증 카드는 영역으로 `local`과 LDAP 영역, 그리고 정책에 남은 지운 영역만 고르게 하고, 저장하면 정책 전체를
보내야 한다(SHALL).

#### Scenario: OIDC 영역

- **GIVEN** LDAP 영역 `corp`와 OIDC 영역 `sso`, SAML 영역 `adfs`가 있고 정책의 `realms`는 비어 있다
- **WHEN** 영역 줄을 연다
- **THEN** `corp`는 고를 수 있고 `sso`와 `adfs`는 없다
- **AND** `Administrator`와 `corp`를 골라 저장하면 `{"two_factor": {"roles": ["admin"], "realms": ["corp"]}}`를 보낸다

#### Scenario: 지운 영역이 정책에 남았다

- **WHEN** 정책의 `realms`에 이미 지운 영역 `old`가 있다
- **THEN** `old (deleted)`로 보여 끌 수 있다(남겨 두면 서버가 저장을 400으로 막는다)

#### Scenario: 고치는 동안 설정이 바뀐다

- **GIVEN** 카드에서 역할을 고르고 아직 저장하지 않았다
- **WHEN** 다른 관리자가 2단계 인증 정책이 아닌 설정을 바꾼다
- **THEN** 고르던 값이 남는다
- **AND** 저장된 2단계 인증 정책이 바뀌면 고르던 값을 버리고 새 정책으로 카드를 다시 연다

#### Scenario: 관리자가 아니다

- **WHEN** `cluster.admin`이 없는 사용자가 연다
- **THEN** 카드 없이 관리자만 쓴다는 글을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 둘째 단계가 남은 로그인은 5분짜리 대기 세션을 준다 | `crates/orbivisor-api/src/two_factor.rs::login_prompt` `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-types/src/two_factor.rs::PENDING_LOGIN_SECS` `crates/orbivisor-types/src/two_factor.rs::has_factor` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-types/src/two_factor.rs::has_factor_needs_a_confirmed_totp_or_a_passkey` | 시험 |
| 안내에는 그 접속에서 쓸 수 있는 방법만 담는다 | `crates/orbivisor-api/src/two_factor.rs::login_prompt` `crates/orbivisor-api/src/two_factor.rs::rp_id` | `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` | 시험 |
| 대기 세션은 둘째 단계와 강제 등록에만 쓴다 | `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/auth.rs::PendingPrincipal` `crates/orbivisor-api/src/two_factor.rs::Enroller` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/two_factor.rs::a_pending_session_is_rejected_on_every_route` | 시험 |
| 둘째 단계를 통과하면 같은 쿠키가 정식 세션이 된다 | `crates/orbivisor-api/src/two_factor.rs::second_factor` `crates/orbivisor-api/src/auth.rs::complete_login` `crates/orbivisor-api/src/auth.rs::PendingPrincipal` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` | 시험 |
| TOTP 코드는 앞뒤 한 칸까지 받고 쓴 칸은 다시 받지 않는다 | `crates/orbivisor-types/src/two_factor.rs::verify_totp` `crates/orbivisor-api/src/two_factor.rs::use_totp` `crates/orbivisor-api/src/two_factor.rs::mark_step_used` | `crates/orbivisor-types/src/two_factor.rs::verify_totp_accepts_skew_and_rejects_reuse` `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-api/tests/two_nodes.rs::the_same_totp_code_on_two_nodes_passes_once` | 시험 |
| 복구 코드는 한 번만 쓴다 | `crates/orbivisor-api/src/two_factor.rs::use_recovery` `crates/orbivisor-api/src/two_factor.rs::normalize_recovery` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` | 시험 |
| 패스키 응답은 로그인마다 새 챌린지로 확인한다 | `crates/orbivisor-api/src/webauthn.rs::verify_assertion` `crates/orbivisor-api/src/webauthn.rs::check_client_data` `crates/orbivisor-api/src/webauthn.rs::check_flags` `crates/orbivisor-api/src/two_factor.rs::use_passkey` | `crates/orbivisor-api/tests/webauthn.rs::registers_and_signs_in_with_every_algorithm` `crates/orbivisor-api/tests/webauthn.rs::assertion_checks_challenge_origin_rp_id_and_type` `crates/orbivisor-api/tests/webauthn.rs::user_presence_is_required_and_verification_when_asked` `crates/orbivisor-api/tests/webauthn.rs::sign_count_must_grow_unless_the_authenticator_does_not_count` `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` | 시험 |
| 틀린 시도는 사용자마다 클러스터 전체에서 세어 막는다 | `crates/orbivisor-api/src/two_factor.rs::count_attempt` `crates/orbivisor-api/src/two_factor.rs::reset_attempts` `crates/orbivisor-api/src/two_factor.rs::second_factor` `crates/orbivisor-api/src/two_factor.rs::check_proof` `crates/orbivisor-api/src/two_factor.rs::write_spec` `crates/orbivisor-api/src/auth.rs::end_pending` `crates/orbivisor-types/src/two_factor.rs::count_attempt` `crates/orbivisor-types/src/two_factor.rs::blocked_for` `crates/orbivisor-api/src/limit.rs::AttemptLimiter` | `crates/orbivisor-api/tests/two_factor.rs::wrong_codes_are_rate_limited_across_nodes` `crates/orbivisor-api/tests/two_factor.rs::proof_codes_count_toward_the_lockout` `crates/orbivisor-types/src/two_factor.rs::second_step_attempts_block_with_backoff` `crates/orbivisor-types/src/two_factor.rs::second_step_attempts_decay_after_a_quiet_period` | 시험 |
| 자기 상태를 비밀 없이 보여 준다 | `crates/orbivisor-api/src/two_factor.rs::get_two_factor` `crates/orbivisor-api/src/two_factor.rs::TwoFactorView` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-api/tests/two_factor.rs::the_policy_forces_enrollment_and_keeps_the_last_factor` | 시험 |
| TOTP는 첫 코드로 확인해야 켜진다 | `crates/orbivisor-api/src/two_factor.rs::enroll_totp` `crates/orbivisor-api/src/two_factor.rs::confirm_totp` `crates/orbivisor-api/src/two_factor.rs::check_new_totp` `crates/orbivisor-api/src/two_factor.rs::otpauth_uri` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-api/src/two_factor.rs::otpauth_uri_escapes_the_label` | 시험 |
| 복구 코드는 만들 때 한 번만 보인다 | `crates/orbivisor-api/src/two_factor.rs::new_recovery_codes` `crates/orbivisor-api/src/two_factor.rs::confirm_totp` `crates/orbivisor-api/src/two_factor.rs::finish_passkey` `crates/orbivisor-api/src/two_factor.rs::regenerate_recovery` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` `crates/orbivisor-api/src/two_factor.rs::recovery_codes_are_80_bits_and_hashed_normalized` | 시험 |
| 요소가 있으면 본인 확인을 해야 더 넣는다 | `crates/orbivisor-api/src/two_factor.rs::proof_for_adding` `crates/orbivisor-api/src/two_factor.rs::check_adding` `crates/orbivisor-api/src/two_factor.rs::confirm_totp` `crates/orbivisor-api/src/two_factor.rs::finish_passkey` | `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` | 시험 |
| 본인 확인은 코드나 로컬 비밀번호 하나로 한다 | `crates/orbivisor-api/src/two_factor.rs::check_proof` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` | 시험 |
| 요소 빼기는 본인 확인을 받고 정책이 요구하는 마지막 요소는 남긴다 | `crates/orbivisor-api/src/two_factor.rs::disable_totp` `crates/orbivisor-api/src/two_factor.rs::delete_passkey` `crates/orbivisor-api/src/two_factor.rs::after_removal` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` `crates/orbivisor-api/tests/two_factor.rs::the_policy_forces_enrollment_and_keeps_the_last_factor` `crates/orbivisor-api/src/two_factor.rs::removing_the_last_factor` | 시험 |
| 패스키 등록은 서명한 토큰으로 5분 안에 끝낸다 | `crates/orbivisor-api/src/two_factor.rs::start_passkey` `crates/orbivisor-api/src/two_factor.rs::finish_passkey` `crates/orbivisor-api/src/two_factor.rs::registration_key` `crates/orbivisor-api/src/two_factor.rs::REGISTRATION_SECS` `crates/orbivisor-api/src/webauthn.rs::verify_registration` `crates/orbivisor-api/src/cluster.rs::shared_secret` `crates/orbivisor-types/src/cluster.rs::shared_secret` | `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` `crates/orbivisor-api/src/two_factor.rs::registration_tokens_are_signed` `crates/orbivisor-api/tests/webauthn.rs::rejects_wrong_challenge_origin_type_and_rp_id_on_registration` | 시험 |
| 패스키는 도메인 이름과 그에 맞는 출처에서만 쓴다 | `crates/orbivisor-api/src/two_factor.rs::rp_id` `crates/orbivisor-api/src/two_factor.rs::origins` `crates/orbivisor-api/src/two_factor.rs::host_name` | `crates/orbivisor-api/tests/two_factor.rs::passkeys_register_and_sign_in` | 시험 |
| 패스키는 이름을 붙여 열여섯 개까지 둔다 | `crates/orbivisor-api/src/two_factor.rs::check_passkey_name` `crates/orbivisor-api/src/two_factor.rs::MAX_PASSKEYS` `crates/orbivisor-api/src/two_factor.rs::start_passkey` `crates/orbivisor-api/src/two_factor.rs::finish_passkey` | — | 코드 |
| 정책은 전역 역할과 로그인 영역으로 대상을 정한다 | `crates/orbivisor-api/src/two_factor.rs::required` `crates/orbivisor-types/src/two_factor.rs::requires` | `crates/orbivisor-types/src/two_factor.rs::policy_requires_by_role_or_realm` `crates/orbivisor-api/tests/two_factor.rs::the_admin_policy_covers_admins_by_grant` | 시험 |
| 정책은 통째로 바꾸고 틀린 값을 받지 않는다 | `crates/orbivisor-api/src/two_factor.rs::check_policy` `crates/orbivisor-types/src/two_factor.rs::validate` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/permissions.rs::check_auditor` | `crates/orbivisor-api/tests/two_factor.rs::the_policy_forces_enrollment_and_keeps_the_last_factor` `crates/orbivisor-types/src/two_factor.rs::policy_validation` | 시험 |
| 요구받는데 요소가 없으면 등록해야 로그인이 끝난다 | `crates/orbivisor-api/src/two_factor.rs::login_prompt` `crates/orbivisor-api/src/two_factor.rs::Enroller` `crates/orbivisor-api/src/two_factor.rs::finish_enrollment` `crates/orbivisor-api/src/two_factor.rs::second_factor` | `crates/orbivisor-api/tests/two_factor.rs::the_policy_forces_enrollment_and_keeps_the_last_factor` | 시험 |
| OIDC·SAML 사용자에게는 로컬 2단계 인증을 쓰지 않는다 | `crates/orbivisor-api/src/two_factor.rs::sso_user` `crates/orbivisor-api/src/two_factor.rs::required` `crates/orbivisor-api/src/two_factor.rs::may_change` `crates/orbivisor-api/src/oidc_login.rs::oidc_callback` `crates/orbivisor-api/src/users.rs::new_session` `crates/orbivisor-api/src/saml_login.rs::saml_acs` `crates/orbivisor-api/src/two_factor.rs::check_policy` `crates/orbivisor-api/src/two_factor.rs::get_two_factor` | — | 코드 |
| API 토큰은 둘째 단계를 거치지 않고 범위 토큰은 요소를 바꾸지 못한다 | `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/two_factor.rs::not_scoped` | `crates/orbivisor-api/tests/two_factor.rs::an_admin_reset_ends_sessions_and_tokens_bypass_two_factor` | 시험 |
| 섞인 판에서도 요소가 있는 사용자의 둘째 단계는 지킨다 | `crates/orbivisor-api/src/two_factor.rs::may_change` `crates/orbivisor-api/src/two_factor.rs::login_prompt` `crates/orbivisor-api/src/auth.rs::create_session` `crates/orbivisor-types/src/node.rs::TWO_FACTOR` | `crates/orbivisor-api/tests/two_factor.rs::two_factor_fails_closed_while_a_node_lacks_the_feature` | 시험 |
| 관리자 초기화는 요소를 지우고 세션을 끊는다 | `crates/orbivisor-api/src/two_factor.rs::reset_two_factor` `crates/orbivisor-api/src/auth.rs::end_user_sessions` | `crates/orbivisor-api/tests/two_factor.rs::an_admin_reset_ends_sessions_and_tokens_bypass_two_factor` | 시험 |
| 비밀은 만들 때의 응답 밖으로 나가지 않는다 | `crates/orbivisor-api/src/two_factor.rs::TwoFactorView` `crates/orbivisor-types/src/two_factor.rs::TwoFactorSpec` `crates/orbivisor-types/src/two_factor.rs::Totp` `crates/orbivisor-api/src/watch.rs::parse_kinds` | `crates/orbivisor-api/tests/two_factor.rs::totp_login_rejects_reuse_and_recovery_codes_work_once` `crates/orbivisor-types/src/two_factor.rs::two_factor_storage_format_and_debug` | 시험 |
| CLI 로그인은 코드로 둘째 단계를 마친다 | `crates/orbivisorctl/src/two_factor.rs::second_step` `crates/orbivisorctl/src/two_factor.rs::code_body` `crates/orbivisorctl/src/two_factor.rs::enroll` `crates/orbivisorctl/src/two_factor.rs::ask_terminal` `crates/orbivisorctl/src/cli.rs::login` | `crates/orbivisorctl/src/cli.rs::login_sends_the_second_factor` `crates/orbivisorctl/src/two_factor.rs::codes_pick_the_method` `crates/orbivisorctl/src/two_factor.rs::second_step_retries_a_wrong_code` `crates/orbivisorctl/src/two_factor.rs::second_step_with_a_given_code_tries_once` `crates/orbivisorctl/src/two_factor.rs::enrollment_sets_up_totp` | 시험 |
| CLI는 자기 TOTP와 복구 코드를 다룬다 | `crates/orbivisorctl/src/two_factor.rs::two_factor` `crates/orbivisorctl/src/two_factor.rs::ProofArgs` `crates/orbivisorctl/src/two_factor.rs::totp_confirm` `crates/orbivisorctl/src/two_factor.rs::status_lines` | `crates/orbivisorctl/src/two_factor.rs::commands_send_the_proof` `crates/orbivisorctl/src/two_factor.rs::status_reads_the_view` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 웹 계정 화면은 요소를 더하고 뺄 때 본인 확인을 묻는다 | `web/src/accounts/TwoFactorPages.tsx::AccountPage` `web/src/accounts/TwoFactorPages.tsx::ProofDialog` `web/src/accounts/TwoFactorSetup.tsx::TotpSetup` `web/src/accounts/TwoFactorSetup.tsx::PasskeySetup` | `web/src/accounts/TwoFactorPages.test.tsx` | 시험 |
| 웹 로그인은 남은 단계를 이어 보인다 | `web/src/pages/LoginPage.tsx::SecondFactorStep` `web/src/accounts/TwoFactorSetup.tsx::EnrollStep` `web/src/auth/AuthProvider.tsx::AuthProvider` | `web/src/pages/LoginSecondFactor.test.tsx` | 시험 |
| 웹 정책 카드는 고를 수 있는 영역만 보인다 | `web/src/accounts/TwoFactorPages.tsx::PolicyCard` `web/src/accounts/TwoFactorPages.tsx::SecurityPage` | `web/src/accounts/TwoFactorPages.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193의 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`에서 더한 SAML 로그인도 IdP가 다중 인증을 맡는다.
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` 10절과 계획 62가 요소·대기 세션·정책·초기화와 기능 `two-factor`를 만들었다.
  - 같은 설계 18절의 리뷰가 본문을 고쳤다: 섞인 판의 닫힌 실패, 클러스터 전체의 시도 세기와 15분 뒤 잊기, 요소 더하기의 본인 확인(`proof`), 정책의
    `admin`이 grant로 받은 관리 권한도 덮는 것(10.3절을 고침), 서명 횟수가 어느 쪽이든 0이 아니면 늘어야 하는 것(10.1절을 고침), 새 앱 코드를 본인 확인보다
    먼저 보는 것. 패스키를 더할 때는 본인 확인을 먼저 쓰는 차례를 그대로 두었다(응답이 틀리면 본인 확인에 쓴 복구 코드가 없어진다).
- **실기 확인**: 계획 62는 실험실 두 노드에 배포해 기능 `two-factor`를 알리는 것까지 적었다. 2단계 인증의 어느 흐름을 실제 장비로 확인하지 못했다고 밝힌 곳은
  찾지 못했다. 패스키 시험은 소프트웨어 인증기를 쓴다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md`의 2단계 인증 절은 OIDC 사용자와 영역만 예외로 설명한다. 같은 제한이 SAML에도 적용된다.
  - `docs/guide/folders.md` 2단계 인증 "패스키" — 웹을 IP 주소로 열면 화면이 패스키를 숨기고 API는 400 `webauthn_unavailable`이다 — 정책에 `rp_id`가 있으면 IP
    주소로 접속해도 `rp_id`를 알리고 등록을 시작하며 로그인 안내에도 `webauthn`을 담는다(남은 의문의 `rp_id` 줄과 뿌리가 같다).
    `crates/orbivisor-api/src/two_factor.rs::rp_id`
  - 설계 10.4절 — 화면이 "2FA 이전 토큰 n개"를 보인다 — 웹에서 그런 표시를 찾지 못했다(안내서의 한계 절과 계획 62는 따로 표시하지 않는다고 적었다).
    `web/src/accounts/TwoFactorPages.tsx::SecurityPage`
  - `docs/guide/cluster.md` 웹 로그인 세션 — 정족수가 없을 때는 로컬 사용자 로그인이 그 노드에서만 쓰는 세션으로 된다 — 요소가 있거나 정책이 요구하는 사용자는 대기
    세션까지만 받고, 둘째 단계와 등록이 503 `cluster_no_quorum`이라 로그인을 끝내지 못한다. `crates/orbivisor-api/src/two_factor.rs::count_attempt`
  - `docs/guide/folders.md` 2단계 인증 "저장" — 확인하지 않은 등록 중 비밀은 다음 등록이나 TOTP 끄기 때까지 남는다 — 정책이 요구하는데 요소가 없는 사용자는 TOTP
    끄기가 409 `two_factor_required`라 지우지 못하고, 마지막 패스키를 뺄 때도 지워진다. `crates/orbivisor-api/src/two_factor.rs::after_removal`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 둘째 단계가 남은 로그인은 5분짜리 대기 세션을 준다: "5분이 지났다", `expires_at`의 값, "LDAP 사용자".
  - 안내에는 그 접속에서 쓸 수 있는 방법만 담는다: "쓸 수 있는 방법이 하나도 없다", `timeout`과 `userVerification`의 값.
  - 둘째 단계를 통과하면 같은 쿠키가 정식 세션이 된다: 12시간 수명, 아무것도 보내지 않은 요청, API 토큰의 401, "비밀번호도 바꿔야 하는 사용자".
  - 패스키 응답은 로그인마다 새 챌린지로 확인한다: "다른 출처의 화면 안에서 만든 응답"의 `crossOrigin`.
  - 틀린 시도는 사용자마다 클러스터 전체에서 세어 막는다: `Retry-After`, 막힘이 풀린 뒤 한 번 틀려 대기 세션이 끝나는 것, "한 노드에서 비밀번호로 하는
    본인 확인", "과반수가 없다", "기록이 계속 엇갈린다".
  - TOTP는 첫 코드로 확인해야 켜진다: 비밀이 160비트인 것, 다시 시작하면 비밀이 바뀌는 것, 409 `no_totp_enrollment`. 이미 켠 때는 시험이 409만 보고 코드는 보지 않는다.
  - 복구 코드는 만들 때 한 번만 보인다: 409 `no_second_factor`, 코드를 모두 쓴 뒤 둘째 요소를 더하는 것.
  - 요소가 있으면 본인 확인을 해야 더 넣는다: "강제 등록 중에 요소가 생겼다".
  - 본인 확인은 코드나 로컬 비밀번호 하나로 한다: 두 칸을 모두 채운 본문, "외부 사용자".
  - 요소 빼기는 본인 확인을 받고 정책이 요구하는 마지막 요소는 남긴다: "확인하지 않은 등록", "켠 TOTP가 없다", "없는 패스키", 마지막 패스키와 함께 등록 중이던
    TOTP를 지우는 것.
  - 패스키 등록은 서명한 토큰으로 5분 안에 끝낸다: `excludeCredentials`, 다른 사용자의 토큰, 지난 토큰, 다른 자격 id, "다른 노드에서 끝낸다".
  - 패스키는 도메인 이름과 그에 맞는 출처에서만 쓴다: "허용 출처의 웹", "RP ID를 바꿨다", 정책의 `rp_id`를 호스트보다 먼저 쓰는 것, 하위 도메인의 출처.
  - 정책은 전역 역할과 로그인 영역으로 대상을 정한다: "이미 로그인한 사용자".
  - 정책은 통째로 바꾸고 틀린 값을 받지 않는다: OIDC·SAML 영역.
  - 섞인 판에서도 요소가 있는 사용자의 둘째 단계는 지킨다: "관리자 초기화".
  - 관리자 초기화는 요소를 지우고 세션을 끊는다: "요소가 없는 사용자와 없는 사용자", "세션 세대를 올리지 못했다".
  - 비밀은 만들 때의 응답 밖으로 나가지 않는다: `/watch`의 400, "감사 로그".
  - CLI 로그인은 코드로 둘째 단계를 마친다: 터미널이 아닐 때.
  - CLI는 자기 TOTP와 복구 코드를 다룬다: `--password-file`, 상태의 `totp: on`과 `totp: off`.
  - 웹 계정 화면은 요소를 더하고 뺄 때 본인 확인을 묻는다: "외부 사용자와 섞인 판", 요소를 빼는 창.
  - 웹 로그인은 남은 단계를 이어 보인다: "대기 세션이 끝났거나 등록이 먼저다", 패스키 더하기를 보이는 강제 등록.
  - 웹 정책 카드는 고를 수 있는 영역만 보인다: SAML 영역 제외, "관리자가 아니다", 저장된 정책이 바뀌어 카드를 다시 여는 것.
- **다루지 않는 것**:
  - 로그인의 첫 단계, 세션의 보관과 끝내기, 로그인 때의 기록(`last_login_at`), `login`이 만드는 토큰 — `login-sessions`
  - 노드·주소마다의 시도 제한 자체, 계정 잠금, 비밀번호 바꾸기 강제와 그 세션이 쓸 수 있는 요청, 유휴 끊기 — `login-policy`
  - 사용자 목록의 `two_factor` 칸, 웹 `/settings/users`의 2단계 인증 열과 초기화 메뉴, 사용자를 지울 때 그 요소도 지우는 것 — `users`(초기화 API와 CLI
    `user 2fa-reset`의 규칙은 여기 있다)
  - LDAP 바인드 — `auth-realms`, IdP 로그인 — `oidc-sso`·`saml-sso`, 토큰의 발급·범위 — `api-tokens`, 정책의 `admin`이 보는 유효 권한의 계산 —
    `effective-permissions`
  - `PATCH /settings`의 공통 규칙과 CLI `settings set`의 `two_factor.*`(대장 `D-463`, `Q-568`, `Q-570`) — `cluster-settings`, 설정 화면의 틀 — `settings-ui`
  - `/settings/security`의 토큰 정책 카드 — `api-tokens`, 비밀번호·세션·경고문 카드 — `login-policy`
  - 설정 `web_origins`와 쿠키의 출처 검사 — `api-availability`, 409 `cluster_upgrading`의 공통 판정 — `version-compat`
  - 원격 클러스터에 로그인할 때의 코드(`remote_otp_required` 등) — `remotes`, 보안 점검 `two-factor` 항목 — `security-baseline`
  - 감사 줄이 남는 조건과 꼴 — `audit-recording`, 감사 로그의 보관과 조회 — `audit-log`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 거절될 요소 빼기가 복구 코드를 써 버린다. 지금 동작 — 본인 확인을 먼저 하고 정책을 나중에 보아, 복구 코드로 확인한 뒤 409
    `two_factor_required`가 나도 그 코드는 없어진다. 의심하는 까닭 — TOTP 확인은 복구 코드를 헛되이 쓰지 않도록 차례를 바꾸었고, 빼기의 차례를 의도로 적은
    문서는 없다. 앵커 — `crates/orbivisor-api/src/two_factor.rs::disable_totp`, `crates/orbivisor-api/src/two_factor.rs::delete_passkey`.
  - 결함 의심: 첫 요소의 복구 코드를 보이지 못하고 저장할 수 있다. 지금 동작 — 요소와 복구 코드를 쓴 뒤의 단계가 실패하면 요소는 켜졌는데 응답에 코드가 없다. TOTP는
    쓴 칸 기록이 409 `busy`나 503 `cluster_no_quorum`일 때, 강제 등록은 그 사이 대기 세션이 없어져 401일 때다. 의심하는 까닭 — 코드는 그 응답에서만 보이고
    사용자는 등록이 실패한 것으로 읽는다. 본인 확인으로 다시 만들 수 있지만, 패스키만 등록한 LDAP 사용자는 낼 코드가 없어 관리자 초기화가 필요하다. 앵커 —
    `crates/orbivisor-api/src/two_factor.rs::confirm_totp`, `crates/orbivisor-api/src/two_factor.rs::finish_passkey`.
  - 결함 의심: `proof`가 있는 TOTP 확인 한 번을 노드 메모리의 한도에서 두 번으로 센다. 지금 동작 — 앞서 네 번 실패했으면 두 코드가 모두 맞아도 429이고, 틀린 `proof`로는 두 번
    실패한 뒤 세 번째 요청이 429다. 주소의 횟수도 둘씩 늘고, `proof`가 없거나 꼴이 틀린 400도 실패로 센다. 의심하는 까닭 — 한도는 다섯 번 실패한 뒤 막는 것이다.
    앵커 — `crates/orbivisor-api/src/two_factor.rs::confirm_totp`, `crates/orbivisor-api/src/two_factor.rs::check_proof`,
    `crates/orbivisor-api/src/limit.rs::AttemptLimiter`.
  - 결함 의심: 패스키가 있는 사용자는 CLI로 TOTP를 켤 수 없다. 지금 동작 — `2fa totp enable`과 `2fa totp confirm`에 본인 확인 옵션이 없어 서버가 늘 400
    `proof_required`로 거절한다. 의심하는 까닭 — 끄기와 복구 코드 다시 만들기에는 옵션이 있고 도움말·안내서에 이 제한이 없다. 앵커 —
    `crates/orbivisorctl/src/two_factor.rs::totp_confirm`.
  - 결함 의심: 웹이 다섯째로 틀려 대기 세션이 끝난 것을 알리지 않는다. 지금 동작 — 서버 문구의 `sign in again` 대신 코드가 맞지 않는다는 고정 문구만 보이고 코드 칸이
    남아, 다음에 맞는 코드를 넣으면 까닭 없이 비밀번호 화면으로 돌아간다. 의심하는 까닭 — 서버는 이 경우의 문구를 따로 만들었다. 앵커 —
    `web/src/pages/LoginPage.tsx::SecondFactorStep`, `web/src/i18n/errors.ts::FIXED_MESSAGE`.
  - 결함 의심: OIDC·SAML 사용자의 웹 계정 화면에 등록 단추가 보인다. 지금 동작 — `GET /auth/2fa`의 `available`은 모든 노드가 기능을 아는지만 뜻해 단추가 나오고, 누르면
    400 `invalid_request`다. 의심하는 까닭 — 이 사용자는 어떤 요소도 등록할 수 없다. 앵커 — `crates/orbivisor-api/src/two_factor.rs::get_two_factor`,
    `web/src/accounts/TwoFactorPages.tsx::AccountPage`.
  - 의문: 과반수를 잃은 동안에는 요소가 있는 관리자가 새로 로그인하지 못한다("과반수가 없다" 시나리오). 503으로 끝난 시도도 노드 메모리의 한도에서는 실패로 남아,
    되풀이하면 429가 된다. 시도를 확인 전에 Raft에 세고 TOTP 칸을 Raft로 한 번만 쓰는 것은 설계 18절의 결정이지만, 설계 18절은 정족수가 없을 때의 메모리 세션도
    대기 상태를 담는다고 적었고 `create_session`의 설명은 장애 때도 관리자가 들어와 상태를 본다고 한다. 이 결과를 받아들인 것인지 적은 문서를 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/two_factor.rs::count_attempt`, `crates/orbivisor-api/src/auth.rs::create_session`.
  - 의문: 정책에 `rp_id`가 있으면 IP 주소로 연 화면에도 패스키를 권한다. 등록 옵션과 로그인 안내를 주지만 IP 주소인 출처는 RP ID와 맞지 않아 끝낼 수 없다. 다만 `Host`가
    IP 주소여도 `web_origins`의 도메인 출처에서 온 요청은 끝낼 수 있어, 정책 값을 먼저 쓰는 것에는 쓸모가 있다. 앵커 —
    `crates/orbivisor-api/src/two_factor.rs::rp_id`, `crates/orbivisor-api/src/two_factor.rs::origins`.
  - 의문: 정책을 나중에 켜 요소 없이 남은 정식 세션이 TOTP 등록을 시작했다가 `DELETE /auth/2fa/totp`로 거두면 409 `two_factor_required`다. 의도인지 정하지 못했다.
    앵커 — `crates/orbivisor-api/src/two_factor.rs::after_removal`.
  - 의문: 하나뿐인 관리자가 요소와 복구 코드를 모두 잃고 남은 세션과 API 토큰도 없으면, 노드에서 초기화하는 길을 찾지 못했다. 초기화는 `cluster.admin`이 있는 다른
    사용자만 할 수 있고, 계정 잠금과 달리 제어 소켓을 쓰는 명령이 없다. 앵커 — `crates/orbivisor-api/src/two_factor.rs::reset_two_factor`,
    `crates/orbivisord/src/control.rs`.
