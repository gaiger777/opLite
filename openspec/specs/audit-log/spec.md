# audit-log

> 기준 main `79184548` (2026-12-27) · 도메인 access · 계보 계획 34, 77, 83, 85, 151 · 안내서 `docs/guide/access.md#감사-로그`

## Purpose

감사 로그는 노드마다 자기 디스크의 파일에 쌓이고, 감사 읽기 권한이 있는 사용자는 어느 노드에서나 모든 노드의 기록을 한 번에 모아 읽는다. 이 스펙은 그 기록을 어디에 두고
얼마나 남기는지(회전·끄기·멈출 때)와, API `GET /audit`, CLI `audit`, 웹 `/audit`이 그것을 어떻게 거르고 보이는지를 다룬다. 무엇을 어떤 꼴로 적는지와
해시 사슬은 다른 스펙이 다룬다.

## Requirements

### Requirement: 노드는 자기 디스크의 비공개 파일에 한 줄씩 적는다

노드는 감사 항목을 `{data_dir}/audit/audit.log`에 한 줄 JSON으로 덧붙이고, 열 때마다 그 디렉터리를 0700, 파일을 0600으로 맞춰야 한다(SHALL).

#### Scenario: 처음 켠 노드

- **GIVEN** 노드 `n1`에 감사 디렉터리가 없다
- **WHEN** `n1`이 클러스터 멤버로 뜨고 항목 둘을 적는다
- **THEN** 디렉터리 `audit`의 권한은 0700, `audit.log`의 권한은 0600이고 항목마다 한 줄이다
- **AND** 항목의 `node`는 `n1`이다(다른 이름을 담아 넘겨도 이 노드의 이름으로 바뀐다)

#### Scenario: 권한이 느슨해진 파일

- **GIVEN** 디렉터리가 0755, `audit.log`가 0644다
- **WHEN** 데몬을 다시 켠다
- **THEN** 0700과 0600으로 되돌아온다

### Requirement: 감사 로그를 열지 못하면 노드가 시작하지 않는다

위트니스가 아닌 노드는 감사 로그가 켜져 있는데 디렉터리를 만들지 못하거나, `audit.log`를 열지 못하면(심볼릭
링크인 것도 든다) 클러스터 멤버로 뜨기를 실패로 끝내야 한다(SHALL).

#### Scenario: 지금 파일이 심볼릭 링크다

- **GIVEN** 이미 클러스터 멤버인 노드의 `audit.log`가 다른 파일을 가리키는 심볼릭 링크다
- **WHEN** 데몬을 켠다
- **THEN** 데몬이 `cannot open the audit log in <디렉터리>` 오류로 끝나고 링크가 가리키는 파일의 권한과 내용은 그대로다

#### Scenario: 아직 멤버가 아닌 노드

- **GIVEN** 같은 상태인데 노드가 아직 클러스터에 들지 않았다
- **WHEN** 데몬을 켜고 `cluster init`이나 `cluster join`을 부른다
- **THEN** 데몬은 뜨고, 그 명령이 같은 오류로 실패하며, 데몬은 다시 `init`이나 `join`을 기다린다

#### Scenario: 꺼 둔 노드

- **GIVEN** `[audit]`의 `enabled`가 `false`다
- **WHEN** 같은 상태에서 데몬을 켠다
- **THEN** 파일을 열어 보지 않으므로 시작한다

### Requirement: 보존 기간을 정하지 않으면 파일 개수로 지운다

기간 정책이 없는 노드는 줄을 더하면 한 파일의 최대 크기를 넘을 때 `audit.log`를 `audit.log.1`로, `.1`을 `.2`로 차례로 밀고, 지금 파일을 포함해 `max_files`개만
남겨야 한다(SHALL).

#### Scenario: 세 개까지 남긴다

- **GIVEN** 한 파일에 세 줄이 들고 `max_files`가 3이다
- **WHEN** 열 줄을 적는다
- **THEN** `audit.log`, `audit.log.1`, `audit.log.2`만 있고 각각 최대 크기를 넘지 않으며, 가장 오래된 줄은 지워졌다

#### Scenario: 하나만 남긴다

- **GIVEN** `max_files`가 1이다
- **WHEN** 파일이 찬 뒤 한 줄을 더 적는다
- **THEN** 앞의 파일을 지우고 새로 시작하며 정리 후 `audit.log.1`은 남지 않는다

#### Scenario: 남길 개수를 줄였다

- **GIVEN** `audit.log`부터 `audit.log.3`까지 있다
- **WHEN** `max_files`를 2로 줄이고 데몬을 다시 켠다
- **THEN** 파일 수 정책이 확인되면 `audit.log.2`와 `audit.log.3`을 지운다

#### Scenario: 정책 확인 전

- **WHEN** 노드가 보존 정책을 받기 전에 파일을 연다
- **THEN** 개수를 초과한 파일도 아직 지우지 않는다

### Requirement: 보관 설정은 노드마다 정하고 틀린 값이면 켜지 않는다

노드는 설정 파일의 `[audit]`에서 `enabled`(기본 `true`), `max_file_mib`(기본 16, 1~256), `max_files`(기본 8, 1 이상)를 읽고, 범위 밖의 값이나 모르는
칸이 있으면 설정 오류로 시작하지 않아야 한다(SHALL).

#### Scenario: 적지 않은 설정

- **WHEN** 설정 파일에 `[audit]`이 없다
- **THEN** 감사 로그가 켜져 있고 한 파일은 16 MiB, 파일은 8개까지다

#### Scenario: 틀린 값

- **WHEN** `max_file_mib = 0`, `max_file_mib = 257`, `max_files = 0` 가운데 하나를 적는다
- **THEN** `audit.max_file_mib must be between 1 and 256 and audit.max_files at least 1` 오류다

#### Scenario: 모르는 칸

- **WHEN** `[audit]`에 `dir = "/x"`를 적는다
- **THEN** 설정을 읽지 못한다(디렉터리는 바꿀 수 없다)

### Requirement: 끈 노드는 아무것도 남기지 않는다

노드는 `[audit]`의 `enabled`가 `false`이면 항목을 파일에도 데몬 로그에도 적지 않고 감사 디렉터리도 만들지 않아야 한다(SHALL).

#### Scenario: 셋 가운데 하나만 끈 클러스터

- **GIVEN** `node-c`만 `enabled = false`다
- **WHEN** `node-c`에 토큰 만들기를 요청한 뒤 `node-b`에서 감사 로그를 읽는다
- **THEN** `node-c`의 항목은 하나도 없고 `node-c`에는 `audit` 디렉터리가 없다

#### Scenario: 쓰던 노드를 껐다

- **GIVEN** `node-c`의 `audit.log`에 쌓인 항목이 있다
- **WHEN** `enabled = false`로 바꾸고 데몬을 다시 켠 뒤 감사 로그를 읽는다
- **THEN** 쌓인 파일은 지우지 않지만 `node-c`는 `disabled`로만 나오고 전에 남긴 항목도 오지 않는다
- **AND** `enabled = true`로 되돌리면 그 항목이 다시 보인다

### Requirement: 적은 줄은 1초마다 묶어 디스크에 내린다

노드는 파일에 덧붙인 줄을 줄마다 내리지 않고, 쓴 것이 있을 때 1초 간격으로, 그리고 회전할 때와 멈출 때 디스크에 동기화해야 한다(SHALL).

#### Scenario: 요청이 이어진다

- **WHEN** 1초 안에 바꾸는 요청 수십 개가 들어온다
- **THEN** 줄은 곧바로 파일에 덧붙어 조회에 보이고, 디스크 동기화는 그 1초에 한 번이다

