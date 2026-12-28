# vmware-sync

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 72, 121 · 안내서 `docs/guide/backup.md#vcenter-일괄-이전과-따뜻한-이전`

## Purpose

VMware 이전의 동기화는 시작한 이전 계획의 VM 디스크를 vCenter·ESXi에서 Orbivisor 볼륨으로 옮긴다. 리더의 스케줄러가 한도 안에서 VM마다 Task
`vmware-sync`를 만들고, Task 하나가 회차 하나를 돈다. 꺼진 VM은 한 번 통째로 복사하고(차가운 이전), 켜진 VM은 전체 복사 뒤 바뀐 블록만 주기마다 다시
옮겨(따뜻한 이전) 전환할 때 내리는 시간을 줄인다.

## Requirements

### Requirement: 리더의 스케줄러만 계획을 진행한다

스케줄러는 15초마다 돌되 자기 노드가 리더이고 모든 노드가 기능 `vmware-migrate`를 알릴 때만 이전 계획을 보고 할 일을 만들어야 한다(SHALL).

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드에서 스케줄러의 틱이 돈다
- **THEN** 아무 Task도 만들지 않는다

#### Scenario: 리더가 바뀐다

- **GIVEN** `syncing` 항목의 `next_sync_at`이 지났고 리더가 다른 노드로 바뀌었다
- **WHEN** 새 리더의 다음 틱이 돈다
- **THEN** 앞선 커밋이 적용되기를 기다린 뒤 클러스터에 적힌 항목 상태를 읽어 그 항목의 동기화를 만든다

#### Scenario: 옛 노드가 있다

- **GIVEN** 노드 하나가 `vmware-migrate`를 알리지 않는다
- **WHEN** 틱이 돈다
- **THEN** 동기화도 정리도 만들지 않고, 그 노드가 기능을 알린 뒤의 틱에 잇는다

### Requirement: 기다린 델타를 새 전체 복사보다 먼저 한다

스케줄러는 `running` 계획에서 끝나지 않은 VMware Task가 없는 항목 가운데 주기가 지난 델타, 끊긴 복사, 아직 시작하지 않은 복사의 차례로 `vmware-sync`를
만들어야 한다(SHALL).

#### Scenario: 차례

- **GIVEN** 지금이 200이고 항목이 `pending` 하나, `copying` 하나, `next_sync_at`이 100인 `syncing` 하나다
- **WHEN** 틱이 돈다
- **THEN** `syncing`, `copying`, `pending` 차례로 Task를 만든다
- **AND** `syncing`의 Task만 `full`이 거짓이다

#### Scenario: 차례가 아닌 항목

- **WHEN** 항목이 `failed`이거나, `syncing`인데 `next_sync_at`이 500으로 남았거나 비어 있다
- **THEN** 그 항목의 Task를 만들지 않는다

#### Scenario: 되돌려진 항목

- **GIVEN** 전환이 되돌려져 `rolled-back`이고 `next_sync_at`이 지났다
- **WHEN** 틱이 돈다
- **THEN** `syncing`과 같은 차례로 델타를 만든다

#### Scenario: 멈춘 계획

- **WHEN** 계획이 `paused`다
- **THEN** 새 Task를 만들지 않는다. 이미 도는 동기화는 끝까지 간다

### Requirement: 동시 수는 계획·ESXi 호스트·대상 노드마다 지킨다

스케줄러는 끝나지 않은 `vmware-sync`와 `vmware-cutover`를 세어 계획의 `limits.max_parallel`, 같은 ESXi 호스트의 `max_per_host`, 같은 대상 노드의
`max_per_node` 가운데 하나라도 찬 항목은 이번 틱에 건너뛰어야 한다(SHALL).

#### Scenario: 계획의 동시 수

- **GIVEN** `max_parallel`이 2이고 `pending` 항목이 셋이다
- **WHEN** 틱이 돈다
- **THEN** 둘만 만든다. 이미 하나가 돌고 있으면 하나만 만든다

#### Scenario: 같은 ESXi 호스트

- **GIVEN** `max_per_host`가 1이고 두 VM이 같은 호스트에 있다
- **WHEN** 틱이 돈다
- **THEN** 하나만 만든다

#### Scenario: 대상 노드

- **GIVEN** `max_per_node`가 1이고 쓸 수 있는 노드가 둘이다
- **WHEN** `pending` 항목 둘이 차례가 된다
- **THEN** 두 노드에 하나씩 만든다

#### Scenario: 다른 계획의 Task

- **WHEN** 다른 계획의 동기화가 같은 호스트나 같은 노드에서 돌고 있다
- **THEN** 호스트와 노드의 수에 함께 센다. 계획의 동시 수에는 세지 않는다

### Requirement: 대상 노드는 한 번 정하면 바꾸지 않는다

스케줄러는 대상 노드를 항목에 적힌 노드, 계획 규칙의 노드, 대상 풀을 모두 쓸 수 있고 도는 이전 Task가 가장 적은 노드의 차례로 정하고, 새로 정한 노드는 Task를
만들기 전에 항목의 `spec.node`에 적어야 한다(SHALL).

#### Scenario: 풀을 쓸 수 있는 노드

- **GIVEN** 노드가 둘이고 대상 풀은 둘째 노드에서만 쓸 수 있다
- **WHEN** 노드를 적지 않은 항목이 차례가 된다
- **THEN** 둘째 노드에 Task를 만들고 항목에 그 노드를 적는다

#### Scenario: 적힌 노드가 오프라인이다

- **GIVEN** 항목의 `spec.node`가 오프라인이거나 유지보수 모드다
- **WHEN** 틱이 돈다
- **THEN** 다른 노드로 보내지 않고 그 항목을 건너뛴다

#### Scenario: 고르지 않는 노드

- **WHEN** 노드가 위트니스이거나 유지보수 모드이거나 오프라인이다
- **THEN** 스스로 고르는 후보에서 뺀다

#### Scenario: 쓸 수 있는 노드가 없다

- **GIVEN** 노드를 정하지 않은 `pending` 항목의 대상 풀을 쓸 수 있는 노드가 모두 오프라인이다
- **WHEN** 틱이 돈다
- **THEN** Task를 만들지 않고 항목은 `pending`으로 남는다. 항목에 까닭을 적지 않는다

### Requirement: 취소된 계획은 남긴 것이 있는 항목마다 정리를 만든다

스케줄러는 `cancelled` 계획에서 끝나지 않았고 전환하지도 않은 항목 가운데 스냅샷·CBT·대상 볼륨 같은 것을 남긴 항목에는 `vmware-cleanup`을 만들고, 남긴 것이 없는
항목은 바로 `cancelled`로 적어야 한다(SHALL).

#### Scenario: 남긴 것이 있는 항목과 없는 항목

- **GIVEN** 취소된 계획에 시작하지 않은 항목 하나와 대상 볼륨이 있는 `syncing` 항목 하나가 있다
- **WHEN** 틱이 돈다
- **THEN** 앞은 `cancelled`가 되고, 뒤에는 대상 볼륨도 지우는 `vmware-cleanup`을 만든다

#### Scenario: 도는 동기화가 있다

- **GIVEN** 취소된 계획의 항목에 끝나지 않은 `vmware-sync`가 있다
- **WHEN** 틱이 돈다
- **THEN** 그 Task가 끝날 때까지 정리를 만들지 않는다

#### Scenario: 전환한 항목

- **WHEN** 항목이 `done`이나 `cutting-over`다
- **THEN** 정리를 만들지 않는다

#### Scenario: 전환 중이던 항목이 되돌려졌다

- **GIVEN** 계획을 취소할 때 `cutting-over`이던 항목이 되돌려져 `rolled-back`이다
- **WHEN** 다음 틱이 돈다
- **THEN** 남긴 것이 있으면 `vmware-cleanup`을 만든다

#### Scenario: 정리를 돌릴 노드

- **GIVEN** 취소된 계획의 항목에 대상 볼륨이 있고 항목의 노드가 오프라인이거나 유지보수 중이다
- **WHEN** 틱이 돈다
- **THEN** 온라인이고 위트니스가 아닌 노드 가운데 id가 가장 작은 노드에 `vmware-cleanup`을 만든다
- **AND** 그런 노드가 없으면 만들지 않고, 항목의 노드가 온라인이고 유지보수가 아니면 그 노드에 만든다

#### Scenario: 정리가 거듭 실패했다

- **GIVEN** 항목의 `cleanup_failures`가 3이다
- **WHEN** 틱이 돈다
- **THEN** 정리를 더 만들지 않는다. 동기화가 세 번 실패한 것은 이 수에 들지 않는다

### Requirement: 모든 항목이 끝난 계획은 끝난 것으로 적는다

스케줄러는 `running` 계획의 항목이 하나 이상 있고 모두 `finalized`·`reverted`·`cancelled` 가운데 하나이면 계획을 `finished`로 적어야 한다(SHALL).

#### Scenario: 마지막 항목이 끝났다

- **GIVEN** `running` 계획의 항목이 모두 `cancelled`다
- **WHEN** 틱이 돈다
- **THEN** 계획의 `phase`가 `finished`가 된다

#### Scenario: 확인을 기다리는 항목

- **WHEN** 항목 하나가 전환한 뒤 `done`에 있다
- **THEN** 계획은 `running`으로 남는다

#### Scenario: 멈춘 계획

- **WHEN** `paused` 계획의 항목이 모두 끝났다
- **THEN** 계획은 `paused`로 남는다. 이어 가면 다음 틱에 `finished`가 된다

### Requirement: 회차를 시작할 때 항목과 원본 VM을 다시 본다

동기화 Task는 시작할 때 항목이 동기화할 상태가 아니거나 계획이 취소됐으면 아무것도 하지 않고 성공으로 끝내고, 원본의 VM이 없어졌거나 다른 VM이면 항목을
`failed`로 두어야 한다(SHALL).

