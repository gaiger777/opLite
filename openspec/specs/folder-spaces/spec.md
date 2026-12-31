# folder-spaces

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 83, 102, 194, 195 · 안내서 `docs/guide/folders.md#종류-폴더를-공간으로업그레이드`

## Purpose

공간(`workspace`)은 VM·네트워크·스토리지·호스트 자원을 함께 담는 폴더이고, 종류 폴더(`vm`·`network`·`storage`·`host`)는 한 종류의 자원만
담는 옛 폴더다. 이 스펙은 폴더 하나의 종류를 손으로 바꾸는 규칙과, 모든 노드가 새 판이 된 뒤 리더가 남은 종류 폴더를 공간으로 바꾸거나 같은
이름의 공간에 합치는 규칙을 적는다. 팀에 자원을 맡기는 관리자가 업그레이드 뒤에도 담긴 것과 권한을 그대로 쓰게 하려는 것이다.

## Requirements

### Requirement: 모든 노드가 공간을 알 때만 공간을 만들고 종류를 바꾼다

API는 `folder-workspaces`를 알리지 않은 노드가 하나라도 있으면 공간 만들기와 폴더의 종류 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 공간 만들기

- **GIVEN** `folder-workspaces`를 알리지 않은 노드가 남아 있다
- **WHEN** `{"name": "w", "kind": "workspace"}`로 `POST /folders`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 같은 때 `{"name": "teamB", "kind": "vm"}`은 201이다

#### Scenario: 종류 바꾸기

- **GIVEN** 같은 클러스터에 VM 폴더 `teamA`가 있다
- **WHEN** 그 폴더에 `{"kind": "workspace"}`로 `PATCH /folders/{id}`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 호스트 폴더를 바꾼다

- **GIVEN** 모든 노드가 `folder-workspaces`를 알리지만 `folder-hosts`를 알리지 않은 노드가 있다
- **WHEN** 호스트 폴더를 공간으로, 또는 공간을 호스트 폴더로 바꾼다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 종류 바꾸기의 한쪽은 공간이다

API는 종류 폴더를 다른 종류의 종류 폴더로 바꾸는 `PATCH /folders/{id}`를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: VM 폴더를 네트워크 폴더로

- **GIVEN** 종류 폴더를 아직 쓰는(`spaces-only`를 모르는 노드가 있는) 클러스터의 VM 폴더 `teamA`다
- **WHEN** `{"kind": "network"}`로 바꾼다
- **THEN** 400이고 메시지는 `a vm folder can only be converted to a workspace`다

### Requirement: 부모가 맨 위나 공간일 때만 공간으로 바꾼다

API는 바꾼 뒤의 부모가 종류 폴더이면 공간으로 바꾸기를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: VM 폴더 아래의 VM 폴더

- **GIVEN** 맨 위의 VM 폴더 `teamA` 아래에 VM 폴더 `prod`가 있다
- **WHEN** `prod`를 `{"kind": "workspace"}`로 바꾼다
- **THEN** 400이다
- **AND** `teamA`를 먼저 공간으로 바꾸면 그다음 `prod`도 바꿀 수 있다

#### Scenario: 옮기면서 바꾼다

- **GIVEN** 공간 `ws` 아래에 VM 폴더 `teamB`가 있다
- **WHEN** 관리자가 `{"kind": "workspace", "parent": null}`로 바꾼다
- **THEN** 200이고 `spec.kind`는 `workspace`, `spec.parent`는 없다(새 부모인 맨 위로 판단한다)

### Requirement: 공간으로 바꿔도 담긴 것과 권한은 그대로다

API는 종류 폴더를 공간으로 바꿀 때 폴더의 id·담긴 자원·하위 폴더·할당량·폴더에 건 grant를 그대로 두어야 한다(SHALL).

#### Scenario: grant가 있는 VM 폴더

- **GIVEN** VM 폴더 `teamA`의 하위 폴더 `prod`에 VM `web`이 있고, 그룹이 `teamA`에 `viewer` grant를 가졌다
- **WHEN** 관리자가 `teamA`를 `{"kind": "workspace"}`로 바꾼다
- **THEN** 200이고 `spec.kind`는 `workspace`다
- **AND** 그 그룹의 사용자는 `GET /vms/web`에 계속 200을 받는다

#### Scenario: 바꾼 뒤에 넣은 네트워크

- **GIVEN** 앞 시나리오대로 바꾼 공간 `teamA`다
- **WHEN** 관리자가 네트워크 `lan`을 `teamA`에 만든다
- **THEN** 201이고, `teamA`에 grant를 가진 사용자는 `GET /networks/lan`에 200을 받는다

#### Scenario: 할당량이 있는 폴더

- **WHEN** 할당량 `{"vcpus": 8}`이 있는 VM 폴더를 공간으로 바꾼다
- **THEN** `spec.quota`는 `{"vcpus": 8}` 그대로다

#### Scenario: 폴더 id를 가리키던 설정

- **GIVEN** API 토큰의 범위, GPU 풀의 `allowed_folders`, 흐름 관측의 폴더 범위가 VM 폴더 `teamA`의 id를 가리킨다
- **WHEN** `teamA`를 공간으로 바꾼다
- **THEN** id가 같으므로 셋 다 고치지 않아도 `teamA`와 그 안의 VM을 그대로 가리킨다
- **AND** 그 토큰은 주인의 권한과 토큰의 권한 목록 안에서 나중에 `teamA`에 넣은 네트워크에도 닿는다

### Requirement: 담긴 것을 모두 받는 종류로만 되돌린다

API는 공간을 종류 폴더로 바꿀 때 바로 담긴 자원이나 자식 폴더 가운데 새 종류가 받지 못하는 것이 있으면 409 `folder_not_empty`로 거절해야 한다(SHALL).

#### Scenario: 네트워크가 든 공간

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터의 공간 `teamA`에 VM 폴더 `prod`와 네트워크 `lan`이 들어 있다
- **WHEN** `teamA`를 `{"kind": "vm"}`으로 바꾼다
- **THEN** 409 `folder_not_empty`다
- **AND** `lan`을 맨 위로 옮긴 뒤 다시 부르면 200이다

#### Scenario: 하위에 공간이 있다

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터에서 VM만 담은 공간의 자식 폴더 하나가 공간이다
- **WHEN** 부모 공간을 VM 폴더로 바꾼다
- **THEN** 409 `folder_not_empty`다(자식을 먼저 VM 폴더로 바꾸면 된다)

#### Scenario: 새 종류에 없는 상한이 있다

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터의 빈 공간에 할당량 `{"routers": 2}`가 있다
- **WHEN** `{"kind": "vm"}`으로 바꾼다
- **THEN** 400이고 메시지는 `quota routers cannot be set on a vm folder`다

### Requirement: 공간으로 바꾸려면 폴더와 부모 양쪽의 권한이 있어야 한다

API는 종류 바꾸기에 그 폴더의 `inventory.folder`를 요구하고, 공간으로 바꿀 때는 바꾼 뒤의 부모(맨 위면 루트)의 `inventory.folder`도 요구해야 한다(SHALL).

#### Scenario: 폴더만 다스리는 위임자

- **GIVEN** 사용자가 맨 위의 VM 폴더 `teamA`에만 `admin` grant를 가졌다
- **WHEN** `teamA`를 공간으로 바꾼다
- **THEN** 403이다
- **AND** 같은 사용자의 이름 바꾸기 `{"name": "teamA2"}`는 200이다

