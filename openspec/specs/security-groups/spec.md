# security-groups

> 기준 main `0f8586d5` (2026-12-28) · 도메인 network · 계보 계획 26, 66, 89, 102, 120, 177 · 안내서 `docs/guide/network.md#vm-방화벽-보안-그룹`

## Purpose

보안 그룹은 VM NIC에 거는 순서 있는 방화벽 규칙 묶음이다. 운영자가 그룹을 만들어 NIC에 걸면 노드와 OVN이 그 규칙으로 거른다.
막지 않고 기록만 하는 모드, 규칙마다 맞은 수, 저장 전 돌려 보기와 통신 확인으로 규칙을 좁히기 전에 결과를 볼 수 있다.

## Requirements

### Requirement: 보안 그룹은 이름과 순서 있는 규칙 목록으로 만든다

API는 `POST /security-groups`의 이름이 이름 규칙에 맞고 설명이 200자, 규칙이 200개를 넘지 않을 때만 그룹을 만들어 201로 답하고 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 규칙이 없는 그룹

- **WHEN** 규칙 없이 `closed`를 만든다
- **THEN** 201이고 `spec`은 `{"rules": []}`다

#### Scenario: 한도와 모르는 칸

- **WHEN** 설명 201자, 규칙 201개, 이름 `Bad_Name`, 모르는 칸 `colour` 가운데 하나를 담아 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 이미 있는 이름

- **WHEN** 있는 그룹 `web`과 같은 이름으로 만든다
- **THEN** 409 `name_taken`이다

### Requirement: 규칙마다 포트와 주소의 꼴을 확인한다

API는 규칙의 포트가 tcp·udp에서 1~65535의 하나나 범위이고 원격 CIDR에 접두사 밖 비트가 없으며 `icmp`는 IPv4, `icmpv6`는 IPv6 원격과만 쓰일 때 받고, 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 포트와 프로토콜

- **WHEN** 둘째 규칙이 `protocol: icmp`에 `ports: "22"`다
- **THEN** 400 `invalid_request`이고 메시지에 `rule 2`가 있다(번호는 1부터)

#### Scenario: 주소

- **WHEN** `remote`가 `10.0.0.1/8`이다
- **THEN** 400이다
- **AND** 접두사를 뺀 `10.0.0.1`은 `/32`로 받는다

### Requirement: 그룹의 권한은 든 폴더를 따른다

API는 그룹을 만들 때 넣을 폴더(없으면 루트)의 `network.config`를, `PATCH /security-groups/{key}`와 `DELETE /security-groups/{key}`에는 그 그룹의 `network.config`를 요구하고 `GET /security-groups`에는 볼 수 있는 그룹만 담아야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 역할이 `operator`인 사용자
- **WHEN** 그룹을 만들거나 지운다
- **THEN** 403이다
- **AND** `viewer`는 `GET /security-groups`와 `GET /security-groups/{key}`(이름이나 id)를 읽는다

#### Scenario: 폴더에 만들기와 섞인 판

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있다
- **WHEN** `spec.folder`를 담아 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 폴더를 정하지 않았다

- **GIVEN** 루트의 `network.config`는 없고 작업 공간 `team-a`의 `network.config`만 있는 사용자
- **WHEN** `spec.folder` 없이 만든다
- **THEN** 400 `folder_required`다
- **AND** 볼 수 없는 작업 공간을 `spec.folder`로 주면 404다

### Requirement: 바꾸기는 준 칸만 바꾼다