#### Scenario: 그새 취소됐다

- **WHEN** 줄에서 기다리던 Task가 시작할 때 계획이 `cancelled`다
- **THEN** 항목이 아직 `copying`이나 `syncing`이면 Task는 `succeeded`이고 `skipped: the migration was cancelled`라는 경고가 남으며 원본에 연결하지 않는다
- **AND** 항목까지 `cancelled`이면 경고는 `skipped: vmware-vm "…" is cancelled`다

#### Scenario: VM이 없어졌다

- **WHEN** 원본의 인벤토리를 새로 읽어도 그 VM이 없다
- **THEN** `vmware_vm_gone`을 담은 오류로 실패하고 다시 시도하지 않는다

#### Scenario: 다른 VM이 되었다

- **WHEN** 같은 moref의 VM이 있지만 instanceUuid가 항목에 적힌 것과 다르다
- **THEN** `vmware_vm_replaced`를 담은 오류로 실패한다

#### Scenario: 이름이나 호스트만 바뀌었다

- **GIVEN** 회차 사이에 원본 VM의 이름이 바뀌고 다른 ESXi 호스트로 옮겨졌지만 moref와 instanceUuid는 같다
- **WHEN** 다음 동기화가 돈다
- **THEN** 같은 VM으로 보고 회차를 잇는다
- **AND** 항목의 `status.source`를 새로 적고, 스케줄러는 그 뒤로 바뀐 호스트로 `max_per_host`를 센다

### Requirement: 따뜻한 회차는 새 스냅샷 시점의 바뀐 구역만 옮긴다

동기화 Task는 따뜻한 이전의 회차마다 원본에 새 스냅샷을 만들고 앞 회차의 스냅샷을 지운 뒤, 앞 회차 뒤로 바뀐 구역만 새 스냅샷 시점의 내용으로 읽어 대상 볼륨에 써야 한다(SHALL).

#### Scenario: 첫 회차

- **GIVEN** 켜진 VM `web01`에 디스크가 둘 있다
- **WHEN** 첫 동기화가 돈다
- **THEN** 원본이 할당했다고 알린 구역을 모두 옮기고 항목은 `syncing`, `rounds`는 1이다
- **AND** 디스크마다 다음 델타의 시작점인 `change_id`를 적는다

#### Scenario: 다음 회차

- **GIVEN** 첫 회차 뒤 게스트가 두 디스크에 조금씩 썼다
- **WHEN** 다음 동기화가 돈다
- **THEN** 바뀐 블록만 읽고, 대상 볼륨의 내용은 새 스냅샷 시점의 원본과 같다
- **AND** 원본에 남은 Orbivisor 스냅샷은 하나다

#### Scenario: 회차 도중의 쓰기

- **WHEN** 스냅샷을 만든 뒤 게스트가 쓴다
- **THEN** 이번 회차에는 들지 않고 다음 회차가 옮긴다

#### Scenario: 읽는 자리

- **WHEN** 회차가 디스크를 읽는다
- **THEN** 데이터스토어 파일로 읽는 길은 앞 스냅샷을 합쳐 새 스냅샷 시점에 멈춘 기반 파일을 읽고, VDDK 길은 새 스냅샷의 moref를 넘겨 그 시점의 디스크를 연다

#### Scenario: 바뀐 것이 없다

- **GIVEN** 앞 회차 뒤로 게스트가 어느 디스크에도 쓰지 않았다
- **WHEN** 다음 동기화가 돈다
- **THEN** 대상 볼륨을 열지 않고 `rounds`를 1 올리며, 기록은 `round 2 (delta): 0 B in`으로 시작한다

### Requirement: 구역은 이어 붙이고 4 MiB 조각으로 옮긴다

동기화 Task는 옮길 구역을 합치고 사이가 256 KiB 이하인 것은 이어 읽으며, 4 MiB까지의 조각으로 나눠 디스크마다 `limits.streams_per_disk`개까지 함께 읽고 모두 0인
조각은 데이터 대신 0 쓰기로 보내야 한다(SHALL).

#### Scenario: 가까운 구역

- **WHEN** 겹치거나 맞닿은 구역, 또는 사이가 256 KiB 이하인 두 구역이 온다
- **THEN** 한 구역으로 읽는다. 그래서 읽은 바이트가 바뀐 바이트보다 많을 수 있다

#### Scenario: 큰 구역

- **WHEN** 9 MiB 구역을 옮긴다
- **THEN** 4 MiB, 4 MiB, 1 MiB의 세 조각으로 나눈다

#### Scenario: 0으로 찬 조각

- **WHEN** 읽은 조각이 모두 0이다
- **THEN** 대상에 0 쓰기를 보내 얇은 볼륨이 얇은 채로 남는다

### Requirement: 변경 추적은 꺼져 있을 때만 켜고 켰다고 먼저 적는다

동기화 Task는 따뜻한 회차에서 원본 VM의 변경 블록 추적(CBT)이 꺼져 있으면 항목에 `cbt_enabled_by_us`를 적은 뒤 켜야 한다(SHALL).

#### Scenario: 꺼져 있던 VM

- **WHEN** CBT가 꺼진 VM의 첫 회차가 돈다
- **THEN** `cbt_enabled_by_us`가 참이고 원본의 CBT가 켜진다

#### Scenario: 이미 켜져 있던 VM

- **GIVEN** 백업 제품이 CBT를 켜 두었다
- **WHEN** 첫 회차가 돈다
- **THEN** 표시를 적지 않아 뒤의 정리도 그 CBT를 끄지 않는다

### Requirement: 원본에서는 항목에 적은 스냅샷만 지운다

동기화 Task는 만든 스냅샷의 moref를 항목에 적고, 원본에서 스냅샷을 지울 때 항목에 적힌 moref만 지워야 한다(SHALL).

#### Scenario: 사용자의 스냅샷

- **GIVEN** 사용자가 원본 VM에 `backup-job` 스냅샷을 만들었다
- **WHEN** 동기화가 돈다
- **THEN** 그 스냅샷은 그대로 남는다

#### Scenario: 스냅샷의 이름

- **WHEN** 회차가 스냅샷을 만든다
- **THEN** 이름은 `orbivisor-migration-<항목 id 앞 8자>-<회차>`이고, 게스트 메모리를 담거나 파일 시스템을 정지시키지 않는다

#### Scenario: 만들고 적지 못했다

- **GIVEN** 스냅샷을 만든 뒤 moref를 적기 전에 노드가 다시 떴다
- **WHEN** 회차를 잇는다
- **THEN** 원본에서 이번 회차의 이름을 가진 스냅샷을 찾아 적고 새로 만들지 않는다

#### Scenario: 이미 지워진 스냅샷

- **WHEN** 지우려는 앞 회차의 스냅샷이 원본에 없다
- **THEN** 지운 것으로 보고 잇는다

### Requirement: 앞 스냅샷을 지우지 못하면 멈추고 다음에 그것부터 지운다

동기화 Task는 새 스냅샷을 만든 뒤 앞 스냅샷을 지우지 못하면 새 것을 `pending_snapshot`에 남긴 채 항목을 `failed`로 두고, 다음 시도에서 앞 스냅샷부터 지워야 한다(SHALL).

#### Scenario: 지우기가 실패한다

- **WHEN** 원본이 앞 스냅샷의 삭제를 거절한다
- **THEN** 항목은 한 번에 `failed`이고 `error`에 `the VM keeps two Orbivisor snapshots`가 있다

#### Scenario: 다시 한다

- **GIVEN** 원본에 Orbivisor 스냅샷이 둘 남은 `failed` 항목을 다시 하기로 `syncing`으로 돌렸다
- **WHEN** 다음 동기화가 돈다
- **THEN** 회차를 마치고 스냅샷은 하나, `pending_snapshot`은 없고 `sync_failures`는 0이다

#### Scenario: 원본의 작업이 끝나지 않는다

- **WHEN** 앞 스냅샷을 지우고 합치는 vSphere 작업이 4시간 안에 끝나지 않는다
- **THEN** 지우기가 거절된 때처럼 한 번에 `failed`가 된다

### Requirement: 다른 스냅샷이 있는 VM의 회차는 건너뛴다

동기화 Task는 따뜻한 이전의 원본 VM에 Orbivisor가 만들지 않은 스냅샷이 있으면 아무 디스크도 읽지 않고, 실패로 세지 않은 채 회차를 건너뛰어 다음 동기화를 한 주기
뒤로 적어야 한다(SHALL).

#### Scenario: 백업 제품의 스냅샷

- **GIVEN** 두 회차를 마친 VM에 `backup-job` 스냅샷이 생겼다
- **WHEN** 다음 동기화가 돈다
- **THEN** Task는 `succeeded`이고 경고에 스냅샷 이름이 있으며 `rounds`는 2로 남고 `next_sync_at`은 앞날이다

#### Scenario: 처음 검사한 뒤에 생겼다

- **WHEN** 회차가 자기 스냅샷을 만든 뒤 읽기 직전에 다시 본 VM에 다른 스냅샷이 있다
- **THEN** 읽지 않고 같은 방식으로 건너뛴다
- **AND** 그 회차에 만든 Orbivisor 스냅샷은 원본에 남고, 다른 스냅샷이 없어진 뒤의 회차가 새로 만들지 않고 그것으로 잇는다

#### Scenario: 건너뛴 회차와 경보

- **GIVEN** `task_failed` 경보 규칙이 있다
- **WHEN** 회차를 건너뛴다
- **THEN** Task가 `succeeded`라 경보가 울리지 않고, 까닭은 Task와 항목의 경고, 항목의 기록에만 남는다

#### Scenario: 차가운 이전

- **WHEN** 차가운 이전의 원본 VM에 스냅샷이 있다
- **THEN** `vmware_snapshots`를 담은 오류로 항목이 바로 `failed`가 된다

