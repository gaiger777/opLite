# login-policy

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 13, 127, 193 · 안내서 `docs/guide/access.md#로그인과-세션`

## Purpose

로그인 정책은 로컬 사용자의 비밀번호 규칙과 사용 기간, 이어서 틀린 로그인의 시도 제한과 계정 잠금, 웹 세션의 유휴 끊기, 로그인 경고문을
정한다. 보안 규정을 맞추려는 관리자가 클러스터 설정 `passwords`·`sessions`·`login_notice`로 바꾸고, 모든 노드가 같은 정책으로 로그인과
세션을 판정한다. 잠긴 계정은 관리자가 API·CLI·웹으로 풀고, 관리자가 모두 잠기면 노드의 root가 제어 소켓으로 푼다.

## Requirements

### Requirement: 정책 절은 통째로 바꾼다

API는 `PATCH /settings`의 `passwords`와 `sessions`를 절 전체로 받아 주지 않은 칸을 기본값으로 채우고 모든 칸이 기본값이면 저장된 절을 지우며,
`login_notice`는 준 객체로 통째로 바꾸고 `null`이면 지워야 한다(SHALL).

#### Scenario: 한 칸만 담은 `passwords`

- **GIVEN** 저장된 `passwords`의 `min_length`가 12이고 `max_age_days`가 30이다
- **WHEN** 관리자가 `{"passwords": {"min_length": 14}}`를 보낸다
- **THEN** 200이고 `min_length`는 14, `max_age_days`는 기본값 90이다

#### Scenario: 기본값으로 되돌리기

- **WHEN** 관리자가 `{"passwords": {}}`와 `{"sessions": {}}`를 차례로 보낸다
- **THEN** 둘 다 200이고 저장된 설정에 `passwords`와 `sessions`가 없다

#### Scenario: 경고문 지우기

- **GIVEN** 경고문이 있다
- **WHEN** 관리자가 `{"login_notice": null}`을 보낸다
- **THEN** 200이고 `GET /auth/login-notice`의 `text`는 빈 값이다

### Requirement: 정책의 숫자는 정한 범위 안이어야 한다

API는 `passwords`나 `sessions`의 칸이 정한 범위를 벗어나면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 칸마다의 기본값과 범위

- **WHEN** 정책을 정하지 않은 클러스터에서 정책을 읽거나 바꾼다
- **THEN** 기본값과 받는 범위는 `min_length` 10(8~128), `min_classes` 2(1~4), `history` 5(0~24), `max_age_days` 90(0~3650),
  `lockout_threshold` 5(0 또는 3~100), `lockout_minutes` 30(0~1440), `idle_minutes` 30(0 또는 5~1440)이다

#### Scenario: 범위 밖의 값

- **WHEN** 관리자가 `{"passwords": {"lockout_threshold": 2}}`와 `{"sessions": {"idle_minutes": 4}}`를 차례로 보낸다
- **THEN** 둘 다 400 `invalid_request`이고 메시지는 `passwords.lockout_threshold must be 0 or 3-100`, `sessions.idle_minutes must be 0 or 5-1440`이다

### Requirement: 웹의 정책 카드는 서버와 같은 범위로 먼저 검사하고 절마다 저장한다

웹은 `/settings/security`의 비밀번호·세션·로그인 경고문 카드에서 바꾼 카드마다 그 절 전체를 `PATCH /settings`로 저장하고, 범위 밖의 숫자나 2000자를
넘는 경고문이 하나라도 있으면 바꾼 카드를 하나도 보내지 않아야 한다(SHALL).

#### Scenario: 한 칸만 바꾼다

- **GIVEN** 정책을 정하지 않은 클러스터다
- **WHEN** 관리자가 비밀번호 카드의 최소 길이를 12로 바꾸고 저장한다
- **THEN** `passwords`의 여섯 칸을 모두 담아 보낸다(`min_length`는 12, 나머지는 기본값)
- **AND** 바꾸지 않은 `sessions`와 `login_notice`는 보내지 않는다

#### Scenario: 범위 밖의 값이 섞였다

- **WHEN** 최소 길이를 12로 바꾸고 유휴 시간에 4를 넣은 채 저장한다
- **THEN** 저장 막대가 세션 카드의 입력이 틀렸다고 알리고, 비밀번호 카드도 저장하지 않는다

#### Scenario: 경고문을 비운다

- **WHEN** 경고문을 비우거나 공백만 남기고 저장한다
- **THEN** `login_notice: null`을 보낸다
- **AND** "동의 받기"와 "노드에도 보이기"는 경고문에 글이 있을 때만 보인다

### Requirement: 기능을 모르는 노드가 있으면 사용자 기록에 정책 상태를 쓰지 않는다

API는 `login-policy`를 알리지 않은 노드가 하나라도 있으면 비밀번호를 바꾼 때·이력·다음 로그인에 바꾸기 표시와 실패 수·잠금을 쓰지 않고 비밀번호
바꾸기를 강제하지도 않으며, 새 비밀번호의 길이·종류·재사용 검사와 유휴 끊기는 그대로 해야 한다(SHALL).

#### Scenario: 섞인 판에서 사용자를 만들고 틀린다

- **GIVEN** `login-policy`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `must_change_password: true`로 사용자를 만들고, 그 이름으로 세 번 틀리게 로그인한다
- **THEN** 만들기는 201이고 그 사용자의 기록에 바꾼 때도 바꾸기 표시도 실패 수도 없다

#### Scenario: 섞인 판의 약한 비밀번호

- **GIVEN** `login-policy`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 5글자 비밀번호로 사용자를 만든다
- **THEN** 400이다

#### Scenario: 바꾸기 표시가 이미 있다

- **GIVEN** 다음 로그인에 바꾸기로 표시된 사용자가 있고, 그 뒤 `login-policy`를 알리지 않은 노드가 합류했다
- **WHEN** 그 사용자의 세션으로 `GET /vms`를 부른다
- **THEN** 403 `password_change_required`로 막지 않는다

#### Scenario: 섞인 판에서 자기 비밀번호를 바꾼다

- **GIVEN** `login-policy`를 알리지 않은 노드가 있다
- **WHEN** 사용자가 자기 비밀번호를 지금 것과 같은 값으로, 이어서 새 값으로 바꾼다
- **THEN** 앞의 것은 400 `password_reused`이고 뒤의 것은 200이며, 앞 비밀번호는 이력에 더해지지 않는다

### Requirement: 새 비밀번호는 정한 길이와 문자 종류를 채운다

API는 로컬 사용자의 비밀번호를 새로 정하는 요청에서 글자 수가 `min_length`보다 적거나 1024를 넘거나, 영대문자·영소문자·숫자·그 밖의 네 종류 가운데
`min_classes`가지를 섞지 않았으면 400 `weak_password`로 거절해야 한다(SHALL).

#### Scenario: 기본 정책에서 약한 비밀번호

- **WHEN** 관리자가 7글자 비밀번호, 영소문자만 15글자, 숫자만 13글자로 차례로 사용자를 만든다
- **THEN** 모두 400 `weak_password`다

#### Scenario: 한글이 든 비밀번호

- **WHEN** 비밀번호의 길이와 종류를 센다
- **THEN** 길이는 바이트가 아니라 글자로 세고, 한글은 특수문자와 같은 "그 밖" 한 종류로 센다

#### Scenario: 정책을 올린 뒤의 로그인

- **GIVEN** 10글자 비밀번호를 쓰는 사용자가 있다
- **WHEN** 관리자가 `min_length`를 12로 올리고 그 사용자가 쓰던 비밀번호로 로그인한다
- **THEN** 200이다(정책은 새로 정하는 비밀번호에만 건다)

### Requirement: 자기 비밀번호는 지금 것과 최근 것을 다시 쓰지 못한다

API는 사용자가 자기 비밀번호를 바꿀 때 현재 비밀번호를 확인한 뒤 새 비밀번호가 지금 비밀번호이거나 앞서 쓴 `history`개 가운데 하나이면 400
`password_reused`로 거절해야 한다(SHALL).

#### Scenario: 지금 비밀번호와 바로 앞 비밀번호

- **GIVEN** 사용자가 첫 비밀번호를 둘째 비밀번호로 바꿨다
- **WHEN** 자기 비밀번호를 둘째 것으로, 다시 첫째 것으로 바꾸려 한다
- **THEN** 둘 다 400 `password_reused`다

#### Scenario: `history`가 0이다

- **GIVEN** `history`가 0이다
- **WHEN** 사용자가 자기 비밀번호를 지금 것과 같은 값으로 바꾸려 한다
- **THEN** 400 `password_reused`다(지금 비밀번호는 늘 막고 앞선 것만 풀린다)

#### Scenario: 관리자가 정한다

