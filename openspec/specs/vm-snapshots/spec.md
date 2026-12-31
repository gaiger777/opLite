# vm-snapshots

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 10, 11, 12, 54, 59, 91, 94, 106, 160, 175, 176, 187, 190, 194, 194, 199 · 안내서 `docs/guide/storage.md`, `docs/guide/vms.md`

## Purpose

VM 스냅샷은 VM의 한 순간(디스크 전부, 실행 중이면 메모리, VM 설정, 펌웨어 상태)을 이름을 붙여 저장했다가 그때로 되돌린다.
VM을 고치기 전에 돌아갈 지점을 남기려는 운영자가 API·CLI·웹 화면으로 찍고 되돌리고 지우며, VM마다 주기와 보관 개수를 정해 두면
리더가 예약 스냅샷을 찍고 오래된 것을 지운다. 볼륨 하나의 스냅샷은 `volume-snapshots`가 다룬다.

## Requirements

### Requirement: 스냅샷은 그 VM을 볼 수 있는 사람에게만 보인다

API는 `GET /snapshots`, `GET /vms/{key}/snapshots`, `GET /vms/{key}/snapshots/{name}`에서 요청한 사용자가 볼 수 있는 VM의
스냅샷(`snapshot` 종류)만 돌려주고, 담긴 VM 설정의 cloud-init 비밀값을 VM 조회와 같은 규칙으로 가려야 한다(SHALL).

#### Scenario: 폴더 사용자의 전체 목록

- **GIVEN** 사용자 `alice`가 폴더 `a`만 볼 수 있고, 폴더 `a`의 VM에 스냅샷 `snap-a1`이, 다른 폴더의 VM에 다른 스냅샷이 있다
- **WHEN** `alice`가 `GET /snapshots`를 부른다
- **THEN** `snap-a1` 하나만 나온다

#### Scenario: 이름과 id로 조회

- **WHEN** 관리자가 `GET /vms/web/snapshots/before`와 `GET /vms/web/snapshots/<그 스냅샷 id>`를 부른다
- **THEN** 둘 다 200이고 같은 스냅샷이다
- **AND** 없는 이름은 404다

#### Scenario: 보기만 하는 사용자에게 user-data를 가린다

- **GIVEN** VM `web`의 cloud-init `user_data`가 있고 스냅샷 `s1`이 그 설정을 담았다
- **WHEN** viewer가 `GET /vms/web/snapshots`와 `GET /vms/web/snapshots/s1`을 부른다
- **THEN** 200이고 `user_data` 자리에는 가림 표시만 있으며 원문은 없다

### Requirement: 찍기·되돌리기·지우기에는 VM의 `vm.snapshot` 권한이 있어야 한다

API는 스냅샷 만들기·되돌리기·지우기를 그 VM에 대한 `vm.snapshot` 권한이 있는 사용자에게만 허락해야 한다(SHALL).

#### Scenario: viewer와 operator

- **GIVEN** VM `web`과 준비된 스냅샷 `s1`이 있다
- **WHEN** viewer가 `POST /vms/web/snapshots`, `POST /vms/web/snapshots/s1/revert`, `DELETE /vms/web/snapshots/s1`을 부른다
- **THEN** 셋 다 403이고 목록과 조회는 200이다
- **AND** operator가 같은 셋을 부르면 202다

### Requirement: 이름은 VM 안에서 하나뿐이다

API는 `POST /vms/{key}/snapshots`의 이름을 다른 리소스와 같은 규칙으로 검사하고 같은 VM에 이미 있는 이름을 409 `name_taken`으로
거절해야 한다(SHALL).

#### Scenario: 같은 이름

- **GIVEN** VM `web`에 스냅샷 `before`가 있다
- **WHEN** `web`과 다른 VM `db`에 이름 `before`로 각각 만들기를 부른다
- **THEN** `web`은 409 `name_taken`이고 `db`는 202다

#### Scenario: 틀린 요청

- **WHEN** 이름 `Bad_Name`, UUID 꼴의 이름, 1025자 설명, 모르는 칸(`memroy`)으로 각각 만들기를 부른다
- **THEN** 모두 400 `invalid_request`다
- **AND** 1024자 설명은 202로 받는다

### Requirement: 만들기는 만드는 중인 스냅샷을 먼저 남기고 Task로 한다

API는 만들기를 받으면 `pending` 스냅샷을 만들고 `snapshot-create` Task를 202로 돌려주며, 노드는 Task가 도는 때의 VM 현재 위치
(`status.snapshot`)와 설정을 부모와 `vm_spec`으로 적고 다 찍은 뒤에만 `ready`로 바꿔야 한다(SHALL).

#### Scenario: 꺼진 VM의 첫 스냅샷

- **GIVEN** 꺼진 VM `web`에 qcow2 디스크 하나가 있고 스냅샷이 없다
- **WHEN** `POST /vms/web/snapshots`에 `{"name":"before","description":"first"}`를 보낸다
- **THEN** 202 Task의 종류는 `snapshot-create`이고 대상은 `web`의 id다
- **AND** 스냅샷은 `pending`이고 `parent`가 없으며 `memory`는 `false`, `vm_spec`은 지금 VM 설정이다

#### Scenario: 다 찍은 뒤

- **WHEN** 위 Task가 성공한다
- **THEN** 스냅샷은 `ready`이고 `created_at`이 채워지며 VM의 `status.snapshot`이 이 스냅샷의 id다

#### Scenario: 줄 선 두 만들기

- **GIVEN** 실행 중인 VM `web`의 현재 위치가 스냅샷 `a`다
- **WHEN** `b`와 `c`의 만들기를 기다리지 않고 잇달아 부른다
- **THEN** 둘 다 성공한 뒤 `b`의 부모는 `a`, `c`의 부모는 `b`이고 현재 위치는 `c`다

#### Scenario: 펌웨어 사본

- **GIVEN** 한 번 켠 적이 있는 UEFI VM `web`에 vTPM이 있다
- **WHEN** 스냅샷을 찍는다
- **THEN** Task가 도는 노드에 지금 UEFI 변수와 TPM 상태의 사본도 두고, 스냅샷의 `status.tpm_node`가 그 노드다
- **AND** 사본을 만들지 못하면 찍은 태그까지 지우고 실패한다
- **AND** 다른 노드에 있는 UEFI 변수를 받아 오지 못하면 실패하지 않고 이 노드의 변수 파일을 담는다

### Requirement: 켜지거나 꺼지거나 옮겨지는 VM의 스냅샷 동작은 거절한다

API는 VM이 원하는 전원 상태에 아직 닿지 않았거나, 전원 Task가 끝나지 않았거나, 라이브 마이그레이션이나 클러스터 사이 옮기기 중이면 스냅샷
만들기·되돌리기·지우기를 409 `vm_busy`로, 라이브 복원 중이면(다른 조건과 겹쳐도) 409 `vm_restoring`으로 거절해야 한다(SHALL).

#### Scenario: 켜는 중과 재시작 Task

- **GIVEN** VM `web`의 `power`는 `running`인데 아직 `stopped`이거나, 켜진 `web`의 재시작 Task가 끝나지 않았다
- **WHEN** 만들기·되돌리기·지우기를 부른다
- **THEN** 셋 다 409 `vm_busy`다
- **AND** 재시작 Task가 끝난 뒤에는 202다

#### Scenario: 라이브 복원 중

- **GIVEN** VM `web`이 백업에서 라이브 복원되고 있다
- **WHEN** 스냅샷 만들기, 되돌리기, 지우기를 부른다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 템플릿용 에이전트 설치 중

- **WHEN** 같은 VM의 `vm-template-tools` 작업이 끝나기 전에 해당 VM의 스냅샷을 요청한다
- **THEN** 409 `vm_busy`로 거절한다

### Requirement: 템플릿과 복제하는 VM은 찍지 않는다

API는 템플릿의 스냅샷 만들기·되돌리기를 409 `vm_is_template`으로, 다른 노드로 복제하는 VM의 만들기를 409 `snapshot_unsupported`로
거절해야 한다(SHALL).

#### Scenario: 템플릿

- **WHEN** 템플릿 `tmpl`에 `POST /vms/tmpl/snapshots`와 `POST /vms/tmpl/snapshots/s1/revert`를 부른다
- **THEN** 둘 다 409 `vm_is_template`이다

#### Scenario: 복제하는 VM

- **GIVEN** VM `db`에 다른 노드로 가는 복제가 있다
- **WHEN** `POST /vms/db/snapshots`를 부른다
- **THEN** 409 `snapshot_unsupported`이고 오류에 "is replicated to other nodes"가 있다

### Requirement: 공유 디스크가 있는 VM은 찍지 않는다

API는 여러 VM이 함께 쓰는 공유 디스크가 하나라도 붙은 VM의 스냅샷 만들기를 409 `shared_disk`로 거절해야 한다(SHALL).

#### Scenario: 두 VM이 쓰는 공유 디스크

- **GIVEN** 공유 볼륨 `quorum`이 VM `node-a`와 `node-b`에 붙어 있다
- **WHEN** `POST /vms/node-a/snapshots`를 부른다
- **THEN** 409 `shared_disk`다

### Requirement: 디스크는 모두 같은 방식의 스냅샷을 담을 수 있어야 한다

API는 VM의 디스크가 모두 qcow2(디렉터리·NFS·CephFS·공유 LVM)이거나 모두 같은 종류의 블록 풀(LVM-thin, ZFS, RBD)의 raw일 때만 만들기를
받고, 아니면 409 `snapshot_unsupported`로 거절해야 한다(SHALL).

#### Scenario: CephFS에 다른 풀의 디스크를 더한다

- **GIVEN** VM의 첫 디스크가 CephFS 풀의 qcow2이고 모든 디스크가 준비됐다
- **WHEN** 둘째 디스크가 NFS 풀의 qcow2일 때 VM 스냅샷을 요청한다
- **THEN** 두 디스크가 같은 내부 스냅샷 방식을 쓰므로 방식 검사를 통과한다
- **AND** 둘째가 RBD의 raw이면 방식이 달라서, CephFS의 raw이면 해당 형식을 찍을 수 없어서 각각 409 `snapshot_unsupported`다

#### Scenario: 디렉터리 풀의 raw 디스크

- **GIVEN** VM `web`의 디스크가 디렉터리 풀의 qcow2 `root`와 raw `data`다
- **WHEN** 스냅샷 만들기를 부른다
- **THEN** 409 `snapshot_unsupported`다

#### Scenario: 방식이 섞인 디스크

- **GIVEN** VM의 디스크가 qcow2와 LVM-thin이거나, ZFS와 LVM-thin이거나, RBD와 ZFS다
- **WHEN** 스냅샷 만들기를 부른다
- **THEN** 409 `snapshot_unsupported`이고 오류에 "different snapshot methods"가 있다

#### Scenario: 공유 LVM의 raw 디스크

- **GIVEN** VM `web`의 디스크가 공유 LVM 풀 `san`의 raw 볼륨이다
- **WHEN** `memory`를 주지 않거나 `true`로 만들기를 부른다
- **THEN** 409 `snapshot_unsupported`이고 오류에 "raw disks in storage pool \"san\" have no snapshots"와 qcow2로 복사하는 방법이 있다

#### Scenario: 아직 찍을 수 없는 디스크

- **WHEN** 디스크 볼륨이 아직 만들어지는 중인 VM과, 공유 LVM qcow2 디스크를 쓰는데 기능 `lvm-shared-qcow2`를 모르는 노드가 클러스터에
  있는 VM에 만들기를 부른다
