# volume-move

> 기준 main `07e2fcaf` (2026-12-30) · 도메인 storage · 계보 계획 121, 145, 150, 177, 192 · 안내서 `docs/guide/storage.md#디스크-옮기기`

## Purpose

디스크 옮기기는 볼륨 하나를 id와 이름을 그대로 둔 채 다른 스토리지 풀로 옮긴다. 켜진 VM이 쓰는 디스크는 VM을 멈추지 않고
갈아타고, 꺼진 VM의 디스크와 붙지 않은 볼륨은 복사한다. 스토리지를 바꾸거나 비우려는 운영자가 API·CLI로 쓰며, 옮기기 전에 같은
판단을 미리 볼 수 있고 복사하는 동안 취소할 수 있다.

## Requirements

### Requirement: 미리보기와 옮기기는 같은 판단을 쓴다

API는 `POST /volumes/{key}/move/-preview`와 `POST /volumes/{key}/move`를 받으면 같은 계획 셈을 돌려, 미리보기는 그 셈이 찾은 막는 까닭을
모두 `problems`에 담아 200으로 답하고 옮기기는 계획과 Task 생성 검사를 모두 통과할 때만 Task `volume-move`를 만들어 202로 답하며 까닭이 있으면 첫 까닭의 상태와
코드로 거절해야 한다(SHALL).

#### Scenario: 막는 까닭이 없는 미리보기

- **GIVEN** 풀 `local`의 qcow2 볼륨 `boot`를 꺼진 VM `web`이 쓴다
- **WHEN** `{"pool": "other"}`로 `POST /volumes/boot/move/-preview`를 부른다
- **THEN** 200이고 `mode`는 `offline`, `vm`은 `web`, `from_pool`은 `local`, `to_pool`은 `other`, `to_format`은 `qcow2`다
- **AND** `node`는 실행할 노드의 id이고 `problems`는 빈 배열이다

#### Scenario: 옮기기 요청

- **WHEN** 같은 볼륨에 `{"pool": "other"}`로 `POST /volumes/boot/move`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `volume-move`, `spec.op.pool`이 `other`인 Task다
- **AND** 감사 로그의 설명은 `volume boot moves from pool local to other (offline)`이다(켜진 디스크면 `live`)

#### Scenario: 막는 까닭이 있을 때

- **WHEN** 볼륨이 이미 있는 풀 `local`을 대상으로 미리보기와 옮기기를 차례로 부른다
- **THEN** 미리보기는 200이고 `problems`에 한 줄이 있다
- **AND** 옮기기는 그 까닭의 상태인 400으로 거절되고 Task를 만들지 않는다

#### Scenario: 막는 까닭이 여럿이다

- **GIVEN** `disk-move`를 알리지 않은 노드가 있고, 대상은 볼륨이 이미 있는 풀이다
- **WHEN** 미리보기와 옮기기를 부른다
- **THEN** 미리보기의 `problems`는 `cluster_upgrading`, `invalid_request` 차례다
- **AND** 옮기기는 첫 까닭인 409 `cluster_upgrading`으로 거절된다

### Requirement: 대상은 지금과 다른, 있는 풀이다

API는 권한 확인을 지난 요청의 대상 풀이 없으면 404 `not_found`로, 볼륨이 이미 있는 풀이면 400 `invalid_request`로 거절하고, 서로 다른 두 LVM 풀의 VG 이름이 같으면 409 `same_volume_group`으로 거절해야 한다(SHALL).

#### Scenario: 없는 풀

- **WHEN** 관리자가 `{"pool": "nope"}`로 미리보기를 부른다
- **THEN** 404 `not_found`다(계획을 만들 수 없으므로 `problems`가 아니라 오류로 답한다)

#### Scenario: 같은 풀

- **GIVEN** 볼륨 `boot`가 풀 `local`에 있다
- **WHEN** `{"pool": "local"}`로 옮기기를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 풀 이름은 다르지만 같은 VG를 쓴다

- **GIVEN** `thin-a`와 `thin-b`는 `vg0`의 다른 씬 풀이고 `thin-c`는 `vg1`을 쓰며 다른 이동 제약은 없다
- **WHEN** `thin-a`의 디스크를 `thin-b`로 옮길 때 미리보기와 실행을 차례대로 요청한다
- **THEN** 미리보기는 200으로 답하며 `problems`에 사유 하나를 담는다. 실행 요청은 409 `same_volume_group`으로 거절한다
- **AND** `thin-c`로 옮기면 202로 접수하고 작업이 성공한 뒤 디스크의 소속 풀은 `thin-c`다

#### Scenario: 이전 노드가 같은 VG로 이동하는 작업을 이미 접수했다

- **WHEN** 실행기가 서로 다른 두 풀을 읽고 같은 VG 이름을 확인한다
- **THEN** 정리 기록을 쓰기 전에 작업을 실패로 끝낸다. 복사나 삭제를 호출하지 않으며 원본 볼륨의 소속 풀을 유지한다

### Requirement: 볼륨과 대상 풀 양쪽의 할당 권한이 있어야 한다

API는 옮기기와 미리보기에서 볼륨(주인은 디스크로 붙은 VM, 붙지 않았거나 공유 볼륨이면 풀)의 `storage.allocate`와 대상 풀의
`storage.allocate`를 모두 요구해야 한다(SHALL).

#### Scenario: 대상 풀에 권한이 없다

- **GIVEN** 사용자가 볼륨의 `storage.allocate`는 있고 대상 풀은 읽기만 할 수 있다
- **WHEN** 그 풀로 옮기기나 미리보기를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 대상 풀을 볼 수 없다

- **GIVEN** 사용자가 대상 풀을 읽을 권한도 없다
- **WHEN** 그 풀로 옮기기를 부른다
- **THEN** 풀이 없는 것과 같은 404다

#### Scenario: 없는 풀을 적었다

- **GIVEN** 사용자가 옮길 볼륨의 `storage.allocate`는 있지만 루트의 `storage.allocate`는 없다
- **WHEN** 없는 풀 `nope`으로 옮기기를 부른다
- **THEN** 없는 풀은 루트의 권한으로 보므로, 루트의 `system.read`가 있으면 403 `forbidden`이고 없으면 404다

### Requirement: 공유 볼륨은 쓰는 VM마다 디스크 권한도 있어야 한다

API는 `shared`인 볼륨의 옮기기·미리보기·취소에서 그 볼륨을 쓰는 모든 VM의 `vm.disk` 또는 `vm.config`를 더 요구해야 한다(SHALL).

#### Scenario: 풀 권한만 가진 토큰

- **GIVEN** 풀 `nas`의 공유 볼륨 `quorum`을 VM `victim`이 쓰고, 토큰은 `nas`의 `storage.allocate`와 다른 VM `mine`의 `vm.disk`만 가졌다
- **WHEN** 그 토큰으로 대상 풀을 `nas`로(할당 권한이 있는 풀) 적어 `POST /volumes/quorum/move`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 모든 노드가 기능을 알릴 때만 옮긴다

API는 `disk-move`를 알리지 않은 노드가 하나라도 있으면 모든 옮기기를, `encrypted-disk-move`를 알리지 않은 노드가 하나라도 있으면
암호화 볼륨 옮기기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 디스크 옮기기를 모르는 노드가 있다

- **GIVEN** 롤링 업그레이드 중이라 `disk-move`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `POST /volumes/root/move`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 암호화 볼륨 옮기기만 모르는 노드가 있다

- **GIVEN** `encrypted-disk-move`를 알리지 않은 노드가 있고 `disk-move`는 모든 노드가 알린다
- **WHEN** 암호화 볼륨 `secret`의 미리보기와 옮기기를 부른다
- **THEN** 미리보기는 200이고 `problems[0].code`가 `cluster_upgrading`이며, 옮기기는 409 `cluster_upgrading`이다
- **AND** 평문 볼륨 `data`의 미리보기는 `problems`가 비어 있다

### Requirement: 준비된 독립 디스크와 조건에 맞는 컨테이너 루트만 옮긴다

API는 볼륨이 ISO이거나, 준비되지 않았거나, 연결 복제의 기반이거나, 볼륨 스냅샷이 있거나, 쓰는 VM에 VM 스냅샷이 있으면 옮기기를
거절해야 한다(SHALL).

#### Scenario: ISO 볼륨

- **WHEN** ISO 볼륨의 옮기기를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 만드는 중인 볼륨

- **GIVEN** 볼륨의 `status.phase`가 준비됨이 아니다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `volume_not_ready`다

#### Scenario: 연결 복제의 기반

- **GIVEN** 다른 볼륨의 `spec.base`가 이 볼륨을 가리킨다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `volume_is_base`다

#### Scenario: 스냅샷이 있다

- **WHEN** 볼륨 스냅샷이 있는 볼륨이나 VM 스냅샷이 있는 VM의 디스크에 옮기기를 부른다
- **THEN** 앞의 것은 409 `volume_has_snapshots`, 뒤의 것은 409 `vm_has_snapshots`다

#### Scenario: 컨테이너 루트를 옮긴다

- **WHEN** 다른 조건을 갖춘 컨테이너 루트 볼륨을 옮긴다
- **THEN** 형식은 `raw`다. 대상이 Ceph RBD이면 거절한다
- **AND** `rootfs`를 쓰는 컨테이너가 실행 중이면 먼저 꺼야 하며 409 `container_unsupported`로 막는다

