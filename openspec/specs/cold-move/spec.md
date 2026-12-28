# cold-move

> 기준 main `0f8586d5` (2026-12-28) · 도메인 mobility · 계보 계획 94, 106, 148, 175, 176, 177 · 안내서 `docs/guide/gpu.md#옮기기-이동-정책과-콜드-마이그레이션`

## Purpose

꺼서 옮기기(콜드 마이그레이션)는 VM을 끄고 같은 클러스터의 다른 노드로 배정을 바꾼 뒤 다시 켠다. 꺼진 VM은 노드만 바꾼다. GPU VM과 기밀 VM처럼
라이브로 옮길 수 없는 VM을 옮기려는 운영자가 API·CLI·웹으로 쓰고, 노드 비우기와 HA 되돌아가기도 같은 Task를 만든다. GPU 이동 정책은 그런 VM을
사람 없이 옮겨야 할 때 남길지(`block`), 꺼서 옮길지(`restart`), 끌지(`stop`)를 VM과 클러스터 설정에 정해 두는 값이다.

## Requirements

### Requirement: 꺼서 옮기기는 콜드를 밝힌 요청만 받아 Task를 만든다

API는 `POST /vms/{key}/move`의 `cold`가 `true`이고 검사를 모두 지나면 요청을 받은 노드가 맡는 Task `vm-move-cold`를 만들어 202로 답하고, `cold`가
없거나 `false`이면 400으로 거절해야 한다(SHALL).

#### Scenario: 꺼서 옮기기 요청

- **GIVEN** GPU VM `train`이 `node1`에서 돌고 `gpu2`에 GPU 자리가 있다
- **WHEN** `{"node": "gpu2", "cold": true}`로 `POST /vms/train/move`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-move-cold`, `spec.op.node`가 `gpu2`의 id인 Task다
- **AND** 감사 로그의 설명은 `cold move to gpu2`다

#### Scenario: 콜드를 밝히지 않았다

- **WHEN** `{"node": "gpu2"}`로 같은 경로를 부른다
- **THEN** 400 `invalid_request`이고 문구는 라이브로 옮기려면 `POST /vms/{key}/migrate`를 쓰라고 알린다

#### Scenario: 여럿을 함께 요청한다

- **GIVEN** 설정 `migration.send`가 기본값 2이고, `node1`에서 도는 VM 다섯을 `node2`가 모두 받을 수 있다
- **WHEN** 다섯을 모두 `node2`로 꺼서 옮긴다
- **THEN** 함께 옮기는 수로 거절하지 않고 VM마다 Task를 만들며, Task는 라이브 마이그레이션의 입장 제어 줄에 서지 않는다

### Requirement: 대상은 지금과 다른, 있는 노드다

API는 대상 노드(이름이나 id)가 없으면 404 `not_found`로, VM이 이미 배정된 노드이면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 이미 그 노드에 있다

- **GIVEN** VM `train`의 `spec.node`가 `node1`이다
- **WHEN** `{"node": "node1", "cold": true}`를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 없는 노드

- **WHEN** `{"node": "nope", "cold": true}`를 보낸다
- **THEN** 404 `not_found`다

### Requirement: 옮기는 권한은 VM의 `vm.migrate` 하나다

API는 꺼서 옮기기에 그 VM의 `vm.migrate`를 요구하고, 끄고 켜는 일을 함께 하더라도 `vm.power`나 대상 노드의 권한은 요구하지 않아야 한다(SHALL).

#### Scenario: 권한이 없다

- **GIVEN** 사용자가 VM `train`을 볼 수 있지만 `vm.migrate`가 없다
- **WHEN** `POST /vms/train/move`를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 전원 권한이 없다

- **GIVEN** 사용자가 VM `train`의 `vm.migrate`만 있고 `vm.power`가 없으며, VM은 켜져 있다
- **WHEN** `{"node": "gpu2", "cold": true}`를 보낸다
- **THEN** 권한 때문에 거절되지 않는다

### Requirement: 모든 노드가 `gpu` 기능을 알릴 때만 꺼서 옮긴다

API는 기능 `gpu`를 알리지 않은 노드가 하나라도 있으면 GPU를 쓰지 않는 VM이라도 꺼서 옮기기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 롤링 업그레이드 중이라 `gpu`를 알리지 않은 노드가 하나 있다
- **WHEN** GPU가 없는 꺼진 VM `web`을 꺼서 옮긴다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다

### Requirement: 자리 잡은 VM만 받는다

API는 VM이 템플릿이거나, 켜지는·꺼지는·옮기는 중이거나, 전원·라이브 마이그레이션·스냅샷 만들기·스냅샷 되돌리기·복제본 VM 만들기(`vm-clone`)·백업·
내보내기·핫플러그·템플릿용 에이전트 설치·꺼서 옮기기 Task가 끝나지 않았거나, 라이브 복원 중이거나, 다른 클러스터와 주고받는 중이면 꺼서 옮기기를 409로 거절해야 한다(SHALL).

#### Scenario: 템플릿

- **WHEN** 템플릿 `golden`을 꺼서 옮긴다
- **THEN** 409 `vm_is_template`이다

#### Scenario: 이미 꺼서 옮기는 중이다

- **GIVEN** VM `train`의 `vm-move-cold` Task가 `pending`이나 `running`이다
- **WHEN** 다시 꺼서 옮긴다
- **THEN** 409 `vm_busy`다

#### Scenario: 꺼지는 중이다

- **GIVEN** VM의 `spec.power`가 `stopped`인데 `status.phase`가 `stopping`이다
- **WHEN** 꺼서 옮긴다
- **THEN** 409 `vm_busy`다

#### Scenario: 라이브 복원이나 내보내기 중이다

- **WHEN** 라이브 복원 중인 VM과, `vm-export` Task가 끝나지 않은 VM을 각각 꺼서 옮긴다
- **THEN** 차례로 409 `vm_restoring`, 409 `vm_exporting`이다

#### Scenario: 템플릿용 에이전트 설치 중

- **WHEN** 같은 VM의 `vm-template-tools` 작업이 끝나기 전에 VM을 꺼서 옮긴다
- **THEN** 409 `vm_busy`로 거절한다

### Requirement: 디스크가 모두 공유 풀에 있는 VM만 꺼서 옮긴다

API는 VM의 디스크 가운데 하나라도 노드 로컬 풀에 있으면, 대상 노드에 복제본이나 같은 이름의 풀이 있더라도 꺼서 옮기기를 409
`migration_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 노드 로컬 디스크

- **GIVEN** VM `web`의 디스크 `web-root`가 노드 로컬 풀 `local`에 있다
- **WHEN** 꺼서 옮긴다
- **THEN** 409 `migration_unsupported`이고 Task를 만들지 않는다

### Requirement: 대상은 그 VM을 새로 켤 수 있는 노드여야 한다

API는 대상 노드가 VM을 새로 켤 때 스케줄러가 보는 노드 조건(온라인, 유지보수·종료 아님, 풀·네트워크·CPU·NUMA·GPU·노드 그룹 등)을 하나라도 채우지
못하면 꺼진 VM이라도 까닭의 코드가 있는 409로 거절해야 한다(SHALL).

