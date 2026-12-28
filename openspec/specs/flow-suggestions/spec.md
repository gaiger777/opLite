# flow-suggestions

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 89·102 · 안내서 `docs/guide/flows.md#제안`

## Purpose

기록된 흐름에서 보안 그룹의 묶음과 규칙, 기존 그룹의 고치기를 셈해 제안(`flow-suggestion`)으로 내고, 사람이 고치고 돌려 본 뒤 적용하고 집행으로 올리게 한다.
제안이 넓게 여는 조건, 적용할 권한과 다시 확인, 낡은 제안을 막는 것을 다룬다. 보안 그룹 자체는 `security-groups`, 흐름 기록은 `flow-watches`·`flow-collect`·`flow-observe`가 다룬다.

## Requirements

### Requirement: 제안을 바꾸는 요청은 모든 노드가 기능을 알릴 때만 받는다

API는 모든 노드가 기능 `flow-suggestions`를 알릴 때만 제안의 만들기·고치기·버리기·돌려 보기·적용·집행을 받아야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 노드 하나가 기능 `flow-suggestions`를 알리지 않는다
- **WHEN** 사용자가 `POST /flow-suggestions`나 `PATCH /flow-suggestions/{key}`, `POST /flow-suggestions/{key}/apply`를 부른다
- **THEN** API는 409 `cluster_upgrading`을 돌려준다
- **AND** `GET /flow-suggestions`와 `GET /flow-suggestions/{key}`는 200으로 답한다

#### Scenario: 적용이 만들 그룹에 더 필요한 기능이 있다

- **GIVEN** 모든 노드가 `flow-suggestions`를 알리지만 하나가 `sg-audit`을 알리지 않는다
- **WHEN** 새 그룹이 있는 제안을 `mode: audit`으로 적용한다
- **THEN** API는 409 `cluster_upgrading`을 돌려주고 제안은 `ready` 그대로다
- **AND** 고른 묶음의 규칙이나 고칠 기존 그룹의 고친 뒤 규칙 가운데 하나라도 원격 그룹을 가리키면 `sg-remote-group`도 같은 꼴로 확인한다

### Requirement: 제안 만들기는 셈 Task를 돌린다

API는 `POST /flow-suggestions`를 받으면 제안을 `computing`으로 만들고 Task `flow-suggest`를 202로 돌려주어야 한다(SHALL).

#### Scenario: 폴더의 흐름으로 제안을 만든다

- **GIVEN** 범위의 VM에 허용까지 기록한 흐름 관측이 있다
- **WHEN** 사용자가 `scope`만 적어 `POST /flow-suggestions`를 부른다
- **THEN** API는 202와 `op.kind`가 `flow-suggest`인 Task를 돌려주고 Task의 `target-name` 레이블은 제안 이름이다
- **AND** Task가 끝나면 제안의 `state`는 `ready`이고 `groups`·`rules`·`fixes`·`warnings`가 채워진다
- **AND** 만들기의 감사 설명은 `flow suggestion "<이름>": window <from>..<to>, group by <묶기>`다

#### Scenario: 이름을 적지 않는다

- **WHEN** 사용자가 `name` 없이 제안을 만든다
- **THEN** 이름은 `suggestion-`에 제안 id의 끝 여덟 자를 붙인 것이다

#### Scenario: 쓸 수 없는 이름을 적는다

- **WHEN** 사용자가 이미 있는 제안의 이름을 `name`에 적는다
- **THEN** API는 409 `name_taken`을 돌려준다
- **AND** 이름 규칙에 맞지 않으면 400이다

#### Scenario: 웹에서 만든다

- **WHEN** 사용자가 새 제안 카드에서 범위와 지난 날 수(기본 7, 1~30)를 적고 만든다
- **THEN** 웹은 지금까지의 그 날 수를 `window`로 적어 보낸다
- **AND** 이름을 적었으면 그 제안의 상세로 가고, 적지 않았으면 목록에 남는다

### Requirement: 기간은 허용까지 기록한 관측에 맞춘다

API는 범위에 허용된 연결까지 기록한(`log.allowed`) 관측이 기간 안에 하나도 없으면 제안을 만들지 않아야 한다(SHALL).

#### Scenario: 관측이 없다

- **GIVEN** 범위의 VM에 허용까지 기록한 관측이 없다
- **WHEN** 사용자가 제안을 만든다
- **THEN** API는 409 `flows_not_observed`를 돌려준다

#### Scenario: 기간을 적지 않는다

- **GIVEN** 범위의 첫 관측이 이틀 앞에 시작했다
- **WHEN** 사용자가 `window` 없이 제안을 만든다
- **THEN** 기간은 지금까지의 7일이 아니라 첫 관측이 시작한 때부터 지금까지다
- **AND** 관측이 7일보다 먼저 시작했으면 기간은 7일이다

#### Scenario: 기간을 적는다

- **GIVEN** 범위의 첫 관측이 사흘 앞에 시작했다
- **WHEN** 사용자가 지난 7일을 `window`로 적는다
- **THEN** API는 제안을 만들고 `window`를 관측에 맞추지 않고 적은 그대로 둔다

#### Scenario: 기간이 잘못됐다

- **WHEN** 사용자가 `from`이 `to`와 같거나 뒤이거나, `to`가 지금보다 60초 넘게 뒤이거나, 길이가 90일을 넘는 `window`를 보낸다
- **THEN** API는 400을 돌려준다

### Requirement: 활성 제안은 16개, 보관하는 제안은 64개까지다

API는 활성 제안(`computing`·`ready`·`stale`·`applying`)이 16개이거나 닫힌 것까지 64개이면 새 제안을 거절해야 한다(SHALL).

#### Scenario: 활성 제안이 가득 찼다

- **GIVEN** 활성 제안이 16개 있다
- **WHEN** 사용자가 제안을 만든다
- **THEN** API는 409 `flow_suggestion_limit`를 돌려준다

#### Scenario: 닫힌 제안이 자리를 채웠다

- **GIVEN** `dismissed`·`enforced`까지 더한 제안이 64개 있다
- **WHEN** 사용자가 제안을 만든다
- **THEN** API는 409 `flow_suggestion_limit`를 돌려준다

### Requirement: 제안은 범위를 볼 수 있는 사람에게만 보인다

API는 범위의 VM마다 `network.flows`가 있는 사람에게만 제안을 보여야 한다(SHALL).

#### Scenario: 다른 폴더의 제안을 연다

- **GIVEN** 한 폴더에서만 `network.flows`를 가진 사용자가 있다
- **WHEN** 그 사용자가 다른 폴더를 범위로 한 제안에 `GET /flow-suggestions/{key}`를 부른다
- **THEN** API는 404를 돌려주고 `GET /flow-suggestions`의 목록에도 그 제안이 없다

#### Scenario: 권한이 어디에도 없다

- **GIVEN** 사용자에게 `network.flows`가 어디에도 없다
- **WHEN** 그 사용자가 `GET /flow-suggestions`를 부른다
- **THEN** API는 200과 빈 목록을 돌려준다

#### Scenario: 근거의 상대 VM을 볼 수 없다

- **GIVEN** 규칙의 근거에 사용자가 읽을 수 없는 VM이 상대로 있다
- **WHEN** 그 사용자가 제안을 읽는다
- **THEN** 그 상대는 id와 NIC 없이 `kind: vm_hidden`으로 나오고 주소는 남는다

#### Scenario: 볼 수 없는 범위로 만든다

- **GIVEN** 한 폴더에서만 `network.flows`를 가진 사용자가 있다
- **WHEN** 그 사용자가 읽을 수 없는 다른 폴더를 범위로 제안을 만든다
- **THEN** API는 404를 돌려준다
- **AND** `network.flows`가 어디에도 없는 사용자이면 403이다

### Requirement: 울타리 토큰은 울타리 안의 제안만 만들고 바꾼다

API는 레이블 울타리가 있는 토큰의 제안 만들기를 울타리 안의 범위로만 받고, 울타리 레이블이 모두 같은 값으로 붙은 제안만 그 토큰이 고치거나 버리게 해야 한다(SHALL).

#### Scenario: 울타리 토큰이 제안을 만든다

- **GIVEN** 토큰의 울타리가 `k8s.orbivisor.io/cluster=x`이고 VM `a1`에 그 레이블이 있다
- **WHEN** 그 토큰이 `a1`만 든 `vms` 범위나 울타리 레이블을 모두 담은 `labels` 범위로 제안을 만든다
- **THEN** API는 202를 돌려주고 제안에 울타리 레이블이 붙는다
- **AND** 울타리 밖 VM이 든 `vms`나 폴더·네트워크·보안 그룹 범위이면 403 `fence_violation`이다

#### Scenario: 울타리 밖 제안

- **GIVEN** 토큰의 울타리 레이블이 없는 제안이 있다
- **WHEN** 그 토큰이 그 제안에 `PATCH`나 `DELETE`를 부른다
- **THEN** API는 403 `fence_violation`을 돌려준다

#### Scenario: 울타리 토큰이 적용한다

- **WHEN** 울타리 토큰이 제안의 적용이나 집행을 부른다
- **THEN** API는 제안의 레이블과 상관없이 403 `fence_violation`을 돌려준다

### Requirement: 셈의 실패와 빠진 기록을 제안에 남긴다

셈 Task는 흐름을 읽지 못하면 제안을 `failed`로 두고 까닭을 `error`에 적어야 한다(SHALL).

#### Scenario: 흐름 출처가 없다

