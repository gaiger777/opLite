# audit-chain

> 기준 main `79184548` (2026-12-27) · 도메인 access · 계보 계획 127, 151, 171 · 안내서 `docs/guide/access.md#감사-로그`

## Purpose

감사 로그 해시 사슬은 노드가 적는 감사 줄을 앞 줄의 해시로 이어, 나중에 줄을 고치거나 지우거나 끼워 넣은 것을 드러낸다. 노드마다 사슬의 마지막
줄을 클러스터 상태에 닻으로 남겨 노드 하나의 파일만으로는 알 수 없는 어긋남도 견준다. 관리자와 감사자가 API·CLI·웹으로 모든 노드의 사슬을 확인하고, 노드가
스스로 확인해 깨진 것을 찾으면 경보가 울린다. 고치는 것을 막지는 않는다.

## Requirements

### Requirement: 줄마다 순번과 앞 줄의 해시로 사슬을 잇는다

노드는 감사 줄을 쓸 때마다 앞 줄보다 1 큰 `seq`, 앞 줄의 `hash`와 같은 `prev`(사슬의 첫 줄은 빈 문자열), 그 줄의 `hash`를 넣어야 한다(SHALL).

#### Scenario: 이어서 쓴다

- **GIVEN** 마지막 줄의 `seq`가 1이다
- **WHEN** 다음 줄을 쓴다
- **THEN** 새 줄의 `seq`는 2이고 `prev`는 앞 줄의 `hash`와 같다

#### Scenario: 파일이 회전한다

- **GIVEN** `audit.log`에 `seq` 4까지 썼다
- **WHEN** 파일을 `audit.log.1`로 밀고 새 `audit.log`에 다음 줄을 쓴다
- **THEN** 새 파일의 첫 줄은 `seq` 5이고 사슬은 두 파일에 걸쳐 끊기지 않는다

#### Scenario: 줄을 쓰지 못했다

- **WHEN** 파일에 쓰기가 실패한다
- **THEN** 동기화된 머리는 그대로 두고 실패한 줄의 `seq`와 바이트를 보관한다
- **AND** 복구하면 동기화되지 않은 줄을 다시 쓴 뒤 다음 순번으로 잇는다

#### Scenario: 판이 섞여 있다

- **GIVEN** 클러스터에 `audit-chain`을 알리지 않은 노드가 있다
- **WHEN** 새 판 노드가 감사 줄을 쓴다
- **THEN** 다른 노드와 상관없이 `seq`·`prev`·`hash`를 넣는다

### Requirement: 해시는 쓴 바이트 그대로를 덮는다

노드와 CLI는 `hash`를 그 칸 없이 쓴 줄 바이트의 SHA-256(소문자 16진 64자)으로 보고, 확인할 때 줄을 다시 직렬화하지 않고 줄 끝의 `hash` 칸만 떼어 견줘야 한다(SHALL).

#### Scenario: 온전한 줄

- **WHEN** `seq` 7로 쓴 줄을 확인한다
- **THEN** 줄 끝의 `hash`를 뺀 바이트로 센 값이 적힌 `hash`와 같아 온전한 줄이다

#### Scenario: 더 새 판이 모르는 칸을 더했다

- **GIVEN** 이 판이 모르는 칸이 든 줄이 규칙대로 해시되어 있다
- **WHEN** 이 판이 확인한다
- **THEN** 문제가 없다

### Requirement: 다시 켜면 마지막 줄에서 잇고 이을 줄이 없으면 새 사슬을 연다

노드는 감사 로그를 열 때 비어 있지 않은 가장 새 파일의 마지막 줄이 사슬 줄이면 그 `seq`와 `hash`를 이어받고, 줄이 없거나 사슬 줄이 아니면 서명할 때는 `audit.signing-key`, 서명하지 않을 때는 `audit.chain-started`를 `seq` 1, 빈 `prev`로 써서 새 사슬을 열어야 한다(SHALL).

#### Scenario: 다시 켠다

- **GIVEN** 마지막 줄의 `seq`가 3이고 키 알림과 시계 유예를 새로 남길 일이 없다
- **WHEN** 데몬을 다시 켜고 줄을 하나 쓴다
- **THEN** 그 줄의 `seq`는 4이고 `audit.chain-started`는 다시 쓰지 않는다

#### Scenario: 빈 로그

- **WHEN** 서명을 쓰지 않는 노드가 빈 로그를 처음 연다
- **THEN** 첫 줄의 `action`은 `audit.chain-started`, `detail`은 `new audit chain (empty log)`다

#### Scenario: 해시가 없던 판의 로그

- **GIVEN** 서명을 쓰지 않는 노드의 `audit.log`에 해시 없는 줄이 둘 있다
- **WHEN** 이 판이 연다
- **THEN** 셋째 줄로 `audit.chain-started`를 쓰고 `detail`은 `new audit chain after entries without a hash`다

#### Scenario: 회전한 파일 자리에 링크가 있다

- **GIVEN** `audit.log.1`이 심볼릭 링크이고 다른 로그 파일은 없다
- **WHEN** 데몬이 감사 로그를 연다
- **THEN** 켜기는 막히지 않고, 링크 너머의 줄을 잇지 않고 `seq` 1로 새 사슬을 연다

#### Scenario: 마지막 줄을 읽을 수 없다

- **GIVEN** `audit.log`가 사슬 줄 뒤에 줄바꿈으로 끝난 JSON이 아닌 줄로 끝난다
- **WHEN** 데몬이 감사 로그를 연다
- **THEN** 해시 없는 줄과 같이 `detail`이 `new audit chain after entries without a hash`인 항목으로 새 사슬을 연다
- **AND** 확인은 그 줄을 `unparsable`, 새 사슬의 첫 줄을 `restarted`로 알린다

#### Scenario: 마지막 줄의 내용이 해시와 다르다

- **GIVEN** 마지막 줄이 사슬 줄이지만 내용이 적힌 `hash`와 맞지 않는다
- **WHEN** 데몬이 감사 로그를 연다
- **THEN** 적힌 `seq`와 `hash`에서 그대로 잇고, 그 줄은 확인이 `modified`로 알린다

### Requirement: 다 쓰지 못한 줄은 사슬에 남기지 않는다

노드는 감사 로그를 열 때 `audit.log` 끝에 줄바꿈 없이 끝난 조각이 있으면 잘라 내고 그 앞 온전한 줄에서 이어가거나 남은 줄이 없으면 새 사슬을 열어야 한다(SHALL).

#### Scenario: 쓰는 중에 전원이 나갔다

- **GIVEN** 서명과 시계 유예 표시를 더하지 않는 시험에서 `audit.log`가 온전한 두 줄과 줄바꿈 없는 조각으로 끝난다
- **WHEN** 데몬을 다시 켜고 줄을 하나 쓴 뒤 확인한다
- **THEN** 문제가 없고 사슬 줄은 3개다

#### Scenario: 조각만 있다

- **GIVEN** 서명을 쓰지 않는 노드의 `audit.log`에 줄바꿈 없는 조각 하나뿐이고 회전한 파일은 없다
- **WHEN** 데몬이 연다
- **THEN** 조각을 지우고 `audit.chain-started`로 시작한다

### Requirement: 로그 파일은 오래된 것부터 읽고 쓰는 중인 끝 조각은 건너뛴다

노드와 CLI는 디렉터리를 확인할 때 `audit.log.N`을 N이 큰 것부터, `audit.log`를 마지막으로 읽고, 마지막 파일의 줄바꿈 없는 끝 조각은 문제로 치지 않아야 한다(SHALL).

#### Scenario: 회전 번호가 두 자리다

- **GIVEN** `audit.log.10`, `audit.log.2`, `audit.log.1`, `audit.log`와 `other.txt`가 있다
- **WHEN** 디렉터리를 확인한다
- **THEN** 앞의 네 파일을 그 차례로 읽고 `other.txt`는 읽지 않는다
- **AND** `audit.log.3.gz`처럼 번호 뒤에 다른 글자가 붙은 파일도 알리지 않고 읽지 않는다

#### Scenario: 쓰는 중인 줄

- **GIVEN** `audit.log`가 줄바꿈 없는 조각으로 끝난다
- **WHEN** 확인한다
- **THEN** 그 조각은 문제가 아니다

#### Scenario: 오래된 파일의 조각

- **GIVEN** `audit.log.1`이 사슬 줄 뒤에 줄바꿈 없는 조각으로 끝난다
- **WHEN** 확인한다
- **THEN** 그 줄은 종류 `unparsable`인 문제다

### Requirement: 사슬 안에서 어긋난 줄을 종류로 가른다

노드와 CLI는 사슬이 시작된 뒤의 어긋남을 `modified`, `missing`, `reordered`, `inserted`, `unparsable`, `restarted` 가운데 하나의 `kind`로 가르고 파일 이름, 줄 번호, 설명과
함께 `problems`에 담아야 한다(SHALL).

#### Scenario: 줄의 내용이 바뀌었다

- **WHEN** `audit.log`의 둘째 줄(`seq` 2)의 사용자가 쓴 뒤에 바뀌어 있다
- **THEN** `kind`는 `modified`, `file`은 `audit.log`, `line`은 2, `seq`는 2이고 `message`는 `entry 2 does not match its hash`다
#### Scenario: 앞 줄과 이어지지 않는다

- **WHEN** `seq` 3인 줄이 자기 해시와는 맞지만 `prev`가 `seq` 2인 앞 줄의 `hash`와 다르다
- **THEN** `kind`는 `modified`이고 `message`는 `entry 3 does not link to entry 2`다

#### Scenario: 줄이 빠졌다

- **WHEN** `seq` 2 다음 줄이 `seq` 5다
- **THEN** `kind`는 `missing`이고 `message`는 `2 entries missing between entry 2 and entry 5`다

#### Scenario: 순번이 거꾸로 간다

