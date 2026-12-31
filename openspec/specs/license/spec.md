# license

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 lifecycle · 계보 계획 33, 119, 171, 174, 201 · 안내서 `docs/guide/subscription.md#라이선스`

## Purpose

라이선스 키는 공급자가 서명해 준 한 줄의 글로, 지원과 `enterprise` 업데이트에 대한 권리를 노드 수나 코어 수로 적는다. 관리자는 키를
API·CLI·웹으로 넣고 지우고, 클러스터는 바깥 서버에 묻지 않고 키를 검증해 사용과 권리, 부족, 유예를 읽을 때마다 셈한다. 키가 없거나
끝나도 VM은 막지 않고, 부족한 채 30일이 지나면 새 노드의 합류와 `enterprise` 업데이트만 더 막는다(`enterprise` 채널을 고르는 조건은
`node-updates`에 있다).

## Requirements

### Requirement: 키는 빌드가 믿는 공개 키로 오프라인 검증한다

API는 키 `<접두사>.<payload>.<서명>`의 Ed25519 서명이 이 빌드가 믿는 공개 키 가운데 하나로 `<접두사>.<payload>` 바이트에 맞을 때만 그 키의
내용을 써야 한다(SHALL).

#### Scenario: 서명이 맞지 않는다

- **WHEN** 관리자가 서명 가운데의 한 글자를 바꾼 키로 `PUT /subscription`을 부른다
- **THEN** 400 `invalid_subscription_key`이고 문구는 `the subscription key signature does not match this build`다

#### Scenario: 모양이 틀렸다

- **WHEN** 점으로 나눈 조각이 셋이 아닌 키를 넣는다
- **THEN** 400 `invalid_subscription_key`이고 문구는 `malformed subscription key: expected opl2.<payload>.<signature>`다
- **AND** 접두사가 `opl1`도 `opl2`도 아니거나 조각이 패딩 없는 base64url이 아니어도 `malformed subscription key:`로 거절한다

#### Scenario: 접두사만 바꿨다

- **WHEN** `opl2`로 서명한 키의 접두사를 `opl1`로 바꾼다
- **THEN** 서명이 맞지 않는 키다

#### Scenario: 빌드 값이 있다

- **GIVEN** `ORBIVISOR_LICENSE_KEYS`(없으면 옛 이름 `OPL_LICENSE_KEYS`)에 공개 키 둘을 쉼표로 주고 빌드했다
- **WHEN** 키를 검증한다
- **THEN** 그 두 키만 믿고 저장소의 개발 키는 믿지 않는다

#### Scenario: 빌드 값이 없거나 풀리지 않는다

- **WHEN** 빌드 값이 없거나 공백뿐이다
- **THEN** 저장소의 개발 키 하나를 믿고, 그 키로 검증된 키는 상태의 `development`가 참이다
- **AND** 공백이 아닌 글자가 있는데 풀리는 공개 키가 없으면(`,` 같은 값) 어떤 키도 믿지 않는다

### Requirement: `opl2` 키의 내용은 형태마다 정한 칸을 지킨다

API는 서명이 맞아도 `opl2` 키의 내용이 키 id, 고객 이름, 수량, 형태별 시각, 클러스터 ID, `replaces`의 규칙에 맞지 않으면 형식이 틀린 키로
다뤄야 한다(SHALL).

#### Scenario: 구독형

- **WHEN** `term`이 `subscription`인 키에 `expires_at`이 없거나, `expires_at`이 시작보다 뒤가 아니거나, `support_until`이 있다
- **THEN** 까닭은 차례로 `a subscription key needs expires_at`, `expires_at must be after starts_at`,
  `support_until is only for perpetual keys`다

#### Scenario: 영구형

- **WHEN** `term`이 `perpetual`인 키에 `support_until`이 없거나 `expires_at`이 있다
- **THEN** 까닭은 `a perpetual key needs support_until`이거나 `a perpetual key has no expires_at`이다

#### Scenario: id·수량·시각의 한도

- **WHEN** id가 영문자·숫자·`.`·`_`·`-`로 된 1~64자(첫 글자는 영문자나 숫자)가 아니거나, 고객 이름이 1~200자가 아니거나, `quantity`가 0이거나,
  시작(`starts_at`, 없으면 `issued_at`)·`expires_at`·`support_until` 가운데 하나가 9999-12-31T23:59:59Z를 넘는다
- **THEN** 형식이 틀린 키다

#### Scenario: 묶기와 대체 목록

- **WHEN** `cluster_id`가 16진수 64자(앞의 `sha256:`과 대문자는 받는다)가 아니거나, `replaces`가 64개를 넘거나, id의 규칙에 맞지 않는 id나 자기
  id나 같은 id를 거듭 적는다
- **THEN** 형식이 틀린 키다

#### Scenario: 모르는 칸

- **WHEN** 서명이 맞는 내용에 이 빌드가 모르는 칸이 있다
- **THEN** 그 칸을 지나치고 나머지를 읽는다
- **AND** `starts_at`이 없으면 `issued_at`을 시작으로 쓴다

### Requirement: `opl1` 키는 노드 기준 구독형으로 읽는다

API는 옛 형식 `opl1` 키를 `metric`이 `node`, `term`이 `subscription`, 수량이 `nodes`, 시작이 `issued_at`인 키로 읽어 `opl2` 키와 같은 셈에 넣어야
한다(SHALL).

#### Scenario: 옛 키 하나

- **GIVEN** 일반 노드 둘과 위트니스 하나가 있고 `nodes`가 3인 `opl1` 키만 있다
- **WHEN** 라이선스 상태를 셈한다
- **THEN** `metric`은 `node`, `used`는 2, `entitled`는 3이고 그 키의 `format`은 1이다

### Requirement: 권리는 지금 유효한 키 수량의 합이다

API는 시작했고 끝나지 않았고 대체되지 않은 키의 수량을 모두 더해 `entitled`로 삼고, 저장하지 않고 읽을 때마다 셈해야 한다(SHALL).

#### Scenario: 키를 쌓는다

- **GIVEN** 코어 기준 32와 16의 키가 있다
- **WHEN** 라이선스 상태를 읽는다
- **THEN** `entitled`는 48이고 두 키의 `state`는 `active`다

#### Scenario: 시작 전과 끝난 키

- **WHEN** 키의 `starts_at`이 앞으로 올 때이거나 `expires_at`이 지났다(같은 때부터 끝난 것이다)
- **THEN** 그 키는 `pending`이나 `expired`이고 `entitled`에 들지 않는다

### Requirement: 대체하는 키가 시작하면 옛 키를 세지 않는다

API는 이 클러스터에 쓸 수 있는 키의 `replaces`에 든 키를, 대체하는 키가 시작하는 때부터 `replaced`로 보고 권리에서 빼야 한다(SHALL).

#### Scenario: 갱신 키가 열흘 뒤 시작한다

- **GIVEN** 수량 2인 옛 키와, 그 id를 `replaces`에 적고 열흘 뒤 시작하는 수량 3의 새 키가 있다
- **WHEN** 지금과 열흘 뒤에 상태를 읽는다
- **THEN** 지금은 `entitled`가 2이고 옛 키는 `active`이며 `replaced_by`에 새 키의 id가 있다
- **AND** 열흘 뒤에는 `entitled`가 3이고 옛 키는 `replaced`다

#### Scenario: 대체한 키가 먼저 끝났다

- **GIVEN** 키가 둘뿐이고, 옛 키의 끝이 그것을 대체한 새 키의 끝보다 늦다
- **WHEN** 새 키가 끝난 뒤 상태를 읽는다
- **THEN** 옛 키는 `replaced`로 남아 권리로 돌아오지 않고, `entitled`는 0, `state`는 `expired`다

#### Scenario: 쓸 수 없는 키가 대체 목록을 가졌다

- **WHEN** 다른 클러스터에 묶였거나 기준이 다른 키의 `replaces`에 저장된 키의 id가 있다
- **THEN** 그 저장된 키는 그대로 센다

### Requirement: 클러스터는 한 기준으로만 센다

API는 목록에서 검증되고 다른 클러스터에 묶이지 않은 첫 키(끝났거나 시작 전이어도)의 기준을 클러스터의 기준으로 삼고, 기준이 다른 키는
`wrong_metric`으로 보여 권리에 넣지 않아야 한다(SHALL).

#### Scenario: 두 기준이 섞여 저장됐다

- **GIVEN** 노드 기준 3의 키 뒤에 코어 기준 64의 키가 있다
- **WHEN** 상태를 읽는다
- **THEN** `metric`은 `node`, `entitled`는 3이고 둘째 키의 `state`는 `wrong_metric`이다

#### Scenario: 끝난 키가 기준을 정한다

