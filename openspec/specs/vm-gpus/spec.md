# vm-gpus

> 기준 main `6f633c4b` (2026-12-24) · 도메인 accel · 계보 계획 94, 95, 126 · 안내서 `docs/guide/gpu.md#vm에-gpu-주기`

## Purpose

VM 스펙에 GPU 풀·프로필·개수를 청구로 적으면 스케줄러가 자리가 있는 노드에만 VM을 놓고, 그 노드가 켜는 순간 실제 장치나 vGPU를 골라 QEMU에
붙인 뒤 끌 때 놓는다. GPU가 필요한 VM을 만드는 사용자가 API·CLI·웹으로 쓴다. 풀을 만들고 고치는 일은 `gpu-pools`가, 장치를 찾고 점검하는 일은
`gpu-inventory`가 맡는다.

## Requirements

### Requirement: GPU 청구는 풀과 개수로 적는다

API는 VM 스펙의 `gpus`에서 `pool`과 선택 칸 `profile`·`count`·`device`·`display`·`pin`만 받고, `count`를 주지 않으면 1로, `pin`을 주지 않으면
`hard`로 보아야 한다(SHALL).

#### Scenario: 풀만 적은 청구

- **WHEN** `"gpus": [{"pool": "a100"}]`인 VM을 만든다
- **THEN** 풀 `a100`에서 GPU 1개를 청한 것이고, 기본값인 칸은 저장한 스펙에 나오지 않는다

#### Scenario: 모르는 칸

- **WHEN** 청구에 정의되지 않은 칸을 넣는다
- **THEN** 요청이 거절된다

### Requirement: 풀의 규칙에 맞지 않는 청구를 거절한다

API는 청구가 9개 이상이거나, 개수가 1~8이 아니거나, 없는 풀을 가리키거나, 프로필·장치·메모리 설정이 풀의 방식과 맞지 않으면 400으로 거절해야
한다(SHALL).

#### Scenario: 없는 풀

- **WHEN** 풀 `nope`을 청구한다
- **THEN** 400이고 메시지에 `gpu pool "nope" not found`가 있다

#### Scenario: 프로필이 방식과 맞지 않는다

- **WHEN** passthrough 풀에 `profile`을 주거나, vgpu·mig 풀에 `profile`을 주지 않거나, 풀이 허용하지 않은 형식을 준다
- **THEN** 셋 다 400이다

#### Scenario: 한 vGPU 풀에서 형식 둘

- **WHEN** 한 VM이 같은 vgpu 풀에 서로 다른 형식 두 개를 청구한다
- **THEN** 400이다

#### Scenario: 노드 없는 장치 고정

- **WHEN** VM에 `node`가 없는데 청구에 `device`를 주거나, `device` 없이 `pin: soft`를 준다
- **THEN** 400이다

#### Scenario: 메모리 핫플러그 한도와 함께 쓴다

- **WHEN** `memory_mib`가 4096이고 `max_memory_mib`가 8192인 VM에 GPU를 청구한다
- **THEN** 400이다

### Requirement: 모든 노드가 GPU를 알 때만 청구를 받는다

클러스터에 기능 `gpu`를 알리지 않은 노드가 있는 동안, API는 `gpus`를 쓴 VM 요청을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 업그레이드 도중의 청구

- **GIVEN** 노드 하나가 GPU를 모르는 옛 판이다
- **WHEN** `gpus`를 넣어 `POST /vms`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: GPU를 주려면 `gpu.use`가 있어야 한다

API는 GPU 청구를 새로 넣거나 늘리거나 다른 풀·프로필·장치로 바꾸는 요청을 VM 폴더에 `gpu.use`가 있는 사람에게서만 받아야 한다(SHALL).

#### Scenario: 권한이 없는 역할

- **GIVEN** 폴더에 `vm.create`는 있고 `gpu.use`는 없는 역할을 받은 사용자가 있다
- **WHEN** 그 폴더에 GPU VM을 만든다
- **THEN** 403이고 메시지에 `giving a VM GPUs needs gpu.use on its folder`가 있다

#### Scenario: operator

- **GIVEN** 폴더의 `operator`이고 풀이 그 폴더를 허락한다
- **WHEN** 그 폴더에 GPU VM을 만든다
- **THEN** 201이다

#### Scenario: 청구를 그대로 둔 고치기

- **GIVEN** GPU VM의 다른 설정만 고치는 사용자에게 `gpu.use`가 없다
- **WHEN** 저장된 것과 같은 `gpus`로 `PUT /vms/{id}`를 부른다
- **THEN** `gpu.use`가 없다는 까닭으로는 거절되지 않는다

#### Scenario: 청구를 모두 뺀다

- **GIVEN** GPU VM을 고칠 수 있는 사용자에게 `gpu.use`가 없다
- **WHEN** `gpus`를 빈 목록으로 바꾼다
- **THEN** `gpu.use`가 없다는 까닭으로는 거절되지 않는다

### Requirement: 풀이 허락한 폴더의 VM만 그 풀을 쓴다

풀의 `allowed_folders`가 비어 있지 않으면, API는 VM 폴더나 그 조상이 목록에 있을 때만 그 풀의 새 청구를 받아야 한다(SHALL).

#### Scenario: 허락하지 않은 폴더

- **GIVEN** 풀 `a100`의 `allowed_folders`에 다른 폴더만 있다
- **WHEN** 관리자가 그 풀을 청구하는 VM을 만든다
- **THEN** 관리자라도 403이고 메시지는 `gpu pool "a100" is not allowed for VMs in this folder`다

#### Scenario: 조상 폴더가 허락됐다

- **GIVEN** 풀 `a100`의 `allowed_folders`에 폴더 `team`만 있고 `team` 아래에 폴더 `ml`이 있다
- **WHEN** `gpu.use`가 있는 사용자가 `ml`에 그 풀을 청구하는 VM을 만든다
- **THEN** 폴더를 까닭으로 거절되지 않는다

### Requirement: 켤 VM은 GPU 자리가 있는 노드에만 놓는다

스케줄러는 GPU를 청한 VM을 모든 청구를 한꺼번에 채울 수 있는 노드에만 놓고, 다른 조건에 맞는 노드들에 GPU 자리가 모자라 놓지 못하면 API가 까닭과
함께 409 `insufficient_gpu`로 거절해야 한다(SHALL).

#### Scenario: GPU가 있는 노드로 간다

- **GIVEN** `gpu1`에만 풀 `a100`의 빈 GPU가 하나 있다
- **WHEN** 노드를 주지 않고 `a100`을 청한 VM을 켠 채 만든다
- **THEN** VM이 `gpu1`에 놓인다

#### Scenario: 남은 자리가 없다

- **GIVEN** `gpu1`의 `a100` 하나를 다른 VM이 쓰고 `node1`에는 GPU가 없다
- **WHEN** 관리자가 `a100`을 청한 VM을 켠 채 만든다
- **THEN** 409 `insufficient_gpu`이고 메시지는
  `no node has 1 free GPU in gpu pool a100 (gpu1: 1 in use; node1: no device of gpu pool a100 on this node)`이다
- **AND** VM이 만들어지지 않는다

#### Scenario: 노드를 준 VM

- **GIVEN** `gpu1`의 `a100`이 모두 쓰이고 있다
- **WHEN** `node`를 `gpu1`로 주고 켠 채 만든다
- **THEN** 409 `insufficient_gpu`다

#### Scenario: GPU를 보기 전에 노드가 모두 빠진다

- **GIVEN** 모든 노드가 오프라인이거나 유지보수 중이다
- **WHEN** 노드를 주지 않고 `a100`을 청한 VM을 켠 채 만든다
- **THEN** 409이고 코드는 `insufficient_gpu`가 아니라 `no_node`다