- **THEN** 차례로 409 `volume_not_ready`, 409 `cluster_upgrading`이다

#### Scenario: 루트 볼륨의 스냅샷을 지원하지 않는다

- **WHEN** 디렉터리 풀의 일반 컨테이너에 디스크 스냅샷을 요청한다
- **THEN** 409 `snapshot_unsupported`이고 LVM-thin 또는 ZFS 풀을 안내한다

### Requirement: 메모리는 실행 중이고 담을 수 있는 VM에서만 기본으로 담는다

API는 `memory`를 주지 않으면 컨테이너·GPU VM·기밀 VM을 제외하고 USB 참조와 상태가 모두 비어 있는 VM이 실행 중이고 qcow2 디스크가 있으며 켤 때의 하드웨어 그대로일 때만 메모리를
담고, 그렇지 않으면 디스크만(디스크가 없으면 설정만) 담아야 한다(SHALL).

#### Scenario: 실행 중인 VM

- **GIVEN** qcow2 디스크가 있는 VM `web`이 실행 중이다
- **WHEN** `memory` 없이, 그리고 `"memory": false`로 만들기를 부른다
- **THEN** 앞의 스냅샷은 `memory: true`, 뒤의 것은 `memory: false`다

#### Scenario: 실행 중에 하드웨어를 바꾼 VM

- **GIVEN** VM `web`의 하드웨어를 실행 중에 바꿨고 아직 다시 켜지 않았다
- **WHEN** `memory` 없이 만들기를 부른다
- **THEN** 202이고 `memory`는 `false`다
- **AND** VM을 다시 켠 뒤에는 `memory: true`로 담는다

#### Scenario: 디스크가 없는 VM

- **GIVEN** 실행 중인 VM `bare`에 디스크가 없다
- **WHEN** `memory` 없이 만들기를 부른다
- **THEN** 202이고 설정만 담는다(`memory: false`)

#### Scenario: USB 장치를 떼는 중에 메모리 선택을 생략한다

- **GIVEN** 실행 중인 VM의 qcow2 디스크를 찍을 수 있고 `spec.usb`는 비었지만 `status.usb`에 항목이 남았다
- **WHEN** `memory` 없이 만들기를 부른다
- **THEN** 202로 디스크만 담는다(`memory=false`)

### Requirement: 담을 수 없는 메모리를 요구하면 거절한다

API는 `memory: true`인데 메모리를 담거나 그대로 되살릴 수 없는 VM이면 디스크만 찍지 않고 까닭을 나타내는 오류로 거절해야
한다(SHALL).

#### Scenario: 공유 폴더가 붙은 VM의 메모리

- **WHEN** 공유 폴더가 설정되었거나 실행 중 사용 중인 VM의 메모리를 포함하도록 스냅샷을 요청한다
- **THEN** `share_state_not_savable`로 거절한다. 예약 촬영은 메모리를 제외한다

#### Scenario: USB 참조나 제거 대기 상태가 있다

- **WHEN** 다른 저장 제약이 없는 VM에 USB 참조가 있거나 마지막 참조를 뺀 뒤 `status.usb`만 남았을 때 `memory=true`로 요청한다
- **THEN** 두 경우 모두 409 `usb_state_not_savable`이다

#### Scenario: 꺼진 VM과 디스크 없는 VM

- **WHEN** 꺼진 VM, 그리고 디스크가 없는 실행 중 VM에 `"memory": true`로 만들기를 부른다
- **THEN** 둘 다 400이다

#### Scenario: 블록 풀 디스크

- **GIVEN** 실행 중인 VM의 디스크가 LVM-thin, ZFS, RBD 가운데 하나다
- **WHEN** `"memory": true`로 만들기를 부른다
- **THEN** 409 `snapshot_unsupported`다
- **AND** `memory`를 주지 않으면 202로 디스크만 담는다

#### Scenario: GPU VM과 기밀 VM

- **WHEN** 실행 중인 GPU VM과 기밀 VM에 `"memory": true`로 만들기를 부른다
- **THEN** 각각 409 `gpu_state_not_savable`, 409 `confidential_state_not_savable`이다
- **AND** `memory`를 주지 않으면 202로 디스크만 담는다

#### Scenario: 켤 때와 하드웨어가 다른 VM

- **GIVEN** VM `web`의 하드웨어를 실행 중에 바꿨거나, 핫플러그 배치로 도는데 `hotplug` 기능을 모르는 노드가 클러스터에 있다
- **WHEN** `"memory": true`로 만들기를 부른다
- **THEN** 409 `snapshot_unsupported`다

#### Scenario: 컨테이너의 메모리를 명시한다

- **WHEN** `POST /vms/ct/snapshots`로 일반 격리 컨테이너에 `memory: true`를 요청한다
- **THEN** 디스크의 지원 여부를 보기 전에 409 `container_unsupported`다

### Requirement: 미리 보기는 아무것도 만들지 않는다

API는 `POST /vms/{key}/snapshots?dry_run=true`에 만들기와 같은 이름 형식·설명 길이·VM 상태·디스크·메모리·남은 공간 검사를 하고, 통과하면
메모리를 담는지와 볼륨 그룹에서 더 잡을 공간을 200으로 돌려주며 스냅샷과 Task를 만들지 않아야 한다(SHALL).

#### Scenario: 공유 LVM qcow2 디스크

- **GIVEN** 실행 중인 VM `web`의 디스크가 공유 LVM 풀 `san`의 qcow2 볼륨 `s0`이다
- **WHEN** `POST /vms/web/snapshots?dry_run=true`에 `{"name":"a"}`를 보낸다
- **THEN** 200이고 `memory`는 `true`, `disks`에 `s0`의 `lv_bytes`와 `grow_bytes`가 있으며 `reserve_bytes`는 `grow_bytes`의 합이다
- **AND** 스냅샷도 Task도 늘지 않고 감사 기록도 남지 않는다

### Requirement: 공유 LVM qcow2는 찍기 전에 LV 자리를 먼저 잡는다 (실기 미확인)

노드는 공유 LVM의 qcow2 디스크를 담는 스냅샷이면 찍기 전에 LV를 필요한 크기까지 늘려야 하고, API는 풀을 준비한 노드들이 알린 볼륨
그룹의 남은 공간 가운데 가장 큰 값이 더 잡을 크기보다 작으면 Task를 만들기 전에 507 `insufficient_storage`로 거절해야 한다(SHALL).

#### Scenario: 자리를 잡고 찍기

- **GIVEN** 실행 중인 VM의 디스크가 공유 LVM qcow2 볼륨이고 볼륨 그룹에 공간이 있다
- **WHEN** 메모리를 담는 스냅샷을 찍고, 이어서 하나 더 찍는다
- **THEN** 찍기마다 LV를 먼저 늘린 뒤 하이퍼바이저의 qcow2 스냅샷으로 찍고, 볼륨의 `status.allocated_bytes`가 늘린 크기가 된다

#### Scenario: 남은 공간이 모자랄 때

- **GIVEN** 볼륨 그룹 `san`의 남은 공간이 더 잡을 크기보다 1바이트 적다
- **WHEN** 미리 보기와 만들기를 부른다
- **THEN** 둘 다 507 `insufficient_storage`이고 오류에 "more in volume group san"이 있으며 스냅샷은 생기지 않는다
- **AND** 같은 VM을 `"memory": false`로 찍으면 더 잡을 크기가 줄어 202다
- **AND** 볼륨 그룹의 크기를 알린 노드가 없으면 API는 막지 않고, Task가 LV를 늘리지 못하면 실패한다

### Requirement: 스냅샷 Task는 디스크를 쓸 노드에서 VM의 줄에 서서 돈다

API는 스냅샷 Task를 VM의 `spec.node`, `status.node`, 첫 디스크 볼륨의 노드(공유 풀이면 그 풀을 쓸 수 있는 노드) 순으로 정한
노드에 맡기고, 노드는 그 VM의 줄에 서는 Task(스냅샷·복제·백업·마이그레이션·핫플러그, 그 VM이 쓰는 볼륨의 크기 늘리기 등)를 차례로
하나씩 돌려야 한다(SHALL).

#### Scenario: 꺼진 VM을 다른 노드로 옮긴 뒤

- **GIVEN** 꺼진 VM `moved`의 `status.node`는 A이고 `spec.node`는 B다
- **WHEN** 스냅샷 만들기를 부른다
- **THEN** Task는 노드 B에 맡겨진다

#### Scenario: 배치된 적 없는 VM

- **GIVEN** VM `new`가 배치된 적이 없고 첫 디스크 볼륨은 노드 A에 있다
- **WHEN** 풀이 노드 로컬일 때와 공유 풀일 때 각각 만들기를 부른다
- **THEN** 앞의 Task는 A에, 뒤의 Task는 풀을 쓸 수 있는 요청받은 노드에 맡겨진다

#### Scenario: 줄에 서는 Task와 서지 않는 Task

- **GIVEN** VM `web`의 되돌리기 Task가 돌고 있다
- **WHEN** `web`이 쓰는 볼륨 `root`의 크기 늘리기를 부른다
- **THEN** 크기 늘리기 Task는 되돌리기가 끝날 때까지 `pending`이다
- **AND** 전원 Task는 줄에 서지 않으므로, 만들기 Task가 도는 동안 온 `vm-force-stop`은 기다리지 않고 돈다

### Requirement: 블록 디스크를 쓰는 실행 중 VM은 잠깐 멈추고 찍는다

노드는 LVM-thin·ZFS·RBD 디스크를 쓰는 실행 중 VM을 찍을 때 VM을 멈추고 모든 디스크를 찍은 뒤 성공하든 실패하든 다시 돌려야
한다(SHALL).

#### Scenario: 파일 시스템 일관성

- **WHEN** 게스트 동결이 가능한 실행 중 VM의 LVM 스냅샷을 찍는다
- **THEN** `freeze`, `pause`, `resume`, `thaw` 순으로 처리하고 일반 동결 성공 시 `status.consistency`는 `file-system`이다

#### Scenario: 멈추고 찍고 잇기

- **GIVEN** 실행 중인 VM `web`의 디스크 둘이 같은 ZFS 풀에 있다
- **WHEN** 스냅샷을 찍는다
- **THEN** 찍는 동안 VM은 멈춰 있고 두 디스크를 한 번에 찍은 뒤 VM이 다시 돈다

#### Scenario: 이미 멈춰 있거나 답하지 않는 VM

- **GIVEN** VM이 입출력 오류로 QEMU가 스스로 멈춘 상태이거나, QMP가 답하지 않는다
- **WHEN** 스냅샷을 찍는다
- **THEN** 앞의 VM은 멈추지도 다시 돌리지도 않고 디스크만 찍고, 뒤의 VM은 디스크를 건드리기 전에 Task가 실패한다

#### Scenario: 다시 돌리지 못할 때

- **WHEN** 디스크는 모두 찍었는데 VM을 다시 돌리지 못한다
- **THEN** Task는 실패하고 오류에 "snapshot taken; resuming the VM failed"가 있으며 스냅샷은 `ready`로 남는다

#### Scenario: 멈춘 시간의 한도

- **WHEN** VM을 멈춘 뒤 디스크 찍기가 120초를 넘긴다
- **THEN** VM을 다시 돌리고 Task는 실패한다
- **AND** 다시 돌리기가 일시 오류로 실패하면 1초 간격으로 모두 세 번까지 해 보고, 멈춘 채 orbivisord가 죽었으면 VM에 다시 붙을 때 이어서
  돌린다

