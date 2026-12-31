# volumes

> 기준 main `439f0bb0` (2026-12-31) · 도메인 storage · 계보 계획 2, 5, 10, 88, 127, 190, 194, 199 · 안내서 `docs/guide/storage.md#지울-때-데이터-지우기`

## Purpose

볼륨은 스토리지 풀 안의 디스크 하나이고 VM이 디스크로 붙여 쓴다. 이 capability는 빈 볼륨 만들기, 목록과 조회, 크기 늘리기, 지우기와
지울 때 남은 데이터 지우기를 다룬다. 풀에 디스크를 할당하는 운영자와 테넌트가 API·CLI·웹·Terraform으로 쓴다.

## Requirements

### Requirement: 볼 수 있는 볼륨만 돌려준다

API는 `GET /volumes`에 볼륨의 주인(공유가 아닌 디스크로 붙은 VM, 없으면 풀)을 볼 수 있는 것만 담고, 주인을 볼 수 없는 볼륨의
`GET /volumes/{key}`는 404 `not_found`로 답해야 한다(SHALL).

#### Scenario: 폴더 사용자의 목록

- **GIVEN** 사용자가 폴더 A만 볼 수 있고, `vol-a1`은 폴더 A의 VM에 붙어 있고 `vol-pool-a`는 붙지 않은 채 폴더 A의 풀에 있다
- **WHEN** 그 사용자가 `GET /volumes`를 부른다
- **THEN** `vol-a1`과 `vol-pool-a`만 보인다

#### Scenario: 남의 볼륨 조회

- **GIVEN** `vol-b1`은 볼 수 없는 폴더 B의 VM에 붙어 있다
- **WHEN** 같은 사용자가 `GET /volumes/vol-b1`을 부른다
- **THEN** 404다

#### Scenario: 공유 볼륨의 주인은 풀이다

- **GIVEN** 공유 볼륨 `quorum`이 VM `db1`에 붙어 있고, 사용자는 `db1`은 볼 수 있지만 `quorum`의 풀은 볼 수 없다
- **WHEN** 그 사용자가 `GET /volumes/quorum`을 부른다
- **THEN** 404다

#### Scenario: 공용 풀의 ISO

- **GIVEN** 폴더 없는 풀 `shared-pool`에 ISO `shared-iso`와 붙지 않은 디스크 `admin-disk`가 있고, 사용자는 한 공간의 operator이기만 하다
- **WHEN** 그 사용자가 `GET /volumes`를 부른다
- **THEN** `shared-iso`만 보이고, `GET /volumes/admin-disk`는 404다

#### Scenario: 레이블로 거르기

- **WHEN** `GET /volumes?label=tier=gold`를 부른다
- **THEN** 레이블 `tier`의 값이 `gold`인 볼륨만 담긴다
- **AND** 값을 뺀 `label=tier`는 그 키가 있는 볼륨을 담는다

### Requirement: 볼륨 쓰기에는 할당 권한이 있어야 한다

API는 볼륨 만들기에 대상 풀의 권한 `storage.allocate`를, 지우기에 볼륨 주인의 `storage.allocate`를, 늘리기에 볼륨 주인과 볼륨 풀 양쪽의
`storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: viewer가 늘린다

- **WHEN** viewer가 `POST /volumes/data/resize`를 부른다
- **THEN** 403이고, 같은 요청을 operator가 부르면 202다

#### Scenario: 풀에 권한이 없는 사용자가 만든다

- **GIVEN** 사용자가 풀 `local`을 볼 수 있지만 `storage.allocate`는 없다
- **WHEN** `local`에 `POST /volumes`를 부른다
- **THEN** 403 `forbidden`이고 볼륨은 만들어지지 않는다

#### Scenario: 공유 볼륨 늘리기

- **GIVEN** 공유 볼륨 `quorum`을 다른 사람의 VM이 쓴다
- **WHEN** 풀의 `storage.allocate`만 있고 그 VM의 `vm.disk`도 `vm.config`도 없는 토큰이 `POST /volumes/quorum/resize`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 빈 디스크 볼륨만 만든다

API는 `POST /volumes`에 이름이 규칙에 맞지 않거나 `import`·`download`이거나, `size_bytes`가 0이거나, `content`가 `iso`이거나, `base`가
있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 예약된 이름

- **WHEN** 이름 `download`로 `POST /volumes`를 부른다
- **THEN** 400 `invalid_request`다(`/volumes/download` 경로와 겹친다)

#### Scenario: 빈 ISO 볼륨

- **WHEN** `content`가 `iso`인 `POST /volumes`를 부른다
- **THEN** 400이고 메시지는 `create ISO volumes by uploading or downloading an image`다

#### Scenario: 연결 복제로 꾸민 볼륨

- **WHEN** `spec.base`에 있는 볼륨의 id를 넣어 `POST /volumes`를 부른다
- **THEN** 400 `invalid_request`이고 메시지는 `base is set only by deploying from a template`다

#### Scenario: 크기가 0

- **WHEN** `size_bytes`를 0으로 `POST /volumes`를 부른다
- **THEN** 400이고 메시지는 `size_bytes must be greater than 0`이다

#### Scenario: 이름이 이미 쓰인다

- **GIVEN** 볼륨 `root`가 있다
- **WHEN** 이름 `root`로 `POST /volumes`를 부른다
- **THEN** 409 `name_taken`이다

#### Scenario: 컨테이너 루트를 직접 만들거나 복사한다

- **WHEN** 유효한 이름으로 `content=rootfs` 또는 `guest-rootfs`를 지정해 빈 볼륨을 만든다
- **THEN** 400 `rootfs_volume`으로 거절한다
- **AND** 볼륨이나 스냅샷을 원본으로 지정하는 복사에서는 원본 볼륨의 `content`가 `disk`일 때만 허용한다

### Requirement: 풀이 담는 형식만 받는다

API는 디렉터리·NFS·CephFS 풀의 `qcow2`·`raw` 볼륨을 모두 허용하고, LVM-thin·ZFS·RBD 풀의 `qcow2` 볼륨 만들기를 400 `invalid_request`로 거절하고, 공유 LVM 풀의 `qcow2` 볼륨은 모든 노드가 기능
`lvm-shared-qcow2`를 알릴 때만 받아야 한다(SHALL).

#### Scenario: 준비된 CephFS 풀

- **GIVEN** 노드가 CephFS 풀 `files`를 준비됐다고 알렸다
- **WHEN** 관리자가 `POST /volumes`로 풀 `files`에 1 MiB `qcow2` 디스크를 만든다
- **THEN** 202로 Task를 받는다
- **AND** 웹의 디스크 형식 선택지에는 `qcow2`, `raw`가 이 순서로 나온다

#### Scenario: LVM-thin 풀에 qcow2

- **WHEN** LVM-thin 풀에 `format`이 `qcow2`인 `POST /volumes`를 부른다
- **THEN** 400이고 메시지는 `lvm-thin pools hold raw volumes`다
- **AND** `raw`면 202다

#### Scenario: 형식을 적지 않은 요청

- **WHEN** `spec.format` 없이 `POST /volumes`를 부른다
- **THEN** 400 `invalid_request`다(풀의 기본 형식은 CLI·웹·선언형 적용이 채워 보낸다)

#### Scenario: 공유 LVM 풀

- **WHEN** 모든 노드가 `lvm-shared-qcow2`를 알리는 클러스터의 공유 LVM 풀에 `qcow2`와 `raw` 볼륨을 만든다
- **THEN** 둘 다 202다
- **AND** 그 기능을 모르는 노드가 하나라도 있으면 `qcow2`는 409 `cluster_upgrading`이다

### Requirement: 볼륨 Task는 풀을 쓸 수 있는 노드가 맡는다

API는 쓰는 VM이 없는 볼륨의 Task를, 노드 로컬 풀에 있는 볼륨의 늘리기·지우기면 볼륨을 만든 노드에, 만들기와 공유 풀에 있는 볼륨의
늘리기·지우기면 풀을 쓸 수 있는 온라인 노드에 맡기되, 풀을 쓸 수 있는 노드가 없으면 409 `pool_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 이 노드에서 풀을 쓸 수 있다

- **GIVEN** 요청을 받은 노드에서 디렉터리 풀 `local`이 준비됐다
- **WHEN** `local`에 볼륨을 만든다
- **THEN** Task의 `spec.node`는 요청을 받은 노드다
- **AND** 요청을 받은 노드에서 준비되지 않았으면 준비된 온라인 노드 가운데 id가 가장 작은 노드다

#### Scenario: 노드 로컬 풀의 볼륨을 지운다

- **GIVEN** 디렉터리 풀 `local`의 볼륨 `a`를 다른 노드가 만들었다
- **WHEN** `a`를 지운다
- **THEN** `a`를 만든 노드가 Task를 맡는다
- **AND** 그 노드가 클러스터에서 빠졌으면 요청을 받은 노드가 맡는다

#### Scenario: RBD 풀은 늘 한 노드

- **GIVEN** RBD 풀 `ceph`가 이 노드와 id가 더 작은 노드에서 준비됐다
- **WHEN** `ceph`의 볼륨을 만들고, 늘리고, 지운다
- **THEN** 세 Task 모두 id가 가장 작은 노드가 맡는다(공유 LVM 풀도 같다)

#### Scenario: 막 만든 풀의 첫 확인

- **GIVEN** 온라인 노드의 첫 확인이 아직 끝나지 않았고 볼륨 만들기의 풀 검사 결과가 `pool_unavailable`이다
- **WHEN** 최초 검사 직후 풀이 준비된다
- **THEN** 검사 전에 읽은 대기 여부에 따라 100ms 뒤 다시 검사해 준비된 풀로 진행한다
- **AND** 대기 기한은 10초이며 다른 오류이거나 대기할 노드가 없으면 검사 결과를 바로 돌려준다

#### Scenario: 풀이 준비된 노드가 없다

- **GIVEN** NFS 풀 `nas`를 쓸 수 있는 온라인 노드가 없고 첫 확인의 대기 기한이 지났다
- **WHEN** `nas`에 볼륨을 만든다
- **THEN** 409 `pool_unavailable`이고 볼륨은 만들어지지 않는다
- **AND** 디렉터리 풀은 상태를 알리기 전에도 쓸 수 있다고 보고, 준비되지 않았다고 알렸을 때만 거절한다