#### Scenario: 꺼진 풀과 제외한 장치

- **GIVEN** 노드에 풀 `pt`의 빈 GPU가 둘 있고 그 가운데 하나는 노드 설정의 `exclude`에 있다
- **WHEN** `pt`를 하나 청한다
- **THEN** 제외하지 않은 GPU를 고른다
- **AND** 풀의 `enabled`가 `false`면 자리가 없고 까닭은 `gpu pool pt is disabled`다

### Requirement: 켜는 중인 VM의 청구도 쓰인 자리로 센다

스케줄러는 노드의 빈 GPU를 셀 때 그 노드에 놓인 다른 VM의 할당과, 켜기로 했지만 아직 할당이 없는 VM의 청구를 모두 빼야 한다(SHALL).

#### Scenario: 아직 켜지지 않은 VM

- **GIVEN** GPU가 하나인 노드에 놓인 VM이 켜라는 상태이고 `status.gpus`는 아직 비어 있다
- **WHEN** 같은 풀을 청한 두 번째 VM의 자리를 찾는다
- **THEN** 그 노드에는 빈 GPU가 없다고 본다

#### Scenario: 꺼진 VM

- **GIVEN** GPU를 청한 VM이 꺼져 있다
- **WHEN** 다른 VM의 자리를 찾는다
- **THEN** 꺼진 VM의 청구는 자리를 쓰지 않는다

### Requirement: GPU VM의 메모리는 오버커밋 없이 센다

스케줄러는 보통 메모리를 쓰는 GPU VM을 켤 노드를 고를 때 클러스터의 메모리 오버커밋 배율과 상관없이 배율 1.0으로 남은 메모리를 견주어야 한다(SHALL).

#### Scenario: 배율 1.5인 클러스터

- **GIVEN** 메모리 배율이 1.5이고 노드 `g1`의 메모리 8192 MiB 가운데 2048 MiB가 남았다
- **WHEN** 메모리 4096 MiB인 GPU VM을 놓으려 한다
- **THEN** 까닭 코드 `overcommit_memory`로 그 노드를 뺀다
- **AND** 글은 `node "g1" has 2048 of 8192 MiB memory left without overcommit; a GPU VM pins its memory and needs 4096 MiB`이다

#### Scenario: hugepages를 쓰는 GPU VM

- **GIVEN** 같은 노드에 보통 메모리가 2048 MiB 남았다
- **WHEN** hugepages로 메모리 4096 MiB를 받는 GPU VM을 놓으려 한다
- **THEN** 이 비교로는 노드를 빼지 않는다

### Requirement: 노드를 볼 수 없는 사용자에게는 노드마다의 까닭을 뺀다

루트의 `cluster.read`가 없는 사용자의 요청이 놓을 노드가 하나도 없어 `insufficient_gpu`로 거절되면, API는 노드마다의 까닭을 메시지에서 빼야
한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 사용자가 폴더의 `operator`이고 루트 `cluster.read`가 없다
- **WHEN** 빈 자리가 없는 풀 `a100`을 청한 VM을 노드를 주지 않고 켠 채 만든다
- **THEN** 409이고 메시지는 `no node has 1 free GPU in gpu pool a100`까지다

### Requirement: passthrough는 격리된 빈 GPU를 통째로 준다

passthrough 풀의 청구에는 아무도 쓰지 않고 IOMMU 그룹이 격리된 장치만, VM이 묶인 NUMA 노드에 가까운 것부터 PCI 주소 순으로 골라야 한다(SHALL).

#### Scenario: 격리되지 않은 장치

- **GIVEN** 풀의 GPU 하나가 다른 장치와 IOMMU 그룹을 나눠 쓴다
- **WHEN** passthrough GPU를 청한다
- **THEN** 그 GPU는 고르지 않는다

#### Scenario: NUMA에 묶인 VM

- **GIVEN** VM이 호스트 NUMA 노드 1에 묶였고 같은 풀의 빈 GPU가 노드 0과 1에 하나씩 있다
- **WHEN** VM을 켠다
- **THEN** NUMA 노드 1의 GPU를 받는다

### Requirement: vGPU는 GPU마다 형식 하나로 채워 담는다

vgpu 풀의 청구에는 이미 같은 형식을 쓰는 GPU를 먼저 고르고, 다른 형식을 쓰는 GPU나 형식의 인스턴스 상한에 닿은 GPU는 고르지 않아야 한다(SHALL).

#### Scenario: 빈 GPU를 아낀다

- **GIVEN** GPU 둘 가운데 하나에 같은 형식의 vGPU가 있고 자리가 남았다
- **WHEN** 그 형식을 하나 더 청한다
- **THEN** 이미 쓰는 GPU에 담고 빈 GPU는 그대로 둔다

#### Scenario: 형식이 가득 찼다

- **GIVEN** Intel GPU `0000:4d:00.0` 하나에 `FLEX170-4` VM 넷이 있다
- **WHEN** `FLEX170-4`를 다섯째로 청한다
- **THEN** 409이고 까닭에 `FLEX170-4 full on 0000:4d:00.0 (4/4)`가 있다

#### Scenario: 다른 형식

- **GIVEN** 같은 GPU에 `FLEX170-4` VM 넷이 있다
- **WHEN** `FLEX170-8`을 청한다
- **THEN** 409이고 까닭에 `GPU types in use: FLEX170-4×4`가 있다

### Requirement: MIG는 만들어 둔 인스턴스를 준다

mig 풀의 청구에는 프로필이 맞고 아무도 쓰지 않는 GPU 인스턴스만 주어야 한다(SHALL).

#### Scenario: MIG 프로필로 청한다

- **GIVEN** 풀의 GPU에 프로필 `3g.40gb`의 빈 GPU 인스턴스가 있다
- **WHEN** 프로필 `3g.40gb`를 청한다
- **THEN** 그 인스턴스를 고르고, 그 위의 vGPU 형식은 풀이 허용한 것 가운데 이름이 가장 앞선 것이다

#### Scenario: vGPU 형식 이름으로 청한다

- **WHEN** 인스턴스 위의 MIG-backed vGPU 형식 이름을 프로필로 준다
- **THEN** 그 형식을 담는 빈 인스턴스를 고른다

#### Scenario: 인스턴스 위에 vGPU 형식이 없다

- **GIVEN** GPU `0000:41:00.0`에 빈 `3g.40gb` 인스턴스가 있지만 그 위의 vGPU 형식을 알리지 않는다
- **WHEN** 프로필 `3g.40gb`를 청한다
- **THEN** 자리가 없고 까닭은 `0000:41:00.0 offers no MIG-backed vGPU type on 3g.40gb`다

### Requirement: 장치를 고정하면 그 장치를 쓴다

청구에 `device`가 있으면 그 주소의 장치만 고르고, `pin`이 `soft`일 때만 그 장치를 쓸 수 없으면 같은 풀의 다른 장치를 골라야 한다(SHALL).

#### Scenario: hard 고정

- **GIVEN** 고정한 GPU를 다른 VM이 쓰고 같은 풀의 다른 GPU는 비었다
- **WHEN** `pin`을 주지 않은 청구의 자리를 찾는다
- **THEN** 자리가 없다고 본다

#### Scenario: soft 고정

- **GIVEN** 앞과 같은 상태다
- **WHEN** `pin`이 `soft`다
- **THEN** 비어 있는 다른 GPU를 고른다

#### Scenario: 풀에 없는 장치

- **WHEN** 그 노드의 풀 `pt`에 없는 주소를 hard로 고정한다
- **THEN** 까닭은 `is not in gpu pool pt on this node`로 끝난다