- **GIVEN** 끝난 노드 기준 키 하나만 저장돼 있다
- **WHEN** 관리자가 그 키의 id를 `replaces`에 적은 코어 기준 키를 `POST /license/keys`로 더한다
- **THEN** 409 `license_metric_mismatch`다
- **AND** 끝난 키를 지운 뒤에는 200이고 `metric`은 `core`다

### Requirement: 묶인 키는 그 클러스터에서만 센다

API는 키의 `cluster_id`가 이 클러스터의 ID(최초 CA 인증서 SHA-256의 소문자 16진수 64자)와 다르면 그 키를 `wrong_cluster`로 보여
권리에 넣지 않아야 한다(SHALL).

#### Scenario: 이 클러스터에 묶인 키

- **GIVEN** 키가 `sha256:`을 붙인 대문자로 이 클러스터의 ID를 적었다
- **WHEN** 상태를 읽는다
- **THEN** 그 키를 세고 `bound`는 참이다

#### Scenario: 다른 클러스터에 묶인 키뿐이다

- **WHEN** 저장된 키가 모두 다른 클러스터에 묶였다
- **THEN** 상태는 `invalid`다

#### Scenario: 클러스터 ID를 본다

- **WHEN** `viewer`가 `GET /license`를 부른다
- **THEN** `cluster_id`는 최초 CA 지문에서 `sha256:`을 뺀 값이며 교체 후에도 유지된다

### Requirement: 코어는 물리 코어와 소켓당 16 가운데 큰 값으로 센다

API는 위트니스가 아닌 노드마다 물리 코어(온라인 CPU에서 하이퍼스레드 형제를 뺀 수)와 소켓 수의 16배 가운데 큰 값을 더해 코어 사용으로
삼고, 위트니스는 어느 기준에서도 세지 않아야 한다(SHALL).

#### Scenario: 코어가 적은 소켓

- **GIVEN** 소켓 1개에 물리 코어 8인 노드와 24인 노드, 위트니스가 있다
- **WHEN** 코어 기준 상태를 읽는다
- **THEN** `used_cores`는 40(16 + 24)이고 위트니스의 `counted_cores`는 0이다

#### Scenario: 하이퍼스레드

- **WHEN** 소켓 2개에 온라인 CPU가 48이고 코어마다 스레드가 둘이다
- **THEN** 물리 코어는 24이고 세는 코어는 32다

#### Scenario: 토폴로지를 모른다

- **WHEN** 노드의 토폴로지가 없거나 읽기에 실패했다
- **THEN** 소켓 1개와 논리 CPU 수로 센다

### Requirement: 상태는 정한 차례로 하나를 고른다

API는 라이선스 상태를 키가 없으면 `none`, 쓸 수 있는 키(검증되고 클러스터와 기준이 맞는 키 — 시작 전이거나 끝났거나 대체된 것도 든다)가
없으면 `invalid`, 권리가 0이고 끝난 키가 있으면 `expired`, 사용이 권리보다 많으면 `over_limit`, 그 밖은 `active` 차례로 정해야 한다(SHALL).

#### Scenario: 한도와 같다

- **GIVEN** 노드 기준 2의 키와 일반 노드 둘, 위트니스 하나가 있다
- **WHEN** 상태를 읽는다
- **THEN** `active`다
- **AND** 일반 노드를 하나 더하면 `over_limit`이다

#### Scenario: 끝난 키뿐이다

- **WHEN** 하나뿐인 키의 `expires_at`이 지났다
- **THEN** `expired`이고 `entitled`는 0이다

#### Scenario: 시작 전 키뿐이다

- **GIVEN** 일반 노드가 하나 있고, 하나뿐인 키의 `starts_at`이 앞으로 올 때다
- **WHEN** 상태를 읽는다
- **THEN** `over_limit`이고 `entitled`는 0, 그 키는 `pending`이다

#### Scenario: 풀리지 않는 키뿐이다

- **WHEN** 저장된 키의 서명이 이 빌드의 공개 키와 맞지 않는다
- **THEN** `invalid`이고, 그 키는 `fingerprint`와 `error`만 가진 `invalid` 줄로 보인다

### Requirement: 고객과 구독 수준은 지금 세는 첫 키의 것이다

API는 라이선스 상태의 `customer`와 `level`을 저장한 차례에서 지금 권리에 드는 첫 키의 것으로, 그런 키가 없으면 쓸 수 있는 첫 키(끝났거나 시작
전이거나 대체된 키)의 것으로 정해야 한다(SHALL).

#### Scenario: 유효한 키가 여럿이다

- **GIVEN** 지금 유효한 `standard` 키 뒤에 지금 유효한 `premium` 키가 있다
- **WHEN** 상태를 읽는다
- **THEN** `level`은 `standard`다(더 높은 수준을 고르지 않는다)

#### Scenario: 시작 전 키가 앞에 있다

- **GIVEN** 아직 시작하지 않은 `premium` 키 뒤에 지금 유효한 `standard` 키가 있다
- **WHEN** 상태를 읽는다
- **THEN** `level`은 `standard`이고, `premium` 키가 시작한 뒤에는 `premium`이다

#### Scenario: 지금 세는 키가 없다

- **WHEN** 저장된 키가 끝난 `premium` 키 하나이거나 아직 시작하지 않은 `premium` 키 하나다
- **THEN** `level`은 `premium`이다

#### Scenario: 쓸 수 있는 키가 없다

- **WHEN** `state`가 `none`이거나 `invalid`다
- **THEN** `customer`와 `level` 칸이 없다
- **AND** 다른 클러스터에 묶였거나 기준이 다른 키의 수준은 쓰지 않는다

### Requirement: 앞으로 권리가 모자라게 되는 때를 미리 보인다

API는 앞으로 키가 시작하거나 끝나는 때마다 그때의 권리를 셈해, 권리가 바로 앞 때와 다르고 지금 사용보다 적은 때를 시간 차례로 `shortfalls`에
5개까지 담아야 한다(SHALL).

#### Scenario: 끝 날짜가 다른 두 키

- **GIVEN** 코어 사용이 40이고, 300일 뒤 끝나는 32와 60일 뒤 끝나는 16의 키가 있다
- **WHEN** 상태를 읽는다
- **THEN** `shortfalls`는 60일 뒤 `entitled` 32, 300일 뒤 `entitled` 0의 두 줄이고 `used`는 모두 40이다
- **AND** `ends_at`은 가장 이른 끝인 60일 뒤다

### Requirement: 유예는 부족이 시작된 때부터 30일이다

API는 쓸 수 있는 키 가운데 이미 시작한 것이 있고 사용이 권리보다 많으면, 이어진 부족이 시작된 때를 `over_since`로, 그 30일 뒤를
`grace_until`로 답해야 한다(SHALL).

#### Scenario: 노드가 늘어 모자란다

- **GIVEN** 노드 기준 2의 키가 있고, 셋째 일반 노드가 T에 처음 켜져 곧 합류했다
- **WHEN** 5일 뒤 상태를 읽는다
- **THEN** `over_since`는 T, `grace_until`은 T의 30일 뒤이고 `join_blocked`와 `updates_blocked`는 거짓이다

#### Scenario: 키가 끝나 모자란다

- **GIVEN** 하나뿐인 키가 어제 끝났고, 그 전부터 있던 일반 노드가 있다
- **WHEN** 상태를 읽는다
- **THEN** `over_since`는 키의 끝이다

#### Scenario: 새 키가 부족을 메운다

- **GIVEN** 유예가 지난 부족이 있고 모자란 만큼의 키가 저장돼 있다
- **WHEN** 그 키가 시작하는 때가 된다
- **THEN** `active`이고 `over_since`가 없으며 `join_blocked`는 거짓이다

### Requirement: 유예가 지나면 노드 합류와 enterprise 업데이트만 막는다

API는 `grace_until`이 되면 `join_blocked`와 `updates_blocked`를 참으로 하고, 이 둘로 위트니스가 아닌 새 노드의 합류와 `enterprise` 채널의
업데이트 말고는 어떤 동작도 막지 않아야 한다(SHALL).

#### Scenario: 유예의 끝

- **WHEN** 부족이 시작되고 30일에서 1초 모자란 때와 꼭 30일인 때에 상태를 읽는다
- **THEN** 앞은 `join_blocked`가 거짓이고 뒤는 `join_blocked`와 `updates_blocked`가 참이다

#### Scenario: 끝난 지 40일이다

- **GIVEN** 40일 전에 끝난 키만 있고, 그 키가 끝나기 전부터 있던 일반 노드가 있다
- **WHEN** 상태를 읽는다
- **THEN** `state`는 `expired`이고 `join_blocked`와 `updates_blocked`는 참이다
- **AND** 끝난 지 10일이면 둘 다 거짓이다

#### Scenario: 키가 하나도 없다

- **WHEN** 키가 없는 클러스터의 상태를 읽는다
- **THEN** `state`는 `none`이고 `join_blocked`와 `updates_blocked`는 거짓이다