#### Scenario: 위트니스 노드

- **GIVEN** 풀이 준비됐다고 알린, id가 가장 작은 위트니스 노드가 있다
- **WHEN** 그 풀에 볼륨을 만든다
- **THEN** 위트니스가 아닌 노드가 맡는다

### Requirement: 만들기 Task가 끝나야 볼륨을 쓸 수 있다

실행 노드는 Task `volume-create`가 저장소에 디스크를 만든 뒤에만 볼륨의 `status.phase`를 `pending`에서 `ready`로 바꾸고 저장소에서 읽은
실제 크기와 할당 크기를 기록해야 한다(SHALL).

#### Scenario: 만들기

- **WHEN** 풀 `local`에 10 MiB `qcow2` 볼륨 `root`를 `POST /volumes`로 만든다
- **THEN** 202이고 답은 `spec.op.kind`가 `volume-create`인 Task다
- **AND** Task가 `succeeded`면 `status.phase`는 `ready`이고 `status.allocated_bytes`는 0보다 크다
- **AND** 풀 디렉터리에 `<볼륨 id>.qcow2` 파일이 있다

#### Scenario: 크기가 올림된다

- **WHEN** 저장소가 요청보다 큰 디스크를 만들었다(`qemu-img`는 512바이트 단위로 올린다)
- **THEN** `spec.size_bytes`는 저장소에서 읽은 실제 크기로 바뀐다

#### Scenario: 앞 시도가 만든 파일이 있다

- **GIVEN** 같은 볼륨 id의 디스크가 저장소에 이미 있다
- **WHEN** 만들기 Task가 돈다
- **THEN** 새로 만들지 않고 그 디스크로 `ready`가 된다

### Requirement: 실패한 만들기는 볼륨을 남기지 않는다

실행 노드는 만들기 Task가 실패하면 저장소에 남은 디스크를 지우고, 디스크를 지웠거나 디스크가 없으면 볼륨 리소스도 지워 이름을 다시 쓸 수
있게 해야 한다(SHALL).

#### Scenario: 풀 디렉터리가 없다

- **GIVEN** 풀 `local`의 경로에 디렉터리가 없다
- **WHEN** `local`에 볼륨 `root`를 만든다
- **THEN** Task는 `failed`이고 `GET /volumes/root`는 404다

#### Scenario: 만드는 중에 끊겼다

- **GIVEN** 볼륨 `root`의 만들기 Task가 `running`이다
- **WHEN** orbivisord가 다시 시작하거나 Task가 600초를 넘긴다
- **THEN** Task는 `failed`이고 만들던 디스크와 `root`는 지워진다

#### Scenario: 풀에 공간이 없다

- **WHEN** 디스크를 만들던 저장소의 오류에 `No space left on device`나 `ENOSPC`가 있다
- **THEN** Task의 `status.failure.code`는 `pool_out_of_space`이고 풀과 노드 이름이 함께 적힌다

### Requirement: Task 없이 남은 볼륨은 만든 노드가 치운다

노드는 Task 실행기를 시작할 때, 끝나지 않은 Task도 끝나지 않은 VMware 이전 항목도 없는 `pending` 볼륨 가운데 자기가 만들던
것(`status.node`가 자기이거나 비어 있음)을 지우되, 클러스터가 복구 보류 중이면 하나도 지우지 않아야 한다(SHALL).

#### Scenario: Task를 만들기 전에 죽었다

- **GIVEN** 볼륨 `half`를 만든 뒤 Task를 만들기 전에 orbivisord가 죽어 `half`가 `pending`으로 남았다
- **WHEN** 그 노드의 orbivisord가 다시 시작한다
- **THEN** `GET /volumes/half`는 404가 된다

#### Scenario: 다른 노드가 만들던 볼륨

- **GIVEN** `pending` 볼륨 `theirs`의 `status.node`가 다른 노드다
- **WHEN** 이 노드의 orbivisord가 시작한다
- **THEN** `theirs`는 그대로 남는다

#### Scenario: VMware 이전의 대상 볼륨

- **GIVEN** `pending` 볼륨의 레이블 `orbivisor.io/vmware-vm`이 가리키는 이전 항목이 끝나지 않았고 그 디스크 표에 이 볼륨이 있다
- **WHEN** 볼륨을 만들던 노드의 orbivisord가 시작한다
- **THEN** 끝나지 않은 Task가 없어도 볼륨은 남는다

#### Scenario: 복구 보류 중

- **GIVEN** 클러스터가 복구 보류 중이고 Task 없는 `pending` 볼륨 `half`가 있다
- **WHEN** 그 노드의 orbivisord가 시작한다
- **THEN** `half`는 남는다
- **AND** `POST /cluster/restore-confirm`으로 확인한 뒤 다시 시작하면 지운다

#### Scenario: 풀이 아직 마운트되지 않았다

- **GIVEN** 남은 볼륨의 NFS 풀이 시작할 때 마운트되지 않았다
- **WHEN** 시작할 때 지우지 못했다
- **THEN** 노드는 간격을 두고 다시 지워 보고, 지울 수 있게 되면 볼륨이 없어진다

### Requirement: 실제 사용량은 한 노드가 5분마다 다시 잰다

볼륨을 맡은 노드(노드 로컬 풀은 볼륨을 만든 노드, 공유 풀은 그 볼륨을 쓰는 켜진 VM의 노드를 앞세운 한 노드)는 준비된 볼륨의 할당 크기를
300초(±20 %)마다 다시 재고, 앞 값이나 잰 시각이 없거나, 앞 값과의 차이가 64 MiB와 앞 값의 1 % 가운데 큰 것보다 크거나, 앞서 쓴 지 한 시간
이상 지났을 때만 `status.allocated_bytes`와 `status.allocated_at`을 써야 한다(SHALL).

#### Scenario: 많이 바뀌었다

- **GIVEN** 이 노드의 볼륨 `mine`의 기록이 200 KiB이고 실제로는 1200 MiB를 쓴다
- **WHEN** 다시 잰다
- **THEN** `allocated_bytes`는 1200 MiB이고 `allocated_at`은 잰 시각이다
- **AND** 다른 노드가 맡은 볼륨과 `pending` 볼륨은 재지 않는다

#### Scenario: 문턱 안의 변화

- **WHEN** 5분 뒤 50 MiB 늘어난 값을 잰다
- **THEN** 쓰지 않고 볼륨의 리비전도 그대로다

#### Scenario: 한 시간이 지났다

- **WHEN** 앞서 쓴 지 한 시간 뒤에 잰 값이 문턱 안이다
- **THEN** 그래도 새 값과 시각을 쓴다

#### Scenario: 재지 못했다

- **WHEN** 볼륨 하나를 60초 안에 재지 못하거나 저장소가 오류를 낸다
- **THEN** 그 볼륨의 앞 값을 그대로 둔다

### Requirement: 크기는 늘리기만 한다

API는 `POST /volumes/{key}/resize`의 `size_bytes`가 지금 크기 이하이거나 512의 배수가 아니면 400 `invalid_request`로 거절하고, 실행 노드는
Task `volume-resize`를 시작할 때 지금보다 큰지 다시 봐야 한다(SHALL).

#### Scenario: 줄이기와 어긋난 크기

- **GIVEN** 볼륨 `data`의 크기가 1 MiB다
- **WHEN** 크기 0, 1 MiB, 2 MiB + 1로 늘리기를 부른다
- **THEN** 셋 다 400 `invalid_request`다

#### Scenario: 늘리기

- **WHEN** 2 MiB로 `POST /volumes/data/resize`를 부른다
- **THEN** 202이고 `spec.op`은 `{"kind": "volume-resize", "size_bytes": 2097152}`다

#### Scenario: 앞의 늘리기가 먼저 끝났다

- **GIVEN** 같은 볼륨을 12 MiB로 늘리는 요청 둘이 모두 202로 받아졌다
- **WHEN** 두 Task가 차례로 돈다
- **THEN** 앞의 것은 `succeeded`이고, 뒤의 것은 `size_bytes must be larger than the current size`로 `failed`다

### Requirement: 늘릴 수 없는 볼륨은 받지 않는다

API는 ISO 볼륨의 늘리기를 400 `invalid_request`로, 준비되지 않은 볼륨의 늘리기를 409 `volume_not_ready`로, 템플릿 디스크의 늘리기를 409
`volume_is_template`으로 거절해야 한다(SHALL).

#### Scenario: ISO 볼륨

- **WHEN** ISO 볼륨 `installer`를 늘린다
- **THEN** 400이고 메시지는 `ISO volumes cannot be resized`다

#### Scenario: 템플릿 디스크

- **GIVEN** `root`가 템플릿 `tmpl`의 디스크다
- **WHEN** `root`를 늘린다
- **THEN** 409 `volume_is_template`이고 메시지는 `volume "root" is a disk of template "tmpl"`이다

#### Scenario: 만드는 중인 볼륨

- **WHEN** `status.phase`가 `pending`인 볼륨을 늘린다
- **THEN** 409 `volume_not_ready`다

#### Scenario: 컨테이너 루트의 크기를 늘린다

- **WHEN** 준비 상태인 `rootfs` 또는 `guest-rootfs`의 크기를 늘린다
- **THEN** ISO에 대한 거절 조건은 적용하지 않는다. 크기 증가와 사용 중인 VM 상태 등 나머지 조건을 검사한다

### Requirement: 자리 잡은 VM의 디스크만 늘린다

API는 볼륨을 쓰는 VM이 원하는 전원 상태(`spec.power`)에 닿지 않았거나, 마이그레이션이나 클러스터 사이 옮기기 중이거나, 전원·마이그레이션 Task가
끝나지 않았으면 409 `vm_busy`로, 라이브 복원 중이면 409 `vm_restoring`으로, 떼는 중인 디스크면 409 `volume_in_use`로, 공유 볼륨을 쓰는 VM이 하나라도 꺼져 있지
않으면 409 `shared_disk`로 늘리기를 거절해야 한다(SHALL).

#### Scenario: 켜는 중인 VM

- **GIVEN** 볼륨 `data`를 쓰는 VM의 `spec.power`는 `running`이고 phase는 `stopped`다
- **WHEN** `data`를 늘린다
- **THEN** 409 `vm_busy`다(phase `starting`·`stopping`도 같다)