#### Scenario: GPU 자리가 없다

- **GIVEN** `cpu1`에는 GPU가 없고, `gpu2`의 GPU 하나는 다른 VM이 쓰고 있다
- **WHEN** GPU 하나를 청한 VM을 `cpu1`이나 `gpu2`로 꺼서 옮긴다
- **THEN** 409 `insufficient_gpu`다

#### Scenario: 꺼진 VM

- **GIVEN** GPU VM `train`이 꺼져 있고 `node1`의 GPU를 도는 VM이 쓰고 있다
- **WHEN** `train`을 `node1`로 꺼서 옮긴다
- **THEN** 켜지 않을 VM이지만 409 `insufficient_gpu`다

#### Scenario: 노드 그룹과 메모리 고정

- **WHEN** 대상이 VM의 hard 노드 그룹 밖이거나, GPU 전용으로 hard 예약된 노드이거나, 다른 폴더 전용 노드이거나, GPU VM의 메모리를 오버커밋 없이 담지 못한다
- **THEN** 차례로 409 `node_group`, `gpu_reserved`, `folder_reserved`, `overcommit_memory`다

#### Scenario: 그 밖의 노드 조건

- **WHEN** 대상이 오프라인이거나 유지보수 중이거나, 기밀 VM을 켤 준비가 되지 않았다
- **THEN** 409 `no_capacity`이고 까닭은 `message`에 있다(기밀 VM이면 `not_confidential_capable`)

### Requirement: 꺼서 옮기기는 hard 배치 규칙을 넘지 못한다

API는 대상 노드가 VM의 hard 배치 규칙이나 제한된 HA 그룹을 어기면 관리자의 요청이라도 409 `placement_rule`로 거절해야 한다(SHALL).

#### Scenario: 안티 어피니티 상대가 있는 노드

- **GIVEN** `db1`과 `db2`가 hard 안티 어피니티 규칙 `db-apart`에 있고 `db2`는 `node2`에 있다
- **WHEN** 관리자가 `db1`을 `node2`로 꺼서 옮긴다
- **THEN** 409 `placement_rule`이고 `message`에 `db-apart`가 있다

#### Scenario: 규칙을 넘는 칸을 보냈다

- **WHEN** 요청에 `"force": true`를 더한다
- **THEN** 모르는 칸이라 400 `invalid_request`다

### Requirement: 켜진 VM은 꺼진 것을 확인한 뒤에만 노드를 바꾼다

`vm-move-cold` 실행기는 Task가 시작할 때 `spec.power`가 `running`인 VM이면 그 값을 `stopped`로 바꾸고, `status.phase`가 `stopped`나 `failed`가 된 것을 본
뒤에만 `spec.node`를 대상으로 바꿔야 한다(SHALL).

#### Scenario: 게스트가 종료 요청을 듣는다

- **GIVEN** VM `train`이 `node1`에서 돈다
- **WHEN** `vm-move-cold` Task가 시작한다
- **THEN** `spec.node`는 `node1`인 채 `spec.power`가 먼저 `stopped`가 된다
- **AND** `node1`이 `status.phase`를 `stopped`로 쓴 뒤 `spec.node`가 대상 노드가 된다

#### Scenario: 15분 안에 꺼지지 않는다

- **WHEN** VM이 15분 안에 `stopped`나 `failed`가 되지 않는다
- **THEN** Task는 `VM "train" did not stop in time`으로 실패하고 `spec.node`는 바뀌지 않는다

#### Scenario: Task가 시작하기 전에 켜졌다

- **GIVEN** 꺼진 VM `web`의 꺼서 옮기기를 받았고, Task가 시작하기 전에 `web`의 `spec.power`가 `running`이 됐다
- **WHEN** Task가 시작한다
- **THEN** 켜진 VM으로 다뤄 끄고, 꺼진 것을 본 뒤 노드를 바꾸고 대상에서 켠다

#### Scenario: 시작할 때 이미 대상에 있다

- **GIVEN** Task가 시작하기 전에 `spec.node`가 이미 대상 노드가 됐다
- **WHEN** Task가 시작한다
- **THEN** VM을 끄지 않고 Task를 곧바로 `succeeded`로 끝낸다

### Requirement: 켜져 있던 VM은 대상에서 켜져야 성공이다

`vm-move-cold` 실행기는 켜져 있던 VM의 `spec.node`를 대상으로, `spec.power`를 `running`으로 함께 바꾸고 VM이 실제로 `running`이 된 뒤에 Task를
성공으로 끝내야 한다(SHALL).

#### Scenario: 대상에서 켜졌다

- **GIVEN** GPU VM `train`이 `node1`에서 돌고 `gpu2`에 자리가 있다
- **WHEN** `gpu2`로 꺼서 옮긴 Task가 끝난다
- **THEN** Task는 `succeeded`이고 VM은 `spec.node`가 `gpu2`, `spec.power`와 `status.phase`가 `running`이다
- **AND** `node1`의 GPU는 풀려 다른 GPU VM이 `node1`에서 켜진다

### Requirement: 꺼진 VM은 노드만 바꾼다

`vm-move-cold` 실행기는 Task가 시작할 때 `spec.power`가 `stopped`인 VM이면 `spec.node`만 대상으로 바꾸고 켜지 않은 채 Task를 성공으로 끝내야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** VM `train`이 `gpu2`에 배정된 채 꺼져 있고 `node1`에 GPU 자리가 있다
- **WHEN** `node1`로 꺼서 옮긴다
- **THEN** Task는 `succeeded`이고 `spec.node`는 `node1`, `spec.power`는 `stopped`다

#### Scenario: 노드가 정해지지 않은 VM

- **GIVEN** 꺼진 VM `web`에 `spec.node`가 없다
- **WHEN** `node2`로 꺼서 옮긴다
- **THEN** 202로 받고, Task가 끝나면 `spec.node`는 `node2`다

### Requirement: 끈 뒤 대상을 다시 보고 안 되면 원래 노드에 둔다

`vm-move-cold` 실행기는 노드를 바꾸기 전에 대상의 노드 조건과 hard 배치 규칙을 다시 보고, 채우지 못하면 `spec.node`를 바꾸지 않은 채 켜져 있던 VM을
원래 노드에서 다시 켜고 실패해야 한다(SHALL).

#### Scenario: 끄는 동안 자리가 찼다

- **GIVEN** 켜져 있던 VM `train`을 끄는 동안 다른 VM이 `gpu2`의 마지막 GPU를 잡았다
- **WHEN** 실행기가 대상을 다시 본다
- **THEN** `spec.node`는 `node1`인 채 `spec.power`가 `running`이 되고, Task는 까닭 뒤에 `; started it on node "node1"`을 붙여 실패한다

#### Scenario: 꺼진 VM의 대상이 그사이 막혔다

- **GIVEN** 꺼진 VM의 Task가 시작하기 전에 대상이 유지보수에 들어갔다
- **WHEN** 실행기가 대상을 다시 본다
- **THEN** Task는 까닭 뒤에 `; left it on node "node1"`을 붙여 실패하고 VM은 꺼진 채 `node1`에 남는다

