# flow-observe

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 89 · 안내서 `docs/guide/flows.md#흐름-보기`

## Purpose

흐름 조회는 관측이 켜진 VM NIC가 남긴 새 연결의 기록을 노드마다 물어 모아 한 표로 보여 준다. 운영자는 누가 누구와 어느 포트로 말하는지,
무엇이 막혔는지를 API·CLI·웹에서 범위와 기간을 골라 본다. 막힌 연결이 이어지면 경보 `flow_denied`로 알 수 있다.

## Requirements

### Requirement: 흐름 조회와 막힘 경보는 모든 노드가 기능을 알릴 때만 받는다

API는 `flow-observe`를 알리지 않은 노드가 하나라도 있으면 `GET /flows`와 `GET /flows/live`, 조건이 `flow_denied`인 경보 규칙의 만들기·바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있을 때의 조회

- **GIVEN** 한 노드가 `flow-observe`를 알리지 않는다
- **WHEN** 관리자가 `GET /flows`와 `GET /flows/live`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 있을 때의 경보 규칙

- **GIVEN** 같은 클러스터다
- **WHEN** 조건이 `{"kind": "flow_denied"}`인 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 흐름 권한이 어디에도 없으면 조회를 거절한다

API는 `network.flows`를 어디에서도 갖지 않은 사용자의 `GET /flows`와 `GET /flows/live`를 빈 목록이 아니라 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: viewer의 조회

- **GIVEN** 사용자의 역할은 `network.flows`가 없는 `viewer`다
- **WHEN** `GET /flows`나 `GET /flows/live`를 부른다
- **THEN** 403이다

#### Scenario: 다른 거절과 겹친다

- **WHEN** 같은 `viewer`가 `GET /flows?limit=0`을 부르거나 범위를 둘 준다
- **THEN** 기간·한도·거르기의 틀린 값은 권한보다 먼저 보아 앞은 400이고, 범위의 수는 권한 뒤에 보아 뒤는 403이다

### Requirement: 흐름 줄은 기록한 VM의 권한으로 거른다

API는 범위에 든 VM 가운데 요청자가 `network.flows`를 가진 VM이 기록한 흐름만 답하고, 그 VM의 수를 `vms`에 담아야 한다(SHALL).

#### Scenario: 폴더에만 권한이 있다

- **GIVEN** VM `a1`은 폴더 `a`에, `b1`은 폴더 `b`에 있고 둘 다 흐름을 기록했으며, 사용자는 폴더 `a`에서만 `operator`다
- **WHEN** 그 사용자가 범위 없이 `GET /flows`를 부른다
- **THEN** 200이고 `a1`이 기록한 줄만 있으며 `vms`는 1이다

#### Scenario: 볼 수 없는 VM을 적었다

- **WHEN** 같은 사용자가 `GET /flows?vm=b1`을 부른다
- **THEN** 404 `not_found`다

#### Scenario: 읽을 수만 있는 VM을 적었다

- **GIVEN** 사용자가 `b1`을 읽을 수 있지만 `b1`의 `network.flows`는 없다
- **WHEN** `GET /flows?vm=b1`을 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 기록한 VM이 지워졌다

- **GIVEN** 흐름을 기록한 VM `b1`을 지웠고 노드에는 그 기록이 남아 있다
- **WHEN** 관리자가 범위 없이 `GET /flows`를 부르거나 `vm`에 `b1`의 옛 id를 적는다
- **THEN** 앞의 답에는 `b1`이 기록한 줄이 없고, 뒤는 404 `not_found`다

### Requirement: 볼 수 없는 상대 VM은 주소만 남긴다

API는 흐름의 상대로 푼 VM이 요청자가 `system.read`로 읽을 수 있는 VM이 아니면 `peer_ref`를 `{"kind": "vm_hidden"}`으로 바꿔 id와 NIC 순번을 지우고 `peer`의 주소는 남겨야 한다(SHALL).

#### Scenario: 상대를 볼 수 있다

- **WHEN** 관리자가 상대가 `b1`인 줄을 조회한다
- **THEN** `peer_ref`는 `kind`가 `vm`이고 `b1`의 `id`와 `nic`가 있다

#### Scenario: 상대를 볼 수 없다

- **GIVEN** 사용자는 폴더 `a`에서만 `operator`이고 `a1`의 상대는 폴더 `b`의 `b1`이다
- **WHEN** 그 사용자가 `GET /flows`를 부른다
- **THEN** 그 줄의 `peer_ref`는 `{"kind": "vm_hidden"}`이고 `peer`는 `10.0.0.8/32` 그대로다

#### Scenario: 상대 VM이 지워졌다

- **GIVEN** `a1`의 흐름이 기록된 뒤 상대 VM `b1`이 지워졌다
- **WHEN** 루트에 모든 권한이 있는 관리자와 그렇지 않은 사용자가 그 줄을 조회한다
- **THEN** 관리자의 답에는 `kind`가 `vm`이고 `b1`의 옛 `id`가 그대로 있으며, 다른 사용자의 답은 `{"kind": "vm_hidden"}`이다

### Requirement: 조회 범위는 하나까지다

API는 `vm`·`folder`·`network`·`security_group` 가운데 둘 이상을 준 조회를 400 `invalid_request`로 거절하고, 하나도 주지 않은 조회는 요청자가 흐름을 볼 수 있는 모든 VM을 범위로 삼아야 한다(SHALL).

#### Scenario: 범위가 둘이다

- **WHEN** `GET /flows?vm=a1&network=lan`을 부른다
- **THEN** 400이고 글은 `give at most one of vm, folder, network, security_group`이다

#### Scenario: 폴더 범위

- **GIVEN** 폴더 `a`에 VM `a1`이 있다
- **WHEN** `GET /flows?folder=<a의 id>`를 부른다
- **THEN** `a1`이 기록한 줄만 있고 `vms`는 1이다
- **AND** `a`의 하위 폴더에 VM이 있으면 그 VM의 줄도 든다

#### Scenario: 없는 대상

- **WHEN** 관리자가 없는 이름으로 `GET /flows?vm=nope`를 부르거나, `folder`·`network`·`security_group`에 없는 대상을 적는다
- **THEN** 404 `not_found`다
- **AND** `folder`는 id만 받으므로 폴더의 이름이나 경로를 적으면 400이다

#### Scenario: VM을 담지 못하는 폴더

- **WHEN** 관리자가 종류가 `network`인 폴더의 id를 `folder`에 적는다
- **THEN** 200이고 `vms`는 0, `rows`는 비어 있다

#### Scenario: VM을 다른 폴더로 옮겼다

- **GIVEN** VM `a1`이 폴더 `a`에서 흐름을 기록한 뒤 폴더 `b`로 옮겨졌다
- **WHEN** `GET /flows?folder=<b의 id>`를 부른다
- **THEN** 지금의 폴더로 VM을 고르므로 옮기기 전에 기록한 줄도 있고, 폴더 `a`로 조회하면 없다

### Requirement: 네트워크와 보안 그룹 범위는 그 NIC가 기록한 줄만 준다

API는 `network`나 `security_group`으로 조회하면 VM의 모든 NIC가 아니라 지금 그 네트워크에 붙었거나 그 그룹을 건 NIC가 기록한 흐름만 답해야 한다(SHALL).

#### Scenario: NIC가 둘인 VM

- **GIVEN** VM `a1`의 NIC 0은 사용자 모드 NAT, NIC 1은 `lan`이고 두 NIC에 기록이 있다
- **WHEN** `GET /flows?network=lan`을 부른다
- **THEN** NIC 1이 기록한 줄만 있다

#### Scenario: 보안 그룹 범위

- **WHEN** `GET /flows?security_group=web`을 부른다
- **THEN** 지금 그룹 `web`을 건 NIC가 기록한 줄만 있다

#### Scenario: 덮는 NIC가 없다

- **GIVEN** 네트워크 `empty`에 붙은 VM NIC가 없다
- **WHEN** `GET /flows?network=empty`를 부른다
- **THEN** 200이고 `rows`는 비어 있으며 노드에 묻지 않는다

### Requirement: 기간 조회는 90일까지이고 정시 칸으로 넓힌다