- **WHEN** 앞 줄과 같거나 작은 `seq`의 줄이 나온다
- **THEN** `kind`는 `reordered`다

#### Scenario: 해시 없는 줄과 읽을 수 없는 줄

- **WHEN** 사슬 줄 사이에 해시 없는 JSON 줄 하나와 JSON이 아닌 줄 하나가 있다
- **THEN** 앞의 것은 `inserted`, 뒤의 것은 `unparsable`이고 둘을 뺀 앞뒤 줄은 이어진 것으로 본다

#### Scenario: 중간에서 새 사슬이 시작된다

- **WHEN** 사슬 줄 뒤에 `prev`가 빈 사슬 줄이 나온다
- **THEN** `kind`는 `restarted`다

#### Scenario: 해시를 쓰지 않는 옛 판으로 내렸다가 다시 올렸다

- **GIVEN** 사슬 줄 뒤에 옛 판이 쓴 해시 없는 줄이 있다
- **WHEN** 이 판이 다시 열어 새 사슬을 시작한 뒤 확인한다
- **THEN** 옛 판의 줄마다 `inserted`, 새 사슬의 첫 줄은 `restarted`로 나온다
- **AND** 닻이 남아 있으면 새 사슬의 `seq`가 닻에 닿기 전에는 `truncated`도 함께 나온다

#### Scenario: 시각이 거꾸로 간다

- **GIVEN** 노드의 시계가 뒤로 맞춰져 뒤의 줄이 앞의 줄보다 이른 시각이다
- **WHEN** 확인한다
- **THEN** `seq`·`prev`·`hash`만 보므로 문제가 아니다

### Requirement: 닻보다 짧거나 닻과 다른 로그는 문제다

노드는 닻과 견주어 로그의 마지막 `seq`가 닻보다 작으면 `truncated`, 닻의 `seq`가 로그 범위 안인데 그 줄의 해시가 닻과 다르면 `anchor_mismatch`, 닻의 줄이 아직 가장 새 파일에
있는데 로그의 첫 `seq`가 닻의 `oldest_seq`보다 크고 삭제 표시가 그 앞까지 덮지 않으면 `missing`으로 알려야 한다(SHALL).

#### Scenario: 로그가 닻보다 짧다

- **GIVEN** 닻의 `seq`가 5다
- **WHEN** `seq` 3에서 끝나는 로그를 확인한다
- **THEN** `kind`는 `truncated`, `message`는 `the log ends at entry 3 but entry 5 was anchored`이고 `file`과 `line`은 없다

#### Scenario: 사슬 줄이 하나도 없다

- **GIVEN** 닻이 있다
- **WHEN** 사슬 줄이 없는 로그를 확인한다
- **THEN** `kind`는 `truncated`다

#### Scenario: 같은 순번의 줄이 닻과 다르다

- **GIVEN** 닻이 `seq` 5와 그 줄의 해시를 담는다
- **WHEN** `seq` 5의 해시가 닻과 다르지만 안에서는 이어진 로그를 확인한다
- **THEN** `kind`는 `anchor_mismatch`다

#### Scenario: 회전하지 않았는데 앞이 없다

- **GIVEN** 닻의 `seq`가 8, `oldest_seq`가 1이고 닻의 줄이 `audit.log`에 있다
- **WHEN** 로그가 `seq` 4에서 시작한다
- **THEN** `kind`는 `missing`이고 `message`는 `entries 1 to 3 were removed from the start of the log`다

#### Scenario: 닻보다 뒤의 줄이 없다

- **GIVEN** 닻의 `seq`가 5이고, 노드가 `seq` 7까지 쓴 뒤 닻을 더 남기지 못하고 끝났다
- **WHEN** `seq` 6에서 끝나는 로그를 확인한다
- **THEN** 닻과는 맞으므로 문제로 나오지 않는다

### Requirement: 회전으로 지워진 앞과 사슬 전의 옛 줄은 문제가 아니다

노드와 CLI는 로그가 사슬의 중간에서 시작하는 것만으로는 문제로 치지 않고 `starts_after_rotation`을 참으로 알리며, 사슬이 시작되기 전의 해시 없는 줄(읽을 수 없는 줄 포함)은
`unchained`로 세기만 해야 한다(SHALL).

#### Scenario: 오래된 파일이 회전으로 지워졌다

- **GIVEN** 닻의 `seq`가 5, `oldest_seq`가 1이고 닻의 줄은 이제 `audit.log.1`에 있다
- **WHEN** 로그가 `seq` 4에서 시작한다
- **THEN** 문제가 없고 `starts_after_rotation`은 참, `first_seq`는 4다
- **AND** 닻의 줄이 가장 새 파일에 없으면 앞이 없는 까닭은 가리지 않는다

#### Scenario: 닻의 줄까지 지워졌다

- **GIVEN** 닻의 `seq`가 1이다
- **WHEN** 로그가 `seq` 3에서 시작한다
- **THEN** 닻과 견줄 수 없지만 문제가 아니다

#### Scenario: 업그레이드 전의 줄이 앞에 있다

- **WHEN** 해시 없는 줄 둘과 읽을 수 없는 줄 하나 뒤에 `prev`가 빈 사슬 줄 여섯이 이어진다
- **THEN** 문제가 없고 `unchained`는 3, `entries`는 6이다

#### Scenario: 옛 줄 뒤가 사슬의 중간이다

- **WHEN** 해시 없는 줄 바로 뒤에 `prev`가 비지 않은 사슬 줄이 온다
- **THEN** 회전으로 보지 않고 `kind`가 `missing`인 문제로 알린다

### Requirement: 보통 파일이 아닌 것과 너무 긴 줄은 읽지 않고 문제로 알린다

노드와 CLI는 로그 파일 자리에 있는 심볼릭 링크 같은 보통 파일이 아닌 것을 따라가지 않고 `not_a_file`로, 사슬이 시작된 뒤의 1 MiB를 넘는 줄은 건너뛰고 `unparsable`로
알려야 한다(SHALL).

#### Scenario: 회전한 파일이 링크다

- **GIVEN** `audit.log`에 사슬 줄 둘이 있고 `audit.log.1`은 다른 파일을 가리키는 심볼릭 링크다
- **WHEN** 디렉터리를 확인한다
- **THEN** 문제는 `file`이 `audit.log.1`, `kind`가 `not_a_file`인 하나이고 `entries`는 2다

#### Scenario: 너무 긴 줄

- **GIVEN** 사슬 줄 셋 사이에 1 MiB를 넘는 줄이 하나 있다
- **WHEN** 확인한다
- **THEN** 그 줄만 `unparsable`이고 나머지 셋은 이어진 것으로 본다

#### Scenario: 사슬 앞의 너무 긴 줄

- **WHEN** 사슬 줄이 나오기 전에 1 MiB를 넘는 줄이 있다
- **THEN** 다른 옛 줄처럼 `unchained`로 세기만 한다

### Requirement: 문제는 앞 50개만 담고 전체 수를 센다

노드와 CLI는 찾은 문제를 앞에서부터 50개까지만 `problems`에 담고 모두의 수를 `problem_count`로 알려야 한다(SHALL).

#### Scenario: 문제가 80개다

- **WHEN** 읽을 수 없는 줄 80개가 사슬 뒤에 있다
- **THEN** `problems`는 50개, `problem_count`는 80이고 한 줄 요약은 `and 79 more problems`로 끝난다

### Requirement: 노드는 확인을 하나씩 돌리고 문제가 보이면 한 번 더 읽는다

노드는 자기 로그의 확인을 한 번에 하나만 돌리고, 문제가 보이면 200밀리초 뒤 처음부터 다시 읽어 둘째 결과를 써야 한다(SHALL).

#### Scenario: 읽는 사이에 회전했다

- **GIVEN** 읽는 중에 파일이 회전해 첫 결과에서 줄이 빠져 보인다
- **WHEN** 다시 읽은 결과에는 문제가 없다
- **THEN** 문제가 없는 것으로 답한다

#### Scenario: 확인이 겹친다

- **WHEN** API의 확인이 도는 동안 노드의 자기 확인이나 다른 노드가 부른 확인이 온다
- **THEN** 뒤의 것은 앞의 것이 끝난 뒤에 시작한다

### Requirement: 사슬 확인에는 루트의 감사 읽기 권한이 필요하다

API는 `GET /audit/verify`를 루트의 `audit.read` 또는 `cluster.admin`이 있는 요청에만 답해야 한다(SHALL).

#### Scenario: 감사 읽기 권한이 없다

- **WHEN** 역할이 `operator`나 `viewer`이고 추가 권한이 없는 사용자가 부른다
- **THEN** 403이다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 부른다
- **THEN** 401이다

#### Scenario: 감사자와 루트 grant

- **WHEN** 전역 `auditor` 또는 루트에 `audit.read`가 있는 사용자가 `GET /audit/verify`를 요청한다
- **THEN** 200이다
- **AND** 폴더에만 `audit.read`가 있으면 403이다

### Requirement: 모든 노드의 결과를 노드마다 한 상태로 준다

API는 `GET /audit/verify`에 위트니스가 아닌 모든 멤버의 로그를 그 노드의 닻(있으면)과 견준 결과를 200의 `nodes`에 이름순으로 담고, 노드마다 `state`를 `ok`, `broken`, `unsupported`,
`unreachable`, `disabled` 가운데 하나로 알려야 한다(SHALL).

#### Scenario: 온전한 노드

- **WHEN** `node1`의 로그에 문제가 없다
- **THEN** `state`는 `ok`, `problems`는 빈 배열, `problem_count`는 0이고 `entries`, `first_seq`, `last_seq`가 있다

#### Scenario: 깨진 노드

- **WHEN** 로그의 한 줄이 쓴 뒤에 바뀌어 있다
- **THEN** 답은 그대로 200이고 그 노드의 `state`는 `broken`, `problems[0].kind`는 `modified`다

#### Scenario: 닿지 않는 노드