### Requirement: 대상에서 켜지 못하면 원래 노드에서 다시 켜고 실패한다

`vm-move-cold` 실행기는 켜져 있던 VM이 대상에서 켜기에 실패하거나 5분 안에 `running`이 되지 않으면 `spec.node`를 원래 노드로, `spec.power`를
`running`으로 되돌리고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 대상이 켜기를 포기했다

- **GIVEN** VM `infer`를 `node1`에서 `gpu2`로 꺼서 옮기는데 `gpu2`가 `cannot start the VM (test)`로 켜기를 포기한다
- **WHEN** Task가 끝난다
- **THEN** Task는 `failed`이고 오류는 `VM "infer" failed to start on node "gpu2": cannot start the VM (test); starting it again on node "node1"`이다
- **AND** VM은 `node1`에서 다시 `running`이 된다(Task는 그것을 기다리지 않고 끝난다)

#### Scenario: 5분을 넘겼다

- **WHEN** 대상이 켜기를 포기하지 않은 채 5분 안에 VM이 `running`이 되지 않는다
- **THEN** 오류의 까닭 자리는 `it did not start in time`이다

### Requirement: 끄는 동안 다시 켠 VM은 옮기지 않는다

`vm-move-cold` 실행기는 꺼지기를 기다리는 동안 VM의 `spec.power`가 다시 `running`이 된 것을 보면 노드를 바꾸지 않고 실패해야 한다(SHALL).

#### Scenario: 사용자가 끄는 중에 켰다

- **GIVEN** 꺼서 옮기기가 VM `train`이 꺼지기를 기다린다
- **WHEN** 사용자가 `train`을 켠다
- **THEN** Task는 `VM "train" was started again`으로 실패하고 실행기는 `spec.node`를 대상으로 바꾸지 않는다

### Requirement: 이동 정책은 라이브로 옮길 수 없는 VM에만 쓴다

비우기 Task와 HA 리더는 GPU 청구(`spec.gpus`)나 할당(`status.gpus`)이 있는 VM, 기밀 VM, 호스트 커널을 공유하는 일반 격리 컨테이너에만
이동 정책을 적용하고, `spec.ft`가 있는 VM은 정책 적용에서 빼야 한다(SHALL).

#### Scenario: 가리는 차례

- **WHEN** 보통 VM, 기밀 VM, GPU를 청한 기밀 VM을 가린다
- **THEN** 차례로 까닭 없음, `confidential VM`, `has GPUs`다

#### Scenario: 정책만 적은 보통 VM

- **GIVEN** GPU·기밀·컨테이너·이중화 설정이 없는 VM `web`의 `gpu_policy`가 `stop`이다
- **WHEN** `web`이 도는 노드를 비운다
- **THEN** `web`을 정책대로 끄지 않고 다른 보통 VM처럼 다룬다

#### Scenario: 커널 공유 여부에 따른 이동

- **WHEN** `container: {}`와 `container: {"isolation":"vm"}`의 이동 방식을 판정한다
- **THEN** 일반 격리는 `container` 사유로 콜드 이동만 가능하고 강한 격리는 이 제한이 없다

#### Scenario: 이중화를 설정한 VM

- **GIVEN** VM `db`에 `spec.ft`가 있다
- **WHEN** `db`의 주 노드를 비운다
- **THEN** 이동 정책을 적용하지 않고, 재보호 중이면 비우기에서 함께 쓰는 `migration_timeout` 안에서 기다린 뒤 보조에 인계를 시도한다
- **AND** `seeding`이거나 `unprotected`·`solo`의 사유가 `failed` 이외이면 기다린다. 사유가 `failed`여도 VM을 켠 뒤의 보호 시작 연속 실패가 0회이고 지금 보조를 고를 수 있으면 기다린다
- **AND** 인계할 수 없으면 `fault tolerant VM not handed over`와 까닭을 남긴다
- **AND** HA 리더는 더 우선인 노드가 돌아와도 `db`를 자동으로 되돌리지 않는다

### Requirement: VM의 이동 정책이 없으면 대상 종류에 맞는 기본값을 쓴다

스케줄러는 VM의 `gpu_policy`를 먼저 쓰고, 없으면 일반 격리 컨테이너에는 `restart`를, 나머지에는 클러스터 설정 `gpu_policy`나 그 설정을 읽을 수 없을 때의 `block`을 써야 한다(SHALL).

#### Scenario: 둘 다 없다

- **WHEN** GPU VM과 설정에 `gpu_policy`가 없다
- **THEN** 정책은 `block`이다

#### Scenario: 설정만 있다

- **GIVEN** 설정 `gpu_policy`가 `restart`이고 GPU VM `train`에는 정책이 없다
- **WHEN** `train`이 도는 노드를 비운다
- **THEN** 정책은 `restart`라 `train`이 다른 GPU 노드에서 다시 켜진다

#### Scenario: 둘 다 있다

- **WHEN** VM은 `stop`, 설정은 `restart`다
- **THEN** 정책은 `stop`이다

#### Scenario: VM에 `block`을 적었다

- **GIVEN** 설정 `gpu_policy`가 `restart`다
- **WHEN** VM의 `gpu_policy`가 `block`이다
- **THEN** 정책은 `block`이다(설정과 달리 VM에 적은 `block`은 지우지 않는다)

#### Scenario: 일반 격리 컨테이너의 노드를 비운다

- **WHEN** 클러스터 기본값이 `block`이고 일반 격리 컨테이너에는 정책이 없다
- **THEN** `restart`로 판정하고 해당 컨테이너에 직접 `block`을 지정했을 때만 이 예에서 이동을 막는다

### Requirement: 클러스터 기본 정책은 관리자가 바꾸고 `block`은 저장하지 않는다

API는 루트 `cluster.admin`이 있는 사용자의 `PATCH /settings`로만 `gpu_policy`를 `block`·`restart`·`stop` 가운데 하나로 바꾸고, `block`이면 설정에서 그
칸을 지워야 한다(SHALL).

#### Scenario: 정한 뒤 기본으로 돌린다

- **WHEN** 관리자가 `{"gpu_policy": "restart"}`를 보낸 뒤 `{"gpu_policy": "block"}`을 보낸다
- **THEN** 둘 다 200이고, 첫 답의 `spec.gpu_policy`는 `restart`, 둘째 답의 `spec`에는 `gpu_policy`가 없다

#### Scenario: 모르는 값

- **WHEN** 관리자가 `{"gpu_policy": "later"}`를 보낸다
- **THEN** 400 `invalid_request`다

### Requirement: 클러스터 기본 정책은 모든 노드가 알 때만 쓴다

API는 기능 `gpu-default-policy`를 알리지 않은 노드가 하나라도 있으면 `gpu_policy`를 담은 `PATCH /settings`를 `block`·`restart`·`stop` 가운데 무엇이든 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 롤링 업그레이드 중이라 `gpu-default-policy`를 알리지 않은 노드가 있다
- **WHEN** 새 노드에서 `orbivisorctl gpu policy restart`를 부른다
- **THEN** 409 `cluster_upgrading`으로 실패한다

### Requirement: CLI의 꺼서 옮기기는 `--cold`를 요구하고 끝까지 기다린다

