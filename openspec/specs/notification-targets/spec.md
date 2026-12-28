# notification-targets

> 기준 main `6f633c4b` (2026-12-24) · 도메인 observe · 계보 계획 60, 75, 79, 82 · 안내서 `docs/guide/cluster.md#알림-대상`

## Purpose

알림 받을 곳(리소스 종류 `notification-target`, 이 글에서는 "대상")은 경보 알림을 보낼 메일 서버(SMTP)나 webhook의 연결 정보와 비밀을 담는다.
관리자가 API·CLI·웹으로 만들고 시험해 두면, 경보를 가진 노드가 규칙에 적힌 대상마다 알림을 보내고 실패하면 다시 보낸다.
답하지 않는 대상 하나가 다른 대상의 알림을 막지 않게 하고, 저장한 비밀이 응답·기록·다른 주소로 나가지 않게 한다.

## Requirements

### Requirement: 대상은 관리자만 다룬다

API는 `GET /notification-targets`, `POST /notification-targets`, `GET /notification-targets/{key}`, `PUT /notification-targets/{key}`,
`DELETE /notification-targets/{key}`, `POST /notification-targets/{key}/test`에 모두 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 운영자와 뷰어

- **WHEN** 역할이 `viewer`나 `operator`인 사용자가 목록, 대상 하나, 시험 보내기를 부른다
- **THEN** 셋 다 403이다

#### Scenario: 관리자가 아닌 사용자의 쓰기

- **WHEN** `cluster.admin`이 없는 사용자가 대상을 만들거나 바꾸거나 지우려 한다
- **THEN** 403이다

### Requirement: 응답은 비밀 대신 있는지만 보인다

API는 대상을 돌려줄 때 SMTP 비밀번호와 webhook 토큰은 `has_password`·`has_token`으로, 헤더는 이름만 `header_names`로, webhook URL은
`scheme://host[:port]/…`로 줄여 보여야 한다(SHALL).

#### Scenario: 비밀이 든 webhook을 만든다

- **WHEN** 관리자가 경로와 질의가 있는 URL, 토큰, 헤더 `X-Api-Key`를 넣어 형식 `ntfy`의 webhook을 만든다
- **THEN** 201이고 `target.url`은 `http://127.0.0.1:<포트>/…`, `has_token`은 `true`, `header_names`는 `["X-Api-Key"]`다
- **AND** 만들기·목록·조회의 답 어디에도 토큰, 헤더 값, URL의 경로와 질의가 없다

#### Scenario: 비밀번호가 든 메일 대상

- **WHEN** 사용자와 비밀번호를 넣어 SMTP 대상을 만든다
- **THEN** `has_password`는 `true`이고 비밀번호는 답에 없다
- **AND** `host`·`port`·`tls`·`user`·`from`·`to`는 그대로 보인다

#### Scenario: 줄인 URL의 꼴

- **WHEN** URL이 사용자 정보와 질의가 든 `http://<사용자 정보>@10.0.0.1:8080/?q=1`이거나, 경로가 없는 `https://ntfy.sh`다
- **THEN** 각각 `http://10.0.0.1:8080/…`과 `https://ntfy.sh/`로 보인다
- **AND** 대상의 `ca_pem`은 비밀이 아니므로 그대로 보인다

### Requirement: 오류 글과 기록에 비밀을 남기지 않는다

API와 노드는 대상의 비밀번호, 토큰, 헤더 값, URL의 경로와 질의를 감사 기록, 보낸 기록, 시험 보내기의 오류 글, 로그에 넣지 않아야 한다(SHALL).

#### Scenario: 감사 기록

- **WHEN** 관리자가 대상 `ntfy`를 만들고 바꾸고 시험하고 지운다
- **THEN** 감사 설명은 `notification-target create ntfy`, `notification-target update ntfy`, `notification-target test ntfy`,
  `notification-target delete ntfy`이고 비밀은 없다

#### Scenario: 닿지 않는 webhook

- **WHEN** 닫힌 포트를 가리키는 webhook으로 보낸다
- **THEN** 오류 글은 `http://127.0.0.1:<포트>/…`로 시작하고 URL의 경로와 질의가 들어 있지 않다

#### Scenario: 디버그 출력

- **WHEN** 대상의 설정을 디버그 꼴로 찍는다
- **THEN** 비밀번호·토큰·헤더 값은 `***`이고 URL은 줄인 꼴이며 CA는 빠진다

### Requirement: 이름은 만들 때 정하고 바꾸지 않는다

API는 대상을 만들 때 클러스터에서 하나뿐인 이름을 요구하고, 바꾸기 본문의 `name`이 지금 이름과 다르면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 다른 이름으로 바꾸기

- **WHEN** 대상 `mail`에 `{"name": "other", …}`로 `PUT /notification-targets/mail`을 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 이름이 없거나 규칙에 맞지 않는다

- **WHEN** 만들기 본문에 `name`이 없거나, 소문자·숫자·`-`의 1~63자가 아니거나, `-`로 시작하거나 끝나거나, UUID 모양이다
- **THEN** 400 `invalid_request`다

#### Scenario: 이미 있는 이름

- **WHEN** 있는 대상과 같은 이름으로 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 키는 이름이나 id다

- **WHEN** 경로의 `{key}`에 이름이나 id를 준다
- **THEN** 같은 대상을 가리키고, 없는 대상이면 조회·바꾸기·지우기·시험 보내기가 모두 404 `not_found`다

### Requirement: SMTP 설정의 꼴을 저장 전에 본다

API는 SMTP 대상의 호스트·포트·사용자·주소가 꼴에 맞지 않거나 받는 주소가 1~20개가 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 받지 않는 값

- **WHEN** 호스트가 비었거나 빈칸·`/`·`@`가 들었거나, 포트가 0이거나, 비밀번호만 있고 사용자가 없거나, 받는 주소가 0개나 21개다
- **THEN** 400 `invalid_request`다

#### Scenario: 메일 주소에 줄바꿈

- **WHEN** 받는 주소에 줄바꿈과 다른 메일 헤더를 이어 붙인다
- **THEN** 400 `invalid_request`다
- **AND** `local@domain` 꼴이 아니거나, 빈칸·제어 문자·`<>,;"()[]\` 가운데 하나가 들었거나, 254바이트를 넘거나, 도메인이 `.`으로 시작하거나 끝나는 주소도 받지 않는다

#### Scenario: 기본값

- **WHEN** `tls`와 `enabled`를 주지 않는다
- **THEN** `tls`는 `starttls`, `enabled`는 `true`다

### Requirement: webhook 설정의 꼴을 저장 전에 본다

API는 webhook 대상의 URL이 호스트가 있는 `http://`·`https://`가 아니거나 헤더·토큰·CA가 규칙에 맞지 않으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 사설 주소

- **WHEN** URL이 `http://10.0.0.5:8080/hook`이다
- **THEN** 받는다(사내 대상을 위해 사설 주소를 막지 않는다)

#### Scenario: 받지 않는 URL

- **WHEN** URL이 `ftp://`로 시작하거나 URL이 아니다
- **THEN** 400 `invalid_request`이고 문구에는 줄인 URL만 있다

#### Scenario: 받지 않는 헤더

- **WHEN** 헤더가 17개이거나, 이름이 `Host`·`Content-Length`·`Transfer-Encoding`·`Connection`이거나, 이름에 빈칸이 있거나, 값에 줄바꿈이 있다
- **THEN** 400 `invalid_request`다

#### Scenario: 토큰을 쓰지 않는 형식

- **WHEN** 형식이 `json`·`slack`·`teams`인데 `token`을 준다
- **THEN** 400 `invalid_request`다(토큰은 `ntfy`·`gotify`만 쓴다)

#### Scenario: CA가 PEM이 아니다

