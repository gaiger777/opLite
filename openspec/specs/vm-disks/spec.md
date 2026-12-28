# vm-disks

> 기준 main `834cb920` (2026-12-28) · 도메인 compute · 계보 계획 54, 88, 177 · 안내서 `docs/guide/vms.md#vm-무중단-유형-변경`, `docs/guide/kubernetes.md#csi-storageclass스냅샷`, `docs/guide/ft.md`

## Purpose

VM 디스크 붙이기·떼기는 이미 있는 볼륨을 VM의 디스크 목록에 한 줄로 더하거나 뺀다. 변경이 허용되면 꺼진 VM에는 스펙만 쓰고, 실행 중인 VM에는 핫플러그 Task로 적용한다. 운영자와 쿠버네티스 CSI가 멱등 끝점과 CLI로 쓰며, 게스트는 디스크마다 정해진 serial·WWN으로 볼륨을 알아본다.

이 문서에서 이중화(FT) 편집 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다. 이 제한은 디스크 목록이 실제로 바뀔 때 검사한다.

## Requirements

### Requirement: 붙이기는 디스크 목록 끝에 한 줄을 더한다

API는 `POST /vms/{key}/disks`를 받으면 그 볼륨의 디스크 줄을 VM 스펙의 디스크 목록 끝에 더하고 200과 더한 줄 `disk`로 답해야 한다(SHALL).

#### Scenario: 꺼진 VM에 붙인다

- **GIVEN** 꺼진 VM `k8s-w1`의 디스크는 `boot` 하나이고 `scsi_controller`가 참이다
- **WHEN** 볼륨 `pv-a`의 id로 `{"volume": "<id>"}`를 보낸다
- **THEN** 200이고 `disk.volume`은 이름 `pv-a`, `disk.bus`는 `scsi`, `disk.boot_order`는 null이며 `task`와 머리 `orbivisor-task`가 없다
- **AND** 저장된 디스크는 둘이다

#### Scenario: 감사 기록

- **WHEN** 관리자가 `pv-a`를 `scsi`로 새로 붙인다
- **THEN** 감사 설명은 `vm disk attach k8s-w1 pv-a (scsi)`다

### Requirement: 준비된 디스크 볼륨만 붙인다

API는 `POST /vms/{key}/disks`에서 볼륨이 없으면 404, 사용하지 않는 ISO면 400, 이중화가 보관한 사본이면 준비 상태를 보기 전에 409 `volume_in_use`, 일반 볼륨이 준비되지 않았으면 409 `volume_not_ready`, 준비됐어도 삭제 중이면 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 없는 볼륨

- **WHEN** `{"volume": "no-such"}`로 붙인다
- **THEN** 404다

#### Scenario: ISO 볼륨

- **GIVEN** 어느 VM의 CD-ROM에도 들어 있지 않은 ISO 볼륨이다
- **WHEN** 그 볼륨을 디스크로 붙인다
- **THEN** 400이고 문구는 CD-ROM으로 붙이라고 한다

#### Scenario: 만드는 중인 볼륨

- **GIVEN** 이중화와 무관한 일반 볼륨이 아직 `phase=ready`에 이르지 않았다
- **WHEN** 그 볼륨을 붙인다
- **THEN** 409 `volume_not_ready`다

#### Scenario: VM에 붙일 수 없는 볼륨

- **WHEN** 다른 조건이 맞는 일반 VM에 컨테이너의 루트 볼륨이나 게스트 도구를 설치하는 중인 볼륨을 붙인다
- **THEN** 컨테이너 루트는 400 `rootfs_volume`, 설치 작업이 끝나지 않은 볼륨은 409 `volume_in_use`다

#### Scenario: 이중화 사본을 다른 VM에 붙인다

- **GIVEN** VM `web`의 `status.ft.replicas`에 `a-ft`의 id가 있고, 다른 볼륨 `b`는 `orbivisor.io/ft-vm` 레이블이 `web`의 id이지만 `web`이 아직 쓰지 않는다
- **WHEN** 두 볼륨을 각각 다른 VM의 새 디스크로 지정한다
- **THEN** 둘 다 409 `volume_in_use`이며, 아직 준비되지 않은 사본도 `volume_not_ready`보다 먼저 거절한다
- **AND** `status.ft.overlay.disks`에 남은 볼륨도 보관 중인 사본으로 본다

#### Scenario: 삭제 중인 일반 볼륨

- **WHEN** `phase`가 `ready`여도 `volume-delete` Task가 끝나지 않은 볼륨을 붙인다
- **THEN** 409 `volume_in_use`다

### Requirement: 다른 VM이 쓰는 볼륨이면 그 VM을 알려 준다

API는 붙이기 끝점에서 공유가 아닌 볼륨을 다른 VM이 쓰고 있으면 409 `volume_in_use`의 `details.vm`에 그 VM의 이름을 담아 거절해야 한다(SHALL).

#### Scenario: 다른 VM에 붙은 볼륨

- **GIVEN** `pv-c`가 VM `holder`에 붙어 있다
- **WHEN** VM `node-a`에 `pv-c`를 붙인다
- **THEN** 409 `volume_in_use`이고 `details.vm`은 `holder`다

#### Scenario: 다른 VM의 게스트가 아직 내려 주지 않았다

- **GIVEN** `node-a`의 스펙에서는 `pv-a`가 빠졌지만 도는 QEMU가 아직 쥐고 있다
- **WHEN** VM `node-b`에 `pv-a`를 붙인다
- **THEN** 409 `volume_in_use`이고 `details.vm`은 `node-a`다

### Requirement: 같은 붙이기를 거듭하면 바꾸지 않는다

API는 볼륨이 이미 그 VM에 붙어 있으면, 요청에 적은 `bus`·`serial`·`wwn`과 `read_only`가 붙은 디스크와 같을 때는 스펙을 쓰지 않고 200으로
그 디스크를 돌려주고 다를 때는 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 같은 요청을 다시 보낸다

- **GIVEN** `pv-a`가 `scsi`로 붙어 있다
- **WHEN** `{"volume": "pv-a", "bus": "scsi"}`로 다시 붙인다
- **THEN** 200이고 답은 처음과 같으며 VM의 `revision`은 그대로다

#### Scenario: 적용하는 Task가 아직 돈다

- **GIVEN** 앞의 붙이기가 만든 Task `vm-hotplug`가 끝나지 않았다
- **WHEN** 같은 요청을 다시 보낸다
- **THEN** 200이고 `task`와 머리 `orbivisor-task`는 그 Task의 id다

#### Scenario: 다른 serial로 다시 붙인다

- **GIVEN** `pv-c`가 VM `holder`에 serial 없이 붙어 있다
- **WHEN** `{"volume": "pv-c", "serial": "other"}`로 붙인다
- **THEN** 409 `volume_in_use`다

#### Scenario: 읽기 전용으로 붙은 디스크

- **GIVEN** `pv-b`가 `read_only: true`로 붙어 있다
- **WHEN** `read_only`를 적지 않고 다시 붙인다
- **THEN** 적지 않은 값은 거짓이므로 409 `volume_in_use`다

### Requirement: 버스를 주지 않으면 컨트롤러가 있는지로 정한다

API는 붙이기 요청에 `bus`가 없으면 저장된 VM 스펙이 `scsi_controller`를 켰거나 scsi 디스크를 가졌을 때 `scsi`로, 아니면 `virtio-blk`로 정해야 한다(SHALL).

#### Scenario: 컨트롤러가 있는 VM

- **GIVEN** VM의 `scsi_controller`가 참이다
- **WHEN** `bus` 없이 붙인다
- **THEN** `disk.bus`는 `scsi`다

#### Scenario: 컨트롤러가 없는 VM

- **GIVEN** `scsi_controller`가 거짓이고 디스크가 모두 virtio-blk다
- **WHEN** `bus` 없이 붙인다
- **THEN** `disk.bus`는 `virtio-blk`이고 `wwn`은 없다

#### Scenario: 컨트롤러를 켜고 아직 다시 켜지 않은 VM

- **GIVEN** 컨트롤러 없이 켠 실행 중 VM의 `scsi_controller`를 참으로 바꾸고 VM을 다시 켜지 않았다
- **WHEN** `bus` 없이 붙인다
- **THEN** 스펙에 따라 `scsi`로 정하므로 409 `hotplug_unavailable`이다

### Requirement: 주지 않은 serial과 WWN은 볼륨 id에서 만든다

API는 붙이기 요청에 `serial`이 없으면 `ov`와 볼륨 id 16진수의 뒤 18자로, scsi 디스크에 `wwn`이 없으면 `0x5`와 볼륨 id 16진수의 뒤 15자로 채워야 한다(SHALL).

#### Scenario: 볼륨 id에서 만든 값