#### Scenario: 마이그레이션 중인 VM

- **GIVEN** 볼륨을 쓰는 VM에 끝나지 않은 마이그레이션이 있다
- **WHEN** 그 볼륨을 늘린다
- **THEN** 409 `vm_busy`다

#### Scenario: 다른 클러스터와 옮기는 중인 VM

- **GIVEN** 볼륨을 쓰는 VM이 다른 클러스터로 옮겨 가는 중이다
- **WHEN** 그 볼륨을 늘린다
- **THEN** 409 `vm_busy`다

#### Scenario: 떼는 중인 디스크

- **GIVEN** 디스크 `data`를 VM `web`의 스펙에서 뺐지만 게스트가 아직 내려 주지 않았다
- **WHEN** `data`를 늘린다
- **THEN** 409이고 메시지는 `` volume "data" is still being released by VM "web"; run `vm hotplug` or restart the VM ``다

#### Scenario: 받은 뒤 VM이 켜진다

- **GIVEN** 꺼진 VM의 디스크를 늘리는 Task가 기다리는 동안 VM의 `spec.power`가 `running`이 됐다
- **WHEN** Task가 시작한다
- **THEN** `starting or stopping`이 든 오류로 `failed`이고, 디스크와 기록된 크기는 그대로다

### Requirement: 늘리기는 디스크를 쓰는 VM의 노드와 줄에서 돈다

API는 볼륨을 쓰는 VM이 있으면 늘리기를 그 VM이 디스크를 쓸 노드(`spec.node`, 없으면 `status.node`)에 맡기고, 그 노드는 늘리기를 그 VM의
스냅샷·되돌리기 Task와 차례로 실행해야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** 볼륨을 만든 노드와 다른 노드에서 VM이 돈다
- **WHEN** 그 볼륨을 늘린다
- **THEN** Task의 `spec.node`는 VM이 도는 노드다

#### Scenario: 끈 뒤 다른 노드로 옮긴 VM

- **GIVEN** VM을 끈 뒤 `spec.node`를 다른 노드로 바꿨다
- **WHEN** 그 디스크를 늘린다
- **THEN** 새 `spec.node`가 Task를 맡는다

#### Scenario: 배치된 적 없는 VM

- **GIVEN** `spec.node`와 `status.node`가 모두 없는 VM의 첫 디스크가 노드 로컬 풀에 있다
- **WHEN** 그 VM의 디스크를 늘린다
- **THEN** 첫 디스크 볼륨을 만든 노드가 맡는다
- **AND** 첫 디스크가 공유 풀에 있으면 요청을 받은 노드가, 그 노드에서 풀을 쓸 수 없으면 풀을 쓸 수 있는 온라인 노드 가운데 id가 가장 작은
  노드가 맡는다

#### Scenario: 되돌리기와 겹친다

- **GIVEN** 같은 디스크의 스냅샷 되돌리기 Task가 돌고 있다
- **WHEN** 늘리기 Task가 받아진다
- **THEN** 되돌리기가 끝난 뒤에 돈다

#### Scenario: 스냅샷에만 담긴 볼륨

- **GIVEN** 볼륨 `data`를 쓰는 VM은 없지만 VM `web`의 스냅샷이 `data`를 담고 있고, 같은 노드에서 `web`의 되돌리기 Task가 돌고 있다
- **WHEN** 그 노드가 `data`의 늘리기 Task를 맡는다
- **THEN** 되돌리기가 끝난 뒤에 돈다

### Requirement: 켜진 VM의 디스크는 QEMU로 늘린다

실행 노드는 QEMU로 구동 중인 VM의 디스크를 VM을 멈추지 않고 늘리되, 블록 풀(LVM-thin·ZFS·RBD·공유 LVM)이면 저장소를 먼저 늘린 뒤 저장소의 실제
크기를 QEMU에 알려야 한다(SHALL).

#### Scenario: 파일 풀

- **GIVEN** 켜진 VM이 디렉터리 풀의 볼륨 `root`를 쓴다
- **WHEN** 8 MiB로 늘린다
- **THEN** QEMU의 그 디스크 크기가 8 MiB가 된다

#### Scenario: 블록 풀

- **GIVEN** 켜진 VM이 LVM-thin 볼륨 `lv0`를 쓴다
- **WHEN** 2 MiB로 늘린다
- **THEN** LV를 늘리는 동안에는 QEMU에 알리지 않고, LV를 늘린 뒤 알린다

#### Scenario: 받은 뒤 VM이 꺼졌다

- **GIVEN** 켜진 VM의 디스크 늘리기를 받은 뒤 VM이 꺼졌다
- **WHEN** Task가 돈다
- **THEN** QEMU를 부르지 않고 저장소의 디스크를 늘린다

#### Scenario: 일반 격리 컨테이너의 파일 풀 루트

- **WHEN** 노드와 커널을 공유하는 실행 중인 컨테이너의 루트를 늘린다
- **THEN** 파일 풀에서도 저장소를 먼저 늘리고 실제 크기를 조회한 뒤 그 크기로 드라이버에 확장을 요청한다

### Requirement: 늘린 뒤 실제 크기를 기록한다

실행 노드는 늘리기를 마치면 저장소에서 다시 읽은 실제 크기를 `spec.size_bytes`에 쓰고, 그사이 바뀐 레이블을 덮지 않아야 한다(SHALL).

#### Scenario: extent 단위 올림

- **GIVEN** LVM이 크기를 4 MiB 단위로 올린다
- **WHEN** 2 MiB + 512바이트로 늘린다
- **THEN** 기록된 크기와 QEMU가 보는 크기는 모두 4 MiB다

#### Scenario: 그사이 레이블이 바뀌었다

- **GIVEN** 저장소가 늘리는 동안 다른 요청이 레이블 `tier=gold`를 붙였다
- **WHEN** 늘리기가 끝난다
- **THEN** 크기는 새 값이고 레이블 `tier=gold`도 남는다

#### Scenario: 저장소가 늘리지 못했다

- **WHEN** 저장소나 QEMU가 늘리기를 거절한다
- **THEN** Task는 `failed`이고 `spec.size_bytes`는 저장소에서 읽은 실제 크기로 되돌아간다

### Requirement: 늘리기는 디스크를 건드리기 전에 할당량을 잡는다

늘리기는 붙은 VM의 폴더 할당량(`disk_bytes`)을 넘으면 API에서 409 `quota_exceeded`로 거절되고, 실행 노드는 저장소를 늘리기 전에 새 크기를
기록해 그 몫을 먼저 잡아야 한다(SHALL).

#### Scenario: 할당량을 넘는다

- **GIVEN** 폴더 `/team`의 디스크 할당량이 3 GiB이고 그 폴더 VM의 디스크 `root`가 2 GiB다
- **WHEN** `root`를 4 GiB로 늘린다
- **THEN** 409 `quota_exceeded`이고 메시지에 폴더 경로와 쓰게 될 양이 있다
- **AND** 3 GiB로 늘리면 202다

#### Scenario: 붙지 않은 볼륨

- **WHEN** 어느 VM에도 붙지 않은 볼륨을 늘린다
- **THEN** 폴더 할당량을 세지 않고 202다

#### Scenario: 늘리는 동안의 다른 늘리기

- **GIVEN** 할당량 4 GiB인 폴더에서 `root`(2 GiB)를 3 GiB로 늘리는 Task가 저장소에서 돌고 있다
- **WHEN** 같은 폴더의 `other`(1 GiB)를 2 GiB로 늘린다
- **THEN** `root`의 기록은 이미 3 GiB이고 `other`는 409 `quota_exceeded`다

#### Scenario: 올림으로 상한을 넘는다

- **GIVEN** 저장소가 `root`를 3.75 GiB로 올려 폴더 합계가 4.75 GiB가 됐다
- **WHEN** 늘리기가 끝난다
- **THEN** 실제 크기 3.75 GiB를 그대로 기록하고, 올림을 허락하던 `status.disk_bytes`는 지워진다

### Requirement: 늘리는 디스크의 VM은 늘리기가 끝난 뒤 켠다

노드는 `running`인 늘리기 Task가 있는 볼륨을 쓰는 VM의 켜기를 실패로 세지 않고 미뤘다가 다시 시도해야 한다(SHALL).

#### Scenario: 늘리는 중에 켠다

- **GIVEN** 꺼진 VM의 디스크를 늘리는 Task가 `running`이다
- **WHEN** VM을 켠다
- **THEN** 노드는 그 볼륨을 켜지 않고 기다렸다가, 늘리기가 끝난 뒤 켠다

#### Scenario: 기다리는 늘리기

- **GIVEN** 늘리기 Task가 아직 `pending`이다
- **WHEN** VM을 켠다
- **THEN** 미루지 않고 켠다

### Requirement: 쓰이거나 가리켜지는 볼륨은 지우지 않는다

API는 `DELETE /volumes/{key}`의 볼륨이 준비되지 않았거나, VM의 디스크·CD-ROM이거나, 템플릿 디스크이거나, VM 스냅샷에 담겼거나, 상태와
상관없이 볼륨 스냅샷이 하나라도 있거나, 연결 복제의 기반이면 409로 거절해야 한다(SHALL).

#### Scenario: 패치 원본 ISO 삭제 제한

- **WHEN** 노드의 패치 원본으로 고른 볼륨이거나 진행 중인 게스트 패치 작업이 참조하는 볼륨을 지우려고 한다
- **THEN** `volume_in_use`로 거절한다. 각각 원본을 바꾸거나 해당 작업이 끝나야 이 제한이 풀린다

#### Scenario: 붙은 볼륨

- **GIVEN** VM `web`이 볼륨 `root`를 쓴다
- **WHEN** `root`를 지운다
- **THEN** 409 `volume_in_use`다

#### Scenario: CD-ROM에 넣은 ISO

- **GIVEN** VM `a`와 `b`가 ISO `installer`를 CD-ROM에 넣었다
- **WHEN** `installer`를 지운다
- **THEN** 409 `volume_in_use`이고 메시지는 `volume "installer" is in the CD-ROM drive of VM "a" and 1 more`다

#### Scenario: 스냅샷에 담긴 볼륨

- **GIVEN** VM에서 디스크 `root`를 뺐지만 `root`를 가리키는 VM 스냅샷이 있다
- **WHEN** `root`를 지운다
- **THEN** 409 `volume_in_snapshot`이다