- **GIVEN** 서버에 흐름 기록의 출처가 없다
- **WHEN** 셈 Task가 돈다
- **THEN** Task는 실패하고 제안은 `failed`이며 `error`는 `flow_source_missing`으로 시작한다

#### Scenario: 어느 노드도 답하지 않는다

- **WHEN** 흐름을 물은 노드가 모두 답하지 못한다
- **THEN** 제안은 `failed`이고 `error`는 `flows_unavailable`로 시작한다

#### Scenario: 일부만 읽는다

- **WHEN** 일부 노드가 답하지 못하거나 기록이 상한에서 잘렸다
- **THEN** 제안은 `ready`가 되고 `warnings`에 `incomplete_nodes`나 `flows_truncated`가 붙는다

#### Scenario: 기록된 흐름이 없다

- **GIVEN** 범위에 관측은 있지만 기간에 기록된 흐름이 하나도 없다
- **WHEN** 셈 Task가 돈다
- **THEN** 제안은 `failed`가 아니라 `ready`이고 `warnings`에 `no_flows`가 붙는다

#### Scenario: 셈하던 Task가 사라졌다

- **GIVEN** 제안이 60초 넘게 `computing`인데 그 Task가 끝났거나 없다
- **WHEN** 리더가 60초마다 도는 정리를 한다
- **THEN** 제안은 `failed`가 되고 `error`는 다시 셈하라고 알린다

### Requirement: 그룹이 없고 관측된 NIC만 묶는다

제안 엔진은 범위의 NIC 가운데 보안 그룹이 없고 `user` 네트워크가 아니며 기간에 관측된 것만 묶음의 구성원으로 삼아야 한다(SHALL).

#### Scenario: 이미 그룹이 걸린 NIC가 있다

- **GIVEN** 범위의 VM 하나는 NIC에 보안 그룹이 걸려 있다
- **WHEN** 제안을 셈한다
- **THEN** 그 NIC는 새 묶음에 들지 않고 걸린 그룹이 고치기의 후보가 된다

#### Scenario: 관측되지 않은 NIC가 있다

- **GIVEN** 범위의 NIC 가운데 보안 그룹이 없는 하나를 덮은 관측이 기간에 없다
- **WHEN** 제안을 셈한다
- **THEN** 그 NIC는 묶음에 들지 않고 `warnings`에 `unobserved_nics`가 붙는다

### Requirement: 묶는 방법은 넷이고 auto는 레이블을 먼저 본다

제안 엔진은 `group_by`의 `label:<키>`·`folder`·`behavior`·`none` 가운데 하나로 VM을 묶고, `auto`이면 레이블·폴더·행동 차례로 맞는 것을 골라야 한다(SHALL).

#### Scenario: 쓸 만한 레이블이 있다

- **GIVEN** 구성원 VM의 80% 이상에 `tier` 레이블이 있고 값이 둘 이상이며 VM 수의 절반 이하다
- **WHEN** `group_by: auto`로 셈한다
- **THEN** 제안의 `group_by`는 `label:tier`이고 새 그룹의 이름은 `sg-` 뒤에 값을 소문자·숫자·`-`로 다듬어 붙인 것이다(`Web Tier`이면 `sg-web-tier`)
- **AND** 그 레이블이 없는 VM은 `unlabeled` 묶음에 든다

#### Scenario: 레이블이 맞지 않는다

- **GIVEN** 조건에 맞는 레이블이 없다
- **WHEN** `group_by: auto`로 셈한다
- **THEN** 구성원 VM이 폴더 둘 이상에 있으면 `folder`, 아니면 `behavior`로 묶는다
- **AND** 폴더가 없는 VM들은 폴더 하나에 있는 것으로 센다

#### Scenario: 행동으로 묶는다

- **WHEN** `group_by: behavior`로 셈한다
- **THEN** 받는 서비스(프로토콜과 포트)의 집합이 0.75 이상 닮은(자카드) VM을 잇고, 이어진 VM을 모두 한 묶음에 넣는다
- **AND** 받는 서비스가 없는 VM은 나가는 서비스와 그 상대의 묶음으로 견준다
- **AND** 기간이 2일 이상이면 2일 이상 보인 서비스만 견준다

#### Scenario: 이름이 이미 있다

- **GIVEN** `sg-web`이라는 보안 그룹이 이미 있다
- **WHEN** 묶음 `web`을 셈한다
- **THEN** 새 그룹의 이름은 `sg-web-2`다

### Requirement: 사람이 고친 것을 얹어 다시 셈한다

API는 `ready`·`stale`·`failed` 제안의 `PATCH /flow-suggestions/{key}`에 `edits`나 `recompute: true`를 받아 새 셈 Task를 202로 돌려주어야 한다(SHALL).

#### Scenario: VM을 옮기고 규칙을 뺀다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 사용자가 `edits`의 `moves`·`renames`·`drop`을 보낸다
- **THEN** API는 앞의 `edits`를 통째로 바꾸고 202를 돌려준다
- **AND** 다시 셈한 결과에서 옮긴 VM은 새 묶음에 있고 뺀 규칙은 없다
- **AND** 감사 설명은 `flow suggestion "<이름>": <n> moves, <n> renames, <n> dropped`다

#### Scenario: 다시 셈해도 기간은 그대로다

- **WHEN** 사용자가 `recompute: true`를 보낸다
- **THEN** 셈은 만들 때 정한 `window`로 돈다
- **AND** 흐름은 UTC 시간 칸 단위로 읽으므로 `window.to`가 든 시간 칸의 나머지에 기록된 흐름은 들고, 그 뒤 칸의 흐름은 들지 않는다

#### Scenario: 보낼 것이 없거나 받을 수 없는 상태다

- **WHEN** 사용자가 `edits`도 `recompute`도 없는 본문을 보낸다
- **THEN** API는 400을 돌려준다
- **AND** `computing`·`applying`이면 409 `suggestion_busy`, `applied`·`enforced`·`dismissed`이면 409 `suggestion_closed`다

#### Scenario: 맞지 않는 고침이 있다

- **WHEN** `edits`가 제안에 없는 규칙이나 VM을 가리킨다
- **THEN** 그 고침은 넘기고 `warnings`에 `edit_ignored`가 붙는다

#### Scenario: 이미 있는 묶음의 이름으로 바꾼다

- **GIVEN** 제안에 묶음 `db`와 `app`이 있다
- **WHEN** `renames`에 `db`를 `app`으로 적는다
- **THEN** 다시 셈한 결과에서 두 묶음은 `app` 하나로 합쳐진다

#### Scenario: 쓸 수 없는 묶음 이름을 적는다

- **WHEN** `renames`나 `moves`에 `Bad Name`처럼 그룹 이름이 될 수 없는 묶음 이름을 적는다
- **THEN** API는 202를 돌려주지만 셈 Task가 실패하고 제안은 `failed`, `error`는 `invalid edit`으로 시작한다
- **AND** 앞에 셈한 묶음과 규칙은 제안에 남지 않는다

#### Scenario: 읽은 뒤에 제안이 바뀌었다

- **WHEN** 사용자가 지금 revision과 다른 `If-Match`로 제안을 고친다
- **THEN** API는 412 `revision_mismatch`를 돌려주고 제안은 그대로다
- **AND** 버리기와 적용도 `If-Match`가 다르면 같은 412다

#### Scenario: 웹에서 고친다

- **GIVEN** `ready` 제안의 상세가 열려 있다
- **WHEN** 사용자가 VM을 다른 묶음이나 새 묶음으로 옮기거나, 규칙이나 고치기를 빼거나 되살린다
- **THEN** 웹은 그때까지의 `edits` 전체를 `If-Match`와 함께 `PATCH`로 보낸다
- **AND** `ready`가 아니면 옮기기·빼기·되살리기 단추가 없다

### Requirement: 허용된 흐름만 accept 규칙이 된다

제안 엔진은 `include_denied`가 없으면 판정이 `allow`나 `observe`인 흐름에서만 규칙을 내고, 새 그룹의 들어오기 규칙은 모두 `accept`여야 한다(SHALL).

#### Scenario: 막힌 흐름이 섞여 있다

- **GIVEN** 기간에 `deny`로 기록된 흐름이 있다
- **WHEN** `include_denied` 없이 셈한다
- **THEN** 그 흐름의 규칙은 없다

#### Scenario: 막힌 흐름도 넣는다

- **WHEN** `include_denied: true`로 셈한다
- **THEN** `deny`·`would_deny` 흐름의 규칙도 나온다
- **AND** 막힌 흐름만으로 선 규칙에는 `denied` 표시가 붙고 `confidence`는 `low`다

#### Scenario: 들어온 흐름이 없는 묶음이 있다

- **WHEN** 묶음의 구성원이 기간에 받은 흐름이 없다
- **THEN** 그 묶음에는 들어오기 규칙이 없고 `warnings`에 `idle_group`이 붙는다

### Requirement: 상대는 원격 그룹이나 관측된 주소로 적는다

제안 엔진은 상대 묶음의 구성원이 모두 주소가 있는 SDN NIC일 때만 원격 그룹으로 적고, 아니면 관측된 주소로 적어야 한다(SHALL).

#### Scenario: SDN 묶음끼리 말한다

- **GIVEN** `web`과 `db`의 구성원이 모두 SDN 네트워크의 NIC다
- **WHEN** `web`이 `db`의 TCP 5432로 이은 흐름을 셈한다
- **THEN** `sg-db`의 규칙은 `remote_group: sg-web`이다