- **GIVEN** 볼륨 id가 `0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b`다
- **WHEN** `serial`과 `wwn` 없이 scsi로 붙인다
- **THEN** `serial`은 `ov5f8a9b0c1d2e3f4a5b`(20자), `wwn`은 `0x5a9b0c1d2e3f4a5b`다

#### Scenario: 같은 밀리초에 만든 볼륨

- **WHEN** 한꺼번에 만든 v7 id 64개에서 값을 만든다
- **THEN** serial 64개와 WWN 64개가 모두 다르다

#### Scenario: 스펙을 직접 쓴다

- **WHEN** `PUT /vms/{key}`로 `serial` 없는 디스크 줄을 더한다
- **THEN** 서버는 serial을 채우지 않는다

### Requirement: serial과 WWN은 꼴이 맞고 한 VM 안에서 겹치지 않는다

API는 디스크 `serial`이 1~20자의 `[A-Za-z0-9._-]`가 아니거나, `wwn`이 첫 자리가 5인 NAA-5 16진수 문자열이 아니거나, SATA 디스크에 `wwn`이
있으면 400으로, 한 VM의 두 디스크가 같은 `serial`이나 같은 `wwn`을 가지면 400 `disk_id_conflict`로 거절해야 한다(SHALL).

#### Scenario: 틀린 꼴

- **WHEN** scsi 디스크에 serial `a,b`, WWN `0x6000000000000001`, 숫자 WWN `5`를 각각 준다
- **THEN** 셋 다 400이다

#### Scenario: SATA 디스크의 WWN

- **WHEN** SATA 디스크에 `wwn: "0x5000000000000001"`을 준다
- **THEN** 400이다. serial만 주면 받는다

#### Scenario: WWN의 표기

- **WHEN** WWN을 `5abcdef012345678`이나 `0X5ABCDEF012345678`로 준다
- **THEN** 둘 다 받고 `0x`와 소문자 16자리로 돌려준다

#### Scenario: 같은 serial

- **WHEN** scsi 디스크와 virtio-blk 디스크에 모두 serial `same`을 준다
- **THEN** 400 `disk_id_conflict`다

#### Scenario: 같은 WWN

- **WHEN** scsi 디스크 둘에 모두 WWN `0x5000000000000009`를 준다
- **THEN** 400 `disk_id_conflict`다

### Requirement: 게스트는 디스크 장치에서 serial과 WWN을 본다

드라이버는 디스크 줄에 `serial`이 있으면 디스크 장치에 그 serial을 달고 `wwn`은 scsi 디스크에만 달아야 한다(SHALL).

#### Scenario: scsi 디스크

- **WHEN** serial `a.b_c-1`, WWN `0x50000000000000ff`인 scsi 디스크로 켠다
- **THEN** 장치 인자에 `serial=a.b_c-1,wwn=0x50000000000000ff`가 붙는다

#### Scenario: virtio-blk 디스크의 WWN

- **GIVEN** API가 virtio-blk 디스크의 `wwn`을 받아 저장했다
- **WHEN** 그 디스크로 켠다
- **THEN** serial만 달리고 WWN은 게스트에 보이지 않는다

#### Scenario: 둘 다 없는 디스크

- **WHEN** serial도 WWN도 없는 디스크로 켠다
- **THEN** 장치 인자에 아무것도 더하지 않는다

### Requirement: 읽기 전용 디스크는 QEMU가 읽기 전용으로 연다

드라이버는 `read_only`인 디스크를 켤 때든 실행 중 붙일 때든 읽기 전용으로 열어야 한다(SHALL).

#### Scenario: 읽기 전용으로 붙인다

- **WHEN** `{"volume": "pv-b", "bus": "virtio-blk", "serial": "pvb", "read_only": true}`로 붙인다
- **THEN** 200이고 `disk.read_only`가 참이다
- **AND** QEMU의 그 블록 장치는 `read-only`로 보인다

### Requirement: SATA 디스크는 q35에서만, 다른 드라이브와 합쳐 여섯까지 켠다

노드는 SATA 디스크를 q35 VM에서만, CD-ROM·cloud-init·게스트 도구 드라이브와 합쳐 여섯까지만 켜고, API는 그런 드라이브가 있는 q35 VM의
스펙이 여섯을 넘으면 400으로 거절해야 한다(SHALL).

#### Scenario: CD-ROM 드라이브가 있는 q35 VM

- **GIVEN** q35 VM에 SATA 디스크 넷과 CD-ROM 드라이브 둘이 있다
- **WHEN** cloud-init을 더한다
- **THEN** 400이고 문구는 `q35 has 6 SATA ports: 4 SATA disks, 2 CD-ROM drives and the cloud-init drive do not fit`이다
- **AND** cloud-init이 없으면 합쳐 여섯이라 받는다

#### Scenario: SATA 디스크 일곱

- **GIVEN** CD-ROM도 cloud-init도 없는 q35 VM이다
- **WHEN** 노드가 SATA 디스크 일곱으로 켠다
- **THEN** QEMU를 띄우지 않고 오류는 `at most 6 SATA devices (SATA disks, CD-ROM drives and the cloud-init drive) are supported`다

#### Scenario: virt VM

- **WHEN** 노드가 SATA 디스크가 있는 `virt` VM을 켠다
- **THEN** QEMU를 띄우지 않고 오류는 `SATA disks require the q35 machine type`이다

### Requirement: scsi 디스크는 컨트롤러의 LUN이고 핫플러그 포트를 쓰지 않는다

노드는 scsi 디스크를 VM에 하나뿐인 virtio-scsi 컨트롤러의 LUN으로 달고 핫플러그 포트를 배정하지 않아야 한다(SHALL).

#### Scenario: 실행 중 LUN 둘을 붙인다

- **GIVEN** `scsi_controller`를 켜고 시작한 VM이다
- **WHEN** scsi 디스크 `pv-a`와 `pv-b`를 붙인다
- **THEN** 기록의 `layout.disk_ports`는 포트 없음(255) 둘이다

#### Scenario: 남은 포트가 없다

- **GIVEN** 컨트롤러를 두고 켠 VM에 빈 핫플러그 포트가 없다
- **WHEN** scsi 디스크와 virtio-blk 디스크를 붙인다
- **THEN** scsi는 붙고 virtio-blk는 409 `hotplug_unavailable`이다

### Requirement: 컨트롤러는 VM을 켤 때만 생긴다

API는 virtio-scsi 컨트롤러 없이 켠 실행 중 VM에 scsi 디스크를 붙이는 요청을 409 `hotplug_unavailable`로 거절하고,
노드는 핫플러그 배치로 켠 VM에서 컨트롤러를 둘지(`scsi_controller`가 참이거나 scsi 디스크가 있는지)가 바뀌면 다음 재시작 때 적용할 변경으로 남겨야 한다(SHALL).

#### Scenario: 컨트롤러 없이 켠 VM

- **WHEN** 컨트롤러 없이 켠 `node-a`에 `{"volume": "pv-a", "bus": "scsi"}`로 붙인다
- **THEN** 409 `hotplug_unavailable`이고 문구는 `scsi_controller`를 켜고 한 번 다시 켜라고 한다

#### Scenario: 실행 중 컨트롤러를 켠다

- **WHEN** 그 VM의 `scsi_controller`를 참으로 바꾼다
- **THEN** Task `vm-hotplug`는 성공하고 `status.hardware.pending`에 `scsi_controller`의 `off` → `on`이 남는다

#### Scenario: 하나뿐인 scsi 디스크를 뗀다

- **GIVEN** `scsi_controller`를 켜지 않고 scsi 디스크 하나를 달아 켠 VM이다
- **WHEN** 실행 중 그 디스크를 뗀다
- **THEN** Task `vm-hotplug`는 성공하고 `status.hardware.pending`에 `scsi_controller`의 `on` → `off`가 남는다

### Requirement: 실행 중에는 핫플러그 Task로 적용한다

API는 실행 중인 VM의 디스크 목록을 바꾸는 붙이기·떼기가 이중화 편집 검사와 핫플러그 검사를 통과하면 `vm-hotplug` Task 생성을 시도하고 성공하면 그 id를 답의 `task`와 응답 헤더 `orbivisor-task`에 담아야 한다(SHALL).

#### Scenario: 실행 중 붙인다

- **GIVEN** 이중화 편집 제한이 없는 `node-a`가 핫플러그를 지원하는 상태로 실행 중이다
- **WHEN** `node-a`에 `pv-a`를 붙인다
- **THEN** 200이고 `task`와 머리 `orbivisor-task`가 같은 id다
- **AND** Task가 성공하면 `status.hardware.disks` 끝에 `pv-a`가 있다

#### Scenario: 다 붙은 뒤 다시 부른다