### Requirement: 디스크 스냅샷은 동결 결과를 일관성으로 기록한다

노드는 실행 중인 VM에서 메모리를 제외하고 디스크를 하나 이상 찍을 때 일반 격리 컨테이너이거나 게스트 에이전트의 `freeze_fs`가 켜져 있으면 파일 시스템을 얼리고, 얼리지
못하면 Task를 실패시키지 않고 경고를 남기며 동결 결과를 `status.consistency`에 기록해야 한다(SHALL).

#### Scenario: 얼리기와 얼리지 못할 때

- **GIVEN** 실행 중인 VM의 `guest_agent.freeze_fs`가 켜져 있다
- **WHEN** `"memory": false`로 찍고, 에이전트가 "fsfreeze is busy"로 답하게 한 뒤 다시 찍는다
- **THEN** 둘 다 성공하고 뒤의 Task에는 "guest agent did not freeze file systems (fsfreeze is busy); the snapshot is
  crash-consistent" 경고가 남는다
- **AND** `freeze_fs`를 끈 VM은 얼리지 않는다

#### Scenario: 블록 디스크의 VM

- **GIVEN** `freeze_fs`를 켠 실행 중 VM의 디스크가 LVM-thin이다
- **WHEN** 스냅샷을 찍는다
- **THEN** 멈추기 전에 얼리고 재개한 뒤 녹이며 디스크 찍기에 실패해도 재개와 해제를 시도한다
- **AND** 사전 훅 실패로 동결하지 못하면 찍기를 계속하고 성공 시 `status.consistency`는 `crash`이며 Task에 경고가 남는다

#### Scenario: 실행 중인 컨테이너를 찍는다

- **WHEN** LVM-thin 풀의 일반 컨테이너를 찍고 다시 찍을 때는 저장소가 실패한다
- **THEN** 두 번 모두 게스트 에이전트 없이 `freeze`, `pause`, `resume`, `thaw` 순으로 처리하고 첫 스냅샷은 `file-system`이다
- **AND** 같은 풀의 강한 격리 컨테이너는 노드가 파일 시스템을 얼리지 않고 성공하면 `crash`를 기록한다

#### Scenario: 스냅샷 일관성 표시

- **WHEN** 실행 중인 VM의 디스크만 찍고 동결 전 훅까지 성공한다
- **THEN** `status.consistency`는 `app`이고, 훅 없이 동결하면 `file-system`, 동결을 끄면 `crash`다
- **AND** 메모리까지 담은 스냅샷에는 이 값을 기록하지 않는다

#### Scenario: 동결 전 훅이 성공하고 해동 후 훅만 실패한다

- **WHEN** 디스크 스냅샷에서 사전 훅과 동결이 성공한 뒤 `post-thaw` 훅이 실패한다
- **THEN** `status.consistency=app`을 유지하고 실패한 훅 이름을 작업 경고로 남긴다

### Requirement: 실패한 만들기는 흔적을 지우고 끝났는지 모르는 것은 남긴다

노드는 만들기가 실패하면 스냅샷 리소스와 자기가 만든 디스크 태그를 지우되, 찍는 명령이 시간을 넘겨 아직 돌고 있을 수 있으면 끝을
알 수 없는 디스크의 태그는 두고 그 태그를 오류에 알려야 한다(SHALL).

#### Scenario: 확실한 실패

- **WHEN** 두 번째 디스크의 태그를 만들지 못한다
- **THEN** Task는 실패하고 첫 디스크의 태그와 스냅샷이 없어지며 VM의 현재 위치는 그대로다

#### Scenario: 시간 초과

- **WHEN** 하이퍼바이저의 스냅샷 작업이 제한 시간(540초) 안에 끝나지 않는다
- **THEN** Task는 실패하고 오류에 태그가 디스크에 남았다는 말과 그 id가 있으며, 스냅샷은 없어져 같은 이름으로 다시 찍을 수 있다

#### Scenario: 메모리를 담는 동안 강제 정지

- **GIVEN** 메모리 스냅샷을 찍는 중이다
- **WHEN** VM을 강제 정지한다
- **THEN** 강제 정지는 받아들여지고, 만들기는 실패하며 태그와 스냅샷이 없어지고 VM은 `stopped`다

### Requirement: 주인 없는 스냅샷과 블록 태그는 뒤에서 치운다

노드와 리더는 끝나지 않은 만들기 Task가 없는 `pending` 스냅샷과, 블록 디스크에 남은 UUID 꼴 태그 가운데 스냅샷 리소스도 끝나지 않은
백업도 없는 것을 치워야 한다(SHALL).

#### Scenario: 데몬이 다시 시작한 뒤

- **GIVEN** 만들기 Task가 없거나 이미 끝난 `pending` 스냅샷과 그 디스크 태그가 남았다
- **WHEN** 그 VM을 맡는 노드의 orbivisord가 다시 시작한다
- **THEN** 스냅샷과 태그가 없어진다
- **AND** 다른 노드가 맡는 VM의 것은 건드리지 않는다

#### Scenario: 찍다가 중단된 만들기

- **GIVEN** 스냅샷을 찍는 중에 orbivisord가 죽어 만들기 Task가 `running`으로 남았다
- **WHEN** orbivisord가 다시 시작한다
- **THEN** Task는 "interrupted: orbivisord restarted while the task was running"으로 실패하고 스냅샷 리소스가 없어진다
- **AND** 블록 디스크의 태그는 60초 뒤부터 지우고, qcow2 디스크의 태그는 지우지 않고 남긴다
- **AND** Task가 전체 제한 시간(600초)을 넘겨 "timed out after 600s"로 실패했을 때도 같다

#### Scenario: 리더의 정리

- **GIVEN** 끝나지 않은 만들기 Task가 없는 `pending` 스냅샷이 있다
- **WHEN** 리더가 처음 본 뒤 30초가 지난다
- **THEN** 리더가 스냅샷 리소스를 지운다

#### Scenario: 남은 블록 태그

- **GIVEN** ZFS 볼륨에 스냅샷 리소스가 없는 UUID 꼴 태그가 남았고, 같은 볼륨에 Orbivisor 밖에서 만든 `autosnap_hourly`가 있다
- **WHEN** orbivisord가 시작할 때와 그 뒤 30분마다 도는 정리가 돈다
- **THEN** UUID 꼴 태그만 없어진다
- **AND** 공유 풀(RBD)에서는 풀을 쓸 수 있는 온라인 노드 하나가 만든 지 30분이 지난 태그만 지운다

#### Scenario: 시간 초과로 남은 태그를 다시 지우기

- **GIVEN** 블록 디스크의 찍기 명령이 시간을 넘겨 만들기가 실패하고 태그가 남았다
- **WHEN** 60초가 지난다
- **THEN** 그 Task를 돌린 노드가 태그의 나이를 보지 않고 지우며, 지우지 못하면 60초 간격으로 모두 10번까지 해 본다

#### Scenario: 복제가 임시 스냅샷을 관리한다

- **WHEN** 끝나지 않은 복제 작업이 `left_snapshot`으로 해당 `pending` 스냅샷을 가리킨다
- **THEN** 주인이 없는 스냅샷으로 간주해 지우지 않는다. 복제 종료 뒤의 정리는 `templates-clones`의 규칙을 따른다

### Requirement: 되돌리기는 준비된 스냅샷과 쓸 수 있는 볼륨이 있어야 받는다

API는 `POST /vms/{key}/snapshots/{name}/revert`에서 스냅샷이 `ready`이고 그 설정의 볼륨이 모두 있고 준비됐으며 다른 VM이 쓰지
않고, 되돌릴 설정이 VM 수정과 같은 값 검증을 지나고 확장된 허용 주소·다시 붙일 자원·추가할 제한 CPU 플래그·전용 CPU와 메모리 설정에 필요한 권한이 있을 때만 `snapshot-revert` Task를 202로
돌려주어야 한다(SHALL).

#### Scenario: 스냅샷에만 남은 자원과 CPU 설정

- **GIVEN** VM의 스냅샷 권한은 있지만 네트워크를 붙이거나 `+vmx`를 더하거나 전용 CPU로 바꿀 권한이 없다
- **WHEN** 세 설정 중 하나를 되살리는 스냅샷으로 각각 되돌린다
- **THEN** VM을 볼 수 있는 사용자에게 제한 플래그는 403 `cpu_flag_restricted`, 전용 CPU는 403 `forbidden`으로 거절한다
- **AND** 네트워크는 대상 가시성에 따라 403 또는 404로 거절하며 어느 경우에도 되돌리기 Task가 생기지 않는다

#### Scenario: 추가 권한이 필요한 설정을 되살리지 않는다

- **GIVEN** 스냅샷을 만든 뒤 VM 설정이 그대로이고 나머지 검사도 통과한다
- **WHEN** 스냅샷 권한이 있는 사용자가 되돌리기를 청한다
- **THEN** 202로 Task를 받는다

#### Scenario: 만드는 중인 스냅샷

- **WHEN** `pending` 스냅샷으로 되돌리거나 그것을 지운다
- **THEN** 둘 다 409 `snapshot_not_ready`다

#### Scenario: 볼륨의 상태

- **GIVEN** 스냅샷 `s1`이 볼륨 `root`를 담았고 그 뒤 `root`를 `web`에서 뗐다
- **WHEN** `root`가 다른 VM에 붙어 있을 때, 만드는 중일 때, 지워졌을 때 각각 되돌리기를 부른다
- **THEN** 차례로 409 `volume_in_use`, 409 `volume_not_ready`, 400이다

#### Scenario: 지금 쓸 수 없는 설정

- **GIVEN** 스냅샷 `s1`의 설정에 네트워크 `lan`의 NIC가 있다
- **WHEN** `lan`이 지워진 뒤, 또는 그 NIC의 MAC을 다른 VM이 쓰는 동안 되돌리기를 부른다
- **THEN** 앞은 400, 뒤는 409 `mac_in_use`이고 Task가 생기지 않아 VM은 꺼지지 않는다

### Requirement: ZFS 디스크는 가장 최근 스냅샷으로만 되돌린다

API는 스냅샷의 ZFS 볼륨을 담은 더 나중 VM 스냅샷이 있으면 409 `snapshot_unsupported`로 거절하고, 노드는 디스크에 더 최근
스냅샷(볼륨 스냅샷, 밖에서 만든 것 포함)이 있으면 VM을 끄기 전에 Task를 실패시켜야 한다(SHALL).

#### Scenario: 더 나중의 VM 스냅샷

- **GIVEN** ZFS 디스크를 쓰는 VM에 먼저 찍은 `s1`과 나중에 찍은 `s2`가 있다
- **WHEN** `s1`과 `s2`로 각각 되돌리기를 부른다
- **THEN** `s1`은 409 `snapshot_unsupported`이고 `s2`는 202다
- **AND** `s2`가 `s1`의 볼륨을 담지 않았으면 `s1`도 202다

#### Scenario: 디스크에만 있는 더 최근 스냅샷

- **GIVEN** API가 본 가장 최근 VM 스냅샷은 `b`인데 디스크에는 그 뒤에 찍은 볼륨 스냅샷(`vs-…`)이나 밖에서 만든 스냅샷이 더 있다
- **WHEN** `b`로 되돌린다
- **THEN** 요청은 202이고 Task는 "has a more recent snapshot"과 그 이름(VM 스냅샷이면 사용자 이름, 그 밖이면 디스크의 태그)을 담은
  오류로 실패한다
- **AND** VM은 꺼지지 않고 설정과 디스크도 그대로다

#### Scenario: 다른 백엔드

