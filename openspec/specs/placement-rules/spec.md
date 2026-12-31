# placement-rules

> 기준 main `439f0bb0` (2026-12-31) · 도메인 placement · 계보 계획 50, 94, 120, 194 · 안내서 `docs/guide/ha.md#배치-규칙과-ha-정책`

## Purpose

배치 규칙은 VM끼리 같은 노드에 두거나 떼어 두고, VM을 정한 노드에 두거나 피하게 하는 클러스터 리소스다. hard 규칙은 지켜야 하는 조건이고 soft
규칙은 벌점이다. 클러스터 관리자가 API·CLI·웹으로 만들고, 저장하기 전에 지금 VM 가운데 무엇이 규칙을 어기는지 미리 본다. 스케줄러가 VM을 켤
노드를 거르는 조건 가운데 다른 capability가 맡지 않은 것과, 남은 후보를 견주는 차례도 여기에 적는다.

## Requirements

### Requirement: 클러스터 관리자만 규칙을 바꾸고 클러스터를 읽는 사람은 본다

API는 `GET /placement-rules`와 `GET /placement-rules/{key}`에 루트의 `cluster.read`를, `POST /placement-rules`·`PUT /placement-rules/{key}`·
`DELETE /placement-rules/{key}`·`POST /placement-rules/-preview`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 관리자가 만들고 viewer가 읽는다

- **WHEN** 관리자가 이름 `apart`, `{"kind": "anti-affinity", "vms": ["web-1", "web-2"]}`로 `POST /placement-rules`를 부른다
- **THEN** 201이고 `spec`에 `enabled` `true`, `ha_may_violate` `false`, `nodes` `[]`가 채워진다
- **AND** 역할이 viewer인 사용자의 `GET /placement-rules`는 200이고 `items[0].name`이 `apart`다

#### Scenario: 관리자가 아닌 사용자가 바꾼다

- **WHEN** 역할이 operator인 사용자가 만들기·바꾸기·지우기·미리보기를 부른다
- **THEN** 넷 다 403이다

### Requirement: 종류에 맞는 고르기만 받는다

API는 VM을 `vms`와 `vm_tag` 가운데 하나로 고르지 않았거나, VM끼리 규칙이 노드 칸을 갖거나 `vms`가 둘보다 적거나, VM과 노드 규칙이 `nodes`·
`node_tag`·`node_group` 가운데 정확히 하나를 갖지 않으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: VM 고르기가 틀렸다

- **WHEN** `{"kind": "affinity", "vms": ["a", "b"], "vm_tag": "app=web"}`로 만든다
- **THEN** 400이고 `message`는 `give exactly one of vms and vm_tag`다
- **AND** `{"kind": "anti-affinity", "vms": ["a"]}`는 400 `anti-affinity rules need at least two VMs`다

#### Scenario: 노드 고르기가 틀렸다

- **WHEN** `{"kind": "affinity", "vms": ["a", "b"], "nodes": ["node1"]}`로 만든다
- **THEN** 400이고 `message`는 `affinity rules are between VMs; they take no nodes or node_tag`다
- **AND** 노드 칸이 없는 `node-affinity`는 400 `node-affinity rules need exactly one of nodes and node_tag`다
- **AND** `node_group`과 `nodes`를 함께 준 `node-affinity`는 400 `node-affinity rules need exactly one of nodes, node_tag and node_group`다

#### Scenario: 이름과 태그의 모양

- **WHEN** `vm_tag`가 `app`이다(`=`가 없다)
- **THEN** 400 `tag "app" must be key=value`다. 값이 빈 `app=`은 받는다
- **AND** 목록에 같은 이름이 두 번 있거나 리소스 이름 모양이 아닌 이름이 있으면 400이다
- **AND** `priority`처럼 모르는 칸이나 `together`처럼 모르는 `kind`가 있으면 400이다

### Requirement: 규칙의 이름은 리소스 이름이고 하나뿐이다

API는 `POST /placement-rules`의 `name`이 리소스 이름 꼴이 아니거나 id(UUID) 꼴이면 400으로, 같은 이름의 규칙이 이미 있으면 409 `name_taken`으로
거절해야 한다(SHALL).

#### Scenario: id처럼 생긴 이름

- **WHEN** `name`을 `6f1c2d3e-0000-4000-8000-000000000001`로 만든다
- **THEN** 400이고 `message`는 `invalid name "6f1c2d3e-0000-4000-8000-000000000001": names must not look like an id`다

#### Scenario: 이미 있는 이름

- **GIVEN** 규칙 `apart`가 있다
- **WHEN** 이름 `apart`로 다른 규칙을 만든다
- **THEN** 409 `name_taken`이고 있던 규칙은 그대로다

### Requirement: 벌점과 어겨도 됨은 맞는 종류에만 준다

API는 `weight`를 soft 규칙에만 1~100으로, `ha_may_violate` `true`를 hard 규칙에만 받고 어긋나면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: hard 규칙의 벌점

- **WHEN** `{"kind": "anti-affinity", "vms": ["a", "b"], "weight": 10}`으로 만든다
- **THEN** 400 `weight is only for soft rules, not anti-affinity`다

#### Scenario: soft 규칙의 벌점 범위

- **WHEN** `soft-anti-affinity` 규칙에 `weight` 0이나 101을 준다
- **THEN** 400 `weight must be between 1 and 100`이다. 100은 받는다
- **AND** `weight`를 빼면 저장된 규칙에도 칸이 없고 벌점은 50으로 셈한다

#### Scenario: soft 규칙에 어겨도 됨

- **WHEN** `{"kind": "soft-affinity", "vms": ["a", "b"], "ha_may_violate": true}`로 만든다
- **THEN** 400 `ha_may_violate is only for hard rules, not soft-affinity`다

### Requirement: 규칙의 노드는 있어야 하고 VM은 없어도 된다

API는 만들기·바꾸기·미리보기의 `nodes`에 클러스터에 없는 노드 이름이 있으면 400으로 거절하되, `vms`의 이름은 아직 없는 VM이어도 받아야 한다(SHALL).

#### Scenario: 없는 노드

- **WHEN** `{"kind": "node-anti-affinity", "vms": ["a"], "nodes": ["ghost"]}`로 만든다
- **THEN** 400 `node "ghost" not found`다

#### Scenario: 나중에 만들 VM

- **GIVEN** VM `web-1`과 `web-2`가 없다
- **WHEN** 두 이름의 `anti-affinity` 규칙을 만든다
- **THEN** 201이다

### Requirement: 모든 노드가 규칙을 알 때만 저장한다

API는 기능 `ha-placement`를 알리지 않은 노드가 하나라도 있으면 규칙의 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 규칙 `ab`가 있고 노드 하나가 `ha-placement`를 알리지 않는다
- **WHEN** 규칙 `cd`를 만들고 `ab`를 바꾼다
- **THEN** 둘 다 409 `cluster_upgrading`이다
- **AND** `DELETE /placement-rules/ab`는 204다

#### Scenario: 옛 노드가 있을 때의 미리보기

- **GIVEN** 같은 클러스터다
- **WHEN** 관리자가 `POST /placement-rules/-preview`를 부른다
- **THEN** 이 기능은 보지 않는다(아무것도 쓰지 않으므로)

### Requirement: 켜진 hard 규칙끼리 모순이면 저장하지 않는다

API는 저장할 규칙이 다른 켜진 hard 규칙과 함께, 이어진 `affinity` 묶음 안의 두 VM을 `anti-affinity`로 떼거나, 한 묶음(또는 혼자인 VM)에
허용하는 노드를 하나도 남기지 않으면 422 `rule_conflict`로 거절하고 모순에 든 규칙의 이름을 `details.rules`에 이름 순으로 담아야 한다(SHALL).

#### Scenario: 묶음을 거쳐 이어진 모순

- **GIVEN** `affinity` 규칙 `ab`(`a`, `b`)와 `bc`(`b`, `c`)가 있다
- **WHEN** `anti-affinity` 규칙 `apart`(`a`, `c`)를 만든다
- **THEN** 422 `rule_conflict`이고 `details.rules`는 `["ab", "apart", "bc"]`다
- **AND** `message`는 `placement rule "apart" contradicts other rules: ab, apart, bc`다

#### Scenario: 허용 노드가 남지 않는다

- **GIVEN** 같은 두 규칙과 `a`를 `node1`에만 두는 `node-affinity` 규칙 `a-here`가 있다
- **WHEN** `c`를 `node1`에 두지 않는 `node-anti-affinity` 규칙 `c-not-here`를 만든다
- **THEN** 422이고 `details.rules`는 `["a-here", "ab", "bc", "c-not-here"]`다
- **AND** 허용 노드는 오프라인 노드를 포함해 위트니스가 아닌 모든 노드에서 시작해 `node-affinity`의 노드로 줄이고 `node-anti-affinity`의 노드를 뺀 것이다

#### Scenario: 규칙 하나로도 모순이다

- **GIVEN** 위트니스가 아닌 노드가 `node1` 하나다
- **WHEN** `{"kind": "node-anti-affinity", "vms": ["web1"], "nodes": ["node1"]}`를 만든다
- **THEN** 422 `rule_conflict`이고 `details.rules`에는 이 규칙만 있다

#### Scenario: 끈 규칙과 soft 규칙