- **WHEN** 관리자가 다른 사용자의 비밀번호를 그 사용자가 앞서 쓴 비밀번호로 정한다
- **THEN** 200이다(재사용 여부를 알리지 않아 남의 옛 비밀번호를 맞춰 볼 수 없다)

#### Scenario: 이력의 저장

- **WHEN** 비밀번호를 바꾼 사용자를 `GET /users`로 읽는다
- **THEN** 이력은 새것부터 `history`개까지 argon2 해시로만 저장되고 응답에는 이력도 해시도 없다

### Requirement: 사용 기간이 지난 비밀번호는 바꿔야 한다

API는 로컬 사용자의 비밀번호를 바꾼 지 `max_age_days`일이 지났으면 그 사용자를 비밀번호를 바꿔야 하는 사용자로 보고, 바꾼 때를 모르는 비밀번호는
다음에 맞게 로그인한 때부터 기간을 세야 한다(SHALL).

#### Scenario: 90일이 지났다

- **GIVEN** `max_age_days`가 90이고 비밀번호를 바꾼 지 91일이 됐다
- **WHEN** 사용자가 로그인해 `GET /vms`를 부른다
- **THEN** 로그인은 200이고 `GET /vms`는 403 `password_change_required`다
- **AND** `GET /auth/whoami`의 `password_expires_at`은 지난 시각이다

#### Scenario: 업그레이드 전에 정한 비밀번호

- **GIVEN** 바꾼 때가 적히지 않은 비밀번호를 쓰는 사용자가 있다
- **WHEN** 그 비밀번호로 로그인한다
- **THEN** 바꾸기를 요구하지 않고, 로그인을 마친 뒤 바꾼 때로 지금을 적는다

#### Scenario: 걸지 않는 경우

- **WHEN** `max_age_days`가 0이거나 사용자가 LDAP·OIDC·SAML 영역의 외부 사용자다
- **THEN** 바꾼 때와 상관없이 바꾸기를 요구하지 않는다

#### Scenario: 이미 연 세션

- **GIVEN** 비밀번호를 바꾼 지 40일이 된 사용자가 로그인해 있다
- **WHEN** 관리자가 `max_age_days`를 30으로 줄인 뒤 그 세션으로 `GET /vms`를 부른다
- **THEN** 다시 로그인하지 않아도 403 `password_change_required`다(요청마다 지금 정책과 시각으로 본다)

#### Scenario: whoami가 알리는 값

- **WHEN** 로컬 사용자가 `GET /auth/whoami`를 부른다
- **THEN** `password_expires_at`은 바꾼 때에 `max_age_days`일을 더한 시각이고, API 토큰으로 불러도 있다
- **AND** 바꾼 때를 모르거나 `max_age_days`가 0이거나 외부 사용자이면 이 칸이 없다
- **AND** `password_change_required`는 쿠키 세션이고 모든 노드가 `login-policy`를 알릴 때만 `true`로 나온다

### Requirement: 비밀번호를 바꿔야 하는 세션은 바꾸기에 필요한 요청만 쓴다

API는 비밀번호를 바꿔야 하는 사용자의 쿠키 세션이 `GET /auth/whoami`, `GET /auth/password-policy`, `GET /auth/login-notice`, `POST /auth/logout`,
자기 자신의 `PUT /users/{key}`가 아닌 인증이 필요한 요청을 보내면 403 `password_change_required`로 거절해야 한다(SHALL).

#### Scenario: 다른 요청

- **GIVEN** 관리자가 비밀번호를 정해 준 `dave`가 로그인했다
- **WHEN** `GET /auth/whoami`와 `GET /vms`를 차례로 부른다
- **THEN** 앞의 것은 200이고 `password_change_required`가 `true`이며, 뒤의 것은 403 `password_change_required`다

#### Scenario: 남의 비밀번호와 자기 삭제

- **WHEN** 그 세션으로 `PUT /users/bob`이나 `DELETE /users/dave`를 부른다
- **THEN** 403 `password_change_required`다

#### Scenario: API 토큰

- **GIVEN** 비밀번호를 바꿔야 하는 사용자의 API 토큰이 있다
- **WHEN** 그 토큰으로 `GET /vms`를 부른다
- **THEN** 이 규칙으로 막지 않는다

#### Scenario: 웹

- **WHEN** `password_change_required`가 `true`인 세션으로 웹을 연다
- **THEN** 웹은 비밀번호 바꾸기 대화상자만 보이고, 닫으면 로그아웃한다

### Requirement: 비밀번호 정책은 로그인한 누구나 읽는다

API는 인증된 주체라면 역할과 상관없이 `GET /auth/password-policy`에 지금의 비밀번호 정책 여섯 칸을 200으로 답해야 한다(SHALL).

#### Scenario: 조회자

- **WHEN** `viewer`가 `GET /auth/password-policy`를 부른다
- **THEN** 200이고 정책을 정하지 않은 클러스터의 `min_length`는 10이다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 부른다
- **THEN** 401 `unauthorized`다

#### Scenario: 웹의 먼저 검사

- **GIVEN** 정책을 정하지 않은 클러스터다
- **WHEN** 웹에서 자기 비밀번호를 바꾸거나, 사용자를 만들거나, 관리자가 남의 비밀번호를 다시 정한다
- **THEN** 새 비밀번호 칸의 도움말이 10자 이상과 2가지 이상을 알리고, 맞지 않으면 요청을 보내지 않는다
- **AND** 재사용은 서버만 보고, 정책을 읽지 못했으면 8자 이상인지만 본다

### Requirement: 이어서 틀린 로컬 로그인은 계정을 클러스터 전체에서 잠근다

API는 `lockout_threshold`가 0이 아니면 로컬 사용자의 로그인 비밀번호가 틀릴 때마다 클러스터에 저장한 그 사용자의 연속 실패 수를 하나 늘리고, 그 수가
`lockout_threshold`에 닿으면 계정을 잠그고 감사 로그에 `user.locked`를 남겨야 한다(SHALL).

#### Scenario: 문턱에 닿았다

- **GIVEN** `lockout_threshold`가 3이다
- **WHEN** 사용자 `carol`의 로그인이 세 번 이어서 틀린다
- **THEN** 세 번 모두 401이고 `carol`의 실패 수는 3이며 잠근 때가 적힌다
- **AND** 관리자의 `GET /users`에서 `carol`의 `locked`는 `true`이고, 감사 항목 `user.locked`의 설명은 `3 failed logins`다

#### Scenario: 여러 노드에서 한꺼번에 틀린다

- **WHEN** 두 노드에서 같은 사용자의 로그인이 동시에 틀린다
- **THEN** 노드는 읽은 revision이 그대로일 때만 실패 수를 쓰고, 어긋나면 다시 읽어 모두 8번까지 시도한다
- **AND** 이 쓰기는 응답을 기다리게 하지 않는다

#### Scenario: 세지 않는 실패

- **WHEN** `lockout_threshold`가 0일 때의 로그인, 외부 사용자의 로그인, 이미 잠긴 계정의 로그인, 자기 비밀번호를 바꿀 때의 현재 비밀번호, 2단계 인증의 본인 확인에 댄 비밀번호가 틀린다
- **THEN** 연속 실패 수는 늘지 않는다

#### Scenario: 클러스터에 쓸 수 없다

- **WHEN** 정족수가 없을 때 로그인이 틀린다
- **THEN** 응답은 그대로 401이고, 쓰지 못한 실패는 다시 쓰려 하지 않고 노드 로그에 `failed login not counted for the lockout` 경고만 남긴다
- **AND** 노드의 시도 제한은 이때도 그 실패를 센다

### Requirement: 잠긴 계정의 로그인은 틀린 비밀번호와 구별되지 않는다

API는 잠긴 로컬 계정의 로그인을 비밀번호가 맞는지와 상관없이 틀린 비밀번호와 같은 401 `invalid_credentials`로 거절해야 한다(SHALL).

#### Scenario: 잠긴 동안 맞는 비밀번호

- **GIVEN** `carol`의 계정이 잠겼고, 노드의 시도 제한에는 걸리지 않았다
- **WHEN** `carol`의 맞는 비밀번호로 로그인한다
- **THEN** 401 `invalid_credentials`이고 메시지는 `wrong username or password`다

#### Scenario: 응답 시간과 감사 로그

- **WHEN** 잠긴 계정이나 없는 사용자로 로그인한다
- **THEN** 노드는 실제 해시 대신 미리 만든 해시와 비교해 응답 시간을 맞춘다
- **AND** 잠긴 계정이면 감사 설명이 `username=carol locked`다

#### Scenario: 시도 제한과 함께 걸린다

- **GIVEN** 기본 정책에서 `carol`의 로그인이 한 IP에서 한 노드로 다섯 번 틀려 계정이 잠겼다
- **WHEN** 같은 IP에서 그 노드로 맞는 비밀번호로 로그인한다
- **THEN** 처음 30초는 429 `too_many_attempts`이고, 그 뒤에는 401 `invalid_credentials`다
- **AND** 잠긴 계정의 로그인은 비밀번호가 맞아도 시도 제한의 실패로 남아, 이 401 뒤에는 60초 동안 429다