- **GIVEN** LVM-thin 디스크나 RBD 디스크를 쓰는 VM에 스냅샷이 둘 있다
- **WHEN** 먼저 찍은 것으로 되돌린다
- **THEN** 202이고 나중 스냅샷이 남은 채로 되돌아간다

### Requirement: 메모리 스냅샷은 찍을 때와 같은 장치에서만 되돌린다

API는 메모리 스냅샷의 게스트 에이전트 채널이 지금 HA 설정으로 되돌릴 때의 것과 다르거나 스냅샷에 적힌 하드웨어의 vTPM·보안 부팅이
스냅샷의 VM 설정과 다르면 409 `snapshot_mismatch`로, 스냅샷 때나 지금 VM에 GPU나 기밀 설정이 있으면 각각 409
`gpu_state_not_savable`·`confidential_state_not_savable`로 되돌리기를 거절해야 한다(SHALL).

#### Scenario: 게스트 감시가 다를 때

- **GIVEN** `guest_agent`가 없는 VM의 메모리 스냅샷을 찍을 때는 HA 게스트 감시가 켜져 있었고 지금은 꺼져 있다
- **WHEN** 되돌리기를 부른다
- **THEN** 409 `snapshot_mismatch`이고 오류에 "set guest_watch to match the snapshot (on) before reverting"이 있다
- **AND** 같은 상태에서 메모리 없는 스냅샷은 202로 되돌린다
- **AND** 스냅샷의 설정에 `guest_agent`가 있으면 채널이 늘 있으므로 게스트 감시가 달라도 이 까닭으로는 거절하지 않는다

#### Scenario: 적힌 하드웨어와 설정이 다를 때

- **GIVEN** 메모리 스냅샷에 적힌 하드웨어의 vTPM이 그 스냅샷의 VM 설정과 다르다
- **WHEN** 되돌리기를 부른다
- **THEN** 409 `snapshot_mismatch`이고 오류에 "differs from the snapshot's VM spec"이 있다
- **AND** 지금 VM의 vTPM·보안 부팅은 이 검사에서 견주지 않는다

#### Scenario: 메모리를 담은 뒤 GPU를 붙였을 때

- **GIVEN** 메모리 스냅샷을 찍은 뒤 VM에 GPU를 붙였다
- **WHEN** 그 스냅샷으로 되돌리기를 부른다
- **THEN** 409 `gpu_state_not_savable`이다

### Requirement: 되돌리기는 VM을 끄기 전에 되돌릴 수 있는지 다시 본다

노드는 되돌리기 Task에서 VM을 끄기 전에 볼륨이 이 노드에서 보이는지, 그사이 다른 VM이 붙이지 않았는지, TPM 사본이 이 노드에 있는지
확인하고, 하나라도 아니면 VM을 켜 둔 채 실패해야 한다(SHALL).

#### Scenario: 패치 중의 충돌과 되돌린 뒤의 상태

- **WHEN** 게스트 패치 작업이 VM을 사용 중이다
- **THEN** 충돌하는 스냅샷 작업은 시작하지 않는다
- **AND** 스냅샷을 되돌릴 때는 현재 공유 폴더 구성을 유지하고 이전 OS 패치 확인 결과를 지운다

#### Scenario: 그사이 다른 VM이 붙인 볼륨

- **GIVEN** 되돌리기 Task가 기다리는 동안 다른 VM이 스냅샷의 볼륨을 붙였다
- **WHEN** Task가 돈다
- **THEN** Task는 실패하고 VM은 같은 프로세스로 계속 돌며 설정도 그대로다

#### Scenario: TPM 사본이 다른 노드에 있을 때

- **GIVEN** 스냅샷 `a`(메모리를 담았든 아니든)의 TPM 사본이 노드 `n`에 있고 VM은 다른 노드에 있다
- **WHEN** `a`로 되돌린다
- **THEN** 디스크와 전원을 건드리기 전에 "the TPM copy of snapshot \"a\" is on node \"n\"" 오류로 실패한다

### Requirement: 되돌리기는 디스크·펌웨어·설정을 스냅샷 때로 돌리고 배치와 정책은 지금 것을 지킨다

노드는 되돌리기에서 VM을 강제로 끄고 디스크 내용과 크기, VM 설정, 그리고 이 노드에 사본이 있는 UEFI 변수와 TPM 상태를 스냅샷의 것으로
바꾸되 노드·HA·배치·폴더·예약 스냅샷·암호화 설정과 `container`는 지금 것을 두어야 한다(SHALL).

#### Scenario: 꺼진 VM의 디스크 스냅샷

- **GIVEN** 스냅샷 `s1`을 찍은 뒤 디스크 내용과 크기, UEFI 변수, 메모리 크기가 바뀌었다
- **WHEN** `s1`로 되돌린다
- **THEN** 넷 다 `s1` 때의 값이고 볼륨의 `size_bytes`도 그때 크기이며, VM은 꺼진 채 현재 위치가 `s1`이다
- **AND** 디스크의 증분 백업 비트맵은 되돌리기 전에 지워져 다음 백업은 전체다

#### Scenario: 다른 노드에서 찍은 스냅샷의 UEFI 변수

- **GIVEN** 공유 풀의 디스크를 쓰고 vTPM이 없는 UEFI VM을 노드 A에서 찍은 뒤 노드 B로 옮겼다
- **WHEN** B에서 그 스냅샷으로 되돌린다
- **THEN** 디스크와 설정은 스냅샷 때로 돌아가고 UEFI 변수는 지금 것을 둔 채 Task가 성공한다
- **AND** 변수를 되돌리지 않았다는 경고는 Task가 아니라 orbivisord 로그에만 남는다

#### Scenario: 지금 것을 지키는 설정

- **GIVEN** 스냅샷 뒤에 HA를 켜고, 노드에 고정하고, 폴더를 옮기고, 예약 스냅샷을 켰다
- **WHEN** 되돌린다
- **THEN** 넷 다 되돌리기 전의 지금 값이고, 암호화 설정도 지금 것이다

#### Scenario: 되돌리는 중에 켜려 할 때

- **GIVEN** 디스크 둘을 쓰는 VM의 되돌리기가 첫 디스크를 되돌렸다
- **WHEN** 그사이 VM의 `power`가 `running`으로 바뀐다
- **THEN** Task는 둘째 디스크를 되돌리지 않고 실패한다

#### Scenario: 스냅샷 뒤에 중첩을 껐다

- **WHEN** 지금 `nesting=false`인 컨테이너를 `nesting=true`였던 스냅샷으로 되돌린다
- **THEN** 성공한 뒤에도 `nesting=false`이고 격리 방식도 현재 값을 유지한다

### Requirement: 메모리 스냅샷으로 되돌리면 그 순간부터 이어서 돈다

노드는 메모리 스냅샷으로 되돌린 VM을 찍을 때의 하드웨어로 켜고 저장한 메모리에서 이어 돌리되, 되돌리기 Task보다 뒤에 만들어진
그 VM의 전원 Task나 되돌리기 Task가 있으면 켜지 않아야 한다(SHALL).

#### Scenario: 이어서 돌기

- **GIVEN** 실행 중이던 VM의 메모리 스냅샷 `mem`이 있다
- **WHEN** `mem`으로 되돌린다
- **THEN** VM은 꺼졌다가 `mem`의 메모리를 불러와 `running`이 되고 현재 위치가 `mem`이다

#### Scenario: 되돌리는 중에 온 정지

- **GIVEN** API의 409 `vm_busy` 검사와 겹쳐 지나간 정지 요청의 Task가 되돌리기 Task보다 뒤에 만들어졌다
- **WHEN** 디스크를 다 되돌린다
- **THEN** VM을 켜지 않고 Task는 "superseded"가 든 오류로 끝나며 디스크와 현재 위치는 스냅샷 때의 것이다

#### Scenario: 다른 아키텍처의 노드

- **GIVEN** 배치되지 않은 VM의 메모리 스냅샷을 아키텍처가 다른 노드에서 되돌리게 됐다
- **WHEN** Task가 돈다
- **THEN** "machine type"이 든 오류로 실패하고 VM의 노드와 전원은 바뀌지 않는다

#### Scenario: 메모리를 불러오지 못할 때

- **WHEN** 디스크를 되돌린 뒤 하이퍼바이저가 저장한 메모리를 불러오지 못한다
- **THEN** 처음부터 부팅하지 않고 VM은 꺼져 `failed`가 되며 오류가 "failed to restore snapshot"으로 시작한다
- **AND** 디스크와 현재 위치는 스냅샷 때의 것이다

### Requirement: 지우기는 디스크의 태그를 지우고 나무를 잇는다

노드는 `DELETE /vms/{key}/snapshots/{name}`의 `snapshot-delete` Task에서 디스크 태그와 펌웨어 사본을 지운 뒤 자식의 부모를 지운
스냅샷의 부모로 바꾸고, 지운 것이 현재 위치면 현재 위치도 부모로 옮겨야 한다(SHALL).

#### Scenario: 가운데와 현재 위치 지우기

- **GIVEN** `a` → `b` → `c`가 있고 현재 위치는 `c`다
- **WHEN** `b`를 지우고 이어서 `c`를 지운다
- **THEN** 첫 지우기 뒤 `c`의 부모는 `a`이고, 둘째 지우기 뒤 현재 위치는 `a`다

#### Scenario: 꺼진 VM의 공유 LVM 스냅샷을 직접 지운다

- **GIVEN** 모든 노드가 `volume-reclaim`을 알고 꺼진 VM의 공유 LVM qcow2 디스크에 자동으로 돌려줄 몫이 있다
- **WHEN** 사용자가 스냅샷을 지우고 뒤따른 공간 회수가 실패한다
- **THEN** 삭제는 `succeeded`로 남고 별도 `volume-reclaim`에 오류가 남는다
- **AND** 보관 개수에 맞춘 자동 정리(`snapshot-delete`의 `scheduled=true`)는 회수를 요청하지 않는다

#### Scenario: 디스크에서 지우지 못할 때

- **WHEN** 디스크의 태그를 지우는 명령이 실패하거나, 볼륨이 다른 노드에 있어 이 노드에서 보이지 않는다
- **THEN** Task는 실패하고 스냅샷과 부모·자식 관계는 그대로여서 다시 지울 수 있다

#### Scenario: 실행 중인 VM

- **GIVEN** 실행 중인 VM이 스냅샷 `s1`을 찍은 뒤 디스크 `data`를 뗐다
- **WHEN** `s1`을 지운다
- **THEN** VM을 끄지 않고 붙어 있는 디스크와 `data`에서 `s1`의 태그를 지운다

#### Scenario: 다른 노드에 있는 TPM 사본

- **GIVEN** 스냅샷의 TPM 사본이 Task가 도는 노드가 아닌 노드 `n`에 있다
- **WHEN** 스냅샷을 지운다
- **THEN** `n`의 사본도 지우고, `n`이 온라인인데 지우지 못하면 Task는 실패하고 스냅샷이 남는다
- **AND** `n`이 오프라인이면 사본만 남고 지우기는 성공한다

### Requirement: 찍거나 되돌리는 중인 VM은 켜고 끄거나 고치지 못한다

API는 만들기나 되돌리기 Task가 끝나지 않은 VM의 시작·정지·재시작과 설정 변경을 409 `vm_busy`로 막고, 강제 정지는 되돌리기가 끝나지
않았을 때만 막아야 한다(SHALL).

#### Scenario: 되돌리는 중