#### Scenario: VM 조작

- **GIVEN** `join_blocked`가 참이다
- **WHEN** VM을 만들거나 켜거나 옮긴다
- **THEN** 라이선스 때문에 거절되지 않는다

### Requirement: 영구형 키는 끝나지 않고 업데이트 권리만 끝난다

API는 영구형 키를 `support_until` 뒤에도 권리에 세고, 세는 구독형 키가 없으면 가장 늦은 `support_until`의 30일 뒤부터
`updates_blocked`만 참으로 해야 한다(SHALL).

#### Scenario: 유지보수가 끝난 지 오래다

- **GIVEN** `support_until`이 지난 영구형 5의 키와 일반 노드 둘이 있다
- **WHEN** `support_until`의 30일 뒤가 지나 상태를 읽는다
- **THEN** `state`는 `active`, `join_blocked`는 거짓, `updates_blocked`는 참이고 `updates_until`은 `support_until`이다

#### Scenario: 구독형이 함께 있다

- **WHEN** 세는 구독형 키가 하나라도 있다
- **THEN** `updates_until`은 구독형의 가장 늦은 끝이고 영구형의 `support_until`로는 막지 않는다

#### Scenario: 유지보수 뒤에 만든 빌드

- **GIVEN** 빌드 값 `ORBIVISOR_BUILD_DATE`(없으면 `SOURCE_DATE_EPOCH`)가 가장 늦은 `support_until`보다 뒤이고 세는 구독형 키가 없다
- **WHEN** 상태를 읽는다
- **THEN** `build_after_support`가 참이다
- **AND** 빌드 값이 없는 빌드에서는 이 칸을 세우지 않는다

### Requirement: 라이선스 상태는 키 문자열 없이 보인다

API는 `GET /license`에 루트의 `cluster.read`를 요구하고, 상태·사용·권리·키 목록·노드별 센 값·`cluster_id`를 답하되 키 문자열 대신 키마다
SHA-256 앞 12자의 `fingerprint`를 실어야 한다(SHALL).

#### Scenario: viewer가 읽는다

- **GIVEN** 키가 저장돼 있다
- **WHEN** `viewer`가 `GET /license`와 `GET /subscription`을 부른다
- **THEN** 모두 200이고 어느 답에도 키 문자열이 없다

#### Scenario: 권한이 없다

- **WHEN** 로그인하지 않고 `GET /license`를 부른다
- **THEN** 401 `unauthorized`다
- **AND** 루트의 `cluster.read`가 없는 사용자는 403이다

### Requirement: 키를 바꾸고 미리 보고 보고서를 받는 요청은 클러스터 관리자만 한다

API는 `POST /license/keys`, `POST /license/keys/preview`, `DELETE /license/keys/{key}`, `GET /license/report`, `PUT /subscription`,
`DELETE /subscription`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: operator가 키를 넣는다

- **WHEN** `operator`나 `viewer`가 위의 요청을 부른다
- **THEN** 403 `forbidden`이고 저장된 키는 그대로다

### Requirement: 키를 더하기 전에 검사하고 까닭마다 다른 코드로 거절한다

API는 `POST /license/keys`의 키가 목록에 더할 수 있는 것일 때만 목록 끝에 더하고, 아니면 까닭마다 정한 상태와 코드로 거절해야
한다(SHALL).

#### Scenario: 키를 더한다

- **WHEN** 관리자가 앞뒤에 공백이 있는 맞는 키로 `POST /license/keys`를 부른다
- **THEN** 200이고 답은 새 라이선스 상태이며, 공백을 뺀 키가 목록 끝에 저장된다
- **AND** 감사 로그의 설명은 `id=<키 id>`다

#### Scenario: 쓸 수 없는 키

- **WHEN** 형식이나 서명이 틀리거나, 이미 끝났거나, 다른 클러스터에 묶인 키를 더한다
- **THEN** 400 `invalid_subscription_key`다
- **AND** 끝난 키의 문구는 `the subscription key expired on <YYYY-MM-DD>`다

#### Scenario: 기준이 다르다

- **GIVEN** 클러스터가 코어 기준이다
- **WHEN** 노드 기준 키를 더한다
- **THEN** 409 `license_metric_mismatch`이고 문구는 `this cluster counts cores; the key counts nodes`다

#### Scenario: 같은 id가 있다

- **WHEN** 목록에 있는 키와 id가 같은 키를 더한다
- **THEN** 409 `license_exists`다
- **AND** 검사와 저장 사이에 다른 요청이 같은 id나 다른 기준의 키를 먼저 저장해도, 저장하는 때의 목록으로 다시 보아 같은 409로 거절한다

### Requirement: 미리보기는 저장하지 않고 넣은 뒤의 상태를 보인다

API는 `POST /license/keys/preview`에 키를 저장하지 않고, 넣기 전후의 상태 요약 `before`·`after`와 새 키가 내릴 저장된 키의 id `retires`를 200으로
답해야 한다(SHALL).

#### Scenario: 넣을 수 있는 키

- **GIVEN** 코어 사용 40에 `acme-2026` 32가 있다
- **WHEN** `replaces`에 `acme-2026`을 적은 64의 키를 미리 본다
- **THEN** `ok`는 참, `before.entitled`는 32, `after.entitled`는 64, `retires`는 `["acme-2026"]`이다
- **AND** `GET /license`의 키 목록은 그대로다

#### Scenario: 넣을 수 없는 키

- **WHEN** 더하면 거절될 키를 미리 본다
- **THEN** 200이고 `ok`는 거짓, `code`와 `error`는 더할 때의 거절과 같으며 `after`는 `before`와 같다

### Requirement: 키는 id나 지문으로 지운다

API는 `DELETE /license/keys/{key}`의 `key`가 저장된 키의 id나 `fingerprint`와 같으면 그 키를 지우고, 맞는 키가 없으면 404 `not_found`로
거절해야 한다(SHALL).

#### Scenario: id와 지문

- **GIVEN** 키 셋이 있다
- **WHEN** 관리자가 하나는 id로, 하나는 지문으로 지운다
- **THEN** 두 요청 모두 200이고 하나가 남는다
- **AND** 감사 로그의 설명은 `key=<요청에 적은 값>`이다

#### Scenario: 풀리지 않는 키

- **GIVEN** 서명이 맞지 않아 id를 읽을 수 없는 키가 저장돼 있다
- **WHEN** 그 키의 `fingerprint`로 지운다
- **THEN** 200이고 그 키가 없어진다

#### Scenario: 없는 키

- **WHEN** 이미 지운 id를 다시 지운다
- **THEN** 404 `not_found`다

### Requirement: 모든 노드가 기능을 알릴 때만 키 목록을 바꾼다

API는 기능 `license-keys`를 알리지 않은 노드(위트니스 포함)가 있으면 `POST /license/keys`와 `DELETE /license/keys/{key}`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 위트니스가 남았다

- **GIVEN** 위트니스 하나가 `license-keys`를 알리지 않는다
- **WHEN** 관리자가 맞는 키를 더하거나 키를 지운다
- **THEN** 409 `cluster_upgrading`이고 저장된 키는 그대로다
- **AND** `GET /license`와 미리보기는 200이다

#### Scenario: 틀린 키를 섞인 판에서 넣는다

- **GIVEN** 같은 옛 위트니스가 있다
- **WHEN** 서명이 틀린 키를 더한다
- **THEN** 기능보다 키를 먼저 보아 400 `invalid_subscription_key`다

### Requirement: 저장된 키는 옛 칸의 키를 앞에 두고 한 목록으로 읽는다

API는 설정의 옛 칸 `subscription`에 키가 있으면 `licenses` 목록 앞의 키로 읽고, 키를 바꾸는 요청에서 옛 칸을 비우고 전체를 `licenses`에
써야 한다(SHALL).

#### Scenario: 두 칸에 키가 있다

- **GIVEN** `subscription`에 키 A, `licenses`에 키 B가 있다
- **WHEN** 키 목록을 읽는다
- **THEN** A, B 차례다

#### Scenario: 옛 칸의 키가 있는 클러스터에 키를 더한다

- **GIVEN** `subscription`에 키 A만 있다
- **WHEN** 키 B를 더한다
- **THEN** `licenses`는 A, B이고 `subscription`은 비어 있다

#### Scenario: 키가 없다

- **WHEN** 두 칸이 모두 비었다
- **THEN** 저장하는 설정에 두 칸을 쓰지 않는다

### Requirement: 옛 상태 조회는 여러 키의 합을 옛 모양으로 답한다

API는 `GET /subscription`에 라이선스 상태에서 고른 `state`·`id`·`customer`·`level`·`nodes`·`used_nodes`·`expires_at`·`development`를 답하고, 기준이
노드일 때만 한도 `nodes`를 실어야 한다(SHALL).