#### Scenario: 단순 네트워크의 구성원이 있다

- **GIVEN** 상대 묶음에 단순 네트워크의 NIC가 있다
- **WHEN** 제안을 셈한다
- **THEN** 규칙은 그 구성원의 주소를 적고 `warnings`에 `simple_members`가 붙는다

#### Scenario: 범위 밖의 VM이 보낸다

- **GIVEN** 범위 밖의 보낸 VM들이 같은 기존 보안 그룹을 쓴다
- **WHEN** 그 그룹의 구성원 주소가 모두 풀린다
- **THEN** 규칙은 그 기존 그룹을 원격으로 적고, 풀리지 않으면 관측된 주소를 적는다

#### Scenario: 부하 분산기나 노드가 보낸다

- **WHEN** 상대가 부하 분산기, 부하 분산기의 상태 검사, 노드의 주소다
- **THEN** 규칙은 그 주소를 이웃한 주소와 묶지 않고 하나씩 적는다
- **AND** 라우터를 거쳐 온 상대는 바깥 주소로 보고 접는다

### Requirement: 공인 주소가 많거나 퍼지면 어디서나 여는 규칙을 낸다

제안 엔진은 한 서비스의 공인 상대가 주소 16개 이상이거나 한 /16(IPv6은 /48)을 넘어 퍼지면 그 주소 체계 전체를 여는 규칙을 내고 `anywhere`로 표시해야 한다(SHALL).

#### Scenario: 공인 주소가 /16 둘에 있다

- **GIVEN** 한 서비스에 서로 다른 /16의 공인 IPv4 주소 둘이 이었다
- **WHEN** 제안을 셈한다
- **THEN** 규칙의 원격은 `0.0.0.0/0`이고 `flags`에 `anywhere`가 있다
- **AND** IPv6에서 같은 꼴이면 `::/0`이다

#### Scenario: 가까운 주소 몇 개만 있다

- **GIVEN** 같은 /24의 공인 주소 둘이 이었고 그 서비스의 다른 상대는 없다
- **WHEN** 제안을 셈한다
- **THEN** 규칙의 원격은 그 /24다

#### Scenario: 사설 주소가 많다

- **GIVEN** 상대가 여러 사설 /24에 있다
- **WHEN** 묶음의 규칙이 200개를 넘지 않고 그 서비스에 어디서나로 접힌 상대가 없다
- **THEN** 원격은 /24까지만 넓어진다

#### Scenario: 접힌 기록이 있다

- **GIVEN** 상대 주소가 접혀 남지 않은 흐름이 있다
- **WHEN** 제안을 셈한다
- **THEN** 그 서비스의 모든 상대는 원격 그룹과 다른 VM의 주소까지 합쳐 원격 칸이 없는 규칙 하나가 되고 `flags`에 `folded`와 `anywhere`가 있다

#### Scenario: 넓은 원격이 좁은 주소를 덮는다

- **GIVEN** 한 서비스에 `0.0.0.0/0`으로 접힌 공인 상대와 사설 IPv4 주소와 원격 그룹으로 적을 상대가 있다
- **WHEN** 제안을 셈한다
- **THEN** 사설 주소의 규칙은 따로 없고 `0.0.0.0/0` 규칙에 합쳐진다
- **AND** 원격 그룹의 규칙은 따로 남는다

### Requirement: 포트를 범위로 접는다

제안 엔진은 이어진 포트를 범위로 묶고, 1024 이상의 포트가 32개를 넘으면 가장 작은 것부터 가장 큰 것까지를 한 범위로 접어야 한다(SHALL).

#### Scenario: 높은 포트가 많다

- **GIVEN** 같은 상대와 프로토콜에 1024 이상의 포트 33개가 보였다
- **WHEN** 제안을 셈한다
- **THEN** 규칙은 최소에서 최대까지의 범위 하나이고 `flags`에 `dynamic_ports`가 있으며 `confidence`는 `low`다

#### Scenario: 규칙으로 적을 수 없는 프로토콜이 있다

- **WHEN** TCP·UDP·ICMP·ICMPv6이 아닌 흐름이 있다
- **THEN** 그 흐름의 규칙은 없고 `warnings`에 `unsupported_protocol`이 붙는다

#### Scenario: ICMP가 보였다

- **WHEN** ICMP나 ICMPv6 흐름으로 제안을 셈한다
- **THEN** ICMP의 종류를 가리지 않고 상대마다 포트 칸이 없는 규칙 하나가 나온다

### Requirement: 규칙이 200개를 넘으면 원격을 넓히고 그래도 넘으면 뺀다

제안 엔진은 한 묶음의 규칙이 200개를 넘으면 주소 원격을 주소 체계 전체로 넓히고, 그래도 넘으면 확신도가 낮은 규칙부터 빼야 한다(SHALL).

#### Scenario: 넓혀서 들어간다

- **GIVEN** 한 묶음의 규칙이 200개를 넘는다
- **WHEN** 제안을 셈한다
- **THEN** 사설 주소까지 모든 주소 원격이 `0.0.0.0/0`이나 `::/0`이 되고 그 규칙에 `widened` 표시가 붙는다
- **AND** `warnings`에 `rules_widened`가 붙는다

#### Scenario: 넓혀도 넘는다

- **WHEN** 넓힌 뒤에도 200개를 넘는다
- **THEN** 확신도가 낮은 것부터 빼 200개로 맞추고 `warnings`에 `rules_truncated`가 붙는다

#### Scenario: 묶음이 너무 많다

- **WHEN** 묶음이 64개를 넘는다
- **THEN** 셈은 실패하고 제안은 `failed`가 된다

#### Scenario: 결과가 너무 크다

- **WHEN** 근거가 64 KiB나 결과가 256 KiB를 넘는다
- **THEN** 규칙마다의 근거를 20줄에서 0줄까지 줄이고 `warnings`에 `evidence_trimmed`가 붙는다
- **AND** 그래도 넘으면 셈은 실패한다

### Requirement: 나가기 규칙은 고를 때만 낸다

제안 엔진은 `egress: true`일 때만 나가기 규칙을 내고, 그 끝에 나머지를 막는 규칙을 두어야 한다(SHALL).

#### Scenario: 나가기를 고르지 않는다

- **WHEN** `egress` 없이 셈한다
- **THEN** 새 그룹에는 `direction: out` 규칙이 없다

#### Scenario: 나가기를 고른다

- **WHEN** `egress: true`로 셈한다
- **THEN** 관측된 나가기 흐름의 `accept` 규칙 뒤에 키가 `<그룹>/out/drop`인 규칙이 있다
- **AND** 기간에 보지 못한 DNS·NTP·DHCP가 있으면 `warnings`에 `egress_services_unseen`이 붙는다

### Requirement: 규칙마다 확신도를 매긴다

제안 엔진은 관측한 흐름에서 나온 규칙마다 본 날 수·본 구성원의 비율·연결 수로 0~100점을 셈해 70 이상을 `high`, 40 이상을 `medium`, 나머지를 `low`로 적어야 한다(SHALL).

#### Scenario: 한 주 동안 모두에서 보였다

- **GIVEN** 기간이 7일 이상이고 규칙이 7일 동안 모든 구성원에서 1,000연결 이상 보였다
- **WHEN** 제안을 셈한다
- **THEN** `score`는 100이고 `confidence`는 `high`다

#### Scenario: 기간이 짧다

- **GIVEN** 기간이 7일보다 짧다
- **WHEN** 제안을 셈한다
- **THEN** 관측한 흐름에서 나온 규칙과 고치기는 `high`가 아니고 `warnings`에 `short_window`가 붙는다
- **AND** `egress: true`가 끝에 두는 `<그룹>/out/drop`은 셈하지 않으므로 기간과 상관없이 `score`가 100이고 `high`다

#### Scenario: 놓친 기록이 있는 칸에서 나왔다

- **GIVEN** 규칙의 근거에 상한 때문에 일부를 놓친 기록이 있다
- **WHEN** 제안을 셈한다
- **THEN** 그 규칙의 `flags`에 `sampled`가 있고 `score`와 `confidence`는 그 때문에 내려가지 않는다

### Requirement: 기존 그룹은 모든 구성원을 본 때만 고치자고 한다

제안 엔진은 기존 보안 그룹을 쓰는 NIC가 모두 범위 안이고 그 관측이 기간의 처음과 끝에 3,600초 안으로 닿을 때만 그 그룹의 고치기를 내야 한다(SHALL).

#### Scenario: 맞은 적 없는 규칙이 있다

- **GIVEN** 그룹의 모든 NIC가 끊김 없는 관측 하나로 기간의 처음부터 끝까지 관측됐고 `accept` 규칙 하나에 맞은 흐름이 없다
- **WHEN** 제안을 셈한다
- **THEN** `fixes`에 `kind: remove`가 있고 키는 `fix/<그룹>/<순번>/remove`다

#### Scenario: 규칙이 본 것보다 넓다

- **WHEN** `accept` 규칙에 맞은 상대가 규칙의 원격보다 좁은 주소 8개 이하로 접힌다
- **THEN** `fixes`에 `kind: narrow`가 있다
- **AND** 원격 그룹 규칙과 이미 /24(IPv6은 /64)이거나 그보다 좁은 원격은 좁히지 않고, 맞은 상대가 어디서나로 접히면 좁히지 않는다

#### Scenario: 범위 밖에서도 쓰는 그룹이다