API는 `GET /flows`의 기간을 `from`·`to`(유닉스 밀리초)로 받아 `to`가 없으면 지금, `from`이 없으면 `to`의 24시간 전으로 두고, `from`이 `to`보다 늦거나 90일을 넘으면 400으로 거절하며, 양 끝을 UTC 정시 칸으로 넓힌 실제 범위를 `from_ms`·`to_ms`로 답해야 한다(SHALL).

#### Scenario: 기간을 주지 않았다

- **GIVEN** 1시간 전과 25시간 전에 기록된 흐름이 있다
- **WHEN** `GET /flows`를 부른다
- **THEN** 1시간 전의 흐름만 있고 `from_ms`는 3,600,000의 배수다

#### Scenario: 앞을 더 길게 묻는다

- **WHEN** 26시간 전을 `from`으로 준다
- **THEN** 같은 열쇠의 25시간 전 기록까지 더한 수가 나온다

#### Scenario: 틀린 기간

- **WHEN** `from`이 91일 전이거나 `from`이 `to`보다 1밀리초 늦다
- **THEN** 둘 다 400이다

#### Scenario: 분 수를 주었다

- **WHEN** `GET /flows?minutes=5`를 부른다
- **THEN** 400이고 글은 `minutes is only for /flows/live`다

#### Scenario: 뒤의 시각을 주었다

- **WHEN** `to`가 지금보다 뒤다
- **THEN** 지금까지로 줄여 읽는다

### Requirement: 지금 흐름은 최근 분 칸만 읽는다

API는 `GET /flows/live`를 받으면 `minutes`(1~60, 기본 60)만큼의 최근 분을 노드 메모리의 분 칸에서만 읽어 분 단위 범위로 답하고, `from`·`to`나 범위를 벗어난 `minutes`는 400으로 거절해야 한다(SHALL).

#### Scenario: 최근 5분

- **WHEN** `GET /flows/live?minutes=5`를 부른다
- **THEN** 200이고 `live`는 true이며 `to_ms - from_ms + 1`은 300,000이다

#### Scenario: 분 칸에 없는 기록

- **GIVEN** 노드가 다시 시작해 분 칸은 비었고 보관에는 기록이 있다
- **WHEN** 그 기록이 든 분을 지금 흐름으로 묻는다
- **THEN** 그 노드의 줄은 없다

#### Scenario: 받지 않는 칸

- **WHEN** `GET /flows/live?from=1`이나 `GET /flows/live?minutes=61`을 부른다
- **THEN** 둘 다 400이다

### Requirement: 기간 조회는 방금 기록한 분까지 한 번씩만 센다

노드는 기간 조회에 보관의 시간 칸과 아직 보관에 쓰지 않은 분 칸을 합쳐 답하고, 보관에 이미 쓴 분은 분 칸에서 다시 세지 않아야 한다(SHALL).

#### Scenario: 일부만 보관에 썼다

- **GIVEN** 한 시간 안의 다섯 분에 연결이 하나씩 기록됐고 앞의 세 분만 보관에 썼다
- **WHEN** 그 시간을 조회한다
- **THEN** 수는 5다

#### Scenario: 노드가 다시 시작했다

- **GIVEN** 다섯 분을 모두 보관에 쓰고 멈춘 노드가 빈 분 칸으로 다시 시작했다
- **WHEN** 그 시간을 조회한다
- **THEN** 수는 그대로 5다

### Requirement: 거르기는 모두 맞는 흐름만 남긴다

API는 `dir`(`in`·`out`), `verdict`(쉼표로 여럿), `proto`(`tcp`·`udp`·`icmp`·`icmpv6`나 번호), `port`를 모두 만족하는 흐름만 남기고, 모르는 값이나 모르는 질의 칸은 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 막힌 것과 막힐 뻔한 것

- **WHEN** `GET /flows?verdict=deny,would_deny`를 부른다
- **THEN** 판정이 `deny`나 `would_deny`인 줄만 있다

#### Scenario: 프로토콜과 포트

- **GIVEN** VM `a1`에 TCP 22번 줄 둘과 TCP 80번 줄 하나가 있다
- **WHEN** `GET /flows?vm=a1&proto=tcp&port=22`를 부른다
- **THEN** 22번 줄 둘만 있다

#### Scenario: 모르는 값

- **WHEN** `proto=sctpx`, `verdict=maybe`, `nope=1`을 각각 준다
- **THEN** 셋 다 400이다

### Requirement: 묶기가 줄에 남길 칸을 정한다

API는 `group_by`의 값에 따라 줄의 열쇠 칸을 `flow`(기본)는 `vm`·`nic`·`dir`·`peer`·`proto`·`port`·`verdict`·`rule` 모두, `peer`는 `vm`·`dir`·`peer`, `port`는 `vm`·`dir`·`proto`·`port`·`verdict`, `vm_pair`는 `vm`·`dir`·`peer`·`proto`·`port`·`verdict`, `rule`은 `dir`·`verdict`·`rule`로 남기고 나머지 칸은 빼야 한다(SHALL).

#### Scenario: 상대마다 묶는다

- **GIVEN** VM `a1`의 두 NIC가 같은 상대 `10.0.0.5`에게서 22번으로 3개, 80번으로 1개의 연결을 받았다
- **WHEN** `GET /flows?group_by=peer&dir=in`을 부른다
- **THEN** 그 상대는 `count`가 4인 한 줄이고 `port`는 없다

#### Scenario: VM 사이로 묶는다

- **WHEN** `group_by=vm_pair`로 묶는다
- **THEN** 줄에 `peer`·`port`·`verdict`는 있고 `nic`와 `rule`은 없다

#### Scenario: 규칙마다 묶는다

- **WHEN** `group_by=rule`로 묶는다
- **THEN** 줄에 `dir`·`verdict`·`rule`은 있고 `vm`과 `peer`는 없다

### Requirement: 같은 열쇠의 기록은 한 줄로 더한다

API와 노드는 묶기가 남긴 칸이 같은 기록을 한 줄로 합쳐 `count`는 더하고 `first_ms`는 가장 이른 것, `last_ms`는 가장 늦은 것, `peer_ref`는 더 늦은 기록에 푼 상대가 있을 때만 그것으로 바꾸며, 하나라도 `sampled`나 `folded`이면 그 표시를 남겨야 한다(SHALL).

#### Scenario: 상대를 달리 푼 두 기록

- **GIVEN** 같은 VM과 상대 주소의 기록이 둘이다: 2개(마지막 100, 상대는 `external`)와 3개(마지막 200, 상대는 `vm`, `sampled`)
- **WHEN** `peer`로 묶는다
- **THEN** 한 줄이고 `count`는 5, `last_ms`는 200, `peer_ref.kind`는 `vm`, `sampled`는 true다

#### Scenario: 늦은 기록에 푼 상대가 없다

- **GIVEN** 같은 열쇠의 기록이 둘이고 마지막 100인 것에는 `peer_ref`가 있고 마지막 200인 것에는 없다
- **WHEN** 한 줄로 합친다
- **THEN** `last_ms`는 200이고 `peer_ref`는 앞 기록의 것이 남는다

### Requirement: 수가 큰 줄부터 한도까지만 준다

API는 줄을 `count`가 큰 것부터, 같으면 `last_ms`가 늦은 것부터 늘어놓아 `limit`(1~10,000, 기본 1,000)줄까지만 답하고, 한도나 노드 답의 상한 16 MiB로 빠진 줄이 있으면 `truncated`를 true로 해야 한다(SHALL).

#### Scenario: 한도를 넘었다

- **GIVEN** 거르기에 맞는 줄이 둘이고 수는 4와 3이다
- **WHEN** `limit=1`로 부른다
- **THEN** 수가 4인 줄 하나만 있고 `truncated`는 true다

#### Scenario: 수가 같은 줄

- **GIVEN** 두 줄의 `count`가 5로 같다
- **WHEN** 조회한다
- **THEN** `last_ms`가 늦은 줄이 앞이다

#### Scenario: 틀린 한도

- **WHEN** `limit=0`을 준다
- **THEN** 400이고 글은 `limit: use 1-10000`이다

#### Scenario: 노드의 답이 너무 크다

- **WHEN** 한 노드가 접은 줄이 16 MiB를 넘는다
- **THEN** 그 노드는 수가 작은 줄을 빼고 답하며 API의 답은 `truncated`가 true다

### Requirement: 위트니스를 뺀 모든 노드의 기록을 합친다

