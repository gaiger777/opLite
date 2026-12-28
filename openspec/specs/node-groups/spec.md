# node-groups

> 기준 main `6f633c4b` (2026-12-24) · 도메인 accel · 계보 계획 94, 101 · 안내서 `docs/guide/gpu.md#노드-그룹과-gpu-노드-아끼기`

## Purpose

노드 그룹(`NodeGroup`)은 이름을 붙인 노드 집합이다. VM·배치 규칙·HA 그룹·GPU 풀이 이름으로 가리키고, 그룹의 노드를 GPU VM이나 한 공간의 VM에 아껴 둔다.
이 스펙은 그룹의 칸과 권한, 멤버를 셈하는 법, VM이 그룹의 노드에 놓이는 조건, 호스트 폴더와 공간 전용, 그리고 API·CLI·웹·Terraform을 다룬다.

## Requirements

### Requirement: 노드 그룹은 클러스터 관리자만 만들고 바꾸고 지운다

`POST /node-groups`, `PUT /node-groups/{key}`, `DELETE /node-groups/{key}` 요청을 받으면 시스템은 루트의 `cluster.admin`이 있는 주체에게만 허용하고 나머지는 403으로 거절해야 한다(SHALL).

#### Scenario: 관리자가 그룹을 만든다
- **GIVEN** 노드 `node1`이 있는 클러스터의 관리자
- **WHEN** `POST /node-groups`에 `{"name": "g", "spec": {"nodes": ["node1"]}}`를 보낸다
- **THEN** 201과 만든 그룹이 돌아온다

#### Scenario: 호스트 폴더만 맡은 사용자가 그룹을 만들려 한다
- **GIVEN** 호스트 폴더 하나에 `node.maintain`만 받은 사용자
- **WHEN** `POST /node-groups`를 보낸다
- **THEN** 403이다

### Requirement: 노드 그룹 읽기는 그룹이 든 폴더의 권한을 따른다

`GET /node-groups`나 `GET /node-groups/{key}` 요청을 받으면 시스템은 그 그룹(폴더가 있으면 그 폴더와 조상)에 `system.read`가 닿는 그룹만 보이고, 볼 수 없는 그룹은 404로 답해야 한다(SHALL).

#### Scenario: 다른 공간의 운영자는 그룹을 보지 못한다
- **GIVEN** 공간 `team-a`에 든 그룹 `a-hosts`와 공간 `team-b`의 운영자
- **WHEN** 그 운영자가 `GET /node-groups/a-hosts`를 보낸다
- **THEN** 404다

#### Scenario: 같은 공간의 운영자는 목록에서 본다
- **GIVEN** 공간 `team-a`에 든 그룹 `a-hosts`와 공간 `team-a`의 운영자
- **WHEN** 그 운영자가 `GET /node-groups`를 보낸다
- **THEN** 목록은 `a-hosts` 하나다

### Requirement: 그룹의 칸은 정해진 모양이어야 한다

노드 그룹을 만들거나 바꾸는 요청의 칸이 규칙에 어긋나면 시스템은 400과 까닭으로 거절해야 한다(SHALL).

#### Scenario: 멤버를 고르는 칸이 없다
- **GIVEN** `nodes`·`selector`·`auto_gpu`가 모두 없는 스펙
- **WHEN** 그룹을 만든다
- **THEN** 400이고 문구에 `give at least one of nodes, selector and auto_gpu`가 든다

#### Scenario: 벌점이 범위를 벗어난다
- **GIVEN** `reserve`가 `{"for": "gpu", "weight": 0}`이거나 `{"for": "gpu", "weight": 101}`인 스펙
- **WHEN** 그룹을 만든다
- **THEN** 400이고 문구에 `weight must be between 1 and 100`이 든다

#### Scenario: 같은 노드를 두 번 적거나 레이블 모양이 틀렸다
- **GIVEN** `nodes`가 `["svc01", "svc01"]`인 스펙과 `selector`가 `gpu`(`=` 없음)인 스펙
- **WHEN** 각각 그룹을 만든다
- **THEN** 둘 다 400이고 문구는 차례로 `is listed more than once`와 `must be key=value`를 담는다

#### Scenario: 그룹 N+1의 값이 범위를 벗어난다
- **GIVEN** `ha_reserve`가 `{"nodes": 0}`, `{"nodes": 9}`, `{"percent": 0}`, `{"percent": 91}` 가운데 하나인 스펙
- **WHEN** 그룹을 만든다
- **THEN** 400이고 문구에 `ha_reserve must be 1-8 nodes or 1-90 percent`가 든다

#### Scenario: 글의 길이가 넘치거나 모르는 칸이 있다
- **GIVEN** `description`이 201자인 스펙, `metadata`의 열쇠가 비었거나 65바이트이거나 값이 257바이트인 스펙, 정해진 칸이 아닌 `x`가 든 스펙
- **WHEN** 각각 그룹을 만든다
- **THEN** 모두 400이다

### Requirement: 아끼기의 기본은 soft와 벌점 80이다

`reserve`에 `mode`와 `weight`가 없으면 시스템은 `soft`와 `80`으로 읽어야 한다(SHALL).

#### Scenario: 대상만 적은 아끼기
- **GIVEN** `reserve`가 `{"for": "gpu"}`인 스펙
- **WHEN** 시스템이 그 스펙을 읽는다
- **THEN** 세기는 `soft`, 벌점은 `80`이다

### Requirement: 그룹이 가리키는 노드·GPU 풀·폴더는 있어야 한다

손 목록의 노드나 `auto_gpu.pool`의 풀이 클러스터에 없으면 시스템은 그룹을 만들거나 바꾸는 요청을 400으로, 만들 때 적은 `folder`가 없거나 노드 그룹을 담지 못하는 종류면 404로 거절해야 한다(SHALL).

#### Scenario: 없는 노드를 적는다
- **GIVEN** 노드 `nope`가 없는 클러스터
- **WHEN** `nodes`가 `["nope"]`인 그룹을 만든다
- **THEN** 400이고 문구는 `node "nope" not found`다

#### Scenario: 없는 풀을 적는다
- **GIVEN** GPU 풀 `nope`가 없는 클러스터
- **WHEN** `auto_gpu`가 `{"pool": "nope"}`인 그룹을 만든다
- **THEN** 400이고 문구는 `gpu pool "nope" not found`다

#### Scenario: 노드 그룹을 담지 못하는 폴더를 적는다
- **GIVEN** 종류가 `vm`인 폴더 `apps`
- **WHEN** `folder`가 `apps`의 id인 그룹을 만든다
- **THEN** 404다

### Requirement: 모든 노드가 folder-hosts를 알 때만 호스트 폴더와 그룹의 폴더 칸을 쓴다

노드 하나라도 기능 `folder-hosts`를 모르면 시스템은 호스트 폴더 만들기와 `folder`·`ha_reserve`·`reserve {for: folder}` 가운데 하나라도 쓰는 그룹의 만들기·바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 섞인 채 호스트 폴더를 만든다
- **GIVEN** 롤링 업그레이드 중이라 `folder-hosts`를 알리지 않은 노드가 남은 클러스터
- **WHEN** 새 노드에서 `folder create /hosts-mixed --kind host`를 돌린다
- **THEN** 409 `cluster_upgrading`으로 실패한다

