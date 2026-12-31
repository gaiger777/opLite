# volume-snapshots

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 88, 91, 97, 103, 121, 127, 190, 194 · 안내서 `docs/guide/storage.md#볼륨-스냅샷과-출처-볼륨`

## Purpose

볼륨 스냅샷은 VM 전체가 아니라 볼륨 하나의 한 시점을 남긴다. 그 스냅샷이나 다른 볼륨의 지금 내용을 출처로 같은 풀에 새 볼륨을
만들 수 있다. 쿠버네티스 CSI 드라이버와 볼륨을 따로 다루는 운영자가 API·CLI로 쓰고, 웹은 볼륨을 출처로 하는 만들기만 보인다.

## Requirements

### Requirement: 찍기는 볼륨 하나의 스냅샷과 Task를 만든다

API는 `POST /volume-snapshots`를 받으면 상태가 `creating`인 `volume-snapshot` 리소스와 그것을 대상으로 하는 Task `volume-snapshot`을 만들어
202로 답하고, Task는 찍은 뒤 상태를 `ready`로, 찍은 때의 볼륨 크기와 시각을 함께 적어야 한다(SHALL).

#### Scenario: 찍기

- **GIVEN** 풀 `local`에 1 MiB qcow2 볼륨 `pv-a`가 있다
- **WHEN** `{"name": "snap-1", "volume": "pv-a"}`로 `POST /volume-snapshots`를 부른다
- **THEN** 202이고 답은 `spec.target`이 새 스냅샷의 id인 Task다
- **AND** Task가 `succeeded`가 되면 스냅샷의 `spec.volume`은 `pv-a`의 id, `status.state`는 `ready`, `status.size_bytes`는 1048576,
  `status.created_at`은 찍은 시각(유닉스 초)이다

#### Scenario: 감사 기록

- **WHEN** 위 요청이 받아들여진다
- **THEN** 감사 로그의 설명은 `volume snapshot snap-1 of pv-a`다

#### Scenario: 레이블

- **WHEN** 본문에 `"labels": {"app": "db"}`를 더해 찍는다
- **THEN** 스냅샷의 `labels`에 `app`이 `db`로 적힌다

### Requirement: 스냅샷 이름은 볼륨 스냅샷 안에서 하나다

API는 찍기 요청의 이름이 이름 규칙에 맞지 않으면 400 `invalid_request`로, 같은 이름의 볼륨 스냅샷이 있으면 409 `name_taken`으로 거절해야
한다(SHALL).

#### Scenario: 이미 있는 이름

- **GIVEN** `pv-a`의 스냅샷 `snap-1`이 있다
- **WHEN** 다른 볼륨 `pv-b`를 `snap-1`이라는 이름으로 찍는다
- **THEN** 409 `name_taken`이다

#### Scenario: 규칙에 맞지 않는 이름

- **WHEN** 이름을 `Bad_Name`으로 찍는다
- **THEN** 400 `invalid_request`다(소문자·숫자·`-`로 1~63자이고 `-`로 시작하거나 끝나지 않으며 UUID 모양이 아니어야 한다)

### Requirement: 스냅샷은 볼륨의 풀을 따라 보인다

API는 볼륨의 풀에 닿는 권한(전역 역할이나 루트·풀의 폴더·풀 자체에 준 역할)에 `system.read`가 있는 사용자에게만 스냅샷을 보이고, 그 밖의
사용자에게는 `GET /volume-snapshots`에서 빼고 `GET /volume-snapshots/{key}`를 없는 것과 같은 404로 답해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 스냅샷이 둘 있고, 루트에서 `viewer` 역할인 사용자가 있다
- **WHEN** 그 사용자가 `GET /volume-snapshots`를 부른다
- **THEN** 200이고 `items`는 둘이다

#### Scenario: 이름이나 id로 읽는다

- **WHEN** `GET /volume-snapshots/snap-1`을 부른다
- **THEN** 200이고 그 스냅샷이다(`{key}`에는 id도 쓴다)

#### Scenario: 볼 수 없는 풀의 스냅샷

- **GIVEN** 사용자가 스냅샷의 볼륨이 붙은 VM은 볼 수 있지만 풀은 볼 수 없다
- **WHEN** 목록과 하나 읽기를 부른다
- **THEN** 목록에는 그 스냅샷이 없고 하나 읽기는 404다

#### Scenario: 공용 풀을 보는 공간 구성원

- **GIVEN** 폴더에 들지 않은 풀 `local`의 볼륨 `pv-a`에 스냅샷 `snap-1`이 있고, 사용자의 권한은 폴더 `team-a`에 준 `operator` 역할뿐이다
- **WHEN** 그 사용자가 `GET /storage-pools/local`과 `GET /volume-snapshots/snap-1`을 부른다
- **THEN** 풀은 200이지만 스냅샷은 404이고 스냅샷 목록에도 없다

#### Scenario: 레이블로 거르기

- **WHEN** `GET /volume-snapshots?label=k=v`를 부른다
- **THEN** 레이블 `k`의 값이 `v`인 스냅샷만 돌려준다

### Requirement: 찍기는 볼륨을 볼 권한과 풀의 할당 권한이 있어야 한다