- **GIVEN** VM `web`의 되돌리기 Task가 끝나지 않았다
- **WHEN** 시작·정지·강제 정지와 `PUT /vms/web`을 부른다
- **THEN** 모두 409 `vm_busy`다

#### Scenario: 찍는 중의 강제 정지

- **GIVEN** VM `web`의 만들기 Task가 끝나지 않았다
- **WHEN** 정지와 강제 정지를 부른다
- **THEN** 정지는 409 `vm_busy`이고 강제 정지는 받아들인다

### Requirement: 스냅샷이 남은 VM은 지우지 못한다

API는 꺼진 VM이라도 스냅샷이 하나라도 있으면 그 VM의 지우기를 409 `vm_has_snapshots`로 거절해야 한다(SHALL).

#### Scenario: 스냅샷을 지운 뒤

- **GIVEN** 꺼진 VM `web`에 스냅샷 `s1`이 있다
- **WHEN** `DELETE /vms/web`을 부르고, `s1`을 지운 뒤 다시 부른다
- **THEN** 처음은 409 `vm_has_snapshots`이고 다음은 204다

### Requirement: 리더는 예약대로 찍고 보관 개수만 남긴다

리더는 VM의 `snapshot_schedule`이 정한 주기(`hourly`·`daily`·`weekly`)마다 `auto-YYYYMMDD-HHMM`(UTC) 이름으로 스냅샷을 찍고, 준비된
예약 스냅샷이 `keep`(1~100)보다 많으면 가장 오래된 것부터 하나씩 지워야 한다(SHALL).

#### Scenario: 삭제 시각을 기록한 스냅샷

- **WHEN** 준비된 스냅샷의 `orbivisor.io/delete-after` 라벨에 적힌 시각이 현재 이하이다
- **THEN** 리더는 진행 중인 스냅샷 삭제가 없는 VM마다 한 건씩 삭제를 시도한다. 같은 항목은 3,600초를 기다려 재시도한다. 시각이 없거나 읽히지 않으면 이 방식으로 지우지 않는다

#### Scenario: 찍고 정리하기

- **GIVEN** `{"every":"hourly","keep":2}`인 VM에 사용자가 찍은 스냅샷이 하나 있다
- **WHEN** 여러 주기가 지난다
- **THEN** 예약 스냅샷은 정리하는 잠깐을 빼면 가장 최근 둘만 남고 사용자가 찍은 것은 남는다

#### Scenario: 처음과 이름 겹침

- **GIVEN** 예약을 막 켜서 예약 스냅샷이 없는 VM에 사용자가 만든 `auto-20261224-0900`이 있고 지금이 그 분이다
- **WHEN** 리더가 다음 회차(기본 60초마다)에 본다
- **THEN** 한 주기를 기다리지 않고 `auto-20261224-0900-2`를 찍는다

#### Scenario: 메모리를 담는 예약

- **GIVEN** 예약의 `memory`가 `true`다
- **WHEN** VM이 꺼져 있거나, 디스크가 블록 풀에 있거나, 하드웨어를 실행 중에 바꿨거나, 강한 격리 컨테이너일 때 예약이 돈다
- **THEN** 거절되지 않고 디스크만 담는다

#### Scenario: 예약에서 USB를 고려한다

- **GIVEN** 메모리 포함 예약이 있고 다른 조건은 메모리를 담을 수 있는 VM이다
- **WHEN** `spec.usb`에 장치가 있거나 `status.usb`에 `waiting` 항목만 남았다
- **THEN** 리더는 두 경우 모두 `memory=false`로 만들기를 계획한다

#### Scenario: 틀린 보관 개수

- **WHEN** `keep`을 0이나 101로 VM을 고친다
- **THEN** 400이고 오류에 "snapshot_schedule.keep must be between 1 and 100"이 있다

#### Scenario: 건너뛰는 때

- **GIVEN** VM의 스냅샷·복제 Task가 끝나지 않았거나, `pending` 스냅샷이 있거나, 다른 클러스터로 옮겨지는 중이거나, 클러스터가 상태
  백업에서 되살린 뒤의 복구 보류 중이다
- **WHEN** 예약의 주기가 지난다
- **THEN** 그 회차에는 찍지도 지우지도 않고 `schedule_error`도 남기지 않는다

#### Scenario: 예약을 정하고 끄기

- **WHEN** `PUT /vms/{key}`로 `snapshot_schedule`을 정하거나 없앤다
- **THEN** `vm.snapshot`이 아니라 `vm.config` 권한이 있어야 한다
- **AND** 예약을 꺼도 이미 찍은 예약 스냅샷과 마지막 `status.schedule_error`는 그대로 남는다

### Requirement: 예약 스냅샷의 실패는 VM에 남고 잦게 되풀이하지 않는다

리더와 노드는 예약 스냅샷이 4xx로 거절되거나 Task가 실패하면 까닭을 VM의 `status.schedule_error`에 코드와 함께 남기고, 리더는 4xx로 거절된
만들기와 실패한 지우기는 한 시간 뒤에, 실패한 만들기 Task는 다음 주기에 다시 해야 한다(SHALL).

#### Scenario: 거절과 Task 실패

- **GIVEN** 예약이 있는 VM 가운데 하나는 디스크가 raw이고, 하나는 스냅샷 작업이 "no space"로 실패한다
- **WHEN** 예약이 돈다
- **THEN** 앞의 VM에는 `snapshot_unsupported`가, 뒤의 VM에는 `task_failed`가 남는다
- **AND** 만들기가 성공하면 없어진다

#### Scenario: 맡을 노드가 꺼져 있을 때

- **GIVEN** VM의 스냅샷을 맡을 노드가 오프라인이다
- **WHEN** 예약이 돈다
- **THEN** 스냅샷을 요청하지 않고 `node_offline`이 남는다

#### Scenario: 지우기가 실패해도 찍기는 이어진다

- **GIVEN** 보관 개수를 넘은 예약 스냅샷의 지우기가 실패했다
- **WHEN** 한 시간이 지나기 전에 만들 주기가 온다
- **THEN** 지우기는 다시 하지 않고 새 스냅샷은 만든다
- **AND** 사용자가 직접 지운 예약 스냅샷의 실패는 `schedule_error`에 남지 않는다

### Requirement: CLI로 스냅샷을 다루고 예약을 정한다

CLI의 `vm snapshot`은 `vm snapshot create`·`vm snapshot revert`·`vm snapshot delete`의 Task가 끝날 때까지 기다리고,
`vm snapshot list`로 부모·자식의 나무와 현재 위치(`*`)를, `vm snapshot schedule`로 예약과 마지막 실패를 보이거나 예약을 바꿔야
한다(SHALL).

#### Scenario: 메모리 없이 찍기

- **WHEN** `orbivisorctl vm snapshot create web before --description "업데이트 전" --no-memory`를 실행한다
- **THEN** `memory: false`로 만들기를 부르고 Task가 끝난 뒤 끝난다
- **AND** `--no-memory`가 없으면 `memory`를 정하지 않아 서버의 기본을 따른다

#### Scenario: 나무 목록

- **GIVEN** `a` → `b`가 있고 현재 위치가 `b`이며 `c`는 만드는 중이다
- **WHEN** `orbivisorctl vm snapshot list web`을 실행한다
- **THEN** `b`는 `a` 아래 가지로 `*`와 함께 나오고, `c`의 만든 시각 자리는 `pending`이다

#### Scenario: 정하기와 보기

- **WHEN** `orbivisorctl vm snapshot schedule web --every daily --keep 7 --memory`를 실행한 뒤 옵션 없이 다시 실행한다
- **THEN** 둘째 출력에 `schedule: daily, keep 7, with memory`가 나오고, 마지막 실패가 있으면 `last error: <코드>: <까닭>`이 이어진다
- **AND** 예약을 바꿀 때 `vm_busy`면 1초마다 30번까지, `revision_mismatch`면 바로 세 번까지 다시 해 본다

#### Scenario: 맞지 않는 옵션

- **WHEN** `--every`만 주거나 `--off`를 `--every`와 함께 준다
- **THEN** 서버를 부르기 전에 사용법 오류로 끝난다

### Requirement: 되돌릴 때의 장치와 현재 폴더

스냅샷을 되돌릴 때 현재 USB 참조와 폴더를 유지하고 복원하려는 GPU를 그 폴더 기준으로 검사해야 한다(SHALL).

#### Scenario: GPU 사용을 허용하지 않는 폴더

- **WHEN** GPU 스냅샷을 만든 뒤 풀을 허용하지 않는 폴더로 옮겨 되돌린다
- **THEN** 403으로 거부한다

#### Scenario: 디스크만 복원