#### Scenario: 그룹 N+1만 새 기능이 필요하다
- **GIVEN** 모든 노드가 `gpu`를 알고 하나가 `folder-hosts`를 모르는 클러스터
- **WHEN** `ha_reserve`가 `{"nodes": 1}`인 그룹과 그 칸이 없는 그룹을 만든다
- **THEN** 앞은 409 `cluster_upgrading`이고 뒤는 201이다

#### Scenario: 그룹 지우기는 기능을 보지 않는다
- **GIVEN** 같은 클러스터와 아무도 쓰지 않는 그룹 `g`
- **WHEN** `DELETE /node-groups/g`를 보낸다
- **THEN** 204다

### Requirement: 멤버는 손 목록과 레이블 조건을 합친 것이다

시스템은 손 목록의 노드와 `selector`의 레이블을 가진 노드를 합쳐 겹치지 않는 이름 목록으로 그룹의 멤버를 셈해야 한다(SHALL).

#### Scenario: 손 목록과 레이블을 함께 쓴다
- **GIVEN** `nodes`가 `["cpu1", "node1"]`이고 `selector`가 노드 `gpu2`에만 있는 레이블인 그룹
- **WHEN** 멤버를 셈한다
- **THEN** 멤버는 `["cpu1", "gpu2", "node1"]`이다

### Requirement: GPU 자동 멤버는 쓸 GPU가 있는 노드다

`auto_gpu`가 있으면 시스템은 제외하지 않은 GPU가 있는 노드를, `auto_gpu.pool`까지 있으면 그 풀의 조건에 맞는 GPU가 있는 노드를 멤버에 더해야 한다(SHALL).

#### Scenario: GPU가 있는 노드가 모두 든다
- **GIVEN** GPU가 있는 노드 `gpu1`·`gpu2`와 없는 노드 `cpu1`
- **WHEN** `auto_gpu`가 `{}`인 그룹의 멤버를 셈한다
- **THEN** 멤버는 `["gpu1", "gpu2"]`다

#### Scenario: 풀을 적으면 그 풀의 장치가 있는 노드만 든다
- **GIVEN** `select`가 장치 `20b5`와 `node_group` `gpu`인 풀 `a100`, 장치 `20b5`가 있는 노드 `n3`과 `1eb8`이 있는 노드 `n4`(둘 다 `gpu`의 멤버가 아니다)
- **WHEN** `auto_gpu`가 `{"pool": "a100"}`인 그룹의 멤버를 셈한다
- **THEN** 멤버는 `["n3"]`이다(풀의 `select.node_group`은 이 셈에서 보지 않는다)

#### Scenario: 제외한 GPU만 있는 노드
- **GIVEN** 하나뿐인 GPU `0000:41:00.0`을 `spec.gpu.exclude`에 넣은 노드
- **WHEN** `auto_gpu`가 `{}`인 그룹의 멤버를 셈한다
- **THEN** 그 노드는 멤버가 아니다

### Requirement: 리더가 멤버를 셈해 바뀔 때만 상태에 쓴다

노드 그룹이 하나라도 있는 동안 리더는 클러스터 상태가 바뀌면 2초 틱마다, 바뀌지 않아도 30초마다 멤버를 다시 셈해 값이 달라졌을 때만 `status.members`에 써야 한다(SHALL).

#### Scenario: 바뀐 것이 없으면 쓰지 않는다
- **GIVEN** 멤버를 이미 셈해 쓴 그룹
- **WHEN** 노드와 그룹이 그대로인 채 리더가 다시 셈한다
- **THEN** 그룹의 revision은 그대로다

### Requirement: 그룹 바꾸기는 스펙 전체를 바꾸되 폴더는 바꾸지 않는다

`PUT /node-groups/{key}`를 받으면 시스템은 스펙 전체를 새 값으로 바꾸고, `folder`가 없으면 지금 폴더를 지키며, 지금과 다른 `folder`는 400으로 거절해야 한다(SHALL).

#### Scenario: 폴더 칸 없이 바꾼다
- **GIVEN** 공간 `team-a`에 든 그룹 `g`
- **WHEN** `folder` 없이 `{"nodes": ["node1"]}`로 바꾼다
- **THEN** 200이고 그룹은 `team-a`에 그대로 있다

#### Scenario: 다른 폴더를 적는다
- **GIVEN** 공간 `team-a`에 든 그룹 `g`
- **WHEN** `folder`에 `team-b`의 id를 적어 바꾼다
- **THEN** 400이고 문구는 `POST /folders/{id}/members`로 옮기라고 알린다

### Requirement: 쓰는 것이 있는 그룹은 지우지 못한다

VM의 `placement.node_group`, 배치 규칙, HA 그룹, GPU 풀의 `select.node_group` 가운데 하나라도 그룹을 가리키면 시스템은 지우기를 409 `node_group_in_use`와 `details.users`로 거절해야 한다(SHALL).

#### Scenario: GPU 풀이 가리키는 그룹을 지운다
- **GIVEN** GPU 풀 `a100`의 `select.node_group`이 `g`다
- **WHEN** `DELETE /node-groups/g`를 보낸다
- **THEN** 409 `node_group_in_use`이고 `details.users`는 `["gpu_pool/a100"]`이다

#### Scenario: VM·배치 규칙·HA 그룹이 가리키는 그룹을 지운다
- **GIVEN** 꺼진 VM `web`의 `placement.node_group`, 배치 규칙 `pin`, HA 그룹 `core`가 모두 `g`를 가리킨다
- **WHEN** `DELETE /node-groups/g`를 보낸다
- **THEN** 409 `node_group_in_use`이고 `details.users`는 `["vm/web", "placement_rule/pin", "ha_group/core"]`다

#### Scenario: 가리키는 것이 없어지면 지워진다
- **GIVEN** 그룹 `g`를 가리키던 풀이 더는 가리키지 않는다
- **WHEN** `DELETE /node-groups/g`를 보낸다
- **THEN** 204다

### Requirement: VM의 배치 칸은 있는 그룹만 가리킨다

VM 스펙의 `placement.node_group`이 없는 그룹이면 시스템은 400 `node group "…" not found`로 거절하고, 그룹이 있으면 `mode`가 없을 때 hard로 읽어야 한다(SHALL).

#### Scenario: 없는 그룹을 적은 VM
- **GIVEN** 그룹 `nope`가 없는 클러스터
- **WHEN** 관리자가 `placement`가 `{"node_group": "nope"}`인 VM을 만든다
- **THEN** 400이고 문구에 `node group "nope" not found`가 든다

#### Scenario: 세기를 적지 않은 VM
- **GIVEN** 그룹 `smalls`
- **WHEN** `placement`가 `{"node_group": "smalls"}`인 VM을 만든다
- **THEN** 저장된 `placement`는 `{"pinned": false, "node_group": "smalls"}`다(hard라서 `mode`를 쓰지 않는다)

### Requirement: VM을 그룹에 놓으려면 그 그룹의 권한이 필요하다