#### Scenario: 회전한다

- **WHEN** 파일이 차서 밀린다
- **THEN** 밀기 전에 지금 파일을 먼저 동기화한다

### Requirement: 멈출 때 남은 항목을 쓰고 닫는다

노드는 멈출 때 API를 먼저 멈춘 뒤 감사 로그에 남은 항목을 모두 쓰고 동기화해야 하며, 5초 안에 끝나지 않으면 경고만 남기고 멈추기를 이어 가야
한다(SHALL).

#### Scenario: 보통의 멈춤

- **GIVEN** 항목 둘을 막 적었다
- **WHEN** 감사 로그를 닫는다
- **THEN** 두 줄이 모두 파일에 있고, 닫은 뒤에 온 항목은 적지 않는다

#### Scenario: 디스크가 답하지 않는다

- **GIVEN** 쓰는 쪽이 멈춰 대기열이 가득 찼다
- **WHEN** 데몬을 멈춘다
- **THEN** 5초 뒤 `the audit log did not finish writing within 5s; giving up` 경고를 남기고 나머지를 멈춘다

#### Scenario: 답하던 요청

- **WHEN** 데몬을 멈출 때 API가 아직 요청에 답하고 있다
- **THEN** 감사 로그를 닫기 전에 API가 끝나기를 5초까지 기다린다

### Requirement: 같은 줄을 데몬 로그로도 내보낸다

노드는 감사 줄을 완성하면 파일에 덧붙이기 전에 같은 JSON을 로그 대상 `opl_audit`에 INFO로 내보내야 한다(SHALL).

#### Scenario: 기본 로그 설정

- **GIVEN** `RUST_LOG`를 주지 않았다
- **WHEN** 항목 하나를 적는다
- **THEN** 데몬의 표준 출력(서비스로 돌면 journald)에 `opl_audit` 대상의 한 줄이 나오고 내용은 파일의 줄과 같다
- **AND** 표준 출력이 터미널이 아니면 색 코드가 없다

#### Scenario: 로그를 줄인 노드

- **GIVEN** `RUST_LOG`가 `opl_audit`의 INFO를 거른다
- **WHEN** 항목 하나를 적는다
- **THEN** 파일에는 남고 데몬 로그에는 나오지 않는다

#### Scenario: 파일 쓰기 실패

- **WHEN** 완성한 감사 줄의 첫 파일 쓰기가 실패한다
- **THEN** 이미 내보낸 `opl_audit` 줄은 남고 재시도 때 그 줄을 다시 내보내지 않는다

### Requirement: 감사 로그는 루트에서 감사 읽기 권한을 확인한다

API는 `GET /audit`를 부른 요청자가 루트에서 `audit.read`와 `cluster.admin` 모두 없으면 403 `forbidden`으로, 인증하지 않았으면 401로 거절해야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 `GET /audit?since=0&until=5000`을 부른다
- **THEN** 200이고 답에는 `entries`, `unreachable`, `disabled`, `truncated`가 있다

#### Scenario: 다른 역할

- **WHEN** 전역 역할이 `operator`나 `viewer`이고 추가 권한이 없는 사용자가 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 폴더의 권한만 있는 사용자

- **GIVEN** alice는 폴더 `team`에서 받은 권한만 있다
- **WHEN** alice가 그 폴더로 거른 `GET /audit?folder=<team>`을 부른다
- **THEN** 403이다(폴더에 맡긴 감사 읽기는 없다)

#### Scenario: 범위를 좁힌 토큰

- **GIVEN** 관리자가 만든 토큰의 범위에 루트의 `cluster.admin`과 `audit.read`가 모두 없다
- **WHEN** 그 토큰으로 `GET /audit`를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 권한이 없는 사람의 틀린 질의

- **WHEN** 감사 읽기 권한이 없는 사용자가 `limit=0`이나 없는 폴더의 id를 담아 부른다
- **THEN** 400이나 404가 아니라 403이다(권한을 먼저 보므로 폴더가 있는지 드러나지 않는다)

#### Scenario: 감사자와 기존 관리 역할

- **WHEN** `auditor` 또는 루트에 `cluster.admin`만 주는 사용자 정의 역할로 `GET /audit`을 요청한다
- **THEN** 두 경우 모두 200이다

### Requirement: 어느 노드에 물어도 모든 노드의 기록을 새 것부터 합쳐 준다

API는 `GET /audit`를 받으면 위트니스를 뺀 모든 클러스터 멤버의 감사 로그를 읽어 `time`이 늦은 것부터, 같으면 `id`가 큰 것부터 한 목록으로 답해야 한다(SHALL).

#### Scenario: 두 노드에서 한 일

- **GIVEN** `node1`과 `node2`에서 `POST /tokens`로 토큰을 하나씩 만들었다
- **WHEN** `node1`에 `GET /audit?action=/tokens`를 부른다
- **THEN** `entries`에 두 노드의 항목이 하나씩 있고 새 것이 먼저다

#### Scenario: 위트니스

- **GIVEN** 노드 하나가 위트니스다
- **WHEN** 감사 로그를 읽는다
- **THEN** 위트니스에는 묻지 않으며 `unreachable`에도 `disabled`에도 넣지 않는다
- **AND** 위트니스는 `[audit]`이 켜져 있어도 감사 디렉터리를 만들지 않는다

#### Scenario: 클러스터에서 뺀 노드

- **GIVEN** 항목을 남긴 `node3`이 클러스터에서 빠졌다
- **WHEN** 남은 노드에서 감사 로그를 읽는다
- **THEN** 지금 멤버에게만 물으므로 `node3`이 적은 항목은 오지 않고 `unreachable`과 `disabled`에도 `node3`이 없다

#### Scenario: 노드가 많다

- **WHEN** 노드가 32대를 넘는 클러스터에서 읽는다
- **THEN** 한꺼번에 32대까지 묻고, 하나가 답하면 다음 노드에 묻는다

### Requirement: 읽지 못한 노드와 끈 노드를 나눠 알린다

API는 감사 로그를 읽지 못한 노드(조회 범위별 제한 시간 안에 답하지 않은 다른 노드도 든다)의 이름을 `unreachable`에, 감사 로그를 끈 노드의 이름을 `disabled`에
이름순으로 담고, 나머지 노드의 항목은 200으로 답해야 한다(SHALL).

#### Scenario: 꺼진 노드

- **GIVEN** `node2`가 노드 사이 요청에 답하지 않는다
- **WHEN** `node1`에 `GET /audit`를 부른다
- **THEN** 200이고 `unreachable`은 `["node2"]`이며 `entries`에는 `node1`의 항목만 있다

#### Scenario: 감사 로그를 끈 다른 노드

- **WHEN** `node2`가 `enabled = false`인 클러스터에서 읽는다
- **THEN** `disabled`는 `["node2"]`이고 `unreachable`은 비어 있다

#### Scenario: 요청을 받은 노드가 껐다

- **WHEN** 감사 로그를 끈 `node1`에 부른다
- **THEN** 200이고 `disabled`는 `["node1"]`이다

#### Scenario: 요청을 받은 노드가 자기 파일을 읽지 못한다

- **GIVEN** `node1`이 자기 감사 파일을 읽다가 입출력 오류를 만난다
- **WHEN** `node1`에 부른다
- **THEN** 500이 아니라 200이고 `unreachable`에 `node1`이 있으며 다른 노드의 항목은 온다
- **AND** 시간 제한은 다른 노드에만 걸리고 자기 파일을 읽는 데는 제한이 없다