- **WHEN** 스냅샷 뒤에 VM의 USB 참조를 바꾸고 디스크만 되돌린다
- **THEN** 이전 참조를 다시 점유하지 않고 현재 목록을 유지한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 스냅샷은 그 VM을 볼 수 있는 사람에게만 보인다 | `crates/orbivisor-api/src/snapshots.rs::list_snapshots` `crates/orbivisor-api/src/snapshots.rs::list_vm_snapshots` `crates/orbivisor-api/src/snapshots.rs::get_snapshot` `crates/orbivisor-api/src/snapshots.rs::mask_snapshot` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/snapshots.rs::create_records_pending_snapshot_and_task` `crates/orbivisor-api/tests/cloud_init.rs::user_data_is_hidden_from_readers` | 시험 |
| 찍기·되돌리기·지우기에는 VM의 `vm.snapshot` 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::builtin_privileges` | `crates/orbivisor-api/tests/snapshots.rs::viewers_read_snapshots_and_operators_manage_them` | 시험 |
| 이름은 VM 안에서 하나뿐이다 | `crates/orbivisor-api/src/snapshots.rs::create_snapshot` `crates/orbivisor-cluster/src/exclusive.rs::values` | `crates/orbivisor-api/tests/snapshots.rs::create_records_pending_snapshot_and_task` `crates/orbivisor-api/tests/snapshots.rs::create_validates_request` | 시험 |
| 만들기는 만드는 중인 스냅샷을 먼저 남기고 Task로 한다 | `crates/orbivisor-api/src/snapshots.rs::start_create` `crates/orbivisor-api/src/tasks/snapshot.rs::create` `crates/orbivisor-api/src/tasks/snapshot.rs::set_position` `crates/orbivisor-api/src/tasks/snapshot.rs::fetch_vars` | `crates/orbivisor-api/tests/snapshots.rs::create_records_pending_snapshot_and_task` `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_snapshots_chain_and_move_the_position` `crates/orbivisor-api/tests/vtpm_tasks.rs::snapshots_copy_and_revert_the_tpm_state` `crates/orbivisor-api/tests/two_nodes.rs::variables_follow_a_stopped_vm_to_another_node` `crates/orbivisor-api/tests/two_nodes.rs::tpm_state_follows_a_stopped_vm_into_snapshots` | 시험 |
| 켜지거나 꺼지거나 옮겨지는 VM의 스냅샷 동작은 거절한다 | `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | `crates/orbivisor-api/tests/snapshots.rs::snapshot_ops_wait_for_power_changes` `crates/orbivisor-api/tests/snapshots.rs::running_vm_snapshots_memory_by_default_on_its_node` `crates/orbivisor-api/tests/snapshots.rs::revert_and_delete_need_a_ready_snapshot` `crates/orbivisor-api/tests/live_restore_tasks.rs::store_backup_live_restore_runs_survives_restarts_and_pivots` | 시험 |
| 템플릿과 복제하는 VM은 찍지 않는다 | `crates/orbivisor-api/src/snapshots.rs::plan_create` `crates/orbivisor-api/src/vms.rs::check_not_template` | `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` `crates/orbivisor-api/tests/templates_api.rs::busy_vms_are_not_converted_and_templates_are_not_reverted` `crates/orbivisor-api/tests/vms.rs::replication_and_snapshots_exclude_each_other` | 시험 |
| 공유 디스크가 있는 VM은 찍지 않는다 | `crates/orbivisor-api/src/shared_disks.rs::refuse_shared` `crates/orbivisor-api/src/tasks.rs::check_shared_disks` | `crates/orbivisor-api/tests/disk_move.rs::shared_volumes_attach_to_several_vms` | 시험 |
| 디스크는 모두 같은 방식의 스냅샷을 담을 수 있어야 한다 | `crates/orbivisor-api/src/snapshots.rs::check_disks` `crates/orbivisor-api/src/snapshots.rs::block_snapshot_kind` `crates/orbivisor-types/src/storage.rs::pool_kind_supports_snapshots` | `crates/orbivisor-api/tests/snapshots.rs::disks_must_be_qcow2_and_memory_needs_a_disk` `crates/orbivisor-api/tests/snapshots.rs::lvm_disks_take_disk_snapshots_of_one_method` `crates/orbivisor-api/tests/snapshots.rs::zfs_disks_take_block_snapshots_of_their_own_method` `crates/orbivisor-api/tests/snapshots.rs::rbd_disks_revert_to_any_snapshot_and_run_where_the_pool_is_usable` `crates/orbivisor-api/tests/snapshots.rs::lvm_shared_raw_disks_cannot_be_snapshotted` `crates/orbivisor-api/tests/containers.rs::pools_without_snapshots_say_which_pools_have_them` `crates/orbivisor-types/src/storage.rs::cephfs_is_a_shared_file_pool` | 시험 |
| 메모리는 실행 중이고 담을 수 있는 VM에서만 기본으로 담는다 | `crates/orbivisor-api/src/snapshots.rs::plan_create` | `crates/orbivisor-api/tests/snapshots.rs::running_vm_snapshots_memory_by_default_on_its_node` `crates/orbivisor-api/tests/snapshots.rs::disks_must_be_qcow2_and_memory_needs_a_disk` `crates/orbivisor-api/tests/hotplug.rs::memory_snapshots_need_the_hardware_as_booted` | 시험 |
| 담을 수 없는 메모리를 요구하면 거절한다 | `crates/orbivisor-api/src/snapshots.rs::plan_create` `crates/orbivisor-api/src/snapshots.rs::state_not_savable` `crates/orbivisor-api/src/schedule.rs::plan` | `crates/orbivisor-api/tests/snapshots.rs::create_validates_request` `crates/orbivisor-api/tests/snapshots.rs::disks_must_be_qcow2_and_memory_needs_a_disk` `crates/orbivisor-api/tests/snapshots.rs::lvm_disks_take_disk_snapshots_of_one_method` `crates/orbivisor-api/tests/snapshots.rs::zfs_disks_take_block_snapshots_of_their_own_method` `crates/orbivisor-api/tests/snapshots.rs::rbd_disks_revert_to_any_snapshot_and_run_where_the_pool_is_usable` `crates/orbivisor-api/tests/snapshots.rs::gpu_vms_keep_no_memory_state` `crates/orbivisor-api/tests/snapshots.rs::confidential_vms_keep_no_memory_state` `crates/orbivisor-api/tests/hotplug.rs::memory_snapshots_need_every_node_to_record_the_layout` `crates/orbivisor-api/tests/hotplug.rs::memory_snapshots_need_the_hardware_as_booted` `crates/orbivisor-api/tests/containers.rs::snapshots_never_hold_memory` `crates/orbivisor-api/tests/usb.rs::memory_and_clones_do_not_take_the_device` `crates/orbivisor-api/src/schedule.rs::a_vm_with_shared_folders_is_saved_without_memory` | 시험 |
| 미리 보기는 아무것도 만들지 않는다 | `crates/orbivisor-api/src/snapshots.rs::create_snapshot` `crates/orbivisor-api/src/snapshots.rs::plan_create` | `crates/orbivisor-api/tests/snapshots.rs::lvm_shared_qcow2_disks_reserve_snapshot_space_up_front` | 시험 |
| 공유 LVM qcow2는 찍기 전에 LV 자리를 먼저 잡는다 (실기 미확인) | `crates/orbivisor-api/src/snapshot_reserve.rs::check_room` `crates/orbivisor-api/src/tasks/snapshot.rs::reserve_lvs` | `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_shared_qcow2_snapshots_reserve_the_lv_first` `crates/orbivisor-api/tests/snapshots.rs::lvm_shared_qcow2_disks_reserve_snapshot_space_up_front` | 시험 |
| 스냅샷 Task는 디스크를 쓸 노드에서 VM의 줄에 서서 돈다 | `crates/orbivisor-api/src/snapshots.rs::vm_placement` `crates/orbivisor-api/src/snapshots.rs::vm_node` `crates/orbivisor-api/src/tasks.rs::queue` | `crates/orbivisor-api/tests/snapshots.rs::tasks_run_where_the_vm_disks_will_be_used` `crates/orbivisor-api/tests/snapshots.rs::rbd_disks_revert_to_any_snapshot_and_run_where_the_pool_is_usable` `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_snapshots_chain_and_move_the_position` `crates/orbivisor-api/tests/snapshot_disks.rs::resize_waits_for_a_revert_of_the_same_disk` | 시험 |
| 블록 디스크를 쓰는 실행 중 VM은 잠깐 멈추고 찍는다 | `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-api/src/tasks/snapshot.rs::needs_pause` `crates/orbivisor-api/src/tasks/snapshot.rs::resume_vm` `crates/orbivisor-driver/src/qemu.rs::PAUSED_MARK` | `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_zfs_snapshot_takes_each_pool_at_once` `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_snapshot_pauses_it_while_the_disks_are_snapshotted` `crates/orbivisor-api/tests/snapshot_tasks.rs::failed_lvm_snapshot_resumes_the_vm_and_removes_the_lvs_made` `crates/orbivisor-api/tests/snapshot_tasks.rs::abandoned_lvm_snapshot_still_resumes_the_vm` `crates/orbivisor-api/tests/snapshot_tasks.rs::lvm_snapshot_of_a_vm_stopped_on_io_error_neither_pauses_nor_resumes_it` `crates/orbivisor-api/tests/snapshot_tasks.rs::lvm_snapshot_of_an_unresponsive_vm_fails_before_touching_the_disks` `crates/orbivisor-api/tests/snapshot_tasks.rs::lvm_snapshot_taken_but_not_resumed_is_kept` `crates/orbivisor-api/src/tasks/snapshot.rs::resume_is_retried` `crates/orbivisor-driver/src/qemu.rs::start_continues_vm_left_paused_for_snapshots` `crates/orbivisor-api/tests/snapshot_tasks.rs::lvm_snapshot_freezes_the_guest_around_the_pause` | 시험 |
| 디스크 스냅샷은 동결 결과를 일관성으로 기록한다 | `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-driver/src/hypervisor.rs::warning` `crates/orbivisor-api/src/tasks/snapshot.rs::create` `crates/orbivisor-api/src/tasks/snapshot.rs::consistency` `crates/orbivisor-driver/src/hypervisor.rs::consistency` | `crates/orbivisor-api/tests/vtpm_tasks.rs::disk_snapshots_freeze_the_guest_and_warn_when_they_cannot` `crates/orbivisor-api/tests/snapshot_tasks.rs::lvm_snapshot_freezes_the_guest_around_the_pause` `crates/orbivisor-api/tests/containers.rs::snapshots_freeze_the_file_system_and_always_thaw_it` `crates/orbivisor-driver/src/qemu.rs::freeze_guest_holds_the_freeze_and_reports_the_hooks` | 시험 |
| 실패한 만들기는 흔적을 지우고 끝났는지 모르는 것은 남긴다 | `crates/orbivisor-api/src/tasks/snapshot.rs::take_tags` `crates/orbivisor-api/src/tasks.rs::cleanup` | `crates/orbivisor-api/tests/snapshot_tasks.rs::failed_snapshot_is_removed_but_a_timed_out_one_keeps_its_tag` `crates/orbivisor-api/tests/snapshot_disks.rs::failed_disk_snapshot_removes_tags_already_made` `crates/orbivisor-api/tests/snapshot_tasks.rs::timed_out_lvm_snapshot_removes_only_the_lvs_made` `crates/orbivisor-api/tests/snapshot_tasks.rs::force_stop_during_a_memory_snapshot_fails_it_and_removes_the_tag` | 시험 |
| 주인 없는 스냅샷과 블록 태그는 뒤에서 치운다 | `crates/orbivisor-api/src/tasks.rs::sweep_orphans` `crates/orbivisor-api/src/tasks.rs::sweep_block_tags` `crates/orbivisor-api/src/tasks/snapshot.rs::remove_left_tags` `crates/orbivisor-api/src/janitor.rs::decide` `crates/orbivisor-api/src/tasks/snapshot.rs::remove_unfinished_tags` `crates/orbivisor-api/src/tasks/clone_snapshot.rs::left_snapshot` | `crates/orbivisor-api/tests/snapshot_tasks.rs::unfinished_snapshots_of_this_node_are_removed_at_startup` `crates/orbivisor-api/tests/snapshot_disks.rs::unfinished_snapshot_tags_are_removed_at_startup` `crates/orbivisor-api/tests/snapshot_tasks.rs::timed_out_block_snapshot_tags_are_removed_later` `crates/orbivisor-api/tests/snapshot_tasks.rs::block_snapshot_tags_without_snapshots_are_removed_at_startup` `crates/orbivisor-api/tests/snapshot_tasks.rs::block_tags_are_swept_periodically_sparing_new_shared_tags` `crates/orbivisor-api/tests/snapshot_tasks.rs::interrupted_block_snapshot_has_its_tags_removed_later` `crates/orbivisor-api/tests/snapshot_tasks.rs::block_snapshot_abandoned_at_the_task_limit_has_its_tags_removed_later` `crates/orbivisor-api/tests/janitor.rs::offline_node_tasks_fail_after_the_grace_and_free_the_vm` | 시험 |
| 되돌리기는 준비된 스냅샷과 쓸 수 있는 볼륨이 있어야 받는다 | `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/snapshots.rs::check_ready` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_allowed_addresses` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/cpu.rs::check_flag_privilege` `crates/orbivisor-api/src/numa.rs::check_privilege` `crates/orbivisor-api/src/vms.rs::check_gpu_use` `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` | `crates/orbivisor-api/tests/snapshots.rs::revert_and_delete_need_a_ready_snapshot` `crates/orbivisor-api/tests/snapshots.rs::revert_needs_the_snapshot_volumes` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_needs_the_rights_for_what_it_brings_back` | 시험 |
| ZFS 디스크는 가장 최근 스냅샷으로만 되돌린다 | `crates/orbivisor-api/src/snapshots.rs::check_zfs_latest` `crates/orbivisor-api/src/tasks/snapshot.rs::check_latest_tag` | `crates/orbivisor-api/tests/snapshots.rs::zfs_disks_revert_only_to_the_latest_snapshot` `crates/orbivisor-api/tests/snapshots.rs::zfs_revert_only_blocked_by_newer_snapshots_of_the_same_volume` `crates/orbivisor-api/tests/snapshot_tasks.rs::zfs_revert_checks_the_latest_disk_snapshot_before_stopping` `crates/orbivisor-api/tests/snapshot_tasks.rs::rbd_disks_snapshot_anywhere_and_revert_to_any_snapshot` | 시험 |
| 메모리 스냅샷은 찍을 때와 같은 장치에서만 되돌린다 | `crates/orbivisor-api/src/snapshots.rs::plan_create` `crates/orbivisor-api/src/snapshots.rs::state_not_savable` `crates/orbivisor-api/src/snapshots.rs::check_memory_devices` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` | `crates/orbivisor-api/tests/snapshots.rs::a_memory_snapshot_reverts_only_with_the_same_guest_watch` `crates/orbivisor-api/tests/snapshots.rs::a_disk_only_snapshot_reverts_with_another_guest_watch` `crates/orbivisor-api/tests/vtpm_tasks.rs::memory_snapshots_need_the_devices_they_were_taken_with` `crates/orbivisor-api/tests/snapshots.rs::gpu_vms_keep_no_memory_state` `crates/orbivisor-api/tests/snapshots.rs::confidential_vms_keep_no_memory_state` | 시험 |
| 되돌리기는 VM을 끄기 전에 되돌릴 수 있는지 다시 본다 | `crates/orbivisor-api/src/tasks/snapshot.rs::revert` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` | `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_checks_volumes_attached_meanwhile_before_stopping` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_checks_volumes_of_another_node_before_stopping` `crates/orbivisor-api/tests/vtpm_tasks.rs::revert_fails_before_stopping_when_the_tpm_copy_is_elsewhere` `crates/orbivisor-api/tests/guest_patches.rs::reverting_a_snapshot_forgets_the_last_check` `crates/orbivisor-api/tests/guest_patches.rs::a_vm_that_is_being_patched_is_busy` | 시험 |
| 되돌리기는 디스크·펌웨어·설정을 스냅샷 때로 돌리고 배치와 정책은 지금 것을 지킨다 | `crates/orbivisor-api/src/tasks/snapshot.rs::revert` `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` | `crates/orbivisor-api/tests/snapshot_disks.rs::stopped_vm_snapshot_reverts_disk_size_and_uefi_vars` `crates/orbivisor-api/tests/vtpm_tasks.rs::snapshots_copy_and_revert_the_tpm_state` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_keeps_the_current_ha` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_keeps_the_current_pinning` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_keeps_the_current_folder` `crates/orbivisor-api/tests/schedules.rs::revert_keeps_the_current_schedule` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_blocks_power_changes_and_stops_if_started_meanwhile` `crates/orbivisor-api/tests/snapshot_disks.rs::revert_removes_backup_bitmaps_first` `crates/orbivisor-api/tests/containers.rs::a_revert_keeps_the_isolation_of_now` | 시험 |
| 메모리 스냅샷으로 되돌리면 그 순간부터 이어서 돈다 | `crates/orbivisor-api/src/tasks/snapshot.rs::revert` `crates/orbivisor-reconciler/src/worker.rs::snapshot_hardware`  `crates/orbivisor-api/src/tasks.rs::superseded` | `crates/orbivisor-api/tests/snapshot_disks.rs::memory_snapshot_revert_starts_from_the_saved_state` `crates/orbivisor-reconciler/tests/hotplug.rs::a_memory_snapshot_restores_with_the_hardware_it_was_taken_with` `crates/orbivisor-api/tests/snapshot_tasks.rs::memory_revert_yields_to_a_later_stop_and_keeps_volume_labels` `crates/orbivisor-api/tests/snapshot_tasks.rs::memory_revert_does_not_place_the_vm_on_a_node_of_another_architecture` `crates/orbivisor-reconciler/tests/reconcile.rs::failed_restore_marks_failed_and_consumes_tag` | 시험 |
| 지우기는 디스크의 태그를 지우고 나무를 잇는다 | `crates/orbivisor-api/src/tasks/snapshot.rs::delete` `crates/orbivisor-api/src/snapshots.rs::delete_snapshot` `crates/orbivisor-api/src/tasks/firmware.rs::purge_snapshot_copy` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-api/src/tasks/volume_reclaim.rs::after_delete` | `crates/orbivisor-api/tests/snapshot_tasks.rs::delete_reparents_children_and_moves_the_position` `crates/orbivisor-api/tests/snapshot_tasks.rs::delete_does_not_treat_a_volume_of_another_node_as_gone` `crates/orbivisor-api/tests/volume_reclaim.rs::a_failed_reclaim_leaves_the_delete_done_and_can_be_retried` | 시험 |
| 찍거나 되돌리는 중인 VM은 켜고 끄거나 고치지 못한다 | `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_no_revert_task` | `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_blocks_power_changes_and_stops_if_started_meanwhile` `crates/orbivisor-api/tests/snapshot_tasks.rs::force_stop_during_a_memory_snapshot_fails_it_and_removes_the_tag` | 시험 |
| 스냅샷이 남은 VM은 지우지 못한다 | `crates/orbivisor-api/src/vms.rs::delete_vm` `crates/orbivisor-api/src/snapshots.rs::count_snapshots` | `crates/orbivisor-api/tests/snapshots.rs::snapshots_block_vm_and_volume_deletion` | 시험 |
| 리더는 예약대로 찍고 보관 개수만 남긴다 | `crates/orbivisor-api/src/schedule.rs::plan` `crates/orbivisor-api/src/schedule.rs::tick` `crates/orbivisor-types/src/vm.rs::SnapshotSchedule` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/schedule.rs::expired` | `crates/orbivisor-api/tests/schedules.rs::scheduled_snapshots_are_created_and_pruned_to_keep` `crates/orbivisor-api/src/schedule.rs::creates_first_and_after_each_period` `crates/orbivisor-api/src/schedule.rs::names_are_utc_minutes_with_a_number_when_taken` `crates/orbivisor-api/src/schedule.rs::memory_only_when_asked_running_and_with_disks` `crates/orbivisor-types/src/vm.rs::validate_checks_schedule_keep` `crates/orbivisor-api/tests/snapshot_tasks.rs::scheduled_lvm_snapshot_leaves_out_memory` `crates/orbivisor-api/src/schedule.rs::deletes_the_oldest_scheduled_one_at_a_time_before_creating` `crates/orbivisor-api/src/schedule.rs::memory_only_with_the_hardware_as_booted` `crates/orbivisor-api/src/schedule.rs::skips_without_schedule_or_with_unfinished_work` `crates/orbivisor-api/src/schedule.rs::a_vm_with_usb_devices_is_saved_without_memory` `crates/orbivisor-api/src/schedule.rs::a_snapshot_is_deleted_when_its_time_is_up` | 시험 |
| 예약 스냅샷의 실패는 VM에 남고 잦게 되풀이하지 않는다 | `crates/orbivisor-api/src/schedule.rs::tick` `crates/orbivisor-api/src/schedule.rs::check_node` `crates/orbivisor-api/src/janitor.rs::record_schedule` `crates/orbivisor-api/src/schedule.rs::plan` | `crates/orbivisor-api/tests/schedules.rs::refused_requests_and_failed_tasks_are_recorded_until_a_success` `crates/orbivisor-api/tests/schedules.rs::offline_task_node_is_recorded_without_a_request` `crates/orbivisor-api/tests/schedules.rs::a_failed_delete_is_recorded_and_not_retried_every_tick` `crates/orbivisor-api/tests/schedules.rs::a_failed_user_delete_of_a_scheduled_snapshot_is_not_recorded` `crates/orbivisor-api/src/schedule.rs::a_failed_delete_waits_an_hour_and_lets_creation_go_on` `crates/orbivisor-api/src/schedule.rs::a_refused_attempt_waits_an_hour` `crates/orbivisor-api/src/schedule.rs::a_failed_attempt_waits_a_period` | 시험 |
| CLI로 스냅샷을 다루고 예약을 정한다 | `crates/orbivisorctl/src/cli.rs::snapshot` `crates/orbivisorctl/src/cli.rs::snapshot_rows` `crates/orbivisorctl/src/cli.rs::schedule` `crates/orbivisorctl/src/cli.rs::schedule_value` `crates/orbivisorctl/src/cli.rs::describe_schedule` `crates/orbivisorctl/src/cli.rs::SpecRetries` | `crates/orbivisorctl/src/cli.rs::parses_snapshot_and_resize_commands` `crates/orbivisorctl/src/cli.rs::snapshot_list_is_a_tree_with_the_current_position` `crates/orbivisorctl/src/cli.rs::parses_clone_and_schedule_commands` `crates/orbivisorctl/src/cli.rs::describes_the_schedule_and_its_last_error` `crates/orbivisord/tests/snapshots.rs::stopped_vm_snapshot_restores_disk_content` `crates/orbivisorctl/src/cli.rs::spec_update_retries_mismatch_and_busy` | 시험 |
| 되돌릴 때의 장치와 현재 폴더 | `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/tasks/snapshot.rs` | `crates/orbivisor-api/tests/gpu_api.rs::revert_checks_gpus_against_the_current_folder` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 메모리 저장 제한, 패치 작업과의 충돌 및 기한을 둔 삭제를 반영했다. 모의 게스트로 상태 전이를 확인한다. 실제 공유 파일의 내용은 VM 스냅샷으로 되돌리지 않는다.

- 템플릿용 에이전트 설치와 겹치는 경우의 `vm_busy`와 복제 중인 임시 스냅샷 보호는 코드로 확인했다.
- **계보**: 계획 194 1부에서 CephFS 디스크를 qcow2 내부 스냅샷 대상으로 분류했다.
  계획 10이 qcow2 내부 스냅샷·나무·되돌리기를, 계획 11이 예약 스냅샷을 만들었고(`docs/superpowers/specs/2026-10-26-snapshots-design.md`),
  계획 12가 만들기 중의 강제 정지, 리더의 정리, `schedule_error`의 코드를 더했다. 그 뒤 LVM-thin·ZFS·RBD 백엔드가 멈추고 찍기를,
  계획 54가 켤 때의 하드웨어 조건을, 계획 59가 TPM 사본을, 계획 91이 공유 LVM qcow2의 자리 잡기와 미리 보기를, 계획 94·106이
  GPU·기밀 VM의 메모리 거절을 더했다.
  - 계획 160의 블록 스냅샷 동결 순서는 `docs/guide/vms.md`의 게스트 에이전트 절에 있고, 설계 175 §3과 176 §4는 컨테이너의 격리 보존에 적용된다.
  - USB 제거 대기의 명시적 메모리 요청 거절(`Q-1994`)과 예약의 디스크 전용 선택을 반영했다. 계획 190 §4는 직접 삭제 뒤에 공간 회수를 연결했다.
- **문서와 코드의 차이**:
  - 안내서 `docs/guide/vms.md`("게스트 에이전트")는 공유 LVM을 멈추기 전에 얼리는 블록 디스크에 포함하지만, 코드는 공유 LVM
    qcow2를 블록 방식으로 보지 않아 파일 풀처럼 하이퍼바이저로 찍고 `freeze_fs`면 얼린다(`crates/orbivisor-api/src/tasks/snapshot.rs::take_tags`).
  - 설계 §7은 만들기·되돌리기·지우기가 VM Operate라고 하지만 지금은 `vm.snapshot`이다(`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - `SnapshotStatus.vmstate_bytes`의 설명은 메모리 스냅샷에 크기가 있다고 하지만 만들기는 늘 비워 둔다(설계 §3은 비워 둔다고 적음).
  - 공유 LVM 설계(`docs/superpowers/specs/2026-12-07-san-design.md` §7.3)와 시험
    `lvm_shared_qcow2_disks_reserve_snapshot_space_up_front`의 주석은 예약 스냅샷의 507도 실패로 기록된다고 하지만 코드는 남기지
    않는다(아래 남은 의문).
  - 설계 §4는 같은 VM의 스냅샷 Task와 전원 Task가 한 노드에서 동시에 돌지 않는다고 하지만, 전원 Task는 줄에 서지 않는다
    (`crates/orbivisor-api/src/tasks.rs::queue`). 만들기 중의 강제 정지는 함께 돈다.
  - 안내서 `docs/guide/storage.md`(LVM-thin·ZFS 풀)는 다시 지우기로도 남은 태그를 orbivisord가 다시 시작할 때 지운다고 하지만, 코드는
    시작할 때와 그 뒤 30분마다 지운다(`crates/orbivisor-api/src/tasks.rs::sweep_block_tags_every`). RBD 풀의 설명은 맞다.
  - 안내서 `docs/guide/vms.md`("스냅샷·백업·복제")는 TPM 사본과 다른 노드에서의 실패를 디스크 스냅샷의 것으로만 적고 메모리 스냅샷은
    vmstate에 TPM 상태가 들어 있다고 하지만, 코드는 메모리 스냅샷에도 사본을 두고 사본이 다른 노드에 있으면 되돌리기를
    실패시킨다(`crates/orbivisor-api/src/tasks/snapshot.rs::snapshot_tpm`).