### Requirement: 함께 켜는 VM은 서로 다른 GPU를 받는다

노드는 켜는 VM마다 노드 GPU 잠금 안에서 장치를 골라 예약하고, 다른 VM의 할당이나 예약에 든 장치는 주지 않아야 한다(SHALL).

#### Scenario: 두 VM을 동시에 켠다

- **GIVEN** 노드의 풀에 passthrough GPU가 둘 있다
- **WHEN** GPU를 하나씩 청한 VM 둘을 함께 켠다
- **THEN** 둘은 주소가 다른 GPU를 받는다

### Requirement: 곧 풀릴 까닭이면 기다리고 아니면 켜기를 끝낸다

노드는 다른 VM의 예약이나 아직 끝나지 않은 드라이버 묶기 때문에 GPU를 주지 못하면 VM을 `starting`에 두고 다시 시도하며, 자리가 없으면 VM을
`failed`로 두고 전원 목표를 꺼짐으로 바꿔야 한다(SHALL).

#### Scenario: 드라이버를 아직 묶는 중이다

- **GIVEN** 고른 passthrough GPU가 아직 `vfio-pci`에 묶이지 않았다
- **WHEN** VM을 켠다
- **THEN** VM은 `starting`이고 `last_error`에 `is not bound to vfio-pci yet`이 있으며, 잠시 뒤 다시 시도한다

#### Scenario: 노드에 자리가 없다

- **GIVEN** 노드의 풀 `pt`에 있는 GPU 둘을 도는 VM들이 쓴다
- **WHEN** 이 노드에 놓인 VM이 `pt`를 하나 청하고 켜진다
- **THEN** VM이 `failed`이고 전원 목표가 꺼짐이며, `last_error`에 `this node has only 0 of 1 GPU free in gpu pool pt (2 in use)`가 있다

### Requirement: NVIDIA vGPU는 켤 때 만들고 끌 때 치운다

노드는 VM을 켤 때 고른 형식의 vGPU를 mdev나 VF로 만들고, VM이 꺼지면 그 mdev를 지우거나 VF의 형식을 0으로 되돌려야 한다(SHALL).

#### Scenario: mdev 드라이버

- **GIVEN** 풀의 GPU가 mdev로 vGPU를 만든다
- **WHEN** VM을 켰다 끈다
- **THEN** 켤 때 그 형식의 `create`에 UUID가 쓰이고 `status.gpus`의 `vgpu.uuid`가 같으며, 끄면 그 mdev가 지워진다
- **AND** UUID는 VM id와 VM이 받는 장치의 순번으로 정해져 다시 켜도 같고, 한 청구로 둘을 받으면 UUID도 둘이다

#### Scenario: 벤더 VFIO 드라이버

- **GIVEN** 풀의 GPU가 VF마다 형식을 정한다
- **WHEN** VM을 켰다 끈다
- **THEN** 형식이 없던 VF에 형식 번호가 쓰이고, 끄면 0이 쓰인다

### Requirement: AMD·Intel vGPU는 형식에 맞는 수의 VF를 나눠 준다

노드는 AMD·Intel GPU의 VF를 쓰는 VM이 없을 때만 VF 수를 형식의 수로 바꾸고, AMD GIM이 정한 VF 수는 바꾸지 않으며, IOMMU 그룹이 격리된 빈 VF만 주어야
한다(SHALL).

#### Scenario: Intel GPU의 첫 VM

- **GIVEN** VF를 쓰는 VM이 없고 VF 수가 청한 형식과 다르다
- **WHEN** Intel vGPU VM을 켠다
- **THEN** VF 수가 형식의 수로 바뀌고 VM은 그 가운데 하나를 받는다

#### Scenario: AMD GIM의 VF 수가 다르다

- **GIVEN** 노드가 AMD GPU의 VF 8개와 형식 `MI300X-8`을 알렸고, 그 뒤 GIM의 VF 수가 1로 바뀌었으며 그 VF를 쓰는 VM이 없다
- **WHEN** `MI300X-8`을 청한 VM을 켠다
- **THEN** VF 수를 바꾸지 않고 켜기가 실패하며 `last_error`에 `AMD GIM set 1 VFs`가 있다

#### Scenario: 제외한 VF

- **GIVEN** 노드 설정의 `exclude`에 VF 하나가 있다
- **WHEN** vGPU VM을 켠다
- **THEN** 그 VF는 주지 않는다

#### Scenario: 격리되지 않은 VF

- **GIVEN** 고른 VF가 IOMMU 그룹을 다른 장치와 나눈다
- **WHEN** vGPU VM을 켠다
- **THEN** 켜기가 실패하고 `last_error`에 `shares its IOMMU group with`가 있다
- **AND** 그룹이 아예 없으면 `has no IOMMU group (IOMMU off)`가 있다

### Requirement: 켜기에 실패하면 만든 GPU를 되돌린다

노드는 GPU를 준비하거나 QEMU를 켜다 실패하면 이번 켜기에서 만든 mdev와 VF 형식을 되돌리고 예약을 풀어야 한다(SHALL).

#### Scenario: QEMU가 켜지지 않는다

- **GIVEN** VF에 vGPU 형식을 쓴 뒤의 QEMU 켜기가 오류로 끝나는 노드가 있다
- **WHEN** 그 노드에서 vGPU VM을 켠다
- **THEN** `last_error`에 QEMU 켜기의 오류가 있고 그 VF의 형식이 0으로 돌아가며 `status.gpus`가 비어 있다

#### Scenario: 여러 vGPU 가운데 하나가 실패한다

- **GIVEN** vGPU 여러 개를 청한 VM의 뒤쪽 vGPU를 만들 수 없다
- **WHEN** VM을 켠다
- **THEN** 앞에서 만든 vGPU도 치워지고 할당이 남지 않는다

### Requirement: 받은 GPU를 VM 상태에 적고 꺼지면 지운다

노드는 VM이 켜지면 받은 장치마다 풀·프로필·노드·주소·인스턴스를 `status.gpus`에 적고, VM이 꺼졌다고 적는 같은 기록에서 그 목록을 비워야
한다(SHALL).

#### Scenario: passthrough GPU

- **GIVEN** 풀의 GPU `0000:41:00.0`에 오디오 함수가 함께 있다
- **WHEN** passthrough VM을 켠다
- **THEN** `status.gpus`에 `0000:41:00.0`이 있고 오디오 함수도 VM에 넘어간다
- **AND** VM을 끄면 `status.gpus`가 빈다

#### Scenario: 강제 종료

- **WHEN** 도는 GPU VM을 강제로 끈다
- **THEN** `stopped`가 적히는 바로 그 기록에서 `status.gpus`가 비어, 꺼졌는데 GPU를 쥔 상태가 보이지 않는다

### Requirement: 다시 뜬 노드는 도는 VM의 GPU를 지킨다

`orbivisord`가 다시 뜨면 노드는 도는 QEMU의 저장된 GPU를 예약으로 되살리고, GPU를 처음 찾았을 때 한 번 노드 설정에서 제외하지 않은 GPU에서 이 노드의
VM 할당과 예약에 없는 mdev와 벤더 VFIO VF의 형식을 치워야 한다(SHALL).

#### Scenario: 남은 mdev

- **GIVEN** 제외하지 않은 GPU에, 어느 VM의 할당에도 없는 mdev가 남아 있다
- **WHEN** `orbivisord`가 다시 뜬다
- **THEN** 그 mdev의 `remove`에 1이 쓰이고, 그 뒤의 주기에서는 다시 치우지 않는다

#### Scenario: 남은 VF 형식

