# users

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 5, 9, 13, 62, 102, 127, 151, 161, 193, 201 · 안내서 `docs/guide/access.md#로그인과-세션`

## Purpose

로컬 사용자는 Orbivisor가 비밀번호 해시와 전역 역할을 직접 갖는 계정(리소스 종류 `user`)이다. 관리자가 API·CLI·웹으로 계정을 만들고
역할을 바꾸고 비밀번호를 다시 정하고 지우며, 다른 사용자는 자기 비밀번호만 바꾼다. 클러스터에 관리자가 하나도 남지 않는 일과, 훔친
세션이나 남은 자격으로 계정을 계속 쓰는 일을 막는 규칙이 여기에 있다.

## Requirements

### Requirement: 사용자 목록과 만들기와 지우기는 관리 권한이 있어야 한다

API는 `GET /users`, `POST /users`, `DELETE /users/{key}`에 루트의 `cluster.admin`을 요구하고 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 관리자가 아닌 역할의 목록 읽기

- **WHEN** 전역 역할이 `viewer`인 사용자와 `operator`인 사용자가 저마다 `GET /users`를 부른다
- **THEN** 둘 다 403이다

#### Scenario: 관리자가 아닌 역할의 만들기

- **WHEN** 전역 역할이 `viewer`인 사용자가 `POST /users`를 부른다
- **THEN** 403이고 사용자는 만들어지지 않는다

### Requirement: 사용자 응답은 비밀번호 자료를 담지 않는다

API는 사용자를 돌려주는 응답에 비밀번호 해시와 앞선 비밀번호의 이력과 로그인한 때를 담지 않고, `GET /users`와 `PUT /users/{key}`의 응답에는
`id`·`name`·`revision`·`role`과 해당할 때만 `realm`·`two_factor`·`locked`·`password_change_required`·`password_changed_at`·`disabled`를 담아야 한다(SHALL).

#### Scenario: 목록에 해시가 없다

- **GIVEN** 비밀번호를 한 번 바꿔 이력이 있는 사용자 `bob`이 있다
- **WHEN** 관리자가 `GET /users`를 부른다
- **THEN** 200이고 본문 어디에도 argon2 해시가 없다

#### Scenario: 로그인한 때

- **GIVEN** 사용자 `erin`이 로그인한 적이 있다
- **WHEN** 관리자가 `GET /users`를 부른다
- **THEN** `erin`의 항목에 `last_login_at`·`previous_login_at`이 없다

#### Scenario: IdP에서 비활성화한 사용자

- **WHEN** 관리자가 SCIM으로 비활성화한 계정과 활성 계정을 `GET /users`로 조회한다
- **THEN** 비활성 계정에만 `disabled=true`가 있다

#### Scenario: 잠긴 사용자

- **GIVEN** `carol`이 로그인 실패로 잠겨 있다
- **WHEN** 관리자가 `GET /users`를 부른다
- **THEN** `carol`의 항목은 `locked`가 `true`이고, 잠기지 않은 사용자의 항목에는 `locked` 칸이 없다

#### Scenario: 2단계 인증을 쓰는 사용자

- **GIVEN** `alice`는 확인을 마친 TOTP나 패스키가 있고, `bob`은 TOTP를 등록하다 말아 아직 확인하지 않았다
- **WHEN** 관리자가 `GET /users`를 부른다
- **THEN** `alice`의 항목은 `two_factor`가 `true`이고 `bob`의 항목에는 `two_factor` 칸이 없다

### Requirement: 로컬 사용자 이름은 리소스 이름 규칙을 따르고 바뀌지 않는다

API는 `POST /users`의 `name`이 1~63자의 영문 소문자·숫자·`-`가 아니거나 `-`로 시작하거나 끝나거나 UUID로 읽히면 400 `invalid_request`로 거절하고,
`PUT /users/{key}`에는 이름을 바꾸는 칸을 받지 않아야 한다(SHALL).

#### Scenario: 맞지 않는 글자

- **WHEN** 관리자가 `name`을 `Bob!`으로 `POST /users`를 부른다
- **THEN** 400이다

#### Scenario: UUID 꼴 이름

- **WHEN** 관리자가 UUID 꼴의 `name`으로 `POST /users`를 부른다
- **THEN** 400이다(경로의 `{key}`가 이름인지 id인지 가릴 수 있어야 한다)

#### Scenario: 외부 사용자 꼴 이름

- **WHEN** 관리자가 `name`을 `alice@corp`로 `POST /users`를 부른다
- **THEN** 400이다(로컬 사용자는 영역의 외부 사용자와 이름이 겹치지 않는다)

#### Scenario: 이름 바꾸기

- **WHEN** 관리자가 `{"name": "alice2"}`로 `PUT /users/alice`를 부른다
- **THEN** 400 `invalid_request`이고 이름은 `alice`로 남는다

### Requirement: 이미 있는 이름으로는 만들지 못한다

API는 같은 이름의 사용자가 있으면 `POST /users`를 409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 같은 이름

- **GIVEN** 사용자 `alice`가 있다
- **WHEN** 관리자가 `name`을 `alice`로 `POST /users`를 부른다
- **THEN** 409 `name_taken`이고 있던 `alice`의 비밀번호와 역할은 그대로다

### Requirement: 사용자는 전역 역할 하나를 갖는다

API는 `POST /users`에 `role`을 반드시 요구하고, `POST /users`와 `PUT /users/{key}`의 `role`로 `admin`·`operator`·`viewer`·`auditor`·`none`만 받아야 한다(SHALL).

#### Scenario: 역할 없이 만들기

- **WHEN** 관리자가 `role` 없이 `POST /users`를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 모르는 역할

- **WHEN** 관리자가 `{"role": "log-reader"}`로 `PUT /users/alice`를 부른다
- **THEN** 400 `invalid_request`다(사용자 정의 역할은 전역 역할로 줄 수 없다)

#### Scenario: 감사자 역할의 조건

- **WHEN** 관리자가 `POST /users` 또는 `PUT /users/bob`에 `role=auditor`를 지정한다
- **THEN** `audit-hardening`을 알리지 않은 노드가 있으면 409 `cluster_upgrading`이다
- **AND** 모든 노드가 지원해도 같은 이름의 사용자 정의 역할이 있으면 409 `role_name_taken`이다

### Requirement: 역할 none은 모든 노드가 폴더 기능을 알 때만 준다

API는 `folders` 기능을 알리지 않은 노드가 하나라도 있으면 역할 `none`으로 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만들기

- **GIVEN** `folders`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `{"role": "none"}`인 사용자를 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 바꾸기

- **GIVEN** `folders`를 알리지 않은 노드와 역할이 `viewer`인 `alice`가 있다
- **WHEN** 관리자가 `{"role": "none"}`으로 `PUT /users/alice`를 부른다
- **THEN** 409 `cluster_upgrading`이고 `alice`는 `viewer`로 남는다

### Requirement: 비밀번호는 정책을 지난 것만 해시로 저장한다

API는 만들기와 바꾸기에서 받은 비밀번호가 클러스터의 비밀번호 정책이 정한 길이와 문자 종류를 채울 때만 argon2id 해시로 바꿔 저장하고, 채우지 못하면 400
`weak_password`로 거절하며 아무것도 바꾸지 않아야 한다(SHALL).

#### Scenario: 약한 비밀번호로 만들기

- **WHEN** 관리자가 기본 정책(10자 이상, 2종류 이상)에 못 미치는 비밀번호로 `POST /users`를 부른다
- **THEN** 400 `weak_password`이고 사용자는 만들어지지 않는다

#### Scenario: 역할과 약한 비밀번호를 함께 보낸다

- **GIVEN** `alice`의 역할은 `viewer`다
- **WHEN** 관리자가 `{"role": "operator"}`에 정책에 못 미치는 `password`를 더해 `PUT /users/alice`를 부른다
- **THEN** 400 `weak_password`이고 역할은 `viewer`로 남는다

#### Scenario: 정책을 지난 비밀번호로 만들기