API 노드는 위트니스가 아닌 구성원 노드들의 답을 모아, 어느 노드가 기록했든 열쇠가 같은 줄을 하나로 합쳐 답해야 한다(SHALL).

#### Scenario: 노드를 옮긴 VM

- **GIVEN** VM `web`의 같은 흐름을 옮기기 전에는 `node1`이 2개, 뒤에는 `node2`가 3개 기록했다
- **WHEN** `GET /flows`를 부른다
- **THEN** 한 줄이고 `count`는 5, `first_ms`는 `node1`이 기록한 때다
- **AND** `incomplete_nodes`는 빈 배열이다

#### Scenario: 위트니스가 있다

- **GIVEN** 구성원 가운데 하나가 위트니스다
- **WHEN** 조회한다
- **THEN** 위트니스에는 묻지 않고 `incomplete_nodes`에도 넣지 않는다

### Requirement: 답하지 않은 노드는 이름으로 알린다

API 노드는 오프라인이거나 10초 안에 답하지 않은 다른 노드나 흐름을 읽지 못한 노드가 있어도 조회를 실패로 만들지 않고, 나머지 노드의 줄과 함께 그 노드의 이름을 `incomplete_nodes`에 담아 200으로 답해야 한다(SHALL).

#### Scenario: 한 노드가 읽지 못한다

- **GIVEN** `node1`은 2개, `node2`는 3개를 기록했고 `node2`의 읽기가 실패한다
- **WHEN** `GET /flows?group_by=peer`를 부른다
- **THEN** 200이고 `count`는 2, `incomplete_nodes`는 `["node2"]`다

#### Scenario: 오프라인 노드

- **WHEN** 오프라인으로 표시된 노드가 있다
- **THEN** 그 노드에는 묻지 않고 바로 `incomplete_nodes`에 담는다

#### Scenario: 수집기가 돌지 않는 노드

- **GIVEN** 온라인인 노드에서 흐름 수집기가 돌지 않는다
- **WHEN** 조회한다
- **THEN** 그 노드는 가진 기록만으로(없으면 빈 줄로) 답하고 `incomplete_nodes`에 들지 않는다

### Requirement: 같은 조회는 10초 동안 노드에 다시 묻지 않는다

API 노드는 조회의 답을 서로 다른 것 32개까지 10초 동안 기억해 볼 VM·기간·묶기·거르기·`limit`이 같은 조회를 다시 받으면 노드에 묻지 않고 그 줄로 답하되, 볼 VM과 상대 가리기는 부를 때마다 요청자의 권한으로 셈해야 한다(SHALL).

#### Scenario: 되풀이한 조회

- **WHEN** `GET /flows`를 10초 안에 두 번 부른다
- **THEN** 같은 줄이 나오고 두 번째에는 노드의 읽기가 늘지 않는다

#### Scenario: 답하지 않은 노드가 있던 조회

- **GIVEN** 앞의 답에 `incomplete_nodes`가 있었고 그 노드가 곧 돌아왔다
- **WHEN** 10초 안에 같은 조회를 한다
- **THEN** 앞의 답 그대로 `incomplete_nodes`가 남아 있다

#### Scenario: 볼 VM은 같고 상대의 권한이 다른 두 사람

- **GIVEN** 두 사람이 흐름을 볼 수 있는 VM은 같고 한 사람만 상대 VM을 볼 수 있다
- **WHEN** 둘이 이어서 같은 조회를 한다
- **THEN** 상대를 볼 수 없는 사람의 답에서만 그 상대가 `vm_hidden`이다

#### Scenario: 서로 다른 조회가 많다

- **GIVEN** API 노드가 10초 안에 받은 서로 다른 조회 32개의 답을 기억하고 있다
- **WHEN** 또 다른 조회가 온다
- **THEN** 가장 오래된 답을 버리므로, 버린 조회를 다시 받으면 10초가 지나지 않았어도 노드에 묻는다

### Requirement: 지워진 앞 기간을 물으면 경계를 알린다

조회의 기간이 파일 상한으로 지운 시간에서 시작하면 노드는 그 경계(상한이 마지막으로 지운 시간의 다음 정시)를 함께 답하고, API는 노드들의 경계 가운데 가장 늦은 것을 `truncated_before_ms`로 답해야 한다(SHALL).

#### Scenario: 지운 앞을 물었다

- **GIVEN** 노드가 파일 상한을 지키려고 오래된 시간 칸을 지웠다
- **WHEN** 지운 시간을 포함해 조회한다
- **THEN** 노드의 답에 묻기 시작한 때와 끝난 때 사이의 경계가 있다
- **AND** 그 뒤에 보존 정리가 더 지웠어도 경계는 상한이 지운 자리 그대로다

#### Scenario: 남은 기간만 물었다

- **WHEN** 그 경계부터 뒤만 조회한다
- **THEN** 경계를 알리지 않고, API의 답에는 `truncated_before_ms` 칸이 없다

### Requirement: 막힘 경보는 판정·수·시간으로 정한다

API는 경보 조건 `flow_denied`를 `verdict`(`deny`나 `would_deny`, 기본 `deny`), `min`(1~1,000,000, 기본 1), `within_secs`(60~3,600, 기본 300)로 받고, 범위를 벗어난 값이나 조건 트리(`all`·`any`·`not`)에 넣은 `flow_denied`는 400으로 거절해야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** 조건을 `{"kind": "flow_denied"}`로만 적는다
- **THEN** `verdict`는 `deny`, `min`은 1, `within_secs`는 300이다

#### Scenario: 범위를 벗어났다

- **WHEN** `min`이 0이거나 `within_secs`가 59나 3,601이다
- **THEN** 규칙의 검증이 실패하고 글에 그 칸의 이름이 있다

#### Scenario: 조건 트리에 넣었다

- **WHEN** `any` 안에 `flow_denied`와 `vm_failed`를 함께 넣는다
- **THEN** 규칙의 검증이 실패하고 글은 트리에 넣지 말고 따로 된 규칙으로 두라고 한다

### Requirement: 막힘 경보는 VM이 있는 노드의 분 칸으로 셈한다

VM이 있는 노드는 `flow_denied` 규칙마다 그 VM이 지금부터 `within_secs` 앞의 시각이 든 분부터 기록한 해당 판정의 새 연결 가운데 자기 분 칸에 남은 것을 세어 `min` 이상이면 참으로, 센 수를 경보의 값으로 삼고, 흐름 수집기가 돌지 않으면 값을 모르는 것으로 다뤄야 한다(SHALL).

#### Scenario: 문턱에 닿았다

- **GIVEN** 규칙은 `min`이 3이고 VM `a1`을 고른다
- **WHEN** `a1`의 막힌 연결이 2개였다가 4개가 된다
- **THEN** 2개일 때는 경보가 없고, 4개가 되면 대상이 `a1`이고 `value`가 4인 경보가 켜진다

#### Scenario: 수집기가 돌지 않는다

- **WHEN** 그 노드에서 흐름 수집기가 돌지 않는다
- **THEN** 값을 0으로 보지 않고 모르는 것으로 두며 경보를 켜지 않는다

#### Scenario: 다른 판정과 다른 VM

- **GIVEN** VM 하나에 `deny`가 2개, `would_deny`가 1개 기록됐고 다른 VM에도 `deny`가 있다
- **WHEN** 앞의 VM을 `deny`로 센다
- **THEN** 2다

#### Scenario: 기록이 없는 VM

- **GIVEN** 수집기는 돌고 있고 VM은 관측되지 않아 기록이 없다
- **WHEN** 그 VM을 센다
- **THEN** 값은 모르는 것이 아니라 0이고 경보를 켜지 않는다

#### Scenario: 막힌 뒤에 멈춘 VM

- **GIVEN** `min`만큼 막힌 VM이 `within_secs` 안에 멈췄고 그 노드에 그대로 배치돼 있다
- **WHEN** 노드가 규칙을 평가한다
- **THEN** 도는 VM만 보는 지표 조건과 달리 멈춘 VM도 세어 조건은 참이다

### Requirement: CLI flow list는 기간의 흐름을 표로 보인다

CLI는 `flow list`에서 `--vm`·`--folder`·`--network`·`--security-group` 가운데 하나까지와 `--since`·`--until`(지금에서 뺀 `7d`·`24h` 꼴, 유닉스 밀리초, RFC 3339)을 받아 `GET /flows`로 조회해야 한다(SHALL).

