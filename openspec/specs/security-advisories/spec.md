# security-advisories

> 기준 main `6f633c4b` (2026-12-24) · 도메인 lifecycle · 계보 계획 143 · 안내서 `docs/guide/patching.md#알려진-취약점-보기`

## Purpose

취약점 권고는 릴리스와 함께 나온 서명된 권고 파일(`advisories.json`과 `advisories.json.sig`)을 클러스터에 가져와, 노드가 알린 구성 요소
판과 맞춰 어느 노드의 무엇을 몇 판으로 올려야 하는지 보인다. 인터넷에서 취약점 정보를 받을 수 없는 사이트의 관리자가 API·CLI·보안 점검
화면으로 쓰고, 높음 이상에 걸린 노드는 경보로 알린다.

## Requirements

### Requirement: 권고는 루트의 cluster.admin만 다룬다

API는 `POST /advisories`, `GET /advisories`, `GET /advisories/findings`를 부른 사용자에게 루트의 `cluster.admin`이 없으면 403 `forbidden`으로 거절해야
한다(SHALL).

#### Scenario: 운영자가 부른다

- **GIVEN** 전역 역할이 `operator`인 사용자가 있다
- **WHEN** 바르게 서명한 파일로 `POST /advisories`를 부르고, `GET /advisories`와 `GET /advisories/findings`도 부른다
- **THEN** 셋 다 403이고 저장된 권고는 없다

#### Scenario: 관리자가 부른다

- **WHEN** 관리자가 같은 파일로 `POST /advisories`를 부른다
- **THEN** 200이고 `count`는 파일의 항목 수다

### Requirement: 모든 노드가 기능을 알릴 때만 가져오기와 권고 규칙을 받는다

API는 기능 `security-advisories`를 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 `POST /advisories`는 확인 키와 서명을 보기 전에, 조건 `security_advisory`가 든 경보
규칙은 만들 때와 고칠 때 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** `security-advisories`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 바르게 서명한 파일을 보낸다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 서명도 틀렸다

- **GIVEN** 앞 판 노드가 남은 롤링 업그레이드 중이다
- **WHEN** 새 노드에 `{"json": "{}", "signature": "00"}`를 보낸다
- **THEN** 서명 오류가 아니라 409 `cluster_upgrading`이다

#### Scenario: 읽기는 막지 않는다

- **GIVEN** `security-advisories`를 알리지 않은 노드가 있다
- **WHEN** 새 노드에 `GET /advisories`와 `GET /advisories/findings`를 부른다
- **THEN** 둘 다 200이다

#### Scenario: 조건 security_advisory가 든 규칙

- **GIVEN** 모든 노드가 `rule-builder`를 알리지만 `security-advisories`를 알리지 않은 노드가 있다
- **WHEN** 조건이 `security_advisory`인 규칙을 만들거나, 있던 규칙을 그 조건으로 고치거나, 그 조건을 잎으로 담은 조건 트리 규칙을 만든다
- **THEN** 모두 409 `cluster_upgrading`이다

### Requirement: 확인 키가 없는 노드는 가져오기를 거절한다

API는 요청을 받은 노드에 권고 확인 키가 없으면 `POST /advisories`를 409 `no_advisory_key`로 거절해야 한다(SHALL).

#### Scenario: 키 없는 노드

- **GIVEN** 요청을 받은 노드의 빌드에 릴리스 키가 없고 설정 `[security] advisory_public_key`도 없다
- **WHEN** 관리자가 `POST /advisories`를 부른다
- **THEN** 409 `no_advisory_key`이고 글에 `no advisory public key`가 있다
- **AND** 그 노드의 `GET /advisories`는 `key`가 `false`다

### Requirement: 설정의 공개 키를 릴리스 키보다 먼저 쓴다

노드 데몬은 설정 `[security] advisory_public_key`가 있으면 빌드에 박힌 릴리스 키 대신 그것을 확인 키로 쓰고, 그 값이 16진 32바이트가 아니면 설정
오류로 시작하지 않아야 한다(SHALL).

#### Scenario: 설정에 키가 있다

- **GIVEN** `[security] advisory_public_key`에 16진 64글자의 공개 키가 있다
- **WHEN** 노드 데몬이 설정을 읽는다
- **THEN** 확인 키는 그 값이고 릴리스 키는 쓰지 않는다

#### Scenario: 키의 꼴이 틀리다

- **WHEN** `advisory_public_key`가 `xyz`다
- **THEN** 설정 검사가 `[security] advisory_public_key must be 64 hex digits (an Ed25519 public key)`로 실패한다

#### Scenario: 설정에 키가 없다

- **WHEN** `[security]` 절이 없다
- **THEN** 확인 키는 빌드에 박힌 릴리스 키이고, 빌드에 박힌 것이 없거나 16진 32바이트가 아니면 키가 없는 노드다

### Requirement: 서명이 맞는 파일만 저장한다

API는 `POST /advisories`의 `signature`가 `orbivisor-advisories-v1`과 줄바꿈 하나를 앞에 붙인 `json` 바이트의 Ed25519 서명으로 확인 키에 맞지 않으면 400
`bad_signature`로 거절하고 저장된 권고를 바꾸지 않아야 한다(SHALL).

#### Scenario: 서명한 뒤 내용이 바뀌었다

- **WHEN** 서명한 다음 항목의 심각도를 바꾼 파일을 앞 서명과 함께 보낸다
- **THEN** 400 `bad_signature`이고 저장된 권고는 그대로다

#### Scenario: 다른 키로 서명했다

- **WHEN** 확인 키의 짝이 아닌 키로 서명한 파일을 보낸다
- **THEN** 400 `bad_signature`다

#### Scenario: 앞 글 없이 서명했다

- **WHEN** 앞 글을 붙이지 않고 파일 바이트에만 한 서명(같은 릴리스 키를 쓰는 게스트 도구 ISO의 서명과 같은 꼴)을 보낸다
- **THEN** 400 `bad_signature`다

#### Scenario: 서명의 꼴이 아니다

- **WHEN** `signature`가 `abcd`처럼 16진 64바이트가 아니다
- **THEN** 400 `bad_signature`다(대소문자와 앞뒤 빈칸은 가리지 않는다)

### Requirement: 권고 파일의 크기와 항목 수에 한도가 있다

API는 본문 전체가 2 MiB(2,097,152바이트) 이하인 가져오기 요청에서 `json`이 1 MiB(1,048,576바이트)를 넘으면 서명을 보기 전에, 항목이 5000개를 넘으면 서명을 확인한 뒤에 400
`advisories_too_large`로 거절해야 한다(SHALL).

#### Scenario: 1 MiB를 넘는 파일

- **WHEN** 1 MiB보다 2바이트 큰 `json`을 보낸다
- **THEN** 400 `advisories_too_large`이고 저장된 권고는 없다

#### Scenario: 본문이 2 MiB를 넘는다

- **WHEN** 파일이 커서 `json`과 `signature`를 담은 요청 본문 전체가 2,097,152바이트를 넘는다
- **THEN** `json`의 크기를 보기 전에 400 `invalid_request`이고 `advisories_too_large`가 아니다
- **AND** 기능을 모르는 노드가 있거나 확인 키가 없어도 409보다 이 답이 먼저다

#### Scenario: 항목이 5001개다

- **WHEN** 1 MiB보다 작고 항목이 5001개인 파일을 바르게 서명해 보낸다
- **THEN** 400 `advisories_too_large`다(5000개는 받는다)

### Requirement: 서명이 맞아도 꼴이 틀린 파일은 거절한다

API는 서명을 확인한 파일이 `{"generated_at": <RFC 3339 때>, "items": [권고…]}`의 꼴이 아니거나 읽을 수 없는 항목이 하나라도 있으면 파일 전체를 400
`invalid_advisories`로 거절해야 한다(SHALL).

#### Scenario: 맨 목록이다

- **WHEN** `items`로 싸지 않은 권고 배열을 바르게 서명해 보낸다
- **THEN** 400 `invalid_advisories`다

#### Scenario: 만든 때를 읽을 수 없다

