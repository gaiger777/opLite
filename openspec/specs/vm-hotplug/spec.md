# vm-hotplug

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 54, 129, 136, 177, 194 · 안내서 `docs/guide/vms.md#vm-무중단-유형-변경`, `docs/guide/ft.md`

## Purpose

실행 중인 VM의 vCPU·메모리·디스크·NIC를 VM을 끄지 않고 스펙에 맞춘다. VM을 운영하는 사용자가 스펙을 바꾸면 VM이 도는 노드가 Task
`vm-hotplug`로 도는 QEMU를 바꾸고, 실행 중에 할 수 없는 것은 다음에 다시 켤 때 적용할 보류로 VM에 남긴다. 실패한 변경은 `vm hotplug`로 다시
맞춰 볼 수 있다.

이 문서에서 이중화(FT) 편집 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다. API는 스펙을 검증한 뒤 이 제한부터 확인하고, 통과한 요청에 대해 핫플러그 가능 여부를 판단한다.

## Requirements

### Requirement: 실행 중인 VM의 하드웨어를 바꾸면 핫플러그 Task를 만든다

API는 모든 노드가 `hotplug`를 알리고 이중화 편집 제한이 없는 VM을 켠 채로 하드웨어를 바꾸는 `PUT /vms/{key}`가 적용 조건을 만족하면 스펙을 쓴 뒤 실행 노드에 `vm-hotplug` Task 생성을 시도하고 성공하면 응답 헤더 `orbivisor-task`로 id를 알려야 한다(SHALL).

#### Scenario: vCPU 늘리기

- **GIVEN** 이중화 편집 제한이 없고 `cpu.cores` 2, `cpu.max_vcpus` 8로 켠 VM `web`이 돌고 있다
- **WHEN** `cpu.cores`를 4로 바꿔 `PUT /vms/{key}`를 보낸다
- **THEN** 200이고 헤더 `orbivisor-task`에 `spec.op.kind`가 `vm-hotplug`인 Task의 id가 있다
- **AND** Task가 성공하면 VM은 4 vCPU로 돌고 `status.hardware.pending`은 비어 있다

#### Scenario: 하드웨어가 아닌 변경

- **WHEN** 이중화 편집 제한이 없는 실행 중인 VM의 재시작 정책(`restart`)만 바꾼다
- **THEN** 200이고 헤더 `orbivisor-task`가 없다

#### Scenario: 스펙을 쓴 뒤 Task를 만들지 못했다

- **WHEN** 이중화 편집 검사를 통과해 스펙은 썼지만 Task 만들기가 실패한다
- **THEN** 200이고 헤더 `orbivisor-task`가 없으며, 변경은 `vm hotplug`로 맞출 수 있다

#### Scenario: 이중화 중 하드웨어 또는 정책 변경

- **GIVEN** `spec.ft`가 있는 실행 중인 VM의 소켓은 1개이고 `cpu.cores`는 2, `cpu.max_vcpus`는 4다
- **WHEN** `cpu.cores`를 4로 바꾸거나 별도 요청으로 `restart`만 `never`에서 `on-failure`로 바꾼다
- **THEN** 둘 다 하드웨어 변경 여부를 판단하기 전에 409 `ft_active`이며 스펙과 Task 목록은 바뀌지 않는다

### Requirement: 핫플러그 상한은 정해진 범위 안에서만 받는다

API는 VM 스펙의 `cpu.max_vcpus`가 `sockets × cores` 이상·`sockets`의 배수·256 이하가 아니거나 `max_memory_mib`가 `memory_mib` 이상·524288
이하가 아니거나 상한이 있는 VM의 두 메모리 값이 128 MiB의 배수가 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 상한보다 많은 vCPU

- **GIVEN** `cpu.max_vcpus`가 8인 VM
- **WHEN** `cpu.cores`를 9로 바꾼다
- **THEN** 400이고 메시지는 `cpu.max_vcpus must be at least cpu.sockets × cpu.cores (9)`다

#### Scenario: 소켓의 배수가 아닌 상한

- **WHEN** 소켓 2, 코어 1인 VM의 `cpu.max_vcpus`를 3으로 준다
- **THEN** 400이고 메시지는 `cpu.max_vcpus must be a multiple of cpu.sockets`다

#### Scenario: 단위가 맞지 않는 메모리

- **WHEN** `memory_mib` 4096, `max_memory_mib` 8200을 준다
- **THEN** 400이고 메시지는 `memory_mib and max_memory_mib must be multiples of 128 when max_memory_mib is set`다

#### Scenario: 지금 값과 같은 상한

- **WHEN** 소켓 2, 코어 2, `cpu.max_vcpus` 4로 VM을 만든다
- **THEN** 201이고 `cpu.max_vcpus`는 4 그대로 저장된다

### Requirement: 모든 노드가 hotplug를 알릴 때만 쓴다

API는 `hotplug`를 알리지 않는 노드가 하나라도 있으면 상한이 있는 VM 스펙과 동작 `hotplug`를 409 `cluster_upgrading`으로, 실행 중인 VM의
디스크 목록이나 NIC 구성 변경을 409 `vm_running`으로 거절하고, 받는 백업의 VM 스펙에서는 두 상한을 버려야 한다(SHALL).

#### Scenario: 상한이 있는 VM 만들기

- **GIVEN** `hotplug`를 알리지 않는 노드가 있다
- **WHEN** `cpu.max_vcpus`나 `max_memory_mib`가 있는 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 다시 적용 동작

- **GIVEN** VM이 돌고 있고 `hotplug`를 알리지 않는 노드가 있다
- **WHEN** `POST /vms/{key}/actions/hotplug`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 실행 중 vCPU와 디스크 바꾸기

- **GIVEN** 상한 없이 켠 VM이 돌고 있고 `hotplug`를 알리지 않는 노드가 있다
- **WHEN** `cpu.cores`만 바꾸고, 이어서 디스크를 붙인다
- **THEN** 앞은 200이고 Task 없이 스펙만 바뀐다
- **AND** 뒤는 409 `vm_running`(`cannot change the disks of VM "web" while it is running; stop it first`)이다

#### Scenario: 상한이 있는 백업 받기

- **GIVEN** `hotplug`를 알리지 않는 노드가 있다
- **WHEN** `cpu.max_vcpus` 4, `max_memory_mib` 1024인 VM의 백업을 받는다
- **THEN** 백업은 받고, 저장한 VM 스펙에는 두 상한이 없으며 코어 수와 메모리는 그대로다

### Requirement: 켤 때 핫플러그 자리를 둔다

노드는 모든 노드가 `hotplug`를 알릴 때 메모리 스냅샷을 불러오지 않고 VM을 켜면 vCPU 상한과 메모리 상한의 자리와 빈 루트 포트 8개를 둔 배치로 켜고, 그 노드가 하지 못하는
상한은 두지 않아야 한다(SHALL).

#### Scenario: 상한이 있는 VM

- **GIVEN** 노드의 `status.hotplug`가 `cpu`·`memory` 모두 참이다
- **WHEN** 2 vCPU(상한 8), 1024 MiB(상한 4096)인 VM을 켠다
- **THEN** `status.hardware.layout`의 `vcpus`는 2, `max_memory_mib`는 4096, `plugged_mib`는 0, `ports`는 8이다
- **AND** `status.hardware.cpu.max_vcpus`는 8이다

#### Scenario: 능력이 없는 노드

- **GIVEN** 노드의 `status.hotplug`가 `cpu`·`memory` 모두 거짓이다
- **WHEN** 같은 VM을 켠다
- **THEN** `status.hardware.cpu.max_vcpus`가 없고 `layout.max_memory_mib`는 1024이며 `ports`는 8이다

#### Scenario: hugepages를 미리 잡지 못하는 노드

- **GIVEN** 노드의 `status.hotplug.memory`는 참이고 `memory_prealloc`은 거짓이다
- **WHEN** `hugepages`와 `max_memory_mib`가 있는 VM을 켠다
- **THEN** `layout.max_memory_mib`는 켤 때 메모리와 같다

#### Scenario: hotplug를 모르는 노드가 있다

- **GIVEN** `hotplug`를 알리지 않는 노드가 클러스터에 있다
- **WHEN** VM을 켠다
- **THEN** VM은 켜지지만 `status.hardware`에 `layout`이 없다

### Requirement: 노드는 자기 핫플러그 능력을 알린다

노드는 시작할 때 자기 핫플러그 능력을 판정해 Node의 `status.hotplug`에 `cpu`는 x86_64 Linux일 때, `memory`는 QEMU의 장치 목록에
`virtio-mem-pci`가 있을 때, `memory_prealloc`은 그 장치에 `prealloc` 설정이 있을 때만 참으로 적어야 한다(SHALL).

#### Scenario: aarch64 Linux 노드

- **GIVEN** QEMU의 장치 목록에 `virtio-mem-pci`가 있는 aarch64 Linux 노드
- **WHEN** 노드가 시작한다
- **THEN** `status.hotplug`의 `cpu`는 거짓, `memory`는 참이다

#### Scenario: 장치 목록을 읽지 못했다

- **WHEN** x86_64 Linux 노드에서 `-device help`가 실패한다
- **THEN** `cpu`는 참, `memory`는 거짓이다

#### Scenario: 기록이 지워졌다

- **GIVEN** 이 필드를 모르는 옛 리더가 `status.hotplug`를 지웠다
- **WHEN** 노드의 주기 검사가 돈다
- **THEN** 노드가 같은 값을 다시 적는다

### Requirement: vCPU는 켤 때 수와 상한 사이에서 바로 바꾼다