CLI `orbivisorctl vm move`는 `--cold`가 없으면 요청을 보내지 않고 사용법 오류로 끝내며, 있으면 `{"node", "cold": true}`를 보내고 Task가 끝나기를
24시간까지 기다려야 한다(SHALL).

#### Scenario: 옮겨졌다

- **WHEN** `orbivisorctl vm move train svc02 --cold`를 부르고 Task가 성공한다
- **THEN** `vm train: moved to svc02 (cold)`를 출력한다

#### Scenario: `--cold`를 뺐다

- **WHEN** `orbivisorctl vm move train svc02`를 부른다
- **THEN** 서버에 요청하지 않고 필수 옵션이 없다는 오류로 끝난다

### Requirement: CLI로 클러스터 기본 정책을 보고 바꾼다

CLI `orbivisorctl gpu policy`는 값이 없으면 지금 설정(칸이 없으면 `block`)을 보이고, 값을 주면 `PATCH /settings`로 바꾼 뒤 바뀐 값을 보여야 한다(SHALL).

#### Scenario: 보기와 바꾸기

- **GIVEN** 설정에 `gpu_policy`가 없다
- **WHEN** `orbivisorctl gpu policy`와 `orbivisorctl gpu policy restart`를 차례로 부른다
- **THEN** `cluster GPU move policy: block`, `cluster GPU move policy: restart`를 출력한다
- **AND** 모르는 값 `later`는 요청을 보내지 않고 거절한다

### Requirement: 웹 GPU 화면은 관리자에게만 기본 정책을 바꾸게 한다

웹 GPU 화면은 설정을 읽을 수 있는 사용자에게 클러스터 기본 정책(칸이 없으면 `block`)을 보이고, 관리자만 바꿀 수 있게 해야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 GPU 화면에서 "Cluster default"를 `restart`로 고른다
- **THEN** `{"gpu_policy": "restart"}`를 `PATCH /settings`로 바로 보내고 고른 값의 설명을 보인다

#### Scenario: 보기만 하는 사용자

- **WHEN** viewer가 같은 화면을 연다
- **THEN** 지금 값이 보이지만 고르기는 막혀 있다

### Requirement: 웹은 콜드를 고른 옮기기를 정한 노드로만 보낸다

웹 옮기기 대화상자는 꺼진 VM이나 기밀 VM이면 콜드를 골라 둔 채 열고, 콜드에서는 자동 노드 고르기를 두지 않으며 노드 로컬 풀의 디스크가 있거나 고른 노드가 VM을
받지 못한다고 나오면 보내기를 막아야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM `web`의 옮기기 대화상자를 열어 노드 `n7`을 고르고 보낸다
- **THEN** 라이브는 막혀 있고 콜드가 골라져 있으며, `{"node": "n7", "cold": true}`를 `POST /vms/{key}/move`로 보낸다
- **AND** 노드만 바뀌고 VM은 꺼진 채라고 알린다

#### Scenario: 켜진 VM에서 콜드를 고른다

- **WHEN** 켜진 보통 VM의 대화상자에서 라이브 대신 콜드를 고른다
- **THEN** 옮기는 동안 게스트가 꺼져 있다고 알리고, 노드를 고르지 않았으면 받을 수 있는 첫 후보 노드의 id를 보낸다

#### Scenario: 노드 로컬 디스크

- **GIVEN** VM의 디스크 `web-root`가 노드 로컬 풀에 있다
- **WHEN** 콜드를 고른다
- **THEN** 그 디스크 이름과 함께 콜드로 옮길 수 없다고 보이고 보내기 단추는 막힌다

#### Scenario: 켜진 기밀 VM

- **WHEN** 켜진 기밀 VM의 대화상자를 연다
- **THEN** 라이브는 까닭과 함께 막혀 있고 콜드가 골라져 있다

#### Scenario: 꺼진 VM을 켤 수 없는 노드

- **GIVEN** 꺼진 VM `web`의 CPU 모델을 `n7`이 켤 수 없다(`GET /vms/{key}/cpu`에서 `n7`의 `can_run`이 `false`)
- **WHEN** 대화상자를 연다
- **THEN** `n7`은 까닭과 함께 고를 수 없게 보이고, 그 답을 읽는 동안에는 보내기 단추가 막힌다

### Requirement: 웹의 일괄 옮기기는 콜드로 할 수 있는 VM에만 요청을 보낸다

웹의 일괄 옮기기(VM 목록, 노드 상세의 VM 탭)는 콜드를 고르면 콜드로 옮길 수 있는 VM마다 `{"node", "cold": true}`를 `POST /vms/{key}/move`로 하나씩, 동시에
네 요청까지 보내고 나머지 VM은 까닭과 함께 빼야 한다(SHALL).

#### Scenario: 꺼진 VM만 골랐다

- **GIVEN** 노드 상세에서 꺼진 VM `off`와 `down`을 골랐고 다른 노드는 `n2` 하나다
- **WHEN** 일괄 옮기기를 열어 그대로 보낸다
- **THEN** 라이브로 옮길 VM이 없어 콜드가 골라진 채 열리고, 두 VM에 `{"node": "n2", "cold": true}`를 하나씩 보낸다

#### Scenario: 콜드로 옮길 수 없는 VM이 섞였다

- **GIVEN** 고른 VM 가운데 하나는 노드 로컬 풀에 디스크가 있고, 하나는 이미 대상 노드에 있고, 하나에는 사용자의 `vm.migrate`가 없다
- **WHEN** 콜드를 고른다
- **THEN** 세 VM은 저마다의 까닭을 보이며 빠지고 나머지 VM에만 요청을 보낸다

#### Scenario: 대상 노드 목록