- **WHEN** 다른 노드가 600초 안에 답하지 않거나, 어느 노드(요청을 받은 노드 포함)가 자기 로그를 읽지 못한다
- **THEN** 그 노드만 `unreachable`이고 `error`에 까닭이 있으며 다른 노드의 결과는 그대로 준다

#### Scenario: 감사 로그를 끈 노드

- **WHEN** 노드의 설정이 `[audit] enabled = false`다
- **THEN** `state`는 `disabled`이고 `entries`는 0이다

#### Scenario: 닻이 아직 없는 노드

- **GIVEN** 막 합류했거나 판이 섞여 있어 노드 상태에 닻이 없다
- **WHEN** 그 노드의 사슬 안에 문제가 없다
- **THEN** 닻 없이 확인해 `state`는 `ok`이고 `anchor` 칸이 없다
- **AND** 끝이 짧아졌거나 사슬 줄이 하나도 없는 것은 문제로 나오지 않는다

### Requirement: 요청으로 한 확인은 노드의 표시와 경보를 바꾸지 않는다

API는 `GET /audit/verify`로 찾은 결과를 답에만 담고, 노드 상태 `audit`의 닻과 `broken`, 감사 항목 `audit.chain-broken`, 경보는 그대로 두어야 한다(SHALL).

#### Scenario: 관리자가 먼저 찾았다

- **GIVEN** 앞의 자기 확인은 통과했고 그 뒤에 `node1`의 한 줄이 바뀌었다
- **WHEN** 관리자가 `GET /audit/verify`를 부른다
- **THEN** 답의 `state`는 `broken`이지만 `audit_chain_broken`은 `node1`의 다음 자기 확인(길면 1시간 뒤)이 깨짐을 적은 뒤에야 참이 된다

#### Scenario: 답은 온전한데 표시가 남아 있다

- **GIVEN** `audit.broken`이 적힌 뒤 문제의 줄과 닻의 줄이 회전으로 밀려났다
- **WHEN** 다음 자기 확인 전에 `GET /audit/verify`를 부른다
- **THEN** `state`는 `ok`인데 `anchor.broken`과 경보는 그대로다
- **AND** CLI의 표와 웹의 창은 `anchor.broken`을 보이지 않는다

### Requirement: 확인을 모르는 노드는 온전하다고 하지 않고 따로 알린다

API는 `audit-chain`을 알리지 않은 다른 노드에는 확인을 묻지 않고, 물었는데 확인을 모른다고 답한 노드와 함께 `state`를 `unsupported`로 알려야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중이다

- **GIVEN** 마지막 노드가 아직 `audit-chain`을 모르는 판이다
- **WHEN** 새 판 노드에서 `GET /audit/verify`를 부른다
- **THEN** 200이고 마지막 노드의 `state`는 `unsupported`다

#### Scenario: 노드 사이 호출을 모른다고 답한다

- **WHEN** 물은 노드가 확인을 구현하지 않았다고 답한다
- **THEN** `unreachable`이 아니라 `unsupported`다

### Requirement: 모든 노드가 기능을 알릴 때 디스크에 내린 마지막 줄을 닻으로 남긴다

노드는 위트니스를 포함한 모든 노드가 `audit-chain`을 알리는 동안 1분마다, 디스크에 내린 마지막 사슬 줄의 `seq`·`hash`와 남은 가장 오래된 사슬 줄의 `oldest_seq`를 클러스터의
노드 상태 `audit`에 바뀌었을 때만 써야 한다(SHALL).

#### Scenario: 닻을 쓴다

- **GIVEN** 노드가 `seq` 5까지 디스크에 내렸다
- **WHEN** 닻을 쓸 때가 된다
- **THEN** 노드 상태 `audit`의 `seq`와 `hash`는 그 줄의 것이고 `oldest_seq`는 1, `checked_at`은 자기 확인을 마친 때다

#### Scenario: 아직 디스크에 내리지 않은 줄

- **GIVEN** 줄을 썼지만 아직 디스크에 내리지 않았다
- **WHEN** 닻을 쓸 때가 된다
- **THEN** 닻은 그 앞의 줄을 가리킨다

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `audit-chain`을 알리지 않은 노드가 있다
- **WHEN** 닻을 쓸 때가 된다
- **THEN** 노드 상태 `audit`은 그대로다

#### Scenario: 노드 상태가 그 사이에 바뀌었다

- **WHEN** 쓰는 사이에 노드 상태가 바뀌어 어긋난다
- **THEN** 다시 읽어 5번까지 쓰고, 그래도 어긋나면 다음 회차에 쓴다

#### Scenario: 클러스터에 쓸 수 없다

- **WHEN** 과반이 없어 노드 상태를 쓰지 못한다
- **THEN** 사슬은 그대로 이어 쓰고, 닻과 깨진 표시는 쓸 수 있게 된 회차에 쓴다

### Requirement: 노드는 켤 때와 1시간마다 자기 로그를 확인해 깨짐을 적는다

노드는 닻을 쓰는 동안 켠 뒤 첫 회차와 그 뒤 1시간마다, 그리고 깨짐을 적지 않았는데 로그가 닻보다 뒤처진 회차에 자기 로그를 지난 닻과 견주어 확인하고, 문제가 있으면 노드 상태
`audit.broken`에 까닭을 적고 감사 항목 `audit.chain-broken`을 남겨야 한다(SHALL).

#### Scenario: 켤 때 깨진 것을 찾는다

- **GIVEN** 닻이 가리키는 줄보다 로그가 짧다
- **WHEN** 노드가 켜져 첫 회차를 돈다
- **THEN** `audit.broken`에 `was anchored`가 든 까닭이 적힌다
- **AND** `action`이 `audit.chain-broken`, `target`이 `nodes`의 그 노드, `detail`이 같은 까닭인 감사 항목이 남는다

#### Scenario: 내용이 바뀐 줄도 깨짐이다

- **WHEN** 닻과는 맞지만 사슬 중간의 줄이 해시와 맞지 않는다
- **THEN** 다음 자기 확인에서 `audit.broken`에 `entry 2 does not match its hash (audit.log:2)` 꼴의 까닭이 적힌다

#### Scenario: 같은 까닭이 이어진다

- **GIVEN** 앞 확인이 깨짐을 적었다
- **WHEN** 다음 확인도 같은 까닭으로 깨져 있다
- **THEN** `checked_at`만 바뀌고 `audit.chain-broken` 항목은 더 남기지 않는다
- **AND** 데몬을 다시 켠 뒤의 첫 확인이 같은 까닭을 찾으면 한 번 더 남긴다

#### Scenario: 까닭의 글이 바뀐다

- **GIVEN** `audit.broken`이 `entry 2 does not match its hash (audit.log:2)`다
- **WHEN** 그 줄이 든 파일이 `audit.log.1`로 밀린 뒤 다시 확인한다
- **THEN** 까닭의 파일 이름이 `audit.log.1:2`로 바뀌고 `audit.chain-broken` 항목이 하나 더 남는다

#### Scenario: 깨진 뒤에 옛 노드가 섞였다

- **GIVEN** `audit.broken`이 적혀 있다
- **WHEN** `audit-chain`을 알리지 않은 노드가 클러스터에 생긴다
- **THEN** 자기 확인도 멈춰 새 깨짐을 찾지 않고, 적힌 표시와 그 경보는 그대로다
- **AND** `GET /audit/verify`는 이 노드를 계속 확인한다

#### Scenario: 이어 하는 자기 확인

- **WHEN** 처음 또는 마지막 전체 확인을 시작하고 24시간이 지난 뒤 자기 확인을 시작한다
- **THEN** 전체 파일을 읽고, 그 사이 확인은 이미 확인한 회전 파일이 앞에서부터 그대로이며 닻이 그보다 뒤이거나 없으면 이어 읽는다
- **AND** 회전 파일이 바뀌면 처음부터 확인한다. API로 요청한 확인도 처음부터 읽는다

#### Scenario: 확인 도중 연결 종료

- **WHEN** 확인 요청이 취소된다
- **THEN** 취소 표시를 받은 파일 읽기를 멈춘다

### Requirement: 자기 로그를 확인하지 못한 것은 깨짐으로 적지 않는다

노드는 자기 확인이 읽기 오류로 끝나면 데몬 로그에 `cannot verify the audit log of this node` 경고만 남기고, `audit.broken`과 감사 항목 `audit.chain-broken`을 새로 만들지 않아야 한다(SHALL).

#### Scenario: 확인이 읽기 오류로 끝난다

- **GIVEN** 데몬을 켠 뒤의 앞 확인은 통과했다
- **WHEN** 다음 자기 확인이 읽기 오류로 끝난다
- **THEN** `audit.broken`은 생기지 않고 `checked_at`은 앞 확인의 때 그대로이며, 닻은 계속 마지막 줄을 따라간다
- **AND** 다시 확인하는 것은 1시간 뒤다

#### Scenario: 앞서 찾은 깨짐이 있다

- **GIVEN** 데몬이 도는 동안의 앞 확인이 깨짐을 적었다
- **WHEN** 다음 자기 확인이 읽기 오류로 끝난다
- **THEN** 적힌 `broken`과 닻의 기준은 그대로다

#### Scenario: 로그가 닻보다 뒤처졌다

- **GIVEN** 켠 뒤 첫 확인이 읽기 오류로 끝났고 로그의 마지막 줄이 닻보다 앞 순번이다
- **WHEN** 다음 정기 회차가 된다
- **THEN** 1시간을 기다리지 않고 다시 확인한다

#### Scenario: 확인이 밀렸다

- **WHEN** `checked_at`이 0이거나 오래됐고 `audit.broken`은 없다
- **THEN** `audit_chain_broken`은 거짓이고, 확인이 밀린 것을 알리는 다른 경보도 없다

#### Scenario: 다시 켠 뒤의 첫 확인