VM을 만들거나 바꾸면서 `placement.node_group`을 넣거나 다른 그룹으로 바꾸는 요청을 받으면 시스템은 그 그룹에 `node_group.assign`이 있는 주체에게만 허용하고, 그대로 두거나 빼는 요청에서는 이 권한을 보지 않아야 한다(SHALL).

#### Scenario: 다른 공간의 그룹에 놓으려 한다
- **GIVEN** 공간 `team-a`에 든 그룹 `a-hosts`와 공간 `team-b`의 운영자
- **WHEN** 그 운영자가 `placement.node_group`이 `a-hosts`인 VM을 `team-b`에 만든다
- **THEN** 403이다

#### Scenario: 같은 공간의 운영자가 놓는다
- **GIVEN** 공간 `team-a`에 든 그룹 `a-hosts`와 공간 `team-a`의 운영자
- **WHEN** 그 운영자가 `placement.node_group`이 `a-hosts`인 VM을 `team-a`에 만든다
- **THEN** 201이다

#### Scenario: 권한이 없는 운영자가 그룹을 그대로 두거나 뺀다
- **GIVEN** 관리자가 `a-hosts`에 놓은 공간 `team-b`의 VM과 공간 `team-b`의 운영자
- **WHEN** 그 운영자가 `placement`는 그대로 두고 설명만 바꾸거나 `placement.node_group`을 뺀다
- **THEN** 둘 다 이 권한을 까닭으로 거절되지 않는다

#### Scenario: 복제가 원본의 그룹을 물려받는다
- **GIVEN** 같은 VM(꺼짐)과 같은 운영자
- **WHEN** 그 운영자가 `team-b`에 VM을 복제한다
- **THEN** 이 권한을 까닭으로 거절되지 않고 새 VM의 `placement.node_group`은 `a-hosts`다

### Requirement: hard로 그룹에 놓은 VM은 멤버 노드에만 놓인다

VM의 `placement.node_group`이 hard이면 시스템은 VM을 새로 놓을 때 그룹의 `status.members`에 없는 노드를 배치 후보에서 빼고, 그런 노드를 적어 켠 채 만들거나 켜기로 바꾸는 요청은 409 `node_group`으로 거절해야 한다(SHALL).

#### Scenario: 그룹 밖 노드를 적는다
- **GIVEN** 멤버가 `gpu1`뿐인 그룹 `g`
- **WHEN** `g`에 hard로 놓고 `spec.node`가 `cpu1`의 id, `power`가 `running`인 VM을 만든다
- **THEN** 409 `node_group`이고 문구는 `node "cpu1" is not in node group "g"`다

#### Scenario: 멤버가 없는 그룹
- **GIVEN** `status.members`가 빈 그룹 `empty`
- **WHEN** `empty`에 hard로 놓고 `spec.node` 없이 `power`가 `running`인 VM을 만든다
- **THEN** 409 `no_node`다

#### Scenario: HA 복구도 그룹 밖에 놓지 않는다
- **GIVEN** `g`에 hard로 놓은 HA VM이 돌던 `gpu1`이 죽었고 살아 있는 노드는 그룹 밖의 `cpu1`뿐이다
- **WHEN** 리더가 VM을 복구할 노드를 고른다
- **THEN** 비상 오버커밋 한도를 쓰는 복구여도 `cpu1`로 옮기지 않고 `status.last_error`에 `HA cannot find a node for this VM`을 남긴다

### Requirement: soft로 그룹에 놓은 VM은 그룹 밖 노드에서 벌점 50을 받는다

VM의 `placement.node_group`이 soft이면 시스템은 그룹 밖 노드를 후보에서 빼지 않고 이름이 `node-group:<그룹>`인 벌점 50을 주어야 한다(SHALL).

#### Scenario: 그룹 밖 노드에도 놓일 수 있다
- **GIVEN** 멤버가 `gpu1`뿐인 그룹 `g`와 `g`에 soft로 놓는 VM
- **WHEN** 노드 `cpu1`의 점수를 셈한다
- **THEN** `cpu1`은 후보로 남고 `node-group:g` 벌점 50이 붙는다

### Requirement: hard 아끼기는 대상이 아닌 VM을 막는다

그룹의 `reserve.mode`가 `hard`이고 대상이 `gpu`나 레이블이면 시스템은 GPU를 청하지 않는 VM이나 그 레이블이 없는 VM을 새로 놓을 때 멤버 노드를 배치 후보에서 빼고, 멤버 노드를 적어 켠 채 만들거나 켜기로 바꾸는 요청은 409 `gpu_reserved`로 거절해야 한다(SHALL).

#### Scenario: GPU 노드를 적어 보통 VM을 만든다
- **GIVEN** 멤버가 `gpu1`이고 `reserve`가 `{"for": "gpu", "mode": "hard"}`인 그룹
- **WHEN** GPU를 청하지 않고 `spec.node`가 `gpu1`의 id, `power`가 `running`인 VM을 만든다
- **THEN** 409 `gpu_reserved`다

#### Scenario: 아낀 노드밖에 없다
- **GIVEN** 노드가 위 그룹의 멤버 `gpu1`뿐인 클러스터
- **WHEN** GPU를 청하지 않고 `spec.node` 없이 `power`가 `running`인 VM을 만든다
- **THEN** 409 `no_node`다

#### Scenario: 레이블이 맞는 VM은 놓인다
- **GIVEN** `reserve`가 `{"for": {"labels": "team=ml"}, "mode": "hard"}`인 그룹
- **WHEN** 레이블 `team=ml`이 있는 VM과 없는 VM을 저마다 멤버 노드를 적어 켠 채 만든다
- **THEN** 앞은 이 아끼기에 걸리지 않고 뒤는 409 `gpu_reserved`다

#### Scenario: 이미 도는 VM은 그대로 둔다
- **GIVEN** GPU를 청하지 않는 VM이 `gpu1`에서 돌고 있다
- **WHEN** `gpu1`이 멤버이고 `reserve`가 `{"for": "gpu", "mode": "hard"}`인 그룹을 만들고 리더가 멤버를 셈한다
- **THEN** 이 아끼기를 까닭으로 VM을 옮기거나 끄지 않는다

### Requirement: soft 아끼기는 대상이 아닌 VM에 벌점을 준다

그룹의 `reserve.mode`가 `soft`이면 시스템은 대상이 아닌 VM에게 멤버 노드를 막지 않고 이름이 `reserve:<그룹>`인 `reserve.weight`만큼의 벌점을 주어야 한다(SHALL).

#### Scenario: 다른 노드가 있으면 GPU 노드를 비켜 간다
- **GIVEN** `gpu1`이 멤버이고 `reserve`가 `{"for": "gpu"}`인 그룹과 자리가 같은 노드 `cpu1`
- **WHEN** GPU를 청하지 않는 VM의 노드를 고른다
- **THEN** `cpu1`이 뽑힌다

#### Scenario: 비켜 갈 노드가 없으면 들어간다
- **GIVEN** 노드가 같은 그룹의 멤버 `gpu1`뿐이다
- **WHEN** GPU를 청하지 않는 VM의 노드를 고른다
- **THEN** `gpu1`이 뽑힌다