- **WHEN** 일괄 옮기기의 대상 노드 목록을 연다
- **THEN** 위트니스, 오프라인·유지보수 중인 노드, macOS(HVF) 노드는 없고, 노드 상세에서 열었으면 그 노드도 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 꺼서 옮기기는 콜드를 밝힌 요청만 받아 Task를 만든다 | `crates/orbivisor-api/src/vms.rs::move_vm` `crates/orbivisor-api/src/vms.rs::VmMoveRequest` `crates/orbivisor-api/src/vms.rs::start_cold_move` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` | 시험 |
| 대상은 지금과 다른, 있는 노드다 | `crates/orbivisor-api/src/vms.rs::move_vm` `crates/orbivisor-api/src/vms.rs::start_cold_move` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` | 시험 |
| 옮기는 권한은 VM의 `vm.migrate` 하나다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vms.rs::move_vm` | — | 코드 |
| 모든 노드가 `gpu` 기능을 알릴 때만 꺼서 옮긴다 | `crates/orbivisor-api/src/vms.rs::start_cold_move` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_gpu` `crates/orbivisor-types/src/node.rs::GPU` | — | 코드 |
| 자리 잡은 VM만 받는다 | `crates/orbivisor-api/src/vms.rs::start_cold_move` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_no_export_task` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | — | 코드 |
| 디스크가 모두 공유 풀에 있는 VM만 꺼서 옮긴다 | `crates/orbivisor-api/src/vms.rs::start_cold_move` `crates/orbivisor-api/src/scheduler.rs::disk_moves` | — | 코드 |
| 대상은 그 VM을 새로 켤 수 있는 노드여야 한다 | `crates/orbivisor-api/src/vms.rs::cold_move_fits` `crates/orbivisor-api/src/scheduler.rs::vm_fits_why` `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/scheduler.rs::FitError` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` `crates/orbivisor-api/tests/confidential.rs::confidential_vm_is_never_migrated_live` | 시험 (실기 미확인) |
| 꺼서 옮기기는 hard 배치 규칙을 넘지 못한다 | `crates/orbivisor-api/src/vms.rs::cold_move_fits` `crates/orbivisor-api/src/vms.rs::VmMoveRequest` `crates/orbivisor-api/src/placement.rs::hard_violations` | — | 코드 |
| 켜진 VM은 꺼진 것을 확인한 뒤에만 노드를 바꾼다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` `crates/orbivisor-api/src/tasks/move_cold.rs::STOP_WAIT` `crates/orbivisor-api/src/tasks/snapshot.rs::is_down` | — | 코드 (실기 미확인) |
| 켜져 있던 VM은 대상에서 켜져야 성공이다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` `crates/orbivisor-api/src/tasks/move_cold.rs::place` `crates/orbivisor-api/src/tasks.rs::started_at` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` | 시험 (실기 미확인) |
| 꺼진 VM은 노드만 바꾼다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` | 시험 |
| 끈 뒤 대상을 다시 보고 안 되면 원래 노드에 둔다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` `crates/orbivisor-api/src/vms.rs::cold_move_fits` | — | 코드 (실기 미확인) |
| 대상에서 켜지 못하면 원래 노드에서 다시 켜고 실패한다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` `crates/orbivisor-api/src/tasks/move_cold.rs::START_WAIT` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` | `crates/orbivisor-api/tests/gpu_moves.rs::a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node` | 시험 (실기 미확인) |
| 끄는 동안 다시 켠 VM은 옮기지 않는다 | `crates/orbivisor-api/src/tasks/move_cold.rs::run` `crates/orbivisor-api/src/vms.rs::act_on_vm` | — | 코드 |
| 이동 정책은 라이브로 옮길 수 없는 VM에만 쓴다 | `crates/orbivisor-api/src/scheduler.rs::cold_only` `crates/orbivisor-api/src/scheduler.rs::gpu_vm` `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::being_protected` `crates/orbivisor-api/src/ha.rs::fail_back` `crates/orbivisor-api/src/tasks/drain.rs::move_gpu_vm` `crates/orbivisor-api/src/ft.rs::yield_to_partner` `crates/orbivisor-api/src/ft/keep.rs::failed_starts` `crates/orbivisor-api/src/ft/keep.rs::started_at` `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` | `crates/orbivisor-api/src/scheduler.rs::cold_only_names_gpu_and_confidential_vms` `crates/orbivisor-api/src/scheduler.rs::containers_are_moved_by_a_restart` `crates/orbivisor-api/tests/drain.rs::an_unprotected_ft_vm_stops_the_drain` `crates/orbivisor-api/tests/ha.rs::fails_back_to_a_preferred_node_that_stayed_alive` `crates/orbivisor-api/tests/drain.rs::the_drain_waits_when_the_node_for_the_second_copy_is_back` | 시험 |
| VM의 이동 정책이 없으면 대상 종류에 맞는 기본값을 쓴다 | `crates/orbivisor-api/src/scheduler.rs::gpu_policy` `crates/orbivisor-api/src/scheduler.rs::cluster_gpu_policy` `crates/orbivisor-types/src/gpu/request.rs::GpuMovePolicy` | `crates/orbivisor-api/src/scheduler.rs::gpu_policy_prefers_the_vm_then_the_cluster_default` `crates/orbivisor-api/tests/gpu_moves.rs::a_drain_uses_the_cluster_gpu_policy_when_the_vm_has_none` `crates/orbivisor-api/src/scheduler.rs::containers_are_moved_by_a_restart` | 시험 |
| 클러스터 기본 정책은 관리자가 바꾸고 `block`은 저장하지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/gpu/request.rs::GpuMovePolicy` | `crates/orbivisor-api/tests/gpu_moves.rs::a_drain_uses_the_cluster_gpu_policy_when_the_vm_has_none` | 시험 |
| 클러스터 기본 정책은 모든 노드가 알 때만 쓴다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/node.rs::GPU_DEFAULT_POLICY` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| CLI의 꺼서 옮기기는 `--cold`를 요구하고 끝까지 기다린다 | `crates/orbivisorctl/src/gpu.rs::vm_move` `crates/orbivisorctl/src/cli.rs::VmCmd` `crates/orbivisorctl/src/client.rs::MIGRATE_WAIT` | `crates/orbivisorctl/src/gpu.rs::vm_move_waits_for_the_task` | 시험 |
| CLI로 클러스터 기본 정책을 보고 바꾼다 | `crates/orbivisorctl/src/gpu.rs::gpu` `crates/orbivisorctl/src/gpu.rs::GpuCmd` | `crates/orbivisorctl/src/gpu.rs::gpu_policy_reads_and_sets_the_cluster_default` | 시험 |
| 웹 GPU 화면은 관리자에게만 기본 정책을 바꾸게 한다 | `web/src/gpu/GpuPage.tsx::MovePolicySection` | `web/src/gpu/GpuPage.test.tsx` | 시험 |
| 웹은 콜드를 고른 옮기기를 정한 노드로만 보낸다 | `web/src/vms/VmMigrateDialog.tsx::LocalMigrateDialog` `web/src/vms/actions.ts::availability` | `web/src/vms/VmMigrateDialog.test.tsx` | 시험 |
| 웹의 일괄 옮기기는 콜드로 할 수 있는 VM에만 요청을 보낸다 | `web/src/vms/VmBulkDialog.tsx::VmBulkDialog` `web/src/vms/bulk.ts::bulkReason` `web/src/vms/bulk.ts::BULK_LIMIT` | `web/src/nodes/NodeDetailPage.test.tsx` `web/src/vms/bulk.test.ts` | 시험 |

## 확인 메모

- 템플릿용 에이전트 설치와 겹치는 경우의 `vm_busy`는 공통 검사 코드로 확인했다.
- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-08-gpu-design.md` §9와 계획 94(94-5)가 `POST /vms/{key}/move`, Task `vm-move-cold`, VM의 `gpu_policy`를 만들었다.
    클러스터 기본 정책(설정 `gpu_policy`, 기능 `gpu-default-policy`, `gpu policy`, 웹 GPU 화면의 칸)은 계획 94의 남은 것으로 뒤에 더해졌다.
  - 설계 §9와 계획 94의 94-5 줄은 노드 로컬 디스크를 디스크 복사 길로 옮긴다고 적지만, 94-5 실행 기록("설계와 다른 점" ①)과 `docs/architecture.md`의 설계 차이 표가
    409 `migration_unsupported`로 바꾼 것을 의도로 적었다. 그래서 문서 차이로 세지 않는다.
  - 계획 106이 기밀 VM을 같은 길에 넣었고, 계획 148이 웹의 일괄 옮기기를 노드 상세로 넓혔으며, 계획 149가 비우기에서 꺼서 옮기기를 여럿 함께 돌게 했다(계획 106은
    관련 줄만 읽었고, 계획 149는 문서를 찾지 못해 `docs/guide/cluster.md`와 코드 주석·시험으로만 보았다).