- **WHEN** 관리자가 정책을 지난 비밀번호로 `POST /users`를 부른다
- **THEN** 201이고 응답에 `password_changed_at`이 있다

### Requirement: 관리 권한이 없으면 자기 계정만 고치고 남이 있는지 알 수 없다

API는 루트의 `cluster.admin`이 없는 요청자가 자기 이름이나 id가 아닌 `{key}`로 `PUT /users/{key}`를 부르면 그 사용자가 있든 없든 403 `forbidden`으로
거절해야 한다(SHALL).

#### Scenario: 없는 사용자와 있는 사용자

- **GIVEN** 전역 역할이 `viewer`인 사용자가 있고 `nobody`라는 사용자는 없다
- **WHEN** 그 사용자가 `PUT /users/nobody`와 `PUT /users/admin`을 부른다
- **THEN** 둘 다 403 `forbidden`이다

#### Scenario: id로 자기 계정을 고친다

- **WHEN** 관리 권한이 없는 `alice`가 이름 대신 `GET /auth/whoami`의 `user` 값을 `{key}`로 써서 자기 비밀번호를 바꾼다
- **THEN** 이름으로 부른 것과 같이 200이다

#### Scenario: 관리자가 없는 사용자를 고친다

- **WHEN** 관리자가 `PUT /users/nobody`를 부른다
- **THEN** 404 `not_found`다

### Requirement: 역할은 관리 권한이 있어야 바꾼다

API는 `PUT /users/{key}`에 `role`이 있으면 자기 계정이라도 루트의 `cluster.admin`을 요구하고 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 스스로 올리기

- **GIVEN** `alice`의 역할은 `viewer`다
- **WHEN** `alice`가 `{"role": "admin"}`으로 `PUT /users/alice`를 부른다
- **THEN** 403이고 역할은 `viewer`로 남는다

### Requirement: 자기 비밀번호는 현재 비밀번호를 대야 바꾼다

API는 요청자가 자기 비밀번호를 바꾸면 관리자라도 `current_password`를 저장된 해시와 비교하고, 없거나 틀리면 403 `invalid_credentials`로 거절해야 한다(SHALL).

#### Scenario: 현재 비밀번호를 빠뜨렸다

- **WHEN** `alice`가 `password`만 담아 `PUT /users/alice`를 부른다
- **THEN** 403 `invalid_credentials`이고 비밀번호는 그대로다

#### Scenario: 맞는 현재 비밀번호

- **WHEN** `alice`가 맞는 `current_password`와 정책을 지난 `password`로 `PUT /users/alice`를 부른다
- **THEN** 200이고 새 비밀번호로 로그인된다

#### Scenario: API 토큰으로 바꾼다

- **WHEN** `alice`의 API 토큰으로 `password`를 담아 `PUT /users/alice`를 부른다
- **THEN** 세션과 똑같이 `current_password`가 맞으면 200이고, 없거나 틀리면 403 `invalid_credentials`다

### Requirement: 현재 비밀번호 확인은 로그인과 같은 시도 제한을 받는다

API는 자기 비밀번호를 바꿀 때의 현재 비밀번호 확인을 로그인과 같은 (사용자 이름, IP)·IP 기록으로 세고, 막힌 동안에는 비밀번호를 비교하지 않고 429
`too_many_attempts`로 거절해야 한다(SHALL).

#### Scenario: 다섯 번 틀린 뒤

- **GIVEN** `alice`가 틀린 `current_password`로 다섯 번 불러 모두 403을 받았다
- **WHEN** 다섯 번째로 틀린 뒤 30초 안에 같은 주소에서 맞는 `current_password`로 다시 부른다
- **THEN** 429 `too_many_attempts`다
- **AND** 같은 주소에서 `alice`로 맞는 비밀번호를 대고 로그인해도 429다

#### Scenario: 맞게 댔다

- **GIVEN** `alice`가 네 번 틀렸다
- **WHEN** 맞는 `current_password`를 댄다
- **THEN** 그 주소의 `alice` 기록이 지워져, 다시 다섯 번을 이어서 틀려야 막힌다

### Requirement: 관리자는 남의 비밀번호를 현재 비밀번호 없이 정한다

API는 루트의 `cluster.admin`이 있는 요청자가 다른 로컬 사용자의 비밀번호를 정하면 `current_password` 없이 받아야 한다(SHALL).

#### Scenario: 관리자의 재설정

- **WHEN** 관리자가 `password`와 `must_change_password: false`로 `PUT /users/alice`를 부른다
- **THEN** 200이고 `alice`는 그 비밀번호로 로그인한다

### Requirement: 관리자가 다시 정한 비밀번호는 기본으로 다음 로그인에 바꾸게 한다

API는 모든 노드가 `login-policy` 기능을 알리는 동안 비밀번호를 정하는 요청마다 다음 로그인에 바꾸기 표시를 사용자에 적되, 남의 비밀번호를 정하는
`PUT /users/{key}`는 `must_change_password`가 없으면 참으로, `POST /users`는 없으면 거짓으로, 자기 비밀번호를 바꾸면 늘 거짓으로 적어야 한다(SHALL).

#### Scenario: 칸 없이 재설정

- **WHEN** 관리자가 `password`만 담아 `PUT /users/dave`를 부른다
- **THEN** 200이고 응답의 `password_change_required`가 `true`다

#### Scenario: 스스로 바꾼 뒤

- **GIVEN** 관리자가 다시 정한 비밀번호로 로그인한 `dave`가 있다
- **WHEN** `dave`가 자기 비밀번호를 바꾼다
- **THEN** 다음 로그인부터 바꾸기를 요구받지 않는다

#### Scenario: 칸을 끄고 재설정

- **WHEN** 관리자가 `must_change_password: false`와 함께 `dave`의 비밀번호를 정한다
- **THEN** 응답에 `password_change_required`가 없다

#### Scenario: 칸 없이 만들기

- **WHEN** 관리자가 `must_change_password` 없이 `POST /users`를 부른다
- **THEN** 201이고, 이어서 부른 `GET /users`의 그 항목에 `password_change_required`가 없다

#### Scenario: 칸을 켜고 만들기

- **WHEN** 관리자가 `must_change_password: true`로 `POST /users`를 부른다
- **THEN** 201이고, 이어서 부른 `GET /users`의 그 항목은 `password_change_required`가 `true`다

#### Scenario: 섞인 판

- **GIVEN** `login-policy` 기능을 알리지 않은 노드가 있다
- **WHEN** 관리자가 `must_change_password: true`로 사용자를 만들거나 남의 비밀번호를 다시 정한다
- **THEN** 201과 200이고 비밀번호는 저장하지만, 바꾸기 표시와 바꾼 때는 적지 않고 있던 값을 그대로 둔다

### Requirement: 비밀번호를 바꾸면 모든 노드에서 그 사용자의 세션이 끝난다

API는 본인이든 관리자든 비밀번호를 바꾸면 그 사용자의 세션 세대를 1 올려 모든 노드의 앞선 로그인 세션을 끝내고, API 토큰은 끊지 않아야 한다(SHALL).

#### Scenario: 다른 노드의 세션

- **GIVEN** `alice`가 노드 B에 로그인한 세션이 있다
- **WHEN** `alice`가 노드 A에서 자기 비밀번호를 바꾼다
- **THEN** 노드 B에서 그 세션의 다음 요청은 401 `unauthorized`다
- **AND** `alice`의 API 토큰은 계속 통한다

#### Scenario: 관리자가 바꿨다

- **GIVEN** `alice`가 노드 B에 로그인한 세션이 있다
- **WHEN** 관리자가 `alice`의 비밀번호를 다시 정한다
- **THEN** 노드 B에서 그 세션의 다음 요청은 401이다

#### Scenario: 저장된 세션

- **WHEN** `alice`가 비밀번호를 바꾼다
- **THEN** 클러스터에 저장된 `alice`의 세션이 지워지고 다른 사용자의 세션은 남는다

### Requirement: 역할을 바꿔도 세션은 남고 다음 요청부터 새 역할이다

API는 `PUT /users/{key}`로 비밀번호 없이 역할만 바꾸면 그 사용자의 세션을 끝내지 않고 다음 요청부터 새 역할로 다뤄야 한다(SHALL).