Task `vm-hotplug`는 스펙의 vCPU 수가 켤 때 수 이상·켤 때 상한 이하이고 소켓 수·CPU 모델·CPU 플래그·상한이 켤 때와 같으면 빈
자리를 앞에서부터 채워 vCPU를 늘리고 큰 번호부터 떼어 줄여야 한다(SHALL).

#### Scenario: 늘렸다가 켤 때 수까지 줄이기

- **GIVEN** 2 vCPU(상한 8)로 켠 x86_64 VM이 돌고 있다
- **WHEN** `cpu.cores`를 4로, 다시 2로 바꾼다
- **THEN** VM은 4 vCPU가 됐다가 `cpu3`, `cpu2` 차례로 떼어 2 vCPU가 된다

#### Scenario: 켤 때 수보다 적은 vCPU

- **GIVEN** 4 vCPU(상한 8)로 켠 VM
- **WHEN** `cpu.cores`를 2로 바꾼다
- **THEN** vCPU는 그대로이고 보류 `vcpus`의 `reason`은 `limit`이다

#### Scenario: 커널을 공유하는 컨테이너

- **WHEN** 실행 중이고 핫플러그 배치가 있는 커널 공유 컨테이너에서 코어 수만 늘린다
- **THEN** 일반 VM에 쓰는 vCPU 시작 수와 상한 검사로는 보류하지 않는다

### Requirement: 메모리는 켤 때 크기와 상한 사이에서 바로 바꾼다

Task `vm-hotplug`는 virtio-mem과 함께 켠 VM의 스펙 메모리가 켤 때 크기 이상·켤 때 상한 이하이고 상한이 그대로이면, 켤 때 크기를 넘는 만큼을
virtio-mem에 요청해 메모리를 늘리고 줄여야 한다(SHALL).

#### Scenario: 늘리고 줄이기

- **GIVEN** 1024 MiB(상한 4096)로 켠 VM이 돌고 있다
- **WHEN** `memory_mib`를 2048로, 다시 1536으로 바꾼다
- **THEN** `status.hardware.layout.plugged_mib`는 1024가 됐다가 512가 된다

#### Scenario: 게스트에 드라이버가 없다

- **GIVEN** 게스트에 virtio-mem 드라이버가 없다
- **WHEN** 메모리를 늘린다
- **THEN** 노드는 게스트를 기다리지 않으므로 Task는 성공하고 기록은 요청한 크기다

#### Scenario: 커널 공유 컨테이너의 메모리

- **WHEN** 핫플러그 배치가 있는 커널 공유 컨테이너에 시작 메모리보다 작은 값을 요청한다
- **THEN** `memory_mib`가 `limit`으로 보류된다. 시작 크기 이상이면 일반 VM의 virtio-mem 상한 검사로 막지 않는다

### Requirement: 실행 중에 할 수 없는 변경은 보류로 남긴다

Task `vm-hotplug`는 실행 중에 적용할 수 없는 변경을 `status.hardware.pending`에 `field`·`running`·`wanted`와 이유 `reason`(켤 때만 정해지면
`restart`, 켤 때 정한 범위 밖이면 `limit`, 노드나 배치가 못 하면 `unsupported`)으로 남기고 경고와 함께 성공해야 한다(SHALL).

#### Scenario: 켜진 VM의 공유 폴더 변경

- **WHEN** 부팅한 뒤 공유 폴더 연결을 바꾼다
- **THEN** 부팅 때의 연결과 현재 스펙을 따로 보존한다. 지금 도는 QEMU에 즉시 적용하지 않고 변경 내역에 남긴다

#### Scenario: 켤 때만 정해지는 변경

- **WHEN** 실행 중인 VM의 `firmware`를 `uefi`에서 `bios`로 바꾼다
- **THEN** Task는 `succeeded`이고 `status.error`는 `pending until restart: firmware (restart)`다
- **AND** 보류에 `field`가 `firmware`, `reason`이 `restart`인 항목이 있다

#### Scenario: 상한 밖의 vCPU와 새 상한

- **GIVEN** 2 vCPU(상한 8)로 켠 VM
- **WHEN** `cpu.cores`를 9, `cpu.max_vcpus`를 16으로 바꾼다
- **THEN** 보류는 `cpu.max_vcpus`(`8` → `16`, `restart`)와 `vcpus`(`2` → `9`, `limit`)다
- **AND** `vcpus`의 `detail`은 `vCPUs can change between 2 and 8 while it runs`다

#### Scenario: 노드가 하지 못하는 메모리 늘리기

- **GIVEN** virtio-mem이 없는 노드에서 상한 4096 MiB인 VM이 1024 MiB로 돈다
- **WHEN** `memory_mib`를 2048로 바꾼다
- **THEN** Task의 `status.error`는 `pending until restart: memory_mib (unsupported: this node has no virtio-mem)`다

#### Scenario: 소켓 수와 코어 수를 함께 바꾸기

- **WHEN** 소켓 1·코어 2로 켠 VM을 소켓 2·코어 4로 바꾼다
- **THEN** vCPU의 보류는 `field`가 `cpu`, `reason`이 `restart`인 하나뿐이고 `vcpus` 항목은 없다

#### Scenario: GPU 청구 바꾸기

- **WHEN** 실행 중인 VM의 `gpus`를 바꾼다
- **THEN** 도는 GPU는 그대로이고 보류 `gpus`(`restart`)의 `detail`은 `gpu_hotplug_unsupported: `로 시작한다

#### Scenario: 상한 없이 켠 VM

- **GIVEN** 두 상한 없이 2 vCPU, 1024 MiB로 켠 VM이 vCPU·메모리 핫플러그를 하는 노드에서 돈다
- **WHEN** `cpu.cores`를 4, `memory_mib`를 2048로 바꾼다
- **THEN** 보류 `vcpus`와 `memory_mib`의 `reason`은 `limit`이고 `detail`은 차례로 `the VM was started without a vCPU maximum`,
  `the VM was started without a memory maximum`이다
- **AND** 핫플러그 배치 없이 켠 VM이면 둘 다 `unsupported`(`the VM was started without hotplug support`)다

#### Scenario: 상한과 값을 함께 바꾸기

- **GIVEN** 2 vCPU(상한 8)로 켠 VM
- **WHEN** `cpu.cores`를 4, `cpu.max_vcpus`를 12로 바꾼다
- **THEN** 4는 켤 때 상한 안이지만 vCPU는 2 그대로이고, 보류는 `cpu.max_vcpus`(`8` → `12`)와 `vcpus`(`2` → `4`)이며 둘 다 `restart`다

#### Scenario: 켤 때만 정해지는 그 밖의 칸

- **WHEN** 실행 중인 VM의 `machine`, 둘째 CD-ROM 드라이브의 `boot_order`(없음 → 5), `cloud_init`, `tpm`(끔 → 켬)을 바꾼다
- **THEN** 보류 `machine`, `cdroms[1].boot_order`(`none` → `5`), `cloud_init`, `tpm`(`off` → `on`)이 `restart`로 남는다

#### Scenario: 도는 값으로 되돌리기

- **GIVEN** 소켓 수를 1에서 2로 바꿔 보류 `cpu`가 있는 VM
- **WHEN** 소켓 수를 1로 되돌려 저장한다
- **THEN** 다시 켜지 않아도 Task가 끝나면 보류 `cpu`가 없다

### Requirement: 켜는 동안 바뀐 하드웨어도 보류로 남긴다

노드는 VM을 켜는 동안 저장된 스펙의 vCPU·메모리·CD-ROM이나 켤 때만 정해지는 칸이 켤 때 쓴 스펙과 달라졌으면 그 차이를 보류로 남기되, 실행
중에 바꿀 수 있는 vCPU·메모리·CD 매체의 `reason`도 `restart`로 적어야 한다(SHALL).

#### Scenario: 켜는 동안 vCPU를 바꿨다

- **GIVEN** 노드가 2 vCPU(상한 8)인 VM의 QEMU를 띄우는 중이다
- **WHEN** 기록을 쓰기 전에 스펙이 4 vCPU로 바뀐다
- **THEN** VM은 2 vCPU로 돌고 보류 `vcpus`는 `2` → `4`, `restart`다
- **AND** `detail`은 `` changed while the VM was starting; restart it or run `vm hotplug` ``다

#### Scenario: 켜는 동안 CD 매체를 바꿨다

- **WHEN** 켜는 동안 `cdroms[0].iso`가 `ubuntu`에서 없음으로 바뀐다
- **THEN** 보류 `cdroms[0]`은 `ubuntu` → `empty`, `restart`이고 `detail`은 `` changed while the VM was starting; run `vm hotplug` ``다

#### Scenario: 바로 바꿀 수 없는 값으로 바꿨다

- **GIVEN** 노드가 상한 없이 2 vCPU인 VM의 QEMU를 띄우는 중이다
- **WHEN** 기록을 쓰기 전에 스펙이 4 vCPU로 바뀐다
- **THEN** 보류 `vcpus`의 `reason`은 `restart`가 아니라 `limit`(`the VM was started without a vCPU maximum`)이다

### Requirement: 도는 하드웨어를 기록한다

노드는 VM을 켤 때마다 도는 하드웨어를 `status.hardware`에 새로 적고, 도는 VM에 다시 붙거나 다른 까닭으로 VM 상태를 쓸 때는 있는 기록을
그대로 두며, VM이 꺼지면 기록을 지워야 한다(SHALL).

#### Scenario: 다시 켜면 보류가 없어진다

- **GIVEN** 실행 중 4 vCPU로 늘렸고 보류 `firmware`가 있는 VM
- **WHEN** QEMU가 크래시해 노드가 VM을 다시 켠다
- **THEN** 새 기록의 `pending`은 비어 있고 vCPU는 스펙의 수다

#### Scenario: orbivisord 재시작