- **GIVEN** 그 그룹이 범위 밖의 NIC에도 걸려 있다
- **WHEN** 제안을 셈한다
- **THEN** 그 그룹의 고치기는 없고 `warnings`에 `fix_unobserved`가 붙는다
- **AND** 템플릿의 NIC와 `user` 네트워크의 NIC는 세지 않는다

### Requirement: 셈한 뒤 대상이 바뀌면 제안은 낡은 것이 된다

API는 셈할 때 본 VM·NIC·그룹의 지문이 지금과 다르면 `ready` 제안을 `stale`로 보여야 한다(SHALL).

#### Scenario: 레이블이 바뀐다

- **GIVEN** `ready` 제안의 범위에 든 VM이 있다
- **WHEN** 그 VM의 레이블을 바꾼다
- **THEN** 제안의 `state`는 `stale`이고 레이블을 되돌리면 다시 `ready`다

#### Scenario: 새 흐름만 쌓인다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 새 흐름이 기록되거나 범위의 VM 전원이 바뀐다
- **THEN** 제안은 `ready` 그대로다

#### Scenario: 고칠 그룹이 바뀐다

- **WHEN** 제안이 고치거나 원격으로 가리키는 보안 그룹의 규칙이 바뀐다
- **THEN** 제안은 `stale`이다

### Requirement: 제안을 집행한 것으로 쳐서 돌려 본다

API는 `POST /flow-suggestions/{key}/simulate`에서 고른 묶음과 고치기를 새 그룹이 집행하는 것으로 쳐서 기록된 흐름에 돌려 보아야 한다(SHALL).

#### Scenario: 본문 없이 돌려 본다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 사용자가 본문 없이 `POST /flow-suggestions/{key}/simulate`를 부른다
- **THEN** API는 제안의 기간과 모든 묶음·고치기로 셈해 200을 돌려준다
- **AND** 제안이 근거로 삼은 흐름은 막힐 흐름에 없다

#### Scenario: 낡은 제안도 돌려 본다

- **WHEN** `stale` 제안을 돌려 본다
- **THEN** API는 셈한다
- **AND** 고른 고치기가 가리키는 순번의 규칙이 셈한 때와 다르거나 그 그룹이 없으면 409 `suggestion_stale`이다

#### Scenario: 없는 묶음을 고른다

- **WHEN** `groups`에 제안에 없는 이름을 적는다
- **THEN** API는 400을 돌려준다

#### Scenario: 다른 기간에 돌려 본다

- **WHEN** 사용자가 제안의 기간이 아닌 `window`를 적어 돌려 본다
- **THEN** API는 그 기간에 기록된 흐름으로 셈하고 답의 `window`도 그 기간이다

### Requirement: 적용은 ready 제안에서 고른 것만 받는다

API는 `ready`인 제안만 적용받아 제안을 `applying`으로 바꾸고 Task `flow-suggestion-apply`를 202로 돌려주어야 한다(SHALL).

#### Scenario: 기본값으로 적용한다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 사용자가 본문 없이 `POST /flow-suggestions/{key}/apply`를 부른다
- **THEN** `mode`는 `audit`, `monitor_days`는 14, 고른 것은 모든 묶음과 모든 고치기다
- **AND** Task가 끝나면 `state`는 `applied`이고 새 그룹의 모드는 `audit`이다
- **AND** 감사 설명은 `flow suggestion "<이름>": apply as Audit — <n> groups, <n> fixed groups, <n> NICs, watch 14 days`다

#### Scenario: 곧바로 집행한다

- **WHEN** 사용자가 `mode: enforce`로 적용한다
- **THEN** Task가 끝나면 `state`는 `enforced`이고 새 그룹의 모드는 `enforce`다

#### Scenario: 낡았거나 닫힌 제안을 적용한다

- **WHEN** `stale` 제안을 적용한다
- **THEN** API는 409 `suggestion_stale`을 돌려준다
- **AND** `applied`·`enforced`·`dismissed`이면 409 `suggestion_closed`, `failed`이면 409 `suggestion_not_ready`, `computing`·`applying`이면 409 `suggestion_busy`다

#### Scenario: 가리키는 묶음을 빼고 고른다

- **GIVEN** `db`의 규칙이 원격 그룹 `sg-web`을 가리킨다
- **WHEN** `groups: ["db"]`로 적용한다
- **THEN** API는 400 `remote_group_unselected`를 돌려준다
- **AND** 고른 것이 하나도 없으면 400 `nothing_to_apply`다

#### Scenario: 묶음만 고른다

- **GIVEN** `ready` 제안에 묶음과 기존 그룹의 고치기가 함께 있다
- **WHEN** 사용자가 `groups`만 적고 `fixes`를 적지 않고 적용한다
- **THEN** 고른 묶음과 함께 고치기는 모두 적용된다
- **AND** `fixes: []`를 적으면 고치기는 하나도 적용되지 않는다

### Requirement: 적용은 바꿀 것마다 손으로 바꿀 때의 권한을 본다

API는 새 그룹이 있으면 루트의 `network.config`, 고칠 그룹마다 그 그룹을 바꿀 권한, NIC를 바꿀 VM마다 `vm.config`가 있을 때만 적용을 받아야 한다(SHALL).

#### Scenario: 폴더 권한만 있다

- **GIVEN** 사용자가 제안의 폴더에서만 VM과 흐름의 권한을 가졌다
- **WHEN** 그 사용자가 새 그룹이 있는 제안을 적용한다
- **THEN** API는 403을 돌려주고 제안은 `ready` 그대로다
- **AND** 같은 사용자의 돌려 보기는 200이다

#### Scenario: 적용하는 동안의 권한

- **WHEN** 적용 Task가 그룹과 VM을 바꾼다
- **THEN** Task는 적용을 부른 사용자로 보안 그룹과 VM의 보통 처리기를 부른다
- **AND** 새 그룹을 만들 권한, 원격 그룹의 권한, NIC에 거는 그룹의 권한은 그 처리기가 보고, 없으면 적용은 실패하고 바꾼 것을 되돌린다

### Requirement: 적용 Task는 바꾸기 직전에 제안을 다시 확인한다

적용 Task는 지문이 셈한 때와 다르면 아무것도 바꾸지 않고 실패해야 한다(SHALL).

#### Scenario: 기다리는 동안 대상이 바뀌었다

- **GIVEN** 적용을 받은 뒤 Task가 시작하기 전에 범위의 VM이 바뀌었다
- **WHEN** 적용 Task가 돈다
- **THEN** Task는 `suggestion_stale`로 실패하고 그룹과 NIC는 그대로다

#### Scenario: 차례대로 바꾼다

- **WHEN** 지문이 같다
- **THEN** Task는 새 그룹을 모두 만들고, 규칙을 넣고, 기존 그룹을 고친 뒤 VM마다 NIC에 그룹을 건다
- **AND** 고친 기존 그룹의 모드는 바꾸지 않는다

#### Scenario: 요청이 남아 있지 않다

- **GIVEN** 적용 요청을 받은 노드의 메모리에 그 요청이 없다
- **WHEN** 적용 Task가 돈다
- **THEN** Task는 `apply_lost`로 실패하고 제안은 `ready`로 돌아간다

### Requirement: 적용이 도중에 실패하면 바꾼 것을 되돌린다

적용 Task는 한 걸음이 실패하면 NIC·고친 규칙·만든 그룹의 차례로 되돌리고 제안을 다시 적용할 수 있는 상태로 두어야 한다(SHALL).

#### Scenario: VM 하나가 그 사이 바뀌었다 (실기 미확인)

- **GIVEN** VM 셋에 그룹을 거는 적용이 돌고 있다
- **WHEN** 셋째 VM의 revision이 달라져 쓰기가 거절된다
- **THEN** 앞의 두 VM의 NIC와 만든 그룹이 되돌려지고 Task는 실패한다
- **AND** 제안의 `error`는 `everything this apply changed was undone`으로 끝나고, 바뀐 것이 지문에 드는 값이면 제안은 `stale`로 보인다

#### Scenario: 되돌릴 것이 다시 바뀌었다

- **GIVEN** 적용이 기존 그룹의 규칙을 고친 뒤 다른 사람이 그 규칙을 다시 바꿨다
- **WHEN** 적용의 뒤 걸음이 실패해 되돌린다
- **THEN** Task는 그 그룹의 규칙을 그대로 두고 `error`의 `could not undo`에 적는다
- **AND** 적용이 만든 그룹을 쓰는 NIC가 남아 있으면 그 그룹도 지우지 않고 적는다

#### Scenario: Task가 끊긴다

- **WHEN** 적용 Task가 시간 제한에 걸리거나 노드가 다시 시작해 끊긴다
- **THEN** 제안은 `ready`가 되고 `error`는 다시 적용하기 전에 그룹과 NIC를 확인하라고 알린다
- **AND** 그때까지 바꾼 것은 되돌리지 않는다

#### Scenario: 다 바꾼 뒤 제안에 쓰지 못한다

- **GIVEN** 적용 Task가 그룹과 NIC를 모두 바꿨다
- **WHEN** 제안에 결과를 쓰지 못한다
- **THEN** Task는 `applied, but the suggestion status could not be written`으로 실패하고 바꾼 것은 되돌리지 않는다

### Requirement: 적용한 VM의 막힘을 지켜보는 관측을 켠다

적용 Task는 NIC에 그룹을 건 VM을 범위로 하고 막힘만 기록하는 흐름 관측을 `monitor_days` 동안 켜야 한다(SHALL).