- **GIVEN** 제외하지 않은 GPU의 VF 가운데 `0000:41:00.4`는 VM 할당에 있고 `0000:41:00.5`는 없으며 둘 다 형식이 `1155`다
- **WHEN** 다시 뜬 노드가 남은 vGPU를 치운다
- **THEN** `0000:41:00.5`의 형식에만 0이 쓰인다

#### Scenario: QEMU가 계속 돈다

- **GIVEN** GPU VM의 QEMU가 도는 채 `orbivisord`만 다시 떴다
- **WHEN** 같은 풀을 청한 다른 VM을 켠다
- **THEN** 도는 VM의 GPU는 주지 않는다

### Requirement: GPU마다 전용 PCIe 포트로 붙인다

드라이버는 GPU마다 전용 `pcie-root-port`에 `vfio-pci` 장치로 붙이고, GPU VM에는 메모리 핫플러그 장치를 달지 않아야 한다(SHALL).

#### Scenario: passthrough와 mdev

- **WHEN** passthrough GPU 하나와 mdev vGPU 하나가 있는 VM을 켠다
- **THEN** passthrough는 `host=<PCI 주소>`로, mdev는 `sysfsdev=<mdev 경로>`로 각자의 포트에 붙는다
- **AND** 함께 넘기는 오디오 함수는 같은 포트의 같은 함수 번호에 붙고, `virtio-mem` 장치는 없다

#### Scenario: 노드에 `vfio-pci` 드라이버가 없다

- **GIVEN** 노드의 커널에 `vfio-pci` 드라이버가 올라와 있지 않다
- **WHEN** GPU VM의 명령줄을 만든다
- **THEN** `gpu_vfio_missing: this node has no vfio-pci driver for GPUs`로 시작하는 오류로 실패한다

### Requirement: BAR이 큰 GPU에는 주소 창을 넓힌다

드라이버는 붙이는 GPU의 64비트 BAR 합이 16 GiB를 넘는 q35 VM에는 합의 두 배 이상인 2의 거듭제곱 크기로, BAR을 담을 창이 512 GiB를 넘어야 하는 aarch64
`virt` VM에는 그 창의 크기로 64비트 PCI 창을 넓혀야 한다(SHALL).

#### Scenario: 큰 BAR의 GPU

- **GIVEN** 64비트 BAR이 128 GiB인 GPU를 KVM q35 VM에 붙인다
- **WHEN** 명령줄을 만든다
- **THEN** `pci-hole64-size`가 256 GiB 이상이고 CPU에 `host-phys-bits=on`이 붙는다

#### Scenario: 작은 BAR의 GPU

- **GIVEN** 64비트 BAR의 합이 16 GiB 이하다
- **WHEN** 명령줄을 만든다
- **THEN** 창 크기를 따로 주지 않는다

#### Scenario: BAR이 큰 GPU 여덟 장

- **GIVEN** 64비트 BAR 합이 저마다 256 GiB + 32 MiB인 GPU 여덟 장을 KVM VM에 붙인다
- **WHEN** UEFI로 켜는 q35 VM의 명령줄을 만든다
- **THEN** `pci-hole64-size`가 `8192G`이고 OVMF의 64비트 창 `X-PciMmio64Mb`가 `8388608`이다
- **AND** aarch64 `virt` VM이면 `-machine`에 `highmem-mmio-size=4096G`가 붙는다

### Requirement: `display`를 켠 GPU가 주 화면이 된다

청구의 `display`가 `true`면 드라이버는 흉내 화면 장치를 빼고, BIOS로 켜는 q35 VM의 PCI GPU에는 `x-vga=on`을 주어야 한다(SHALL).

#### Scenario: BIOS VM

- **WHEN** `display`가 `true`인 passthrough GPU VM을 BIOS로 켠다
- **THEN** 명령줄에 `VGA,id=video0`이 없고 GPU에 `x-vga=on`이 있다

#### Scenario: UEFI VM

- **WHEN** 같은 청구의 VM을 UEFI로 켠다
- **THEN** `x-vga=on`을 주지 않는다

### Requirement: 붙은 GPU를 Prometheus 지표로 낸다

각 노드는 자기 노드에서 도는 VM에 붙은 GPU마다 `orbivisor_gpu_assigned`를 값 1과 레이블 `node`·`gpu`·`vm_id`로 내야 한다(SHALL).

#### Scenario: GPU VM이 도는 노드

- **GIVEN** 노드의 GPU `0000:41:00.0`이 VM에 붙어 있다
- **WHEN** 그 노드의 Prometheus 본문을 읽는다
- **THEN** `gpu`가 `0000:41:00.0`이고 `vm_id`가 그 VM인 `orbivisor_gpu_assigned` 줄의 값이 1이다

#### Scenario: GPU가 없는 노드

- **WHEN** GPU VM이 없는 노드의 본문을 읽는다
- **THEN** `orbivisor_gpu_assigned` 줄이 없다

### Requirement: CLI는 `--gpu` 한 값으로 청구를 적는다

`orbivisorctl`은 `vm create`와 `vm set`의 `--gpu`를 `POOL[:PROFILE][xN][@DEVICE][,soft][,display]`로 읽어 준 값들로 청구 목록 전체를 짓고, 꼴이 틀리면
API를 부르기 전에 실패해야 한다(SHALL).

#### Scenario: 여러 청구

- **WHEN** `--gpu a100x2 --gpu l40s:L40S-4Q`를 준다
- **THEN** 스펙의 `gpus`는 `[{"pool": "a100", "count": 2}, {"pool": "l40s", "profile": "L40S-4Q"}]`다

#### Scenario: 고정과 주 화면

- **WHEN** `--gpu a100@0000:41:00.0,soft,display`를 준다
- **THEN** 청구의 `device`는 `0000:41:00.0`, `pin`은 `soft`, `display`는 `true`다

#### Scenario: `x`와 숫자로 끝나는 풀 이름

- **WHEN** `--gpu rtx6000`을 준다
- **THEN** `count 6000 is not 1-8`이 든 오류로 끝나고, `--gpu rtx6000x1`은 풀 `rtx6000` 한 개로 읽는다

#### Scenario: 있는 청구를 바꾸거나 뺀다

- **GIVEN** VM `train`이 `a100`을 청한다
- **WHEN** `orbivisorctl vm set train --gpu l40s:L40S-4Qx2`를 부른다
- **THEN** 보내는 `gpus`는 `[{"pool": "l40s", "profile": "L40S-4Q", "count": 2}]`뿐이다
- **AND** `--no-gpu`를 주면 보내는 스펙에 `gpus`가 없고, `--gpu`와 `--no-gpu`를 함께 주면 인자 오류로 끝난다

### Requirement: `vm gpu`가 청구와 할당을 보인다

`orbivisorctl`의 `vm gpu`는 VM의 청구와 받은 장치를 보이고, 장치가 있으면 기간을 주지 않을 때 지난 1시간의 GPU 지표 요약을 함께 보여야
한다(SHALL).

#### Scenario: 도는 vGPU VM

- **GIVEN** VM `train`이 `l40s:L40S-4Qx2`를 청해 노드 `svc01`에서 vGPU 둘을 받았다
- **WHEN** `orbivisorctl vm gpu train`을 부른다
- **THEN** `requests: l40s:L40S-4Qx2` 다음에 `POOL`·`PROFILE`·`NODE`·`ADDRESS`·`INSTANCE` 표와 지표 표가 나온다

#### Scenario: 꺼진 VM