- **실기 확인**: `docs/guide/gpu.md`의 한계 절과 계획 94는 진짜 GPU로 시험하지 않았다고 밝힌다. 계획 94의 실험실 기록(2026-12-09, GPU 없는 두 노드)에도 꺼서
  옮기기를 돌린 줄은 없다. 시험의 대상 노드는 저장소에만 있는 가짜 reconciler다.
  - 설계 175 §3과 176 §7에서 커널 공유 여부에 따른 이동 방식을 대조했다.
- **문서와 코드의 차이**:
  - 설계 §9 — 클러스터 설정은 `SettingsSpec.gpu.move_policy`다 — 코드는 최상위 칸 `gpu_policy`다.
  - `docs/architecture.md`의 설계 차이 표(GPU 줄) — 이동 정책은 VM마다만 있고 없으면 `block`이다 — 코드에는 클러스터 기본 정책(설정 `gpu_policy`)이 있다.
  - 설계 §9, `docs/guide/gpu.md` 한계 절("비우기·DPM은 정책"), `docs/architecture.md` §9.8, `gpu policy`의 도움말, 설정 칸의 설명, 웹 GPU 화면의 설명("전원 관리") — DPM도
    이동 정책을 따른다 — DPM은 정책을 읽지 않는다. 정책이 `restart`나 `stop`이어도 GPU VM이 도는 노드를 `gpu_vms`로 끄지 않는다(같은 안내서의 DRS·DPM 줄은 코드와 같다).
  - `docs/guide/vms.md`의 이동 입장 제어 절과 `docs/guide/cluster.md` — 웹의 일괄 마이그레이션은 콜드도 네 개씩 보낼 뿐이고 그 뒤의 차례는 입장 제어 줄이 정한다 — 꺼서
    옮기기는 그 줄에 서지 않아 받은 만큼 함께 돈다.
  - `crates/orbivisor-api/src/vms.rs::move_vm`의 API 설명 — 바쁘면 409 `vm_busy`다 — 라이브 복원 중이면 `vm_restoring`, 내보내는 중이면 `vm_exporting`이다.
  - `docs/guide/vms.md` 콜드 마이그레이션 — 대상에서 켜지 못하면 원래 노드에서 다시 켠다 — 노드를 바꾼 뒤 맡은 orbivisord가 다시 뜨거나 되돌리는 쓰기가 실패하면 VM은 대상
    노드에 남는다(아래 남은 의문).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 꺼서 옮기기는 콜드를 밝힌 요청만 받아 Task를 만든다: "여럿을 함께 요청한다", 감사 로그의 설명, 400의 코드와 문구(시험은 상태만 본다), 맡는 노드가 요청을 받은 노드인 것.
  - 대상은 지금과 다른, 있는 노드다: "없는 노드", 400의 코드.
  - 대상은 그 VM을 새로 켤 수 있는 노드여야 한다: "노드 그룹과 메모리 고정", "그 밖의 노드 조건"의 오프라인·유지보수와 코드 `no_capacity`(기밀 VM 시험은 409와 문구만 본다).
  - 꺼진 VM은 노드만 바꾼다: "노드가 정해지지 않은 VM".
  - 대상에서 켜지 못하면 원래 노드에서 다시 켜고 실패한다: "5분을 넘겼다".
  - 이동 정책은 라이브로 옮길 수 없는 VM에만 쓴다: "정책만 적은 보통 VM", 청구 없이 할당만 남은 VM. "이중화를 설정한 VM"의 인계 성공은 `crates/orbivisor-api/tests/ft.rs::draining_moves_the_secondary_or_hands_over`가 인계 함수를 직접 불러 확인하며, 비우기 Task부터 이어진 성공과 `solo`에서의 대기 조건은 코드로 확인했다.
  - 이동 정책은 VM, 클러스터 설정, `block` 차례로 정한다: "VM에 `block`을 적었다".
  - 클러스터 기본 정책은 관리자가 바꾸고 `block`은 저장하지 않는다: 권한, "모르는 값".
  - 클러스터 기본 정책은 모든 노드가 알 때만 쓴다: 시험은 앞 판이 `gpu-default-policy`를 모를 때만 도는 단언이다(업그레이드 시험).
    CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`).
  - CLI의 꺼서 옮기기는 `--cold`를 요구하고 끝까지 기다린다: "`--cold`를 뺐다", 24시간.
  - 웹은 콜드를 고른 옮기기를 정한 노드로만 보낸다: 콜드에 자동 노드가 없는 것(시험은 첫 후보가 가는 것만 본다), "꺼진 VM을 켤 수 없는 노드", "켜진 기밀 VM"의 대화상자
    (라이브를 막는 판정만 `web/src/vms/actions.test.ts`가 본다).
  - 웹의 일괄 옮기기는 콜드로 할 수 있는 VM에만 요청을 보낸다: 이미 대상에 있는 VM과 권한이 없는 VM을 빼는 것, 대상 노드 목록은 라이브로만 시험한다. 동시에 넷까지인 것은
    `web/src/vms/bulk.ts::runLimited`의 시험만 있다.
- **일반 편집의 이동 정책** — `web/src/vms/form/submit.ts::updateVm`은 `web/src/vms/form.ts::keepUnedited`를 거쳐 폼에서 편집하지 않는 `gpu_policy`를 유지한다(`Q-236`). GPU 전용 대화상자에서 정책을 정하는 동작과 별개다.
- **다루지 않는 것**:
  - 라이브 마이그레이션과 GPU VM·기밀 VM의 409 `gpu_live_migration_unsupported`·`confidential_live_migration_unsupported`, 옮기기 대화상자와 일괄 옮기기의 라이브 쪽 —
    `live-migration`. 노드 로컬 디스크를 대상 노드로 복사하며 옮기는 것과 대화상자의 대상 풀 고르기 — `local-disk-migration`. 라이브의 입장 제어 줄 —
    `migration-admission`. 다른 클러스터로 옮기기 — `fleet-move`, 받기 — `fleet-incoming`·`fleet-receive`
  - 비우기가 정책마다 하는 일과 그 오류 문구, 비우기 대화상자의 정책 바꾸기, 비우기가 함께 내는 꺼서 옮기기의 수 — `node-maintenance`(종료 정책 `migrate`도 같은 비우기
    Task를 만들어 정책을 따른다 — `host-shutdown`). 되돌아가기 — `ha-groups`. GPU VM이 도는 노드를 끄지 않는 것 — `dpm`. 클러스터 업그레이드의 `cold` — `cluster-upgrade`
  - 대상이 되지 못하게 하는 유지보수 — `node-maintenance`, 호스트 종료 표시 — `host-shutdown`
  - 노드 로컬 ISO의 409 `cdrom_local` — `install-media`. 오버커밋 한도를 넘는 대상 — `overcommit`. 규칙의 종류와 뜻 — `placement-rules`
  - 끄기의 차례(ACPI, 기본 60초 뒤 강제)와 전원 동작, 꺼서 옮기는 동안 웹이 전원 단추를 막는 것 — `vm-power`. UEFI 변수와 TPM 상태를 새 노드로 가져오기 — `vm-firmware`
  - Task의 줄, 제한 시간을 두지 않는 종류, 재시작으로 끊긴 Task, Task를 읽을 권한 — `tasks`
  - VM 스펙의 `gpu_policy`를 받는 조건(기능 `gpu`를 모르는 노드가 있으면 409 `cluster_upgrading`) — `gpu-inventory`
  - GPU 풀 — `gpu-pools`, GPU 자리 셈과 GPU VM의 메모리 고정 — `vm-gpus`, 노드 그룹과 예약 — `node-groups`, 기밀 VM — `confidential-vm`, 선언형 `Settings`의 `gpu_policy` —
    `declarative-apply`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음. 번호는 `openspec/README.md` 6절의 차이 대장):
  - 결함 의심: 되돌릴 때 대상에서 VM이 꺼졌는지 확인하지 않아 한 VM이 두 노드에서 함께 돌 수 있다. 지금 동작 — 5분을 넘기면 실행기는 대상에 끄기를 보내지도 기다리지도
    않고 `spec.node`와 `spec.power`를 한 번에 원래 노드·`running`으로 쓴다. 대상의 작업자는 자기 노드를 떠난 VM의 QEMU를 끄지 않고 경고만 남기며(리스가 끝난 HA VM만
    끈다), 켜기 직전에 배정을 다시 보는 것도 HA VM뿐이다. 대상이 VM을 켠 뒤 상태를 쓰지 못한 채 클러스터와 끊겼거나, 대상의 켜기 시도가 5분에 걸친 때가 그렇다. 드라이버의
    켜기 한도는 메모리를 미리 잡는 VM이면 시도마다 30초에 GiB마다 1초를 더하고 다섯 번까지 다시 하므로(쉼 1·2·4·8초), 28GiB부터 모두 합쳐 5분을 넘을 수 있다. 막이는 풀
    종류마다 다르다 — 파일 이미지는 QEMU의 이미지 잠금, 공유 LVM은 배타 활성화가 원래 노드의 켜기를 막고(이때도 대상의 QEMU는 관리 밖에서 돌고 기록은 원래 노드에서 켜는
    중으로 남는다), RBD는 이미지를 연 클라이언트를 보지 않고 배타 잠금도 걸지 않아 막는 장치를 찾지 못했다. 의심하는 까닭 — 끌 때는 꺼진 것을 확인한 뒤에만 노드를 바꾼다.
    설계 §9·계획 94·안내서는 5분 뒤 되돌려 켜는 것만 의도로 적고, 대상에 QEMU가 남는 경우는 적지 않았다. 확신 — 확인하지 않는 것은 높음, 디스크가 실제로 깨지는 것은 중간.
    앵커 — `crates/orbivisor-api/src/tasks/move_cold.rs::run`, `crates/orbivisor-reconciler/src/worker.rs::unassigned`,
    `crates/orbivisor-reconciler/src/worker.rs::ha_recheck`, `crates/orbivisor-driver/src/qemu.rs::start_timeout`,
    `crates/orbivisor-driver/src/storage/rbd.rs::activate_volume`.
  - 결함 의심: 중간에 그만두면 켜져 있던 VM이 꺼진 채 남는다. 지금 동작 — 15분 안에 꺼지지 않거나, 끈 뒤 노드를 바꾸는 쓰기가 실패하거나, 그 전에 맡은 노드의 orbivisord가
    다시 뜨면 Task만 실패하고 `stopped`로 쓴 `spec.power`를 되돌리지 않는다(실패 뒤 정리에 이 종류가 없다). VM 기록은 원래 노드에 남지만, 시간을 넘긴 쓰기는 나중에 적용될 수
    있어 그때는 Task가 실패한 뒤에 노드가 바뀌고 대상에서 켜진다. HA VM도 `power`가 `stopped`면 리더가 켜지 않는다. 의심하는 까닭 — 대상 조건이 맞지 않을 때와 대상에서
    켜지 못할 때는 다시 켜고, 제한 시간을 두지 않는 까닭으로 주석이 "VM이 꺼진 채 남는다"를 든다. 재시작의 같은 문제는 `Q-201`이다. 앵커 —
    `crates/orbivisor-api/src/tasks/move_cold.rs::run`, `crates/orbivisor-api/src/tasks.rs::start`, `crates/orbivisor-api/src/tasks.rs::cleanup`.
  - 결함 의심: 되돌리는 쓰기가 실패하면 VM이 대상 노드에 남고 켜지 못한 까닭이 사라진다. 지금 동작 — 대상에서 켜지 못해 원래 노드로 되돌리는 쓰기가 실패하면 Task는 그 쓰기
    오류만 남기고 끝난다. VM은 대상 노드에 배정된 채, 대상이 포기했으면 꺼져 있고 5분을 넘긴 때면 켜려는 상태로 남는다. 끈 뒤 대상 조건이 맞지 않아 다시 켜는 쓰기가 실패해도
    조건의 까닭이 사라지고 VM은 원래 노드에서 꺼진 채다. 의심하는 까닭 — 문서와 API 설명은 원래 노드에서 다시 켠다고만 하고, 까닭은 노드의 로그에만 있다. 앵커 —
    `crates/orbivisor-api/src/tasks/move_cold.rs::run`, `crates/orbivisor-api/src/tasks/move_cold.rs::place`.
  - 의문: 노드를 대상으로 바꾼 뒤 맡은 노드의 orbivisord가 다시 뜨면 VM은 대상에 배정된 채 켜기를 이어 가지만, 대상이 켜지 못해도 원래 노드로 되돌릴 쪽이 없다. 의도인지는
    정하지 못했다. 앵커 — `crates/orbivisor-api/src/tasks.rs::start`.
  - 결함 의심: 자리 장부가 쓰기를 거절하면 Task가 끝나지 않는다. 지금 동작 — `place`는 저장소의 모든 거절을 "다시 읽어 쓰기"로 보고 쉬지 않고 되풀이한다. 전용 CPU나
    hugepages를 쓰는 VM은 노드의 자리가 모자라면 장부가 켜는 쓰기를 거절하므로(`HostResourcesExceeded`), 검사와 쓰기 사이에 대상의 자리가 차거나 옮기는 동안 다른 VM이 원래
    노드의 자리를 잡으면 자리가 날 때까지 VM은 꺼진 채이고 저장소에 쓰기를 계속 보낸다. 의심하는 까닭 — 함수의 주석은 reconciler의 쓰기와 부딪친 때만 말하고, 켜기 API는 같은
    거절을 `no_capacity`로 다룬다. 이 Task에는 전체 제한 시간도 취소도 없다. 앵커 — `crates/orbivisor-api/src/tasks/move_cold.rs::place`,
    `crates/orbivisor-cluster/src/hosts.rs::finish`, `crates/orbivisor-api/src/vms.rs::host_full`.
  - 결함 의심: 대상에서 켜지는 동안 사용자가 끈 VM을 원래 노드에서 다시 켠다. 지금 동작 — 끄기 API는 `vm-move-cold`를 보지 않고 받고, 실행기는 `VM was stopped`를 켜기 실패로
    보아 `power`를 `running`으로 되돌린다(웹은 이 동안 끄기 단추를 막는다). 의심하는 까닭 — 끄기를 기다릴 때는 사용자의 켜기를 존중해 그만둔다. 앵커 —
    `crates/orbivisor-api/src/tasks/move_cold.rs::run`, `crates/orbivisor-api/src/tasks.rs::started_at`, `crates/orbivisor-api/src/vms.rs::act_on_vm`.
  - 의문: 원래 노드가 오프라인인 켜진 VM도 받는 것으로 보인다. 받을 때 원래 노드의 상태를 보지 않고 저장된 `status.phase`가 `running`이면 지나간다. 노드가 오프라인이 될 때 그
    노드 VM의 단계를 고치는 코드는 HA 길에서만 보였다. 그러면 VM은 `stopped`로 바뀐 채 15분 뒤 실패하고, HA VM이면 그동안 복구 대상에서도 빠진다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::start_cold_move`, `crates/orbivisor-api/src/snapshots.rs::check_settled`.
  - 의문: 꺼졌음을 본 뒤 노드를 바꾸기까지의 짧은 틈에 사용자가 VM을 켜면, 실행기는 그것을 다시 보지 않고 `spec.node`와 `spec.power`를 덮어쓴다. 꺼진 채 시작한 Task면 사용자의
    켜기가 `stopped`로 덮인다. 원래 노드가 이미 QEMU를 띄웠으면 위의 첫 항목과 같은 일이 될 수 있다. 앵커 — `crates/orbivisor-api/src/tasks/move_cold.rs::place`.
  - 결함 의심: 다른 노드에서 도는 같은 VM의 Task와 차례가 지켜지지 않는다. 지금 동작 — Task는 VM의 노드가 아니라 요청을 받은 노드가 맡고 줄은 노드마다 따로다. 받을 때의 검사는
    디스크 옮기기(`volume-move`)·크기 늘리기(`volume-resize`)·로컬 디스크 복제(`vm-replicate`)·스냅샷 지우기(`snapshot-delete`)·암호화 전환(`vm-encrypt`, `vm-decrypt`)·펌웨어
    초기화(`vm-firmware-reset`) Task를 보지 않는다. 의심하는 까닭 — 라이브 마이그레이션은 원본 노드가 맡고 크기 늘리기를 409로 막는다. 줄이 노드마다 따로인 것은
    `Q-38`·`Q-74`·`Q-179`, 거꾸로 꺼서 옮기는 중에 받는 다른 동작은 `Q-173`(암호화 전환)·`Q-211`(스냅샷)·`Q-92`(풀을 로컬로)다. 겹친 결과는 따라가지 않았다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::start_cold_move`, `crates/orbivisor-api/src/tasks.rs::queue`.
  - 결함 의심: 꺼서 옮기기 Task가 남은 VM의 라이브 마이그레이션과 지우기를 받는다. 지금 동작 — 라이브의 검사는 전원·라이브 마이그레이션·스냅샷·핫플러그 Task만, 지우기의 검사는
    라이브 마이그레이션·스냅샷·템플릿 Task만 본다. 꺼져 있는 틈에 지우면 Task는 `VM was deleted`로 실패하고, 라이브로 옮기는 중에 시작한 Task는 그 VM에 `stopped`를 쓴다. 의심하는
    까닭 — 꺼서 옮기기는 라이브 Task를 409 `vm_busy`로 막고, 웹은 이 Task가 남으면 두 옮기기를 모두 막는다. 앵커 — `crates/orbivisor-api/src/vms.rs::check_migration`,
    `crates/orbivisor-api/src/vms.rs::delete_vm`, `crates/orbivisor-api/src/snapshots.rs::check_settled`.
  - 결함 의심: 웹이 켜진 GPU VM의 옮기기를 라이브로 연다. 지금 동작 — 라이브를 막는 판정이 기밀 VM만 보고 GPU를 보지 않아, 대화상자가 라이브와 자동 노드로 열리고 미리 보기가
    409로 실패해 보내기가 막힌다. 사용자가 콜드를 직접 골라야 하고, 일괄 옮기기는 GPU VM을 라이브로 할 수 있는 VM으로 센다. 의심하는 까닭 — 같은 까닭의 기밀 VM은 막고 콜드로
    연다. 앵커 — `web/src/vms/actions.ts::availability`, `web/src/vms/VmMigrateDialog.tsx::LocalMigrateDialog`.
  - 결함 의심: 웹이 켜진 VM의 콜드를 라이브의 기준으로 막는다. 지금 동작 — `GET /vms/{key}/cpu`와 `/numa`는 켜진 VM이면 켤 때 기록한 CPU와 NUMA 모양으로 노드를 판정하고, 대화상자는
    콜드에서도 그 답으로 노드를 막는다. 의심하는 까닭 — 콜드는 대상에서 새로 켜므로 서버는 스펙으로 본다. CPU가 달라 라이브로 못 가는 VM을 웹에서는 콜드로도 보내지 못하고 CLI로는
    된다. 앵커 — `web/src/vms/VmMigrateDialog.tsx::LocalMigrateDialog`, `crates/orbivisor-api/src/cpu.rs::vm_cpu_info`, `crates/orbivisor-api/src/scheduler.rs::numa_plan`.
  - 결함 의심: 웹에서 GPU 청구만 고쳐도 VM에 `block`이 적힌다. 지금 동작 — GPU 고치기 대화상자가 정책이 없는 VM을 `block`으로 보이고 저장할 때 `gpu_policy`를 늘 함께 보내, 설정이
    `restart`여도 그 VM은 비우기를 막는다. VM의 GPU 탭도 정책이 없는 VM을 `block`으로 보인다. 의심하는 까닭 — 안내서는 "클러스터 기본"을 VM에 정책을 적지 않는 것으로 적고, 만들기
    화면은 그것을 따로 둔다. 앵커 — `web/src/gpu/GpuRequestDialog.tsx::GpuRequestDialog`, `web/src/gpu/VmGpuTab.tsx::VmGpuTab`.
  - 의문(낮음): HA 검사가 다른 노드에서 다시 켜려고 끄라고 한 VM(`status.ha.evict`)을 라이브 마이그레이션은 409로 막지만 꺼서 옮기기는 보지 않는다. 겹쳤을 때 해가 있는지는
    모른다. 앵커 — `crates/orbivisor-api/src/vms.rs::start_cold_move`.
  - `Q-388`: 409 `placement_rule`에 규칙 이름 목록(`details.rules`)이 없다. 요구사항은 `message`만 적었다.
  - `Q-17`·`Q-170`: Task 주인 표에 `VmMoveCold`도 없다. `vm.migrate`만 가진 사용자는 꺼서 옮기기를 시작하고도 그 Task를 읽지 못해, 기다리는 CLI는 Task 조회에서 실패한다.
  - `Q-361`: 업그레이드에서 `cold`를 고른 GPU VM이 정책대로 막힌다.