- **의도로 본 한계**: 다른 노드에서 찍은 스냅샷의 UEFI 변수를 되돌리지 않는 것은 안내서 `docs/guide/vms.md`("UEFI 변수")와 계획 21이 한계로
  적었고, 중단된 만들기의 qcow2 태그를 남기는 것은 설계 §5·§6·§11과 `crates/orbivisor-api/src/tasks.rs::cleanup`의 주석이 정한 것이라(명령이
  아직 돌 수 있다) 둘 다 시나리오로 두었다.
- **시험이 없는 시나리오**(시험에서 찾지 못해 코드로만 확인):
  - CephFS의 qcow2 지원은 형식 시험에서 단언한다. NFS 또는 RBD와 섞은 VM의 방식 검사와 CephFS raw의 409는 코드로 확인했다.
  - USB 제거 대기 때 `memory` 생략과 보관 개수 정리의 회수 생략은 코드로 확인했다.
  - `Q-1974` — 되돌릴 GPU의 사용 권한과 풀의 허용 폴더를 현재 폴더로 검사한다. `crates/orbivisor-api/tests/gpu_api.rs::revert_checks_gpus_against_the_current_folder`는 허용되지 않은 폴더로 옮긴 뒤의 403을 확인한다.
  - 되돌리기 권한 시험은 네트워크·제한 플래그·전용 CPU 거절과 같은 설정 허용을 본다. hugepages와 나머지 부착 자원, 관리자의 `+vmx` 성공은 이 시험에서 확인하지 않는다.
  - 거절: 라이브 복원 중의 되돌리기·지우기(시험은 만들기만 부른다).
  - 찍기: 만드는 중인 볼륨과 `lvm-shared-qcow2`를 모르는 노드의 거절; UEFI 변수 사본을 만들지 못한 실패와 변수를 받아 오지 못한 때; 미리 보기가 감사에 남지 않는 것;
    크기를 알린 노드가 없는 볼륨 그룹, 중단된 만들기의 qcow2 태그가 남는 것; 다시 지우기의 10번 한도.
  - 되돌리기: 넓은 허용 주소에 필요한 권한; 없어진 네트워크와 겹친 MAC; 볼륨 스냅샷(`vs-` 태그)이 ZFS 되돌리기를 막는 것(시험은 VM 스냅샷의 태그, 밖에서 만든
    `autosnap_hourly`, 주인 없는 UUID 태그로 확인); `guest_agent`가 있는 VM의 게스트 감시 차이; 다른 노드에서 찍은 스냅샷의 UEFI 변수;
    암호화 설정을 지키는 것; 뒤에 만들어진 되돌리기 Task에 양보하는 것.
  - 지우기: 실행 중 VM에서 뗀 디스크의 태그; 다른 노드에 있는 TPM 사본.
  - 예약: `keep` 400은 형식 시험으로만; 클러스터 사이로 옮기는 중과 복구 보류 중의 건너뛰기; 예약을 정하는 권한; 예약을 끈 뒤 남는 것.
  - 리더의 정리 시험(`crates/orbivisor-api/tests/janitor.rs`)은 유예를 줄여 돌리므로 30초라는 값은 기본 설정으로만 확인했다.
  - 강한 격리에서 동결 없이 찍을 때의 `crash`, 되돌리기에서 `isolation: vm` 유지, 동결 전 훅 성공 시 `app` 표시는 코드로 확인했다.