#### Scenario: 이미 연 세션과 토큰

- **WHEN** 계정이 잠긴 사용자의 앞서 연 세션이나 API 토큰으로 요청한다
- **THEN** 잠금을 까닭으로 거절하지 않는다(잠금은 비밀번호 로그인만 막는다)

### Requirement: 잠금은 정한 시간 뒤 저절로 풀린다

API는 계정을 잠근 지 `lockout_minutes`분이 지나면 그 계정을 잠기지 않은 것으로 보고, `lockout_minutes`가 0이면 관리자나 노드의 root가 풀 때까지 잠긴
것으로 봐야 한다(SHALL).

#### Scenario: 30분

- **GIVEN** `lockout_minutes`가 30이고 계정을 잠근 지 31분이 지났다
- **WHEN** 맞는 비밀번호로 로그인한다
- **THEN** 200이다

#### Scenario: 풀린 뒤 다시 틀린다

- **GIVEN** 잠금이 시간이 지나 저절로 풀렸다
- **WHEN** 비밀번호가 한 번 틀린다
- **THEN** 실패 수는 1부터 다시 센다

#### Scenario: 잠금을 끈다

- **GIVEN** 잠긴 계정이 있다
- **WHEN** 관리자가 `lockout_threshold`를 0으로 바꾼다
- **THEN** 그 계정은 잠기지 않은 것으로 본다

### Requirement: 맞는 로그인은 연속 실패 수를 지운다

API는 로컬 사용자가 맞는 비밀번호로 로그인하면 저장된 연속 실패 수를 지우고, 문턱에 닿기 전의 실패 수는 시간이 지나도 줄이지 않아야 한다(SHALL).

#### Scenario: 한 번 틀린 뒤 맞는다

- **GIVEN** `erin`의 로그인이 한 번 틀려 실패 수가 1이다
- **WHEN** `erin`이 맞는 비밀번호로 로그인한다
- **THEN** 200이고 실패 수가 지워지며, 마지막 로그인 때의 기록은 남는다

#### Scenario: 정족수가 없다

- **WHEN** 클러스터에 정족수가 없을 때 맞는 비밀번호로 로그인한다
- **THEN** 로그인은 실패 수를 지우는 쓰기를 기다리지 않고 끝난다

#### Scenario: 오래된 실패

- **GIVEN** `lockout_threshold`가 5이고, 30일 전에 로그인이 네 번 이어서 틀린 뒤 로그인한 적이 없다
- **WHEN** 로그인이 한 번 더 틀린다
- **THEN** 실패 수가 5가 되어 계정이 잠긴다

#### Scenario: 둘째 단계가 남았다

- **GIVEN** 2단계 인증을 쓰는 사용자의 실패 수가 2다
- **WHEN** 맞는 비밀번호로 로그인하고 둘째 단계는 마치지 않는다
- **THEN** 실패 수는 지워진다

### Requirement: 관리자는 잠긴 계정을 바로 푼다

API는 모든 노드가 `login-policy`를 알리는 동안 `cluster.admin`이 있는 주체가 `POST /users/{key}/unlock`을 부르면 그 사용자의 잠금과 연속 실패 수를
지우고 요청을 처리한 노드의 시도 제한에서 그 사용자 이름의 기록을 지운 뒤, 잠기지 않은 계정이어도 200과 사용자 보기로 답해야 한다(SHALL).

#### Scenario: 풀고 다시 로그인한다

- **GIVEN** `lockout_minutes`가 0이고 `carol`의 계정이 잠겼다
- **WHEN** 관리자가 `POST /users/carol/unlock`을 부른다
- **THEN** 200이고 응답에 `locked`가 없으며, `carol`은 맞는 비밀번호로 로그인한다

#### Scenario: 거절

- **WHEN** `operator`가 부르거나, 관리자가 없는 사용자를 적는다
- **THEN** 차례로 403 `forbidden`, 404 `not_found`다

#### Scenario: 비밀번호를 다시 정한다

- **GIVEN** `carol`의 계정이 잠겼다
- **WHEN** 관리자가 `PUT /users/carol`로 새 비밀번호를 정한다
- **THEN** 200이고 응답의 `locked`는 `true`로 남으며, 새 비밀번호로 로그인해도 401 `invalid_credentials`다
- **AND** 잠금은 따로 풀거나 `lockout_minutes`가 지나야 풀린다

#### Scenario: 웹

- **WHEN** 관리자가 사용자 화면을 연다
- **THEN** 잠긴 사용자의 이름 옆에 잠김 표시가 있고, 잠긴 사용자의 행 메뉴에만 "잠금 풀기"가 있다

### Requirement: 노드의 root는 로그인 없이 잠긴 계정을 푼다

orbivisord는 자기를 실행한 사용자만 열 수 있는 제어 소켓의 `/v1/unlock-user`에 사용자 이름을 받으면 API 인증 없이 그 사용자의 잠금과 연속 실패 수를
지우고 그 일을 노드의 로그에 남겨야 한다(SHALL).

#### Scenario: 관리자가 모두 잠겼다

- **WHEN** 클러스터 멤버인 노드에서 `{"name": "admin"}`을 `POST /v1/unlock-user`로 보낸다
- **THEN** 200이고 본문은 `{"name": "admin"}`이며, 로그에 `account unlocked from the node control socket` 경고가 남는다
- **AND** 노드 메모리의 시도 제한은 그대로다

#### Scenario: 거절

- **WHEN** 없는 사용자를 적거나, 클러스터 멤버가 아닌 노드에서 부른다
- **THEN** 409이고 메시지는 `no user named "<이름>"`, `this node is not a member of a cluster`다

#### Scenario: 클러스터에 쓸 수 없다

- **WHEN** 정족수가 없는 노드에서 부른다
- **THEN** 400이고 메시지는 클러스터 쓰기가 낸 오류이며, 풀었다는 경고 로그는 남지 않는다

### Requirement: CLI는 API나 제어 소켓으로 계정을 푼다

CLI는 `user unlock <NAME>`을 받으면 저장된 로그인으로 `POST /users/{key}/unlock`을 부르고, `--local`이 있으면 로그인 정보 없이 이 노드의 제어 소켓에
요청해야 한다(SHALL).

#### Scenario: 원격으로 풀기

- **WHEN** 관리자로 로그인한 CLI에서 `orbivisorctl user unlock carol`을 돌린다
- **THEN** `user carol unlocked`를 출력한다

#### Scenario: 노드에서 풀기

- **WHEN** 로그인하지 않은 노드의 root가 `orbivisorctl user unlock admin --local`을 돌린다
- **THEN** `--socket`이나 환경 변수 `ORBIVISOR_SOCKET`으로 준 소켓에 요청하고 `user admin unlocked`를 출력한다
- **AND** 둘 다 없으면 `/run/orbivisor/orbivisord.sock`에, 그 파일이 없고 옛 `/run/opl/opld.sock`이 있으면 옛 소켓에 요청한다

### Requirement: 이어서 틀린 로그인은 노드마다 잠시 막는다

노드는 같은 사용자 이름과 IP에서 5번, 또는 같은 IP에서 20번 이어서 실패한 뒤의 로그인과 현재 비밀번호 확인을 비밀번호를 보지 않고 429
`too_many_attempts`로 거절해야 한다(SHALL).

#### Scenario: 다섯 번 틀린 뒤

- **GIVEN** 한 IP에서 `admin`의 로그인이 다섯 번 틀렸다
- **WHEN** 같은 IP에서 맞는 비밀번호로 로그인한다
- **THEN** 429 `too_many_attempts`이고 `Retry-After`는 1~30초이며 메시지에 `try again in N seconds`가 있다

#### Scenario: 이름을 바꿔 가며 틀린다

- **WHEN** 한 IP에서 서로 다른 이름으로 20번 틀린다
- **THEN** 그 IP의 로그인은 이름과 상관없이 30초 동안 429이고, 다른 IP는 막히지 않는다

#### Scenario: 한꺼번에 들어온 시도

- **WHEN** 한 IP에서 같은 이름의 틀린 로그인 20개가 동시에 들어온다
- **THEN** 5개만 비밀번호를 확인하고 15개는 429다(시도는 시작할 때 미리 실패로 센다)

#### Scenario: 다른 노드와 다시 시작

- **WHEN** 한 노드에서 막힌 이름과 IP로 다른 노드에 로그인하거나, 막은 노드의 orbivisord를 다시 시작한 뒤 로그인한다
- **THEN** 시도 기록은 그 노드의 메모리에만 있으므로 429가 아니다(계정 잠금은 클러스터에 남는다)