API는 `PATCH /security-groups/{key}`에서 준 `description`·`rules`·`mode`만 바꾸고 `If-Match`가 지금 revision과 다르면 412 `revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 규칙만 바꾼다

- **WHEN** `rules`만 보낸다
- **THEN** 200이고 규칙 전체가 바뀌며 설명은 그대로다

#### Scenario: 설명을 지운다

- **WHEN** `description`을 빈 글로 보낸다
- **THEN** `spec`에서 설명이 없어진다

#### Scenario: 옛 revision

- **WHEN** 옛 revision을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 계속 바뀌는 그룹

- **GIVEN** `If-Match`가 없다
- **WHEN** 쓰는 사이 그룹이 바뀌는 일이 10번 이어진다
- **THEN** 409 `busy`다

#### Scenario: 바꿀 수 없는 칸

- **WHEN** 본문에 `folder`·`name`·`labels` 가운데 하나를 담는다
- **THEN** 400이다

#### Scenario: 바뀐 것이 없다

- **WHEN** 지금과 같은 `rules`를 보낸다
- **THEN** 200이고 쓰지 않아 revision이 그대로다

### Requirement: 쓰이는 그룹은 지우지 않는다

API는 VM(템플릿 포함)의 NIC가 걸었거나 다른 그룹의 규칙이 원격 그룹으로 가리키는 그룹의 지우기를 409 `security_group_in_use`로 거절해야 한다(SHALL).

#### Scenario: VM이 쓴다

- **WHEN** VM `vm1`의 NIC가 건 `web`을 지운다
- **THEN** 409 `security_group_in_use`다
- **AND** VM을 지운 뒤에는 204다

#### Scenario: 다른 그룹이 가리킨다

- **GIVEN** `db`의 1번 규칙이 원격 그룹 `app`을 가리킨다
- **WHEN** `app`을 지운다
- **THEN** 409이고 `details.by_rule`은 `{"group": "db", "rule": 1}`이다
- **AND** 자기만 가리키는 그룹은 지워진다

#### Scenario: 옛 revision으로 지운다

- **WHEN** 옛 revision을 `If-Match`로 보내 지운다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 게스트가 아직 놓지 않은 NIC만 남았다

- **GIVEN** 그룹 `ssh`를 건 단순 NIC를 VM의 스펙에서 뺐지만 `status.hardware`에 남아 있다
- **WHEN** 다른 곳에서 쓰지 않는 `ssh`를 지운다
- **THEN** 204다
- **AND** 그 NIC는 없는 그룹을 건 것으로 보아 새로 들어오는 연결과 나가는 연결이 모두 막힌다

### Requirement: 원격 그룹은 있는 그룹이나 자기 자신이다

API는 규칙의 `remote_group`이 `remote`와 함께 있으면 400 `remote_conflict`로, 클러스터에 없고 자기 이름도 아니면 400 `remote_group_not_found`로 거절하고 자기가 아닌 원격 그룹마다 `network.assign`을 요구해야 한다(SHALL).

#### Scenario: 함께 쓴 주소

- **WHEN** 한 규칙에 `remote`와 `remote_group`을 함께 적는다
- **THEN** 400 `remote_conflict`다

#### Scenario: 없는 그룹과 자기 그룹

- **WHEN** `db`를 만들며 `gone`을 가리킨다
- **THEN** 400 `remote_group_not_found`다
- **AND** `db` 자신을 가리키면 201이다

### Requirement: 새 칸은 모든 노드가 알 때만 받는다

API는 원격 그룹 규칙은 `sg-remote-group`을, `mode: audit`은 `sg-audit`을 알리지 않은 노드가 하나라도 있으면 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 두 기능을 모르는 노드가 있다
- **WHEN** 원격 그룹 규칙이나 `mode: audit`으로 만들거나 바꾼다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 두 칸을 쓰지 않는 그룹은 만들고 바꾼다

### Requirement: 조회는 그룹을 쓰는 NIC 수를 덧붙인다

API는 그룹의 목록과 조회 응답에 `status.nics`(단순 NIC `simple`, SDN NIC `sdn`)를, 규칙(자기 규칙도)이 원격 그룹으로 가리키는 그룹에 주소를 모으지 못한 구성원이 있으면 그 수 `status.unresolved_members`를 채워야 한다(SHALL).

#### Scenario: 쓰지 않는 그룹

- **WHEN** NIC가 걸지 않은 `web`을 조회한다
- **THEN** `status.nics`는 `{"simple": 0, "sdn": 0}`이다

#### Scenario: 가리켜진 그룹의 단순 NIC

- **GIVEN** 단순 NIC 하나가 `app`을 걸었다
- **WHEN** `db`의 규칙이 `app`을 가리키게 한 뒤 `app`을 조회한다
- **THEN** `status.unresolved_members`는 1이다
- **AND** 가리키는 규칙이 없거나 주소를 모으지 못한 구성원이 없으면 그 칸이 없다

### Requirement: NIC에는 있는 그룹을 8개까지 건다

API는 VM NIC의 `security_groups`에 없는 그룹이나 겹친 이름이 있거나 8개를 넘거나 NIC가 `user` 네트워크이면 400으로, `sdn-routing`을 모르는 노드가 있는데 SDN NIC에 걸면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 없는 그룹

- **WHEN** `["web", "db"]`를 거는데 `db`가 없다
- **THEN** 400 `invalid_request`이고 메시지에 `"db"`가 있다

#### Scenario: user 네트워크

- **WHEN** `user` 네트워크 NIC에 `web`을 건다
- **THEN** 400 `invalid_request`다

### Requirement: 새로 거는 그룹에만 권한을 더 본다

API는 VM을 만들거나 바꿀 때 그 VM의 NIC에 아직 없던 그룹마다 `network.assign`을 요구하고, 이미 걸린 그룹과 떼는 그룹에는 VM의 `vm.config`만 보아야 한다(SHALL).

#### Scenario: 그룹을 뗀다

- **GIVEN** VM의 `vm.config`만 가진 사용자
- **WHEN** `PUT /vms/{key}`로 NIC의 그룹을 모두 뺀다
- **THEN** 그룹의 권한은 보지 않는다

#### Scenario: 볼 수 없는 그룹을 건다

- **WHEN** 볼 수 없는 그룹을 새로 건다
- **THEN** 404다

#### Scenario: 공용 그룹을 건다

- **GIVEN** 작업 공간 `team-a`에만 `operator`인 사용자
- **WHEN** 루트에 있는 공용 그룹 `shared-sg`와 `team-a`의 그룹 `a-sg`를 걸어 그 공간에 VM을 만든다
- **THEN** 201이다

### Requirement: 실행 중인 VM의 그룹은 Task 없이 바꾼다

API는 실행 중인 VM의 NIC에서 `security_groups`만 바꾸는 `PUT /vms/{key}`가 스펙 검사를 통과하면 무중단 이중화에 따른 편집 제한이 있는 경우
409 `ft_active`로 거절하고, 제한이 없으면 핫플러그 Task 없이 200으로 받아야 한다(SHALL).

#### Scenario: 그룹을 옮긴다

- **GIVEN** 모든 노드가 `hotplug`를 알고 VM에는 이중화에 따른 편집 제한이 없다
- **WHEN** 실행 중인 VM의 첫 NIC에서 둘째 NIC로 `web`을 옮긴다
- **THEN** 200이고 응답 헤더 `orbivisor-task`가 없다

#### Scenario: 이중화 중인 VM에 그룹을 추가한다

- **GIVEN** `spec.ft`가 있는 VM `vm1`이 실행 중이고 사용자에게 `web` 그룹을 걸 권한이 있다
- **WHEN** `PUT /vms/vm1`로 첫 NIC의 `security_groups`만 `["web"]`으로 바꾼다
- **THEN** 409 `ft_active`이고 그룹을 바꾸거나 핫플러그 Task를 만들지 않는다

### Requirement: 규칙마다 맞은 수를 센다

API는 `GET /security-groups/{key}/hits`에 규칙마다(0인 규칙도) `allowed`·`denied`·`would_deny`와 기본 들어오기 막기 수를 기간을 정시 경계로 넓힌 합으로 답하고, 관측되는 NIC 수 `counted_nics`를 `total_nics`와 함께 주어야 한다(SHALL).

#### Scenario: 기본 기간

- **WHEN** `from`과 `to` 없이 부른다
- **THEN** 지금까지 24시간을 덮는 정시 칸을 모두 센다
- **AND** 앞날의 `to`는 지금으로 본다

#### Scenario: 잘못된 기간과 섞인 판

- **WHEN** 기간이 90일을 넘거나 `from`이 `to`보다 뒤다
- **THEN** 400이다
- **AND** `flow-observe`를 모르는 노드가 있으면 409 `cluster_upgrading`이다

#### Scenario: 규칙 번호와 맞지 않은 규칙

- **WHEN** 규칙 둘 가운데 첫째만 세 번 맞았다
- **THEN** `rules`는 `rule` 1에 `allowed` 3, `rule` 2에 모두 0이다

#### Scenario: 답이 일부다

- **WHEN** 한 노드가 답하지 않는다
- **THEN** 200이고 `incomplete_nodes`에 그 노드 이름이 있다
- **AND** 크기 한도 때문에 옛 시간 칸을 지운 노드가 있으면 `truncated_before_ms`가 있다

#### Scenario: 볼 수 없는 그룹

- **WHEN** 그룹을 읽을 권한이 없는 사용자가 부른다
- **THEN** 404다

### Requirement: 저장하기 전에 기록된 흐름에 돌려 본다

API는 `POST /security-groups/-simulate`를 받으면 아무것도 바꾸지 않고, 바뀜이 닿는 NIC 가운데 요청자가 `network.flows`를 가진 VM의 관측된 흐름만 앞뒤 규칙으로 판정해 막힐 흐름과 풀릴 흐름을 그룹마다 답해야 한다(SHALL).

#### Scenario: 기간

- **WHEN** `window` 없이 부른다
- **THEN** 지금까지 7일을 본다
- **AND** 90일을 넘거나 끝이 60초 넘게 앞날이면 400이다

#### Scenario: 권한과 섞인 판

- **WHEN** 어디에도 `network.flows`가 없는 사용자가 부른다
- **THEN** 403이다
- **AND** `flow-observe`를 모르는 노드가 있으면 409 `cluster_upgrading`이다

#### Scenario: 한 번에 바꿀 수 있는 수

- **WHEN** 그룹 64개나 NIC 5,000개를 넘게 담는다
- **THEN** 400이다

#### Scenario: 모르는 것은 따로 센다

- **WHEN** 바뀜이 닿는 NIC 가운데 기간에 관측되지 않은 것이 둘 있다
- **THEN** `unobserved_nics`는 2이고 그 NIC는 막힐 흐름과 풀릴 흐름에 들지 않는다
- **AND** 규칙으로 판정할 수 없는 흐름은 `unknown`으로 따로 센다
- **AND** 막힐 흐름은 그룹마다 수가 큰 것부터 100줄까지 담는다

#### Scenario: 잘못된 고침

- **WHEN** 없는 그룹을 NIC에 걸거나, 없는 VM이나 NIC를 담거나, 같은 그룹이나 NIC를 두 번 담는다
- **THEN** 400이다

#### Scenario: 흐름을 읽을 수 없다

- **GIVEN** 바뀜이 닿는 NIC 가운데 관측된 것이 있다
- **WHEN** 요청을 받은 노드에 흐름을 읽을 곳이 없다
- **THEN** 409 `flow_source_missing`이다
- **AND** 읽다가 실패하면 409 `flows_unavailable`이다

### Requirement: 통신 확인은 어느 규칙이 정했는지 답한다

API는 `POST /security-groups/-check`에 보낸 쪽 나가기(`out`)와 받는 쪽 들어오기(`in`)의 판정과 그것을 정한 그룹과 규칙 번호를 답하고, 상대 주소를 모르는데 그 방향의 규칙에 주소나 원격 그룹 조건이 하나라도 있으면 그 쪽을 모르는 것으로 두어 막는 쪽이 없을 때 `result`를 `unknown`으로 답해야 한다(SHALL).

#### Scenario: 규칙이 허용한다

- **GIVEN** `ssh`의 1번 규칙이 `10.0.0.0/8`에서 오는 tcp 22를 허용한다
- **WHEN** `10.1.2.3`에서 그 그룹을 건 VM의 tcp 22를 묻는다
- **THEN** `result`는 `allow`, `in.group`은 `ssh`, `in.rule`은 1이다
- **AND** `192.0.2.1`에서 물으면 `deny`이고 `in.default`가 참이다

#### Scenario: 주소를 모르는 단순 NIC

- **GIVEN** 받는 쪽의 들어오기 규칙에 주소 조건이 있는 것이 있다
- **WHEN** 보낸 쪽이 주소 없는 단순 NIC이고 그 나가기는 막히지 않는다
- **THEN** `result`는 `unknown`이다
- **AND** 받는 쪽의 들어오기 규칙에 주소와 원격 그룹 조건이 하나도 없으면 주소를 몰라도 판정한다

#### Scenario: 저장하지 않은 고침

- **WHEN** `change`에 고친 그룹을 담는다
- **THEN** 고친 규칙으로 판정하고 저장된 그룹은 그대로다

#### Scenario: 잘못된 끝

- **WHEN** 두 끝이 모두 주소이거나 `icmp`에 포트를 준다
- **THEN** 400이다
- **AND** 없거나 볼 수 없는 VM은 404다

#### Scenario: 규칙이 정하지 않은 쪽

- **WHEN** 한쪽 NIC에 그룹이 없다
- **THEN** 그 쪽의 `verdict`는 `observe`다
- **AND** 없는 그룹을 걸어 막힌 나가기에는 `missing_group`이 참이다

#### Scenario: 기록만 그룹이 막을 뻔했다

- **WHEN** `mode: audit`인 그룹의 `drop` 규칙에 맞고 다른 쪽은 허용한다
- **THEN** `result`는 `would_deny`다

### Requirement: CLI는 읽은 규칙 목록을 고쳐 보낸다

CLI는 `security-group rule add`와 `security-group rule rm`에서 그룹을 읽어 규칙 하나를 넣거나 뺀 목록을 읽은 revision의 `If-Match`와 함께 보내고, 없는 번호이면 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 규칙을 넣는다

- **WHEN** `security-group rule add web "in drop tcp 22 10.0.9.0/24" --at 1`을 부른다
- **THEN** 1번 자리에 넣고, `--at`이 없으면 맨 끝에 넣는다

#### Scenario: 나머지 명령

- **WHEN** `security-group create`에 `--rule "in accept tcp 5432 @app" --mode audit`을 준다
- **THEN** `remote_group`이 `app`인 규칙과 `mode: audit`을 보낸다
- **AND** `security-group list`·`security-group get`·`security-group delete`는 `/security-groups`의 `GET`과 `DELETE`를 부른다

#### Scenario: 모드만 바꾼다

- **WHEN** `security-group mode web enforce`를 부른다
- **THEN** `If-Match` 없이 `{"mode": "enforce"}`만 담은 `PATCH /security-groups/{key}`를 보낸다

#### Scenario: NIC의 그룹

- **WHEN** `vm nic-sg web1 0`을 그룹 없이 부른다
- **THEN** 0번 NIC의 그룹을 모두 뺀다
- **AND** 없는 NIC 번호면 요청을 보내지 않고 실패한다

### Requirement: CLI로 맞은 수를 보고 규칙을 돌려 본다

CLI는 `security-group hits`에서 규칙마다의 맞은 수를, `security-group simulate`에서 지금 그룹의 설명과 모드에 파일의 규칙을 얹어 돌려 본 결과를 보여야 한다(SHALL).

#### Scenario: 답하지 않은 노드

- **WHEN** `security-group hits web`의 답에 `incomplete_nodes`가 있다
- **THEN** 표는 그대로 내고 표준 오류에 답하지 않은 노드의 이름을 알린다

#### Scenario: 돌려 보기

- **WHEN** `security-group simulate web -f rules.json`을 부른다
- **THEN** 지금 그룹의 설명과 모드에 파일의 규칙을 얹어 지난 7일로 묻는다
- **AND** `--since 1d`를 주면 하루 전부터 묻는다

#### Scenario: 없는 그룹

- **WHEN** 아직 없는 그룹 이름 `new`로 돌려 본다
- **THEN** 파일의 규칙만 담은 새 그룹으로 묻는다

### Requirement: 웹은 읽은 revision으로 규칙 표를 저장한다

웹 화면 `/security-groups/:name`은 규칙 표의 포트·주소·고르지 않은 원격 그룹과 설명 길이를 보내기 전에 확인하고 읽은 revision의 `If-Match`로 저장하며, 그 사이 바뀌었으면 다시 읽기를 권해야 한다(SHALL).

#### Scenario: 다른 사람이 먼저 바꿨다

- **WHEN** 저장이 `revision_mismatch`로 실패한다
- **THEN** 오류와 다시 읽기 단추를 보인다

#### Scenario: 되돌리기

- **WHEN** 저장한 뒤 10초 안에 되돌리기를 누른다
- **THEN** 앞의 설명과 규칙을 저장된 revision의 `If-Match`로 다시 쓴다
- **AND** 그 저장이 모드를 바꿨으면 앞의 모드도 다시 쓴다

#### Scenario: 목록 화면

- **WHEN** `/security-groups`에서 VM NIC가 쓰는 그룹의 메뉴를 연다
- **THEN** 지우기를 누를 수 없고 까닭을 보인다

#### Scenario: 옛 노드가 있다

- **WHEN** `sg-remote-group`이나 `sg-audit`을 모르는 노드가 있고 그룹이 그 칸을 쓰지 않는다
- **THEN** 원격 그룹과 모드의 고르기를 보이지 않는다

### Requirement: 웹 빠른 카드는 규칙 묶음을 골라 만든다

웹 화면 `/security-groups`의 빠른 카드는 규칙 묶음 다섯(SSH, 웹, DB, 모두 막기, 빈 그룹) 가운데 고른 것의 규칙을 담아 `POST /security-groups`를 보내고, DB 묶음은 모든 노드가 `sg-remote-group`을 알 때만 고르게 해야 한다(SHALL).

#### Scenario: 처음 값 그대로

- **GIVEN** 그룹 `ssh`가 이미 있다
- **WHEN** 카드를 열어 아무것도 고치지 않고 만든다
- **THEN** 이름 `ssh-2`에 tcp 22를 허용하는 들어오기 규칙 하나를 담아 보낸다

#### Scenario: DB 묶음

- **WHEN** 이름 `db`로 DB 묶음을 고른다
- **THEN** 원격 그룹이 `db` 자신인 tcp 5432와 3306 허용 규칙을 보낸다
- **AND** `sg-remote-group`을 모르는 노드가 있으면 그 묶음을 고를 수 없다

#### Scenario: 빈 그룹

- **WHEN** 빈 그룹으로 `web`을 만든다
- **THEN** 규칙 없이 만들고 `/security-groups/web`으로 옮겨 간다

### Requirement: 웹 규칙 화면에서 맞은 수와 고침의 결과를 본다

웹 화면 `/security-groups/:name`은 모든 노드가 `flow-observe`를 알 때 지난 7일의 맞은 수를 규칙 옆에 보이고, 저장하지 않은 규칙을 돌려 보기와 통신 확인에 얹어 물을 수 있게 해야 한다(SHALL).

#### Scenario: 맞은 수

- **GIVEN** 그룹을 건 NIC 둘 가운데 하나가 관측된다
- **WHEN** 화면을 연다
- **THEN** 규칙마다 맞은 수와 센 NIC 수 1/2를 보인다
- **AND** 고친 줄의 맞은 수는 비운다
- **AND** 관측되는 NIC가 없으면 맞은 수 열이 없다

#### Scenario: 저장 전 돌려 보기

- **GIVEN** 그룹을 바꿀 수 있고 어딘가에 `network.flows`가 있는 사용자
- **WHEN** 돌려 보기 단추를 누른다
- **THEN** 표의 규칙으로 지난 7일을 묻고 막힐 연결 수와 관측되지 않은 NIC 수를 보인다

#### Scenario: 통신 확인

- **WHEN** 규칙을 고친 채 통신 확인 카드에서 묻는다
- **THEN** 고친 규칙을 `change`로 얹어 묻고 정한 그룹과 규칙 번호를 보인다

#### Scenario: 옛 노드가 있다

- **WHEN** `flow-observe`를 모르는 노드가 있다
- **THEN** 맞은 수와 돌려 보기 단추를 보이지 않는다

### Requirement: 선언형 문서에서 뺀 모드는 집행이다

선언형 적용은 있는 그룹에서 `SecurityGroup` 문서의 `description`·`rules`·`mode`만 바꾸고, 앞 선언에 있던 `mode`를 문서에서 빼면 `enforce`로 되돌려야 한다(SHALL).

#### Scenario: 모드를 뺀다

- **GIVEN** `mode: audit`으로 선언한 그룹
- **WHEN** `mode`를 뺀 문서를 적용한다
- **THEN** 그룹의 모드는 `enforce`다

#### Scenario: 설명을 뺀다

- **GIVEN** `description: web tier`로 선언한 그룹
- **WHEN** `description`을 뺀 문서를 적용한다
- **THEN** 설명이 없어진다

#### Scenario: Terraform

- **WHEN** Terraform `orbivisor_security_group`을 쓴다
- **THEN** 규칙은 목록 전체로 견주고 `mode`는 `enforce`나 `audit`이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 보안 그룹은 이름과 순서 있는 규칙 목록으로 만든다 | `crates/orbivisor-api/src/security_groups.rs::create_security_group` `crates/orbivisor-types/src/security_group.rs::SecurityGroupSpec` | `crates/orbivisor-api/tests/security_groups.rs::admins_manage_security_groups_and_others_read` | 시험 |
| 규칙마다 포트와 주소의 꼴을 확인한다 | `crates/orbivisor-types/src/security_group.rs::Rule` `crates/orbivisor-types/src/security_group.rs::PortRange` `crates/orbivisor-types/src/security_group.rs::Cidr` | `crates/orbivisor-types/src/security_group.rs::validates_each_rule_with_its_number` `crates/orbivisor-api/tests/security_groups.rs::admins_manage_security_groups_and_others_read` | 시험 |
| 그룹의 권한은 든 폴더를 따른다 | `crates/orbivisor-api/src/security_groups.rs::create_security_group` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/security_groups.rs::admins_manage_security_groups_and_others_read` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` | 시험 |
| 바꾸기는 준 칸만 바꾼다 | `crates/orbivisor-api/src/security_groups.rs::patch_security_group` | `crates/orbivisor-api/tests/security_groups.rs::patch_changes_rules_and_description` | 시험 |
| 쓰이는 그룹은 지우지 않는다 | `crates/orbivisor-api/src/security_groups.rs::delete_security_group` | `crates/orbivisor-api/tests/security_groups.rs::vms_use_existing_groups_which_cannot_be_deleted_while_used` `crates/orbivisor-api/tests/security_groups.rs::remote_groups_and_audit_mode` | 시험 |
| 원격 그룹은 있는 그룹이나 자기 자신이다 | `crates/orbivisor-api/src/security_groups.rs::check_new_fields` `crates/orbivisor-api/src/security_groups.rs::require_remote_groups` `crates/orbivisor-api/src/authz/mod.rs::require_security_groups` | `crates/orbivisor-api/tests/security_groups.rs::remote_groups_and_audit_mode` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` | 시험 |
| 새 칸은 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/security_groups.rs::check_new_fields` `crates/orbivisor-types/src/node.rs::SG_REMOTE_GROUP` `crates/orbivisor-types/src/node.rs::SG_AUDIT` | `crates/orbivisor-api/tests/security_groups.rs::mixed_version_clusters_refuse_remote_groups_and_audit` | 시험 |
| 조회는 그룹을 쓰는 NIC 수를 덧붙인다 | `crates/orbivisor-api/src/security_groups.rs::count_nics` | `crates/orbivisor-api/tests/security_groups.rs::patch_changes_rules_and_description` `crates/orbivisor-api/tests/security_groups.rs::remote_groups_and_audit_mode` | 시험 |
| NIC에는 있는 그룹을 8개까지 건다 | `crates/orbivisor-api/src/vms.rs::check_security_groups` `crates/orbivisor-types/src/vm.rs::MAX_NIC_SECURITY_GROUPS` | `crates/orbivisor-api/tests/security_groups.rs::vms_use_existing_groups_which_cannot_be_deleted_while_used` `crates/orbivisor-types/src/vm.rs::validate_checks_nic_security_groups` | 시험 |
| 새로 거는 그룹에만 권한을 더 본다 | `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/authz/mod.rs::require_security_groups` | — | 코드 |
| 실행 중인 VM의 그룹은 Task 없이 바꾼다 | `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/vms.rs::check_running_devices` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` | `crates/orbivisor-api/tests/security_groups.rs::running_vms_change_groups_without_a_task_and_keep_their_nic_devices` `crates/orbivisor-api/tests/security_groups.rs::groups_of_a_running_vm_can_change` | 시험 |
| 규칙마다 맞은 수를 센다 | `crates/orbivisor-api/src/flows.rs::security_group_hits` `crates/orbivisor-api/src/flows.rs::HitsParams` `crates/orbivisord/src/flows/store.rs::RULE_HOUR` | `crates/orbivisor-api/tests/flows.rs::security_group_hits_count_each_rule` `crates/orbivisor-api/tests/two_nodes.rs::flows_of_both_nodes_are_merged` | 시험 |
| 저장하기 전에 기록된 흐름에 돌려 본다 | `crates/orbivisor-api/src/security_groups.rs::simulate_security_groups` `crates/orbivisor-types/src/flow_simulate.rs::simulate` `crates/orbivisor-types/src/flow_simulate.rs::apply_change` `crates/orbivisor-api/src/flow_suggestions.rs::simulate_change` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` `crates/orbivisor-api/tests/flow_suggestions.rs::apply_needs_group_and_vm_rights` | 시험 |
| 통신 확인은 어느 규칙이 정했는지 답한다 | `crates/orbivisor-api/src/security_groups.rs::check_security_groups` `crates/orbivisor-api/src/security_groups.rs::path_end` `crates/orbivisor-types/src/flow_simulate/path.rs::check_path` `crates/orbivisor-types/src/flow_simulate/path.rs::judge_side` | `crates/orbivisor-api/tests/security_groups.rs::check_says_which_rule_admits_or_drops_a_connection` `crates/orbivisor-types/src/flow_simulate/path.rs::addresses_and_unknown_peers` `crates/orbivisor-types/src/flow_simulate/path.rs::unsaved_edits_and_audit_groups` | 시험 |
| CLI는 읽은 규칙 목록을 고쳐 보낸다 | `crates/orbivisorctl/src/cli.rs::patch_rules` `crates/orbivisorctl/src/cli.rs::rules_with` `crates/orbivisorctl/src/cli.rs::rules_without` `crates/orbivisorctl/src/cli.rs::parse_rule` `crates/orbivisorctl/src/cli.rs::nic_groups_update` | `crates/orbivisorctl/src/cli.rs::adds_and_removes_rules_by_number` `crates/orbivisorctl/src/cli.rs::parses_security_group_commands` `crates/orbivisorctl/src/cli.rs::nic_groups_update_changes_one_nic` | 시험 |
| CLI로 맞은 수를 보고 규칙을 돌려 본다 | `crates/orbivisorctl/src/cli.rs::write_hits` `crates/orbivisorctl/src/cli.rs::security_group_simulate_body` | `crates/orbivisorctl/src/cli.rs::parses_security_group_commands` | 시험 |
| 웹은 읽은 revision으로 규칙 표를 저장한다 | `web/src/security-groups/SecurityGroupPage.tsx::RulesEditor` `web/src/security-groups/rules.ts::validateRules` `web/src/security-groups/SecurityGroupsPage.tsx::SecurityGroupsPage` | `web/src/security-groups/SecurityGroupPage.test.tsx` `web/src/security-groups/SecurityGroupsPage.test.tsx` | 시험 |
| 웹 빠른 카드는 규칙 묶음을 골라 만든다 | `web/src/security-groups/create/SgQuick.tsx::presetRules` `web/src/security-groups/create/SgQuick.tsx::sgError` | `web/src/security-groups/SecurityGroupsPage.test.tsx` | 시험 |
| 웹 규칙 화면에서 맞은 수와 고침의 결과를 본다 | `web/src/security-groups/SecurityGroupPage.tsx::RulesEditor` `web/src/security-groups/PathCheck.tsx::PathCheckCard` | `web/src/security-groups/SecurityGroupPage.test.tsx` | 시험 |
| 선언형 문서에서 뺀 모드는 집행이다 | `crates/orbivisor-api/src/declarative/kinds/security_group.rs::GroupAdapter` | — | 코드 |

## 확인 메모

- **계보**: 설계 2026-11-03(네트워크와 SDN) §3과 계획 26이 단순 NIC의 nftables 방화벽을, 설계 66 §11과 계획 66이 SDN NIC의 OVN ACL을, 계획 89가 원격 그룹·기록만 모드·맞은 수·돌려 보기를,
  계획 120이 통신 확인을 더했다. 폴더 칸과 거는 권한은 계획 102의 것이다. 집행의 요구사항 16개는 `security-group-enforcement`로 나눴다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` VM 방화벽 "누가 바꾸나" — 만들기·바꾸기·지우기는 admin만이고 NIC에 거는 것은 VM 쓰기 권한이다 — 코드는 그룹이 든 폴더의 `network.config`를 보고, 새로 거는
    그룹마다 `network.assign`을 더 본다.
  - `docs/guide/network.md` SDN 권한 표의 보안 그룹 줄 — 만들고 바꾸기는 admin이다 — 코드는 그룹이 든 폴더의 `network.config`를 본다.
  - `docs/guide/network.md`의 아직 없는 것 목록 — 보안 그룹을 폴더에 두는 것이 없다 — `spec.folder`가 있다.
  - `docs/guide/flows.md` 규칙 맞은 수 — 읽기는 `cluster.read`다 — 경로표는 그 그룹을 읽을 권한을 본다.