#### Scenario: 지난 7일을 VM 사이로 묶는다

- **WHEN** `flow list --vm web --since 7d --group-by vm-pair`를 실행한다
- **THEN** 조회의 `group_by`는 `vm_pair`이고 `from`은 지금에서 7일을 뺀 유닉스 밀리초다

#### Scenario: 범위가 둘이거나 모르는 묶기다

- **WHEN** `flow list --vm a --folder /x`나 `flow list --group-by nope`를 실행한다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 폴더를 경로로 적었다

- **WHEN** `--folder /prod`를 준다
- **THEN** 그 VM 폴더의 id를 찾아 `folder`로 보내고, 맨 위(`/`)이면 `give a VM folder, not the root`로 끝난다

#### Scenario: CLI가 보지 않는 값

- **WHEN** `flow list --verdict maybe`나 `flow list --limit 0`을 실행한다
- **THEN** 값을 그대로 보내고 서버의 400으로 끝난다

### Requirement: CLI flow top은 지금 흐름을 상대마다 보인다

CLI는 `flow top`에서 `--minutes`(1~60, 기본 10)와 `flow list`와 같은 범위·거르기를 받아 `GET /flows/live`로 조회하고, `--group-by`가 없으면 `peer`로 묶어야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** `flow top --folder /prod --verdict deny --port 22`를 실행한다
- **THEN** `minutes`는 10이고 `verdict`는 `deny`, `port`는 22, `group_by`는 `peer`다

#### Scenario: 받지 않는 인자

- **WHEN** `flow top --minutes 61`이나 `flow top --since 1h`를 실행한다
- **THEN** 인자 오류로 끝난다

### Requirement: CLI는 흐름 표와 빠진 것을 나눠 알린다

CLI의 `flow` 조회 명령은 흐름을 VM·NIC·DIR·PEER·PROTO·PORT·VERDICT·RULE·COUNT·LAST 열의 표로 표준 출력에 쓰고, 답하지 않은 노드·잘림·지워진 앞 기간은 표준 오류의 `warning:` 줄로 알려야 한다(SHALL).

#### Scenario: 놓친 기록이 있는 줄

- **GIVEN** 상대가 `vm_hidden`이고 `sampled`가 true인 TCP 22번 줄이다
- **WHEN** 표로 쓴다
- **THEN** PEER는 `10.0.0.5/32 (vm_hidden)`, PROTO는 `tcp`, PORT는 `22*`다

#### Scenario: 답하지 않은 노드가 있다

- **WHEN** 답의 `incomplete_nodes`가 `["node2"]`다
- **THEN** 표준 오류에 `warning: no answer from node2 — their flows are missing`을 쓰고 표는 그대로 쓴다

#### Scenario: JSON 출력

- **WHEN** `-o json`으로 실행한다
- **THEN** API의 답을 그대로 쓰고 경고 줄은 쓰지 않는다

#### Scenario: 상대마다 묶은 줄

- **GIVEN** `peer`로 묶은 줄이고 상대는 VM이다
- **WHEN** 표로 쓴다
- **THEN** VM과 상대는 이름이 아니라 id이고(PEER는 `10.0.0.5/32 (vm <id>)`), 묶기가 뺀 NIC·PROTO·PORT·VERDICT·RULE은 `-`다

### Requirement: 웹 흐름 화면은 보일 흐름이 없으면 까닭을 적는다

웹의 `/flows` 화면은 사용자가 어디에서도 `network.flows`를 갖지 않았으면 흐름을 묻지 않고, 권한이 없을 때와 `flow-observe`를 모르는 노드가 있음을 알았을 때와 맞는 줄이 없을 때 저마다 까닭을 적은 빈 화면을 보여야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** 노드 하나가 `flow-observe`를 알리지 않는다
- **WHEN** `/flows`를 연다
- **THEN** `이 클러스터는 아직 흐름 관측을 모릅니다`가 보이고 방화벽의 흐름 탭은 없다

#### Scenario: 권한이 없다

- **WHEN** `viewer`가 `/flows`를 연다
- **THEN** `흐름을 볼 권한이 없습니다`가 보인다

#### Scenario: 노드를 읽을 수 없고 서버가 흐름 API를 모른다

- **GIVEN** 사용자가 노드 목록을 읽지 못하고 관측 목록은 `no API at`으로 시작하는 404로 답한다
- **WHEN** `/flows`를 연다
- **THEN** 옛 노드가 있을 때와 같은 빈 화면이다

#### Scenario: 노드 목록을 아직 읽는 중이다

- **GIVEN** 옛 노드가 있지만 노드 목록의 답이 아직 오지 않았다
- **WHEN** 권한이 있는 사용자가 `/flows`를 연다
- **THEN** 흐름을 먼저 물을 수 있고, 그 답이 409 `cluster_upgrading`이거나 노드 목록이 오면 옛 노드가 있을 때의 빈 화면이 된다

#### Scenario: 맞는 줄이 없다

- **WHEN** 답의 `rows`가 비어 있다
- **THEN** 켜진 관측이 없으면 `관측이 꺼져 있습니다`, 있으면 `흐름이 없습니다`와 기간이나 범위를 바꾸라는 안내가 보인다

### Requirement: 웹의 기간이 읽을 칸을 정한다

웹의 `/flows` 화면은 기간이 1시간이면 `GET /flows/live`를 `minutes=60`으로, 24시간(기본)·7일·30일이면 정시로 자른 `from`·`to`를 넣어 `GET /flows`를 부르고, 범위·기간·판정·묶기를 주소의 질의에 두어야 한다(SHALL).

#### Scenario: 기본 화면

- **WHEN** `/flows?vm=<id>`를 연다
- **THEN** `GET /flows`를 `vm=<id>`, `group_by=flow`와 정시의 1밀리초 앞인 `to`로 부른다

#### Scenario: 1시간을 골랐다

- **WHEN** 기간을 1시간으로 바꾼다
- **THEN** `GET /flows/live`를 `minutes=60`으로 부르고 60초마다 다시 읽는다

#### Scenario: 상대마다 묶었다

- **WHEN** 묶기를 상대로 바꾼다
- **THEN** `group_by=peer`로 부르고 표에는 상대 열이 있고 서비스 열은 없다

#### Scenario: 범위가 주소에 있다

- **WHEN** `/flows?network=<id>`를 연다
- **THEN** 대상 고르기에 네트워크 목록이 이름 순으로 있고, 다른 네트워크를 고르면 주소와 조회의 `network`가 그 id로 바뀐다
- **AND** 범위가 VM이면 목록에 템플릿이 없고, 폴더이면 종류가 `vm`과 `workspace`인 것만 있다

### Requirement: 웹은 답의 빈틈과 가려진 상대를 보인다

웹의 흐름 표는 이름을 아는 그룹의 규칙을 `<그룹 이름> #<1부터>`로 옮겨 적고 볼 수 없는 상대는 주소와 `볼 수 없는 VM`으로 적으며, 잘림·답하지 않은 노드·지워진 앞 기간·놓친 기록·접힌 상대가 있으면 표 위에 알려야 한다(SHALL).

#### Scenario: 노드 하나가 답하지 않고 줄이 잘렸다

- **GIVEN** 답의 `incomplete_nodes`가 `["node-b"]`이고 `truncated`가 true이며 `sampled`인 줄이 있다
- **WHEN** 표를 본다
- **THEN** 표 위에 세 알림이 있고 답하지 않은 노드의 알림에 `node-b`가 있다
- **AND** `sampled`인 줄의 연결 수 옆에 `≈`가 있다

#### Scenario: 볼 수 없는 상대

- **WHEN** 상대가 `vm_hidden`이고 주소가 `10.0.0.9/32`다
- **THEN** `10.0.0.9`와 `볼 수 없는 VM`이 보인다

#### Scenario: 그룹의 첫 규칙

- **GIVEN** 줄의 `rule`이 그룹 `ssh`의 0번이다
- **WHEN** 표를 본다
- **THEN** `ssh #1`이다

#### Scenario: 이름을 모르는 그룹과 기본 판정

- **WHEN** 줄의 `rule`이 그룹 목록에 없는 `abcdefabcdef.3`이거나 `default-in`이다
- **THEN** 앞은 0부터 세는 꼬리표 `abcdefabcdef.3` 그대로이고, 뒤는 `기본 들어오기 막기`다