### Requirement: 풀린 뒤에도 틀리면 막는 시간이 두 배가 된다

노드는 시도 제한이 풀린 뒤의 실패마다 막는 시간을 30초에서 두 배씩 15분까지 늘리고, 막힌 동안의 시도는 세지 않으며, 마지막 시도 뒤 15분이 넘게 지난 기록은
지워야 한다(SHALL).

#### Scenario: 여섯 번째 실패

- **GIVEN** 다섯 번 틀려 30초 막혔고, 막힌 동안 열 번 더 시도했다
- **WHEN** 30초 뒤 다시 틀린다
- **THEN** 막힌 동안의 시도는 세지 않아 60초 막힌다

#### Scenario: 오래 틀린다

- **WHEN** 풀릴 때마다 다시 틀린다
- **THEN** 막는 시간은 15분을 넘지 않는다

### Requirement: 맞는 로그인은 그 이름과 IP의 시도 기록만 지운다

노드는 맞는 로그인에서 그 사용자 이름과 IP의 시도 기록을 지우고, IP의 기록에서는 그 시도 하나만 빼야 한다(SHALL).

#### Scenario: 네 번 틀린 뒤 맞는다

- **WHEN** `admin`이 네 번 틀리고 한 번 맞은 뒤 다시 네 번 틀리고 맞는 비밀번호로 로그인한다
- **THEN** 마지막 로그인은 200이다

#### Scenario: 자기 계정으로 IP의 기록을 지우려 한다

- **GIVEN** 한 IP에서 여러 이름으로 19번 틀렸다
- **WHEN** 그 IP에서 자기 계정으로 맞게 로그인한 뒤 다른 이름으로 한 번 더 틀린다
- **THEN** 그 IP가 30초 막힌다

#### Scenario: IP의 실패가 이미 한도에 닿았다

- **GIVEN** 한 IP가 20번 틀려 막혔다가 30초 뒤 풀렸다
- **WHEN** 그 IP에서 맞게 로그인한다
- **THEN** 그 IP는 다시 막히지 않는다
- **AND** 비밀번호를 확인하는 동안 다른 시도가 틀려 IP가 막혔으면 그 막힘은 남는다

### Requirement: 시도 제한은 정한 단위로 세고 기록 수를 제한한다

노드는 시도 제한에서 사용자 이름은 대소문자를 가리지 않고, IPv4로 매핑한 IPv6 주소는 IPv4로, 그 밖의 IPv6 주소는 /64 네트워크로 묶고, 사용자 이름으로
쓸 수 없는 이름은 IP로만 세며, 기록을 10,000개까지만 두어야 한다(SHALL).

#### Scenario: 쓸 수 없는 이름

- **WHEN** 한 IP에서 `no such user`처럼 이름 규칙에 맞지 않는 이름으로 20번 로그인한다
- **THEN** 401 `invalid_credentials`로 답하며 IP로만 세고, 그 뒤 그 IP의 `admin` 로그인은 429다

#### Scenario: LDAP 영역 로그인

- **WHEN** 영역 `corp`의 `alice`가 다섯 번 틀린다
- **THEN** `alice@corp`로 세어 그 뒤의 `alice`와 `ALICE`는 429이고, 로컬 사용자의 로그인은 막히지 않는다

#### Scenario: 기록이 넘친다

- **WHEN** 기록이 10,000개를 넘는다
- **THEN** 막혀 있지 않은 것 가운데 마지막 시도가 가장 오래된 것부터 버리고 막힌 기록은 남긴다

### Requirement: 활동이 없는 웹 세션은 끝난다

API는 `idle_minutes`가 0이 아니면 사용자 활동이 그만큼 없는 쿠키 세션의 요청을 401 `unauthorized`로 거절하고 그 세션을 지워야 한다(SHALL).

#### Scenario: 한도를 넘겼다

- **GIVEN** `idle_minutes`가 5이고 세션의 마지막 활동이 7분 전이다
- **WHEN** 그 세션으로 `GET /vms`를 부른다
- **THEN** 401이고 세션이 지워져, 나중에 한도를 늘려도 되살아나지 않는다

#### Scenario: 1분의 여유

- **WHEN** 클러스터에 저장한 세션의 유휴 시간을 본다
- **THEN** 마지막 활동은 1분에 한 번까지만 적으므로, 마지막으로 적은 때에서 `idle_minutes`에 1분을 더한 시간이 지나야 끝난다
- **AND** 노드의 메모리에만 있는 세션은 활동을 그때그때 적으므로 여유 없이 `idle_minutes`가 지나면 끝난다

#### Scenario: 걸지 않는 경우

- **WHEN** `idle_minutes`가 0이거나, API 토큰으로 온 요청이거나, 둘째 단계를 기다리는 세션이다
- **THEN** 유휴 시간으로 끝내지 않는다

#### Scenario: 화면에 알리는 값

- **WHEN** `idle_minutes`가 5인 클러스터에서 쿠키 세션으로 `GET /auth/whoami`를 부른다
- **THEN** `session_idle_minutes`는 5다(끔이거나 API 토큰이면 이 칸이 없다)

### Requirement: 자동 새로 고침은 활동으로 치지 않는다

API는 머리글 `Orbivisor-Idle: 1`이 있는 요청으로는 세션의 마지막 활동을 옮기지 않고, 그 머리글이 없는 요청은 활동으로 쳐야 한다(SHALL).

#### Scenario: 자동 새로 고침

- **GIVEN** 세션의 마지막 활동이 200초 전이고 `idle_minutes`가 5다
- **WHEN** `Orbivisor-Idle: 1`을 달아 `GET /vms`를 부른다
- **THEN** 200이고 마지막 활동은 그대로다

#### Scenario: 사용자의 요청

- **WHEN** 같은 세션으로 머리글 없이 `GET /vms`를 부른다
- **THEN** 200이고 마지막 활동이 지금으로 옮겨진다

#### Scenario: 웹이 머리글을 다는 때

- **WHEN** 키·포인터·휠·터치 입력이 1분 넘게 없는 웹이 공용 API 클라이언트로 요청을 보낸다
- **THEN** 요청에 `Orbivisor-Idle: 1`이 있고, 입력이 있은 지 1분이 되지 않았으면 없다
- **AND** 공용 클라이언트를 거치지 않는 실시간 갱신(`/watch`)의 WebSocket, 도우미 대화 스트림, 원격 클러스터 화면의 중계 요청에는 이 머리글이 없다

#### Scenario: 콘솔 화면의 입력

- **WHEN** 사용자가 웹의 VM 콘솔 화면에서 키를 누르거나 포인터를 움직인다
- **THEN** 콘솔이 이벤트의 전파를 막아도 웹은 입력으로 쳐 유휴 시간을 처음부터 다시 센다

### Requirement: 웹은 유휴로 끝나기 1분 전에 묻는다

웹은 사용자 입력이 없는 시간이 `session_idle_minutes`에서 1분을 뺀 만큼 지나면 계속 쓸지 묻고, 한도가 지나면 로그아웃한 뒤 로그인 화면에 그 까닭을
알려야 한다(SHALL).

#### Scenario: 계속 쓴다

- **GIVEN** `session_idle_minutes`가 2이고 입력이 70초 동안 없었다
- **WHEN** 뜬 대화상자에서 "계속 쓰기"를 누른다
- **THEN** 대화상자가 닫히고 로그인이 이어진다

#### Scenario: 한도가 지났다

- **WHEN** 입력이 121초 동안 없었다
- **THEN** 웹이 로그아웃하고 로그인 화면에 "오래 쓰지 않아 로그아웃했습니다. 다시 로그인하세요."를 보인다

#### Scenario: 다른 탭에서 일한다

- **GIVEN** 같은 브라우저의 두 탭 가운데 하나에만 입력이 있다
- **WHEN** 입력이 없는 탭의 한도가 지난다
- **THEN** 두 탭이 마지막 입력 시각을 나누므로 로그아웃하지 않는다

#### Scenario: 요청이 없는 화면에서 일한다

- **GIVEN** 입력은 이어지지만 API를 부르지 않는 화면이다
- **WHEN** 앞서 세션을 살린 때에서 5분이 지난다
- **THEN** 웹이 `GET /auth/whoami`를 불러 서버의 세션을 살린다("계속 쓰기"를 누르면 곧바로 부른다)

### Requirement: 경고문은 로그인하지 않고 읽는다

API는 인증 없는 `GET /auth/login-notice`에 경고문의 `text`와 `require_ack`를 200으로 답하고, 경고문이 없으면 빈 `text`와 `false`인 `require_ack`로 답해야
한다(SHALL).

#### Scenario: 경고문이 없다

- **WHEN** 인증 없이 `GET /auth/login-notice`를 부른다
- **THEN** 200이고 본문은 `{"text": "", "require_ack": false}`다