- **WHEN** `generated_at`이 `yesterday`다
- **THEN** 400 `invalid_advisories`이고 글에 `is not an RFC 3339 time`이 있다

#### Scenario: 범위를 읽을 수 없다

- **WHEN** 한 항목의 `affected`가 `before 9`이거나, 판에 점이 없거나(`<10`), 쉼표로 끝나거나(`<9.2.3,`), 모르는 연산을 쓴다(`==9.1.0`, `!=9.1.0`)
- **THEN** 400 `invalid_advisories`이고 글에 그 항목의 `id`가 있다

#### Scenario: 항목의 칸

- **WHEN** `id`나 `component`가 비었거나, `severity`가 `low`·`medium`·`high`·`critical`이 아니거나, 정하지 않은 칸이 있다
- **THEN** 400 `invalid_advisories`다
- **AND** `fixed`와 `summary`는 없어도 된다

### Requirement: 저장한 것보다 일찍 만든 파일은 거절한다

API는 서명이 맞는 파일의 `generated_at`이 저장된 권고 파일의 것보다 초 단위로 이르면 409 `advisories_older`로 거절해야 한다(SHALL).

#### Scenario: 더 이른 파일

- **GIVEN** `generated_at`이 `2026-12-20T00:00:00Z`인 파일을 가져왔다
- **WHEN** `2026-12-01T00:00:00Z`에 만들고 바르게 서명한 파일을 보낸다
- **THEN** 409 `advisories_older`이고 저장된 것은 앞 파일 그대로다

#### Scenario: 같은 때이거나 더 새 파일

- **GIVEN** 같은 파일이 저장돼 있다
- **WHEN** 그 파일을 다시 보내고, 이어서 `2026-12-21T09:00:00+09:00`에 만든 파일을 보낸다
- **THEN** 둘 다 200이고 저장된 것은 뒤의 파일이다(시간대가 달라도 같은 기준의 때로 견준다)

### Requirement: 권고 파일은 하나만 두고 통째로 바꾼다

API는 받아들인 권고 파일을 종류 `advisories`의 이름 `default` 리소스 하나에 받은 글 그대로 두어 앞 파일을 통째로 바꾸고, 200과 `key`·`imported_at`·`count`로 답해야
한다(SHALL).

#### Scenario: 처음 가져온다

- **WHEN** 항목이 2개인 파일을 처음 가져온다
- **THEN** 200이고 `count`는 2, `imported_at`은 가져온 때(유닉스 초)다
- **AND** 저장된 `json`은 보낸 글과 같다

#### Scenario: 항목이 없는 새 파일

- **GIVEN** 항목이 있는 파일을 가져왔다
- **WHEN** 더 새 때에 만든, `items`가 빈 파일을 바르게 서명해 보낸다
- **THEN** 200이고 `count`는 0이며 앞 파일의 항목은 남지 않는다

#### Scenario: 두 사람이 함께 가져온다

- **WHEN** 한 요청이 저장된 파일을 읽은 뒤 쓰기 전에 다른 가져오기가 끝난다
- **THEN** 늦은 요청은 412 `revision_mismatch`이고(처음 가져오기끼리 부딪히면 409 `name_taken`) 먼저 쓴 파일이 남는다

### Requirement: 가져오기는 개수와 해시만 감사 기록에 남긴다

API는 가져오기에 성공하면 감사 기록의 설명에 항목 수와 파일의 SHA-256을 적고 파일의 내용은 적지 않아야 한다(SHALL).

#### Scenario: 감사 기록의 설명

- **WHEN** 항목 2개인 파일을 가져온다
- **THEN** 감사 기록에 `advisories import count=2 sha256=<파일의 SHA-256>`이 있고 권고 id는 없다

### Requirement: 요약은 키 유무와 가져온 때와 항목 수를 보인다

API는 `GET /advisories`에 요청을 받은 노드의 확인 키 유무 `key`, 가져온 때 `imported_at`, 항목 수 `count`를 답해야 한다(SHALL).

#### Scenario: 가져온 적이 없다

- **GIVEN** 확인 키가 있는 노드이고 권고를 가져온 적이 없다
- **WHEN** 관리자가 `GET /advisories`를 부른다
- **THEN** 200 `{"key": true, "count": 0}`이고 `imported_at`은 없다

### Requirement: 노드는 자기에게 있는 구성 요소의 판을 알린다

노드는 `qemu`·`kernel`·`ovs`·`ovn`·`swtpm`·`redb`·`orbivisord`의 판을 재어 노드 상태 `components`에 알리되, 노드에 없는 도구의 키는 넣지 않아야
한다(SHALL).

#### Scenario: 판을 얻는 곳

- **WHEN** 노드가 판을 모은다
- **THEN** `qemu`는 QEMU 바이너리의 `--version`, `kernel`은 `uname -r`의 첫 줄 전체, `ovs`는 `ovs-vswitchd --version`, `ovn`은 `ovn-controller --version`,
  `swtpm`은 설정한 swtpm의 `--version`에서 읽는다
- **AND** `redb`와 `orbivisord`는 이 빌드에 박힌 판이라 늘 있다

#### Scenario: 출력에서 판을 고른다

- **WHEN** 출력의 첫 줄이 `ovs-vswitchd (Open vSwitch) 3.3.0`이나 `TPM emulator version 0.8.0, Copyright …`다
- **THEN** 숫자로 시작하고 점이 있는 첫 낱말 `3.3.0`과 `0.8.0`을 판으로 읽는다

#### Scenario: 처음 잴 때 없거나 실패하는 명령

- **GIVEN** 아직 판을 알린 적이 없는 노드에 `ovn-controller`가 없고, swtpm의 `--version`은 판을 찍지만 끝 코드가 1이다
- **WHEN** 노드가 판을 재어 알린다
- **THEN** `components`에 `ovn`과 `swtpm` 키가 없고 읽은 판은 그대로 있다

### Requirement: 노드는 켤 때와 하루마다 판을 다시 잰다

노드는 데몬이 시작한 뒤 자기를 등록하면 한 번, 그다음에는 마지막으로 잰 때부터 24시간이 지날 때마다 구성 요소 판을 다시 재야 한다(SHALL).

#### Scenario: 하루가 지났다

- **GIVEN** 노드가 24시간 전에 판을 재어 기록했다
- **WHEN** 1분마다 도는 등록 회차가 온다
- **THEN** 판을 다시 잰다

#### Scenario: 기록하지 못했다

- **WHEN** 잰 판을 쓰지 못하거나 노드 기록이 아직 없다
- **THEN** 하루를 기다리지 않고 1분 뒤 회차에 다시 잰다

#### Scenario: 위트니스

- **WHEN** 위트니스로 도는 노드다
- **THEN** 구성 요소 판을 재지도 알리지도 않는다

### Requirement: 판은 바뀌었을 때만 쓰고 다시 등록해도 남는다

노드는 잰 판이 노드 상태의 `components`와 같으면 상태를 쓰지 않고, 노드를 다시 등록할 때 이 칸을 지우지 않아야 한다(SHALL).

#### Scenario: 판이 그대로다

- **GIVEN** `components`가 `{"qemu": "9.2.0"}`이다
- **WHEN** 다시 잰 판이 같다
- **THEN** 노드의 `revision`이 바뀌지 않는다

#### Scenario: 판이 바뀐 뒤 다시 등록한다

- **WHEN** 다시 잰 QEMU 판이 `9.2.3`이고, 그 뒤 노드가 다시 등록한다
- **THEN** `components.qemu`는 `9.2.3`이고 등록한 뒤에도 남는다

### Requirement: 노드가 알린 판만 보인다

CLI의 `node get`과 웹의 노드 개요는 노드 상태에 `components`가 있을 때만 구성 요소와 판을 보여야 한다(SHALL).

#### Scenario: CLI

- **GIVEN** 노드가 `kernel` 6.12.0, `qemu` 9.2.0, `redb` 4.4.0을 알렸다
- **WHEN** `--output json` 없이 `orbivisorctl node get <노드>`를 부른다
- **THEN** 표준 오류에 `components: kernel 6.12.0, qemu 9.2.0, redb 4.4.0`이 이름 순으로 나온다
- **AND** `--output json`이면 이 줄이 없다