- **GIVEN** 핫플러그로 `layout.vcpus`가 4가 된 VM이 돌고 있다
- **WHEN** orbivisord가 다시 시작한다
- **THEN** `status.hardware`는 그대로다
- **AND** 기록이 없으면 켤 때 실행 디렉터리에 남긴 기록을, 그것도 없으면 `layout`이 없는 기록을 적는다

#### Scenario: 상태를 쓰는 사이 Task가 기록을 고쳤다

- **GIVEN** 노드가 응답하지 않는 VM의 `last_error`를 적으려 한다
- **WHEN** 그사이 `layout.plugged_mib`가 2048로 바뀐다
- **THEN** `last_error`가 적힌 뒤에도 `plugged_mib`는 2048이다

#### Scenario: VM이 꺼졌다

- **WHEN** VM이 `stopped`가 된다
- **THEN** `status.hardware`가 없다

### Requirement: 켤 때 단 장치는 두고 빈 포트가 있을 때만 붙인다

API는 모든 노드가 `hotplug`를 알릴 때 실행 중인 VM의 남는 디스크·NIC를 바꾸거나, 켤 때 단 virtio-blk·SATA 디스크나 NIC를 떼거나, 뒤에
남는 NIC가 있는 NIC를 떼는 요청을 409 `vm_running`으로, 핫플러그 배치나 빈 루트 포트가 없어 할 수 없는 요청을 409 `hotplug_unavailable`로
거절해야 한다(SHALL).

#### Scenario: 켤 때 단 디스크 떼기

- **GIVEN** 켤 때 단 virtio-blk 디스크 `boot`가 첫 디스크인 VM이 돌고 있다
- **WHEN** 스펙의 디스크 목록을 비운다
- **THEN** 409 `vm_running`이고 메시지는 `cannot remove disk "boot" of VM "web" while it is running; only disks and NICs added at the end can be removed while it runs; stop it first`다

#### Scenario: NIC 모델 바꾸기

- **WHEN** 실행 중인 VM의 첫 NIC 모델을 `e1000e`로 바꾼다
- **THEN** 409 `vm_running`이고 메시지는 `cannot change NIC 0 of VM "web" while it is running`으로 시작한다

#### Scenario: 가운데 NIC 떼기

- **GIVEN** 켤 때 단 NIC 0 뒤에 실행 중 NIC 1과 2를 붙였다
- **WHEN** NIC 1만 스펙에서 뺀다
- **THEN** 409 `vm_running`이고 메시지는 `cannot remove NIC 1 from the middle of VM "web" while it is running`으로 시작한다

#### Scenario: 아홉째 장치

- **GIVEN** 실행 중 NIC 8개를 붙여 루트 포트 8개를 모두 쓴다
- **WHEN** virtio-blk 디스크를 하나 더 붙인다
- **THEN** 409 `hotplug_unavailable`이고 메시지는 `no free hotplug port (8 in use); restart VM "web" to add more disks or NICs while it runs`다

#### Scenario: 배치 없이 켠 VM

- **GIVEN** `hotplug`를 모르는 노드가 있을 때 켠 VM이 돌고, 지금은 모든 노드가 `hotplug`를 알린다
- **WHEN** 디스크를 붙인다
- **THEN** 409 `hotplug_unavailable`이다

### Requirement: 정해진 차례로 하고 첫 실패에서 멈춘다

Task `vm-hotplug`는 떼기(NIC, 디스크), vCPU, 메모리, CD 매체, NIC QoS, 붙이기(디스크, NIC) 차례로 단계를 하고, 첫 실패에서 멈춰
남은 단계를 하지 않은 채 실패해야 한다(SHALL).

#### Scenario: 떼기와 붙이기가 함께 있다

- **GIVEN** 실행 중 붙인 디스크 `data`가 포트 0, NIC가 포트 1을 쓴다
- **WHEN** 그 둘을 다른 것으로 바꾸고 디스크 하나를 더 붙이면서 vCPU와 메모리도 늘린다
- **THEN** 단계는 NIC 떼기, 디스크 떼기, vCPU, 메모리, 디스크 붙이기 둘, NIC 붙이기 차례다
- **AND** 붙이는 장치는 떼어 비운 포트를 번호가 작은 것부터 다시 쓴다

#### Scenario: 앞 단계가 실패했다

- **WHEN** 디스크 목록을 맞추지 못해 Task가 실패하고, 같은 스펙에 vCPU 2 → 4도 있었다
- **THEN** vCPU는 바뀌지 않고 보류 `vcpus`의 `reason`은 `failed`, `detail`은 `not tried because an earlier change failed`다

### Requirement: 붙이지 못한 장치는 스펙에서 되돌린다

Task `vm-hotplug`는 실패하면 스펙의 디스크·NIC 목록을 도는 장치에 맞게 되돌리되 게스트가 내려 주기를 기다리는 장치는 뺀 채로 두고, 스펙을
고쳤으면 오류 끝에 `; the change was undone`을 붙여야 한다(SHALL).

#### Scenario: 디스크를 붙이지 못했다

- **WHEN** 디스크 `data` 붙이기가 QEMU에서 실패한다
- **THEN** Task의 오류는 `disk "data" was not added: `로 시작하고 `; the change was undone`으로 끝난다
- **AND** 스펙의 디스크 목록에서 `data`가 빠지고 그 볼륨의 활성화를 거둔다

#### Scenario: 실행 중에 맞출 수 없는 스펙

- **GIVEN** 디스크가 켤 때 단 `boot` 하나인 VM의 스펙에서 API를 거치지 않고 `boot`가 빠졌다
- **WHEN** Task가 돈다
- **THEN** QEMU를 바꾸지 않고 `VM "web": cannot remove disk "boot" while the VM is running; the change was undone`으로 실패한다
- **AND** 스펙에 `boot`가 다시 들어간다

#### Scenario: 디스크를 바꿔 끼우다 떼기에서 멈췄다

- **GIVEN** 실행 중 붙인 디스크 `data`를 스펙에서 `extra`로 바꿨다
- **WHEN** 게스트가 60초 안에 `data`를 내려 주지 않는다
- **THEN** 오류는 `disk "data" was not removed: the guest did not release it within 60s; the change was undone`이다
- **AND** 스펙에는 `data`도 `extra`도 없고, `extra`의 볼륨은 활성화하지 않는다

### Requirement: 게스트가 내려 주지 않은 장치는 다음 Task가 마저 뗀다

Task `vm-hotplug`는 게스트가 60초 안에 내려 주지 않은 디스크·NIC를 `status.hardware.unplugging`과 `failed` 보류에 남기고 실패하며, 다음
Task가 그 떼기를 마쳐야 한다(SHALL).

#### Scenario: 게스트가 디스크를 놓지 않는다

- **GIVEN** 실행 중 붙인 디스크 `data`를 스펙에서 뺐다
- **WHEN** 게스트가 시간 안에 내려 주지 않는다
- **THEN** 스펙은 뺀 그대로이고 `unplugging`은 `["disk1-dev"]`다
- **AND** 보류 `disk1-dev`의 `detail`은 `` the guest has not released disk "data" yet; run `vm hotplug` again ``다

#### Scenario: 게스트가 나중에 내려 줬다

- **GIVEN** `disk1-dev`가 `unplugging`에 있다
- **WHEN** 게스트가 내려 준 뒤 `vm hotplug`를 부른다
- **THEN** Task는 성공하고 `unplugging`과 `pending`이 비며 `data`의 활성화를 거둔다

#### Scenario: 떼기 요청 뒤 QMP가 끊겼다

- **WHEN** `device_del`을 보낸 뒤 QMP 연결이 끊긴다
- **THEN** QEMU가 받았을 수 있으므로 게스트가 내려 주지 않은 것과 같게 다룬다

### Requirement: 목표에 닿지 못한 vCPU·메모리는 닿은 값을 기록한다

Task `vm-hotplug`는 vCPU나 메모리가 목표에 닿지 못하면 드라이버가 알린 닿은 값을(오류만 받았으면 앞의 값을 그대로) `status.hardware`에
두고 그 항목을 까닭과 함께 `failed` 보류로 남기고 실패해야 한다(SHALL).

#### Scenario: 게스트가 vCPU를 내려 주지 않는다

- **GIVEN** 2 vCPU로 켜 4 vCPU로 늘린 VM
- **WHEN** 2로 줄이는데 게스트가 60초 안에 내려 주지 않는다
- **THEN** 오류에 `the guest did not release vCPU 3 within 60s`가 들고 `layout.vcpus`는 4다
- **AND** `unplugging`은 `["cpu2", "cpu3"]`이고 보류 `vcpus`는 `4` → `2`, `failed`다

#### Scenario: 게스트가 vCPU 떼기를 지원하지 않는다

- **WHEN** QEMU가 vCPU 떼기 요청을 곧바로 거절한다
- **THEN** 보류 `vcpus`의 `detail`은 `the guest does not support vCPU removal yet; restart the VM to apply`다
- **AND** 진행 중인 떼기가 없으므로 `unplugging`은 비어 있다

#### Scenario: 게스트가 메모리를 내려 주지 않는다

- **GIVEN** 1024 MiB로 켜 1536 MiB로 늘린 VM
- **WHEN** 1024로 줄이는데 게스트가 시간 안에 하나도 내려 주지 않는다
- **THEN** 오류에 `the guest released only 0 of 512 MiB within`이 들고 `plugged_mib`는 512다
- **AND** 노드는 virtio-mem에 요청한 크기를 지금 크기로 되돌린다

#### Scenario: vCPU를 일부만 더했다