- **WHEN** `broken`과 `checked_at`이 있는 노드가 재시작하고 첫 확인이 읽기 오류로 끝난다
- **THEN** 이전의 깨짐 표시와 확인 시각을 유지한다

### Requirement: 닻의 기준은 뒤로 가지 않고 깨진 동안 바뀌지 않는다

노드는 자기 확인이 진행 중이거나 깨짐이 남아 있거나 로그의 마지막 줄이 닻보다 앞 순번이면 기존 닻의 `seq`·`hash`·`oldest_seq`·`key`를 유지해야 한다(SHALL).

#### Scenario: 짧아진 로그

- **GIVEN** 닻의 `seq`가 5이고 로그는 `seq` 2에서 끝난다
- **WHEN** 자기 확인이 깨짐을 적는다
- **THEN** 닻의 `seq`와 `hash`는 그대로다

#### Scenario: 다음 확인에서도 저절로 풀리지 않는다

- **GIVEN** 앞 확인이 깨짐을 적었고 그 뒤에 새 줄이 쌓였다
- **WHEN** 다시 확인한다
- **THEN** 같은 기준과 견주므로 `broken`이 남고 닻의 `seq`와 `hash`는 그대로다

#### Scenario: 문제의 줄이 회전으로 지워졌다

- **GIVEN** 깨짐이 적혀 있다
- **WHEN** 문제가 된 줄과 닻의 줄이 회전으로 지워져 같은 기준으로 본 확인이 통과한다
- **THEN** `broken`이 없어지고 닻은 다시 마지막 줄을 따라간다
- **AND** 풀렸다는 감사 항목은 남지 않는다

#### Scenario: 감사 디렉터리를 잃었다

- **GIVEN** 닻의 `seq`가 1000이고, 감사 파일이 모두 없어진 뒤 노드가 켜져 `seq` 1부터 새 사슬을 쓴다
- **WHEN** 자기 확인을 되풀이한다
- **THEN** 새 사슬이 `seq` 1000에 닿기 전에는 `truncated`, 닿은 뒤에는 `anchor_mismatch`로 깨진 채다
- **AND** `seq` 1000까지의 새 줄이 회전으로 지워진 뒤의 확인에서 풀리고, 표시를 지우는 API나 CLI는 없다

### Requirement: 닻은 노드를 껐다 켜도 이어진다

노드는 멈출 때 모든 노드가 `audit-chain`을 알리고 있으면 감사 로그를 닫은 뒤의 마지막 줄을 닻으로 한 번 더 쓰되 5초까지만 기다리고, 다시 켜져 자기를 등록할 때 앞의 닻을 지우지 않아야 한다(SHALL).

#### Scenario: 멈춘다

- **WHEN** 데몬을 멈춘다
- **THEN** 남은 감사 줄을 쓰고 로그를 닫은 뒤, 로그를 다시 확인하지 않고 마지막 줄을 닻으로 쓴다
- **AND** 깨짐을 찾은 채였으면 마지막 줄로 바꾸지 않고 지키던 기준을 그대로 둔다

#### Scenario: 멈추는 동안 클러스터에 쓸 수 없다

- **WHEN** 마지막 닻을 5초 안에 쓰지 못한다
- **THEN** 더 기다리지 않고 멈춘다(멈추라고 할 때 돌던 회차는 끝나기를 기다린다)

#### Scenario: 다시 켠다

- **WHEN** 노드가 다시 켜져 노드 상태를 새로 등록한다
- **THEN** 노드 상태 `audit`은 멈추기 전 그대로이고 첫 자기 확인이 그것과 견준다

#### Scenario: 클러스터에서 빠졌다가 다시 합류한다

- **GIVEN** 감사 디렉터리는 그대로 두었다
- **WHEN** 노드가 클러스터에서 빠진 뒤 다시 합류한다
- **THEN** 앞의 닻과 깨진 표시는 노드와 함께 없어지고, 첫 자기 확인은 닻 없이 한다
- **AND** 사슬은 앞 클러스터에서 쓴 마지막 줄에 이어진다

#### Scenario: 클러스터 상태 백업을 되살린다

- **WHEN** 백업을 만든 노드 그대로 되살린다
- **THEN** 닻과 깨진 표시는 백업한 때의 값이고 첫 자기 확인은 그 닻과 견준다
- **AND** 새 기계가 그 노드를 맡는 되살리기면 노드 상태를 비우므로 닻이 없다

### Requirement: 노드의 답은 그 노드의 닻과 깨진 까닭을 담는다

API는 `GET /nodes`와 `GET /nodes/{key}`의 `status.audit`에 그 노드의 `seq`, `hash`, `oldest_seq`, `at`, `checked_at`과 깨졌을 때의 `broken`을 담아야 한다(SHALL).

#### Scenario: 닻을 쓴 노드를 읽는다

- **GIVEN** `node1`의 닻은 `seq` 120, `oldest_seq` 41이다
- **WHEN** `GET /nodes/node1`을 부른다
- **THEN** 200이고 `status.audit`의 `seq`는 120, `oldest_seq`는 41이다

#### Scenario: 깨진 노드

- **WHEN** 노드의 자기 확인이 깨짐을 적었다
- **THEN** `status.audit.broken`에 `entry 2 does not match its hash (audit.log:2)` 같은 까닭이 보인다
- **AND** 까닭에는 문제의 종류를 말하는 글과 순번·파일 이름·줄 번호·해시의 앞부분만 있고 감사 줄의 사용자·주소·동작은 없다

#### Scenario: 닻이 없는 노드

- **WHEN** 위트니스이거나 아직 닻을 쓴 적이 없는 노드를 읽는다
- **THEN** `status`에 `audit` 칸이 없다

#### Scenario: 모든 노드가 감사 강화를 지원하는 경우

- **WHEN** 모든 노드가 `audit-chain`과 `audit-hardening`을 알리고 노드가 새로 서명한 줄로 닻을 갱신한다
- **THEN** `status.audit.key`에 서명 키 지문이 들어간다
- **AND** 실패 중에는 `failing`, 기간 보존 상태를 집계했으면 `retention`도 들어간다

#### Scenario: 기록을 끈 노드가 처음 상태를 알림

- **WHEN** 위 두 기능을 모두 지원하고 기존 닻 없이 감사 로그를 끈다
- **THEN** `seq=0`, 빈 `hash`, `checked_at=0`과 `failing.reason=disabled`로 상태를 알린다

### Requirement: 깨졌다고 적힌 노드마다 경보를 울린다

리더는 조건이 `audit_chain_broken`인 경보 규칙을 위트니스가 아니고 규칙의 대상에 드는 노드마다 노드 상태 `audit.broken`이 있으면 참으로 판정해야 한다(SHALL).

#### Scenario: 깨진 노드

- **GIVEN** 조건이 `audit_chain_broken`인 규칙이 있다
- **WHEN** `node1`의 노드 상태에 `audit.broken`이 적힌다
- **THEN** 대상이 노드 `node1`인 경보가 참이고 알림 글에 그 까닭과 syslog·SIEM에 보낸 사본과 견주라는 말이 있다

#### Scenario: 깨진 노드가 꺼졌다

- **GIVEN** `node1`에 `audit.broken`이 적혀 있다
- **WHEN** `node1`이 꺼진다
- **THEN** 마지막 확인 결과대로 계속 참이다

#### Scenario: 표시가 없어졌다

- **WHEN** 노드의 다음 확인이 통과해 `broken`이 없어진다
- **THEN** 그 노드의 판정은 거짓이다

#### Scenario: 깨진 노드가 클러스터에서 빠졌다

- **GIVEN** `node1`의 경보가 울리고 있고 규칙은 풀림도 알린다
- **WHEN** `node1`이 클러스터에서 빠진다
- **THEN** `node1`의 경보가 없어지고 풀림 알림의 글은 `The node was removed from the cluster.`다

### Requirement: 경보 조건은 모든 노드가 기능을 알 때만 쓴다

`audit-chain`을 알리지 않은 노드가 있는 동안 API는 `audit_chain_broken`을 쓰는 경보 규칙을 409 `cluster_upgrading`으로 거절하고, 리더는 지속 시간 0초의 `critical` 기본 규칙
`default-audit-chain-broken`을 깔지 않아야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 옛 판 노드가 남아 있다
- **WHEN** 새 노드에 조건이 `audit_chain_broken`인 규칙을 만들어 달라고 한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 조건을 묶음 안에 쓴다

- **GIVEN** 옛 판 노드가 남아 있다
- **WHEN** 여러 조건을 묶은 규칙의 한 조건이 `audit_chain_broken`이다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 모든 노드가 안다

- **GIVEN** 처음부터 모든 노드가 `audit-chain`을 알리는 클러스터다
- **WHEN** 리더가 기본 규칙을 깐다
- **THEN** `default-audit-chain-broken`이 생기고 심각도는 `critical`이다

### Requirement: CLI는 노드마다 결과를 보이고 깨진 노드가 있으면 끝 코드 1이다

CLI `audit verify`는 `GET /audit/verify`의 결과를 노드마다 한 줄의 표와 그 아래 문제 목록으로 보이고, `broken`인 노드가 하나라도 있으면 끝 코드 1로 끝나야 한다(SHALL).

#### Scenario: 깨진 노드가 있다

- **GIVEN** `node1`은 `ok`, `node2`는 `broken`, `node3`은 `unsupported`다
- **WHEN** `orbivisorctl audit verify`를 부른다
- **THEN** 표의 열은 `NODE`, `STATE`, `ENTRIES`, `SEQ`, `ANCHOR`, `PROBLEMS`, `NOTE`이고 `node2:` 아래에 `audit.log:4: missing: …` 줄이 있다
- **AND** `the audit log hash chain is broken on: node2`로 끝나고 끝 코드는 1이다

#### Scenario: 담긴 것보다 문제가 많다

- **WHEN** 노드의 `problem_count`가 `problems`의 수보다 30 많다
- **THEN** 문제 목록 끝에 `… and 30 more`를 보인다