#### Scenario: 여러 그룹의 벌점은 더한다
- **GIVEN** `gpu1`이 `{"for": "gpu", "weight": 80}`인 그룹과 `{"for": {"labels": "team=ml"}, "weight": 30}`인 그룹에 함께 들어 있다
- **WHEN** GPU도 그 레이블도 없는 VM의 `gpu1` 점수를 셈한다
- **THEN** 아끼기 벌점은 110이다

#### Scenario: 공간 전용이 soft다
- **GIVEN** 멤버가 `node1`이고 공간 `team-a`에 든 그룹 `a-hosts`의 `reserve`가 `{"for": "folder", "mode": "soft"}`다
- **WHEN** 공간 `team-b`의 VM의 노드를 고른다
- **THEN** `node1`은 후보로 남고 `reserve:a-hosts` 벌점 80이 붙는다

### Requirement: 공간 전용 그룹의 노드에는 그 폴더 아래의 VM만 놓인다

그룹의 `reserve.for`가 `folder`이고 `mode`가 `hard`이면 시스템은 그룹이 든 폴더의 하위 트리에 있지 않은 VM(폴더가 없는 VM 포함)을 새로 놓을 때 멤버 노드를 배치 후보에서 빼고, 멤버 노드를 적어 켠 채 만들거나 켜기로 바꾸는 요청은 409 `folder_reserved`로 거절해야 한다(SHALL).

#### Scenario: 전용 노드를 적어 다른 공간의 VM을 만든다
- **GIVEN** 멤버가 `node1`이고 공간 `team-a`에 전용인 그룹 `a-hosts`
- **WHEN** 공간 `team-b`에 `spec.node`가 `node1`의 id, `power`가 `running`인 VM을 만든다
- **THEN** 409 `folder_reserved`다

#### Scenario: 같은 공간의 VM은 놓인다
- **GIVEN** 멤버가 `node1`이고 공간 `team-a`에 전용인 그룹 `a-hosts`
- **WHEN** 공간 `team-a`에 `spec.node`가 `node1`의 id, `power`가 `running`인 VM을 만든다
- **THEN** 201이다

#### Scenario: 전용 노드에 있던 꺼진 VM을 켠다
- **GIVEN** 같은 그룹 `a-hosts`와 노드가 `node1`로 정해진 공간 `team-b`의 꺼진 VM
- **WHEN** 그 VM을 켠다
- **THEN** 켤 수 있는 다른 노드 `node2`가 있으면 노드를 `node2`로 바꿔 켜고, 없으면 409 `folder_reserved`다

#### Scenario: 이미 도는 VM은 그대로 둔다
- **GIVEN** 공간 `team-b`의 VM이 `node1`에서 돌고 있다
- **WHEN** `node1`을 공간 `team-a`에 전용으로 하는 그룹을 만들고 리더가 멤버를 셈한다
- **THEN** 전용을 까닭으로 VM을 옮기거나 끄지 않는다

### Requirement: 공간 전용은 폴더에 든 그룹에만 건다

폴더가 없는 그룹에 `reserve {for: folder}`를 걸면 시스템은 400 `reserve for folder needs the group in a folder`로 거절해야 한다(SHALL).

#### Scenario: 폴더 없는 그룹을 전용으로 만든다
- **GIVEN** `folder`가 없는 스펙
- **WHEN** `reserve`가 `{"for": "folder", "mode": "hard"}`인 그룹을 만든다
- **THEN** 400이다

### Requirement: 관계없는 폴더의 전용 그룹끼리는 멤버가 겹치지 않는다

`reserve.for`가 `folder`인 그룹(세기와 상관없이)을 만들거나 바꿀 때 멤버 하나가 같은 폴더도 조상·자손도 아닌 폴더의 전용 그룹에 이미 멤버로 적혀 있으면 시스템은 409 `node_group_overlap`과 `details.node`·`details.group`으로 거절해야 한다(SHALL).

#### Scenario: 다른 공간이 같은 노드를 전용으로 잡는다
- **GIVEN** `status.members`가 `["node1"]`이고 공간 `team-a`에 전용인 그룹 `a-hosts`
- **WHEN** `node1`을 공간 `team-b`에 전용으로 하는 그룹을 만든다
- **THEN** 409 `node_group_overlap`이고 `details.group`은 `a-hosts`다

#### Scenario: 같은 폴더나 조상·자손 폴더의 그룹과 겹친다
- **GIVEN** `status.members`가 `["node1"]`이고 공간 `team-a`에 전용인 그룹 `a-hosts`와 `team-a` 아래의 공간 `dev`
- **WHEN** `node1`을 `team-a`에 전용으로 하는 그룹과 `dev`에 전용으로 하는 그룹을 만든다
- **THEN** 둘 다 201이다

### Requirement: 나중에 생긴 겹침은 상태에 적는다

전용 그룹이 둘 이상인 동안 리더는 관계없는 폴더의 전용 그룹과 멤버가 겹치면 상대 그룹의 이름을 `status.overlaps`에 써야 한다(SHALL).

#### Scenario: 레이블이 붙어 겹친다
- **GIVEN** 관계없는 두 공간에 전용이고 서로 다른 `selector`를 쓰는 그룹 `a`와 `b`
- **WHEN** 한 노드에 두 레이블이 모두 붙고 리더가 멤버를 다시 셈한다
- **THEN** `a`의 `status.overlaps`에 `b`가, `b`의 것에 `a`가 든다

#### Scenario: 겹침이 풀린다
- **GIVEN** `status.overlaps`가 서로를 가리키는 위 그룹 `a`와 `b`
- **WHEN** 노드에서 한쪽 레이블을 떼고 리더가 멤버를 다시 셈한다
- **THEN** 두 그룹의 `status.overlaps`가 모두 빈다

### Requirement: 그룹의 HA 예약은 그룹 멤버만으로 자리를 센다

`ha_reserve`가 있는 그룹에 hard로 놓이는 HA VM을 켜면 시스템은 클러스터 예약에 더해 멤버 노드만으로 같은 셈을 하고, 자리가 모자라면 409 `ha_capacity`와 `details.group`으로 거절해야 한다(SHALL).

#### Scenario: 노드 한 대뿐인 그룹
- **GIVEN** 멤버가 한 대뿐이고 `ha_reserve`가 `{"nodes": 1}`인 그룹 `solo`
- **WHEN** `solo`에 hard로 놓는 HA VM을 켠 채 만든다
- **THEN** 409 `ha_capacity`이고 `details.group`은 `solo`다

#### Scenario: 그룹에 놓지 않는 VM은 그룹 예약을 보지 않는다
- **GIVEN** 같은 그룹 `solo`
- **WHEN** `placement`가 없는 HA VM을 켠 채 만든다
- **THEN** 201이다

#### Scenario: soft로 놓는 VM도 그룹 예약을 보지 않는다
- **GIVEN** 같은 그룹 `solo`와 클러스터 설정 `ha_reserve`가 없는 클러스터
- **WHEN** `solo`에 soft로 놓는 HA VM을 켠 채 만든다
- **THEN** 이 예약을 까닭으로 거절되지 않는다

### Requirement: 그룹을 폴더에 넣어도 멤버 노드의 권한은 그대로다