### Requirement: 웹의 묶음 그림은 한 연결을 한 번만 센다

웹의 묶음 그림은 `group_by=vm_pair`와 `limit=10000`으로 읽은 줄을 묶음 상자 사이의 선으로 접으면서, 양쪽이 기록한 연결은 받는 VM의 `in` 줄로 한 번만 세고, 상대가 VM이 아니거나 상대 VM의 줄이 답에 하나도 없으면 `out` 줄로 세야 한다(SHALL).

#### Scenario: 양쪽이 기록했다

- **GIVEN** `web1`의 `out` 줄과 `app1`의 `in` 줄이 같은 연결 10개를 적었다
- **WHEN** 레이블 `tier`로 묶어 그린다
- **THEN** `web`에서 `app`으로 가는 선의 연결 수는 10이다

#### Scenario: 상대가 기록하지 않았다

- **GIVEN** `app1`에서 `db1`로 간 `out` 줄 3개만 있고 `db1`의 줄은 없다
- **WHEN** 그린다
- **THEN** `app`에서 `db`로 가는 선의 연결 수는 3이다

#### Scenario: VM이 너무 많다

- **WHEN** 그림의 VM이 200개를 넘거나 선이 1,000개를 넘는다
- **THEN** 상자의 VM 이름과 선의 서비스 이름표를 빼고, 상자와 연결 수가 큰 선 1,000개까지만 그린다
- **AND** 범위를 좁히라는 알림이 그림 위에 있다

### Requirement: 웹의 묶음 그림은 상자를 고르고 막힌 선을 가린다

웹의 묶음 그림은 VM을 폴더·보안 그룹·레이블(`tier`·`role`·`app`·`k8s.orbivisor.io/role`) 가운데 고른 하나로 상자에 묶고 볼 수 없는 VM·부하 분산기·노드·바깥은 저마다 한 상자로 두며, 판정이 `deny`나 `would_deny`인 줄이 섞인 선을 붉은 끊은 선으로 그려야 한다(SHALL).

#### Scenario: 묶기를 고르지 않았다

- **GIVEN** VM `web1`의 레이블은 `tier=web`, `app1`은 `tier=app`이고 바깥에서 `web1`로, `web1`에서 `app1`로 간 연결이 있다
- **WHEN** `/flows?view=graph`를 연다
- **THEN** 상자 묶기는 레이블 `tier`이고 바깥·`web`·`app` 상자 셋과 선 둘이 있다
- **AND** 네 레이블을 가진 VM이 하나도 없으면 폴더로 묶는다

#### Scenario: 보안 그룹으로 묶는다

- **WHEN** 상자 묶기를 보안 그룹으로 바꾼다
- **THEN** 주소의 `box`가 `security_group`이 되고, VM은 그룹을 건 첫 NIC의 첫 그룹 상자에 들며 그룹이 없는 VM은 `묶음 없음` 상자에 든다

#### Scenario: VM 묶음이 아닌 상대

- **WHEN** 상대가 `vm_hidden`, `lb_monitor`, `node`, `external`인 줄이 하나씩 있다
- **THEN** 볼 수 없는 VM, 부하 분산기, 노드, 바깥 상자가 하나씩 있다
- **AND** 상대가 라우터이거나 풀리지 않았으면 바깥 상자에 든다

#### Scenario: 막힐 뻔한 연결

- **GIVEN** `app1`에서 `db1`로 간 연결을 `db1`이 `would_deny`로 기록했다
- **WHEN** 그린다
- **THEN** `app`에서 `db`로 가는 선만 끊은 선이다

#### Scenario: 서비스가 여럿인 선

- **WHEN** 한 선에 서비스가 다섯이다
- **THEN** 이름표에는 연결 수가 큰 셋과 `+2`가 있다

### Requirement: VM의 모니터 탭에서 그 VM의 흐름을 본다

웹의 VM 상세 모니터 탭은 `network.flows`가 어디엔가 있고 모든 노드가 `flow-observe`를 알거나 노드 목록을 읽을 수 없을 때만 흐름 보기를 내놓고, 그 보기는 그 VM의 흐름만 모니터의 기간으로 읽어야 한다(SHALL).

#### Scenario: 막힌 것만 본다

- **GIVEN** VM `web`의 모니터 탭에서 흐름 보기를 골랐다
- **WHEN** 막힘만 보기를 켠다
- **THEN** `vm=<web의 id>`, `verdict=deny,would_deny`로 조회하고 표에는 VM 열이 없다

#### Scenario: 옛 노드가 있다

- **GIVEN** 노드 하나가 `flow-observe`를 알리지 않는다
- **WHEN** 주소에 `view=flows`를 적어 모니터 탭을 연다
- **THEN** 흐름 보기 단추가 없고 지표가 보인다

#### Scenario: 기간이 1년이다

- **WHEN** 모니터의 기간이 1년이다
- **THEN** 흐름은 지난 30일을 읽는다

#### Scenario: 노드 목록을 읽을 수 없다

- **GIVEN** 사용자가 노드 목록을 읽지 못하고 클러스터에는 옛 노드가 있다
- **WHEN** 흐름 보기를 고른다
- **THEN** 단추는 있지만 조회가 409 `cluster_upgrading`이라 `이 클러스터는 아직 흐름 관측을 모릅니다`가 보인다

#### Scenario: 이 VM에는 권한이 없다

- **GIVEN** 사용자의 `network.flows`는 다른 VM에만 있고 이 VM은 읽을 수만 있다
- **WHEN** 흐름 보기를 고른다
- **THEN** 조회가 403이라 `흐름을 볼 권한이 없습니다`가 보인다

#### Scenario: 흐름 화면으로 간다