#### Scenario: 확인하지 못한 노드만 있다

- **WHEN** `broken`인 노드는 없고 `unreachable`인 노드가 있다
- **THEN** 표의 `NOTE`에 까닭을 보이고 끝 코드는 0이다
#### Scenario: 정상이지만 앞을 확인하지 못했다

- **WHEN** 노드의 앞 기록이 회전으로 지워졌거나 사슬 앞에 해시 없는 줄이 셋 있다
- **THEN** `NOTE`에 `older entries rotated away`나 `3 entries before the chain`을 보인다

#### Scenario: 조회의 거르기와 함께 준다

- **WHEN** `orbivisorctl audit --user a verify`를 부른다
- **THEN** 서버에 묻지 않고 인자 오류로 끝난다

#### Scenario: JSON으로 본다

- **WHEN** `-o json`으로 부른다
- **THEN** 표 대신 서버의 답을 그대로 내고, 깨진 노드가 있으면 끝 코드는 마찬가지로 1이다

### Requirement: CLI는 서버 없이 복사한 로그를 확인한다

CLI는 `audit verify --path`를 받으면 서버에 묻지 않고 준 파일 하나나 디렉터리의 `audit.log`·`audit.log.N`을 닻 없이 같은 규칙으로 확인해야 한다(SHALL).

#### Scenario: 디렉터리를 준다

- **GIVEN** 디렉터리에 `seq` 1~2가 든 `audit.log.1`과 3~4가 든 `audit.log`가 있다
- **WHEN** `orbivisorctl audit verify --path <디렉터리>`를 부른다
- **THEN** `NODE` 칸이 그 경로인 한 줄이 `ok`이고 `SEQ`는 `1-4`다

#### Scenario: 파일 하나를 준다

- **WHEN** 사슬의 중간부터 든 `audit.log` 하나를 `-o json`으로 확인한다
- **THEN** 노드 하나의 결과를 그대로 내고 `state`는 `ok`, `starts_after_rotation`은 참이다

#### Scenario: 고친 사본

- **WHEN** 사본의 한 줄이 쓴 뒤에 바뀌어 있다
- **THEN** `audit.log:1: modified: entry 3 does not match its hash`를 보이고 끝 코드는 1이다

#### Scenario: 로그가 없는 디렉터리

- **WHEN** `audit.log`도 `audit.log.N`도 없는 디렉터리를 준다
- **THEN** `no audit.log files in …`으로 실패한다

#### Scenario: 링크를 준다

- **WHEN** `--path`가 파일을 가리키는 심볼릭 링크다
- **THEN** 따라가지 않고 `not_a_file`인 문제를 보이며 끝 코드는 1이다
- **AND** 디렉터리를 가리키는 링크는 따라간다

#### Scenario: 읽을 수 없는 파일

- **WHEN** 읽을 권한이 없는 파일을 준다
- **THEN** 결과를 보이지 않고 `cannot read …`로 실패한다

#### Scenario: 사본의 서명 옵션

- **WHEN** `audit verify --path <디렉터리> --ca <인증서> --every-signature`로 서명 없는 사슬을 확인한다
- **THEN** `unsigned`이고 끝 코드는 1이다
- **AND** `--key-fingerprint`는 마지막 키의 지문을 대조한다. 세 옵션은 모두 `--path`를 요구한다

#### Scenario: 외부 신뢰 자료를 주지 않은 사본

- **WHEN** `--path`만 주고 서명된 로그를 확인한다
- **THEN** 알림에 든 키로 서명을 확인하고 `keys`의 `trusted`는 생략한다
- **AND** 특정 노드 id와 옛 CA 목록은 사본 확인에 쓰지 않는다

### Requirement: 웹은 열 때마다 새로 확인하고 확인하지 못한 노드를 온전하다고 하지 않는다

웹 감사 로그 화면의 "무결성 확인" 창은 열 때마다, 그리고 "다시 확인"을 누를 때마다 지난 결과를 쓰지 않고 `GET /audit/verify`를 새로 부르고, 모든 노드가 `ok`일 때만 모두
온전하다고 보여야 한다(SHALL).

#### Scenario: 화면만 열었다

- **WHEN** 관리자가 감사 로그 화면을 열고 "무결성 확인"은 누르지 않는다
- **THEN** 확인을 부르지 않는다

#### Scenario: 깨진 노드가 있다

- **WHEN** `node-b`가 `broken`, `node-c`가 `unsupported`다
- **THEN** 변조가 의심되는 노드로 `node-b`를 들고, 노드마다 상태·기록 수·순번·대조 기준·찾은 문제를 보인다
- **AND** `node-c`에는 기록 수를 보이지 않는다
- **AND** 앞이 회전으로 지워진 노드에는 정상이라는 말을, 해시 없는 옛 줄이 있는 노드에는 그 줄 수를 보인다

#### Scenario: 확인하지 못한 노드가 있다

- **WHEN** `node-a`는 `ok`이고 `node-c`는 `unsupported`다
- **THEN** 확인한 노드는 이상이 없다고 하고 확인하지 못한 노드로 `node-c`를 든다

#### Scenario: 다시 확인

- **WHEN** 결과가 보이는 창에서 "다시 확인"을 누른다
- **THEN** 확인을 한 번 더 부르고 새 결과로 바꾼다

#### Scenario: 닫았다가 다시 연다

- **WHEN** 결과를 본 뒤 창을 닫고 다시 연다
- **THEN** 지난 결과를 보이지 않고 확인을 새로 부른다

#### Scenario: 확인 요청이 실패한다

- **GIVEN** 창에 앞의 결과가 있다
- **WHEN** "다시 확인"의 요청이 실패한다
- **THEN** "확인하지 못했습니다"와 까닭만 보이고 앞의 결과와 요약은 감추며, 실패한 요청을 저절로 다시 보내지 않는다

#### Scenario: 서명 키가 바뀐 노드

- **WHEN** 무결성 확인 결과에 `from_seq` 1과 4인 키가 있다
- **THEN** 웹은 두 지문과 앞 키가 시작한 순번 1을 보여 준다

### Requirement: 파일마다 서명 키를 알리고 서명을 해시에 포함한다

서명하는 노드는 `audit.signing-key`에 인증서를 알리고 `seq`·`prev`를 포함한 줄의 서명 `sig`를 넣은 뒤 그 바이트로 `hash`를 계산해야 한다(SHALL).

#### Scenario: 서명하는 새 사슬

- **WHEN** 빈 로그를 열고 이후 파일을 회전한다
- **THEN** 첫 `audit.chain-started`보다 앞에 `audit.signing-key`가 있고 회전한 새 파일마다 키를 알린다
- **AND** 같은 키와 같은 신뢰 판정이 연속되면 `keys`에는 한 번만 나온다

#### Scenario: 같은 인증서로 다시 켬

- **WHEN** 서명으로 끝난 파일의 마지막 키 알림과 같은 인증서로 다시 켠다
- **THEN** 기존 알림 한 개를 유지한다
- **AND** 인증서가 바뀌거나 서명 없는 줄로 끝나면 키를 다시 알린다

### Requirement: 검증할 서명과 키의 오류를 나누어 알린다

노드와 CLI는 키 알림 자체와 그 키 구간의 마지막 서명을 검사하고 서명 불일치, 키 신뢰 실패, 끝의 서명 누락을 구분해야 한다(SHALL).

#### Scenario: 서명 불일치

- **WHEN** 검사하는 줄의 서명이 본문과 맞지 않거나 키 알림의 인증서로 알림 자체를 검증할 수 없다
- **THEN** `bad_signature`로 보고한다

#### Scenario: 다른 노드의 인증서

- **WHEN** 최종 키의 인증서가 다른 노드용이거나 지정한 마지막 지문과 다르다
- **THEN** `unknown_key`로 보고한다

#### Scenario: 서명 없는 꼬리

- **WHEN** 서명된 3번 다음에 서명 없는 4번으로 끝난다
- **THEN** `unsigned`이고 뒤에 서명한 5번이 이어지면 4번만으로 문제 삼지 않는다
- **AND** 키가 있는 닻을 기준으로 검사하는 사슬에 서명이 하나도 없어도 `unsigned`다

### Requirement: 인증서는 기록 시각과 CA 교체 이력으로 판정한다

노드는 서명 확인 시 줄을 쓴 때의 인증서 유효성을 확인하고 교체 전 CA를 적용할 때는 교체 시점까지의 줄과 보관한 지문으로 한정해야 한다(SHALL).

#### Scenario: 지금은 만료된 인증서

- **WHEN** 기록 시각이 1초이고 인증서가 0~5초에 유효했다
- **THEN** 그 시각의 유효성 검사를 통과한다

#### Scenario: 교체 전 키

- **WHEN** 옛 CA가 발급한 키의 지문이 보관 목록에 있고 해당 줄의 초 단위 시각이 `until` 이하이다
- **THEN** 해당 CA의 인증서 검증도 통과하면 이전 서명을 신뢰한다

#### Scenario: 다른 클러스터에서 옮겨 옴

- **WHEN** 1번의 옛 키는 신뢰하지 않지만 4번부터 마지막까지 신뢰하는 키로 이어졌다
- **THEN** 두 키에 각각 `trusted=false`, `trusted=true`가 보이며 옛 키 하나로 사슬을 깨졌다고 판정하지 않는다

### Requirement: 기간 보존 중 사라진 앞부분에는 삭제 표시가 필요하다

노드와 CLI는 전체 확인에서 양수인 보존 일수와 `since_seq`가 남아 있고 첫 순번이 그보다 늦으면 `audit.expired`의 가장 큰 `to_seq`가 첫 순번 직전까지 닿는지 검사해야 한다(SHALL).

#### Scenario: 삭제 표시가 없는 디렉터리