### Requirement: 변경 추적이 끊긴 디스크만 전체로 다시 복사한다

동기화 Task는 앞 회차의 `change_id`로 바뀐 구역을 물었을 때 원본이 파일 결함으로 거절하면 그 디스크만 할당된 구역 전체를 다시 복사하고 경고를 남겨야 한다(SHALL).

#### Scenario: CBT가 초기화됐다

- **GIVEN** 회차를 마친 VM의 CBT가 원본에서 초기화되고 게스트가 더 썼다
- **WHEN** 다음 동기화가 돈다
- **THEN** Task는 `succeeded`이고 `changed block tracking was reset on disk 0; copying it again in full`이라는 경고가 있다
- **AND** 대상 볼륨의 내용은 새 스냅샷 시점의 원본과 같다

### Requirement: 내용이 있던 볼륨에 전체로 복사하면 빈 곳을 0으로 쓴다

동기화 Task는 따뜻한 이전에서 이번에 새로 만들지 않은 대상 볼륨에 전체 복사를 처음부터 시작하면, 원본이 할당했다고 알린 구역의 밖을 먼저 0으로 써야 한다(SHALL).

#### Scenario: 옛 내용이 남은 볼륨

- **GIVEN** 원본에서 한 번도 쓰지 않은 구역에 해당하는 대상 볼륨의 자리에 옛 내용이 있다
- **WHEN** 그 볼륨에 전체 복사를 다시 한다
- **THEN** 끝난 뒤 볼륨의 내용은 원본 디스크와 같고 옛 내용이 없다

### Requirement: 차가운 이전은 꺼진 VM을 한 번 통째로 복사한다

동기화 Task는 차가운 이전에서 원본이 꺼져 있을 때만 스냅샷과 CBT 없이 디스크 전체를 읽어 옮기고 항목을 `ready`로 두어야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 꺼진 VM `db01`의 차가운 이전이다
- **WHEN** 동기화가 돈다
- **THEN** 항목은 `ready`이고 대상 볼륨의 내용은 원본 디스크와 같으며, 원본에 스냅샷이 없고 CBT도 켜지 않는다
- **AND** 디스크마다 복사를 시작할 때의 파일 수정 시각을 `source_mtime`에 적는다

#### Scenario: 켜진 VM

- **WHEN** 동기화를 시작할 때나 복사를 마친 뒤 원본이 켜져 있다
- **THEN** `vmware_powered_on`을 담은 오류로 항목이 바로 `failed`가 된다

#### Scenario: 수정 시각을 읽지 못한다

- **WHEN** 데이터스토어에서 파일의 수정 시각을 읽지 못한다
- **THEN** 경고만 남기고 복사한다

### Requirement: 디스크 구성이 바뀐 VM은 이어서 복사하지 않는다

동기화 Task는 원본 VM의 디스크 장치 키의 목록이 처음 적은 것과 다르거나 디스크가 작아졌으면 복사하지 않고 항목을 바로 `failed`로 두어야 한다(SHALL).

#### Scenario: 디스크를 더했다

- **GIVEN** 회차 사이에 원본 VM에 디스크가 하나 늘었고, 그 데이터스토어에 맞는 규칙이나 기본 풀이 있다
- **WHEN** 다음 동기화가 돈다
- **THEN** `error`는 `the VM's disks changed; cancel and start this VM again`이다

#### Scenario: 디스크가 작아졌다

- **WHEN** 디스크의 용량이 적힌 `capacity_bytes`보다 작다
- **THEN** `error`에 그 디스크의 번호와 `shrank`가 있다

#### Scenario: 더한 디스크의 풀이 정해지지 않는다

- **GIVEN** 회차 사이에 늘어난 디스크의 데이터스토어에 맞는 규칙도 기본 풀도 없다
- **WHEN** 다음 동기화가 돈다
- **THEN** 디스크 목록보다 풀을 먼저 정하므로 항목은 바로 `failed`이고 `error`는 `pool_unmapped:`로 시작한다

### Requirement: 커진 디스크와 파일이 없어진 대상은 전체로 다시 복사한다

동기화 Task는 원본 디스크가 커졌으면 대상 볼륨을 같은 크기로 늘리고, 대상 볼륨의 파일이 없어졌으면 다시 만든 뒤, 그 디스크만 전체로 다시 복사하고 경고를 남겨야 한다(SHALL).

#### Scenario: 디스크를 늘렸다

- **GIVEN** 20 GiB이던 원본 디스크가 30 GiB가 되었다
- **WHEN** 다음 동기화가 돈다
- **THEN** 대상 볼륨과 `capacity_bytes`가 30 GiB가 되고 경고에 `grew to 30.0 GiB`가 있다

#### Scenario: 대상 파일이 없다

- **GIVEN** 회차를 마친 항목의 대상 볼륨 파일이 풀에서 없어졌다
- **WHEN** 다음 동기화가 돈다
- **THEN** 같은 id로 볼륨을 만들고 `the target volume … was missing`이라는 경고를 남긴다

### Requirement: 대상 볼륨은 먼저 적고 만들며 전환까지 준비 중으로 둔다

동기화 Task는 첫 동기화에서 디스크마다 대상 볼륨의 id를 항목에 먼저 적은 뒤 `<대상 이름>-disk<번호>` 볼륨을 만들고, 전환 전까지 `pending`으로 두어야 한다(SHALL).

#### Scenario: 첫 동기화 뒤의 볼륨

- **GIVEN** 대상 이름이 `web01`이고 기본 풀이 `local`이다
- **WHEN** 첫 동기화가 끝난다
- **THEN** 풀 `local`에 `web01-disk0`이 있고 `phase`는 `pending`이며 레이블 `orbivisor.io/vmware-vm`의 값은 항목의 id다

#### Scenario: 복사하던 노드가 다시 뜬다

- **WHEN** 전체 복사 도중 노드의 Task 실행기가 다시 뜬다
- **THEN** 끝나지 않은 항목의 대상 볼륨은 지워지지 않고 같은 볼륨에 잇는다

#### Scenario: 이름이 이미 쓰인다

- **WHEN** 같은 이름의 볼륨이 이미 있다
- **THEN** 항목은 바로 `failed`이고 `error`는 그 볼륨의 이름을 바꾸거나 지우라고 한다

#### Scenario: 볼륨을 쓸 수 없는 노드

- **WHEN** 대상 볼륨이 다른 노드의 로컬 풀에 있거나 더는 `pending`이 아니다
- **THEN** 쓰지 않고 항목을 바로 `failed`로 둔다

### Requirement: 함께 쓰는 디스크는 한 항목만 복사한다

동기화 Task는 multi-writer 디스크를, 같은 계획에서 그 디스크의 볼륨을 이미 적어 둔 항목이 있으면 그 항목에서만, 없으면 그 디스크를 가진 끝나지도 실패하지도 않은 항목
가운데 이름이 앞인 항목에서만 복사하고, 나머지 항목은 그 디스크를 비워 둔 채 회차를 끝내야 한다(SHALL).

#### Scenario: 맡지 않은 항목이 먼저 돈다

- **GIVEN** 차가운 계획의 `mw-qa`와 `mw-qb`가 둘째 디스크를 함께 쓴다
- **WHEN** `mw-qb`를 먼저 동기화한다
- **THEN** `mw-qb`는 `ready`이고 둘째 디스크의 `volume`이 없다

#### Scenario: 맡은 항목

- **WHEN** `mw-qa`를 동기화한다
- **THEN** 둘째 디스크를 `shared`가 참인 raw 볼륨으로 복사한다

#### Scenario: 맡은 항목이 실패했다

- **GIVEN** `mw-qa`가 둘째 디스크의 볼륨을 적은 뒤 `failed`가 됐다
- **WHEN** `mw-qb`를 동기화한다
- **THEN** `mw-qb`는 그 디스크를 복사하지 않고 비워 둔다. 볼륨을 적은 항목이 다시 하기로 이어 맡는다

### Requirement: 끊긴 회차는 체크포인트부터 잇는다

동기화 Task는 512 MiB를 쓰거나 30초가 지날 때마다 대상을 디스크에 내린 뒤 디스크의 `copied_bytes`를 적고, 끊긴 회차를 다시 돌 때 그 자리부터 읽어야 한다(SHALL).

#### Scenario: 복사 도중 다시 뜬다

- **GIVEN** 16 MiB 디스크를 복사하며 체크포인트를 적었다
- **WHEN** 노드의 Task 실행기가 멈췄다가 다시 뜬다
- **THEN** 같은 Task가 이어져 체크포인트 앞은 다시 읽지 않고 `succeeded`로 끝나며, 대상의 내용은 스냅샷 시점의 원본과 같다

#### Scenario: 이미 마친 디스크

- **GIVEN** 디스크 둘 가운데 첫째를 이번 회차에 다 옮긴 뒤 끊겼다
- **WHEN** 회차를 잇는다
- **THEN** 첫째는 건너뛰고 둘째부터 옮긴다

#### Scenario: 진행률

- **GIVEN** 디스크가 둘이다
- **WHEN** 둘째 디스크의 체크포인트를 적는다
- **THEN** Task의 진행률은 단계 `copying disk 1`과 그 디스크에서 이번 회차에 옮긴 바이트·옮길 바이트다. 디스크마다 0부터 다시 센다

### Requirement: 다시 해도 같은 실패는 바로, 나머지는 세 번 만에 멈춘다

동기화 Task는 실패하면 까닭을 항목의 `error`에 적고, 로그인·권한·지문·읽기 전용 라이선스처럼 다시 해도 같은 실패이거나 연달아 3번째 실패이면 항목을 `failed`로,
아니면 상태를 그대로 두어 다음 틱에 다시 하게 해야 한다(SHALL).