#### Scenario: 14일 지켜본다

- **WHEN** 사용자가 기본값으로 적용한다
- **THEN** `log`가 `allowed: false`, `denied: true`이고 끝이 14일 뒤인 관측이 생긴다
- **AND** 제안의 `applied.watch`와 `applied.monitor_until`에 적힌다

#### Scenario: 지켜보지 않는다

- **WHEN** `monitor_days: 0`으로 적용한다
- **THEN** 관측을 만들지 않는다
- **AND** 30을 넘으면 API는 400을 돌려준다

#### Scenario: 관측을 만들 수 없다

- **WHEN** 관측 상한 때문에 만들 수 없다
- **THEN** 적용은 성공하고 `applied.warnings`와 Task의 경고에 까닭이 적힌다

### Requirement: 집행은 적용한 제안에서 사람이 올린다

API는 `POST /flow-suggestions/{key}/enforce`를 `applied` 제안에서만 받아 적용이 만든 그룹의 모드를 `enforce`로 바꾸어야 한다(SHALL).

#### Scenario: 기록만에서 집행으로 올린다

- **GIVEN** `applied` 제안이 있다
- **WHEN** 그룹마다 바꿀 권한과 VM마다 `vm.config`가 있는 사용자가 집행을 부른다
- **THEN** API는 200을 돌려주고 만든 그룹의 모드는 `enforce`, 제안은 `enforced`이며 `applied.enforced_at`이 적힌다
- **AND** 다시 불러도 200이다
- **AND** 처음 집행의 감사 설명은 `flow suggestion "<이름>": enforced <n> groups`다

#### Scenario: 적용하지 않은 제안이다

- **WHEN** `ready` 제안에 집행을 부른다
- **THEN** API는 409 `suggestion_not_applied`를 돌려준다

#### Scenario: 막힐 뻔한 연결이 남아 있다

- **GIVEN** 적용한 뒤 `would_deny`가 기록됐다
- **WHEN** 집행을 부른다
- **THEN** API는 그 수를 보지 않고 집행한다

#### Scenario: 그 사이 그룹이 지워졌다

- **GIVEN** 적용이 만든 그룹 둘 가운데 하나가 지워졌다
- **WHEN** 집행을 부른다
- **THEN** API는 지워진 그룹을 건너뛰고 남은 그룹을 `enforce`로 바꾼다
- **AND** 그룹 하나를 바꾸다 실패하면 앞서 바꾼 그룹은 `enforce`로 남고 제안은 `applied`라 다시 부를 수 있다

### Requirement: 제안을 선언형 문서로 내보낸다

API는 `GET /flow-suggestions/{key}/manifest`에서 보안 그룹의 문서와 NIC마다 걸 그룹의 표를 돌려주어야 한다(SHALL).

#### Scenario: 적용하기 전에 내보낸다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 사용자가 `GET /flow-suggestions/{key}/manifest`를 부른다
- **THEN** 새 그룹의 문서는 `mode: audit`이고 `?mode=enforce`이면 `mode` 칸이 없다
- **AND** VM의 문서는 없고 `{vm, vm_name, nic, security_groups}` 표가 있다

#### Scenario: 고칠 기존 그룹도 내보낸다

- **GIVEN** `ready`나 `stale` 제안에 기존 그룹의 고치기가 있다
- **WHEN** 내보내기를 부른다
- **THEN** 새 그룹의 문서 뒤에 고친 뒤의 규칙과 지금 모드를 담은 기존 그룹의 문서가 있다
- **AND** 고칠 규칙이 셈한 때와 다르면 409 `suggestion_stale`, `computing`·`applying`이면 409 `suggestion_busy`, `dismissed`이면 409 `suggestion_closed`다

#### Scenario: 적용한 뒤에 내보낸다

- **GIVEN** `applied`나 `enforced` 제안이 있다
- **WHEN** 내보내기를 부른다
- **THEN** 문서는 지금 살아 있는 그룹의 스펙이고 `mode` 질의는 쓰지 않는다

### Requirement: 버린 제안은 30일 뒤에 지운다

API는 `DELETE /flow-suggestions/{key}`에서 제안을 `dismissed`로 바꾸고, 리더는 닫힌 지 30일이 지난 제안을 지워야 한다(SHALL).

#### Scenario: 한 번 버리고 한 번 지운다

- **GIVEN** `ready` 제안이 있다
- **WHEN** 사용자가 `DELETE /flow-suggestions/{key}`를 부른다
- **THEN** API는 204를 돌려주고 `state`는 `dismissed`다
- **AND** 다시 부르면 제안이 지워지고, `failed` 제안은 처음 부를 때 지워진다
- **AND** 감사 설명은 버리면 `flow suggestion "<이름>" dismissed`, 지우면 `flow suggestion "<이름>" deleted`다

#### Scenario: 적용 중이다

- **WHEN** `applying` 제안에 지우기를 부른다
- **THEN** API는 409 `suggestion_busy`를 돌려준다

#### Scenario: 적용한 제안을 버린다

- **WHEN** `applied` 제안을 버린다
- **THEN** 만든 그룹과 NIC의 설정은 그대로이고 그 제안의 집행은 409 `suggestion_not_applied`다

#### Scenario: 활성 제안은 남는다

- **GIVEN** `ready` 제안이 30일 넘게 그대로 있다
- **WHEN** 리더가 정리를 한다
- **THEN** 그 제안은 지워지지 않는다

### Requirement: CLI는 셈과 적용이 끝날 때까지 기다린다

CLI의 `flow suggest`와 `flow suggestion apply`는 `--no-wait`가 없으면 Task가 끝날 때까지 기다린 뒤 결과를 보여야 한다(SHALL).

#### Scenario: 제안을 만들고 적용한다

- **WHEN** 사용자가 `flow suggest --folder /prod --since 7d`를 부른다
- **THEN** CLI는 Task가 끝난 뒤 제안을 다시 읽어 요약한다
- **AND** `flow suggestion apply`는 `--enforce`가 없으면 `audit`, `--monitor-days`가 없으면 14일로 보낸다

#### Scenario: 나머지 명령

- **WHEN** 사용자가 `flow suggestion list`, `flow suggestion get`, `flow suggestion simulate`, `flow suggestion enforce`, `flow suggestion dismiss`, `flow suggestion manifest`를 부른다
- **THEN** CLI는 맞는 API를 한 번 부르고, `dismiss`는 `DELETE /flow-suggestions/{key}`를 부른다
- **AND** 목록은 표, 내보내기는 YAML, 버리기와 집행은 요약 글로 보이고, 버리기가 아니면 `--json`으로 JSON을 보인다

### Requirement: 웹은 상태에 맞는 단추를 보이고 위험한 집행에 이름을 묻는다

웹은 제안의 상태와 사용자의 권한에 맞는 단추만 보이고, 막힐 뻔한 연결이 있거나 아직 모르면 제안 이름을 입력해야 집행하게 해야 한다(SHALL).

#### Scenario: 막힐 뻔한 연결이 있다

- **GIVEN** `/flow-suggestions/:name`에서 `applied` 제안의 그룹에 `would_deny`가 3 기록돼 있다
- **WHEN** 사용자가 집행 단추를 누른다
- **THEN** 확인 창은 제안 이름을 입력하기 전까지 집행 단추를 막는다
- **AND** 0이고 모든 그룹의 수를 읽었으면 이름을 묻지 않는다

#### Scenario: 낡은 제안이다