#### Scenario: 경고문이 있다

- **GIVEN** 관리자가 두 줄짜리 경고문을 `require_ack: true`로 정했다
- **WHEN** 인증 없이 부른다
- **THEN** `text`는 줄바꿈까지 그대로이고 `require_ack`는 `true`이며, 노드에도 보이는지(`nodes`)는 답에 없다

### Requirement: 경고문은 2000자까지의 제어 문자 없는 글이다

API는 `login_notice.text`가 비었거나 공백뿐이거나, 2000자를 넘거나, 줄바꿈(LF)과 탭이 아닌 제어 문자가 있으면 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: 받지 않는 글

- **WHEN** 관리자가 2001자, ESC 문자가 든 글, 공백 두 글자, 줄을 CRLF로 바꾼 글을 차례로 `login_notice.text`로 보낸다
- **THEN** 모두 400이다

### Requirement: 동의를 요구하는 경고문이 있으면 동의 없이 로그인하지 못한다

API는 경고문의 `require_ack`가 `true`이면 `acknowledge_notice`가 `true`가 아닌 `POST /auth/login`을 비밀번호를 보기 전에 400
`notice_not_acknowledged`로 거절하고, `ack=1`이 없는 OIDC·SAML 시작은 `/login?error=notice_not_acknowledged`로 돌려보내야 한다(SHALL).

#### Scenario: 동의 없는 비밀번호 로그인

- **GIVEN** `require_ack`가 `true`인 경고문이 있다
- **WHEN** 맞는 비밀번호로 `acknowledge_notice` 없이, 이어서 `acknowledge_notice: true`로 로그인한다
- **THEN** 앞의 것은 400 `notice_not_acknowledged`이고 뒤의 것은 200이다

#### Scenario: 동의 없는 SSO 로그인

- **WHEN** 같은 클러스터에서 `GET /auth/oidc/okta/start`를 `ack` 없이 부른다
- **THEN** 302이고 `Location`은 `/login?error=notice_not_acknowledged`다

#### Scenario: SAML 로그인과 경고문

- **GIVEN** `require_ack`가 `true`이고 SAML 영역 `corp`가 있다
- **WHEN** `GET /auth/saml/{realm}/start`를 `corp`에 대해 동의 없이 부른다
- **THEN** 302로 `/login?error=notice_not_acknowledged`에 보낸다. IdP에서 먼저 시작해 ACS가 동의 표시 없는 시작 주소로 돌려보내도 같다
- **AND** 웹에서 동의하면 `/api/v1/auth/saml/corp/start?ack=1` 링크가 열리고 시작 요청은 IdP 주소로 302한다

#### Scenario: 웹 로그인 화면

- **WHEN** 웹 로그인 화면을 연다
- **THEN** 경고문이 HTML이 아닌 글 그대로 보이고, 동의를 체크하기 전에는 로그인 단추와 SSO 단추가 눌리지 않는다
- **AND** 동의를 요구하지 않으면 로그인 요청에 `acknowledge_notice`를 담지 않는다

### Requirement: 노드에도 보이기를 켜면 콘솔과 SSH 로그인 앞에 경고문을 둔다

orbivisord는 Linux에서 `login_notice.nodes`가 `true`이면 위트니스까지 노드마다 경고문을 `/etc/issue`와 `/etc/issue.net`에 쓰고 sshd 드롭인
`/etc/ssh/sshd_config.d/00-orbivisor-banner.conf`로 `Banner`를 걸어야 한다(SHALL).

#### Scenario: 글을 쓴다