#### Scenario: 부모를 볼 수 없는 위임자

- **GIVEN** 사용자가 공간 `ws` 안의 VM 폴더 `teamB`에만 `admin` grant를 가져 `ws`를 볼 수 없다
- **WHEN** `teamB`를 공간으로 바꾼다
- **THEN** 404이고 메시지는 `folder <ws의 id> not found`다

#### Scenario: 부모 공간을 다스리는 위임자

- **GIVEN** 사용자가 공간 `ws`에 `admin` grant를 가졌고 그 아래에 VM 폴더 `teamB`가 있다
- **WHEN** `teamB`를 공간으로 바꾼다
- **THEN** 200이다

#### Scenario: 맨 위로 옮기면서 바꾼다

- **GIVEN** 앞 시나리오의 사용자가 루트에서는 `inventory.move`만 가졌다
- **WHEN** `teamB`를 `{"kind": "workspace", "parent": null}`로 바꾼다
- **THEN** 옛 부모 `ws`가 아니라 새 부모인 루트를 보므로 403이다
- **AND** 루트의 `inventory.folder`를 더 받으면 200이다

#### Scenario: 종류 폴더로 되돌린다

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터에서 사용자가 공간 `teamA`의 `inventory.folder`만 가졌다
- **WHEN** VM만 담은 `teamA`를 `{"kind": "vm"}`으로 바꾼다
- **THEN** 부모의 권한은 보지 않으므로 200이다

### Requirement: 맨 위에서는 다른 부류의 폴더와 같은 이름으로 바꾸지 못한다

API는 바꾼 뒤 맨 위에 있을 폴더와 이름이 같은(대소문자 무시) 폴더가 맨 위에 있고 둘 가운데 하나만 공간이 되면 409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 같은 이름의 네트워크 폴더가 있다

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터의 맨 위에 VM 폴더 `c`와 네트워크 폴더 `c`가 있다
- **WHEN** VM 폴더 `c`를 공간으로 바꾼다
- **THEN** 409 `name_taken`이다

### Requirement: 손으로 바꾼 종류는 경로와 새 종류로 감사에 남는다

API는 종류를 바꾼 요청의 감사 설명에 `folder convert <경로> -> <새 종류>`를 적어야 한다(SHALL).

#### Scenario: 바꾸고 되돌린다

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터다
- **WHEN** VM 폴더 `teamA`를 공간으로 바꾸고 다시 VM 폴더로 되돌린다
- **THEN** 감사 설명은 차례로 `folder convert /teamA -> workspace`, `folder convert /teamA -> vm`이다

#### Scenario: 이름도 함께 바꾼다

- **WHEN** `{"kind": "workspace", "name": "teamB"}`로 `teamA`를 바꾼다
- **THEN** 감사 설명은 `folder convert /teamB -> workspace; folder rename "teamB" /teamB`다

#### Scenario: 이미 공간이다

- **GIVEN** 사용자가 공간 `teamA`를 볼 수만 있다
- **WHEN** `teamA`에 `{"kind": "workspace"}`로 `PATCH /folders/{id}`를 부른다
- **THEN** `inventory.folder`를 보지 않고 200으로 지금 폴더를 주며, 폴더를 쓰지 않아 revision이 그대로다
- **AND** `folder convert` 감사 설명은 남지 않는다

### Requirement: 모두 새 판이면 종류 폴더 만들기는 공간을 만든다

API는 모든 노드가 `spaces-only`를 알리면 `kind`가 `vm`·`network`·`storage`·`host`인 `POST /folders`를 공간 만들기로 받고 응답에 `Deprecation: true` 머리를 달아야 한다(SHALL).

#### Scenario: VM 폴더를 만든다

- **GIVEN** 모든 노드가 `spaces-only`를 알린다
- **WHEN** `{"name": "teamC", "kind": "vm"}`으로 `POST /folders`를 부른다
- **THEN** 201이고 `spec.kind`는 `workspace`다
- **AND** 응답 머리에 `Deprecation: true`가 있다

#### Scenario: 처음부터 공간을 만든다

- **GIVEN** 같은 클러스터다
- **WHEN** `{"name": "teamD", "kind": "workspace"}`로 만든다
- **THEN** 201이고 `Deprecation` 머리는 없다

#### Scenario: 옛 노드가 남았다

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있다
- **WHEN** `{"name": "vm-mixed", "kind": "vm"}`으로 만든다
- **THEN** 201이고 `spec.kind`는 `vm`이며 `Deprecation` 머리는 없다

#### Scenario: 이름이 같은 두 종류 폴더

- **GIVEN** 모든 노드가 `spaces-only`를 알린다
- **WHEN** 맨 위에 `{"name": "teamE", "kind": "vm"}`을 만든 뒤 `{"name": "teamE", "kind": "network"}`를 만든다
- **THEN** 둘 다 공간이라 첫째는 201, 둘째는 409 `name_taken`이다(옛 노드가 남은 동안은 트리가 달라 둘 다 201이다)

### Requirement: 모두 새 판이면 공간을 종류 폴더로 되돌리지 못한다

API는 모든 노드가 `spaces-only`를 알리면 폴더를 `vm`·`network`·`storage`·`host`로 바꾸는 `PATCH /folders/{id}`를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 네트워크 폴더로 되돌린다

- **GIVEN** 모든 노드가 `spaces-only`를 알린다
- **WHEN** 공간 `teamA`를 `{"kind": "network"}`로 바꾼다
- **THEN** 400이고 메시지는 `network folders are no longer used; every folder is a workspace`다

### Requirement: 모두 새 판이면 리더가 남은 종류 폴더를 공간으로 바꾼다

리더는 위트니스를 포함한 모든 노드가 `spaces-only`를 알리면 정리 주기(기본 10초)마다 남은 종류 폴더를 공간으로 바꾸고, 알리지 않은 노드가 있으면 아무 폴더도 바꾸지 않아야 한다(SHALL).

#### Scenario: 업그레이드를 마쳤다

- **GIVEN** 맨 위에 VM·네트워크 폴더가 있고 공간 `lab` 아래에 스토리지 폴더 `pools`가 있다
- **WHEN** 모든 노드가 `spaces-only`를 알린다
- **THEN** 사용자가 부르지 않아도 `GET /folders`의 모든 폴더가 `workspace`가 된다
- **AND** `/lab/pools`는 이름과 부모를 지킨 하위 공간이 된다

#### Scenario: 옛 노드가 남았다

- **GIVEN** 노드 셋 가운데 하나가 `spaces-only`를 알리지 않는다
- **WHEN** 정리 주기가 돈다
- **THEN** 종류 폴더는 그대로 남는다

#### Scenario: 바꿀 것이 없다

- **GIVEN** 모든 폴더가 이미 공간이다
- **WHEN** 정리 주기가 돈다
- **THEN** 폴더를 쓰지 않고 감사 기록도 남기지 않는다

#### Scenario: 바꾼 뒤에 생긴 종류 폴더

- **GIVEN** 모든 폴더가 공간인 클러스터에서 DR 시험 실행이 폴더 `/dr-test/plan-a`를 종류 `vm`으로 저장소에 만들었다
- **WHEN** 정리 주기가 돈다
- **THEN** `/dr-test`와 `/dr-test/plan-a`를 차례로 공간으로 바꾸고 `folder.convert` 감사 기록을 남긴다