API는 찍기에서 볼륨의 주인(디스크로 붙은 VM, 없으면 풀)의 `system.read`와 볼륨이 있는 풀의 `storage.allocate`를, 지우기에서 그 풀의
`storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: 할당 권한이 없는 토큰

- **GIVEN** 루트의 `system.read`만 가진 토큰이 있다
- **WHEN** 그 토큰으로 `POST /volume-snapshots`와 `DELETE /volume-snapshots/snap-1`을 부른다
- **THEN** 둘 다 403이다

#### Scenario: 할당 권한이 있는 토큰

- **GIVEN** 루트의 `storage.allocate`와 `system.read`를 가진 토큰이 있다
- **WHEN** 그 토큰으로 `pv-a`를 찍는다
- **THEN** 202다(VM 권한은 필요 없다)

#### Scenario: 볼 수 없는 볼륨

- **GIVEN** 사용자가 풀의 `storage.allocate`는 있지만 볼륨이 붙은 VM을 볼 수 없다
- **WHEN** 그 볼륨을 찍는다
- **THEN** 404다

### Requirement: 모든 노드가 기능을 알릴 때만 받는다

API는 `volume-snapshots`를 알리지 않은 노드가 하나라도 있으면 찍기, 지우기, 출처 있는 볼륨 만들기를 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** `volume-snapshots`를 알리지 않은 노드가 있다
- **WHEN** `POST /volume-snapshots`와 `source`가 있는 `POST /volumes`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이고 볼륨도 만들어지지 않는다

#### Scenario: 빈 볼륨

- **GIVEN** 같은 클러스터다
- **WHEN** `source` 없이 `POST /volumes`를 부른다
- **THEN** 202다

### Requirement: 준비된 디스크 볼륨만 찍는다

API는 찍을 볼륨이 없거나, ISO이거나, 준비되지 않았거나, 지우는 중이면 찍기를 거절해야 한다(SHALL).

#### Scenario: 지우는 중인 볼륨

- **GIVEN** 볼륨 `v1`의 Task `volume-delete`가 끝나지 않았다
- **WHEN** `v1`을 찍는다
- **THEN** 409 `volume_in_use`다

#### Scenario: 없는 볼륨

- **WHEN** 없는 볼륨 `nope`를 찍는다
- **THEN** 404다

#### Scenario: ISO와 만드는 중인 볼륨

- **WHEN** ISO 볼륨을 찍는다
- **THEN** 400 `invalid_request`다
- **AND** 아직 만드는 중인 볼륨이면 409 `volume_not_ready`다

### Requirement: 풀이 스냅샷을 담지 못하는 볼륨은 찍지 않는다

API는 볼륨의 형식이 그 풀에서 스냅샷을 담는 형식(디렉터리·NFS·CephFS·공유 LVM은 qcow2, LVM-thin·ZFS·RBD는 raw)이 아니면 찍기를 400
`snapshot_unsupported`로 거절해야 한다(SHALL).

#### Scenario: CephFS의 일반 디스크

- **GIVEN** CephFS 풀에 준비된 qcow2·raw 디스크가 하나씩 있고 둘 다 사용 중이 아니다
- **WHEN** 각 볼륨에 `POST /volume-snapshots`를 요청한다
- **THEN** qcow2는 내부 스냅샷 Task를 202로 받고 raw는 400 `snapshot_unsupported`로 거절된다

#### Scenario: 디렉터리 풀의 raw 볼륨

- **GIVEN** 디렉터리 풀 `local`에 raw 볼륨 `raw-a`가 있다
- **WHEN** `raw-a`를 찍는다
- **THEN** 400 `snapshot_unsupported`다

#### Scenario: 공유 LVM의 raw 볼륨

- **WHEN** 공유 LVM 풀의 raw 볼륨을 찍는다
- **THEN** 400 `snapshot_unsupported`다

### Requirement: 공유 LVM qcow2는 찍기 전에 스냅샷 자리를 잡는다

실행기는 공유 LVM 풀의 qcow2 볼륨을 찍기 전에(복사하려고 잠깐 찍을 때도) LV가 그 볼륨이 가질 내부 스냅샷 수만큼의 크기보다 작으면 그
크기로 늘리고 볼륨의 `status.allocated_bytes`를 고쳐야 한다(SHALL).

#### Scenario: VM 스냅샷이 하나 있는 디스크

- **GIVEN** 켜진 VM의 공유 LVM qcow2 디스크 `s0`에 메모리를 담은 VM 스냅샷이 하나 있다
- **WHEN** `s0`을 볼륨 스냅샷으로 찍는다
- **THEN** 먼저 LV를 스냅샷 두 개 몫과 메모리 상태만큼으로 늘리고, 그다음 QEMU로 디스크를 찍는다

#### Scenario: 볼륨 그룹의 공간이 모자란다

- **GIVEN** 더 잡을 몫이 노드들이 알린 볼륨 그룹의 남은 공간보다 크다
- **WHEN** 찍기를 요청한다
- **THEN** 507 `insufficient_storage`이고 스냅샷도 Task도 만들지 않는다

#### Scenario: 꺼진 볼륨의 LV를 연 뒤 예약을 확인한다

- **WHEN** 드라이버가 꺼진 공유 LVM qcow2 볼륨을 열고 보니 100 MiB 디스크에 내부 스냅샷 1개를 담을 크기에 못 미친다
- **THEN** 이미지에서 센 예약까지 `lvextend`한 뒤 태그를 찍는다
- **AND** 앞선 LVM 변경 명령이 아직 돌고 있으면 예약 검사는 일시 오류를 돌려준다

#### Scenario: 공유 LVM qcow2를 모르는 노드가 있다

- **GIVEN** `lvm-shared-qcow2`를 알리지 않은 노드가 있다
- **WHEN** 공유 LVM qcow2 볼륨을 찍는다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 켜진 VM의 디스크를 복사한다

- **GIVEN** 켜진 VM의 공유 LVM qcow2 디스크 `s0`에 스냅샷이 없다
- **WHEN** `{"volume": "s0"}`에서 새 볼륨을 만든다
- **THEN** 잠깐 쓸 태그를 찍기 전에 LV를 스냅샷 하나 몫으로 늘린다

### Requirement: 공유 볼륨은 찍거나 복사하지 않는다

API는 볼륨이 `shared`이면 다른 확인을 모두 지난 찍기와 그 볼륨을 출처로 하는 만들기도 409 `shared_disk`로 거절하고 만들던 리소스를 남기지
않아야 한다(SHALL).

#### Scenario: RBD 풀의 공유 볼륨

- **GIVEN** RBD 풀에 쓰는 VM이 모두 꺼진 공유 볼륨 `quorum`이 있다
- **WHEN** `quorum`을 찍거나 `{"volume": "quorum"}`을 출처로 새 볼륨을 만든다
- **THEN** 409 `shared_disk`다
- **AND** 새 스냅샷이나 새 볼륨은 목록에 남지 않는다

#### Scenario: NFS 풀의 공유 볼륨

- **GIVEN** NFS 풀에 공유 볼륨 `quorum`(공유 볼륨은 raw만 된다)이 있고 쓰는 VM이 모두 꺼져 있다
- **WHEN** `quorum`을 찍는다
- **THEN** 풀이 raw의 스냅샷을 담지 못하므로 400 `snapshot_unsupported`가 먼저다
- **AND** `quorum`을 출처로 새 볼륨을 만들면 409 `shared_disk`이고, 쓰는 VM이 하나이고 켜져 있으면 409 `vm_running`이 먼저다

### Requirement: 쓰는 VM이 자리 잡지 않았으면 받지 않는다

API는 볼륨을 쓰는 VM이 원하는 전원 상태(`spec.power`)에 닿지 않았거나, 끝나지 않은 전원 Task가 있거나, 마이그레이션이나 클러스터 사이
옮기기 중이거나, 라이브 복원 중이면 찍기, 지우기, 그 볼륨을 출처로 하는 만들기를 거절해야 한다(SHALL).

#### Scenario: 켜지는 중인 VM

- **GIVEN** 볼륨을 쓰는 VM의 phase가 `starting`이거나 전원 Task가 끝나지 않았다
- **WHEN** 볼륨을 찍는다
- **THEN** 409 `vm_busy`다

#### Scenario: 켜기에 실패한 VM

- **GIVEN** 볼륨을 쓰는 VM의 `spec.power`는 `running`인데 phase가 `failed`다
- **WHEN** 볼륨을 찍는다
- **THEN** 409 `vm_busy`다

#### Scenario: 마이그레이션 중인 VM

- **WHEN** 마이그레이션 중이거나 다른 클러스터로 옮기는 중인 VM이 쓰는 볼륨의 스냅샷을 지운다
- **THEN** 409 `vm_busy`다

#### Scenario: 라이브 복원 중인 VM

- **WHEN** 라이브 복원 중인 VM이 쓰는 볼륨을 찍는다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 게스트 도구 설치 중

- **WHEN** 해당 볼륨을 쓰는 VM의 `vm-template-tools` 작업이 끝나기 전에 볼륨 스냅샷 작업을 요청한다
- **THEN** 다른 조건이 맞아도 409 `vm_busy`다

### Requirement: 켜진 VM의 qcow2 디스크는 QEMU로 그 디스크만 찍는다

실행기는 켜진 VM이 쓰는 qcow2 볼륨은 그 VM의 QEMU로 디스크 하나만 찍고 지우고, 그 밖의 볼륨은 VM이 켜져 있어도 저장소로 찍고 지워야
한다(SHALL).

#### Scenario: 디스크가 둘인 켜진 VM

- **GIVEN** 켜진 VM의 첫 디스크가 `pv-b`, 둘째 디스크가 `pv-a`이고 둘 다 qcow2다
- **WHEN** `pv-a`를 찍는다
- **THEN** 둘째 디스크에만 태그가 생기고 첫 디스크와 저장소 쪽에는 태그가 없다
- **AND** 그 스냅샷을 지우면 둘째 디스크의 태그가 없어지고 VM의 디스크 목록은 그대로다

#### Scenario: 켜진 VM의 블록 풀 디스크

- **GIVEN** 켜진 VM이 LVM-thin·ZFS·RBD 볼륨을 쓴다
- **WHEN** 그 볼륨을 찍는다
- **THEN** 저장소 스냅샷으로 찍고 게스트를 얼리거나 멈추지 않는다(충돌 일관)

### Requirement: 볼륨 스냅샷의 태그는 다른 스냅샷과 이름이 겹치지 않는다

실행기는 볼륨 스냅샷을 디스크에 태그 `vs-<스냅샷 id>`로 찍어, UUID 태그를 쓰는 VM 스냅샷·백업과 이름이 겹치지 않게 해야 한다(SHALL).

#### Scenario: 찍힌 태그

- **WHEN** `pv-a`를 찍는다
- **THEN** 볼륨의 태그는 `vs-<스냅샷 id>` 하나이고, UUID로 읽히지 않는다
- **AND** VM 스냅샷 목록 `GET /snapshots`에는 나오지 않는다

#### Scenario: 남은 블록 스냅샷 정리

- **GIVEN** 블록 풀 볼륨에 볼륨 스냅샷 태그가 있다
- **WHEN** 남은 블록 스냅샷을 치우는 정리가 돈다
- **THEN** 정리는 UUID 모양 태그만 보므로 그 태그를 지우지 않는다

### Requirement: 찍지 못한 스냅샷은 까닭과 함께 남는다

실행기는 찍기 Task가 실패하면 스냅샷을 지우지 않고 `status.state`를 `failed`로, `status.error`를 그 까닭으로 적어야 한다(SHALL).

#### Scenario: 저장소가 실패한다

- **GIVEN** 저장소가 `pv-a`의 스냅샷 만들기에 실패한다
- **WHEN** `snap-bad`라는 이름으로 찍는다
- **THEN** 202이고 Task는 `failed`로 끝난다
- **AND** `snap-bad`의 `status.state`는 `failed`이고 `status.error`에 저장소의 오류가 있다

#### Scenario: 기다리는 사이 VM의 상태가 바뀌었다

- **GIVEN** 요청을 받은 뒤 Task가 시작하기 전에 볼륨을 쓰는 VM이 켜지거나 꺼지기 시작했다
- **WHEN** Task가 시작한다
- **THEN** Task는 찍지 않고 실패하며 스냅샷은 `failed`로 남는다
- **AND** 켜진 VM의 qcow2 볼륨이면 그 VM이 다른 노드에서 돌거나, 디스크가 스펙에만 있고 도는 QEMU에 아직 붙지 않았을 때도 같다

#### Scenario: 찍는 중에 orbivisord가 다시 시작한다

- **WHEN** 찍기 Task가 도는 노드의 orbivisord가 다시 시작한다
- **THEN** Task와 스냅샷은 `failed`이고 까닭은 `interrupted: orbivisord restarted while the task was running`이다

#### Scenario: 제한 시간을 넘긴다

- **GIVEN** 꺼진 qcow2 볼륨을 찍는 저장소 명령이 끝나지 않는다
- **WHEN** 찍기 Task가 시작한 지 Task 하나의 제한 시간(기본 600초)이 지난다
- **THEN** Task와 스냅샷은 `failed`이고 까닭은 `timed out after 600s`다
- **AND** 켜진 VM의 qcow2 디스크는 QMP의 한도 540초가 먼저 차서 까닭이 `cannot snapshot volume`으로 시작한다

### Requirement: 지우기는 태그를 지운 뒤 스냅샷을 지운다

API는 `DELETE /volume-snapshots/{key}`를 받으면 상태가 `creating`이 아닌 스냅샷에 Task `volume-snapshot-delete`를 만들어 202로 답하고, Task는
디스크의 태그를 지운 뒤 리소스를 지워야 한다(SHALL).

#### Scenario: 준비된 스냅샷

- **WHEN** `DELETE /volume-snapshots/snap-1`을 부른다
- **THEN** 202이고 Task가 `succeeded`가 되면 볼륨의 태그와 스냅샷이 없다
- **AND** 감사 로그의 설명은 `volume snapshot delete snap-1`이다

#### Scenario: 공유 LVM에 마지막 스냅샷이 남았다

- **GIVEN** 모든 노드가 `volume-reclaim`을 알리고 꺼진 VM의 공유 LVM qcow2 볼륨 `s0`에 `v1` 하나만 있으며 풀은 `wipe_on_delete=none`이다
- **WHEN** 돌려줄 몫이 있는 상태에서 `DELETE /volume-snapshots/v1`을 부른다
- **THEN** 태그와 리소스를 지우고 별도 `volume-reclaim`으로 `s0`의 스냅샷 0개분 예약까지 회수를 요청한다

#### Scenario: 찍지 못한 스냅샷

- **GIVEN** `snap-bad`가 `failed`다
- **WHEN** `snap-bad`를 지운다
- **THEN** 202이고 남았을지 모르는 태그까지 지운다(저장소에서 지울 때는 태그가 없어도 성공이다)

#### Scenario: 찍는 중인 스냅샷

- **GIVEN** 스냅샷의 `status.state`가 `creating`이다
- **WHEN** 그 스냅샷을 지운다
- **THEN** 409 `snapshot_not_ready`다

#### Scenario: 태그를 지우지 못한다

- **WHEN** 저장소나 QEMU가 태그 지우기에 실패한다
- **THEN** Task는 `cannot remove volume snapshot`으로 시작하는 까닭으로 실패하고 스냅샷은 남는다

#### Scenario: 지우는 중에 orbivisord가 다시 시작한다

- **WHEN** 지우기 Task가 도는 노드의 orbivisord가 스냅샷을 지우기 전에 다시 시작한다
- **THEN** Task는 `failed`이고 스냅샷은 앞의 상태로 남는다
- **AND** 다시 `DELETE /volume-snapshots/snap-1`을 부르면 202다

#### Scenario: 볼륨 기록이 없는 스냅샷

- **GIVEN** 스냅샷의 `spec.volume`이 가리키는 볼륨 기록이 없다
- **WHEN** 그 스냅샷을 지운다
- **THEN** 202이고 Task는 저장소를 건드리지 않고 스냅샷만 지운다

### Requirement: 출처에서 만든 볼륨은 독립된 전체 복사다

API는 `POST /volumes`의 `source`가 `{"snapshot": <이름|id>}`나 `{"volume": <이름|id>}`이면 Task `volume-copy`를 만들어 202로 답하고, 실행기는
출처의 내용(스냅샷이면 찍은 때, 볼륨이면 지금)을 출처와 묶이지 않은 새 볼륨으로 복사해야 한다(SHALL).

#### Scenario: 스냅샷에서

- **GIVEN** `pv-a`의 스냅샷 `snap-1`이 `ready`다
- **WHEN** `{"snapshot": "snap-1"}`을 출처로 볼륨 `pvc-2`를 만든다
- **THEN** 202이고 Task의 `spec.op.kind`는 `volume-copy`다
- **AND** Task가 `succeeded`가 되면 `pvc-2`는 준비됨이고 `spec.base`가 없으며, 내용은 `snap-1`을 찍은 때와 같다

#### Scenario: 출처를 지운다

- **GIVEN** `pvc-2`가 `snap-1`에서 만들어졌다
- **WHEN** `snap-1`과 `pv-a`를 차례로 지운다
- **THEN** 둘 다 지워지고 `pvc-2`는 남는다

#### Scenario: 꺼진 볼륨에서

- **WHEN** 켜진 VM이 쓰지 않는 `pv-a`를 `{"volume": "pv-a"}`로 출처로 삼는다
- **THEN** 스냅샷을 찍지 않고 볼륨을 그대로 읽어 복사한다

#### Scenario: 오래 걸리는 복사

- **WHEN** `volume-copy`가 600초를 넘긴다
- **THEN** Task는 끊기지 않고 계속 돈다(찍기·지우기와 달리 제한 시간이 없다)

### Requirement: 새 볼륨은 출처와 같은 풀에 출처 이상 크기로 만든다

API는 요청의 풀이 출처 볼륨의 풀과 다르거나, `size_bytes`가 출처의 크기(스냅샷이면 찍은 때 크기)보다 작거나, 출처보다 크면서 512의 배수가
아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 출처보다 작다

- **GIVEN** `snap-1`의 크기가 1 MiB다
- **WHEN** `size_bytes`를 524288로 `snap-1`에서 만든다
- **THEN** 400이고 `message`에 `size_bytes must be at least`가 있다

#### Scenario: 다른 풀

- **GIVEN** `pv-a`가 풀 `local`에 있다
- **WHEN** 풀을 `other`로 `pv-a`에서 만든다
- **THEN** 400이고 `message`에 `same pool`이 있다

### Requirement: 새 볼륨의 형식은 출처와 달라도 된다

API는 요청한 `format`이 출처의 형식과 달라도 풀이 담는 형식이면 받고, 실행기는 출처의 내용을 요청한 형식으로 바꿔 써야 한다(SHALL).

#### Scenario: 공유 LVM의 raw 볼륨을 qcow2로

- **GIVEN** 모든 노드가 `lvm-shared-qcow2`를 알리고, 공유 LVM 풀 `san`에 켜진 VM이 쓰지 않는 raw 볼륨 `db`가 있다
- **WHEN** `format`을 `qcow2`로, 출처를 `{"volume": "db"}`로 `db-q`를 만든다
- **THEN** 202이고 Task가 끝나면 `db-q`는 내용이 `db`와 같은 qcow2 볼륨이다

#### Scenario: 풀이 담지 않는 형식

- **WHEN** RBD 풀의 raw 볼륨을 출처로 `format`을 `qcow2`로 적어 만든다
- **THEN** 400 `invalid_request`이고 `message`는 `rbd pools hold raw volumes`다

### Requirement: 출처보다 큰 볼륨은 복사한 뒤 늘린다

실행기는 요청한 크기가 복사된 볼륨의 실제 크기보다 크면 복사한 뒤 볼륨을 그 크기로 늘리고 나서 준비됨으로 적어야 한다(SHALL).

#### Scenario: 두 배 크기로 만든다

- **GIVEN** 1 MiB 볼륨의 스냅샷 `snap-1`이 있다
- **WHEN** `size_bytes`를 2097152로 `snap-1`에서 `pvc-2`를 만든다
- **THEN** Task가 끝난 뒤 `pvc-2`는 준비됨이고 `spec.size_bytes`는 2097152다

### Requirement: 출처는 준비된 스냅샷이나 디스크 볼륨이다

API는 출처가 없거나, 스냅샷이 `ready`가 아니거나, 출처 볼륨이 ISO이거나 준비되지 않았거나 지우는 중이면 만들기를 거절해야 한다(SHALL).

#### Scenario: 찍지 못한 스냅샷

- **GIVEN** `snap-bad`가 `failed`다
- **WHEN** `snap-bad`에서 볼륨을 만든다
- **THEN** 409 `snapshot_not_ready`다

#### Scenario: 없는 스냅샷

- **WHEN** 없는 스냅샷 `nope`에서 볼륨을 만든다
- **THEN** 404다

#### Scenario: 지우는 중인 볼륨

- **GIVEN** `v1`의 Task `volume-delete`가 끝나지 않았다
- **WHEN** `v1`의 지금 내용에서 볼륨을 만든다
- **THEN** 409 `volume_in_use`다

#### Scenario: ISO와 만드는 중인 볼륨

- **WHEN** ISO 볼륨을 출처로 삼는다
- **THEN** 400 `invalid_request`다
- **AND** 아직 만드는 중인 볼륨이면 409 `volume_not_ready`다

#### Scenario: 디스크가 아닌 볼륨

- **WHEN** 다른 조건이 맞는 ISO 또는 컨테이너 루트를 복사 출처로 지정한다
- **THEN** 400 `invalid_request`이고 메시지는 `only disk volumes can be copied`다

### Requirement: 켜진 VM이 쓰는 볼륨은 잠깐 찍은 스냅샷에서 읽는다

실행기는 켜진 VM이 쓰는 볼륨의 지금 내용을 복사할 때 태그 `vs-<새 볼륨 id>`를 찍어 거기서 읽고, 복사가 끝나면 그 태그를 지워야
한다(SHALL).

#### Scenario: 켜진 VM의 디스크를 복제한다

- **GIVEN** 켜진 VM이 qcow2 볼륨 `pv-a`를 쓰고 `pv-a`에는 스냅샷이 하나 있다
- **WHEN** `{"volume": "pv-a"}`에서 `pvc-clone`을 만든다
- **THEN** 태그 `vs-<pvc-clone의 id>`에서 이미지 잠금을 무시하고 읽는다
- **AND** Task가 끝난 뒤 디스크에는 원래 있던 스냅샷의 태그만 남는다

#### Scenario: 스냅샷을 담지 못하는 볼륨

- **GIVEN** 켜진 VM이 디렉터리 풀의 raw 볼륨을 쓴다
- **WHEN** 그 볼륨의 지금 내용에서 새 볼륨을 만든다
- **THEN** 409 `vm_running`이다

### Requirement: Task는 볼륨을 다룰 수 있는 노드에 맡긴다

API는 찍기, 지우기, 복사의 Task를 볼륨을 쓰는 VM이 켜져 있으면 그 VM의 노드에, 아니면 노드 로컬 풀에서는 볼륨의 노드에, 공유 풀에서는 풀을
쓸 수 있는 온라인 노드에 맡겨야 한다(SHALL).

#### Scenario: 켜진 VM의 볼륨

- **GIVEN** VM이 노드 `n2`에서 켜져 있고 볼륨은 공유 풀에 있다
- **WHEN** 노드 `n1`의 API에 그 볼륨의 찍기를 요청한다
- **THEN** Task의 `spec.node`는 `n2`다

#### Scenario: 켜진 VM이 쓰지 않는 볼륨

- **GIVEN** 노드 `n1`(id가 가장 작다)과 `n2`가 모두 풀을 쓸 수 있다
- **WHEN** 노드 `n2`의 API에 찍기를 요청한다
- **THEN** NFS·CephFS·공유 디렉터리 풀의 볼륨이면 요청을 받은 `n2`가, RBD·공유 LVM 풀의 볼륨이면 id가 가장 작은 `n1`이 Task의 `spec.node`다
- **AND** 노드 로컬 풀의 볼륨이면 볼륨의 `status.node`다

#### Scenario: 풀을 쓸 수 있는 노드가 없다

- **GIVEN** 볼륨이 공유 풀에 있고, 그 풀을 쓸 수 있는 온라인 노드가 없으며, 볼륨을 쓰는 켜진 VM이 없다
- **WHEN** 찍기를 요청한다
- **THEN** 409 `pool_unavailable`이다

#### Scenario: 복사할 노드에서 풀을 쓸 수 없다

- **GIVEN** 노드 로컬 풀의 출처 볼륨이 `n2`에 있고, 풀은 `n1`에서만 준비됐다
- **WHEN** 그 볼륨을 출처로 새 볼륨을 만든다
- **THEN** 409 `pool_unavailable`이다(풀의 노드 목록에 `n2`가 없으면 409 `pool_not_on_node`다)

### Requirement: 같은 볼륨과 VM의 Task는 차례로 돈다

실행기는 찍기, 지우기, 복사를 그 볼륨을 쓰거나 VM 스냅샷에 담은 VM의 줄(그런 VM이 없으면 볼륨의 줄)에 세워, 같은 노드에서 그 줄의 앞
Task가 끝난 뒤 시작해야 한다(SHALL).

#### Scenario: 앞 작업을 기다린다

- **GIVEN** 같은 노드에서 VM의 백업 Task가 돌고 있다
- **WHEN** 그 VM의 디스크를 볼륨 스냅샷으로 찍는다
- **THEN** 202이고 찍기는 백업이 끝난 뒤 시작한다

### Requirement: 복사에 실패하면 새 볼륨을 남기지 않는다

실행기는 `volume-copy`가 실패하거나 orbivisord 재시작으로 끊기면 새 볼륨의 파일과 리소스를 지워야 한다(SHALL).

#### Scenario: 복사 실패

- **WHEN** 저장소가 복사에 실패한다
- **THEN** Task는 `cannot copy volume`으로 시작하는 까닭으로 실패한다
- **AND** 새 볼륨은 목록에서 없어져 같은 이름으로 다시 만들 수 있다

#### Scenario: 기다리는 사이 스냅샷이 지워졌다

- **GIVEN** 복사 Task가 줄에서 기다리는 동안 출처 스냅샷이 지워졌다
- **WHEN** Task가 시작한다
- **THEN** Task는 `volume snapshot was deleted`로 실패하고 새 볼륨은 지워진다

### Requirement: 암호화 볼륨의 복사본은 새 키로 암호화한다

API는 출처가 암호화 볼륨이고 요청에 `encryption`이 없으면 새 볼륨을 출처와 같은 키 공급자의 새 데이터 키로 암호화하게 해야 한다(SHALL).

#### Scenario: 암호화를 적지 않은 요청

- **GIVEN** 키 공급자 `main`으로 암호화한 볼륨 `secret`이 있다
- **WHEN** `encryption` 없이 `{"volume": "secret"}`에서 새 볼륨을 만든다
- **THEN** 새 볼륨의 `spec.encryption.provider`는 `main`이고 데이터 키는 `secret`의 것과 다르다

#### Scenario: 평문 볼륨을 암호화해 복사한다

- **GIVEN** 출처가 평문 볼륨이고 기본 키 공급자가 있다
- **WHEN** `encryption`을 `{}`로 적어 만든다
- **THEN** 새 볼륨은 기본 키 공급자로 암호화된다

### Requirement: CLI는 볼륨 스냅샷을 찍고 보고 지운다

CLI의 `volume snapshot` 명령은 같은 API를 불러, `volume snapshot create`와 `volume snapshot delete`는 `--no-wait`가 없으면 Task가 끝나기를
최대 15분 기다리고 `volume snapshot list`는 `--volume`을 주면 그 볼륨의 스냅샷만 보여야 한다(SHALL).

#### Scenario: 찍고 기다린다

- **WHEN** `orbivisorctl volume snapshot create pvc-1 --name snap-1`을 실행한다
- **THEN** Task가 성공하면 `volume snapshot snap-1 of pvc-1 created`를 출력한다

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl volume snapshot delete snap-1 --no-wait`를 실행한다
- **THEN** 바로 `volume snapshot snap-1: task <Task id>`를 출력한다