- **GIVEN** `a100`을 청한 VM이 꺼져 있다
- **WHEN** `vm gpu`를 부른다
- **THEN** `requests: a100`과 `no GPU assigned (the VM is not running)`이 나온다
- **AND** `-o json`이면 `requests`·`assignments`·`metrics` 세 칸이고 `metrics`는 `null`이다

#### Scenario: GPU가 없는 VM

- **WHEN** GPU를 청하지도 받지도 않은 VM `web`에 `vm gpu`를 부른다
- **THEN** `vm web has no GPUs`만 나온다

#### Scenario: 지표를 읽지 못한다

- **GIVEN** VM이 GPU를 받았지만 GPU 지표 요청이 오류로 끝난다
- **WHEN** `vm gpu`를 부른다
- **THEN** 청구와 할당 표는 그대로 나오고 표준 오류에 `note: no GPU metrics: `로 시작하는 줄이 나온다

### Requirement: 청구를 바꾸면 감사 기록에 남긴다

API는 VM을 만들거나 고쳐 GPU 청구가 바뀌면 감사 기록에 새 청구의 풀·프로필·개수·고정 장치를 적어야 한다(SHALL).

#### Scenario: GPU를 준다

- **WHEN** VM에 `a100` 두 개를 청구하도록 고친다
- **THEN** 감사 내용에 `vm.gpu a100x2`가 있다

#### Scenario: GPU를 모두 뺀다

- **WHEN** GPU VM의 `gpus`를 빈 목록으로 고친다
- **THEN** 감사 내용에 `vm.gpu none`이 있다

### Requirement: 웹의 VM 만들기에서 GPU를 고르고 자리를 미리 본다

웹은 루트 `cluster.read`가 있는 사용자의 VM 만들기에, GPU를 알린 노드와 그 폴더(조상 포함)에 허락된 켜진 GPU 풀이 있고 그 폴더의 `gpu.use`가 있을 때만 GPU
칸을 보이고, 장치를 자동으로 고르는 동안 고른 청구가 들어갈 노드나 까닭을 미리 보여야 한다(SHALL).

#### Scenario: vGPU를 고른다

- **GIVEN** 풀 `l40s`의 `L40S-4Q`가 8개 가운데 5개 비었다
- **WHEN** GPU 칸에서 `l40s`를 고르고 개수를 2로 한다
- **THEN** `L40S-4Q — 5 of 8 free`가 골라져 있고 `Fits: it would start on node-a.`가 보인다
- **AND** 만들면 `gpus`가 `[{"pool": "l40s", "profile": "L40S-4Q", "count": 2}]`인 요청이 간다

#### Scenario: 장치를 손으로 고른다

- **WHEN** 장치를 손으로 골라 만든다
- **THEN** VM의 노드가 그 장치의 노드로 정해지고 청구에 그 `device`가 들어간다
- **AND** 손으로 고르는 동안에는 자리 미리 보기가 없다

#### Scenario: 노드 그룹을 고른다

- **GIVEN** 사용자에게 노드 그룹 `ml`의 `node_group.assign`이 있다
- **WHEN** GPU 풀을 고른 뒤 노드 그룹 `ml`을 고르고 그룹을 선호만 하도록 표시해 만든다
- **THEN** `placement`가 `{"node_group": "ml", "mode": "soft"}`인 요청이 간다
- **AND** 풀을 고르기 전에는 노드 그룹 칸이 없고, 목록에는 `node_group.assign`이 닿는 그룹만 있다

#### Scenario: 이동 정책과 게스트 지표

- **WHEN** GPU 칸에서 풀을 고른다
- **THEN** 이동 정책 칸이 나오고, 정책을 고르지 않으면 요청에 `gpu_policy`가 없다
- **AND** 게스트 지표 칸은 passthrough 풀을 골랐을 때만 나오고, 켜면 요청의 `gpu_guest_metrics`가 `true`다

#### Scenario: GPU 칸이 없는 경우

- **WHEN** GPU를 고르지 않은 채, 쓸 수 있는 풀이 없거나 `gpu.use`가 없거나 GPU를 알린 노드가 없는 클러스터에서 만들기를 연다
- **THEN** GPU 칸이 없다
- **AND** 템플릿에서 만들거나 기밀 VM을 고른 때에도 GPU 칸이 없다

### Requirement: 웹의 GPU 탭에서 청구를 고친다

웹은 GPU를 청했거나 받은 VM에만 GPU 탭과 목록의 GPU 표시를 두고, VM의 청구가 하나 이하이고 사용자에게 `vm.config`와 `gpu.use`가 있을 때만 그 탭에서
청구를 고치게 해야 한다(SHALL).

#### Scenario: GPU가 없는 VM

- **WHEN** GPU를 청하지도 받지도 않은 VM의 상세를 연다
- **THEN** GPU 탭이 없다

#### Scenario: VM 목록의 GPU 열

- **GIVEN** VM 목록에 `a100` 두 개를 청한 VM과 GPU가 없는 VM이 있다
- **WHEN** 목록을 연다
- **THEN** GPU 열이 있고 앞의 VM에 `2× a100`이 보인다
- **AND** GPU를 청하거나 받은 VM이 하나도 없는 목록에는 GPU 열이 없다

#### Scenario: 풀을 그대로 두고 저장한다

- **GIVEN** VM의 청구가 풀 `a100`의 장치 `0000:41:00.0`에 hard로 고정되어 있다
- **WHEN** 풀을 바꾸지 않고 저장한다
- **THEN** 보낸 청구에 `device`가 `0000:41:00.0` 그대로 있다

#### Scenario: GPU를 뺀다

- **WHEN** 풀을 비우고 저장한다
- **THEN** 보낸 `gpus`는 빈 목록이다

#### Scenario: 청구가 여럿이다