#### Scenario: 복구 보류 중

- **GIVEN** 상태 백업에서 되살린 클러스터가 복구 보류 중이고, 되살린 노드 기록이 모두 `spaces-only`를 담고 있다
- **WHEN** 정리 주기가 돈다
- **THEN** 보류가 풀리기를 기다리지 않고 남은 종류 폴더를 공간으로 바꾼다

### Requirement: 위에서부터 정해진 차례로 바꾼다

리더는 부모가 없거나 공간인 종류 폴더만 골라 얕은 것부터, 깊이가 같으면 이름(대소문자 무시)순으로, 이름도 같으면 VM·네트워크·스토리지·호스트 차례로 바꾸어야 한다(SHALL).

#### Scenario: 겹쳐 든 종류 폴더

- **GIVEN** 공간 `team` 아래에 VM 폴더 `legacy`, 그 아래에 VM 폴더 `old`가 있다
- **WHEN** 리더가 바꾼다
- **THEN** `legacy`를 먼저, `old`를 다음에 바꾸고 둘 다 이름을 지킨다

#### Scenario: 맨 위에 같은 이름의 VM 폴더와 네트워크 폴더

- **GIVEN** 맨 위에 VM 폴더 `teamA`와 네트워크 폴더 `TeamA`가 있다
- **WHEN** 리더가 바꾼다
- **THEN** VM 폴더가 먼저 공간 `teamA`가 되고(id도 그대로다), 네트워크 폴더는 그 공간에 합칠지 따로 둘지를 정한다

### Requirement: 멈춘 바꾸기는 지금 상태에서 이어 간다

리더는 걸음마다 폴더·grant·담긴 자원을 다시 읽어 다음 걸음을 정하고, 한 주기에 200걸음까지만 한 뒤 나머지를 다음 주기로 넘겨야 한다(SHALL).

#### Scenario: 합치는 도중 리더가 바뀌었다

- **GIVEN** 네트워크 폴더 `teamA`를 공간 `teamA`에 합치면서 담긴 것을 다 옮기고 grant 둘 가운데 하나만 지운 채 리더가 바뀌었다
- **WHEN** 새 리더의 정리 주기가 돈다
- **THEN** 남은 grant가 공간의 것에 들므로 마저 지우고 빈 폴더도 지운다

#### Scenario: 걸음이 200개를 넘는다

- **GIVEN** 공간으로 바꿀 종류 폴더가 250개이고 서로 이름이 겹치지 않는다
- **WHEN** 정리 주기가 한 번 돈다
- **THEN** 200개를 바꾸고 나머지 50개는 다음 주기에 바꾼다

#### Scenario: 그사이 폴더가 바뀌었다

- **WHEN** 읽은 뒤 쓰기 전에 다른 요청이 같은 폴더를 바꾸어 revision이 맞지 않는다
- **THEN** 리더는 상태를 다시 읽고 다음 걸음을 다시 정한다

#### Scenario: 바꾸는 쓰기가 실패했다

- **WHEN** 종류를 바꾸는 쓰기가 revision 어긋남이 아닌 까닭으로 거절되거나, 어느 걸음이든 쓰기가 정족수를 잃어 실패한다
- **THEN** 리더는 그 주기를 멈추고 다음 주기에 같은 상태에서 다시 시도한다
- **AND** 이 실패 때문에 폴더를 따로 두지는 않는다

### Requirement: grant 묶음이 같을 때만 같은 이름의 공간에 합친다

리더는 맨 위의 종류 폴더와 이름이 같은(대소문자 무시) 공간이 맨 위에 있을 때, 두 폴더에 건 grant의 (주체, 역할, 아래로 내려감) 묶음이 같거나 종류 폴더가 비었고 그 grant가 모두 공간에도 있을 때만 합쳐야 한다(SHALL).

#### Scenario: 같은 grant

- **GIVEN** VM 폴더였던 공간 `teamA`와 네트워크 폴더 `TeamA`에 같은 그룹의 `operator` grant가 하나씩 있다
- **WHEN** 리더가 `TeamA`를 바꾼다
- **THEN** `TeamA`는 없어지고 담긴 네트워크는 공간 `teamA`에 든다

#### Scenario: 다른 grant

- **GIVEN** 공간 `teamB`에는 그룹 `viewers`의 `viewer`, 네트워크 폴더 `teamB`에는 그룹 `ops`의 `operator` grant가 있다
- **WHEN** 리더가 네트워크 폴더 `teamB`를 바꾼다
- **THEN** 합치지 않으므로 `ops`는 공간 `teamB`의 VM에 닿지 않고, 두 폴더의 grant는 그대로다

#### Scenario: 빈 폴더

- **GIVEN** 공간 `teamA`에 grant가 있고, 자원도 하위 폴더도 grant도 없는 스토리지 폴더 `teamA`가 있다
- **WHEN** 리더가 바꾼다
- **THEN** 스토리지 폴더는 공간에 합쳐져 없어진다

### Requirement: 공간에 다른 상한이 있으면 합치지 않는다

리더는 종류 폴더의 종류가 받는 할당량 차원 가운데 하나라도 같은 이름의 공간에 다른 상한이 있으면(종류 폴더에 상한이 없는 것도 다른 것이다) 합치지 않아야 한다(SHALL).

#### Scenario: 공간에만 VM 상한이 있다

- **GIVEN** 공간 `teamA`의 할당량은 `{"vms": 5}`이고 VM 폴더 `teamA`에는 할당량이 없다
- **WHEN** 리더가 VM 폴더를 바꾼다
- **THEN** 합치지 않고 공간 `teamA (VM)`으로 따로 둔다

#### Scenario: 종류가 받지 않는 차원의 상한

- **GIVEN** 공간 `teamA`의 할당량은 `{"vcpus": 8}`이고 네트워크 폴더 `teamA`의 할당량은 `{"routers": 2}`다
- **WHEN** 리더가 네트워크 폴더를 바꾼다
- **THEN** 네트워크 차원만 견주므로 할당량 때문에 합치기를 막지 않는다

#### Scenario: GPU 상한이 다르다

- **GIVEN** 공간 `teamA`의 `gpus`는 `{"a100": 2}`이고 VM 폴더 `teamA`의 `gpus`는 `{"a100": 4}`다
- **WHEN** 리더가 VM 폴더를 바꾼다
- **THEN** 합치지 않고 공간 `teamA (VM)`으로 따로 둔다

### Requirement: 합치면 한 공간에 모든 것이 모인다

리더는 합칠 때 종류 폴더의 할당량 차원을 공간에 더하고 하위 폴더와 담긴 자원을 공간으로 옮긴 다음, 종류 폴더의 grant와 빈 종류 폴더를 지워야 한다(SHALL).

#### Scenario: VM 폴더와 네트워크 폴더

- **GIVEN** grant가 같은 VM 폴더 `teamA`(할당량 `{"vcpus": 8}`, VM `a-web`)와 네트워크 폴더 `TeamA`(할당량 `{"routers": 2}`, 네트워크 `a-lan`)가 있다
- **WHEN** 리더가 둘을 바꾼다
- **THEN** 공간 `teamA` 하나가 남고 `spec.quota`는 `{"vcpus": 8, "routers": 2}`다
- **AND** `a-web`과 `a-lan`의 `spec.folder`는 모두 그 공간의 id다
- **AND** 그 공간의 `operator` grant는 하나뿐이다