- **WHEN** `ca_pem`에 `-----BEGIN CERTIFICATE-----`가 없다
- **THEN** 400 `invalid_request`다

#### Scenario: 읽을 수 없는 CA

- **WHEN** `ca_pem`에 그 머리 줄은 있지만 인증서로 읽을 수 없는 글이다
- **THEN** 저장은 되고, 보낼 때 `ca_pem holds no usable certificate`로 실패한다

### Requirement: 모든 노드가 기능을 알릴 때만 만들고 바꾼다

API는 기능 `notifications`를 알리지 않은 노드가 하나라도 있으면 대상 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절하고, 이 확인을
SMTP·webhook 설정값의 검증보다 먼저 해야 한다(SHALL).

#### Scenario: 옛 노드가 섞여 있다

- **GIVEN** `notifications`를 알리지 않은 노드 `old`가 있다
- **WHEN** 새 노드에서 `POST /notification-targets`를 부른다
- **THEN** 409 `cluster_upgrading`이고 문구에 `old`가 있다

#### Scenario: 바꾸기

- **GIVEN** 같은 상태다
- **WHEN** 있는 대상에 `PUT /notification-targets/{key}`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 기능보다 먼저 보는 것

- **GIVEN** 같은 상태다
- **WHEN** 본문에 모르는 칸이 있거나, `host`처럼 꼭 있어야 하는 칸이 없거나, 만들기의 이름이 규칙에 맞지 않는다
- **THEN** 409가 아니라 400 `invalid_request`다
- **AND** 바꿀 대상이 없으면 404 `not_found`다

#### Scenario: 섞인 판의 시험 보내기

- **GIVEN** 같은 상태다
- **WHEN** 있는 대상에 시험 보내기를 한다
- **THEN** 기능을 보지 않고 보낸다

### Requirement: 바꾸기는 통째로 하고 리비전을 지킨다

API는 `PUT /notification-targets/{key}`의 본문으로 대상을 통째로 바꾸되, `If-Match`가 있으면 그 리비전일 때만 쓰고 없으면 그 사이 바뀐
대상을 다시 읽어 최대 10번까지 해야 한다(SHALL).

#### Scenario: 낡은 리비전

- **WHEN** 지금 리비전과 다른 `If-Match`로 부른다
- **THEN** 412 `revision_mismatch`다
- **AND** 지우기도 `If-Match`가 있으면 같다

#### Scenario: `If-Match`가 없다

- **WHEN** 다른 쓰기와 열 번 거듭 부딪힌다
- **THEN** 409 `busy`다

#### Scenario: 달라진 것이 없다

- **WHEN** 채운 결과가 저장된 설정과 같다
- **THEN** 200이고 리비전은 그대로다

#### Scenario: `enabled`를 뺀다

- **GIVEN** `enabled`가 `false`인 대상이다
- **WHEN** `enabled` 없이 바꾼다
- **THEN** 기본값 `true`가 되어 다시 켜진다
- **AND** 대상의 레이블은 그대로다

#### Scenario: 종류를 바꾼다

- **GIVEN** 비밀번호가 저장된 SMTP 대상이 있다
- **WHEN** 본문의 `target.kind`를 `webhook`으로 하여 바꾼다
- **THEN** webhook 대상이 되고 앞의 비밀번호는 남지 않는다
- **AND** 이어 쓸 값이 없으므로 `token`이 없으면 토큰 없이 저장하고, 값이 빈 헤더가 있으면 400 `invalid_request`다

### Requirement: 저장한 SMTP 비밀번호는 같은 서버와 계정에만 쓴다

API는 SMTP 비밀번호가 저장된 대상의 바꾸기 본문에 `password`가 없으면 `host`·`port`·`user`·`tls`가 모두 그대로일 때만 저장한 값을 이어 쓰고,
하나라도 바뀌었으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 서버를 바꾼다

- **GIVEN** 비밀번호가 저장된 대상 `mail`이 있다
- **WHEN** `password` 없이 `host`만 바꾼다
- **THEN** 400 `invalid_request`다

#### Scenario: 보안 방식만 바꾼다

- **WHEN** `password` 없이 `tls`만 `none`에서 `starttls`로 바꾼다
- **THEN** 400 `invalid_request`이고 문구에 `tls`가 있다

#### Scenario: 비밀번호를 지운다

- **WHEN** `password`를 빈 글로 준다
- **THEN** 저장한 비밀번호를 지운다

#### Scenario: 저장한 비밀번호가 없다

- **GIVEN** 비밀번호가 없는 SMTP 대상이 있다
- **WHEN** `password` 없이 `host`를 바꾼다
- **THEN** 200이고 비밀번호 없이 저장한다

### Requirement: 저장한 webhook 비밀은 같은 URL과 CA에만 쓴다

API는 바꾸기 본문에서 저장된 토큰이 빠졌거나(형식이 토큰을 쓸 때) 저장된 헤더의 값이 빈 글이면 URL 전체와 `ca_pem`이 그대로일 때만 저장한 값을
이어 쓰고, 둘 가운데 하나라도 바뀌었으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 줄인 URL을 그대로 돌려준다

- **GIVEN** 토큰과 헤더 `X-Api-Key`가 저장된 webhook이 있다
- **WHEN** 응답의 줄인 URL, `{"X-Api-Key": ""}`를 주고 `token`은 빼고 바꾼다
- **THEN** 200이고, 이어서 시험 보내기를 하면 처음 저장한 경로로 처음의 토큰과 헤더 값이 간다

#### Scenario: 같은 호스트의 다른 경로

- **WHEN** `token` 없이 URL의 경로만 바꾸거나 호스트를 바꾼다
- **THEN** 400 `invalid_request`이고 문구에 `token`이 있다

#### Scenario: 헤더를 빼거나 값이 없는 새 헤더를 준다

- **WHEN** 저장된 헤더 이름을 본문에서 뺀다
- **THEN** 그 헤더를 지운다
- **AND** 저장된 적 없는 이름에 빈 값을 주면 400 `invalid_request`다

#### Scenario: 토큰을 쓰지 않는 형식으로 바꾼다

- **WHEN** 토큰이 저장된 `ntfy` 대상을 `token` 없이 형식 `json`으로 바꾼다
- **THEN** URL이 바뀌었는지와 관계없이 저장한 토큰을 지운다

#### Scenario: 토큰을 지운다

- **WHEN** `token`을 빈 글로 준다
- **THEN** 저장한 토큰을 지운다

#### Scenario: 저장한 토큰이 없다

- **GIVEN** 토큰도 헤더도 없는 webhook이 있다
- **WHEN** `token` 없이 URL을 바꾼다
- **THEN** 200이다

### Requirement: 규칙이 쓰는 대상은 지우지 않는다

API는 경보 규칙의 `targets`에 이름이 있는 대상을 지우려 하면 409 `in_use`로 거절하고 그 규칙의 이름을 문구에 적어야 한다(SHALL).

#### Scenario: 쓰는 규칙이 있다

- **GIVEN** 규칙 `r`의 `targets`에 `ntfy`가 있다
- **WHEN** `DELETE /notification-targets/ntfy`를 부른다
- **THEN** 409 `in_use`이고 문구에 `r`이 있다

#### Scenario: 규칙을 지운 뒤

- **WHEN** 그 규칙을 지우고 다시 지운다
- **THEN** 204다

### Requirement: 시험 보내기는 요청받은 노드에서 한 번 보낸다

API는 `POST /notification-targets/{key}/test`를 받으면 요청을 받은 노드에서 10초 안에 한 번만 보내고, 성공과 실패를 모두 200의
`ok`와 `error`로 답하며 결과를 보낸 기록에 `test`로 남겨야 한다(SHALL).

#### Scenario: 닿는 대상