#### Scenario: 웹의 노드 개요

- **GIVEN** 노드가 `redb`·`kernel`·`qemu`·`orbivisord`의 판을 알렸다
- **WHEN** 노드 개요를 연다
- **THEN** "구성 요소 판" 카드에 orbivisord, QEMU, 커널, redb 차례로 판이 나온다

#### Scenario: 알리지 않은 노드

- **WHEN** 노드 상태에 `components`가 없다
- **THEN** CLI 줄도 웹 카드도 나오지 않는다

### Requirement: 범위의 조건을 모두 만족할 때만 걸린다

API와 리더는 권고의 `affected`에 쉼표로 이은 조건(`<`, `<=`, `>`, `>=`, `=`)을 노드의 판이 모두 만족할 때만 그 권고에 걸린 것으로 보아야 한다(SHALL).

#### Scenario: 위쪽 끝만 있는 범위

- **GIVEN** `affected`가 `<9.2.3`이다
- **WHEN** 판이 `9.2.0`인 노드와 `9.2.3`인 노드를 본다
- **THEN** 앞의 것만 걸린다

#### Scenario: 두 끝이 있는 범위

- **GIVEN** `affected`가 `>=9.0.0,<9.2.3`이다
- **WHEN** 판이 `9.1.7`인 노드와 `8.2.2`인 노드를 본다
- **THEN** 앞의 것만 걸린다

### Requirement: 판은 앞의 숫자 셋까지만 견준다

API와 리더는 노드가 알린 판에서 앞의 `v`를 떼고 글 맨 앞의 `a.b.c`나 `a.b`(셋째는 0)만 숫자로 읽어 견주고 그 뒤의 글은 무시해야 한다(SHALL).

#### Scenario: 배포판 꼬리가 붙은 판

- **WHEN** `<9.2.3`과 `9.2.0 (qemu-9.2.0-3.el10)`, `<6.12.5`와 `6.12.0-55.el10.aarch64`, `<9.2.3`과 `v9.2.0-rc1`을 견준다
- **THEN** 셋 다 걸린다

#### Scenario: 숫자로 견준다

- **WHEN** `<10.0.0`과 `10.0.50`, `<=9.2`와 `9.2.0`을 견준다
- **THEN** 앞의 것은 걸리지 않고 뒤의 것은 걸린다

### Requirement: 판을 모르는 구성 요소는 대조하지 않는다

API와 리더는 노드가 권고의 `component`를 알리지 않았거나 그 판을 숫자로 읽지 못하면 그 노드를 그 권고에 걸린 것으로도 오류로도 다루지 않아야
한다(SHALL).

#### Scenario: 읽지 못하는 판

- **GIVEN** 노드 `a`의 `kernel` 판이 `weird`이고 커널 권고가 있다
- **WHEN** 대조한다
- **THEN** `a`의 커널 줄은 없고 나머지 노드의 결과는 그대로 나온다
- **AND** 점이 없는 판(`9`)이나 글로 시작하는 판(`qemu-9.2.0`)도 읽지 못하는 판이다

#### Scenario: 알리지 않은 구성 요소

- **GIVEN** 노드에 OVN이 없어 `ovn` 키가 없다
- **WHEN** `component`가 `ovn`인 권고를 대조한다
- **THEN** 그 노드의 줄은 없다

### Requirement: 대조 결과는 부를 때마다 센다

API는 `GET /advisories/findings`를 받으면 저장된 권고와 그때의 노드 상태를 맞춰, 위트니스가 아닌 노드에서 걸린 것만 `items`에 담아 200으로 답해야
한다(SHALL).

#### Scenario: 걸린 노드

- **GIVEN** 노드의 판이 `qemu` 9.2.0, `kernel` 6.12.0-55.el10이고, QEMU `<9.2.3`(고친 판 `9.2.3`)과 커널 `>=6.0,<6.12.5` 권고를 가져왔다
- **WHEN** 관리자가 `GET /advisories/findings`를 부른다
- **THEN** 200이고 줄이 둘이며, QEMU 줄은 `current`가 `9.2.0`, `fixed`가 `9.2.3`이고 `node`·`component`·`id`·`severity`·`summary`가 함께 있다

#### Scenario: 가져온 적이 없다

- **WHEN** 권고를 가져온 적이 없는 클러스터에서 부른다
- **THEN** 200 `{"items": []}`이고 `imported_at`은 없다

#### Scenario: 위트니스

- **GIVEN** 위트니스의 노드 상태에 걸리는 QEMU 판이 있다
- **WHEN** 대조한다
- **THEN** 위트니스의 줄은 없다

#### Scenario: 꺼진 노드

- **WHEN** 오프라인인 노드가 있다
- **THEN** 마지막으로 알린 판으로 대조한다

### Requirement: 대조 결과는 노드 이름과 심각도 차례다

API는 대조 결과를 노드 이름, 심각도가 높은 것, 권고 id의 차례로 늘어놓아야 한다(SHALL).

#### Scenario: 한 노드에 둘이 걸린다

- **GIVEN** 노드 `b`가 `high`인 권고와 `medium`인 권고에 걸렸다
- **WHEN** 결과를 읽는다
- **THEN** `high` 줄이 `medium` 줄보다 먼저다

### Requirement: 높음 이상에 걸린 노드마다 경보가 한 건이다

리더는 조건 `security_advisory`인 규칙마다, 그 규칙이 보는 위트니스가 아닌 노드가 심각도 `high`나 `critical`인 권고에 하나라도 걸려 있으면 노드마다 한 건을 울려야
한다(SHALL).

#### Scenario: 한 노드에 여럿이 걸린다

- **GIVEN** 노드의 QEMU가 9.2.0이고, `critical`·`high`·`low` 권고가 하나씩 걸린다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 그 노드의 경보는 한 건이고, 알림 글에 `CVE-A (critical): qemu 9.2.0, fixed in 9.2.3`과 `high` 권고가 있고 `low` 권고는 없다

#### Scenario: 중간 이하만 걸린다

- **WHEN** 노드가 `medium`과 `low` 권고에만 걸린다
- **THEN** 경보는 없고 대조 결과에는 나온다

#### Scenario: 꺼졌거나 유지보수인 노드

- **WHEN** 오프라인이거나 유지보수인 노드가 마지막으로 알린 판으로 `high` 권고에 걸린다
- **THEN** 그 노드의 경보도 울린다

#### Scenario: 울리는 동안 더 걸린다

- **GIVEN** `repeat_secs`가 14400인 규칙의 경보가 한 노드에서 울리고 있다
- **WHEN** 새 권고 파일로 그 노드에 `high` 권고가 하나 더 걸린다
- **THEN** 경보는 그대로 한 건이고 곧바로 가는 새 알림은 없다
- **AND** 마지막으로 알린 때부터 4시간이 지나 되풀이하는 알림 글에는 더 걸린 권고도 있다

### Requirement: 걸린 것이 없어지면 경보가 풀린다

리더는 노드가 새로 알린 판이나 새로 가져온 권고 파일 때문에 그 노드가 `high` 이상의 권고에 더 걸리지 않게 되면 그 노드의 `security_advisory` 경보를 풀리는 것으로 보아야
한다(SHALL).

#### Scenario: 노드가 새 판을 알린다

- **GIVEN** `<9.2.3`과 `<9.3.0` 권고로 경보가 울리고 있다
- **WHEN** 노드가 QEMU 판 `9.3.1`을 알린다
- **THEN** 그 경보의 `clear_since`가 적힌다

#### Scenario: 새 권고 파일이 그 권고를 뺐다

- **WHEN** 걸리던 권고가 없는 더 새 파일을 가져온다
- **THEN** 노드의 판이 그대로여도 경보가 풀린다

#### Scenario: 저장소에서 권고를 읽지 못한다

- **WHEN** 리더가 권고 리소스를 읽다가 오류가 난다
- **THEN** 그 회차에는 규칙의 상태를 그대로 두고 경보를 풀지 않는다