시스템은 노드의 권한은 노드 자신의 폴더로, 노드 그룹의 권한은 그룹 자신의 폴더로만 판정해야 한다(SHALL).

#### Scenario: 그룹만 공간에 넣는다
- **GIVEN** 폴더가 없는 노드 `node1`을 멤버로 둔 그룹 `g`가 공간 `team-a`에 있다
- **WHEN** `team-a`에만 권한이 있는 사용자가 노드 `node1`을 읽는다
- **THEN** 404다

### Requirement: 매니페스트 NodeGroup은 그룹을 GPU 풀보다 먼저 적용한다

`NodeGroup` 문서를 적용하면 시스템은 `node-group` 경로와 같은 권한과 검사로 그룹 스펙 전체를 쓰고, 같은 계획의 `GpuPool`과 `Vm`보다 먼저 만들어야 한다(SHALL).

#### Scenario: 그룹·풀·VM을 한 번에 적용한다
- **GIVEN** 폴더에 들지 않은 `NodeGroup`, 그 그룹을 가리키는 `GpuPool`, 그 풀을 청하는 `Vm` 문서
- **WHEN** 셋을 함께 적용한다
- **THEN** 노드 그룹, GPU 풀, VM 차례로 만들어지고 내보낸 문서를 다시 적용하면 바뀌는 것이 없다

#### Scenario: 자동 조건이 같은 계획의 새 풀을 가리킨다
- **GIVEN** `auto_gpu.pool`이 `new`인 `NodeGroup`과 아직 없는 `GpuPool` `new`의 문서
- **WHEN** 둘을 함께 적용한다
- **THEN** 미리 확인은 풀이 없다고 막지 않지만, 풀보다 앞선 노드 그룹 단계가 400 `gpu pool "new" not found`로 실패한다

### Requirement: CLI는 준 값만 바꾸고 읽은 revision으로 보낸다

`node-group create`·`node-group get`·`node-group list`·`node-group delete`와 같은 API를 쓰는 `orbivisorctl node-group set`은 읽은 그룹에서 준 값만 바꾼 스펙을 `If-Match`에 읽은 revision을 실어 보내야 한다(SHALL).

#### Scenario: 설명만 바꾼다
- **GIVEN** `metadata`와 `selector`가 있는 그룹 `g`
- **WHEN** `node-group set g --description new`를 돌린다
- **THEN** 보낸 스펙은 `description`만 다르고 `If-Match`는 읽은 revision이다

#### Scenario: 아끼지 않는 그룹에 세기만 준다
- **GIVEN** `reserve`가 없는 그룹 `g`
- **WHEN** `node-group set g --mode hard`를 돌린다
- **THEN** 그룹을 읽은 뒤 `--reserve`를 주라는 오류로 끝나고 `PUT`을 보내지 않는다

#### Scenario: 칸을 뺀다
- **GIVEN** `nodes`·`selector`·`auto_gpu`·`reserve`·`metadata`가 있는 그룹 `g`
- **WHEN** `node-group set g --no-nodes --no-auto-gpu --no-reserve --description x`를 돌린다
- **THEN** 보낸 스펙은 `selector`·`metadata`·`description`만 갖는다(`--selector ""`와 `--description ""`도 그 칸을 뺀다)

#### Scenario: 멤버 조건 없이 만든다
- **GIVEN** `--node`·`--selector`·`--auto-gpu`가 없는 명령
- **WHEN** `node-group create g`를 돌린다
- **THEN** 보내기 전에 오류로 끝난다

### Requirement: CLI의 VM 명령은 그룹만 바꾸고 고정은 그대로 둔다

`vm create`나 `vm set`에 `--node-group`을 주면 CLI는 `placement`의 그룹과 세기만 바꾸고 `pinned`는 그대로 두며, 빈 값이면 그룹을 빼야 한다(SHALL).

#### Scenario: 고정된 VM에서 그룹을 뺀다
- **GIVEN** `placement`가 `{"pinned": true, "node_group": "gpu", "mode": "soft"}`인 VM
- **WHEN** `--node-group ""`를 준다
- **THEN** 보낼 `placement`는 `{"pinned": true}`다

#### Scenario: 세기만 준다
- **GIVEN** `--node-group`이 없는 명령
- **WHEN** `--node-group-mode soft`를 준다
- **THEN** 명령줄 해석이 실패한다

### Requirement: 웹 노드 그룹 화면은 겹침을 알리고 쓰기는 관리자에게만 보인다

`/node-groups` 화면을 열면 웹은 그룹마다 멤버·조건·아끼기를 표로 보이고 `status.overlaps`가 있으면 경고하며, 쓰기 단추는 `cluster.admin`이 있는 사용자에게만 보이고, 거절된 지우기는 무엇이 그룹을 쓰는지 풀어 보여야 한다(SHALL).

#### Scenario: 겹친 전용 그룹
- **GIVEN** `status.overlaps`에 다른 그룹 이름이 든 전용 그룹
- **WHEN** 관리자가 `/node-groups`를 연다
- **THEN** 그 행에 전용 표시와 겹침 경고가 보인다

#### Scenario: 관리자가 아닌 사용자가 연다
- **GIVEN** `cluster.admin`이 없는 `viewer`
- **WHEN** `/node-groups`를 연다
- **THEN** 목록은 보이고 만들기 단추와 행의 고치기·지우기 메뉴는 없다

#### Scenario: 쓰는 것이 있는 그룹을 지운다
- **GIVEN** 지우기에 409 `node_group_in_use`와 `details.users` `["vm/train", "gpu_pool/a100"]`로 답하는 서버
- **WHEN** 관리자가 지우기를 확인한다
- **THEN** 확인 창에 VM `train`과 GPU 풀 `a100`이 아직 쓴다는 문구가 보인다

### Requirement: 웹에서 공간 전용은 폴더에 든 그룹에만 켤 수 있다

그룹 대화상자에서 그룹에 폴더가 있을 때만 웹은 "이 공간 전용"을 켤 수 있게 하고, 새로 켜면 `reserve`를 `for` `folder`, `mode` `hard`, `weight`는 있던 값(없으면 80)으로 보내야 한다(SHALL).

#### Scenario: 폴더 없는 그룹
- **GIVEN** 폴더가 없는 그룹의 대화상자
- **WHEN** 관리자가 대화상자를 연다
- **THEN** "이 공간 전용"은 켤 수 없다

#### Scenario: 전용을 켜 저장한다
- **GIVEN** 폴더에 들고 `reserve`가 없는 그룹의 대화상자
- **WHEN** "이 공간 전용"을 켜고 저장한다
- **THEN** 보낸 `reserve`는 `{"for": "folder", "mode": "hard", "weight": 80}`이다

#### Scenario: 전용으로 저장하다 겹친다
- **GIVEN** 폴더에 든 그룹의 대화상자와 409 `node_group_overlap`으로 답하는 서버
- **WHEN** "이 공간 전용"을 켜고 저장한다
- **THEN** 어느 노드가 어느 그룹과 겹치는지 풀어 쓴 문구가 보인다

### Requirement: Terraform 리소스는 폴더를 뺀 그룹의 칸을 모두 다룬다