- **GIVEN** CLI로 만든 청구가 둘인 VM이 있다
- **WHEN** GPU 탭을 연다
- **THEN** 청구와 할당은 보이고 고치기 단추는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| GPU 청구는 풀과 개수로 적는다 | `crates/orbivisor-types/src/gpu/request.rs::GpuRequest` | `crates/orbivisor-types/src/gpu/request.rs::request_wire_shape` | 시험 |
| 풀의 규칙에 맞지 않는 청구를 거절한다 | `crates/orbivisor-types/src/gpu/request.rs::validate_vm`, `crates/orbivisor-types/src/gpu/request.rs::GpuRequest` | `crates/orbivisor-types/src/gpu/request.rs::vm_gpu_validation_table`, `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 |
| 모든 노드가 GPU를 알 때만 청구를 받는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` | — | 코드 |
| GPU를 주려면 `gpu.use`가 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_gpu_use` | `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 |
| 풀이 허락한 폴더의 VM만 그 풀을 쓴다 | `crates/orbivisor-api/src/vms.rs::check_gpu_use` | `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 |
| 켤 VM은 GPU 자리가 있는 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::gpu_step`, `crates/orbivisor-api/src/scheduler.rs::blocked`, `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-api/tests/gpu_placement.rs::gpu_vms_go_only_to_gpu_nodes_and_a_shortage_says_why`, `crates/orbivisor-types/src/gpu/fit.rs::pools_disabled_missing_excluded` | 시험 |
| 켜는 중인 VM의 청구도 쓰인 자리로 센다 | `crates/orbivisor-api/src/scheduler.rs::gpu_picks` | `crates/orbivisor-api/src/scheduler.rs::gpu_step_table` | 시험 |
| GPU VM의 메모리는 오버커밋 없이 센다 | `crates/orbivisor-api/src/scheduler.rs::gpu_step` | `crates/orbivisor-api/src/scheduler.rs::gpu_step_table` | 시험 |
| 노드를 볼 수 없는 사용자에게는 노드마다의 까닭을 뺀다 | `crates/orbivisor-api/src/vms.rs::hide_node_reasons` | `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 |
| passthrough는 격리된 빈 GPU를 통째로 준다 | `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-types/src/gpu/fit.rs::passthrough_needs_an_unused_isolated_device`, `crates/orbivisor-types/src/gpu/fit.rs::numa_breaks_ties`, `crates/orbivisor-reconciler/tests/gpu.rs::a_numa_bound_vm_gets_the_gpu_of_its_host_node` | 시험 (실기 미확인) |
| vGPU는 GPU마다 형식 하나로 채워 담는다 | `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-types/src/gpu/fit.rs::vgpu_packs_the_same_type_and_keeps_empty_gpus`, `crates/orbivisor-types/src/gpu/fit.rs::vgpu_max_instances_and_types_in_use`, `crates/orbivisor-api/tests/gpu_placement.rs::intel_share_vgpu_is_placed_like_nvidia_vgpu` | 시험 (실기 미확인) |
| MIG는 만들어 둔 인스턴스를 준다 | `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-types/src/gpu/fit.rs::mig_picks_an_unused_instance_of_the_profile` | 시험 (실기 미확인) |
| 장치를 고정하면 그 장치를 쓴다 | `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-types/src/gpu/fit.rs::manual_device_pins_hard_or_soft` | 시험 (실기 미확인) |
| 함께 켜는 VM은 서로 다른 GPU를 받는다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::claim` | `crates/orbivisor-reconciler/tests/gpu.rs::concurrent_starts_get_different_devices` | 시험 (실기 미확인) |
| 곧 풀릴 까닭이면 기다리고 아니면 켜기를 끝낸다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::claim`, `crates/orbivisor-reconciler/src/worker.rs::write_power_off` | — | 코드 (실기 미확인) |
| NVIDIA vGPU는 켤 때 만들고 끌 때 치운다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::claim`, `crates/orbivisor-reconciler/src/gpu_alloc.rs::release` | `crates/orbivisor-reconciler/tests/gpu.rs::mdev_is_created_and_removed`, `crates/orbivisor-reconciler/tests/gpu.rs::vendor_vf_gets_the_type_and_is_cleared`, `crates/orbivisor-driver/src/gpu/vgpu.rs::mdev_uuids_are_stable_v5` | 시험 (실기 미확인) |
| AMD·Intel vGPU는 형식에 맞는 수의 VF를 나눠 준다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::share_vf` | `crates/orbivisor-reconciler/tests/gpu.rs::intel_vf_count_follows_the_profile`, `crates/orbivisor-reconciler/tests/gpu.rs::amd_gim_vfs_are_used_as_they_are`, `crates/orbivisor-reconciler/tests/gpu.rs::an_excluded_vf_is_not_handed_out` | 시험 (실기 미확인) |
| 켜기에 실패하면 만든 GPU를 되돌린다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::undo`, `crates/orbivisor-reconciler/src/worker.rs::start` | `crates/orbivisor-reconciler/tests/gpu.rs::failures_undo_what_was_made` | 시험 (실기 미확인) |
| 받은 GPU를 VM 상태에 적고 꺼지면 지운다 | `crates/orbivisor-reconciler/src/worker.rs::release_gpus` | `crates/orbivisor-reconciler/tests/gpu.rs::passthrough_is_recorded_and_cleared`, `crates/orbivisor-reconciler/tests/gpu.rs::a_forced_stop_releases_the_gpus_in_the_same_record` | 시험 (실기 미확인) |
| 다시 뜬 노드는 도는 VM의 GPU를 지킨다 | `crates/orbivisor-reconciler/src/gpu_alloc.rs::hold_saved`, `crates/orbivisord/src/gpu/keeper.rs::round`, `crates/orbivisor-driver/src/gpu/bind.rs::sweep` | `crates/orbivisord/src/gpu/keeper.rs::sweeps_leftover_mdevs_once`, `crates/orbivisor-driver/tests/gpu.rs::sweep_removes_leftovers_only` | 시험 (실기 미확인) |
| GPU마다 전용 PCIe 포트로 붙인다 | `crates/orbivisor-qemu/src/gpu.rs::gpu_args`, `crates/orbivisor-qemu/src/cmdline.rs::CmdlineError`, `crates/orbivisor-qemu/src/host.rs::HostProfile` | `crates/orbivisor-qemu/src/gpu.rs::passthrough_with_its_audio_function`, `crates/orbivisor-qemu/src/gpu.rs::mdev_vgpus`, `crates/orbivisor-qemu/src/cmdline.rs::gpu_vms_get_vfio_devices_without_virtio_mem`, `crates/orbivisord/tests/vfio.rs::edu_reaches_l2_through_vfio` | 시험 (실기 미확인) |
| BAR이 큰 GPU에는 주소 창을 넓힌다 | `crates/orbivisor-qemu/src/gpu.rs::gpu_args`, `crates/orbivisor-qemu/src/gpu.rs::virt_high_mmio_gib` | `crates/orbivisor-qemu/src/gpu.rs::big_bars_widen_the_q35_hole`, `crates/orbivisor-qemu/src/gpu.rs::eight_gpu_windows_per_model`, `crates/orbivisor-qemu/src/cmdline.rs::big_bar_gpus_widen_cpu_and_machine` | 시험 (실기 미확인) |
| `display`를 켠 GPU가 주 화면이 된다 | `crates/orbivisor-qemu/src/gpu.rs::gpu_args` | `crates/orbivisor-qemu/src/gpu.rs::display_adds_x_vga_only_for_bios`, `crates/orbivisor-qemu/src/cmdline.rs::gpu_vms_get_vfio_devices_without_virtio_mem` | 시험 (실기 미확인) |
| 붙은 GPU를 Prometheus 지표로 낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` | `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines` | 시험 |
| CLI는 `--gpu` 한 값으로 청구를 적는다 | `crates/orbivisorctl/src/gpu.rs::parse_gpu`, `crates/orbivisorctl/src/cli.rs::vm_set_spec` | `crates/orbivisorctl/src/gpu.rs::gpu_request_syntax`, `crates/orbivisorctl/src/gpu.rs::vm_gpu_values_go_into_the_spec`, `crates/orbivisorctl/src/cli.rs::vm_set_gpu_values_and_pinning_keep_the_node_group`, `crates/orbivisorctl/src/cli.rs::parses_gpu_commands` | 시험 |
| `vm gpu`가 청구와 할당을 보인다 | `crates/orbivisorctl/src/gpu.rs::vm_gpu` | `crates/orbivisorctl/src/gpu.rs::vm_gpu_shows_assignments_and_metrics` | 시험 |
| 청구를 바꾸면 감사 기록에 남긴다 | `crates/orbivisor-api/src/vms.rs::gpu_note` | — | 코드 |
| 웹의 VM 만들기에서 GPU를 고르고 자리를 미리 본다 | `web/src/gpu/use/GpuSlot.tsx::GpuSlot`, `web/src/gpu/use/model.ts::poolAllowed`, `web/src/gpu/use/model.ts::withGpu`, `web/src/gpu/use/gate.ts::hasGpus`, `web/src/vmBuilder/Chassis.tsx` | `web/src/gpu/use/GpuSlot.test.tsx` | 시험 |
| 웹의 GPU 탭에서 청구를 고친다 | `web/src/gpu/VmGpuTab.tsx::VmGpuTab`, `web/src/gpu/GpuRequestDialog.tsx::GpuRequestDialog`, `web/src/vms/VmDetailPage.tsx::VmDetailPage`, `web/src/gpu/use/gate.ts::vmHasGpu` | `web/src/gpu/VmGpuTab.test.tsx`, `web/src/gpu/use/lists.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 94가 청구·배치·노드 할당·QEMU 인자·CLI·웹을 만들고, 계획 95가 큰 BAR의 창(OVMF, aarch64 `virt`)을 넓혔으며, 계획 126이 AMD·Intel vGPU(VF 몫)를
  더했다. 남은 vGPU 치우기는 `gpu-pools`에서, 웹 만들기의 노드 그룹 고르기는 `node-groups`에서 넘겨받았다.