#### Scenario: 읽기 요청을 모르는 노드

- **GIVEN** 노드 사이의 감사 읽기를 모르는 옛 판의 노드가 있다
- **WHEN** 감사 로그를 읽는다
- **THEN** 그 노드는 `unreachable`에 있다

#### Scenario: 하루 넘는 원격 조회

- **WHEN** `since`부터 `until`과 현재 중 이른 쪽까지 24시간을 넘는다
- **THEN** 다른 노드에 30초까지 기다리고, 정확히 24시간이거나 짧으면 5초까지 기다린다

### Requirement: 시간 범위는 양 끝을 포함하고 기본은 24시간이다

API는 `since`와 `until`을 유닉스 밀리초나 RFC 3339로 받아 그 두 시각을 포함하는 항목만 답하고, `until`이 없으면 지금을, `since`가 없으면 `until`의 24시간 전을
써야 한다(SHALL).

#### Scenario: 양 끝

- **GIVEN** 시각이 1000, 2000, 3000, 4000인 항목이 있다
- **WHEN** `since=2000&until=3000`으로 부른다
- **THEN** 3000과 2000의 항목이 차례로 온다

#### Scenario: RFC 3339

- **WHEN** 같은 기록에 `since=1970-01-01T00:00:01.500Z&until=1970-01-01T01:00:03%2B01:00`으로 부른다(`+`는 `%2B`로 보낸다)
- **THEN** 3000과 2000의 항목이 온다

#### Scenario: 범위를 주지 않는다

- **WHEN** `GET /audit`만 부른다
- **THEN** 지난 24시간의 항목만 온다

#### Scenario: 시작이 끝보다 늦다

- **WHEN** `since=3000&until=2000`으로 부른다
- **THEN** 200이고 `entries`는 비어 있다

### Requirement: 사용자와 노드는 같은 이름으로, 동작은 일부로 거른다

API는 `user`와 `node`는 이름이 정확히 같은 항목만, `action`은 항목의 `action`이나 `path`에 그 글자가 들어 있는 항목만 답하고, 여럿을 주면 모두 맞는 것만
답해야 한다(SHALL).

#### Scenario: 사용자

- **WHEN** `user=alice`로 부른다
- **THEN** `alice`의 항목만 오고 `alice2`의 항목과 사용자가 없는 항목은 오지 않는다

#### Scenario: VM 동작

- **GIVEN** VM 끄기와 켜기는 `action`이 모두 `POST /vms/{key}/actions/{action}`이다
- **WHEN** `action=actions/stop`으로 부른다
- **THEN** `path`가 `/vms/web-1/actions/stop`인 항목만 온다

#### Scenario: 노드 하나

- **WHEN** `node=node2`로 부른다
- **THEN** `node2`에만 묻고 그 노드의 항목만 온다

#### Scenario: 없는 노드

- **WHEN** `node=elsewhere`로 부른다
- **THEN** 200이고 `entries`와 `unreachable`이 모두 비어 있다

### Requirement: 개수를 넘으면 새 것만 주고 잘렸다고 알린다

API는 조건에 맞는 항목을 새 것부터 `limit`개(기본 200, 최대 5000)까지만 답하고, 더 있으면 `truncated`를 `true`로 해야 한다(SHALL).

#### Scenario: 더 있다

- **GIVEN** 조건에 맞는 항목이 네 개다
- **WHEN** `limit=2`로 부른다
- **THEN** 가장 새 것 둘이 오고 `truncated`는 `true`다

#### Scenario: 딱 맞다

- **WHEN** 같은 기록에 `limit=4`로 부른다
- **THEN** 네 개가 오고 `truncated`는 `false`다

#### Scenario: 이어 읽기

- **WHEN** 잘린 답을 받았다
- **THEN** 다음 쪽을 가리키는 값은 없고, `until`을 마지막 항목의 시각으로 줄이거나 `limit`을 늘려 다시 부른다

#### Scenario: 범위의 앞부분이 회전으로 지워졌다

- **GIVEN** 지난 7일 가운데 앞의 사흘 치 파일은 `max_files`를 넘어 지워졌고 남은 항목은 `limit`보다 적다
- **WHEN** 지난 7일을 읽는다
- **THEN** 남은 항목만 오고 `truncated`는 `false`다(지워진 기간이 있다는 표시는 없다)

### Requirement: 받지 못하는 질의는 400이다

API는 `since`나 `until`이 시각이 아니거나, `limit`이 1~5000의 수가 아니거나, `folder`가 UUID가 아니거나, 모르는 질의 칸이 있으면 400 `invalid_request`로
거절해야 한다(SHALL).

#### Scenario: 틀린 질의

- **WHEN** 관리자가 `since=yesterday`, `until=-5`, `limit=0`, `limit=5001`, `limit=many`, `folder=team-a`, `verbose=true` 가운데 하나로 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 가장 큰 개수

- **WHEN** `limit=5000`으로 부른다
- **THEN** 200이다

### Requirement: 폴더로 거르면 그 폴더에 관한 줄만 준다

API는 `folder`를 받으면 항목이 남긴 폴더 id, 경로의 조각, 대상 가운데 하나가 그 폴더의 id인 항목과, 폴더 id를 남기지 않았지만 설명에 그 폴더의 지금 경로가
낱말로 든 항목만 답하고, `deep=true`이면 모든 하위 폴더에 관한 항목도 함께 답해야 한다(SHALL).

#### Scenario: 이름을 바꾼 폴더

- **GIVEN** 폴더 `/team-a`를 만들고 권한을 준 뒤 이름을 `team-x`로 바꾸고, 다른 폴더를 `team-a`라는 이름으로 새로 만들었다
- **WHEN** 처음 폴더의 id로 `folder=<id>&deep=true`를 부른다
- **THEN** 이름을 바꾸기 전의 줄(`folder create /team-a`, `grant add user:alice viewer on /team-a`)과 바꾼 줄이 모두 온다
- **AND** 나중에 만든 `team-a`와 이름이 비슷한 `team-ab`의 줄은 오지 않는다

#### Scenario: 하위 폴더

- **GIVEN** VM `web`을 `/team-a/prod`로 옮겼다
- **WHEN** `/team-a`의 id로 `deep` 없이, 그리고 `deep=true`로 부른다
- **THEN** 앞의 답에는 하위 폴더를 만든 줄은 있고 옮긴 줄은 없으며, 뒤의 답에는 둘 다 있다

#### Scenario: 폴더 id를 남기지 않은 줄

- **GIVEN** 폴더 id를 남기기 전의 줄이나 노드가 스스로 남긴 줄이라 항목에 `folders`가 없다
- **WHEN** 지금 경로가 `/team-a`인 폴더로 거른다
- **THEN** 설명이 `move vm web-1 -> /team-a`인 줄은 오고 `/team-ab`나 `/team-a/sub`로 끝나는 줄은 오지 않는다

#### Scenario: 폴더 안의 VM에 한 일

- **GIVEN** VM `web`이 그 폴더에 있다
- **WHEN** `web`을 켠 뒤 그 폴더로 거른다
- **THEN** 켠 줄은 폴더 id를 담지 않으므로 오지 않는다

#### Scenario: 폴더 없이 `deep`만 준다

- **WHEN** `folder` 없이 `deep=true`로 부른다
- **THEN** 200이고 폴더로 거르지 않은 답이다

#### Scenario: 없는 폴더

- **WHEN** 관리자가 없는 폴더의 id로 부른다
- **THEN** 404 `not_found`다