- **WHEN** 제안이 `stale`이다
- **THEN** 적용 단추와 규칙 빼기 단추가 없고 다시 셈하기 단추가 있다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 웹이 노드 목록을 읽을 수 있고 노드 하나가 기능 `flow-suggestions`를 알리지 않는다
- **WHEN** 사용자가 `/flow-suggestions`를 연다
- **THEN** 목록 대신 일부 노드가 제안을 모른다는 안내가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 제안을 바꾸는 요청은 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/flow_suggestions.rs::create_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::patch_flow_suggestion` `crates/orbivisor-api/src/flow_apply.rs::apply_flow_suggestion` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/flow_suggestions.rs::suggestions_follow_permissions_and_limits` `crates/orbivisor-api/tests/flow_suggestions.rs::apply_needs_group_and_vm_rights` | 시험 |
| 제안 만들기는 셈 Task를 돌린다 | `crates/orbivisor-api/src/flow_suggestions.rs::create_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::default_name` `crates/orbivisor-api/src/flow_suggestions.rs::compute` `crates/orbivisor-api/src/resources.rs::check_name` `web/src/flows/create/SuggestionCard.tsx::suggestionBody` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_computed_edited_and_dismissed` `web/src/flows/SuggestionPages.test.tsx` | 시험 |
| 기간은 허용까지 기록한 관측에 맞춘다 | `crates/orbivisor-api/src/flow_suggestions.rs::window_for` `crates/orbivisor-api/src/flow_suggestions.rs::create_flow_suggestion` `crates/orbivisor-types/src/flow_suggest.rs::observed_spans` `crates/orbivisor-types/src/flow_suggestion.rs::validate` | `crates/orbivisor-api/tests/flow_suggestions.rs::suggestions_follow_permissions_and_limits` `crates/orbivisor-api/tests/flow_suggestions.rs::without_a_flow_source_the_suggestion_fails` `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_computed_edited_and_dismissed` | 시험 |
| 활성 제안은 16개, 보관하는 제안은 64개까지다 | `crates/orbivisor-api/src/flow_suggestions.rs::check_limits` `crates/orbivisor-types/src/flow_suggestion.rs::MAX_ACTIVE_SUGGESTIONS` `crates/orbivisor-types/src/flow_suggestion.rs::MAX_STORED_SUGGESTIONS` | `crates/orbivisor-api/tests/flow_suggestions.rs::suggestions_follow_permissions_and_limits` | 시험 |
| 제안은 범위를 볼 수 있는 사람에게만 보인다 | `crates/orbivisor-api/src/flow_suggestions.rs::find` `crates/orbivisor-api/src/flow_suggestions.rs::list_flow_suggestions` `crates/orbivisor-api/src/flow_suggestions.rs::present` `crates/orbivisor-api/src/flow_suggestions.rs::hide_peer` `crates/orbivisor-api/src/flow_watches.rs::visible` `crates/orbivisor-api/src/flow_watches.rs::require_scope` | `crates/orbivisor-api/tests/flow_suggestions.rs::suggestions_follow_permissions_and_limits` | 시험 |
| 울타리 토큰은 울타리 안의 제안만 만들고 바꾼다 | `crates/orbivisor-api/src/flow_suggestions.rs::create_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::patch_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::delete_flow_suggestion` `crates/orbivisor-api/src/flow_watches.rs::require_fenced_scope` `crates/orbivisor-api/src/fence.rs::label_new` `crates/orbivisor-api/src/fence.rs::require_inside` `crates/orbivisor-api/src/fence.rs::check_route` | — | 코드 |
| 셈의 실패와 빠진 기록을 제안에 남긴다 | `crates/orbivisor-api/src/flow_suggestions.rs::evaluate` `crates/orbivisor-api/src/flow_suggestions.rs::compute` `crates/orbivisor-api/src/flow_suggestions.rs::failed` `crates/orbivisor-api/src/flow_suggestions.rs::plan_upkeep` `crates/orbivisor-types/src/flow_suggest.rs::suggest` | `crates/orbivisor-api/tests/flow_suggestions.rs::without_a_flow_source_the_suggestion_fails` `crates/orbivisor-api/tests/flow_suggestions.rs::recorded_flows_feed_the_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::upkeep_plan` `crates/orbivisor-types/src/flow_suggest/tests.rs::group_names` | 시험 (실기 미확인) |
| 그룹이 없고 관측된 NIC만 묶는다 | `crates/orbivisor-types/src/flow_suggest.rs::suggest` `crates/orbivisor-types/src/flow_suggest.rs::observed_spans` | `crates/orbivisor-types/src/flow_suggest/tests.rs::membership` `crates/orbivisor-types/src/flow_suggest/tests.rs::observed_spans_follow_watches` | 시험 |
| 묶는 방법은 넷이고 auto는 레이블을 먼저 본다 | `crates/orbivisor-types/src/flow_suggest.rs::auto` `crates/orbivisor-types/src/flow_suggest.rs::by_label` `crates/orbivisor-types/src/flow_suggest.rs::by_folder` `crates/orbivisor-types/src/flow_suggest.rs::by_behavior` `crates/orbivisor-types/src/flow_suggest.rs::by_vm` `crates/orbivisor-types/src/flow_suggest.rs::name_drafts` `crates/orbivisor-types/src/flow_suggest.rs::single_linkage` `crates/orbivisor-types/src/flow_suggest.rs::day_floor` `crates/orbivisor-types/src/flow_suggest.rs::sanitize` | `crates/orbivisor-types/src/flow_suggest/tests.rs::auto_choice` `crates/orbivisor-types/src/flow_suggest/tests.rs::three_tier_by_label` `crates/orbivisor-types/src/flow_suggest/tests.rs::three_tier_by_behavior_matches_labels` `crates/orbivisor-types/src/flow_suggest/tests.rs::group_names` | 시험 |
| 사람이 고친 것을 얹어 다시 셈한다 | `crates/orbivisor-api/src/flow_suggestions.rs::patch_flow_suggestion` `crates/orbivisor-types/src/flow_suggest.rs::edit` `crates/orbivisor-api/src/flow_suggestions.rs::compute` `crates/orbivisord/src/flows/query.rs::flows` `web/src/flows/SuggestionPage.tsx` `web/src/flows/model.ts::withMove` `web/src/flows/model.ts::withDrop` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_computed_edited_and_dismissed` `crates/orbivisor-types/src/flow_suggest/tests.rs::edits` `web/src/flows/SuggestionPages.test.tsx` | 시험 |
| 허용된 흐름만 accept 규칙이 된다 | `crates/orbivisor-types/src/flow_suggest.rs::suggest` `crates/orbivisor-types/src/flow_suggest.rs::draft_rules` `crates/orbivisor-types/src/flow_suggest.rs::counts` | `crates/orbivisor-types/src/flow_suggest/tests.rs::limits_and_odd_flows` `crates/orbivisor-types/src/flow_suggest/tests.rs::confidence_boundaries` `crates/orbivisor-types/src/flow_suggest/tests.rs::suggestions_admit_what_was_observed` | 시험 |
| 상대는 원격 그룹이나 관측된 주소로 적는다 | `crates/orbivisor-types/src/flow_suggest.rs::party` `crates/orbivisor-types/src/flow_suggest.rs::remotes` | `crates/orbivisor-types/src/flow_suggest/tests.rs::three_tier_by_label` `crates/orbivisor-types/src/flow_suggest/tests.rs::simple_members_use_addresses` `crates/orbivisor-types/src/flow_suggest/tests.rs::outside_senders_use_their_common_group` | 시험 |
| 공인 주소가 많거나 퍼지면 어디서나 여는 규칙을 낸다 | `crates/orbivisor-types/src/flow_suggest.rs::collapse` `crates/orbivisor-types/src/flow_suggest.rs::remotes` `crates/orbivisor-types/src/flow_suggest.rs::EXTERNAL_ANY_ADDRS` `crates/orbivisor-types/src/flow_suggest.rs::covered_by` | `crates/orbivisor-types/src/flow_suggest/tests.rs::external_collapse_table` `crates/orbivisor-types/src/flow_suggest/tests.rs::anywhere_rules` | 시험 |
| 포트를 범위로 접는다 | `crates/orbivisor-types/src/flow_suggest.rs::port_ranges` `crates/orbivisor-types/src/flow_suggest.rs::draft_rules` | `crates/orbivisor-types/src/flow_suggest/tests.rs::port_folding_and_dynamic_ports` `crates/orbivisor-types/src/flow_suggest/tests.rs::limits_and_odd_flows` `crates/orbivisor-types/src/flow_suggest/tests.rs::three_tier_by_label` | 시험 |
| 규칙이 200개를 넘으면 원격을 넓히고 그래도 넘으면 뺀다 | `crates/orbivisor-types/src/flow_suggest.rs::suggest` `crates/orbivisor-types/src/flow_suggest.rs::fit` `crates/orbivisor-types/src/flow_suggest.rs::MAX_GROUPS` | `crates/orbivisor-types/src/flow_suggest/tests.rs::rule_limit_widens_then_truncates` `crates/orbivisor-types/src/flow_suggest/tests.rs::size_limits` `crates/orbivisor-types/src/flow_suggest/tests.rs::limits_and_odd_flows` | 시험 |
| 나가기 규칙은 고를 때만 낸다 | `crates/orbivisor-types/src/flow_suggest.rs::draft_rules` `crates/orbivisor-types/src/flow_suggest.rs::suggest` | `crates/orbivisor-types/src/flow_suggest/tests.rs::egress_rules` | 시험 |
| 규칙마다 확신도를 매긴다 | `crates/orbivisor-types/src/flow_suggest.rs::score` `crates/orbivisor-types/src/flow_suggest.rs::confidence` | `crates/orbivisor-types/src/flow_suggest/tests.rs::confidence_boundaries` `crates/orbivisor-types/src/flow_suggest/tests.rs::short_windows_warn_and_cap_confidence` | 시험 |
| 기존 그룹은 모든 구성원을 본 때만 고치자고 한다 | `crates/orbivisor-types/src/flow_suggest.rs::fixes` `crates/orbivisor-types/src/flow_suggest.rs::narrow` `crates/orbivisor-types/src/flow_suggest.rs::COVERAGE_SLACK_SECS` `crates/orbivisor-types/src/flow_suggest.rs::observed_spans` | `crates/orbivisor-types/src/flow_suggest/tests.rs::fixes_for_existing_groups` | 시험 |
| 셈한 뒤 대상이 바뀌면 제안은 낡은 것이 된다 | `crates/orbivisor-api/src/flow_suggestions.rs::present` `crates/orbivisor-api/src/flow_suggestions.rs::upkeep` `crates/orbivisor-types/src/flow_suggest.rs::fingerprint` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_computed_edited_and_dismissed` `crates/orbivisor-types/src/flow_suggest/tests.rs::fingerprint_tracks_inputs` `crates/orbivisor-api/src/flow_suggestions.rs::upkeep_plan` | 시험 |
| 제안을 집행한 것으로 쳐서 돌려 본다 | `crates/orbivisor-api/src/flow_suggestions.rs::simulate_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::require_ready` `crates/orbivisor-api/src/flow_suggestions.rs::select_error` `crates/orbivisor-types/src/flow_simulate.rs::suggestion_change` `crates/orbivisor-types/src/flow_simulate.rs::fixed_rules` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` `crates/orbivisor-types/src/flow_simulate/tests.rs::a_suggestion_does_not_block_its_own_flows` `crates/orbivisor-types/src/flow_simulate/tests.rs::fixes_rewrite_existing_rules` | 시험 |
| 적용은 ready 제안에서 고른 것만 받는다 | `crates/orbivisor-api/src/flow_apply.rs::apply_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::require_ready` `crates/orbivisor-api/src/flow_suggestions.rs::select_error` `crates/orbivisor-types/src/flow_simulate.rs::suggestion_change` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` `crates/orbivisor-api/tests/flow_suggestions.rs::a_failed_apply_is_undone` `crates/orbivisor-types/src/flow_simulate/tests.rs::a_suggestion_does_not_block_its_own_flows` | 시험 |
| 적용은 바꿀 것마다 손으로 바꿀 때의 권한을 본다 | `crates/orbivisor-api/src/flow_apply.rs::require_apply` `crates/orbivisor-api/src/flow_apply.rs::forward` `crates/orbivisor-api/src/security_groups.rs::create_security_group` `crates/orbivisor-api/src/vms.rs::check_attachments` | `crates/orbivisor-api/tests/flow_suggestions.rs::apply_needs_group_and_vm_rights` | 시험 |
| 적용 Task는 바꾸기 직전에 제안을 다시 확인한다 | `crates/orbivisor-api/src/flow_apply.rs::run` `crates/orbivisor-api/src/flow_apply.rs::forward` `crates/orbivisor-api/src/flow_apply.rs::take` `crates/orbivisor-api/src/flow_apply.rs::back_to_ready` | — | 코드 |
| 적용이 도중에 실패하면 바꾼 것을 되돌린다 | `crates/orbivisor-api/src/flow_apply.rs::Undo` `crates/orbivisor-api/src/flow_apply.rs::step_error` `crates/orbivisor-api/src/flow_apply.rs::failed` `crates/orbivisor-api/src/flow_suggestions.rs::plan_upkeep` `crates/orbivisor-api/src/flow_apply.rs::run` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_failed_apply_is_undone` | 시험 (실기 미확인) |
| 적용한 VM의 막힘을 지켜보는 관측을 켠다 | `crates/orbivisor-api/src/flow_apply.rs::watch` `crates/orbivisor-api/src/flow_apply.rs::apply_flow_suggestion` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` `crates/orbivisor-api/tests/flow_suggestions.rs::a_failed_apply_is_undone` `crates/orbivisor-api/tests/flow_suggestions.rs::apply_needs_group_and_vm_rights` | 시험 |
| 집행은 적용한 제안에서 사람이 올린다 | `crates/orbivisor-api/src/flow_apply.rs::enforce_flow_suggestion` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` `crates/orbivisor-api/tests/flow_suggestions.rs::apply_needs_group_and_vm_rights` | 시험 |
| 제안을 선언형 문서로 내보낸다 | `crates/orbivisor-api/src/flow_apply.rs::flow_suggestion_manifest` `crates/orbivisor-types/src/flow_suggest.rs::group_specs` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_simulated_applied_and_enforced` | 시험 |
| 버린 제안은 30일 뒤에 지운다 | `crates/orbivisor-api/src/flow_suggestions.rs::delete_flow_suggestion` `crates/orbivisor-api/src/flow_suggestions.rs::plan_upkeep` `crates/orbivisor-types/src/flow_suggestion.rs::CLOSED_KEEP_SECS` | `crates/orbivisor-api/tests/flow_suggestions.rs::a_suggestion_is_computed_edited_and_dismissed` `crates/orbivisor-api/tests/flow_suggestions.rs::without_a_flow_source_the_suggestion_fails` `crates/orbivisor-api/src/flow_suggestions.rs::upkeep_plan` | 시험 |
| CLI는 셈과 적용이 끝날 때까지 기다린다 | `crates/orbivisorctl/src/flow.rs::suggest` `crates/orbivisorctl/src/flow.rs::suggest_body` `crates/orbivisorctl/src/flow.rs::suggestion` `crates/orbivisorctl/src/flow.rs::write_applied` `crates/orbivisorctl/src/flow.rs::manifest_text` | — | 코드 |
| 웹은 상태에 맞는 단추를 보이고 위험한 집행에 이름을 묻는다 | `web/src/flows/SuggestionPage.tsx` `web/src/flows/SuggestionsPage.tsx` `web/src/flows/feature.ts` `web/src/flows/api.ts::isOldServer` | `web/src/flows/SuggestionPages.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-flow-sg-design.md` 8절·9절이 묶기·규칙·확신도·돌려 보기·적용을 정했고, 계획 89의 단계 89-6(셈), 89-7(돌려 보기·적용·집행),
  89-8(웹), 89-9(실험실 확인)가 넣었다. 계획 102의 단계 102-3이 새 그룹을 만들 권한을 루트의 `network.config`로 처리기에서 보게 했다.
- **실기 확인**: 계획 89의 실험실 기록은 `auto`와 `label:tier` 제안, 돌려 보기, 기록만 적용, 막힐 뻔한 연결의 기록, 집행을 통과로 적었다. 둘은 실제 클러스터에서 확인하지 않아
  근거에 `(실기 미확인)`을 붙였다.
  - 적용이 도중에 실패했을 때의 되돌림: 실험실에서 만들지 못했고 API 시험만 있다고 적었다.
  - "일부만 읽는다"의 `flows_truncated`: 큰 범위에서 보는 일을 단계 89-9로 미뤘고, 그 단계의 기록에 결과가 없다.
- **문서와 코드의 차이**:
  - 안내서 `docs/guide/flows.md`의 "제안"은 바깥 주소가 16개를 넘으면 /24나 /16으로 접는다고 적었다. 코드는 같은 /24의 주소 둘부터 /24로 접고, 공인 주소는 16개부터 어디서나로 열며,
    /16으로 접는 단계가 없다(`crates/orbivisor-types/src/flow_suggest.rs::collapse`).
  - 설계 8.3은 사설 대역의 바깥 주소를 그대로 둔다고 적었지만, 코드는 같은 /24의 사설 주소 둘부터 /24로 접는다(같은 함수).
  - 안내서는 적용 중에 노드가 다시 시작하면 Task가 `apply_lost`라고 적었다. 코드에서 `apply_lost`는 시작할 때 요청이 메모리에 없는 때이고, 도는 중에 끊기면 제안의 `error`에 다른 글이
    적히며 되돌리지 않는다.
  - 안내서의 "적용"은 되돌릴 때 그 사이 남이 바꾼 것을 두고 글에 적는다고 했다. 코드에서 그런 것은 규칙이 다시 바뀐 기존 그룹뿐이다. 남이 그룹 목록을 바꾼 NIC는 두지만 적지 않고,
    만든 그룹은 쓰는 NIC가 없으면 남이 고쳤어도 지운다(`crates/orbivisor-api/src/flow_apply.rs::Undo`).
  - 안내서는 확신도를 본 날 수·연결 수·막힘 포함으로 설명한다. 코드는 본 구성원의 비율과 접은 포트도 본다.
  - 설계 8.6은 만들 때의 리비전이 바뀌면 `stale`이라고 적었다. 코드는 내용의 지문을 견주어 되돌리면 다시 `ready`다.
  - 설계 9.3은 웹이 막힐 뻔한 흐름의 목록을 보이고 "규칙에 더하기"를 고르게 한다고 적었다. 웹에는 그룹마다의 수와 이름 입력만 있다(`web/src/flows/SuggestionPage.tsx`).
  - 안내서의 울타리 토큰 줄은 관측만 말한다. 코드는 제안의 만들기·고치기·버리기·돌려 보기도 연다(`crates/orbivisor-api/src/fence.rs::FENCED_WRITES`). 대장 `D-26`은 다른 안내서의 같은 누락이다.
  - 웹 카드의 주석은 기간 상한 30일을 서버의 것으로 적었다. 서버와 CLI의 상한은 90일이고 30일은 웹에만 있어, 웹에서는 31~90일의 제안을 만들 수 없다
    (`web/src/flows/create/SuggestionCard.tsx`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - "적용이 만들 그룹에 더 필요한 기능이 있다", "쓸 수 없는 이름을 적는다", "기간을 적는다", "닫힌 제안이 자리를 채웠다", "일부만 읽는다"
  - "이름을 적지 않는다"의 끝 여덟 자(시험은 `suggestion-`으로 시작하는 것만 본다)
  - "행동으로 묶는다"의 0.75 경계·2일 문턱·이어진 VM
  - "다시 셈해도 기간은 그대로다" 모두(기간이 그대로인 것과 시간 칸), "보낼 것이 없거나 받을 수 없는 상태다"의 `suggestion_busy`, "읽은 뒤에 제안이 바뀌었다"(웹 시험은 `If-Match`를 보내는 것만 본다)
  - "쓸 수 없는 묶음 이름을 적는다"의 202와 `failed`(엔진 시험은 오류까지만 본다), "웹에서 고친다"의 되살리기와 고치기 빼기
  - "부하 분산기나 노드가 보낸다", "넓은 원격이 좁은 주소를 덮는다", "접힌 기록이 있다"의 원격 그룹까지 합치는 것
  - "넓혀서 들어간다"의 `widened` 표시와 넓혀서 200개 안에 드는 때, "넓혀도 넘는다"의 빼는 차례
  - "기간이 짧다"의 `out/drop`, "놓친 기록이 있는 칸에서 나왔다"
  - "규칙이 본 것보다 넓다"의 8개 한도와 원격 그룹 제외, "범위 밖에서도 쓰는 그룹이다"의 세지 않는 NIC
  - "고칠 그룹이 바뀐다"(시험은 만들 이름의 그룹이 생기는 것과 상관없는 그룹만 본다)
  - "낡은 제안도 돌려 본다"의 200, "다른 기간에 돌려 본다"
  - "낡았거나 닫힌 제안을 적용한다"의 `suggestion_not_ready`와 `suggestion_busy`, "묶음만 고른다"
  - 적용 권한의 고칠 그룹과 VM마다의 `vm.config`(시험은 루트 `network.config`가 없는 403만 본다), "적용하는 동안의 권한"
  - 적용이 기존 그룹을 고치는 것과 그 되돌림(API 시험의 제안에는 고치기가 없다), "되돌릴 것이 다시 바뀌었다", "Task가 끊긴다", "다 바꾼 뒤 제안에 쓰지 못한다"
  - "관측을 만들 수 없다", "막힐 뻔한 연결이 남아 있다", "그 사이 그룹이 지워졌다"
  - "고칠 기존 그룹도 내보낸다", "적용한 뒤에 내보낸다"의 `mode` 질의
  - "적용 중이다", "적용한 제안을 버린다", "활성 제안은 남는다"
  - 웹의 권한에 맞는 단추와 "기능을 모르는 노드가 있다"의 노드 목록(시험은 409를 흉내 낸 답으로 안내를 본다)
  - 만들기·고치기·버리기·적용·집행의 감사 설명
- **다루지 않는 것**:
  - 흐름에 돌려 보는 셈의 뜻(기간, 모르는 NIC, 답의 상한, 오류)과 규칙마다 맞은 수, 그룹의 모드와 원격 그룹, 그룹의 권한 — `security-groups`. 규칙이 실제로 걸리는 것 — `security-group-enforcement`
  - 범위의 다섯 칸과 그 검사, 관측의 켜기·상한·끝 — `flow-watches`. 흐름을 모으고 접고 보관하는 것 — `flow-collect`. 흐름 조회 — `flow-observe`
  - 울타리를 정하는 것과 울타리 토큰이 부를 수 있는 쓰기 경로의 목록(대장 `D-26`) — `api-tokens`. 울타리 토큰이 만들고 바꿀 제안은 이 스펙이 다룬다.
  - 변경 구독(`/watch`)에서 제안을 거르는 것 — `watch-stream`. Task를 읽는 권한(대장 `Q-17`) — `tasks`
  - 감사 기록의 공통 규칙 — `audit-recording`(제안의 감사 설명은 이 스펙이 적는다)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-923`: 제안의 범위가 볼 수 없는 객체를 덮으면 404 글에 그 이름이 담긴다. 대장 `Q-1272`: VM을 담지 못하는 폴더를 범위로 적은 400도 같은 함수에서 나온다.
  - 결함 의심: `flow-suggest`와 `flow-suggestion-apply`가 Task 주인 표에 없어 루트의 `cluster.read`로 본다. 폴더 권한만 가진 사용자는 제안을 만들고도 그 Task를 읽지 못하고, `flow suggest`의
    기다리기도 실패할 수 있다. 대장 `Q-17`과 같은 뿌리다(`crates/orbivisor-api/src/authz/owners.rs::task`).
  - 결함 의심: 고치기를 낼 때 여러 관측을 처음 시작부터 마지막 끝까지 한 구간으로 본다. 관측 사이가 비어도 기간 내내 관측된 것으로 쳐서, 빈 때에만 쓰인 규칙을 빼자고 할 수 있다. 설계 8.4는
    기간 내내 관측된 때만 낸다고 적었다(`crates/orbivisor-types/src/flow_suggest.rs::observed_spans`).
  - 결함 의심: `short_window` 경고와 `high`를 막는 것은 기간의 길이만 보고 관측의 길이를 보지 않는다. 7일을 적고 관측이 사흘뿐이면 경고가 없고, 사흘 동안 모든 구성원에서 1,000연결 이상
    보인 규칙은 71점으로 `high`다. 웹은 늘 기간을 적어 보낸다(`crates/orbivisor-types/src/flow_suggest.rs::suggest` `crates/orbivisor-api/src/flow_suggestions.rs::window_for`).
  - 결함 의심: 고치기는 맞은 규칙을 기록된 때의 순번으로 센다. 기간 중에 그룹의 규칙 차례가 바뀌었으면 다른 규칙의 맞음으로 셀 수 있다(`crates/orbivisor-types/src/flow_suggest.rs::fixes`).
  - 결함 의심: 고친 `edits`를 쓴 뒤 셈 Task를 만들지 못하거나 `computing`으로 바꾸지 못하면 제안은 앞 결과를 지닌 `ready`로 남는다(뒤의 경우는 셈이 끝날 때까지). 지문이 `edits`를 보지 않아
    고치기 전의 결과가 적용될 수 있다. `stale`이던 제안은 지문이 막는다(`crates/orbivisor-api/src/flow_suggestions.rs::patch_flow_suggestion`).
  - 결함 의심: 고치기의 두 쓰기 사이에 적용이 들어오면 셈 Task가 `applying`인 제안에 결과를 써 `ready`로 돌린다. 적용이 이미 돌고 있었으면 그룹과 NIC는 바뀌었는데 `applied`가 남지 않아
    집행으로 올릴 수 없다(`crates/orbivisor-api/src/flow_suggestions.rs::compute`).
  - 결함 의심: 되돌림은 남이 그룹 목록을 바꾼 NIC를 두면서 적지 않아 `everything this apply changed was undone`이라고 할 수 있고, 만든 그룹은 남이 고쳤는지 보지 않고 지운다
    (`crates/orbivisor-api/src/flow_apply.rs::Undo`).
  - 결함 의심: 제안을 볼 권한은 지금 범위에 든 VM으로만 본다. 셈한 뒤 범위를 떠난 VM의 이름과 근거가 결과에 남는다. 폴더가 아닌 범위가 VM을 하나도 덮지 않게 되면 `network.flows`를 어디엔가
    가진 사람 모두에게 보인다(폴더 범위는 그 폴더의 권한을 따로 본다, `crates/orbivisor-api/src/flow_watches.rs::visible`).
  - 결함 의심: 내보내기는 제안을 볼 권한만 본다. 보안 그룹을 읽을 권한이 없어도 고칠 그룹과 적용한 그룹의 지금 규칙이 보인다(`crates/orbivisor-api/src/flow_apply.rs::flow_suggestion_manifest`).
  - 결함 의심: 웹의 적용 창은 묶음을 하나 이상 골라야 해서 고치기만 있는 제안을 적용할 수 없다. 창에는 고치기가 함께 적용된다는 말도, 고치기를 고르는 칸도 없다(상세 화면에서 미리 뺄 수는 있다,
    `web/src/flows/SuggestionPage.tsx`).
  - 결함 의심: CLI의 돌려 보기 요약은 답하지 않은 노드만 알리고 기록이 잘린 것(`truncated`)은 알리지 않는다. 웹은 알린다(`crates/orbivisorctl/src/flow.rs::write_simulation`).
  - 결함 의심: 돌려 보기는 새 그룹과 고칠 그룹의 합이 64개를 넘으면 400인데 적용에는 그 상한이 없다. 묶음이 64개인 제안은 고치기가 하나만 있어도 전체를 돌려 볼 수 없다
    (`crates/orbivisor-types/src/flow_simulate.rs::apply_change`).
  - 결함 의심: 사람이 적은 묶음 이름은 `sg-`를 붙여 63자까지 받는데, 같은 이름의 그룹이 있으면 `-2`가 더 붙어 63자를 넘을 수 있다. 제안은 `ready`지만 적용은 그룹 만들기에서 실패한다
    (`crates/orbivisor-types/src/flow_suggest.rs::edit`).
  - 의문: 설계 8.3의 "/16 넷 이상에 퍼지면"은 수 4로도 네트워크(net)로도 읽힌다. 코드는 /16 둘이면 이미 어디서나로 열고 시험도 그렇게 단언한다. 4를 뜻했으면 코드가 더 넓게 연다
    (`crates/orbivisor-types/src/flow_suggest.rs::collapse`).
  - 의문: 기간 중에 범위에 든 VM은 그 앞 때도 관측된 것으로 친다. 코드 주석이 어림이라고 밝혔지만, 고치기의 "모든 구성원을 봤다"는 조건에도 그대로 쓴다
    (`crates/orbivisor-types/src/flow_suggest.rs::observed_spans`).
  - 의문: 적용을 받은 뒤 부른 사용자의 권한이 거두어져도, 기존 그룹을 바꿀 권한과 VM의 `vm.config`는 202 앞에서만 보므로 그 적용은 멈추지 않는다(`crates/orbivisor-api/src/flow_apply.rs::require_apply`).
  - 의문: 고치기만 적용하면 `mode: audit`이어도 제안은 `enforced`가 된다. 설계는 이때의 상태를 적지 않았다(`crates/orbivisor-api/src/flow_apply.rs::run`).
  - 의문: 기록이 빠지거나 잘려도 규칙 빼기·좁히기와 확신도는 그대로이고 경고만 붙는다(`crates/orbivisor-api/src/flow_suggestions.rs::evaluate`).
  - 의문: `failed` 제안을 다시 셈할 때는 활성 상한 16을 보지 않는다(`crates/orbivisor-api/src/flow_suggestions.rs::patch_flow_suggestion`).