- **WHEN** `C:\x`가 든 경고문을 노드에 맞춘다
- **THEN** `/etc/issue.net`에는 글 그대로, `/etc/issue`에는 `\`를 두 번 적어 쓰고, 드롭인의 `Banner`는 `issue.net`을 가리키며, 도는 SSH 서비스를 다시
  읽힌다
- **AND** 글이 줄바꿈으로 끝나지 않으면 두 파일의 끝에 줄바꿈을 하나 더한다

#### Scenario: sshd가 드롭인을 받지 않는다

- **WHEN** 드롭인을 쓴 뒤 `sshd -t`가 실패한다
- **THEN** 드롭인을 지우고 sshd를 다시 읽히지 않으며, 노드 로그에 `sshd rejects the banner drop-in, so it was removed`가 든 경고를 남긴다

#### Scenario: 맞추는 때

- **WHEN** 경고문이 바뀌거나 누가 노드의 파일을 고친다
- **THEN** 일반 노드는 바뀐 설정을 5초마다 도는 검사에서, 고친 파일을 60초마다 다시 맞추고, 위트니스는 둘 다 60초마다 맞춘다

### Requirement: 노드의 경고문을 끄면 처음 파일로 되돌린다

orbivisord는 경고문을 처음 쓰기 전의 `/etc/issue`와 `/etc/issue.net`을 데이터 디렉터리의 `banner-originals`에 한 번 남겨 두고, `nodes`가 꺼지거나 경고문이
지워지면 드롭인을 지우고 두 파일을 처음대로 되돌려야 한다(SHALL).

#### Scenario: 되돌리기

- **GIVEN** 처음에 `/etc/issue`는 있고 `/etc/issue.net`은 없었다
- **WHEN** 경고문을 켰다가 끈다
- **THEN** `/etc/issue`는 처음 내용이고 `/etc/issue.net`과 드롭인과 `banner-originals`는 없다

#### Scenario: 꾸러미 파일을 가리키는 링크

- **GIVEN** `/etc/issue.net`이 꾸러미의 파일을 가리키는 심볼릭 링크다
- **WHEN** 경고문을 켰다가 끈다
- **THEN** 꾸러미의 파일은 한 번도 바뀌지 않고, 끈 뒤 `/etc/issue.net`은 다시 그 링크다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 정책 절은 통째로 바꾼다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::PasswordPolicy` `crates/orbivisor-types/src/settings.rs::SessionPolicy` | — | 코드 |
| 정책의 숫자는 정한 범위 안이어야 한다 | `crates/orbivisor-types/src/settings.rs::PasswordPolicy` `crates/orbivisor-types/src/settings.rs::SessionPolicy` `crates/orbivisor-api/src/settings.rs::patch_settings` | — | 코드 |
| 웹의 정책 카드는 서버와 같은 범위로 먼저 검사하고 절마다 저장한다 | `web/src/accounts/LoginPolicyCards.tsx::PasswordPolicyCard` `web/src/accounts/LoginPolicyCards.tsx::SessionPolicyCard` `web/src/accounts/LoginPolicyCards.tsx::LoginNoticeCard` `web/src/accounts/LoginPolicyCards.tsx::validNumber` `web/src/accounts/TwoFactorPages.tsx::SecurityPage` `web/src/settings/draft.tsx::SettingsDraftProvider` | — | 코드 |
| 기능을 모르는 노드가 있으면 사용자 기록에 정책 상태를 쓰지 않는다 | `crates/orbivisor-api/src/login_policy.rs::enabled` `crates/orbivisor-api/src/login_policy.rs::record_change` `crates/orbivisor-api/src/login_policy.rs::record_failure` `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-types/src/node.rs::LOGIN_POLICY` | `crates/orbivisor-api/tests/login_policy.rs::mixed_versions_do_not_write_the_new_fields` | 시험 |
| 새 비밀번호는 정한 길이와 문자 종류를 채운다 | `crates/orbivisor-api/src/login_policy.rs::check_new_password` `crates/orbivisor-types/src/settings.rs::check_password` `crates/orbivisor-types/src/settings.rs::password_classes` `crates/orbivisor-types/src/settings.rs::MAX_PASSWORD_LEN` | `crates/orbivisor-api/tests/login_policy.rs::passwords_follow_the_policy_and_are_not_reused` `crates/orbivisor-api/src/login_policy.rs::new_password_is_checked_for_strength_and_reuse` | 시험 |
| 자기 비밀번호는 지금 것과 최근 것을 다시 쓰지 못한다 | `crates/orbivisor-api/src/login_policy.rs::check_new_password` `crates/orbivisor-api/src/login_policy.rs::record_change` `crates/orbivisor-api/src/users.rs::update_user` | `crates/orbivisor-api/tests/login_policy.rs::passwords_follow_the_policy_and_are_not_reused` `crates/orbivisor-api/src/login_policy.rs::new_password_is_checked_for_strength_and_reuse` | 시험 |
| 사용 기간이 지난 비밀번호는 바꿔야 한다 | `crates/orbivisor-api/src/login_policy.rs::change_required` `crates/orbivisor-types/src/settings.rs::expired` `crates/orbivisor-api/src/login_policy.rs::record_success` `crates/orbivisor-api/src/users.rs::whoami` | `crates/orbivisor-api/tests/login_policy.rs::a_required_change_blocks_everything_else` `crates/orbivisor-api/src/login_policy.rs::change_is_required_by_flag_or_age_for_local_users_only` | 시험 |
| 비밀번호를 바꿔야 하는 세션은 바꾸기에 필요한 요청만 쓴다 | `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/login_policy.rs::allowed_while_changing` `crates/orbivisor-api/src/login_policy.rs::change_required_error` `web/src/auth/RequireAuth.tsx::PasswordChangeRequired` | `crates/orbivisor-api/tests/login_policy.rs::a_required_change_blocks_everything_else` `crates/orbivisor-api/src/login_policy.rs::only_self_service_paths_are_open_while_changing` `web/src/auth/LoginPolicy.test.tsx` | 시험 |
| 비밀번호 정책은 로그인한 누구나 읽는다 | `crates/orbivisor-api/src/login_policy.rs::password_policy` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `web/src/accounts/password.ts::passwordErrors` `web/src/accounts/password.ts::usePasswordPolicy` | `crates/orbivisor-api/tests/login_policy.rs::passwords_follow_the_policy_and_are_not_reused` | 시험 |
| 이어서 틀린 로컬 로그인은 계정을 클러스터 전체에서 잠근다 | `crates/orbivisor-api/src/login_policy.rs::record_failure` `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-types/src/auth.rs::Lockout` | `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` | 시험 |
| 잠긴 계정의 로그인은 틀린 비밀번호와 구별되지 않는다 | `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-api/src/users.rs::wrong_credentials` `crates/orbivisor-api/src/auth.rs::dummy_hash` `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/limit.rs::begin_keys` | `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` | 시험 |
| 잠금은 정한 시간 뒤 저절로 풀린다 | `crates/orbivisor-api/src/login_policy.rs::is_locked` `crates/orbivisor-types/src/auth.rs::locked` `crates/orbivisor-api/src/login_policy.rs::record_failure` | `crates/orbivisor-api/src/login_policy.rs::lock_expires_unless_minutes_is_zero` `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` | 시험 |
| 맞는 로그인은 연속 실패 수를 지운다 | `crates/orbivisor-api/src/login_policy.rs::record_success` `crates/orbivisor-api/src/login_policy.rs::update_status` `crates/orbivisor-api/src/login_policy.rs::record_failure` `crates/orbivisor-api/src/users.rs::login` | `crates/orbivisor-api/tests/login_policy.rs::logins_are_recorded_for_the_user_alone` | 시험 |
| 관리자는 잠긴 계정을 바로 푼다 | `crates/orbivisor-api/src/login_policy.rs::unlock_user` `crates/orbivisor-api/src/limit.rs::forget_user` `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `web/src/accounts/UsersPage.tsx::UsersPage` | `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` | 시험 |
| 노드의 root는 로그인 없이 잠긴 계정을 푼다 | `crates/orbivisord/src/control.rs::router` `crates/orbivisord/src/control.rs::serve` `crates/orbivisord/src/control.rs::failed` `crates/orbivisord/src/main.rs::unlock_user` `crates/orbivisord/src/main.rs::become_member` | — | 코드 |
| CLI는 API나 제어 소켓으로 계정을 푼다 | `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/cli.rs::UserCmd` `crates/orbivisorctl/src/client.rs::local` `crates/orbivisorctl/src/cli.rs::LocalArgs` `crates/orbivisorctl/src/cli.rs::default_socket` | — | 코드 |
| 이어서 틀린 로그인은 노드마다 잠시 막는다 | `crates/orbivisor-api/src/limit.rs::begin_keys` `crates/orbivisor-api/src/limit.rs::USER_FAILURES` `crates/orbivisor-api/src/limit.rs::IP_FAILURES` `crates/orbivisor-api/src/limit.rs::too_many_attempts` `crates/orbivisor-api/src/users.rs::login_local` `crates/orbivisor-api/src/users.rs::login_realm` `crates/orbivisor-api/src/users.rs::update_user` | `crates/orbivisor-api/tests/auth.rs::repeated_login_failures_are_throttled` `crates/orbivisor-api/tests/auth.rs::concurrent_logins_do_not_pass_the_limit` `crates/orbivisor-api/tests/auth.rs::current_password_check_is_throttled_with_login` `crates/orbivisor-api/src/limit.rs::ip_is_locked_after_twenty_failures_across_users` | 시험 |
| 풀린 뒤에도 틀리면 막는 시간이 두 배가 된다 | `crates/orbivisor-api/src/limit.rs::begin_keys` `crates/orbivisor-api/src/limit.rs::FIRST_LOCK` `crates/orbivisor-api/src/limit.rs::MAX_LOCK` `crates/orbivisor-api/src/limit.rs::IDLE` | `crates/orbivisor-api/src/limit.rs::continued_failures_double_the_lock_up_to_fifteen_minutes` `crates/orbivisor-api/src/limit.rs::blocked_attempts_are_not_recorded` `crates/orbivisor-api/src/limit.rs::idle_records_are_dropped` | 시험 |
| 맞는 로그인은 그 이름과 IP의 시도 기록만 지운다 | `crates/orbivisor-api/src/limit.rs::success` | `crates/orbivisor-api/src/limit.rs::success_takes_back_only_its_own_attempt_from_the_ip_record` `crates/orbivisor-api/src/limit.rs::success_above_the_ip_limit_does_not_lock_the_ip_again` `crates/orbivisor-api/src/limit.rs::success_keeps_a_lock_set_by_a_concurrent_attempt` `crates/orbivisor-api/tests/auth.rs::successful_login_resets_failures` | 시험 |
| 시도 제한은 정한 단위로 세고 기록 수를 제한한다 | `crates/orbivisor-api/src/limit.rs::counted_ip` `crates/orbivisor-api/src/limit.rs::begin_ip` `crates/orbivisor-api/src/limit.rs::MAX_ENTRIES` `crates/orbivisor-api/src/users.rs::login_realm` | `crates/orbivisor-api/src/limit.rs::ipv6_is_counted_per_slash_64_and_mapped_ipv4_as_ipv4` `crates/orbivisor-api/src/limit.rs::record_count_is_capped_by_dropping_the_oldest_unlocked` `crates/orbivisor-api/tests/auth.rs::impossible_user_names_count_only_against_the_ip` `crates/orbivisor-api/tests/ldap_login.rs::realm_logins_are_throttled_by_the_external_name` | 시험 |
| 활동이 없는 웹 세션은 끝난다 | `crates/orbivisor-api/src/auth.rs::find_session_any` `crates/orbivisor-api/src/auth.rs::idle_limit` `crates/orbivisor-api/src/auth.rs::end_idle_session` `crates/orbivisor-api/src/auth.rs::SESSION_TOUCH_INTERVAL` `crates/orbivisor-api/src/users.rs::whoami` | `crates/orbivisor-api/tests/login_policy.rs::idle_sessions_end` | 시험 |
| 자동 새로 고침은 활동으로 치지 않는다 | `crates/orbivisor-api/src/auth.rs::idle_request` `crates/orbivisor-api/src/auth.rs::authenticate` `web/src/api/client.ts::unauthorized` `web/src/auth/activity.ts::isIdle` `web/src/auth/activity.ts::markActive` | `crates/orbivisor-api/tests/login_policy.rs::idle_sessions_end` `web/src/auth/LoginPolicy.test.tsx` | 시험 |
| 웹은 유휴로 끝나기 1분 전에 묻는다 | `web/src/auth/IdleGuard.tsx::IdleGuard` `web/src/auth/IdleGuard.tsx::KEEPALIVE_MS` `web/src/auth/activity.ts::lastActivity` `web/src/pages/LoginPage.tsx::LoginPage` | `web/src/auth/LoginPolicy.test.tsx` | 시험 |
| 경고문은 로그인하지 않고 읽는다 | `crates/orbivisor-api/src/login_policy.rs::login_notice` `crates/orbivisor-api/src/login_policy.rs::LoginNoticeView` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/login_policy.rs::the_login_notice_is_shown_and_acknowledged` | 시험 |
| 경고문은 2000자까지의 제어 문자 없는 글이다 | `crates/orbivisor-types/src/settings.rs::LoginNotice` `crates/orbivisor-types/src/settings.rs::MAX_LOGIN_NOTICE` | `crates/orbivisor-api/tests/login_policy.rs::the_login_notice_is_shown_and_acknowledged` | 시험 |
| 동의를 요구하는 경고문이 있으면 동의 없이 로그인하지 못한다 | `crates/orbivisor-api/src/login_policy.rs::check_acknowledged` `crates/orbivisor-api/src/users.rs::login` `crates/orbivisor-api/src/oidc_login.rs::oidc_start` `web/src/pages/LoginPage.tsx::LoginPage` `crates/orbivisor-api/src/saml_login.rs::saml_start` `crates/orbivisor-api/src/saml_login.rs::saml_acs` `crates/orbivisor-api/src/oidc_login.rs::acknowledged` | `crates/orbivisor-api/tests/login_policy.rs::the_login_notice_is_shown_and_acknowledged` `web/src/auth/LoginPolicy.test.tsx` `crates/orbivisor-api/tests/saml_login.rs::the_login_notice_must_be_acknowledged` | 시험 |
| 노드에도 보이기를 켜면 콘솔과 SSH 로그인 앞에 경고문을 둔다 | `crates/orbivisord/src/lockdown.rs::reconcile_banner` `crates/orbivisord/src/lockdown.rs::banner_wanted` `crates/orbivisord/src/lockdown.rs::witness_pass` `crates/orbivisord/src/checks.rs::LockdownWatch` `crates/orbivisord/src/checks.rs::LOCKDOWN_EVERY` | `crates/orbivisord/src/lockdown.rs::banner_is_written_and_restored` | 시험 |
| 노드의 경고문을 끄면 처음 파일로 되돌린다 | `crates/orbivisord/src/lockdown.rs::reconcile_banner` `crates/orbivisord/src/lockdown.rs::BANNER_ORIGINALS` | `crates/orbivisord/src/lockdown.rs::banner_is_written_and_restored` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193의 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md` 4절이 SAML 시작과 IdP에서 시작한 로그인의 재시작을 더했다.
  - 계획 13(설계 `docs/superpowers/specs/2026-10-28-api-security-design.md` 2절)이 노드마다 따로 세는 로그인 시도 제한을 만들었다.
  - 계획 127(`docs/superpowers/plans/2026-12-18-plan127-compliance-gaps.md`의 127-2, 127-3, 127-4)이 비밀번호 정책, 계정 잠금, 유휴 끊기, 로그인 경고문과
    기능 `login-policy`를 만들었다. 같은 계획의 보안 검토(M1~M4, L1~L9)가 실패 수를 revision을 보고 쓰는 것, 잠긴 계정의 같은 401, `--local`, 탭끼리
    나누는 입력 시각, 관리자의 재사용 검사 제외, SSO의 동의 확인을 더했다.
- **실기 확인**: 계획 127에는 이 흐름을 실제 장비에서 확인했다는 기록도, 확인하지 못했다는 말도 없다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 계정 잠금 — 웹 문구가 "틀렸거나 계정이 잠겼습니다"다 — 웹의 `invalid_credentials` 문구는 "사용자 이름이나 비밀번호가
    틀렸습니다."이고 잠금을 말하는 문구는 없다(`web/src/i18n/ko.json`).
  - 계획 127-3 — 유휴로 끝난 세션은 401 `session_idle`이다 — 코드는 401 `unauthorized`다.
  - 계획 127-4 — 동의하면 감사 설명에 `notice=ack`를 적는다 — 코드는 적지 않는다.
  - 설계 `docs/superpowers/specs/2026-10-28-api-security-design.md` 2절 — 새 비밀번호의 길이를 먼저 보고, 짧으면 시도 제한을 보지도 세지도 않는다 —
    코드는 현재 비밀번호를 시도로 세어 확인한 뒤 새 비밀번호의 정책을 본다.
  - `docs/guide/access.md` 유휴 시간 끊기 — 서버는 1분 더 너그럽다 — 클러스터에 저장한 세션만 그렇고, 노드 메모리에만 있는 세션(섞인 판이나 정족수가 없을 때
    만든 것)은 한도에서 바로 끝난다.
  - 계획 127-3 — 웹은 유휴 정책을 `whoami.session.idle_minutes`로 받는다 — 칸 이름은 `session_idle_minutes`다.
  - 계획 127-4 — 경고문의 `text`가 빈 값이면 끔이다 — 코드는 빈 글을 400으로 거절하고 `login_notice: null`만 지운다.
  - `docs/guide/access.md` 비밀번호 정책 표의 `max_age_days`와 웹 도움말 — 사용 기간이 지나면 다음 로그인에 바꿔야 한다 — 요청마다 보므로 이미 연 세션도 다음
    요청부터 403 `password_change_required`다.
  - `docs/guide/access.md` 유휴 시간 끊기 — 웹은 1분 넘게 입력이 없을 때의 자동 새로 고침에 `Orbivisor-Idle: 1`을 단다 — 공용 API 클라이언트의 요청에만 단다.
    `/watch` WebSocket의 다시 잇기와 원격 클러스터 화면의 주기 읽기에는 없어 서버가 활동으로 친다.
  - `docs/guide/access.md` 비밀번호 정책의 섞인 판 — 새 노드는 기본 정책의 길이·종류만 본다 — 코드는 저장된 정책이 있으면 그것으로 보고, 자기 비밀번호의
    재사용도 본다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 기능을 모르는 노드가 있으면…: "바꾸기 표시가 이미 있다", "섞인 판에서 자기 비밀번호를 바꾼다". "섞인 판의 약한 비밀번호"는 시험이 상태 400만 본다. 실패 수가
    없는 것은 시험이 처음 볼 때 비어 있으면 지나가므로 늦게 쓰인 것을 놓칠 수 있다.
  - 새 비밀번호는…: 1024자 상한과 "정책을 올린 뒤의 로그인". "한글이 든 비밀번호"는 웹의 같은 셈만 시험이 있다.
  - 자기 비밀번호는…: "`history`가 0이다"와 이력이 `history`개까지인 것.
  - 사용 기간…: `max_age_days`가 0일 때, "이미 연 세션", "whoami가 알리는 값"(지난 시각이 나오는 것만 시험이 있다).
  - 비밀번호를 바꿔야 하는 세션은…: "API 토큰"(시험의 주석은 말하지만 단언은 없다), 닫으면 로그아웃하는 것.
  - 비밀번호 정책은…: "로그인하지 않았다". "웹의 먼저 검사"는 검사 함수만 `web/src/auth/LoginPolicy.test.tsx`가 본다.
  - 이어서 틀린 로컬 로그인은…: "여러 노드에서 한꺼번에 틀린다", "세지 않는 실패", "클러스터에 쓸 수 없다", 감사 설명의 글.
  - 잠긴 계정의 로그인은…: "응답 시간과 감사 로그", "시도 제한과 함께 걸린다", "이미 연 세션과 토큰".
  - 잠금은…: "풀린 뒤 다시 틀린다".
  - 맞는 로그인은 연속 실패 수를…: "정족수가 없다", "오래된 실패", "둘째 단계가 남았다".
  - 관리자는 잠긴 계정을…: "거절", "비밀번호를 다시 정한다", "웹", 시도 제한의 기록을 지우는 것.
  - 이어서 틀린 로그인은…: "다른 노드와 다시 시작".
  - 활동이 없는 웹 세션은…: "걸지 않는 경우", "1분의 여유"의 꼭 맞는 경계와 메모리에만 있는 세션.
  - 자동 새로 고침은…: "콘솔 화면의 입력", 공용 클라이언트를 거치지 않는 요청에 머리글이 없는 것.
  - 웹은 유휴로…: "다른 탭에서 일한다", "요청이 없는 화면에서 일한다".
  - 경고문은 2000자까지의…: CRLF.
  - 경고문은 로그인하지 않고…: `nodes`가 답에 없는 것.
  - 동의를 요구하는…: "동의 없는 SSO 로그인", 웹의 SSO 단추, IdP에서 재시작한 뒤 동의를 요구하는 연속 요청. 글을 HTML로 그리지 않는 것.
  - 노드에도 보이기…: "맞추는 때"와 위트니스, 끝에 줄바꿈을 더하는 것.
- **다루지 않는 것**:
  - 로그인·로그아웃·`GET /auth/whoami`의 나머지, 세션 쿠키와 최대 12시간 수명, 마지막 로그인 때의 기록 — `login-sessions`
  - 사용자 만들기·고치기·지우기와 `user create`·`user passwd`, `must_change_password`의 기본값과 바꾸기 표시를 적고 지우는 규칙, 현재 비밀번호 확인, 비밀번호를 바꾸면
    세션이 끝나는 것, 사용자 화면의 나머지 — `users`
  - 둘째 단계의 시도 제한과 대기 세션 — `two-factor`, 영역 로그인과 그 실패 가운데 무엇을 시도로 세는지 — `auth-realms`, SSO의 나머지 — `oidc-sso`·`saml-sso`
  - `PATCH /settings`의 공통 규칙, 섞인 판에서 `passwords`·`sessions`·`login_notice`가 409 `cluster_upgrading`인 것, 설정 바꾸기의 감사 설명 —
    `cluster-settings`, 설정 화면의 저장 막대 — `settings-ui`
  - `/settings/security`의 2단계 인증 카드와 관리자가 아닐 때의 화면 — `two-factor`, 토큰 정책 카드 — `api-tokens`
  - 이 세 절을 매니페스트로 바꾸거나 이력에서 되돌리면 `immutable`로 막히는 것 — `declarative-apply`와 `config-history`(뿌리는 대장 `Q-286`과 같은 목록이다)
  - `cluster.admin`이 있는지의 셈 — `effective-permissions`
  - 모르는 쿠키의 로그아웃을 그 주소의 로그인 실패로 세는 것, 비밀번호를 먼저 바꿔야 하는 사용자가 CLI로 로그인하지 못하는 것에 대한 의문 — `login-sessions`
  - 믿는 프록시 뒤의 클라이언트 주소 — `api-availability`, 세션이 끝난 콘솔을 닫는 것 — `vm-console`, 토큰의 기한과 범위 — `api-tokens`
  - 잠금 모드의 SSH·콘솔 막기와 비상 해제 — `lockdown`, 감사 로그의 저장과 조회 — `audit-log`, 제어 소켓의 나머지 경로 — `cluster-membership`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(중간): 동의를 요구하는 경고문이 있으면 CLI의 비밀번호 로그인과 원격 클러스터 토큰 받기가 되지 않는다. 지금 동작 — 둘 다 `acknowledge_notice`를
    보내지 않고 보낼 옵션도 없어 로그인이 400 `notice_not_acknowledged`로 거절되고, 원격 토큰 받기는 이것을 400 `remote_login_failed`로 알린다. CLI는 웹에서 만든 토큰(`login --token-file`)으로만 로그인한다. 의심하는 까닭 —
    안내서는 이 제한을 말하지 않고, 서버의 오류 글은 클라이언트가 보낼 수 없는 칸을 권한다. 앵커 — `crates/orbivisorctl/src/cli.rs::login`,
    `crates/orbivisor-api/src/remote_login.rs::login_error`, `crates/orbivisor-api/src/login_policy.rs::check_acknowledged`.
  - 결함 의심(중간): 정족수가 없으면 일하고 있는 사용자의 클러스터 세션도 유휴로 끊긴다. 지금 동작 — 마지막 활동은 클러스터에 써야 옮겨지는데 쓰기가 실패하면
    debug 로그만 남긴다. 정족수가 없는 동안이 마지막으로 적은 때부터 `idle_minutes`와 1분을 넘으면 요청이 401이 되어 다시 로그인해야 하고, 그때는 노드 메모리의
    세션을 받는다. 의심하는 까닭 — `create_session`의 주석은 장애 때도 관리자가 들어와 상태를 보게 메모리 세션을 준다고 하는데 이미 들어와 일하는 관리자는
    끊긴다. 의도라고 적은 문서를 찾지 못했다. 앵커 — `crates/orbivisor-api/src/auth.rs::touch_session`, `crates/orbivisor-api/src/auth.rs::find_session_any`.
  - 결함 의심(낮음): 웹을 쓰는 중에 비밀번호의 기간이 지나면 바꾸기 화면으로 넘어가지 않는다. 지금 동작 — 웹은 `whoami`를 처음 열 때와 로그인할 때만 상태에
    넣으므로, 그 뒤의 요청은 403 `password_change_required` 오류로 보이고 화면을 새로 고쳐야 바꾸기 대화상자가 뜬다. 의심하는 까닭 — 안내서는 그런 세션의
    웹이 바꾸기 화면만 보인다고 한다. 앵커 — `web/src/auth/AuthProvider.tsx::AuthProvider`, `web/src/auth/RequireAuth.tsx::RequireAuth`.
  - 결함 의심(낮음): 기능을 모르는 노드가 있으면 잠긴 계정을 API로 풀 수 없다. 지금 동작 — 로그인은 이미 적힌 잠금을 그대로 보아 401인데
    `POST /users/{key}/unlock`은 409 `cluster_upgrading`이고 정책 바꾸기도 409다. `lockout_minutes`가 0이면 노드의 root가 제어 소켓으로 풀 때까지 남는다.
    의심하는 까닭 — 같은 조건에서 비밀번호 바꾸기 강제는 풀리지 않는 상태를 피하려고 끈다(계획 127 보안 검토 L5). 앵커 —
    `crates/orbivisor-api/src/login_policy.rs::is_locked`, `crates/orbivisor-api/src/login_policy.rs::unlock_user`.
  - 의문(낮음): 관리자가 계정을 풀어도 다른 노드의 시도 제한은 남는다. 지금 동작 — 요청을 처리한 노드의 기록만 지워, 틀린 로그인을 받은 다른 노드에서는 최대
    15분까지 429일 수 있다. 앵커 — `crates/orbivisor-api/src/login_policy.rs::unlock_user`, `crates/orbivisor-api/src/limit.rs::forget_user`.
  - 결함 의심(낮음): 계정 풀기는 revision을 보지 않고 읽어 둔 사용자 상태를 통째로 쓴다. 지금 동작 — 그사이 적힌 마지막 로그인 때를 옛 값으로 덮을 수 있다.
    의심하는 까닭 — 같은 파일의 `update_status`는 바로 이 덮어쓰기를 막으려고 revision을 본다고 적었다. 앵커 —
    `crates/orbivisor-api/src/login_policy.rs::unlock_user`, `crates/orbivisord/src/main.rs::unlock_user`.
  - 의문(낮음): 섞인 판 동안 바꾼 비밀번호는 바꾼 때와 바꾸기 표시가 옛 값으로 남는다. 지금 동작 — 업그레이드가 끝나면 방금 바꾼 비밀번호도 기간이 지난 것이나
    바꿔야 하는 것으로 볼 수 있다. 업그레이드 뒤 다시 바꾸라는 안내는 찾지 못했다. 앵커 — `crates/orbivisor-api/src/login_policy.rs::record_change`.
  - 의문(낮음): `idle_minutes`가 5이고 세션이 노드 메모리에만 있으면, 요청을 보내지 않는 화면에서 입력 중인 사용자가 끊길 수 있다. 지금 동작 — 웹은 5분마다 세션을
    살리는데 메모리 세션에는 1분의 여유가 없다. 앵커 — `web/src/auth/IdleGuard.tsx::KEEPALIVE_MS`,
    `crates/orbivisor-api/src/auth.rs::find_session_any`.
  - 의문(낮음): 입력이 없는 웹에서도 서버가 활동으로 치는 자동 요청이 있다. 지금 동작 — `/watch` WebSocket과 도우미 대화 스트림을 다시 이을 때, 원격 클러스터 화면이
    VM 목록을 주기로 읽을 때는 `Orbivisor-Idle`이 없어 서버의 유휴 시간이 처음부터 다시 간다. 웹이 스스로 로그아웃하므로 탭이 제때 돌면 드러나지 않는다. 앵커 —
    `web/src/api/client.ts::unauthorized`, `web/src/api/LiveProvider.tsx::LiveProvider`, `web/src/assistant/sse.ts::readStream`, `web/src/remotes/remotes.ts::proxy`.
  - 결함 의심(대장 `Q-825`, 높음): 경고문 드롭인을 쓴 뒤 SSH에 다시 읽히지 못하면 다시 시도하지 않는다. 지금 동작 — 그 회차만 오류를 남기고, 다음 맞추기는 드롭인 글이 같아
    다시 읽히지 않은 채 오류 없이 끝난다. 끌 때도 드롭인을 지운 회차에만 다시 읽힌다. 도는 sshd는 앞의 설정을 쓴다. 의심하는 까닭 — 잠금 모드의 드롭인과 같은 꼴이다(`lockdown`).
    앵커 — `crates/orbivisord/src/lockdown.rs::reconcile_banner`.
  - 의문(낮음): 노드가 클러스터를 떠나거나 꾸러미를 지울 때 노드의 경고문을 되돌리는 코드를 찾지 못했다. 지금 동작 — `/etc/issue`, `/etc/issue.net`, sshd 드롭인이 남고
    `orbivisord lockdown release`도 잠금 모드만 되돌린다. `lockdown`의 잠금 모드에 대한 의문과 뿌리가 같다(대장 `Q-836`). 앵커 — `crates/orbivisord/src/member.rs::leave`,
    `crates/orbivisord/src/lockdown.rs::release`, `crates/orbivisord/src/lockdown.rs::reconcile_banner`.
  - 의문(낮음): 오래 걸리는 파일 올리기가 유휴 로그아웃으로 끊긴다. 지금 동작 — 올리는 동안 입력이 한도만큼 없으면 웹이 로그아웃하며 올리기를 멈추고, 1분 전의 물음에는
    올리는 중이라는 말이 없다. 로그아웃이 올리기를 멈추는 것은 의도지만 입력이 없는 동안의 올리기까지 뜻한 것인지 확인하지 못했다. 앵커 —
    `web/src/auth/IdleGuard.tsx::IdleGuard`, `web/src/auth/AuthProvider.tsx::AuthProvider`, `web/src/storage/upload.ts::resetUploads`.