- **WHEN** `node-a`에서 `pv-a`를 붙이는 Task가 끝난 뒤 같은 요청을 다시 보낸다
- **THEN** 200이고 `task`가 없다

#### Scenario: 이중화 중인 VM에 새 디스크를 붙인다

- **GIVEN** 실행 중인 VM에 `spec.ft`와 디스크 하나가 있고 `pv-a`는 이중화 조건을 만족하는 준비된 일반 볼륨이다
- **WHEN** `pv-a`를 두 번째 디스크로 붙인다
- **THEN** 핫플러그 여부를 판단하기 전에 409 `ft_active`로 거절하고 디스크 목록을 저장하거나 Task를 만들지 않는다

### Requirement: 실행 중 virtio-blk는 빈 핫플러그 포트가 있어야 하고 SATA는 붙지 않는다

API는 실행 중인 VM에 붙이는 virtio-blk 디스크가 쓸 빈 핫플러그 포트가 없거나 VM을 핫플러그 배치 없이 켰으면 409 `hotplug_unavailable`로, SATA 디스크를 붙이면 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 포트 여덟 개를 다 썼다

- **GIVEN** 실행 중 붙인 NIC 여덟 개가 포트를 다 쓴다
- **WHEN** virtio-blk 디스크를 붙인다
- **THEN** 409 `hotplug_unavailable`이고 문구에 `no free hotplug port (8 in use)`가 있다

#### Scenario: 핫플러그 배치 없이 켰다

- **WHEN** 배치 없이 켠 VM에 디스크를 붙인다
- **THEN** 409 `hotplug_unavailable`이고 문구는 한 번 다시 켜라고 한다

#### Scenario: SATA 디스크

- **WHEN** 실행 중인 VM에 `sata` 디스크를 붙인다
- **THEN** 409 `vm_running`이고 문구는 `SATA disks cannot be added while the VM is running`으로 시작한다

### Requirement: 실행 중 붙이는 디스크의 부팅 순서는 쓰는 중인 순서와 겹치지 않는다

API는 실행 중 붙이는 디스크의 `boot_order`가 도는 QEMU의 디스크나 CD-ROM이 실제로 쓰는 순서와 같으면 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: CD-ROM이 자동으로 받은 순서와 겹친다

- **GIVEN** 켤 때 디스크 1, `cdrom0` 2, `cdrom1` 3으로 순서가 정해졌다
- **WHEN** `boot_order: 2`인 디스크를 붙인다
- **THEN** 409 `vm_running`이고 문구에 `boot_order 2 is already used by cdrom0`이 있다
- **AND** `boot_order: 9`면 붙는다

### Requirement: 떼기는 그 줄만 빼고 볼륨을 남긴다

API는 `DELETE /vms/{key}/disks/{volume}`을 받으면 그 볼륨의 디스크 줄을 스펙에서 빼 200과 뺀 줄 `disk`로 답하고, 스펙에도 도는 QEMU에도 없으면 204로 답해야 한다(SHALL).

#### Scenario: 꺼진 VM에서 뗀다

- **GIVEN** 꺼진 VM에 `pv-a`가 붙어 있다
- **WHEN** 볼륨 id로 뗀다
- **THEN** 200이고 `disk.volume`은 `pv-a`이며 `task`가 없다
- **AND** 볼륨 `pv-a`는 남아 있다

#### Scenario: 이미 뗀 볼륨과 없는 볼륨

- **WHEN** `pv-a`를 다시 떼고, 없는 이름 `no-such-volume`도 뗀다
- **THEN** 둘 다 204다

#### Scenario: 감사 기록

- **WHEN** `pv-a`를 뗀다
- **THEN** 감사 설명은 `vm disk detach k8s-w1 pv-a`다

### Requirement: 실행 중에는 실행 중 붙인 디스크와 scsi 디스크만 뗀다

API는 실행 중인 VM에서 실행 중 붙인 디스크와 scsi 디스크는 목록 가운데에서도 떼고, 켤 때 단 virtio-blk·SATA 디스크의 떼기는 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 가운데 LUN을 뗀다

- **GIVEN** 실행 중 `pv-a`, `pv-b`, `pv-c`를 scsi로 붙였다
- **WHEN** `pv-b`를 뗀다
- **THEN** Task가 성공하고 도는 디스크는 `boot`, `pv-a`, `pv-c`다

#### Scenario: 켤 때 단 scsi 디스크

- **GIVEN** 켤 때 scsi 디스크 `boot-lun`이 있었다
- **WHEN** 실행 중 `boot-lun`을 뗀다
- **THEN** 받는다

#### Scenario: 켤 때 단 virtio-blk 디스크

- **WHEN** 실행 중인 VM에서 `boot`를 뗀다
- **THEN** 409 `vm_running`이고 Task를 만들지 않는다

#### Scenario: 떼고 나면 볼륨이 꺼지고 포트가 빈다

- **GIVEN** 실행 중 virtio-blk 디스크 `data`를 붙여 `layout.disk_ports`가 `[0]`이다
- **WHEN** `data`를 떼는 Task가 성공한다
- **THEN** 노드는 볼륨 `data`를 끄고 `layout.disk_ports`는 빈다

#### Scenario: 실행 중 붙인 뒤 VM을 껐다 켰다

- **GIVEN** 실행 중 virtio-blk 디스크 `data`를 붙인 뒤 VM을 껐다 켰다
- **WHEN** 실행 중 `data`를 뗀다
- **THEN** 이제 켤 때 단 디스크이므로 409 `vm_running`이다

### Requirement: 실행 중에는 남는 디스크의 차례와 내용을 바꾸지 않는다

API는 실행 중인 VM의 스펙 바꾸기가 남는 디스크의 차례, 버스, serial, 부팅 순서 가운데 하나라도 바꾸면 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 차례를 바꾼다

- **GIVEN** 실행 중 `data`와 `extra`를 붙였다
- **WHEN** 둘의 차례를 바꿔 `PUT /vms/{key}`를 보낸다
- **THEN** 409 `vm_running`이고 문구에 `cannot reorder the disks`가 있다

#### Scenario: serial이나 부팅 순서를 바꾼다

- **WHEN** 붙어 있는 디스크의 `serial`이나 `boot_order`를 바꾼다
- **THEN** 409 `vm_running`이고 문구에 `cannot change disk`가 있다

### Requirement: 가운데 디스크를 떼도 뒤 디스크의 번호는 그대로다

노드는 VM이 도는 동안 가운데 디스크를 뗀 뒤에도 남은 디스크의 QEMU 번호와 LUN을 그대로 두고, 다음에 붙이는 디스크에는 마지막 디스크의 번호 다음을 줘야 한다(SHALL).

#### Scenario: 떼고 다시 붙인다

- **GIVEN** 번호 0~3인 디스크 넷 가운데 번호 2를 뗐다
- **WHEN** 디스크를 하나 더 붙인다
- **THEN** 떼고 난 `layout.disk_slots`는 `[0, 1, 3]`이고, 붙인 뒤에는 `[0, 1, 3, 4]`다

#### Scenario: VM을 껐다 켠다

- **GIVEN** 가운데를 떼어 `layout.disk_slots`가 `[0, 1, 3]`이다
- **WHEN** VM을 껐다 켠다
- **THEN** `layout.disk_slots`는 비고, 디스크의 번호와 LUN은 목록 순번 0, 1, 2로 돌아간다

### Requirement: 붙이지 못한 디스크는 스펙에서 빠진다

노드는 실행 중 디스크를 붙이지 못하면 Task를 실패로 끝내고 스펙의 디스크 목록을 도는 장치에 맞게 되돌리며,
QEMU가 같은 이름의 장치가 이미 있다고 답한 때가 아니면 그 볼륨을 꺼야 한다(SHALL).

#### Scenario: QEMU가 붙이기를 거절한다

- **WHEN** 실행 중 `data`를 붙이는 Task에서 QEMU가 오류를 낸다
- **THEN** Task의 오류는 `disk "data" was not added: `로 시작하고 `; the change was undone`으로 끝난다
- **AND** 스펙의 디스크에 `data`가 없다

#### Scenario: QEMU가 떼기를 거절한다

- **WHEN** 떼는 Task에서 QEMU가 떼기 명령을 오류로 거절한다
- **THEN** Task가 실패하고 뗀 디스크 줄이 스펙에 되돌아온다

#### Scenario: Task 도중 VM이 다시 켜졌다

- **WHEN** 붙이는 Task가 도는 동안 VM이 다시 켜져 pid가 바뀐다
- **THEN** Task는 실패하고 스펙을 되돌리지 않는다

#### Scenario: 노드가 쓸 수 없는 볼륨