- **WHEN** 대상 `mail`에 시험 보내기를 한다
- **THEN** 200 `{"ok": true}`이고 메일 제목은 `[Orbivisor <클러스터>] TEST: test notification for target mail from node <노드>`다

#### Scenario: 닿지 않는 대상

- **WHEN** 닫힌 포트를 가리키는 대상 `dead`에 시험 보내기를 한다
- **THEN** 200이고 `ok`는 `false`, `error`에 까닭이 있다
- **AND** 보낸 기록의 첫 줄은 `state`가 `test`, `target`이 `dead`, `ok`가 `false`다

#### Scenario: 꺼진 대상

- **GIVEN** `enabled`가 `false`인 대상이다
- **WHEN** 시험 보내기를 한다
- **THEN** 그래도 보낸다

### Requirement: 알림 글은 규칙과 경보가 난 것을 담는다

노드는 알림의 제목을 `[Orbivisor <클러스터>] <상태> <심각도>: <규칙> on <경보가 난 것>`으로 짓고, 본문에 규칙·심각도·경보가 난 것·값과
문턱·시각을 한 줄씩 담아야 한다(SHALL).

#### Scenario: VM의 CPU 경보

- **GIVEN** 클러스터 `lab`의 규칙 `cpu-hot`(critical, 문턱 90)이 `node1`의 VM `web1`에서 값 97.456으로 울렸다
- **WHEN** 알림을 만든다
- **THEN** 제목은 `[Orbivisor lab] FIRING critical: cpu-hot on web1`이다
- **AND** 본문에 `Rule: cpu-hot (node_metric)`, `Subject: vm web1 on node node1`, `Value: 97.46 (threshold 90)`, RFC 3339 꼴의 `Since:`가 있다

#### Scenario: 상태 낱말

- **WHEN** 해제, 이벤트, 시험 알림을 만든다
- **THEN** 상태 낱말은 `RESOLVED`, `EVENT`, `TEST`다

#### Scenario: 여러 조건 규칙

- **WHEN** 조건 트리 규칙이 울린다
- **THEN** 본문의 규칙 줄 바로 뒤에 식을 적은 `Condition:` 줄과 맞은 조건을 `; `로 이은 `Matched:` 줄이 온다

#### Scenario: 물리 네트워크 경보

- **WHEN** 노드 `svc01`의 포트 `bond0`에서 난 링크 경보를 알린다
- **THEN** 제목은 `on svc01/bond0`으로 끝나고, 본문에 웹 지도로 가는 `Map: /cluster/map?focus=port:svc01/bond0` 줄이 있다

### Requirement: webhook 본문은 고른 형식을 따른다

노드는 webhook 대상의 `format`(`json`·`slack`·`teams`·`ntfy`·`gotify`)에 맞는 본문과 헤더를 만들고 대상의 헤더를 덧붙여 POST해야 한다(SHALL).

#### Scenario: `json`

- **WHEN** 형식이 `json`이다
- **THEN** 본문은 `version`(1)·`cluster`·`state`·`severity`·`rule`·`subject`(`kind`·`id`·`name`·`node`)·`value`·`threshold`·`since`·`at`·`title`·`detail`을
  담고, 시각은 유닉스 밀리초이며 없는 값은 `null`이다
- **AND** 여러 조건 규칙이 울릴 때만 `matched`가 붙는다

#### Scenario: `json`의 포트와 부품

- **WHEN** 링크 경보나, 하드웨어 부품 또는 GPU 하나를 가리키는 경보를 보낸다
- **THEN** 링크 경보의 `subject`에는 `port`와 `map`이, 부품과 GPU 경보의 `subject`에는 `component`(부품 이름이나 장치 주소)가 더 있다
- **AND** 노드 하나로 접은 여러 조건 규칙의 경보에는 `component`가 없다

#### Scenario: `slack`과 `teams`

- **WHEN** 형식이 `slack`이나 `teams`다
- **THEN** `slack`은 `text` 하나에 `*제목*`과 본문을, `teams`는 제목과 본문을 담은 Adaptive Card를 보낸다

#### Scenario: `ntfy`

- **WHEN** 형식이 `ntfy`이고 토큰이 있으며 critical 경보가 울린다
- **THEN** 본문은 일반 텍스트이고 `Title`, `Priority: 5`, `Tags: rotating_light`, `Authorization: Bearer <토큰>` 헤더가 붙는다
- **AND** 울림과 이벤트의 우선순위는 critical 5, warning 4이고 그 밖은 모두 3이다

#### Scenario: 헤더에 쓸 수 없는 제목

- **WHEN** 형식이 `ntfy`이고 제목에 HTTP 헤더에 쓸 수 없는 글자(줄바꿈 같은 제어 문자)가 있다
- **THEN** `Title` 헤더만 빼고 보낸다

#### Scenario: `gotify`

- **WHEN** 형식이 `gotify`이고 토큰이 있다
- **THEN** 본문은 `title`·`message`·`priority`이고 토큰은 `X-Gotify-Key` 헤더로 간다
- **AND** `priority`는 울림과 이벤트에서 critical 8, warning 5이고 그 밖은 모두 2다

### Requirement: 메일은 받는 주소 모두에게 일반 텍스트 한 통으로 보낸다

노드는 SMTP 대상에 제목을 메일 제목으로 하는 일반 텍스트 메일 한 통을 `to`의 모든 주소에게 보내고, `user`가 있을 때만 인증해야 한다(SHALL).

#### Scenario: 받는 사람 둘

- **GIVEN** `user`가 있고 `to`가 `a@example.com`과 `b@example.com`인 대상이다
- **WHEN** 시험 보내기를 한다
- **THEN** 서버는 `AUTH`, `MAIL FROM`, 주소마다의 `RCPT TO`를 받는다
- **AND** 메일은 `Content-Type: text/plain`이고 비밀번호가 들어 있지 않다

### Requirement: TLS로 보낼 때는 서버 인증서를 확인하고 낮추지 않는다

노드는 SMTP `tls`가 `starttls`나 `tls`이면 암호화한 연결에서만 보내고, `https` webhook과 함께 서버 인증서를 OS 신뢰 저장소로(webhook에
`ca_pem`이 있으면 그 CA로만) 확인해야 한다(SHALL).

#### Scenario: STARTTLS를 모르는 메일 서버

- **GIVEN** `tls`가 `starttls`다
- **WHEN** 서버가 STARTTLS를 내놓지 않는다
- **THEN** 평문으로 이어 가지 않고 실패한다

#### Scenario: 사설 CA

- **GIVEN** webhook에 `ca_pem`이 있다
- **WHEN** 서버 인증서가 그 CA로 확인되지 않는다
- **THEN** OS가 믿는 인증서여도 실패한다

### Requirement: webhook은 2xx만 성공이고 리디렉션을 따르지 않는다

노드는 webhook의 답이 2xx일 때만 보낸 것으로 보고, 리디렉션을 따라가지 않으며, 2xx가 아닌 답의 까닭에는 줄인 URL과 HTTP 상태만 적어야 한다(SHALL).

#### Scenario: 리디렉션

- **WHEN** 받는 쪽이 302로 답한다
- **THEN** 따라가지 않고 `<줄인 URL>: HTTP 302 Found`로 실패한다

#### Scenario: 받는 쪽의 오류

- **WHEN** 받는 쪽이 404와 본문으로 답한다
- **THEN** 실패이고 오류 글에 답의 본문은 없다

#### Scenario: 답을 받지 못했다

- **WHEN** 연결하지 못했거나, 10초가 지났거나, 서버 인증서를 믿을 수 없다
- **THEN** 실패이고 까닭은 줄인 URL 뒤에 연결 오류의 글을 이은 것이다

### Requirement: 경보를 가진 노드가 규칙의 대상마다 보낸다