#### Scenario: 15분 안에 끝나지 않는다

- **GIVEN** 찍기 Task가 같은 VM의 긴 백업 뒤에서 기다린다
- **WHEN** `volume snapshot create`가 기다린 지 15분이 지난다
- **THEN** 명령은 `did not finish in 15 minutes`가 든 오류로 실패하고 Task는 그대로 남는다

#### Scenario: 한 볼륨의 목록

- **WHEN** `orbivisorctl volume snapshot list --volume pvc-1`을 실행한다
- **THEN** `NAME`, `VOLUME`, `STATE`, `SIZE`, `CREATED`, `ERROR` 열에 `pvc-1`(이름이나 id)의 스냅샷만 나온다

### Requirement: CLI는 빠진 값을 출처에서 채운다

CLI는 `volume create`에 `--from-snapshot`이나 `--from-volume`이 있으면 주지 않은 풀·크기·형식을 출처의 값(스냅샷의 크기는 찍은 때 크기)으로
채워야 한다(SHALL).

#### Scenario: 스냅샷만 준다

- **GIVEN** 풀 `ceph`의 raw 볼륨이 지금은 1024바이트이고 스냅샷 `snap-1`은 512바이트일 때 찍었다
- **WHEN** `orbivisorctl volume create pvc-2 --from-snapshot snap-1`을 실행한다
- **THEN** 본문은 `pool`이 `ceph`, `size_bytes`가 512, `format`이 `raw`, `source`가 `{"snapshot": "snap-1"}`이다