- **GIVEN** `ab`와 `bc`가 있다
- **WHEN** `apart`를 `enabled` `false`로 만들거나 같은 두 VM의 `soft-anti-affinity`를 만든다
- **THEN** 201이다
- **AND** 만들어 둔 `apart`를 `PUT`으로 켜면 422다

#### Scenario: 레이블은 지금 값으로 푼다

- **GIVEN** VM `a`와 `b`가 레이블 `tier=db`를 가졌고 규칙 `ab`가 둘을 묶는다
- **WHEN** `vm_tag`가 `tier=db`인 `anti-affinity`를 만든다
- **THEN** 422다. 저장한 뒤에 레이블이 바뀌어 생긴 모순은 다시 보지 않고 위반이나 놓을 노드 없음으로 나타난다

#### Scenario: 저장할 규칙이 들지 않은 모순

- **GIVEN** 레이블이 바뀌어 규칙 `x`와 `y`가 이미 서로 모순이다
- **WHEN** 두 규칙과 상관없는 규칙 `z`를 만든다
- **THEN** 201이다
- **AND** `z`가 또 다른 규칙과 모순이면 422이고 `details.rules`에는 `x`와 `y`도 함께 든다

#### Scenario: 태그가 아무것도 고르지 않는다

- **GIVEN** 레이블 `zone=rack-z`인 노드와 `app=none`인 VM이 없다
- **WHEN** `{"kind": "node-affinity", "vms": ["web1"], "node_tag": "zone=rack-z"}`를 만든다
- **THEN** 422 `rule_conflict`이고 `details.rules`에는 이 규칙만 있다
- **AND** `vm_tag`가 `app=none`인 규칙은 모순으로 보지 않고 201이다

### Requirement: 모순 검사와 저장은 한 노드에서 하나씩 한다

API는 규칙의 만들기와 바꾸기에서 모순 검사부터 저장까지를 그 노드의 VM 쓰기와 같은 잠금 안에서 해야 한다(SHALL).

#### Scenario: 함께 들어온 모순인 두 규칙

- **WHEN** 한 노드의 API에 같은 두 VM의 `affinity`와 `anti-affinity` 만들기가 동시에 들어온다
- **THEN** 하나는 201이고 하나는 422 `rule_conflict`다

### Requirement: 바꾸기는 규칙을 통째로 바꾼다