- **시험이 없는 시나리오**(코드로만 확인한 것):
  - 그룹의 권한은 든 폴더를 따른다: "폴더에 만들기와 섞인 판". 바꾸기는 준 칸만 바꾼다: "계속 바뀌는 그룹", "바꿀 수 없는 칸", "바뀐 것이 없다".
  - 쓰이는 그룹은 지우지 않는다: "옛 revision으로 지운다", "게스트가 아직 놓지 않은 NIC만 남았다". NIC에는 있는 그룹을 8개까지 건다: `sdn-routing` 게이트.
  - 새로 거는 그룹에만 권한을 더 본다: "그룹을 뗀다"와 이미 걸린 그룹. `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared`는 새로 거는 두 시나리오만
    단언하므로 근거를 `코드`로 두었다.
  - "이중화 중인 VM에 그룹을 추가한다"의 `ft_active` 응답과 Task가 생기지 않는 동작은 코드로 확인했다.
  - 규칙마다 맞은 수를 센다: 기본 기간, 앞날의 `to`, 90일 한도, `truncated_before_ms`, "볼 수 없는 그룹". 답하지 않은 노드는
    같은 모으기를 쓰는 `GET /flows`의 시험만 있다.
  - 저장하기 전에 기록된 흐름에 돌려 본다: 기본 기간, 90일을 넘거나 앞날인 기간의 400, 섞인 판의 409, 한 번에 바꿀 수 있는 수, "흐름을 읽을 수 없다", "잘못된 고침"의 겹친 것과 없는 VM·NIC, 100줄 한도, 관측되지 않은 NIC의 수(API 시험은 0만 본다). 통신 확인은 어느 규칙이 정했는지
    답한다: 볼 수 없는 VM의 404(없는 VM만 시험이 있다).
  - CLI는 읽은 규칙 목록을 고쳐 보낸다: 규칙을 고칠 때의 `If-Match`. CLI로 맞은 수를 보고 규칙을 돌려 본다: "답하지 않은 노드". 웹은 읽은 revision으로 규칙 표를 저장한다: 되돌리기의 10초와 모드.
  - 선언형 문서에서 뺀 모드는 집행이다: "모드를 뺀다"와 "Terraform". "설명을 뺀다"는 `crates/orbivisor-api/tests/declarative.rs::undeclared_fields_stay_and_dropped_fields_go_back_to_defaults`가 단언한다.