### Requirement: 다른 작업이 걸린 볼륨과 자리 잡지 않은 VM의 디스크는 받지 않는다

API는 볼륨에 끝나지 않은 옮기기나 지우기 Task가 있거나, 쓰는 VM이 전원을 바꾸는 중·마이그레이션 중·다른 클러스터와 옮기는 중·라이브
복원 중이면 옮기기를 409로 거절해야 한다(SHALL).

#### Scenario: 이미 옮기는 중

- **GIVEN** 같은 볼륨에 끝나지 않은 `volume-move` Task가 있다
- **WHEN** 옮기기를 또 부른다
- **THEN** 409 `volume_busy`다

#### Scenario: 지우는 중

- **GIVEN** 볼륨에 끝나지 않은 지우기 Task가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `volume_in_use`다

#### Scenario: VM이 켜지는 중이거나 마이그레이션 중

- **GIVEN** 볼륨을 쓰는 VM이 켜지거나 꺼지는 중이거나, 끝나지 않은 전원 Task나 마이그레이션 Task가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: VM이 라이브 복원 중

- **WHEN** 라이브 복원 중인 VM의 디스크에 옮기기를 부른다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 다른 클러스터와 옮기는 중인 VM

- **GIVEN** 볼륨을 쓰는 VM이 다른 클러스터로 옮겨 가는 중이다(`status.fleet_move`)
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 게스트 도구 설치 중

- **WHEN** 해당 볼륨을 쓰는 VM의 `vm-template-tools` 작업이 끝나기 전에 볼륨 이동을 요청한다
- **THEN** 다른 조건이 맞아도 409 `vm_busy`다

### Requirement: 공유 볼륨은 모두 꺼진 뒤 공유 풀로만 옮긴다

API는 `shared`인 볼륨을 쓰는 VM 가운데 하나라도 켜져 있으면 409 `shared_disk`로, 대상이 노드 로컬 풀이면 400 `invalid_request`로
거절해야 한다(SHALL).

#### Scenario: 쓰는 VM이 켜져 있다

- **GIVEN** 공유 볼륨을 VM 둘이 쓰고 그 가운데 하나가 켜져 있다
- **WHEN** 다른 공유 풀로 옮기기를 부른다
- **THEN** 409 `shared_disk`다
- **AND** 같은 요청의 미리보기는 `mode`가 `offline`이고 `problems`에 `shared_disk`가 있다

#### Scenario: 노드 로컬 풀로

- **GIVEN** 공유 볼륨을 쓰는 VM이 모두 꺼져 있다
- **WHEN** LVM-thin 풀처럼 공유가 아닌 풀로 옮기기를 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 방식은 쓰는 VM이 켜져 있는지로 정한다

API는 공유가 아닌 볼륨을 쓰는 VM이 켜져 있으면(원하는 전원이 `running`이거나 phase가 `stopped`·`failed`가 아니면) 계획의 `mode`를
`live`로, 그 밖에는 `offline`으로 정해야 한다(SHALL).

#### Scenario: 켜진 VM의 디스크

- **GIVEN** VM `web`이 켜져 있고 볼륨 `data`를 쓴다
- **WHEN** `data`의 미리보기를 부른다
- **THEN** `mode`는 `live`다

#### Scenario: 꺼진 VM의 디스크

- **GIVEN** VM `web`이 꺼져 있고 볼륨 `boot`를 쓴다
- **WHEN** `boot`의 미리보기를 부른다
- **THEN** `mode`는 `offline`이다

### Requirement: 두 풀을 모두 쓸 수 있는 노드에서 실행한다

API는 켜진 VM이면 그 VM의 노드, 원본이 노드 로컬 풀이면 볼륨이 있는 노드, 원본이 공유 풀이면 VM이 배정된 노드·요청을 받은 노드·나머지
노드(id 순)의 차례로 온라인이고 두 풀을 모두 쓸 수 있는 첫 노드를 실행 노드로 정해야 한다(SHALL).

#### Scenario: 로컬 원본의 노드가 오프라인

- **GIVEN** 꺼진 볼륨이 노드 로컬 풀에 있고 그 노드가 오프라인이다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `node_unavailable`이다

#### Scenario: 그 노드에서 대상 풀을 쓸 수 없다

- **GIVEN** 켜진 VM의 노드에서 대상 풀이 준비되지 않았거나 그 노드가 풀의 노드 목록에 없다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `pool_unavailable`이다(다른 노드로 바꾸어 실행하지 않는다)

#### Scenario: 공유 원본을 다른 노드가 맡는다

- **GIVEN** 붙지 않은 볼륨이 공유 풀에 있고, 요청을 받은 노드는 대상 풀을 쓸 수 없지만 다른 온라인 노드는 두 풀을 모두 쓸 수 있다
- **WHEN** 미리보기를 부른다
- **THEN** `node`와 `node_name`은 그 다른 노드다

#### Scenario: 원본 풀이 없어졌다

- **GIVEN** 볼륨 기록이 가리키는 풀이 더는 없다
- **WHEN** 미리보기와 옮기기를 부른다
- **THEN** 미리보기의 `problems`에 `pool_unavailable`이 있고 답에 `node`가 없으며, 옮기기는 409 `pool_unavailable`이다

### Requirement: 대상 풀이 담는 형식이면 형식을 바꾸지 않는다

API와 실행기는 대상 풀이 볼륨의 지금 형식을 담으면 그 형식을, 담지 못하면 대상 풀의 기본 형식을 새 사본의 형식으로 정해야 한다(SHALL).

#### Scenario: 파일 풀로

- **WHEN** qcow2 볼륨과 raw 볼륨을 디렉터리 풀로 옮긴다
- **THEN** 새 사본은 각각 qcow2와 raw다

#### Scenario: raw만 담는 블록 풀로

- **WHEN** qcow2 볼륨을 ZFS 풀로 옮긴다
- **THEN** 새 사본은 raw다

#### Scenario: 공유 LVM 풀로

- **WHEN** qcow2 볼륨을 공유 LVM 풀로 옮긴다
- **THEN** 모든 노드가 `lvm-shared-qcow2`를 알리면 새 사본은 qcow2이고, 알리지 않은 노드가 하나라도 있으면 raw다

### Requirement: 대상 풀의 남은 공간이 모자라면 받지 않는다

API는 실행할 노드가 알린 대상 풀의 남은 공간(`available_bytes`)이 필요한 공간(`need_bytes`)보다 작으면 409 `no_capacity`로
거절해야 한다(SHALL).

#### Scenario: 공간이 모자란다

- **GIVEN** 볼륨의 할당된 크기가 20 GiB이고 대상 풀에 10 GiB가 남았다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `no_capacity`다

#### Scenario: 풀이 크기를 알리지 않았다

- **GIVEN** 노드가 알린 대상 풀의 전체 크기가 0이다
- **WHEN** 미리보기를 부른다
- **THEN** 답에 `available_bytes`가 없고 공간 때문에 막지 않는다

### Requirement: 대상 형식과 복사 방식에 따른 필요 공간

API는 평탄화하는 연결 복제와 대상 형식이 raw인 암호화 복사 또는 실행 중인 VM의 비ZFS 대상 raw 복사에 `size_bytes`를 적용하고 나머지는 보고된 할당 크기가 있으면 그 값을 적용해야 한다(SHALL).

#### Scenario: 정지와 실행에 따른 평문 raw 차이

- **GIVEN** 연결 복제가 아닌 1 MiB raw 디스크의 `allocated_bytes`가 4096이다
- **WHEN** 디렉터리 풀로 이동을 미리 본 뒤 VM을 켜고 다시 미리 본다
- **THEN** `need_bytes`가 4096에서 1048576으로 바뀐다

#### Scenario: ZFS의 평문 예외와 암호화

- **GIVEN** 연결 복제가 아닌 20 GiB 디스크의 할당량이 3 GiB다
- **WHEN** 켜진 VM의 디스크를 ZFS에 raw로 옮길 때의 필요량을 조회한다
- **THEN** 평문은 3 GiB, 암호화한 것은 20 GiB다
- **AND** 꺼진 VM의 암호화한 raw 복사도 20 GiB다

#### Scenario: 연결 복제의 필요 공간

- **GIVEN** 볼륨이 연결 복제다(`spec.base`가 있다)
- **WHEN** 미리보기를 부른다
- **THEN** `flattens`는 참이고 `need_bytes`는 할당된 크기가 아니라 볼륨 크기(`size_bytes`)다

#### Scenario: 할당된 크기를 모른다

- **GIVEN** 볼륨의 `status.allocated_bytes`가 비어 있다
- **WHEN** 미리보기를 부른다
- **THEN** `need_bytes`는 볼륨 크기(`size_bytes`)다

### Requirement: 옮기기는 VM의 줄에서 시간 제한 없이 돈다

노드의 Task 실행기는 `volume-move`를 볼륨을 쓰는 VM의 줄(쓰는 VM이 없으면 그 볼륨을 담은 VM 스냅샷의 VM 줄, 그것도 없으면 볼륨의 줄)에
세워 이 노드에서 같은 줄의 앞 Task가 끝난 뒤 시작하고, Task 전체의 시간 제한 없이 실행해야 한다(SHALL).