#### Scenario: 출처를 둘 준다

- **WHEN** `--from-snapshot`과 `--from-volume`을 함께 준다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다

### Requirement: 웹은 준비된 디스크 볼륨을 원본으로 보인다

웹의 볼륨 만들기 카드는 모든 노드가 `volume-snapshots`를 알릴 때만 원본으로 준비된 디스크 볼륨을 보이고, 원본을 고르면 풀을 원본의 풀로
고정하고 원본보다 작은 크기로는 만들지 못하게 해야 한다(SHALL).

#### Scenario: 원본을 고른다

- **GIVEN** 풀 `big`의 3.5 GiB raw 볼륨 `noble`, ISO 볼륨 하나, 만드는 중인 볼륨 하나가 있다
- **WHEN** 원본 칸을 열어 `noble`을 고른다
- **THEN** 고를 수 있는 것은 빈 볼륨과 `noble`뿐이고, 크기 칸은 4(GiB 올림), 풀은 `big`이 된다

#### Scenario: 원본보다 작은 크기

- **GIVEN** 원본으로 `noble`을 골랐다
- **WHEN** 크기를 2 GiB로 바꾸고 만들기를 누른다
- **THEN** 요청을 보내지 않고 원본(3.5 GiB)보다 작을 수 없다고 알린다