API는 `PUT /placement-rules/{key}`의 `spec`과 `labels`로 규칙 전체를 바꾸고, `If-Match`를 준 바꾸기와 지우기는 그 값이 지금 판과 다르면 412
`revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 종류까지 바꾸고 끈다

- **GIVEN** `anti-affinity` 규칙 `apart`가 있다
- **WHEN** `{"kind": "soft-node-affinity", "vms": ["db"], "node_tag": "zone=a", "weight": 20}`으로 바꾼 뒤, 그 판의 `If-Match`로 `enabled` `false`를 보낸다
- **THEN** 둘 다 200이고 규칙은 `soft-node-affinity`, `weight` 20, `enabled` `false`다

#### Scenario: 읽은 뒤 바뀌었다

- **WHEN** 앞선 판의 `If-Match`로 바꾸거나 지운다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 지우기

- **WHEN** `DELETE /placement-rules/apart`를 부른다
- **THEN** 204이고, 이어서 부른 `GET /placement-rules/apart`는 404다

### Requirement: 미리보기는 저장하지 않고 어기는 VM과 옮길 노드를 답한다

API는 `POST /placement-rules/-preview`의 규칙을 저장하지 않고 지금 상태에 넣어, 그 규칙이 고르는 템플릿 아닌 VM 가운데 지금 노드에서 그 규칙을 어기는 것을
이름 순으로 답하고 켜진 VM의 hard 위반마다 최적 배치의 한 회차가 옮길 노드(`move_to`)나 옮기지 않는 까닭(`stays`)을 붙여야 한다(SHALL).

#### Scenario: 켜진 VM과 꺼진 VM

- **GIVEN** 노드 `a`에 켜진 `web1`과 꺼진 `web2`, 노드 `b`에 켜진 `db`가 있고 리더가 두 노드의 부하 요약을 가졌다
- **WHEN** 세 VM의 `node-anti-affinity` `["a"]` 규칙을 미리 본다
- **THEN** `matched`는 3, `violations`는 `web1`과 `web2`, `loads_known`은 `true`다
- **AND** `web1`은 `hard`와 `running`이 `true`이고 `move_to`가 `b`다
- **AND** `web2`는 `running`이 `false`이고 `move_to`와 `stays`가 없다

#### Scenario: 부하를 모른다

- **GIVEN** 부하 요약이 있는 대상 노드가 둘보다 적거나, 기능 `placement`를 알리지 않은 노드가 있다
- **WHEN** 같은 규칙을 미리 본다
- **THEN** `loads_known`이 `false`이고 `web1`의 `stays`는 `no_loads`다

#### Scenario: 옮기지 않는 까닭

- **WHEN** 켜진 hard 위반 VM이 고정(`placement.pinned`)됐다
- **THEN** `stays`는 `pinned`다
- **AND** 옮길 수 있고 부하도 아는 VM인데 규칙에 맞고 자리가 남는 다른 노드가 없으면 `no_target`이다

#### Scenario: soft 규칙

- **WHEN** 같은 노드에서 도는 두 VM의 `soft-anti-affinity`를 미리 본다
- **THEN** 두 VM이 `hard` `false`로 나오고 `move_to`와 `stays`가 없다

#### Scenario: 끈 규칙과 노드가 없는 VM

- **WHEN** 켜져 있었다면 `web1`이 어길 규칙을 `enabled` `false`로 미리 본다
- **THEN** 200이고 `matched`는 고르는 VM을 세지만 `violations`는 비어 있다
- **AND** 노드가 정해지지 않은 VM은 켠 규칙에서도 `matched`에만 든다

#### Scenario: 아무것도 쓰지 않는다

- **WHEN** 이름 없이(`"name": ""`) 미리 본다
- **THEN** 200이고 이어서 부른 `GET /placement-rules`의 `items`는 비어 있다
- **AND** `mode`는 지금 최적 배치 모드이고, 설정하지 않은 클러스터에서는 `recommend`다

### Requirement: 미리보기의 검사는 저장의 검사와 같다

API는 미리보기의 규칙을 기능 `ha-placement`와 만들 이름의 검사를 뺀 저장의 검사로 보고, `name`이 있는 규칙과 같으면 그 규칙을 바꾼 것으로 셈해야
한다(SHALL).

#### Scenario: 새 규칙의 모순

- **GIVEN** `web1`을 지금 노드에만 두는 규칙 `here`가 있다
- **WHEN** `name`을 비우고 `web1`을 그 노드에 두지 않는 규칙을 미리 본다
- **THEN** 422 `rule_conflict`다

#### Scenario: 있는 규칙을 고친다

- **GIVEN** `web1`을 지금 노드에만 두는 규칙 `here`가 있다
- **WHEN** `web1`을 그 노드에 두지 않는 `node-anti-affinity` 스펙을 `name` `here`로 미리 본다
- **THEN** `here`를 바꾼 것으로 보아 200이고 `violations[0].vm_name`은 `web1`이다
- **AND** 같은 이름과 스펙의 `POST /placement-rules`는 409 `name_taken`이다

#### Scenario: 없는 노드

- **WHEN** `nodes`가 `["nowhere"]`인 규칙을 미리 본다
- **THEN** 400이다

### Requirement: 미리보기는 볼 수 없는 VM을 수로만 답한다

API는 요청자가 볼 수 없는 VM을 `matched`와 `violations`에서 빼고, 그 가운데 규칙을 어기는 VM의 수를 `hidden_vms`에 담아야 한다(SHALL).

#### Scenario: 권한 밖의 VM

- **GIVEN** 요청자가 규칙을 어기는 VM `payroll`을 볼 수 없다
- **WHEN** 그 규칙을 미리 본다
- **THEN** `payroll`의 이름과 노드는 답에 없고 `hidden_vms`가 1이다

### Requirement: 이름·레이블·노드 그룹으로 규칙의 VM과 노드를 정한다

스케줄러는 켜진 규칙의 VM을 이름 목록이나 `vm_tag`와 값까지 같은 레이블로, 노드를 이름 목록이나 `node_tag`와 값까지 같은 노드 레이블이나
노드 그룹의 상태 멤버로 정하고, `enabled`가 `false`인 규칙은 없는 것으로 보아야 한다(SHALL).

#### Scenario: 레이블로 고른다

- **GIVEN** `node_tag` `zone=rack-b`, `vm_tag` `app=db`인 `node-affinity` 규칙 `in-a`가 있다
- **WHEN** 레이블 `app=db`인 VM을 `zone=rack-a` 노드와 `zone=rack-b` 노드에 대 본다
- **THEN** 앞 노드는 `in-a`를 어기고 뒤 노드는 어기지 않는다
- **AND** 레이블이 없는 VM은 이 규칙에 들지 않는다

#### Scenario: 노드 그룹으로 고른다

- **GIVEN** 노드 그룹 `gpu`의 `status.members`가 `["n1", "n2"]`다
- **WHEN** `node_group`이 `gpu`인 규칙의 노드를 정한다
- **THEN** `n1`은 들고 `n3`은 들지 않는다. 없는 그룹이면 어느 노드도 들지 않는다

#### Scenario: 끈 규칙

- **WHEN** 끈 `node-anti-affinity`와 끈 `soft-node-anti-affinity`가 노드 `n1`을 가리킨다
- **THEN** `n1`은 후보에서 빠지지 않고 벌점도 없다

### Requirement: 켜기로 된 VM만 자리를 차지한다

스케줄러는 VM끼리 규칙을 셀 때 `power`가 `running`이고 노드가 정해진 다른 VM만 그 노드에 있는 것으로, 라이브 마이그레이션 중이면 원본과 대상
두 노드에 있는 것으로 보아야 한다(SHALL).

#### Scenario: 꺼진 상대

- **GIVEN** 꺼진 VM `web`의 마지막 노드가 `n1`이고 `me`와 `web`의 `anti-affinity`가 있다
- **WHEN** `me`를 `n1`에 대 본다
- **THEN** 어기지 않는다

#### Scenario: 옮기는 중인 상대

- **GIVEN** `web`이 `n1`에서 `n2`로 라이브 마이그레이션 중이다
- **WHEN** `me`를 세 노드에 대 본다
- **THEN** `n1`과 `n2`는 `anti-affinity`를 어기고 `n3`은 어기지 않는다
- **AND** 같은 두 VM이 `affinity`라면 옮기기가 끝날 때까지 어느 노드도 맞지 않는다

### Requirement: hard 규칙을 어기는 노드는 후보가 아니다

스케줄러는 `affinity`면 다른 구성원이 있는 노드 밖을, `anti-affinity`면 다른 구성원이 있는 노드를, `node-affinity`면 규칙의 노드 밖을,
`node-anti-affinity`면 규칙의 노드를 후보에서 빼야 한다(SHALL).

#### Scenario: 종류마다

- **GIVEN** 노드 `n1`·`n2`·`n3`이 있고 `web`이 `n1`에서 돈다
- **WHEN** VM `me`에 규칙을 하나씩 건다
- **THEN** `web`과의 `affinity`는 `n1`만, `web`과의 `anti-affinity`는 `n1`이 아닌 노드만 남긴다
- **AND** `node-affinity` `["n2", "n3"]`은 `n1`을 빼고, `node-anti-affinity` `["n2"]`는 `n2`를 뺀다

#### Scenario: 아직 아무도 켜지지 않은 affinity 묶음

- **WHEN** `affinity`의 다른 구성원이 모두 꺼져 있다
- **THEN** 이 규칙으로는 어느 노드도 빠지지 않는다

#### Scenario: 메모리가 적은 노드로 간다

- **GIVEN** 메모리 8192 MiB인 `big`에 `peer`가 돌고 4096 MiB인 `small`이 비었다
- **WHEN** `peer`와 `anti-affinity`인 512 MiB VM을 켤 노드를 고른다
- **THEN** `small`이다

### Requirement: soft 규칙은 벌점만 더한다

스케줄러는 soft 규칙을 어기는 노드를 후보에 남기고, `soft-affinity`면 다른 구성원이 다른 노드에 차지한 자리 수, `soft-anti-affinity`면 다른
구성원이 같은 노드에 차지한 자리 수, 노드 규칙이면 어길 때 1을 벌점에 곱해 더해야 한다(SHALL).

#### Scenario: 구성원 수만큼 더한다

- **GIVEN** `a`와 `b`가 `n1`에서, `c`가 `n2`에서 돈다
- **WHEN** `me`까지 넷을 묶은 `weight` 10인 `soft-affinity`로 셈한다
- **THEN** `n1`의 벌점은 10, `n2`의 벌점은 20이다
- **AND** `weight`가 없는 `soft-anti-affinity`면 `n1`은 100, `n2`는 50이다

#### Scenario: 옮기는 중인 구성원

- **GIVEN** 다른 구성원 하나가 `n1`에서 `n2`로 라이브 마이그레이션 중이다
- **WHEN** `me`와 묶은 `weight` 10인 `soft-affinity`로 셈한다
- **THEN** 원본과 대상을 따로 세어 `n3`의 벌점은 20, `n1`과 `n2`의 벌점은 10이다

#### Scenario: 어길 수밖에 없다

- **GIVEN** `big`을 피하는 `weight` 10 규칙과 `small`을 피하는 `weight` 20 규칙이 있고 노드는 이 둘뿐이다
- **WHEN** VM을 켤 노드를 고른다
- **THEN** 벌점이 적은 `big`이다

### Requirement: 후보는 우선순위·벌점·점수·USB 위치·메모리 차례로 견준다

스케줄러는 조건과 hard 규칙을 지난 노드 가운데 HA 그룹 우선순위가 높은 것, soft 벌점이 적은 것, 부하 점수가 큰 것, VM의 USB 참조가 있는 노드, 남은 메모리가 많은 것,
노드 id가 작은 것의 차례로 가장 앞인 하나를 골라야 한다(SHALL).

#### Scenario: 앞 기준이 이긴다

- **GIVEN** 노드 `n2`가 `n1`보다 메모리가 많다
- **WHEN** `n2`를 피하는 `weight` 1 규칙을 건다
- **THEN** `n1`을 고른다
- **AND** VM의 HA 그룹에서 `n2`의 우선순위가 5, `n3`이 1이면 벌점이 있어도 `n2`, `n3`, 그룹 밖 `n1` 차례다

#### Scenario: 부하를 아는 후보가 없다

- **GIVEN** 정책이 `balance`이고 부하 요약이 있는 후보 노드가 하나도 없다
- **WHEN** 우선순위와 벌점이 같고 USB 참조가 없는 VM의 후보를 견준다
- **THEN** 점수를 모두 0으로 보아 남은 메모리가 많은 노드를 고른다

#### Scenario: 점수까지 같고 한 곳에만 장치가 있다

- **WHEN** 노드 A의 USB를 참조하고 A와 B는 우선순위·벌점·점수가 같다
- **THEN** 남은 메모리가 더 적어도 A를 먼저 고른다

### Requirement: 규칙만 막으면 규칙의 이름을 알린다

API는 노드가 정해지지 않은 VM을 켜거나 켜진 채 만들 때 노드를 고르지 못하면, 노드 조건에 맞는 노드가 있을 때는 409 `placement_rule`과 그
노드들에서 어긴 hard 규칙의 이름을 이름 순으로 담은 `details.rules`로, 없을 때는 409 `no_node`(GPU VM이고 GPU 자리가 모자란 노드가 있으면
`insufficient_gpu`)로 거절해야 한다(SHALL).

#### Scenario: 두 노드를 두 규칙이 막는다

- **GIVEN** 조건에 맞는 `big`과 `small`을 규칙 `apart`와 `not-small`이 하나씩 막는다
- **WHEN** VM을 켤 노드를 고른다
- **THEN** 까닭은 `placement rules leave no node for this VM: apart, not-small`이다

#### Scenario: 조건부터 맞지 않는 노드

- **GIVEN** 같은 클러스터에서 `small`이 오프라인이다
- **WHEN** 노드를 고른다
- **THEN** `details.rules`에는 `apart`만 있다
- **AND** 두 노드가 모두 오프라인이면 `no_node`다

#### Scenario: 규칙을 어기는 노드를 지정해 만든다

- **WHEN** hard 규칙을 어기는 노드를 `spec.node`에 적어 VM을 켜진 채 만든다
- **THEN** 409 `placement_rule`이고 `message`는 `VM "<이름>" on node "<노드>" breaks placement rules: <규칙>`이다

#### Scenario: HA 그룹이 막는다

- **GIVEN** 배치 규칙은 없고, 조건에 맞는 노드가 모두 HA VM의 `restricted` HA 그룹 `closed` 밖이다
- **WHEN** 노드를 고른다
- **THEN** 409 `placement_rule`이고 `details.rules`는 `["ha-group:closed"]`다

### Requirement: 규칙은 이미 놓인 VM을 옮기지 않고 위반으로 보인다

리더는 1초마다 켜기로 되고 노드가 정해진 VM이 지금 노드에서 어기는 hard·soft 규칙과 그룹 조건의 이름을 이름 순으로 셈해, 달라진 VM의
`status.rule_violations`만 고쳐야 한다(SHALL).

#### Scenario: 새 규칙을 어기는 VM

- **GIVEN** 노드 `n1`에서 `a-vm`과 `b-vm`이 돌고 같은 노드에 꺼진 `off`가 있다
- **WHEN** 셋의 `anti-affinity` `apart`와 두 켜진 VM의 `soft-anti-affinity` `spread`를 만든다
- **THEN** 두 켜진 VM의 `rule_violations`는 `["apart", "spread"]`이고 `off`는 비어 있다
- **AND** 두 VM의 `spec.node`는 `n1` 그대로이고, 위반이 그대로인 동안 VM의 판이 오르지 않는다

#### Scenario: 규칙을 지운다

- **WHEN** `apart`를 지운다
- **THEN** 두 VM의 `rule_violations`가 `["spread"]`가 된다

#### Scenario: 배치 규칙이 아닌 이름

- **WHEN** 도는 VM의 노드가 `restricted` HA 그룹 `closed` 밖이거나, soft `placement.node_group` `fast` 밖이거나, 이 VM을 피하는 soft 아끼기 그룹 `gpu`의 노드다
- **THEN** `rule_violations`에 차례로 `ha-group:closed`, `node-group:fast`, `reserve:gpu`가 규칙 이름과 함께 든다

#### Scenario: 도는 VM을 고친다

- **GIVEN** 도는 VM이 지금 노드에서 새 hard 규칙을 어긴다
- **WHEN** 노드와 전원을 바꾸지 않고 `PUT /vms/{key}`로 그 VM을 고친다
- **THEN** 배치 규칙으로는 막지 않는다

### Requirement: 어겨도 되는 규칙은 HA가 다시 켤 곳이 없을 때만 어긴다

스케줄러와 API는 `ha_may_violate`가 `true`인 규칙을 노드 고르기·모순 검사·위반 표시에서 다른 hard 규칙과 똑같이 보고, 리더가 HA VM을 다시 켤
노드를 고를 때 남은 노드를 막는 규칙이 모두 `ha_may_violate`인 경우에만 어기는 것을 받아들여야 한다(SHALL).

#### Scenario: HA가 어기고 켠다

- **GIVEN** 죽은 노드의 HA VM `b-vm`을 유일하게 남은 노드 `spare`에 두지 않는 `node-anti-affinity` 규칙 `may`가 `ha_may_violate`다
- **WHEN** 리더가 복구한다
- **THEN** `b-vm`은 `spare`에서 켜지고 `rule_violations`가 `["may"]`다

#### Scenario: 어기면 안 되는 규칙이 막는다

- **GIVEN** 같은 모양의 규칙 `keep-off`가 `ha_may_violate`가 아니다
- **WHEN** 리더가 `a-vm`을 복구한다
- **THEN** `spare`에 켜지 않는다

#### Scenario: 사용자가 켠다

- **GIVEN** 조건에 맞는 노드가 `spare` 하나이고 `ha_may_violate`인 규칙 `may`가 막는다
- **WHEN** 사용자가 노드가 정해지지 않은 VM을 켠다
- **THEN** 409 `placement_rule`이고 `details.rules`는 `["may"]`다

### Requirement: 켤 수 없는 노드와 템플릿은 배치하지 않는다

스케줄러는 위트니스이거나 오프라인인 노드를 후보에서 빼고, 템플릿은 어느 노드에도 놓지 않아야 한다(SHALL).

#### Scenario: 공유 폴더를 제공할 수 있는 노드

- **WHEN** VM 설정이나 실행 중인 하드웨어에 공유 폴더가 있다
- **THEN** 공유 서비스가 준비되지 않았거나 찾은 공유 폴더의 풀을 사용할 수 없는 노드는 제외한다
- **AND** 공유 폴더나 풀 자체를 찾지 못한 경우 이 풀 검사만으로는 제외하지 않는다

#### Scenario: 위트니스와 오프라인 노드

- **GIVEN** 메모리가 가장 많은 노드가 위트니스이고 다른 큰 노드는 오프라인이다
- **WHEN** VM을 켤 노드를 고른다
- **THEN** 메모리가 적어도 온라인인 보통 노드를 고른다
- **AND** 그런 노드가 없으면 `no_node`다

#### Scenario: 템플릿

- **WHEN** 템플릿을 놓을 노드를 고른다
- **THEN** 자리가 있어도 `no_node`이고 노드의 까닭은 `the VM is a template and is never started`다

### Requirement: 머신 타입의 아키텍처가 같은 노드에만 놓는다

스케줄러는 VM의 머신 타입과 아키텍처가 다르거나 아키텍처를 아직 알리지 않은 노드를 후보에서 빼야 한다(SHALL).

#### Scenario: 섞인 클러스터

- **GIVEN** `x86_64` 노드, `aarch64` 노드, 아키텍처를 알리지 않은 노드가 있다
- **WHEN** 머신이 `virt`인 VM과 `q35`인 VM을 놓는다
- **THEN** 앞의 것은 `aarch64` 노드, 뒤의 것은 `x86_64` 노드에 놓인다
- **AND** `aarch64` 노드만 있으면 `q35` VM은 `no_node`다

### Requirement: 디스크를 쓸 수 있는 노드에만 놓는다

스케줄러는 VM의 디스크가 있는 풀이 준비되지 않은 노드와, 노드 로컬 풀의 볼륨을 가진 VM이면 그 볼륨이 있는 노드 밖의 노드를 후보에서 빼야
한다(SHALL).

#### Scenario: 노드 로컬 디스크

- **GIVEN** 디렉터리 풀 `local`이 여러 노드에 있고 볼륨 `root`는 메모리가 적은 노드에 있다
- **WHEN** `root`를 쓰는 VM을 켤 노드를 고른다
- **THEN** 볼륨이 있는 노드를 고르고, 그 노드의 풀이 준비되지 않았으면 `no_node`다

#### Scenario: 공유 풀

- **WHEN** 디스크가 공유 풀에 있다
- **THEN** 풀이 준비된 노드 가운데서 고르고 볼륨을 만든 노드에 묶지 않는다
- **AND** 풀 상태를 알리지 않은 노드는 NFS 풀이면 후보가 아니고 디렉터리 풀이면 후보다

#### Scenario: 어느 노드에 있는지 모르는 볼륨

- **GIVEN** 노드 로컬 풀 볼륨의 `status.node`가 비었다
- **WHEN** 노드를 고른다
- **THEN** 풀의 `nodes`가 한 노드뿐일 때만 그 노드가 후보이고, 아니면 후보가 없다

### Requirement: NIC가 요구하는 브리지·방화벽·속도 제한을 갖춘 노드에만 놓는다

스케줄러는 SDN이 아닌 NIC를 가진 VM을, 네트워크의 브리지가 있고(VLAN 네트워크면 VLAN-aware), 보안 그룹이나 정한 주소가 있으면 방화벽
(nftables)이 있고, 속도 제한이 있으면 tc를 쓸 수 있는 노드에만 놓되, 사용자 모드 네트워크(`user`)의 NIC에는 브리지와 속도 제한을 보지 않아야
한다(SHALL).

#### Scenario: VLAN 네트워크

- **GIVEN** 한 노드의 브리지는 VLAN-aware가 아니고 다른 노드의 브리지는 VLAN-aware다
- **WHEN** VLAN 네트워크의 NIC가 있는 VM을 놓는다
- **THEN** 메모리가 적어도 VLAN-aware인 노드를 고르고, 그런 노드가 없으면 `no_node`다

#### Scenario: 사용자 모드와 없는 네트워크

- **WHEN** VM의 NIC가 `user`와 브리지 네트워크 `lan`에 하나씩 있다
- **THEN** `lan`의 브리지가 있는 노드면 놓을 수 있다
- **AND** 기록이 없는 네트워크 `gone`의 NIC를 더하면 어느 노드도 맞지 않아 `no_node`다

#### Scenario: 보안 그룹

- **WHEN** NIC에 보안 그룹이 있고 노드의 `status.firewall`이 거짓이다
- **THEN** 까닭은 `node "<노드>" does not have a firewall (nftables) for the VM's security groups`다