#### Scenario: 백업 중인 VM의 디스크

- **GIVEN** 쓰는 VM에 도는 백업 Task가 있고 그 밖에 막는 까닭이 없다
- **WHEN** 옮기기를 부른다
- **THEN** 202로 받고, Task는 백업이 끝난 뒤 시작한다

#### Scenario: 옮기는 중인 VM에 스냅샷을 요청한다

- **GIVEN** VM `web`의 디스크를 옮기는 Task가 `web`의 노드에서 도는 중이다
- **WHEN** `web`의 VM 스냅샷 만들기를 부른다
- **THEN** 옮기기 때문에 거절되지 않고, 스냅샷 Task는 옮기기가 끝난 뒤 시작한다

#### Scenario: 켜진 디스크의 복사가 멈췄다

- **GIVEN** 켜진 디스크를 복사하는 중이다
- **WHEN** 복사한 양이 10분 동안 늘지 않거나 복사가 `[migration] disk_timeout`(기본 12시간)을 넘는다
- **THEN** 옮기기 Task는 실패하고 VM은 원본 디스크로 계속 돈다

### Requirement: 실행할 때 방식을 다시 정한다

실행기는 Task를 시작할 때 볼륨과 VM을 다시 읽어, 볼륨이 이미 대상 풀에 있으면 아무것도 하지 않고 성공하고 VM이 켜지거나 꺼지는
중이거나 다른 노드에서 돌면 복사하지 않고 실패해야 한다(SHALL).

#### Scenario: 받은 뒤 VM이 켜졌다

- **GIVEN** VM이 꺼져 있을 때 받은 옮기기가 시작하기 전에 VM이 같은 노드에서 켜졌다
- **WHEN** 실행기가 Task를 시작한다
- **THEN** 복사가 아니라 멈추지 않는 옮기기로 한다

#### Scenario: VM이 켜지는 중이다

- **GIVEN** 시작할 때 VM의 phase가 `starting`이다
- **WHEN** 실행기가 Task를 시작한다
- **THEN** Task는 `failed`이고 오류는 VM이 자리 잡은 뒤 다시 하라고 알린다

### Requirement: 켜진 디스크는 VM을 멈추지 않고 갈아탄다

실행기는 켜진 VM의 디스크를 옮길 때 그 노드에서 대상 풀에 새 사본을 만들어 `blockdev-mirror`로 따라잡게 한 뒤, VM을 멈추지 않고
디스크 장치를 새 사본으로 전환해야 한다(SHALL).

#### Scenario: 켜진 채 옮긴다

- **GIVEN** VM `web`이 켜져 있고 둘째 디스크로 볼륨 `data`(풀 `local`)를 쓴다
- **WHEN** `data`를 풀 `other`로 옮긴다
- **THEN** Task는 `succeeded`이고 볼륨 기록의 풀은 `other`이며, 갈아탄 디스크는 순번 1 하나다

#### Scenario: 새 사본이 원본보다 크다

- **GIVEN** 원본은 64 MiB raw이고, 새 사본은 4 MiB 단위로 커진 raw LUKS라 보이는 크기가 64 MiB보다 크다
- **WHEN** 켜진 채 옮긴다
- **THEN** 새 사본을 원본 크기만 보이게 열어 갈아타고, 새 사본의 앞 64 MiB는 원본과 같다

#### Scenario: 새 사본이 원본보다 작다

- **GIVEN** 원본은 68 MiB raw이고 새 사본은 64 MiB qcow2다
- **WHEN** 켜진 채 옮긴다
- **THEN** 새 사본을 68 MiB로 키운 뒤 갈아탄다

#### Scenario: 속도 상한

- **GIVEN** 노드 설정이 `[migration] bandwidth_mib = 100`이다
- **WHEN** 켜진 디스크와 꺼진 디스크를 옮긴다
- **THEN** 켜진 디스크의 복사는 100 MiB/s를 넘지 않게 하고 꺼진 디스크의 복사에는 상한이 없다(값이 0이면 둘 다 없다)

### Requirement: 옮기기 Task는 단계와 복사한 양을 알린다

실행기는 켜진 디스크를 복사하는 동안 Task의 `status.progress`에 단계 `copying-disks`와 복사한 바이트·전체 바이트를 값이 바뀔 때만 5초에 한
번까지 기록해야 한다(SHALL).

#### Scenario: 켜진 디스크

- **GIVEN** 켜진 디스크를 복사하는 중이고 복사한 양이 늘고 있다
- **WHEN** 그 Task를 읽는다
- **THEN** `status.progress.stage`는 `copying-disks`이고 `done_bytes`와 `total_bytes`는 5초 안팎 전의 값이다

#### Scenario: 꺼진 디스크

- **WHEN** 꺼진 디스크를 복사하는 Task를 읽는다
- **THEN** 단계는 `copying-disks`이고 `done_bytes`와 `total_bytes`는 복사가 끝날 때까지 0이다

#### Scenario: 원본의 데이터를 지우는 중

- **GIVEN** 옮기기가 확정됐고 원본 사본의 데이터를 지우는 중이다
- **WHEN** 그 Task를 읽는다
- **THEN** 단계는 `wiping`이다

### Requirement: 옮긴 볼륨은 id와 이름을 지키고 원본을 남기지 않는다

실행기는 새 사본이 다 되면 볼륨의 id와 이름은 그대로 두고 기록의 풀·형식·노드를 새 사본의 것으로 고치며 연결 복제 표시(`spec.base`)를
지운 뒤 원본 사본을 삭제해야 한다(SHALL).

#### Scenario: 꺼진 VM의 디스크

- **GIVEN** 꺼진 VM `web`이 풀 `local`의 볼륨 `boot`를 쓴다
- **WHEN** `boot`를 풀 `other`로 옮긴다
- **THEN** Task는 `succeeded`이고 볼륨의 id와 이름, VM 스펙의 디스크 줄은 그대로다
- **AND** 볼륨 기록의 풀은 `other`이고 원본 사본은 지워진다

#### Scenario: 붙지 않은 볼륨

- **WHEN** 어느 VM도 쓰지 않는 볼륨 `data`를 풀 `other`로 옮긴다
- **THEN** 같은 방식으로 복사되고 볼륨 기록의 풀은 `other`다

#### Scenario: 연결 복제

- **GIVEN** 볼륨 기록에 `spec.base`가 있다
- **WHEN** 옮기기가 확정된다
- **THEN** `spec.base`는 비고 볼륨은 기반에 기대지 않는 독립 볼륨이 된다

#### Scenario: 공유 풀에서 노드 로컬 풀로

- **GIVEN** 붙지 않은 볼륨이 공유 풀에 있고 옮기기를 노드 `n2`가 실행한다
- **WHEN** 노드 로컬 풀로 옮긴다
- **THEN** 볼륨의 `status.node`는 `n2`다

#### Scenario: 원본 사본을 지우지 못했다

- **GIVEN** 옮기기가 확정됐다
- **WHEN** 원본 사본의 삭제가 오류로 끝난다
- **THEN** Task는 `succeeded`이고, 노드가 30분마다 도는 정리에서 원본 사본을 다시 지운다

### Requirement: 옮긴 뒤 기록의 크기는 새 사본을 따른다

실행기는 옮기기를 확정한 뒤 새 사본의 실제 크기가 볼륨 기록보다 크면 폴더 할당량과 상관없이 기록을 그 크기로 올리고, 크지 않으면
기록을 그대로 유지해야 한다(SHALL).

#### Scenario: 대상 풀이 크기를 올려 만든다

- **GIVEN** 1 MiB 볼륨이 있고 대상 풀은 사본을 4 MiB 단위로 만든다
- **WHEN** 꺼진 채 또는 켜진 채 옮긴다
- **THEN** `spec.size_bytes`는 4 MiB다
- **AND** 할당량을 건너뛰려고 잠시 쓴 `status.disk_bytes`는 비어 있다

#### Scenario: 거듭 옮긴다

- **GIVEN** 64 MiB 암호화 raw 볼륨이 디렉터리 풀에 있다
- **WHEN** 같은 복사로 디렉터리 풀과 LVM-thin 풀 사이를 네 번 오간다
- **THEN** 크기는 처음 LVM-thin에 놓일 때만 8 MiB보다 적게 커지고 그 뒤로는 같으며, 내용은 그대로다

### Requirement: 암호화 볼륨은 같은 키로 암호화한 사본으로 옮긴다

실행기는 암호화 볼륨의 새 사본을 원본과 같은 데이터 키의 LUKS로 만들고 볼륨 기록의 암호화 정보를 그대로 유지해야 한다(SHALL).

#### Scenario: 켜진 채 옮긴다

- **GIVEN** 켜진 VM이 암호화 볼륨 `secret`을 쓴다
- **WHEN** `secret`을 다른 풀로 옮긴다
- **THEN** 새 사본은 원본과 같은 문구로 만들어지고 QEMU도 그 문구로 새 사본을 연다
- **AND** 볼륨 기록의 `spec.encryption`은 옮기기 전과 같다

#### Scenario: 꺼진 채 되돌린다

- **WHEN** VM을 끈 뒤 `secret`을 원래 풀로 다시 옮긴다
- **THEN** 복사로 옮겨지고 `spec.encryption`은 여전히 같다