#### Scenario: 로그인한 채로 역할이 바뀐다

- **GIVEN** 역할이 `viewer`인 `alice`가 로그인해 있다
- **WHEN** 관리자가 `{"role": "operator"}`로 `PUT /users/alice`를 부른다
- **THEN** 같은 세션의 `GET /auth/whoami`는 200이고 `role`이 `operator`다

### Requirement: 외부 사용자의 비밀번호와 SCIM이 관리하는 역할은 직접 변경할 수 없다

API는 인증 영역의 외부 사용자에 `password`를 담은 `PUT /users/{key}`를 본인이든 관리자든 400 `external_user`로 거절하고, SCIM을 켠 영역에서 프로비저닝한 사용자의 역할을 다른 값으로 바꾸는 요청은 409 `role_from_scim`으로 거절해야 한다(SHALL).

#### Scenario: 외부 사용자의 비밀번호

- **WHEN** 관리자나 `bob@corp` 본인이 `password`를 담아 `PUT /users/bob@corp`를 부른다
- **THEN** 400 `external_user`다

#### Scenario: SCIM으로 정한 역할

- **GIVEN** SCIM을 켠 영역 `corp`의 등록 사용자가 `admin`이다
- **WHEN** 관리자가 그 사용자의 역할을 `viewer`로 바꾼다
- **THEN** 409 `role_from_scim`이고 같은 `admin`을 보내면 200이다
- **AND** 마지막 SCIM 토큰을 지우고 `viewer`로 바꾸면 200이다

#### Scenario: 외부 사용자의 역할

- **GIVEN** SCIM을 쓰지 않는 영역이다

- **WHEN** 관리자가 `{"role": "operator"}`로 `PUT /users/bob@corp`를 부른다
- **THEN** 200이고 `role`은 `operator`, `realm`은 `corp`다
- **AND** 다음 로그인에 영역의 매핑으로 다시 정해진다

### Requirement: 활성 관리자와 SCIM을 쓸 때의 로컬 관리자를 남긴다

API는 전역 관리자 강등 시 SCIM이 관리하는 역할이면 409 `role_from_scim`, 그렇지 않고 다른 활성 관리자가 없으면 409 `last_admin`으로 거절한다.
SCIM을 켠 영역이 하나라도 있으면 다른 활성 관리자가 있어도 마지막 로컬 관리자의 강등이나 다른 사용자가 요청한 해당 관리자의 삭제를 409 `local_admin_required`로 거절해야 한다(SHALL).

#### Scenario: 하나뿐인 관리자

- **GIVEN** 전역 역할이 `admin`인 사용자는 `admin` 하나다
- **WHEN** 관리자가 `{"role": "viewer"}`로 `PUT /users/admin`을 부른다
- **THEN** 409 `last_admin`이고 역할은 `admin`으로 남는다

#### Scenario: 남은 관리자가 비활성 상태다

- **WHEN** 로컬 관리자 외에 IdP가 비활성화한 관리자만 있고 SCIM을 끈 뒤 로컬 관리자를 강등한다
- **THEN** 409 `last_admin`이다

#### Scenario: 외부 관리자와 로컬 관리자가 한 명씩 있다

- **GIVEN** SCIM을 켠 영역에 활성 외부 관리자가 있다
- **WHEN** 이 관리자가 유일한 로컬 관리자를 삭제하거나 `viewer`로 내린다
- **THEN** 모두 409 `local_admin_required`이고 로컬 관리자를 한 명 더 만들면 그중 하나를 지울 수 있다

#### Scenario: 관리자가 둘이다

- **GIVEN** 전역 역할이 `admin`인 로컬 사용자가 둘이다
- **WHEN** 그 가운데 하나의 역할을 `viewer`로 바꾼다
- **THEN** 200이다

### Requirement: 자기 계정은 지울 수 없다

API는 요청자 자신의 계정을 지우는 `DELETE /users/{key}`를 409 `cannot_delete_self`로 거절해야 한다(SHALL).

#### Scenario: 관리자가 자기를 지운다

- **WHEN** 관리자 `admin`이 세션이나 자기 API 토큰으로 `DELETE /users/admin`을 부른다
- **THEN** 409 `cannot_delete_self`이고 계정은 남는다

### Requirement: 사용자를 지우면 딸린 자격과 권한 자리도 지운다

API는 `DELETE /users/{key}`로 사용자를 지우면 그 사용자의 API 토큰과 2단계 인증 요소를 함께 지우고, grant·그룹 구성원 자리·세션·화면 설정도 곧바로 지우되 그
가운데 지우지 못한 것은 리더의 정리 작업에 맡기고 204로 답해야 한다(SHALL).

#### Scenario: 토큰

- **GIVEN** `alice`의 API 토큰이 있다
- **WHEN** 관리자가 `DELETE /users/alice`를 부른다
- **THEN** 204이고 그 토큰의 다음 요청은 401이다

#### Scenario: grant와 그룹

- **GIVEN** `bob`이 폴더의 grant를 받았고 그룹 `team-a`의 구성원이다
- **WHEN** 관리자가 `bob`을 지운다
- **THEN** 204이고 그 grant는 404이며 `team-a`의 `members`에 `bob`이 없다

#### Scenario: 세션

- **GIVEN** `bob`이 로그인해 있다
- **WHEN** 관리자가 `bob`을 지운다
- **THEN** 클러스터에 저장된 `bob`의 세션이 없다

#### Scenario: grant가 아주 많다

- **GIVEN** `bob`이 받은 grant가 250개이고 주인이나 대상이 없는 다른 grant는 없다
- **WHEN** 관리자가 `bob`을 지운다
- **THEN** 204이고, 200개는 응답하기 전에 지우고 남은 50개는 60초마다 도는 리더의 정리 작업이 지운다

#### Scenario: 같은 이름으로 다시 만들기

- **GIVEN** 2단계 인증을 등록한 `alice`를 지웠다
- **WHEN** 관리자가 `alice`를 다시 만든다
- **THEN** 새 사용자는 `id`가 다르고 앞선 `alice`의 토큰·2단계 인증·grant를 이어받지 않는다

#### Scenario: 화면 설정 정리

- **WHEN** 개인 화면 설정이 있던 `bob`을 삭제한다
- **THEN** API는 `bob`의 id에 딸린 설정도 삭제하고 정리 실패만으로 204 응답을 바꾸지 않는다

### Requirement: 그사이 바뀐 사용자를 옛 값으로 덮지 않는다

API는 `PUT /users/{key}`를 처리하려고 읽은 사용자의 판(`revision`)이 저장하기 전에 달라졌으면 412 `revision_mismatch`로 거절해 그사이의 변경을 덮지 않아야
한다(SHALL).

#### Scenario: 두 관리자가 함께 고친다

- **GIVEN** 두 관리자의 요청이 `alice`의 같은 판을 읽었다
- **WHEN** 역할을 바꾸는 쪽이 먼저 저장되고 비밀번호를 바꾸는 쪽이 이어 저장하려 한다
- **THEN** 나중 쪽은 412 `revision_mismatch`이고 먼저 저장된 값이 남는다

### Requirement: CLI는 비밀번호를 명령줄 인자로 받지 않는다

CLI는 `user create`와 `user passwd`의 비밀번호를 `--password-file`(현재 비밀번호는 `--current-password-file`)의 파일에서 끝의 줄바꿈을 떼고 읽거나, 파일을 주지 않으면
터미널에서 물어야 한다(SHALL).

#### Scenario: 파일로 만들기

- **WHEN** `orbivisorctl user create alice --role none --password-file alice.pw`를 부른다
- **THEN** 파일의 내용으로 `POST /users`를 부르고 `user alice created`를 출력한다

#### Scenario: 역할을 빠뜨렸다

- **WHEN** `--role` 없이 `orbivisorctl user create alice`를 부른다
- **THEN** 요청을 보내지 않고 명령줄 오류로 끝난다

### Requirement: CLI는 자기 비밀번호를 바꿀 때만 현재 비밀번호를 받는다