#### Scenario: 볼륨 스냅샷이 남은 볼륨

- **GIVEN** 볼륨 `pv-a`의 볼륨 스냅샷은 `snap-1` 하나다
- **WHEN** `pv-a`를 지운다
- **THEN** 409 `volume_has_snapshots`이고 메시지는 `volume "pv-a" has 1 volume snapshot(s) (snap-1); delete them first`다
- **AND** `snap-1`의 `status.state`가 `creating`이나 `failed`여도 같다
- **AND** `snap-1`을 지운 뒤에는 202다

#### Scenario: 연결 복제의 기반

- **GIVEN** `a-clone`과 `b-clone`이 `base`의 연결 복제다
- **WHEN** `base`를 지운다
- **THEN** 409 `volume_has_clones`이고 메시지는 `volume "base" is the base of 2 linked clone(s) (a-clone, b-clone); delete or flatten them first`다

#### Scenario: 템플릿 디스크와 만드는 중인 볼륨

- **WHEN** 템플릿 디스크와 `pending` 볼륨을 지운다
- **THEN** 각각 409 `volume_is_template`과 409 `volume_not_ready`다

### Requirement: 지우기 Task는 지우기 전에 다시 확인한다

실행 노드는 Task `volume-delete`가 데이터를 지우기 전과 저장소에서 지우기 바로 전에 쓰는 VM·연결 복제·볼륨 스냅샷·템플릿을 다시 보고(ISO는
CD-ROM과 VM 스냅샷도), 그사이 쓰이게 됐으면 볼륨을 남기고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 지우기

- **GIVEN** 디렉터리 풀의 볼륨 `root`를 아무도 쓰지 않는다
- **WHEN** `root`를 지운다
- **THEN** 202이고 Task가 `succeeded`면 파일이 없어지고 `GET /volumes/root`는 404다

#### Scenario: 다른 노드가 같은 볼륨에서 공간을 회수 중이다

- **GIVEN** VM에서 뗀 볼륨 `s0`의 `volume-reclaim`이 다른 노드에서 `running`이다
- **WHEN** `DELETE /volumes/s0`을 부른다
- **THEN** 202로 받고 지우기 Task는 회수가 끝날 때까지 500 ms마다 상태를 확인하며 볼륨을 남긴다
- **AND** 회수가 끝나면 지우기를 진행하며 `pending` 회수만으로는 이 단계에서 기다리지 않는다

#### Scenario: 그사이 ISO를 CD-ROM에 넣었다

- **GIVEN** 지우기를 받은 뒤 VM `a`가 ISO `installer`를 CD-ROM에 넣었다
- **WHEN** 지우기 Task가 돈다
- **THEN** `volume "installer" is in the CD-ROM drive of VM "a"`로 `failed`이고 ISO는 남는다

#### Scenario: 그사이 디스크로 붙였다

- **GIVEN** 지우기를 받은 뒤 다른 노드를 거친 요청이 볼륨을 VM에 붙였다
- **WHEN** 지우기 Task가 돈다
- **THEN** 원인 코드 `volume_in_use`로 `failed`이고 볼륨은 남는다

#### Scenario: 그사이 볼륨 스냅샷을 찍었다

- **GIVEN** 볼륨 `pv-a`의 지우기를 받은 뒤 다른 노드를 거친 요청이 `pv-a`의 볼륨 스냅샷을 만들었다
- **WHEN** 지우기 Task가 돈다
- **THEN** `volume "pv-a" has volume snapshots`로 `failed`이고 볼륨은 남는다

#### Scenario: 디스크가 이미 없다

- **GIVEN** 디렉터리 풀에서 볼륨 `root`의 파일이 이미 없어졌다
- **WHEN** `root`를 지운다
- **THEN** 볼륨 리소스만 지우고 Task는 `succeeded`다

### Requirement: 지우는 중인 볼륨은 새로 쓰이지 않는다

API는 끝나지 않은 지우기 Task가 있는 볼륨을 디스크로 붙이기, CD-ROM에 넣기, 볼륨 스냅샷 찍기, 복사, 옮기기, 백업 API 복원 세션 열기를
409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 지우는 중에 붙인다

- **GIVEN** 볼륨 `v1`의 지우기 Task가 끝나지 않았다
- **WHEN** `v1`을 디스크로 가진 VM을 만든다
- **THEN** 409 `volume_in_use`이고 메시지에 `being deleted`가 있다

#### Scenario: 지우는 중에 찍거나 복사하거나 옮긴다

- **GIVEN** 볼륨 `v1`의 지우기 Task가 끝나지 않았다
- **WHEN** `v1`의 볼륨 스냅샷을 찍거나, `v1`을 출처로 볼륨을 만들거나, `v1`을 다른 풀로 옮긴다
- **THEN** 셋 다 409 `volume_in_use`다

#### Scenario: 지우는 중인 ISO를 넣는다

- **GIVEN** ISO `ubuntu`의 지우기 Task가 끝나지 않았다
- **WHEN** VM의 CD-ROM에 `ubuntu`를 넣는다
- **THEN** 409 `volume_in_use`이고 메시지는 `ISO "ubuntu" is being deleted (task <Task id>)`다

#### Scenario: 지우는 중인 볼륨에 복원한다

- **GIVEN** 볼륨 `v1`의 지우기 Task가 끝나지 않았다
- **WHEN** `POST /volumes/v1/restore-sessions`를 부른다
- **THEN** 409 `volume_in_use`다

#### Scenario: 복원 세션 대상에 에이전트를 설치 중이다

- **WHEN** 지우고 있지 않은 볼륨을 백업 API의 복원 세션에서 쓰려고 한다
- **THEN** 해당 볼륨을 쓰는 VM의 템플릿용 도구 설치 또는 볼륨 자체의 에이전트 설치가 진행 중이어도 거절한다
- **AND** 검사 순서는 사용 VM의 설치 작업, 볼륨 설치 작업, 지우기 작업이다. 세션은 `backup-api`가 다룬다

### Requirement: 저장소에서 지우기 전에 풀의 방식대로 데이터를 지운다

실행 노드는 볼륨을 저장소에서 지우기 전에 풀의 `wipe_on_delete`가 `zero`면 내용을 0으로 덮고 `discard`면 블록을 저장소에 돌려주며, 기본값
`none`이면 데이터를 지우지 않아야 한다(SHALL).

#### Scenario: 정책이 없다

- **GIVEN** 풀에 `wipe_on_delete`를 정하지 않았다
- **WHEN** 볼륨을 지운다
- **THEN** 데이터를 덮지 않고 저장소에서 지운다

#### Scenario: zero

- **GIVEN** 풀 `local`의 `wipe_on_delete`가 `zero`다
- **WHEN** 볼륨 `v1`을 지운다
- **THEN** 0으로 덮은 뒤 저장소에서 지우고, 감사 로그에 `volume.wiped`가 `mode=zero`·`bytes`·`duration_ms`·`pool=local`과 함께 남는다

#### Scenario: 진행

- **WHEN** 데이터를 지우는 동안 Task를 읽는다
- **THEN** 진행 단계는 `wiping`이고, 2초 간격으로 지운 바이트가 바뀌었으면 새 값이 적힌다

#### Scenario: 지우기 Task가 아닌 정리

- **GIVEN** 풀 `local`의 `wipe_on_delete`가 `zero`다
- **WHEN** 노드가 실패한 만들기나 시작할 때 남은 `pending` 볼륨을 치운다
- **THEN** 데이터를 덮지 않고 저장소에서 지운다

### Requirement: 암호화 볼륨은 늘 LUKS 머리를 없앤다

실행 노드는 암호화 볼륨을 저장소에서 지우기 전에 풀의 `wipe_on_delete`와 상관없이, 파일이나 블록 장치면 LUKS 머리 구역을 0으로 덮고 RBD면
이미지의 데이터 객체를 모두 지워야 한다(SHALL).

#### Scenario: 정책이 none인 풀

- **GIVEN** 디렉터리 풀의 `wipe_on_delete`가 `none`이고 볼륨 `d1`이 암호화 볼륨이다
- **WHEN** `d1`을 지운다
- **THEN** 머리를 덮은 뒤 지우고, 감사 `volume.wiped`에 `mode=none`과 `crypto_erase=true`가 있다
- **AND** 감싼 DEK는 볼륨 기록과 함께 없어진다

#### Scenario: 덮는 범위

- **WHEN** 파일이나 블록 장치의 암호화 볼륨을 지운다
- **THEN** 앞 16 MiB와 qcow2 내장 LUKS 머리의 끝 가운데 더 뒤까지 덮고, 볼륨이 그보다 짧으면 볼륨 끝까지 덮는다

#### Scenario: RBD 풀

- **GIVEN** RBD 풀의 `wipe_on_delete`가 `none`이다
- **WHEN** 그 풀의 암호화 볼륨을 지운다
- **THEN** 0을 쓰지 않고 데이터 객체를 모두 지우며, 감사 `volume.wiped`의 `bytes`는 이미지 크기다

### Requirement: 데이터 지우기는 백엔드의 성질을 따른다

스토리지 드라이버는 ZFS와 RBD 볼륨의 `zero`를 블록 돌려주기로 바꿔 하고, LVM-thin 볼륨의 `zero`는 덮은 뒤 thin pool 사용량이 90 %를 넘게 되면
덮기 전에 거절하며, 파일 볼륨의 `zero`는 쓰인 구역만 덮어야 한다(SHALL).

#### Scenario: LVM-thin이 거의 찼다

- **GIVEN** 볼륨 전체를 0으로 덮으면 thin pool 사용량이 90 %를 넘는다
- **WHEN** 그 볼륨을 `zero`로 지운다
- **THEN** 하나도 덮지 않고 `beyond 90%`가 든 오류로 실패한다

#### Scenario: ZFS와 RBD

- **WHEN** `wipe_on_delete`가 `zero`인 ZFS 풀이나 RBD 풀의 볼륨을 지운다
- **THEN** 0을 쓰지 않고 zvol의 블록이나 이미지의 데이터 객체를 돌려준다

#### Scenario: 공유 LVM

- **WHEN** `wipe_on_delete`가 `zero`인 공유 LVM 풀의 볼륨을 지운다
- **THEN** 실행 노드가 LV를 배타로 켜고 LV 전체를 0으로 덮은 뒤 끈다
- **AND** 다른 노드가 그 LV를 켜 두었으면 덮지 않고 실패한다