#### Scenario: 속도 제한

- **WHEN** NIC에 속도 제한이 있고 노드의 `status.qos`가 거짓이다
- **THEN** 까닭은 `node "<노드>" cannot rate-limit NICs (tc) for the VM's QoS`다

### Requirement: 선언형 적용은 규칙을 VM 뒤에 통째로 맞춘다

API는 선언형 적용에서 종류 `PlacementRule`의 문서를 `Vm` 문서보다 뒤에 두고, 규칙의 만들기·바꾸기·지우기와 같은 권한과 검사로 스펙과 레이블을
통째로 맞춰야 한다(SHALL).

#### Scenario: 규칙과 VM을 함께 적용한다

- **GIVEN** 문서 묶음에 새 규칙 `apart`가 앞에, 그 규칙의 VM `web-1`과 `web-2`가 뒤에 있다
- **WHEN** 미리보기를 한다
- **THEN** 계획의 차례는 두 `Vm`이 `PlacementRule`보다 앞이다
- **AND** 두 VM의 확인은 `apart`를 있는 것으로 얹어 본다

#### Scenario: 미리보기의 검사

- **WHEN** 묶음에 없는 VM을 적은 규칙 문서의 `nodes`가 `["ghost"]`이거나 저장된 규칙과 모순이다
- **THEN** 그 단계에 저장과 같은 400이나 422 `rule_conflict`의 문제가 붙는다

#### Scenario: Terraform

- **WHEN** 자원 `orbivisor_placement_rule`에 `kind = "anti-affinity"`와 `vm_tag = "tier=web"`을 적어 적용한다
- **THEN** 종류 `PlacementRule`의 문서로 같은 길을 거쳐 규칙을 만들고, `terraform destroy`가 지운다
- **AND** 칸은 `kind`(필수)와 `vms`·`vm_tag`·`nodes`·`node_tag`·`node_group`·`weight`·`enabled`·`ha_may_violate`다

### Requirement: CLI는 준 값만 바꾸고 맞지 않는 값은 뺀다

CLI의 `placement-rule set`은 읽은 규칙에서 준 옵션만 바꿔 읽은 판의 `If-Match`로 저장하되, 새 고르기와 겹치는 고르기와 새 `--kind`에 없는
값은 빼야 한다(SHALL).