CLI는 `user passwd NAME`에서 `GET /auth/whoami`의 이름이 `NAME`과 같을 때만 현재 비밀번호를 읽어 `current_password`로 보내야 한다(SHALL).

#### Scenario: 자기 비밀번호

- **GIVEN** `alice`로 로그인한 CLI가 있다
- **WHEN** `orbivisorctl user passwd alice`를 부른다
- **THEN** 터미널에서 현재 비밀번호와 새 비밀번호를 차례로 묻는다

#### Scenario: 남의 비밀번호

- **GIVEN** `admin`으로 로그인한 CLI가 있다
- **WHEN** `orbivisorctl user passwd alice --password-file new.pw`를 부른다
- **THEN** 현재 비밀번호를 묻지 않고 `password of alice changed`를 출력한다

### Requirement: CLI의 사용자 명령은 이름을 그대로 서버에 전한다

CLI는 `user` 명령의 이름을 퍼센트 인코딩해 경로에 넣어 `@`·`+`가 든 외부 사용자도 같은 이름으로 다뤄야 한다(SHALL).

#### Scenario: 외부 사용자 지우기

- **WHEN** `orbivisorctl user delete alice+ops@corp.com@okta`를 부른다
- **THEN** 확인을 묻지 않고 `DELETE /api/v1/users/alice%2Bops%40corp.com%40okta`를 보내고 `user alice+ops@corp.com@okta deleted`를 출력한다

#### Scenario: 지울 이름을 찾는다

- **WHEN** `orbivisorctl user list`를 부른다
- **THEN** 열이 `NAME`·`ROLE`·`2FA`인 표를 출력하고, 외부 사용자는 `NAME`에 `<사용자>@<영역>`으로 나온다

### Requirement: 웹은 관리 권한이 없으면 사용자를 읽지 않는다

웹은 루트에서 `cluster.admin`이 없으면 관리 › 사용자·권한의 사용자 탭을 숨기고, `/settings/users`에 직접 들어와도 접근할 수 없다고 알리며 사용자 목록을 요청하지 않아야 한다(SHALL).

#### Scenario: 운영자가 주소로 들어온다

- **WHEN** 별도 grant 없이 전역 역할이 `operator`인 사용자가 `/settings/users`를 연다
- **THEN** 권한이 없다는 안내와 관리자에게 변경을 요청하라는 글을 보이고 표와 만들기 단추가 없다
- **AND** `GET /users` 요청은 0번이다

### Requirement: 웹은 자기 계정의 역할과 비밀번호 재설정과 지우기를 막는다

웹 화면 `/settings/users`는 로그인한 사용자 자신의 줄에서 역할 바꾸기·비밀번호 재설정·지우기 메뉴를 까닭과 함께 막아야 한다(SHALL).

#### Scenario: 자기 줄의 메뉴

- **WHEN** 관리자가 자기 줄의 동작 메뉴를 연다
- **THEN** 세 메뉴가 모두 막혀 있고 지우기에는 다른 관리자만 지울 수 있다는 까닭이 붙는다

#### Scenario: 외부 사용자의 줄

- **WHEN** 관리자가 외부 사용자 `alice@corp`의 동작 메뉴를 연다
- **THEN** 역할 바꾸기와 지우기는 있고 비밀번호 재설정은 없다

### Requirement: 웹 사용자 표는 사용자마다 역할과 영역과 2단계 인증 여부를 보인다

웹 화면 `/settings/users`는 사용자마다 이름·클러스터 역할·영역(로컬 사용자는 `local`)·2단계 인증 여부를 보이고, 행의 주 동작으로 역할·권한 화면을 그 사용자
이름으로 찾아 열어야 한다(SHALL).

#### Scenario: 로컬 사용자와 외부 사용자

- **GIVEN** 로컬 사용자 `kim`과 영역 `corp`의 외부 사용자 `alice@corp`가 있다
- **WHEN** 관리자가 `/settings/users`를 연다
- **THEN** 영역 칸은 `kim`이 `local`, `alice@corp`가 `corp`다

#### Scenario: 이름 옆의 표시

- **GIVEN** `kim`의 `password_change_required`가 `true`다
- **WHEN** 관리자가 `/settings/users`를 연다
- **THEN** `kim`의 이름 옆에 "비밀번호 바꾸기 필요"가, 로그인한 관리자 자신의 이름 옆에 "(나)"가 붙는다

#### Scenario: 비활성 표시

- **WHEN** `disabled=true`인 외부 사용자와 활성 사용자가 표에 함께 있다
- **THEN** 비활성 사용자에게만 "비활성(IdP)"가 붙는다

#### Scenario: 받은 권한 보기

- **WHEN** 관리자가 `kim`의 줄에서 "권한 보기"를 누른다
- **THEN** `/settings/roles?q=kim`으로 간다. 이름은 주소의 검색 값으로 인코딩한다

### Requirement: 웹은 남의 계정을 대화상자에서 바꾸고 지우기는 확인을 받는다

웹 화면 `/settings/users`는 다른 사용자의 역할 바꾸기와 비밀번호 재설정은 대화상자에서 저장을 눌러야, 지우기는 확인을 받아야 서버에 보내고, 서버가 거절하면
대화상자를 닫지 않고 까닭을 보여야 한다(SHALL).

#### Scenario: 역할 바꾸기

- **GIVEN** `kim`의 역할은 `viewer`다
- **WHEN** 관리자가 `kim`의 역할 바꾸기를 열어 `operator`를 골라 저장한다
- **THEN** 고르기 전에는 저장 단추가 막혀 있고, 저장하면 본문 `{"role": "operator"}`로 `PUT /users/{key}`를 부른 뒤 목록을 다시 읽는다

#### Scenario: 서버가 거절한다

- **WHEN** 역할을 저장했는데 서버가 404 `not_found`로 답한다
- **THEN** 대화상자가 열린 채로 더는 없는 사용자라고 보인다

#### Scenario: 비밀번호 재설정

- **WHEN** 관리자가 새 비밀번호와 확인 칸만 채워 `kim`의 비밀번호를 재설정한다
- **THEN** "다음 로그인에 비밀번호를 바꾸게 하기"가 켜져 있고, 본문은 `password`뿐이다(서버의 기본이 바꾸게 하기다)

#### Scenario: 바꾸게 하기를 끄고 재설정

- **WHEN** 관리자가 "다음 로그인에 비밀번호를 바꾸게 하기"를 끄고 재설정한다
- **THEN** 본문에 `must_change_password: false`가 함께 간다

#### Scenario: 재설정할 비밀번호가 정책에 못 미친다

- **WHEN** 서버가 재설정을 400 `weak_password`로 거절한다
- **THEN** 대화상자가 열린 채로 새 비밀번호 칸에 비밀번호 규칙에 맞지 않는다고 보인다

#### Scenario: 지우기

- **WHEN** 관리자가 `kim`의 메뉴에서 "삭제"를 고르고 확인 창에서 다시 "삭제"를 누른다
- **THEN** `DELETE /users/{key}`를 부르고 `kim`이 표에서 사라진다

### Requirement: 웹은 남의 2단계 인증을 확인받고 초기화한다

웹 화면 `/settings/users`는 `two_factor`가 `true`인 다른 사용자의 줄에만 2단계 인증 초기화 메뉴를 두고, 확인을 받은 뒤 `DELETE /users/{key}/two-factor`를 부르고
목록을 다시 읽어야 한다(SHALL).

#### Scenario: 초기화

- **GIVEN** `kim`이 2단계 인증을 쓴다
- **WHEN** 관리자가 `kim`의 메뉴에서 "2단계 인증 초기화"를 고르고 확인 창에서 다시 누른다
- **THEN** `kim`의 id로 `DELETE /users/{key}/two-factor`를 한 번 부르고 초기화했다고 알린다

#### Scenario: 메뉴가 없는 줄

- **GIVEN** 관리자 자신은 2단계 인증을 쓰고 `lee`는 쓰지 않는다
- **WHEN** 관리자가 자기 줄과 `lee`의 줄에서 동작 메뉴를 연다
- **THEN** 두 메뉴에 "2단계 인증 초기화"가 없다