### Requirement: 폴더 거르기를 모르는 노드의 기록은 받은 노드가 거른다

API는 폴더로 거르는 요청에서 기능 `folder-workspaces`를 알리지 않은 노드의 기록을 폴더 조건 없이 5000개까지 읽어 스스로 거르고, 그 노드의 답이 5000개로
가득 찼으면 `truncated`를 `true`로 해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 롤링 업그레이드 중이라 `folder-workspaces`를 알리지 않은 노드가 하나 있다
- **WHEN** 새 노드에 `folder=<id>`로 부른다
- **THEN** 그 노드의 항목도 폴더에 관한 것만 온다

#### Scenario: 옛 노드의 기록이 많다

- **GIVEN** 옛 노드에 범위 안의 항목이 5000개를 넘고 최근 5000개에는 그 폴더의 줄이 없다
- **WHEN** 같은 요청을 부른다
- **THEN** 그 노드의 항목은 없지만 `truncated`가 `true`다

### Requirement: 망가진 줄은 건너뛰고 같은 항목은 한 번만 준다

노드는 감사 로그를 읽을 때 항목으로 풀리지 않는 줄을 건너뛰고, 회전 때문에 두 파일에서 보인 같은 `id`의 항목은 한 번만 답해야 한다(SHALL).

#### Scenario: 망가진 줄

- **GIVEN** `audit.log`에 온전한 줄 둘 사이로 JSON이 아닌 줄이 있고 끝에 쓰다 만 줄이 있다
- **WHEN** 읽는다
- **THEN** 온전한 두 항목만 온다

#### Scenario: 읽는 중에 밀렸다

- **GIVEN** 같은 항목이 `audit.log`와 `audit.log.1`에 모두 보인다
- **WHEN** 읽는다
- **THEN** 그 항목은 한 번만 온다

#### Scenario: 회전 파일 번호가 연속하지 않음

- **WHEN** `audit.log.1`은 없고 `audit.log.2`에 범위 안의 항목이 있다
- **THEN** 중간의 빈 번호를 건너뛰고 2번 파일의 항목도 읽는다

### Requirement: CLI는 준 거르기만 보내고 기간은 지금에서 뺀다

CLI `audit`은 준 거르기만 질의로 보내고, `--since`가 `90s`·`30m`·`1h`·`7d` 같은 기간이면 지금에서 뺀 유닉스 밀리초로 바꿔 보내며, 그런 기간을 `--until`과 함께
주면 서버에 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 거르기 없이

- **WHEN** `orbivisorctl audit`을 부른다
- **THEN** 질의 없는 `GET /audit`를 보내 서버의 기본(24시간, 200개)을 따른다

#### Scenario: 기간

- **WHEN** `--since 30m`을 준다
- **THEN** `since`는 지금보다 1,800,000 작은 밀리초다
- **AND** 기간이 아닌 `2026-11-06T00:00:00Z`나 밀리초는 그대로 보낸다

#### Scenario: 기간과 끝 시각

- **WHEN** `--since 1h --until 1762400000000`을 준다
- **THEN** `a relative --since cannot be combined with --until; give a time` 오류이고 요청을 보내지 않는다

#### Scenario: 나머지 거르기

- **WHEN** `--user alice --node node-a --action start --limit 5`를 준다
- **THEN** 같은 이름의 질의 `user=alice&node=node-a&action=start&limit=5`로 보낸다

#### Scenario: 끝 시각에 기간을 준다

- **WHEN** `--until 1h`를 준다
- **THEN** 기간으로 풀지 않고 `1h`를 그대로 보내 서버가 400 `invalid_request`로 거절한다

#### Scenario: 거르기와 `verify`를 함께 준다

- **WHEN** `orbivisorctl audit --user a verify`를 부른다
- **THEN** 명령줄 오류이고 요청을 보내지 않는다

### Requirement: CLI는 표와 함께 빠진 것을 알린다

CLI `audit`은 항목을 `TIME`, `NODE`, `USER`, `IP`, `ACTION`, `TARGET`, `STATUS` 칸의 표로 표준 출력에 보이고, 읽지 못한 노드·끈 노드·잘림을 표준 오류에
적어야 한다(SHALL).

#### Scenario: 빠진 것이 있는 답

- **GIVEN** 답의 `unreachable`이 `["node-c","node-d"]`, `disabled`가 `["node-e"]`, `truncated`가 `true`다
- **WHEN** 표로 보인다
- **THEN** 표준 오류에 `warning: no audit records from: node-c, node-d`, `note: the audit log is disabled on: node-e`,
  `note: more entries match; narrow the range or raise --limit`이 차례로 나온다

#### Scenario: 대상 칸

- **WHEN** 대상이 있는 항목, 대상 없이 설명이 `username=bob`인 항목, 둘 다 없는 항목을 보인다
- **THEN** `TARGET`은 차례로 `vms/web-1`, `username=bob`, `-`다
- **AND** `TIME`은 `2025-11-06T00:00:05Z`처럼 초까지의 UTC다

#### Scenario: JSON 출력

- **WHEN** `-o json`을 준다
- **THEN** 서버의 답을 그대로 내고 표준 오류에는 아무것도 적지 않는다

### Requirement: 웹 감사 화면은 감사 읽기 권한을 확인한다

웹 `/audit`은 루트에서 `audit.read`와 `cluster.admin` 모두 없는 사용자가 주소로 열면 `GET /audit`를 부르지 않고 권한이 필요하다는 안내만 보여야 한다(SHALL).

#### Scenario: 운영자

- **GIVEN** 전역 역할이 `operator`이고 따로 받은 권한이 없는 사용자다
- **WHEN** `/audit`을 연다
- **THEN** 안내만 보이고 감사 로그를 요청하지 않는다
- **AND** 메뉴와 활동 화면의 탭에도 감사 로그가 없다

#### Scenario: 감사자

- **WHEN** 전역 `auditor`로 `/audit`을 연다
- **THEN** `GET /audit`을 요청해 결과를 표시한다

### Requirement: 웹의 거르기는 고르는 대로 서버에 묻는다

웹 `/audit`은 시간 범위(지난 1시간·24시간·7일, 기본 24시간), 사용자, 주소의 일부로 찾기를 바꾸면 적용 단추 없이 그 조건으로 다시 묻고 고른 것을 주소에
남겨야 한다(SHALL).

#### Scenario: 처음 연다

- **WHEN** 관리자가 `/audit`을 연다
- **THEN** 24시간 전을 `since`로 준 요청 하나만 보낸다(다른 거르기와 `limit`은 보내지 않아 200개까지다)

#### Scenario: 범위와 사용자, 찾기

- **WHEN** 범위를 지난 1시간, 사용자를 `alice`로 고르고 찾기에 `actions/start`를 친다
- **THEN** 마지막 요청의 `user`는 `alice`, `action`은 `actions/start`이고 `since`는 1시간 전이다
- **AND** 찾기는 0.4초 동안 더 치지 않을 때 한 번만 묻고, 주소는 `?range=1h&user=alice&q=actions/start`에 해당한다

#### Scenario: 실패만 보기

- **GIVEN** 읽은 두 줄 가운데 하나가 401이다
- **WHEN** 상태 칩에서 실패를 고른다
- **THEN** 한 줄만 보이고 서버에 다시 묻지 않는다(잘린 답이면 읽은 줄 안의 실패만이다)

#### Scenario: 고를 수 있는 사용자