- **GIVEN** 볼륨 `data`의 풀 `san`을 VM이 도는 노드에서 쓰지 않는다
- **WHEN** 실행 중 `data`를 붙인다
- **THEN** 요청은 200이고 `task`가 있다
- **AND** Task의 오류는 `disk "data" was not added: storage pool "san" is not available on this node; the change was undone`이고 스펙에 `data`가 없다
- **AND** `data`의 늘리기·평탄화·옮기기 Task가 돌고 있을 때도 요청은 200이고 Task가 같은 꼴로 실패한다

### Requirement: 게스트가 내려 주지 않은 디스크는 떼는 중으로 남는다

노드는 게스트가 시간 제한(기본 60초) 안에 디스크를 내려 주지 않으면 Task를 실패로 끝내고, 스펙에서는 뺀 채로 그 장치를 `status.hardware.unplugging`에 남겨야 한다(SHALL).

#### Scenario: 시간 안에 내려 주지 않는다

- **WHEN** 실행 중 붙인 `data`를 떼는데 게스트가 내려 주지 않는다
- **THEN** Task의 오류에 `the guest did not release it within`이 있고 스펙에는 `data`가 없다
- **AND** `unplugging`은 `disk1-dev`이고 `pending`에 이유 `failed`인 항목이 남는다

#### Scenario: 그동안 볼륨을 다룬다

- **WHEN** 떼는 중인 `data`를 지우거나 늘리거나, `data`를 디스크로 적은 다른 VM을 `POST /vms`로 만든다
- **THEN** 모두 409 `volume_in_use`이고 문구에 `still being released by VM "web"`이 있다

#### Scenario: 그동안 디스크 목록을 바꾼다

- **WHEN** 떼는 중인 VM에 디스크를 붙인다
- **THEN** 409 `vm_busy`다

### Requirement: 떼는 중인 디스크를 다시 떼면 떼기를 이어 한다

API는 실행 중인 VM의 스펙에는 없지만 도는 QEMU가 쥔 볼륨의 떼기를 받으면 200으로 끝나지 않은 Task `vm-hotplug`를, 없으면 새로 만든 Task를 `task`에 담아 답해야 한다(SHALL).

#### Scenario: 게스트가 내려 준 뒤 다시 부른다

- **GIVEN** `pv-a`가 떼는 중으로 남아 있고, 이제 게스트가 내려 줄 수 있다
- **WHEN** `pv-a`를 다시 뗀다
- **THEN** 200이고 Task가 성공하면 `unplugging`이 빈다
- **AND** 한 번 더 부르면 204다

#### Scenario: 감사 기록

- **WHEN** 떼는 중인 `pv-a`를 다시 뗀다
- **THEN** 감사 설명은 `(retry)`로 끝난다

### Requirement: 다른 작업이 걸린 VM의 디스크는 바꾸지 않는다

API는 디스크 변경 전에 마이그레이션·클러스터 간 이동·스냅샷 생성과 되돌리기·복제·백업·템플릿 되돌리기 중이면 409 `vm_busy`로 거절하고, 스펙 검증과 이중화 편집 검사를 통과한 뒤에는 실행 중 핫플러그 경로에서 전원·핫플러그·디스크 크기 변경·평탄화 작업과의 충돌을, 끄면서 바꾸는 경로에서는 앞선 핫플러그가 끝났는지를 확인해야 한다(SHALL).

#### Scenario: 앞의 핫플러그가 끝나지 않았다

- **GIVEN** 이중화 편집 제한이 없는 실행 중인 VM에 `pv-a`를 붙이는 Task가 돌고 있다
- **WHEN** 같은 VM에 `pv-b`를 붙인다
- **THEN** 409 `vm_busy`다

#### Scenario: 켜지는 중

- **GIVEN** 이중화 편집 제한이 없는 VM의 `phase`가 `starting`이다
- **WHEN** 디스크를 붙인다
- **THEN** 409 `vm_busy`다

#### Scenario: 켜져 있어야 하지만 QEMU가 없다

- **GIVEN** 이중화 편집 제한이 없고 전원은 `running`인데 켜기에 실패해 QEMU가 없고 전원 Task도 없는 VM이다
- **WHEN** 디스크를 더한다
- **THEN** 409 `vm_running`이다

#### Scenario: 끄기를 받아 꺼지는 중

- **GIVEN** 이중화 편집 제한이 없는 VM이 끄기를 받아 `spec.power`는 `stopped`지만 QEMU가 아직 돌고, 끝나지 않은 핫플러그 Task는 없다
- **WHEN** 볼륨 `data`를 붙인다
- **THEN** 200이고 `task`가 없으며 스펙의 디스크 목록에 `data`가 더해진다
- **AND** 도는 QEMU의 디스크는 그대로이고 다음에 켤 때 `data`를 단다
- **AND** 끄기와 디스크 추가를 한 `PUT`으로 보내거나 재시작 Task가 VM을 끄느라 `spec.power`를 `stopped`로 바꾼 동안에도 같다

#### Scenario: 붙은 디스크를 평탄화하는 중

- **GIVEN** 이중화 편집 제한이 없는 실행 중인 VM에 붙은 디스크의 `volume-flatten` Task가 끝나지 않았다
- **WHEN** 다른 볼륨을 붙인다
- **THEN** 409 `vm_busy`이고 문구에 `is being flattened`가 있다

#### Scenario: 게스트 도구 설치 중

- **WHEN** 대상 VM의 `vm-template-tools` 작업이 끝나기 전에 디스크 변경을 요청한다
- **THEN** 다른 조건이 맞아도 409 `vm_busy`다

#### Scenario: 이중화한 VM을 켜는 동안 디스크 변경

- **GIVEN** `spec.ft`가 있는 VM의 `phase`는 `starting`이고 기존 디스크가 하나이며 마이그레이션이나 스냅샷 등 선행 검사에 걸리는 작업은 없다
- **WHEN** 이중화 조건에 맞는 두 번째 디스크를 붙인다
- **THEN** 시작·정지 상태와 앞선 핫플러그 Task를 검사하기 전에 409 `ft_active`로 거절한다

#### Scenario: 전원 또는 볼륨 작업이 남아 있다

- **GIVEN** 이중화 편집 제한이 없는 실행 중인 VM의 `spec.power`는 `running`이다
- **WHEN** 재시작 등 전원 Task가 끝나지 않았거나 기존 디스크의 `volume-resize`가 진행 중일 때 디스크를 더한다
- **THEN** 409 `vm_busy`다

### Requirement: 디스크 목록이 고정된 VM에는 붙이거나 떼지 않는다

API는 템플릿·라이브 복원·내보내기로 디스크 목록이 고정된 VM과 이중화 편집 제한이 있는 VM에서 디스크를 추가하거나 제거하는 요청을 409로 거절해야 한다(SHALL).

#### Scenario: 템플릿

- **WHEN** 템플릿에 디스크를 붙이거나 뗀다
- **THEN** 409 `vm_is_template`이다

#### Scenario: 라이브 복원 중

- **GIVEN** VM이 라이브 복원 중이다
- **WHEN** 디스크를 붙인다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 내보내는 중

- **WHEN** `vm-export` Task가 끝나기 전에 디스크 목록을 바꾼다
- **THEN** 409 `vm_exporting`이다

#### Scenario: 이중화한 VM의 마지막 디스크

- **GIVEN** `spec.ft`가 있는 VM `web`의 디스크는 `a` 하나뿐이고 다른 작업이 없다
- **WHEN** `a`를 떼어 목록을 비운다
- **THEN** 스펙 검증에서 409 `ft_conflict`가 발생하고 `details.conflicts`에 `no_disks`가 있다
- **AND** 대신 이중화와 함께 쓸 수 있는 디스크 `b`를 추가하면 스펙 검증은 통과하지만 편집 검사에서 409 `ft_active`로 거절한다

### Requirement: 디스크 권한만으로 붙이고 뗀다

API는 붙이기·떼기에 그 VM의 `vm.disk`나 `vm.config`를 요구하고, 새로 붙일 때는 볼륨의 `storage.allocate`도 요구해야 한다(SHALL).

#### Scenario: 디스크 권한만 가진 토큰

- **GIVEN** 토큰의 권한이 `vm.disk`와 `storage.allocate`다
- **WHEN** 볼륨을 붙이고 떼고, 같은 VM에 `PUT /vms/{key}`를 보낸다
- **THEN** 붙이기와 떼기는 200이고 `PUT`은 403이다

#### Scenario: 볼륨 권한이 없다

- **GIVEN** 토큰의 권한이 `vm.disk`뿐이다
- **WHEN** 볼륨을 붙인다
- **THEN** 403이다. 떼기는 VM의 권한만 본다

#### Scenario: 디스크 권한이 없다

- **GIVEN** 토큰의 권한이 `vm.power`뿐이다
- **WHEN** 디스크를 뗀다
- **THEN** 403이다