- **GIVEN** 2 vCPU(상한 8)로 도는 VM
- **WHEN** 6으로 늘리는데 다섯째 vCPU 붙이기가 QEMU에서 실패한다
- **THEN** `layout.vcpus`는 4이고 보류 `vcpus`(`4` → `6`, `failed`)의 `detail`은 `only 4 of 6 vCPUs were added`다

#### Scenario: 떼는 중인 vCPU를 되돌리기

- **GIVEN** 4 → 2 줄이기가 끝나지 않아 `unplugging`이 `["cpu2", "cpu3"]`이고 `layout.vcpus`는 4다
- **WHEN** `cpu.cores`를 4로 되돌린다
- **THEN** 수가 같아도 vCPU 단계를 다시 해 그사이 빠진 자리를 다시 붙이고 `unplugging`을 비운다

### Requirement: 도중에 다시 켜지거나 옮겨진 VM은 건드리지 않는다

Task `vm-hotplug`는 시작할 때 VM이 그 노드에서 돌지 않거나 도는 동안 VM의 노드나 QEMU의 pid가 바뀌면 그 뒤로 스펙과 기록을 고치지 않고
실패해야 한다(SHALL).

#### Scenario: 도중에 QEMU가 다시 켜졌다

- **GIVEN** vCPU 단계를 하는 동안 QEMU가 크래시하고 VM이 새 pid로 다시 켜졌다
- **WHEN** Task가 이어서 돈다
- **THEN** Task는 `VM "web": the VM was restarted or moved while its hardware was being changed; nothing was undone`으로 실패한다
- **AND** 스펙과 새 QEMU의 `status.hardware`는 그대로다

#### Scenario: 차례를 기다리는 사이 꺼졌다

- **GIVEN** `vm-hotplug` Task가 앞의 Task를 기다리는 동안 VM이 꺼졌다
- **WHEN** Task가 시작한다
- **THEN** QEMU를 부르지 않고 `VM "web" is not running on this node`로 실패한다

### Requirement: 앞선 Task가 붙여 놓은 장치는 그대로 기록한다

Task `vm-hotplug`는 붙이려는 디스크나 NIC가 이미 QEMU에 있으면 다시 붙이지 않고 도는 장치로 기록해야 한다(SHALL).

#### Scenario: 기록하기 전에 끊긴 붙이기

- **GIVEN** 앞선 Task가 디스크 `data`와 NIC 하나를 붙였지만 `status.hardware`에 적지 못했다
- **WHEN** 다시 Task가 돈다
- **THEN** Task는 성공하고 `disk_ports`는 `[0]`, `nic_ports`는 `[1]`이 되며 `data`의 활성화를 거두지 않는다

### Requirement: 동작 hotplug는 지금 스펙에 다시 맞춘다

API는 `POST /vms/{key}/actions/hotplug`를 받으면 하드웨어 기록이 있는 실행 중 VM에 Task `vm-hotplug`를 만들어 202로 답하고, 실행 중이 아니면
409 `vm_not_running`, 옮기는 중이거나 스냅샷·되돌리기·복제·백업 Task가 끝나지 않았으면 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 실패한 변경 다시 해 보기

- **GIVEN** 게스트가 내려 주지 않아 보류 `vcpus`가 `failed`로 남았다
- **WHEN** 게스트가 내려 줄 수 있게 된 뒤 동작 `hotplug`를 부른다
- **THEN** 202이고 Task가 성공하면 그 보류가 없어진다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM에 동작 `hotplug`를 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 백업이나 마이그레이션 중

- **GIVEN** VM에 끝나지 않은 `vm-backup`이나 `vm-migrate` Task가 있다
- **WHEN** 동작 `hotplug`를 부른다
- **THEN** 409 `vm_busy`다
- **AND** 끝나지 않은 것이 OVF 내보내기 Task면 409 `vm_exporting`이다

#### Scenario: 앞의 핫플러그 Task가 끝나지 않았다

- **GIVEN** VM에 끝나지 않은 `vm-hotplug` Task가 있다
- **WHEN** 동작 `hotplug`를 부른다
- **THEN** 하드웨어를 바꾸는 `PUT /vms/{key}`와 달리 202이고 Task를 하나 더 만든다

#### Scenario: 권한

- **WHEN** VM을 볼 수 있지만 `vm.power`가 없는 사용자가 동작 `hotplug`를 부른다
- **THEN** 403 `forbidden`이다(스펙을 바꾸는 `PUT /vms/{key}`는 `vm.config`를 본다)

### Requirement: 하드웨어는 자리 잡은 VM에서만 바꾼다

API는 이중화 편집 검사를 통과하고 `hotplug`를 쓸 수 있는 VM에서 실행 중 변경하거나 끄면서 변경할 때 앞선 핫플러그 작업이 끝나지 않았으면 409 `vm_busy`로 거절하고,
실행 중 변경 경로에서는 전원이 바뀌는 중이거나 게스트가 아직 놓지 않은 장치가 있는데 디스크·NIC 목록을 바꾸는 경우에도 같은 오류로 거절해야 한다(SHALL).

#### Scenario: 켜는 중

- **WHEN** 이중화 편집 제한이 없고 켜는 중인 VM의 `cpu.cores`를 바꾼다
- **THEN** 409 `vm_busy`이고 메시지는 `VM "web" is starting or stopping; change its hardware when it is running or stopped`다

#### Scenario: 끄는 중인 VM을 다시 켜며 바꾸기

- **GIVEN** 이중화 편집 제한이 없는 VM이 끄기를 받아 `power`는 `stopped`지만 QEMU가 아직 돈다
- **WHEN** `power`를 `running`으로, `cpu.cores`를 4로 바꾼다
- **THEN** 409 `vm_busy`다(`power`를 `stopped`로 둔 변경은 다음 요구사항처럼 받는다)

#### Scenario: 앞의 변경이 아직 돈다

- **GIVEN** 이중화 편집 제한이 없는 실행 중인 VM에 끝나지 않은 `vm-hotplug` Task가 있다
- **WHEN** `cpu.cores`를 바꾸거나, `power`를 `stopped`로 바꾸면서 하드웨어도 바꾼다
- **THEN** 둘 다 409 `vm_busy`다
- **AND** 이 VM의 `restart`만 바꾸면 200이고 새 핫플러그 Task를 만들지 않는다

#### Scenario: 떼는 중인 디스크가 있다

- **GIVEN** 이중화 편집 제한이 없는 VM의 `unplugging`에 디스크 `data`가 있다
- **WHEN** 디스크를 붙인다
- **THEN** 409 `vm_busy`이고 메시지는 `` the guest is still releasing disk "data" from VM "web"; run `vm hotplug` first ``다
- **AND** NIC의 QoS만 바꿔도 409 `vm_busy`이고, `cpu.cores`만 바꾸면 200이고 Task가 생긴다

#### Scenario: 라이브 복원 중

- **GIVEN** VM을 라이브 복원하고 있다
- **WHEN** 디스크 목록을 바꾼다
- **THEN** 409 `vm_restoring`이다(vCPU·메모리·NIC 변경은 이 까닭으로 막지 않는다)

#### Scenario: 게스트 도구 설치 중

- **WHEN** 대상 VM의 `vm-template-tools` 작업이 끝나기 전에 하드웨어 변경을 요청한다
- **THEN** 다른 조건이 맞아도 409 `vm_busy`다

#### Scenario: 이중화한 VM을 켜는 중

- **GIVEN** `spec.ft`가 있는 VM `web`의 `phase`가 `starting`이고 소켓은 1개, `cpu.max_vcpus`는 4다
- **WHEN** 다른 조건을 만족한 채 `cpu.cores`를 2에서 4로 늘린다
- **THEN** 전원 상태에 따른 `vm_busy` 검사에 앞서 409 `ft_active`로 거절한다

### Requirement: 도는 QEMU가 없거나 끄면서 바꾸면 다음 시작부터 쓴다

API는 모든 노드가 `hotplug`를 알리고 이중화 편집 검사를 통과하면, `power`가 `running`이고 `phase`가 `stopped`나 `failed`이며 하드웨어 기록과 진행 중인 전원 Task가 없는 VM의 vCPU·메모리 변경과, 끄고 있거나 같은 요청으로 끄는 VM의 허용된 하드웨어 변경을 Task 없이 스펙에만 써야 한다(SHALL).

#### Scenario: 끄면서 바꾸기

- **GIVEN** 이중화 편집 제한이 없는 VM이 돌고 있고 끝나지 않은 `vm-hotplug` Task가 없다
- **WHEN** 한 번의 `PUT /vms/{key}`로 `power`를 `stopped`로, `cpu.cores`를 4로 바꾸고 디스크를 더한다
- **THEN** 200이고 헤더 `orbivisor-task`가 없으며 도는 QEMU를 바꾸지 않는다

#### Scenario: 끄기를 받은 VM

- **GIVEN** 이중화 편집 제한이 없는 VM이 끄기를 받아 `power`는 `stopped`지만 게스트가 아직 꺼지지 않아 QEMU가 돌고, 끝나지 않은 `vm-hotplug` Task가 없다
- **WHEN** `power`를 `stopped`로 둔 채 `cpu.cores`를 4로 바꾼다
- **THEN** 200이고 헤더 `orbivisor-task`가 없으며, 도는 QEMU는 그대로이고 4는 다음 시작부터 쓴다

#### Scenario: 다 꺼져야 바꿀 수 있는 값

- **WHEN** 이중화 편집 제한이 없는 실행 중인 VM의 `power`를 `stopped`로 바꾸는 요청에서 `secure_boot`나 NIC의 `queues`도 바꾼다
- **THEN** 409 `vm_running`이고 스펙은 그대로다

#### Scenario: 아직 켜지지 않은 VM