### Requirement: CLI는 서명 파일의 두 꼴을 받아 가져온다

CLI의 `advisories import`는 서명 파일이 64바이트 그대로이거나 그 16진 128글자일 때만 권고 파일과 함께 `POST /advisories`로 보내고, 아니면 요청을 보내지 않고 오류로
끝나야 한다(SHALL).

#### Scenario: 바이트와 16진

- **WHEN** 64바이트 서명 파일이나, 끝에 줄바꿈이 있는 대문자 16진 서명 파일을 준다
- **THEN** 둘 다 소문자 16진으로 보낸다

#### Scenario: 서명 파일이 아니다

- **WHEN** 서명 자리에 글 `short`가 든 파일을 준다
- **THEN** `the signature file must hold a 64-byte Ed25519 signature or its hex`로 끝나고 요청을 보내지 않는다

### Requirement: CLI는 요약과 걸린 줄을 글로 보인다

CLI는 `--output json`이 아니면 `advisories import`와 `advisories list`에 가져온 날짜와 항목 수(확인 키가 없는 노드면 경고 줄도)를, `advisories findings`에 걸린 줄의 표를
보여야 한다(SHALL).

#### Scenario: 요약

- **WHEN** 가져온 적이 없는 클러스터와, 키가 없고 권고 3개를 가져온 클러스터에서 `advisories list`를 부른다
- **THEN** 앞의 것은 `imported: never`이고, 뒤의 것은 `imported: <YYYY-MM-DD> (3 advisories)`와 `advisory_public_key`를 두라는 `warning:` 줄이다

#### Scenario: 걸린 줄

- **WHEN** 걸린 줄이 있을 때 `advisories findings`를 부른다
- **THEN** `NODE COMPONENT VERSION FIXED ID SEVERITY` 표이고 고친 판이 없으면 `-`다

#### Scenario: 가져온 적 없이 대조를 본다

- **WHEN** 권고를 가져온 적이 없는 클러스터에서 `advisories findings`를 부른다
- **THEN** 표 대신 `no advisory file imported`가 나온다

#### Scenario: 걸린 줄이 없다

- **WHEN** 권고를 가져왔지만 걸린 줄이 없을 때 `advisories findings`를 부른다
- **THEN** 표의 머리 한 줄만 나온다

#### Scenario: JSON으로 본다

- **WHEN** 권고를 가져온 적이 없는 클러스터에서 `--output json`으로 `advisories list`와 `advisories findings`를 부른다
- **THEN** 안내 글이나 경고 줄 없이 API의 답을 그대로 찍는다(뒤의 것은 `{"items": []}`)

### Requirement: 웹은 관리자에게만 알려진 취약점을 보인다

웹의 보안 점검 화면은 사용자에게 루트의 `cluster.admin`이 있을 때만 "알려진 취약점" 칸을 그려야 한다(SHALL).

#### Scenario: 관리자가 아닌 사용자

- **GIVEN** 보안 점검은 볼 수 있지만 `cluster.admin`은 없는 사용자다
- **WHEN** 보안 점검 화면을 연다
- **THEN** "알려진 취약점" 칸이 없고 `GET /advisories`도 부르지 않는다

#### Scenario: 보안 점검 결과가 아직 없다

- **WHEN** 관리자가 화면을 열었지만 `GET /security-baseline`이 아직 답하지 않았거나 실패했다
- **THEN** 화면은 보안 점검을 읽는 중이거나 읽지 못했다고만 보이고 "알려진 취약점" 칸은 그리지 않는다

### Requirement: 웹은 걸린 노드를 표로 보인다

웹의 "알려진 취약점" 칸은 읽은 대조 결과에 걸린 줄이 있으면 노드·구성 요소·지금 판·고친 판·권고·심각도의 표로 보이고, 읽은 결과에 걸린 줄이 없거나 권고를 가져온 적이 없으면
표 대신 그 사실을 말해야 한다(SHALL).

#### Scenario: 걸린 노드가 있다

- **GIVEN** 가져온 권고 3개에 노드 `node-a`의 QEMU 9.2.0이 걸렸다
- **WHEN** 관리자가 화면을 연다
- **THEN** `node-a`로 가는 링크가 있는 줄에 `9.2.0`, `9.2.3`, 권고 id, "높음"이 있고, 칸의 설명에 가져온 때와 3개가 나온다
- **AND** 고친 판이 없는 줄은 그 자리가 `—`이고, 화면을 열어 둔 동안 대조 결과를 60초마다 다시 읽는다

#### Scenario: 걸린 노드가 없다

- **GIVEN** 가져온 권고가 있다
- **WHEN** `GET /advisories/findings`가 200과 빈 `items`로 답했다
- **THEN** 표 대신 "권고에 걸린 노드가 없습니다."가 나온다

#### Scenario: 가져온 적이 없고 키도 없다

- **WHEN** 권고를 가져온 적이 없고 응답한 노드의 `key`가 `false`다
- **THEN** 표가 없고 "가져온 권고 파일이 없습니다."와 확인 키가 없어 올릴 수 없다는 경고가 나온다

### Requirement: 웹은 서명 파일의 꼴을 먼저 본다

웹의 "권고 파일 올리기"는 서명 파일이 64바이트 그대로이거나 그 16진 128글자일 때만 `POST /advisories`를 부르고, 아니면 서명 칸에 오류를 보이고 보내지 않아야
한다(SHALL).

#### Scenario: 올린다

- **WHEN** 권고 파일과 64바이트 서명 파일을 골라 올린다
- **THEN** 파일의 글과 소문자 16진 서명을 보내고, 성공하면 대화상자를 닫고 요약과 대조 결과를 다시 읽는다

#### Scenario: 서명 파일이 아니다

- **WHEN** 서명 칸에 64바이트도 16진도 아닌 파일을 고르고 올린다
- **THEN** "서명 파일은 Ed25519 서명 64바이트이거나 그 16진 글이어야 합니다."가 나오고 요청을 보내지 않는다

#### Scenario: 파일을 다 고르지 않았다

- **WHEN** 권고 파일과 서명 파일 가운데 하나만 골랐다
- **THEN** 대화상자의 보내기 단추가 막혀 있다

#### Scenario: 서버가 거절한다

- **GIVEN** 응답한 노드의 `key`가 `false`다("권고 파일 올리기" 단추는 막지 않는다)
- **WHEN** 권고 파일과 64바이트 서명 파일을 골라 올린다
- **THEN** 409 `no_advisory_key`이고, 대화상자가 닫히지 않고 서버의 글을 오류로 보인다

### Requirement: 서명 스크립트는 꼴을 본 뒤에만 서명한다

권고 파일을 만드는 쪽의 `scripts/advisories-sign.sh`는 비밀 키를 받지 못했거나, 파일이 1 MiB나 5000개를 넘거나, 맨 위 칸이 `generated_at`·`items` 둘이 아니거나, `generated_at`을
때로 읽지 못하거나, 항목의 필수 칸이 비었거나 심각도가 정한 값이 아니면 서명 파일을 쓰지 않고 0이 아닌 코드로 끝나야 한다(SHALL).

#### Scenario: 바른 파일

- **GIVEN** 환경 변수 `ORBIVISOR_TOOLS_KEY`가 Ed25519 비밀 키 파일을 가리킨다
- **WHEN** 바른 `advisories.json`으로 스크립트를 부른다
- **THEN** 앞 글 `orbivisor-advisories-v1`과 줄바꿈을 붙여 서명한 64바이트를 `advisories.json.sig`에 쓴다

#### Scenario: 칸이 빠졌거나 때를 읽을 수 없다

- **WHEN** `id`·`component`·`affected`·`severity` 가운데 하나가 빈 항목이 있거나 `generated_at`이 `yesterday`다
- **THEN** 서명하지 않고 실패한다

#### Scenario: 키나 인수가 없다