### Requirement: 웹은 공유 LVM raw 볼륨에 qcow2로 복사를 보인다

웹의 볼륨 화면은 모든 노드가 `lvm-shared-qcow2`를 알리면 공유 LVM 풀의 raw 디스크 볼륨 메뉴에 "qcow2로 복사"를 보이고, 그 볼륨을 출처로 같은
풀에 같은 크기의 qcow2 볼륨을 만들게 해야 한다(SHALL).

#### Scenario: 꺼진 볼륨을 복사한다

- **GIVEN** 공유 LVM 풀 `san`에 켜진 VM이 쓰지 않는 16 GiB raw 볼륨 `db`가 있다
- **WHEN** `db`의 메뉴에서 "qcow2로 복사"를 고르고 이름을 바꾸지 않은 채 확인한다
- **THEN** `POST /volumes`의 본문은 `name`이 `db-q`, `spec`이 `{"pool": "san", "size_bytes": 17179869184, "format": "qcow2"}`, `source`가
  `{"volume": "db"}`다

#### Scenario: 켜진 VM의 디스크

- **GIVEN** 켜진 VM이 공유 LVM 풀의 raw 볼륨 `busy`를 쓴다
- **WHEN** `busy`의 메뉴를 연다
- **THEN** "qcow2로 복사"는 막혀 있고 까닭은 `쓰는 VM을 먼저 정지하세요.`다

#### Scenario: 메뉴가 없는 볼륨