#### Scenario: 저장소가 받지 못한다

- **WHEN** 클라이언트가 열고 있는 RBD 이미지의 데이터를 지우거나, `discard`를 모르는 블록 장치에 `discard`로 지운다
- **THEN** 데이터 지우기가 실패한다

#### Scenario: 링크는 따라가지 않는다

- **GIVEN** 풀 디렉터리의 볼륨 파일이 심볼릭 링크로 바뀌었다
- **WHEN** 데이터를 지운다
- **THEN** 링크가 가리키는 파일을 건드리지 않고 실패한다

### Requirement: 데이터를 지우지 못하면 볼륨을 남긴다

실행 노드는 저장소가 데이터 지우기에 오류를 돌려주면 저장소의 디스크와 볼륨 리소스를 그대로 두고 Task를 실패로 끝내며 감사
`volume.wipe-failed`를 남겨야 한다(SHALL).

#### Scenario: 실패한 뒤 다시 지운다

- **GIVEN** `zero`로 지우던 볼륨 `v1`의 덮기가 저장소 오류로 실패했다
- **WHEN** 결과를 본 뒤 `v1`을 다시 지운다
- **THEN** 첫 Task는 까닭을 담아 `failed`이고 `GET /volumes/v1`은 200이다
- **AND** 감사 `volume.wipe-failed`에 `mode=zero`, 풀 이름, 오류가 있다
- **AND** 다시 지우면 데이터를 지운 뒤 볼륨이 없어진다

### Requirement: 지우기 방식은 모든 노드가 알 때만 정한다

API는 풀의 `wipe_on_delete`에 `none`이 아닌 값을 주는 만들기와 바꾸기를, 기능 `volume-wipe`를 알리지 않은 노드가 하나라도 있으면 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 한 노드가 `volume-wipe`를 알리지 않는다
- **WHEN** 풀 `local`의 `wipe_on_delete`를 `zero`로 바꾸거나 `discard`인 풀을 만든다
- **THEN** 둘 다 409 `cluster_upgrading`이다
- **AND** `none`으로 바꾸기는 200이고, 답의 스펙에 `wipe_on_delete`가 없다

### Requirement: CLI는 볼륨 Task가 끝날 때까지 기다린다

CLI `volume create`·`volume resize`·`volume delete`는 요청이 만든 Task를 15분까지 기다려 끝난 결과로 성공이나 실패를 알려야 한다(SHALL).

#### Scenario: 만들고 늘리고 지우기

- **WHEN** `orbivisorctl volume create root --pool local --size 10G`, `volume resize root --size 20G`, `volume delete root`를 차례로 부른다
- **THEN** 각각 Task가 끝난 뒤 `volume root created`, `volume root resized to …`, `volume root deleted`를 출력한다
- **AND** 크기의 단위 `K`·`M`·`G`·`T`는 1024의 배수다

#### Scenario: 목록과 조회

- **WHEN** `orbivisorctl volume list`와 `volume get root`를 부른다
- **THEN** 목록은 NAME·POOL·SIZE·FORMAT·ALLOCATED·BASE 열이고, `volume get`은 볼륨 리소스를 JSON으로 출력한다

### Requirement: CLI는 생략한 볼륨 형식을 풀 종류로 정한다

CLI `volume create`는 출처가 없으면 `--pool`과 `--size`를 요구하고, `--format`이 없으면 풀 종류의 기본 형식을 골라 보내야 한다(SHALL).

#### Scenario: 형식을 생략한다

- **WHEN** `--format` 없이 LVM-thin·ZFS·RBD 풀에 만든다
- **THEN** `raw`로 보낸다
- **AND** 디렉터리·NFS·CephFS 풀이면 `qcow2`, 공유 LVM이면 모든 노드가 `lvm-shared-qcow2`를 알릴 때 `qcow2`, 아니면 `raw`다
- **AND** `--shared`면 `raw`다

#### Scenario: 풀이나 크기를 빼먹는다

- **WHEN** 출처(`--from-snapshot`·`--from-volume`) 없이 `--pool`이나 `--size`를 뺀다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

### Requirement: 선언형 적용은 볼륨의 크기와 레이블만 바꾼다

선언형 적용과 Terraform 리소스 `orbivisor_volume`은 이미 있는 볼륨에서 `size_bytes` 늘리기와 레이블만 바꾸고, 줄이기와 다른 스펙 칸의 바꾸기는
코드 `immutable`인 문제로 막으며, 새 볼륨의 `format`을 생략하면 풀의 기본 형식으로 채워야 한다(SHALL).

#### Scenario: 줄이는 매니페스트

- **GIVEN** 볼륨 `data`가 10 GiB다
- **WHEN** `size_bytes`가 5 GiB인 `Volume` 매니페스트로 계획한다
- **THEN** `size_bytes`에 코드 `immutable`이고 `cannot shrink`가 든 문제가 있다

#### Scenario: 레이블만 다른 매니페스트

- **GIVEN** 볼륨 `data`의 크기는 매니페스트와 같고 레이블만 다르다
- **WHEN** 매니페스트를 적용한다
- **THEN** 늘리기 Task 없이 레이블만 바뀐다

#### Scenario: 형식을 생략한 매니페스트

- **WHEN** ZFS 풀에 `format`이 없는 `Volume` 매니페스트를 적용한다
- **THEN** `raw` 볼륨을 만든다

#### Scenario: 풀도 함께 만드는 계획

- **GIVEN** 매니페스트에 아직 없는 ZFS 풀 `tank`와 그 풀에 둘, `format`이 없는 `Volume`이 함께 있다
- **WHEN** 계획한다
- **THEN** 볼륨의 형식은 `tank`의 백엔드 종류로 정한 `raw`다
- **AND** 풀이 있어야 하는 검사는 계획에서 하지 않고 적용할 때 한다

### Requirement: 볼륨 화면은 빈 볼륨의 값을 미리 채운다

웹 화면 `/volumes`의 빈 볼륨 만들기 카드는 이름 `data-N`, 크기 16 GiB, 쓸 수 있는 풀 가운데 여유가 가장 큰 풀, 그 풀의 기본 형식을 미리
채워야 한다(SHALL).

#### Scenario: Enter 한 번으로 만든다

- **GIVEN** 볼륨이 없고, 쓸 수 있는 풀 `local`과 `big` 가운데 디렉터리 풀 `big`의 여유가 더 크다
- **WHEN** `/volumes?create=1`로 들어가 열린 카드에서 Enter를 누른다
- **THEN** 이름 `data-1`, 풀 `big`, `size_bytes` 17179869184, 형식 `qcow2`로 `POST /volumes`를 보낸다

#### Scenario: LVM-thin 풀을 고른다

- **WHEN** 카드에서 LVM-thin 풀을 고른다
- **THEN** 형식은 `raw`가 되고 다른 형식은 고를 수 없다

#### Scenario: 서버가 거절할 이름

- **WHEN** 이미 있는 볼륨의 이름이나 `import`·`download`를 넣고 만든다
- **THEN** 요청을 보내지 않고 까닭을 보인다

### Requirement: 볼륨 화면은 할 수 없는 동작을 미리 막는다

웹 화면 `/volumes`는 준비되지 않은 볼륨·ISO·템플릿 디스크의 늘리기와, 준비되지 않았거나 VM이 쓰거나 연결 복제의 기반인 볼륨의 지우기를 까닭과
함께 막고, 쓰기 권한이 없는 사용자에게는 만들기·늘리기·지우기를 보이지 않아야 한다(SHALL).

#### Scenario: VM 목록을 읽지 못했다

- **GIVEN** `GET /vms`가 403이라 어느 VM이 쓰는지 모른다
- **WHEN** 볼륨 화면의 지우기를 본다
- **THEN** 지우기는 막혀 있고 까닭은 `Cannot tell which VMs use it.`다

#### Scenario: viewer

- **WHEN** viewer가 볼륨 화면을 연다
- **THEN** 목록만 보이고 만들기·늘리기·지우기 단추는 없다

#### Scenario: 크기 늘리기

- **WHEN** GiB로 새 크기를 넣는다
- **THEN** 1 MiB 단위로 올린 값을 보내고, 지금보다 크지 않으면 요청 없이 오류를 보인다

#### Scenario: 이름을 입력해야 지운다

- **WHEN** 볼륨 `data`의 지우기 확인 창을 연다
- **THEN** `data`를 그대로 입력해야 지우기를 보낼 수 있다

#### Scenario: ISO 볼륨

- **WHEN** ISO 볼륨이 있는 볼륨 화면을 연다
- **THEN** ISO는 목록에 없고, 거르기 칩(주소 `?iso=1`)을 켜면 `ISO` 표시와 함께 보이며 늘리기는 막혀 있다

#### Scenario: 지울 때 데이터를 지우는 풀