#### Scenario: 스토리지 폴더에 공유 폴더가 있다

- **WHEN** 리더가 스토리지 폴더 `teamA`를 같은 이름의 공간으로 합치고 그 안의 `shared-folder` 객체 `docs`를 옮긴다
- **THEN** 읽은 리비전으로 `spec.folder`만 새 공간 id로 바꾼다. `docs`의 id와 레이블, 풀, 크기 제한은 그대로다

#### Scenario: 스토리지 폴더에 버킷이 있다

- **WHEN** 같은 이름의 공간과 스토리지 폴더를 합치는 조건을 충족하고 그 폴더 안에 버킷 `logs`가 있다
- **THEN** 리더가 `s3-bucket`도 이동 대상으로 읽고 읽은 리비전으로 `spec.folder`를 대상 공간 id로 바꾼다. 버킷 id·레이블·크기 제한·접근 키 설정은 유지한다

#### Scenario: 하위 폴더의 grant

- **GIVEN** 합치는 네트워크 폴더의 하위 폴더 `prod`에 따로 건 grant가 있다
- **WHEN** 리더가 합친다
- **THEN** `prod`는 공간 아래로 옮겨지고 그 grant는 그대로 남는다

#### Scenario: 전용 노드 그룹이 든 호스트 폴더

- **GIVEN** VM이 든 공간 `teamA`와 grant가 같은 호스트 폴더 `teamA`가 있고, 호스트 폴더에 노드와 노드 그룹 `a-hosts`(`reserve`는 `for: folder`, `mode: hard`)가 들었다
- **WHEN** 리더가 합친다
- **THEN** 노드와 `a-hosts`의 `spec.folder`는 공간 `teamA`의 id가 된다
- **AND** `a-hosts`의 노드에는 공간 `teamA`와 그 하위의 VM이 놓일 수 있다(호스트 폴더에는 VM이 들지 못해 합치기 전에는 어느 VM도 놓이지 못했다)

### Requirement: 합칠 공간에 같은 이름의 하위 폴더가 있으면 옮겨 오는 쪽 이름을 바꾼다

리더는 합칠 공간에 이름이 같은(대소문자 무시) 하위 폴더가 있으면 옮겨 오는 하위 폴더의 이름 뒤에 종류를 붙인 뒤 옮겨야 한다(SHALL).

#### Scenario: 양쪽에 prod가 있다

- **GIVEN** VM 폴더 `teamA`와 네트워크 폴더 `TeamA`에 하위 폴더 `prod`가 하나씩 있다
- **WHEN** 리더가 두 폴더를 한 공간으로 합친다
- **THEN** 하위 공간은 `/teamA/prod`와 `/teamA/prod (네트워크)`다

### Requirement: 합치지 않는 폴더는 이름에 종류를 붙여 따로 둔다

리더는 같은 이름의 공간에 합치지 않는 종류 폴더를, 이름 뒤에 ` (VM)`·` (네트워크)`·` (스토리지)`·` (호스트)`를 붙이고 맨 위의 다른 공간과 이름이 겹치면 번호를 더해 64자를 넘지 않게 한 이름의 공간으로 바꾸어야 한다(SHALL).

#### Scenario: grant가 다르다

- **GIVEN** 공간 `teamB`와 grant가 다른 네트워크 폴더 `teamB`가 있다
- **WHEN** 리더가 바꾼다
- **THEN** 네트워크 폴더는 맨 위의 공간 `teamB (네트워크)`가 되고 담긴 네트워크는 그 안에 남는다

#### Scenario: 붙인 이름도 있다

- **GIVEN** 맨 위에 공간 `teamA`와 `teamA (네트워크)`가 이미 있고, grant가 다른 네트워크 폴더 `teamA`가 있다
- **WHEN** 리더가 바꾼다
- **THEN** 새 이름은 `teamA (네트워크 2)`다

#### Scenario: 이름이 64자다

- **GIVEN** 따로 둘 스토리지 폴더의 이름이 64자다
- **WHEN** 리더가 바꾼다
- **THEN** 앞을 잘라 ` (스토리지)`로 끝나고 64자를 넘지 않는 이름을 쓴다(자른 자리의 공백은 없앤다)

### Requirement: 합치는 쓰기가 거절되면 그 폴더는 따로 둔다

리더는 합치는 걸음의 쓰기가 revision 어긋남이 아닌 까닭으로 거절되면 그 종류 폴더를 합치지 않고 종류를 붙인 이름의 공간으로 바꾸어야 한다(SHALL).

#### Scenario: 상한보다 많이 쓰던 네트워크 폴더

- **GIVEN** 상한이 없는 공간 `teamA`와 grant가 같은 네트워크 폴더 `teamA`가 있고, 네트워크 폴더는 할당량이 `{"routers": 2}`인데 라우터가 3개다
- **WHEN** 리더가 합치다가 셋째 라우터를 공간으로 옮기는 쓰기가 할당량을 넘어 거절된다
- **THEN** 리더는 같은 걸음을 되풀이하지 않고 네트워크 폴더를 공간 `teamA (네트워크)`로 바꾼다

### Requirement: 리더가 바꾼 것은 걸음마다 감사에 남는다

리더는 바꾸기와 합치기의 걸음마다 동작 `folder.convert`의 감사 기록을 한 줄 남기고, 폴더를 바꾸거나 합친 주기의 끝에 개수를 담은 요약 한 줄을 더 남겨야 한다(SHALL).

#### Scenario: 합친 폴더

- **WHEN** 네트워크 폴더 `/TeamA`를 공간 `/teamA`에 합친다
- **THEN** 마지막 걸음의 설명은 `folder merge /TeamA (network) into workspace /teamA`다

#### Scenario: 요약

- **WHEN** 한 주기에 종류 폴더 하나를 이름 그대로 공간으로 바꾸었다
- **THEN** 끝에 `kind folders to workspaces: 1 converted, 0 merged, 0 kept apart`가 남는다

#### Scenario: 사용자가 없는 기록

- **WHEN** 리더가 남긴 `folder.convert` 줄을 읽는다
- **THEN** 사용자 칸은 비어 있고 대상은 종류 `folders`와 바꾼 폴더의 id다(요약 줄의 id는 빈 문자열이다)

### Requirement: CLI는 폴더 하나를 공간으로 바꾼다

CLI의 `folder convert <FOLDER>`는 폴더를 id로 풀어 `--to`(기본 `workspace`)의 종류를 담은 `PATCH /folders/{id}`를 보내야 한다(SHALL).

#### Scenario: 기본 종류

- **WHEN** `orbivisorctl folder convert /teamA`를 부른다
- **THEN** 본문 `{"kind": "workspace"}`를 보내고 `folder /teamA is now a workspace folder`를 출력한다

#### Scenario: 네트워크 폴더

- **WHEN** 네트워크 폴더 `lan-a`를 바꾼다
- **THEN** 접두사가 없는 경로는 VM 트리와 공간에서만 찾으므로 `network:/lan-a`나 폴더 id로 적는다

#### Scenario: 되돌리기

- **GIVEN** 모든 노드가 `spaces-only`를 알린다
- **WHEN** `folder convert workspace:/team-a --to vm`을 부른다
- **THEN** 서버의 400으로 실패한다

#### Scenario: JSON 출력과 맨 위