#### Scenario: 내장 역할

- **WHEN** 내장 역할의 권한을 본다
- **THEN** `vm.disk`는 `operator`에 있고 `viewer`에 없다

#### Scenario: 볼 수 없는 VM과 볼륨

- **WHEN** 볼 수 없는 VM에 붙이거나, 어느 VM도 쓰지 않는 볼 수 없는 볼륨을 붙인다
- **THEN** 둘 다 403이 아니라 404다

### Requirement: 모든 노드가 붙이기 기능을 알릴 때만 받는다

API는 `disk-attach`를 알리지 않은 노드가 있으면 붙이기·떼기 끝점, 읽기 전용 디스크, 실행 중에 가운데 디스크나 켤 때 단 scsi 디스크를 빼는
스펙, 권한 `vm.disk`를 담은 역할과 토큰 범위를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판의 끝점

- **GIVEN** `disk-attach`를 알리지 않은 노드가 있다
- **WHEN** 디스크를 붙이거나 뗀다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 섞인 판의 스펙 바꾸기

- **GIVEN** 같은 클러스터의 실행 중 VM에 scsi 디스크 여럿을 붙였다
- **WHEN** `PUT /vms/{key}`로 가운데 디스크를 빼고, 따로 마지막 디스크를 뺀다
- **THEN** 가운데는 409 `cluster_upgrading`이고 마지막은 200이다

#### Scenario: 역할 만들기

- **WHEN** 권한이 `vm.disk`인 역할을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 모든 노드가 식별자 기능을 알릴 때만 새 디스크 칸을 받는다

API는 `disk-ids`를 알리지 않은 노드가 있으면 디스크의 `serial`·`wwn`·`scsi` 버스나 `scsi_controller`를 쓰는 스펙을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 새 칸을 쓰는 VM

- **GIVEN** `disk-ids`를 알리지 않은 노드가 있다
- **WHEN** scsi 디스크와 serial을 적어 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 새 칸을 쓰지 않는 VM

- **WHEN** 같은 클러스터에서 serial 없는 virtio-blk 디스크로 VM을 만든다
- **THEN** 201이고 저장된 디스크 줄에 새 칸이 없다

### Requirement: CLI의 붙이기와 떼기는 끝점을 부르고 Task를 기다린다

CLI는 `vm disk attach`와 `vm disk detach`로 붙이기·떼기 끝점을 부르고, `--no-wait`가 없으면 답의 Task가 끝날 때까지 기다려야 한다(SHALL).

#### Scenario: 붙이기 본문

- **WHEN** `vm disk attach k8s-w1 pvc-1 --bus scsi --read-only`를 실행한다
- **THEN** 본문은 `{"volume": "pvc-1", "bus": "scsi", "read_only": true}`이고 주지 않은 serial·WWN은 보내지 않는다

#### Scenario: Task가 실패한다

- **WHEN** 기다리던 Task가 실패한다
- **THEN** 명령은 Task의 오류로 실패하고 붙였다는 줄을 출력하지 않는다

#### Scenario: 붙어 있지 않은 볼륨을 뗀다

- **WHEN** `vm disk detach web data`의 답이 204다
- **THEN** `vm web: disk data is not attached`를 출력하고 성공한다

### Requirement: CLI의 더하기와 빼기는 VM 스펙을 고쳐 쓴다

CLI는 `vm disk` 아래 `vm disk add`와 `vm disk remove`에서 VM을 읽어 디스크 목록 끝에 한 줄을 더하거나 그 볼륨의 줄을 빼고 `PUT /vms/{key}`로
쓰며, `--no-wait`가 없으면 서버가 만든 Task가 끝날 때까지 기다려야 한다(SHALL).

#### Scenario: SATA 디스크를 더한다

- **WHEN** `vm disk add web cd --bus sata --boot-order 2`를 실행한다
- **THEN** 목록 끝에 `{"volume": "cd", "bus": "sata", "boot_order": 2}`가 붙고 serial은 없다

#### Scenario: 없는 디스크를 뺀다

- **WHEN** 붙어 있지 않은 `logs`를 `vm disk remove web logs`로 뺀다
- **THEN** `VM web has no disk on volume logs`로 실패한다

#### Scenario: 볼륨 id나 이미 붙은 볼륨을 더한다

- **WHEN** `vm disk add web`에 볼륨 id를 주거나 이미 붙은 `data`를 준다
- **THEN** 서버의 400으로 실패하고 문구는 앞이 `volume "<id>" not found`, 뒤가 `volume "data" is attached more than once`다

#### Scenario: VM이 바쁘거나 그새 바뀌었다

- **WHEN** 쓰기가 409 `vm_busy`나 `revision_mismatch`로 거절된다
- **THEN** `vm_busy`면 1초마다 서른 번까지, `revision_mismatch`면 쉬지 않고 세 번까지 VM을 다시 읽어 쓴다
- **AND** `vm disk attach`와 `vm disk detach`는 다시 하지 않고 바로 실패한다

### Requirement: 웹은 실행 중 마지막에 붙인 디스크만 빼게 한다

웹 VM 편집 화면은 핫플러그 배치로 켠 실행 중 VM에서 새로 더한 행과 실행 중 붙인 마지막 디스크만 뺄 수 있게 하고 새 행의 SATA 버스를 막아야 한다(SHALL).

#### Scenario: 저장된 디스크 셋