#### Scenario: 노드 기준

- **GIVEN** 노드 기준 3의 `premium` 키와 노드 하나가 있다
- **WHEN** `viewer`가 `GET /subscription`을 부른다
- **THEN** `state`는 `active`, `level`은 `premium`, `nodes`는 3, `used_nodes`는 1이다

#### Scenario: 코어 기준

- **WHEN** 코어 기준 키가 있는 클러스터에서 부른다
- **THEN** `nodes` 칸이 없다

#### Scenario: 키가 없거나 쓸 수 없다

- **WHEN** 키가 없거나 `invalid`다
- **THEN** `state`와 `used_nodes`만 있다

#### Scenario: 만료일

- **WHEN** 지금 세는 구독형 키가 있는 때와, 끝난 키만 있는 때에 부른다
- **THEN** `expires_at`은 앞의 때에는 세는 키 가운데 가장 이른 끝이고, 뒤의 때에는 끝난 키 가운데 가장 늦은 끝이다

### Requirement: 옛 넣기와 지우기는 목록 전체를 바꾼다

API는 `PUT /subscription`을 받으면 저장된 키를 모두 그 키 하나로 바꾸고 `DELETE /subscription`을 받으면 모든 키를 지우되, 판이 이 빌드보다
낮거나 판을 알리지 않은 노드가 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 기준이 다른 키로 바꾼다

- **GIVEN** 코어 기준 키가 있다
- **WHEN** 관리자가 노드 기준 3의 키로 `PUT /subscription`을 부른다
- **THEN** 200이고 저장된 키는 그 하나이며 `nodes`는 3이다(기준 검사와 같은 id 검사는 하지 않는다)
- **AND** 감사 로그의 설명은 `id=<키 id>`다

#### Scenario: 이미 없는 키를 지운다

- **WHEN** 키가 없는 클러스터에서 `DELETE /subscription`을 부른다
- **THEN** 200이고 설정을 쓰지 않아 설정의 `revision`이 그대로다

#### Scenario: 낮은 판의 노드가 남았다

- **GIVEN** 판이 낮은 노드 `old`와 판을 알리지 않은 노드 `ancient`가 있다
- **WHEN** 넣거나 지운다
- **THEN** 409 `cluster_upgrading`이고 문구에 `ancient, old`가 있다

### Requirement: 노드를 더하기 전에 모자라는지 알 수 있다

API는 `GET /license/join-check`에 루트의 `cluster.read`를 요구하고, `sockets`(기본 1)·`cores`·`witness`로 적은 노드를 더한 뒤의 사용 `after`와 모자라는 양
`shortfall`, 합류할 수 있는지 `allowed`를 답해야 한다(SHALL).

#### Scenario: 유예 안의 부족

- **GIVEN** 코어 기준 32의 키와 세는 코어 16의 노드가 있다
- **WHEN** `sockets=2`로 부른다(코어를 적지 않아 소켓당 16으로 센다)
- **THEN** `used`는 16, `after`는 48, `shortfall`은 16이고 `over`와 `allowed`는 참이다
- **AND** `grace_until`은 부르는 때의 30일 뒤다

#### Scenario: 유예가 지났다

- **WHEN** `join_blocked`가 참인 클러스터에서 일반 노드로 부른다
- **THEN** `allowed`는 거짓이다
- **AND** `witness=true`면 사용이 늘지 않아 `allowed`는 참이다

#### Scenario: 이미 모자란 노드 기준 클러스터

- **GIVEN** 노드 기준 2의 키에 일반 노드가 셋이고 `grace_until`이 25일 뒤다
- **WHEN** `sockets=2`로 부른다
- **THEN** 노드 기준이라 소켓과 상관없이 하나만 더해 `after`는 4, `shortfall`은 2다
- **AND** `grace_until`은 부르는 때의 30일 뒤가 아니라 지금 부족의 유예가 끝나는 25일 뒤다

#### Scenario: 키가 없다

- **WHEN** 키가 없는 클러스터에서 부른다
- **THEN** `allowed`는 참이고 `over`는 거짓이다

### Requirement: 사용 보고서의 서명 키는 CA 잠금에 따라 다르다

CA 키가 잠기지 않은 경우 API는 `GET /license/report`에 사용 보고 JSON의 base64 `payload`, 그 바이트에 대한 클러스터 CA 키의 ECDSA P-256 SHA-256 서명(DER) base64 `signature`,
클러스터 CA 인증서 `certificate`를 답하고, 잠긴 경우 형식 2로 노드 키로 서명하고 노드 인증서와 `ca_certificate`를 답해야 한다(SHALL).

#### Scenario: 보고서를 확인한다

- **GIVEN** 노드 하나와 노드 기준 3의 키 `acme`가 있다
- **WHEN** 관리자가 잠기지 않은 클러스터의 보고서를 받아 `certificate`의 공개 키로 `signature`를 확인한다
- **THEN** 서명이 맞고 `payload`는 `schema` 1, `used_nodes` 1, `entitled` 3, `keys`는 id와 상태만 담은 한 줄이다
- **AND** 키 문자열과 고객 이름은 없고, id를 읽을 수 없는 키는 `keys`에서 빠진다
- **AND** 클러스터 표시 이름과 ID, 만든 때, 판, `state`, `metric`, `used_cores`와 노드마다 이름·소켓·물리 코어·세는 코어도 담는다

#### Scenario: CA 키가 잠긴 클러스터의 보고서

- **WHEN** CA 교체 뒤 관리자가 `GET /license/report`를 부른다
- **THEN** 200이고 디코딩한 `payload.schema`는 2이며 `cluster_id`는 교체 전에 쓰던 값이다
- **AND** `certificate`는 서명한 노드의 인증서, `ca_certificate`는 클러스터 CA이며 `signature`는 보고서용 검증으로 확인된다

### Requirement: CLI는 같은 API로 키를 다룬다

CLI는 `license`와 옛 `subscription`의 하위 명령을 저마다의 API로 보내고, 키는 인자나 `--file`(`-`는 표준 입력) 가운데 하나로만 받아 앞뒤
공백을 떼고 보내야 한다(SHALL).

#### Scenario: 명령과 API

- **WHEN** `license show`, `license add`, `license preview`, `license remove`, `license join-check`, `license cluster-id`를 부른다
- **THEN** 차례로 `GET /license`, `POST /license/keys`, `POST /license/keys/preview`, `DELETE /license/keys/{key}`, `GET /license/join-check`,
  `GET /license`를 부르고 `license cluster-id`는 `cluster_id`만 찍는다
- **AND** `subscription show`, `subscription set`, `subscription remove`는 `GET`·`PUT`·`DELETE /subscription`을 부른다

#### Scenario: 상태를 사람이 읽는 줄로

- **GIVEN** 코어 기준 52/48로 모자라고 유예 안이다
- **WHEN** `license show`를 부른다
- **THEN** `state: over_limit`, `cores: 52/48`, `short since: … (grace until …)` 줄과 키마다 한 줄인 표를 찍는다

#### Scenario: 미리 보고 합류를 묻는다

- **WHEN** `license preview`가 넣을 수 없는 키를 받거나, `license join-check`를 부른다
- **THEN** 앞의 것은 `cannot add: …`를, 뒤의 것은 막히면 `blocked: …`, 유예 안의 부족이면 `warning: …`, 모자라지 않으면 `ok`를 찍는다
- **AND** 어느 쪽이든 종료 코드는 0이다

#### Scenario: 키 없이 넣는다

- **WHEN** `subscription set`에 키도 `--file`도 주지 않거나 둘 다 준다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 보고서를 파일로

- **WHEN** `license report --out usage.json`을 부른다
- **THEN** `GET /license/report`의 답을 JSON으로 그 파일에 쓰고, `--out`이 없으면 표준 출력에 쓴다

### Requirement: 발급 도구는 규칙에 맞는 키만 낸다

발급 도구 `orbivisor-license`는 `issue`에서 키의 내용이 규칙에 맞지 않으면 키를 내지 않고 0이 아닌 상태로 끝나야 하며, 패키지에 들지 않아야
한다(SHALL).

#### Scenario: 키 쌍을 만든다

- **WHEN** `keygen --out <파일>`을 부른다
- **THEN** 비밀 키를 권한 0600의 새 파일에, 공개 키를 표준 출력에 쓴다
- **AND** 파일이 이미 있으면 덮어쓰지 않고 실패한다

#### Scenario: 기본은 `opl2`

- **WHEN** `issue`에 `--nodes 4 --days 365`를 준다
- **THEN** 노드 기준 4의 `opl2` 키 한 줄을 낸다
- **AND** `--format opl1`이면 노드 기준 구독형만 `opl1`로 낸다

#### Scenario: 규칙에 맞지 않는 내용