- **실기 확인**: 안내서 "한계" 절은 진짜 GPU·NPU로 확인하지 않았고 AMD·Intel vGPU도 실기로 확인하지 않았다고 적고, 계획 94와 95도 같다. 노드 쪽 시험은 가짜
  sysfs를 쓰고, vfio 길은 QEMU의 `edu` 장치로만 시험했다(`crates/orbivisord/tests/vfio.rs`, 기능 `vfio-it`). 2026-12-09 실험실 확인도 GPU 없는 노드였다.
- **문서와 코드의 차이**
  - 설계 2026-12-08 §6.1은 풀에 없는 고정 장치를 400 `gpu_device_not_in_pool`로 거절한다고 한다. 코드에는 그 이름이 없고, 자리 찾기에서 409 `insufficient_gpu`의
    까닭이 된다(꺼진 채 만들면 그대로 받는다). 같은 절의 400 `gpu_memory_not_pinnable`과 `gpu_multi_vgpu_unsupported`도 코드에 없다. 앞의 것은 이름 없이 400이고, 뒤의
    것은 판정 자체가 없다(안내서 "한계"도 그렇게 적는다). 앵커 — `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits`,
    `crates/orbivisor-types/src/gpu/request.rs::validate_vm`
  - 안내서 "권한·감사" — 웹 역할 편집 화면의 권한 목록에는 `gpu.use`가 아직 없다 — 역할 대화상자가 쓰는 목록에 있다(`D-1256`). 앵커 —
    `web/src/auth/permissions.ts::PRIVILEGES`
- **시험이 없는 시나리오**: 코드로만 확인했다.
  - 풀의 규칙에 맞지 않는 청구를 거절한다: "없는 풀"의 메시지(시험은 400만 본다).
  - 권한과 폴더: 청구를 그대로 둔 고치기, 청구를 모두 뺀다, 조상 폴더가 허락됐다, 고치기에서 청구를 늘리거나 바꿀 때의 403(시험은 만들기만 본다).
  - 자리: GPU를 보기 전에 노드가 모두 빠진다, hugepages를 쓰는 GPU VM. "배율 1.5인 클러스터"는 까닭 코드를 배율 1.5에서, 글 전문을 한도가 없는 클러스터에서 따로 단언한다. "노드를 준 VM"은
    GPU가 다 쓰인 노드가 아니라 GPU가 없는 노드로 단언한다.
  - 노드: 격리되지 않은 VF, VF를 쓰는 VM이 있으면 VF 수를 바꾸지 않는 것, `MIG`에서 허용한 형식이 여럿일 때의 이름 차례. "QEMU가 계속 돈다"의 예약 되살리기도 GPU 쪽 시험이 없다 — "다시 뜬 노드는 도는 VM의 GPU를 지킨다"에서 시험이 받치는 것은 남은 mdev와 VF
    형식을 치우는 쪽이다. 노드 루프의 시험 `sweeps_leftover_mdevs_once`는 풀이 하나도 없는 노드에서 치우는 것을 단언한다(`Q-1751`).
  - 붙은 GPU를 Prometheus 지표로 낸다: 자기 노드의 할당만 모으는 것(`renders_gpu_lines`는 넘겨받은 값으로 줄의 꼴과, GPU가 없을 때 줄이 없는 것만 본다).
  - "곧 풀릴 까닭이면 기다리고 아니면 켜기를 끝낸다"는 근거가 `코드`다. 할당기 시험 `concurrent_starts_get_different_devices`가 다른 VM의 예약 때문에 기다리는 것과 자리가
    없다는 글을 단언하지만, `starting`에 머물며 다시 시도하는 것, 드라이버를 기다리는 글, `failed`와 전원 목표를 바꾸는 것은 단언하지 않는다.
  - CLI: `vm gpu`의 "GPU가 없는 VM"과 "지표를 읽지 못한다".
  - 웹: 풀을 고르기 전에 노드 그룹 칸이 없는 것과 그룹 목록의 권한, 정책을 고르지 않은 요청, 게스트 지표 칸, 템플릿과 기밀 VM에 칸이 없는 것, 꺼졌거나 허락되지 않은 풀,
    `vm.config`는 있고 `gpu.use`만 없을 때 고치기 단추가 없는 것, 루트 `cluster.read`가 없는 사용자에게 GPU 칸이 없는 것.
- **다루지 않는 것**
  - 풀 만들기·고치기·자리 통계·드라이버 묶기·MIG 배치 — `gpu-pools`. 장치 찾기·점검·노드 GPU 설정 — `gpu-inventory`
  - GPU 지표와 그 기록의 값, 경보, 게스트 지표를 읽는 조건, GPU 탭의 차트와 게스트 지표 스위치 — `gpu-monitoring`. `vm gpu`가 붙이는 요약의 값도 그쪽 것이다.
  - 섞인 판에서 `gpu_policy`·`gpu_guest_metrics`·`placement.node_group`을 409로 거절하는 것과 기능 `gpu`가 없는 노드를 `gpu_feature_missing`으로 빼는 것 — `gpu-inventory`. API가
    `gpu_guest_metrics`를 받을 때 보는 것은 이 기능뿐이고 GPU 청구가 없는 VM에도 받는다.
  - 도는 VM의 청구를 바꾸면 보류 `gpus`가 되는 것 — `vm-hotplug`. 복제·배포에서 청구를 물려받거나 바꾸는 것 — `templates-clones`
  - 켤 때 다른 노드 고르기 — `vm-power`. GPU 할당량 — `folder-quotas`. 꺼서 옮기기와 이동 정책 `gpu_policy` — `cold-move`. HA — `ha-recovery`
  - 노드 그룹의 권한·배치와 GPU 노드 아끼기 — `node-groups`. hugepages 자리 — `numa-pinning`. 오버커밋 한도와, 한도를 보지 않는 셈(GPU VM의 메모리도 견주지 않는다) — `overcommit`
  - GPU VM에 빈 메모리 돌려주기 장치를 달지 않는 것 — `qemu-isolation`. 흉내 화면과 콘솔 — `vm-console`. 메모리 스냅샷 거절 — `vm-snapshots`
  - 원격 클러스터에 들어간 화면에 GPU 탭이 없는 것 — `fleet-remote-screens`