#### Scenario: 노드가 키를 풀지 못한다

- **GIVEN** 실행 노드에 볼륨의 데이터 키를 풀 KEK가 없다
- **WHEN** 켜진 디스크의 옮기기가 시작된다
- **THEN** Task는 새 사본을 만들기 전에 실패한다(평문 사본을 만들지 않는다)

### Requirement: 원본 사본은 원본 풀의 지우기 정책을 따른다

실행기는 옮기기를 확정한 뒤 원본 풀의 `wipe_on_delete`가 `none`이 아니거나 볼륨이 암호화됐으면 원본 사본의 데이터를 지우고 나서 사본을
지우되, 데이터 지우기가 실패해도 사본 지우기를 계속하고 옮기기를 성공으로 처리해야 한다(SHALL).

#### Scenario: 데이터를 지우는 풀에서 옮긴다

- **GIVEN** 원본 풀의 `wipe_on_delete`가 `zero`다
- **WHEN** 평문 볼륨을 다른 풀로 옮긴다
- **THEN** 원본 사본을 지우기 전에 데이터를 지우고 감사 로그에 `volume.wiped`를 남긴다

#### Scenario: 암호화 볼륨

- **GIVEN** 원본 풀의 `wipe_on_delete`가 `none`이다
- **WHEN** 암호화 볼륨을 다른 풀로 옮긴다
- **THEN** 원본 사본의 데이터를 지우고, 감사 로그의 `volume.wiped`에 `crypto_erase=true`가 있다

#### Scenario: 데이터 지우기가 실패한다

- **WHEN** 원본 사본의 데이터 지우기가 오류로 끝난다
- **THEN** 감사 로그에 `volume.wipe-failed`를 남기고 원본 사본을 지우며, Task는 `succeeded`다

### Requirement: 복사하다 실패한 옮기기는 원본을 그대로 둔다

실행기는 꺼진 디스크의 복사가 실패하거나 켜진 디스크가 새 사본으로 갈아타기 전에 실패하면 볼륨 기록을 그대로 두고 자기가 만든 새
사본만 삭제해야 한다(SHALL).

#### Scenario: 복사 중 오류

- **GIVEN** 볼륨이 풀 `local`에 있다
- **WHEN** 풀 `other`로 복사하다 저장소 오류가 난다
- **THEN** Task는 `failed`이고 볼륨 기록의 풀은 `local`이며 `other`의 새 사본은 지워진다
- **AND** 새 사본의 삭제가 오류로 끝나면 노드가 30분마다 도는 정리에서 다시 지운다

#### Scenario: 대상 자리에 이미 파일이 있다

- **GIVEN** 대상 풀에 같은 볼륨 id의 파일이 이미 있다(두 풀이 실제로 같은 곳일 수 있다)
- **WHEN** 꺼진 볼륨을 옮긴다
- **THEN** Task는 `volume exists:`로 시작하는 오류로 실패하고 그 파일은 지우지 않는다

### Requirement: 디스크를 옮기는 동안 같은 볼륨의 남은 사본 정리를 미룬다

노드는 사본 정리 때 기록에 든 볼륨 중 하나라도 끝나지 않은 `volume-move`의 대상이면 옮기기와 마이그레이션 어느 쪽의 기록이든 통째로 남겨야 한다(SHALL).

#### Scenario: 같은 노드에서 로컬 풀로 되옮긴다

- **GIVEN** 이 노드의 `local`로 받은 마이그레이션의 대상 기록이 남았고 볼륨은 `nas`를 가리킨다
- **WHEN** 이 노드가 그 볼륨을 `local`로 옮기는 동안 정리가 `running`을 본다
- **THEN** 사본과 기록을 그대로 둔다. 성공 뒤 볼륨의 위치와 풀이 이 노드의 `local`이면 다음 정리에서 기록만 지운다

#### Scenario: 디스크 옮기기 기록의 공유 풀로 다른 노드가 되옮긴다

- **GIVEN** 옛 `move` 기록에 공유 풀 `nas`의 사본 하나가 있다
- **WHEN** 다른 노드의 이동이 끝나고 같은 볼륨의 풀이 다시 `nas`가 된다
- **THEN** `decide_move`는 노드와 무관하게 풀 이름이 맞는 사본을 남기고 기록만 지운다. 마이그레이션의 `source`·`target` 기록은 노드도 대조한다

#### Scenario: 같은 볼륨을 또 옮긴다

- **WHEN** `move` 기록의 Task는 `failed`로 끝났지만 같은 볼륨을 옮기는 다음 Task가 `pending`이다
- **THEN** 앞 Task의 기록도 남기고, 끝나지 않은 옮기기가 없어졌을 때 볼륨의 현재 풀을 다시 읽어 남은 사본을 가린다

### Requirement: 재시작으로 끊긴 옮기기는 장치가 붙은 사본을 따른다

다시 뜬 노드는 실행 중이던 `volume-move`를 이어 하지 않고 실패로 끝내되, 도는 QEMU에 다시 붙어 VM의 디스크가 새 사본으로 갈아탄 것을
확인하면 볼륨 기록을 새 사본으로 확정하고, 볼륨 기록이 가리키지 않는 쪽의 사본을 삭제해야 한다(SHALL).

#### Scenario: 갈아타기 전에 끊겼다

- **GIVEN** 켜진 디스크를 복사하는 중에 orbivisord가 재시작했고 VM은 원본 디스크로 돌고 있다
- **WHEN** 노드가 다시 뜬다
- **THEN** Task는 `failed`이고 `status.failure.code`는 `task_interrupted`다
- **AND** 볼륨 기록의 풀은 그대로이고, Task가 `failed`가 된 뒤에 도는 정리(30분마다)가 새 사본을 지운다

#### Scenario: 갈아탄 뒤에 끊겼다

- **GIVEN** VM의 디스크가 새 사본으로 바뀐 뒤 볼륨 기록을 고치기 전에 orbivisord가 재시작했고 QEMU는 계속 돌고 있다
- **WHEN** 노드가 다시 떠 그 QEMU에 붙는다
- **THEN** Task는 `failed`로 끝나지만 볼륨 기록의 풀과 형식은 새 사본의 것이 된다
- **AND** 정리가 원본 사본을 지우며, 이때는 원본 풀의 `wipe_on_delete`를 적용하지 않는다

#### Scenario: 복사 중에 호스트가 꺼졌다

- **GIVEN** 켜진 디스크를 갈아타기 전에 호스트가 꺼져 VM의 QEMU도 없어졌다
- **WHEN** 노드가 다시 뜬다
- **THEN** Task는 `failed`이고 볼륨 기록의 풀은 원본 그대로이며, 정리가 새 사본을 지운다

### Requirement: 옮기는 중인 볼륨은 새로 열지 않는다

노드는 실행 중인 `volume-move`가 있는 볼륨을 새로 열지 않고, 그 볼륨을 쓰는 VM의 켜기는 기다렸다가 다시 시도하며 켜진 VM에 붙이는
핫플러그는 실패로 끝내야 한다(SHALL).

#### Scenario: 복사 중에 켜기를 요청한다

- **GIVEN** 꺼진 VM의 디스크를 복사하는 `volume-move`가 실행 중이다
- **WHEN** 사용자가 VM을 켠다
- **THEN** 켜기 요청은 옮기기 때문에 거절되지 않지만 QEMU는 뜨지 않는다
- **AND** 노드는 2초(기본값) 간격으로 다시 시도해 옮기기가 끝난 뒤 새 풀의 사본으로 켠다
- **AND** 옮기기가 10분 넘게 걸리면 켜기 Task(`vm-start`)는 `timed out after 600s`로 실패하지만 VM은 옮기기가 끝난 뒤 켜진다

#### Scenario: 옮기는 볼륨을 켜진 VM에 붙인다

- **GIVEN** 붙지 않은 볼륨 `data`를 옮기는 Task가 실행 중이다
- **WHEN** `data`를 켜진 VM에 붙인다
- **THEN** 핫플러그 Task는 `disk "data" was not added:`가 든 오류로 실패한다

### Requirement: 취소한 옮기기는 원본에서 끝난다

API는 끝나지 않은 `volume-move`에 `POST /tasks/{key}/cancel`을 받으면 202로 답하고, 실행기는 복사하는 동안 1초마다 취소 요청을 보아
복사를 끊고 Task를 `task_cancelled`로 실패 처리해야 한다(SHALL).

#### Scenario: 복사 중에 취소한다

- **GIVEN** 켜진 VM의 볼륨 `boot`를 풀 `local`에서 `other`로 복사하는 중이다
- **WHEN** 그 Task를 취소한다
- **THEN** 202이고 Task는 `failed`, `status.failure.code`는 `task_cancelled`가 된다
- **AND** 볼륨 기록의 풀은 `local` 그대로다
- **AND** 감사 로그의 설명은 `task <Task id> cancel requested`다

#### Scenario: 줄에서 기다리는 옮기기

- **GIVEN** `volume-move` Task가 같은 줄의 앞 Task를 기다리며 `pending`이다
- **WHEN** 그 Task를 취소한다
- **THEN** 202지만 Task는 `pending`으로 남고, 차례가 와 시작한 뒤 `task_cancelled`로 실패한다