경보 엔진은 알릴 일이 생기면 규칙의 `targets`에 있는 대상마다 알림 하나를 자기 노드의 보내기 대기열에 넣고, `targets`가 비었으면 아무 데도 보내지
않으며, 보내기가 끝나기를 기다리지 않아야 한다(SHALL).

#### Scenario: 울림과 해제

- **GIVEN** 규칙 `cpu-hot`의 `targets`가 `["ops"]`다
- **WHEN** 이 노드의 경보가 울리고 나중에 풀린다
- **THEN** 대상 `ops`가 `state`가 `firing`인 알림과 `resolved`인 알림을 받는다
- **AND** 보낸 기록의 `node`는 보낸 노드의 이름이다

#### Scenario: 대상이 없는 규칙

- **GIVEN** `targets`가 빈 규칙과 `["ops"]`인 규칙이 함께 울린다
- **WHEN** 알림을 보낸다
- **THEN** `ops`의 알림 하나만 나가고, 빈 규칙의 경보는 `GET /alerts`에만 보이며 보낸 기록에는 없다

### Requirement: 보낸 결과는 기록에 한 줄로 남는다

노드는 보내기가 끝나거나 알림을 버릴 때마다 `at`·`node`·`state`·`target`·`ok`를 담은 한 줄을 보낸 기록에 남기고, 실패면 그 까닭을 `error`에
적어야 한다(SHALL).

#### Scenario: 경보 알림

- **WHEN** 노드 `node1`이 규칙 `cpu-hot`의 울림을 대상 `ops`에 보낸다
- **THEN** 보낸 기록에 `node`가 `node1`, `state`가 `firing`, `rule`이 `cpu-hot`, `target`이 `ops`, `ok`가 `true`인 줄이 남는다
- **AND** `subject`는 경보가 난 것의 이름이고, 포트나 부품이 있으면 `svc01/bond0`처럼 붙인다

#### Scenario: 규칙이 없는 알림

- **WHEN** 시험 알림이나 몇 건을 보내지 않았는지 적은 알림을 보낸다
- **THEN** 그 줄에는 `rule`과 `subject`가 없다

### Requirement: 실패한 보내기는 세 번 다시 하고 마지막 결과만 남긴다

노드는 보내기가 실패하면 30초, 2분, 10분 뒤에 다시 하고, 성공하거나 다시 하기를 다 쓴 때의 결과 하나만 보낸 기록에 남겨야 한다(SHALL).

#### Scenario: 한 번 실패한 뒤 성공

- **GIVEN** 받는 쪽이 처음 한 번 500으로 답한다
- **WHEN** 기다린 뒤 다시 보낸다
- **THEN** 알림이 도착한다

#### Scenario: 끝까지 실패

- **WHEN** 처음과 다시 하기 세 번이 모두 실패한다
- **THEN** 보낸 기록에 `ok`가 `false`이고 `error`가 `(after 4 attempts)`로 끝나는 한 줄이 남는다

### Requirement: 답하지 않는 대상이 다른 대상을 막지 않는다

노드는 알림을 동시에 네 개까지, 한 대상에는 하나씩, 한 번에 10초까지만 보내고, 기다리는 대상들을 돌아가며 꺼내야 한다(SHALL).

#### Scenario: 응답 없는 대상에 몰린다

- **GIVEN** 연결만 받고 답하지 않는 대상 `slow`에 알림 여덟 개가 밀려 있다
- **WHEN** 대상 `fast`에 알림이 하나 생긴다
- **THEN** `fast`의 알림은 `slow`를 기다리지 않고 바로 간다

#### Scenario: 차례

- **GIVEN** 대상 `a`·`b`·`c`에 알림이 셋씩 있고 한 번에 하나씩만 보낼 수 있다
- **WHEN** 여섯 개를 보낸다
- **THEN** 차례는 `a`, `b`, `c`, `a`, `b`, `c`다

### Requirement: 분당 20개를 넘는 알림은 하나로 묶는다

노드는 대기열에서 처음 꺼낸 알림을 대상마다 1분에 20개까지만 보내고, 넘은 것은 그 1분이 끝난 뒤 몇 건을 보내지 않았는지 적은 알림 하나로 보내야 한다(SHALL).

#### Scenario: 상한을 넘었다

- **GIVEN** 상한이 두 개인 설정에서 한 창에 알림 다섯 개가 생긴다
- **WHEN** 창이 끝난다
- **THEN** 두 개는 그대로 갔고, `3 more notifications were held back by the rate limit of <대상>`이라는 알림이 하나 더 간다
- **AND** 그 알림의 `state`는 `firing`, `rule`은 `null`, 심각도는 묶은 것 가운데 가장 높은 것이다
- **AND** 묶은 알림은 하나씩 보낸 기록에 남지 않고 `dropped:`도 없으며, 묶어 보낸 알림의 결과 한 줄만 남는다

#### Scenario: 세지 않는 것

- **WHEN** 실패한 알림을 다시 보내거나, 몇 건을 보내지 않았는지 적은 알림이나 시험 알림을 보낸다
- **THEN** 1분에 20개에 넣지 않으므로, 실제로 나가는 수는 20개를 넘을 수 있다

#### Scenario: 한 대상의 줄이 길다

- **GIVEN** 대상 하나의 차례를 기다리는 알림이 20개다
- **WHEN** 하나가 더 줄을 선다
- **THEN** 그 줄의 가장 오래된 것을 보내지 않고 묶은 수에 더한다

#### Scenario: 노드마다 센다

- **WHEN** 두 노드가 같은 대상에 보낸다
- **THEN** 상한은 노드마다 따로다

### Requirement: 보낼 수 없게 된 알림은 버리고 까닭을 기록한다

노드는 대기열이 넘친 알림, 대상의 차례를 기다리는 사이 처음 넣은 뒤 15분이 지난 알림, 같은 경보의 해제 알림을 받은 뒤에 다시 하기를 기다리던 울림
알림을 버리고 보낸 기록에 `dropped:`로 시작하는 까닭을 남겨야 한다(SHALL).

#### Scenario: 대기열이 찼다

- **GIVEN** 보내기가 밀려 노드의 대기열 1000개가 찼다
- **WHEN** 알림이 더 생긴다
- **THEN** 새 알림을 버리고 `dropped: the send queue is full`로 기록한다
- **AND** 대상의 차례를 기다리는 알림이 모두 합쳐 1000개를 넘으면 가장 긴 줄의 가장 오래된 것을 같은 까닭으로 버린다

#### Scenario: 너무 오래 기다렸다

- **WHEN** 처음 대기열에 넣은 뒤 15분이 지난 알림이 아직 대상의 차례를 기다린다(다시 하기를 기다린 시간도 넣어 센다)
- **THEN** `dropped: not sent in time`으로 기록하고 보내지 않는다

#### Scenario: 그 사이 풀렸다

- **GIVEN** 울림 알림이 한 번 실패해 다시 하기를 기다린다
- **WHEN** 노드가 같은 대상에 보낼 같은 경보의 해제 알림을 대기열에서 꺼낸다
- **THEN** 울림 알림을 버리고 `dropped: the alert was resolved before the retry`로 기록한다
- **AND** 아직 한 번도 보내지 않은 울림 알림과 다른 대상의 것은 그대로 보낸다

#### Scenario: 해제를 알리지 않는 규칙

- **GIVEN** 규칙의 `send_resolved`가 `false`이거나 무음이 해제 알림을 막는다
- **WHEN** 다시 하기를 기다리는 사이에 경보가 풀린다
- **THEN** 해제 알림이 대기열에 오지 않으므로 울림 알림을 계속 다시 보낸다

### Requirement: 보낼 때의 대상 설정을 따른다

노드는 보낼 때마다 대상을 다시 읽어, 꺼진 대상의 알림은 기록 없이 건너뛰고 없어진 대상의 알림은 다시 하지 않고 실패로 기록해야 한다(SHALL).