`orbivisor_node_group` 리소스는 `nodes`·`selector`·`auto_gpu`·`reserve`·`ha_reserve`·`description`·`metadata`를 제자리에서 바꾸는 속성으로 두고 `folder`는 두지 않아야 한다(SHALL).

#### Scenario: 그룹 리소스의 속성
- **GIVEN** 공급자의 `node_group` 종류
- **WHEN** 속성 목록을 본다
- **THEN** 위 일곱 속성이 있고 어느 것도 바꿀 때 리소스를 다시 만들지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드 그룹은 클러스터 관리자만 만들고 바꾸고 지운다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/node_groups.rs::create_node_group` `crates/orbivisor-api/src/node_groups.rs::update_node_group` `crates/orbivisor-api/src/node_groups.rs::delete_node_group` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` | 시험 |
| 노드 그룹 읽기는 그룹이 든 폴더의 권한을 따른다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz_eval.rs::object_target` | `crates/orbivisor-api/tests/node_folders.rs::workspace_node_groups_need_assign_and_keep_other_vms_out` | 시험 |
| 그룹의 칸은 정해진 모양이어야 한다 | `crates/orbivisor-types/src/gpu/group.rs::validate` | `crates/orbivisor-types/src/gpu/group.rs::group_validation_table` `crates/orbivisor-types/src/gpu/group.rs::reserve_for_folder` `crates/orbivisor-types/src/gpu/group.rs::group_wire_shape_and_defaults` | 시험 |
| 아끼기의 기본은 soft와 벌점 80이다 | `crates/orbivisor-types/src/gpu/group.rs::Reserve` | `crates/orbivisor-types/src/gpu/group.rs::group_wire_shape_and_defaults` | 시험 |
| 그룹이 가리키는 노드·GPU 풀·폴더는 있어야 한다 | `crates/orbivisor-api/src/node_groups.rs::check` `crates/orbivisor-cluster/src/folders.rs::check_write` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 모든 노드가 folder-hosts를 알 때만 호스트 폴더와 그룹의 폴더 칸을 쓴다 | `crates/orbivisor-api/src/node_groups.rs::check` `crates/orbivisor-api/src/folders.rs::create_folder` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 멤버는 손 목록과 레이블 조건을 합친 것이다 | `crates/orbivisor-types/src/gpu/group.rs::members` | `crates/orbivisor-types/src/gpu/group.rs::members_are_the_union` `crates/orbivisor-api/tests/gpu_placement.rs::the_leader_computes_group_members_and_pool_capacity` | 시험 |
| GPU 자동 멤버는 쓸 GPU가 있는 노드다 | `crates/orbivisor-types/src/gpu/group.rs::members` | `crates/orbivisor-types/src/gpu/group.rs::members_are_the_union` `crates/orbivisor-api/tests/gpu_placement.rs::the_leader_computes_group_members_and_pool_capacity` | 시험 (실기 미확인) |
| 리더가 멤버를 셈해 바뀔 때만 상태에 쓴다 | `crates/orbivisor-api/src/gpu_status.rs::tick_once` `crates/orbivisor-api/src/gpu_status.rs::run` `crates/orbivisor-api/src/gpu_status.rs::GpuStatusKeeperConfig` | `crates/orbivisor-api/tests/gpu_placement.rs::the_leader_computes_group_members_and_pool_capacity` | 시험 |
| 그룹 바꾸기는 스펙 전체를 바꾸되 폴더는 바꾸지 않는다 | `crates/orbivisor-api/src/node_groups.rs::update_node_group` | — | 코드 |
| 쓰는 것이 있는 그룹은 지우지 못한다 | `crates/orbivisor-api/src/node_groups.rs::delete_node_group` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| VM의 배치 칸은 있는 그룹만 가리킨다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-types/src/vm.rs::VmPlacement` | `crates/orbivisor-api/tests/gpu_placement.rs::rules_ha_groups_and_vm_placement_use_node_groups` | 시험 |
| VM을 그룹에 놓으려면 그 그룹의 권한이 필요하다 | `crates/orbivisor-api/src/vms.rs::check_node_group_use` `crates/orbivisor-api/src/snapshots.rs::clone_vm` | `crates/orbivisor-api/tests/node_folders.rs::workspace_node_groups_need_assign_and_keep_other_vms_out` | 시험 |
| hard로 그룹에 놓은 VM은 멤버 노드에만 놓인다 | `crates/orbivisor-api/src/scheduler.rs::gpu_step` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/ha.rs::pick` | `crates/orbivisor-api/src/scheduler.rs::gpu_step_table` `crates/orbivisor-api/tests/gpu_placement.rs::rules_ha_groups_and_vm_placement_use_node_groups` | 시험 |
| soft로 그룹에 놓은 VM은 그룹 밖 노드에서 벌점 50을 받는다 | `crates/orbivisor-api/src/placement.rs::soft` | `crates/orbivisor-api/src/scheduler.rs::gpu_vms_go_to_gpu_nodes_and_reserve_steers_others` | 시험 |
| hard 아끼기는 대상이 아닌 VM을 막는다 | `crates/orbivisor-api/src/scheduler.rs::gpu_step` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/placement.rs::hard_violations` `crates/orbivisor-types/src/gpu/group.rs::reserve_effect` | `crates/orbivisor-api/src/scheduler.rs::gpu_step_table` `crates/orbivisor-api/src/scheduler.rs::gpu_vms_go_to_gpu_nodes_and_reserve_steers_others` `crates/orbivisor-types/src/gpu/group.rs::reserve_soft_hard_labels` | 시험 |
| soft 아끼기는 대상이 아닌 VM에 벌점을 준다 | `crates/orbivisor-api/src/placement.rs::soft` `crates/orbivisor-types/src/gpu/group.rs::reserve_effect` | `crates/orbivisor-api/src/scheduler.rs::gpu_vms_go_to_gpu_nodes_and_reserve_steers_others` `crates/orbivisor-types/src/gpu/group.rs::reserve_soft_hard_labels` | 시험 |
| 공간 전용 그룹의 노드에는 그 폴더 아래의 VM만 놓인다 | `crates/orbivisor-api/src/scheduler.rs::within_folder` `crates/orbivisor-api/src/scheduler.rs::gpu_step` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::start_spec` `crates/orbivisor-api/src/placement.rs::hard_violations` | `crates/orbivisor-api/tests/node_folders.rs::workspace_node_groups_need_assign_and_keep_other_vms_out` `crates/orbivisor-types/src/gpu/group.rs::reserve_for_folder` | 시험 |
| 공간 전용은 폴더에 든 그룹에만 건다 | `crates/orbivisor-types/src/gpu/group.rs::validate` | `crates/orbivisor-api/tests/node_folders.rs::workspace_node_groups_need_assign_and_keep_other_vms_out` | 시험 |
| 관계없는 폴더의 전용 그룹끼리는 멤버가 겹치지 않는다 | `crates/orbivisor-api/src/node_groups.rs::check_overlap` `crates/orbivisor-types/src/gpu/group.rs::dedicated_overlaps` | `crates/orbivisor-api/tests/node_folders.rs::workspace_node_groups_need_assign_and_keep_other_vms_out` `crates/orbivisor-types/src/gpu/group.rs::dedicated_overlaps_skip_related_folders` | 시험 |
| 나중에 생긴 겹침은 상태에 적는다 | `crates/orbivisor-api/src/gpu_status.rs::tick_once` `crates/orbivisor-types/src/gpu/group.rs::dedicated_overlaps` | — | 코드 |
| 그룹의 HA 예약은 그룹 멤버만으로 자리를 센다 | `crates/orbivisor-api/src/scheduler.rs::ha_capacity` `crates/orbivisor-api/src/scheduler.rs::ha_room` `crates/orbivisor-api/src/vms.rs::ha_capacity_error` | `crates/orbivisor-api/tests/node_folders.rs::group_ha_reserve_counts_only_group_members` | 시험 |
| 그룹을 폴더에 넣어도 멤버 노드의 권한은 그대로다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz_eval.rs::object_target` | — | 코드 |
| 매니페스트 NodeGroup은 그룹을 GPU 풀보다 먼저 적용한다 | `crates/orbivisor-api/src/declarative/kinds/node_group.rs::NodeGroupAdapter` `crates/orbivisor-api/src/node_groups.rs::check` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::gpu_kinds_apply_in_order_and_round_trip` | 시험 |
| CLI는 준 값만 바꾸고 읽은 revision으로 보낸다 | `crates/orbivisorctl/src/node_group.rs::node_group` `crates/orbivisorctl/src/node_group.rs::set_spec` `crates/orbivisorctl/src/node_group.rs::create_spec` `crates/orbivisorctl/src/gpu.rs::put_spec_at` | `crates/orbivisorctl/src/node_group.rs::set_changes_given_values` `crates/orbivisorctl/src/node_group.rs::create_parsing_and_spec` `crates/orbivisorctl/src/node_group.rs::list_and_requests` | 시험 |
| CLI의 VM 명령은 그룹만 바꾸고 고정은 그대로 둔다 | `crates/orbivisorctl/src/gpu.rs::VmGpuArgs` `crates/orbivisorctl/src/gpu.rs::set_placement` | `crates/orbivisorctl/src/gpu.rs::vm_gpu_values_go_into_the_spec` `crates/orbivisorctl/src/cli.rs::vm_set_gpu_values_and_pinning_keep_the_node_group` | 시험 |
| 웹 노드 그룹 화면은 겹침을 알리고 쓰기는 관리자에게만 보인다 | `web/src/nodeGroups/NodeGroupsPage.tsx::NodeGroupsPage` `web/src/nodeGroups/NodeGroupsPage.tsx::inUseText` | `web/src/nodeGroups/NodeGroupsPage.test.tsx` | 시험 |
| 웹에서 공간 전용은 폴더에 든 그룹에만 켤 수 있다 | `web/src/nodeGroups/NodeGroupDialog.tsx::NodeGroupDialog` `web/src/nodeGroups/NodeGroupDialog.tsx::specOf` | `web/src/nodeGroups/NodeGroupsPage.test.tsx` | 시험 |
| Terraform 리소스는 폴더를 뺀 그룹의 칸을 모두 다룬다 | `terraform/internal/resources/kinds.go` | `terraform/internal/resources/gpu_test.go::TestGpuKindsAndVmGpuFields` | 시험 |

## 확인 메모

- **계보**: 노드 그룹은 계획 94(설계 §8), 호스트 폴더·`node_group.assign`·공간 전용·그룹 N+1은 계획 101(노드 폴더 설계 §3)에서 왔다.
- **문서와 코드의 차이**
  - `docs/guide/folders.md` "호스트 폴더와 공간 전용 노드 그룹" — 전용 그룹끼리 "지금 멤버"가 겹치면 409라고 한다 — 상대 그룹은 리더가 마지막으로 쓴 `status.members`로 본다. 앵커 `crates/orbivisor-api/src/node_groups.rs::check_overlap`.
  - 같은 절 — 공간 밖의 VM은 그룹 이름이 든 409라고만 한다 — 노드를 적지 않아 스케줄러가 고르면 409 `no_node`이고, 루트 `cluster.read`가 없으면 노드마다의 까닭도 보이지 않는다. 앵커 `crates/orbivisor-api/src/vms.rs::hide_node_reasons`.
  - `docs/guide/gpu.md` "권한" 줄과 API 표 — 노드 그룹 읽기는 루트 `cluster.read`라고 한다 — 그룹이 든 폴더를 따르는 `system.read`다. 앵커 `crates/orbivisor-api/src/authz_routes.rs::ROUTES`.
  - `docs/guide/gpu.md` "노드 그룹과 GPU 노드 아끼기"의 아끼기 표 — 대상이 `gpu`와 레이블 둘이다 — `folder`까지 셋이다. 앵커 `crates/orbivisor-types/src/gpu/group.rs::ReserveFor`.
  - `terraform/docs/resources/node_group.md` — 속성 목록에 `ha_reserve`가 없다 — 공급자에는 있다. 앵커 `terraform/internal/resources/kinds.go`.
  - CLI 도움말 `node-group create --reserve` — `folder`를 받는다고 한다 — 만들 때는 폴더를 줄 수 없어 늘 보내기 전 검사에서 실패한다. 앵커 `crates/orbivisorctl/src/node_group.rs::create_spec`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것)
  - 관리자만 만들고 바꾸고 지운다: 시험은 `POST`의 403만 본다. `PUT`과 `DELETE`의 403은 경로 표로만 확인했다.
  - 노드 그룹 읽기: 볼 수 없는 그룹이 목록에서 빠지는 것(시험의 그룹은 하나뿐이다), 조상 폴더의 권한.
  - 그룹의 칸: 시험은 타입의 오류 값만 보고 HTTP 400과 문구는 보지 않는다. `ha_reserve`는 `{"nodes": 9}`만, `metadata`는 빈 열쇠만 본다.
  - 기능 `folder-hosts`: 시험은 호스트 폴더 만들기만, 그것도 앞 판이 이 기능을 모를 때만 도는 갈래에서 본다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`). "그룹 N+1만 새 기능이 필요하다", "그룹 지우기는 기능을 보지 않는다"는 코드로만 확인했다.
  - 없는 노드의 문구(시험은 400만 본다), "없는 풀을 적는다", "노드 그룹을 담지 못하는 폴더를 적는다". 리더의 2초·30초 간격(시험은 셈 한 번을 직접 부른다).
  - "VM·배치 규칙·HA 그룹이 가리키는 그룹을 지운다": 시험은 GPU 풀이 가리키는 경우만 본다.
  - 있는 VM을 다른 그룹으로 바꾸는 요청의 권한, "권한이 없는 운영자가 그룹을 그대로 두거나 뺀다", "복제가 원본의 그룹을 물려받는다".
  - hard 그룹: "멤버가 없는 그룹", "HA 복구도 그룹 밖에 놓지 않는다". 그룹 밖 노드의 문구와 HTTP 409.
  - soft 그룹 밖 노드의 벌점이 50이라는 값: 시험은 벌점의 이름과 고른 노드만 본다.
  - hard 아끼기와 공간 전용: 코드 `gpu_reserved`·`folder_reserved`를 단언하는 시험이 없다(409, 그룹 이름, 문구만 본다). 폴더가 없는 VM, "전용 노드에 있던 꺼진 VM을 켠다", 두 "이미 도는 VM은 그대로 둔다", `spec.node` 없는 VM의 배치 후보에서 전용 노드가 빠지는 것도 시험이 없다.
  - soft 아끼기: "여러 그룹의 벌점은 더한다", "공간 전용이 soft다", 기본값이 아닌 `weight`를 벌점으로 쓰는 것.
  - "같은 폴더나 조상·자손 폴더의 그룹과 겹친다": 겹침을 셈하는 함수만 조상·자손을 시험하고 요청의 201은 보지 않는다. 겹침의 409도 hard 그룹을 만들 때만 보고, `details.node`, 바꿀 때(`PUT`), 세기가 soft인 전용 그룹은 보지 않는다.
  - "soft로 놓는 VM도 그룹 예약을 보지 않는다", "자동 조건이 같은 계획의 새 풀을 가리킨다". CLI가 `PUT`을 보내지 않는 것(시험은 오류 글만 본다), CLI의 `--description ""`가 칸을 빼는 것.
  - 매니페스트: `node-group` 경로와 같은 권한으로 거절하는 것(시험은 관리자로만 적용한다). 웹: 새로 켠 공간 전용이 있던 `weight`를 지키는 것(시험은 `reserve`가 없던 그룹의 80만 본다).