- **WHEN** `days=365 since_seq=1`이고 남은 첫 순번이 3이다
- **THEN** 삭제 기록이 없으면 `missing`이다
- **AND** `to_seq=2`가 있으면 통과하지만 첫 순번이 4라면 부족하다

#### Scenario: 파일 하나만 떼어 온 경우

- **WHEN** 같은 3번부터의 줄을 파일 하나로 확인한다
- **THEN** 앞의 두 줄이 빠진 것만으로는 `missing`이 되지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 줄마다 순번과 앞 줄의 해시로 사슬을 잇는다 | `crates/orbivisor-types/src/audit_chain.rs::seal_signed` `crates/orbivisor-api/src/audit.rs::Writer::write` `crates/orbivisor-api/src/audit.rs::Writer::rotate` `crates/orbivisor-api/src/audit.rs::Writer::recover` | `crates/orbivisor-api/src/audit.rs::the_chain_resumes_after_a_restart_and_the_head_follows_sync` `crates/orbivisor-api/src/audit.rs::lines_since_the_last_sync_are_rewritten_byte_for_byte` | 시험 |
| 해시는 쓴 바이트 그대로를 덮는다 | `crates/orbivisor-types/src/audit_chain.rs::seal_signed` `crates/orbivisor-types/src/audit_chain.rs::classify` `crates/orbivisor-types/src/audit_chain.rs::sha256_hex` | `crates/orbivisor-types/src/audit_chain.rs::a_sealed_line_parses_back_and_hashes_its_bytes` `crates/orbivisor-types/src/audit_chain.rs::unknown_fields_of_a_newer_writer_still_verify` | 시험 |
| 다시 켜면 마지막 줄에서 잇고 이을 줄이 없으면 새 사슬을 연다 | `crates/orbivisor-api/src/audit.rs::Writer::resume` `crates/orbivisor-api/src/audit.rs::read_tail` | `crates/orbivisor-api/src/audit.rs::the_chain_resumes_after_a_restart_and_the_head_follows_sync` `crates/orbivisor-api/src/audit.rs::a_legacy_log_is_followed_by_a_new_chain` `crates/orbivisor-api/src/audit.rs::a_symlink_in_place_of_a_rotated_file_does_not_stop_opening` | 시험 |
| 다 쓰지 못한 줄은 사슬에 남기지 않는다 | `crates/orbivisor-api/src/audit.rs::Writer::cut_torn_tail` | `crates/orbivisor-api/src/audit.rs::an_unfinished_last_line_is_cut_when_opening` | 시험 |
| 로그 파일은 오래된 것부터 읽고 쓰는 중인 끝 조각은 건너뛴다 | `crates/orbivisor-types/src/audit_chain.rs::log_files` `crates/orbivisor-types/src/audit_chain.rs::log_file_number` `crates/orbivisor-types/src/audit_chain.rs::verify_files` `crates/orbivisor-types/src/audit_chain.rs::for_each_line` | `crates/orbivisor-types/src/audit_chain.rs::files_are_read_oldest_first_and_a_partial_tail_is_skipped` `crates/orbivisor-types/src/audit_chain.rs::only_canonical_file_numbers_count` | 시험 |
| 사슬 안에서 어긋난 줄을 종류로 가른다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::add` `crates/orbivisor-types/src/audit_chain.rs::ChainProblemKind` | `crates/orbivisor-types/src/audit_chain.rs::an_edited_line_is_modified` `crates/orbivisor-types/src/audit_chain.rs::deleted_lines_are_missing` `crates/orbivisor-types/src/audit_chain.rs::swapped_lines_are_reordered` `crates/orbivisor-types/src/audit_chain.rs::an_inserted_line_without_a_hash_and_garbage_are_problems` `crates/orbivisor-types/src/audit_chain.rs::a_new_chain_in_the_middle_is_restarted` | 시험 |
| 닻보다 짧거나 닻과 다른 로그는 문제다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish` `crates/orbivisor-types/src/audit_chain.rs::ChainAnchor` | `crates/orbivisor-types/src/audit_chain.rs::a_shortened_log_is_truncated_against_the_anchor` `crates/orbivisor-types/src/audit_chain.rs::removing_the_start_of_the_log_is_found_against_the_anchor` `crates/orbivisor-api/src/audit.rs::verify_finds_an_edit_and_a_cut_tail` | 시험 |
| 회전으로 지워진 앞과 사슬 전의 옛 줄은 문제가 아니다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::add` `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish` | `crates/orbivisor-types/src/audit_chain.rs::a_rotated_start_is_normal_but_a_start_after_old_lines_is_not` `crates/orbivisor-types/src/audit_chain.rs::removing_the_start_of_the_log_is_found_against_the_anchor` `crates/orbivisor-api/src/audit.rs::the_oldest_entry_follows_rotation_and_a_removed_start_is_found` | 시험 |
| 보통 파일이 아닌 것과 너무 긴 줄은 읽지 않고 문제로 알린다 | `crates/orbivisor-types/src/audit_chain.rs::open_log` `crates/orbivisor-types/src/audit_chain.rs::for_each_line` `crates/orbivisor-types/src/audit_chain.rs::MAX_LINE_BYTES` | `crates/orbivisor-types/src/audit_chain.rs::a_symlink_in_place_of_a_log_file_is_reported_not_followed` `crates/orbivisor-types/src/audit_chain.rs::a_too_long_line_is_unparsable_and_skipped` | 시험 |
| 문제는 앞 50개만 담고 전체 수를 센다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::problem` `crates/orbivisor-types/src/audit_chain.rs::MAX_PROBLEMS` `crates/orbivisor-types/src/audit_chain.rs::ChainReport::summary` | `crates/orbivisor-types/src/audit_chain.rs::problems_are_capped_but_counted` | 시험 |
| 노드는 확인을 하나씩 돌리고 문제가 보이면 한 번 더 읽는다 | `crates/orbivisor-api/src/audit.rs::AuditLog::verify_with` | — | 코드 |
| 사슬 확인에는 루트의 감사 읽기 권한이 필요하다 | `crates/orbivisor-api/src/audit.rs::verify_audit` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/audit.rs::verify_checks_the_hash_chain_of_each_node` `crates/orbivisor-api/tests/permissions.rs::audit_read_works_by_root_grant_only` `crates/orbivisor-api/tests/permissions.rs::auditor_reads_audit_but_not_accounts_or_grants_and_changes_nothing` | 시험 |
| 모든 노드의 결과를 노드마다 한 상태로 준다 | `crates/orbivisor-api/src/audit.rs::verify_audit` `crates/orbivisor-api/src/audit.rs::verify_node` `crates/orbivisor-types/src/audit.rs::AuditVerifyState` `crates/orbivisor-peer/src/server.rs::verify_audit` | `crates/orbivisor-api/tests/audit.rs::verify_checks_the_hash_chain_of_each_node` | 시험 |
| 요청으로 한 확인은 노드의 표시와 경보를 바꾸지 않는다 | `crates/orbivisor-api/src/audit.rs::verify_audit` `crates/orbivisor-api/src/audit.rs::verify_node` `crates/orbivisor-api/src/audit_anchor.rs::sync` `crates/orbivisorctl/src/audit_verify.rs::show` | — | 코드 |
| 확인을 모르는 노드는 온전하다고 하지 않고 따로 알린다 | `crates/orbivisor-api/src/audit.rs::verify_audit` `crates/orbivisor-peer/src/client.rs::verify_audit` `crates/orbivisor-types/src/node.rs::AUDIT_CHAIN` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisor-peer/tests/grpc.rs::audit_logs_are_read_from_a_member` | 시험 |
| 모든 노드가 기능을 알릴 때 디스크에 내린 마지막 줄을 닻으로 남긴다 | `crates/orbivisor-api/src/audit_anchor.rs::sync` `crates/orbivisor-api/src/audit_anchor.rs::write_anchor` `crates/orbivisor-api/src/audit_anchor.rs::AuditAnchorKeeperConfig` `crates/orbivisor-api/src/audit.rs::ChainHead` `crates/orbivisor-types/src/audit_chain.rs::AuditAnchor` | `crates/orbivisor-api/tests/audit.rs::the_anchor_is_written_and_a_broken_chain_is_marked` `crates/orbivisor-api/src/audit.rs::the_chain_resumes_after_a_restart_and_the_head_follows_sync` | 시험 |
| 노드는 켤 때와 1시간마다 자기 로그를 확인해 깨짐을 적는다 | `crates/orbivisor-api/src/audit_anchor.rs::sync` `crates/orbivisor-api/src/audit_anchor.rs::AuditAnchorKeeper` `crates/orbivisor-types/src/audit_chain.rs::ChainReport::summary` `crates/orbivisor-api/src/audit.rs::AuditLog::verify_with` `crates/orbivisor-api/src/audit.rs::verify_dir` `crates/orbivisor-api/src/audit.rs::CancelOnDrop` | `crates/orbivisor-api/tests/audit.rs::the_anchor_is_written_and_a_broken_chain_is_marked` `crates/orbivisor-api/src/audit.rs::a_check_resumes_after_the_verified_files` `crates/orbivisor-api/src/audit.rs::a_cancelled_check_stops_reading` | 시험 |
| 자기 로그를 확인하지 못한 것은 깨짐으로 적지 않는다 | `crates/orbivisor-api/src/audit_anchor.rs::sync` `crates/orbivisor-api/src/audit_anchor.rs::AnchorState` `crates/orbivisor-api/src/alerts/engine.rs::audit_chain_findings` | — | 코드 |
| 닻의 기준은 뒤로 가지 않고 깨진 동안 바뀌지 않는다 | `crates/orbivisor-api/src/audit_anchor.rs::sync` | `crates/orbivisor-api/tests/audit.rs::the_anchor_is_written_and_a_broken_chain_is_marked` | 시험 |
| 닻은 노드를 껐다 켜도 이어진다 | `crates/orbivisor-api/src/audit_anchor.rs::AuditAnchorKeeper::spawn` `crates/orbivisor-api/src/audit_anchor.rs::FINAL_WRITE_TIMEOUT` `crates/orbivisord/src/member.rs::Services::shutdown` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/member.rs::leave` `crates/orbivisord/src/member.rs::remove_cluster_data` `crates/orbivisor-cluster/src/restore.rs::rewrite_objects` | — | 코드 |
| 노드의 답은 그 노드의 닻과 깨진 까닭을 담는다 | `crates/orbivisor-api/src/resources.rs::list_and_get` `crates/orbivisor-api/src/resources.rs::list` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/node.rs::NodeStatus` `crates/orbivisor-types/src/audit_chain.rs::AuditAnchor` `crates/orbivisor-api/src/audit_anchor.rs::sync` | — | 코드 |
| 깨졌다고 적힌 노드마다 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::audit_chain_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-types/src/alert.rs::AlertCondition` | — | 코드 |
| 경보 조건은 모든 노드가 기능을 알 때만 쓴다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_audit_chain` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisor-types/src/alert.rs::audit_chain_condition` `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` | 시험 |
| CLI는 노드마다 결과를 보이고 깨진 노드가 있으면 끝 코드 1이다 | `crates/orbivisorctl/src/audit_verify.rs::verify` `crates/orbivisorctl/src/audit_verify.rs::show` `crates/orbivisorctl/src/audit_verify.rs::broken_exit` `crates/orbivisorctl/src/cli.rs::AuditArgs` | `crates/orbivisorctl/src/audit_verify.rs::the_server_result_is_a_table` `crates/orbivisorctl/src/cli.rs::audit_shows_a_table_and_warnings` | 시험 |
| CLI는 서버 없이 복사한 로그를 확인한다 | `crates/orbivisorctl/src/audit_verify.rs::verify_path` `crates/orbivisorctl/src/cli.rs::AuditCmd` `crates/orbivisorctl/src/cli.rs::AuditCmd` `crates/orbivisorctl/src/cli.rs::run_cli` `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish_signatures` | `crates/orbivisorctl/src/audit_verify.rs::a_copied_log_is_verified_without_a_server` | 시험 |
| 웹은 열 때마다 새로 확인하고 확인하지 못한 노드를 온전하다고 하지 않는다 | `web/src/audit/AuditVerifySheet.tsx::AuditVerifySheet` `web/src/audit/AuditPage.tsx::AuditPage` | `web/src/audit/AuditVerifySheet.test.tsx` | 시험 |
| 파일마다 서명 키를 알리고 서명을 해시에 포함한다 | `crates/orbivisor-api/src/audit.rs::Writer::open` `crates/orbivisor-api/src/audit.rs::Writer::resume` `crates/orbivisor-api/src/audit.rs::Writer::start_file` `crates/orbivisor-types/src/audit_chain.rs::seal_signed` `crates/orbivisor-types/src/audit_sign.rs::LineSigner::sign` | `crates/orbivisor-api/src/audit.rs::each_file_starts_with_a_key_notice` `crates/orbivisor-api/src/audit.rs::the_key_notice_is_not_repeated_on_restart_with_the_same_cert` `crates/orbivisor-api/src/audit.rs::opening_after_unsigned_lines_signs_again` `crates/orbivisor-types/src/audit_chain.rs::old_verifier_accepts_a_signed_line` | 시험 |
| 검증할 서명과 키의 오류를 나누어 알린다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::signed_line` `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::check_pending` `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish_signatures` `crates/orbivisor-api/src/audit.rs::AuditLog::verify_with` | `crates/orbivisor-types/src/audit_chain.rs::an_edited_signed_line_with_a_new_hash_is_bad_signature` `crates/orbivisor-types/src/audit_chain.rs::a_key_notice_with_a_bad_certificate_is_refused` `crates/orbivisor-types/src/audit_chain.rs::a_line_signed_by_another_nodes_key_is_unknown_key` `crates/orbivisor-types/src/audit_chain.rs::unsigned_middle_lines_are_covered_but_an_unsigned_tail_is_unsigned` | 시험 |
| 인증서는 기록 시각과 CA 교체 이력으로 판정한다 | `crates/orbivisor-types/src/audit_chain.rs::Trust::check` `crates/orbivisor-types/src/audit_sign.rs::KeyCert::trusted` `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish_signatures` | `crates/orbivisor-types/src/audit_chain.rs::lines_from_before_a_ca_rotation_need_a_kept_key` `crates/orbivisor-types/src/audit_chain.rs::an_expired_cert_is_fine_for_lines_written_while_valid` `crates/orbivisor-types/src/audit_chain.rs::a_rejoined_node_with_a_new_key_and_ca_has_no_problem_and_an_untrusted_old_key` | 시험 |
| 기간 보존 중 사라진 앞부분에는 삭제 표시가 필요하다 | `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish_retention` `crates/orbivisorctl/src/audit_verify.rs::verify_path` | `crates/orbivisor-types/src/audit_chain.rs::a_removed_file_without_expired_is_missing` | 시험 |

