# ha-groups

> 기준 main `834cb920` (2026-12-28) · 도메인 placement · 계보 계획 50, 94, 177 · 안내서 `docs/guide/ha.md#배치-규칙과-ha-정책`

## Purpose

HA 그룹은 HA VM을 놓고 복구할 노드와 그 우선순위를 묶은 클러스터 자원이다. 관리자가 그룹을 만들고 VM이 `ha.group`으로 가리키면, 스케줄러와
리더는 우선순위가 큰 노드를 먼저 고르고 그 노드가 돌아오면 VM을 되돌린다. 그룹 밖 노드를 아예 막거나(`restricted`) 되돌아가기를 끌 수 있다
(`nofailback`).

## Requirements

### Requirement: 그룹은 읽기 권한으로 보고 클러스터 관리자만 바꾼다

API는 `GET /ha-groups`와 `GET /ha-groups/{key}`에 루트의 `cluster.read`를, `POST /ha-groups`·`PUT /ha-groups/{key}`·`DELETE /ha-groups/{key}`에 루트의
`cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 관리자가 만들고 지운다

- **WHEN** 관리자가 이름 `rack-a`, 스펙 `{"nodes": [{"node": "node1"}]}`로 만들고 나중에 지운다
- **THEN** 만들기는 201, 지우기는 204이고 그 뒤 조회는 404다

#### Scenario: 운영자가 바꾸려 한다

- **WHEN** `operator` 역할의 사용자가 만들기, 바꾸기, 지우기를 부른다
- **THEN** 셋 다 403이다

#### Scenario: 보기만 하는 사용자

- **WHEN** `viewer` 역할의 사용자가 목록과 조회를 부르거나 `/watch?kinds=ha-group`을 구독한다
- **THEN** 목록과 조회는 200이고, 그룹이 생기면 종류가 `ha-group`인 이벤트를 받는다

### Requirement: 빠진 값은 기본값으로 채우고 모르는 칸은 거절한다

API는 그룹 스펙에 빠진 노드 `priority`를 0으로, `restricted`와 `nofailback`을 `false`로 채우고, 모르는 칸이 있는 스펙을 400으로 거절해야 한다(SHALL).

#### Scenario: 노드 이름만 적었다

- **WHEN** 스펙 `{"nodes": [{"node": "node1"}]}`로 만든다
- **THEN** 응답의 스펙은 `{"nodes": [{"node": "node1", "priority": 0}], "restricted": false, "nofailback": false}`다

#### Scenario: 없는 칸

- **WHEN** 스펙에 `"failback": true`를 더해 만든다
- **THEN** 400이다

### Requirement: 그룹 이름은 리소스 이름 꼴이고 겹치지 않는다

API는 만들 그룹의 이름이 1~63자의 영문 소문자·숫자·`-`가 아니거나 `-`로 시작하거나 끝나거나 UUID 모양이면 400으로, 같은 이름의 그룹이 있으면
409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 쓸 수 없는 이름

- **WHEN** 이름 `Rack_A`나 UUID 모양의 이름으로 만든다
- **THEN** 둘 다 400이고 그룹이 생기지 않는다

#### Scenario: 이미 있는 이름

- **GIVEN** 그룹 `rack-a`가 있다
- **WHEN** 이름 `rack-a`로 다시 만든다
- **THEN** 409 `name_taken`이다

### Requirement: 노드 목록은 있는 노드를 한 번씩, 0~1000의 우선순위로 담는다

API는 노드 목록이 비었거나, 같은 노드가 두 번 있거나, 우선순위가 1000을 넘거나, 클러스터에 없는 노드가 있는 그룹의 만들기와 바꾸기를 400으로
거절해야 한다(SHALL).

#### Scenario: 잘못된 목록

- **WHEN** 빈 목록, `node1` 둘, `node1`의 우선순위 1001, 없는 노드 `ghost`로 차례로 만든다
- **THEN** 모두 400이고 메시지는 차례로 `nodes must not be empty`, `node "node1" is listed more than once`,
  `the priority of node "node1" must be between 0 and 1000`, `node "ghost" not found`다

#### Scenario: 클러스터에서 뺀 노드가 남아 있다

- **GIVEN** 그룹에 든 노드 `n3`을 클러스터에서 뺐다
- **WHEN** 그 그룹의 다른 값만 바꿔 저장한다
- **THEN** 노드 빼기는 그룹을 고치지 않으므로 `n3`이 목록에 남아 있고, 목록에서 빼기 전까지 저장은 400 `node "n3" not found`다

### Requirement: 노드 목록과 노드 그룹 가운데 하나만 쓴다

API는 그룹이 `nodes`와 `node_group`을 함께 담거나 `node_group`이 올바른 이름이 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 노드 그룹만 쓴다

- **WHEN** 스펙 `{"node_group": "gpu", "restricted": true}`를 받는다
- **THEN** 스펙은 올바르고 `nodes`는 빈 목록으로 저장된다

#### Scenario: 둘 다 적었다

- **WHEN** `nodes`에 `n1`이 있고 `node_group`이 `gpu`다
- **THEN** 400이고 메시지는 `give exactly one of nodes and node_group`이다

#### Scenario: 올바르지 않은 노드 그룹 이름

- **WHEN** `node_group`이 `-x`다
- **THEN** 400이고 메시지는 `node group "-x" is not a valid name`이다

### Requirement: 바꾸기는 그룹을 통째로 바꾼다

API는 `PUT /ha-groups/{key}`를 받으면 스펙과 레이블을 보낸 값으로 모두 바꾸고, `If-Match`를 보냈으면 그 리비전이 지금 것일 때만 저장해야 한다(SHALL).

#### Scenario: 우선순위와 제한을 바꾼다

- **GIVEN** `rack-a`에 `node1`이 우선순위 0으로 있다
- **WHEN** 관리자가 `{"spec": {"nodes": [{"node": "node1", "priority": 5}], "restricted": true}}`를 보낸다
- **THEN** 200이고 `spec.nodes[0].priority`는 5, `spec.restricted`는 `true`다
- **AND** `labels`를 보내지 않았으므로 있던 레이블은 사라진다

#### Scenario: 그사이 다른 사람이 바꿨다

- **WHEN** 지난 리비전을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`이고 그룹은 그대로다

### Requirement: 모든 노드가 `ha-placement`를 알릴 때만 만들고 바꾼다

API는 기능 `ha-placement`를 알리지 않은 노드가 있으면 그룹의 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 그룹 `g`를 만든 뒤 `ha-placement`를 알리지 않는 노드가 있다
- **WHEN** 그룹 `h`를 만들고 `g`를 바꾼다
- **THEN** 둘 다 409 `cluster_upgrading`이다
- **AND** `g`를 지우는 것은 204다