#### Scenario: 읽기가 끊긴다

- **GIVEN** 첫 전체 복사 중이다
- **WHEN** 원본의 읽기가 거듭 끊겨 회차가 실패한다
- **THEN** 항목은 `copying`이고 `sync_failures`는 1이다

#### Scenario: 세 번째 실패

- **GIVEN** `sync_failures`가 2다
- **WHEN** 연결 거절로 또 실패한다
- **THEN** 항목은 `failed`이고 스케줄러가 더 만들지 않는다. 회차를 한 번 마치면 이 수는 0이 된다

#### Scenario: 권한이 모자란다

- **WHEN** 원본 사용자에게 스냅샷을 만들 권한이 없다
- **THEN** 첫 실패에 `failed`가 된다

#### Scenario: Task의 원인 코드

- **WHEN** 원본에 닿지 못하거나 원본이 로그인을 거절한다
- **THEN** Task의 `failure.code`는 각각 `vmware_unreachable`, `vmware_auth`다. 앞 스냅샷을 지우다 난 실패에는 이 코드가 붙지 않는다

#### Scenario: 원본의 작업이 한도를 넘는다

- **WHEN** 변경 추적을 켜는 작업이 10분, 또는 스냅샷을 만드는 작업이 60분 안에 끝나지 않는다
- **THEN** 실패 한 번으로 세고 Task의 `failure.code`는 `vmware_unreachable`이다

#### Scenario: 대상 풀이 준비되지 않았다

- **GIVEN** `sync_failures`가 0이고 대상 풀이 항목의 노드에 마운트되지 않았다
- **WHEN** 동기화가 연달아 세 번 돈다
- **THEN** 앞의 두 번은 상태를 그대로 두고 세 번째에 `failed`가 된다

### Requirement: 읽기 전용 라이선스의 원본은 연결에 표시한다

동기화 Task는 원본이 API 읽기 전용 라이선스(무료 ESXi)라며 거절하면 항목을 `failed`로 두고 원본 연결의 `status.restricted`를 참으로 적어야 한다(SHALL).

#### Scenario: 무료 ESXi의 따뜻한 이전

- **WHEN** 원본이 `RestrictedVersion`으로 거절한다
- **THEN** 항목은 `failed`이고 원본 연결의 `restricted`가 참이며 원본에 스냅샷이 없다

### Requirement: 오래 전환하지 않은 VM의 동기화는 멈춘다

동기화 Task는 회차를 마친 따뜻한 항목이 첫 동기화부터 `sync.stop_after_days`일이 지나도록 전환되지 않았으면 회차 대신 원본의 Orbivisor 스냅샷을 지우고 다음 동기화를
비워야 한다(SHALL).

#### Scenario: 14일이 지났다

- **GIVEN** `stop_after_days`가 14이고 `syncing` 항목의 `started_at`이 14일 전이다
- **WHEN** 다음 동기화가 돈다
- **THEN** `next_sync_at`과 스냅샷이 비고, `synchronization stopped: not cut over within 14 days`로 시작하는 경고가 남는다
- **AND** 디스크의 `change_id`는 남아, 다시 시작하면 전체가 아니라 멈춘 뒤 바뀐 구역부터 옮긴다

#### Scenario: 멈추지 않는 계획

- **WHEN** `stop_after_days`가 0이다
- **THEN** 기간으로 멈추지 않는다

#### Scenario: 멈추다 스냅샷을 지우지 못한다

- **GIVEN** 기간이 지난 항목이고 `sync_failures`가 0이다
- **WHEN** 멈추려고 스냅샷을 지우는데 원본이 지금 상태에서는 할 수 없다고 거절한다
- **THEN** 멈춤이 끝나지 않고 실패 한 번으로 센다. 연달아 세 번이면 `failed`가 된다

### Requirement: 대역 한도는 동시 수로 나눈 몫만 쓴다

동기화 Task는 계획에 `limits.bandwidth_mib_s`가 있으면 그 값을 `max_parallel`로 나눈 속도를 넘지 않게 쉬어 가며 옮겨야 한다(SHALL).

#### Scenario: 동시 수보다 적게 돈다

- **GIVEN** `bandwidth_mib_s`가 100이고 `max_parallel`이 4다
- **WHEN** Task 하나만 돈다
- **THEN** 그 Task는 25 MiB/s까지만 쓴다

### Requirement: 600초 동안 나아가지 않는 복사는 실패한다

동기화 Task는 조각 하나의 읽기나 쓰기가 600초 안에 끝나지 않으면 회차를 실패로 끝내야 한다(SHALL).

#### Scenario: 아주 느린 읽기

- **WHEN** 데이터는 60초 안에 조금씩 오지만 디스크 0의 한 조각을 다 읽는 데 600초가 지난다
- **THEN** `no progress reading disk 0 for 600s`로 실패하고, 다음 시도는 마지막 체크포인트부터 한다

#### Scenario: 원본이 답하지 않는다

- **GIVEN** 데이터스토어 파일로 읽는 길이고, 원본이 연결은 받지만 읽기 요청에 답하지 않는다
- **WHEN** 한 조각을 읽는다
- **THEN** 600초를 기다리지 않고 요청마다 60초에 끊는다. 세 번 해 보는 단독 ESXi는 약 180초, ESXi 호스트로 세 번, vCenter로 세 번 해 보는 vCenter는 약 360초 뒤 실패한다
- **AND** `error`는 `cannot connect to vSphere: timed out`으로 시작하고 Task의 `failure.code`는 `vmware_unreachable`이다

### Requirement: 회차를 마치면 다음 시각과 예상 내릴 시간을 적는다

동기화 Task는 회차를 마치면 항목의 `rounds`를 1 올리고 `last_sync_at`과 기록을 남기며, 따뜻한 이전이면 `next_sync_at`을 한 주기 뒤로, 둘째 회차부터는 `estimate_s`를
마지막 델타의 바이트를 이번에 잰 속도로 나눈 초로 적어야 한다(SHALL).

#### Scenario: 델타를 마쳤다

- **GIVEN** 계획의 `sync.interval_min`이 60이다
- **WHEN** 둘째 회차가 끝난다
- **THEN** `rounds`는 2, `next_sync_at`은 60분 뒤이고 `estimate_s`가 있다
- **AND** 기록에 `round 2 (delta):`로 시작하는 줄이 있다

#### Scenario: 첫 회차

- **WHEN** 첫 전체 복사가 끝난다
- **THEN** `estimate_s`는 없다

#### Scenario: 차가운 이전

- **WHEN** 차가운 회차가 끝난다
- **THEN** `next_sync_at`이 없어 다음 회차가 돌지 않는다

### Requirement: 디스크는 ESXi 호스트에서 바로 읽고 안 되면 vCenter로 읽는다

동기화 Task는 VDDK를 쓰지 않는 원본이 vCenter이고 vCenter가 VM의 ESXi 호스트와 그 인증서를 알려 주면 범위마다 받은 일회용 티켓으로 그 호스트의 데이터스토어 파일을 바로
읽고, 호스트가 티켓을 거절하거나 닿지 않거나 인증서가 vCenter가 알린 것과 다르면 경고를 남기고 vCenter를 거쳐 읽어야 한다(SHALL).

#### Scenario: 바로 읽는다

- **WHEN** vCenter 원본의 디스크를 읽는다
- **THEN** 모든 범위 읽기가 티켓을 들고 ESXi 호스트로 간다

#### Scenario: 티켓이 거절된다

- **WHEN** 호스트가 티켓을 거절한다
- **THEN** 같은 범위를 vCenter에서 읽고 `refused the service ticket`이라는 경고를 남긴다

#### Scenario: 단독 ESXi

- **WHEN** 원본이 vCenter가 아닌 ESXi다
- **THEN** 로그인한 세션으로 그 호스트에서 읽는다

#### Scenario: 읽기가 끊긴다

- **WHEN** 단독 ESXi에서, 또는 vCenter를 거쳐 읽을 때 범위 읽기가 끊기거나 5xx로 답한다
- **THEN** 같은 범위를 모두 세 번까지 해 본 뒤에 실패한다

#### Scenario: 호스트로 바로 읽기가 끊긴다

- **WHEN** ESXi 호스트로 바로 읽는 범위가 세 번 끊긴다
- **THEN** `cannot reach the ESXi host`라는 경고를 남기고 같은 범위를 vCenter에서 다시 세 번까지, 모두 여섯 번까지 해 본다
- **AND** 호스트가 세 번 모두 5xx로 답하면 vCenter로 내려가지 않고 실패한다

#### Scenario: 호스트를 알 수 없다

- **WHEN** vCenter의 인벤토리에 VM의 호스트나 그 호스트의 인증서가 없다
- **THEN** 처음부터 vCenter를 거쳐 읽고 경고를 남기지 않는다

### Requirement: VDDK 길은 비밀번호를 인자로 넘기지 않는다

동기화 Task는 원본 연결이 VDDK를 쓰면 노드의 nbdkit을 디스크마다 하나씩 띄워 읽고, 원본의 비밀번호를 명령줄 인자가 아니라 표준 입력으로 주어야 한다(SHALL).

#### Scenario: nbdkit의 인자

- **WHEN** VDDK 길로 디스크를 연다
- **THEN** 인자에는 `password=-`만 있고 비밀번호가 없다
- **AND** 소켓은 0700 디렉터리에 두고, 디스크를 다 읽거나 읽다가 실패하면 프로세스와 디렉터리를 치운다

#### Scenario: 노드에 nbdkit이 없다

- **WHEN** 노드 설정 `[vmware]`에 `nbdkit`이 없거나 VDDK 라이브러리의 자리가 어디에도 없다
- **THEN** 항목은 바로 `failed`이고 `error`가 없는 설정의 이름을 알린다

#### Scenario: nbdkit이 뜨다 끝난다