### Requirement: 웹의 사용자 만들기는 권한 없는 역할과 비밀번호 바꾸기를 기본으로 한다

웹 화면은 사용자 만들기 카드에서 역할을 고르지 않으면 `none`으로, 첫 로그인에 비밀번호 바꾸기를 끄지 않으면 `must_change_password: true`로 보내야 한다(SHALL).

#### Scenario: 기본값으로 만들기

- **WHEN** 관리자가 이름과 비밀번호만 채워 만든다
- **THEN** `POST /users`의 본문은 `role`이 `none`이고 `must_change_password`가 `true`다

#### Scenario: 확인 칸이 다르다

- **WHEN** 새 비밀번호와 확인 칸이 다른 채로 만들기를 누른다
- **THEN** 요청을 보내지 않고 두 비밀번호가 다르다고 알린다

#### Scenario: 비밀번호 만들기

- **WHEN** 관리자가 비밀번호 칸 옆의 "비밀번호 만들기"를 누른다
- **THEN** 헷갈리는 글자(`0`·`1`·`I`·`O`·`l`·`o`)를 뺀 영문 대소문자와 숫자 16자를 브라우저의 암호 난수로 만들어, 새 비밀번호 칸과 확인 칸에 채우고 글자로 보인다

#### Scenario: 공간에 넣기

- **GIVEN** 관리자가 넣을 공간으로 `/team-a`를, 역할로 `viewer`를 골랐다
- **WHEN** 사용자를 만든다
- **THEN** `POST /users` 뒤에 새 사용자의 id와 내장 역할 `viewer`, 그 공간을 담고 `propagate`가 `true`인 `POST /grants`를 부른다
- **AND** 고를 수 있는 것은 구성원을 더할 권한(`permission.modify`)이 있는 공간뿐이다

#### Scenario: 공간에 넣기가 실패했다

- **GIVEN** 만들면서 넣을 공간을 골랐다
- **WHEN** 사용자는 만들어졌지만 이어 보낸 `POST /grants`가 실패한다
- **THEN** 만든 사용자는 남고 공간에 넣지 못한 까닭을 알린다

#### Scenario: 전역 감사자 선택

- **WHEN** 관리자가 새 사용자 역할 또는 다른 사용자의 역할을 고른다
- **THEN** 두 목록에 모두 `auditor`가 있다

### Requirement: 웹에서 자기 비밀번호를 바꾸면 로그아웃한다

웹 화면은 계정 메뉴에서 자기 비밀번호를 바꾸면 로그아웃하고 로그인 화면으로 보내야 한다(SHALL).

#### Scenario: 바꾼 뒤

- **WHEN** 사용자가 현재 비밀번호와 새 비밀번호를 넣어 저장하고 서버가 200으로 답한다
- **THEN** `POST /auth/logout`을 부르고 `/login`으로 가서 새 비밀번호로 로그인하라고 알린다

#### Scenario: 현재 비밀번호가 틀렸다

- **WHEN** 서버가 403 `invalid_credentials`로 답한다
- **THEN** 로그아웃하지 않고 현재 비밀번호 칸에 틀렸다고 보이며 그 칸으로 초점을 옮긴다

#### Scenario: 새 비밀번호를 서버가 거절했다

- **WHEN** 서버가 400 `weak_password`나 400 `password_reused`로 답한다
- **THEN** 로그아웃하지 않고 새 비밀번호 칸에 규칙에 맞지 않는다거나 최근에 쓴 비밀번호라고 보인다

#### Scenario: 외부 사용자