### Requirement: VM은 있는 그룹만 가리킨다

API는 `ha.group`이 없는 그룹인 VM의 만들기와 고치기를 400으로 거절해야 한다(SHALL).

#### Scenario: 없는 그룹

- **WHEN** `ha`가 `{"group": "rack-a"}`인 VM을 그룹을 만들기 전에 만든다
- **THEN** 400이고 메시지는 `HA group "rack-a" not found`다
- **AND** 그룹을 만든 뒤 같은 요청은 201이다

### Requirement: VM이 가리키는 그룹은 지울 수 없다

API는 `ha.group`으로 그 그룹을 가리키는 VM이 하나라도 있으면 지우기를 409 `group_in_use`로, 보낸 `If-Match`가 지금 리비전이 아니면 412
`revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 쓰는 VM이 있다

- **GIVEN** VM `web`의 `ha.group`이 `rack-a`다
- **WHEN** 관리자가 `rack-a`를 지운다
- **THEN** 409 `group_in_use`이고 메시지는 `HA group "rack-a" is used by VM "web"`이다
- **AND** `web`의 `ha`를 `false`로 바꾸면 지우기는 204다

#### Scenario: HA를 잠시 끈 VM

- **GIVEN** 그룹을 가리키는 VM의 `ha.state`가 `ignored`다
- **WHEN** 그 그룹을 지운다
- **THEN** 정책에 그룹이 남아 있으므로 409 `group_in_use`다

#### Scenario: 지난 리비전으로 지운다

- **GIVEN** 그룹을 가리키는 VM이 없고, 읽은 뒤 다른 사람이 그룹을 바꿨다
- **WHEN** 읽은 리비전을 `If-Match`로 보내 지운다
- **THEN** 412 `revision_mismatch`이고 그룹은 남는다

### Requirement: 우선순위가 큰 그룹 노드부터 고른다

스케줄러와 리더는 그룹을 쓰는 VM을 놓거나 복구할 때, 놓을 수 있는 노드 가운데 그룹 우선순위가 큰 노드를 soft 규칙 벌점, 부하 점수, 남은 메모리보다 먼저 보고
골라야 한다(SHALL).

#### Scenario: 메모리가 적은 우선 노드

- **GIVEN** 그룹 `g`는 `low` 1, `high` 5이고, 남은 메모리는 그룹 밖 노드 `other`가 가장 많고 `high`가 가장 적다
- **WHEN** 노드가 죽어 `g`를 쓰는 VM과 그룹이 없는 VM을 복구한다
- **THEN** `g`를 쓰는 VM은 `high`로, 그룹이 없는 VM은 `other`로 간다

#### Scenario: soft 규칙과 부딪친다

- **GIVEN** 그룹은 `n2` 5, `n3` 1이고, soft 규칙이 이 VM을 `n2`에서 떼어 놓으려 한다
- **WHEN** 후보를 차례로 세운다
- **THEN** 차례는 `n2`, `n3`, 그룹 밖 노드 `n1`이다

#### Scenario: 처음 놓기

- **GIVEN** 그룹은 `node-a` 1, `node-b` 2다
- **WHEN** 노드를 정하지 않고 그룹의 VM을 켠 채 만든다
- **THEN** `node-b`에서 돈다

#### Scenario: 노드가 이미 정해진 꺼진 VM

- **GIVEN** 그룹은 `node-a` 1, `node-b` 2이고, 꺼진 VM의 `spec.node`가 `node-a`이며 `node-a`에서 켤 수 있다
- **WHEN** VM을 켠다
- **THEN** 새로 놓는 것이 아니므로 우선순위를 다시 보지 않고 `node-a`에서 켠다
- **AND** 켠 뒤 되돌아가기의 조건에 맞으면 `node-b`로 옮긴다

### Requirement: `restricted` 그룹의 VM은 그룹 밖 노드에 놓지 않는다

스케줄러와 리더는 `restricted`인 그룹을 쓰는 VM에게 그룹 밖 노드를 반드시 지킬 규칙 `ha-group:<그룹 이름>`을 어기는 노드로 다루어 놓지 않아야 한다(SHALL).

#### Scenario: 그룹 노드가 모두 죽었다

- **GIVEN** `restricted` 그룹 `g`의 노드는 모두 리스가 끝났고 그룹 밖 노드 `outside`만 살아 있다
- **WHEN** 리더가 `g`를 쓰는 VM을 복구한다
- **THEN** VM을 옮기지 않고 `status.last_error`와 `status.ha.error`에 `HA cannot place this VM: placement rule ha-group:g`를 남긴다
- **AND** 그룹 노드가 살아나면 그 노드로 옮기고 `status.ha`의 오류를 지운다

#### Scenario: 제한이 없는 그룹

- **GIVEN** `restricted`가 `false`인 그룹의 노드가 꺼져 있다
- **WHEN** 그 그룹을 쓰는 VM을 놓는다
- **THEN** 그룹 밖 노드도 후보다

#### Scenario: 그룹 밖 노드를 정해 켠다

- **WHEN** `restricted` 그룹 `g`의 VM을 그룹 밖 노드에 켠 채 만들거나 그 노드로 라이브 마이그레이션한다
- **THEN** 409 `placement_rule`이고 `details.rules`는 `["ha-group:g"]`다

#### Scenario: 이미 그룹 밖에서 돈다

- **GIVEN** VM이 `outside`에서 돌고 있다
- **WHEN** 그 VM의 `ha.group`을 `outside`가 없는 `restricted` 그룹 `g`로 바꾼다
- **THEN** 받아들이고 VM을 끄지 않으며, 그룹 밖에 있는 동안 `status.rule_violations`에 `ha-group:g`가 보인다

### Requirement: 그룹은 HA가 활성인 VM에만 적용한다

스케줄러와 리더는 HA 정책이 없거나 `ha.state`가 `ignored`인 VM을 놓을 때 그룹의 우선순위와 제한을 보지 않아야 한다(SHALL).

#### Scenario: HA를 잠시 끈 VM

- **GIVEN** VM의 정책이 `restricted` 그룹 `closed`를 가리킨다
- **WHEN** `ha.state`를 `ignored`로 바꾼 뒤 그룹 밖 노드 `n1`을 본다
- **THEN** 어기는 규칙이 없다

### Requirement: 노드 그룹을 쓰는 그룹은 지금 멤버를 모두 우선순위 0으로 본다

스케줄러와 리더는 `node_group`을 쓰는 그룹의 노드를 그 노드 그룹의 `status.members`에서 읽어 모두 우선순위 0으로 다루고, 멤버가 아닌 노드를 그룹 밖으로
다루어야 한다(SHALL).

#### Scenario: 멤버에만 놓는다

- **GIVEN** 노드 그룹 `smalls`의 멤버는 메모리가 적은 `small` 하나이고, 그룹 `ha-small`은 `node_group: "smalls"`, `restricted: true`다
- **WHEN** `ha-small`을 쓰는 VM을 노드를 정하지 않고 켠다
- **THEN** `small`에 놓인다

#### Scenario: 노드 그룹이 사라졌거나 비었다

- **WHEN** 가리킨 이름의 노드 그룹이 없다
- **THEN** 모든 노드가 그룹 밖이다

#### Scenario: 멤버에서 빠졌다

- **GIVEN** `nofailback`이 `false`인 그룹의 VM이 `n1`에서 돌고, 노드 그룹의 멤버는 `n1`과 `n2`다
- **WHEN** `n1`이 노드 그룹의 멤버에서 빠진다
- **THEN** `n1`은 그룹 밖이 되므로 되돌아가기가 VM을 `n2`로 옮긴다
- **AND** 둘 다 멤버인 동안에는 우선순위가 같아 옮기지 않는다

### Requirement: 더 우선인 노드가 돌아오면 라이브 마이그레이션으로 되돌린다

리더는 `spec.ft`가 없는 실행 중인 HA VM에 대해 그룹에서 지금보다 우선순위가 높고 리스가 30초 이상 이어진 노드가 있으면 VM의 배치 조건과 반드시 지킬
규칙에 맞는 노드 중 가장 나은 곳으로 되돌리는 Task를 만들어야 한다(SHALL).

#### Scenario: 죽었던 우선 노드가 돌아왔다

- **GIVEN** 그룹은 `node-a` 1, `node-b` 2이고, `node-b`가 죽어 VM `db`가 `node-a`로 복구됐다
- **WHEN** `node-b`가 돌아와 리더가 30초 넘게 리스를 본다
- **THEN** `node-a`에서 `node-b`로 옮기는 `vm-migrate` Task가 하나 생기고 `db`는 `node-b`에서 돈다

#### Scenario: 아직 30초가 지나지 않았다

- **WHEN** 우선 노드의 리스가 막 다시 이어졌다
- **THEN** 옮기지 않으며, 리더가 바뀌면 새 리더가 처음부터 다시 센다

#### Scenario: 그룹 밖에서 돌던 VM

- **GIVEN** 그룹 밖 노드에서 도는 HA VM이다
- **WHEN** 그 VM에 그룹을 주거나, 그룹의 우선순위를 바꿔 다른 노드가 더 우선이 된다
- **THEN** 노드가 죽지 않았어도 같은 조건으로 그룹의 더 우선인 노드로 옮긴다(그룹 밖은 어떤 우선순위보다 낮다)

#### Scenario: 복구할 노드가 있다

- **WHEN** 죽은 노드에 복구할 HA VM이 하나라도 남아 있거나(놓을 곳이 없어 기다리는 VM도 든다) 리더가 복구 쓰기의 결과를 모른다
- **THEN** 그 확인에서는 클러스터의 어느 VM도 되돌리지 않는다

#### Scenario: 복구 보류 중이다

- **WHEN** 상태 백업을 되살린 뒤의 복구 보류가 풀리지 않았다
- **THEN** 되돌아가기를 하지 않는다

#### Scenario: 손으로 옮긴 VM

- **GIVEN** 그룹은 `low` 1, `high` 5이고 `nofailback`이 `false`이며 두 노드의 리스가 30초 넘게 이어졌다
- **WHEN** 관리자가 `high`에서 도는 VM을 `low`로 라이브 마이그레이션한다
- **THEN** 손으로 옮긴 것을 가리지 않으므로 옮기기가 끝난 뒤 다시 `high`로 옮긴다

#### Scenario: 함께 있어야 하는 VM이 있다

- **GIVEN** VM이 hard `affinity` 규칙의 상대와 함께 `low`에서 돈다
- **WHEN** 더 우선인 `high`가 돌아왔다
- **THEN** 혼자 옮기면 규칙을 어기므로 되돌리지 않고, 묶음으로 함께 옮기지도 않는다

#### Scenario: 이중화 설정이 남은 VM

- **GIVEN** 같은 그룹의 `0-ft`와 `a-vm`이 `low`에서 돌고 `0-ft`만 `spec.ft`가 있다
- **WHEN** 더 우선인 `high`의 리스가 30초 이상 이어져 두 VM 모두 배치 조건에 맞는다
- **THEN** `0-ft`가 이름순으로 앞서도 `a-vm`만 되돌린다
- **AND** `0-ft`가 아직 보호되지 않았거나 짝을 풀어 `paused`여도 `spec.ft`가 남아 있으면 되돌리지 않는다

### Requirement: `nofailback`인 그룹의 VM은 되돌리지 않는다

리더는 그룹의 `nofailback`이 `true`이거나 VM에 그룹이 없으면 더 우선인 노드가 살아 있어도 VM을 옮기지 않아야 한다(SHALL).

#### Scenario: 되돌아가기를 껐다

- **GIVEN** 그룹은 `low` 1, `high` 5이고 `nofailback`이 `true`다
- **WHEN** VM이 `low`에서 도는 동안 `high`의 리스가 이어진다
- **THEN** 마이그레이션 Task가 생기지 않는다

### Requirement: 되돌아가기는 클러스터에서 한 번에 하나다

리더는 자기가 만든 되돌아가기 Task가 끝나기 전에는 다음 VM을 되돌리지 않고, 되돌릴 VM이 여럿이면 이름 순서로 해야 한다(SHALL).

#### Scenario: VM이 둘이다

- **GIVEN** 같은 그룹의 `a-vm`과 `b-vm`이 `low`에서 돌고 `high`가 돌아왔다
- **WHEN** 되돌아가기를 시작한다
- **THEN** `a-vm`의 Task 하나만 생기고, 그 Task가 끝나지 않는 동안 `b-vm`은 `low`에 남는다

### Requirement: 막 옮겨 왔거나 다른 일이 걸린 VM은 되돌리지 않는다

리더는 `status.ha.relocations`에 10분이 지나지 않은 시각이 하나라도 있는 VM, HA 상태 검사가 다른 노드에서 다시 켜려고 끄게 한 VM(`status.ha.evict`),
마이그레이션 중이거나 라이브 복원 중인 VM을 되돌리지 않아야 한다(SHALL).

#### Scenario: 크래시로 옮겨 온 VM

- **GIVEN** 우선 노드 `a`에서 거듭 크래시해 `b`로 옮겨 왔고 `status.ha.relocations`에 10분 안의 시각이 있다
- **WHEN** `a`의 리스가 이어진다
- **THEN** `a`로 되돌리지 않는다
- **AND** 그 시각이 HA 상태 검사 때문에 옮긴 때이거나 되돌아가기로 센 때여도 같다

#### Scenario: 상태 검사가 끄게 한 VM

- **GIVEN** `status.ha.evict`가 있다
- **WHEN** 더 우선인 노드가 살아 있다
- **THEN** 되돌리지 않는다
- **AND** 그 칸이 사라지면 60초를 기다리지 않고 되돌린다

### Requirement: 거절된 되돌아가기는 60초 뒤에 다시 하고 실패한 것은 다시 하지 않는다

리더는 마이그레이션 요청이 거절된 VM을 60초 동안 다시 시도하지 않고, 되돌아가기 Task가 실패한 VM은 리더로 있는 동안 다시 시도하지 않아야 한다(SHALL).

#### Scenario: VM에 다른 Task가 있다

- **GIVEN** VM에 끝나지 않은 Task가 있어 되돌아가기가 거절됐다
- **WHEN** 그 Task가 2초 뒤 끝난다
- **THEN** 거절된 지 60초가 되기 전에는 되돌리지 않는다
- **AND** 되돌릴 다른 VM은 기다리지 않고 거절된 그 확인에서 바로 본다

#### Scenario: 우선 노드의 메모리가 모자라다

- **GIVEN** 오버커밋 한도가 없고, 하나뿐인 더 우선인 노드의 남은 메모리가 VM이 쓰는 메모리보다 적다
- **WHEN** 리더가 그 노드로 되돌리려 한다
- **THEN** 마이그레이션 요청이 409 `no_capacity`로 거절되어 VM은 지금 노드에 남고, 60초 뒤에 다시 본다

#### Scenario: 마이그레이션이 실패했다

- **WHEN** 되돌아가기 Task가 `failed`로 끝난다
- **THEN** 그 VM은 리더가 바뀔 때까지 지금 노드에 남고, 다른 VM의 되돌아가기는 이어진다

### Requirement: 옮겨 떠난 노드로 되돌아가면 옮기기 한 번으로 센다

리더는 거듭 실패했거나 HA 상태 검사가 실패해 떠났던 노드(`status.ha.relocated_from`)로 VM을 되돌리는 Task를 만들면, 그때 `status.ha.relocations`에 지금
시각을 더하고 10분이 지난 시각과 `relocated_from`을 지워야 한다(SHALL).

#### Scenario: 창이 지나 되돌아갔다

- **GIVEN** `a`에서 `b`로 옮긴 지 700초가 지났고 `max_relocate`는 1이다
- **WHEN** `a`로 되돌리는 Task를 만든 지 10분 안에 `a`에서 다시 거듭 크래시해 노드가 옮겨 달라고 한다
- **THEN** 그 Task를 만든 때의 시각 하나가 `relocations`에 있으므로 옮기지 않고 VM을 끈다
- **AND** 10분이 지난 뒤에 옮겨 달라고 하면 그 시각을 세지 않으므로 다른 노드로 옮긴다

#### Scenario: 노드 장애로 떠났던 VM

- **GIVEN** 노드가 죽어 복구된 VM이라 `relocated_from`이 없다
- **WHEN** 우선 노드로 되돌린다
- **THEN** 옮기기로 세지 않아 `status.ha`가 그대로다

### Requirement: 라이브로 옮길 수 없는 VM은 이동 정책이 `restart`일 때만 되돌린다

리더는 GPU VM과 기밀 VM의 이동 정책(VM의 `gpu_policy`, 없으면 클러스터 설정, 그것도 없으면 `block`)이 `restart`일 때만 되돌리고, 그때 라이브
마이그레이션이 아니라 껐다 켜는 옮기기로 해야 한다(SHALL).

#### Scenario: 정책을 적지 않은 GPU VM

- **WHEN** GPU VM의 더 우선인 노드가 돌아왔고 VM과 클러스터 설정에 `gpu_policy`가 없다
- **THEN** 되돌리지 않는다

#### Scenario: 정책이 `restart`다

- **WHEN** 같은 VM의 `gpu_policy`가 `restart`이고 우선 노드에 켤 때의 GPU 자리가 있다
- **THEN** VM을 껐다가 그 노드에서 켜는 Task를 만든다

### Requirement: CLI는 준 값만 바꿔 보낸다

CLI는 `orbivisorctl ha-group set`에서 읽은 그룹에 준 값만 바꾸어 읽은 리비전의 `If-Match`와 함께 `PUT`하고, `--node`를 주면 노드 목록 전체를 바꾸며
노드 목록과 노드 그룹 가운데 준 쪽만 남겨야 한다(SHALL).

#### Scenario: 만든다

- **WHEN** `orbivisorctl ha-group create rack-a --node n1:2 --node n2 --restricted`를 부른다
- **THEN** 스펙은 `n1`의 우선순위 2, `n2`의 우선순위 0, `restricted` `true`, `nofailback` `false`이고 `HA group rack-a created`를 찍는다

#### Scenario: 제한만 바꾼다

- **GIVEN** 리비전 4의 그룹에 레이블 `team=a`와 `nofailback` `true`가 있다
- **WHEN** `ha-group set rack-a --restricted true`를 부른다
- **THEN** 레이블과 `nofailback`은 그대로이고 `If-Match`는 4다

#### Scenario: 노드 그룹으로 바꾼다

- **WHEN** `ha-group set g --node-group gpu`를 부른다
- **THEN** `nodes`는 비고 `node_group`이 `gpu`다
- **AND** 다시 `--node n1`을 주면 `node_group`이 빠진다

#### Scenario: 잘못 부른다

- **WHEN** `create`에 `--node`도 `--node-group`도 없거나, `set`에 바꿀 값이 없거나, 둘을 함께 주거나, `--node n1:x`를 준다
- **THEN** 요청을 보내지 않고 오류로 끝난다

#### Scenario: 보고 지운다

- **WHEN** `ha-group list`를 부른다
- **THEN** 열은 `NAME`, `NODES`, `RESTRICTED`, `NOFAILBACK`이고 노드는 `n1:5,n2:0`, 노드 그룹은 `group:gpu`로 보인다
- **AND** `ha-group get`은 그룹을 JSON으로 찍고, `ha-group delete rack-a`는 지운 뒤 `HA group rack-a deleted`를 찍는다

### Requirement: 웹은 노드 차례를 우선순위로 저장한다

웹 화면 `/ha-groups`의 만들기와 편집은 노드의 차례를 옮기거나 우선순위가 서로 다른 목록에 노드를 더하거나 "모든 노드 같은 차례(VM을 고루)"를 풀면
위에서부터 n, n-1, …, 1로, 그것을 고르면 모두 0으로 우선순위를 다시 매기고, 그 밖의 변경에서는 있던 우선순위를 그대로 보내야 한다(SHALL).

#### Scenario: 바로 만든다

- **GIVEN** 노드 `node-a`, `node-b`, `node-c`와 위트니스 `wit`가 있다
- **WHEN** 관리자가 HA 그룹 만들기를 열고 그대로 만든다
- **THEN** 이름은 `ha-group`, 위트니스를 뺀 세 노드의 우선순위는 모두 0이다

#### Scenario: 차례를 바꾼다

- **WHEN** 차례를 `node-b`, `node-c`, `node-a`로 바꾼 뒤 `node-a`를 뺀다
- **THEN** 노드를 빼는 것은 다시 매기지 않으므로 저장하는 우선순위는 `node-b` 3, `node-c` 2다

#### Scenario: 차례를 건드리지 않는다

- **GIVEN** 그룹에 `node-a` 5, `node-b` 2가 있다
- **WHEN** 편집에서 되돌아가지 않음만 켜 저장한다
- **THEN** 우선순위는 5와 2 그대로다
- **AND** `node-c`를 더해 저장하면 `node-a` 3, `node-b` 2, `node-c` 1이 된다

#### Scenario: 비슷하게 만든다

- **GIVEN** 그룹 `rack`은 `node-a` 2, `node-b` 1이고 `restricted`다
- **WHEN** 목록의 줄 메뉴에서 비슷하게 만들기를 골라 그대로 만든다
- **THEN** 이름은 겹치지 않는 `rack-2`이고 노드, 우선순위, `restricted`는 `rack`과 같다

#### Scenario: 노드를 모두 뺐다

- **WHEN** 노드 없이 만들기를 누른다
- **THEN** 요청을 보내지 않고 노드를 하나 이상 고르라고 알린다

#### Scenario: 이름이 이미 있다

- **WHEN** 만들기의 이름 칸에 있는 그룹의 이름 `rack`을 적는다
- **THEN** 요청을 보내기 전에 같은 이름의 HA 그룹이 있다고 칸 옆에 알린다

#### Scenario: 바꾼 것이 없다

- **WHEN** 그룹 편집을 열어 그대로 저장한다
- **THEN** 요청을 보내지 않고 닫는다
- **AND** 바꾼 것이 있으면 읽은 리비전을 `If-Match`로 보낸다

### Requirement: 웹 목록은 그룹의 노드와 쓰는 VM을 보이고 지우지 못하면 까닭을 보인다

웹 화면 `/ha-groups`의 목록은 그룹마다 노드와 우선순위, 켠 선택, 그룹을 쓰는 VM의 이름을 보이고, 지우기가 거절되면 서버가 준 까닭을 확인 창에 보여야 한다(SHALL).

#### Scenario: 목록

- **GIVEN** `rack`은 `node-b` 1, `node-a` 2에 `restricted`이고 VM `db`가 쓰며, `plain`은 `node-c` 0이고 쓰는 VM이 없다
- **WHEN** 목록을 연다
- **THEN** 이름 순서로 `plain`, `rack`이고, `rack`의 노드 칸은 우선순위가 큰 것부터 `node-a (2), node-b (1)`, 선택 칸은 그룹 노드만, VM 칸은 `db`다
- **AND** `plain`의 선택 칸과 VM 칸은 `—`이고, VM 목록을 다 읽기 전에는 모든 그룹의 VM 칸이 `—`다

#### Scenario: 쓰는 그룹을 지운다

- **GIVEN** VM `db`가 `rack`을 쓴다
- **WHEN** 관리자가 `rack`의 지우기를 확인한다
- **THEN** 확인 창이 닫히지 않고, VM을 먼저 그룹에서 빼라는 말과 409 `group_in_use`의 메시지 `HA group "rack" is used by VM "db"`를 보인다

#### Scenario: 관리자가 아니다

- **WHEN** 운영자가 화면을 연다
- **THEN** 목록은 보이고 만들기, 편집, 지우기 단추는 없다

### Requirement: 선언형 적용은 그룹을 VM보다 먼저 만든다

API는 선언형 적용에서 종류 `HaGroup`인 문서를 `Vm` 문서보다 먼저 적용하고, 없는 노드를 적은 문서를 미리보기에서 `missing_reference` 문제로 알려야 한다(SHALL).

#### Scenario: 그룹과 VM을 함께 적용한다

- **GIVEN** 문서 묶음에 VM이 앞에, 그 VM의 그룹 `pair`가 뒤에 있다
- **WHEN** 미리보기와 적용을 한다
- **THEN** 계획의 차례는 `HaGroup`이 `Vm`보다 앞이고, 적용 뒤 그룹 `pair`가 있다
- **AND** 같은 묶음을 다시 적용하면 바뀌는 것이 없다

#### Scenario: Terraform

- **WHEN** 자원 `orbivisor_ha_group`에 `nodes = [{ node = "dev1", priority = 10 }]`을 적어 적용한다
- **THEN** 종류 `HaGroup`의 문서로 같은 길을 거쳐 그룹을 만든다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 그룹은 읽기 권한으로 보고 클러스터 관리자만 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ha_groups.rs::create_ha_group` `crates/orbivisor-api/src/resources.rs::list_ha_groups` | `crates/orbivisor-api/tests/ha_groups.rs::admins_manage_ha_groups_and_others_read` `crates/orbivisor-api/tests/placement_rules.rs::rules_and_groups_are_watched` | 시험 |
| 빠진 값은 기본값으로 채우고 모르는 칸은 거절한다 | `crates/orbivisor-types/src/placement.rs::HaGroupSpec` `crates/orbivisor-types/src/placement.rs::HaGroupNode` | `crates/orbivisor-api/tests/ha_groups.rs::admins_manage_ha_groups_and_others_read` `crates/orbivisor-api/tests/ha_groups.rs::invalid_groups_are_rejected` `crates/orbivisor-types/src/placement.rs::group_fills_missing_fields_and_rejects_unknown` | 시험 |
| 그룹 이름은 리소스 이름 꼴이고 겹치지 않는다 | `crates/orbivisor-api/src/ha_groups.rs::create_ha_group` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` `crates/orbivisor-cluster/src/types.rs::NameTaken` | — | 코드 |
| 노드 목록은 있는 노드를 한 번씩, 0~1000의 우선순위로 담는다 | `crates/orbivisor-types/src/placement.rs::HaGroupSpec::validate` `crates/orbivisor-api/src/ha_groups.rs::check` `crates/orbivisor-api/src/cluster.rs::delete_node` | `crates/orbivisor-api/tests/ha_groups.rs::invalid_groups_are_rejected` `crates/orbivisor-types/src/placement.rs::validates_groups` | 시험 |
| 노드 목록과 노드 그룹 가운데 하나만 쓴다 | `crates/orbivisor-types/src/placement.rs::HaGroupSpec::validate` `crates/orbivisor-api/src/ha_groups.rs::check` | `crates/orbivisor-types/src/placement.rs::node_group_rules_and_ha_groups` | 시험 |
| 바꾸기는 그룹을 통째로 바꾼다 | `crates/orbivisor-api/src/ha_groups.rs::update_ha_group` `crates/orbivisor-api/src/resources.rs::UpdateRequest` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/ha_groups.rs::admins_manage_ha_groups_and_others_read` | 시험 |
| 모든 노드가 `ha-placement`를 알릴 때만 만들고 바꾼다 | `crates/orbivisor-api/src/ha_groups.rs::check` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::HA_PLACEMENT` | `crates/orbivisor-api/tests/ha_groups.rs::groups_wait_for_all_nodes` | 시험 |
| VM은 있는 그룹만 가리킨다 | `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/ha_groups.rs::groups_in_use_cannot_be_deleted` | 시험 |
| VM이 가리키는 그룹은 지울 수 없다 | `crates/orbivisor-api/src/ha_groups.rs::delete_ha_group` | `crates/orbivisor-api/tests/ha_groups.rs::groups_in_use_cannot_be_deleted` | 시험 |
| 우선순위가 큰 그룹 노드부터 고른다 | `crates/orbivisor-api/src/placement.rs::compare` `crates/orbivisor-api/src/placement.rs::score_with` `crates/orbivisor-api/src/scheduler.rs::schedule_with` `crates/orbivisor-api/src/ha.rs::pick_by` `crates/orbivisor-api/src/vms.rs::start_spec` | `crates/orbivisor-api/tests/ha.rs::recovers_to_the_highest_priority_node_of_the_group` `crates/orbivisor-api/src/placement.rs::order_is_priority_then_penalty_then_memory_then_id` `crates/orbivisord/tests/ha.rs::an_ha_vm_recovers_to_the_next_group_node_and_fails_back` | 시험 |
| `restricted` 그룹의 VM은 그룹 밖 노드에 놓지 않는다 | `crates/orbivisor-api/src/placement.rs::hard_violations` `crates/orbivisor-api/src/vms.rs::placement_rule` `crates/orbivisor-api/src/ha.rs::violations` | `crates/orbivisor-api/tests/ha.rs::a_restricted_group_waits_for_its_own_node` `crates/orbivisor-api/src/placement.rs::restricted_groups_keep_vms_on_their_nodes` | 시험 |
| 그룹은 HA가 활성인 VM에만 적용한다 | `crates/orbivisor-api/src/placement.rs::group` `crates/orbivisor-types/src/vm.rs::ha_active` | `crates/orbivisor-api/src/placement.rs::restricted_groups_keep_vms_on_their_nodes` | 시험 |
| 노드 그룹을 쓰는 그룹은 지금 멤버를 모두 우선순위 0으로 본다 | `crates/orbivisor-types/src/placement.rs::HaGroupSpec::priority` `crates/orbivisor-api/src/ha.rs::target` | `crates/orbivisor-api/tests/gpu_placement.rs::rules_ha_groups_and_vm_placement_use_node_groups` `crates/orbivisor-api/src/scheduler.rs::rules_and_ha_groups_use_node_group_members` `crates/orbivisor-types/src/placement.rs::node_group_members_decide_rule_nodes_and_ha_priority` | 시험 |
| 더 우선인 노드가 돌아오면 라이브 마이그레이션으로 되돌린다 | `crates/orbivisor-api/src/ha.rs::fail_back` `crates/orbivisor-api/src/ha.rs::target` `crates/orbivisor-api/src/ha.rs::observe` `crates/orbivisor-api/src/ha.rs::HaManagerConfig` `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/ha.rs::recoverable` `crates/orbivisor-api/src/placement.rs::hard_violations` | `crates/orbivisord/tests/ha.rs::an_ha_vm_recovers_to_the_next_group_node_and_fails_back` `crates/orbivisor-api/tests/ha.rs::fails_back_to_a_preferred_node_that_stayed_alive` | 시험 |
| `nofailback`인 그룹의 VM은 되돌리지 않는다 | `crates/orbivisor-api/src/ha.rs::target` | `crates/orbivisor-api/tests/ha.rs::does_not_fail_back_without_a_group_or_with_nofailback` | 시험 |
| 되돌아가기는 클러스터에서 한 번에 하나다 | `crates/orbivisor-api/src/ha.rs::fail_back` | `crates/orbivisor-api/tests/ha.rs::fails_back_to_a_preferred_node_that_stayed_alive` | 시험 |
| 막 옮겨 왔거나 다른 일이 걸린 VM은 되돌리지 않는다 | `crates/orbivisor-api/src/ha.rs::fail_back` `crates/orbivisor-api/src/ha.rs::relocated_recently` `crates/orbivisor-api/src/ha.rs::RELOCATE_WINDOW` | `crates/orbivisor-api/tests/ha.rs::a_relocated_vm_does_not_fail_back_within_the_window` `crates/orbivisor-api/tests/ha.rs::failback_skips_a_vm_being_restarted_elsewhere` | 시험 |
| 거절된 되돌아가기는 60초 뒤에 다시 하고 실패한 것은 다시 하지 않는다 | `crates/orbivisor-api/src/ha.rs::fail_back` `crates/orbivisor-api/src/ha.rs::FAILBACK_RETRY` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/ha.rs::a_refused_failback_is_not_retried_every_tick` `crates/orbivisor-api/src/ha.rs::a_refused_failback_waits_before_it_is_tried_again` | 시험 |
| 옮겨 떠난 노드로 되돌아가면 옮기기 한 번으로 센다 | `crates/orbivisor-api/src/ha.rs::count_failback` `crates/orbivisor-api/src/ha.rs::relocate_vm` `crates/orbivisor-api/src/ha_health.rs::count_relocation` | `crates/orbivisor-api/tests/ha.rs::failing_back_to_the_node_it_left_counts_as_a_relocation` `crates/orbivisor-api/tests/ha.rs::fails_back_to_a_preferred_node_that_stayed_alive` | 시험 |
| 라이브로 옮길 수 없는 VM은 이동 정책이 `restart`일 때만 되돌린다 | `crates/orbivisor-api/src/ha.rs::fail_back` `crates/orbivisor-api/src/scheduler.rs::gpu_policy` `crates/orbivisor-api/src/vms.rs::start_cold_move` | — | 코드 (실기 미확인) |
| CLI는 준 값만 바꿔 보낸다 | `crates/orbivisorctl/src/cli.rs::ha_group_set_spec` `crates/orbivisorctl/src/cli.rs::replace_spec` `crates/orbivisorctl/src/cli.rs::ha_group_row` | `crates/orbivisorctl/src/cli.rs::ha_group_create_and_set_send_the_spec` `crates/orbivisorctl/src/cli.rs::ha_group_set_replaces_the_node_list` `crates/orbivisorctl/src/cli.rs::group_nodes_take_an_optional_priority` | 시험 |
| 웹은 노드 차례를 우선순위로 저장한다 | `web/src/ha-groups/create/order.ts::ranked` `web/src/ha-groups/create/order.ts::addNode` `web/src/ha-groups/create/order.ts::removeNode` `web/src/ha-groups/create/order.ts::setEqual` `web/src/ha-groups/create/GroupCreate.tsx::groupSpec` `web/src/ha-groups/create/GroupCreate.tsx::groupFrom` `web/src/ha-groups/groups.ts::groupSpecOf` `web/src/ha-groups/groups.ts::checkGroupForm` | `web/src/ha-groups/HaGroupsPage.test.tsx` | 시험 |
| 웹 목록은 그룹의 노드와 쓰는 VM을 보이고 지우지 못하면 까닭을 보인다 | `web/src/ha-groups/HaGroupsPage.tsx::HaGroupsPage` `web/src/ha-groups/groups.ts::groupVms` `web/src/ha-groups/groups.ts::byPriority` | `web/src/ha-groups/HaGroupsPage.test.tsx` | 시험 |
| 선언형 적용은 그룹을 VM보다 먼저 만든다 | `crates/orbivisor-api/src/declarative/kinds/ha_group.rs::HaGroupAdapter` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/plan.rs::order` `terraform/internal/resources/kinds.go` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |

## 확인 메모

- **계보**: 계획 50(그룹 자원, `ha-placement`, 놓는 차례, 되돌아가기 — 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md`의 HA 그룹과
  실행 기록), 94(그룹의 `node_group` — `docs/superpowers/specs/2026-12-08-gpu-design.md` 8.3절과 13절). 계획 53이 놓는 차례에 부하 점수를 더했다.
  되돌아가기를 옮기기로 세는 때(Task를 만든 뒤)와 거절 뒤 60초는 계획 50의 실행 기록이 정한 것이다. 계획 문서는 통독하지 않고 HA 그룹을 다룬 곳만
  찾아 읽었다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` 되돌아가기 — 유지보수 노드와 로컬 디스크 VM은 거절되고 60초 뒤에 다시 본다고 적는다. 코드는 유지보수 중인 노드와 쓸 수 있는
    복제본이 없는 노드를 대상 고르기에서 미리 빼므로 거절이 아니고, 조건이 맞게 되면 60초를 기다리지 않는다. 거절 뒤 60초는 끝나지 않은 Task나 메모리
    부족처럼 마이그레이션 요청에서 걸리는 것에만 든다. macOS(HVF) 노드는 강제 차단의 기본이 `off`라 후보가 아니고, `process`로 켰을 때만 거절로
    걸린다. `fail_back`의 주석도 유지보수 노드와 `affinity` 상대를 거절의 예로 든다. `crates/orbivisor-api/src/ha.rs::target`,
    `crates/orbivisor-api/src/scheduler.rs::base_fits`
  - `PUT /ha-groups/{key}`의 API 설명 — 이미 놓인 VM은 옮기지 않는다고 적는다. 바꾸기 요청 자체는 옮기지 않지만, 바꾼 우선순위로 더 우선인 노드가
    생기면 리더의 되돌아가기가 도는 VM을 옮긴다. `crates/orbivisor-api/src/ha_groups.rs::update_ha_group`, `crates/orbivisor-api/src/ha.rs::fail_back`
  - `docs/guide/ha.md` 배치 규칙 문단 — HA 그룹의 `node_group`은 API·선언형·Terraform으로 둔다고 적는다. CLI의 `ha-group create`와 `ha-group set`도
    `--node-group`을 받는다(`docs/guide/gpu.md`의 노드 그룹 절은 CLI를 바르게 적었다). `crates/orbivisorctl/src/cli.rs::HaGroupCmd`
- **실기로 확인되지 않은 것**: GPU VM을 껐다 켜서 되돌리는 것(`docs/guide/gpu.md`의 한계 — 진짜 GPU로 시험하지 않았다)
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 가운데 코드로만 본 것):
  - "이중화 설정이 남은 VM"의 `paused` 상태. 시험은 `spec.ft`만 있는 VM을 두고 대기 시간을 3초로 줄여 첫 Task의 대상을 확인한다.
  - 클러스터에서 뺀 노드가 남아 있다
  - 노드 그룹만 쓴다의 저장, 둘 다 적었다와 올바르지 않은 노드 그룹 이름의 HTTP 상태와 메시지(시험은 타입의 오류 값과 직렬화만 단언한다)
  - 우선순위와 제한을 바꾼다의 레이블이 사라지는 것, 그사이 다른 사람이 바꿨다
  - VM이 가리키는 그룹은 지울 수 없다의 HA를 잠시 끈 VM, 지난 리비전으로 지운다
  - 노드가 이미 정해진 꺼진 VM, 멤버에서 빠졌다
  - 그룹 밖 노드를 정해 켠다, 이미 그룹 밖에서 돈다
  - 아직 30초가 지나지 않았다의 리더가 바뀐 때, 그룹 밖에서 돌던 VM, 복구할 노드가 있다, 복구 보류 중이다, 손으로 옮긴 VM, 함께 있어야 하는 VM이
    있다
  - 막 옮겨 왔거나 다른 일이 걸린 VM 가운데 마이그레이션 중·라이브 복원 중인 VM
  - VM에 다른 Task가 있다의 다른 VM을 바로 보는 것, 우선 노드의 메모리가 모자라다, 마이그레이션이 실패했다
  - 창이 지나 되돌아갔다의 10분이 지난 뒤, HA 상태 검사 때문에 떠난 노드로 되돌아가는 것
  - 차례를 건드리지 않는다의 노드 더하기, 목록의 VM 목록을 읽기 전
  - 보고 지운다의 `ha-group get`과 `ha-group delete` 출력
  - 없는 노드를 적은 문서의 `missing_reference`, Terraform(`terraform/internal/provider/acc_test.go`의 시험은 개발 클러스터가 있어야 돈다)
- **다루지 않는 것**:
  - VM의 HA 정책 값(`state`, `priority`, `max_restart`, `max_relocate`)과 재시작·옮기기 횟수, 한도에 닿은 VM을 끄는 것, 복구의 때·조건·까닭 남기기 —
    `ha-recovery`
  - `ha-placement` 기능, 배치 규칙과 벌점, `status.rule_violations` — `placement-rules`. 마이그레이션의 `force` — `live-migration`. 배치 규칙에 걸린 VM을 다른 노드에서
    켜기 — `vm-power`. VM 스펙의 `ha` 칸 고치기 — `vm-config`
  - 부하 점수 — `placement-scoring`. 되돌아가기를 기다리느라 쉬는 최적 배치, 그룹 우선순위가 낮은 노드로 옮기지 않는 것 — `optimal-placement`
  - 되돌아갈 노드의 오버커밋 한도 — `overcommit`. 검사가 실패한 노드를 빼는 것과 검사 때문에 옮긴 기록 — `ha-checks`. 비우기의 대상 고르기 — `node-maintenance`
  - 복구에서 복제본의 시점이 그룹 우선순위보다 먼저인 것과 복제본으로 되돌아가기 — `local-replication`
  - 노드 그룹의 멤버 셈, 쓰는 그룹이 있을 때의 409 `node_group_in_use`, 노드 그룹의 `ha_reserve` — `node-groups`. GPU 이동 정책 — `cold-move`
  - 그룹이 사라진 VM의 복제 — `templates-clones`. 펌웨어 사본을 둘 노드의 차례 — `vm-firmware`. 장애 미리보기의 그룹 — `ha-simulation`
  - 상태 백업을 되살린 뒤의 복구 보류 — `cluster-restore`. 다른 클러스터로 옮길 때 그룹을 빼는 것 — `fleet-incoming`. 노드가 정해진 VM을 켤 때 다른 노드를
    고르는 조건 — `vm-power`
  - 구독 — `watch-stream`. 선언형의 계획·적용 — `declarative-apply`, 내보내기 — `manifest-export`. AI 초안과 제안 — `ai-proposals`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(대장 `Q-378`): `node_group`을 쓰는 그룹을 기능 `gpu`를 모르는 노드가 있어도 저장한다. 지금 동작 — 만들기와 바꾸기가 `ha-placement`만 본다. 의심하는 까닭 —
    `gpu` 기능의 설명은 HA 그룹의 `node_group`도 모든 노드가 알릴 때만 받는다고 하고, 스펙이 모르는 칸을 거절하므로 옛 노드가 그 그룹의 기록을
    풀지 못한다. VM의 `placement.node_group`은 `gpu`를 확인한다. 배치 규칙의 저장도 같다(`crates/orbivisor-api/src/placement_rules.rs::with_rule`).
    `crates/orbivisor-api/src/ha_groups.rs::check`,
    `crates/orbivisor-types/src/node.rs::GPU`, `crates/orbivisor-api/src/vms.rs::prepare_with`
  - 결함 의심(대장 `Q-379`): `node_group`이 없는 노드 그룹이어도 저장한다. 지금 동작 — 이름의 꼴만 보므로 오타가 있으면 모든 노드가 그룹 밖이 되고, `restricted`면
    그 그룹의 VM을 놓을 곳이 없다. 의심하는 까닭 — 같은 그룹의 `nodes`, VM의 `placement.node_group`, GPU 풀의 `select.node_group`은 없는 이름을
    400으로 거절한다. 선언형 미리보기도 `nodes`만 보아 `missing_reference`를 내지 않고, 배치 규칙의 저장도 같다. `crates/orbivisor-api/src/ha_groups.rs::check`,
    `crates/orbivisor-api/src/declarative/kinds/ha_group.rs::precheck`, `crates/orbivisor-api/src/placement_rules.rs::with_rule`,
    `crates/orbivisor-api/src/gpu_api.rs::check`
  - 결함 의심: 웹이 `node_group`을 쓰는 그룹을 모른다. 지금 동작 — 목록의 노드 칸이 비고, 편집은 노드가 없다며 저장을 막으며, 노드를 골라 저장하면
    `node_group`이 말없이 빠진다. 비슷하게 만들기도 노드가 빈 채 열린다. 의심하는 까닭 — CLI는 `group:<이름>`으로 보이고 `set`이 `node_group`을 지킨다. 안내서는 API·선언형·Terraform으로 둔다고만
    하고 웹에서 고치면 사라진다고 알리지 않는다. `web/src/ha-groups/groups.ts::groupFormOf`, `web/src/ha-groups/groups.ts::groupSpecOf`,
    `web/src/ha-groups/HaGroupsPage.tsx::HaGroupsPage`
  - 결함 의심: 가장 우선인 노드가 계속 거절하면 그다음으로 우선인 노드로도 되돌리지 않는다. 지금 동작 — 대상 고르기는 노드 하나만 내고, 요청이 거절되면
    60초 뒤에 같은 노드를 다시 고른다. 그룹이 `high` 5, `mid` 3, `low` 1이고 오버커밋 한도가 없으며 VM이 `low`에서 돌 때, `high`의 메모리가 모자라면
    `mid`에 자리가 있어도 `low`에 남는다. 의심하는 까닭 — 최적 배치가 되돌아가기를 기다릴지 볼 때는 남은 메모리를 노드마다 보므로 `mid`로 되돌아갈
    것으로 보고 기다린다. 설계는 거절된 VM을 60초 뒤에 다시 본다고만 적고 다음 노드는 말하지 않는다. `crates/orbivisor-api/src/ha.rs::target`,
    `crates/orbivisor-api/src/ha.rs::fail_back`, `crates/orbivisor-api/src/vms.rs::check_migration`, `crates/orbivisor-api/src/balance.rs::awaits_failback`
  - 결함 의심: 실패한 되돌아가기도 옮기기 한 번으로 남는다. 지금 동작 — 떠난 노드로 되돌리는 Task가 실패해 VM이 제자리에 남아도 더한 시각을 빼거나
    `relocated_from`을 되살리지 않는다. `max_relocate`가 1이면 그 뒤 10분 안에 지금 노드에서 거듭 크래시할 때 창 안에서 옮긴 적이 없어도 꺼진다.
    의심하는 까닭 — `relocations`의 설명은 다른 노드로 옮긴 때다. Task를 만든 뒤 세는 것은 설계가 정했고 HA 상태 검사의 옮기기도 같은 때 세지만,
    실패한 때를 말한 곳은 찾지 못했다. `crates/orbivisor-api/src/ha.rs::fail_back`, `crates/orbivisor-api/src/ha.rs::count_failback`,
    `crates/orbivisor-api/src/ha.rs::relocate_vm`
  - 결함 의심(대장 `Q-390`, 주인은 `placement-rules`): 웹의 배치 예상이 `node_group`을 쓰는 `restricted` 그룹을 몰라 모든 노드가 `ha-group:<그룹>`을 어기는 것으로 보인다.
    `web/src/placement/hard.ts::hardViolations`
  - 의문: 되돌아가기가 보호 준비 중인 VM(`status.ha.protect_pending`)을 거르지 않는다. 표의 설명은 그동안 리더가 VM을 HA가 아닌 것처럼 다룬다고 하고 복구는
    이 표를 보지만, 되돌아가기는 `ha_active`만 본다. 해가 있는지는 정하지 못했다. `crates/orbivisor-api/src/ha.rs::fail_back`,
    `crates/orbivisor-api/src/ha.rs::protected`