- **GIVEN** 풀 `local`의 `wipe_on_delete`가 `zero`다
- **WHEN** 그 풀의 볼륨 지우기 확인 창을 연다
- **THEN** 지우기 전에 남은 데이터를 0으로 덮는다고 알리고, 정책이 없는 풀이면 알리지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 볼 수 있는 볼륨만 돌려준다 | `crates/orbivisor-api/src/resources.rs::list` `crates/orbivisor-api/src/resources.rs::get` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/owners.rs::put_vm` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` `crates/orbivisor-api/tests/k8s_fence.rs::lists_filter_by_label` | 시험 |
| 볼륨 쓰기에는 할당 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/volumes.rs::check_new_volume` `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/authz/mod.rs::require_shared_users` | `crates/orbivisor-api/tests/snapshots.rs::resize_only_grows_and_runs_where_the_volume_is_used` `crates/orbivisor-api/tests/disk_move.rs::a_shared_volume_needs_rights_on_the_vms_using_it` | 시험 |
| 빈 디스크 볼륨만 만든다 | `crates/orbivisor-api/src/volumes.rs::check_new_volume` `crates/orbivisor-api/src/volumes.rs::check_volume_name` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-api/src/containers.rs::check_new_content` `crates/orbivisor-api/src/volumes.rs::check_source` | `crates/orbivisor-api/tests/volumes.rs::iso_volumes_follow_the_iso_rules` `crates/orbivisor-api/tests/templates_api.rs::volumes_cannot_be_created_with_a_base` | 시험 |
| 풀이 담는 형식만 받는다 | `crates/orbivisor-api/src/volumes.rs::check_volume_format` `crates/orbivisor-types/src/storage.rs::pool_formats` `crates/orbivisor-types/src/storage.rs::VolumeSpec` `crates/orbivisor-api/src/volumes.rs::check_new_volume` `web/src/storage/pools.ts::poolFormats` `crates/orbivisor-driver/src/storage/storages.rs::Kind::of` | `crates/orbivisor-api/tests/pools.rs::lvm_thin_pools_are_node_local_and_hold_raw_volumes` `crates/orbivisor-api/tests/pools.rs::lvm_shared_pools_are_always_shared_and_hold_qcow2_or_raw_volumes` `crates/orbivisor-api/tests/pools.rs::cephfs_pools_are_always_shared` `web/src/storage/pools.test.ts` | 시험 |
| 볼륨 Task는 풀을 쓸 수 있는 노드가 맡는다 | `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/volumes.rs::volume_node` `crates/orbivisor-types/src/storage.rs::pool_usable_on` `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/volumes.rs::wait_checked` `crates/orbivisor-api/src/volumes.rs::check_pending` | `crates/orbivisor-api/tests/pools.rs::volume_tasks_go_to_the_lowest_ready_node` `crates/orbivisor-api/tests/pools.rs::volume_tasks_go_to_a_node_where_the_pool_is_ready` `crates/orbivisor-api/tests/pools.rs::volume_tasks_never_go_to_a_witness` `crates/orbivisor-api/src/volumes.rs::a_pool_that_becomes_ready_right_after_the_check_is_checked_again` | 시험 |
| 만들기 Task가 끝나야 볼륨을 쓸 수 있다 | `crates/orbivisor-api/src/volumes.rs::create_volume` `crates/orbivisor-api/src/tasks.rs::create_volume` `crates/orbivisor-api/src/tasks.rs::mark_ready` | `crates/orbivisor-api/tests/volumes.rs::creates_and_deletes_volume_files` | 시험 |
| 실패한 만들기는 볼륨을 남기지 않는다 | `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks.rs::remove_volume` `crates/orbivisor-api/src/tasks/failure.rs::if_no_space` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-types/src/task_failure.rs::is_no_space` | `crates/orbivisor-api/tests/volumes.rs::failed_create_removes_the_volume` | 시험 |
| Task 없이 남은 볼륨은 만든 노드가 치운다 | `crates/orbivisor-api/src/tasks.rs::sweep_orphans` `crates/orbivisor-api/src/tasks.rs::retry_orphans` `crates/orbivisor-api/src/tasks.rs::vmware_target_alive` `crates/orbivisor-api/src/restore_hold.rs::active` | `crates/orbivisor-api/tests/tasks.rs::orphans_of_a_previous_opld_are_removed` `crates/orbivisor-api/tests/tasks.rs::orphans_are_removed_only_by_the_node_that_made_them` `crates/orbivisor-api/tests/tasks.rs::orphans_on_an_unmounted_pool_are_removed_later` `crates/orbivisor-api/tests/restore_hold.rs::hold_keeps_orphan_volumes` | 시험 |
| 실제 사용량은 한 노드가 5분마다 다시 잰다 | `crates/orbivisor-api/src/volume_usage.rs::refresh_once` `crates/orbivisor-api/src/volume_usage.rs::REFRESH_EVERY` `crates/orbivisor-types/src/storage.rs::usage_owner` `crates/orbivisor-types/src/storage.rs::usage_needs_write` | `crates/orbivisor-api/tests/disk_usage.rs::volume_usage_is_refreshed_by_its_owner_with_a_threshold` `crates/orbivisor-api/src/volume_usage.rs::jitter_stays_within_a_fifth` `crates/orbivisor-types/src/storage.rs::usage_owner_is_one_node` | 시험 |
| 크기는 늘리기만 한다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/tasks.rs::resize_volume` | `crates/orbivisor-api/tests/snapshots.rs::resize_only_grows_and_runs_where_the_volume_is_used` `crates/orbivisor-api/tests/snapshot_disks.rs::stopped_volume_grows_and_task_rechecks_the_size` | 시험 |
| 늘릴 수 없는 볼륨은 받지 않는다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/volumes.rs::template_of` | `crates/orbivisor-api/tests/volumes.rs::uploads_iso_images_as_raw_iso_volumes` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 자리 잡은 VM의 디스크만 늘린다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/vms.rs::volume_in_use` `crates/orbivisor-api/src/tasks.rs::resize_volume` | `crates/orbivisor-api/tests/snapshots.rs::resize_only_grows_and_runs_where_the_volume_is_used` `crates/orbivisor-api/tests/migrate.rs::migrate_task_makes_the_vm_busy` `crates/orbivisor-api/tests/hotplug.rs::a_volume_still_being_released_stays_in_use` `crates/orbivisor-api/tests/snapshot_tasks.rs::resize_fails_while_the_vm_is_being_started` | 시험 |
| 늘리기는 디스크를 쓰는 VM의 노드와 줄에서 돈다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/snapshots.rs::vm_placement` `crates/orbivisor-api/src/tasks.rs::queue` | `crates/orbivisor-api/tests/snapshots.rs::resize_only_grows_and_runs_where_the_volume_is_used` `crates/orbivisor-api/tests/snapshot_disks.rs::resize_waits_for_a_revert_of_the_same_disk` | 시험 |
| 켜진 VM의 디스크는 QEMU로 늘린다 | `crates/orbivisor-api/src/tasks.rs::grow_storage` `crates/orbivisor-types/src/storage.rs::pool_is_block` | `crates/orbivisor-api/tests/snapshot_disks.rs::running_vm_disk_grows_in_qemu_and_task_rechecks_the_vm` `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_disk_grows_in_storage_before_qemu` `crates/orbivisor-api/tests/containers.rs::a_root_grows_running_or_stopped` | 시험 |
| 늘린 뒤 실제 크기를 기록한다 | `crates/orbivisor-api/src/tasks.rs::record_grown_size` `crates/orbivisor-api/src/tasks.rs::set_volume_size` `crates/orbivisor-api/src/tasks.rs::resize_volume` | `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_disk_grows_to_the_lv_size` `crates/orbivisor-api/tests/snapshot_tasks.rs::resize_keeps_volume_labels_written_meanwhile` | 시험 |
| 늘리기는 디스크를 건드리기 전에 할당량을 잡는다 | `crates/orbivisor-api/src/volumes.rs::resize_volume` `crates/orbivisor-api/src/tasks.rs::resize_volume` `crates/orbivisor-api/src/tasks.rs::clear_disk_bytes` | `crates/orbivisor-api/tests/quotas.rs::growing_an_attached_disk_is_refused` `crates/orbivisor-api/tests/quotas.rs::resizing_reserves_the_quota_before_the_disk_grows` `crates/orbivisor-api/tests/quotas.rs::a_leftover_resize_permit_is_cleared_first` | 시험 |
| 늘리는 디스크의 VM은 늘리기가 끝난 뒤 켠다 | `crates/orbivisor-reconciler/src/resolve.rs::VolumeResizing` `crates/orbivisor-reconciler/src/config.rs::retry_interval` | `crates/orbivisor-reconciler/tests/reconcile.rs::start_waits_for_a_resize_of_its_disk` `crates/orbivisor-reconciler/tests/reconcile.rs::start_does_not_wait_for_a_pending_resize` | 시험 |
| 쓰이거나 가리켜지는 볼륨은 지우지 않는다 | `crates/orbivisor-api/src/volumes.rs::delete_volume` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` `crates/orbivisor-api/src/volume_snapshots.rs::snapshots_of` `crates/orbivisor-api/src/guest_patches.rs::in_use` `crates/orbivisor-api/src/os_patch_files.rs::chosen` | `crates/orbivisor-api/tests/volumes.rs::isos_in_cdrom_drives_or_snapshots_cannot_be_deleted` `crates/orbivisor-api/tests/snapshots.rs::snapshots_block_vm_and_volume_deletion` `crates/orbivisor-api/tests/templates_api.rs::a_base_with_linked_clones_cannot_be_deleted` `crates/orbivisor-api/tests/volume_snapshots.rs::volumes_are_made_from_a_snapshot_or_a_volume` `crates/orbivisor-api/tests/vms.rs::volume_being_created_cannot_be_deleted` `crates/orbivisor-api/tests/guest_patches.rs::a_patch_file_is_attached_only_while_it_is_used` | 시험 |
| 지우기 Task는 지우기 전에 다시 확인한다 | `crates/orbivisor-api/src/tasks.rs::delete_volume` `crates/orbivisor-api/src/tasks.rs::check_deletable` `crates/orbivisor-api/src/tasks.rs::check_unused` `crates/orbivisor-api/src/tasks.rs::remove_volume` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::until_done` | `crates/orbivisor-api/tests/volumes.rs::isos_in_cdrom_drives_or_snapshots_cannot_be_deleted` `crates/orbivisor-api/tests/volumes.rs::creates_and_deletes_volume_files` `crates/orbivisor-api/tests/volume_reclaim.rs::zeroing_pools_reclaim_only_when_asked_and_deletes_wait` | 시험 |
| 지우는 중인 볼륨은 새로 쓰이지 않는다 | `crates/orbivisor-api/src/volumes.rs::check_not_deleting` `crates/orbivisor-api/src/volumes.rs::deleting_volumes` `crates/orbivisor-api/src/vms.rs::deleting_volumes` `crates/orbivisor-api/src/backup_api.rs::check_volume_free` `crates/orbivisor-api/src/disk_move.rs::move_volume` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` `crates/orbivisor-api/src/volumes.rs::check_not_injecting` | `crates/orbivisor-api/tests/volume_wipe.rs::a_volume_being_deleted_cannot_be_attached_snapshotted_or_copied` `crates/orbivisor-api/tests/vms.rs::an_iso_being_deleted_cannot_be_inserted` | 시험 |
| 저장소에서 지우기 전에 풀의 방식대로 데이터를 지운다 | `crates/orbivisor-api/src/tasks.rs::wipe_before_delete` `crates/orbivisor-api/src/tasks.rs::DELETE_WIPING` `crates/orbivisor-types/src/storage.rs::WipeMode` `crates/orbivisor-api/src/tasks.rs::cleanup` | `crates/orbivisor-api/tests/volume_wipe.rs::deleting_a_volume_wipes_it_by_the_pool_policy` | 시험 |
| 암호화 볼륨은 늘 LUKS 머리를 없앤다 | `crates/orbivisor-driver/src/storage/wipe.rs::needed` `crates/orbivisor-driver/src/storage/wipe.rs::header_end` `crates/orbivisor-driver/src/storage/rbd.rs::wipe_volume` | `crates/orbivisor-api/tests/volume_wipe.rs::encrypted_volumes_are_crypto_erased_whatever_the_policy` `crates/orbivisor-driver/src/storage/wipe.rs::encrypted_volumes_lose_their_header_whatever_the_mode` `crates/orbivisor-driver/src/storage/rbd.rs::wipe_discards_all_objects` | 시험 |
| 데이터 지우기는 백엔드의 성질을 따른다 | `crates/orbivisor-driver/src/storage/zfs.rs::zvol_wipe` `crates/orbivisor-driver/src/storage/lvm.rs::WIPE_THIN_LIMIT_PERCENT` `crates/orbivisor-driver/src/storage/rbd.rs::wipe_volume` `crates/orbivisor-driver/src/storage/wipe.rs::wipe_file` `crates/orbivisor-driver/src/storage/lvm.rs::wipe_volume` `crates/orbivisor-driver/src/storage/wipe.rs::blkdiscard` | `crates/orbivisor-driver/src/storage/lvm.rs::wipe_zeroes_the_thin_lv` `crates/orbivisor-driver/src/storage/zfs.rs::wipe_discards_the_zvol_and_zeroes_the_header` `crates/orbivisor-driver/src/storage/rbd.rs::wipe_discards_all_objects` `crates/orbivisor-driver/src/storage/wipe.rs::links_and_non_files_are_refused` `crates/orbivisor-driver/src/storage/lvm.rs::shared_wipe_zeroes_and_deactivates` | 시험 |
| 데이터를 지우지 못하면 볼륨을 남긴다 | `crates/orbivisor-api/src/tasks.rs::wipe_before_delete` `crates/orbivisor-api/src/tasks.rs::audit_wipe` | `crates/orbivisor-api/tests/volume_wipe.rs::a_failed_wipe_keeps_the_volume_for_a_retry` | 시험 |
| 지우기 방식은 모든 노드가 알 때만 정한다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::VOLUME_WIPE` `crates/orbivisor-api/src/resources.rs::create_pool` | `crates/orbivisor-api/tests/volume_wipe.rs::wipe_policy_waits_for_every_node_to_know_it` | 시험 |
| CLI는 볼륨 Task가 끝날 때까지 기다린다 | `crates/orbivisorctl/src/cli.rs::VolumeCmd` `crates/orbivisorctl/src/client.rs::wait_task` `crates/orbivisorctl/src/client.rs::TASK_WAIT` `crates/orbivisorctl/src/template.rs::VOLUME_HEADERS` | — | 코드 |
| CLI는 생략한 볼륨 형식을 풀 종류로 정한다 | `crates/orbivisorctl/src/cli.rs::volume_format` `crates/orbivisorctl/src/cli.rs::pool_volume_format` `crates/orbivisorctl/src/cli.rs::VolumeCmd` | `crates/orbivisorctl/src/cli.rs::volume_format_defaults_to_pool_kind` | 시험 |
| 선언형 적용은 볼륨의 크기와 레이블만 바꾼다 | `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter` `terraform/internal/resources/kinds.go::TypeName` `crates/orbivisor-api/src/declarative/apply.rs::StepAction` `crates/orbivisor-api/src/declarative/kinds/volume.rs::create_defaults` | — | 코드 |
| 볼륨 화면은 빈 볼륨의 값을 미리 채운다 | `web/src/storage/create/VolumeCard.tsx::VolumeCard` `web/src/storage/volumes.ts::volumeNameError` `web/src/composer/suggest.ts::roomiestPool` | `web/src/storage/VolumesPage.test.tsx` | 시험 |
| 볼륨 화면은 할 수 없는 동작을 미리 막는다 | `web/src/storage/VolumesPage.tsx::VolumesPage` `web/src/storage/wipe.ts::poolWipe` | `web/src/storage/VolumesPage.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 패치 원본 ISO 삭제 제한 조건을 반영했다. 게스트의 디스크 연결 시험과 볼륨 삭제 전 검사를 대조했다.