- **WHEN** `ORBIVISOR_TOOLS_KEY`를 비우고 부르거나, 파일을 주지 않고 부른다
- **THEN** 앞의 것은 끝 코드 1, 뒤의 것은 끝 코드 2다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 권고는 루트의 cluster.admin만 다룬다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/authz/mod.rs::require_root` | `crates/orbivisor-api/tests/advisories.rs::import_requires_admin_and_audits` | 시험 |
| 모든 노드가 기능을 알릴 때만 가져오기와 권고 규칙을 받는다 | `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule`, `crates/orbivisor-types/src/alert.rs::is_security_advisory`, `crates/orbivisor-api/src/cluster.rs::missing_feature`, `crates/orbivisor-types/src/node.rs::SECURITY_ADVISORIES` | `crates/orbivisor-api/tests/advisories.rs::old_nodes_block_the_import`, `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 확인 키가 없는 노드는 가져오기를 거절한다 | `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-api/src/state.rs::advisory_key` | `crates/orbivisor-api/tests/advisories.rs::no_key_409` | 시험 |
| 설정의 공개 키를 릴리스 키보다 먼저 쓴다 | `crates/orbivisord/src/config.rs::SecuritySection::advisory_key`, `crates/orbivisord/src/config.rs::Config::validate`, `crates/orbivisor-types/src/advisory.rs::release_key`, `crates/orbivisor-types/src/advisory.rs::parse_key` | `crates/orbivisord/src/config.rs::advisory_public_key` | 시험 |
| 서명이 맞는 파일만 저장한다 | `crates/orbivisor-types/src/advisory.rs::verify_and_parse`, `crates/orbivisor-types/src/advisory.rs::SIGNING_CONTEXT`, `crates/orbivisor-api/src/advisories.rs::import_advisories` | `crates/orbivisor-api/tests/advisories.rs::bad_signature_and_too_large_write_nothing`, `crates/orbivisor-types/src/advisory.rs::verify_bad_sig`, `crates/orbivisor-types/src/advisory.rs::verify_needs_context_and_document` | 시험 |
| 권고 파일의 크기와 항목 수에 한도가 있다 | `crates/orbivisor-api/src/error.rs::Json`, `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-types/src/advisory.rs::verify_and_parse`, `crates/orbivisor-types/src/advisory.rs::MAX_BYTES`, `crates/orbivisor-types/src/advisory.rs::MAX_ENTRIES` | `crates/orbivisor-api/tests/advisories.rs::bad_signature_and_too_large_write_nothing`, `crates/orbivisor-types/src/advisory.rs::too_large`, `crates/orbivisor-types/src/advisory.rs::too_many` | 시험 |
| 서명이 맞아도 꼴이 틀린 파일은 거절한다 | `crates/orbivisor-types/src/advisory.rs::verify_and_parse`, `crates/orbivisor-types/src/advisory.rs::AdvisoryFile`, `crates/orbivisor-types/src/advisory.rs::Advisory`, `crates/orbivisor-types/src/advisory.rs::parse_range`, `crates/orbivisor-api/src/advisories.rs::import_advisories` | `crates/orbivisor-types/src/advisory.rs::verify_needs_context_and_document`, `crates/orbivisor-types/src/advisory.rs::rejects_unreadable_range_after_verifying` | 시험 |
| 저장한 것보다 일찍 만든 파일은 거절한다 | `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-types/src/advisory.rs::generated_unix` | `crates/orbivisor-api/tests/advisories.rs::older_file_is_refused` | 시험 |
| 권고 파일은 하나만 두고 통째로 바꾼다 | `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-types/src/advisory.rs::AdvisoriesSpec`, `crates/orbivisor-types/src/advisory.rs::ADVISORIES_NAME`, `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisor-api/tests/advisories.rs::import_requires_admin_and_audits`, `crates/orbivisor-api/tests/advisories.rs::older_file_is_refused` | 시험 |
| 가져오기는 개수와 해시만 감사 기록에 남긴다 | `crates/orbivisor-api/src/advisories.rs::import_advisories` | `crates/orbivisor-api/tests/advisories.rs::import_requires_admin_and_audits` | 시험 |
| 요약은 키 유무와 가져온 때와 항목 수를 보인다 | `crates/orbivisor-api/src/advisories.rs::get_advisories`, `crates/orbivisor-api/src/advisories.rs::AdvisoriesSummary` | `crates/orbivisor-api/tests/advisories.rs::import_requires_admin_and_audits`, `crates/orbivisor-api/tests/advisories.rs::no_key_409` | 시험 |
| 노드는 자기에게 있는 구성 요소의 판을 알린다 | `crates/orbivisord/src/components.rs::collect`, `crates/orbivisord/src/components.rs::version_word`, `crates/orbivisord/src/components.rs::COMMAND_TIMEOUT`, `crates/orbivisor-driver/src/qemu.rs::qemu_version` | `crates/orbivisord/src/components.rs::collects_present_tools_and_drops_missing_ones`, `crates/orbivisord/src/components.rs::reads_each_tools_version_line` | 시험 |
| 노드는 켤 때와 하루마다 판을 다시 잰다 | `crates/orbivisord/src/member.rs::start_inner`, `crates/orbivisord/src/components.rs::REFRESH`, `crates/orbivisord/src/member.rs::BRIDGE_REFRESH`, `crates/orbivisord/src/member.rs::start_witness`, `crates/orbivisord/src/components.rs::record` | — | 코드 |
| 판은 바뀌었을 때만 쓰고 다시 등록해도 남는다 | `crates/orbivisord/src/components.rs::record`, `crates/orbivisord/src/bootstrap.rs::register_node` | `crates/orbivisord/src/components.rs::records_only_when_changed_and_survives_registration` | 시험 |
| 노드가 알린 판만 보인다 | `crates/orbivisorctl/src/firmware.rs::node_components_line`, `web/src/nodes/NodeComponentsCard.tsx::NodeComponentsCard`, `web/src/nodes/NodeOverview.tsx` | `crates/orbivisorctl/src/firmware.rs::node_components`, `web/src/nodes/NodeComponentsCard.test.tsx` | 시험 |
| 범위의 조건을 모두 만족할 때만 걸린다 | `crates/orbivisor-types/src/advisory.rs::affects`, `crates/orbivisor-types/src/advisory.rs::parse_range` | `crates/orbivisor-types/src/advisory.rs::range_match` | 시험 |
| 판은 앞의 숫자 셋까지만 견준다 | `crates/orbivisor-types/src/qemu_version.rs::parse`, `crates/orbivisor-types/src/advisory.rs::affects` | `crates/orbivisor-types/src/advisory.rs::range_match` | 시험 |
| 판을 모르는 구성 요소는 대조하지 않는다 | `crates/orbivisor-types/src/advisory.rs::findings`, `crates/orbivisor-types/src/advisory.rs::affects` | `crates/orbivisor-types/src/advisory.rs::findings_per_node`, `crates/orbivisor-types/src/advisory.rs::range_match` | 시험 |
| 대조 결과는 부를 때마다 센다 | `crates/orbivisor-api/src/advisories.rs::get_advisory_findings`, `crates/orbivisor-types/src/advisory.rs::findings` | `crates/orbivisor-api/tests/advisories.rs::findings_per_node`, `crates/orbivisor-types/src/advisory.rs::findings_per_node` | 시험 |
| 대조 결과는 노드 이름과 심각도 차례다 | `crates/orbivisor-types/src/advisory.rs::findings` | `crates/orbivisor-types/src/advisory.rs::findings_per_node`, `crates/orbivisor-api/tests/advisories.rs::findings_per_node` | 시험 |
| 높음 이상에 걸린 노드마다 경보가 한 건이다 | `crates/orbivisor-api/src/alerts/engine.rs::advisory_findings`, `crates/orbivisor-types/src/advisory.rs::high_by_node`, `crates/orbivisor-api/src/alerts/engine.rs::subject_rule`, `crates/orbivisor-types/src/alert.rs::advance` | `crates/orbivisor-api/tests/alerts.rs::alert_once_per_node_for_high`, `crates/orbivisor-types/src/advisory.rs::findings_per_node` | 시험 |
| 걸린 것이 없어지면 경보가 풀린다 | `crates/orbivisor-api/src/alerts/engine.rs::advisory_findings`, `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` | `crates/orbivisor-api/tests/alerts.rs::alert_once_per_node_for_high` | 시험 |
| CLI는 서명 파일의 두 꼴을 받아 가져온다 | `crates/orbivisorctl/src/advisories.rs::signature_hex`, `crates/orbivisorctl/src/advisories.rs::advisories` | `crates/orbivisorctl/src/advisories.rs::reads_raw_or_hex_signatures` | 시험 |
| CLI는 요약과 걸린 줄을 글로 보인다 | `crates/orbivisorctl/src/advisories.rs::summary_lines`, `crates/orbivisorctl/src/advisories.rs::finding_rows`, `crates/orbivisorctl/src/advisories.rs::advisories` | `crates/orbivisorctl/src/advisories.rs::summary_and_rows` | 시험 |
| 웹은 관리자에게만 알려진 취약점을 보인다 | `web/src/security/SecurityPage.tsx::SecurityPage` | — | 코드 |
| 웹은 걸린 노드를 표로 보인다 | `web/src/security/AdvisoriesCard.tsx::AdvisoriesCard` | `web/src/security/AdvisoriesCard.test.tsx` | 시험 |
| 웹은 서명 파일의 꼴을 먼저 본다 | `web/src/security/AdvisoriesCard.tsx::UploadDialog`, `web/src/components/FormDialog.tsx::useFormSubmit`, `web/src/security/AdvisoriesCard.tsx::signatureHex` | `web/src/security/AdvisoriesCard.test.tsx` | 시험 |
| 서명 스크립트는 꼴을 본 뒤에만 서명한다 | `scripts/advisories-sign.sh` | — | 코드 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md`의 143-5(판 알리기, 권고 파일, 대조, 경보)와 "빌더 점검 뒤 정한 것"(가져오기만 하고 저절로 받지 않음, 확인 키의
    두 출처).
  - 계획 `docs/superpowers/plans/2026-12-22-plan143-state-backup-patching.md`의 Task 8(143-5a 구성 요소 판)과 Task 9(143-5b 권고). 보안 검토 뒤 파일을 맨 목록에서 `generated_at`·`items`로 바꾸고, 서명에 앞 글을 붙이고,
    이른 파일을 거절하게 했다(Task 9의 인터페이스 글은 그 앞의 모양이다).
  - 실험실 기록(같은 계획의 "실행 후 기록")은 두 노드에서 시험 키로 가져오기, 대조, 노드마다 한 건인 경보, `advisories_older`, `bad_signature`를 보았다고 적었다. 이 흐름에 실제 장비로 확인하지
    못했다고 적은 것은 없어 `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - 설계 143-5 "대조" — 리더가 권고와 노드 판을 맞춰 `GET /advisories/findings`로 낸다 — 요청을 받은 노드가 자기 저장소로 그때그때 센다. 리더가 세는 것은 경보뿐이다
    (`crates/orbivisor-api/src/advisories.rs::get_advisory_findings`). `docs/guide/patching.md` "알려진 취약점 보기"의 "가져오면 리더가 노드 판과 견준다"는 경보에 대해서는 맞는 말이라 차이로 세지 않았다.
  - 설계 143-5와 계획 Task 9 — 웹에 절차서로 가는 "올리기 방법" 링크 — 링크가 아니라 절차를 적은 말풍선이고 안내서의 경로를 글로 보인다(`web/src/security/AdvisoriesCard.tsx::HowTo`).
  - `docs/guide/patching.md` "알려진 취약점 보기" — 노드 개요의 "구성 요소" 카드 — 화면의 제목은 "구성 요소 판"이다(`web/src/i18n/ko.json`).