- **GIVEN** 읽은 줄에 `alice`와 `bob`이 있다
- **WHEN** 사용자 칩을 연다
- **THEN** 읽은 줄에 나온 두 이름만 고를 수 있고 이름을 직접 칠 자리는 없다
- **AND** `alice`를 고른 뒤에는 `alice`의 줄만 읽으므로 `bob`을 고르려면 먼저 칩을 지운다

#### Scenario: 거르기가 담긴 주소로 연다

- **WHEN** `/audit?range=1h&user=alice`로 열거나, 범위에 없는 값 `range=30d`로 연다
- **THEN** 앞은 지난 1시간의 `alice`만 묻고, 뒤는 기본인 24시간을 묻는다

### Requirement: 웹은 새로고침할 때 다시 읽고 빠진 것을 알린다

웹 `/audit`은 정해진 간격으로 다시 읽지 않고 거르기를 바꾸거나 새로고침을 누를 때 다시 읽으며, 읽지 못한 노드·끈 노드·잘림과 읽기의 실패를 알려야
한다(SHALL).

#### Scenario: 새로고침

- **WHEN** 새로고침을 누른다
- **THEN** 그때의 지금부터 범위를 다시 재어 한 번 더 읽는다

#### Scenario: 빠진 것

- **WHEN** 답의 `unreachable`이 `["node-b","node-c"]`이고 `truncated`가 `true`다
- **THEN** 두 노드의 이름을 담은 경고와, 보이는 개수와 범위나 거르기를 좁히라는 안내가 보인다
- **AND** `disabled`인 노드는 경고가 아니라 안내로 이름을 보인다

#### Scenario: 다시 읽기가 실패했다

- **GIVEN** 앞서 읽은 표가 있다
- **WHEN** 새로고침이 400으로 끝난다
- **THEN** 표는 그대로 있고 위에 까닭을 담은 오류가 보인다

#### Scenario: 처음 읽기가 실패했다

- **WHEN** 화면을 처음 열 때 읽기가 400으로 끝난다
- **THEN** 표 자리에 서버가 준 까닭이 보인다

#### Scenario: 줄이 없는 범위

- **WHEN** 답의 `entries`가 비어 있다
- **THEN** 이 범위에 기록이 없다는 말과 시간 범위를 넓히라는 안내가 보인다

### Requirement: 웹은 동작을 사람 말로 보인다

웹 `/audit`은 항목의 `action`을 이름 표의 문구로 바꿔 보이고, 이름 표에 없는 동작은 원문 그대로 보여야 한다(SHALL).

#### Scenario: VM 켜기

- **WHEN** `action`이 `POST /vms/{key}/actions/{action}`, `path`가 `/vms/web/actions/start`인 항목을 보인다
- **THEN** 동작은 "VM web 켜기"다

#### Scenario: 노드가 스스로 남긴 항목

- **WHEN** 사용자·IP·메서드 없이 `action`이 `node.bond-down`, 대상이 `nodes/node-b`인 항목을 보인다
- **THEN** 동작은 이름 표의 문구이고, 표의 사용자 칸과 줄을 연 창은 노드가 스스로 했다는 글을 보인다

#### Scenario: id로 부른 대상

- **GIVEN** 화면 이름이 `prod`인 폴더가 있다
- **WHEN** 그 폴더의 id로 한 `DELETE /folders/{id}` 항목을 보인다
- **THEN** 동작은 "폴더 지우기"이고, 동작의 문구에 대상이 없으므로 대상 칸에 id 대신 `folders/prod`가 보인다
- **AND** "VM web 켜기"처럼 문구에 대상이 있으면 대상 칸은 비어 있다

#### Scenario: 이름 표에 없는 동작

- **WHEN** `action`이 `POST /brand-new/{key}`인 항목을 보인다
- **THEN** 그 글자 그대로 보인다

#### Scenario: 줄을 연다

- **WHEN** 줄을 누른다
- **THEN** 결과·누가·언제·어디서·걸린 시간·설명과 복사할 수 있는 요청 원문이 보이고, 항목 전체의 JSON은 접혀 있다

### Requirement: 웹은 미리 보기와 시작한 일을 성공과 가른다

웹 `/audit`은 결과를 성공, 실패, 미리 보기, 시작함으로 갈라 보이고, 상태가 0인 항목에는 결과를 보이지 않아야 한다(SHALL).

#### Scenario: 실패

- **WHEN** 상태가 401인 항목과, `outcome`이 `failed`인 302 `GET /auth/oidc/callback` 항목을 보인다
- **THEN** 앞은 까닭과 상태를 담은 실패, 뒤는 로그인 화면으로 돌려보낸 실패이며 경고 색이다

#### Scenario: 미리 보기

- **WHEN** `outcome`이 `dry_run`인 200 항목이나, `outcome`이 없는 옛 노드의 200 `POST /apply` 항목을 보인다
- **THEN** 바꾼 것이 없는 미리 보기다

#### Scenario: 시작한 일