- **WHEN** 이름에 `@`가 든 외부 사용자가 계정 메뉴를 연다
- **THEN** 비밀번호 바꾸기 메뉴가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 사용자 목록과 만들기와 지우기는 관리 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/auth.rs::authorize` `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/auth.rs::roles_limit_what_users_can_do` `crates/orbivisor-api/tests/audit.rs::denied_and_unauthenticated_requests_are_recorded` | 시험 |
| 사용자 응답은 비밀번호 자료를 담지 않는다 | `crates/orbivisor-api/src/users.rs::UserView` `crates/orbivisor-api/src/users.rs::with_policy` `crates/orbivisor-api/src/users.rs::view` `crates/orbivisor-api/src/users.rs::list_users` `crates/orbivisor-api/src/two_factor.rs::enabled_users` `crates/orbivisor-types/src/two_factor.rs::has_factor` `crates/orbivisor-types/src/auth.rs::active` | `crates/orbivisor-api/tests/login_policy.rs::passwords_follow_the_policy_and_are_not_reused` `crates/orbivisor-api/tests/login_policy.rs::logins_are_recorded_for_the_user_alone` `crates/orbivisor-api/tests/login_policy.rs::failed_logins_lock_the_account_until_unlocked` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 로컬 사용자 이름은 리소스 이름 규칙을 따르고 바뀌지 않는다 | `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/users.rs::UpdateUserRequest` | `crates/orbivisor-api/tests/auth.rs::weak_passwords_and_bad_names_are_rejected` | 시험 |
| 이미 있는 이름으로는 만들지 못한다 | `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/error.rs::from` | — | 코드 |
| 사용자는 전역 역할 하나를 갖는다 | `crates/orbivisor-types/src/auth.rs::Role` `crates/orbivisor-api/src/users.rs::CreateUserRequest` `crates/orbivisor-api/src/users.rs::UpdateUserRequest` `crates/orbivisor-api/src/permissions.rs::check_auditor` `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/users.rs::update_user` | `crates/orbivisor-api/tests/permissions.rs::auditor_needs_every_node_to_know_the_feature` `crates/orbivisor-api/tests/permissions.rs::a_custom_role_named_auditor_blocks_the_builtin` | 시험 |
| 역할 none은 모든 노드가 폴더 기능을 알 때만 준다 | `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FOLDERS` | `crates/orbivisor-api/tests/permissions.rs::folder_writes_wait_for_every_node` | 시험 |
| 비밀번호는 정책을 지난 것만 해시로 저장한다 | `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/login_policy.rs::check_new_password` `crates/orbivisor-api/src/auth.rs::hash_password` | `crates/orbivisor-api/tests/login_policy.rs::passwords_follow_the_policy_and_are_not_reused` | 시험 |
| 관리 권한이 없으면 자기 계정만 고치고 남이 있는지 알 수 없다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/auth.rs::viewers_cannot_probe_other_users` | 시험 |
| 역할은 관리 권한이 있어야 바꾼다 | `crates/orbivisor-api/src/users.rs::update_user` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` | 시험 |
| 자기 비밀번호는 현재 비밀번호를 대야 바꾼다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/auth.rs::verify_password` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` `crates/orbivisor-api/tests/auth.rs::changing_own_password_ends_existing_sessions` | 시험 |
| 현재 비밀번호 확인은 로그인과 같은 시도 제한을 받는다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/limit.rs::begin` `crates/orbivisor-api/src/limit.rs::success` | `crates/orbivisor-api/tests/auth.rs::current_password_check_is_throttled_with_login` | 시험 |
| 관리자는 남의 비밀번호를 현재 비밀번호 없이 정한다 | `crates/orbivisor-api/src/users.rs::update_user` | `crates/orbivisor-api/tests/auth.rs::admin_resets_password_without_current_password` | 시험 |
| 관리자가 다시 정한 비밀번호는 기본으로 다음 로그인에 바꾸게 한다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/users.rs::create_user` `crates/orbivisor-api/src/login_policy.rs::record_change` | `crates/orbivisor-api/tests/login_policy.rs::a_required_change_blocks_everything_else` `crates/orbivisor-api/tests/login_policy.rs::mixed_versions_do_not_write_the_new_fields` | 시험 |
| 비밀번호를 바꾸면 모든 노드에서 그 사용자의 세션이 끝난다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/auth.rs::end_user_sessions` `crates/orbivisor-api/src/auth.rs::session_login` | `crates/orbivisor-api/tests/auth.rs::password_change_ends_sessions_on_other_nodes` `crates/orbivisor-api/tests/auth.rs::password_change_and_user_deletion_delete_their_sessions` | 시험 |
| 역할을 바꿔도 세션은 남고 다음 요청부터 새 역할이다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/auth.rs::principal_of` | `crates/orbivisor-api/tests/auth.rs::password_change_ends_sessions_on_other_nodes` | 시험 |
| 외부 사용자의 비밀번호와 SCIM이 관리하는 역할은 직접 변경할 수 없다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/scim_sync.rs::manages` | `crates/orbivisor-api/tests/ldap_login.rs::the_password_of_an_external_user_cannot_be_changed` `crates/orbivisor-api/tests/scim.rs::the_last_local_admin_and_scim_roles_are_kept` | 시험 |
| 활성 관리자와 SCIM을 쓸 때의 로컬 관리자를 남긴다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-api/src/users.rs::delete_user` `crates/orbivisor-api/src/scim_tokens.rs::keep_local_admin` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` `crates/orbivisor-api/tests/scim.rs::the_last_local_admin_and_scim_roles_are_kept` | 시험 |
| 자기 계정은 지울 수 없다 | `crates/orbivisor-api/src/users.rs::delete_user` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` | 시험 |
| 사용자를 지우면 딸린 자격과 권한 자리도 지운다 | `crates/orbivisor-api/src/users.rs::delete_user` `crates/orbivisor-api/src/permissions.rs::drop_orphans` `crates/orbivisor-api/src/permissions.rs::ORPHANS_PER_PASS` `crates/orbivisor-api/src/auth.rs::end_user_sessions` `crates/orbivisor-api/src/janitor.rs::GRANT_SWEEP_EVERY` `crates/orbivisor-api/src/janitor.rs::stale_sessions` `crates/orbivisor-api/src/user_prefs.rs::delete_of` `crates/orbivisor-api/src/user_prefs.rs::drop_ownerless` `crates/orbivisor-api/src/users.rs::remove_user` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` `crates/orbivisor-api/tests/auth.rs::password_change_and_user_deletion_delete_their_sessions` `crates/orbivisor-api/tests/permissions.rs::deleting_users_folders_and_objects_drops_their_grants` | 시험 |
| 그사이 바뀐 사용자를 옛 값으로 덮지 않는다 | `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-cluster/src/cluster.rs::update_spec` `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping` `crates/orbivisor-api/src/error.rs::from` | — | 코드 |
| CLI는 비밀번호를 명령줄 인자로 받지 않는다 | `crates/orbivisorctl/src/cli.rs::UserCmd` `crates/orbivisorctl/src/cli.rs::read_password` | — | 코드 |
| CLI는 자기 비밀번호를 바꿀 때만 현재 비밀번호를 받는다 | `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/cli.rs::read_password` | — | 코드 |
| CLI의 사용자 명령은 이름을 그대로 서버에 전한다 | `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisorctl/src/client.rs::seg` `crates/orbivisorctl/src/cli.rs::print_list` | `crates/orbivisorctl/src/cli.rs::user_delete_encodes_the_name_in_the_path` | 시험 |
| 웹은 관리 권한이 없으면 사용자를 읽지 않는다 | `web/src/layout/nav.ts::GROUPS` `web/src/layout/AppLayout.tsx::AppLayout` `web/src/accounts/UsersPage.tsx::UsersPage` `web/src/accounts/UsersPage.tsx::useUsers` | `web/src/layout/nav.test.ts` `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹은 자기 계정의 역할과 비밀번호 재설정과 지우기를 막는다 | `web/src/accounts/UsersPage.tsx::UsersPage` | `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹 사용자 표는 사용자마다 역할과 영역과 2단계 인증 여부를 보인다 | `web/src/accounts/UsersPage.tsx::UsersPage` | `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹은 남의 계정을 대화상자에서 바꾸고 지우기는 확인을 받는다 | `web/src/accounts/UsersPage.tsx::RoleDialog` `web/src/accounts/UsersPage.tsx::ResetPasswordDialog` `web/src/accounts/UsersPage.tsx::UsersPage` `web/src/components/FormDialog.tsx::useFormSubmit` `web/src/components/ConfirmDialog.tsx::ConfirmDialog` | `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹은 남의 2단계 인증을 확인받고 초기화한다 | `web/src/accounts/UsersPage.tsx::UsersPage` `web/src/components/ConfirmDialog.tsx::ConfirmDialog` | `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹의 사용자 만들기는 권한 없는 역할과 비밀번호 바꾸기를 기본으로 한다 | `web/src/accounts/create/user.tsx::initialUser` `web/src/accounts/create/user.tsx::userRequest` `web/src/accounts/create/user.tsx::generatePassword` `web/src/accounts/create/user.tsx::QuickUser` `web/src/accounts/create/user.tsx::ROLES` `web/src/accounts/UsersPage.tsx::ROLES` | `web/src/accounts/UsersPage.test.tsx` | 시험 |
| 웹에서 자기 비밀번호를 바꾸면 로그아웃한다 | `web/src/accounts/ChangePasswordDialog.tsx::ChangePasswordDialog` `web/src/layout/UserMenu.tsx::UserMenu` | `web/src/accounts/ChangePasswordDialog.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`에서 비활성 표시, 관리 역할 변경과 마지막 로컬 관리자 보호를 다룬다.
  - 계획 151은 감사자 역할을, 계획 161은 사용자 삭제 시 개인 화면 설정의 정리를 더했다.
  - 계획 5가 사용자 리소스와 `/users` API, CLI `user` 명령, 자기 비밀번호의 현재 비밀번호 확인을 만들었다.
  - 계획 9가 웹의 사용자 화면과 계정 메뉴의 비밀번호 바꾸기를 더했다. 계획 201의 관리자 메뉴 개편에 맞춰 사용자 행의 권한 보기가 통합 역할·권한 화면을 연다.
  - 계획 13(설계 `docs/superpowers/specs/2026-10-28-api-security-design.md` 2~3절)이 현재 비밀번호 확인의 시도 제한과 세션 세대를 더했다.
  - 계획 62(설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md`)가 역할 `none`, 응답의 `two_factor`, 지울 때 2단계 인증·grant·그룹
    자리를 함께 지우기를 더했다.
  - 계획 127이 `must_change_password`와 응답의 `locked`·`password_change_required`·`password_changed_at`을 더했다.
  - 웹의 만들기 카드는 만들기 개편(`docs/superpowers/plans/2026-12-06-create-ux.md`의 CX-5: 비밀번호 만들기, "그룹에 넣기")에서 나왔고, 계획 102가 기본 역할을
    `viewer`에서 `none`으로 바꾸고 "공간에 넣기"를 더했다.
- **실기 확인**: 사용자 흐름을 실제 장비로 확인하지 않았다고 적은 곳을 안내서 `docs/guide/access.md`·`docs/guide/folders.md`와 계획 5·9·13·62·127에서
  낱말(`실기`·`미확인`·`실험실`)로 찾지 못했다. 계획 102는 실험실에서 역할 `none`인 시험 사용자를 만들어 쓰고 지웠다고 적었다.
- **문서와 코드의 차이**:
  - D-1505 · `docs/guide/web-ui.md`의 사용자 행 설명은 "권한 보기"가 `/settings/permissions?q=<이름>`을 연다고 한다. `web/src/accounts/UsersPage.tsx::UsersPage`는 `/settings/roles?q=<이름>`으로 바로 가고, 옛 주소로도 같은 화면에 도달한다.
  - 설계 `docs/superpowers/specs/2026-10-28-api-security-design.md` 2절 — 현재 비밀번호 확인은 새 비밀번호의 길이 확인(400) 뒤에 하고, 새 비밀번호가 너무 짧으면
    시도 제한을 보지도 세지도 않는다 — 코드는 시도 제한과 현재 비밀번호 확인을 먼저 하고 새 비밀번호의 정책을 뒤에 본다. 현재 비밀번호가 틀리면 새 비밀번호가
    짧아도 403이고 실패로 센다. `crates/orbivisor-api/src/users.rs::update_user`의 주석이 재사용 여부로 현재 비밀번호를 알아내지 못하게 하려는 차례라고 밝힌다.
  - 웹의 지우기 확인 문구(`web/src/i18n/ko.json`의 `users.deleteDescription`) — 사용자와 그 사용자의 API 토큰이 지워진다 — 코드는 2단계 인증 요소·grant·그룹 구성원
    자리·세션·화면 설정도 함께 지운다. 같은 이름으로 다시 만들어도 돌아오지 않는다. 앵커 — `crates/orbivisor-api/src/users.rs::delete_user`.