#### Scenario: 거듭 취소한다

- **GIVEN** 이미 취소를 요청했고 Task가 아직 끝나지 않았다
- **WHEN** 취소를 다시 부른다
- **THEN** 202다

#### Scenario: 이미 끝난 Task

- **WHEN** 끝난 옮기기 Task를 취소한다
- **THEN** 409 `not_cancellable`이다

#### Scenario: 복사가 먼저 끝난다

- **WHEN** 취소 요청을 202로 받았지만 실행기가 그것을 보기 전에 복사와 갈아타기가 끝난다
- **THEN** 옮기기는 그대로 확정되고 Task는 `succeeded`다

### Requirement: 디스크 옮기기와 복사 중 마이그레이션 및 이중화 시작을 취소할 수 있다

API는 `POST /tasks/{key}/cancel`을 끝나지 않은 `volume-move`와 `vm-ft-protect`, 시작하지 않았거나 진행 단계가 없거나 `queued`·`copying-disks`인
`vm-migrate`에만 허용하고 그 밖의 Task는 409 `not_cancellable`로 거절해야 한다(SHALL).

#### Scenario: 이중화 시작 중 취소

- **GIVEN** 대상 VM의 `vm.config` 권한이 있고 실행 노드는 `disk-move`를 안다
- **WHEN** 실행 중인 `vm-ft-protect` 작업의 취소를 요청한다
- **THEN** 202로 취소 요청을 받으며 `vm-migrate`의 복사 단계 제한을 적용하지 않는다

#### Scenario: 마이그레이션의 단계

- **GIVEN** 끝나지 않은 `vm-migrate` Task가 있다
- **WHEN** 취소를 부른다
- **THEN** 시작 전이거나 진행 단계가 `queued`·`copying-disks`이거나 아직 진행이 적히지 않았으면 202다
- **AND** 그 밖의 단계(`measuring`·`migrating`·`migrating-memory`)면 409 `not_cancellable`이다

#### Scenario: 다른 종류의 Task

- **WHEN** 볼륨 만들기 Task를 취소한다
- **THEN** 409 `not_cancellable`이다

#### Scenario: 실행 노드가 취소를 모른다

- **GIVEN** Task를 맡은 노드가 `disk-move`를 알리지 않았다
- **WHEN** 취소를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 취소 권한은 Task 종류의 대상에서 본다

API는 `volume-move`의 취소에는 볼륨의 `storage.allocate`를, `vm-migrate`의 취소에는 VM의 `vm.migrate`를, `vm-ft-protect`의 취소에는 VM의 `vm.config`를 요구해야 한다(SHALL).

#### Scenario: 볼륨 권한이 없는 사용자

- **GIVEN** 사용자가 옮기는 볼륨을 볼 수 있지만 `storage.allocate`는 없다
- **WHEN** 그 `volume-move` Task를 취소한다
- **THEN** 403 `forbidden`이고 Task는 계속 돈다

#### Scenario: 볼륨이 없어졌다

- **GIVEN** Task의 대상 볼륨이 더는 없다
- **WHEN** 취소를 부른다
- **THEN** 409 `not_cancellable`이다

### Requirement: CLI는 같은 API로 옮기고 끝까지 기다린다

CLI는 `orbivisorctl volume move`와 `orbivisorctl vm disk move`에서 `--preview`면 계획만 보이고 `--no-wait`면 Task id만 알리며, 둘 다
없으면 옮기기 Task가 끝날 때까지 대기해야 한다(SHALL).

#### Scenario: 볼륨을 옮긴다

- **WHEN** `orbivisorctl volume move db-data --pool fast`를 실행한다
- **THEN** Task를 24시간까지 기다리고, 성공하면 `volume db-data moved to pool fast`를 출력한다

#### Scenario: 계획만 본다

- **WHEN** `orbivisorctl volume move db-data --pool fast --preview`를 실행한다
- **THEN** 방식·노드·형식·필요한 공간을 출력하고 막는 까닭은 `problem [<코드>]: <설명>` 줄로 보인다
- **AND** 옮기기 Task를 만들지 않는다
- **AND** `-o json`을 주면 미리보기 API의 답을 JSON 그대로 출력한다

#### Scenario: VM의 디스크가 아니다

- **WHEN** `orbivisorctl vm disk move db-1 other-data --pool fast`를 실행했는데 `other-data`가 `db-1` 스펙의 디스크가 아니다
- **THEN** `VM db-1 has no disk other-data`로 실패하고 옮기기를 요청하지 않는다

#### Scenario: 취소를 요청한다

- **WHEN** `orbivisorctl task cancel <Task id>`를 실행한다
- **THEN** 취소 API를 부르고, 받아들여지면 Task가 끝나기를 기다리지 않고 `task <Task id>: cancel requested`를 출력한다

### Requirement: 웹은 막는 까닭이 없는 미리보기를 받은 뒤에만 옮기기를 보낸다

웹의 볼륨 화면은 사용자가 볼 수 있는 노드가 하나 이상이고 그 노드가 모두 `disk-move`를 알리며 사용자가 어딘가에 `storage.allocate`를 가졌을 때만
ISO가 아닌 볼륨에 옮기기 메뉴를 보이고, 고른 대상 풀의 미리보기가 막는 까닭 없이 돌아온 뒤에만 옮기기를 보낼 수 있게 해야 한다(SHALL).

#### Scenario: 계획을 보고 옮긴다

- **GIVEN** 풀 `local`의 qcow2 볼륨 `data`를 쓰는 VM이 없고 풀 `fast`는 raw로 받는다
- **WHEN** `data`의 메뉴에서 옮기기를 열고 `fast`를 고른다
- **THEN** `{"pool": "fast"}`로 `POST /volumes/{key}/move/-preview`를 부르고 방식과 노드, 바뀌는 형식 `qcow2 → raw`, 필요한 공간을 보인다
- **AND** 확인하면 같은 본문으로 `POST /volumes/{key}/move`를 부른다

#### Scenario: 옮길 수 없는 풀

- **GIVEN** 풀 `full`로 옮기는 미리보기의 `problems`에 `no_capacity`가 있다
- **WHEN** 대상으로 `full`을 고른다
- **THEN** 그 까닭의 `message`를 보이고 옮기기 단추는 막혀 있다

#### Scenario: 미리보기가 없다

- **WHEN** 대상 풀을 고르지 않았거나, 고른 풀의 미리보기를 한 번도 받지 못했다(요청 중이거나 실패)
- **THEN** 옮기기 단추는 막혀 있고, 실패했으면 그 오류를 보인다

#### Scenario: 고를 수 있는 풀

- **WHEN** 대화상자의 대상 풀 목록을 연다
- **THEN** 볼륨이 지금 있는 풀만 빼고 사용자가 볼 수 있는 풀이 모두 있다(준비되지 않은 풀도 빼지 않는다)

#### Scenario: 준비되지 않은 볼륨