- **WHEN** id에 공백이 있거나 `--cluster-id`가 클러스터 ID의 꼴이 아니다
- **THEN** 표준 오류에 `invalid license: …`를 쓰고 실패한다

#### Scenario: 인자가 모자라거나 겹친다

- **WHEN** 수량(`--quantity`나 `--nodes`)이 없거나 0이거나, 구독형에 `--days`가 없거나 `--support-until`이 있거나, 영구형에 `--support-until`과
  `--days`가 둘 다 없거나 둘 다 있다
- **THEN** 비밀 키 파일을 읽기 전에 까닭을 표준 오류에 쓰고 실패한다

### Requirement: 정식 패키지는 발급 공개 키로 빌드한 것만 만든다

패키지 빌드 `build-deb.sh`는 `ORBIVISOR_LICENSE_KEYS`(없으면 옛 이름 `OPL_LICENSE_KEYS`)가 없고 `ORBIVISOR_DEV_LICENSE=1`도 아니면 멈추고,
값이 있으면 항목마다 정규 base64의 32바이트 공개 키인지, 개발 키가 아닌지, `orbivisord`에 그 값이 들어 있는지 보아야 한다(SHALL).

#### Scenario: 값이 없다

- **WHEN** 두 값 없이 패키지를 만든다
- **THEN** 상태 1로 멈추고 `ORBIVISOR_LICENSE_KEYS is not set`을 알린다

#### Scenario: 값에 쓸 키가 없다

- **WHEN** 값이 쉼표나 공백뿐이거나, 항목 하나가 정규 base64의 32바이트가 아니다
- **THEN** 상태 1로 멈추고 앞의 것은 `ORBIVISOR_LICENSE_KEYS has no keys`를, 뒤의 것은 `entry is not a base64 Ed25519 public key`와 그 항목을 알린다

#### Scenario: 개발 키가 섞였다

- **WHEN** 목록에 저장소의 개발 공개 키가 있다
- **THEN** 상태 1로 멈추고 `ORBIVISOR_LICENSE_KEYS contains the development key`를 알린다

#### Scenario: 다른 값으로 빌드했다

- **WHEN** `orbivisord`에 준 값이 그대로 들어 있지 않다
- **THEN** 상태 1로 멈추고 `orbivisord was not built with this ORBIVISOR_LICENSE_KEYS`를 알린다

### Requirement: 웹은 미리 본 키만 넣는다

웹은 루트 `cluster.admin`이 있는 사용자에게만 설정 목차의 `/settings/license`를 열어 키 넣기·지우기와 보고서 내려받기를 보이고, 미리보기의 `ok`가 참인 키만 넣을
수 있게 해야 한다(SHALL).

#### Scenario: 미리 보기 전과 뒤

- **WHEN** 관리자가 키를 붙여 넣는다
- **THEN** 미리 보기 전에는 "키 넣기"가 꺼져 있다
- **AND** 미리보기가 `ok`면 켜지고, 거짓이면 까닭을 보이고 꺼져 있으며, 글을 고치면 다시 꺼진다

#### Scenario: 지우기

- **WHEN** 키 줄의 "지우기"를 누른다
- **THEN** 확인 대화상자에서 다시 눌러야 `DELETE /license/keys/{key}`를 보낸다

#### Scenario: 관리자가 아니다

- **WHEN** 별도 grant 없이 `operator`가 `/settings/license`를 연다
- **THEN** 권한 안내가 보이고 라이선스 요약과 키 표, 클러스터 ID 복사, 키 넣기와 내려받기는 보이지 않는다

#### Scenario: 옛 주소

- **WHEN** `/settings/subscription`을 연다
- **THEN** `/settings/license`로 넘어간다

### Requirement: 웹은 90일 안의 끝과 부족만 미리 알린다

웹은 `state`가 `active`인 라이선스에 대해 90일 안에 오는 `shortfalls`나 `ends_at`만 홈에 알리고, 라이선스 화면의 요약 카드도 90일 안의 부족만
경고해야 한다(SHALL).

#### Scenario: 요약 카드의 부족 경고

- **GIVEN** `shortfalls`에 60일 뒤 16과 200일 뒤 0이 있다
- **WHEN** 라이선스 화면을 연다
- **THEN** 60일 뒤의 것만 경고한다

#### Scenario: 홈의 안내

- **WHEN** `state`가 `active`가 아니다
- **THEN** 홈의 "살펴볼 것"에 그 상태의 안내와 `/settings/license` 링크를 보인다
- **AND** `over_limit`이나 `expired`이고 `join_blocked`가 참이면 막혔다는 안내로 바꾼다

#### Scenario: 화면을 열어 두었다