- **알려진 한계**(문서나 주석이 받아들인다고 밝힌 것):
  - 활성 관리자와 SCIM을 쓸 때의 로컬 관리자를 남긴다: 관리자 수를 세는 일과 저장이 한 트랜잭션이 아니어서, 서로 다른 관리자의 역할을 내리는 두 요청이 겹치면 둘 다 200이고 관리자가
    남지 않을 수 있다. 계획 5의 "알고 받아들인 동작"(`docs/superpowers/plans/2026-10-21-plan5-api-opld-oplctl.md`)이 같은 까닭으로 받아들였다. 요청이 차례로 오면
    지켜진다.
  - 그사이 바뀐 사용자를 옛 값으로 덮지 않는다: 리더의 응답을 잃어 노드가 쓰기를 다시 보내면 자기 요청이 이미 저장됐는데도 412가 될 수 있다.
    `crates/orbivisor-cluster/src/cluster.rs::already_applied`의 주석이 조건부 수정은 가리지 않는다고 밝힌다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 활성 사용자의 `disabled` 칸 생략은 직렬화 조건에서 확인했다.
  - SCIM을 켰고 다른 활성 관리자가 없을 때 강등 요청에서 `last_admin`이 `local_admin_required`보다 앞서는 것은 코드로 확인했다.
  - 사용자 목록과 만들기와 지우기는 관리 권한이 있어야 한다: 시험은 `GET /users`와 `POST /users`의 403만 본다. `DELETE /users/{key}`의 403과, 거절한 뒤 사용자가 만들어지지
    않은 것은 코드로 확인했다.
  - 사용자 응답은 비밀번호 자료를 담지 않는다: 잠기지 않은 사용자의 항목에 `locked` 칸이 없는 것(시험은 잠금을 푼 응답에서만 본다), "2단계 인증을 쓰는 사용자"(요소를
    가리는 `has_factor`만 단위 시험이 있다). `logins_are_recorded_for_the_user_alone`은 `GET /users/erin`의 본문도 보지만 사용자 하나를 읽는 경로는 없어서, 이 규칙의
    근거가 되는 것은 `GET /users`의 단언뿐이다.
  - 로컬 사용자 이름은 리소스 이름 규칙을 따르고 바뀌지 않는다: "외부 사용자 꼴 이름", "이름 바꾸기". 시험은 400만 보고 코드 `invalid_request`는 보지 않는다.
  - 화면 설정 삭제 실패 시 정리 작업에 넘기는 것과 웹에서 감사자 선택은 코드로만 확인했다.
  - 역할 none은 모든 노드가 폴더 기능을 알 때만 준다: "섞인 판에서 바꾸기".
  - 비밀번호는 정책을 지난 것만 해시로 저장한다: 해시가 argon2id인 것, 거절한 뒤 사용자가 만들어지지 않은 것, "역할과 약한 비밀번호를 함께 보낸다".
  - 관리 권한이 없으면 자기 계정만 고치고 남이 있는지 알 수 없다: "id로 자기 계정을 고친다", "관리자가 없는 사용자를 고친다".
  - 역할은 관리 권한이 있어야 바꾼다: 시험은 상태 403만 보고 코드 `forbidden`과 역할이 그대로인 것은 보지 않는다.
  - 자기 비밀번호는 현재 비밀번호를 대야 바꾼다: 관리자 자신에게도 요구하는 것.
  - 현재 비밀번호 확인은 로그인과 같은 시도 제한을 받는다: "맞게 댔다"(같은 기록을 쓰는 로그인 쪽만 `successful_login_resets_failures`가 본다).
  - 관리자가 다시 정한 비밀번호는 기본으로 다음 로그인에 바꾸게 한다: "칸 없이 만들기", "칸을 켜고 만들기", 섞인 판에서 남의 비밀번호를 다시 정하는 것(시험은 만들기만 본다).
  - 비밀번호를 바꾸면 모든 노드에서 그 사용자의 세션이 끝난다: 시험의 노드 B는 같은 저장소를 쓰는 두 번째 API 서버라, 복제본이 따로인 두 노드에서는 확인하지 않았다.
  - 활성 관리자와 SCIM을 쓸 때의 로컬 관리자를 남긴다: "관리자가 둘이다".
  - 자기 계정은 지울 수 없다: 시험은 상태 409만 보고 코드 `cannot_delete_self`는 보지 않는다. 세션으로 부른 경우도 코드로만 확인했다.
  - 사용자를 지우면 딸린 자격과 권한 자리도 지운다: 2단계 인증 요소를 지우는 것, "grant가 아주 많다", "같은 이름으로 다시 만들기". 토큰은 401이 되는 것만 시험이 보고 기록이
    지워지는 것은 코드로 확인했다.
  - CLI의 사용자 명령은 이름을 그대로 서버에 전한다: "지울 이름을 찾는다"(`user list`의 열).
  - 웹 사용자 표는 사용자마다 역할과 영역과 2단계 인증 여부를 보인다: "비밀번호 바꾸기 필요" 표시. 사용자 목록 시험은 `kim`의 이동 주소를 확인한다. 이름 인코딩과 공통 화면 틀의 안내 문구는 코드로 대조했다.
  - 웹은 남의 계정을 대화상자에서 바꾸고 지우기는 확인을 받는다: "바꾸게 하기를 끄고 재설정", "재설정할 비밀번호가 정책에 못 미친다".
  - 웹은 남의 2단계 인증을 확인받고 초기화한다: 초기화한 뒤 알리고 목록을 다시 읽는 것, 2단계 인증을 쓰지 않는 사용자의 줄에 메뉴가 없는 것.
  - 웹의 사용자 만들기는 권한 없는 역할과 비밀번호 바꾸기를 기본으로 한다: "공간에 넣기가 실패했다", 만든 비밀번호에 영문 `I`·`O`·`l`·`o`가 없는 것.
  - 웹에서 자기 비밀번호를 바꾸면 로그아웃한다: "새 비밀번호를 서버가 거절했다".