- **GIVEN** 켤 때 단 디스크 하나와 실행 중 붙인 디스크 둘이 있다
- **WHEN** 편집 화면을 연다
- **THEN** 마지막 디스크만 빼기 단추가 열려 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 붙이기는 디스크 목록 끝에 한 줄을 더한다 | `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-api/src/vms.rs::write_spec` | `crates/orbivisor-api/tests/vm_disks.rs::disks_attach_and_detach_idempotently_on_a_stopped_vm` | 시험 |
| 준비된 디스크 볼륨만 붙인다 | `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::deleting_volumes` `crates/orbivisor-api/src/containers.rs::check_volume` `crates/orbivisor-api/src/volumes.rs::check_not_injecting` `crates/orbivisor-api/src/ft_api.rs::check_attach` `crates/orbivisor-api/src/ft_api.rs::keeper` `crates/orbivisor-api/src/tasks/ft_protect.rs::held` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` | `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` `crates/orbivisor-api/tests/ft_api.rs::a_replica_volume_cannot_be_attached` | 시험 |
| 다른 VM이 쓰는 볼륨이면 그 VM을 알려 준다 | `crates/orbivisor-api/src/vm_disks.rs::check_not_elsewhere` `crates/orbivisor-api/src/vms.rs::vm_uses_volume` | `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` `crates/orbivisor-api/tests/vm_disks.rs::a_held_detach_is_retried_by_calling_again` | 시험 |
| 같은 붙이기를 거듭하면 바꾸지 않는다 | `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-api/src/vm_disks.rs::hotplug_task` | `crates/orbivisor-api/tests/vm_disks.rs::disks_attach_and_detach_idempotently_on_a_stopped_vm` `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` | 시험 |
| 버스를 주지 않으면 컨트롤러가 있는지로 정한다 | `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-types/src/vm.rs::wants_scsi_controller` | `crates/orbivisor-api/tests/vm_disks.rs::disks_attach_and_detach_idempotently_on_a_stopped_vm` | 시험 |
| 주지 않은 serial과 WWN은 볼륨 id에서 만든다 | `crates/orbivisor-api/src/vm_disks.rs::default_serial` `crates/orbivisor-api/src/vm_disks.rs::default_wwn` | `crates/orbivisor-api/src/vm_disks.rs::default_ids_come_from_the_volume_id` `crates/orbivisor-api/src/vm_disks.rs::volumes_made_in_the_same_millisecond_get_different_ids` | 시험 |
| serial과 WWN은 꼴이 맞고 한 VM 안에서 겹치지 않는다 | `crates/orbivisor-types/src/vm.rs::validate_disk_ids` `crates/orbivisor-types/src/vm.rs::valid_disk_serial` `crates/orbivisor-types/src/vm.rs::Wwn` `crates/orbivisor-api/src/cpu.rs::validation_error` | `crates/orbivisor-types/src/vm.rs::disk_ids_are_validated` `crates/orbivisor-types/src/vm.rs::wwn_parses_hex_with_or_without_prefix` `crates/orbivisor-api/tests/vm_disks.rs::disk_ids_are_validated_and_need_the_feature` | 시험 |
| 게스트는 디스크 장치에서 serial과 WWN을 본다 | `crates/orbivisor-qemu/src/cmdline.rs::disk_ids` `crates/orbivisor-driver/src/qemu.rs::add_disk` | `crates/orbivisor-qemu/src/cmdline.rs::disk_ids_only_put_a_wwn_on_scsi_disks` `crates/orbivisor-driver/tests/qemu_driver.rs::scsi_luns_are_hotplugged_without_root_ports` | 시험 |
| 읽기 전용 디스크는 QEMU가 읽기 전용으로 연다 | `crates/orbivisor-qemu/src/cmdline.rs::build_cmdline` `crates/orbivisor-driver/src/qemu.rs::add_disk` | `crates/orbivisor-driver/tests/qemu_driver.rs::disk_numbers_survive_a_middle_removal_and_read_only_disks` `crates/orbivisor-api/tests/vm_disks.rs::disks_attach_and_detach_idempotently_on_a_stopped_vm` | 시험 |
| SATA 디스크는 q35에서만, 다른 드라이브와 합쳐 여섯까지 켠다 | `crates/orbivisor-qemu/src/cmdline.rs::check_compat` `crates/orbivisor-types/src/vm.rs::validate` `crates/orbivisor-types/src/vm.rs::Q35_SATA_PORTS` | `crates/orbivisor-qemu/src/cmdline.rs::rejects_incompatible_combinations` `crates/orbivisor-qemu/src/cmdline.rs::sata_ports_and_cdrom_limits` `crates/orbivisor-types/src/vm.rs::validate_checks_cdrom_count_and_sata_ports` | 시험 |
| scsi 디스크는 컨트롤러의 LUN이고 핫플러그 포트를 쓰지 않는다 | `crates/orbivisor-types/src/hotplug.rs::plan_devices` `crates/orbivisor-types/src/runtime.rs::NO_PORT` `crates/orbivisor-qemu/src/cmdline.rs::SCSI_CONTROLLER` | `crates/orbivisor-types/src/hotplug.rs::scsi_disks_need_the_controller_but_no_port` `crates/orbivisor-api/tests/vm_disks.rs::scsi_luns_are_hot_added_on_the_controller` `crates/orbivisor-driver/tests/qemu_driver.rs::scsi_luns_are_hotplugged_without_root_ports` | 시험 |
| 컨트롤러는 VM을 켤 때만 생긴다 | `crates/orbivisor-types/src/hotplug.rs::plan_devices` `crates/orbivisor-api/src/vms.rs::device_error` `crates/orbivisor-types/src/hotplug.rs::changes` | `crates/orbivisor-api/tests/vm_disks.rs::scsi_luns_are_hot_added_on_the_controller` `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` `crates/orbivisor-types/src/hotplug.rs::the_scsi_controller_changes_at_the_next_restart` | 시험 |
| 실행 중에는 핫플러그 Task로 적용한다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::start_hotplug` `crates/orbivisor-api/src/vm_disks.rs::task_of` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/vm_disks.rs::attach_disk` `crates/orbivisor-api/src/vm_disks.rs::detach_disk` | `crates/orbivisor-api/tests/vm_disks.rs::luns_are_detached_from_the_middle_of_a_running_vm` | 시험 |
| 실행 중 virtio-blk는 빈 핫플러그 포트가 있어야 하고 SATA는 붙지 않는다 | `crates/orbivisor-types/src/hotplug.rs::plan_devices` `crates/orbivisor-types/src/runtime.rs::HOTPLUG_PORTS` `crates/orbivisor-api/src/vms.rs::device_error` | `crates/orbivisor-api/tests/hotplug.rs::put_refuses_nic_changes_and_a_ninth_device` `crates/orbivisor-api/tests/hotplug.rs::put_adds_and_removes_disks_at_the_end_only` `crates/orbivisor-api/tests/hotplug.rs::put_without_hotplug_keeps_the_old_rules` | 시험 |
| 실행 중 붙이는 디스크의 부팅 순서는 쓰는 중인 순서와 겹치지 않는다 | `crates/orbivisor-api/src/vms.rs::check_hot_boot_order` | `crates/orbivisor-api/tests/hotplug.rs::a_hot_disk_boot_order_must_not_take_a_running_cdrom_bootindex` | 시험 |
| 떼기는 그 줄만 빼고 볼륨을 남긴다 | `crates/orbivisor-api/src/vm_disks.rs::detach_disk` | `crates/orbivisor-api/tests/vm_disks.rs::disks_attach_and_detach_idempotently_on_a_stopped_vm` | 시험 |
| 실행 중에는 실행 중 붙인 디스크와 scsi 디스크만 뗀다 | `crates/orbivisor-types/src/hotplug.rs::disk_changes` `crates/orbivisor-types/src/hotplug.rs::at_start` `crates/orbivisor-api/src/tasks/hotplug.rs::deactivate` | `crates/orbivisor-api/tests/vm_disks.rs::luns_are_detached_from_the_middle_of_a_running_vm` `crates/orbivisor-types/src/hotplug.rs::disks_are_removed_from_the_middle` `crates/orbivisor-api/tests/hotplug.rs::a_disk_is_added_and_removed` | 시험 |
| 실행 중에는 남는 디스크의 차례와 내용을 바꾸지 않는다 | `crates/orbivisor-types/src/hotplug.rs::disk_changes` | `crates/orbivisor-api/tests/hotplug.rs::put_adds_and_removes_disks_at_the_end_only` `crates/orbivisor-types/src/hotplug.rs::other_disk_changes_are_refused_while_running` `crates/orbivisor-types/src/hotplug.rs::disks_are_removed_from_the_middle` | 시험 |
| 가운데 디스크를 떼도 뒤 디스크의 번호는 그대로다 | `crates/orbivisor-types/src/runtime.rs::HotplugLayout` `crates/orbivisor-api/src/tasks/hotplug.rs::apply` `crates/orbivisor-types/src/hotplug.rs::at_start` | `crates/orbivisor-api/tests/vm_disks.rs::luns_are_detached_from_the_middle_of_a_running_vm` `crates/orbivisor-types/src/hotplug.rs::the_layout_keeps_disk_numbers_after_a_middle_removal` | 시험 |
| 붙이지 못한 디스크는 스펙에서 빠진다 | `crates/orbivisor-api/src/tasks/hotplug.rs::apply` `crates/orbivisor-api/src/tasks/hotplug.rs::undo_devices` `crates/orbivisor-api/src/tasks/hotplug.rs::deactivate` `crates/orbivisor-reconciler/src/resolve.rs::runtime_disk` | `crates/orbivisor-api/tests/hotplug.rs::a_failed_disk_add_is_undone_in_the_spec` `crates/orbivisor-api/tests/hotplug.rs::a_restart_during_the_task_undoes_nothing` | 시험 |
| 게스트가 내려 주지 않은 디스크는 떼는 중으로 남는다 | `crates/orbivisor-api/src/tasks/hotplug.rs::unplugging` `crates/orbivisor-api/src/tasks/hotplug.rs::still_unplugging` `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig` `crates/orbivisor-api/src/vms.rs::volume_in_use` `crates/orbivisord/src/config.rs::hotplug_timeout` | `crates/orbivisor-api/tests/hotplug.rs::a_disk_the_guest_keeps_is_removed_by_the_next_task` `crates/orbivisor-api/tests/hotplug.rs::a_volume_still_being_released_stays_in_use` `crates/orbivisor-api/tests/hotplug.rs::put_waits_for_devices_the_guest_still_holds` `crates/orbivisord/src/config.rs::the_test_section_changes_the_hotplug_timeout_only_in_qemu_builds` | 시험 |
| 떼는 중인 디스크를 다시 떼면 떼기를 이어 한다 | `crates/orbivisor-api/src/vm_disks.rs::detach_disk` `crates/orbivisor-api/src/vms.rs::start_hotplug` | `crates/orbivisor-api/tests/vm_disks.rs::a_held_detach_is_retried_by_calling_again` | 시험 |
| 다른 작업이 걸린 VM의 디스크는 바꾸지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-api/src/vms.rs::check_no_resize_task` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` `crates/orbivisor-api/src/snapshots.rs::check_no_untemplate_task` `crates/orbivisor-api/src/snapshots.rs::check_no_hotplug_task` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` | `crates/orbivisor-api/tests/hotplug.rs::put_on_a_vm_without_qemu_keeps_the_old_rules` `crates/orbivisor-api/tests/hotplug.rs::put_that_stops_the_vm_changes_hardware_for_the_next_start` | 시험 |
| 디스크 목록이 고정된 VM에는 붙이거나 떼지 않는다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/snapshots.rs::check_no_export_task` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` `crates/orbivisor-api/tests/ft_api.rs::only_names_and_power_can_change` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | 시험 |
| 디스크 권한만으로 붙이고 뗀다 | `crates/orbivisor-api/src/vm_disks.rs::require_vm_disk` `crates/orbivisor-api/src/authz/mod.rs::require_volumes` `crates/orbivisor-types/src/authz.rs::VmDisk` | `crates/orbivisor-api/tests/vm_disks.rs::a_token_with_only_vm_disk_attaches_but_cannot_change_the_spec` `crates/orbivisor-types/src/authz.rs::builtin_roles_nest` | 시험 |
| 모든 노드가 붙이기 기능을 알릴 때만 받는다 | `crates/orbivisor-types/src/node.rs::DISK_ATTACH` `crates/orbivisor-api/src/vms.rs::check_middle_removal` `crates/orbivisor-types/src/vm.rs::uses_disk_attach` `crates/orbivisor-api/src/permissions.rs::check_privilege_features` | `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` `crates/orbivisor-api/tests/vm_disks.rs::luns_are_detached_from_the_middle_of_a_running_vm` | 시험 |
| 모든 노드가 식별자 기능을 알릴 때만 새 디스크 칸을 받는다 | `crates/orbivisor-types/src/node.rs::DISK_IDS` `crates/orbivisor-types/src/vm.rs::uses_disk_ids` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/vm_disks.rs::disk_ids_are_validated_and_need_the_feature` | 시험 |
| CLI의 붙이기와 떼기는 끝점을 부르고 Task를 기다린다 | `crates/orbivisorctl/src/cli.rs::disk_attach_body` `crates/orbivisorctl/src/cli.rs::hotplug_result` | `crates/orbivisorctl/src/cli.rs::disk_commands_append_and_remove_disks` `crates/orbivisorctl/src/cli.rs::a_failed_hotplug_task_fails_the_command` | 시험 |
| CLI의 더하기와 빼기는 VM 스펙을 고쳐 쓴다 | `crates/orbivisorctl/src/cli.rs::disk_add_spec` `crates/orbivisorctl/src/cli.rs::disk_remove_spec` `crates/orbivisorctl/src/cli.rs::put_spec` `crates/orbivisorctl/src/cli.rs::SpecRetries` `crates/orbivisorctl/src/cli.rs::hotplug_result` | `crates/orbivisorctl/src/cli.rs::disk_commands_append_and_remove_disks` `crates/orbivisorctl/src/cli.rs::hardware_changes_wait_only_for_a_hotplug_task` `crates/orbivisorctl/src/cli.rs::spec_update_retries_mismatch_and_busy` | 시험 |
| 웹은 실행 중 마지막에 붙인 디스크만 빼게 한다 | `web/src/vms/hotplug.ts::liveRemovable` `web/src/vms/form/DisksSection.tsx::DisksSection` | `web/src/vms/hotplug.test.ts` | 시험 |

## 확인 메모

- **계보**:
  - 계획 54가 실행 중 디스크 붙이기·떼기(끝에서만)와 CLI `vm disk add|remove`를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-05-kubernetes-design.md` 6절·7.1절·7.2절과 계획 88(88-1, 88-2)이 serial·WWN, virtio-scsi 버스와
    컨트롤러, 붙이기·떼기 끝점, 가운데 떼기, 권한 `vm.disk`, 읽기 전용 디스크를 더했다.