- **WHEN** nbdkit이 소켓을 열기 전에 끝난다
- **THEN** 회차는 다시 할 수 있는 실패이고, nbdkit이 표준 오류에 쓴 글의 끝 4 KiB가 거르지 않은 채 Task의 오류와 항목의 `error`에 실린다

#### Scenario: nbdkit이 소켓을 열지 않는다

- **WHEN** nbdkit이 떠 있지만 30초 안에 소켓을 열지 않는다
- **THEN** 프로세스와 디렉터리를 치우고 `did not open its socket in time`이라는 다시 할 수 있는 실패로 끝낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 리더의 스케줄러만 계획을 진행한다 | `crates/orbivisor-api/src/vmware_scheduler.rs::tick` `crates/orbivisor-api/src/vmware_scheduler.rs::VmwareSchedulerConfig` | — | 코드 |
| 기다린 델타를 새 전체 복사보다 먼저 한다 | `crates/orbivisor-api/src/vmware_scheduler.rs::plan` | `crates/orbivisor-api/src/vmware_scheduler.rs::deltas_go_first_then_resumes_then_new_copies` | 시험 |
| 동시 수는 계획·ESXi 호스트·대상 노드마다 지킨다 | `crates/orbivisor-api/src/vmware_scheduler.rs::plan` `crates/orbivisor-api/src/vmware_scheduler.rs::counts_toward_limits` | `crates/orbivisor-api/src/vmware_scheduler.rs::limits_count_running_tasks_per_migration_host_and_node` | 시험 |
| 대상 노드는 한 번 정하면 바꾸지 않는다 | `crates/orbivisor-api/src/vmware_scheduler.rs::plan` `crates/orbivisor-api/src/vmware_scheduler.rs::act` `crates/orbivisor-api/src/vmware_scheduler.rs::item_pools` | `crates/orbivisor-api/src/vmware_scheduler.rs::nodes_must_be_online_and_see_the_pools` `crates/orbivisor-api/src/vmware_scheduler.rs::pools_come_from_overrides_rules_and_the_default` | 시험 |
| 취소된 계획은 남긴 것이 있는 항목마다 정리를 만든다 | `crates/orbivisor-api/src/vmware_scheduler.rs::plan` `crates/orbivisor-api/src/vmware_scheduler.rs::holds_something` `crates/orbivisor-api/src/vmware_scheduler.rs::act` | `crates/orbivisor-api/src/vmware_scheduler.rs::cancelled_plans_clean_up_and_finished_plans_finish` `crates/orbivisor-api/tests/vmware_sync.rs::the_scheduler_copies_syncs_and_cleans_up_cancelled_plans` | 시험 |
| 모든 항목이 끝난 계획은 끝난 것으로 적는다 | `crates/orbivisor-api/src/vmware_scheduler.rs::plan` `crates/orbivisor-api/src/vmware_scheduler.rs::act` | `crates/orbivisor-api/src/vmware_scheduler.rs::cancelled_plans_clean_up_and_finished_plans_finish` | 시험 |
| 회차를 시작할 때 항목과 원본 VM을 다시 본다 | `crates/orbivisor-api/src/tasks/vmware.rs::run_sync` `crates/orbivisor-api/src/tasks/vmware.rs::open_run` | — | 코드 (실기 미확인) |
| 따뜻한 회차는 새 스냅샷 시점의 바뀐 구역만 옮긴다 | `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` `crates/orbivisor-api/src/tasks/vmware.rs::copy_disk` `crates/orbivisor-api/src/vmware/cbt.rs::changed_areas` `crates/orbivisor-api/src/vmware/reader.rs::vddk_args` | `crates/orbivisor-api/tests/vmware_sync.rs::warm_rounds_copy_changed_blocks_and_match_the_source` `crates/orbivisord/tests/vmware_migration.rs::warm_migration_syncs_deltas_cuts_over_and_reverts` | 시험 (실기 미확인) |
| 구역은 이어 붙이고 4 MiB 조각으로 옮긴다 | `crates/orbivisor-api/src/tasks/vmware.rs::pump` `crates/orbivisor-api/src/vmware/cbt.rs::merge` `crates/orbivisor-api/src/vmware/cbt.rs::coalesce` `crates/orbivisor-api/src/vmware/cbt.rs::chunks` | `crates/orbivisor-api/src/vmware/cbt.rs::merges_overlapping_and_adjacent_areas` `crates/orbivisor-api/src/vmware/cbt.rs::coalesces_areas_with_small_gaps` `crates/orbivisor-api/src/vmware/cbt.rs::splits_areas_into_chunks` `crates/orbivisor-api/src/vmware/cbt.rs::detects_zero_chunks` | 시험 |
| 변경 추적은 꺼져 있을 때만 켜고 켰다고 먼저 적는다 | `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` | `crates/orbivisor-api/tests/vmware_sync.rs::warm_rounds_copy_changed_blocks_and_match_the_source` | 시험 (실기 미확인) |
| 원본에서는 항목에 적은 스냅샷만 지운다 | `crates/orbivisor-api/src/tasks/vmware.rs::remove_ours` `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` `crates/orbivisor-types/src/vmware.rs::snapshot_name` `crates/orbivisor-api/src/vmware/client.rs::create_snapshot` | — | 코드 (실기 미확인) |
| 앞 스냅샷을 지우지 못하면 멈추고 다음에 그것부터 지운다 | `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` `crates/orbivisor-api/src/vmware/client.rs::SNAPSHOT_REMOVE_LIMIT` | `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` | 시험 (실기 미확인) |
| 다른 스냅샷이 있는 VM의 회차는 건너뛴다 | `crates/orbivisor-api/src/tasks/vmware.rs::run_sync` `crates/orbivisor-api/src/tasks/vmware.rs::skip_round` `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` | `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` | 시험 (실기 미확인) |
| 변경 추적이 끊긴 디스크만 전체로 다시 복사한다 | `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` `crates/orbivisor-api/src/vmware/mod.rs::from_fault` | `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` | 시험 (실기 미확인) |
| 내용이 있던 볼륨에 전체로 복사하면 빈 곳을 0으로 쓴다 | `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` `crates/orbivisor-api/src/tasks/vmware.rs::write_gaps` | `crates/orbivisor-api/tests/vmware_cutover.rs::a_full_copy_over_an_old_target_zeroes_the_gaps` | 시험 (실기 미확인) |
| 차가운 이전은 꺼진 VM을 한 번 통째로 복사한다 | `crates/orbivisor-api/src/tasks/vmware.rs::run_sync` `crates/orbivisor-api/src/tasks/vmware.rs::cold_round` `crates/orbivisor-api/src/tasks/vmware.rs::flat_mtime` | `crates/orbivisor-api/tests/vmware_sync.rs::cold_copies_a_powered_off_vm_without_snapshots` | 시험 (실기 미확인) |
| 디스크 구성이 바뀐 VM은 이어서 복사하지 않는다 | `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks` `crates/orbivisor-api/src/vmware_migrations/plan.rs::disk_volumes` | — | 코드 (실기 미확인) |
| 커진 디스크와 파일이 없어진 대상은 전체로 다시 복사한다 | `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks` `crates/orbivisor-api/src/tasks/vmware.rs::restart_disk` | — | 코드 (실기 미확인) |
| 대상 볼륨은 먼저 적고 만들며 전환까지 준비 중으로 둔다 | `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks` `crates/orbivisor-api/src/vmware_migrations/plan.rs::disk_volumes` `crates/orbivisor-api/src/tasks.rs::vmware_target_alive` | `crates/orbivisor-api/tests/vmware_sync.rs::warm_rounds_copy_changed_blocks_and_match_the_source` `crates/orbivisor-api/tests/vmware_sync.rs::a_restart_resumes_from_the_checkpoint_and_keeps_the_volumes` | 시험 |
| 함께 쓰는 디스크는 한 항목만 복사한다 | `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks` `crates/orbivisor-api/src/vmware_migrations/plan.rs::shared_owner` `crates/orbivisor-api/src/vmware_migrations/plan.rs::shared_copier` | `crates/orbivisor-api/tests/vmware_cutover.rs::multi_writer_disks_become_one_shared_volume` | 시험 (실기 미확인) |
| 끊긴 회차는 체크포인트부터 잇는다 | `crates/orbivisor-api/src/tasks/vmware.rs::pump` `crates/orbivisor-api/src/tasks/vmware.rs::CHECKPOINT_BYTES` `crates/orbivisor-api/src/tasks.rs::start` | `crates/orbivisor-api/tests/vmware_sync.rs::a_restart_resumes_from_the_checkpoint_and_keeps_the_volumes` | 시험 (실기 미확인) |
| 다시 해도 같은 실패는 바로, 나머지는 세 번 만에 멈춘다 | `crates/orbivisor-api/src/tasks/vmware.rs::record_failure` `crates/orbivisor-api/src/tasks/vmware.rs::SyncError` `crates/orbivisor-types/src/vmware.rs::MAX_SYNC_FAILURES` `crates/orbivisor-api/src/vmware/client.rs::RECONFIG_LIMIT` `crates/orbivisor-api/src/vmware/client.rs::SNAPSHOT_CREATE_LIMIT` | `crates/orbivisor-api/src/tasks/vmware.rs::vsphere_errors_split_into_retry_and_permanent` `crates/orbivisor-api/tests/vmware_sync.rs::a_restart_resumes_from_the_checkpoint_and_keeps_the_volumes` | 시험 |
| 읽기 전용 라이선스의 원본은 연결에 표시한다 | `crates/orbivisor-api/src/tasks/vmware.rs::sync` `crates/orbivisor-api/src/tasks/vmware.rs::mark_restricted` | `crates/orbivisor-api/tests/vmware_sync.rs::a_restricted_host_fails_the_item_and_marks_the_source` | 시험 (실기 미확인) |
| 오래 전환하지 않은 VM의 동기화는 멈춘다 | `crates/orbivisor-api/src/tasks/vmware.rs::run_sync` `crates/orbivisor-api/src/tasks/vmware.rs::stop_syncing` | — | 코드 (실기 미확인) |
| 대역 한도는 동시 수로 나눈 몫만 쓴다 | `crates/orbivisor-api/src/tasks/vmware.rs::pump` | — | 코드 |
| 600초 동안 나아가지 않는 복사는 실패한다 | `crates/orbivisor-api/src/tasks/vmware.rs::pump` `crates/orbivisor-api/src/tasks/vmware.rs::STALL` `crates/orbivisor-api/src/vmware/http.rs::IDLE_TIMEOUT` `crates/orbivisor-api/src/vmware/reader.rs::FolderReader` | — | 코드 |
| 회차를 마치면 다음 시각과 예상 내릴 시간을 적는다 | `crates/orbivisor-api/src/tasks/vmware.rs::finish_round` `crates/orbivisor-api/src/tasks/vmware.rs::sync_every` | `crates/orbivisor-api/tests/vmware_sync.rs::warm_rounds_copy_changed_blocks_and_match_the_source` | 시험 |
| 디스크는 ESXi 호스트에서 바로 읽고 안 되면 vCenter로 읽는다 | `crates/orbivisor-api/src/tasks/vmware.rs::open_readers` `crates/orbivisor-api/src/vmware/reader.rs::FolderReader` | `crates/orbivisor-api/tests/vsphere.rs::refused_tickets_fall_back_to_vcenter_and_cut_reads_are_retried` `crates/orbivisor-api/tests/vsphere.rs::standalone_esxi_reads_with_the_session_and_free_esxi_refuses_writes` `crates/orbivisor-api/tests/vmware_sync.rs::warm_rounds_copy_changed_blocks_and_match_the_source` | 시험 (실기 미확인) |
| VDDK 길은 비밀번호를 인자로 넘기지 않는다 | `crates/orbivisor-api/src/tasks/vmware.rs::open_readers` `crates/orbivisor-api/src/vmware/reader.rs::vddk_args` `crates/orbivisor-api/src/vmware/reader.rs::NbdkitReader` | `crates/orbivisor-api/src/vmware/reader.rs::vddk_arguments_never_carry_the_password` `crates/orbivisor-api/src/vmware/reader.rs::nbdkit_that_cannot_start_reports_why_and_cleans_up` | 시험 (실기 미확인) |