#### Scenario: 목록을 레이블로 바꾼다

- **GIVEN** 규칙이 `vm_tag`와 `nodes`를 쓴다
- **WHEN** `orbivisorctl placement-rule set r --vm a --node-tag zone=b`를 실행한다
- **THEN** 보낸 스펙에는 `vms` `["a"]`와 `node_tag` `zone=b`가 있고 `vm_tag`와 `nodes`는 없다

#### Scenario: 종류를 바꾼다

- **GIVEN** `weight` 10인 `soft-node-anti-affinity` 규칙이다
- **WHEN** `--kind anti-affinity`를 준다
- **THEN** 노드 칸과 `weight`가 빠진다. soft 종류로 바꾸면 `ha_may_violate`가 빠진다

#### Scenario: 켜고 끈다

- **WHEN** `placement-rule disable r`을 실행한다
- **THEN** `enabled`만 `false`로 바꾼 스펙을 읽은 판의 `If-Match`로 보내고 `placement rule r disabled`를 출력한다. `placement-rule enable`은 `true`다

#### Scenario: 바꿀 것이 없다

- **WHEN** 옵션 없이 `placement-rule set r`을 실행하거나 `--node`와 `--node-group`을 함께 준다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다

### Requirement: CLI의 만들기는 한 가지 고르기를 요구하고 목록은 고르기를 한 칸에 보인다

CLI는 `placement-rule create`에서 `--kind`와, `--vm`·`--vm-tag` 가운데 하나를 요구하고, `placement-rule list`에 `NAME`·`KIND`·`VMS`·`NODES`·
`WEIGHT`·`ENABLED` 열을 보여야 한다(SHALL).

#### Scenario: 만들기

- **WHEN** `placement-rule create r --kind soft-node-affinity --vm-tag app=db --node-tag zone=rack-a --weight 20 --disabled`를 실행한다
- **THEN** 그 값과 `enabled` `false`를 담아 보낸다
- **AND** `--vm`과 `--vm-tag`를 함께 주거나 둘 다 빼면 요청을 보내지 않고 사용법 오류로 끝난다

#### Scenario: 목록의 칸

- **WHEN** 레이블로 고르고 `weight`가 없는 `soft-anti-affinity` 규칙을 본다
- **THEN** `VMS`는 `tag:app=web`, `NODES`는 `-`, `WEIGHT`는 `50`이다
- **AND** hard 규칙의 `WEIGHT`는 `-`이고 노드 그룹은 `group:gpu`로 보인다

#### Scenario: 하나 보기와 지우기

- **WHEN** `placement-rule get r`과 `placement-rule delete r`을 실행한다
- **THEN** 앞의 것은 규칙의 JSON을, 뒤의 것은 `placement rule r deleted`를 출력한다

### Requirement: 웹은 규칙을 저장하기 전에 검사하고 관리자에게만 바꾸기를 보인다

웹의 배치 규칙 화면은 규칙을 쓸 수 없는 사용자에게 만들기와 고치기를 보이지 않고, 폼이 서버의 형식 규칙을 어기면 요청을 보내지 않으며 종류에
맞는 칸만 보내야 한다(SHALL).

#### Scenario: viewer가 연다

- **WHEN** viewer가 `/placement-rules`를 연다
- **THEN** 목록은 보이고 만들기 단추와 줄의 메뉴는 없다

#### Scenario: VM이 하나뿐인 VM끼리 규칙

- **WHEN** VM 이름 하나로 `anti-affinity` 규칙을 만든다
- **THEN** VM 칸에 VM 둘 이상을 적으라는 오류를 보이고 요청을 보내지 않는다

#### Scenario: 고친다

- **GIVEN** `weight` 20인 `soft-node-affinity` 규칙이다
- **WHEN** 벌점을 101로 적어 저장했다가 80으로 고쳐 저장한다
- **THEN** 첫 저장은 요청을 보내지 않고 벌점 칸으로 간다
- **AND** 둘째 저장은 읽은 판의 `If-Match`와 바뀐 규칙 전체를 `PUT`으로 보낸다

#### Scenario: 서버가 모순을 찾는다

- **WHEN** 만들기가 422 `rule_conflict`로 거절된다
- **THEN** 서랍은 닫히지 않고 모순이라는 말과 서버의 `message`를 보인다

#### Scenario: 채워서 연다

- **WHEN** 관리자가 `/placement-rules?create=1&preset=together`를 연다
- **THEN** 종류가 `soft-affinity`로 채워지고, `preset=spread`면 `anti-affinity`다
- **AND** 줄 메뉴의 "비슷하게 만들기"는 그 규칙의 값에 겹치지 않는 새 이름을 붙여 연다
- **AND** VM을 고르는 목록에는 템플릿이, 노드를 고르는 목록에는 위트니스가 없다

### Requirement: 웹은 미리보기의 위반과 옮길 노드를 문장으로 보인다

웹의 배치 규칙 작성기는 미리보기의 답으로 어기는 VM의 수와 앞의 6대까지 VM마다의 노드·옮길 노드·옮기지 않는 까닭을 보이고, 나머지와 볼 수
없는 VM은 수만 보여야 한다(SHALL).

#### Scenario: 어기는 VM이 있다

- **GIVEN** 모드가 `auto`이고 고른 VM 4대가 모두 규칙을 어기며 그 가운데 하나가 옮길 수 있다
- **WHEN** 미리보기를 본다
- **THEN** 4대 가운데 4대가 어기고 1대가 옮길 수 있다고 보이고, 줄마다 옮길 노드, 고정됨, 꺼짐, 벌점만 붙음을 가려 보인다
- **AND** `hidden_vms`가 1이면 볼 수 없는 VM 1대도 어긴다고 보인다

#### Scenario: 어기는 VM이 없다

- **WHEN** `violations`가 비었다
- **THEN** 고른 VM이 이미 규칙을 지키고 아무것도 옮기지 않는다고 보인다

#### Scenario: 어기는 VM이 많다