- **WHEN** 상태가 202이고 `task`가 있는 항목을 보인다
- **THEN** 시작함과 그 작업의 지금 상태가 보이고, 상태를 누르면 그 작업이 열린다
- **AND** 작업 목록에 없는 작업이면 상태 대신 "작업 보기" 링크만 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 자기 디스크의 비공개 파일에 한 줄씩 적는다 | `crates/orbivisor-api/src/audit.rs::AuditLog::start` `crates/orbivisor-api/src/audit.rs::Writer::reopen` `crates/orbivisor-api/src/audit.rs::Inner::send` `crates/orbivisord/src/config.rs::AuditSection::audit_config` | `crates/orbivisor-api/src/audit.rs::writes_and_reads_back_with_private_permissions` `crates/orbivisor-api/src/audit.rs::opening_tightens_permissions_and_refuses_a_link` `crates/orbivisord/tests/audit.rs::audit_reads_the_records_of_every_node` | 시험 |
| 감사 로그를 열지 못하면 노드가 시작하지 않는다 | `crates/orbivisord/src/member.rs::start` `crates/orbivisor-api/src/audit.rs::Writer::open` `crates/orbivisor-api/src/audit.rs::Writer::reopen` `crates/orbivisor-api/src/audit.rs::Writer::cut_torn_tail` | — | 코드 |
| 보존 기간을 정하지 않으면 파일 개수로 지운다 | `crates/orbivisor-api/src/audit.rs::Writer::append` `crates/orbivisor-api/src/audit.rs::Writer::rotate` `crates/orbivisor-api/src/audit.rs::Writer::open` `crates/orbivisor-api/src/audit.rs::Writer::rotate_out` `crates/orbivisor-api/src/audit.rs::Writer::trim_files` `crates/orbivisor-api/src/audit.rs::Writer::follow` | `crates/orbivisor-api/src/audit.rs::rotates_by_size_and_removes_the_oldest` `crates/orbivisor-api/src/audit.rs::a_single_file_is_replaced_when_full` `crates/orbivisor-api/src/audit.rs::files_beyond_max_files_go_once_the_policy_is_known` `crates/orbivisor-api/src/audit.rs::opening_removes_nothing_before_the_policy_is_known` | 시험 |
| 보관 설정은 노드마다 정하고 틀린 값이면 켜지 않는다 | `crates/orbivisord/src/config.rs::AuditSection` `crates/orbivisord/src/config.rs::validate` | `crates/orbivisord/src/config.rs::audit_section_defaults_and_rejects_zero` | 시험 |
| 끈 노드는 아무것도 남기지 않는다 | `crates/orbivisor-api/src/audit.rs::AuditLog::disabled` `crates/orbivisor-api/src/audit.rs::AuditLog::record_at` `crates/orbivisord/src/config.rs::AuditSection::audit_config` | `crates/orbivisord/tests/audit.rs::audit_reads_the_records_of_every_node` `crates/orbivisor-api/src/audit.rs::disabled_writes_nothing_and_reads_empty` | 시험 |
| 적은 줄은 1초마다 묶어 디스크에 내린다 | `crates/orbivisor-api/src/audit.rs::run` `crates/orbivisor-api/src/audit.rs::Writer::sync` `crates/orbivisor-api/src/audit.rs::Writer::rotate` `crates/orbivisor-api/src/audit.rs::SYNC_INTERVAL` | — | 코드 |
| 멈출 때 남은 항목을 쓰고 닫는다 | `crates/orbivisor-api/src/audit.rs::AuditLog::shutdown_within` `crates/orbivisor-api/src/audit.rs::run` `crates/orbivisor-api/src/audit.rs::SHUTDOWN_TIMEOUT` `crates/orbivisord/src/member.rs::Services::shutdown` `crates/orbivisord/src/member.rs::DRAIN_TIMEOUT` | `crates/orbivisor-api/src/audit.rs::writes_and_reads_back_with_private_permissions` `crates/orbivisor-api/src/audit.rs::shutdown_gives_up_when_the_writer_is_stuck` | 시험 |
| 같은 줄을 데몬 로그로도 내보낸다 | `crates/orbivisor-api/src/audit.rs::Writer::write_sealed` `crates/orbivisor-api/src/audit.rs::Writer::recover` `crates/orbivisord/src/main.rs::main` | — | 코드 (실기 미확인) |
| 감사 로그는 루트에서 감사 읽기 권한을 확인한다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/authz/mod.rs::index` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/audit.rs::only_admins_read_the_audit_log` `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/permissions.rs::auditor_reads_audit_but_not_accounts_or_grants_and_changes_nothing` `crates/orbivisor-api/tests/permissions.rs::audit_read_works_by_root_grant_only` `crates/orbivisor-api/tests/permissions.rs::a_custom_cluster_admin_role_still_reads_the_audit_log` | 시험 |
| 어느 노드에 물어도 모든 노드의 기록을 새 것부터 합쳐 준다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/audit.rs::read_node` `crates/orbivisor-api/src/fan_out.rs::gather` `crates/orbivisor-peer/src/client.rs::read_audit` `crates/orbivisor-peer/src/server.rs::read_audit` | `crates/orbivisor-api/tests/two_nodes.rs::audit_entries_of_both_nodes_are_merged` `crates/orbivisord/tests/audit.rs::audit_reads_the_records_of_every_node` | 시험 |
| 읽지 못한 노드와 끈 노드를 나눠 알린다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/audit.rs::read_node` `crates/orbivisor-api/src/audit.rs::PEER_READ_TIMEOUT` `crates/orbivisor-peer/src/client.rs::read_audit` `crates/orbivisor-peer/src/server.rs::read_audit` `crates/orbivisor-api/src/audit.rs::PEER_LONG_READ_TIMEOUT` | `crates/orbivisor-api/tests/two_nodes.rs::audit_entries_of_both_nodes_are_merged` `crates/orbivisor-api/tests/two_nodes.rs::a_node_with_the_audit_log_off_is_disabled_not_unreachable` `crates/orbivisor-api/tests/audit.rs::this_node_with_the_audit_log_off_is_listed_as_disabled` | 시험 |
| 시간 범위는 양 끝을 포함하고 기본은 24시간이다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/audit.rs::parse_time` `crates/orbivisor-api/src/audit.rs::DEFAULT_RANGE_MS` `crates/orbivisor-types/src/audit.rs::AuditQuery::matches` | `crates/orbivisor-api/tests/audit.rs::the_range_takes_milliseconds_or_rfc3339` `crates/orbivisor-types/src/audit.rs::time_range_is_inclusive` | 시험 |
| 사용자와 노드는 같은 이름으로, 동작은 일부로 거른다 | `crates/orbivisor-types/src/audit.rs::AuditQuery::matches` `crates/orbivisor-api/src/audit.rs::list_audit` | `crates/orbivisor-api/tests/audit.rs::filters_and_limit_narrow_the_entries` `crates/orbivisor-types/src/audit.rs::user_must_match_exactly` `crates/orbivisor-types/src/audit.rs::action_also_matches_a_substring_of_the_path` `crates/orbivisor-api/tests/two_nodes.rs::audit_entries_of_both_nodes_are_merged` | 시험 |
| 개수를 넘으면 새 것만 주고 잘렸다고 알린다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/audit.rs::read_dir` `crates/orbivisor-api/src/audit.rs::DEFAULT_LIMIT` `crates/orbivisor-types/src/audit.rs::AuditResponse` | `crates/orbivisor-api/tests/audit.rs::filters_and_limit_narrow_the_entries` `crates/orbivisor-api/src/audit.rs::filters_newest_first_up_to_limit_plus_one` | 시험 |
| 받지 못하는 질의는 400이다 | `crates/orbivisor-api/src/audit.rs::AuditParams` `crates/orbivisor-api/src/audit.rs::parse_time` `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-types/src/audit.rs::AuditQuery::MAX_LIMIT` | `crates/orbivisor-api/tests/audit.rs::the_range_takes_milliseconds_or_rfc3339` | 시험 |
| 폴더로 거르면 그 폴더에 관한 줄만 준다 | `crates/orbivisor-api/src/audit.rs::folder_filter` `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-types/src/audit.rs::touches_folders` | `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` `crates/orbivisor-types/src/audit.rs::folders_match_by_id_not_by_name` `crates/orbivisor-types/src/audit.rs::old_lines_match_by_the_path_in_the_detail` `crates/orbivisor-api/src/audit.rs::folder_filter_is_applied_while_reading` | 시험 |
| 폴더 거르기를 모르는 노드의 기록은 받은 노드가 거른다 | `crates/orbivisor-api/src/audit.rs::list_audit` `crates/orbivisor-api/src/audit.rs::refilter` `crates/orbivisor-types/src/node.rs::FOLDER_WORKSPACES` | — | 코드 |
| 망가진 줄은 건너뛰고 같은 항목은 한 번만 준다 | `crates/orbivisor-api/src/audit.rs::read_dir` `crates/orbivisor-api/src/audit.rs::parse` `crates/orbivisor-api/src/audit.rs::ends` | `crates/orbivisor-api/src/audit.rs::skips_broken_lines` `crates/orbivisor-api/src/audit.rs::an_entry_in_two_files_is_read_once` `crates/orbivisor-api/src/audit.rs::a_gap_in_file_numbers_is_read_through` | 시험 |
| CLI는 준 거르기만 보내고 기간은 지금에서 뺀다 | `crates/orbivisorctl/src/cli.rs::AuditArgs` `crates/orbivisorctl/src/cli.rs::audit` `crates/orbivisorctl/src/cli.rs::audit_since` `crates/orbivisorctl/src/cli.rs::audit_duration_ms` | `crates/orbivisorctl/src/cli.rs::audit_shows_a_table_and_warnings` `crates/orbivisorctl/src/cli.rs::audit_since_turns_durations_into_milliseconds` | 시험 |
| CLI는 표와 함께 빠진 것을 알린다 | `crates/orbivisorctl/src/cli.rs::audit` `crates/orbivisorctl/src/cli.rs::audit_row` `crates/orbivisorctl/src/cli.rs::unix_ms_time` | `crates/orbivisorctl/src/cli.rs::audit_shows_a_table_and_warnings` | 시험 |
| 웹 감사 화면은 감사 읽기 권한을 확인한다 | `web/src/audit/AuditPage.tsx::AuditPage` `web/src/layout/nav.ts::pageVisible` `web/src/layout/nav.ts::readsAudit` | `web/src/audit/AuditPage.test.tsx` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 웹의 거르기는 고르는 대로 서버에 묻는다 | `web/src/audit/AuditPage.tsx::AuditPage` `web/src/lib/useDebounced.ts::useDebounced` `web/src/components/data-table/LogFilters.tsx::LogFilters` `web/src/components/data-table/state.ts::useTableState` | `web/src/audit/AuditPage.test.tsx` | 시험 |
| 웹은 새로고침할 때 다시 읽고 빠진 것을 알린다 | `web/src/audit/AuditPage.tsx::AuditPage` `web/src/api/queryClient.ts` | `web/src/audit/AuditPage.test.tsx` | 시험 |
| 웹은 동작을 사람 말로 보인다 | `web/src/audit/describe.ts::describeAudit` `web/src/audit/describe.ts::routeParams` `web/src/audit/describe.ts::auditTarget` `web/src/audit/AuditPage.tsx::EntrySummary` | `web/src/audit/describe.test.ts` `web/src/audit/AuditPage.test.tsx` | 시험 |
| 웹은 미리 보기와 시작한 일을 성공과 가른다 | `web/src/audit/describe.ts::auditOutcome` `web/src/audit/AuditPage.tsx::OutcomeText` | `web/src/audit/AuditPage.test.tsx` `web/src/audit/describe.test.ts` | 시험 |