## 확인 메모

- **계보**: 계획 `docs/superpowers/plans/2026-12-18-plan127-compliance-gaps.md`의 127-1이 사슬·닻·확인·경보를 한 번에 더했다. 따로 둔 설계 문서는 없다. 같은 계획의
  "127-1 감사 해시 사슬 검토"가 닻의 `oldest_seq`(H1), 뒤로 가지 않는 닻(M1), 쓰기 실패 때 되돌리기(M2), 링크와 긴 줄의 처리(M3), 멈출 때의 마지막 닻(M5), 확인을 하나씩
  돌리기와 5번까지의 다시 쓰기(L3·L4)를 더했다. 계획 151은 서명·기간 보존 표시·이어 하는 확인을 더했고 계획 171은 교체 전 CA의 신뢰 범위를 한정했다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 감사 로그 절의 "닻" — 닻보다 짧거나 닻의 줄이 다르면 `audit.chain-broken`을 남기고 경보를 낸다 — 자기 확인이 찾은 문제면 종류와 상관없이(내용이 바뀐 줄,
    빠진 줄, 보통 파일이 아닌 것 등) 남긴다.
  - 같은 곳 — 자기 확인은 켤 때와 1시간마다다 — 로그의 마지막 줄이 닻보다 뒤처졌고 깨짐을 적지 않았으면 1시간을 기다리지 않고 다음 회차에 다시 확인한다. 실제로는 켠 뒤 첫 확인이 읽기
    오류로 끝났을 때만 따로 돈다.
  - 같은 곳 — 닻만으로 잡지 못하는 것은 닻 뒤 1분 안의 꼬리다 — 과반이 없거나 `audit-chain`을 모르는 노드가 섞인 동안에는 닻을 쓰지 못하므로 그 구간이 1분보다 길다.
  - 같은 절의 "확인" — 제한은 10분이다 — 다른 노드에만 걸리고 요청을 받은 노드 자신의 확인에는 제한이 없다.
  - 같은 곳 — `--path`에 폴더를 주면 `audit.log*`를 읽는다 — `audit.log`와 `audit.log.<수>`만 읽고, 압축본처럼 다른 꼬리가 붙은 파일은 알리지 않고 건너뛴다.
  - 계획 127-1 — 항목 이름이 `audit.chain_started`, `audit.chain_broken`이다 — 코드는 `audit.chain-started`, `audit.chain-broken`이다(안내서는 맞다).
  - 이미 대장에 있는 것: "무결성 확인"이 있는 화면의 메뉴 자리 `D-665`, 기본 안전 규칙의 표에 빠진 규칙(`default-audit-chain-broken` 포함) `D-135`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 줄마다 순번과 앞 줄의 해시로 사슬을 잇는다: "판이 섞여 있다".
  - 자기 확인의 첫 회차와 24시간 주기, 다시 켤 때 깨짐 표시 유지, 닻의 새 칸을 쓰는 기능 조건, CLI 서명 옵션 조합은 코드로 확인했다.
  - 다시 켜면 마지막 줄에서 잇고 이을 줄이 없으면 새 사슬을 연다: "마지막 줄을 읽을 수 없다", "마지막 줄의 내용이 해시와 다르다".
  - 사슬 안에서 어긋난 줄을 종류로 가른다: "앞 줄과 이어지지 않는다", "해시를 쓰지 않는 옛 판으로 내렸다가 다시 올렸다", "시각이 거꾸로 간다".
  - 닻보다 짧거나 닻과 다른 로그는 문제다: "닻보다 뒤의 줄이 없다"(안내서가 한계로 적었다).
  - 보통 파일이 아닌 것과 너무 긴 줄은 읽지 않고 문제로 알린다: "사슬 앞의 너무 긴 줄".
  - 모든 노드의 결과를 노드마다 한 상태로 준다: "닿지 않는 노드", "감사 로그를 끈 노드", "닻이 아직 없는 노드", 이름순과 위트니스를 빼는 것(시험은 노드 하나의 `ok`와 `broken`만 본다).
  - 확인을 모르는 노드는 온전하다고 하지 않고 따로 알린다: "롤링 업그레이드 중이다"는 앞 판이 `audit-chain`을 모를 때만 도는 단언이다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 늘 도는 시험은 노드 사이 호출의 결과만 본다.
  - 모든 노드가 기능을 알릴 때 디스크에 내린 마지막 줄을 닻으로 남긴다: 1분 간격, "노드 상태가 그 사이에 바뀌었다", "클러스터에 쓸 수 없다". "아직 디스크에 내리지 않은 줄"은 닻이 될 값만 단위 시험이 본다.
  - 노드는 켤 때와 1시간마다 자기 로그를 확인해 깨짐을 적는다: 1시간 간격, 뒤처진 회차의 확인, "내용이 바뀐 줄도 깨짐이다", "같은 까닭이 이어진다", "까닭의 글이 바뀐다", "깨진 뒤에 옛 노드가 섞였다"(시험은
    닻이 그대로인 것만 본다).
  - 닻의 기준은 뒤로 가지 않고 깨진 동안 바뀌지 않는다: "문제의 줄이 회전으로 지워졌다", "감사 디렉터리를 잃었다", `oldest_seq`가 그대로인 것(시험은 `seq`와 `hash`만 견준다).
  - 경보 조건은 모든 노드가 기능을 알 때만 쓴다: "섞인 판"은 앞 판이 `audit-chain`을 모를 때만 도는 단언이다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 함께 든 두 시험은 이 조건의 409를 보지 않는다. "조건을 묶음 안에 쓴다", 지속 시간 0초, `audit-chain`만 모르는 노드가 있을 때 기본 규칙을 깔지 않는 것
    (기본 규칙 시험의 옛 노드는 `alert-safety`만 모른다).
  - CLI는 노드마다 결과를 보이고 깨진 노드가 있으면 끝 코드 1이다: "담긴 것보다 문제가 많다", "확인하지 못한 노드만 있다", "JSON으로 본다".
  - CLI는 서버 없이 복사한 로그를 확인한다: "링크를 준다", "읽을 수 없는 파일".
  - 웹은 열 때마다 새로 확인하고 확인하지 못한 노드를 온전하다고 하지 않는다: "닫았다가 다시 연다", "확인 요청이 실패한다".