- **다루지 않는 것**:
  - 영역별 SCIM 활성화는 `scim-tokens`, IdP의 사용자·그룹 동기화는 `scim-provisioning`, SAML 인증은 `saml-sso`에서 다룬다.
  - 개인 화면 설정의 저장과 주인 없는 설정 정리 — `user-preferences`. 내장 감사자와 같은 이름의 사용자 정의 역할 — `permissions`.
  - 클러스터를 만들 때의 첫 관리자 `admin`과 그 비밀번호 — `cluster-membership`
  - 비밀번호의 길이·종류·재사용·사용 기간, 바꾸기를 요구받은 세션이 쓸 수 있는 경로, 계정 잠금과 풀기(`user unlock`, 웹의 잠김 표시와
    "잠금 풀기"), 비밀번호를 다시 정한 뒤에도 남는 잠금 — `login-policy`
  - 로그인·로그아웃·`GET /auth/whoami`, 세션의 저장과 수명, 세션 세대가 다른 세션의 거절 — `login-sessions`, 로그인 시도 제한의 횟수와 시간 — `login-policy`
  - 2단계 인증의 등록, 초기화 API와 CLI(`user 2fa-reset`)가 하는 일 — `two-factor`(웹 사용자 표의 초기화 메뉴는 이 스펙이다)
  - 외부 사용자를 만들고 역할을 맞추는 로그인, 지운 외부 사용자가 다시 로그인할 때 — `auth-realms`, `oidc-sso`, `saml-sso`
  - 전역 역할이 주는 권한의 셈, 전역 역할 없이 루트 grant로 받은 `cluster.admin` — `effective-permissions`
  - grant 주기와 빼기, 사용자 이름 찾기(`GET /principals`), 지우기가 놓친 grant의 뒷정리 — `permissions`, 사용자 표의 링크가
    여는 `/settings/roles` 화면 — `permission-screens`
  - 그룹과 구성원, 지우기가 놓친 구성원 자리의 뒷정리 — `user-groups`. 지우기가 놓친 세션의 뒷정리 — `login-sessions`
  - API 토큰의 발급·범위와 주인이 바뀐 뒤의 동작 — `api-tokens`
  - 이미 열린 콘솔과 watch 연결이 사용자를 지우거나 바꾼 뒤 어떻게 되는지 — `vm-console`, `watch-stream`
  - 사용자를 바꾸는 요청의 감사 기록 — `audit-recording`, 설정 이력에서 비밀번호 해시와 이력을 가리는 것 — `config-history`
  - 쿠버네티스 구성 요소의 사용자 셋을 만드는 `k8s credentials create` — `kubernetes`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 루트 grant로 관리 권한을 받은 사용자가 하나뿐인 전역 관리자를 지울 수 있다. SCIM을 켠 영역이 없을 때의 동작 — `delete_user`는 요청자의 `cluster.admin`과 지울 대상이 자기
    자신인지만 본다. 전역 역할이 `admin`이 아니면서 루트 grant로 `cluster.admin`을 받은 요청자가 하나뿐인 관리자를 지우면 204이고 전역 역할이 `admin`인 사용자가 남지
    않는다. 의심하는 까닭 — 같은 요청자가 그 관리자의 역할을 내리려 하면 409 `last_admin`이고, `delete_user`의 주석은 자기 지우기를 막는 까닭을 마지막 관리자를 잃지 않게
    하려는 것이라고 한다. 요청자는 `cluster.admin`을 그대로 가지므로 역할을 다시 줄 수 있다. 앵커 — `crates/orbivisor-api/src/users.rs::delete_user`.
  - 결함 의심(낮음): 사용자를 지우다 토큰 지우기에서 끝나면 남은 토큰과 2단계 인증 기록을 치우는 곳이 없다. 지금 동작 — 사용자를 먼저 지우고 토큰·2단계 인증·grant·세션을
    차례로 지운다. 그 사이 저장이 실패하거나 그 사용자의 토큰 하나가 다른 쪽에서 먼저 지워지면(404로 끝난다) 뒤의 것을 건너뛴다. 리더의 정리 작업은 고아 grant·그룹 자리·
    세션과 기한이 지난 토큰만 지운다. 의심하는 까닭 — 바로 아래의 2단계 인증 지우기는 이미 없는 것을 넘기고, 나머지는 정리 작업이 뒤를 맡는다고 주석이 밝힌다. 주인이 없어
    인증에는 쓸 수 없다. 기한 없는 토큰은 관리자가 `DELETE /tokens/{key}`로 지울 수 있지만 2단계 인증 기록은 API로 지울 길이 없다. 앵커 —
    `crates/orbivisor-api/src/users.rs::delete_user`, `crates/orbivisor-api/src/janitor.rs::expired_tokens`.
  - 결함 의심(낮음): `must_change_password: true`로 만든 201 응답에 `password_change_required`가 없다. 지금 동작 — 표시는 저장되고 `GET /users`에는 나오지만, 만들기
    응답만 정책으로 셈한 칸을 채우지 않는다. 의심하는 까닭 — 응답 칸의 주석은 관리자가 정해 바꿔야 하면 참이라고 하고, `PUT /users/{key}`의 응답은 채운다. 앵커 —
    `crates/orbivisor-api/src/users.rs::create_user`.
  - 결함 의심(낮음): `user passwd`에 자기 id를 주면 현재 비밀번호를 묻지 않는다. 지금 동작 — 서버는 id도 받지만 CLI는 이름만 견주므로, 로컬 사용자면 `current_password` 없이
    보내 403 `invalid_credentials`(`the current password is wrong`)가 되고 실패로 센다. 의심하는 까닭 — 묻지도 않은 현재 비밀번호가 틀렸다고 알린다. 앵커 —
    `crates/orbivisorctl/src/cli.rs::run_cli`.
  - 결함 의심(낮음): 관리 권한이 없는 사용자가 자기 id를 하이픈 없이 쓰면 자기 계정인데도 403 `forbidden`이다. 지금 동작 — `update_user`는 하이픈이 있는 소문자 id와 이름만
    자기 것으로 본다. 의심하는 까닭 — 이름 찾기(`lookup`)와 비밀번호를 바꿔야 하는 세션의 허용 경로(`allowed_while_changing`)는 하이픈 없는 꼴도 받는다. 앵커 —
    `crates/orbivisor-api/src/users.rs::update_user`, `crates/orbivisor-api/src/login_policy.rs::allowed_while_changing`.
  - 결함 의심(낮음): 웹의 "비밀번호 만들기"가 엄격한 정책을 채우지 못한다. 지금 동작 — 늘 영문 대소문자와 숫자 16자라, 정책의 `min_classes`가 4이거나 `min_length`가 17 이상이면
    만든 비밀번호를 만들기 카드가 스스로 거절한다. 의심하는 까닭 — 정책은 `min_classes` 4와 `min_length` 128까지 받고, 카드는 그 정책을 읽어 검사한다. 앵커 —
    `web/src/accounts/create/user.tsx::generatePassword`.
  - 의문(낮음): 두 관리자가 서로를 동시에 지우면 둘 다 204이고 전역 역할이 `admin`인 사용자가 남지 않을 수 있다. 뿌리는 "알려진 한계"의 역할 내리기와 같지만, 계획 5가 받아들인
    글은 역할 내리기만 말한다. 앵커 — `crates/orbivisor-api/src/users.rs::delete_user`.
  - 의문(낮음): SCIM을 켠 영역이 없을 때 마지막 관리자를 셀 때도 영역이 지워져 로그인할 수 없는 외부 관리자도 센다. 그런 관리자만 남아도 마지막 로컬 관리자가 역할을 내려놓을 수 있다. 외부 로그인의 역할
    맞추기도 마지막 관리자를 보지 않고 `admin`을 낮춘다. 의도인지 문서에서 찾지 못했다. 앵커 — `crates/orbivisor-api/src/users.rs::update_user`,
    `crates/orbivisor-api/src/users.rs::upsert_external`.
  - 의문(낮음): `password` 없이 `must_change_password: true`만 보내면 200이지만 바꾸기 표시를 적지 않는다. 칸의 주석은 비밀번호를 정할 때의 칸이라고 하므로 어긋나지는 않지만,
    관리자가 다음 로그인에 바꾸게 한 것으로 읽을 수 있다. 앵커 — `crates/orbivisor-api/src/users.rs::update_user`.
  - 의문(낮음): `PUT /users/{key}`의 412를 요청자가 다룰 수 없다. `If-Match`를 보지 않아 읽은 뒤 바뀐 것을 막지 못하고, 처리하는 사이 로그인한 때나 실패 수만 적혀도
    판이 올라 412다. 원격 연결 고치기는 상태만 바뀌었으면 새 판에 쓴다(`docs/guide/backup.md`). 의도인지 문서에서 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/users.rs::update_user`, `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping`.
  - 의문(낮음): 범위 토큰은 토큰 만들기와 2단계 인증 바꾸기는 403이지만, 현재 비밀번호를 대면 자기 비밀번호는 바꿀 수 있다. 의도인지 문서에서 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/users.rs::update_user`, `crates/orbivisor-api/src/two_factor.rs::not_scoped`.
  - 의문(낮음): CLI에는 `must_change_password`를 정하는 옵션과 역할을 바꾸는 명령이 없다. `user create`로 만든 사용자는 관리자가 아는 비밀번호를 그대로 쓸 수 있고(웹은 기본이
    바꾸기다), `user passwd`로 다시 정한 사용자는 늘 다음 로그인에 바꿔야 한다. 의도인지 문서에서 찾지 못했다. 앵커 — `crates/orbivisorctl/src/cli.rs::UserCmd`.