## 확인 메모

- **계보**:
  - 계획 151이 기간 보존과 개수 제한의 우선순위, 24시간을 넘는 원격 조회의 제한 시간, 감사자 권한을 더했다.
  - 설계 `docs/superpowers/specs/2026-11-06-enterprise-design.md` 2장과 계획 34(`docs/superpowers/plans/2026-11-06-plan34-audit-log.md`)가 노드 로컬 파일, 회전, 노드 사이
    읽기, `GET /audit`, CLI, 웹 화면을 만들었다. 설계 2.2·2.3은 설정 `max_file_size`와 위트니스에도 묻기를 적었지만, 같은 문서의 2.6이 구현한 대로(`max_file_mib`, 위트니스 제외,
    `disabled`) 고쳐 적었다.
  - 계획 83(`docs/superpowers/plans/2026-12-01-plan83-folder-workspace.md`)이 `folder`와 `deep`을 더했고, 같은 계획의 리뷰가 노드에서 거르기, 폴더 id로 맞추기, 옛 줄의 설명 맞추기를 더했다.
  - 결과 칸 `outcome`·`task`와 동작의 이름 표는 계획 77, 적용 단추 없는 거르기 막대는 계획 85가 더했다(코드 주석으로만 확인).
- **실기 확인**: 계획 34의 "실행 환경"은 journald와 rsyslog로 감사 줄이 넘어가는 것은 실제 systemd 호스트에서만 확인된다고 적었고, 확인한 기록은 찾지 못했다("같은 줄을 데몬 로그로도 내보낸다").
  보관과 조회의 나머지를 실제 장비에서 확인하지 못했다고 적은 문서는 찾지 못했다. 실제 HAProxy 뒤의 요청 주소는 대장 `U-45`이고 `api-availability`의 것이다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 감사 로그 절의 "웹" — 사용자·동작 입력은 적용을 눌러야 거르고, 행을 누르면 항목 JSON이다 — 적용 단추가 없이 고르는 대로 거르고(찾기는 0.4초 뒤), 행을 누르면 사람 말로 풀어
    보이며 JSON은 접혀 있다. 사용자는 입력하지 않고 읽은 줄에 나온 이름 가운데서 고른다. 실패만 보기는 적혀 있지 않다(`web/src/audit/AuditPage.tsx::AuditPage`).
  - 같은 절의 "웹" — 화면은 관리 › 감사 로그에 있다 — 메뉴에서는 개요 › 활동의 화면 탭이다(`docs/guide/web-ui.md`의 메뉴 표는 맞다. `web/src/layout/nav.ts::GROUPS`).
  - 같은 절의 "한계" — 롤링 업그레이드 중 옛 노드는 `unreachable`이다 — 노드 사이 감사 읽기가 없는 판(계획 34 전)만 그렇다. 그 뒤의 옛 판은 읽히고, 폴더로 거를 때만 받은 노드가
    다시 거른다(`crates/orbivisor-api/src/audit.rs::list_audit`).
  - 같은 절의 "읽기" — 질의는 `since&until&user&node&action&limit`이다 — `folder`와 `deep`도 받는다(`docs/guide/folders.md`에는 있다. `crates/orbivisor-api/src/audit.rs::AuditParams`).
  - `docs/guide/web-ui.md` "주소에 남는 거름" — 작업·감사 로그는 페이지로 나뉘어 검색·정렬이 없다 — 감사 로그에는 주소의 일부로 찾기가 있고 `?q=`로 주소에 남는다(`web/src/audit/AuditPage.tsx::AuditPage`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 보관 설정은 노드마다 정하고 틀린 값이면 켜지 않는다: 오류 문구(시험은 실패만 본다).
  - 끈 노드는 아무것도 남기지 않는다: 데몬 로그에도 적지 않는 것, "쓰던 노드를 껐다".
  - 멈출 때 남은 항목을 쓰고 닫는다: API를 먼저 멈추는 차례, 5초와 경고 문구(시험은 200밀리초로 줄여 돌아오는 것만 본다), "답하던 요청".
  - 감사 로그는 루트에서 감사 읽기 권한을 확인한다: "범위를 좁힌 토큰", "권한이 없는 사람의 틀린 질의"(차례는 경로표가 처리기보다 먼저 권한을 보는 것으로 확인했다).
  - 어느 노드에 물어도 모든 노드의 기록을 새 것부터 합쳐 준다: 위트니스가 감사 디렉터리를 만들지 않는 것, "클러스터에서 뺀 노드", "노드가 많다"(동시 수는 `crates/orbivisor-api/src/fan_out.rs`의 시험이 공통으로 본다), 시각이 같을 때의 차례.
  - 읽지 못한 노드와 끈 노드를 나눠 알린다: 5초와 30초 경계, 이름순, "요청을 받은 노드가 자기 파일을 읽지 못한다", "읽기 요청을 모르는 노드"(노드 사이 요청이 거절되는 것은 `crates/orbivisor-peer/tests/grpc.rs::audit_logs_are_read_from_a_member`가 본다).
  - 시간 범위는 양 끝을 포함하고 기본은 24시간이다: "시작이 끝보다 늦다", 정확히 24시간인 것(시험은 옛 항목이 빠지는 것만 본다).
  - 개수를 넘으면 새 것만 주고 잘렸다고 알린다: 기본 200, "이어 읽기", "범위의 앞부분이 회전으로 지워졌다".
  - 받지 못하는 질의는 400이다: `folder`가 UUID가 아닌 것.
  - 폴더로 거르면 그 폴더에 관한 줄만 준다: "폴더 안의 VM에 한 일", "폴더 없이 `deep`만 준다". "없는 폴더"는 404만 보고 코드 `not_found`는 보지 않는다.
  - CLI는 준 거르기만 보내고 기간은 지금에서 뺀다: "끝 시각에 기간을 준다".
  - 웹의 거르기는 고르는 대로 서버에 묻는다: 0.4초라는 값(시험은 한 번만 묻는 것을 본다), "고를 수 있는 사용자", "거르기가 담긴 주소로 연다"(시험은 고른 것이 주소에 남는 것만 본다).
  - 웹은 새로고침할 때 다시 읽고 빠진 것을 알린다: 정해진 간격으로 다시 읽지 않는 것, 범위를 그때의 지금부터 다시 재는 것(시험은 요청이 둘이 된 것만 본다).
  - 웹은 미리 보기와 시작한 일을 성공과 가른다: 작업 목록에 없는 작업의 "작업 보기".
- **근거를 `코드`로 둔 것**: "감사 로그를 열지 못하면 노드가 시작하지 않는다"는 링크일 때 열기가 실패하는 것까지만 시험(`crates/orbivisor-api/src/audit.rs::opening_tightens_permissions_and_refuses_a_link`)이
  본다. 데몬이 끝나는 것과 `cluster init`·`cluster join`이 실패하는 것은 코드로 확인했다. "폴더 거르기를 모르는 노드의 기록은 받은 노드가 거른다"는 받은 것을 다시 거르고 5000개면 잘림으로 보는
  함수만 시험(`crates/orbivisor-api/src/audit.rs::old_nodes_are_refiltered_and_full_reads_are_truncated`)이 본다. 기능으로 노드를 가르고 폴더 조건 없이 5000개를 묻는 것은 코드로 확인했다.
- **CLI·웹에 없는 것**: CLI `audit`에는 `folder`·`deep`에 해당하는 옵션이 없고, 웹 `/audit`에는 노드·폴더로 거르기, 날짜 고르기, 개수 늘리기, 내보내기가 없다. 제품이 syslog로 직접 보내는
  기능도 없다(안내서의 rsyslog 예는 데몬 로그를 넘기는 설정이다).
- **다루지 않는 것**:
  - 기간 보존과 공간 부족, 쓰기 실패 중 재시도·차단 및 경보 — `audit-policy`
  - 어떤 요청과 일이 기록되는지, 항목의 칸과 `detail`, 긴 값 자르기, 인증 없는 요청의 상한(`audit.suppressed`), 대기열이 차서 버린 수(`audit.dropped`), 항목에 폴더 id를 남기는 것 — `audit-recording`
  - `seq`·`prev`·`hash`, 끊긴 마지막 줄을 열 때 잘라 내는 것, `audit.chain-started`, `GET /audit/verify`, CLI `audit verify`, 웹의 무결성 확인, 경보 `audit_chain_broken`, `max_files`를 줄인 뒤의
    사슬 확인 — `audit-chain`
  - 항목마다의 `action`과 `detail` 글 — 그 API의 capability
  - 폴더의 기록 탭이 `folder`·`deep`으로 부르는 것(30일, 100개)과 그 화면이 빠진 기록을 알리지 않는 것(대장 `Q-816`) — `inventory-view`. `/activity`가 감사 줄을 섞어 보이는 것, 메뉴의 틀 — `web-shell`. 도우미가 감사 로그를 읽는 도구 — `ai-tools`
  - 프록시 뒤에서 `ip`가 누구의 주소인지 — `api-availability`. 루트 권한의 셈 — `effective-permissions`. 원격 클러스터의 감사 로그를 중계로 읽는 권한 — `remote-proxy`
  - 폴더의 경로와 하위 폴더 — `folders`. 노드 사이 연결의 인증(멤버가 아닌 노드의 감사 읽기는 거절된다) — 가진 capability가 없다(대장 `Q-28`)
  - 데이터 디렉터리의 자리 — `node-layout`. 기능 `folder-workspaces` — `folder-spaces`. 바뀐 설정의 앞뒤 값 — `config-history`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음): 감사 화면으로 가는 링크의 조건을 화면이 버린다. 지금 동작 — 원인 찾기의 시간줄은 `/audit?id=<항목 id>`로, 도우미의 근거는 `from`·`until`·`user`·`action`을 담은 `/audit`
    주소로 보내는데, 화면은 `status`·`user`·`range`·`q`만 읽는다. 그래서 `user`만 듣고 지난 24시간의 목록이 열려, 가리킨 줄이나 구간이 보이지 않을 수 있다. 의심하는 까닭 — 링크는 그 줄이나 구간을
    보이려고 만든 것이고, `docs/guide/web-ui.md`는 감사 화면이 id로 거르지 못한다며 변경 기록에는 링크를 두지 않는다. e2e 시험은 주소와 화면 제목만 본다. 앵커 — `web/src/audit/AuditPage.tsx::FILTER_KEYS`,
    `crates/orbivisor-api/src/diagnose.rs::audit_entries`, `crates/orbivisor-api/src/ai/evidence.rs::href`.
  - 결함 의심(확신 중간): 노드의 시계가 뒤로 옮겨지면 범위 안의 기록이 알림 없이 빠질 수 있다. 지금 동작 — 읽기는 `began`과 마지막 줄의 시각이 둘 다 `until`보다 늦으면 그 파일을 통째로 건너뛰고, 마지막 줄이 `since`보다 이르면
    더 오래된 파일을 읽지 않는다. 앞선 시계로 첫 줄을 쓴 뒤 시계가 맞춰진 파일은 그 뒤의 맞는 줄까지 빠지고, `truncated`나 `unreachable`에도 나오지 않는다. 의심하는 까닭 — 같은 함수가
    `audit.chain-started`의 시각에는 이 문제를 따로 다룬다. 앵커 — `crates/orbivisor-api/src/audit.rs::read_dir`.
  - 의문: 웹에서는 최근 200개보다 오래된 기록에 닿지 못하는 때가 있다. 범위가 모두 지금에서 끝나고 `limit`을 보내지 않으며 다음 쪽이 없어, 사용자나 주소로 200개 안까지 좁혀지지 않으면 며칠 전의
    줄을 볼 수 없다. 잘림 안내는 범위를 좁히라고 하지만 좁히면 더 최근 것만 남는다. 앵커 — `web/src/audit/AuditPage.tsx::RANGES`.
  - 의문: 휴대폰 너비의 카드는 노드가 스스로 남긴 항목의 사용자를 `—`로 보여 사용자를 모르는 요청과 같아 보인다. 표와 줄을 연 창은 노드가 스스로 했다고 가른다. 앵커 —
    `web/src/audit/AuditPage.tsx::AuditPage`.
  - 의문: 지금 파일이나 회전한 파일 하나가 UTF-8이 아니면 그 파일까지 읽어야 하는 조회에서 그 노드 전체가 `unreachable`이 된다. 줄 단위로 망가진 것은 건너뛰고 해시 사슬 확인은 같은 파일을 문제로 알리며 이어 간다. 단위 시험
    `stops_at_files_older_than_since_and_skips_newer_than_until`이 오류를 단언해 알고 둔 것일 수 있다. 회전한 파일 자리의 심볼릭 링크도 조회는 따라가고 확인은 따라가지 않는다.
    앵커 — `crates/orbivisor-api/src/audit.rs::read_dir`.
  - 의문: 멈출 때 감사 로그를 닫은 뒤에야 멈추는 배경 작업(전원 관리, 존 확인, 롤링 업그레이드 등)이 그 사이에 남긴 항목은 파일에도 `audit.dropped`에도 남지 않고 경고 한 번뿐이다. 본딩 알림은 같은 까닭으로 먼저
    멈춘다고 주석이 적었다. 앵커 — `crates/orbivisord/src/member.rs::Services::shutdown`, `crates/orbivisor-api/src/audit.rs::Inner::send`.