- **계보**:
  - 계획 194 1부에서 CephFS에 파일 볼륨을 두고 CLI에서 qcow2를 기본으로 고른다.
  - 계획 190 §5에서 실행 중인 공간 회수를 볼륨 삭제의 대기 조건에 더했다.
  - 계획 2가 드라이버의 볼륨 만들기·지우기를, 계획 5가 `/volumes` API·Task·CLI를 만들었다.
  - 계획 10과 설계 `docs/superpowers/specs/2026-10-26-snapshots-design.md`가 크기 늘리기(`volume-resize`)와 VM의 줄에 세우는 규칙을 더했다.
  - 계획 88이 목록의 레이블 거르기와 볼륨 스냅샷이 남은 볼륨의 지우기 거절을 더했다(출처에서 만들기는 `volume-snapshots`).
  - 계획 127(127-5)이 풀 `wipe_on_delete`, 기능 `volume-wipe`, 지우는 중인 볼륨의 차단, 감사 `volume.wiped`·`volume.wipe-failed`를 더했다.
  - 코드 주석이 가리키는 계획 58(연결 복제의 기반·템플릿), 62(할당량), 91(공유 LVM qcow2), 121(공유 볼륨)도 이 동작을 고쳤다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md` 지울 때 데이터 지우기 — "`zero`는 볼륨 크기만큼 쓰므로 큰 볼륨은 오래 걸린다(취소 없음)" — 코드는 지우기 Task를
    10분에서 끊는다(남은 의문의 첫 항목).
  - 같은 문서 공유 LVM(iSCSI) 풀 — 0 채우기가 실패하면 "크기 늘리기가 실패하면 다시 한다: LV가 이미 그 크기여도 남은 부분을 다시 채운다" —
    raw 볼륨이면 실패한 Task가 커진 LV의 크기를 `spec.size_bytes`에 기록하므로, 같은 크기로 다시 부르면 API가 400으로 거절한다
    (`crates/orbivisor-api/src/tasks.rs::resize_volume`, `crates/orbivisor-api/src/volumes.rs::resize_volume`).
  - 같은 절 — 지우는 동안 "붙이기·스냅샷·복사·옮기기·백업을 거절한다" — 코드가 막는 백업은 공개 백업 API 세션뿐이다. 보통 백업은 VM 단위라
    붙지 않은 볼륨에는 걸리지 않는다.
  - CLI `volume create --format`의 도움말(`crates/orbivisorctl/src/cli.rs::VolumeCmd`) — 생략하면 공유 LVM은 raw — 코드는 모든 노드가
    `lvm-shared-qcow2`를 알리면 qcow2로 보낸다.
  - Terraform `orbivisor_volume`의 설명(`terraform/internal/resources/kinds.go`) — `content`에 `iso`를 줄 수 있다 — 새 볼륨이면 만들기 검사가
    400 `create ISO volumes by uploading or downloading an image`로 거절한다.
  - 설계 `docs/superpowers/specs/2026-10-26-snapshots-design.md` §7 — 크기 늘리기의 권한은 "볼륨 Write" — 코드는 볼륨 주인과 풀 양쪽의
    `storage.allocate`를 본다.
  - `web/src/storage/VolumesPage.tsx::VolumesPage`의 주석 — `status.attached_to`는 마지막으로 실행한 VM — 서버에서 이 칸에 값을 넣는 곳을
    찾지 못했다(답에서 늘 `null`이다).
  - `crates/orbivisor-types/src/storage.rs::VolumeStatus`의 `incoming` 주석 — 옮겨 오는 볼륨은 사용량 재기가 건드리지 않는다 —
    `usage_owner`와 `refresh_once`는 `incoming`을 보지 않아, 공유 풀에 있으면 잰다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS의 API 시험은 qcow2의 202까지 확인한다. raw는 형식 목록과 웹 시험에서 확인했고, 파일 생성 완료와 실제 크기 변경은 이 시험에서 다루지 않는다.
  - 복원 세션의 설치 충돌과 루트 종류별 늘리기, 볼륨 복사 원본의 종류 제한과 일반 격리에서 저장소 크기를 다시 읽는 순서는 코드에서 확인했다.
  - 막 만든 풀에서 쓰는 100ms 간격과 10초 기한은 코드로 확인했다.
  - 볼 수 있는 볼륨만 돌려준다: "공유 볼륨의 주인은 풀이다".
  - 볼륨 쓰기에는 할당 권한이 있어야 한다: "풀에 권한이 없는 사용자가 만든다". "공유 볼륨 늘리기"의 시험은 403과 404를 모두 통과시킨다. 403으로
    정해지는 것은 코드로 확인했다.
  - 빈 디스크 볼륨만 만든다: "크기가 0", "이름이 이미 쓰인다".
  - 풀이 담는 형식만 받는다: "형식을 적지 않은 요청".
  - 만들기 Task가 끝나야 볼륨을 쓸 수 있다: "크기가 올림된다", "앞 시도가 만든 파일이 있다".
  - 실패한 만들기는 볼륨을 남기지 않는다: "만드는 중에 끊겼다", "풀에 공간이 없다".
  - Task 없이 남은 볼륨은 만든 노드가 치운다: "VMware 이전의 대상 볼륨".
  - 실제 사용량은 한 노드가 5분마다 다시 잰다: "재지 못했다"의 60초.
  - 늘릴 수 없는 볼륨은 받지 않는다: "만드는 중인 볼륨".
  - 자리 잡은 VM의 디스크만 늘린다: 본문의 `vm_restoring`과 `shared_disk`(시나리오는 없다), "다른 클러스터와 옮기는 중인 VM".
  - 늘리기는 디스크를 쓰는 VM의 노드와 줄에서 돈다: "배치된 적 없는 VM"의 공유 풀 갈래(같은 함수를 스냅샷 시험이 단언한다), "스냅샷에만 담긴
    볼륨".
  - 늘린 뒤 실제 크기를 기록한다: "저장소가 늘리지 못했다".
  - 쓰이거나 가리켜지는 볼륨은 지우지 않는다: 볼륨 스냅샷의 상태가 `creating`이나 `failed`일 때.
  - 공간 회수를 기다릴 때 500 ms 간격과 대기 중인 회수만 있으면 진행하는 것은 코드로 확인했다.
  - 지우기 Task는 지우기 전에 다시 확인한다: "그사이 디스크로 붙였다", "그사이 볼륨 스냅샷을 찍었다", "디스크가 이미 없다".
  - 지우는 중인 볼륨은 새로 쓰이지 않는다: 옮기기의 거절, "지우는 중인 볼륨에 복원한다".
  - 저장소에서 지우기 전에 풀의 방식대로 데이터를 지운다: "진행", "지우기 Task가 아닌 정리".
  - 암호화 볼륨은 늘 LUKS 머리를 없앤다: qcow2 내장 LUKS 머리가 16 MiB보다 뒤까지 있을 때(머리 찾기만 단위 시험이 있다).
  - 데이터 지우기는 백엔드의 성질을 따른다: 파일의 `zero`가 구멍을 두고 쓰인 구역만 덮는 것, ZFS의 `zero`가 `blkdiscard`를 부르는 것(방식이
    `discard`로 바뀌는 것만 시험이 있다), `discard`를 모르는 블록 장치.
  - CLI는 생략한 볼륨 형식을 풀 종류로 정한다: `--shared`의 `raw`.
- **다루지 않는 것**:
  - 가상 크기를 유지하면서 LV만 줄이는 회수는 `volume-reclaim`, 실행 중 공간 부족을 해소하는 확장은 `volume-autogrow`다.
  - 풀의 `wipe_on_delete`를 낮추는 것은 루트 `cluster.admin`만 한다는 규칙 — `storage-pools`
  - 울타리 토큰의 볼륨 쓰기 — `api-tokens`
  - 볼륨 스냅샷과 출처(`source`)에서 만들기(`volume-copy`, `--from-snapshot`·`--from-volume`) — `volume-snapshots`
  - 올리기·URL 받기와 ISO 볼륨 만들기 — `volume-import`, 가져오기 폴더 — `pool-import-folder`
  - 풀 옮기기(웹의 옮기기 대화상자 포함)와 옮긴 원본의 데이터 지우기 — `volume-move`, 공유 볼륨 켜고 끄기 — `shared-disks`
  - 암호화 볼륨 만들기(`--encrypt`)와 감싼 DEK 가리기 — `disk-encryption`
  - 풀 만들기·바꾸기의 나머지와 풀 용량 — `storage-pools`, 공유 LVM의 LV 활성화 — `shared-lvm`
  - 평탄화·연결 복제·템플릿 — `templates-clones`, 이미지 표시(`PUT /volumes/{key}/role`) — `image-library`
  - VM에 붙이고 떼기 — `vm-disks`, 폴더 할당량의 셈 — `folder-quotas`, 폴더와 권한의 상속 — `effective-permissions`
  - Task의 시간 제한·줄·조회의 공통 규칙 — `tasks`, 매니페스트와 계획의 공통 규칙 — `declarative-apply`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 오래 걸리는 데이터 지우기가 10분에서 끊기고, 끊긴 뒤에도 덮기가 계속될 수 있다. 지금 동작 — `volume-delete`는 시간 제한이 없는
    Task 목록에 없어 기본 600초(orbivisord가 바꾸지 않음)가 지나면 `timed out after 600s`로 실패한다. 덮기는 `spawn_blocking` 스레드에서 돌아
    기다리던 쪽이 버려져도 멈추지 않는데, 볼륨은 `ready`로 남고 끝나지 않은 지우기 Task도 없어 붙이기가 막히지 않는다. 이렇게 끊기거나
    orbivisord가 다시 시작해 끊기면 감사 `volume.wipe-failed`도 남지 않는다. 의심하는 까닭 —
    `wipe_file`의 주석은 크기에 비례해 걸리므로 시간 제한이 없다고 하고, 계획 127-5의 검토 H1은 몇 시간 걸리는 지우기를 전제로 차단을
    더했다. 앵커 — `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisor-api/src/tasks.rs::wipe_before_delete`,
    `crates/orbivisor-driver/src/storage/wipe.rs::wipe_file`, `crates/orbivisor-driver/src/storage/wipe.rs::wipe_device`.
  - 결함 의심: 빈 볼륨을 만들고 Task를 만들지 못하면 `pending` 볼륨이 남는다. 지금 동작 — `POST /volumes`는 볼륨을 저장한 뒤 Task 만들기가
    실패하면 오류만 돌려준다. 그 볼륨은 지우기가 409 `volume_not_ready`로 막히고, 만든 노드의 orbivisord가 다시 시작할 때까지 이름을 쥔다.
    의심하는 까닭 — 같은 함수의 출처 있는 만들기는 같은 때 볼륨을 지운다. 앵커 — `crates/orbivisor-api/src/volumes.rs::create_volume`,
    `crates/orbivisor-api/src/tasks.rs::sweep_orphans`.
  - 결함 의심: 실패한 만들기를 정리하지 못하면 지울 수 없는 `pending` 볼륨이 남는다. 지금 동작 — 정리의 저장소 지우기가 풀이 마운트되지 않음
    같은 오류로 실패하면 경고 로그만 남기고, 볼륨은 만든 노드의 orbivisord가 다시 시작할 때까지 이름을 쥔다. 지우기는 409 `volume_not_ready`다.
    의심하는 까닭 — 시작할 때의 정리는 같은 오류에 간격을 두고 다시 지운다. 앵커 — `crates/orbivisor-api/src/tasks.rs::cleanup`,
    `crates/orbivisor-api/src/tasks.rs::retry_orphans`.
  - 결함 의심: 끊긴 늘리기가 실제보다 큰 크기를 기록에 남긴다. 지금 동작 — 늘리기 Task는 저장소를 늘리기 전에 요청한 크기를 `spec.size_bytes`에
    쓰고, 실제 크기로 되돌리는 것은 같은 함수의 오류 갈래뿐이다. orbivisord가 다시 시작하거나 600초를 넘기면 그 갈래를 지나지 않고 실패 정리도
    늘리기를 다루지 않는다. 디스크가 커지지 않았어도 같은 크기로 다시 늘리면 400이고 폴더 할당량도 그만큼 더 센다. 의심하는 까닭 — 같은 함수의
    주석은 늘리지 못하면 실제 크기로 되돌린다고 한다. 앵커 — `crates/orbivisor-api/src/tasks.rs::resize_volume`,
    `crates/orbivisor-api/src/tasks.rs::cleanup`.
  - 결함 의심: 공유 풀에서 지우기가 그 볼륨의 옮기기·복사·늘리기와 겹칠 수 있다. 지금 동작 — 지우기는 API에서도 Task에서도 끝나지 않은
    옮기기·복사를 보지 않고, 늘리기 API는 끝나지 않은 지우기를 보지 않는다. 볼륨의 줄은 노드마다 따로라 요청을 받은 노드가 다르면 두 Task가
    서로 다른 노드에서 함께 돌 수 있다. 의심하는 까닭 — 반대 순서(지우는 중의 옮기기·복사)는 409로 막는다. `qemu-img`나 저장소의 잠금이 막는지는
    확인하지 못했다. 앵커 — `crates/orbivisor-api/src/volumes.rs::delete_volume`, `crates/orbivisor-api/src/tasks.rs::check_deletable`,
    `crates/orbivisor-api/src/tasks.rs::queue`, `crates/orbivisor-api/src/disk_move.rs::pick_node`.
  - 결함 의심: 볼 수 없는 풀이 있는지를 응답 코드가 드러낸다. 지금 동작 — `POST /volumes`의 풀이 없으면 400 `storage pool … not found`, 있지만
    볼 수 없으면 404다. 의심하는 까닭 — 마이그레이션의 대상 풀은 볼 수 없는 것과 없는 것을 같은 404로 답한다
    (시험 `crates/orbivisor-api/tests/permissions.rs::migrate_pools_isos_and_clone_folders_are_checked`). 앵커 —
    `crates/orbivisor-api/src/volumes.rs::find_pool`, `crates/orbivisor-api/src/volumes.rs::check_new_volume`.
  - 결함 의심: 공유 볼륨의 늘리기는 쓰는 VM 가운데 하나만 바쁜지 본다. 지금 동작 — `volume_in_use`·`vm_restoring`·`vm_busy`는 쓰는 VM 가운데
    id가 가장 앞선 하나에만 보고, 나머지 VM에는 꺼져 있는지(`shared_disk`)만 본다. 둘째 VM이 꺼진 채 클러스터 사이 옮기기 중이면 두 확인을 모두
    지나 202다. 의심하는 까닭 — 쓰는 VM이 하나일 때는 같은 상태를 409 `vm_busy`로 막는다. 앵커 —
    `crates/orbivisor-api/src/volumes.rs::resize_volume`, `crates/orbivisor-types/src/vm.rs::fleet_held`. phase가 `failed`인 꺼진 VM이
    `shared_disk`에 걸리는 것은 `shared-disks`의 남은 의문에 있다.
  - 만든 노드가 클러스터에서 빠진 LVM-thin 볼륨을 지울 수 있는지 확인하지 못했다. 안내서는 리소스만 지운다고 하지만, 요청을 받은 노드에 그 VG가
    없을 때 `lvs`의 오류가 "볼륨 없음"으로 읽히지 않으면 Task가 실패하고 볼륨이 남는다
    (`crates/orbivisor-api/src/tasks.rs::remove_volume`, `crates/orbivisor-driver/src/storage/lvm.rs::delete_volume`).
  - LVM·ZFS·RBD 도구가 공간 부족을 `No space left on device`가 아닌 말로 알리면 만들기 실패에 원인 코드 `pool_out_of_space`가 붙지 않는다. 도구의
    실제 문구는 확인하지 못했다(`crates/orbivisor-types/src/task_failure.rs::is_no_space`).
  - 결함 의심(대장 `Q-644`, 주인은 `watch-stream`): 디스크를 붙이거나 떼거나 VM을 지워 볼륨의 보임만 바뀌면 `/watch`가 닫지도 알리지도 않는다. 앵커 —
    `crates/orbivisor-api/src/watch.rs::judge`.