- **실기 확인**: 계획 88은 실험실(aarch64 TCG) e2e에서 PVC 쓰기와 다른 노드에 다시 붙이기가 한 번 통과했다고 적었다. "실기 미확인"이라고
  밝힌 동작은 계획 문서를 검색해 찾지 못했다(통독하지 않음).
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` VM 무중단 유형 변경의 표 — 디스크는 "virtio-blk만" 붙이고 "끝에서부터" 떼며 가운데 떼기는 409 `vm_running` —
    코드는 scsi도 붙이고, 실행 중 붙인 디스크와 scsi 디스크는 가운데서도 뗀다.
  - 같은 절의 "한계" — "켤 때 단 디스크·NIC는 실행 중에 뗄 수 없다", "virtio-scsi 디스크 붙이기는 없다" — 코드는 켤 때 단 scsi 디스크를 떼고
    scsi 디스크를 붙인다.
  - 설계 7.2절 — 떼기를 30초 기다리고, 못 받으면 스펙을 되돌리며 오류는 `detach_timeout` — 코드는 60초를 기다리고 스펙은 뗀 채로 두며
    그 오류 코드가 없다.
  - 설계 7.1절 — 컨트롤러 id는 `scsi0` — 코드는 디스크 컨트롤러가 `vscsi0`이고 `scsi0`은 CD-ROM용이다.
  - `web/src/vms/hotplug.ts`의 `liveRemovable` 주석과 웹 안내 문구 `disksLive` — 서버가 가운데 떼기를 받지 않고 virtio-blk만 붙는다 — 서버는
    둘 다 받는다. 웹이 더 좁다.
  - `docs/guide/vms.md` VM 무중단 유형 변경의 표 — "디스크·NIC 합쳐 8개까지" — scsi 디스크는 포트를 쓰지 않아 이 수에 들지 않는다.
  - 설계 7.2절 — 붙이기의 `bus`는 `scsi`와 `virtio-blk` — 코드는 `sata`도 받는다(실행 중이면 409 `vm_running`).
  - 설계 7.2절 — 같은 볼륨·같은 serial이면 200 — 코드는 준 버스와 WWN, `read_only`도 견준다.
  - 설계 7.1절 — `wwn`은 `Option<u64>` — 코드의 JSON은 `"0x…"` 문자열이고 숫자는 400이다.
  - `AttachDiskRequest.wwn`의 API 설명과 CLI `--wwn` 도움말 — scsi만 — 코드는 virtio-blk의 WWN도 받아 저장하고 게스트에는 달지 않는다.
  - CLI 도움말 `vm disk add --boot-order` — 실행 중이면 다음 부팅부터 — 도는 VM이 쓰는 순서와 겹치면 요청이 409 `vm_running`이다.
  - 409 `vm_running`의 문구(`crates/orbivisor-api/src/vms.rs::device_error`) — 끝에 더한 디스크와 NIC만 뗄 수 있다 — 디스크는 가운데서도
    떼고, 켤 때 단 scsi 디스크도 뗀다.
  - CLI 도움말 `vm disk add`의 "virtio-blk만" — 이 명령의 `--bus`는 `virtio-blk`·`sata`이고, scsi는 `vm disk attach`로만 준다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `overlay.disks`와 미준비 사본에 대한 검사 순서, 실행·기동 중인 이중화 VM의 붙이기 거절, 전원·볼륨 작업과의 충돌 순서는 코드로 확인했다. 디스크 추가의 `ft_active`는 일반 `PUT` 시험이, 마지막 디스크의 `no_disks`는 스펙 검사 시험이 단언한다. 전용 붙이기·떼기 경로의 응답은 코드로 확인했다.
  - 다른 작업이 걸린 VM의 디스크는 바꾸지 않는다: 재시작 Task가 끄는 동안의 200(시나리오 "끄기를 받아 꺼지는 중"의 마지막 줄).
  - 붙이기·떼기·다시 떼기의 "감사 기록" 셋.
  - 같은 붙이기를 거듭하면 바꾸지 않는다: "적용하는 Task가 아직 돈다", "읽기 전용으로 붙은 디스크".
  - 버스를 주지 않으면 컨트롤러가 있는지로 정한다: "컨트롤러가 없는 VM", "컨트롤러를 켜고 아직 다시 켜지 않은 VM".
  - 주지 않은 serial과 WWN은 볼륨 id에서 만든다: "스펙을 직접 쓴다".
  - 읽기 전용 디스크는 QEMU가 읽기 전용으로 연다: 200과 `read_only`는 API 시험이, QEMU의 `read-only`는 scsi 디스크로 드라이버 시험이 따로 본다.
  - SATA 디스크는 q35에서만, 다른 드라이브와 합쳐 여섯까지 켠다: HTTP 400(시험은 스펙 검증 함수의 오류와 문구를 본다).
  - 컨트롤러는 VM을 켤 때만 생긴다: "하나뿐인 scsi 디스크를 뗀다"(보류 `on` → `off`는 `scsi_controller`를 끄는 시험만 있다).
  - 실행 중에는 실행 중 붙인 디스크와 scsi 디스크만 뗀다: "실행 중 붙인 뒤 VM을 껐다 켰다".
  - 가운데 디스크를 떼도 뒤 디스크의 번호는 그대로다: "VM을 껐다 켠다".
  - 붙이지 못한 디스크는 스펙에서 빠진다: "QEMU가 떼기를 거절한다", "노드가 쓸 수 없는 볼륨", 같은 이름의 장치가 있을 때 볼륨을 끄지 않는 것.
  - 떼기는 그 줄만 빼고 볼륨을 남긴다: 뗀 뒤 볼륨이 남는지는 시험이 직접 보지 않는다.
  - 다른 작업이 걸린 VM의 디스크는 바꾸지 않는다: "끄기를 받아 꺼지는 중"(시험은 끄기와 디스크 더하기를 한 `PUT`으로 보낸다), "붙은 디스크를
    평탄화하는 중". 앞의 핫플러그와 켜지는 중은 시험이 `PUT`으로 vCPU를 바꿔 본다. 붙이기 끝점으로 `vm_busy`를 단언하는 시험은 없다.
  - 디스크 목록이 고정된 VM에는 붙이거나 떼지 않는다: "라이브 복원 중"과 내보내는 중. 템플릿은 시험이 `PUT`으로 본다.
  - 디스크 권한만으로 붙이고 뗀다: "볼 수 없는 VM과 볼륨", `vm.config`만 가진 토큰의 붙이기.
  - 모든 노드가 붙이기 기능을 알릴 때만 받는다: 읽기 전용 디스크와 토큰 범위의 거절, 켤 때 단 scsi 디스크 떼기의 거절.
  - CLI의 붙이기와 떼기는 끝점을 부르고 Task를 기다린다: "붙어 있지 않은 볼륨을 뗀다".
  - CLI의 더하기와 빼기는 VM 스펙을 고쳐 쓴다: "볼륨 id나 이미 붙은 볼륨을 더한다", `attach`·`detach`가 다시 하지 않는 것.
  - 웹은 실행 중 마지막에 붙인 디스크만 빼게 한다: 새 행의 SATA 막기.
  - `attach_conflicts`는 없는 볼륨의 404를, `a_replica_volume_cannot_be_attached`는 VM 생성 시 준비된 사본과 레이블만 있는 볼륨의 거절을 단언한다. ISO·미준비·삭제 중인 볼륨, 컨테이너 루트와 도구 설치 중인 볼륨의 붙이기 응답은 코드로 확인했다.
- **다루지 않는 것**:
  - 이중화 설정과 보호 상태 전환은 `vm-ft`에서 다룬다.
  - Task `vm-hotplug`의 단계 순서, vCPU·메모리, 보류, `vm hotplug`로 다시 적용 — `vm-hotplug`
  - VM 만들기와 스펙 바꾸기의 공통 규칙(`If-Match`) — `vm-config`, CD-ROM과 부팅 순서 검증 — `install-media`, NIC — `vm-nics`
  - 공유 볼륨을 붙일 때의 거절과 쓰는 VM들의 권한 — `shared-disks`, 볼륨 만들기·늘리기·지우기 — `volumes`, `vm disk move` — `volume-move`
  - 암호화 VM에 붙일 수 있는 볼륨 — `disk-encryption`, 떼는 중인 VM의 마이그레이션 거절 — `live-migration`
  - 울타리 토큰의 붙이기(403 `fence_violation`) — `api-tokens`, 폴더와 권한의 상속 — `effective-permissions`, 할당량 — `folder-quotas`
  - 켜기·끄기, 장치를 바꾼 채 꺼지는 중인 VM의 다시 켜기, VM 상태 글 — `vm-power`, Task의 공통 규칙 — `tasks`, VM 스냅샷 — `vm-snapshots`, 볼륨 스냅샷 — `volume-snapshots`
  - CSI가 끝점을 부르는 방식 — `kubernetes-csi`, 붙이기의 계량 사건 — `usage-metering`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 웹 VM 편집이 디스크의 serial·WWN·읽기 전용과 `scsi_controller`를 버리고 저장한다. 꺼진 VM이면 네 값이 사라지고, 실행 중이면 그런
    디스크가 있는 VM의 저장은 409 `vm_running`이며 `scsi_controller`만 켠 VM은 저장되어 컨트롤러 끄기가 보류로 남는다. 다른 칸도 함께
    버리는 한 뿌리의 문제라 `vm-config`의 남은 의문에 있다.
  - 결함 의심: 붙이기 끝점이 볼륨 권한보다 먼저 다른 VM의 이름을 알려 준다. 지금 동작 — `storage.allocate`를 보기 전에 409의
    `details.vm`과 문구로 볼륨을 쓰는 VM 이름을 돌려주므로, 볼 수 없는 볼륨과 VM의 이름이 드러난다. 같은 순서
    때문에 다른 VM의 CD-ROM에 든 ISO를 붙이면 CD로 붙이라는 400이 아니라 거기서 먼저 떼라는 409다. 의심하는 까닭 — `PUT /vms/{key}`는 권한을
    먼저 보고, ISO도 다른 VM보다 먼저 본다. 앵커 — `crates/orbivisor-api/src/vm_disks.rs::attach_disk`, `crates/orbivisor-api/src/vms.rs::check_attachments`.
  - 결함 의심: 떼는 중인 디스크를 다시 떼는 길이 잠금과 충돌 검사를 건너뛴다. 지금 동작 — `vm_lock` 없이 끝나지 않은 Task를 찾고 없으면 새로
    만들며 마이그레이션·스냅샷 Task를 보지 않는다. 그래서 함께 온 다시 떼기 둘이 Task를 둘 만들 수 있다. 떼는 중인 장치가 있는 VM의
    마이그레이션은 `can_receive`가 따로 거절하므로 영향은 좁다. 의심하는 까닭 — `start_hotplug`의 주석은 `vm_lock` 안에서 부르라고 하고,
    `actions/hotplug`는 잠그고 둘을 다시 본다. 앵커 — `crates/orbivisor-api/src/vm_disks.rs::detach_disk`,
    `crates/orbivisor-api/src/vms.rs::act_on_vm`.
  - 결함 의심: 동시에 온 붙이기 둘 가운데 늦은 쪽이 저장되지 않은 값을 돌려준다. 지금 동작 — 쓰기 직전에는 볼륨 이름만 견주므로, 늦은 요청은
    스펙을 바꾸지 않고도 자기가 보낸 버스·serial을 `task` 없이 200으로 돌려준다. 함께 온 떼기의 늦은 쪽도 도는 Task의 id를 받지 못한다. 의심하는 까닭 — 먼저 확인하는 길은 값이 다르면 409이고
    도는 Task를 돌려준다. 앵커 — `crates/orbivisor-api/src/vm_disks.rs::attach_disk`.
  - 결함 의심: 쓴 핫플러그 포트 수에 scsi 디스크가 들어간다. 지금 동작 — CLI `vm get`과 웹이 `disk_ports`의 길이를 세어 포트를 쓰지 않는
    LUN(255)도 쓴 포트로 보인다. 앵커 — `crates/orbivisorctl/src/cli.rs`(`hotplug ports`), `web/src/vms/hotplug.ts::hotplugPorts`.
  - 의문: 스펙을 쓴 뒤 Task를 만들지 못하면 붙이기는 `task` 없이 200이고, 다시 불러도 200이다. 부른 쪽은 QEMU에 아직 붙지 않았다는 것을 답으로
    알 수 없다. 주석은 `vm hotplug`로 맞추라고 한다. 앵커 — `crates/orbivisor-api/src/vms.rs::write_spec`.
  - 의문: 떼는 중인 디스크가 남은 채 끄는 중인 VM에서 다시 떼면 204도 200도 아닌 409 `vm_not_running`이다. 끄는 중에 뗀 디스크를
    QEMU가 끝나기 전에 다시 떼도 같다. QEMU가 끝나면 204다. 앵커 — `crates/orbivisor-api/src/vms.rs::start_hotplug`(대장 Q-226).
  - 의문: API가 켤 수 없는 SATA 디스크를 받는다. `virt` VM의 SATA 디스크와, CD-ROM·cloud-init·게스트 도구 드라이브가 없는 q35 VM의 일곱째
    SATA 디스크는 200으로 저장되고 켤 때 실패한다. 수는 명령줄 검사가 본다고 주석이 밝히지만, `virt`를 저장할 때 거르지 않는 까닭은 찾지 못했다.
    앵커 — `crates/orbivisor-types/src/vm.rs::validate`, `crates/orbivisor-qemu/src/cmdline.rs::check_compat`.
  - 대장에 이미 있는 것: 떼는 중인 디스크의 옮기기(Q-178 — 옮기기 실행기는 스펙의 디스크만 본다. 떼기 쪽도 그 볼륨의 끝나지 않은
    `volume-move` Task를 보지 않으므로 옮기기를 기다리는 디스크를 떼도 같은 상태가 된다), 뗀 볼륨이 VM 스냅샷에 담긴 것을 세지 않는다(Q-19·Q-60·Q-160), VM 스냅샷이 있는 VM에 공유 볼륨 붙이기(Q-64), 암호화
    전환 중에 뗀 디스크(Q-162), 웹의 SATA 포트 셈이 게스트 도구 드라이브를 빼먹는다(Q-256, `install-media`의 남은 의문에 있다), 이미지로 표시한 볼륨도
    붙는다(Q-285, `image-library`).