- **다루지 않는 것**
  - 기능 `gpu`를 모르는 노드가 있을 때 노드 그룹 만들기·바꾸기의 409 → `gpu-inventory`, VM의 `placement.node_group`이 쓰는 같은 기능 → `gpu-inventory`
  - 웹 VM 만들기의 노드 그룹 고르기(GPU 풀을 고른 뒤에만 나온다) → `vm-gpus`
  - 노드와 그룹을 폴더로 옮기기 → `folder-members`, 폴더 종류 → `folders`·`folder-spaces`, 노드의 유지보수 위임 → `node-maintenance`
  - 노드 조건·점수의 전체 차례 → `placement-scoring`, 규칙과 HA 그룹의 `node_group` 칸 → `placement-rules`·`ha-groups`, soft 아끼기를 바로잡는 옮기기 → `optimal-placement`
  - GPU 풀의 `select.node_group`과 풀 지우기 → `gpu-pools`, 클러스터 HA 예약 → `ha-recovery`, 매니페스트의 공통 규칙 → `declarative-apply`
- **남은 의문**
  - 폴더에 든 그룹을 내보낸 문서는 다시 적용할 수 없다(`Q-1660`).
  - `node_group.assign`을 보지 않는 길: 백업 복원(`Q-1026`), VM 만들기 전 확인(`Q-215`).
  - 폴더를 옮겨 전용 그룹이 서로 남이 될 때는 겹침을 보지 않는다(`Q-770`).
  - 클러스터에서 뺀 노드가 손 목록에 남아 있으면 그룹 바꾸기가 400이 된다(`Q-800`과 같은 뿌리).
  - 결함 의심: 웹에서 `reserve {for: folder, mode: soft}`인 그룹을 고쳐 저장하면 다른 칸만 바꿔도 `hard`가 된다. 의심하는 까닭 — 화면은 세기를 보이지 않고 바뀐다고 알리지도 않는다. 앵커 `web/src/nodeGroups/NodeGroupDialog.tsx::specOf`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: CLI `node-group create --reserve folder`는 늘 실패한다. 의심하는 까닭 — 도움말이 받는 값으로 적었는데 폴더를 줄 옵션이 없다. 폴더에 든 그룹의 `set --reserve folder`는 된다. 앵커 `crates/orbivisorctl/src/node_group.rs::create_spec`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(`Q-1711`, `gpu-pools`와 함께): GPU 풀을 지울 때 `auto_gpu.pool`로 그 풀을 가리키는 그룹을 보지 않는다. 지운 뒤 그 그룹의 자동 멤버가 빠지고, 그 칸을 고치지 않은 바꾸기는 400이다. 의심하는 까닭 — 그룹 지우기는 풀이 가리키면 막는다. 앵커 `crates/orbivisor-api/src/gpu_api.rs::delete_gpu_pool`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 그룹을 만들거나 바꾼 뒤 리더가 멤버를 쓰기 전에는 hard 아끼기와 겹침 거절이 새 멤버를 보지 않는다. 의심하는 까닭 — 문서는 전용으로 두면 다른 공간의 VM이 놓이지 않고 지금 멤버의 겹침은 409라고 한다. 앵커 `crates/orbivisor-api/src/scheduler.rs::in_node_group`, `crates/orbivisor-api/src/node_groups.rs::check_overlap`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(`Q-1713`): 노드를 정해 켠 채 배포·복제하면 레이블이 맞는 VM도 레이블 hard 아끼기 노드에서 켜지지 않고 경고와 함께 꺼진 채 만들어진다. `no_node`의 노드마다의 까닭에도 레이블이 맞는 VM에게 이 아끼기가 나올 수 있다. 의심하는 까닭 — VM 만들기·켜기는 VM의 레이블을 보는데 이 길의 검사는 빈 레이블을 넘긴다. 앵커 `crates/orbivisor-api/src/scheduler.rs::node_fits`, `crates/orbivisor-api/src/tasks/clone.rs::start_node`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 읽을 수 있는 전용 그룹이 볼 수 없는 다른 공간의 그룹과 겹치면 읽기 응답의 `status.overlaps`에 그 그룹의 이름이 든다. 의심하는 까닭 — 볼 수 없는 그룹의 조회는 404이고, 설계가 비밀이 아니라고 한 것은 노드 이름뿐이다. 앵커 `crates/orbivisor-api/src/resources.rs::list_node_groups`. 코드로만 확인, 재현하지 않음.
  - 의문(`Q-1715`): 거절도 볼 수 없는 그룹을 드러낸다. VM의 `placement.node_group`은 있는 그룹이면 403, 없는 그룹이면 400이고, 노드를 적은 요청이 전용 노드에서 거절되면 문구에 그룹 이름이 든다. 전용 그룹을 다른 폴더로 옮기다 겹치면 그 항목의 오류 글과 `details.group`에 상대 그룹의 이름이 든다(`folder-members`). 안내서는 전용 노드의 409 문구에 그룹 이름이 든다고 적지만, 볼 수 없는 그룹의 존재나 이름이 드러나도 되는지는 문서에서 찾지 못했다. 앵커 `crates/orbivisor-api/src/vms.rs::check_node_group_use`, `crates/orbivisor-api/src/node_groups.rs::check_overlap`, `crates/orbivisor-api/src/folders.rs::move_one`. 코드로만 확인, 재현하지 않음.
  - 의문(`Q-1716`): soft 아끼기를 어긴 채 도는 VM은 위반으로 보이고 리더가 옮기는데(`optimal-placement`), hard 아끼기를 어긴 채 도는 VM은 위반으로 보이지도 옮기지도 않는다. 이미 놓인 VM을 옮기지 않는 것은 API 설명에 있지만 위반을 알리지 않는 것까지 뜻한 것인지 문서에서 찾지 못했다.