- **GIVEN** 이중화 편집 제한이 없는 VM의 `power`는 `running`이지만 `phase`는 `stopped`이고 하드웨어 기록과 진행 중인 전원 Task가 없다
- **WHEN** `cpu.cores`와 `memory_mib`를 바꾼다
- **THEN** 200이고 Task가 없다
- **AND** 디스크를 붙이면 409 `vm_running`이다

#### Scenario: 이중화한 VM의 다음 시작에 적용하려는 변경

- **GIVEN** `spec.ft`가 있는 VM에서 소켓은 1개, `cpu.cores`는 2, `cpu.max_vcpus`는 4다
- **WHEN** QEMU가 없을 때 `cpu.cores`를 4로 바꾸거나 실행 중에 `cpu.cores: 4`와 `power: stopped`를 함께 보낸다
- **THEN** 두 요청 모두 409 `ft_active`이며 전원과 코어 변경을 저장하지 않는다

### Requirement: 메모리는 노드에 남은 만큼만 바로 늘린다

API는 hugepages를 쓰지 않는 VM에 바로 늘릴 메모리가 오버커밋 한도가 없는 클러스터에서 그 노드의 미할당 메모리(호스트 예약을 뺀 것)보다 많거나,
한도가 있든 없든 호스트 NUMA 노드에 `strict`로 묶인 VM의 늘린 메모리가 그 호스트 노드에 들지 않으면 `PUT /vms/{key}`와 동작 `hotplug`를 409
`no_capacity`로 거절해야 한다(SHALL).

#### Scenario: 미할당 메모리가 모자라다

- **GIVEN** 메모리 2048 MiB, 호스트 예약 0인 노드에서 1024 MiB(상한 4096) VM만 돈다
- **WHEN** `memory_mib`를 4096으로 바꾼다
- **THEN** 409 `no_capacity`이고 메시지에 `has only 1024 MiB of unallocated memory`가 들며 스펙은 그대로다
- **AND** 2048로 바꾸면 200이고 Task가 1024 MiB를 꽂는다

#### Scenario: 스펙보다 크게 도는 다른 VM

- **GIVEN** 메모리 6144 MiB, 호스트 예약 0인 노드에서 이 VM이 1024 MiB(상한 4096)로 돌고, 다른 VM은 스펙이 1024 MiB지만 줄이기가 실패해 3072
  MiB로 돈다
- **WHEN** 이 VM의 `memory_mib`를 4096으로 바꾼다
- **THEN** 다른 VM을 3072로 세므로 409 `no_capacity`이고 메시지에 `has only 2048 MiB of unallocated memory`가 든다

#### Scenario: 다시 적용 동작

- **GIVEN** 스펙의 메모리가 노드에 남은 것보다 크게 이미 바뀌어 있다
- **WHEN** 동작 `hotplug`를 부른다
- **THEN** 409 `no_capacity`이고 Task를 만들지 않는다

#### Scenario: 호스트 노드에 묶인 VM

- **GIVEN** 노드 메모리는 65536 MiB지만, `numa.memory`가 `strict`인 VM이 3072 MiB인 호스트 노드 0에 묶여 1024 MiB로 돈다
- **WHEN** 메모리를 4096 MiB로 늘려 동작 `hotplug`를 부른다
- **THEN** 409 `no_capacity`이고 메시지에 `cannot grow its memory to 4096 MiB`가 든다
- **AND** 3072 MiB로는 늘어난다

### Requirement: CD 매체와 NIC QoS는 장치를 두고 바꾼다

Task `vm-hotplug`는 CD-ROM 매체와 그대로 남는 NIC의 QoS를 장치를 떼지 않고 바꾸고, 실패하면 스펙은 바꾼 그대로 두고 `failed` 보류로 남겨야
한다(SHALL).

#### Scenario: vCPU·메모리 핫플러그가 없는 노드의 매체 바꾸기

- **GIVEN** `status.hotplug`의 능력이 모두 거짓인 노드에서 빈 CD-ROM 드라이브 1이 있는 VM이 돈다
- **WHEN** 드라이브 1에 ISO `alpine`을 넣는다
- **THEN** Task가 성공하고 `status.hardware.cdroms[1].iso`는 `alpine`이다

#### Scenario: 매체를 넣지 못했다

- **WHEN** 드라이브 1에 `alpine`을 넣는 단계가 실패한다
- **THEN** Task는 실패하고 보류 `cdroms[1]`은 `empty` → `alpine`, `failed`다
- **AND** 다시 동작 `hotplug`를 부르면 매체를 넣고 그 보류를 지운다

#### Scenario: QoS를 바꾸지 못했다

- **WHEN** 실행 중인 VM의 첫 NIC QoS를 없애는 단계가 실패한다
- **THEN** 스펙의 QoS는 없앤 그대로이고 보류 `nics[0].qos`가 `failed`로 남으며 오류에 `undone`이 없다

### Requirement: 게스트 에이전트는 새로 들어온 vCPU와 메모리를 켠다

Linux 게스트의 Orbivisor 게스트 에이전트는 정책 `auto_online`이 꺼지지 않았으면 게스트가 도는 동안 새로 나타난 꺼진 vCPU와 꺼진 메모리
블록을 2초 간격으로 살펴, 다음 살필 때도 꺼져 있으면 켜야 한다(SHALL).

#### Scenario: vCPU가 더해졌다

- **GIVEN** 게스트에 udev 규칙이 없다
- **WHEN** 꺼진 `cpu3`이 새로 나타난다
- **THEN** 에이전트는 처음 볼 때는 두고, 다음에 살필 때도 꺼져 있으면 켠다

#### Scenario: 에이전트가 뜰 때 이미 꺼져 있던 vCPU

- **WHEN** 에이전트가 시작할 때 `cpu2`가 꺼져 있다
- **THEN** 켜지 않는다

#### Scenario: 켰던 vCPU가 다시 꺼졌다

- **GIVEN** 에이전트가 `cpu3`을 켰다
- **WHEN** `cpu3`이 다시 꺼진다(호스트가 떼는 중이거나 사람이 껐다)
- **THEN** 켜지 않는다
- **AND** `cpu3`이 사라졌다가 꺼진 채 다시 나타나면 새것으로 보고 켠다

#### Scenario: 메모리 블록

- **GIVEN** 커널 메모리로 켜진 블록이 2개다
- **WHEN** 꺼진 메모리 블록들이 나타난다
- **THEN** 옮길 수 있는 메모리가 커널 메모리의 3배를 넘지 않는 동안은 `online_movable`로, 넘게 되면 `online`으로 켠다

#### Scenario: 정책으로 껐다

- **GIVEN** 에이전트 정책 파일에 `auto_online = false`가 있다
- **WHEN** vCPU나 메모리가 더해진다
- **THEN** 에이전트는 켜지 않는다

### Requirement: CLI는 하드웨어 변경의 결과를 알린다

CLI는 `vm hotplug`에서 `--no-wait`가 없으면 Task가 끝나기를 기다려 모두 적용됐으면 `applied while running`을, 남은 것이 있으면 보류마다 한 줄을 알리고, Task가
실패하면 그 까닭으로 실패해야 한다(SHALL).

#### Scenario: 보류가 남았다

- **WHEN** Task가 성공했고 VM에 보류 `memory_mib`(`256` → `512`, `limit`)가 있다
- **THEN** 출력에 `vm web: pending until restart:`와 `  memory_mib: 256 -> 512 (limit)`이 차례로 나온다

#### Scenario: 기다리지 않는다

- **WHEN** `--no-wait`를 준다
- **THEN** Task `t2`의 결과를 기다리지 않고 `vm web: hotplug task t2 started`를 알린다

#### Scenario: Task가 실패했다

- **WHEN** Task가 `disk "data" was not added: no space; the change was undone`으로 실패한다
- **THEN** 명령은 `task t1 failed: ` 뒤에 그 오류를 붙여 실패한다

#### Scenario: VM 보기의 하드웨어 줄

- **GIVEN** 4 vCPU(상한 8), 6144 MiB(상한 16384)로 돌며 실행 중 디스크와 NIC를 하나씩 붙인 VM
- **WHEN** `vm get web`을 부른다
- **THEN** 표준 오류에 `hardware: vcpus 4/8, memory 6144/16384 MiB, hotplug ports 2/8 used`가 나온다
- **AND** 핫플러그 배치 없이 켠 VM이면 `hardware: no hotplug (started without it)`이다

### Requirement: 웹의 빠른 크기 변경은 바로 적용할 수 있는 값만 받는다

웹 화면의 VM 목록 메뉴 "vCPU·메모리 변경"은 실행 중인 VM이면 켤 때 값부터 상한까지의 값만 받고, 바로 바꿀 수 없는 칸은 까닭과 함께 막아야
한다(SHALL).

#### Scenario: 상한과 함께 켠 VM

- **GIVEN** 2 vCPU(상한 8)로 켜 돌고 있는 VM
- **WHEN** 대화상자를 연다
- **THEN** vCPU 칸은 2부터 8까지 받고, 9를 넣으면 오류를 보이며 보내지 않는다

#### Scenario: 상한 없이 켠 VM

- **GIVEN** 노드가 vCPU 핫플러그를 하지만 상한 없이 켠 VM
- **WHEN** 대화상자를 연다
- **THEN** vCPU 칸은 상한 없이 켰다는 까닭과 함께 막힌다

#### Scenario: 앞의 변경이 아직 돈다

- **GIVEN** 그 VM의 `vm-hotplug` Task가 끝나지 않았다
- **WHEN** 목록 메뉴를 연다
- **THEN** 메뉴 항목이 막힌다

### Requirement: 웹은 실패한 변경만 다시 적용하게 한다