- **남은 의문** (모두 코드로만 확인, 재현하지 않음)
  - 결함 의심: GPU가 모두 8개를 넘는 VM을 받지만 켜지 못한다. API는 청구마다 8개까지, 청구 8개까지만 보아 합 9개 이상도 받고, QEMU 명령줄은 합이 8개를
    넘으면 `at most 8 GPUs per VM are supported`로 거절해 VM이 `failed`가 되고 꺼진다. 만들 때 막지 않아 사용자는 켜 본 뒤에야 안다. 앵커 —
    `crates/orbivisor-types/src/gpu/request.rs::validate_vm`, `crates/orbivisor-qemu/src/gpu.rs::MAX_GPUS`
  - 결함 의심: 노드가 정해진 GPU VM의 거절 글에 노드 이름이 남는다. 루트 `cluster.read`가 없는 사용자가 노드를 정해 켠 채 만들거나 고치면 `insufficient_gpu`는 ` (` 앞이
    그대로라, `overcommit_memory`·`node_group`·`gpu_reserved`·`folder_reserved`는 손대지 않아 그 노드의 이름이 보인다(`gpu_feature_missing`은 앞선 409
    `cluster_upgrading` 때문에 이 길에서 나오지 않는다). 켜기에서는 `insufficient_gpu` 글에만 남는다. 의심하는 까닭 — 노드를 정하지 않은 요청에서는 이름을 가린다. 같은 갈래가 `Q-553`에 있다. 앵커 — `crates/orbivisor-api/src/vms.rs::hide_node_reasons`,
    `crates/orbivisor-api/src/vms.rs::cpu_reason`
  - 결함 의심: 호스트 콘솔 GPU(`boot_vga`)도 빈 자리로 세고 고를 수 있다. 노드 루프는 그 장치를 `vfio-pci`에 묶지 않아, 관리자가 손으로 묶거나 `exclude`에 넣지 않았으면
    VM이 `starting`에서 다시 시도만 한다. 의심하는 까닭 — 설계 §5.4는 제외 후보로, 위험 표는 기본 제외로 적는다. 앵커 —
    `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits`, `crates/orbivisord/src/gpu/keeper.rs::apply`
  - 결함 의심: 웹 GPU 탭에서 청구를 저장하면 `pin`과 `display`가 사라진다. 고치기 창은 `pool`·`profile`·`count`·`device`만 보내, 풀을 그대로 두고 개수나 정책만 바꿔도
    `pin: soft`는 hard가 되고 주 화면 설정이 꺼진다. 의심하는 까닭 — 같은 창은 청구가 여럿이면 잃지 않으려고 고치기를 막고 고정 장치는 지킨다. 앵커 —
    `web/src/gpu/GpuRequestDialog.tsx::GpuRequestDialog`, `web/src/gpu/VmGpuTab.tsx::VmGpuTab`
  - 결함 의심: 자리 없음의 글이 GPU는 비었지만 메모리가 모자란 노드를 빼고 말한다. 그런 노드와 GPU가 없는 노드가 함께 있으면 뒤 노드의 까닭만 모아
    `no node has 1 free GPU …`라고 답한다. 의심하는 까닭 — 글이 사실과 다르고 실제 까닭인 메모리가 보이지 않는다. 앵커 — `crates/orbivisor-api/src/scheduler.rs::blocked`
  - 결함 의심: NVIDIA 벤더 VFIO vGPU는 노드 설정이 뺀 VF도 준다. VF를 고를 때 다른 VM이 쓰는 VF만 거르고 `exclude`는 보지 않는다(PF를 빼면 GPU째 빠진다). 의심하는 까닭 —
    AMD·Intel의 같은 자리는 뺀 VF를 주지 않고, 설계는 `exclude`를 GPU로 쓰지 않을 장치라고 한다. 안내서는 AMD·Intel만 적는다. 앵커 —
    `crates/orbivisor-reconciler/src/gpu_alloc.rs::vendor_vf`, `crates/orbivisor-reconciler/src/gpu_alloc.rs::claim`
  - 결함 의심(`Q-1748`): 폴더 권한만 있고 루트 `cluster.read`가 없는 사용자는 웹에서 GPU를 고르거나 고치지 못한다. 화면이 노드 목록과 GPU 풀을 읽지 못해 VM 만들기에는 GPU 칸이 나오지
    않는다. GPU 탭에는 `vm.config`와 `gpu.use`만 있으면 고치기 단추가 보이지만, 창의 저장 단추가 늘 꺼져 있어 GPU를 빼지도 못한다. API와 CLI로는 된다. 의심하는 까닭 — 단추를 보이는 조건은 두
    권한만 보는데 창은 풀 목록이 있어야 저장한다. 안내서는 칸의 조건으로 GPU를 알린 노드, `gpu.use`, 쓸 수 있는 풀만 들고, 칸 안에는 `cluster.read`가 없을 때를 위한 갈래가 있다. 앵커 —
    `web/src/vmBuilder/BuilderPage.tsx`, `web/src/gpu/use/GpuSlot.tsx::GpuSlot`, `web/src/gpu/GpuRequestDialog.tsx::GpuRequestDialog`, `web/src/gpu/VmGpuTab.tsx::VmGpuTab`
  - 의문(`Q-1746`): 고정 장치는 PCI 주소로만 견준다. `pin`이 `hard`여도 다른 노드의 같은 풀에 주소가 같은 장치가 있으면, 노드가 막힌 켜기와 HA 복구와 비우기 `restart`가 그 노드를
    고를 수 있다(`soft`가 다른 장치를 쓰는 것은 설계대로다). 설계 §6.1과 §9, 안내서는 고정 VM이 다른 노드로 가지 않는다고 하고, 설계의 HA 대기 글 `pinned to node X`는 코드에 없다.
    앵커 — `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits`, `crates/orbivisor-api/src/vms.rs::start_spec`
  - 의문(`Q-1747`): GPU를 일부만 빼는 고치기도 `gpu.use`를 요구한다. 함수의 주석은 빼기만 하면 보지 않는다고 한다. 앵커 — `crates/orbivisor-api/src/vms.rs::check_gpu_use`
  - 의문: `display: true`인 청구가 둘이거나 그 청구의 개수가 2 이상이어도 받고, BIOS q35 VM이면 PCI GPU마다 `x-vga=on`이 붙는다. QEMU가 어떻게 하는지는 확인하지 못했다. 앵커 —
    `crates/orbivisor-types/src/gpu/request.rs::validate_vm`, `crates/orbivisor-qemu/src/gpu.rs::gpu_args`
  - 의문: 청구의 `pin`이나 `display`만 바꾸면 감사 글 `vm.gpu …`에 바뀐 것이 드러나지 않는다. 앵커 — `crates/orbivisor-api/src/vms.rs::gpu_note`
  - 의문(`Q-1751`): 시작할 때 남은 vGPU 치우기가 노드 설정에서 제외한 GPU도 본다. 제외한 GPU에 Orbivisor가 만들지 않은 mdev나 VF 형식이 있으면 `orbivisord`가 뜰 때 지워진다.
    설계 §7.2는 도는 VM이 없는 것을 치운다고만 하고 제외한 장치를 따로 말하지 않는다. 풀에 들지 않은 GPU도 치우며 이것은 시험 `sweeps_leftover_mdevs_once`가 단언한다. 앵커 — `crates/orbivisord/src/gpu/keeper.rs::round`,
    `crates/orbivisor-driver/src/gpu/bind.rs::sweep`
  - 의문(`Q-1752`): 남은 vGPU를 치우다 쓰기 하나가 실패하면 나머지를 치우지 않고, 다음에 뜰 때까지 다시 하지 않는다. 치웠다는 표시를 먼저 하고 첫 오류에서 돌아온다. 앵커 —
    `crates/orbivisord/src/gpu/keeper.rs::round`, `crates/orbivisor-driver/src/gpu/bind.rs::sweep`
  - 이미 대장에 있는 것: 웹 GPU 탭에서 저장하면 정책 없는 VM에 `gpu_policy: block`이 적히는 것은 `Q-509`, 한 VM이 한 GPU에서 vGPU 둘을 받으면 `orbivisor_gpu_assigned`에 레이블이
    같은 줄이 겹치는 것은 `Q-1703`이다. VM 목록을 읽지 못한 첫 회차에는 할당이 없는 것으로 보아 도는 VM의 vGPU도 예약에 없으면 치울 수 있고(`Q-1736`), 폴더를 합치면
    풀의 `allowed_folders`가 따라오지 않아 옮긴 VM의 청구가 403이 될 수 있다(`Q-808`).