- **다루지 않는 것**:
  - 무엇을 어떤 꼴로 적는지, 노드가 스스로 남기는 항목의 꼴, 사용자가 없는 항목의 상한(`audit.chain-broken`도 이 상한에 든다), 잃은 항목의 수를 세는 것 — `audit-recording`
  - 기간 보존, 쓰기 실패 시 거절과 재시도 — `audit-policy`
  - 로그 파일의 자리·권한·크기·회전·개수, 디스크에 내리는 간격, journald로 나가는 `opl_audit` 줄, `GET /audit`, CLI `audit`, 웹 `/audit`의 목록과
    감사 읽기 권한이 없을 때의 안내 — `audit-log`
  - 기본 경보 규칙을 까는 때와 한 번만 까는 표지 — `alert-defaults`, 울림·풀림·무음의 공통 규칙 — `alerts`, 경보 규칙의 만들기와 조건 묶음 — `alert-rules`
  - 409 `cluster_upgrading`의 공통 판정과 기능 알리기 — `version-compat`, `GET /nodes`의 거르기와 `status.audit` 밖의 칸 — `nodes`, 루트 권한의 셈 — `effective-permissions`
  - 클러스터에서 빠지기와 합류 — `cluster-membership`, 상태 백업을 되살리는 절차 — `cluster-restore`, 보안 기준 점검(감사 사슬을 보는 항목은 없다) — `security-baseline`
  - 노드 사이 연결의 인증(멤버가 아닌 노드의 확인 요청은 거절된다) — 가진 capability가 없다(대장 `Q-28`)
- **남은 의문**(`Q-890`은 모의 노드로 재현, 나머지는 코드 대조):
  - 결함 의심(확신 높음): 읽지 못하는 로그 파일이 하나 있으면 그 노드는 깨짐도 경보도 새로 남기지 않는다. 지금 동작 — 파일 하나의 열기·읽기 오류가 확인 전체를 오류로 끝내, 다른 파일에서 찾은 문제까지 버린다. 첫 읽기가
    문제를 찾았어도 다시 읽기가 오류면 같다. `GET /audit/verify`는 `unreachable`이고 자기 확인은 경고 로그뿐이다. 의심하는 까닭 — `Writer::resume`의 주석은 읽지 못하는 파일도 확인이 문제로 알린다고 하고, 보통 파일이
    아닌 것은 실제로 그렇게 알린다. 앵커 —
    `crates/orbivisor-types/src/audit_chain.rs::verify_files`, `crates/orbivisor-api/src/audit.rs::AuditLog::verify`.
  - 결함 의심(확신 중간): 디스크에 내린 사슬 줄이 하나도 없으면 찾은 깨짐을 노드 상태에 적지 않는다. 지금 동작 — 닻은 있는데 로그가 비었고 새 첫 줄도 쓰지 못하면(디스크가 찬 때 등) 확인은 `truncated`를 찾지만, 마지막 줄이
    없어 노드 상태를 쓰기 전에 돌아간다. 줄을 하나라도 디스크에 내릴 때까지 `broken`도 경보도 없다. 로그가 정상으로 써지는 노드는 다음 회차(1분 뒤)에 적힌다. 의심하는 까닭 — 파일 머리 주석은 깨졌으면 `broken`에 까닭을
    적는다고 하고, 지키던 기준은 마지막 줄 없이도 쓸 수 있다. 앵커 — `crates/orbivisor-api/src/audit_anchor.rs::sync`.
  - 결함 의심(확신 높음): 섞인 동안 리더였던 새 판 프로세스는 업그레이드가 끝난 뒤에도 기본 규칙 `default-audit-chain-broken`을 깔지 않는다. 지금 동작 — 리더는 더 깔 것이 없다고 정하면 그 프로세스가 도는 동안 기본 규칙을
    다시 보지 않는데, 그 판정에 드는 기능 15개에 `audit-chain`이 없다. 앞 판이 그 15개는 모두 알고 `audit-chain`은 모르면 섞인 동안 끝난 것으로 정해져, 데몬을 다시 켜거나 섞인 동안 이 판정을 하지 않은 노드가 리더가 될 때까지
    규칙이 없다(`audit.broken`과 감사 항목은 남는다). 의심하는 까닭 — 같은 함수의 주석은 아직 깔 수 없는 규칙이 남았으면 다음에 다시 본다고 하고, 안내서는 업그레이드가 끝나면 새로 더해진 것을 한 번 더한다고 한다. 규칙을 까는
    일의 주인은 `alert-defaults`다. `Q-890`에서 다섯 기능을 늦게 알리자 빠진 일곱 규칙 중 이 규칙도 엔진 재시작 후 추가됐다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::install_defaults`.
  - 결함 의심(확신 높음): `max_files`를 줄이고 다시 켜면 온전한 로그가 깨진 것으로 보인다. 지금 동작 — 파일 수 정책이 확인된 뒤 넘는 옛 파일을 지우지만 닻의 줄은 아직 가장 새 파일에 있어, 회전하지 않았는데 앞이
    없는 것으로 보고 `missing`을 알린다. `audit.chain-broken`과 critical 경보가 나고, 닻의 줄이 가장 새 파일에서 밀려난 뒤의 확인까지 남는다(지울 파일이 있었을 때만). 의심하는 까닭 — 안내서는
    `max_files`를 줄이면 옛 파일을 지운다고만 하고, 보관 한도로 지워진 앞은 정상이라고 한다. 앵커 — `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::finish`,
    `crates/orbivisor-api/src/audit.rs::Writer::trim_files`.
  - 결함 의심(확신 높음): `audit verify --path`에 없는 파일을 주면 `ok`다. 지금 동작 — 없는 파일은 회전으로 지워진 것으로 보고 건너뛰어 줄 0개의 `ok` 한 줄과 끝 코드 0으로 끝난다. 의심하는 까닭 — 로그가 없는
    디렉터리는 `no audit.log files in …`으로 실패한다. 앵커 — `crates/orbivisorctl/src/audit_verify.rs::verify_path`, `crates/orbivisor-types/src/audit_chain.rs::verify_files`.
  - 의문: 사슬 줄이 하나도 없는 사본도 `ok`이고 끝 코드 0이다. 줄 앞에 다른 글이 붙은 syslog 사본을 그대로 주어도 같다. 표의 `ENTRIES`가 0, `SEQ`가 `-`이고 `NOTE`에 `N entries before the chain`이 나오는 것으로만
    알 수 있다. 닻이 아직 없는 노드의 `GET /audit/verify`도 같다. 안내서는 바깥 사본도 확인할 수 있다고만 하고 줄을 다듬어야 한다는 말은 없다. 앵커 — `crates/orbivisor-types/src/audit_chain.rs::ChainVerifier::add`,
    `crates/orbivisorctl/src/audit_verify.rs::show`.
  - 의문: 깨진 표시가 있는 노드의 감사 로그를 끄면 기존 닻에 `failing`만 더하고 깨짐 표시와 경보는 유지한다. 같은 노드의 `GET /audit/verify`는 `disabled`다. API 문서의 `status.audit` 설명은 감사 로그를 끈 노드에는 닻이 없다고 하지만,
    켜져 있을 때 쓴 닻은 남는다. 꺼진 노드도 마지막 결과대로 본다는 판정과 같은 뜻인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/audit_anchor.rs::sync`, `crates/orbivisor-types/src/node.rs::NodeStatus`.
  - 의문: 감사 디렉터리를 잃은 노드의 critical 경보를 끝낼 길이 없다. 새 사슬이 옛 닻의 순번을 넘고 그 줄까지 회전으로 지워지기를 기다리거나 노드를 클러스터에서 뺐다가 다시 넣어야 한다. 같은 기준으로 통과해야 풀린다는 설계의
    결과지만, 디스크를 바꾼 때처럼 까닭을 아는 경우를 안내서가 다루지 않는다. 앵커 — `crates/orbivisor-api/src/audit_anchor.rs::sync`.
  - 새 항목으로 세지 않은 것: `audit.chain-broken`이 사용자 없는 항목의 상한에 걸려 버려질 수 있는 것은 `audit-recording`의 의문(대장 `Q-903`)과 같은 뿌리다. 노드 상태의 표시와 경보에는 영향이 없다.
    `status.audit`이 `GET /audit/verify`보다 낮은 권한에 보이고 두 순번으로 남은 줄 수를 알 수 있는 것은 요구사항으로 적지 않았다(대장 `Q-575`).
- **실기 확인**: 사슬·닻·확인을 실제 장비에서 확인하지 못했다고 적은 문서는 찾지 못했다.