웹 화면의 VM 상세는 다음 재시작 때 적용할 변경을 항목·도는 값·바랄 값·이유로 보이고, `failed` 보류가 있을 때만 동작 `hotplug`를 부르는
"다시 적용" 단추를 보여야 한다(SHALL).

#### Scenario: 실패한 보류

- **GIVEN** 실행 중인 VM에 `failed` 보류 `memory_mib`가 있다
- **WHEN** 하드웨어 탭에서 "다시 적용"을 누른다
- **THEN** 웹은 `POST /vms/{key}/actions/hotplug`를 부르고 Task 알림을 띄운다

#### Scenario: 재시작만 기다리는 보류

- **GIVEN** 보류가 `restart`와 `unsupported`뿐이다
- **WHEN** 하드웨어 탭을 연다
- **THEN** 목록은 보이지만 "다시 적용" 단추는 없다

### Requirement: 웹은 게스트가 더한 vCPU·메모리를 켰는지 보인다

웹 화면의 하드웨어 탭은 실행 중에 vCPU나 메모리를 더한 VM의 게스트 지표가 있으면 게스트가 켠 양이 도는 양에 닿았는지를 항목마다 보여야
한다(SHALL).

#### Scenario: 게스트가 아직 켜지 않았다

- **GIVEN** 2 vCPU로 켜 4 vCPU로, 2048 MiB로 켜 4096 MiB로 늘린 VM의 지표에서 켜진 vCPU는 2, 켜진 메모리 블록은 2048 MiB다
- **WHEN** 하드웨어 탭을 연다
- **THEN** vCPU 칸은 `게스트가 아직 못 받음: 켜진 vCPU 2/4`를, 메모리 칸도 켜진 양과 도는 양을 보인다
- **AND** 켜진 양이 도는 양 이상이면 `게스트가 받음`이다

#### Scenario: 메모리 블록을 알리지 않는 게스트

- **GIVEN** 같은 VM의 지표에 vCPU 수 4만 있고 메모리 블록은 없다(Windows)
- **WHEN** 하드웨어 탭을 연다
- **THEN** vCPU 칸은 `게스트가 받음`이고 메모리 칸에는 받았는지를 보이지 않는다

#### Scenario: 더한 것이 없다