- **계약 목록에 없는 오류 코드**: 400 `bad_signature`·`advisories_too_large`·`invalid_advisories`는 코드에 있고 응답으로 나가지만 `contracts/error-codes.tsv`에는 없다. 가져오기가 코드를 `match`로 고른 변수로 넘겨
  추출 도구가 잡지 못한다(`crates/orbivisor-api/src/advisories.rs::import_advisories`). 같은 일을 모은 대장 줄은 `Q-676`이다.
- **시험이 없는 시나리오**(시험은 돌리지 않고 본문만 읽었다):
  - 모든 노드가 기능을 알릴 때만 가져오기와 권고 규칙을 받는다: "읽기는 막지 않는다", "조건 security_advisory가 든 규칙", 위트니스를 포함하는 것. 섞인 판의 시험(`crates/orbivisord/tests/upgrade.rs`)은 일부만 본다:
    앞 판이 이 기능을 모를 때만 단언하고, CI의 기본 앞 판(직전 커밋)은 이미 알아 그 갈래가 돌지 않는다(대장 `Q-1791`). 가져오기의 409는 API 시험이 따로 본다.
  - 설정의 공개 키를 릴리스 키보다 먼저 쓴다: "키의 꼴이 틀리다"의 오류 글(시험은 실패만 본다), 빌드에 박힌 값의 꼴이 틀린 때, 릴리스 키가 박힌 빌드에서 설정이 이기는 것(키가 없는 빌드에서는 어느 쪽을 먼저
    보아도 시험이 통과한다).
  - 서명이 맞는 파일만 저장한다: 다른 키, 앞 글 없는 서명, 꼴이 아닌 서명은 타입의 단위 시험이 오류를 보고, API의 상태와 코드는 코드로만 확인했다. 서명의 대소문자와 앞뒤 빈칸을 가리지 않는 것과,
    권고가 이미 있을 때 틀린 서명을 거절한 뒤 앞 파일이 남는 것도 코드로만이다.
  - 권고 파일의 크기와 항목 수에 한도가 있다: 5001개의 API 상태와 코드, 5000개를 받는 것, "본문이 2 MiB를 넘는다"(API 코드와 `axum`의 기본 본문 한도를 읽어 확인했다), 크기는 서명 앞에
    항목 수는 서명 뒤에 보는 차례(시험의 큰 파일은 모두 바르게 서명했다).
  - 서명이 맞아도 꼴이 틀린 파일은 거절한다: API의 400과 `invalid_advisories`, 오류 글(시험은 오류의 갈래만 본다), "항목의 칸"의 거절(`fixed`와 `summary`가 없어도 되는 것은 타입의 단위 시험이 본다), 범위에서 점이
    없는 판·끝의 쉼표·모르는 연산.
  - 권고 파일은 하나만 두고 통째로 바꾼다: "항목이 없는 새 파일", "두 사람이 함께 가져온다", 가져오기 답의 `key`.
  - 가져오기는 개수와 해시만 감사 기록에 남긴다: 해시의 값(시험은 `sha256=`까지만 본다).
  - 요약은 키 유무와 가져온 때와 항목 수를 보인다: 가져온 뒤 `GET /advisories`의 `imported_at`과 `count`(시험은 가져오기의 답만 본다).
  - 노드는 자기에게 있는 구성 요소의 판을 알린다: "판을 얻는 곳"의 인수와 설정한 swtpm을 부르는 것(시험의 가짜 명령은 인수를 보지 않고 QEMU 판은 글로 넘긴다).
  - 노드가 알린 판만 보인다: `--output json`이면 줄이 없는 것, CLI 줄이 표준 오류로 나오는 것.
  - 범위의 조건을 모두 만족할 때만 걸린다: `>` 조건.
  - 판을 모르는 구성 요소는 대조하지 않는다: "알리지 않은 구성 요소", 글 뒤에 판이 붙은 꼴(`qemu-9.2.0`). 점이 없는 판(`9`)은 `crates/orbivisor-types/src/qemu_version.rs::qemu_version_parse_ignores_tails`가 읽는 함수만 본다.
  - 대조 결과는 부를 때마다 센다: "꺼진 노드", 가져온 뒤 노드의 판이 바뀌면 다음 부르기에 드러나는 것, API 답의 `node`·`component`·`summary`.
  - 대조 결과는 노드 이름과 심각도 차례다: 노드 이름 순과 id 순(시험에서는 걸린 노드가 하나다).
  - 높음 이상에 걸린 노드마다 경보가 한 건이다: "중간 이하만 걸린다"의 경보 쪽(`high_by_node`의 단위 시험은 중간을 빼는 것까지 본다), "꺼졌거나 유지보수인 노드", "울리는 동안 더 걸린다", 위트니스를 빼는 것.
  - 걸린 것이 없어지면 경보가 풀린다: "새 권고 파일이 그 권고를 뺐다", "저장소에서 권고를 읽지 못한다".
  - CLI는 서명 파일의 두 꼴을 받아 가져온다: "서명 파일이 아니다"의 오류 글과 요청을 보내지 않는 것(시험은 읽는 함수의 실패만 본다).
  - CLI는 요약과 걸린 줄을 글로 보인다: 날짜의 꼴, 표의 머리, "가져온 적 없이 대조를 본다", "걸린 줄이 없다", "JSON으로 본다".
  - 웹은 걸린 노드를 표로 보인다: "걸린 노드가 없다", 고친 판이 없는 줄, 60초마다 다시 읽는 것.
  - 웹은 서명 파일의 꼴을 먼저 본다: 틀린 서명 파일을 골랐을 때 화면이 오류를 보이고 보내지 않는 것(시험은 읽는 함수만 본다), 올린 뒤 다시 읽는 것, "파일을 다 고르지 않았다", "서버가 거절한다".
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**:
  - 노드는 켤 때와 하루마다 판을 다시 잰다: `crates/orbivisord/src/components.rs::records_only_when_changed_and_survives_registration`이 노드 기록이 없으면 쓰지 않았다고 알리는 것까지 본다. 다시 재는 때는 보지 않는다.
  - 서명 스크립트는 꼴을 본 뒤에만 서명한다: `crates/orbivisor-types/src/advisory.rs::verify_sign_script_output`이 스크립트로 만들었다고 적은 고정 서명 하나가 맞는 것을 본다. 스크립트를 부르지 않고 거절도 보지 않는다.