#### Scenario: 꺼진 대상

- **GIVEN** 대상의 `enabled`가 `false`다
- **WHEN** 그 대상의 알림을 보낼 차례가 온다
- **THEN** 보내지 않고 보낸 기록에도 남기지 않는다

#### Scenario: 없어진 대상

- **WHEN** 알림이 기다리는 사이에 대상이 지워졌다
- **THEN** `notification target "<이름>" not found`로 한 번 기록하고 끝낸다

#### Scenario: 기다리는 사이에 고친 대상

- **WHEN** 다시 하기를 기다리는 사이에 대상의 주소를 고친다
- **THEN** 다음 보내기는 새 주소로 간다

### Requirement: CLI는 만들 때 비밀을 묻는다

CLI는 `notify target create smtp`의 `--password`, `notify target create webhook`의 `--token`·`--url -`·값 없는 `--header NAME`을 받으면 그 값을
터미널에서 보이지 않게 묻거나 표준 입력에서 한 줄씩 읽어야 한다(SHALL).

#### Scenario: 메일 대상

- **WHEN** `orbivisorctl notify target create ops-mail smtp --host mail.example --user bot --password --from … --to …`를 부른다
- **THEN** 비밀번호를 묻고, `--port`는 587, `--tls`는 `starttls`로 보낸다
- **AND** `--password` 뒤에 값을 붙이면 명령을 받지 않는다

#### Scenario: webhook 대상

- **WHEN** `notify target create push webhook --url - --format ntfy --token --header Authorization --disabled`를 부른다
- **THEN** URL, 헤더 값, 토큰을 차례로 묻고 `enabled`가 `false`인 대상을 만든다

#### Scenario: 빈 답

- **WHEN** 묻는 말에 빈 값으로 답한다
- **THEN** 오류로 끝나고 대상을 만들지 않는다

### Requirement: CLI의 바꾸기는 준 것만 바꾼다

CLI의 `notify target set`은 읽은 대상에 준 옵션만 덮어 보내고, 주지 않은 비밀은 서버가 지키도록 비워 보내야 한다(SHALL).

#### Scenario: 받는 주소만 바꾼다

- **GIVEN** 비밀번호가 저장된 `ops-mail`이 있다
- **WHEN** `notify target set ops-mail --to c@example --disable`을 부른다
- **THEN** 본문에 `password`가 없고 나머지는 읽은 값 그대로다
- **AND** 읽은 리비전을 `If-Match`로 보낸다

#### Scenario: 지우는 옵션

- **WHEN** `--no-user`, `--no-password`, `--no-token`, `--no-ca`, `--rm-header NAME`을 준다
- **THEN** 그 값을 지우고, `--no-user`는 비밀번호도 지운다

#### Scenario: 종류가 다른 옵션

- **WHEN** 메일 대상에 `--token`을, webhook 대상에 `--host`를 준다
- **THEN** 보내지 않고 오류로 끝난다

### Requirement: CLI는 대상을 표로 보이고 시험의 실패를 오류로 끝낸다

CLI는 `notify target list`에 이름·종류·켜짐·보내는 곳을 표로 보이고, `notify target test`의 답이 `ok: false`이면 까닭을 적어 오류로 끝나야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `orbivisorctl notify target list`를 부른다
- **THEN** 열은 `NAME`, `KIND`, `ENABLED`, `DESTINATION`이고 메일은 `mail.example:587 -> a@example,b@example`, webhook은 `slack https://hooks.example/…`처럼 보인다
- **AND** `notify target get`은 비밀 없는 대상을 JSON으로 보인다

#### Scenario: 시험이 실패한다

- **WHEN** `notify target test hook`의 답이 `ok: false`다
- **THEN** `test notification to hook failed: <까닭>`으로 끝난다

#### Scenario: 지우기

- **WHEN** `notify target delete hook`을 부르는데 쓰는 규칙이 있다
- **THEN** 서버의 `in_use` 오류로 끝난다

### Requirement: 웹 화면은 관리자에게만 대상과 시험 보내기를 보인다

웹 화면 `/settings/notifications`는 대상을 읽을 수 있는 관리자에게만 목록과 시험 단추를 보이고, 시험의 결과와 실패한 까닭을 알려야 한다(SHALL).

#### Scenario: 관리자가 아니다

- **WHEN** 운영자가 `/settings/notifications`를 연다
- **THEN** 관리자만 다룰 수 있다는 글만 보인다

#### Scenario: 시험 보내기

- **WHEN** 관리자가 `ops-mail`의 시험 단추를 누르고 답이 `ok: false`다
- **THEN** 대상 이름과 `error`를 담은 실패 알림이 뜬다

#### Scenario: 쓰는 대상을 지운다

- **WHEN** 지우기 확인을 누르고 서버가 409 `in_use`로 답한다
- **THEN** 확인 창에 아직 쓰고 있다는 까닭이 보인다

### Requirement: 웹 작성기는 비밀이 필요한 바꾸기를 보내기 전에 막는다

웹 작성기는 저장된 비밀을 계속 쓰는 채로 서버·포트·사용자·보안 방식이나 URL·CA를 바꾸면서 그 비밀을 다시 넣거나 지우지 않았으면 요청을 보내지
않고 그 칸을 열어야 한다(SHALL).

#### Scenario: 메일 서버를 바꾼다

- **WHEN** 비밀번호가 저장된 `ops-mail`의 SMTP 서버만 바꾸고 저장을 누른다
- **THEN** 요청이 가지 않고 로그인 칸이 열려 비밀번호를 다시 넣거나 지우라고 알린다

#### Scenario: 그대로 저장한다

- **WHEN** webhook의 URL과 헤더 값을 건드리지 않고 켜기만 바꾼다
- **THEN** 줄인 URL과 빈 헤더 값을 읽은 리비전의 `If-Match`와 함께 보낸다

#### Scenario: 비밀을 더 쓰지 않는 바꾸기

- **WHEN** 비밀번호가 저장된 메일 대상의 사용자를 비우거나, 토큰이 저장된 `ntfy` 대상을 토큰을 쓰지 않는 형식으로 바꾼다
- **THEN** 막지 않고 `password`나 `token`을 빈 글로 보내 저장한 비밀을 지운다

#### Scenario: 요청 보기

- **WHEN** 토큰을 넣은 새 대상의 "요청 보기"를 연다
- **THEN** 비밀번호·토큰·헤더 값은 `••••••`로 가려 보인다

#### Scenario: 비슷하게 만들기