- **WHEN** 실행 중에 더한 vCPU·메모리가 없거나 게스트 지표가 없는 VM의 하드웨어 탭을 연다
- **THEN** 받았는지를 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 실행 중인 VM의 하드웨어를 바꾸면 핫플러그 Task를 만든다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::start_hotplug` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/hotplug.rs::put_applies_vcpus_while_running` `crates/orbivisor-api/tests/hotplug.rs::put_refuses_nic_changes_and_a_ninth_device` `crates/orbivisor-types/src/hotplug.rs::hardware_changed_ignores_names_policies_and_security_groups` | 시험 |
| 핫플러그 상한은 정해진 범위 안에서만 받는다 | `crates/orbivisor-types/src/vm.rs::validate` | `crates/orbivisor-types/src/vm.rs::validate_checks_hotplug_maximums` `crates/orbivisor-api/tests/vms.rs::hotplug_maximums_are_stored_as_given_and_wait_for_all_nodes` | 시험 |
| 모든 노드가 hotplug를 알릴 때만 쓴다 | `crates/orbivisor-api/src/vms.rs::prepare` `crates/orbivisor-api/src/vms.rs::start_hotplug` `crates/orbivisor-api/src/vms.rs::check_running_devices` `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` | `crates/orbivisor-api/tests/vms.rs::hotplug_maximums_are_stored_as_given_and_wait_for_all_nodes` `crates/orbivisor-api/tests/hotplug.rs::the_hotplug_action_needs_a_running_vm_and_the_feature` `crates/orbivisor-api/tests/hotplug.rs::put_without_hotplug_keeps_the_old_rules` `crates/orbivisor-api/tests/backup_receive.rs::hotplug_maximums_are_kept_only_when_every_node_knows_hotplug` | 시험 |
| 켤 때 핫플러그 자리를 둔다 | `crates/orbivisor-reconciler/src/worker.rs::hardware_at_start` `crates/orbivisor-types/src/hotplug.rs::at_start` `crates/orbivisor-types/src/hotplug.rs::start_spec` | `crates/orbivisor-reconciler/tests/hotplug.rs::starts_with_a_hotplug_layout_when_every_node_has_hotplug` `crates/orbivisor-reconciler/tests/hotplug.rs::starts_without_a_layout_while_a_node_lacks_hotplug` `crates/orbivisor-reconciler/tests/hotplug.rs::node_capabilities_limit_the_layout` `crates/orbivisor-types/src/hotplug.rs::hugepage_vms_skip_memory_hotplug_without_virtio_mem_prealloc` | 시험 |
| 노드는 자기 핫플러그 능력을 알린다 | `crates/orbivisor-qemu/src/host.rs::hotplug_caps` `crates/orbivisor-driver/src/qemu.rs::hotplug_caps` `crates/orbivisord/src/member.rs` `crates/orbivisord/src/checks.rs` | `crates/orbivisor-qemu/src/host.rs::hotplug_caps_read_the_arch_and_the_device_list` `crates/orbivisor-qemu/src/host.rs::virtio_mem_prealloc_is_read_from_the_device_help` `crates/orbivisor-driver/src/qemu.rs::hotplug_caps_read_the_device_list` `crates/orbivisord/src/bootstrap.rs::registration_records_the_hotplug_capabilities` `crates/orbivisord/src/checks.rs::the_hotplug_capabilities_are_written_again_when_cleared` | 시험 |
| vCPU는 켤 때 수와 상한 사이에서 바로 바꾼다 | `crates/orbivisor-types/src/hotplug.rs::cpu_changes` `crates/orbivisor-driver/src/qemu.rs::set_vcpus` | `crates/orbivisor-types/src/hotplug.rs::vcpus_grow_within_the_maximum` `crates/orbivisor-types/src/hotplug.rs::vcpus_outside_the_running_range_wait_for_restart` `crates/orbivisor-driver/src/qemu.rs::set_vcpus_adds_and_removes_cpus_at_their_slots` | 시험 |
| 메모리는 켤 때 크기와 상한 사이에서 바로 바꾼다 | `crates/orbivisor-types/src/hotplug.rs::memory_changes` `crates/orbivisor-driver/src/qemu.rs::set_memory` | `crates/orbivisor-types/src/hotplug.rs::memory_grows_and_shrinks_within_the_maximum` `crates/orbivisor-api/tests/hotplug.rs::memory_is_plugged_and_unplugged` `crates/orbivisor-driver/src/qemu.rs::set_memory_moves_the_requested_size` | 시험 |
| 실행 중에 할 수 없는 변경은 보류로 남긴다 | `crates/orbivisor-types/src/hotplug.rs::changes` `crates/orbivisor-api/src/tasks/hotplug.rs::run` `crates/orbivisor-api/src/tasks/hotplug.rs::pending_warning` `crates/orbivisor-types/src/hotplug.rs::cpu_changes` `crates/orbivisor-types/src/hotplug.rs::memory_changes` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` `crates/orbivisor-types/src/share.rs::in_use` | `crates/orbivisor-api/tests/hotplug.rs::put_leaves_restart_changes_pending` `crates/orbivisor-api/tests/hotplug.rs::memory_without_virtio_mem_is_left_pending` `crates/orbivisor-api/tests/hotplug.rs::gpu_changes_wait_for_the_next_start` `crates/orbivisor-types/src/hotplug.rs::vcpus_outside_the_running_range_wait_for_restart` `crates/orbivisor-types/src/hotplug.rs::topology_and_model_changes_need_a_restart` `crates/orbivisor-types/src/hotplug.rs::a_changed_maximum_alone_waits_for_restart_and_blocks_the_live_change` `crates/orbivisor-types/src/hotplug.rs::vcpus_are_unsupported_without_cpu_hotplug_or_layout` `crates/orbivisor-types/src/hotplug.rs::memory_without_virtio_mem_or_with_a_new_maximum_waits` `crates/orbivisor-types/src/hotplug.rs::firmware_and_machine_need_a_restart` `crates/orbivisor-types/src/hotplug.rs::cdrom_boot_order_is_pending_until_restart` `crates/orbivisor-types/src/hotplug.rs::cloud_init_changes_are_pending_until_restart` `crates/orbivisor-types/src/hotplug.rs::records_and_compares_tpm_secure_boot_and_agent_channel` | 시험 |
| 켜는 동안 바뀐 하드웨어도 보류로 남긴다 | `crates/orbivisor-reconciler/src/worker.rs::changed_while_starting` | `crates/orbivisor-reconciler/tests/hotplug.rs::changes_made_while_starting_are_left_pending` `crates/orbivisor-reconciler/tests/cdrom.rs::cdrom_and_cloud_init_changes_made_while_starting_are_left_pending` | 시험 |
| 도는 하드웨어를 기록한다 | `crates/orbivisor-reconciler/src/worker.rs::hardware_at_start` `crates/orbivisor-driver/src/qemu.rs::saved_hardware` | `crates/orbivisor-reconciler/tests/hotplug.rs::a_restart_after_a_crash_records_new_hardware` `crates/orbivisor-reconciler/tests/hotplug.rs::reattaching_keeps_the_record_or_writes_a_legacy_one` `crates/orbivisor-reconciler/tests/hotplug.rs::starts_with_a_hotplug_layout_when_every_node_has_hotplug` `crates/orbivisor-reconciler/tests/hotplug.rs::status_writes_keep_hardware_written_meanwhile` | 시험 |
| 켤 때 단 장치는 두고 빈 포트가 있을 때만 붙인다 | `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-api/src/vms.rs::device_error` `crates/orbivisor-types/src/hotplug.rs::plan_devices` `crates/orbivisor-types/src/hotplug.rs::device_changes` | `crates/orbivisor-api/tests/hotplug.rs::put_adds_and_removes_disks_at_the_end_only` `crates/orbivisor-api/tests/hotplug.rs::put_refuses_nic_changes_and_a_ninth_device` `crates/orbivisor-types/src/hotplug.rs::devices_need_a_layout_and_a_free_port` | 시험 |
| 정해진 차례로 하고 첫 실패에서 멈춘다 | `crates/orbivisor-types/src/hotplug.rs::plan` `crates/orbivisor-api/src/tasks/hotplug.rs::run` `crates/orbivisor-api/src/tasks/hotplug.rs::skipped` | `crates/orbivisor-types/src/hotplug.rs::steps_run_removals_then_cpu_then_memory_then_additions` `crates/orbivisor-types/src/hotplug.rs::media_changes_come_after_removals_and_resources_and_before_additions` `crates/orbivisor-api/tests/hotplug.rs::a_device_change_the_running_vm_cannot_take_is_undone` | 시험 |
| 붙이지 못한 장치는 스펙에서 되돌린다 | `crates/orbivisor-api/src/tasks/hotplug.rs::undo_devices` `crates/orbivisor-api/src/tasks/hotplug.rs::deactivate` | `crates/orbivisor-api/tests/hotplug.rs::a_failed_disk_add_is_undone_in_the_spec` `crates/orbivisor-api/tests/hotplug.rs::a_device_change_the_running_vm_cannot_take_is_undone` `crates/orbivisor-api/tests/hotplug.rs::a_disk_the_guest_keeps_is_removed_by_the_next_task` | 시험 |
| 게스트가 내려 주지 않은 장치는 다음 Task가 마저 뗀다 | `crates/orbivisor-api/src/tasks/hotplug.rs::run` `crates/orbivisor-driver/src/qemu.rs::unplug` `crates/orbivisord/src/config.rs::hotplug_timeout` | `crates/orbivisor-api/tests/hotplug.rs::a_disk_the_guest_keeps_is_removed_by_the_next_task` `crates/orbivisor-driver/src/qemu.rs::an_unplug_cut_off_after_device_del_is_unfinished` `crates/orbivisord/src/config.rs::the_test_section_changes_the_hotplug_timeout_only_in_qemu_builds` | 시험 |
| 목표에 닿지 못한 vCPU·메모리는 닿은 값을 기록한다 | `crates/orbivisor-api/src/tasks/hotplug.rs::run` `crates/orbivisor-driver/src/qemu.rs::set_vcpus` `crates/orbivisor-driver/src/qemu.rs::set_memory` `crates/orbivisor-types/src/hotplug.rs::cpu_changes` | `crates/orbivisor-api/tests/hotplug.rs::vcpus_are_added_and_a_held_removal_is_recorded` `crates/orbivisor-api/tests/hotplug.rs::a_refused_vcpu_removal_is_left_pending_without_unplugging` `crates/orbivisor-api/tests/hotplug.rs::memory_is_plugged_and_unplugged` `crates/orbivisor-driver/src/qemu.rs::set_memory_moves_the_requested_size` `crates/orbivisor-driver/src/qemu.rs::vcpu_changes_report_how_far_they_got` `crates/orbivisor-driver/src/qemu.rs::vcpus_released_late_are_added_again` `crates/orbivisor-types/src/hotplug.rs::vcpus_still_being_released_are_set_again` | 시험 |
| 도중에 다시 켜지거나 옮겨진 VM은 건드리지 않는다 | `crates/orbivisor-api/src/tasks/hotplug.rs::same_qemu` `crates/orbivisor-api/src/tasks/hotplug.rs::run` | `crates/orbivisor-api/tests/hotplug.rs::a_restart_during_the_task_undoes_nothing` `crates/orbivisor-api/tests/hotplug.rs::a_hotplug_task_waits_for_the_snapshot_before_it` | 시험 |
| 앞선 Task가 붙여 놓은 장치는 그대로 기록한다 | `crates/orbivisor-api/src/tasks/hotplug.rs::run` | `crates/orbivisor-api/tests/hotplug.rs::a_device_an_interrupted_task_added_is_recorded` | 시험 |
| 동작 hotplug는 지금 스펙에 다시 맞춘다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/vms.rs::start_hotplug` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/hotplug.rs::the_hotplug_action_needs_a_running_vm_and_the_feature` `crates/orbivisor-api/tests/hotplug.rs::the_hotplug_action_checks_memory_and_busy_tasks` `crates/orbivisor-api/tests/hotplug.rs::migration_and_hotplug_exclude_each_other` `crates/orbivisor-api/tests/hotplug.rs::vcpus_are_added_and_a_held_removal_is_recorded` | 시험 |
| 하드웨어는 자리 잡은 VM에서만 바꾼다 | `crates/orbivisor-api/src/vms.rs::check_hot_change` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_hotplug_task` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/hotplug.rs::put_waits_for_a_settled_vm` `crates/orbivisor-api/tests/hotplug.rs::put_waits_for_the_hotplug_task` `crates/orbivisor-api/tests/hotplug.rs::put_that_stops_the_vm_waits_for_the_hotplug_task` `crates/orbivisor-api/tests/hotplug.rs::put_waits_for_devices_the_guest_still_holds` | 시험 |
| 도는 QEMU가 없거나 끄면서 바꾸면 다음 시작부터 쓴다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_running_devices` `crates/orbivisor-api/src/vm_firmware.rs::check_secure_boot_change` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/hotplug.rs::put_that_stops_the_vm_changes_hardware_for_the_next_start` `crates/orbivisor-api/tests/hotplug.rs::put_on_a_vm_without_qemu_keeps_the_old_rules` | 시험 |
| 메모리는 노드에 남은 만큼만 바로 늘린다 | `crates/orbivisor-api/src/vms.rs::check_hotplug_memory` `crates/orbivisor-api/src/vms.rs::check_hotplug_room` `crates/orbivisor-types/src/hotplug.rs::allocated_memory_mib` | `crates/orbivisor-api/tests/hotplug.rs::put_needs_unallocated_memory_to_grow_memory` `crates/orbivisor-api/tests/hotplug.rs::the_hotplug_action_checks_memory_and_busy_tasks` `crates/orbivisor-api/tests/hotplug.rs::bound_vms_grow_memory_only_within_their_host_node` `crates/orbivisor-api/src/scheduler.rs::running_memory_above_the_spec_counts_as_allocated` `crates/orbivisor-types/src/hotplug.rs::allocated_memory_takes_the_larger_of_spec_and_running` | 시험 |
| CD 매체와 NIC QoS는 장치를 두고 바꾼다 | `crates/orbivisor-types/src/hotplug.rs::plan_devices` `crates/orbivisor-api/src/tasks/hotplug.rs::run` | `crates/orbivisor-api/tests/hotplug.rs::cdrom_media_change_while_running` `crates/orbivisor-api/tests/hotplug.rs::nic_qos_changes_without_touching_the_device` `crates/orbivisor-types/src/hotplug.rs::changing_media_is_one_step_per_drive_even_without_a_layout` | 시험 |
| 게스트 에이전트는 새로 들어온 vCPU와 메모리를 켠다 | `crates/orbivisor-agent/src/online.rs::tick` `crates/orbivisor-agent/src/main.rs` `crates/orbivisor-agent/src/policy.rs::Policy` | `crates/orbivisor-agent/src/online.rs::a_hot_added_cpu_is_onlined_on_the_tick_after_it_appears` `crates/orbivisor-agent/src/online.rs::a_cpu_that_udev_already_onlined_is_left_alone` `crates/orbivisor-agent/src/online.rs::offline_memory_is_onlined_movable_while_the_ratio_allows_it` | 시험 |
| CLI는 하드웨어 변경의 결과를 알린다 | `crates/orbivisorctl/src/cli.rs::hotplug_result` `crates/orbivisorctl/src/cli.rs::hardware_line` `crates/orbivisorctl/src/cli.rs::pending_lines` | `crates/orbivisorctl/src/cli.rs::pending_lines_show_the_reason_and_detail` `crates/orbivisorctl/src/cli.rs::a_failed_hotplug_task_fails_the_command` `crates/orbivisorctl/src/cli.rs::hardware_line_shows_the_running_layout` `crates/orbivisorctl/src/cli.rs::hardware_changes_wait_only_for_a_hotplug_task` | 시험 |
| 웹의 빠른 크기 변경은 바로 적용할 수 있는 값만 받는다 | `web/src/vms/resize.ts::resizeLimits` `web/src/vms/quick.ts::resizeReason` `web/src/vms/VmResizeDialog.tsx::VmResizeDialog` | `web/src/vms/resize.test.ts` | 시험 |
| 웹은 실패한 변경만 다시 적용하게 한다 | `web/src/vms/detail/PendingChanges.tsx::PendingChanges` | `web/src/vms/VmDetailPage.test.tsx` | 시험 |
| 웹은 게스트가 더한 vCPU·메모리를 켰는지 보인다 | `web/src/vms/hotplug.ts::guestUptake` `web/src/vms/detail/HardwareTab.tsx::GuestUptake` | `web/src/vms/hotplug.test.ts` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 켜진 VM의 공유 폴더 변경 조건을 반영했다. 해당 경계는 코드 대조다.

- **계보**
  - 계획 54가 핫플러그 전체를, 129가 게스트 에이전트의 vCPU·메모리 켜기를 넣었다. 136은 화면과 안내서의 용어를 고쳤다.
  - 지도의 계보에 없지만 코드 주석이 가리키는 계획: 67(NIC QoS), 94(GPU 보류), 137(목록 메뉴의 vCPU·메모리 변경).
- **문서와 코드의 차이**
  - `docs/guide/vms.md`의 표는 실행 중 붙이는 디스크가 virtio-blk뿐이고 가운데 떼기는 409라고 한다. 코드는 scsi 컨트롤러와 함께 켠 VM에 scsi
    디스크도 붙이고, 실행 중 붙인 디스크와 scsi 디스크는 가운데서도 뗀다(`crates/orbivisor-types/src/hotplug.rs::disk_changes`).
  - 안내서는 동작 `hotplug`를 "운영자 권한"이라 한다. 코드는 VM의 `vm.power`를 본다(`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - 안내서의 "다른 작업과"는 409 `vm_busy`만 말한다. OVF 내보내기 중의 동작 `hotplug`는 409 `vm_exporting`이다
    (`crates/orbivisor-api/src/vms.rs::act_on_vm`).
  - 안내서의 표는 부팅 순서를 재시작 때 적용한다고 한다. 코드는 CD-ROM의 부팅 순서만 보류로 두고, 실행 중 디스크의 `boot_order` 변경은 409
    `vm_running`이다(`crates/orbivisor-types/src/hotplug.rs::plan_devices`).
  - 안내서의 보류 항목 목록은 일부만 든다. 코드는 `cloud_init`, `scsi_controller`, `tpm`, `secure_boot`, `guest_agent`, `agent_port`, `gpus`,
    `cdroms[i].boot_order`도 보류로 남긴다(`crates/orbivisor-types/src/hotplug.rs::changes`).
  - 안내서는 켜거나 끄는 중의 하드웨어 변경이 409 `vm_busy`라고 한다. 코드는 끄는 중이면 200으로 받아 다음 시작부터 쓴다
    (`crates/orbivisor-api/src/vms.rs::write_spec`).
  - 안내서와 `write_spec`의 주석은 다시 켜기를 기다리는 VM의 변경도 Task 없이 받는다고 한다. 코드는 그때 `phase`가 `starting`이라 409
    `vm_busy`다(`crates/orbivisor-api/src/vms.rs::check_hot_change`).