- **WHEN** 다른 풀의 qcow2 볼륨이나, `lvm-shared-qcow2`를 알리지 않은 노드가 있는 클러스터의 볼륨 메뉴를 연다
- **THEN** "qcow2로 복사"가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 찍기는 볼륨 하나의 스냅샷과 Task를 만든다 | `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::create` `crates/orbivisor-types/src/storage.rs::VolumeSnapshotStatus` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_volume_snapshot_is_taken_listed_and_deleted` | 시험 |
| 스냅샷 이름은 볼륨 스냅샷 안에서 하나다 | `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/resource.rs::validate_name` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_volume_snapshot_is_taken_listed_and_deleted` `crates/orbivisor-api/tests/volume_snapshots.rs::unsupported_volumes_are_refused` | 시험 |
| 스냅샷은 볼륨의 풀을 따라 보인다 | `crates/orbivisor-api/src/resources.rs::list_volume_snapshots` `crates/orbivisor-api/src/resources.rs::get_volume_snapshot` `crates/orbivisor-api/src/authz/owners.rs::volume_snapshot` `crates/orbivisor-api/src/authz/owners.rs::around_volume_snapshot` `crates/orbivisor-types/src/authz_eval.rs::object_target` | — | 코드 |
| 찍기는 볼륨을 볼 권한과 풀의 할당 권한이 있어야 한다 | `crates/orbivisor-api/src/volume_snapshots.rs::require_volume_data` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/volume_snapshots.rs::snapshots_need_storage_allocate_on_the_pool` | 시험 |
| 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::VOLUME_SNAPSHOTS` `crates/orbivisor-api/src/volumes.rs::check_source` `crates/orbivisor-api/src/volume_snapshots.rs::delete_volume_snapshot` | `crates/orbivisor-api/tests/volume_snapshots.rs::mixed_versions_refuse_volume_snapshots` | 시험 |
| 준비된 디스크 볼륨만 찍는다 | `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/volumes.rs::check_not_deleting` | `crates/orbivisor-api/tests/volume_wipe.rs::a_volume_being_deleted_cannot_be_attached_snapshotted_or_copied` `crates/orbivisor-api/tests/volume_snapshots.rs::unsupported_volumes_are_refused` | 시험 |
| 풀이 스냅샷을 담지 못하는 볼륨은 찍지 않는다 | `crates/orbivisor-api/src/volume_snapshots.rs::check_snapshot_support` `crates/orbivisor-types/src/storage.rs::pool_kind_supports_snapshots` `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/snapshots.rs::block_snapshot_kind` | `crates/orbivisor-api/tests/volume_snapshots.rs::unsupported_volumes_are_refused` `crates/orbivisor-types/src/storage.rs::cephfs_is_a_shared_file_pool` | 시험 |
| 공유 LVM qcow2는 찍기 전에 스냅샷 자리를 잡는다 | `crates/orbivisor-api/src/tasks/snapshot.rs::reserve_lvs` `crates/orbivisor-api/src/snapshot_reserve.rs::reserves` `crates/orbivisor-api/src/snapshot_reserve.rs::check_room` `crates/orbivisor-types/src/node.rs::LVM_SHARED_QCOW2` `crates/orbivisor-driver/src/storage/lvm.rs::snapshot_create` `crates/orbivisor-driver/src/storage/lvm.rs::reserve_snapshot` | `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_shared_qcow2_snapshots_reserve_the_lv_first` `crates/orbivisor-driver/src/storage/lvm.rs::shared_snapshots_keep_and_take_the_room_they_need` `crates/orbivisor-driver/src/storage/lvm.rs::shared_reserve_waits_for_an_earlier_lvm_command` | 시험 |
| 공유 볼륨은 찍거나 복사하지 않는다 | `crates/orbivisor-api/src/tasks.rs::check_shared_disks` `crates/orbivisor-api/src/volume_snapshots.rs::check_snapshot_support` `crates/orbivisor-api/src/volumes.rs::check_source` `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot` `crates/orbivisor-api/src/volumes.rs::create_volume` | — | 코드 |
| 쓰는 VM이 자리 잡지 않았으면 받지 않는다 | `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | — | 코드 |
| 켜진 VM의 qcow2 디스크는 QEMU로 그 디스크만 찍는다 | `crates/orbivisor-api/src/tasks/volume_snapshot.rs::running_user` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::take` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::drop_tag` `crates/orbivisor-driver/src/qemu.rs::snapshot_disk` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_running_vm_disk_is_snapshotted_through_qemu` | 시험 |
| 볼륨 스냅샷의 태그는 다른 스냅샷과 이름이 겹치지 않는다 | `crates/orbivisor-types/src/storage.rs::volume_snapshot_tag` `crates/orbivisor-api/src/tasks.rs::sweep_block_tags` | `crates/orbivisor-types/src/storage.rs::volume_snapshot_tags_have_their_own_namespace` `crates/orbivisor-api/tests/volume_snapshots.rs::a_volume_snapshot_is_taken_listed_and_deleted` | 시험 |
| 찍지 못한 스냅샷은 까닭과 함께 남는다 | `crates/orbivisor-api/src/tasks/volume_snapshot.rs::failed` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::running_user` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/failure.rs::INTERRUPTED` `crates/orbivisor-driver/src/qemu.rs::SNAPSHOT_TIMEOUT` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_failed_snapshot_is_kept_as_failed` | 시험 |
| 지우기는 태그를 지운 뒤 스냅샷을 지운다 | `crates/orbivisor-api/src/volume_snapshots.rs::delete_volume_snapshot` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::delete` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::offer` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_volume_snapshot_is_taken_listed_and_deleted` `crates/orbivisor-api/tests/volume_snapshots.rs::a_failed_snapshot_is_kept_as_failed` `crates/orbivisor-api/tests/volume_reclaim.rs::deleting_a_volume_snapshot_gives_its_share_back` | 시험 |
| 출처에서 만든 볼륨은 독립된 전체 복사다 | `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-driver/src/storage/storages.rs::copy_volume` | `crates/orbivisor-api/tests/volume_snapshots.rs::volumes_are_made_from_a_snapshot_or_a_volume` `crates/orbivisor-driver/tests/dir_storage.rs::a_volume_snapshot_copies_into_a_new_volume_of_the_same_pool` | 시험 |
| 새 볼륨은 출처와 같은 풀에 출처 이상 크기로 만든다 | `crates/orbivisor-api/src/volumes.rs::check_source` | `crates/orbivisor-api/tests/volume_snapshots.rs::volumes_are_made_from_a_snapshot_or_a_volume` | 시험 |
| 새 볼륨의 형식은 출처와 달라도 된다 | `crates/orbivisor-api/src/volumes.rs::check_volume_format` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy` `crates/orbivisor-driver/src/storage.rs::copy_volume` | `crates/orbivisor-driver/src/storage.rs::copy_volume_passes_snapshot_and_share_options` | 시험 |
| 출처보다 큰 볼륨은 복사한 뒤 늘린다 | `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy` `crates/orbivisor-api/src/tasks.rs::mark_ready` | `crates/orbivisor-api/tests/volume_snapshots.rs::volumes_are_made_from_a_snapshot_or_a_volume` | 시험 |
| 출처는 준비된 스냅샷이나 디스크 볼륨이다 | `crates/orbivisor-api/src/volumes.rs::check_source` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_failed_snapshot_is_kept_as_failed` `crates/orbivisor-api/tests/volume_snapshots.rs::volumes_are_made_from_a_snapshot_or_a_volume` `crates/orbivisor-api/tests/volume_wipe.rs::a_volume_being_deleted_cannot_be_attached_snapshotted_or_copied` | 시험 |
| 켜진 VM이 쓰는 볼륨은 잠깐 찍은 스냅샷에서 읽는다 | `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy` `crates/orbivisor-api/src/volumes.rs::check_source` | `crates/orbivisor-api/tests/volume_snapshots.rs::a_running_vm_disk_is_snapshotted_through_qemu` | 시험 |
| Task는 볼륨을 다룰 수 있는 노드에 맡긴다 | `crates/orbivisor-api/src/volume_snapshots.rs::volume_task_node` `crates/orbivisor-api/src/volumes.rs::volume_node` `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::check_pool_on` | — | 코드 |
| 같은 볼륨과 VM의 Task는 차례로 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| 복사에 실패하면 새 볼륨을 남기지 않는다 | `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks.rs::remove_volume` `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy` | — | 코드 |
| 암호화 볼륨의 복사본은 새 키로 암호화한다 | `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/encryption.rs::fill` `crates/orbivisor-api/src/encryption.rs::fresh` | — | 코드 |
| CLI는 볼륨 스냅샷을 찍고 보고 지운다 | `crates/orbivisorctl/src/volume.rs::volume_snapshot` `crates/orbivisorctl/src/volume.rs::VolumeSnapshotCmd` `crates/orbivisorctl/src/client.rs::wait_task` `crates/orbivisorctl/src/client.rs::TASK_WAIT` | — | 코드 |
| CLI는 빠진 값을 출처에서 채운다 | `crates/orbivisorctl/src/volume.rs::create_from_body` `crates/orbivisorctl/src/volume.rs::source_body` | `crates/orbivisorctl/src/volume.rs::source_body_takes_the_shape_of_the_source` `crates/orbivisorctl/src/cli.rs::volume_format_defaults_to_pool_kind` | 시험 |
| 웹은 준비된 디스크 볼륨을 원본으로 보인다 | `web/src/storage/create/VolumeCard.tsx::copySources` `web/src/storage/create/VolumeCard.tsx::VolumeCard` | `web/src/storage/VolumesPage.test.tsx` | 시험 |
| 웹은 공유 LVM raw 볼륨에 qcow2로 복사를 보인다 | `web/src/storage/SanParts.tsx::CopyToQcow2Dialog` `web/src/storage/VolumesPage.tsx::VolumesPage` `web/src/storage/san.ts::onSharedLvm` | `web/src/storage/SanParts.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS 볼륨에 파일 풀의 내부 스냅샷 규칙을 적용했다.
  - 계획 190 §3·4는 LV를 연 뒤 예약을 다시 확인하고 볼륨 스냅샷 삭제 뒤 회수를 요청하도록 했다.
  - 설계 `docs/superpowers/specs/2026-12-05-kubernetes-design.md` §7.3과 계획 88(단계 88-3)이 볼륨 스냅샷, 출처 있는 만들기, CLI, 기능
    `volume-snapshots`를 만들었다. 단계 88-4가 토큰 울타리와 목록의 `?label=`을 더했다.
  - 계획 91(단계 91-3)이 공유 LVM qcow2의 스냅샷과 자리 잡기, 507 `insufficient_storage`를 더했다.
  - 계획 97이 웹 만들기 카드의 원본 칩을, 계획 103이 암호화 볼륨의 복사를 더했다. 계획 121이 공유 볼륨의 찍기·복사를 막았고, 계획 127이
    지우는 중인 볼륨의 찍기·복사를 막았다.
- **실기 확인**: 계획 88은 실험실(aarch64 TCG) e2e에서 PVC 스냅샷과 스냅샷에서 PVC 만들기가 통과했다고 적었다. 새 저장소 시험은 디렉터리
  qcow2만 있고, LVM-thin·ZFS·RBD는 VM 복제가 쓰던 같은 복사 길의 시험으로 갈음했다고 적었다. "실기 미확인"이라고 밝힌 동작은 찾지 못했다.
- **문서와 코드의 차이**:
  - 설계 88 §7.3 — 같은 풀 복사는 RBD `clone`+`flatten`, ZFS `send|recv` 같은 백엔드의 빠른 길을 쓴다 — 코드는 RBD·ZFS도 새 볼륨을
    만들고 `qemu-img convert`로 내용을 써 넣는다(`crates/orbivisor-driver/src/storage/rbd.rs::fill`,
    `crates/orbivisor-driver/src/storage/zfs.rs::fill`).
  - 설계 88 §7.3 — 공유 LVM은 400 `snapshot_unsupported`다 — 계획 91 뒤로 raw만 그렇고 qcow2는 찍는다(안내서는 맞다).
  - `docs/superpowers/specs/2026-12-17-disk-move-shared-disk-design.md` — 공유 볼륨의 복사는 쓰는 VM이 꺼진 뒤에는 된다 — 코드는 꺼져 있어도
    409 `shared_disk`로 막는다(안내서의 공유 디스크 절은 코드와 같다).
  - `crates/orbivisor-types/src/storage.rs`의 `VolumeSnapshotSpec` 주석 — 스냅샷은 볼륨의 주인(붙은 VM 또는 풀)을 따라 보인다 — 코드는 늘
    풀을 따른다(안내서와 계획 88의 기록은 코드와 같다).
  - `crates/orbivisor-api/src/tasks/volume_snapshot.rs`의 `running_user` 주석 — 떼는 중인 디스크면 오류다 — 떼는 중인 디스크는 도는 QEMU의
    기록(`status.hardware.disks`)에 남아 있어 그대로 찍는다. 오류가 나는 것은 스펙에만 있고 아직 붙지 않은 디스크다.
  - `docs/guide/storage.md` "볼륨 스냅샷과 출처 볼륨" — ZFS에서 VM 스냅샷보다 나중에 찍은 볼륨 스냅샷이 있으면 되돌리기가 거절된다 — 요청은
    202로 받고 Task가 VM을 끄기 전에 실패한다(`crates/orbivisor-api/src/tasks/snapshot.rs::check_latest_tag`). `vm-snapshots`에서 다룰 것이다.
  - `crates/orbivisor-api/src/remote_proxy.rs`의 `WATCH_READABLE` 주석 — `READABLE`의 자원과 같은 것이다 — `volume-snapshot`은 구독할 수
    있지만 `READABLE`에는 `volume-snapshots`가 없어, admin이 아니면 원격의 목록은 읽지 못한다. `remote-proxy`에서 다룬다(대장 `D-40`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS의 qcow2 지원은 형식 시험의 단언이다. 실제 API의 202와 raw의 400, 요청 노드 우선 배정은 코드로 확인했다.
  - 찍기는 볼륨 하나의 스냅샷과 Task를 만든다: "감사 기록", "레이블".
  - 스냅샷 이름은 볼륨 스냅샷 안에서 하나다: "규칙에 맞지 않는 이름"은 상태 400만 단언한다.
  - 찍기는 볼륨을 볼 권한과 풀의 할당 권한이 있어야 한다: "볼 수 없는 볼륨". 시험의 토큰은 모두 루트 범위다.
  - 모든 노드가 기능을 알릴 때만 받는다: 지우기의 409.
  - 준비된 디스크 볼륨만 찍는다: "ISO와 만드는 중인 볼륨"(시험의 주석은 본다고 하지만 단언이 없다).
  - 풀이 스냅샷을 담지 못하는 볼륨은 찍지 않는다: "공유 LVM의 raw 볼륨"은 볼륨 스냅샷 API로 단언하는 시험을 찾지 못했다.
  - 공유 LVM qcow2는 찍기 전에 스냅샷 자리를 잡는다: "볼륨 그룹의 공간이 모자란다", "공유 LVM qcow2를 모르는 노드가 있다", "켜진
    VM의 디스크를 복사한다".
  - 켜진 VM의 qcow2 디스크는 QEMU로 그 디스크만 찍는다: "켜진 VM의 블록 풀 디스크". 실제 QEMU로 디스크 하나만 찍는 드라이버 시험은 찾지
    못했다(위 시험은 가짜 하이퍼바이저다).
  - 볼륨 스냅샷의 태그는 다른 스냅샷과 이름이 겹치지 않는다: "남은 블록 스냅샷 정리".
  - 찍지 못한 스냅샷은 까닭과 함께 남는다: "기다리는 사이 VM의 상태가 바뀌었다", "찍는 중에 orbivisord가 다시 시작한다", "제한 시간을
    넘긴다".
  - 지우기는 태그를 지운 뒤 스냅샷을 지운다: "찍는 중인 스냅샷", "태그를 지우지 못한다", "지우는 중에 orbivisord가 다시 시작한다", "볼륨
    기록이 없는 스냅샷", 감사 설명.
  - 출처에서 만든 볼륨은 독립된 전체 복사다: "오래 걸리는 복사".
  - 새 볼륨은 출처와 같은 풀에 출처 이상 크기로 만든다: 512의 배수가 아닌 크기.
  - 새 볼륨의 형식은 출처와 달라도 된다: "풀이 담지 않는 형식". "공유 LVM의 raw 볼륨을 qcow2로"는 디렉터리 풀에서 qcow2를 raw로 바꾸는
    드라이버 시험(가짜 `qemu-img`)으로만 본다.
  - 출처는 준비된 스냅샷이나 디스크 볼륨이다: "ISO와 만드는 중인 볼륨".
  - 켜진 VM이 쓰는 볼륨은 잠깐 찍은 스냅샷에서 읽는다: "스냅샷을 담지 못하는 볼륨".
- **근거가 `코드`인 요구사항**: 스냅샷은 볼륨의 풀을 따라 보인다 — "보기만 하는 사용자"와 이름으로 읽기는
  `crates/orbivisor-api/tests/volume_snapshots.rs`가 단언하지만, 풀을 볼 수 없으면 숨긴다는 핵심을 단언하는 시험은 찾지 못했다.
- **다루지 않는 것**:
  - 삭제 뒤 자동 회수 조건과 실제 축소량 — `volume-reclaim`
  - VM 스냅샷(디스크 전부와 메모리)과 되돌리기, ZFS에서 더 늦은 볼륨 스냅샷이 되돌리기를 막는 것 — `vm-snapshots`
  - 빈 볼륨 만들기, 크기 늘리기, 볼륨 지우기(스냅샷이 있는 볼륨의 409 `volume_has_snapshots`와 지우기 Task가 다시 보는 것도) — `volumes`
  - 볼륨 스냅샷이 있는 볼륨의 옮기기 거절 — `volume-move`, 로컬 디스크 마이그레이션 거절 — `local-disk-migration`, 다른 클러스터로 옮기기 거절 —
    `fleet-move`, 공유 디스크로 바꾸기 거절 — `shared-disks`
  - 겹치는 규칙: "공유 볼륨은 찍거나 복사하지 않는다"는 `shared-disks`의 "공유 볼륨은 볼륨 스냅샷과 볼륨 복사의 출처가 되지 않는다"와 같은
    규칙이다. 한쪽을 고치면 다른 쪽도 고친다.
  - 토큰 울타리(스냅샷에 레이블 붙이기, 울타리 밖 볼륨의 찍기·복사 거절) — `api-tokens`
  - 공유 LVM의 자리 크기 셈 — `shared-lvm`, 키 공급자와 LUKS — `key-providers`·`disk-encryption`
  - CSI의 스냅샷·복제 호출 — `kubernetes-csi`, 원격 클러스터의 볼륨 스냅샷 읽기 — `remote-proxy`, 변경 알림(watch) — `watch-stream`, Task의 공통 규칙 — `tasks`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 찍기 Task가 시작하지 못하면 스냅샷이 `creating`에 갇힌다. 지금 동작 — Task를 맡은 노드가 60초 넘게 오프라인이거나 제거되면
    리더가 Task만 `failed`로 끝내고 스냅샷은 고치지 않는다. 그 뒤 지우기는 409 `snapshot_not_ready`, 볼륨 지우기는 409
    `volume_has_snapshots`로 계속 막힌다. 찍기는 복사와 달리 맡길 노드가 온라인인지 보지 않으므로, 오프라인 노드의 노드 로컬 볼륨을 찍기만
    해도 202 뒤에 이렇게 된다. 스냅샷을 만든 뒤 Task를 만들기 전에 API가 죽어도 같다. 의심하는 까닭 — 같은 처지의 VM 스냅샷은 리더와
    실행기의 고아 정리가 지우는데, 두 곳 모두 볼륨 스냅샷은 보지 않는다. 앵커 — `crates/orbivisor-api/src/janitor.rs::decide`,
    `crates/orbivisor-api/src/tasks.rs::sweep_orphans`, `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot`,
    `crates/orbivisor-api/src/volume_snapshots.rs::delete_volume_snapshot`.
  - 결함 의심: 복사가 출처 볼륨에 잠깐 찍은 태그를 남길 수 있다. 지금 동작 — 켜진 VM의 볼륨을 복사하다 orbivisord가 다시 시작하면 Task는
    실패하고 새 볼륨만 지운다. 끊기지 않아도 태그 지우기에 실패하면 경고 로그만 남기고 복사는 성공으로 끝난다. 태그 `vs-<새 볼륨 id>`를
    나중에 지우는 곳은 없고 API로 지울 리소스도 없다. 의심하는 까닭 — 실행기의 주석은 다시 하는 Task가 같은 태그를 먼저 지운다고 하지만,
    끊긴 `volume-copy`는 다시 하지 않으며 새 요청은 새 id를 쓴다. ZFS에서는 남은 태그가 가장 최근 스냅샷이 되어 VM 스냅샷 되돌리기를
    막는다. 앵커 — `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy`, `crates/orbivisor-api/src/tasks.rs::start`,
    `crates/orbivisor-api/src/tasks.rs::sweep_block_tags`, `crates/orbivisor-api/src/tasks/snapshot.rs::check_latest_tag`.
  - 결함 의심: CLI는 큰 볼륨의 복사를 끝까지 기다리지 않는다. 지금 동작 — `volume create --from-…`은 15분 뒤 `did not finish in 15 minutes`로
    실패하지만 Task는 계속 돌고, 이 명령에는 `--no-wait`도 없다. 의심하는 까닭 — 기다리는 시간의 주석은 Task의 제한 시간(10분)보다 길다는
    것이 근거인데 `volume-copy`에는 제한이 없다. 앵커 — `crates/orbivisorctl/src/client.rs::TASK_WAIT`,
    `crates/orbivisorctl/src/client.rs::wait_task`, `crates/orbivisor-api/src/tasks.rs::execute`.
  - 결함 의심: 풀 권한만 가진 사용자의 `volume snapshot delete`가 지우기에 성공하고도 거의 늘 실패로 끝난다. 지금 동작 — Task는 스냅샷을
    지운 뒤에 `succeeded`로 적히고, 스냅샷이 없으면 그 Task의 주인을 루트로 보므로, 루트에서 읽을 권한이 없으면 Task 조회가 404다. CLI는
    `succeeded`를 읽어야 성공으로 끝난다. 의심하는 까닭 — CSI 클라이언트는 이것을 알고 스냅샷이 없어졌는지 다시 보지만 CLI는 그렇게 하지
    않는다. 앵커 — `crates/orbivisor-api/src/authz/owners.rs::volume_snapshot`, `crates/orbivisor-api/src/authz/owners.rs::around_task`,
    `crates/orbivisorctl/src/client.rs::poll_task`, `k8s/internal/orbclient/resources.go::waitDeleted`.
  - 결함 의심: 볼 수 없는 스냅샷이나 볼륨을 출처로 적으면 있다는 것이 드러난다. 지금 동작 — 스냅샷의 상태(409 `snapshot_not_ready`)와 볼륨을
    지우는 중인지(409 `volume_in_use`)를 권한보다 먼저 본다. 의심하는 까닭 — 권한 확인은 볼 수 없는 볼륨을 404로 숨긴다. 앵커 —
    `crates/orbivisor-api/src/volumes.rs::check_source`.
  - 결함 의심: 꺼진 VM의 볼륨을 찍거나 복사하는 동안 그 VM을 켤 수 있다. 지금 동작 — 켜기는 대상이 그 VM인 스냅샷·복제·백업 Task만 보고,
    reconciler는 볼륨의 크기 늘리기·평탄화·옮기기만 기다린다. 복사 Task는 시작할 때 꺼져 있었으면 잠깐 찍지 않고 볼륨을 그대로 읽으며 시간
    제한도 없다. 의심하는 까닭 — VM 복제는 디스크 잠금 때문에 시작이 실패한다며 같은 켜기를 409 `vm_busy`로 막는다. 블록 풀에서 사본이
    어긋나는지는 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task`,
    `crates/orbivisor-reconciler/src/resolve.rs::VolumeMoving`, `crates/orbivisor-api/src/tasks/volume_snapshot.rs::copy`.
  - 결함 의심: 공유 풀에서는 꺼진 VM의 볼륨 스냅샷·복사가 VM 스냅샷 Task와 다른 노드에서 겹쳐 돌 수 있다. 지금 동작 — 볼륨 Task는 풀을 쓸
    수 있는 노드로, VM 스냅샷은 VM의 노드로 가고, 줄은 노드마다 따로이며, API는 끝나지 않은 VM 스냅샷 Task를 보지 않는다. 의심하는 까닭 —
    줄을 정하는 코드의 주석은 크기 늘리기처럼 VM 스냅샷·백업과 차례로 돈다고 하는데, 크기 늘리기는 VM의 노드를 먼저 쓴다. 앵커 —
    `crates/orbivisor-api/src/volume_snapshots.rs::volume_task_node`, `crates/orbivisor-api/src/snapshots.rs::vm_node`,
    `crates/orbivisor-api/src/volumes.rs::resize_volume`, `crates/orbivisor-api/src/tasks.rs::queue`.
  - 결함 의심(대장 `Q-444`, 주인은 `local-replication`): 볼륨 스냅샷을 만들 때 그 디스크의 VM이 복제 중인지 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot`.
  - 켜진 VM의 공유 LVM qcow2를 복사할 때는 찍기와 달리 507 `insufficient_storage`로 미리 막지 않는다. 공간이 모자라면 202 뒤에 Task가
    실패한다. 일부러 뺀 것인지 적은 곳을 찾지 못했다(`crates/orbivisor-api/src/volumes.rs::check_source`).
  - 켜진 VM의 qcow2 디스크에서 지울 때는 태그가 있는지 보지 않고 QMP `snapshot-delete`를 보낸다. 태그가 없어도 성공하는지는 QEMU에 달렸고 이
    저장소의 코드와 시험으로는 확인하지 못했다(`crates/orbivisor-driver/src/qemu.rs::snapshot_disk_delete`).
  - 찍은 뒤 크기를 늘린 qcow2 볼륨의 스냅샷에서 찍은 때 크기로 만들면 새 볼륨이 요청보다 클 수 있다. 드라이버의 주석은 스냅샷도 지금 크기만큼
    읽는다고 하고, 준비됨으로 적을 때 `spec.size_bytes`를 실제 크기로 고친다. 의도인지, 실제로 그런지는 확인하지 못했다
    (`crates/orbivisor-driver/src/storage.rs::volume_source`, `crates/orbivisor-api/src/tasks.rs::mark_ready`).