- **WHEN** `status.phase`가 `ready`가 아닌 볼륨의 줄 메뉴를 연다
- **THEN** 옮기기 메뉴는 까닭과 함께 막혀 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 미리보기와 옮기기는 같은 판단을 쓴다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-api/src/disk_move.rs::preview_move` `crates/orbivisor-api/src/disk_move.rs::move_volume` `crates/orbivisor-api/src/disk_move.rs::begin_move` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-types/src/ft.rs::ft_allows` | `crates/orbivisor-api/tests/disk_move.rs::preview_shows_the_plan_and_its_problems` `crates/orbivisor-api/tests/disk_move.rs::a_stopped_disk_is_copied_to_the_new_pool` | 시험 |
| 대상은 지금과 다른, 있는 풀이다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-api/src/disk_move.rs::same_volume_group` `crates/orbivisor-api/src/tasks/volume_move.rs::run` | `crates/orbivisor-api/tests/disk_move.rs::preview_shows_the_plan_and_its_problems` `crates/orbivisor-api/tests/disk_move.rs::a_disk_does_not_move_inside_one_volume_group` | 시험 |
| 볼륨과 대상 풀 양쪽의 할당 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/disk_move.rs::require_target` `crates/orbivisor-api/src/authz/owners.rs::pool_target` `crates/orbivisor-api/src/authz/owners.rs::around_volume` `crates/orbivisor-api/src/authz/mod.rs::require` | — | 코드 |
| 공유 볼륨은 쓰는 VM마다 디스크 권한도 있어야 한다 | `crates/orbivisor-api/src/authz/mod.rs::require_shared_users` `crates/orbivisor-api/src/authz/mod.rs::require_volumes` | `crates/orbivisor-api/tests/disk_move.rs::a_shared_volume_needs_rights_on_the_vms_using_it` | 시험 |
| 모든 노드가 기능을 알릴 때만 옮긴다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::DISK_MOVE` `crates/orbivisor-types/src/node.rs::ENCRYPTED_DISK_MOVE` | `crates/orbivisor-api/tests/disk_move.rs::encrypted_moves_wait_for_every_node_to_know_them` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 준비된 독립 디스크와 조건에 맞는 컨테이너 루트만 옮긴다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-api/src/snapshots.rs::count_snapshots` `crates/orbivisor-api/src/containers.rs::check_root_pool` `crates/orbivisor-api/src/containers.rs::refuse` | — | 코드 |
| 다른 작업이 걸린 볼륨과 자리 잡지 않은 VM의 디스크는 받지 않는다 | `crates/orbivisor-api/src/disk_move.rs::move_volume` `crates/orbivisor-api/src/disk_move.rs::begin_move` `crates/orbivisor-api/src/volumes.rs::check_not_deleting` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | — | 코드 |
| 공유 볼륨은 모두 꺼진 뒤 공유 풀로만 옮긴다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-types/src/storage.rs::is_shared` | — | 코드 |
| 방식은 쓰는 VM이 켜져 있는지로 정한다 | `crates/orbivisor-api/src/disk_move.rs::vm_live` `crates/orbivisor-api/src/disk_move.rs::MoveMode` | `crates/orbivisor-api/tests/disk_move.rs::preview_shows_the_plan_and_its_problems` `crates/orbivisor-api/tests/disk_move.rs::a_running_disk_moves_live_and_can_be_cancelled` | 시험 |
| 두 풀을 모두 쓸 수 있는 노드에서 실행한다 | `crates/orbivisor-api/src/disk_move.rs::pick_node` `crates/orbivisor-types/src/storage.rs::pool_usable_on` | — | 코드 |
| 대상 풀이 담는 형식이면 형식을 바꾸지 않는다 | `crates/orbivisor-api/src/disk_move.rs::move_format` `crates/orbivisor-types/src/storage.rs::pool_formats` | `crates/orbivisor-api/src/disk_move.rs::move_keeps_the_format_when_the_target_holds_it` | 시험 |
| 대상 풀의 남은 공간이 모자라면 받지 않는다 | `crates/orbivisor-api/src/disk_move.rs::plan_move` | — | 코드 |
| 대상 형식과 복사 방식에 따른 필요 공간 | `crates/orbivisor-api/src/disk_move.rs::plan_move` `crates/orbivisor-api/src/disk_move.rs::copies_holes` | `crates/orbivisor-api/tests/disk_move.rs::a_live_raw_copy_needs_the_whole_size` `crates/orbivisor-api/src/storage_balance.rs::a_raw_copy_of_a_running_or_encrypted_disk_takes_its_holes` | 시험 |
| 옮기기는 VM의 줄에서 시간 제한 없이 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/volume_move.rs::live_copy` `crates/orbivisor-api/src/tasks/migrate.rs::DISK_STALL` `crates/orbivisor-driver/src/qemu.rs::wait_mirrors_ready` | — | 코드 |
| 실행할 때 방식을 다시 정한다 | `crates/orbivisor-api/src/tasks/volume_move.rs::run` | — | 코드 |
| 켜진 디스크는 VM을 멈추지 않고 갈아탄다 | `crates/orbivisor-api/src/tasks/volume_move.rs::live_copy` `crates/orbivisor-driver/src/qemu/disk_move.rs::move_disk_in_place` `crates/orbivisor-driver/src/qemu/disk_move.rs::fit_target` | `crates/orbivisor-api/tests/disk_move.rs::a_running_disk_moves_live_and_can_be_cancelled` `crates/orbivisor-driver/tests/qemu_driver.rs::a_running_disk_moves_onto_a_larger_encrypted_copy` `crates/orbivisor-driver/tests/qemu_driver.rs::a_running_disk_moves_onto_a_smaller_qcow2_copy` | 시험 |
| 옮기기 Task는 단계와 복사한 양을 알린다 | `crates/orbivisor-api/src/tasks/migrate.rs::report_copy` `crates/orbivisor-api/src/tasks/migrate.rs::PROGRESS_INTERVAL` `crates/orbivisor-api/src/tasks/volume_move.rs::offline_copy` `crates/orbivisor-api/src/tasks.rs::DELETE_WIPING` | — | 코드 |
| 옮긴 볼륨은 id와 이름을 지키고 원본을 남기지 않는다 | `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-api/src/tasks/volume_move.rs::offline_copy` `crates/orbivisor-reconciler/src/resolve.rs::move_volume` | `crates/orbivisor-api/tests/disk_move.rs::a_stopped_disk_is_copied_to_the_new_pool` `crates/orbivisor-reconciler/tests/resolve.rs::apply_disk_moves_drops_the_base_of_a_linked_clone` | 시험 |
| 옮긴 뒤 기록의 크기는 새 사본을 따른다 | `crates/orbivisor-api/src/tasks/volume_move.rs::record_moved_size` `crates/orbivisor-api/src/tasks.rs::record_grown_size` | `crates/orbivisor-api/tests/disk_move.rs::a_moved_volume_records_the_size_of_its_new_copy` `crates/orbivisor-driver/tests/lvm_storage.rs::an_encrypted_raw_volume_grows_once_when_moved_back_and_forth` | 시험 |
| 암호화 볼륨은 같은 키로 암호화한 사본으로 옮긴다 | `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-api/src/tasks.rs::volume_secret` | `crates/orbivisor-api/tests/disk_move.rs::an_encrypted_volume_moves_with_its_key` | 시험 |
| 원본 사본은 원본 풀의 지우기 정책을 따른다 | `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-api/src/tasks.rs::wipe_before_delete` `crates/orbivisor-driver/src/storage/wipe.rs::needed` | — | 코드 |
| 복사하다 실패한 옮기기는 원본을 그대로 둔다 | `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-api/src/tasks/volume_move.rs::delete_copy` `crates/orbivisor-api/src/tasks/volume_move.rs::offline_copy` | — | 코드 |
| 디스크를 옮기는 동안 같은 볼륨의 남은 사본 정리를 미룬다 | `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/migration_disks.rs::being_moved` `crates/orbivisor-api/src/migration_disks.rs::decide_move` `crates/orbivisor-types/src/task.rs::is_finished` `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-reconciler/src/resolve.rs::move_volume` `crates/orbivisor-api/src/migration_disks.rs::decide` | `crates/orbivisor-api/tests/incoming.rs::sweep_leaves_a_disk_being_moved_alone` | 시험 |
| 재시작으로 끊긴 옮기기는 장치가 붙은 사본을 따른다 | `crates/orbivisor-api/src/tasks/volume_move.rs::settle` `crates/orbivisor-driver/src/qemu/disk_move.rs::settle_move` `crates/orbivisor-api/src/migration_disks.rs::decide_move` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_every` | — | 코드 |
| 옮기는 중인 볼륨은 새로 열지 않는다 | `crates/orbivisor-reconciler/src/resolve.rs::VolumeMoving` `crates/orbivisor-reconciler/src/resolve.rs::runtime_disk` `crates/orbivisor-reconciler/src/config.rs::retry_interval` `crates/orbivisor-api/src/vms.rs::act_on_vm` | — | 코드 |
| 취소한 옮기기는 원본에서 끝난다 | `crates/orbivisor-api/src/disk_move.rs::cancel_task` `crates/orbivisor-api/src/tasks/volume_move.rs::watch_cancel` `crates/orbivisor-api/src/tasks/volume_move.rs::until_cancelled` `crates/orbivisor-types/src/task.rs::CANCEL_LABEL` | `crates/orbivisor-api/tests/disk_move.rs::a_running_disk_moves_live_and_can_be_cancelled` | 시험 |
| 디스크 옮기기와 복사 중 마이그레이션 및 이중화 시작을 취소할 수 있다 | `crates/orbivisor-api/src/disk_move.rs::cancellable` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | — | 코드 |
| 취소 권한은 Task 종류의 대상에서 본다 | `crates/orbivisor-api/src/disk_move.rs::cancel_task` `crates/orbivisor-api/src/authz/mod.rs::require_volumes` | — | 코드 |
| CLI는 같은 API로 옮기고 끝까지 기다린다 | `crates/orbivisorctl/src/disk_move.rs::volume_move` `crates/orbivisorctl/src/disk_move.rs::vm_disk_move` `crates/orbivisorctl/src/disk_move.rs::task_cancel` `crates/orbivisorctl/src/client.rs::IMPORT_WAIT` | — | 코드 |
| 웹은 막는 까닭이 없는 미리보기를 받은 뒤에만 옮기기를 보낸다 | `web/src/storage/MoveVolumeDialog.tsx::MoveVolumeDialog` `web/src/storage/MoveVolumeDialog.tsx::MovePlanView` `web/src/storage/VolumesPage.tsx::VolumesPage` | `web/src/storage/VolumesPage.test.tsx` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177에서 작업 취소 경로가 `vm-ft-protect`도 받는다. 요청 권한과 202 응답은 `crates/orbivisor-api/src/disk_move.rs::cancel_task`에서 확인했다. 보조 정리 절차는 `vm-ft`에 있다.
- **미리보기와 실행 차이** — `D-15`·`Q-18`. `plan_move`가 통과한 안정 상태의 이중화 VM 디스크에서도 Task 생성 시 `check_op`가 `volume-move`를 거절한다. `problems`가 비어도 실행은 409 `ft_active`가 될 수 있다. 코드로만 확인했다.

- **병합 시 추가 대조** — `07e2fcaf`의 `same_volume_group`은 `LvmThin`과 `LvmShared` 양쪽의 `vg` 이름을 비교한다. 서로 다른 씬 풀을 쓴 사례는 회귀 시험의 단언을 읽어 확인했다. 공유 LVM을 포함하는 조합과 정리 기록보다 검사가 앞서는 순서는 코드로 확인했다. 이미 대상 풀에 있는 작업은 이전처럼 성공으로 끝난다.
- **계보**:
  - 계획 192(`docs/superpowers/specs/2026-12-30-plan192-storage-balance-design.md` 제3절)에서 raw 복사의 필요 공간을 조정하고 수동·자동 이동이 `begin_move`를 공유하게 했다.
  - 설계 `docs/superpowers/specs/2026-12-17-disk-move-shared-disk-design.md`와 계획 121이 옮기기·미리보기·취소와 기능 `disk-move`를 만들었다.
    공유 볼륨의 쓰는 VM 권한 확인은 계획 121의 보안 검토에서 더해졌다.
  - 계획 145가 암호화 볼륨을 막던 409 `volume_encrypted`를 없애고 기능 `encrypted-disk-move`와 켜진 옮기기의 대상 크기 맞춤을 더했다.
  - 계획 150이 옮긴 뒤 기록의 크기가 새 사본을 따르게 했다.
- **실기 확인**: 계획 121은 켜진 옮기기·꺼진 옮기기·취소를 실험실에서 확인했다고 적었다. 계획 145의 상태 줄도 실험실 확인이고, 계획 150은
  루프 VG에서 LVM-thin 시험을 돌렸다. "실기 미확인"이라고 밝힌 동작은 세 계획에서 찾지 못했다. 재시작으로 끊긴 옮기기는 확인했다는 기록이 없다.
- **문서와 코드의 차이**:
  - `D-1457` 계획 192 설계 제3절은 공유 LVM 대상의 미리보기도 가상 크기로 설명한다. `plan_move`에는 공유 LVM만을 이유로 가상 크기를 쓰는 분기가 없다. `Q-2013` 참조.
  - `docs/guide/storage.md` 디스크 옮기기 — "막는 것(… 옮기기는 409)"에 ISO와 공유 볼륨을 공유 풀이 아닌 곳으로 옮기기를 넣었다 — 코드는
    이 둘과 같은 풀을 400 `invalid_request`로 거절한다.
  - 같은 절 — "다른 Task(스냅샷·백업·마이그레이션)가 VM에 있음"이면 막는다 — 코드는 전원·마이그레이션 Task, 클러스터 사이 옮기기, 라이브
    복원만 막는다. 백업 Task가 있으면 202로 받아 VM의 줄에서 기다린다. 스냅샷은 Task가 아니라 스냅샷 리소스가 있으면
    `vm_has_snapshots`로 막는다.
  - 같은 절의 명령 예 — `volume move`가 "끝날 때까지 진행률"을 보인다(설계 §5.2도 stderr 진행률) — CLI는 기다리기만 하고 진행률을
    출력하지 않는다.
  - 같은 절 — 같은 노드 옮기기에는 "속도 상한만" 걸린다(설계 §5.7도 같다) — 상한은 켜진 디스크에만 걸리고 꺼진 복사에는 없다.
  - 같은 절 — 옮기는 동안 노드가 죽으면 다음 시작에서 "어느 쪽이 진짜인지 정해" 다른 쪽을 지운다 — QEMU가 함께 죽었으면 갈아탄
    뒤였는지 가리지 않고 원본을 진짜로 본다.
  - `POST /volumes/{key}/move`의 API 설명(`crates/orbivisor-api/src/disk_move.rs::move_volume`)과 설계 §5.2 — 막는 까닭이 미리보기의
    `problems`와 같다 — `volume_busy`(이미 옮기는 중)와 `volume_in_use`(지우는 중)는 옮기기만 보고 미리보기에는 나오지 않는다.
  - `docs/guide/storage.md` 공유 디스크 — "옮기기·취소는 볼륨의 `storage.allocate`와 대상 풀의 `storage.allocate`" — 취소는 대상 풀의 권한을
    보지 않는다.
  - 설계 §5.3 — 꺼진 옮기기 중 API 켜기는 409 `vm_busy` — 켜기 API는 `volume-move`를 보지 않고 받으며, reconciler가 끝날 때까지 미룬다.
  - 설계 §5.2 — CLI 옵션 `--dry-run`, `vm disk move`의 디스크 번호 — 코드는 `--preview`이고 디스크는 볼륨 이름이나 id만 받는다.
  - `crates/orbivisor-types/src/node.rs`의 `DISK_MOVE` 주석 — Task 취소도 모든 노드가 알릴 때만 받는다 — 취소는 Task를 맡은 노드 하나만 본다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 대상 형식과 복사 방식에 따른 필요 공간 — ZFS 예외·암호화 복사의 실제 바이트 수·연결 복제·할당량 미보고는 코드로 확인했다. 보조 함수 시험은 raw 여부와 실행·암호화 조건만 확인한다.
  - 옮기기 시험은 Task를 다른 노드에 두고 볼륨 위치를 직접 바꿨다. 실제 실행 노드와 저장 위치의 관계는 코드로 확인했다.
  - 사본 정리의 "같은 볼륨을 또 옮긴다". 회귀 시험의 기록은 `target`이고 `move` 기록과 다음 Task가 겹치는 경우는 코드로 확인했다.
  - 미리보기와 옮기기는 같은 판단을 쓴다: "옮기기 요청"의 감사 설명. "막는 까닭이 여럿이다"는 옮기기의 409만
    `rolling_upgrade_from_the_previous_build`가 단언한다.
  - 대상은 지금과 다른, 있는 풀이다: 시험은 상태 404·400만 보고 코드 `not_found`·`invalid_request`는 보지 않는다.
  - 공유 볼륨은 쓰는 VM마다 디스크 권한도 있어야 한다: 시험은 403과 404를 모두 통과시킨다. 403으로 정해지는 것은 코드로 확인했다.
  - 모든 노드가 기능을 알릴 때만 옮긴다: "디스크 옮기기를 모르는 노드가 있다"는 앞 판이 `disk-move`를 모를 때만 도는 단언이다(기능
    `upgrade-it`의 시험). CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 늘 도는 시험은 `encrypted-disk-move`만 본다.
  - 대상 풀이 담는 형식이면 형식을 바꾸지 않는다: "공유 LVM 풀로"(풀마다 담는 형식의 표만 시험이 있다).
  - 켜진 디스크는 VM을 멈추지 않고 갈아탄다: "속도 상한". 옮기는 동안 VM이 계속 도는지도 시험이 직접 보지 않는다(계획 121이 실험실에서
    확인했다고 적었다).
  - 옮긴 볼륨은 id와 이름을 지키고 원본을 남기지 않는다: "공유 풀에서 노드 로컬 풀로", "원본 사본을 지우지 못했다".
  - 옮긴 뒤 기록의 크기는 새 사본을 따른다: 폴더 할당량을 둔 채 단언하는 시험은 없다(`status.disk_bytes`가 비었는지만 본다).
  - 암호화 볼륨은 같은 키로 암호화한 사본으로 옮긴다: "노드가 키를 풀지 못한다".
  - 취소한 옮기기는 원본에서 끝난다: "복사 중에 취소한다"의 감사 설명, "줄에서 기다리는 옮기기", "거듭 취소한다", "복사가 먼저 끝난다".
  - 웹은 막는 까닭이 없는 미리보기를 받은 뒤에만 옮기기를 보낸다: 필요한 공간의 표시, 미리보기 요청이 실패한 때, "고를 수 있는 풀", "준비되지 않은
    볼륨", 기능·권한이 없거나 ISO일 때 메뉴가 없는 것.
- **다루지 않는 것**:
  - 자동 이동의 후보 선정과 균형 보기에서 미리보기 없이 추천 적용 — `storage-balance`
  - 볼륨을 공유 디스크로 바꾸기와 여러 VM에 붙이기(기능 `shared-disks`, `volume share`) — `shared-disks`
  - 마이그레이션의 디스크마다 풀(`pools`, `--disk-pool`)과 마이그레이션 실행기의 취소 처리 — `local-disk-migration`, 단계 `queued`의 줄 —
    `migration-admission`
  - `wipe_on_delete`의 백엔드별 지우기 방식과 볼륨 지우기 — `volumes`
  - 데이터 키와 LUKS 형식 — `disk-encryption`, 키 공급자 — `key-providers`
  - Task의 조회·줄·시간 제한의 공통 규칙 — `tasks`, 옮긴 뒤의 증분 백업 — `incremental-backups`
  - Task 서랍의 취소 단추 — `tasks`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - `Q-2013` 결함 의심 — 할당량이 가상 크기보다 작은 일반 qcow2의 공유 LVM 이동에서 `plan_move`는 할당량만 검사할 수 있다. 실제 라이브 대상은 가상 크기로 LV를 만들면서 메타데이터와 여유 공간도 잡으므로 미리보기가 통과해도 생성에 실패할 수 있다. `crates/orbivisor-api/src/disk_move.rs::plan_move`, `crates/orbivisor-api/src/tasks/volume_move.rs::run`, `crates/orbivisor-driver/src/storage/lvm.rs::lv_bytes`.
  - 결함 의심: 갈아탄 뒤 볼륨 기록을 쓰지 못하면 도는 VM이 쓰는 새 사본을 지운다. 지금 동작 — 기록 쓰기가 판 어긋남이 아닌 오류(과반수
    상실의 시간 초과 등)로 끝나면 다시 시도하지 않고 Task가 `cannot record the moved volume:`으로 실패한다. 기록은 원본 풀을 가리키므로
    30분마다 도는 정리가 QEMU를 보지 않고 새 사본을 지우고, 다음 켜기는 갈아타기 전의 원본을 연다. 의심하는 까닭 — 설계 §5.3과
    `decide_move`의 주석은 끝난 Task의 QEMU를 `settle`이 이미 맞췄다고 보지만, `settle`은 재시작으로 끊긴 때만 불린다. 마이그레이션의 확정은
    같은 오류를 60초까지 다시 시도한다. 앵커 — `crates/orbivisor-api/src/tasks/volume_move.rs::run`,
    `crates/orbivisor-reconciler/src/resolve.rs::move_volume`, `crates/orbivisor-api/src/tasks.rs::cleanup`,
    `crates/orbivisor-api/src/migration_disks.rs::decide_move`, `crates/orbivisor-api/src/tasks/migrate.rs::commit`.
  - 결함 의심: 갈아탄 뒤 드라이버가 오류를 돌려주면 쓰는 중인 새 사본을 바로 지우려 한다. 지금 동작 — 전환을 요청한 뒤 QMP 오류나 60초
    초과가 나면 드라이버는 "새 사본에 붙었다"는 확인 결과를 버리고 오류만 돌려주고, 실행기는 새 사본을 지운다. 의심하는 까닭 —
    `Hypervisor::move_disk`의 주석은 실패하면 원본에 그대로 둔다고 약속한다. 앵커 —
    `crates/orbivisor-driver/src/qemu/disk_move.rs::move_disk_in_place`, `crates/orbivisor-api/src/tasks/volume_move.rs::run`.
  - 결함 의심: 재시작 뒤 살아 있는 QEMU에 붙지 못하면 갈아타지 않은 것으로 본다. 지금 동작 — `NotAttached`도 QEMU가 없는 것과 같게 보아
    표시 파일을 지우고 정리가 새 사본을 지운다. QMP 호출이나 기록 쓰기가 실패해도 경고만 남기고 다시 맞추지 않는다. 의심하는 까닭 —
    `running_handle`의 주석은 살아 있는 VM을 꺼진 것으로 알리면 쓰고 있는 디스크를 건드린다고 경고한다. 앵커 —
    `crates/orbivisor-driver/src/qemu/disk_move.rs::settle_move`, `crates/orbivisor-driver/src/qemu.rs::running_handle`,
    `crates/orbivisor-api/src/tasks/volume_move.rs::settle`.
  - 갈아탄 뒤 기록을 고치기 전에 QEMU까지 죽으면(호스트 꺼짐) 원본을 쓰고 새 사본은 지운다. 그 사이 새 사본에만 쓴 데이터는 남지 않는다.
    `crates/orbivisor-driver/src/qemu/disk_move.rs::settle_move`의 주석이 이 결과를 밝혀 두어 의도로 읽히지만, 게스트가 디스크에 내렸다고
    알린 쓰기까지 잃는 것을 받아들인 것인지는 정하지 못했다.
  - 결함 의심: 공유 볼륨을 쓰는 VM이 여럿이면 실행기는 목록의 첫 VM만 본다. 지금 동작 — 받은 뒤 Task가 `pending`인 동안 둘째 VM이 켜지면
    막는 곳이 없고(reconciler는 `running`인 Task만 본다) 실행기는 꺼진 복사로 간다. 의심하는 까닭 — API는 쓰는 VM을 모두 보고, 실행기의 오류
    문구도 쓰는 VM을 모두 끄라고 한다. `qemu-img`의 이미지 잠금이 복사를 막는지는 확인하지 않았다. 앵커 —
    `crates/orbivisor-api/src/tasks/volume_move.rs::user`, `crates/orbivisor-reconciler/src/resolve.rs::VolumeMoving`.
  - 결함 의심: 켜기에 실패해 phase가 `failed`로 남은 꺼진 VM의 디스크는 옮길 수 없다. 지금 동작 — 미리보기는 `offline`에 막는 까닭이 없고
    옮기기는 202지만, Task는 늘 `is not running on this node (phase Failed); try again when it has settled`로 실패한다. phase는 사용자가 다시
    켤 때까지 `failed`로 남는다. 의심하는 까닭 — API의 `vm_live`·`is_stopped`는 `failed`를 꺼짐으로 보는데 실행기만 `stopped`가 아니면 켜진
    것으로 본다. 앵커 — `crates/orbivisor-api/src/tasks/volume_move.rs::run`, `crates/orbivisor-api/src/disk_move.rs::vm_live`,
    `crates/orbivisor-api/src/vms.rs::is_stopped`, `crates/orbivisor-reconciler/src/worker.rs::write_power_off`.
  - 결함 의심: `volume-move` Task를 볼륨 권한으로 읽을 수 없다. 지금 동작 — Task 주인 표에 `VolumeMove`가 없어 루트 `cluster.read`로 본다.
    볼륨과 풀의 권한만 가진 사용자는 옮기기를 시작하고 취소할 수 있지만 그 Task를 읽지 못하고, 기다리는 CLI는 Task 조회에서 실패한다.
    의심하는 까닭 — 표의 주석은 객체가 없는 Task만 루트로 본다고 하고, 같은 볼륨 Task인 `VolumeResize`·`VolumeFlatten`은 표에 있다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::task`, `crates/orbivisorctl/src/client.rs::poll_task`.
  - 결함 의심: 이미 옮기는 중이거나 지우는 중인 볼륨의 미리보기가 막는 까닭을 보이지 않는다. 지금 동작 — 미리보기는 `problems`가 비어
    있는데 옮기기는 409 `volume_busy`·`volume_in_use`다. 의심하는 까닭 — 설계 §5.2와 API 설명은 두 끝점의 판단이 하나라고 한다. 앵커 —
    `crates/orbivisor-api/src/disk_move.rs::move_volume`, `crates/orbivisor-api/src/disk_move.rs::preview_move`.
  - 결함 의심: VM에서 떼었지만 VM 스냅샷에 담긴 볼륨을 막지 않는다. 지금 동작 — VM 스냅샷은 볼륨을 쓰는 VM의 것만 센다. 의심하는 까닭 —
    볼륨 지우기는 같은 볼륨을 409 `volume_in_snapshot`으로 막고, 옮기기의 오류 문구는 스냅샷이 디스크와 함께 옮겨지지 않는다고 한다. 옮긴 뒤
    그 스냅샷으로 되돌리기가 어떻게 끝나는지는 보지 않았다. 앵커 — `crates/orbivisor-api/src/disk_move.rs::plan_move`,
    `crates/orbivisor-api/src/volumes.rs::delete_volume`.
  - 떼는 중인 디스크(VM 스펙에서는 빠졌지만 도는 QEMU에 남은 것): API는 `live`로 보지만 실행기는 스펙의 디스크만 보아 꺼진 복사를 고른다.
    이때 복사가 실제로 어떻게 끝나는지는 확인하지 못했다.
  - 실행기는 받은 뒤 생긴 스냅샷·연결 복제를 다시 확인하지 않는다. 같은 노드의 Task는 줄이 차례를 지키지만 줄은 노드마다 따로라, 공유 풀의
    볼륨을 VM의 노드가 아닌 노드가 옮길 때 겹치지 않는지는 확인하지 못했다.
  - 켜진 디스크의 새 사본을 만든 직후 만들었다는 기록을 남기기 전에 orbivisord가 죽으면 정리는 그 사본을 지우지 않는다(남의 파일일 수
    있어 남기는 쪽을 고른다는 주석이 `crates/orbivisor-api/src/migration_disks.rs::decide`에 있다).
  - 옮긴 디스크의 dirty bitmap이 이어지지 않아 다음 증분 백업이 전체가 된다는 설계 §5.3의 말은 맞다. 새 사본에 비트맵이 없어 다음 증분 요청은 모든 디스크를 전체로 담는다(`incremental-backups`의 시나리오 "디스크를 다른 풀로 옮겼다", 대장 `Q-181`). 실행 중 옮긴 디스크가 있으면 그 뒤의 풀 증분은 실패할 수 있다(대장 `Q-1032`).
  - 웹의 옮기기 대화상자에서 막는 까닭 없는 미리보기를 받은 풀을 다시 골랐을 때 다시 부른 미리보기가 실패하면, 앞서 받은 계획이 남아 오류와 함께
    보이고 옮기기 단추가 열려 있는 것으로 보인다(단추는 받은 계획만 보고 오류를 보지 않는다). 옮기기 요청은 서버가 다시 판단한다. 저장소가 적은
    판이 아닌 `query-core`로만 확인했고 화면에서 재현하지 않았다. 앵커 — `web/src/storage/MoveVolumeDialog.tsx::MoveVolumeDialog`.
- **후속 시험** — [`Q-2013` 검증 결과](../../reviews/73ce2e6f/README.md#q-2013) · `73ce2e6f`. 할당 2 GiB, 가상 8 GiB인 디스크를 여유 4 GiB인 대상으로 옮길 때 접수는 202였고 모의 드라이버의 LV 요청량은 8 GiB보다 컸다. 실제 공간 부족은 유발하지 않았다.