## 확인 메모

- **계보**
  - 계획 72가 스케줄러와 동기화 Task를 만들었다. 설계는 `docs/superpowers/specs/2026-11-25-vmware2-design.md`의 4절, 9절이고, 같은 문서 18절의 "스테이지 4"·"리뷰 1"·
    "리뷰 2"가 9절을 여러 곳 고쳤다(기간으로 멈추는 자리, 차가운 이전의 읽기, 대역 나누기, 회차 중 생긴 스냅샷, 빈 곳의 0 쓰기, 정리 실패 수). 계획 121이 함께 쓰는 디스크를
    한 항목만 복사하는 것을 더했다.
  - 이 capability는 `vmware-migration`에서 나뉘었다. 다른 스펙이 `vmware-migration`으로 가리키는 동기화와 디스크 읽기는 여기에 있다.
- **실기 미확인의 까닭**: `docs/guide/backup.md`의 "실제 vCenter에서 손으로 확인하기"와 "한계."가 실험실에 vCenter·ESXi가 없어 가짜 vSphere와 vcsim으로만 시험했다고 적었다.
  호스트 티켓, 켜진 VM의 기반 파일 읽기, 합치기, VDDK는 손 확인이 처음 보는 것이라고도 적었다. 원본 vSphere를 부르는 흐름에만 붙였다.
- **문서와 코드의 차이**
  - 안내서 "한도." — 다른 스냅샷 때문에 건너뛴 회차는 스냅샷을 지우면 다음 주기에 잇는다 — 아직 시작하지 않은(`pending`) 항목은 주기를 기다리지 않고 틱마다 다시 본다(아래 남은 의문).
    `crates/orbivisor-api/src/vmware_scheduler.rs::plan`
  - 안내서 "한도." — 14일 동안 전환하지 않으면 동기화를 멈춘다 — 그 날수는 동기화 Task가 돌 때만 보므로 멈추지 않는 때가 있다(아래 남은 의문).
    `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`
  - 설계 9.5절 — 합치는 도중에 다시 뜨면 그 vSphere Task를 다시 기다린다 — 코드는 앞 Task를 찾지 않고 스냅샷 지우기를 새로 부른다. `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`
  - 설계 9.2절 — 스냅샷 설명에 계획 이름과 클러스터 이름을 넣는다 — 코드는 계획 이름과 회차만 넣는다. `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`
  - `VmwareSyncDisk.file`의 설명(API 문서에 나간다) — 기반 flat 파일이다 — 실제 값은 디스크립터 파일(`[ds] web/web.vmdk`)이고 flat 파일은 읽을 때 디스크립터에서 찾는다.
    `crates/orbivisor-types/src/vmware.rs::VmwareSyncDisk`
  - 설계 9.4절 — 진행률의 단계는 `snapshot`·`copying`·`consolidating`이다 — 코드는 디스크를 옮길 때 `copying disk <번호>`만 적는다. 변경 추적 켜기, 스냅샷 만들기, 합치기를 기다리는 동안
    새 진행률이 없다(18절은 복사 단계의 꼴만 고쳤다). `crates/orbivisor-api/src/tasks/vmware.rs::pump`
  - 설계 9.5절과 18절 — 멈춤 한도는 바이트가 10분 늘지 않는 것 하나다 — 데이터스토어 파일로 읽는 길은 답이 60초 없으면 먼저 끊고 세 번(호스트로 바로 읽던 때는 여섯 번) 만에 실패한다.
    `crates/orbivisor-api/src/vmware/http.rs::IDLE_TIMEOUT`
  - 안내서 "multi-writer 디스크" — 끝나지 않은 같은 디스크 항목 가운데 이름이 앞인 항목이 복사한다 — 이미 볼륨을 적은 항목이 있으면 이름과 상태(실패 포함)를 보지 않고 그 항목이 맡고, 아직 없을 때는
    실패한 항목도 고르지 않는다. `crates/orbivisor-api/src/vmware_migrations/plan.rs::shared_owner`
- **시험이 없는 시나리오**
  - 기다린 델타를 새 전체 복사보다 먼저 한다: "되돌려진 항목". "멈춘 계획"의 도는 동기화가 끝까지 가는 것.
  - 동시 수는 계획·ESXi 호스트·대상 노드마다 지킨다: "다른 계획의 Task".
  - 따뜻한 회차는 새 스냅샷 시점의 바뀐 구역만 옮긴다: "회차 도중의 쓰기", "읽는 자리"의 VDDK, "바뀐 것이 없다".
  - 앞 스냅샷을 지우지 못하면 멈추고 다음에 그것부터 지운다: "원본의 작업이 끝나지 않는다".
  - 변경 추적이 끊긴 디스크만 전체로 다시 복사한다: 그 디스크만 다시 복사하는 것(시험은 두 디스크를 함께 초기화한다).
  - 대상 노드는 한 번 정하면 바꾸지 않는다: 항목에 먼저 적는 것, 유지보수 모드, "고르지 않는 노드"의 위트니스.
  - 취소된 계획은 남긴 것이 있는 항목마다 정리를 만든다: "전환 중이던 항목이 되돌려졌다", "정리를 돌릴 노드"에서 항목의 노드를 쓸 수 없을 때.
  - 모든 항목이 끝난 계획은 끝난 것으로 적는다: "확인을 기다리는 항목", "멈춘 계획". 시험은 할 일을 고르는 함수를 보고, `phase`를 적는 것은 보지 않는다.
  - 구역은 이어 붙이고 4 MiB 조각으로 옮긴다: 256 KiB라는 값과 함께 읽는 수(시험은 함수에 다른 값을 준다).
  - 변경 추적은 꺼져 있을 때만 켜고 켰다고 먼저 적는다: "이미 켜져 있던 VM", 적는 것과 켜는 것의 차례.
  - 다른 스냅샷이 있는 VM의 회차는 건너뛴다: "처음 검사한 뒤에 생겼다"(전환 중의 같은 검사는 `vmware_cutover.rs`가 본다), "건너뛴 회차와 경보", "차가운 이전".
  - 차가운 이전은 꺼진 VM을 한 번 통째로 복사한다: 복사를 마친 뒤 켜져 있는 때, "수정 시각을 읽지 못한다".
  - 대상 볼륨은 먼저 적고 만들며 전환까지 준비 중으로 둔다: "이름이 이미 쓰인다", "볼륨을 쓸 수 없는 노드", id를 먼저 적는 차례.
  - 끊긴 회차는 체크포인트부터 잇는다: 512 MiB와 30초(시험은 간격을 줄인다), "이미 마친 디스크", "진행률".
  - 함께 쓰는 디스크는 한 항목만 복사한다: "맡은 항목이 실패했다".
  - 다시 해도 같은 실패는 바로, 나머지는 세 번 만에 멈춘다: "세 번째 실패", "Task의 원인 코드", "원본의 작업이 한도를 넘는다", "대상 풀이 준비되지 않았다".
  - 회차를 마치면 다음 시각과 예상 내릴 시간을 적는다: 60분이라는 값, "첫 회차", "차가운 이전".
  - 디스크는 ESXi 호스트에서 바로 읽고 안 되면 vCenter로 읽는다: 호스트에 닿지 않거나 인증서가 다른 때, 여섯 번까지 해 보는 것, "호스트를 알 수 없다".
  - VDDK 길은 비밀번호를 인자로 넘기지 않는다: "노드에 nbdkit이 없다", "nbdkit이 소켓을 열지 않는다", 표준 입력으로 준 값이 플러그인에 닿는 것.