- **다루지 않는 것**:
  - 경보의 평가 주기, 지속 시간과 풀림의 기다림(60초), 되풀이 간격, 무음, 노드가 클러스터에서 빠졌을 때의 풀림 알림, `GET /alerts`의 칸 — `alerts`. 걸린 권고의 목록은 보낸 알림의 글에만 있고 활성 경보의 칸에는
    없으므로, 알림 대상이 없는 규칙이면 `GET /advisories/findings`에서 본다.
  - 규칙의 공통 칸, 조건 트리, 규칙 저장의 나머지 거절 — `alert-rules`. 알림 보내기 — `notification-targets`
  - 기본 규칙 `default-security-advisory`를 까는 것과 깔리지 않는 때 — `alert-defaults`
  - 노드 하나의 패키지 업데이트와 채널 — `node-updates`, 노드를 차례로 올리는 것 — `cluster-upgrade`, 다른 QEMU 판 사이의 이동 — `live-migration`
  - 기능 표시로 섞인 판을 가리는 것과 데이터 형식 번호 — `version-compat`. 권고 리소스가 상태 백업에 함께 드는 것과 되살리기 — `state-backup`, `cluster-restore`
  - 노드 기록의 나머지 칸, 등록, 노드 읽기 권한(구성 요소 판은 노드를 읽을 수 있으면 보인다) — `nodes`
  - 보안 점검의 점수와 항목 — `security-baseline`. 권고는 점수에 들지 않는다.
  - 같은 릴리스 키로 서명하는 게스트 도구 ISO와 그 확인 — `guest-tools`, `guest-agent-update`
  - 권고는 설정 이력에 남지 않고(`config-history`), 실시간 구독의 종류에도 없다(`watch-stream`).
  - 의존성의 취약점을 보는 개발 쪽 검사(`cargo deny`, `pnpm audit`)는 제품의 동작이 아니라 다루지 않는다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 대조 결과를 읽지 못해도 웹이 걸린 노드가 없다고 한다. 지금 동작 — 요약을 읽었고 가져온 권고가 있으면, `GET /advisories/findings`가 실패했거나 아직 답하지 않았을 때 줄을 빈 목록으로 보아 "권고에 걸린 노드가
    없습니다."를 보인다(한 번 읽은 뒤의 실패는 앞 결과가 남는다). 요약을 읽지 못한 때에도 오류를 보이지 않는다. 의심하는 까닭 — 못 본 것과 걸린 것이 없는 것이 같은 글이고, 같은 화면의 점검 표와 설정의 상태 백업
    칸은 읽기 오류를 따로 보인다. 요구사항은 읽은 결과가 비었을 때만 그 글을 정한다. 앵커 — `web/src/security/AdvisoriesCard.tsx::AdvisoriesCard`.
  - 결함 의심: 판을 한 번 읽지 못하면 앞서 알린 판이 지워져 울리던 경보가 풀린다. 지금 동작 — 다시 잴 때 명령이 실패하거나 5초를 넘기면 그 구성 요소의 키를 뺀 목록으로 `components`를 통째로 바꾸고 잰 것으로 친다.
    그러면 그 구성 요소는 대조에서 빠지고, 그 노드에 다른 높음 이상 권고가 걸려 있지 않으면 다음 재기(하루 뒤나 데몬을 다시 켤 때)까지 `security_advisory`가 풀린 채다. 의심하는 까닭 — 고친 것이 아닌데 풀리고, 같은 노드 상태의 브리지 목록은 읽지 못하면 앞의 값을 둔다.
    문서와 시험이 정한 것은 없는 명령과 실패한 명령의 키를 잰 결과에서 빼는 것까지이고, 앞서 알린 판을 지우는 것은 정하지 않았다. 요구사항도 그 경우를 정하지 않는다. 앵커 — `crates/orbivisord/src/components.rs::collect`,
    `crates/orbivisord/src/components.rs::record`.
  - 결함 의심: 이 칸을 모르는 판의 리더가 노드 상태를 다시 쓰면 구성 요소 판이 사라지고 하루까지 되살지 않을 수 있다. 지금 동작 — 1분마다 도는 회차는 사라진 기능 표시와 클러스터 링크만 되살리고, 구성 요소 판은 마지막으로 잰
    때만 본다. 의심하는 까닭 — 되살리는 함수의 주석이 바로 그 까닭(옛 리더가 모르는 칸을 뺀다)을 적었다. 계획 143 앞 판의 `NodeStatus`(저장소 이력의 코드)에는 이 칸이 없고 모르는 칸을 거절하지도
    않아, 그 판의 리더가 온라인 여부 등을 고쳐 쓰면 칸이 빠진다. 노드가 판을 잰 뒤에 그런 쓰기가 있어야 생긴다. 대장
    `Q-596`(`data_format`)과 뿌리가 같다. 앵커 — `crates/orbivisord/src/bootstrap.rs::refresh_features`, `crates/orbivisord/src/components.rs::REFRESH`.
  - 결함 의심: 범위에서 판 뒤에 남은 글을 거절하지 않아 조건이 조용히 빠진다. 지금 동작 — 범위는 쉼표로만 나누고 조각마다 맨 앞의 판만 읽는다. 쉼표를 빠뜨린 `<9.2.3 >=9.0.0`은 `<9.2.3`이 되어 걸리지 않은 노드까지 걸리고,
    두 범위를 `<9.2.3 || >=10.0.0,<10.0.2`로 이으면 `<9.2.3`과 `<10.0.2`를 모두 만족하는 범위가 되어 10.0.1인 노드를 놓친다. 배포판 꼬리(`<9.2.3-5.el10`)도 말없이 버린다. 의심하는 까닭 — 읽지 못하는 범위는 파일
    전체를 거절하는 규칙인데 이 꼴은 지나간다. 서명한 쪽의 실수가 있어야 생긴다. 앵커 — `crates/orbivisor-types/src/advisory.rs::parse_range`, `crates/orbivisor-types/src/qemu_version.rs::parse`.
  - 결함 의심: 서명 스크립트가 가져오기에서 거절될 파일에도 서명한다. 지금 동작 — 시간대가 없는 때나 날짜만 있는 `generated_at`, 읽을 수 없는 `affected`, 정하지 않은 칸이 있거나 `id`가 빈칸뿐인 항목은 스크립트를 지나지만 API는 400
    `invalid_advisories`다. 의심하는 까닭 — 스크립트의 주석은 서명하기 전에 꼴을 본다고 하고 때를 RFC 3339라고 적었다. 앵커 — `scripts/advisories-sign.sh`, `crates/orbivisor-types/src/advisory.rs::verify_and_parse`.
  - 의문: QEMU·OVS·OVN·swtpm 꾸러미만 올리고 데몬을 다시 켜지 않은 노드는 다음 재기(24시간 안)까지 앞 판으로 대조되어, 고친 노드의 경보가 계속 울린다. 판을 다시 재는 때는 데몬이 켜질 때와 하루마다뿐이고, 안내서의 "QEMU
    올리기"(비우기 → 패키지 → 유지보수 풀기)에는 데몬을 다시 켜는 일이 없다. 클러스터 업그레이드는 노드마다 데몬이나 노드를 다시 켜므로 해당하지 않는다. 앵커 — `crates/orbivisord/src/member.rs::start_inner`,
    `crates/orbivisord/src/components.rs::REFRESH`.
  - 의문: 풀림이 실제로 도는 판을 뜻하지 않는다. `qemu`·`ovs`·`ovn`·`swtpm`은 디스크의 바이너리에 물은 판이라(커널과 `orbivisord`·`redb`는 도는 판이다), 꾸러미를 올리면 옛 QEMU로 도는 VM이나 다시 시작하지 않은 서비스가 있어도 다음 재기에
    대조와 경보에서 빠진다. 안내서의 첫 표는 QEMU와 swtpm은 VM을 다시 켜거나 옮길 때, OVN·OVS는 서비스를 다시 시작할 때 새 판이 든다고 적었지만 그 전에 경보가 풀린다는 말은 없다. 앵커 —
    `crates/orbivisord/src/components.rs::collect`.
  - 의문: 권고 파일을 만든 때가 요약과 대조에 보이지 않는다(더 이른 파일을 거절하는 409의 글에만 나온다). 요약·대조·CLI·웹은 가져온 때만 보이고, 가져온 적이 없는 클러스터는 바르게 서명한 파일이면 아무리 오래된 것도 받으므로, 오래된 권고도 오늘 가져왔으면 새것처럼 보인다. 앵커 —
    `crates/orbivisor-api/src/advisories.rs::AdvisoriesSummary`, `crates/orbivisor-api/src/advisories.rs::AdvisoryFindings`.
  - 의문: 새 파일을 `generated_at`만으로 가린다. 지금보다 뒤인지 보지 않아 먼 앞날의 때로 서명한 파일이 한 번 들어가면 그보다 이른 새 권고가 모두 409 `advisories_older`이고, 저장된 권고를 지우는 API도 없다. 시험 키로 받은 파일의
    때가 더 뒤이면 릴리스 키로 바꾼 뒤에도 같다. 같은 초에 만든 두 파일은 내용이 달라도 어느 쪽으로든 바뀐다. 앵커 — `crates/orbivisor-api/src/advisories.rs::import_advisories`.
  - 의문: 확인 키가 노드마다 따로고 저장한 서명은 다시 보지 않는다. 한 노드의 설정에 다른 공개 키가 있으면 그 노드가 받은 가져오기는 그 키의 서명으로 통과하고 결과는 클러스터 전체에 쓰인다. 함께 저장한 `signature`를 읽는 곳이
    없고, 상태 백업에서 되살린 권고도 확인 없이 쓰이며 이른 파일을 막는 기준도 백업한 때로 돌아간다. 노드의 설정 파일을 고칠 수 있어야 하고 `cluster.admin`도 있어야 한다. 앵커 —
    `crates/orbivisor-api/src/advisories.rs::import_advisories`, `crates/orbivisor-types/src/advisory.rs::AdvisoriesSpec`, `crates/orbivisor-cluster/src/restore.rs::rewrite_objects`.
  - 의문: 저장한 파일을 풀지 못하면 권고가 없는 것과 같다. 저장소 읽기 오류는 경보를 그대로 두지만 `json`을 풀지 못하는 것은 빈 목록이 되어 경보가 풀리고, 대조는 `imported_at`이 있는 빈 답이며, 이른 파일도 막지 않는다. 가져올 때
    확인하므로 판마다 파일의 꼴이 달라졌을 때나 생길 수 있다. 앵커 — `crates/orbivisor-types/src/advisory.rs::AdvisoriesSpec::advisories`, `crates/orbivisor-api/src/alerts/engine.rs::advisory_findings`.
  - 의문: 대조하지 못한 것이 어디에도 보이지 않는다. 판을 모르는 노드는 걸린 것이 없는 노드와 같게 보이고, `component`가 노드가 쓰지 않는 이름(오타, 앞뒤 빈칸)이면 가져오기는 받아 `count`에 세지만 영영 걸리지 않는다. 앵커 —
    `crates/orbivisor-types/src/advisory.rs::findings`, `crates/orbivisor-types/src/advisory.rs::verify_and_parse`.
  - 의문: 배포판이 판 번호를 두고 꾸러미 릴리스 번호만 올려 고치면(`6.12.0-55.el10` → 더 높은 릴리스) 고친 노드도 계속 걸린다. 꼬리를 무시하는 것은 설계와 시험이 정한 것이지만 범위로 그 차이를 적을 길이 없고, 노드가 알리는 QEMU
    판에는 꼬리가 아예 없다. 라이브 마이그레이션의 판 비교는 릴리스 번호도 견준다. 앵커 — `crates/orbivisor-types/src/advisory.rs::affects`, `crates/orbivisor-types/src/qemu_version.rs::release`.
  - 의문: 알림 글에 걸린 권고를 줄 수를 자르지 않고 모두 적는다. 권고는 5000개까지라 글이 길면 받는 쪽의 한도에 걸릴 수 있다. 같은 엔진의 백업 작업과 DR 알림은 5줄까지만 적지만 내장 DHCP 알림은 자르지 않아 정한 규칙은 보이지
    않는다. 받는 쪽의 한도는 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::advisory_findings`.
  - 의문: 웹의 요약은 화면을 열 때와 올린 뒤에만 읽는다(네트워크가 끊겼다 이어질 때는 라이브러리의 기본값을 따르며 확인하지 않았다). 대조 결과만 60초마다 다시 읽으므로, 열어 둔 화면에서는 다른 관리자가 새 파일을 가져와도 칸의 때와 개수가 앞 파일의 것이고, 가져온 적이 없던 클러스터면 표도 나오지 않는다. 앵커 —
    `web/src/security/AdvisoriesCard.tsx::AdvisoriesCard`, `web/src/api/queryClient.ts::createQueryClient`.
  - 의문: 릴리스 키를 박거나 권고 파일을 만드는 단계를 저장소에서 찾지 못했다. 데몬을 빌드하는 CI 동작에 `ORBIVISOR_TOOLS_PUBKEY`가 없어 그 빌드는 설정에 키를 두기 전에는 가져오기가 늘 409 `no_advisory_key`이고, 안내서가 릴리스와 함께
    나온다고 한 `advisories.json`을 싣는 단계도 없다(손으로 부르는 서명 스크립트만 있다). 저장소 밖의 릴리스 과정은 모른다. 대장 `Q-317`과 뿌리가 같다. 앵커 —
    `crates/orbivisor-types/src/advisory.rs::RELEASE_PUBLIC_KEY_HEX`, `.github/actions/build-deb/action.yml`.
  - 이미 대장에 있는 것: 권한 플러그인을 쓰면 루트 권한을 스스로 보지 않는 경로가 로그인만으로 열리는 것 — `Q-777`(`effective-permissions`). 이 스펙의 API 셋도 처리기에서 권한을 보지 않고 경로표에만 기댄다. 내장 규칙에서는 생기지
    않고 제품 코드에 플러그인을 끼우는 곳은 없다. 섞인 동안 리더였던 새 판 프로세스가 `default-security-advisory`를 깔지 않는 때 — `Q-890`(`alert-defaults`). 기본 규칙 표에 이 규칙이 없는 것 — `D-135`.