- **WHEN** `--output json`으로 `folder convert /teamA`를 부른다
- **THEN** 글 대신 바뀐 폴더를 JSON으로 출력한다
- **AND** 폴더 자리에 `/`를 주면 `/ is the root of the tree, not a folder`로 실패하고 `PATCH`를 보내지 않는다

### Requirement: 웹은 맨 위나 공간 안에 보이는 종류 폴더에만 바꾸기를 보인다

웹 `/inventory`는 그 폴더의 `inventory.folder`가 있고 맨 위나 공간 안에 보이는 종류 폴더에만(부모를 볼 수 없는 폴더는 맨 위에 보인다) "공간으로 바꾸기"를 보이고, 확인하면 `{"kind": "workspace"}`를 보내야 한다(SHALL).

#### Scenario: 맨 위의 VM 폴더

- **GIVEN** 관리자가 맨 위의 종류 폴더 `infra`를 골랐다
- **WHEN** 더 보기 메뉴에서 "공간으로 바꾸기"를 고르고 대화상자에서 확인한다
- **THEN** 그 폴더의 `PATCH /folders/{id}`에 `{"kind": "workspace"}`를 보낸다

#### Scenario: 공간과 겹쳐 든 종류 폴더

- **WHEN** 관리자가 공간이나, 부모가 VM 폴더인 VM 폴더를 고른다
- **THEN** 메뉴에 바꾸기가 없다(공간을 종류 폴더로 되돌리는 동작은 웹에 없다)

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 공간을 알 때만 공간을 만들고 종류를 바꾼다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FOLDER_WORKSPACES` | `crates/orbivisor-api/tests/workspaces.rs::workspace_writes_wait_for_every_node` | 시험 |
| 종류 바꾸기의 한쪽은 공간이다 | `crates/orbivisor-api/src/folders.rs::patch_folder` | `crates/orbivisor-api/tests/workspaces.rs::converting_folders` | 시험 |
| 부모가 맨 위나 공간일 때만 공간으로 바꾼다 | `crates/orbivisor-api/src/folders.rs::check_parent_kind` `crates/orbivisor-types/src/folder.rs::accepts` `crates/orbivisor-cluster/src/folders.rs::check_folder_write` | `crates/orbivisor-api/tests/workspaces.rs::converting_folders` `crates/orbivisor-api/tests/workspaces.rs::converting_while_moving_checks_the_new_parent` `crates/orbivisor-cluster/src/folders.rs::converting_between_kind_folders_and_workspaces` | 시험 |
| 공간으로 바꿔도 담긴 것과 권한은 그대로다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-cluster/src/folders.rs::holds_all` `crates/orbivisor-types/src/authz_eval.rs::reaches` | `crates/orbivisor-api/tests/workspaces.rs::converting_folders` | 시험 |
| 담긴 것을 모두 받는 종류로만 되돌린다 | `crates/orbivisor-cluster/src/folders.rs::holds_all` `crates/orbivisor-cluster/src/folders.rs::check_folder_write` `crates/orbivisor-types/src/folder.rs::validate` | `crates/orbivisor-api/tests/workspaces.rs::converting_folders` `crates/orbivisor-cluster/src/folders.rs::converting_between_kind_folders_and_workspaces` | 시험 |
| 공간으로 바꾸려면 폴더와 부모 양쪽의 권한이 있어야 한다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::require_at` `crates/orbivisor-api/src/folders.rs::parent_target` `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/workspaces.rs::converting_to_a_workspace_needs_the_parent` `crates/orbivisor-api/tests/workspaces.rs::converting_while_moving_checks_the_new_parent` | 시험 |
| 맨 위에서는 다른 부류의 폴더와 같은 이름으로 바꾸지 못한다 | `crates/orbivisor-api/src/folders.rs::check_root_name` | `crates/orbivisor-api/tests/workspaces.rs::top_level_workspaces_and_folders_do_not_share_names` | 시험 |
| 손으로 바꾼 종류는 경로와 새 종류로 감사에 남는다 | `crates/orbivisor-api/src/folders.rs::patch_folder` | `crates/orbivisor-api/tests/workspaces.rs::converting_folders` | 시험 |
| 모두 새 판이면 종류 폴더 만들기는 공간을 만든다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::spaces_only` `crates/orbivisor-types/src/node.rs::SPACES_ONLY` `crates/orbivisor-types/src/folder.rs::sibling_key` | `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 모두 새 판이면 공간을 종류 폴더로 되돌리지 못한다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::spaces_only` | `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 모두 새 판이면 리더가 남은 종류 폴더를 공간으로 바꾼다 | `crates/orbivisor-api/src/spaces.rs::upkeep` `crates/orbivisor-api/src/janitor.rs::tick` `crates/orbivisor-api/src/janitor.rs::ClusterJanitorConfig` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-api/src/dr/scheduler.rs::resolve_folder` | `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` `crates/orbivisor-types/src/node.rs::all_have_needs_every_node_and_at_least_one` | 시험 |
| 위에서부터 정해진 차례로 바꾼다 | `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-api/src/spaces.rs::kind_order` | `crates/orbivisor-api/src/spaces.rs::nested_kind_folders_convert_top_down_and_partial_merges_finish` `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 멈춘 바꾸기는 지금 상태에서 이어 간다 | `crates/orbivisor-api/src/spaces.rs::upkeep` `crates/orbivisor-api/src/spaces.rs::read` `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-api/src/spaces.rs::STEPS_PER_TICK` | `crates/orbivisor-api/src/spaces.rs::nested_kind_folders_convert_top_down_and_partial_merges_finish` | 시험 |
| grant 묶음이 같을 때만 같은 이름의 공간에 합친다 | `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-api/src/spaces.rs::GrantInfo` `crates/orbivisor-api/src/spaces.rs::read` | `crates/orbivisor-api/src/spaces.rs::same_grants_merge_into_one_workspace` `crates/orbivisor-api/src/spaces.rs::different_grants_stay_apart_with_the_kind_in_the_name` `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 공간에 다른 상한이 있으면 합치지 않는다 | `crates/orbivisor-api/src/spaces.rs::merged_quota` `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-types/src/folder.rs::quota_dimensions` | `crates/orbivisor-api/src/spaces.rs::overlapping_quotas_and_failed_merges_stay_apart` `crates/orbivisor-api/src/spaces.rs::same_grants_merge_into_one_workspace` | 시험 |
| 합치면 한 공간에 모든 것이 모인다 | `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-api/src/spaces.rs::apply` `crates/orbivisor-api/src/spaces.rs::move_member` `crates/orbivisor-types/src/gpu/group.rs::reserve_effect` `crates/orbivisor-api/src/spaces.rs::read` `crates/orbivisor-types/src/folder.rs::member_kinds` | `crates/orbivisor-api/src/spaces.rs::same_grants_merge_into_one_workspace` `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 합칠 공간에 같은 이름의 하위 폴더가 있으면 옮겨 오는 쪽 이름을 바꾼다 | `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-api/src/spaces.rs::unique_name` | `crates/orbivisor-api/src/spaces.rs::same_grants_merge_into_one_workspace` `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 합치지 않는 폴더는 이름에 종류를 붙여 따로 둔다 | `crates/orbivisor-api/src/spaces.rs::unique_name` `crates/orbivisor-api/src/spaces.rs::kind_label` `crates/orbivisor-types/src/folder.rs::MAX_FOLDER_NAME` | `crates/orbivisor-api/src/spaces.rs::different_grants_stay_apart_with_the_kind_in_the_name` `crates/orbivisor-api/src/spaces.rs::unique_names_fit_the_length_limit` `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| 합치는 쓰기가 거절되면 그 폴더는 따로 둔다 | `crates/orbivisor-api/src/spaces.rs::upkeep` `crates/orbivisor-api/src/spaces.rs::next_step` `crates/orbivisor-types/src/quota.rs::quota_exceeded` | — | 코드 |
| 리더가 바꾼 것은 걸음마다 감사에 남는다 | `crates/orbivisor-api/src/spaces.rs::upkeep` `crates/orbivisor-api/src/spaces.rs::apply` `crates/orbivisor-api/src/audit.rs::system_entry` | `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` | 시험 |
| CLI는 폴더 하나를 공간으로 바꾼다 | `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::quota_folder_id` `crates/orbivisorctl/src/access.rs::resolve_target` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` | 시험 |
| 웹은 맨 위나 공간 안에 보이는 종류 폴더에만 바꾸기를 보인다 | `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/inventory/model.ts::buildInventory` `web/src/inventory/FolderActions.tsx::ConvertFolderDialog` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 스토리지 폴더를 공간에 합칠 때 버킷을 수집하고 이동하는 두 단계를 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md`와 계획 83이 공간과 종류 바꾸기(`PATCH {kind}`, `folder convert`), 기능
    `folder-workspaces`를 만들었다. 부모의 `inventory.folder`를 함께 보는 것과 맨 위의 이름 하나 규칙은 계획 83의 리뷰에서 더해졌다.
  - 설계 `docs/superpowers/specs/2026-12-13-space-simplify-design.md` §4.2와 계획 102가 기능 `spaces-only`, 리더의 자동 바꾸기와 합치기, 종류 폴더
    만들기를 공간으로 받는 것, 되돌리기의 400을 더했다. 계획 102의 기록은 "겹치면 작은 상한"이던 안을 "다른 상한이 있으면 합치지 않는다"로
    바꾸었다고 적었다.
- **실기 확인**: 계획 102는 실험실에서 호스트 폴더 하나가 공간으로 바뀐 것을 확인했다고 적었다(요약 `1 converted, 0 merged, 0 kept apart`). 합치기와
  따로 두기를 실제 장비에서 돌렸다는 기록도, 확인하지 못했다고 밝힌 곳도 찾지 못해 "실기 미확인"을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` 종류 폴더를 공간으로 — "할당량 차원이 겹치지 않을 때만" 합친다(`crates/orbivisor-api/src/spaces.rs` 머리 주석도 같다) —
    코드는 차원이 겹쳐도 상한 값이 같으면 합친다. 설계 §4.2와 `merged_quota`의 주석은 "다른 상한"이라고 적어 코드와 맞다.
  - 같은 절 — "grant 묶음이 같고"일 때만 합친다 — 코드는 종류 폴더가 비었으면 그 grant가 공간의 것에 들기만 해도 합친다(설계 §4.2에는 있다).
  - 같은 절과 설계 §4.2 — "끝에 요약 한 줄" — 요약은 바꾸기가 다 끝났을 때가 아니라 폴더를 바꾸거나 합친 주기마다 남는다. 200걸음을 넘겨 여러
    주기에 걸치면 여러 줄이다.
  - `docs/guide/folders.md` 공간 — 되돌리기(`folder convert workspace:/team-a --to vm`)는 담긴 것이 그 종류뿐일 때 된다 — 모든 노드가
    `spaces-only`를 알리면 늘 400이다(같은 문서의 업그레이드 절은 맞다). `orbivisorctl folder convert`의 도움말도 이 400을 말하지 않는다.
  - `docs/guide/folders.md` 버전이 섞인 클러스터 — 이 문서의 기능을 가리는 노드 기능에 `spaces-only`가 없다(업그레이드 절에만 있다).
  - `PATCH /folders/{id}`의 API 설명과 `orbivisorctl folder convert`의 도움말 — 종류 바꾸기에는 그 폴더의 `inventory.folder`가 든다 — 공간으로 바꿀
    때는 바꾼 뒤의 부모(맨 위면 루트)의 것도 든다(`docs/guide/folders.md`의 공간 절은 맞다).
  - 설계 `2026-12-13-space-simplify-design.md` §4.2와 계획 102의 102-2 기록 — 바꾼 뒤에는 API가 종류 폴더를 만들지 않아 다시 생기지 않는다 — DR 시험 실행과
    VMware 이전의 폴더 따라 만들기가 `vm` 폴더를 저장소에 바로 만들고, 리더가 다음 주기에 바꾼다(대장 `Q-771`의 동작).
  - 같은 설계 §4.2 — 바꾼 것의 웹 공지는 102-4에서 한다 — `web/src`에서 그런 공지나 `folder.convert`를 읽는 코드를 찾지 못했다. 감사 기록으로만 알 수 있다.
  - 같은 설계 §6 — 따로 둔 폴더의 옛 종류 경로는 `teamA (네트워크)`를 가리킨다 — `network:/teamA`는 이름이 `teamA`인 공간, 곧 옛 VM 폴더를 가리킨다
    (아래 결함 의심).
  - `docs/guide/folders.md` 호스트 폴더와 공간 전용 노드 그룹 — `folder create rack-a --kind host`로 호스트 폴더를 만든다 — 모든 노드가 `spaces-only`를 알리면
    공간이 만들어진다(같은 문서의 업그레이드 절은 맞다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `shared-folder`와 `s3-bucket`을 합치는 경우는 코드에서 확인했다.
  - 모든 노드가 공간을 알 때만 공간을 만들고 종류를 바꾼다: "호스트 폴더를 바꾼다".
  - 종류 바꾸기의 한쪽은 공간이다: 시험은 상태 400만 보고 메시지는 보지 않는다.
  - 공간으로 바꿔도 담긴 것과 권한은 그대로다: "할당량이 있는 폴더", "폴더 id를 가리키던 설정".
  - 담긴 것을 모두 받는 종류로만 되돌린다: "새 종류에 없는 상한이 있다". "하위에 공간이 있다"는 상태 머신 시험만 있다.
  - 공간으로 바꾸려면 폴더와 부모 양쪽의 권한이 있어야 한다: "부모를 볼 수 없는 위임자", "종류 폴더로 되돌린다". 그 폴더의 `inventory.folder`조차 없는 사용자의 거절은 시험이 403과
    404를 모두 통과시킨다.
  - 손으로 바꾼 종류는 경로와 새 종류로 감사에 남는다: "이름도 함께 바꾼다", "이미 공간이다".
  - 모두 새 판이면 종류 폴더 만들기는 공간을 만든다: "처음부터 공간을 만든다", "이름이 같은 두 종류 폴더". "옛 노드가 남았다"의 `spec.kind`는
    `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build`가 단언하지만 앞 판이 `spaces-only`를 모를 때만 도는 단언이다.
  - 모두 새 판이면 공간을 종류 폴더로 되돌리지 못한다: 시험은 상태 400만 보고 메시지는 보지 않는다.
  - 모두 새 판이면 리더가 남은 종류 폴더를 공간으로 바꾼다: "옛 노드가 남았다"(판정 함수 `all_have`만 시험이 있다), "바꿀 것이 없다", "바꾼 뒤에 생긴 종류 폴더", "복구 보류 중", 기본 주기 10초,
    리더가 아닌 노드가 바꾸지 않는 것.
  - 위에서부터 정해진 차례로 바꾼다: 깊이가 같은 폴더의 이름순과 스토리지·호스트의 차례.
  - 공간에 다른 상한이 있으면 합치지 않는다: "GPU 상한이 다르다".
  - 멈춘 바꾸기는 지금 상태에서 이어 간다: "걸음이 200개를 넘는다", "그사이 폴더가 바뀌었다", "바꾸는 쓰기가 실패했다". "합치는 도중 리더가 바뀌었다"는 걸음을 정하는 함수의
    시험이고 실제로 리더를 바꾸지는 않는다.
  - 합치면 한 공간에 모든 것이 모인다: "전용 노드 그룹이 든 호스트 폴더".
  - 리더가 바꾼 것은 걸음마다 감사에 남는다: "사용자가 없는 기록". 요약은 앞부분만 단언하고 개수는 보지 않는다.
  - CLI는 폴더 하나를 공간으로 바꾼다: "네트워크 폴더", "되돌리기", "JSON 출력과 맨 위".
  - 웹은 맨 위나 공간 안에 보이는 종류 폴더에만 바꾸기를 보인다: "공간과 겹쳐 든 종류 폴더", 부모를 볼 수 없는 폴더.
- **합쳐지는 쪽이 VM 폴더인 경우**: 리더는 VM 폴더를 먼저 바꾸고, API는 맨 위에 공간과 종류 폴더가 같은 이름으로 함께 있는 것을 409 `name_taken`으로 막는다. 그래서
  "공간에 다른 상한이 있으면 합치지 않는다"의 "공간에만 VM 상한이 있다"·"GPU 상한이 다르다"처럼 VM 폴더를 공간에 견주는 일은 이 규칙 전에 생긴 이름이나 거의
  동시에 받은 두 요청에서만 생긴다. 보통은 네트워크·스토리지·호스트 폴더가, 먼저 바뀐 VM 폴더에 합쳐진다.
- **다루지 않는 것**:
  - 폴더 만들기·이름 바꾸기·옮기기·지우기, 부모와 깊이의 공통 규칙, 만들기·이름 바꾸기의 맨 위 이름 규칙, `GET /folders?kind=`에 공간이 드는 것,
    `folder create`의 기본 종류, 웹의 새 공간·새 폴더 카드 — `folders`
  - 자원을 폴더에 넣고 옮기기, 보안 그룹을 옮길 때 보는 `spaces-only` — `folder-members`. 폴더에 드는 보안 그룹 만들기의 같은 게이트 —
    `security-groups`
  - 폴더별 개수·내용·찾기와 `/inventory` 화면의 나머지 — `inventory-view`
  - 할당량 차원의 뜻과 셈, 상한을 바꾸는 권한 — `folder-quotas`(합칠 때 상한을 견주고 더하는 규칙은 이 스펙이 가진다)
  - 역할·grant 주기 — `permissions`, grant와 토큰 범위가 아래로 내려가는 셈 — `effective-permissions`
  - API 토큰의 범위 — `api-tokens`, GPU 풀의 `allowed_folders` — `gpu-pools`(칸과 값의 검사)·`vm-gpus`(VM을 막는 것), 흐름 관측의 범위 — `flow-watches`
  - 종류 폴더를 저장소에 바로 만드는 DR 시험 실행 — `dr-runs`, VMware 이전의 폴더 따라 만들기 — `vmware-cutover`. 복구 보류 — `cluster-restore`
  - 공간만 남은 뒤 옛 폴더 열쇠(`vm:/teamA`)로 쓴 선언형 문서와 `ambiguous_folder` — `declarative-apply`, `/manifests`의 별칭 — `manifest-export`. 쿠버네티스 쪽이 종류
    폴더 대신 공간을 찾는 것 — `kubernetes`
  - 감사 기록의 저장·보기와, `folder-workspaces`를 모르는 노드의 감사 결과를 폴더로 다시 거르는 것 — `audit-log`
  - 호스트 폴더와 기능 `folder-hosts`, 전용 노드 그룹(`reserve`) — `node-groups`. 409 `cluster_upgrading`의 공통 판정 — `version-compat`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음): 따로 둔 폴더의 옛 종류 경로가 다른 팀의 공간을 가리킨다. 조건 — 맨 위의 VM 폴더 `teamB`와 네트워크 폴더 `teamB`가 grant가 달라 공간 `teamB`(옛 VM
    폴더)와 `teamB (네트워크)`로 갈렸고, 대상이 `network:/teamB`인 선언형 `Grant` 문서를 다시 적용한다. 적용하는 사람은 공간 `teamB`의 `permission.modify`와 그 역할의 권한을 모두
    가져야 한다(보통 클러스터 관리자이고, 모자라면 그 단계가 막힌다). 지금 동작 — `POST /apply`가 대상을 `workspace:/teamB`로 읽어 문서의 주체에게 공간 `teamB`의 grant를 새로 준다.
    결과 — 네트워크만 맡았던 주체가 옛 VM 폴더의 VM과 하위 공간에도 그 역할로 닿는다. `storage:`·`host:` 경로도 같고, 종류가 `network`인 `Folder` 문서의 할당량도 공간 `teamB`에
    적용된다. CLI의 `network:/teamB`도 공간 `teamB`로 풀린다. 의심하는 까닭 — 두 폴더를 합치지 않은 까닭이 바로 권한이 넓어지지 않게 하려는 것이고, 설계 §6은 따로 둔 경우
    `teamB (네트워크)`를 가리킨다고 한다. 시험은 이름이 겹치지 않는 폴더만 본다. 계획 보기(`dry_run`)에는 새 grant로 나온다. 앵커
    `crates/orbivisor-api/src/declarative/mod.rs::apply`, `crates/orbivisor-api/src/declarative/kinds/grant.rs::store`, `crates/orbivisorctl/src/access.rs::resolve`. 문서를 푸는
    규칙의 주인은 `declarative-apply`다.
  - 결함 의심(확신 높음): 합치기가 도중에 거절되면 공간에 더한 상한이 남는다. 조건 — 상한보다 많이 쓰고 있는 네트워크 폴더(상한은 사용량보다 낮게 둘 수 있다)를 합치거나, 합치는
    사이 하위 폴더·grant가 지워져 쓰기가 거절된다. 지금 동작 — 할당량을 공간에 먼저 더하고 자원을 옮기며, 거절되면 남은 종류 폴더를 따로 두지만 공간에 더한 상한과 이미 옮긴 하위
    폴더·자원은 되돌리지 않는다. 상한이 라우터 2개이고 라우터가 3개면 공간 `teamA`에 상한 2와 라우터 2개가, `teamA (네트워크)`에 상한 2와 라우터 1개가 남는다. 의심하는 까닭 — 설계
    §4.2는 합치지 않는 폴더를 통째로 따로 두는 것으로 적고, 갈린 채 남는 것은 말하지 않는다. grant는 양쪽이 같아 권한은 넓어지지 않는다. 앵커
    `crates/orbivisor-api/src/spaces.rs::upkeep`, `crates/orbivisor-api/src/spaces.rs::next_step`.
  - 결함 의심(확신 중간): API 토큰의 범위가 합친 폴더를 따라가지 않는다. 지금 동작 — 합칠 때 grant만 견주고 지우며 토큰의 범위는 고치지 않는다. 범위가 합쳐서 지운 폴더를 가리키면
    그 토큰은 공간으로 옮겨진 자원에 닿지 못한다(좁아진다). 범위가 남은 공간을 가리키면 주인의 권한과 토큰의 권한 목록 안에서 옮겨 온 자원에도 닿는다(넓어진다). 의심하는 까닭 — 설계
    §4.2는 권한이 넓어지지 않는다고 하고, 토큰의 범위를 어떻게 할지 적은 곳을 찾지 못했다. 앵커 `crates/orbivisor-api/src/spaces.rs::next_step`,
    `crates/orbivisor-types/src/authz_eval.rs::reaches`, `crates/orbivisor-api/src/authz/index.rs::get`.
  - 결함 의심(확신 중간): 웹이 거절될 바꾸기를 보인다. 지금 동작 — 메뉴는 그 폴더의 `inventory.folder`만 보고 부모의 것은 보지 않는다. 폴더만 맡은 위임자에게도 "공간으로 바꾸기"가
    보이고 서버는 맨 위 폴더면 403, 부모를 볼 수 없으면 404를 준다. 부모가 볼 수 없는 VM 폴더여도 맨 위 폴더로 보아 메뉴가 보인다. 의심하는 까닭 — 같은 메뉴의 할당량은 부모의 권한을
    보고 감춘다. 앵커 `web/src/inventory/InventoryPage.tsx::InventoryPage`.
  - 결함 의심(확신 높음): 살아 있는 공간이 폴더별 사용량에서 모두 지운 폴더로 나온다. 지금 동작 — `GET /usage/folders`는 지금 경로를 종류가 `vm`인 폴더에서만 찾아, 공간에는
    `deleted: true`와 계량한 때의 경로를 준다. 웹은 "지운 폴더" 꼬리표를, CLI는 `(deleted)`를 붙인다. 의심하는 까닭 — 모든 노드가 새 판이면 모든 폴더가 공간이라 전부 걸리고,
    `docs/guide/usage.md`는 이 꼬리표를 지운 폴더의 것으로 적는다. 앵커 `crates/orbivisor-api/src/usage.rs::folder_paths`, `crates/orbivisor-api/src/usage.rs::list_folders`. 주인은
    `usage-reports`다(대장 `Q-805`).
  - 결함 의심(확신 중간): 설정 이력을 옛 종류 경로로 거르면 빈 답이다. 지금 동작 — `GET /history`의 폴더 조건 `vm:/teamA`는 폴더의 지금 종류가 똑같을 때만 맞아, `teamA`가 공간이 된
    뒤에는 오류 없이 0줄이다. `host:`는 늘 400이다. 의심하는 까닭 — `GET /folders?kind=vm`과 선언형은 바꾼 뒤에도 옛 종류로 공간을 찾는다. 앵커
    `crates/orbivisor-api/src/history.rs::parse_folder`, `crates/orbivisor-api/src/history.rs::within`. 주인은 `config-history`다.
  - 의문: 종류 폴더를 공간으로 바꾸면 그 폴더의 grant로 새 종류를 만들 수 있게 된다. 조건 — VM 폴더에만 `network.config`가 든 grant(`admin`이나 사용자 정의 역할)를 가진 주체가 있고
    리더가 그 폴더를 바꾼다. 결과 — 그 공간에 네트워크(브리지·공급자 네트워크는 루트 `cluster.admin`이 들어 제외)와 보안 그룹을 만들 수 있다. 거꾸로 네트워크 폴더의 `vm.create`는 VM
    만들기에 닿는다(풀과 네트워크의 권한은 따로 든다). 이미 있는 자원에 닿는 범위는 바뀌지 않는다. 손으로 바꿀 때는 이 까닭으로 부모의 `inventory.folder`를 더 보는데 리더는 보지
    않는다. 설계 §4.2는 모든 종류 폴더를 바꾸는 것을 의도로 적으면서 권한은 넓어지지 않는다고 하고, 설계 83은 공간의 grant가 다른 종류에도 닿는 것을 위험으로 적었지만, 리더의 바꾸기로
    만들 수 있는 것이 느는 것을 받아들였다고 적은 곳은 찾지 못했다. 앵커 `crates/orbivisor-api/src/spaces.rs::upkeep`, `crates/orbivisor-api/src/folders.rs::patch_folder`,
    `crates/orbivisor-api/src/resources.rs::create_network`, `crates/orbivisor-api/src/security_groups.rs::create_security_group`.
  - 의문: 합쳐서 지운 폴더를 가리키던 GPU 풀과 흐름 관측은 따라오지 않는다. VM 폴더가 합쳐지는 쪽일 때만 생기므로 드물다(위 "합쳐지는 쪽이 VM 폴더인 경우"). `allowed_folders`가 지운
    폴더를 가리키면 옮겨진 VM은 GPU 청구를 새로 넣거나 바꿀 때 403이고, 그 id를 담은 풀은 고쳐 저장할 때 400이다(대장 `Q-768`과 같은 결과). 관측은 아무 NIC도 덮지 않는다. 남은 공간을
    가리키면 둘 다 옮겨 온 VM도 덮는다. DR 계획의 `folder`가 지운 폴더의 id이면 경고만 남기고 복원의 기본 폴더로 간다. 앵커 `crates/orbivisor-api/src/vms.rs::check_gpu_use`, `crates/orbivisor-api/src/gpu_api.rs::check`,
    `crates/orbivisor-types/src/flow_watch.rs::watch_nics`, `crates/orbivisor-api/src/dr/scheduler.rs::resolve_folder`.
  - 의문: 상한이 없던 공간에 상한 있는 VM 폴더를 합치면 공간에 이미 있던 VM도 그 상한에 묶인다. 역시 VM 폴더가 합쳐지는 쪽일 때만 생긴다. 반대 경우(공간에만 상한)는 합치지 않는다.
    설계 §4.2는 겹치지 않는 차원을 더한다고만 적었다. 앵커 `crates/orbivisor-api/src/spaces.rs::merged_quota`.
  - 의문: 상한 값이 같은 두 폴더를 합치면 둘의 몫이 하나로 준다. 상한이 8인 VM 폴더와 8인 공간을 합치면 합계 16이던 몫이 8이 된다. 멈춘 합치기를 이어 가려고 같은 값을 받는 것으로
    보이지만 처음부터 같았던 경우를 다룬 글을 찾지 못했다. 앵커 `crates/orbivisor-api/src/spaces.rs::merged_quota`.
  - 의문: 합치는 도중 새 자원이 들면 grant가 빠진 채 따로 남는다. 조건 — 종류 폴더의 grant를 하나라도 지운 뒤 폴더를 지우기 전에 그 폴더에 자원이나 하위 폴더가 새로 든다. 결과 — grant
    묶음이 달라져 따로 두고, 지운 grant는 되살리지 않아 그 주체는 새로 든 것에 닿지 못한다(좁아지기만 한다). 앵커 `crates/orbivisor-api/src/spaces.rs::next_step`.
  - 의문: 모든 노드가 `spaces-only`를 알린 뒤 리더가 부모를 바꾸기 전에는, 종류 폴더 아래에 같은 종류의 폴더를 만드는 요청이 공간 만들기로 바뀌어 400이다(공간은 종류 폴더 아래에 들지
    못한다). 보통 한 주기 안에 풀린다. 앵커 `crates/orbivisor-api/src/folders.rs::create_folder`.