- **다루지 않는 것**
  - 계획 만들기, 한도·주기의 기본값과 범위, 계획의 시작·멈춤·취소·보고서, CLI와 웹 — `vmware-migration`. 원본 VM의 막는 조건, 대상 풀과 볼륨 형식을 정하는 매핑과 미리 확인 —
    `vmware-preflight`.
  - 예약 전환(스케줄러가 델타와 같은 차례로 만든다), 전환 중의 회차, 항목의 다시 하기와 취소, `vmware-cleanup`이 치우는 것, 멈춘 전환 뒤 늦게 꺼진 원본을 회차 앞에서 다시 켜는 일 —
    `vmware-cutover`.
  - 원본 연결, 지문 고정, 세션과 인벤토리 캐시 — `vmware-sources`. 한 대 가져오기 — `vm-import`.
  - 복구 보류 중 스케줄러가 쉬는 것 — `cluster-restore`. 같은 대상의 Task가 줄을 서는 것, 제한 시간이 없는 종류, 재시작 뒤 잇는 종류, 옛 노드가 있을 때 만들기를 거절하는 것 — `tasks`.
  - 실패한 Task의 경보 — `tasks`, `alert-rules`. 동기화 코드는 감사에 아무것도 남기지 않는다(늦게 꺼진 원본을 다시 켠 기록은 `vmware-cutover`).
  - Task 없이 남은 볼륨을 시작할 때 치우는 규칙 — `volumes`. 공유 볼륨 자체 — `shared-disks`.
  - `POST /tasks/{key}/cancel`은 `vmware-sync`를 받지 않는다(409 `not_cancellable`). 도는 회차를 도중에 끊는 길은 없고 항목이나 계획의 취소는 회차가 끝난 뒤 정리한다 — `volume-move`.
- **실기 미확인으로 남은 것**
  - ESXi 호스트 티켓으로 바로 읽기, 켜진 VM의 기반 파일 범위 읽기, 스냅샷 합치기에 드는 시간 — 안내서 "실제 vCenter에서 손으로 확인하기"
  - 실제 VDDK와 nbdkit으로 읽는 길 — 안내서 "한계."
  - 실제 변경 블록 추적이 알리는 구역과 추적이 끊겼을 때의 답 — 안내서 "한계.", 계획 72의 "시험"