- **WHEN** 있는 webhook `chat`에서 "비슷하게 만들기"를 고른다
- **THEN** 이름은 `chat-2`이고 URL과 헤더 값은 비어 있어 다시 넣어야 한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 대상은 관리자만 다룬다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` | 시험 |
| 응답은 비밀 대신 있는지만 보인다 | `crates/orbivisor-types/src/alert.rs::NotificationTargetView` `crates/orbivisor-types/src/alert.rs::redact_url` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` `crates/orbivisor-types/src/alert.rs::redacts_urls` | 시험 |
| 오류 글과 기록에 비밀을 남기지 않는다 | `crates/orbivisor-api/src/alerts/send.rs::send_webhook` `crates/orbivisor-api/src/alerts/send.rs::send_mail` `crates/orbivisor-types/src/alert.rs::WebhookTarget` `crates/orbivisor-types/src/alert.rs::SmtpTarget` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` `crates/orbivisor-api/src/alerts/send.rs::webhook_errors_name_only_the_redacted_url` `crates/orbivisor-types/src/alert.rs::debug_hides_secrets` | 시험 |
| 이름은 만들 때 정하고 바꾸지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::create_notification_target` `crates/orbivisor-api/src/alerts/mod.rs::update_notification_target` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` | — | 코드 |
| SMTP 설정의 꼴을 저장 전에 본다 | `crates/orbivisor-types/src/alert.rs::SmtpTarget::validate` `crates/orbivisor-types/src/alert.rs::valid_address` `crates/orbivisor-api/src/alerts/mod.rs::target_spec` | `crates/orbivisor-types/src/alert.rs::validates_smtp` | 시험 |
| webhook 설정의 꼴을 저장 전에 본다 | `crates/orbivisor-types/src/alert.rs::WebhookTarget::validate` `crates/orbivisor-api/src/alerts/mod.rs::target_spec` | `crates/orbivisor-types/src/alert.rs::validates_webhooks` | 시험 |
| 모든 노드가 기능을 알릴 때만 만들고 바꾼다 | `crates/orbivisor-api/src/alerts/mod.rs::create_notification_target` `crates/orbivisor-api/src/alerts/mod.rs::update_notification_target` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::NOTIFICATIONS` | `crates/orbivisor-api/tests/alerts.rs::writes_wait_for_every_node_to_know_notifications` | 시험 |
| 바꾸기는 통째로 하고 리비전을 지킨다 | `crates/orbivisor-api/src/alerts/mod.rs::update_notification_target` `crates/orbivisor-api/src/alerts/mod.rs::target_spec` `crates/orbivisor-api/src/alerts/mod.rs::NotificationTargetRequest` | — | 코드 |
| 저장한 SMTP 비밀번호는 같은 서버와 계정에만 쓴다 | `crates/orbivisor-api/src/alerts/mod.rs::smtp_of` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` | 시험 |
| 저장한 webhook 비밀은 같은 URL과 CA에만 쓴다 | `crates/orbivisor-api/src/alerts/mod.rs::webhook_of` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` | 시험 |
| 규칙이 쓰는 대상은 지우지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::delete_notification_target` | `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` | 시험 |
| 시험 보내기는 요청받은 노드에서 한 번 보낸다 | `crates/orbivisor-api/src/alerts/mod.rs::test_notification_target` `crates/orbivisor-api/src/alerts/send.rs::deliver` | `crates/orbivisor-api/tests/alerts.rs::test_sends_reach_the_webhook_in_each_format` `crates/orbivisor-api/tests/alerts.rs::test_sends_reach_an_smtp_server` | 시험 |
| 알림 글은 규칙과 경보가 난 것을 담는다 | `crates/orbivisor-api/src/alerts/send.rs::Notification` `crates/orbivisor-api/src/alerts/send.rs::map_path` | `crates/orbivisor-api/src/alerts/send.rs::titles_and_text_name_the_rule_and_subject` `crates/orbivisor-api/src/alerts/send.rs::tree_notifications_carry_the_condition_and_matches` | 시험 |
| webhook 본문은 고른 형식을 따른다 | `crates/orbivisor-api/src/alerts/send.rs::webhook_request` | `crates/orbivisor-api/tests/alerts.rs::test_sends_reach_the_webhook_in_each_format` `crates/orbivisor-api/src/alerts/send.rs::json_format_has_the_documented_fields` `crates/orbivisor-api/src/alerts/send.rs::slack_and_teams_bodies` `crates/orbivisor-api/src/alerts/send.rs::ntfy_sends_text_with_headers_and_gotify_json_with_its_key` `crates/orbivisor-api/tests/alerts.rs::link_alerts_fire_per_port_with_the_impact_and_resolve` `crates/orbivisor-api/tests/alerts.rs::hardware_alerts_fire_per_component_and_resolve` | 시험 |
| 메일은 받는 주소 모두에게 일반 텍스트 한 통으로 보낸다 | `crates/orbivisor-api/src/alerts/send.rs::smtp_message` `crates/orbivisor-api/src/alerts/send.rs::send_mail` | `crates/orbivisor-api/src/alerts/send.rs::mail_is_plain_text_with_the_title_as_subject` `crates/orbivisor-api/tests/alerts.rs::test_sends_reach_an_smtp_server` | 시험 |
| TLS로 보낼 때는 서버 인증서를 확인하고 낮추지 않는다 | `crates/orbivisor-api/src/alerts/send.rs::send_mail` `crates/orbivisor-api/src/alerts/send.rs::send_webhook` | — | 코드 |
| webhook은 2xx만 성공이고 리디렉션을 따르지 않는다 | `crates/orbivisor-api/src/alerts/send.rs::send_webhook` | — | 코드 |
| 경보를 가진 노드가 규칙의 대상마다 보낸다 | `crates/orbivisor-api/src/alerts/engine.rs::Engine::send` `crates/orbivisor-api/src/alerts/send.rs::Sender::enqueue` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-api/tests/alerts.rs::screen_only_rules_fire_on_screen_and_send_nothing` | 시험 |
| 보낸 결과는 기록에 한 줄로 남는다 | `crates/orbivisor-api/src/alerts/send.rs::record_of` `crates/orbivisor-api/src/alerts/send.rs::finish` `crates/orbivisor-api/src/alerts/send.rs::dropped` `crates/orbivisor-api/src/alerts/book.rs::record` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-api/tests/alerts.rs::test_sends_reach_the_webhook_in_each_format` | 시험 |
| 실패한 보내기는 세 번 다시 하고 마지막 결과만 남긴다 | `crates/orbivisor-api/src/alerts/send.rs::attempt` `crates/orbivisor-api/src/alerts/send.rs::SenderConfig` | — | 코드 |
| 답하지 않는 대상이 다른 대상을 막지 않는다 | `crates/orbivisor-api/src/alerts/send.rs::Lanes::next` `crates/orbivisor-api/src/alerts/send.rs::SenderConfig` | `crates/orbivisor-api/src/alerts/send.rs::a_black_holed_target_does_not_delay_other_targets` `crates/orbivisor-api/src/alerts/send.rs::lanes_take_turns` | 시험 |
| 분당 20개를 넘는 알림은 하나로 묶는다 | `crates/orbivisor-api/src/alerts/send.rs::admit` `crates/orbivisor-api/src/alerts/send.rs::held_over` `crates/orbivisor-api/src/alerts/send.rs::Lanes::push` | `crates/orbivisor-api/tests/alerts.rs::sends_are_retried_and_rate_limited` `crates/orbivisor-api/src/alerts/send.rs::the_rate_limit_holds_over_and_summarizes` `crates/orbivisor-api/src/alerts/send.rs::a_lane_holds_at_most_a_window_and_drops_stale_jobs` | 시험 |
| 보낼 수 없게 된 알림은 버리고 까닭을 기록한다 | `crates/orbivisor-api/src/alerts/send.rs::dropped` `crates/orbivisor-api/src/alerts/send.rs::Lanes::expire` `crates/orbivisor-api/src/alerts/send.rs::Job::superseded` `crates/orbivisor-api/src/alerts/send.rs::run` | `crates/orbivisor-api/src/alerts/send.rs::the_queue_bound_holds_while_sends_are_stuck` `crates/orbivisor-api/src/alerts/send.rs::full_lanes_shed_the_oldest_job_of_the_longest_lane` `crates/orbivisor-api/src/alerts/send.rs::a_lane_holds_at_most_a_window_and_drops_stale_jobs` `crates/orbivisor-api/src/alerts/send.rs::a_resolved_alert_supersedes_pending_firing_retries` | 시험 |
| 보낼 때의 대상 설정을 따른다 | `crates/orbivisor-api/src/alerts/send.rs::attempt` | — | 코드 |
| CLI는 만들 때 비밀을 묻는다 | `crates/orbivisorctl/src/alerts.rs::target_create_body` `crates/orbivisorctl/src/alerts.rs::ask_secret` | `crates/orbivisorctl/src/alerts.rs::target_create_asks_for_secrets` | 시험 |
| CLI의 바꾸기는 준 것만 바꾼다 | `crates/orbivisorctl/src/alerts.rs::target_set_body` `crates/orbivisorctl/src/alerts.rs::target` | `crates/orbivisorctl/src/alerts.rs::target_set_keeps_the_stored_secrets` | 시험 |
| CLI는 대상을 표로 보이고 시험의 실패를 오류로 끝낸다 | `crates/orbivisorctl/src/alerts.rs::target` `crates/orbivisorctl/src/alerts.rs::target_row` | `crates/orbivisorctl/src/alerts.rs::target_commands_call_the_api` | 시험 |
| 웹 화면은 관리자에게만 대상과 시험 보내기를 보인다 | `web/src/alerts/NotificationTargetsPage.tsx::NotificationTargetsPage` | `web/src/alerts/NotificationTargetsPage.test.tsx` | 시험 |
| 웹 작성기는 비밀이 필요한 바꾸기를 보내기 전에 막는다 | `web/src/alerts/targets.ts::checkTargetForm` `web/src/alerts/targets.ts::targetRequestOf` `web/src/alerts/create/target.tsx::maskTarget` `web/src/alerts/create/target.tsx::similarTarget` | `web/src/alerts/targets.test.ts` `web/src/alerts/NotificationTargetsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md` §9·§17(계획 60) — 대상 둘, 다섯 형식, 다시 하기와 상한. 같은 문서의
    리뷰 1이 대기열의 실제 상한·대상마다 하나씩·URL 전체와 TLS 방식으로 비밀 묶기를, 리뷰 2가 15분 기한·대상마다의 줄 20개·돌아가는 차례·풀린 경보의 다시 하기 버리기를 더했다.
  - 계획 75는 링크 경보의 포트와 지도 경로를, 계획 82는 조건 트리의 `Condition:`·`Matched:` 줄과 부품을 더했다. 계획 79는 대상이 없는 규칙을 허용했다.
  - 웹 작성기는 만들기 개편(`docs/superpowers/specs/2026-12-06-create-ux-design.md`)의 것이다(코드 주석으로 확인, 그 설계는 통독하지 않았다).
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "알림"의 첫 단락 — 옛 노드가 섞이면 규칙·대상의 만들기·바꾸기·지우기가 409 `cluster_upgrading`이다 — 대상 지우기는 기능을 보지 않는다(시험 보내기도 같다).
    앵커 `crates/orbivisor-api/src/alerts/mod.rs::delete_notification_target`.
  - 같은 문서 "알림 대상"의 비밀 — CLI는 비밀을 명령 인자로 받지 않는다 — 비밀번호와 토큰만 그렇고, `--header NAME=VALUE`와 `--url <URL>`은 값을 인자로도 받는다.
    앵커 `crates/orbivisorctl/src/alerts.rs::put_headers`, `crates/orbivisorctl/src/alerts.rs::url_arg`.
  - API 문서로 나가는 `NotificationTargetRequest`의 설명과 CLI `notify target set`의 도움말 — webhook의 출처(scheme·host·port)와 CA가 그대로면 토큰·헤더 값을 지킨다. SMTP는
    호스트·포트·사용자만 말한다 — URL 전체가 같아야 하고 SMTP는 `tls`도 본다. 안내서는 코드와 맞는다. 앵커 `crates/orbivisor-api/src/alerts/mod.rs::webhook_of`,
    `crates/orbivisor-api/src/alerts/mod.rs::smtp_of`.
  - `docs/guide/cluster.md` "알림 대상"의 형식 표 — `json` 본문의 `subject`는 `kind`·`id`·`name`·`node`뿐이다 — 링크 경보는 `port`와 `map`을, 부품·GPU 경보는 `component`를, 여러 조건
    규칙은 `matched`를 더 보낸다. `map`·`matched`는 같은 문서의 다른 절이, `component`는 `docs/guide/hardware.md`가 적었고, `port`를 적은 곳은 안내서에서 찾지 못했다.
    앵커 `crates/orbivisor-api/src/alerts/send.rs::webhook_request`.
  - `docs/architecture.md` §12.5의 "통지 대상" — 보내기 설정의 자리를 `send.rs:400-418`로 가리킨다 — 그 줄은 한 번 보내기와 기록 만들기이고, 설정은 `SenderConfig`에 있다(적힌 값은
    코드와 같다). 앵커 `crates/orbivisor-api/src/alerts/send.rs::SenderConfig`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 대상은 관리자만 다룬다: "관리자가 아닌 사용자의 쓰기".
  - 응답은 비밀 대신 있는지만 보인다: SMTP의 `host`·`port`·`tls`·`user`·`from`·`to`와 `ca_pem`이 그대로 보이는 것.
  - SMTP·webhook 설정의 꼴: 단위 시험은 검증 함수를 보고, API가 400으로 바꾸는 것은 코드로 확인했다. 호스트의 `/`·`@`와 헤더 `Content-Length`·`Transfer-Encoding`·`Connection`의 거절은 시험이 없다. 기본값의 `enabled`는 API 시험이, `tls`의 기본값은 코드가 근거다.
    메일 주소의 254바이트·쓸 수 없는 글자·도메인의 `.`과 "읽을 수 없는 CA"도 코드로 확인했다.
  - 모든 노드가 기능을 알릴 때만 만들고 바꾼다: "바꾸기", "기능보다 먼저 보는 것", "섞인 판의 시험 보내기", 문구의 노드 이름, 설정값의 검증보다 먼저라는 것(시험은 경보 규칙으로 본다).
  - 저장한 SMTP 비밀번호: "비밀번호를 지운다", "저장한 비밀번호가 없다". 저장한 webhook 비밀: "헤더를 빼거나 값이 없는 새 헤더를 준다", "토큰을 쓰지 않는 형식으로 바꾼다", "토큰을 지운다",
    "저장한 토큰이 없다", CA만 바꾼 때.
  - 규칙이 쓰는 대상은 지우지 않는다: 문구의 규칙 이름.
  - 시험 보내기: "꺼진 대상", 10초 제한.
  - 알림 글: "상태 낱말"의 `EVENT`, "물리 네트워크 경보"의 `Map:` 줄(시험은 제목과 webhook의 `map`을 본다).
  - webhook 본문: `ntfy`의 warning 우선순위, `gotify`의 warning 우선순위, GPU 경보의 `component`, "헤더에 쓸 수 없는 제목".
  - 보낸 결과: 포트·부품을 붙인 `subject`, "규칙이 없는 알림"에 `rule`과 `subject`가 없는 것.
  - 답하지 않는 대상: 동시에 넷과 10초라는 기본값.
  - 분당 20개: 20개와 1분이라는 기본값, 묶은 알림의 심각도가 가장 높은 것인지, 묶은 알림의 `rule`이 `null`인 것과 묶인 알림이 기록에 남지 않는 것, "세지 않는 것", "노드마다 센다".
  - 버리기: 1000개와 15분이라는 기본값, `not sent in time`과 `resolved before the retry` 문구가 기록에 남는 것(시험은 버리는 까닭까지만 본다), "해제를 알리지 않는
    규칙".
  - CLI: "빈 답", `If-Match`를 보내는 것, `--no-password`·`--no-token`, `notify target get`. 지우기의 `in_use`는 `metrics-it`나 `qemu-it`를 켠 E2E
    `crates/orbivisord/tests/alerts.rs`가 본다.
  - 웹 작성기: "비밀을 더 쓰지 않는 바꾸기"에서 막지 않는 것(시험은 보내는 본문을 본다).
  - 근거가 `코드`인 "실패한 보내기는 세 번 다시 하고 마지막 결과만 남긴다"에서 다시 보낸 알림이 도착하는 것만은 `sends_are_retried_and_rate_limited`가 짧은 간격 한 번으로 본다.
- **다루지 않는 것**:
  - 경보의 평가와 단계, 되풀이와 해제, 이벤트를 한 번만 알리기, 무음이 알림을 막고 끝난 뒤 알리는 것, `GET /alerts`와 `GET /alerts/history`(권한에 따라 대상 이름과 오류를 빼는 것, 기록 파일의
    크기와 돌리기) — `alerts`
  - 규칙의 `targets` 검증(없는 대상, 16개까지) — `alert-rules`, 규칙 작성기 안에서 대상을 바로 만드는 카드 — `alert-rule-builder`, 기본 규칙에 대상 붙이기와 링크·SDN·DR 묶음 — `alert-defaults`
  - 링크·본딩 경보의 문구와 조건 — `physical-network`, 하드웨어 경보의 부품 — `hardware-health`
  - 매니페스트 `NotificationTarget`의 적용 — `declarative-apply`, 내보내기 — `manifest-export`, 비밀 참조(`secretRef`·`secretFrom`) — `declarative-compare`, 설정 이력에서 비밀을 가리고 되돌리는 것 — `config-history`
  - `watch`로 대상을 구독할 수 없는 것(400) — `watch-stream`, 원격 클러스터의 이 경로를 허브의 관리자에게만 중계하는 것 — `remote-proxy`
  - 역할과 `cluster.admin`의 계산 — `permissions`·`effective-permissions`, 감사 한 줄의 꼴 — `audit-recording`, 기능 협상의 공통 규칙 — `version-compat`
  - 설정 화면의 틀과 처음 설정 도우미의 "알림 받을 곳" 단계 — `settings-ui`
  - systemd에 준비와 생존을 알리는 `crates/orbivisord/src/notify.rs` — 경보 알림과 무관하다(이름만 같다)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 알림 대상의 비밀번호·토큰을 보낼 곳만 바꾸면 막히지 않는다. 비밀을 넣기 전의 줄로 되돌릴 때의 같은 뿌리는 `Q-1697`(`config-history`)이다.
  - 의문: 노드 데몬이 멈추면 대기열과 다시 하기를 기다리던 알림이 모두 기록 없이 사라진다. 지금 동작 — 대기열은 메모리에만 있고 멈출 때 버린다. 엔진은 상태를 먼저 쓰고 보내므로(`alerts`), 다시
    켠 뒤 울림은 되풀이 시각이 되어야 다시 가고 해제와 이벤트는 다시 가지 않는다. 버린다는 것은 코드 주석이, 다시 보내지 않는 쪽을 고른 것은 안내서 "한계"가 적었다. 다만 안내서는 상태를 쓴
    직후의 알림 하나만 말하고, 기다리던 여러 알림이 함께 사라지며 기록에도 남지 않는다는 말은 없다. 앵커 `crates/orbivisor-api/src/alerts/send.rs::Sender::shutdown`,
    `crates/orbivisor-api/src/alerts/send.rs::run`.
  - 의문: `tls`가 `none`이면 어느 호스트에든 비밀번호를 평문으로 보낸다. 안내서와 타입의 설명은 `127.0.0.1` 중계용이라고 하지만 호스트를 보지 않고 경고도 없다. 앵커
    `crates/orbivisor-types/src/alert.rs::SmtpTarget::validate`, `crates/orbivisor-api/src/alerts/send.rs::send_mail`.
  - 의문: 만들 때 줄인 URL(`https://host/…`)을 그대로 주면 그 글자대로 저장되어 숨김 표시가 든 경로로 보낸다(그 경로를 받지 않는 서버면 실패한다). 선언형 적용은 같은 것을 `secret_missing`으로 막는다. 앵커
    `crates/orbivisor-api/src/alerts/mod.rs::webhook_of`, `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::unresolved`.
  - 의문: 웹의 "요청 보기"는 비밀번호·토큰·헤더 값을 가리지만 새로 넣은 webhook URL은 경로까지 그대로 보인다. 서버는 URL의 경로를 비밀로 다룬다. 앵커
    `web/src/alerts/create/target.tsx::maskTarget`.
  - 의문: 대상의 헤더는 형식이 붙이는 헤더를 바꾸지 않고 덧붙인다. `Content-Type`이나 `ntfy`의 `Authorization`을 헤더로도 주면 같은 이름이 두 번 간다. 앵커
    `crates/orbivisor-api/src/alerts/send.rs::webhook_request`, `crates/orbivisor-api/src/alerts/send.rs::send_webhook`.
  - 의문: 대상을 지우는 것과 그 대상을 쓰는 규칙을 만드는 것이 겹치면 없는 대상을 가리키는 규칙이 남을 수 있다. 지금 동작 — 지우기는 규칙 목록을 본 뒤 지우고 규칙 만들기는 대상이 있는지 본 뒤 쓰며,
    저장소는 참조를 보지 않는다. 그 규칙의 알림은 "없어진 대상"의 실패로 기록된다. 틈은 쓰기 한 번의 시간이다. 앵커
    `crates/orbivisor-api/src/alerts/mod.rs::delete_notification_target`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule`.
  - 의문: webhook 클라이언트는 프록시를 끄지 않아 데몬의 프록시 환경 변수를 따를 수 있다. BMC 클라이언트는 관리망이라는 까닭으로 끈다. 안내서는 사내의 사설 주소도 된다고 하는데 프록시가 있을 때는 말이
    없다. 실제 영향은 보지 않았다. 앵커 `crates/orbivisor-api/src/alerts/send.rs::send_webhook`, `crates/orbivisor-api/src/power_fence.rs::redfish_client`.
  - 결함 의심: 15분이 지난 알림도 나갈 수 있다. 지금 동작 — 나이는 대상의 차례를 기다리는 알림만 1초마다 본다. 다시 하기 기다림이 끝난 알림이나 대기열에서 막 꺼낸 알림은 바로 보낼 수 있으면 나이를
    보지 않고 보낸다. 의심하는 까닭 — 안내서와 `max_age`의 설명은 처음 넣은 뒤 15분 안에 보내지 못한 알림은 버린다고 한다. 앵커 `crates/orbivisor-api/src/alerts/send.rs::run`,
    `crates/orbivisor-api/src/alerts/send.rs::Lanes::expire`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 대소문자만 다른 같은 이름의 헤더가 둘 다 저장되고 둘 다 간다. 지금 동작 — 이름을 글자 그대로 견주므로 `X-Api-Key`가 저장된 대상에 CLI `notify target set`의
    `--header x-api-key=…`를 주면 옛 값이 남은 채 하나가 더해진다. 의심하는 까닭 — HTTP 헤더 이름은 대소문자를 가리지 않고, 같은 명령의 `--rm-header`도 가리지 않는다. 앵커
    `crates/orbivisorctl/src/alerts.rs::put_headers`, `crates/orbivisorctl/src/alerts.rs::target_set_body`, `crates/orbivisor-types/src/alert.rs::WebhookTarget::validate`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 사용자 정보만 든 URL(경로가 `/`이고 질의가 없음)은 숨긴 것이 있다는 표시 없이 `https://<호스트>/`로 보인다. 지금 동작 — 사용자 정보는 보이지 않는다. 다만 그것을 빼려고 보이는 URL을
    그대로 주면 저장된 URL이 남고, 선언형으로 내보내 다른 곳에 만들면 `secret_missing`에 걸리지 않고 사용자 정보 없이 만들어진다. 의심하는 까닭 — 다른 비밀은 `…`로 숨긴 것을 알리고 선언형은 그
    표시로 막는다. 앵커 `crates/orbivisor-types/src/alert.rs::redact_url`, `crates/orbivisor-api/src/alerts/mod.rs::webhook_of`,
    `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::unresolved`. 코드로만 확인, 재현하지 않음.
- **확인한 범위**: TLS 확인과 STARTTLS는 라이브러리의 소스를 읽어 확인했고 실제 서버로 보지 않았다. 위트니스 노드는 API를 열지 않아 시험 보내기를 받지 않는다.