- **WHEN** 흐름 보기의 링크 `흐름 화면에서`를 누른다
- **THEN** `/flows?vm=<이 VM의 id>`가 열린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 흐름 조회와 막힘 경보는 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/flows.rs::answer` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FLOW_OBSERVE` | `crates/orbivisor-api/tests/flows.rs::flows_wait_for_every_node` | 시험 |
| 흐름 권한이 어디에도 없으면 조회를 거절한다 | `crates/orbivisor-api/src/flows.rs::resolve_scope` `crates/orbivisor-api/src/authz/mod.rs::require_anywhere` | `crates/orbivisor-api/tests/flows.rs::flows_follow_network_flows_per_vm` | 시험 |
| 흐름 줄은 기록한 VM의 권한으로 거른다 | `crates/orbivisor-api/src/flows.rs::resolve_scope` `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/flows.rs::flows_follow_network_flows_per_vm` | 시험 |
| 볼 수 없는 상대 VM은 주소만 남긴다 | `crates/orbivisor-api/src/flows.rs::hide_peers` `crates/orbivisor-types/src/flow.rs::PeerKind` | `crates/orbivisor-api/tests/flows.rs::flows_follow_network_flows_per_vm` | 시험 |
| 조회 범위는 하나까지다 | `crates/orbivisor-api/src/flows.rs::resolve_scope` `crates/orbivisor-types/src/flow_watch.rs::watch_vms` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` | 시험 |
| 네트워크와 보안 그룹 범위는 그 NIC가 기록한 줄만 준다 | `crates/orbivisor-api/src/flows.rs::resolve_scope` `crates/orbivisor-types/src/flow_watch.rs::watch_nics` `crates/orbivisor-types/src/flow.rs::admits` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` `crates/orbivisor-types/src/flow_watch.rs::observed_nics_table` | 시험 |
| 기간 조회는 90일까지이고 정시 칸으로 넓힌다 | `crates/orbivisor-api/src/flows.rs::answer` `crates/orbivisor-api/src/flows.rs::list_flows` `crates/orbivisor-api/src/flows.rs::MAX_RANGE_MS` `crates/orbivisor-api/src/flows.rs::DEFAULT_RANGE_MS` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` | 시험 |
| 지금 흐름은 최근 분 칸만 읽는다 | `crates/orbivisor-api/src/flows.rs::live_flows` `crates/orbivisor-api/src/flows.rs::answer` `crates/orbivisord/src/flows/query.rs::flows` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` `crates/orbivisord/src/flows/query.rs::live_and_recent_read_the_minutes` `crates/orbivisord/src/flows/query.rs::flushed_and_unflushed_minutes_are_counted_once` | 시험 |
| 기간 조회는 방금 기록한 분까지 한 번씩만 센다 | `crates/orbivisord/src/flows/query.rs::flows` `crates/orbivisord/src/flows/query.rs::FlowNode` | `crates/orbivisord/src/flows/query.rs::flushed_and_unflushed_minutes_are_counted_once` | 시험 |
| 거르기는 모두 맞는 흐름만 남긴다 | `crates/orbivisor-api/src/flows.rs::parse_proto` `crates/orbivisor-api/src/flows.rs::parse_verdicts` `crates/orbivisor-api/src/flows.rs::FlowsParams` `crates/orbivisor-types/src/flow.rs::admits` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` `crates/orbivisor-types/src/flow.rs::filters_and_counts` | 시험 |
| 묶기가 줄에 남길 칸을 정한다 | `crates/orbivisor-types/src/flow.rs::FlowGroupBy` `crates/orbivisor-types/src/flow.rs::FlowRow` | `crates/orbivisor-types/src/flow.rs::rows_group_merge_and_sort` `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` | 시험 |
| 같은 열쇠의 기록은 한 줄로 더한다 | `crates/orbivisor-types/src/flow.rs::absorb` `crates/orbivisor-types/src/flow.rs::FlowRows` | `crates/orbivisor-types/src/flow.rs::rows_group_merge_and_sort` | 시험 |
| 수가 큰 줄부터 한도까지만 준다 | `crates/orbivisor-types/src/flow.rs::finish` `crates/orbivisor-api/src/flows.rs::get_or_fill` `crates/orbivisor-api/src/flows.rs::answer` `crates/orbivisor-peer/src/flows.rs::MAX_FLOWS_REPLY_BYTES` `crates/orbivisord/src/flows/query.rs::flows` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` `crates/orbivisor-types/src/flow.rs::rows_group_merge_and_sort` | 시험 |
| 위트니스를 뺀 모든 노드의 기록을 합친다 | `crates/orbivisor-api/src/flows.rs::ask_all` `crates/orbivisor-api/src/flows.rs::gather_flows` `crates/orbivisor-peer/src/flows.rs::ReadFlowsRequest` | `crates/orbivisor-api/tests/two_nodes.rs::flows_of_both_nodes_are_merged` | 시험 |
| 답하지 않은 노드는 이름으로 알린다 | `crates/orbivisor-api/src/flows.rs::ask_all` `crates/orbivisor-api/src/flows.rs::FLOWS_TIMEOUT` `crates/orbivisor-peer/src/client.rs::read_flows` `crates/orbivisor-peer/src/server.rs::read_flows` | `crates/orbivisor-api/tests/two_nodes.rs::flows_of_both_nodes_are_merged` `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` | 시험 |
| 같은 조회는 10초 동안 노드에 다시 묻지 않는다 | `crates/orbivisor-api/src/flows.rs::FlowsCache` `crates/orbivisor-api/src/flows.rs::CACHE_MAX` `crates/orbivisor-api/src/flows.rs::get_or_fill` `crates/orbivisor-api/src/flows.rs::answer` | `crates/orbivisor-api/tests/flows.rs::flows_are_grouped_filtered_and_scoped` | 시험 |
| 지워진 앞 기간을 물으면 경계를 알린다 | `crates/orbivisord/src/flows/store.rs::truncated_before` `crates/orbivisord/src/flows/store.rs::read` `crates/orbivisor-api/src/flows.rs::gather_flows` | `crates/orbivisord/src/flows/store_tests.rs::the_file_stays_within_its_cap_over_repeated_months` | 시험 (실기 미확인) |
| 막힘 경보는 판정·수·시간으로 정한다 | `crates/orbivisor-types/src/alert.rs::AlertCondition` `crates/orbivisor-types/src/alert.rs::FlowDeniedVerdict` `crates/orbivisor-types/src/alert/tree.rs::validate` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-types/src/alert.rs::flow_denied_condition` | 시험 |
| 막힘 경보는 VM이 있는 노드의 분 칸으로 셈한다 | `crates/orbivisor-api/src/alerts/engine.rs::observe` `crates/orbivisord/src/flows/query.rs::recent` `crates/orbivisor-peer/src/flows.rs::FlowSource` | `crates/orbivisor-api/tests/flows.rs::flow_denied_alerts_follow_the_collector` `crates/orbivisord/src/flows/query.rs::live_and_recent_read_the_minutes` | 시험 |
| CLI flow list는 기간의 흐름을 표로 보인다 | `crates/orbivisorctl/src/flow.rs::ReadArgs` `crates/orbivisorctl/src/flow.rs::ListArgs` `crates/orbivisorctl/src/flow.rs::read_query` `crates/orbivisorctl/src/flow.rs::filter_query` `crates/orbivisorctl/src/metrics.rs::time_ms` | `crates/orbivisorctl/src/flow.rs::parsing` | 시험 |
| CLI flow top은 지금 흐름을 상대마다 보인다 | `crates/orbivisorctl/src/flow.rs::TopArgs` `crates/orbivisorctl/src/flow.rs::flow` | — | 코드 |
| CLI는 흐름 표와 빠진 것을 나눠 알린다 | `crates/orbivisorctl/src/flow.rs::print_flows` `crates/orbivisorctl/src/flow.rs::flow_row` `crates/orbivisorctl/src/flow.rs::peer_cell` | — | 코드 |
| 웹 흐름 화면은 보일 흐름이 없으면 까닭을 적는다 | `web/src/flows/FlowsPage.tsx::FlowsPage` `web/src/flows/feature.ts::useClusterFeature` `web/src/flows/api.ts::isOldServer` `web/src/flows/FirewallHeader.tsx::useFirewallTabs` | `web/src/flows/FlowsPage.test.tsx` | 시험 |
| 웹의 기간이 읽을 칸을 정한다 | `web/src/flows/model.ts::flowQuery` `web/src/flows/model.ts::periodOf` `web/src/flows/scope.tsx::useScopeTargets` `web/src/flows/api.ts::useFlows` `web/src/flows/FlowTable.tsx::FlowTable` | `web/src/flows/FlowsPage.test.tsx` `web/src/flows/model.test.ts` | 시험 |
| 웹은 답의 빈틈과 가려진 상대를 보인다 | `web/src/flows/model.ts::responseBadges` `web/src/flows/model.ts::peerLabel` `web/src/flows/model.ts::ruleLabel` `web/src/flows/bands.tsx::Badges` `web/src/flows/FlowTable.tsx::FlowTable` | `web/src/flows/FlowsPage.test.tsx` `web/src/flows/model.test.ts` | 시험 |
| 웹의 묶음 그림은 한 연결을 한 번만 센다 | `web/src/flows/model.ts::buildGraph` `web/src/flows/model.ts::GRAPH_MAX_VMS` `web/src/flows/model.ts::GRAPH_MAX_EDGES` `web/src/flows/FlowsPage.tsx::FlowsPage` | `web/src/flows/model.test.ts` `web/src/flows/FlowsPage.test.tsx` | 시험 |
| 웹의 묶음 그림은 상자를 고르고 막힌 선을 가린다 | `web/src/flows/model.ts::buildGraph` `web/src/flows/model.ts::groupOf` `web/src/flows/model.ts::labelKeys` `web/src/flows/model.ts::EDGE_LABELS` `web/src/flows/FlowsPage.tsx::GraphView` `web/src/flows/FlowGraph.tsx::FlowGraph` | `web/src/flows/model.test.ts` `web/src/flows/FlowsPage.test.tsx` `web/src/flows/FlowGraph.test.tsx` | 시험 |
| VM의 모니터 탭에서 그 VM의 흐름을 본다 | `web/src/vms/VmMetrics.tsx::VmMetrics` `web/src/flows/VmFlowsView.tsx::VmFlowsView` `web/src/flows/model.ts::periodOfRange` | `web/src/vms/VmMetrics.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-flow-sg-design.md` 6.5절(노드에 묻고 합치기)·9.4절(경보)·11절(웹)·12절(권한)·14.1절(기능 표시)이
  틀을 정했고, 계획 89의 단계 89-5가 조회·경보·CLI를, 89-8이 웹을 만들었다. 89-5는 설계의 묶기 `group`을 `rule`로 바꾸고 캐시를 `limit`줄까지로
  줄였으며, 89-9는 실험실에서 막힌 선이 그림에 드러나지 않는 것을 찾아 `vm_pair`의 열쇠에 판정을 더했다.
- **실기 확인**: 계획 89의 "89-9 실험실 확인"이 두 노드의 조회, 경보 `flow_denied`(`would_deny`와 `deny`), 웹 화면을 통과로 적었다. 같은 표의 "보관" 줄은
  보존·파일 상한·하루 정리를 "실행 안 함"이라고 적어, 파일 상한이 지운 뒤에만 일어나는 "지워진 앞 기간을 물으면 경계를 알린다"에 `(실기 미확인)`을 붙였다(대장 `U-105`).
  x86 탐침이 남았다는 완료 기준에는 두 노드에 걸친 VM의 흐름을 한 질의로 합치는 것도 들지만, 실험실(aarch64)은 통과라 표시하지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/flows.md` 지켜보기와 경보, 설계 9.4절 — VM의 노드가 `flow_denied`를 1분마다 평가한다 — 경보 엔진은 다른 상태 규칙과 함께 5초마다
    평가한다. 1분인 것은 세는 칸의 단위다(조건 트리를 거절하는 오류 글도 `once a minute`라고 적는다). 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::AlertEngineConfig`.
  - `docs/guide/flows.md` 흐름 보기 — 답이 `{rows, truncated, incomplete_nodes, truncated_before_ms?}`다 — 코드에는 `from_ms`·`to_ms`·`live`·`group_by`·`vms`도 있다.
  - 같은 절 — 접힌 상대(`folded`)를 CLI도 `/`로 표시한다 — CLI의 표에는 `sampled`의 `*`만 있고, 접힌 것은 PEER의 앞자리 길이로만 드러난다. 앵커 — `crates/orbivisorctl/src/flow.rs::flow_row`.
  - 설계 10절 — `GET /flows/live`가 `vm`만 받고 묶기에 `group`이 있다 — 코드는 `GET /flows`와 같은 범위·거르기를 받고 묶기는 `rule`이다.
  - `docs/guide/flows.md` 흐름 보기 — `truncated`는 노드 답 상한(16 MiB)으로 줄이 빠진 표시다 — 코드는 줄이 `limit`을 넘어 빠져도 true다. 앵커 —
    `crates/orbivisor-api/src/flows.rs::get_or_fill`.
  - 같은 절 — `rule`의 값이 그룹 규칙·`default-in`·`default-out`·`observe`다 — 코드에는 `missing`(없는 그룹이 낀 NIC의 끝 나가기 막기)도 있다(대장 `D-987`).
    앵커 — `crates/orbivisor-types/src/flow.rs::RuleRef`.
  - 설계 6.5절 — 노드에 묻는 `ReadFlows`가 `limit`을 받는다 — 노드는 `limit`을 모른 채 16 MiB까지 답하고 API 노드가 합친 뒤 자른다. 앵커 —
    `crates/orbivisor-types/src/flow.rs::FlowQuery`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 흐름 조회와 막힘 경보는 모든 노드가 기능을 알릴 때만 받는다: 경보 규칙 바꾸기(만들기만 단언한다).
  - 흐름 권한이 어디에도 없으면 조회를 거절한다: "다른 거절과 겹친다".
  - 흐름 줄은 기록한 VM의 권한으로 거른다: "읽을 수만 있는 VM을 적었다", "기록한 VM이 지워졌다".
  - 볼 수 없는 상대 VM은 주소만 남긴다: "상대 VM이 지워졌다".
  - 조회 범위는 하나까지다: 오류 글, 하위 폴더, 없는 폴더·네트워크·보안 그룹, 폴더의 이름이나 경로, "VM을 담지 못하는 폴더", "VM을 다른 폴더로 옮겼다".
  - 네트워크와 보안 그룹 범위는 그 NIC가 기록한 줄만 준다: "보안 그룹 범위"(그룹이 덮는 NIC의 셈만 단언하고 조회에 잇는 것은 코드다), "덮는 NIC가 없다".
  - 기간 조회는 90일까지이고 정시 칸으로 넓힌다: 오류 글, "뒤의 시각을 주었다".
  - 지금 흐름은 최근 분 칸만 읽는다: 기본 60분.
  - 거르기는 모두 맞는 흐름만 남긴다: 번호로 적은 `proto`.
  - 묶기가 줄에 남길 칸을 정한다: `port` 묶기의 칸.
  - 같은 열쇠의 기록은 한 줄로 더한다: `folded`, "늦은 기록에 푼 상대가 없다".
  - 수가 큰 줄부터 한도까지만 준다: 기본 1,000줄, 오류 글, "노드의 답이 너무 크다".
  - 위트니스를 뺀 모든 노드의 기록을 합친다: "위트니스가 있다".
  - 답하지 않은 노드는 이름으로 알린다: 10초 한도(다른 노드에 묻는 데만 있고 자기 읽기에는 없다), "오프라인 노드", "수집기가 돌지 않는 노드".
  - 같은 조회는 10초 동안 노드에 다시 묻지 않는다: 10초라는 값, "답하지 않은 노드가 있던 조회", "볼 VM은 같고 상대의 권한이 다른 두 사람", "서로 다른 조회가 많다".
  - 지워진 앞 기간을 물으면 경계를 알린다: API가 노드들의 경계 가운데 가장 늦은 것을 고르는 것과 칸을 빼는 것(시험은 노드의 보관만 본다).
  - 막힘 경보는 판정·수·시간으로 정한다: API의 400(타입의 검증만 단언한다), `min`의 위쪽 끝, 트리를 거절하는 글의 뒷부분.
  - 막힘 경보는 VM이 있는 노드의 분 칸으로 셈한다: 엔진이 `within_secs`를 시작 시각으로 바꾸는 것(시험의 가짜 출처는 그 값을 보지 않는다), "막힌 뒤에 멈춘 VM".
  - CLI flow list는 기간의 흐름을 표로 보인다: `--since`를 `from`으로 옮기기(시각 풀기는 `crates/orbivisorctl/src/metrics.rs`의 시험이 본다), "폴더를 경로로 적었다",
    "CLI가 보지 않는 값".
  - 웹 흐름 화면은 보일 흐름이 없으면 까닭을 적는다: 권한이 없을 때 묻지 않는 것(시험은 빈 화면의 글만 본다), "노드 목록을 아직 읽는 중이다", "맞는 줄이 없다"의 관측이
    켜져 있을 때.
  - 웹의 기간이 읽을 칸을 정한다: 60초마다 다시 읽기, 7일과 30일, "범위가 주소에 있다"의 대상 목록.
  - 웹의 묶음 그림은 한 연결을 한 번만 센다: 선 1,000개의 상한, 상한을 넘었을 때의 이름표와 알림.
  - 웹의 묶음 그림은 상자를 고르고 막힌 선을 가린다: 선의 색(끊은 선만 단언한다), 폴더로 묶는 기본값, "보안 그룹으로 묶는다", 라우터인 상대, "서비스가 여럿인 선".
  - VM의 모니터 탭에서 그 VM의 흐름을 본다: 어디에도 권한이 없을 때, "기간이 1년이다", "노드 목록을 읽을 수 없다", "이 VM에는 권한이 없다".
- **다루지 않는 것**:
  - 관측의 범위·기간·상한과 웹의 관측 카드·띠, CLI `flow watch` — `flow-watches`
  - 기록 줄과 상한, 수집기, 상대 풀기, 칸 접기(`folded`)와 놓친 기록(`sampled`)의 셈, 보관에 쓰기와
    보존 기간·파일 상한으로 지우고 경계를 남기기, `[flows]` 설정 — `flow-collect`
  - 흐름에서 제안을 셈하고 적용하는 것과 CLI `flow suggest`·`flow suggestion` — `flow-suggestions`
  - 규칙 맞은 수 `GET /security-groups/{key}/hits`와 저장하기 전에 돌려 보기 — `security-groups`
  - 경보 규칙의 틀(대상 고르기·지속 시간·심각도) — `alert-rules`, 웹의 규칙 편집기 — `alert-rule-builder`, 켜진 경보의 목록과 알림 — `alerts`
  - 내장 역할이 가진 권한과 섞인 판의 역할 쓰기 — `permissions`, 폴더에서 내려오는 권한의 셈 — `effective-permissions`
  - 토큰의 범위와 울타리 — `api-tokens`, 관측과 제안의 구독 — `watch-stream`, 노드의 기능 표시 — `version-compat`
  - VM 모니터 탭의 지표 — `metrics-history`, AI 도우미의 읽기 도구 `flows` — `ai-tools`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: CLI 표의 RULE 칸이 의도한 꼴로 나오지 않는다. 지금 동작 — API는 `rule`을 글자(`<그룹 id 끝 12자>.<0부터>`)로 주는데 CLI는 객체일 때만
    `<그룹>#<1부터>`로 바꾸므로 0부터 세는 꼬리표가 그대로 찍힌다. 의심하는 까닭 — 함수의 설명과 시험이 1부터 세는 꼴을 말하고(시험은 API가 주지 않는 객체를 넣는다),
    웹의 표와 맞은 수의 답은 1부터 센다. 앵커 — `crates/orbivisorctl/src/flow.rs::rule_cell`, `crates/orbivisor-types/src/flow.rs::RuleRef`,
    `crates/orbivisor-api/src/flows.rs::RuleHits`.
  - 결함 의심: 웹 `/flows`에서 범위의 종류를 고르면 "볼 수 있는 VM 모두"로 되돌아간다. 지금 동작 — 종류를 바꾸면 대상이 빈 범위를 주소에 쓰는데 주소를 읽는
    쪽은 빈 값을 범위로 보지 않는다. 그래서 대상 고르기와 `범위의 대상을 고르세요.`가 나타나지 않고, 범위는 주소에 id가 있을 때만 좁혀진다. 의심하는 까닭 —
    안내서와 설계 11절이 화면의 범위 고르기를 말하고, 대상이 빈 때의 글과 갈래가 코드에 따로 있다. 웹 시험은 주소로만 범위를 준다. 앵커 —
    `web/src/flows/model.ts::scopeOf`, `web/src/flows/model.ts::writeScope`, `web/src/flows/scope.tsx::ScopePicker`.
  - 결함 의심(대장 `Q-1380`): 보내는 쪽에서 막힌 연결이 묶음 그림에서 빠질 수 있다. 지금 동작 — `out` 줄을 버릴지를 그 연결이 아니라 상대 VM의 줄이 답에 하나라도 있는지로
    정한다. 나가다 막힌 연결은 받는 쪽에 `in` 줄이 없는데도 상대가 다른 흐름을 남겼으면 선이 없고, 상대가 막힘만 기록하거나 `in` 줄이 한도로 빠진 때의 허용된
    연결도 같다. 표에는 나온다. 의심하는 까닭 — 주석은 상대가 기록했으면 그쪽 `in` 줄이 같은 흐름이라고 전제하고, 89-9는 막힌 선이 그림에 드러나지 않는 것을
    고쳤다. 앵커 — `web/src/flows/model.ts::buildGraph`.
  - 결함 의심: 웹 폼의 기본값으로 만든 `flow_denied` 규칙은 한 번 막힌 것을 늦게 알리거나 알리지 못한다. 지금 동작 — 폼의 기본은 `within_secs` 300에 지속 시간
    300초다. 한 번의 막힘은 300~360초 동안만 참이라 5분쯤 뒤에 켜지고, 첫 평가가 막힌 분을 넘기면 300초를 채우기 전에 거짓이 되어 켜지지 않는다. 의심하는 까닭 —
    `min`의 기본이 1이고, API의 `for_secs` 기본은 0이라 안내서의 예로 만든 규칙은 바로 켜진다. 폼은 `alert-rule-builder`의 몫이다. 앵커 —
    `web/src/alerts/rules.ts::emptyRuleForm`, `crates/orbivisor-types/src/alert.rs::advance`.
  - 결함 의심: `within_secs`가 3,540을 넘으면 세는 창이 적은 값보다 짧아질 수 있다. 지금 동작 — 시작 시각이 든 분까지 61개 분이 필요할 수 있는데 분 칸은 가장 새
    분을 넣어 60개다. 3,600이면 많게는 1분이 모자란다. 의심하는 까닭 — 조건의 설명은 1분 칸 단위로 올린다고 한다. 앵커 —
    `crates/orbivisord/src/flows/aggregate.rs::MINUTES`, `crates/orbivisord/src/flows/query.rs::recent`.
  - 결함 의심: `from`이 64비트 정수의 아래 끝에 가까우면 90일 검사가 넘침으로 지나갈 수 있다. 지금 동작 — `to`에서 `from`을 넘침 확인 없이 빼고, 배포 빌드의 넘침
    확인을 켠 곳을 찾지 못했다. 400 대신 200과 뜻 없는 `from_ms`가 나올 수 있고 권한 거르기에는 영향이 없다. 의심하는 까닭 — 같은 함수가 90일을 넘는 기간을
    400으로 거절한다. 맞은 수의 조회도 같은 셈이다. 앵커 — `crates/orbivisor-api/src/flows.rs::answer`, `crates/orbivisor-api/src/flows.rs::security_group_hits`.
  - 대장 `Q-1357`: 분 칸의 합이 가득 찬 노드에서는 수집기가 도는 것으로 보여 `flow_denied`가 값을 모른다고 하지 않고 0으로 셈한다. 뿌리는 `flow-collect`에 있다.
  - 대장 `Q-1273`: 노드 줄이 없는 관측이 켜져 있으면 `/flows`와 VM 모니터의 흐름 보기가 오류 화면이 될 수 있다. 이 스펙의 웹 요구사항은 그 상태가 아닐 때의 것이다.
  - 대장 `Q-923`: 볼 수 없는 VM을 `vm`에 id로 적으면 404 글에 그 이름이 담긴다.
  - 의문(대장 `Q-1276`과 뿌리가 같다): `folder`·`network`·`security_group`에 적은 것이 없으면 404이고, 있지만 볼 수 없으면 빈 200이다. 있는지만 보고 그 대상의 읽기
    권한은 보지 않는다. 설계 10절은 볼 수 없는 VM의 줄이 빠진다고만 하고 둘을 견줄 수 있다는 것은 다루지 않았다. 앵커 — `crates/orbivisor-api/src/flows.rs::resolve_scope`.
  - 의문(대장 `Q-808`): 합쳐서 지운 폴더의 id로 조회하면 404다. 관측 쪽은 `flow-watches`가 다룬다.
  - 의문: 네트워크·보안 그룹 범위는 지금의 NIC 순번으로 지난 기록을 거른다. NIC를 빼 순번이 당겨지거나 NIC를 다른 네트워크로 옮기면 지난 줄이 지금 NIC의 것으로
    읽히거나 빠질 수 있다. 앵커 — `crates/orbivisor-api/src/flows.rs::resolve_scope`, `crates/orbivisor-types/src/flow_watch.rs::watch_nics`.
  - 의문: 상대 가리기는 VM만 본다. 상대가 부하 분산기·라우터·노드이면 요청자가 그것을 볼 수 없어도 `peer_ref.id`가 남는다. 설계 12절은 VM만 말하므로 뜻한
    것일 수 있다. 앵커 — `crates/orbivisor-api/src/flows.rs::hide_peers`.
  - 의문: VM이 다른 노드로 옮겨 가거나 데몬이 다시 시작하면 `flow_denied`의 셈은 빈 분 칸에서 다시 시작한다(보관은 읽지 않는다). 앞뒤로 나뉜 막힘은 `min`에 닿지
    않을 수 있다. 앵커 —
    `crates/orbivisor-api/src/alerts/engine.rs::observe`, `crates/orbivisord/src/flows/query.rs::recent`.
  - 의문: 보존 기간(기본 30일)으로 지운 앞을 물어도 답은 알리지 않는다. 90일을 물으면 남은 30일만 답하면서 `truncated_before_ms`가 없다. 안내서와 칸의 설명은 파일
    상한만 말하므로 뜻한 것일 수 있다. 앵커 — `crates/orbivisord/src/flows/store.rs::truncated_before`, `crates/orbivisord/src/flows/store.rs::prune`.
  - 의문: 켜진 `flow_denied` 경보의 값(막힌 연결 수)은 `network.flows` 없이 보인다. 경보 목록은 대상 VM의 `alert.read`만 본다. 설계 12절은 흐름을 지표보다 민감하게
    보아 권한을 따로 두었지만 경보의 값은 다루지 않았다. 목록은 `alerts`의 몫이다. 앵커 — `crates/orbivisor-api/src/alerts/mod.rs::list_alerts`,
    `crates/orbivisor-api/src/alerts/mod.rs::subject_owner`.