- **WHEN** 한 시간이 지나거나, 설정이 바뀌거나, 노드가 합류하거나 떠나거나, 실시간 연결을 다시 맺는다
- **THEN** 라이선스 상태를 다시 읽어 안내와 경고를 고친다
- **AND** 설정을 읽을 수 없는 사용자의 화면은 라이선스 상태를 부르지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 키는 빌드가 믿는 공개 키로 오프라인 검증한다 | `crates/orbivisor-types/src/subscription.rs::verify` `crates/orbivisor-types/src/subscription.rs::license_keys` `crates/orbivisor-types/src/subscription.rs::keys_from` | `crates/orbivisor-types/src/subscription.rs::tampered_keys_are_rejected` `crates/orbivisor-types/src/subscription.rs::malformed_keys_are_rejected` `crates/orbivisor-types/src/subscription.rs::build_keys_replace_the_dev_key` `crates/orbivisor-types/src/subscription.rs::opl2_keys_round_trip` `crates/orbivisor-api/tests/subscription.rs::bad_keys_are_rejected_with_the_reason` | 시험 |
| `opl2` 키의 내용은 형태마다 정한 칸을 지킨다 | `crates/orbivisor-types/src/subscription.rs::LicensePayloadV2` `crates/orbivisor-types/src/subscription.rs::check_id_and_customer` `crates/orbivisor-types/src/subscription.rs::normalize_cluster_id` `crates/orbivisor-types/src/subscription.rs::MAX_REPLACES` | `crates/orbivisor-types/src/subscription.rs::perpetual_keys_need_support_until_and_never_expire` `crates/orbivisor-types/src/subscription.rs::opl2_binding_and_replaces_are_checked` | 시험 |
| `opl1` 키는 노드 기준 구독형으로 읽는다 | `crates/orbivisor-types/src/subscription.rs::verify` | `crates/orbivisor-types/src/license.rs::opl1_keys_read_as_node_subscriptions` `crates/orbivisor-types/src/subscription.rs::a_key_signed_with_the_dev_fixture_parses` | 시험 |
| 권리는 지금 유효한 키 수량의 합이다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-types/src/license.rs::counts` | `crates/orbivisor-types/src/license.rs::stacked_keys_add_up` `crates/orbivisor-types/src/license.rs::replaces_retire_old_keys_from_the_new_start` `crates/orbivisor-types/src/license.rs::expiry_starts_the_grace_at_the_end_date` | 시험 |
| 대체하는 키가 시작하면 옛 키를 세지 않는다 | `crates/orbivisor-types/src/license.rs::replaced_by` `crates/orbivisor-types/src/license.rs::view` | `crates/orbivisor-types/src/license.rs::replaces_retire_old_keys_from_the_new_start` | 시험 |
| 클러스터는 한 기준으로만 센다 | `crates/orbivisor-types/src/license.rs::Keys` `crates/orbivisor-types/src/license.rs::check_new` | `crates/orbivisor-types/src/license.rs::one_metric_per_cluster` | 시험 |
| 묶인 키는 그 클러스터에서만 센다 | `crates/orbivisor-types/src/license.rs::Keys` `crates/orbivisor-api/src/subscription.rs::context` `crates/orbivisor-types/src/subscription.rs::normalize_cluster_id` | `crates/orbivisor-api/tests/ca_identity.rs::the_cluster_id_stays_when_the_ca_changes` `crates/orbivisor-types/src/license.rs::keys_bound_to_another_cluster_do_not_count` `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` | 시험 |
| 코어는 물리 코어와 소켓당 16 가운데 큰 값으로 센다 | `crates/orbivisor-types/src/license.rs::node_cores` `crates/orbivisor-types/src/license.rs::counted_cores` `crates/orbivisor-types/src/license.rs::MIN_CORES_PER_SOCKET` `crates/orbivisor-types/src/license.rs::usage` | `crates/orbivisor-types/src/license.rs::cores_are_physical_with_a_socket_minimum` `crates/orbivisor-types/src/license.rs::stacked_keys_add_up` | 시험 |
| 상태는 정한 차례로 하나를 고른다 | `crates/orbivisor-types/src/license.rs::evaluate` | `crates/orbivisor-api/tests/subscription.rs::nodes_over_the_limit_are_reported` `crates/orbivisor-types/src/license.rs::expiry_starts_the_grace_at_the_end_date` `crates/orbivisor-types/src/license.rs::invalid_keys_are_listed_with_a_fingerprint` `crates/orbivisor-types/src/license.rs::no_keys_is_none_and_never_blocks` | 시험 |
| 고객과 구독 수준은 지금 세는 첫 키의 것이다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-types/src/license.rs::legacy_info` | — | 코드 |
| 앞으로 권리가 모자라게 되는 때를 미리 보인다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-types/src/license.rs::MAX_SHORTFALLS` | `crates/orbivisor-types/src/license.rs::future_shortfalls_are_listed` | 시험 |
| 유예는 부족이 시작된 때부터 30일이다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-types/src/license.rs::GRACE_SECS` `crates/orbivisor-types/src/license.rs::joined_at` | `crates/orbivisor-types/src/license.rs::grace_starts_when_the_shortfall_starts` `crates/orbivisor-types/src/license.rs::expiry_starts_the_grace_at_the_end_date` `crates/orbivisor-types/src/license.rs::a_new_key_ends_the_overage` | 시험 |
| 유예가 지나면 노드 합류와 enterprise 업데이트만 막는다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-api/src/subscription.rs::check_join` `crates/orbivisor-api/src/updates.rs::check_license` `crates/orbivisor-api/src/subscription.rs::apt_credential` | `crates/orbivisor-types/src/license.rs::grace_starts_when_the_shortfall_starts` `crates/orbivisor-types/src/license.rs::no_keys_is_none_and_never_blocks` `crates/orbivisor-api/tests/license.rs::joins_are_blocked_after_the_grace_period` `crates/orbivisor-api/src/updates.rs::auth_contents_need_the_enterprise_channel_and_a_signed_key` | 시험 |
| 영구형 키는 끝나지 않고 업데이트 권리만 끝난다 | `crates/orbivisor-types/src/license.rs::evaluate` `crates/orbivisor-types/src/license.rs::build_date` | `crates/orbivisor-types/src/license.rs::perpetual_keys_keep_running_but_updates_end` | 시험 |
| 라이선스 상태는 키 문자열 없이 보인다 | `crates/orbivisor-api/src/subscription.rs::get_license` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/license.rs::fingerprint` `crates/orbivisor-types/src/license.rs::KeyView` | `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` `crates/orbivisor-api/tests/license.rs::only_admins_change_keys` | 시험 |
| 키를 바꾸고 미리 보고 보고서를 받는 요청은 클러스터 관리자만 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/subscription.rs::add_license_key` | `crates/orbivisor-api/tests/license.rs::only_admins_change_keys` `crates/orbivisor-api/tests/subscription.rs::only_admins_change_the_subscription` | 시험 |
| 키를 더하기 전에 검사하고 까닭마다 다른 코드로 거절한다 | `crates/orbivisor-api/src/subscription.rs::add_license_key` `crates/orbivisor-api/src/subscription.rs::add_error` `crates/orbivisor-types/src/license.rs::check_new` `crates/orbivisor-types/src/subscription.rs::parse` | `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` | 시험 |
| 미리보기는 저장하지 않고 넣은 뒤의 상태를 보인다 | `crates/orbivisor-api/src/subscription.rs::preview_license_key` `crates/orbivisor-types/src/license.rs::preview` | `crates/orbivisor-types/src/license.rs::preview_shows_the_change` `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` | 시험 |
| 키는 id나 지문으로 지운다 | `crates/orbivisor-api/src/subscription.rs::delete_license_key` | `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` | 시험 |
| 모든 노드가 기능을 알릴 때만 키 목록을 바꾼다 | `crates/orbivisor-api/src/subscription.rs::add_license_key` `crates/orbivisor-api/src/subscription.rs::delete_license_key` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::LICENSE_KEYS` | `crates/orbivisor-api/tests/license.rs::keys_wait_for_every_node_to_know_the_list` | 시험 |
| 저장된 키는 옛 칸의 키를 앞에 두고 한 목록으로 읽는다 | `crates/orbivisor-types/src/settings.rs::license_keys` `crates/orbivisor-types/src/settings.rs::SettingsSpec` `crates/orbivisor-api/src/subscription.rs::add_license_key` | `crates/orbivisor-types/src/settings.rs::subscription_is_written_only_when_set` | 시험 |
| 옛 상태 조회는 여러 키의 합을 옛 모양으로 답한다 | `crates/orbivisor-types/src/license.rs::legacy_info` `crates/orbivisor-api/src/subscription.rs::get_subscription` | `crates/orbivisor-api/tests/subscription.rs::subscription_is_set_shown_and_removed` `crates/orbivisor-types/src/license.rs::opl1_keys_read_as_node_subscriptions` `crates/orbivisor-types/src/license.rs::invalid_keys_are_listed_with_a_fingerprint` `crates/orbivisor-types/src/license.rs::expiry_starts_the_grace_at_the_end_date` `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` | 시험 |
| 옛 넣기와 지우기는 목록 전체를 바꾼다 | `crates/orbivisor-api/src/subscription.rs::put_subscription` `crates/orbivisor-api/src/subscription.rs::delete_subscription` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/settings.rs::write` | `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` `crates/orbivisor-api/tests/subscription.rs::subscription_is_set_shown_and_removed` `crates/orbivisor-api/tests/subscription.rs::subscription_waits_until_every_node_runs_this_build` `crates/orbivisor-api/tests/audit.rs::a_subscription_key_is_recorded_by_its_id` | 시험 |
| 노드를 더하기 전에 모자라는지 알 수 있다 | `crates/orbivisor-api/src/subscription.rs::license_join_check` `crates/orbivisor-types/src/license.rs::join_check` | `crates/orbivisor-api/tests/license.rs::join_check_shows_the_shortfall` `crates/orbivisor-types/src/license.rs::join_check_counts_cores_for_core_clusters` `crates/orbivisor-types/src/license.rs::grace_starts_when_the_shortfall_starts` | 시험 |
| 사용 보고서의 서명 키는 CA 잠금에 따라 다르다 | `crates/orbivisor-api/src/subscription.rs::license_report` `crates/orbivisor-api/src/subscription.rs::sign_with_ca` `crates/orbivisor-api/src/subscription.rs::UsageReportPayload` | `crates/orbivisor-api/tests/license.rs::the_usage_report_is_signed_by_the_cluster_ca` `crates/orbivisor-api/tests/ca_identity.rs::a_locked_cluster_signs_the_usage_report_with_the_node_key` | 시험 |
| CLI는 같은 API로 키를 다룬다 | `crates/orbivisorctl/src/license.rs::license` `crates/orbivisorctl/src/license.rs::read_key` `crates/orbivisorctl/src/license.rs::status_lines` `crates/orbivisorctl/src/license.rs::preview_lines` `crates/orbivisorctl/src/cli.rs::subscription` `crates/orbivisorctl/src/cli.rs::SubscriptionCmd` | `crates/orbivisorctl/src/license.rs::commands_call_the_license_api` `crates/orbivisorctl/src/license.rs::show_lines_and_rows` `crates/orbivisorctl/src/license.rs::preview_lines_say_what_changes` `crates/orbivisorctl/src/cli.rs::subscription_set_show_and_remove` `crates/orbivisorctl/src/cli.rs::subscription_key_can_come_from_stdin` | 시험 |
| 발급 도구는 규칙에 맞는 키만 낸다 | `crates/orbivisor-api/src/bin/orbivisor-license.rs::run` `crates/orbivisor-types/src/subscription.rs::sign_v2` `crates/orbivisor-types/src/subscription.rs::generate_key` | `crates/orbivisor-api/tests/opl_license.rs::keygen_then_issue_makes_a_key_this_public_key_verifies` `crates/orbivisor-api/tests/opl_license.rs::issue_takes_the_opl2_fields` `crates/orbivisor-api/tests/opl_license.rs::issue_rejects_bad_input` | 시험 |
| 정식 패키지는 발급 공개 키로 빌드한 것만 만든다 | `packaging/deb/build-deb.sh` | `packaging/tests/build-deb-test.sh` | 시험 |
| 웹은 미리 본 키만 넣는다 | `web/src/settings/LicensePage.tsx::LicensePage` `web/src/settings/LicensePage.tsx::AddKey` `web/src/settings/LicensePage.tsx::Keys` `web/src/layout/nav.ts::LEGACY_REDIRECTS` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/settings/LicensePage.test.tsx` `web/src/routes.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 웹은 90일 안의 끝과 부족만 미리 알린다 | `web/src/settings/licenseNotice.ts::licenseNotice` `web/src/settings/licenseNotice.ts::licenseSoon` `web/src/settings/LicensePage.tsx::Summary` `web/src/dashboard/Attention.tsx` `web/src/api/live.ts::useLicense` `web/src/api/LiveProvider.tsx::LiveProvider` | `web/src/settings/LicensePage.test.tsx` `web/src/pages/DashboardPage.test.tsx` | 시험 |

## 확인 메모

- **증분 계보**: 계획 171의 CA 교체 후에도 유지되는 신원과 형식 2의 노드 서명, 계획 174의 보고서 표시 이름을 대조했다. CA 잠금은 `cluster-ca`가 다룬다.
- **계보**:
  - 계획 201에서 라이선스 진입은 관리자 전용이 됐다. 라이선스 상태 API의 권한과 홈의 알림 조건은 별도로 판정한다.
  - 설계 `docs/superpowers/specs/2026-11-05-install-update-subscription-design.md` §4와 계획 33이 `opl1` 키 하나, `/subscription`, 발급 도구, 패키지의
    공개 키 검사를 만들었다. 그때는 클러스터 묶기를 넣지 않기로 했다.
  - 설계 `docs/superpowers/specs/2026-12-17-operator-experience-design.md` §7과 계획 119가 `opl2`, 여러 키, 코어 기준, 영구형, 클러스터 묶기, 유예,
    합류 검사, 사용 보고서, 기능 `license-keys`를 더하고 옛 `/subscription`을 새 셈 위로 옮겼다.
- **실기 확인**: 계획 33·119에서 실제 장비로 확인하지 않았다고 밝힌 동작을 찾지 못해 `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/subscription.md` "옛 노드", 계획 119 "섞인 판", `crates/orbivisor-types/src/node.rs`의 `LICENSE_KEYS` 주석 — 옛 `PUT`·`DELETE /subscription`도 모든
    노드가 `license-keys`를 알 때만 된다 — 두 길은 기능이 아니라 판을 본다. 모든 노드가 기능을 알아도 이 빌드보다 낮은 판이 하나 있으면
    409이고, 그때 `/license/keys`는 된다.
  - `docs/guide/subscription.md` "API와 웹"과 `get_license`·`get_subscription`의 주석 — `GET /license`와 `GET /subscription`은 로그인한 누구나 — 루트의
    `cluster.read`가 있어야 한다(대장 `D-458`과 같은 갈래).
  - `docs/guide/subscription.md` 키 표의 `support_until` — 구독형은 없으면 `expires_at` — 구독형 키에 `support_until`이 있으면 형식이 틀린 키로
    거절한다.
  - `docs/guide/subscription.md` "앞으로의 부족" — `shortfalls`를 API는 모두 보인다 — 5개까지만 담는다.
  - `docs/guide/subscription.md` "앞으로의 부족" — 웹 설정의 경고는 90일 안의 것만이다 — 요약 카드만 그렇다. 같은 화면의 키 미리보기는 넣은 뒤의
    부족을 기한 없이 모두 경고 색으로 보인다.
  - `docs/guide/subscription.md` "API와 웹" — 감사 로그에는 키 id만 남는다 — 지문으로 지우면 `key=<지문>`이 남고, `DELETE /subscription`에는 어떤 키를
    지웠는지 남지 않는다.
  - `docs/guide/subscription.md` "키 발급"의 보기 — 둘째(코어 기준 영구형)와 셋째(갱신) `issue` 명령에 `--level`이 없다 — `--level`은 기본값이 없는
    필수 인자라 두 명령은 인자 오류로 끝난다.
  - `docs/guide/web-ui.md` "같은 틀의 다른 화면"과 설정 틀 표 — 이 화면은 "구독 키" 줄과 저장 막대로 저장한다 — 저장 막대가 없고 키 넣기 카드의
    "미리 보기" 뒤 "키 넣기"로 저장한다(화면 이름의 차이는 대장 `D-462`).
  - 설계 2026-12-17 §7 — 영구형은 `support_until`보다 나중에 만든 빌드로 업데이트할 수 없다 — 빌드 날짜로는 막지 않고
    `build_after_support` 경고만 세운다. 막는 것은 `support_until` + 30일 뒤의 `enterprise` 채널이다(계획 119와 안내서는 코드와 같다).
  - 설계 2026-12-17 §7 — 합류 전에 "이 노드를 더하면" 모자라는 양을 보인다 — 웹의 "노드 추가" 창은 라이선스를 묻지 않는다.
    `GET /license/join-check`나 `license join-check`를 따로 불러야 안다.
  - 설계 2026-12-17 §7 — 클러스터 ID를 텍스트와 QR로 — 웹은 글과 복사 단추만 있다.
  - 웹의 키 지우기 문구 `settings.license.removeDescription` — 모자라게 되면 30일 유예가 시작된다 — 유예의 시작은 남은 키와 노드로 거꾸로
    셈하므로 지난 때일 수 있다(아래 "남은 의문").
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `opl2` 키의 내용은…: "id·수량·시각의 한도"의 고객 이름은 `opl1`에서 빈 이름만, 9999년 한도는 `opl1`의 `expires_at`만 단언한다(id의 규칙은 발급 도구의
    시험이 `opl2`로 단언한다).
  - `opl1` 키는…: `opl1`과 `opl2`가 함께 든 목록의 합(시험은 `opl1` 키 하나로 본다).
  - 대체하는 키가…: "대체한 키가 먼저 끝났다", "쓸 수 없는 키가 대체 목록을 가졌다".
  - 클러스터는 한 기준으로만…: "끝난 키가 기준을 정한다"(시험은 끝나지 않은 키로만 본다).
  - 상태는 정한 차례로…: "시작 전 키뿐이다", 서명만 맞지 않는 저장된 키의 `invalid`(시험은 형식이 틀린 글로 본다)와 그 줄에 `fingerprint`와 `error`만 있는 것.
  - 앞으로 권리가 모자라게…: 5개까지만 담는 것, 권리가 늘어도 아직 모자란 때를 담는 것.
  - 유예가 지나면…: "VM 조작"(라이선스 상태를 읽는 곳을 모두 찾아 확인했다). 409 `license_required`를 단언하는 시험도 없다(`node-updates`).
  - 영구형 키는…: "유지보수 뒤에 만든 빌드"의 `SOURCE_DATE_EPOCH`로 넘어가는 것과 빌드 값이 없을 때(시험은 날짜를 직접 넣는다).
  - 라이선스 상태는…: 루트의 `cluster.read`가 없는 사용자의 403, `fingerprint`가 SHA-256의 앞 12자인 것(시험은 같은 함수의 값끼리 견준다).
  - 키를 더하기…: 감사 설명(시험은 `PUT /subscription`의 것만 본다), 앞뒤 공백, 형식·서명이 틀리거나 이미 끝난 키의 400(모두 옛 `PUT`에서만 단언한다),
    저장하는 때 다시 보는 것.
  - 미리보기는…: 거절될 키의 `error`가 더할 때의 문구와 같은 것(시험은 `code`까지 본다).
  - 키는 id나 지문으로…: "풀리지 않는 키", 감사 설명.
  - 모든 노드가 기능을…: "틀린 키를 섞인 판에서 넣는다". 실제 앞 판과 섞은 시험 `rolling_upgrade_from_the_previous_build`는 앞 판이 기능을 모를
    때만 돌고, CI의 기본 앞 판(직전 커밋)은 이미 안다(대장 `Q-1791`).
  - 저장된 키는…: "옛 칸의 키가 있는 클러스터에 키를 더한다".
  - 옛 상태 조회는…: 키가 여럿일 때의 `expires_at`(세는 키의 가장 이른 끝, 끝난 키의 가장 늦은 끝. 시험은 키가 하나일 때만 본다).
  - 노드를 더하기 전에…: "이미 모자란 노드 기준 클러스터"의 `grace_until`과 소켓 수를 보지 않는 것, 루트의 `cluster.read`가 없는 사용자의 403.
  - 사용 보고서는…: id를 읽을 수 없는 키가 빠지는 것, 고객 이름이 없는 것, `schema`·클러스터 이름·`used_nodes`·`entitled`·`keys` 밖의 칸.
  - CLI는…: `license report`의 파일 쓰기, `license add --file`, 인자로 준 키의 공백 떼기, `blocked: …`와 `ok` 줄, 종료 코드, 보내는 본문의 키 값(시험은 메서드와 경로만 본다),
    `license add`·`license preview`가 키와 `--file`을 함께 받지 않는 것(시험은 `subscription set`만 본다).
  - 발급 도구는…: 구독형의 `--support-until`, 영구형에 둘 다 준 것, 비밀 키 파일을 읽기 전에 멈추는 것, 패키지에 들지 않는 것(`packaging/deb/build-deb.sh`가
    담는 바이너리로 확인했다).
  - 정식 패키지는…: 옛 이름 `OPL_LICENSE_KEYS`로 준 값(시험은 `OPL_APT_KEY`·`OPL_BIN_DIR`만 본다).
  - 웹은 미리 본 키만 넣는다: 글을 고치면 단추가 꺼지는 것. `LicensePage.test.tsx`의 운영자가 키 목록과 클러스터 ID 복사를 보는 경우는 화면만 따로 연 시험이다. 직접 주소의 권한 판정은 `nav.test.ts`, 공통 안내는 `AppLayout` 코드에서 확인했다.
  - 웹은 90일 안의…: 홈의 막힘·끝·부족 안내(시험은 `none`만 본다), "화면을 열어 두었다"(시험 `web/src/api/LiveProvider.test.tsx`는 설정이 바뀔 때와 노드가
    들고 날 때 `GET /subscription`을 다시 읽는 것만 단언한다. 라이선스 상태는 같은 캐시 키 아래라 함께 다시 읽는다).
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**: 고객과 구독 수준은 키가 하나인 때의 값과, 키가 없거나 `invalid`일 때 `GET /subscription`의 모양에 두 칸이 없는 것만 시험이 단언한다
  (`crates/orbivisor-api/tests/subscription.rs::subscription_is_set_shown_and_removed`, `crates/orbivisor-types/src/license.rs::invalid_keys_are_listed_with_a_fingerprint`).
- **다루지 않는 것**:
  - `POST /cluster/join`의 검사와 409 `license_exceeded`, 위트니스와 다시 합류하는 노드의 예외 — `cluster-membership`(이 스펙은 `join_blocked`까지 정한다)
  - `enterprise` 채널을 고르는 조건 — `node-updates`. 유예와 상관없이 상태가 `active`가 아니면 400 `subscription_required`다.
  - `POST /nodes/{key}/upgrade`의 409 `license_required`, APT 인증 파일과 그 안에 쓸 키 고르기 — `node-updates`(이 스펙은 `updates_blocked`까지 정한다)
  - 보고에 싣는 구독 수준 — `telemetry`(수준을 고르는 규칙은 이 스펙의 "고객과 구독 수준은 지금 세는 첫 키의 것이다"), 클러스터 업그레이드의 꾸러미
    단계 — `cluster-upgrade`
  - 설정 응답과 변경 이벤트에서 키 칸 빼기 — `cluster-settings`, `watch-stream`, 이력에서 가리기 — `config-history`, 매니페스트에서 빼기 — `manifest-export`,
    AI 도우미에 보내는 글에서 가리기 — `ai-tools`
  - 원인 찾기의 라이선스 점검 — `diagnose`, 원격에서 읽을 수 있는 라이선스 경로 — `remote-proxy`, 감사 기록의 공통 규칙 — `audit-recording`
  - 홈 "지금 처리할 것"의 차례와 숨기기 — `home-attention`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음). 앞의 네 줄은 뿌리가 같다: 부족의 시작을 저장하지 않고, 지금 저장된 키의 시작·끝과 지금 있는 노드의
  시각·코어 수로 거꾸로 셈하며 가장 이른 키의 시작에서 멈춘다(안내서와 계획 119가 밝힌 셈법이다).
  - 결함 의심: 노드의 합류 시각을 노드 id가 만들어진 때로 본다. 지금 동작 — 노드 id는 `orbivisord`를 처음 켤 때 만들어지고, 유예의 셈은 그
    시각을 합류한 때로 쓴다. 노드 id의 시각과 가장 이른 키의 시작이 모두 30일보다 앞인 노드가 합류해 권리를 넘기면(다른 노드의 시각도 30일보다 앞이고 그 사이 권리가 그대로일 때),
    합류하자마자 유예가 지난 것으로 셈해 `join_blocked`와 `updates_blocked`가 참이 된다. 거꾸로 부족을 만든 노드의 id 시각이 앞날이면 그때가 올 때까지
    `over_since`가 읽을 때마다 지금이 되어 막히지 않는다. 의심하는 까닭 — 계획 119와 안내서는 노드 id의 시각을 노드가 합류한 시각과 같게 보고,
    합류 검사는 그 합류에 30일 유예가 있다고 답한다. 앵커 — `crates/orbivisor-types/src/license.rs::joined_at`,
    `crates/orbivisord/src/bootstrap.rs::node_id`, `crates/orbivisor-api/src/subscription.rs::context`.
  - 결함 의심: 키를 지우거나 바꿔 모자라게 되면 유예 없이 바로 막힐 수 있다. 지금 동작 — 지운 키가 메우던 때도 모자랐던 것으로 친다. 남은 키가
    30일보다 먼저 시작했고 그때부터 노드가 권리보다 많았으면 지우자마자 `join_blocked`가 참이다. 이미 시작한 지 30일이 넘은 키를 모자라는 채 처음
    넣을 때도 같다. 의심하는 까닭 — 웹의 지우기 문구는 그때 30일 유예가 시작된다고 하고, 미리보기에는 막힌다는 표시가 없다. 앵커 —
    `crates/orbivisor-types/src/license.rs::evaluate`, `web/src/settings/LicensePage.tsx::Keys`.
  - 결함 의심: 코어 기준에서 세는 코어가 늘면 유예 없이 바로 막힐 수 있다. 지금 동작 — 지난 때의 사용도 지금 코어 수로 센다. 가장 이른 키와 모든 일반 노드의
    시각이 30일보다 앞이고 그 사이 권리가 그대로인데 어느 노드의 세는 코어가 늘어 권리를 넘으면, 곧바로 `join_blocked`와 `updates_blocked`가 참이 된다. CPU를 늘린 때뿐 아니라 노드가
    토폴로지를 읽지 못해 물리 코어 대신 논리 CPU로 셀 때도 그렇고, 그때는 다시 읽으면 풀린다. 의심하는 까닭 — 안내서와 설계는 부족이 시작된 때부터
    30일이라고 한다. 앵커 — `crates/orbivisor-types/src/license.rs::usage`, `crates/orbivisor-types/src/license.rs::node_cores`,
    `crates/orbivisord/src/topology.rs::TopologyWatch`.
  - 의문: 같은 셈 때문에 부족의 시작이 뒤로 옮겨질 수 있다. 조건 — 유예가 지난 클러스터의 키나 노드 기록이 바뀌어 남은 것만으로 셈한
    부족의 처음이 늦어지거나, 저장된 키가 하나도 없게 된다. 결과 — 유예가 다시 남거나, 상태가 `none`이 되어 막지 않는다. 키가 없으면 막지 않는
    것은 안내서가 밝힌 규칙이고, 앞의 것은 의도인지 문서가 말하지 않는다. 앵커 — `crates/orbivisor-types/src/license.rs::evaluate`.
  - 의문: 이미 시작한 키가 없으면 모자라도 유예가 없다. 조건 — 쓸 수 있는 키가 없는 `invalid`(모든 키가 풀리지 않거나 다른 클러스터에 묶임)이거나, 시작 전
    키만 있는 `over_limit`이다. 결과 — `over_since`와 `grace_until`이 없어 날이 지나도 막지 않지만, 합류 검사는 `over`를 참으로, `grace_until`을 부를 때마다
    30일 뒤로 답한다. 안내서는 `over_limit`이 시작된 때부터 30일이 유예라고 하고 `invalid`는 말하지 않는다. 앵커 —
    `crates/orbivisor-types/src/license.rs::evaluate`, `crates/orbivisor-types/src/license.rs::join_check`.
  - 의문: 옛 상태 조회가 `active`인데 지난 만료일을 답할 수 있다. 조건 — 지금 세는 키가 영구형뿐이고 끝난 구독형 키가 목록에 남아 있다. 결과 —
    `GET /subscription`의 `expires_at`이 그 끝난 키의 끝이고 `subscription show`가 `expires: …`로 보인다. 앵커 —
    `crates/orbivisor-types/src/license.rs::legacy_info`.
  - 의문: 지우기 경로에 적은 글이 감사에 남는다. 조건 — 관리자가 id나 지문 대신 키 문자열을 `DELETE /license/keys/{key}`에 적는다. 결과 — 404이지만 감사
    줄의 경로와 대상에 그 글이 남는다(칸마다 512바이트까지). 안내서는 감사 로그에 키 id만 남는다고 한다. 앵커 —
    `crates/orbivisor-api/src/audit.rs::target`, `crates/orbivisor-api/src/subscription.rs::delete_license_key`.
  - 의문: `DELETE /subscription`의 감사 줄에 설명이 없다. 모든 키를 지우는 요청인데 넣기와 키 하나 지우기와 달리 무엇을 지웠는지 남지 않는다. 앵커 —
    `crates/orbivisor-api/src/subscription.rs::delete_subscription`.
  - 이미 대장에 있는 것 — `Q-618`(클러스터 업그레이드의 꾸러미 단계가 라이선스를 보지 않는다), `Q-1685`(막힌 설정 단계의 비교에 저장된 라이선스
    키가 보일 수 있다).