- **WHEN** `violations`가 8개다
- **THEN** 이름 순으로 앞의 6대만 줄로 보이고 "그 밖 2대"를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 클러스터 관리자만 규칙을 바꾸고 클러스터를 읽는 사람은 본다 | `crates/orbivisor-api/src/placement_rules.rs::create_placement_rule` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::list_placement_rules` | `crates/orbivisor-api/tests/placement_rules.rs::admins_manage_rules_and_others_read` `crates/orbivisor-api/tests/placement_rules.rs::preview_lists_vms_breaking_an_unsaved_rule` | 시험 |
| 종류에 맞는 고르기만 받는다 | `crates/orbivisor-types/src/placement.rs::PlacementRuleSpec::validate` | `crates/orbivisor-api/tests/placement_rules.rs::invalid_rules_are_rejected` `crates/orbivisor-types/src/placement.rs::validates_rules` `crates/orbivisor-types/src/placement.rs::node_group_rules_and_ha_groups` | 시험 |
| 규칙의 이름은 리소스 이름이고 하나뿐이다 | `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-api/src/placement_rules.rs::create_placement_rule` `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 벌점과 어겨도 됨은 맞는 종류에만 준다 | `crates/orbivisor-types/src/placement.rs::PlacementRuleSpec::validate` `crates/orbivisor-types/src/placement.rs::PlacementRuleSpec::weight` | `crates/orbivisor-types/src/placement.rs::validates_rules` `crates/orbivisor-api/tests/placement_rules.rs::invalid_rules_are_rejected` | 시험 |
| 규칙의 노드는 있어야 하고 VM은 없어도 된다 | `crates/orbivisor-api/src/placement_rules.rs::with_rule` | `crates/orbivisor-api/tests/placement_rules.rs::invalid_rules_are_rejected` `crates/orbivisor-api/tests/placement_rules.rs::admins_manage_rules_and_others_read` | 시험 |
| 모든 노드가 규칙을 알 때만 저장한다 | `crates/orbivisor-api/src/placement_rules.rs::with_rule` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/placement_rules.rs::rules_wait_for_all_nodes` | 시험 |
| 켜진 hard 규칙끼리 모순이면 저장하지 않는다 | `crates/orbivisor-api/src/placement.rs::conflicts` `crates/orbivisor-api/src/placement_rules.rs::with_rule` | `crates/orbivisor-api/tests/placement_rules.rs::contradicting_rules_are_rejected` `crates/orbivisor-api/src/placement.rs::conflicts_find_affinity_against_anti_affinity_transitively` `crates/orbivisor-api/src/placement.rs::conflicts_find_affinity_groups_with_no_allowed_node` | 시험 |
| 모순 검사와 저장은 한 노드에서 하나씩 한다 | `crates/orbivisor-api/src/placement_rules.rs::create_placement_rule` `crates/orbivisor-api/src/state.rs::AppState` | `crates/orbivisor-api/tests/placement_rules.rs::contradicting_rules_created_together_are_not_both_stored` | 시험 |
| 바꾸기는 규칙을 통째로 바꾼다 | `crates/orbivisor-api/src/placement_rules.rs::update_placement_rule` `crates/orbivisor-api/src/placement_rules.rs::delete_placement_rule` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/placement_rules.rs::admins_manage_rules_and_others_read` | 시험 |
| 미리보기는 저장하지 않고 어기는 VM과 옮길 노드를 답한다 | `crates/orbivisor-api/src/placement_preview.rs::preview` `crates/orbivisor-api/src/balance.rs::plan` `crates/orbivisor-api/src/balance.rs::movable` | `crates/orbivisor-api/src/placement_preview.rs::a_new_node_anti_affinity_moves_running_vms_and_leaves_stopped_ones` `crates/orbivisor-api/src/placement_preview.rs::soft_rules_show_the_penalty_without_moving` `crates/orbivisor-api/tests/placement_rules.rs::preview_lists_vms_breaking_an_unsaved_rule` | 시험 |
| 미리보기의 검사는 저장의 검사와 같다 | `crates/orbivisor-api/src/placement_preview.rs::preview_placement_rule` `crates/orbivisor-api/src/placement_rules.rs::with_rule` | `crates/orbivisor-api/tests/placement_rules.rs::preview_lists_vms_breaking_an_unsaved_rule` | 시험 |
| 미리보기는 볼 수 없는 VM을 수로만 답한다 | `crates/orbivisor-api/src/placement_preview.rs::preview_placement_rule` `crates/orbivisor-api/src/simulate_api.rs::hidden_vms` | — | 코드 |
| 이름·레이블·노드 그룹으로 규칙의 VM과 노드를 정한다 | `crates/orbivisor-types/src/placement.rs::PlacementRuleSpec::has_vm` `crates/orbivisor-types/src/placement.rs::PlacementRuleSpec::has_node` `crates/orbivisor-api/src/placement.rs::rules_of` | `crates/orbivisor-api/src/placement.rs::tags_pick_vms_by_label_and_nodes_by_zone` `crates/orbivisor-types/src/placement.rs::node_group_members_decide_rule_nodes_and_ha_priority` `crates/orbivisor-api/src/placement.rs::disabled_rules_are_ignored` | 시험 |
| 켜기로 된 VM만 자리를 차지한다 | `crates/orbivisor-api/src/placement.rs::occupied` `crates/orbivisor-api/src/placement.rs::others` | `crates/orbivisor-api/src/placement.rs::stopped_vms_do_not_count_and_migrating_vms_hold_both_nodes` | 시험 |
| hard 규칙을 어기는 노드는 후보가 아니다 | `crates/orbivisor-api/src/placement.rs::hard_violations` `crates/orbivisor-api/src/placement.rs::candidates_with` | `crates/orbivisor-api/src/placement.rs::hard_rules_of_each_kind` `crates/orbivisor-api/src/scheduler.rs::hard_rules_steer_the_choice_and_name_the_rules_when_no_node_is_left` | 시험 |
| soft 규칙은 벌점만 더한다 | `crates/orbivisor-api/src/placement.rs::soft` | `crates/orbivisor-api/src/placement.rs::soft_penalties_use_weight_and_member_counts` `crates/orbivisor-api/src/scheduler.rs::hard_rules_steer_the_choice_and_name_the_rules_when_no_node_is_left` | 시험 |
| 후보는 우선순위·벌점·점수·USB 위치·메모리 차례로 견준다 | `crates/orbivisor-api/src/placement.rs::compare` `crates/orbivisor-api/src/placement.rs::level_scores` `crates/orbivisor-api/src/scheduler.rs::schedule_with` | `crates/orbivisor-api/src/placement.rs::order_is_priority_then_penalty_then_memory_then_id` `crates/orbivisor-api/src/placement.rs::penalty_comes_before_the_load_score_and_the_score_before_memory` `crates/orbivisor-api/src/placement.rs::without_any_summary_among_the_candidates_the_most_free_memory_wins` | 시험 |
| 규칙만 막으면 규칙의 이름을 알린다 | `crates/orbivisor-api/src/scheduler.rs::blocked` `crates/orbivisor-api/src/vms.rs::schedule_error` `crates/orbivisor-api/src/vms.rs::placement_rule` | `crates/orbivisor-api/src/scheduler.rs::hard_rules_steer_the_choice_and_name_the_rules_when_no_node_is_left` `crates/orbivisor-api/tests/vms.rs::running_creation_follows_placement_rules` `crates/orbivisor-api/tests/vms.rs::a_node_outside_node_affinity_is_refused_or_replaced_at_start` | 시험 |
| 규칙은 이미 놓인 VM을 옮기지 않고 위반으로 보인다 | `crates/orbivisor-api/src/ha.rs::violations` `crates/orbivisor-api/src/ha.rs::update_violations` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/ha.rs::rule_violations_appear_and_disappear` `crates/orbivisor-api/tests/vms.rs::a_node_outside_node_affinity_is_refused_or_replaced_at_start` | 시험 |
| 어겨도 되는 규칙은 HA가 다시 켤 곳이 없을 때만 어긴다 | `crates/orbivisor-api/src/ha.rs::pick_by` `crates/orbivisor-api/src/placement.rs::hard_violations` `crates/orbivisor-api/src/placement.rs::conflicts` | `crates/orbivisor-api/tests/ha.rs::a_hard_rule_blocks_recovery_unless_it_may_be_violated` | 시험 |
| 켤 수 없는 노드와 템플릿은 배치하지 않는다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/scheduler.rs::no_shares` | `crates/orbivisor-api/src/scheduler.rs::skips_witness_nodes` `crates/orbivisor-api/src/scheduler.rs::skips_offline_maintenance_and_unreachable_pools` `crates/orbivisor-api/src/scheduler.rs::never_places_a_template` `crates/orbivisor-api/src/scheduler.rs::shared_folders_need_a_node_that_can_serve_them` | 시험 |
| 머신 타입의 아키텍처가 같은 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` | `crates/orbivisor-api/src/scheduler.rs::needs_the_architecture_of_its_machine` | 시험 |
| 디스크를 쓸 수 있는 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::Inventory::reaches_disks` `crates/orbivisor-types/src/storage.rs::pool_usable_on` | `crates/orbivisor-api/src/scheduler.rs::local_volumes_stay_on_their_node_and_shared_pools_need_a_ready_node` `crates/orbivisor-api/src/scheduler.rs::local_volumes_on_unknown_nodes_are_reached_only_where_the_pool_is` | 시험 |
| NIC가 요구하는 브리지·방화벽·속도 제한을 갖춘 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::Inventory::has_bridges` `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-types/src/vm.rs::VmSpec::has_simple_firewall` `crates/orbivisor-types/src/vm.rs::VmSpec::has_simple_qos` | `crates/orbivisor-api/src/scheduler.rs::needs_the_bridges_of_its_networks` `crates/orbivisor-api/src/scheduler.rs::vms_with_security_groups_go_only_to_nodes_with_a_firewall` `crates/orbivisor-api/src/scheduler.rs::vms_with_plain_nic_rate_limits_go_only_to_nodes_with_tc` | 시험 |
| 선언형 적용은 규칙을 VM 뒤에 통째로 맞춘다 | `crates/orbivisor-api/src/declarative/kinds/placement_rule.rs::RuleAdapter` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/plan.rs::order` `terraform/internal/resources/kinds.go` | — | 코드 |
| CLI는 준 값만 바꾸고 맞지 않는 값은 뺀다 | `crates/orbivisorctl/src/cli.rs::placement_rule_set_spec` `crates/orbivisorctl/src/cli.rs::replace_spec` `crates/orbivisorctl/src/cli.rs::placement_rule` | `crates/orbivisorctl/src/cli.rs::placement_rule_set_changes_only_what_is_given` `crates/orbivisorctl/src/cli.rs::placement_rule_enable_and_disable_put_the_spec` | 시험 |
| CLI의 만들기는 한 가지 고르기를 요구하고 목록은 고르기를 한 칸에 보인다 | `crates/orbivisorctl/src/cli.rs::placement_rule_create_body` `crates/orbivisorctl/src/cli.rs::placement_rule_row` | `crates/orbivisorctl/src/cli.rs::placement_rule_create_builds_the_spec` `crates/orbivisorctl/src/cli.rs::placement_rule_set_changes_only_what_is_given` | 시험 |
| 웹은 규칙을 저장하기 전에 검사하고 관리자에게만 바꾸기를 보인다 | `web/src/placement/PlacementRulesPage.tsx::PlacementRulesPage` `web/src/placement/rules.ts::checkRuleForm` `web/src/placement/rules.ts::ruleSpecOf` `web/src/placement/create/PlacementCreate.tsx::placementSpec` | `web/src/placement/PlacementRulesPage.test.tsx` | 시험 |
| 웹은 미리보기의 위반과 옮길 노드를 문장으로 보인다 | `web/src/placement/create/PlacementPreview.tsx::PlacementPreview` | `web/src/placement/create/PlacementPreview.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더를 제공할 수 있는 노드 조건을 반영했다. 서비스 준비와 풀 사용 검사는 배치 시험, 누락 처리는 코드 대조다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 8절·17절과 계획 50이 배치 규칙, 모순 검사, `rule_violations`, `ha_may_violate`와
    기능 `ha-placement`를 만들었다.
  - 계획 94(설계 `docs/superpowers/specs/2026-12-08-gpu-design.md` 8.3)가 노드 고르기에 `node_group`을 더했다.
  - 계획 120이 저장하지 않은 규칙의 미리보기를 더했다. 후보를 견주는 부하 점수는 계획 53이 더했다(`placement-scoring`).
  - 종류 `PlacementRule`의 적용 차례는 `docs/superpowers/specs/2026-11-25-declarative-design.md`에 있다.
- **실기 확인**: 계획 50의 실행 후 기록은 실험실의 두 노드에서 배치 규칙 API의 만들기·읽기·지우기를 확인했다고 적는다. 규칙이 노드 고르기를 막거나 HA가 어기고
  켜는 것까지 보았다는 말은 없다. 계획 94의 실험실 기록에서 노드 그룹은 빈 목록이었고, 계획 120은 마무리 단계에 실험실 배포를 적었지만 결과 절에 그 기록이
  없다. 세 계획 모두 배치 규칙을 실제 장비로 확인하지 못했다고 밝힌 줄은 없어 `(실기 미확인)`을 붙이지 않았다.
- **알려진 한계**: 서로 다른 노드의 API에 모순인 두 규칙이 함께 들어오면 둘 다 저장될 수 있다. 잠금이 노드 안에서만 걸리기 때문이고 설계 17절과 계획 50의 넘길
  사항이 밝혔다. 그 뒤에는 놓을 곳 없음이나 위반으로 보인다.
- **문서와 코드의 차이**:
  - 미리보기 답의 `stays` 설명(`crates/orbivisor-api/src/placement_preview.rs::RuleViolation`) — `template`·`pinned`·`busy` 같은 균형 조정기의 말 — 코드가 내는
    값은 `busy with a task`이고 `busy`는 없다. 템플릿은 먼저 빠져 `template`도 나오지 않는다(`crates/orbivisor-api/src/balance.rs::movable`).
  - 설계 8.3 — 점수에서 soft 규칙의 벌점을 뺀다 — 코드는 벌점을 점수에 섞지 않고 점수보다 앞선 기준으로 견준다. 안내서는 코드와 같다.
  - `docs/guide/ha.md` "배치 규칙" — 놓을 곳이 없을 때의 409를 `placement_rule`과 `no_node`로 나눈다 — GPU VM은 GPU 자리가 모자란 노드가 있으면
    `insufficient_gpu`이고, 고정된 노드가 유지보수 중인 VM의 `start`는 `node_unavailable`이다. 고정된 노드가 규칙을 어기는 VM의 `start`는 조건에 맞는 노드가
    하나도 없어도 `placement_rule`이다(`crates/orbivisor-api/src/vms.rs::start_spec`).
  - `docs/guide/ha.md` "배치 규칙과 HA 정책" — 배치 규칙 보기는 누구나 읽는다 — 읽기에도 루트의 `cluster.read`가 있어야 한다
    (`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - `docs/guide/ha.md` "`rule_violations`" — 규칙 이름과 `ha-group:<그룹>`이 든다 — `node-group:<그룹>`과 `reserve:<그룹>`도 든다
    (`crates/orbivisor-api/src/placement.rs::soft`).
  - API 설명(`crates/orbivisor-types/src/placement.rs::PlacementRuleSpec`의 `nodes`, `crates/orbivisor-api/src/placement_rules.rs::create_placement_rule`)과 노드
    칸이 없을 때의 400 문구 — 노드는 `nodes`와 `node_tag` 가운데 하나로 고른다 — `node_group`까지 셋 가운데 하나다
    (`crates/orbivisor-types/src/placement.rs::validate`).
  - 코드 주석(`crates/orbivisor-api/src/scheduler.rs::schedule_with`) — 메모리가 모자라도 고른다(오버커밋 정책은 범위 밖) — 설정 `overcommit`이 있으면
    한도를 넘는 노드를 뺀다(`crates/orbivisor-api/src/scheduler.rs::fits_as`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 클러스터 관리자만 규칙을 바꾸고 클러스터를 읽는 사람은 본다: 시험은 상태만 보고 권한 이름은 경로 표에서 읽었다.
  - 종류에 맞는 고르기만 받는다: 시험은 API의 `message`와 400을 보고 코드 `invalid_request`는 보지 않는다. `node_group`의 거절은 형식 검사의 시험만 있다.
  - 벌점과 어겨도 됨은 맞는 종류에만 준다: 범위 밖 `weight`의 HTTP 상태.
  - 모든 노드가 규칙을 알 때만 저장한다: "옛 노드가 있을 때의 미리보기".
  - 켜진 hard 규칙끼리 모순이면 저장하지 않는다: "규칙 하나로도 모순이다"의 API 답, 허용 노드에 오프라인 노드가 드는 것(미리보기 시험이 꺼진 노드를 두고
    통과하는 것으로만 간접 확인), "저장할 규칙이 들지 않은 모순", "태그가 아무것도 고르지 않는다".
  - 바꾸기는 규칙을 통째로 바꾼다: "읽은 뒤 바뀌었다".
  - 미리보기는 저장하지 않고 어기는 VM과 옮길 노드를 답한다: "부하를 모른다"의 기능 `placement`, "옮기지 않는 까닭"(`movable`의 시험은 `pinned`를 본다),
    "끈 규칙과 노드가 없는 VM".
  - 미리보기의 검사는 저장의 검사와 같다: 있는 이름의 만들기가 409인 것.
  - 켜기로 된 VM만 자리를 차지한다: 옮기는 중인 `affinity` 상대.
  - hard 규칙을 어기는 노드는 후보가 아니다: "아직 아무도 켜지지 않은 affinity 묶음".
  - soft 규칙은 벌점만 더한다: "옮기는 중인 구성원".
  - 규칙만 막으면 규칙의 이름을 알린다: "HA 그룹이 막는다"의 API 답(이름은 `hard_violations`의 시험이 본다).
  - 규칙은 이미 놓인 VM을 옮기지 않고 위반으로 보인다: 1초 간격(기본값), "배치 규칙이 아닌 이름"(리더가 쓰는 값으로는 보지 않는다). 클러스터
    복구 보류 중에는 리더가 위반도 다시 셈하지 않는다(`crates/orbivisor-api/src/ha.rs::tick`).
  - 어겨도 되는 규칙은 HA가 다시 켤 곳이 없을 때만 어긴다: "사용자가 켠다".
  - 후보는 우선순위·벌점·점수·USB 위치·메모리 차례로 견준다: 없음.
  - NIC가 요구하는 브리지·방화벽·속도 제한을 갖춘 노드에만 놓는다: 정한 주소만 있고 보안 그룹이 없는 NIC.
  - CLI의 만들기는 한 가지 고르기를 요구하고 목록은 고르기를 한 칸에 보인다: "하나 보기와 지우기".
  - 웹은 규칙을 저장하기 전에 검사하고 관리자에게만 바꾸기를 보인다: "채워서 연다"의 `preset=spread`와 목록에서 빠지는 템플릿·위트니스.
  - 웹은 미리보기의 위반과 옮길 노드를 문장으로 보인다: "어기는 VM이 많다".
- **다루지 않는 것**:
  - 유지보수 중이거나 꺼지는 노드를 빼는 것, 비우기의 묶음 옮기기 — `node-maintenance`. HA VM이 강제 차단이 되는 노드에만 놓이는 것, 복구할
    노드를 고르는 차례(규칙을 모두 지키는 노드가 없을 때 어기는 규칙 수를 견주는 것도), 놓을 곳이 없는 HA VM의 기다림과 까닭 — `ha-recovery`. 규칙을 지키는
    노드 가운데서 복제본의 시점을 먼저 보는 것 — `local-replication`. HA 그룹의 우선순위·`restricted`·되돌아가기 — `ha-groups`
  - 오버커밋 한도 — `overcommit`. 남은 메모리에서 빼는 호스트 예약 — `host-reserve`
  - 전용 CPU·NUMA·hugepages — `numa-pinning`. CPU 모델과 켤 때 기록한 CPU — `cpu-models`. 클러스터 CPU 기준 — `cpu-baseline`
  - vTPM·Secure Boot 능력 — `vm-firmware`. 암호화 키가 준비된 노드 — `disk-encryption`. 로컬 ISO — `install-media`. 공유 LVM의 qcow2 — `shared-lvm`
  - 강화 노드 — `hardened-vm`. 기밀 VM의 능력과 자리 — `confidential-vm`. 호스트 신뢰 `enforce` — `host-trust`
  - SDN chassis — `sdn-chassis`. 공급자 네트워크의 physnet — `sdn-gateway-nodes`. 내장 DHCP의 `kernel-dhcp` — `ipam-dhcp`
  - 기능 `gpu`가 없는 노드에 GPU VM을 놓지 않는 것 — `gpu-inventory`. GPU 자리와 GPU VM의 메모리 — `vm-gpus`. VM의 `placement.node_group`과 노드 그룹의 아끼기(조건과 벌점), 규칙이 쓰는 노드 그룹을 지우지 못하는 것
    — `node-groups`
  - 부하 요약과 노드 점수의 식(`balance`·`pack`) — `placement-scoring`. 최적 배치가 어긴 hard 규칙을 바로잡는 것(복제본이 있는 로컬 디스크 VM을 바로잡지 못하는 것은
    대장 `Q-398`), 검사가 실패한 노드를 옮길 대상에서 빼는 것 — `optimal-placement`
  - 고정된 노드가 유지보수 중이거나 규칙을 어길 때 켜기가 다른 노드를 고르는 것과 그때의 409 — `vm-power`. 켜진 채 만들기와 `PUT`으로 켜기 — `vm-config`
  - 마이그레이션 대상이 규칙을 어길 때의 409와 관리자의 `force`, 자동 고르기, 도는 VM의 QEMU 판을 받을 수 있는 노드 —
    `live-migration`. 옮길 디스크의 대상 풀(복제본이면 `local-replication`) — `local-disk-migration`. 꺼서 옮기기 — `cold-move`. 지도에서 끌어 옮길 때의 예상 — `live-migration`
  - 만들 규칙을 실은 만들기 전 확인 — `vm-create-check`. 여러 VM 만들기의 나누기 규칙 — `vm-batch`
  - 규칙의 변경 구독(종류 `placement-rule`) — `watch-stream`. 매니페스트의 틀과 적용 묶음·계획의 규칙 —
    `declarative-apply`. AI 도우미의 규칙 제안 — `ai-proposals`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 웹이 `node_group`을 쓰는 규칙을 모른다. 지금 동작 — 목록은 노드 칸을 `—`로 보이고, 고치기 폼에는 노드 그룹이 없어 노드나 레이블을
    새로 골라야 저장되며 저장하면 노드 그룹이 사라진다. 지도에서 끌어 옮길 때와 VM 만들기의 예상은 `node_group`을 보지 않아 `node-affinity`면 모든
    노드를 어김으로, `node-anti-affinity`면 어기지 않음으로 본다. 규칙을 넘을 권한이 없는 사용자에게는 지도가 맞는 노드도 막을 수 있다. VM 만들기의 예상은
    권한과 상관없이 막는다. 의심하는 까닭 —
    `web/src/placement/hard.ts`의 주석은 서버의 `hard_violations`를 그대로 따라 셈한다고 한다. 안내서는 노드
    그룹 규칙을 API·선언형·Terraform으로 둔다고 적고(CLI의 예도 있다) 웹이 이런 규칙을 잘못 보이거나 고칠 때 잃는다는 말은 없다. 앵커 — `web/src/placement/hard.ts::hasNode`, `web/src/placement/rules.ts::ruleFormOf`, `web/src/placement/PlacementRulesPage.tsx::PlacementRulesPage`,
    `web/src/clusterMap/drop.ts::DropCheck`, `web/src/vmBuilder/model/accepts.ts`.
  - 결함 의심: 지운 노드를 이름으로 적은 규칙은 끌 수도 없다. 지금 동작 — 바꾸기는 `enabled`만 끄는 요청에도 `nodes`의 이름이 모두 있는지 보아
    400 `node "<이름>" not found`로 거절하고, 노드 지우기는 규칙을 고치거나 막지 않는다. 규칙을 지우거나 노드 목록을 함께 고쳐야 한다. 의심하는
    까닭 — 노드 그룹은 규칙이 쓰면 지우지 못하게 막는데 노드에는 그런 확인이 없다. 앵커 — `crates/orbivisor-api/src/placement_rules.rs::with_rule`,
    `crates/orbivisor-api/src/cluster.rs::delete_node`.
  - 결함 의심(대장 `Q-379`, `ha-groups`와 같은 뿌리): 없는 노드 그룹을 적은 규칙을 받는다. 지금 동작 — `nodes`의 없는 이름은 400인데 `node_group`은 형식만 본다. 없는 그룹의
    `node-anti-affinity`는 저장되고 아무 노드도 빼지 않으며, `node-affinity`는 고르는 VM이 있으면 허용 노드가 비어 422 `rule_conflict`로 자기 이름만
    댄다. 의심하는 까닭 — 같은 칸 묶음의 노드 이름과 VM의 `placement.node_group`은 저장할 때 확인한다.
    HA 그룹도 같다(`ha-groups`). 앵커 — `crates/orbivisor-api/src/placement_rules.rs::with_rule`,
    `crates/orbivisor-types/src/gpu/group.rs::is_member`.
  - 결함 의심(대장 `Q-378`, `ha-groups`와 같은 뿌리): `node_group` 규칙이 기능 `gpu`를 확인하지 않는다. 지금 동작 — 만들기와 바꾸기는 `ha-placement`만 보아, `gpu`를 알리지 않은 노드가 있어도
    `node_group`을 쓰는 규칙을 저장한다. 의심하는 까닭 — `gpu`의 설명은 배치 규칙과 HA 그룹의 `node_group`을 모든 노드가 알릴 때만 받는다고 적고, 규칙 스펙은
    모르는 칸을 거절해 옛 노드가 기록을 풀지 못한다. 노드 그룹 만들기와 VM의 `placement.node_group`은 확인한다. HA 그룹도 같다(`ha-groups`). 앵커 —
    `crates/orbivisor-api/src/placement_rules.rs::with_rule`, `crates/orbivisor-types/src/node.rs::GPU`.
  - 결함 의심: 미리보기가 옮길 필요가 없어진 VM에도 `no_target`을 붙인다. 지금 동작 — 위반은 지금 자리로 세고 옮기기는 앞에서 옮긴 VM을 반영해 정한다. 노드
    `a`의 `web1`과 `web2`에 `anti-affinity`를 미리 보면 `web1`은 `move_to` `b`, `web2`는 더 어기지 않아 옮기기가 없는데 `stays`가 `no_target`이다. 의심하는
    까닭 — 웹은 이것을 규칙에 맞고 자리가 남는 노드가 없다고 보이고 안내서도 "맞는 노드 없음"으로 설명한다. 앵커 —
    `crates/orbivisor-api/src/placement_preview.rs::preview`, `crates/orbivisor-api/src/balance.rs::fix_rules`.
  - 결함 의심(대장 `Q-387`): `ha_may_violate`가 HA의 라이브 옮기기에서는 통하지 않는다. 지금 동작 — HA 검사와 플랩의 옮기기는 맞는 노드가 없으면 어겨도 되는 노드를 대상으로
    고르지만, 규칙을 지키게 하는 마이그레이션으로 시작해 409 `placement_rule`로 거절되고 VM은 그 노드에 남는다. 의심하는 까닭 — 고르는 쪽은 어길 노드를
    받아들이는데 시작하는 쪽이 늘 막아 그 갈래가 쓸모없다. 앵커 — `crates/orbivisor-api/src/ha.rs::pick_live`, `crates/orbivisor-api/src/ha_health.rs`,
    `crates/orbivisor-api/src/flap.rs`, `crates/orbivisor-api/src/vms.rs::RuleCheck`.
  - 결함 의심: 꺼서 옮기기의 409 `placement_rule`에는 `details.rules`가 없다. 지금 동작 — 규칙 이름이 `message`에만 있다. 의심하는 까닭 — 만들기·켜기·라이브
    마이그레이션은 모두 같은 함수로 이름 목록을 담는다. 앵커 — `crates/orbivisor-api/src/vms.rs::cold_move_fits`, `crates/orbivisor-api/src/vms.rs::placement_rule`.
  - 결함 의심: 만들기 전 확인은 함께 실은 규칙끼리의 모순을 보지 않는다. 지금 동작 — `rules`의 규칙마다 저장된 규칙하고만 견주어, 서로 모순인 새 규칙 둘에
    `rule_conflict`가 나지 않는다. 차례로 만들면 둘째가 422다. 의심하는 까닭 — 이 확인은 만들 것을 얹어 만들기의 거절을 미리 알리려는 것이다. 앵커 —
    `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`, `crates/orbivisor-api/src/placement_rules.rs::check`.
  - 결함 의심: 웹의 예상이 `node_group`을 쓰는 `restricted` HA 그룹을 잘못 본다. 지금 동작 — 그룹의 `nodes`만 보는데 이런 그룹은 `nodes`가 비어 있어 모든 노드가
    `ha-group:<그룹>`을 어기는 것으로 나온다. 의심하는 까닭 — 서버는 노드 그룹의 멤버를 우선순위 0인 그룹 노드로 본다. 앵커 —
    `web/src/placement/hard.ts::hardViolations`, `crates/orbivisor-types/src/placement.rs::priority`.
  - 결함 의심: 선언형 미리보기가 같은 묶음의 VM을 적은 규칙의 노드와 모순을 보지 않는다. 지금 동작 — 규칙의 `vms`에 묶음이 담은 VM이 하나라도 있으면 형식만 보아,
    없는 노드나 모순이 적용하는 도중의 400·422로 나타난다. 의심하는 까닭 — 주석은 아직 없는 VM의 이름 검사를 건너뛰려는 것이라는데, 저장의 검사는 VM이
    있는지를 보지 않는다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/placement_rule.rs::RuleAdapter`.
  - 의문: 선언형으로 켜진 VM과 규칙을 함께 적용하면 VM이 규칙 없이 놓인 뒤 위반으로 남을 수 있다. VM의 확인은 새 규칙을 얹어 보지만 적용은 VM이 먼저다. 차례는
    설계가 정한 것이고 이 결과를 받아들인 것인지는 적혀 있지 않다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER`.
  - 의문: `affinity` 묶음의 구성원이 이미 서로 다른 노드에서 돌면 꺼진 구성원은 어느 노드에서도 켜지지 않는다(409 `placement_rule`). 다른 구성원이 모두
    같은 노드에 있어야 맞는다고 보기 때문이다. 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/placement.rs::hard_violations`.