- **남은 의문**
  - 의문(대장 `Q-1171`): VDDK로 디스크를 열 때 nbdkit이 소켓에 붙기 전에 끝나면 그 표준 오류의 끝 4 KiB를 거르지 않고 항목의 오류에 싣는다. 연 뒤의 읽기 실패에는 싣지 않는다. 앵커 — `crates/orbivisor-api/src/vmware/reader.rs::start`.
  - 모두 코드로만 확인했고 재현하지 않았다.
  - 대장에 이미 있는 것: 계획 취소가 막 시작한 첫 회차와 겹치면 원본에 스냅샷과 변경 추적이 남는다(`Q-1162`). 갑자기 죽은 데몬이 남긴 `qemu-nbd`가 볼륨을 쥐면 다시 뜬 회차가 그 볼륨을 열지 못할 수
    있다(`Q-1080`과 같은 원인). 다시 확인이 무료 ESXi 표시를 지운다(`Q-1114`). 데이터센터를 모르는 VM은 데이터스토어 파일로 읽지 못한다(`Q-1122`). VDDK 길은 SHA-256 지문을 쓰지 않는다(`D-832`).
    되돌림 다시 하기의 시각 단위(`Q-1176`). 이 Task를 읽는 권한(`Q-1182`).
  - 결함 의심: 원본 디스크의 파일이 바뀌어도 처음 적은 경로를 계속 읽는다. 조건 — 첫 동기화 뒤 디스크가 다른 데이터스토어로 옮겨지거나, 같은 장치 키에 크기가 같거나 더 큰 다른 디스크가 붙는다. 결과 — 옛 파일이 없으면 실패가 되풀이되고 다시 하기로 풀리지 않는다. 옛 파일이 남아 있으면 바뀐 구역은 새 디스크에서 묻고 내용은 옛 파일에서 읽어, 성공으로 적히지만 원본과 다른 볼륨이 된다. 까닭 — 디스크 표의 `file`은 첫 동기화에만 적고 다시 볼 때는 장치 키·차례·크기만 견준다. 실제 vSphere가 옛 파일을 남기는 때는 확인하지 못했다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks`, `crates/orbivisor-api/src/tasks/vmware.rs::open_readers`
  - 결함 의심: 스냅샷 없이 델타 위에서 도는 원본 디스크는 기반만 읽는다. 조건 — 원본 디스크가 부모를 가진 델타인데 VM의 스냅샷 목록은 비어 있다(연결 복제 VM, 스냅샷은 지워졌지만 합치기가 끝나지 않은 VM). 결과 — 델타의 내용이 빠진 볼륨이 경고 없이 `syncing`이나 `ready`가 된다. 차가운 전환의 수정 시각 비교도 기반 파일을 보므로 잡지 못한다. VDDK 길의 따뜻한 회차는 스냅샷 시점을 열어 해당하지 않을 것으로 보인다. 까닭 — 인벤토리가 지금 파일(`current_file`)도 담지만 견주는 코드가 없고, 미리 확인은 스냅샷 목록과 backing 종류만 본다. 실제 vSphere가 이 두 상태에서 부모와 스냅샷 목록을 이렇게 알리는지는 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/vmware/inventory.rs::vm_from`, `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems`, `crates/orbivisor-api/src/tasks/vmware.rs::open_readers`
  - 결함 의심: 없어진 대상 볼륨을 다시 만든 직후 끊기면 빈 볼륨에 나머지만 쓴다. 조건 — 회차를 마쳤거나 체크포인트를 적은 디스크의 대상 볼륨 파일이 없어져 Task가 다시 만들었고, 처음부터 다시 한다는 표시를 저장하기 전에 노드가 죽거나 그 저장이 실패한다. 결과 — 다음 시도는 볼륨이 이미 있다고 보아 표시를 지우지 않는다. 따뜻한 이전은 옛 `change_id` 뒤의 구역만, 차가운 이전은 옛 체크포인트 뒤만 쓰거나 이미 마친 디스크로 보고 건너뛰어 성공한다. 까닭 — 볼륨 파일을 만드는 것이 먼저이고 표시를 지우는 저장이 나중이다. 다른 걸음은 하기 전에 먼저 적는다. 늘린 디스크는 차례가 같아도 앞 내용이 남아 해당하지 않는다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks`, `crates/orbivisor-api/src/tasks/vmware.rs::restart_disk`
  - 결함 의심: 차가운 복사 도중 켜졌던 원본을 끄고 다시 하면 이미 옮긴 부분을 다시 읽지 않는다. 조건 — 디스크 하나라도 마쳤거나 체크포인트를 적은 뒤 원본이 켜졌다 꺼졌고 그 회차를 잇는다(전원 확인에서 실패한 항목의 다시 하기 포함). 결과 — 서로 다른 때의 내용이 섞인 볼륨이 `ready`가 된다. 전환이 파일 수정 시각을 견줘 전체 복사로 돌려보내지만, 처음이나 전환 때 시각을 읽지 못한 디스크는 견주지 않고, 체크포인트에서 이으며 시각을 새로 적은 디스크는 비교를 지난다. 까닭 — 다시 하기가 상태만 바꾸고 디스크의 회차 표시와 체크포인트는 그대로 둔다. 전환이 바뀐 것을 보았을 때는 둘 다 지운다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::cold_round`, `crates/orbivisor-api/src/vmware_migrations.rs::retry_item`
  - 결함 의심: 새 블록을 0으로 채우지 않는 LVM thin pool에서 새 볼륨의 빈 구역을 쓰지 않는다. 조건 — 대상이 0 채움을 끈 LVM thin pool이고, Task가 방금 만든 볼륨에 따뜻한 첫 전체 복사를 하며, 옮긴 구역이 pool의 할당 단위를 다 덮지 않는다(그 뒤의 델타가 처음 쓰는 단위도 같다). 결과 — 그 단위의 나머지에 pool의 옛 내용이 보여 성공으로 적힌 볼륨이 원본과 다를 수 있다. 이미 있던 볼륨에 전체로 다시 복사하는 길은 빈 곳을 0으로 써서 해당하지 않고, 차가운 이전은 디스크 전체를 쓴다. 까닭 — 가져오기와 볼륨 복사는 pool이 0을 채우는지 보고 아니면 0도 쓰는데 동기화는 보지 않는다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`, `crates/orbivisor-driver/src/storage/lvm.rs::zeroes_new_blocks`
  - 결함 의심: 만들고 적지 못한 스냅샷은 취소해도 원본에 남는다. 조건 — 스냅샷이 생긴 뒤 moref를 적기 전에 끊기거나 만들기를 기다리다 60분이 넘고, 다시 돌기 전에 취소한다. 결과 — 정리는 적힌 moref만 지운다. 남은 스냅샷은 다음 이전에서 다른 스냅샷으로 보여 그 VM의 이전을 막는다. 까닭 — 동기화는 이름으로 그 스냅샷을 찾지만 정리는 찾지 않는다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::run_cleanup`, `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`
  - 결함 의심: 스냅샷 만들기를 기다리다 끊기면 같은 이름의 스냅샷이 둘 생길 수 있다. 조건 — 원본이 만들기를 받은 뒤 연결이 끊기거나 60분이 넘고, 다음 시도 때까지 그 스냅샷이 원본의 목록에 보이지 않는다. 결과 — 다음 시도가 같은 이름으로 하나 더 만들고 하나만 적는다. 남은 하나 때문에 회차가 계속 건너뛰어지고(성공이라 실패로 세지 않는다) 경고는 Orbivisor의 것이 아니라고 한다. 취소 정리도 지우지 않는다. 까닭 — 처음 검사는 이름으로, 읽기 직전 검사는 moref로 가린다. vSphere가 겹친 만들기를 거절하는지는 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`, `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`, `crates/orbivisor-api/src/vmware/client.rs::run_task`
  - 결함 의심: 되돌려진 항목이 기간 때문에 멈추면 다시 하기를 받지 않는다. 조건 — 첫 동기화부터 `stop_after_days`가 지난 항목의 전환이 되돌려져 `rolled-back`이 된다. 결과 — 다음 동기화가 바로 멈추며 상태를 `rolled-back`으로 남기고, 다시 하기는 409 `vmware_vm_state`다. 전환과 취소는 된다. 까닭 — 경고는 다시 하라고 하지만 다시 하기는 `failed`와 멈춘 `syncing`만 받는다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::stop_syncing`, `crates/orbivisor-api/src/vmware_migrations.rs::retry_item`
  - 결함 의심: 기간이 지난 `failed` 항목은 다시 하기 뒤 곧바로 멈춘다. 조건 — 회차를 한 번 이상 마친 따뜻한 항목이 `failed`이고 첫 동기화부터 `stop_after_days`가 지났다. 결과 — 다시 하기가 `syncing`으로 돌려도 다음 Task는 회차 대신 동기화를 멈춘다. 한 번 더 다시 해야 돈다. 까닭 — 다시 하기는 멈춘 항목만 날을 새로 세고 `failed`는 `started_at`을 그대로 둔다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::retry_item`, `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`
  - 결함 의심: 시작 전에 다른 스냅샷이 생긴 항목은 틱마다 Task를 만든다. 조건 — `pending` 항목의 첫 동기화가 다른 스냅샷으로 건너뛰어진다. 결과 — 스냅샷이 없어질 때까지 15초마다 Task와 기록이 하나씩 늘고 항목의 기록(20개까지)이 같은 줄로 찬다. 까닭 — `next_sync_at`을 적지만 `pending`은 그 시각을 보지 않는다. 안내서는 다음 주기에 잇는다고 한다. 확신 높음. `crates/orbivisor-api/src/vmware_scheduler.rs::plan`, `crates/orbivisor-api/src/tasks/vmware.rs::skip_round`
  - 결함 의심: 회차 도중 스냅샷이 지워지거나 `changeId`가 없으면 다시 하기로 풀리지 않는다. 조건 — 이번 회차의 스냅샷을 적은 뒤 누가 원본에서 지우거나, 변경 추적이 켜지기 전에 만든 스냅샷으로 회차를 잇는다. 결과 — 세 번 만에 `failed`가 되고 다시 해도 같다. 까닭 — 이름이 이번 회차의 것이면 원본에 있는지 보지 않고 새로 만들지도 않는다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`, `crates/orbivisor-api/src/vmware/client.rs::snapshot_disks`
  - 결함 의심: 노드의 nbdkit 실패가 원본에 닿지 못한 것으로 적힌다. 조건 — VDDK 길에서 nbdkit을 실행하지 못하거나 곧 끝나거나 읽기가 실패한다. 결과 — Task의 `failure.code`가 `vmware_unreachable`이라 원본의 연결 문제로 안내한다. 까닭 — nbdkit의 오류를 원본 연결 오류와 같은 갈래로 만든다. 확신 높음. `crates/orbivisor-api/src/vmware/reader.rs::nbd_error`, `crates/orbivisor-api/src/tasks/vmware.rs::SyncError`
  - 의문: 기간으로 멈추지 않는 항목은 스냅샷이 `stop_after_days`를 넘겨 남는다. 조건 — 항목이 `failed`이거나, 계획이 `paused`이거나, 다른 스냅샷으로 거듭 건너뛴다. 결과 — Orbivisor 스냅샷이 원본에서 계속 자란다. 까닭 — 기간은 Task가 돌고 다른 스냅샷이 없을 때만 본다. 안내서와 설계는 스냅샷이 오래 남지 않게 하려는 것이라고 한다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`
  - 의문: 변경 추적이 끊긴 것을 파일 결함으로만 알아본다. 조건 — 실제 vSphere가 다른 종류의 결함으로 답한다. 결과 — 전체 복사로 넘어가지 않고 실패로 센다. 거꾸로 파일 잠금 같은 잠깐의 파일 결함도 전체 복사를 부른다. 까닭 — 실제 답은 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/vmware/mod.rs::from_fault`
  - 의문: 바뀐 구역을 놓치지 않는지는 원본이 옛 `change_id`를 거절하는 데에만 기댄다. 조건 — 원본을 스냅샷으로 되돌린 때처럼 변경 추적이 이어지지 않는데 원본이 옛 값을 거절하지 않는다. 결과 — 바뀐 구역이 빠진 채 성공할 수 있다. 까닭 — 끊긴 경우를 코드가 따로 가리지 않고 복사 뒤 원본과 대상을 견주지 않는다. vSphere가 늘 거절하는지는 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/vmware/cbt.rs::changed_areas`
  - 의문: 항목의 `warnings`는 더하기만 하고 지우지 않는다. 조건 — 스냅샷을 지워 회차가 다시 돈다. 결과 — 건너뛰었다는 경고가 그대로 남는다. 까닭 — 지금도 맞는 경고인지 가릴 수 없다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::finish_round`
  - 의문: 디스크의 차례만 바뀌어도 디스크가 바뀌었다고 본다. 조건 — 원본의 `bios.hddOrder`가 바뀐다. 결과 — 항목이 `failed`가 되고 취소한 뒤 처음부터 다시 해야 한다. 까닭 — 장치 키의 목록을 차례까지 견주고, 인벤토리는 그 값에 적힌 디스크를 앞에 놓는다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks`, `crates/orbivisor-api/src/vmware/inventory.rs::vm_from`
  - 의문: 대상 저장소가 멈추면 끊을 길이 없는 걸음이 있다. 조건 — 대상이 내려 쓰기(`FLUSH`)나 빈 곳의 0 쓰기에 답하지 않는다. 결과 — Task에 제한 시간도 취소도 없어 항목이 도는 채로 남는다. 까닭 — 600초 제한은 조각의 읽기와 쓰기에만 걸리고 NBD 클라이언트에도 제한이 없다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware.rs::pump`, `crates/orbivisor-api/src/tasks/vmware.rs::write_gaps`, `crates/orbivisor-store/src/nbd/client.rs::NbdClient`
  - 의문: nbdkit이 `password=-`에 파이프로 준 비밀번호를 받는지 모른다. 조건 — 원본 연결이 VDDK를 쓴다. 결과 — 받지 않으면 VDDK 길은 늘 실패한다. 까닭 — 이 값은 터미널에서 묻는 방식일 수 있다. 시험은 인자와 뜨지 못한 때만 보고 바깥 문서는 보지 않았다. 확신 낮음. `crates/orbivisor-api/src/vmware/reader.rs::vddk_args`, `crates/orbivisor-api/src/vmware/reader.rs::NbdkitReader`
  - 의문: 항목의 노드가 클러스터에서 빠지면 끝없이 기다린다. 조건 — 노드를 뺀 뒤 그 노드가 적힌 항목이 남는다. 결과 — 스케줄러가 틱마다 건너뛰고 까닭을 적거나 다른 노드를 고르지 않는다. 까닭 — 노드 빼기는 이전 항목을 보지 않는다. 도는 전환이 갇히는 것은 `Q-1177`이다. 확신 중간. `crates/orbivisor-api/src/vmware_scheduler.rs::plan`, `crates/orbivisor-api/src/cluster.rs::delete_node`
  - 의문: vCenter에서 티켓을 받지 못한 것도 ESXi 호스트에 닿지 못했다고 경고한다. 조건 — 티켓 요청의 연결이 세 번 끊긴다. 결과 — 경고가 가리키는 호스트에는 문제가 없을 수 있다. 까닭 — 티켓 요청의 실패가 호스트 읽기의 실패와 같은 갈래로 간다. 확신 높음. `crates/orbivisor-api/src/vmware/reader.rs::FolderReader`
  - 의문: 끊겼다 이은 회차의 예상 내릴 시간이 맞지 않는다. 조건 — 둘째 회차부터의 델타가 도중에 끊겨 다음 Task가 잇는다. 결과 — 앞 Task가 다 옮긴 뒤면 `estimate_s`가 0이고 일부만 남았으면 실제보다 크다. 까닭 — 바뀐 양은 모든 디스크의 합인데 속도는 이번 Task가 옮긴 바이트를 스냅샷과 합치기까지 든 시간으로 나눈다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::finish_round`
  - 의문: 회차는 원본의 막는 조건을 다시 보지 않는다. 조건 — 시작한 뒤 디스크가 독립 모드가 되거나 vSAN으로 옮겨진다. 결과 — 회차 앞에서 알리지 않는다. 그 뒤의 실패 모양은 확인하지 못했다. 까닭 — 회차가 보는 것은 같은 VM인지, 전원, 스냅샷, 디스크 키와 크기다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`
  - 의문: 데몬이 갑자기 죽으면 VDDK 소켓의 디렉터리가 남는다. 조건 — 디스크를 읽는 중에 orbivisord가 강제로 끝난다. 결과 — 데이터 디렉터리의 `backup-run` 아래에 `vddk-` 디렉터리가 남고 치우는 코드를 찾지 못했다. 안에는 소켓뿐이고 비밀번호는 없다. 까닭 — 읽개를 닫을 때만 지운다. 같은 디렉터리의 다른 찌꺼기는 `Q-952`다. 확신 높음. `crates/orbivisor-api/src/vmware/reader.rs::NbdkitReader`