- **다루지 않는 것**:
  - 규칙을 노드의 nftables와 OVN의 ACL·Port_Group에서 집행하는 것 — `security-group-enforcement`: 판정의 차례와 기본, 없는 그룹이 걸린 NIC, 기록만 그룹의 판정, 원격 그룹의 구성원,
    방화벽이 되는 노드(409 `firewall_unsupported`), 규칙을 넣고 다시 넣는 때, 넣지 못할 때의 켜기 실패(`vm_no_firewall`·`vm_firewall_failed`), SDN 규칙의 쓰기 실패
  - 집행 쪽(`security-group-enforcement`)에 기대는 곳 — "실행 중인 VM의 그룹은 Task 없이 바꾼다"는 "바뀌면 곧바로, 그리고 60초마다 다시 넣는다"와 "SDN NIC는 그룹 목록마다 Port_Group 하나로
    거른다"가 있어야 뜻이 있다. 지우기의 "게스트가 아직 놓지 않은 NIC만 남았다"는 "없는 그룹이 걸린 NIC는 나가기도 막는다"에 기댄다. 통신 확인과 돌려 보기는 "처음 맞는 규칙을 따르고 기본은
    들어오기 막기다"·"기록만 그룹은 막지 않고 기록한다"와 같은 펼치기(`nic_policy`)를 쓴다. `status.unresolved_members`는 "원격 그룹의 구성원은 SDN NIC의 주소다"가 정한 구성원을 센다.
  - 흐름에서 규칙을 제안하고 적용하는 것 — `flow-suggestions`, 어느 NIC를 관측하나(기록만 그룹의 NIC가 저절로 관측되는 것 포함) — `flow-watches`, 흐름을 모아 노드에 두는 것 — `flow-collect`,
    흐름 조회와 경보 — `flow-observe`, 호스트 방화벽 — `security-baseline`
  - 주소·MAC 속이기를 막는 포트 보안과 그 노드 조건, 허용 주소, QoS — `vm-nics`
  - 켜진 VM의 NIC 붙이기·떼기 — `vm-hotplug`
  - 그룹을 다른 폴더로 옮기기 — `folder-members`, 권한의 셈 — `effective-permissions`, 그룹에 건 grant의 고아 정리 수정(`Q-754`)과 남은 의문(`Q-755`·`Q-756`) — `permissions`
  - 복원 맵 — `backup-restore`(복원이 새로 거는 그룹의 권한은 대장 `Q-1026`), 클러스터 사이 옮길 때의 그룹 맵 — `fleet-incoming`, 선언형 적용의 공통 규칙 — `declarative-apply`(Terraform 공급자의 공통 동작은 맡은 스펙이 없다)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-646`: 웹의 주소를 모으지 못한 구성원 경고가 변경 뒤 사라진다.
  - 결함 의심: CLI `security-group simulate`가 그룹 읽기의 실패를 모두 없는 그룹으로 본다. 지금 동작 — 권한이나 연결 오류여도 지금 모드를 모른 채 새 그룹(집행)으로 묻는다. 의심하는 까닭 — 명령
    설명은 없는 그룹일 때만 새 그룹으로 셈한다고 한다. 앵커 — `crates/orbivisorctl/src/cli.rs::security_group`.
  - 결함 의심: 규칙의 차례를 바꾸거나 가운데 규칙을 지워 저장하면 앞 기간의 맞은 수가 다른 규칙에 붙는다. 지금 동작 — 노드는 그룹과 규칙 번호로만 맞은 수를 모으고 조회는 지금 규칙의 번호에 붙인다.
    의심하는 까닭 — 화면은 저장하지 않은 줄만 비우므로 저장한 뒤에는 다른 규칙의 수를 그 규칙의 것으로 보인다. 앵커 — `crates/orbivisord/src/flows/store.rs::RULE_HOUR`,
    `crates/orbivisor-api/src/flows.rs::security_group_hits`.
  - 대장 `Q-1383`: 맞은 수의 조회도 `from`이 64비트 정수의 아래 끝에 가까우면 90일 검사가 넘침으로 지나갈 수 있다(`flow-observe`와 같은 셈).
  - 의문: 원격 그룹 규칙이 있는 그룹은 설명만 바꿔도 원격 그룹마다 `network.assign`을 다시 보고 섞인 판 게이트도 다시 본다. NIC에 거는 쪽은 새로 거는 그룹만 본다. 앵커 —
    `crates/orbivisor-api/src/security_groups.rs::patch_security_group`.
  - 의문: 맞은 수는 그룹을 읽을 권한만 보고 요청자가 볼 수 없는 VM의 NIC까지 합쳐 센다. 계획 89는 그룹 읽기로 정했고 답에 VM 이름은 없지만, 돌려 보기는 VM마다 `network.flows`를 본다. 앵커 —
    `crates/orbivisor-api/src/flows.rs::security_group_hits`.