- **다루지 않는 것**: 되돌린 VM의 강화 표시가 스냅샷 때의 값이 되는 것은 `hardened-vm`. 볼륨 하나의 스냅샷과 복사는 `volume-snapshots`. 스냅샷 삭제 뒤 LV 축소는 `volume-reclaim`, USB 연결은 `usb-redirection`, LV 예약 크기의 셈은 `shared-lvm`. 공유 디스크가 막는 다른 동작은
  `shared-disks`. Task의 상태·재시도·다시 시작 규칙은 `tasks`. 스냅샷이 막는 볼륨 지우기(409 `volume_in_snapshot`)는 `volumes`, 디스크
  옮기기는 `volume-move`, 암호화는 `disk-encryption`. 템플릿으로 바꾸기와 스냅샷에서 복제하기는 `templates-clones`. 복제 켜기의
  거절(409 `replication_unsupported`)은 `local-replication`. vTPM·보안 부팅은 `vm-firmware`, 하드웨어를 켠 채 바꾸기는 `vm-hotplug`.
  `vm delete --with-snapshots`와 웹 VM 목록의 일괄 스냅샷(`bulk-YYYYMMDD-HHMM` 이름, 메모리 없이)은 `vm-config`. 복구 보류 자체는
  `cluster-restore`. 되돌린 NIC의 허용 주소 권한의 내용은 `vm-nics`. 메모리 스냅샷을 되살릴 때의 CPU 확인은
  `cpu-models`. 전용 CPU·hugepages의 권한은 `numa-pinning`. 웹 스냅샷 탭과 빠른 카드의 모양은 옮기지
  않았다(서버와 같은 판단을 미리 보이는 시험은 `web/src/vms/VmSnapshots.test.tsx`, `web/src/vms/snapshots.test.ts`).
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - 대장 `Q-1254`: 서브넷을 더하기 전 스냅샷으로 되돌리면 NIC가 주소 없이 남는다(주소의 규칙은 `ipam-dhcp`).
  - 결함 의심: 공유 LVM의 공간이 모자란 예약 스냅샷은 까닭이 남지 않고 회차마다 다시 한다. 지금 동작 — 예약은 4xx 거절만
    `schedule_error`와 시도로 남기므로 507 `insufficient_storage`는 로그에만 남고 60초마다 요청이 되풀이된다. 앞서 남은 오류가 있으면 옛
    까닭이 그대로 보인다. 의심하는 까닭 — 5xx를 남기지 않는 것은 리더를 잃는 등 저장소 오류를 위한 규칙이고(설계 §5), 공유 LVM 설계 §7.3은
    예약 스냅샷의 공간 부족을 실패로 기록한다고 한다. 앵커 `crates/orbivisor-api/src/schedule.rs::tick`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 복구 보류 중에 메모리 스냅샷으로 되돌리면 디스크만 되돌아가고 켜지지 않는다. 지금 동작 — 되돌리기 API는 보류를 보지 않아
    Task가 VM을 끄고 디스크를 되돌린 뒤 `power`를 `running`으로 쓴다. 관리자가 손으로 켠 VM이 아니면 노드가 켜지 않으므로 Task는 제한
    시간(600초)에 실패하고 `power`는 `running`으로 남는다. 의심하는 까닭 — 시작 요청은 같은 때 관리자가 아니면 409 `restore_hold`로
    거절한다. 앵커 `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`, `crates/orbivisor-reconciler/src/worker.rs::restore_held`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심: 웹 스냅샷 카드가 GPU VM에도 메모리 칸을 켠 채 보인다. 지금 동작 — 메모리를 담을 수 없는 까닭을 고르는 함수가 기밀 VM은
    보고 GPU는 보지 않아, qcow2 디스크로 실행 중인 GPU VM을 기본값대로 찍으면 409 `gpu_state_not_savable`이다. 의심하는 까닭 — 담을 수
    없으면 칸 대신 까닭을 보이는 것이 카드의 규칙이다. 앵커 `web/src/backups/create/SnapshotCard.tsx::memoryReason`. 코드로만 확인,
    재현하지 않음.
  - 결함 의심(대장 Q-332): 폴더 할당량을 넘는 스냅샷으로 되돌리면 VM을 끈 뒤에 실패한다. 지금 동작 — 되돌리기 API는 할당량을 보지 않고,
    Task는 VM을 강제로 끈 다음 스펙을 쓰는데 클러스터 저장소가 이 쓰기에서 할당량을 보아 거절한다. 디스크는 아직 그대로지만 끈 전원을 되돌리지
    않아 VM은 꺼진 채 남는다. 의심하는 까닭 — `PUT /vms/{key}`는 저장하기 전에 거절하고, 이 Task는 되돌릴 수 없는데 VM만 꺼지지 않도록 볼륨과
    TPM 사본을 끄기 전에 확인한다. 앵커 `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`,
    `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec`, `crates/orbivisor-cluster/src/folders.rs::quota_check`. 코드로만 확인,
    재현하지 않음.
  - 의문: 미리 보기(`dry_run`)는 이미 있는 이름에도 200이고 실제 만들기만 409 `name_taken`이다. 응답의 주석은 "검사를 모두 지났고"라고
    하지만, 웹은 고정된 이름 `preview`로 공간만 묻는다. 일부러 뺀 것인지 적은 곳을 찾지 못했다. 앵커
    `crates/orbivisor-api/src/snapshots.rs::create_snapshot`.
  - 대장에 있는 것: Q-3(메모리 되돌리기가 한도를 보지 않는다), Q-19·Q-60·Q-160(VM에서 뗀 볼륨이 VM 스냅샷에 담긴 것을 세지 않는다),
    Q-64(스냅샷이 있는 VM에 공유 볼륨 붙이기), Q-33(복사가 남긴 `vs-` 태그가 ZFS 되돌리기를 막는다), Q-38(꺼진 VM의 볼륨 Task와 VM
    스냅샷 Task가 다른 노드에서 겹친다). Q-264의 권한 검사는 되돌리기 요구사항에 반영했다. D-39(ZFS에서 나중 볼륨 스냅샷)는 "ZFS 디스크는 가장 최근 스냅샷으로만 되돌린다"에 옮겼다.
    U-2(켜진 VM의 LV를 늘린 뒤 쓰기)는 실제 장비에서 확인하지 못해 자리 잡기 요구사항에 `(실기 미확인)`을 붙였다.
  - 꺼진 VM을 꺼서 옮기는 Task(`vm-move-cold`)가 도는 동안 스냅샷 만들기·되돌리기·지우기를 받는다(켜진 VM도 끄기 전과, 꺼진 뒤 다시 켜기
    전에는 받는다). 옮기는 중인지 보는 검사는 라이브 마이그레이션과 클러스터 사이 옮기기만 본다. 두 작업이 겹친 결과는 따라가지 않았다. 앵커 —
    `crates/orbivisor-api/src/snapshots.rs::check_no_migration`, `crates/orbivisor-api/src/tasks/move_cold.rs`.