- **시험이 없는 시나리오**(이 스펙을 쓰며 읽은 시험에서 찾지 못한 것)
  - 이중화 중 코어·재시작 정책 변경, 기동 중 코어 변경, QEMU가 없거나 정지 요청과 함께 보낸 코어 변경에서 `ft_active`를 먼저 돌려주는 동작은 코드로 확인했다.
  - 스펙을 쓴 뒤 Task를 만들지 못했다, 게스트에 드라이버가 없다, 도는 값으로 되돌리기, 권한(동작 `hotplug`; 같은 경로의 `start`는 403 시험이 있다),
    앞의 핫플러그 Task가 끝나지 않았다(동작 `hotplug`), 라이브 복원 중(실행 중 디스크 변경의 409), 끄는 중인 VM을 다시 켜며 바꾸기, 끄기를 받은
    VM, 다 꺼져야 바꿀 수 있는 값, 정책으로 껐다(정책 파일 읽기만 시험이 있다).
  - 바로 바꿀 수 없는 값으로 바꿨다(켜는 동안; 이유를 정하는 단위 시험만 있다), 떼는 중 NIC QoS만 바꾼 409, 하드웨어 탭에 보이는 글(셈은 시험이 있다).
- **다루지 않는 것**
  - 이중화 설정과 보호 상태 전환은 `vm-ft`에서 다룬다.
  - 켜기·끄기·재시작·미리 보기(`hotplug`의 `dry_run` 거절 포함)와 장치를 바꾼 채 꺼지는 VM — `vm-power`. 꺼진 VM의 설정과 PUT의 그 밖의 검사 —
    `vm-config`. VM의 줄, Task 시간 제한, 중단된 Task — `tasks`.
  - 오버커밋 한도의 409(`overcommit_memory`, `overcommit_cpu`) — `overcommit`. 호스트 예약 값 — `host-reserve`.
  - 디스크 붙이기·떼기 API, scsi 컨트롤러와 가운데 떼기, 부팅 순서 겹침 — `vm-disks`. ISO 넣고 빼기 API — `install-media`.
  - NIC의 값과 QoS 규칙 — `vm-nics`. 켜진 VM의 주소 바꾸기 — `live-nic-ip`. 단순 네트워크와 SDN 사이 옮기기 — `network-migration`. 옮기기가
    Task로 NIC를 다시 잇는 걸음 — `network-migration-steps`. 보안 그룹 규칙 — `security-groups`. NIC를 붙이기 전에 규칙을 넣는 것 — `security-group-enforcement`.
  - NUMA·전용 CPU·hugepages — `numa-pinning`. CPU 모델·플래그 — `cpu-models`. 펌웨어·TPM·보안 부팅 — `vm-firmware`. GPU — `vm-gpus`.
  - 메모리 스냅샷의 제한과 메모리 스냅샷으로 켤 때의 하드웨어(그때는 스냅샷에 적은 배치를 쓴다) — `vm-snapshots`. 마이그레이션이 도는 하드웨어를 보는 규칙 — `live-migration`. 라이브 복원 — `live-restore`. 떼는 중인
    볼륨의 사용 중 판정 — `volumes`. 에이전트의 설치 — `guest-tools`. 정책 파일·지표 — `guest-agent`.
- **남은 의문**
  - 결함 의심: 앞 단계가 실패해 하지 않은 CD-ROM 매체·NIC QoS 단계가 보류로 남지 않는다. 지금 동작 — 하지 않은 단계 가운데 vCPU와 메모리만 `failed`
    보류가 되고, 보류 셈은 매체와 QoS를 견주지 않아 스펙과 도는 값이 달라도 알림이 없다. 의심하는 까닭 — 켜는 동안 바뀐 매체는 보류로 남긴다. 앵커 —
    `crates/orbivisor-api/src/tasks/hotplug.rs::skipped`, `crates/orbivisor-types/src/hotplug.rs::changes`,
    `crates/orbivisor-reconciler/src/worker.rs::changed_while_starting`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: Task가 실패하면 켜진 VM에서 바꾼 NIC 주소·허용 주소가 옛 값으로 돌아갈 수 있다. 지금 동작 — 되돌리기는 NIC를 `status.hardware`의
    기록에서 되살리며 보안 그룹과 QoS만 지금 스펙 것을 두므로, 그 뒤 바꾼 `ips`·`allowed_addresses`·`ip_transition`이 함께 되돌아간다. 이 값의 변경을
    그 기록에 적는 곳은 검색으로 찾지 못했다. 의심하는 까닭 — vCPU 단계만 실패해도 상관없는 주소 변경이 되돌려진다. 앵커 —
    `crates/orbivisor-api/src/tasks/hotplug.rs::undo_devices`, `crates/orbivisor-api/src/ip_transition.rs::apply`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 웹의 "다시 적용" 단추와 API가 보는 권한이 다르다. 지금 동작 — 단추는 `vm.config`가 있으면 보이고 API는 `vm.power`를 요구한다. 의심하는
    까닭 — `vm.config`만 가진 사용자는 보이는 단추를 눌러 거절되고, `vm.power`만 가진 사용자는 할 수 있는 동작의 단추를 보지 못한다. 앵커 —
    `web/src/vms/detail/PendingChanges.tsx::PendingChanges`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: hugepages VM의 메모리를 늘릴 때 보통 메모리로 견준다. 지금 동작 — 오버커밋 한도가 없으면 늘릴 양을 노드의 보통 미할당 메모리와
    견주고 이 VM의 hugepages 메모리까지 거기서 빼므로, hugepages 풀에 자리가 있어도 409 `no_capacity`가 될 수 있다. 의심하는 까닭 — 같은 함수의
    주석은 hugepages VM이 풀에서 쓴다고 하고, 한도가 있는 갈래와 스케줄러의 셈은 hugepages VM을 뺀다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::check_hotplug_memory`, `crates/orbivisor-api/src/scheduler.rs::vm_small_mib`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 다시 켜기를 기다리는 VM의 하드웨어를 바꿀 수 없다. 지금 동작 — QEMU도 하드웨어 기록도 없지만 `phase`가 `starting`이라 409
    `vm_busy`다. 의심하는 까닭 — `write_spec`의 주석과 안내서는 이런 VM의 변경을 Task 없이 받는다고 한다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-reconciler/src/worker.rs::start_stopped`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `vm hotplug --no-wait`가 끝나지 않은 일을 끝났다고 알린다. 지금 동작 — `vm web: hotplug done`을 먼저 찍고 이어서 Task가 시작했다고
    찍는다. 의심하는 까닭 — 기다리지 않았으므로 결과를 모른다. 앵커 — `crates/orbivisorctl/src/cli.rs::hotplug_result`. 코드로만 확인, 재현하지 않음.
  - 의문: 스펙을 쓴 뒤 Task를 만들지 못했거나 Task가 중단되면 `failed` 보류가 없어 웹에 "다시 적용" 단추가 없다. CLI `vm hotplug`로는 맞출 수 있다.
    `crates/orbivisor-api/src/vms.rs::write_spec`, `web/src/vms/detail/PendingChanges.tsx::PendingChanges`.
  - 의문: CPU 기준 해석만 바뀐 보류 `cpu`가 있을 때 웹의 크기 변경 대화상자는 vCPU 칸을 막지만 서버는 vCPU를 바로 바꾼다. 의도인지 정하지 못했다.
    `web/src/vms/resize.ts::resizeLimits`, `crates/orbivisor-types/src/hotplug.rs::cpu_changes`.
  - 대장 `Q-63`(`shared-disks`): 뗀 디스크의 활성화를 거둘 때 같은 노드의 다른 VM을 보지 않는다.
    `crates/orbivisor-api/src/tasks/hotplug.rs::deactivate`.
