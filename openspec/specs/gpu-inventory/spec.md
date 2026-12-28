# gpu-inventory

> 기준 main `6f633c4b` (2026-12-24) · 도메인 accel · 계보 계획 94, 95, 126 · 안내서 `docs/guide/gpu.md#준비-점검-읽기`

## Purpose

노드는 자기 PCI 장치에서 GPU와 NPU를 찾아 격리·드라이버·vGPU 형식·MIG·SR-IOV 상태를 클러스터에 알리고, 운영자는 클러스터 GPU 표와 노드마다의
준비 점검을 API·CLI·웹으로 본다. 관리자는 노드마다 GPU로 쓰지 않을 장치와 SR-IOV VF 수를 정한다. 점검은 무엇이 빠졌는지와 고칠 명령을 보여 줄 뿐
호스트를 바꾸지 않는다.

## Requirements

### Requirement: PCI 클래스로 GPU와 NPU를 찾는다

노드는 PCI 클래스가 `0x0300`·`0x0302`·`0x0380`·`0x1200`인 장치를 모두 `status.gpus.devices`에 주소 순으로 담고, NPU로 판정한 장치에만 `kind: "npu"`를
달아야 한다(SHALL).

#### Scenario: 처리 가속기만 만드는 제조사

- **WHEN** 클래스가 `0x1200`인 Rebellions(`1eff`), FuriosaAI(`1ed2`), Intel Gaudi(`1da3`), Tenstorrent(`1e52`), Huawei(`19e5`) 장치가 있다
- **THEN** 다섯 장치의 `kind`는 모두 `npu`다

#### Scenario: GPU 제조사의 처리 가속기

- **WHEN** 클래스가 `0x1200`인 AMD Instinct MI300X(`1002:74a1`)가 있다
- **THEN** GPU이고 `kind` 칸을 쓰지 않는다

#### Scenario: 모르는 제조사와 화면 장치

- **WHEN** 제조사를 모르는 `0x1200` 장치(`1234:5678`)와 클래스가 `0x0300`인 Huawei 관리용 VGA(`19e5:1711`)가 있다
- **THEN** 앞의 것은 `vendor`가 `other`인 NPU이고, 뒤의 것은 GPU다

#### Scenario: 다른 클래스

- **WHEN** 클래스가 `0x0200`인 네트워크 카드가 있다
- **THEN** 목록에 담지 않는다

### Requirement: 모델 이름은 NVML이 먼저고 없으면 알려진 표를 쓴다

노드는 NVML이 아는 장치의 `model`과 `memory_mib`를 NVML 값으로 쓰고, NVML이 모르는 장치의 `model`은 알려진 PCI id 표의 이름으로, 표에도 없으면 빈 글로
두어야 한다(SHALL).

#### Scenario: NVML이 한 장치만 안다

- **GIVEN** `10de:233b`와 `10de:20b5`가 있고 NVML은 앞의 것만 `NVIDIA H200 NVL`, 143771 MiB로 알린다
- **WHEN** 노드가 장치를 찾는다
- **THEN** 앞의 장치는 NVML의 이름과 메모리를 쓴다
- **AND** 뒤의 장치는 `model`이 `NVIDIA A100 PCIe 80GB`이고 `memory_mib`가 없다

#### Scenario: AMD의 메모리

- **WHEN** NVML이 모르는 장치에 sysfs `mem_info_vram_total`이 있다
- **THEN** 그 바이트 수를 MiB로 바꿔 `memory_mib`에 쓴다

### Requirement: IOMMU 그룹에 다른 장치가 있으면 공유로 알린다

노드는 장치의 IOMMU 그룹에 같은 슬롯의 함수와 PCI 다리를 뺀 다른 장치가 없으면 `isolation`을 `isolated`로, 있으면 그 주소들과 함께 `shared`로, 그룹이
없으면 `no_iommu`로 알려야 한다(SHALL).

#### Scenario: 그룹을 나누는 장치

- **GIVEN** GPU `0000:01:00.0`의 그룹에 `0000:01:00.1`과 `0000:00:14.0`이 함께 있다
- **WHEN** 노드가 장치를 찾는다
- **THEN** `isolation`은 `{"state": "shared", "others": ["0000:00:14.0"]}`이고 `functions`는 `["0000:01:00.1"]`이다

#### Scenario: IOMMU가 꺼져 있다

- **WHEN** 장치에 `iommu_group` 링크가 없다
- **THEN** `isolation.state`는 `no_iommu`이고 `iommu_group` 칸이 없다

### Requirement: 호스트의 준비 상태를 sysfs와 procfs로 정한다

노드는 IOMMU·인터럽트 재매핑·`vfio-pci`·NVIDIA 드라이버와 vGPU 관리자의 상태를 커널이 내놓은 파일로, `nvidia.nvml`은 NVML 라이브러리를 열었는지로 정해
`status.gpus`의 `iommu`·`vfio`·`nvidia`에 알려야 한다(SHALL).

#### Scenario: 준비된 노드

- **GIVEN** `/sys/class/iommu`에 항목이 있고 `/proc/interrupts`에 `IR-`가 있으며 `/sys/bus/pci/drivers/vfio-pci`가 있다
- **WHEN** 노드가 상태를 읽는다
- **THEN** `iommu`는 `{"enabled": true, "interrupt_remapping": true}`이고 `vfio`는 `true`다

#### Scenario: 안전하지 않은 인터럽트를 허락했다

- **GIVEN** `/proc/interrupts`에 `IR-`가 없고 `allow_unsafe_interrupts`가 `Y`다
- **WHEN** 노드가 상태를 읽는다
- **THEN** `iommu.interrupt_remapping`은 `true`다

#### Scenario: vGPU 관리자

- **GIVEN** `/proc/driver/nvidia/version`이 `535.183.04`이고 NVIDIA GPU가 mdev 형식을 낸다
- **WHEN** 노드가 상태를 읽는다
- **THEN** `nvidia`는 `driver: "535.183.04"`, `vgpu_manager: true`, `mode: "mdev"`다(VF가 형식을 내면 `vendor_vfio`)

### Requirement: 장치가 낼 수 있는 vGPU 형식을 알린다

노드는 mdev 형식은 그 형식을 낸 장치의, NVIDIA 벤더 VFIO VF의 형식과 AMD·Intel SR-IOV의 몫 형식은 물리 장치(PF)의 `vgpu_types`에 이름·framebuffer·자리
수로 담아야 한다(SHALL).

#### Scenario: 형식 이름

- **WHEN** 드라이버가 형식을 `GRID T4-1B`나 `NVIDIA L40S-4Q`로 적는다
- **THEN** `name`은 앞말을 뗀 `T4-1B`, `L40S-4Q`다

#### Scenario: Intel SR-IOV

- **GIVEN** `xe`에 묶인 Flex 170(`8086:56c0`)이 VF를 31개까지 켤 수 있다
- **WHEN** 노드가 형식을 정한다
- **THEN** 형식은 `FLEX170-1`·`-2`·`-4`·`-8`·`-16`이다
- **AND** `FLEX170-4`는 `id`가 `sriov-4`, `framebuffer_mib`가 4096, `max_instances`가 4다

#### Scenario: AMD GIM

- **GIVEN** `gim`에 묶인 MI300X에 VF 8개가 켜져 있다
- **WHEN** 노드가 형식을 정한다
- **THEN** 형식은 `MI300X-8` 하나다. 켜진 VF가 없으면 형식도 없다

#### Scenario: 몫을 내지 못하는 드라이버

- **WHEN** AMD GPU가 `amdgpu`에 묶였거나, Intel GPU가 SR-IOV 디렉터리(`prelim_iov`·`iov`) 없는 `i915`에 묶였다
- **THEN** 몫 형식이 없다

#### Scenario: Intel GVT-g

- **GIVEN** 내장 GPU가 이름 파일 없이 mdev 형식 `i915-GVTg_V5_4`를 내고 설명이 `low_gm_size: 128MB`, `high_gm_size: 512MB`다
- **WHEN** 노드가 형식을 정한다
- **THEN** `name`은 `GVTg_V5_4`, `framebuffer_mib`는 640, `max_instances`는 4다

### Requirement: 벤더 VFIO 형식은 VF가 모두 차도 잃지 않는다

노드는 VF에서 본 NVIDIA 벤더 VFIO 형식을 PF마다 기억해, 모든 VF가 형식을 가져 만들 수 있는 형식 목록이 비어도 PF의 `vgpu_types`와 `current_vgpu_type`을
그 기억으로 채워야 한다(SHALL).

#### Scenario: 남은 VF까지 찼다

- **GIVEN** 앞서 PF `0000:41:00.0`에서 `L40S-4Q`와 `L40S-12Q`를 보았다
- **WHEN** 모든 VF에 `L40S-4Q`가 쓰여 만들 수 있는 형식이 비었다
- **THEN** `vgpu_types`는 그대로 두 형식이고 `current_vgpu_type`은 `L40S-4Q`다

#### Scenario: 노드 데몬을 다시 시작했다

- **WHEN** `orbivisord`가 다시 시작한다
- **THEN** 데이터 디렉터리의 `gpu/vgpu-types.json`에서 기억을 읽는다

### Requirement: HGX NVSwitch는 GPU가 아니라 따로 알린다

노드는 PCI id가 `10de:1af1`이나 `10de:22a3`인 NVSwitch를 `devices`에 넣지 않고 `status.gpus.nvswitches`에 주소로 담아야 한다(SHALL).

#### Scenario: HGX H100

- **WHEN** H100(`10de:2330`) 8개와 NVSwitch(`10de:22a3`) 4개가 있다
- **THEN** `devices`는 8개이고 `nvswitches`는 NVSwitch의 주소 4개다

### Requirement: 막힌 NVML은 2초에서 끊고 오류로 알린다

노드는 NVML 호출이 2초 안에 답하지 않으면 그 호출을 오류로 끝내고 찾기의 나머지를 이어 가며, 그 글을 `status.gpus.error`에 남겨야 한다(SHALL).

#### Scenario: NVML이 막혔다

- **WHEN** 장치 목록을 묻는 NVML 호출이 2초를 넘긴다
- **THEN** `error`는 `NVML did not answer within 2000 ms`다
- **AND** 장치는 sysfs로 찾은 만큼 담기고 `mig`는 없다

#### Scenario: 막힌 동안의 다음 호출

- **WHEN** 앞 호출이 아직 끝나지 않았는데 다시 부른다
- **THEN** 기다리지 않고 같은 오류다. 앞 호출이 끝나면 다시 답한다

### Requirement: 시작할 때와 60초마다, 관련 리소스가 바뀔 때 다시 찾는다

Linux 노드는 시작할 때, 60초마다, 그리고 GPU 풀·노드 그룹·VM·자기 노드 리소스가 바뀔 때마다 장치를 다시 찾아야 한다(SHALL).

#### Scenario: 노드 설정이 바뀌었다

- **WHEN** 관리자가 이 노드의 `spec.gpu`를 바꾼다
- **THEN** 60초를 기다리지 않고 다시 찾는다

#### Scenario: 다른 노드가 바뀌었다

- **WHEN** 다른 노드의 리소스만 바뀐다
- **THEN** 그 때문에 다시 찾지 않는다

#### Scenario: Linux가 아닌 노드

- **WHEN** 노드가 macOS에서 돈다
- **THEN** 찾기를 돌리지 않고 `status.gpus`를 쓰지 않는다

### Requirement: 찾은 것이 바뀌었을 때만 노드 상태에 쓴다

노드는 찾은 결과가 저장된 `status.gpus`와 다르고 다른 모든 노드가 기능 `gpu`를 알릴 때만 쓰며, GPU가 하나도 없으면 `status.gpus`를 비워 두어야 한다(SHALL).

#### Scenario: 바뀐 것이 없다

- **GIVEN** 장치 두 개를 이미 알렸다
- **WHEN** 다시 찾은 결과가 같다
- **THEN** 노드 리소스의 `revision`이 그대로다

#### Scenario: GPU가 없는 노드

- **WHEN** GPU 풀이 있는 클러스터에서 GPU 없는 노드가 거듭 찾는다
- **THEN** 노드 상태와 `revision`이 그대로이고 호스트에 아무것도 쓰지 않는다

#### Scenario: GPU 없이 다른 것만 보인다

- **WHEN** GPU 장치는 없고 NVSwitch나 NVIDIA 드라이버, NVML 오류만 있다
- **THEN** `status.gpus`를 쓰지 않아 그 NVSwitch와 오류도 노드 상태에 나오지 않는다

#### Scenario: 섞인 판

- **GIVEN** 기능 `gpu`를 알리지 않은 노드가 있다
- **WHEN** 새 노드가 GPU를 찾는다
- **THEN** `status.gpus`를 쓰지 않는다

### Requirement: 장치마다 쓰는 VM을 함께 알린다

노드는 자기에게 놓인 VM 할당과 켜는 중인 VM의 예약을 보고 장치마다 쓰는 VM의 id를 `in_use_by`에 담아야 한다(SHALL).

#### Scenario: VM이 장치를 받았다

- **WHEN** VM의 `status.gpus`에 이 노드의 `0000:02:00.0`이 적힌다
- **THEN** 그 장치의 `in_use_by`는 그 VM의 id 하나다

#### Scenario: AMD·Intel 몫을 쓰는 VM

- **GIVEN** VF 4개가 켜진 Flex 170을 VM이 쓴다
- **WHEN** 노드가 다시 찾는다
- **THEN** PF의 `current_vgpu_type`은 `FLEX170-4`다. 쓰는 VM이 없으면 이 칸이 없다

### Requirement: 모든 노드가 기능을 알 때만 GPU 리소스와 칸을 받는다

API는 기능 `gpu`를 알리지 않은 노드가 하나라도 있으면 GPU 풀이나 노드 그룹을 만들거나 고치는(지우기는 뺀다) 요청, 노드의 `spec.gpu`를 바꾸는 요청, `gpu_policy`·
`gpu_guest_metrics`·`placement.node_group`을 쓴 VM 요청을 409 `cluster_upgrading`으로 거절하고, 스케줄러는 그 기능이 없는 노드에 GPU VM을 놓지 않아야 한다(SHALL).

#### Scenario: 섞인 판에서 노드 그룹이나 GPU 풀을 만든다

- **GIVEN** 롤링 업그레이드 중이라 `gpu`를 알리지 않은 노드가 남아 있다
- **WHEN** 관리자가 새 노드에서 올바른 스펙으로 `POST /node-groups`나 `POST /gpu-pools`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `placement.node_group`을 적은 `POST /vms`도 같다
- **AND** `PUT /node-groups/{key}`도 같지만 `DELETE /node-groups/{key}`는 이 까닭으로 거절하지 않는다

#### Scenario: 섞인 판에서 정책만 적은 VM을 만든다

- **GIVEN** 같은 클러스터다
- **WHEN** `gpus` 없이 `gpu_policy`가 `restart`인 `POST /vms`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 노드 GPU 설정을 바꾼다

- **GIVEN** 같은 클러스터다
- **WHEN** 관리자가 `spec.gpu.exclude`를 바꾸는 `PUT /nodes/{key}`를 부른다
- **THEN** 409 `cluster_upgrading`이다. `spec.gpu`가 저장된 값과 같으면 이 까닭으로 거절하지 않는다

#### Scenario: 기능이 없는 노드에 놓기

- **WHEN** GPU를 청한 VM의 자리를 `gpu`가 없는 노드에서 본다
- **THEN** 그 노드는 `gpu_feature_missing`으로 빠진다. GPU를 청하지 않은 VM은 이 까닭으로 빠지지 않는다

### Requirement: 클러스터 GPU 표는 장치와 풀과 쓰는 VM을 함께 보인다

API는 루트 `cluster.read`가 있는 요청의 `GET /gpus`에 모든 노드가 알린 장치를 노드 이름과 주소 순으로, 장치마다 가진 풀(`pool`)·놓인 VM 할당(`uses`)·최근
표본(`sample`)을 붙여 답해야 한다(SHALL).

#### Scenario: 한 장치를 VM이 쓴다

- **GIVEN** 노드 `gpu1`의 A100 두 개를 풀 `a100`이 갖고 VM `train`이 `0000:40:00.0`을 쓴다
- **WHEN** viewer가 `GET /gpus`를 부른다
- **THEN** 200이고 `items`의 첫 줄은 `node_name`이 `gpu1`, `pool`이 `a100`, `uses[0].vm_name`이 `train`이다
- **AND** 둘째 줄에는 `uses`가 없다

#### Scenario: 표본

- **WHEN** 노드의 최근 60초 표본을 읽는다
- **THEN** 그 가운데 마지막 표본에서 같은 주소의 값을 `sample`에 담는다

#### Scenario: 표본을 읽지 못한다

- **WHEN** 노드가 오프라인이거나 지표를 답하지 않는다
- **THEN** 요청은 200이고 그 노드의 장치도 나오며 `sample`만 빠진다

#### Scenario: 권한이 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 준비 점검은 저장된 상태로만 셈하고 호스트를 바꾸지 않는다

API는 루트 `cluster.read`가 있는 요청의 `GET /nodes/{key}/gpu-check`에 저장된 노드 상태·노드 설정·풀·노드 그룹만으로 셈한 줄(`item`·`state`·`detail`,
있으면 `fix`)을 답하고, 노드에 묻거나 호스트를 바꾸지 않아야 한다(SHALL).

#### Scenario: GPU를 알리지 않은 노드

- **WHEN** `status.gpus`가 없는 노드의 점검을 부른다
- **THEN** 200이고 `items`는 `item`이 `gpus`, `state`가 `warn`인 한 줄이다

#### Scenario: 고칠 명령

- **WHEN** IOMMU가 꺼진 노드의 점검을 부른다
- **THEN** `iommu` 줄의 `fix`에 `grubby … && reboot` 명령이 글로 담긴다. API도 노드도 그 명령을 실행하지 않는다

#### Scenario: 없는 노드

- **WHEN** 없는 노드 이름으로 부른다
- **THEN** 404 `not_found`다

### Requirement: 점검은 호스트 줄을 정한 차례로 먼저 보인다

준비 점검은 찾기 오류, IOMMU, 인터럽트 재매핑, vfio, NVIDIA, NVLink 패브릭의 차례로 호스트 줄을 장치 줄보다 먼저 내고, NVIDIA 드라이버와 vGPU 관리자의 줄은
vgpu·mig 풀이 이 노드의 NVIDIA 장치를 가질 때만 내야 한다(SHALL).

#### Scenario: 준비되지 않은 호스트

- **WHEN** IOMMU가 꺼져 있고 `vfio-pci`가 실리지 않았다
- **THEN** `iommu`와 `vfio`가 `fail`이고 저마다 `fix`가 있다. `interrupt remapping` 줄은 없다

#### Scenario: 재매핑이 꺼졌다

- **WHEN** IOMMU는 켜졌고 인터럽트 재매핑이 꺼졌다
- **THEN** `interrupt remapping`은 `warn`이고 `fix`는 `allow_unsafe_interrupts=1`을 적는 명령이다

#### Scenario: vGPU 관리자가 없다

- **GIVEN** mig 풀이 이 노드의 NVIDIA GPU를 갖는다
- **WHEN** 드라이버 `550.90.05`는 있고 vGPU 관리자와 NVML이 없다
- **THEN** `nvidia vgpu manager`는 `fail`, `nvml`은 `warn`이다

#### Scenario: NVIDIA 드라이버가 없다

- **WHEN** vgpu 풀이 NVIDIA GPU를 갖는데 드라이버가 실리지 않았다
- **THEN** `nvidia driver`가 `fail`이고 `nvidia vgpu manager`와 `nvml` 줄은 없다
- **AND** 드라이버가 실린 노드에는 풀이 없어도 `nvml` 줄이 나온다

#### Scenario: NPU만 있는 노드

- **WHEN** vgpu 풀이 NPU만 갖는 노드를 점검한다
- **THEN** `nvidia`로 시작하는 줄이 없다

### Requirement: passthrough 풀의 장치는 격리와 드라이버로 판정한다

준비 점검은 passthrough 풀이 가진 장치를 IOMMU 그룹이 없거나 나뉘면 `fail`로, 격리됐으면 호스트 화면(`boot_vga`)일 때는 드라이버와 무관하게 `warn`, 아닐 때는
`vfio-pci`에 묶였으면 `ok`, 아직 아니면 `warn`으로 보여야 한다(SHALL).

#### Scenario: 묶인 장치

- **WHEN** 격리된 장치가 `vfio-pci`에 묶였고 그룹이 3이다
- **THEN** `ok`이고 `detail`은 `passthrough gpu pool pt, vfio-pci, IOMMU group 3`이다

#### Scenario: 그룹을 나누는 장치

- **WHEN** 장치가 `0000:40:01.0`과 그룹을 나눈다
- **THEN** `fail`이고 `detail`에 그 주소가 나온다
- **AND** 그룹이 없는 장치도 `fail`이고 `detail`은 `has no IOMMU group (IOMMU off)`다

#### Scenario: 호스트 화면

- **WHEN** 격리되고 `vfio-pci`에 묶인 `boot_vga` 장치 `0000:03:00.0`을 풀이 갖는다
- **THEN** `warn`이고 `fix`는 `orbivisorctl node gpu set n1 --exclude 0000:03:00.0`이다

#### Scenario: 풀 밖의 장치

- **WHEN** 어느 풀도 갖지 않는 장치가 있다
- **THEN** `ok`이고 `detail`은 `not in a gpu pool`이다. 노드 설정이 뺀 장치면 `excluded by node config`다

### Requirement: vgpu·mig 풀의 장치는 나눌 수 있는지로 판정한다

준비 점검은 vgpu·mig 풀이 가진 장치 가운데 그 방식을 내지 못하는 제조사의 장치를 `fail`로, NVIDIA 장치를 vGPU 형식의 수나 MIG 상태로 판정해 보여야 한다(SHALL).

#### Scenario: NPU를 mig 풀에 넣었다

- **WHEN** FuriosaAI NPU를 mig 풀이 갖는다
- **THEN** `fail`이고 `detail`은 `only NVIDIA GPUs offer mig; put this NPU in a passthrough pool`로 시작한다

#### Scenario: 형식이 없는 NVIDIA GPU

- **WHEN** vgpu 풀이 가진 NVIDIA GPU가 시분할 vGPU 형식을 하나도 내지 않는다
- **THEN** `warn`이고, 형식이 있으면 `ok`이며 `detail`에 그 수가 나온다

#### Scenario: MIG 배치가 다르다

- **WHEN** MIG가 켜진 GPU의 `layout_pending`이 참이다
- **THEN** `warn`이다. `reset_required`가 참이면 `warn`이고 `fix`는 `nvidia-smi -r -i <주소>`다

#### Scenario: MIG가 켜졌거나 꺼졌다

- **WHEN** mig 풀이 가진 GPU의 MIG가 켜져 있고 배치가 맞으며 인스턴스가 2개다
- **THEN** `ok`이고 `detail`은 `mig gpu pool <풀>, 2 MIG instances`다
- **AND** MIG를 할 수 있는 GPU가 꺼져 있으면 `warn`이고 `detail`은 `MIG is off`로 시작한다

### Requirement: AMD·Intel vGPU 장치는 드라이버마다 까닭과 고칠 명령을 보인다

준비 점검은 vgpu 풀이 가진 AMD·Intel GPU가 몫 형식을 내면 켜진 VF 수와 형식 이름을, GVT-g 형식을 내면 형식 수를 `ok`로, 아무 형식도 내지 못하면 묶인 드라이버에
맞는 까닭을 `fail`로 보여야 한다(SHALL).

#### Scenario: xe가 VF를 켰다

- **WHEN** `xe`에 묶인 Flex 170이 8개 가운데 2개의 VF를 켰다
- **THEN** `ok`이고 `detail`에 `Intel SR-IOV (xe), 2 of 8 VFs enabled`와 형식 이름들이 나온다

#### Scenario: VF를 내지 못하는 드라이버

- **WHEN** AMD GPU가 `amdgpu`에 묶였거나, `xe`의 `sriov_totalvfs`가 0이거나, SR-IOV가 있는 Intel GPU가 위 커널 `i915`에 묶였다
- **THEN** 셋 모두 `fail`이고 `fix`는 차례로 `amdgpu`를 막는 명령, `xe.max_vfs`를 정하는 명령, `xe.force_probe`를 정하는 명령이다

#### Scenario: GIM이 VF를 켜지 않았다

- **WHEN** `gim`에 묶인 AMD GPU에 켜진 VF가 없다
- **THEN** `fail`이고 `detail`은 `AMD GIM has enabled no VFs on this GPU`로 시작하며 `fix`가 없다

#### Scenario: Intel GVT-g

- **WHEN** `i915`에 묶인 내장 GPU가 GVT-g 형식 하나를 낸다
- **THEN** `ok`이고 `detail`은 `vgpu gpu pool flex, Intel GVT-g (legacy), 1 vGPU types` 꼴이다
- **AND** 같은 GPU가 형식도 SR-IOV도 없으면 `fail`이고 `fix`에 `i915.enable_gvt=1`이 나온다

#### Scenario: 시간 조각에 제한이 없다

- **WHEN** 첫 VF의 `exec_quantum_ms`가 0이다
- **THEN** `<주소> time slice` 줄이 `warn`으로 더 나온다

### Requirement: MIG 배치를 모델의 표와 견준다

준비 점검은 mig 풀의 배치에 그 모델의 표에 없는 프로필이 있거나, 프로필의 최대 수나 계산 조각 7개를 넘으면 `<주소> mig layout` 줄을 `warn`으로 내야 한다(SHALL).

#### Scenario: 다른 모델의 프로필

- **WHEN** H200(`10de:2335`)을 가진 mig 풀의 배치가 `7g.80gb`다
- **THEN** `warn`이고 `detail`에 `7g.80gb is not a MIG profile of NVIDIA H200 SXM 141GB`가 나온다

#### Scenario: 맞는 배치

- **WHEN** 같은 풀의 배치가 `3g.71gb`, `3g.71gb`, `1g.18gb+me`다
- **THEN** `mig layout` 줄이 없다

#### Scenario: 조각이 모자란다

- **WHEN** A100 80GB의 배치가 `3g.40gb` 둘과 `1g.20gb` 둘이다
- **THEN** 까닭은 `the layout takes 8 compute slices; NVIDIA A100 PCIe 80GB has 7`이다

#### Scenario: 표가 없는 모델

- **WHEN** B200(`10de:2901`)처럼 표가 없는 모델이다
- **THEN** 배치를 견주지 않는다

### Requirement: HGX 보드면 NVLink 패브릭을 안내한다

준비 점검은 NVSwitch가 보이거나 풀이 HGX Blackwell GPU를 가지면 `nvlink fabric` 줄을, passthrough 풀이 NVIDIA GPU를 가질 때는 `warn`으로, 아니면 `ok`로 내야
한다(SHALL).

#### Scenario: HGX H100을 통째로 준다

- **WHEN** NVSwitch 4개가 있는 노드의 H100을 passthrough 풀이 갖는다
- **THEN** `warn`이고 `detail`은 `4 NVSwitches (HGX board): passthrough GPUs need Fabric Manager`로 시작한다

#### Scenario: 같은 보드를 MIG로 쓴다

- **WHEN** 같은 H100을 mig 풀이 갖는다
- **THEN** `ok`이고 호스트에서 Fabric Manager를 돌려야 한다고 알린다

#### Scenario: NVSwitch가 보이지 않는 보드

- **WHEN** passthrough 풀이 HGX B300(`10de:3182`)을 갖는다
- **THEN** `warn`이고 `Fabric Manager and NVLSM`이 필요하다고 알린다. 풀이 갖지 않으면 이 줄이 없다

### Requirement: 점검은 노드 설정이 장치와 맞는지 보인다

준비 점검은 노드 설정의 VF 수마다 `<주소> vfs` 줄로 노드가 그 수를 쓰지 못하는 장치인지와 켜진 수가 원하는 수와 같은지를 보이고, 제외 목록의 주소가 노드에
없으면 `<주소> exclude` 줄을 `warn`으로 내야 한다(SHALL).

#### Scenario: VF가 모자란다

- **WHEN** 16개까지 되는 장치에 8개를 정했고 4개가 켜졌다
- **THEN** `warn`이고 `detail`은 `4 of 8 VFs enabled (device supports 16)`이다

#### Scenario: 없는 장치

- **WHEN** 노드에 없는 주소의 VF 수를 정했다
- **THEN** `fail`이고 `detail`은 `no such GPU on this node`다. SR-IOV가 없거나 지원 수보다 큰 수도 `fail`이다

#### Scenario: AMD GIM

- **WHEN** `gim`에 묶였고 vgpu 풀이 갖지 않은 장치의 VF 수를 정했다
- **THEN** `fail`이고 고칠 명령 `fix`가 있다

#### Scenario: 풀의 형식이 VF 수를 정한다

- **WHEN** 제외하지 않은 AMD·Intel PF를 vgpu 풀이 갖고, 그 PF의 VF 수를 노드 설정에 정했다
- **THEN** `gim`이어도 `warn`이고 `detail`에 노드가 이 설정을 쓰지 않는다는 말과 풀 이름이 나오며, 고칠 명령 `fix`가 있다

### Requirement: 노드 GPU 설정은 노드 쓰기의 한 칸이다

API는 `PUT /nodes/{key}`의 `spec.gpu`가 없으면 저장된 값을 지키고, `{}`면 지우며, 값이 바뀌면 PCI 주소의 꼴과 겹침을 검사해 어긋날 때 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 제외 장치를 정한다

- **WHEN** 관리자가 `{"exclude": ["0000:41:00.0"]}`을 넣어 쓴다
- **THEN** 200이고 답의 `spec.gpu.exclude`가 그 값이다
- **AND** 감사 설명에 `node.gpu vfs={} exclude=["0000:41:00.0"]`이 남는다

#### Scenario: 잘못된 주소

- **WHEN** `exclude`에 `not-an-address`를 넣거나 같은 주소를 두 번 넣는다
- **THEN** 400 `invalid_request`다

#### Scenario: 설정을 지운다

- **WHEN** `spec.gpu`를 `{}`로 쓴다
- **THEN** 200이고 답의 `spec`에 `gpu`가 없다

#### Scenario: 칸을 빼고 쓴다

- **GIVEN** 노드에 `exclude`가 저장돼 있다
- **WHEN** 관리자가 `gpu` 칸이 없는 `spec`을 쓴다
- **THEN** 200이고 저장된 `exclude`가 그대로다. 감사 설명에 `node.gpu`가 남지 않는다

#### Scenario: 장치에 맞지 않는 값

- **WHEN** 꼴은 맞지만 노드에 없는 주소를 넣거나 지원 수보다 큰 VF 수를 정한다
- **THEN** 200으로 저장된다. 어긋남은 준비 점검의 `<주소> exclude`·`<주소> vfs` 줄이 알린다

#### Scenario: 관리자가 아니다

- **WHEN** viewer가 `spec.gpu`를 바꾼다
- **THEN** 403 `forbidden`이다

### Requirement: 설정한 VF 수는 장치가 비었을 때만 맞춘다

노드는 노드 설정의 VF 수에 맞춰 AMD·Intel 장치는 VF를 그 수만큼, NVIDIA 장치는 0이 아니면 모두 켜고 0이면 끄되, 그 장치나 그 VF를 쓰는 VM이 없고 원하는 수가 지원
수를 넘지 않을 때만 바꿔야 한다(SHALL).

#### Scenario: AMD·Intel 장치

- **GIVEN** MI210에 VF 2개가 켜져 있고 쓰는 VM이 없다
- **WHEN** 설정이 4다
- **THEN** 노드는 `sriov_numvfs`에 0을 쓴 뒤 4를 쓴다

#### Scenario: NVIDIA 장치

- **WHEN** VF가 꺼진 NVIDIA GPU의 설정이 20이다
- **THEN** 노드는 `sriov-manage -e <주소>`로 모든 VF를 켠다. 설정이 0이고 VF가 켜져 있으면 `-d`로 끈다
- **AND** 0이 아닌 설정에서 VF가 이미 켜져 있으면 수가 달라도 명령을 돌리지 않는다

#### Scenario: VM이 쓰거나 지원 수를 넘는다

- **WHEN** 그 PF나 그 VF 하나를 VM이 쓰고 있거나, 설정이 장치의 지원 수보다 크다
- **THEN** 노드는 VF를 바꾸지 않는다. VM이 놓으면 다음에 찾을 때 맞춘다

#### Scenario: VF 수를 풀이나 GIM이 정하는 장치

- **WHEN** 제외하지 않은 AMD·Intel PF를 vgpu 풀이 갖거나 PF가 `gim`에 묶였다
- **THEN** 노드는 이 설정을 쓰지 않는다

#### Scenario: 설정을 뺐다

- **WHEN** 관리자가 VF 설정을 지운다
- **THEN** 노드는 켜져 있는 VF를 그대로 둔다

### Requirement: 제외한 장치는 어느 풀에도 들지 않는다

API와 노드는 노드 설정 `exclude`에 적힌 장치를 풀의 조건에 맞아도 풀의 장치로 보지 않아야 한다(SHALL).

#### Scenario: 풀이 갖던 장치를 뺀다

- **GIVEN** 풀 `a100`이 `gpu1`의 두 장치를 갖는다
- **WHEN** 관리자가 `0000:41:00.0`을 제외한다
- **THEN** `GET /gpus`의 그 장치 줄에 `pool`이 없다. 장치 줄은 그대로 나온다

#### Scenario: mig 풀의 장치를 뺀다

- **WHEN** mig 풀의 조건에 맞는 GPU가 제외돼 있다
- **THEN** 노드는 그 GPU에 MIG 명령을 돌리지 않는다

### Requirement: CLI의 GPU 표는 모르는 값을 줄표로 보인다

CLI `gpu`의 `gpu list`는 `GET /gpus`의 장치마다 노드·주소·모델·드라이버·풀·VM·사용률·메모리·온도·전력을 한 줄로 내고, 없는 값은 `-`로, 모델을 모르면
PCI id로 보여야 한다(SHALL).

#### Scenario: 표본이 있는 장치와 없는 장치

- **GIVEN** 하나는 81920 MiB 가운데 40960 MiB를 쓰는 A100이고, 하나는 모델과 표본이 없는 `1002:740f`다
- **WHEN** `gpu list`를 부른다
- **THEN** 앞줄의 메모리는 `40.0/80.0 GiB`이고, 뒷줄의 모델은 `1002:740f`, 사용률은 `-`다

#### Scenario: JSON

- **WHEN** `gpu list -o json`을 부른다
- **THEN** API의 답을 그대로 낸다

### Requirement: CLI는 점검 표와 고칠 명령을 보이고 준 설정만 바꾼다

CLI `node gpu`의 `node gpu check`는 점검 줄의 표 아래에 고칠 명령을 `fix <항목>: <명령>`으로 내고, `node gpu set`은 노드를 읽어 준 칸만 바꾼 스펙을 읽은 판의
`If-Match`로 다시 써야 한다(SHALL).

#### Scenario: 실패한 줄이 있다

- **WHEN** `iommu`가 `fail`인 노드에 `node gpu check svc01`을 부른다
- **THEN** 표의 열은 `STATE`·`ITEM`·`DETAIL`이고 그 아래에 `fix iommu: …`가 나온다
- **AND** 종료 코드는 0이다

#### Scenario: VF 수만 바꾼다

- **GIVEN** 노드에 `vfs`와 `exclude`가 모두 있다
- **WHEN** `node gpu set svc01 --vfs 0000:41:00.0=8 --vfs 0000:42:00.0=0`을 부른다
- **THEN** `vfs`는 준 두 줄로 통째로 바뀌고 `exclude`는 그대로다

#### Scenario: 두 칸 가운데 하나를 비운다

- **GIVEN** 노드에 `vfs`와 `exclude`가 모두 있다
- **WHEN** `--no-vfs`를 준다
- **THEN** 보내는 `spec.gpu`에는 `exclude`만 있다

#### Scenario: 줄 것이 없거나 틀렸다

- **WHEN** 바꿀 옵션 없이 부르거나 `--vfs 41:00.0=8`처럼 주소의 꼴이 틀렸다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

### Requirement: 웹은 GPU를 알린 노드에만 GPU 탭과 칩을 보인다

웹 화면은 노드 상세의 GPU 탭을 그 노드가 `status.gpus`를 알릴 때만, 노드 목록의 GPU 열을 GPU를 알린 노드가 하나라도 있을 때만 보여야 한다(SHALL).

#### Scenario: GPU가 없는 노드

- **WHEN** GPU를 알리지 않은 노드의 상세를 `?tab=gpu`로 연다
- **THEN** GPU 탭이 없고 개요가 열린다

#### Scenario: 준비 점검

- **WHEN** GPU를 알린 노드의 GPU 탭을 연다
- **THEN** 호스트 상태와 점검 줄이 보이고, `fix`가 있는 줄에는 명령과 복사 단추가 있다
- **AND** NVSwitch가 있으면 그 수가, 찾기 오류가 있으면 그 글이 호스트 상태에 함께 보인다

#### Scenario: 장치 하나를 고른다

- **GIVEN** 노드가 GPU 둘을 알렸고 `0000:42:00.0`에 MIG 인스턴스 `3g.40gb`·`2g.20gb`와 vGPU 형식 `A100D-3-40C`가 있다
- **WHEN** `?tab=gpu&gpu=0000:42:00.0`을 연다
- **THEN** 그 장치의 MIG 배치가 7조각 가운데 5조각으로, vGPU 형식마다 쓰는 수와 자리 수가 보인다
- **AND** 장치 고르기에 VF는 나오지 않는다

#### Scenario: 목록의 칩

- **WHEN** MIG가 켜진 A100 80GB 두 개를 알린 노드가 목록에 있다
- **THEN** 칩은 `2× A100 80GB · MIG`다. VF는 세지 않는다

#### Scenario: 모델을 모르는 NPU

- **WHEN** 이름 없는 FuriosaAI NPU가 있다
- **THEN** 장치 이름은 `FuriosaAI 1ed2:0001`이고 NPU라고 적는다

### Requirement: 웹의 노드 GPU 설정은 관리자만 열고 VF 수의 범위를 먼저 본다

웹 화면은 노드 GPU 설정 단추를 `cluster.admin`이 있는 사용자에게만 보이고, VF 수가 0과 그 장치의 지원 수 사이의 정수가 아니면 요청을 보내지 않아야 한다(SHALL).

#### Scenario: 지원 수를 넘는 VF

- **GIVEN** `0000:81:00.0`은 VF를 16개까지 켤 수 있다
- **WHEN** 20을 넣고 저장한다
- **THEN** 범위 `0–16`을 알리는 오류가 보이고 요청을 보내지 않는다

#### Scenario: 저장한다

- **WHEN** VF 8과 제외를 고르고 저장한다
- **THEN** `PUT /nodes/{key}`에 노드 스펙 전체와 `gpu: {exclude, vfs}`를 읽은 판의 `If-Match`로 보낸다

#### Scenario: 모두 비우고 저장한다

- **WHEN** 제외와 VF 수를 모두 비우고 저장한다
- **THEN** `gpu: {}`를 보내 저장된 설정이 지워진다

#### Scenario: 관리자가 아니다

- **WHEN** viewer가 GPU 탭을 연다
- **THEN** 점검은 보이고 설정 단추는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| PCI 클래스로 GPU와 NPU를 찾는다 | `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` `crates/orbivisor-types/src/gpu/node.rs::AccelKind` | `crates/orbivisor-driver/tests/gpu_models.rs::npus_are_found_by_class` `crates/orbivisor-types/src/gpu/node.rs::npu_vendors_and_kind` | 시험 (실기 미확인) |
| 모델 이름은 NVML이 먼저고 없으면 알려진 표를 쓴다 | `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` `crates/orbivisor-types/src/gpu/models.rs::known_model` | `crates/orbivisor-driver/tests/gpu_models.rs::nvml_name_wins_over_the_table` `crates/orbivisor-driver/tests/gpu.rs::discover_matches_fixtures` | 시험 (실기 미확인) |
| IOMMU 그룹에 다른 장치가 있으면 공유로 알린다 | `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` | `crates/orbivisor-driver/tests/gpu.rs::discover_matches_fixtures` | 시험 (실기 미확인) |
| 호스트의 준비 상태를 sysfs와 procfs로 정한다 | `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` `crates/orbivisor-driver/src/gpu/mod.rs::open_nvml` | `crates/orbivisor-driver/tests/gpu.rs::discover_matches_fixtures` | 시험 (실기 미확인) |
| 장치가 낼 수 있는 vGPU 형식을 알린다 | `crates/orbivisor-driver/src/gpu/discover.rs::mdev_types` `crates/orbivisor-driver/src/gpu/discover.rs::gvt_type` `crates/orbivisor-driver/src/gpu/discover.rs::vendor_vfio_types` `crates/orbivisor-types/src/gpu/share.rs::share_types` | `crates/orbivisor-driver/tests/gpu.rs::discover_matches_fixtures` `crates/orbivisor-types/src/gpu/share.rs::intel_offers_powers_of_two_and_the_current_count` `crates/orbivisor-types/src/gpu/share.rs::amd_offers_only_what_gim_enabled` `crates/orbivisor-types/src/gpu/share.rs::drivers_that_share` | 시험 (실기 미확인) |
| 벤더 VFIO 형식은 VF가 모두 차도 잃지 않는다 | `crates/orbivisor-driver/src/gpu/discover.rs::vendor_vfio_types` `crates/orbivisord/src/gpu/keeper.rs` | `crates/orbivisor-driver/tests/gpu.rs::vendor_vfio_types_survive_full_vfs` | 시험 (실기 미확인) |
| HGX NVSwitch는 GPU가 아니라 따로 알린다 | `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` `crates/orbivisor-types/src/gpu/models.rs::is_nvswitch` | `crates/orbivisor-driver/tests/gpu_models.rs::hgx_h100_with_nvswitches` `crates/orbivisor-types/src/gpu/models.rs::requested_models_are_known` | 시험 (실기 미확인) |
| 막힌 NVML은 2초에서 끊고 오류로 알린다 | `crates/orbivisor-driver/src/gpu/timed.rs::TimedNvml` `crates/orbivisor-driver/src/gpu/discover.rs::discover_with` | `crates/orbivisor-driver/src/gpu/timed.rs::a_stuck_call_is_cut_at_the_limit` `crates/orbivisor-driver/tests/gpu.rs::nvml_error_is_reported` | 시험 (실기 미확인) |
| 시작할 때와 60초마다, 관련 리소스가 바뀔 때 다시 찾는다 | `crates/orbivisord/src/gpu/keeper.rs::REFRESH` `crates/orbivisord/src/gpu/keeper.rs::GpuKeeper` `crates/orbivisord/src/config.rs::gpu_config` | — | 코드 |
| 찾은 것이 바뀌었을 때만 노드 상태에 쓴다 | `crates/orbivisord/src/gpu/keeper.rs::round` `crates/orbivisord/src/hardware/mod.rs::ready` | `crates/orbivisord/src/gpu/keeper.rs::writes_gpus_only_when_changed` `crates/orbivisord/src/gpu/keeper.rs::no_gpu_node_changes_nothing` | 시험 |
| 장치마다 쓰는 VM을 함께 알린다 | `crates/orbivisord/src/gpu/keeper.rs::discover` `crates/orbivisor-types/src/gpu/share.rs::share_current` | `crates/orbivisord/src/gpu/keeper.rs::writes_gpus_only_when_changed` `crates/orbivisor-types/src/gpu/share.rs::current_type_follows_use` `crates/orbivisord/src/gpu/keeper.rs::intel_share_pf_follows_the_vgpu_pool` | 시험 (실기 미확인) |
| 모든 노드가 기능을 알 때만 GPU 리소스와 칸을 받는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/gpu_api.rs::check` `crates/orbivisor-api/src/node_groups.rs::check` `crates/orbivisor-api/src/resources.rs::update_node` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/scheduler.rs::gpu_step` | `crates/orbivisor-api/src/scheduler.rs::gpu_step_table` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 클러스터 GPU 표는 장치와 풀과 쓰는 VM을 함께 보인다 | `crates/orbivisor-api/src/gpu_api.rs::list_gpus` `crates/orbivisor-api/src/gpu_api.rs::recent_samples` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/gpu_api.rs::gpu_table_node_check_and_node_config` | 시험 |
| 준비 점검은 저장된 상태로만 셈하고 호스트를 바꾸지 않는다 | `crates/orbivisor-api/src/gpu_api.rs::node_gpu_check` `crates/orbivisor-types/src/gpu/check.rs::gpu_check` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/gpu_api.rs::gpu_table_node_check_and_node_config` `crates/orbivisor-types/src/gpu/check.rs::no_iommu_node` | 시험 |
| 점검은 호스트 줄을 정한 차례로 먼저 보인다 | `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::no_iommu_node` `crates/orbivisor-types/src/gpu/check.rs::ready_and_broken_devices` `crates/orbivisor-types/src/gpu/check.rs::npus_only_pass_through` | 시험 (실기 미확인) |
| passthrough 풀의 장치는 격리와 드라이버로 판정한다 | `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::ready_and_broken_devices` `crates/orbivisor-driver/tests/gpu_models.rs::npus_are_found_by_class` `crates/orbivisor-driver/tests/gpu_models.rs::hgx_h100_with_nvswitches` | 시험 (실기 미확인) |
| vgpu·mig 풀의 장치는 나눌 수 있는지로 판정한다 | `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::npus_only_pass_through` `crates/orbivisor-types/src/gpu/check.rs::ready_and_broken_devices` | 시험 (실기 미확인) |
| AMD·Intel vGPU 장치는 드라이버마다 까닭과 고칠 명령을 보인다 | `crates/orbivisor-types/src/gpu/check.rs::share_line` `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::amd_and_intel_vgpu_lines` | 시험 (실기 미확인) |
| MIG 배치를 모델의 표와 견준다 | `crates/orbivisor-types/src/gpu/models.rs::mig_layout_problem` `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/models.rs::mig_layouts_per_model` `crates/orbivisor-types/src/gpu/check.rs::mig_layout_per_model` | 시험 (실기 미확인) |
| HGX 보드면 NVLink 패브릭을 안내한다 | `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::hgx_fabric_lines` `crates/orbivisor-driver/tests/gpu_models.rs::hgx_b300_without_pci_nvswitches` | 시험 (실기 미확인) |
| 점검은 노드 설정이 장치와 맞는지 보인다 | `crates/orbivisor-types/src/gpu/check.rs::gpu_check` | `crates/orbivisor-types/src/gpu/check.rs::ready_and_broken_devices` `crates/orbivisor-types/src/gpu/check.rs::amd_and_intel_vgpu_lines` | 시험 (실기 미확인) |
| 노드 GPU 설정은 노드 쓰기의 한 칸이다 | `crates/orbivisor-api/src/resources.rs::update_node` `crates/orbivisor-types/src/gpu/node.rs::NodeGpuConfig` | `crates/orbivisor-api/tests/gpu_api.rs::gpu_table_node_check_and_node_config` `crates/orbivisor-types/src/gpu/node.rs::node_gpu_config_validates` | 시험 |
| 설정한 VF 수는 장치가 비었을 때만 맞춘다 | `crates/orbivisord/src/gpu/keeper.rs::apply` `crates/orbivisor-driver/src/gpu/bind.rs::set_numvfs` | `crates/orbivisord/src/gpu/keeper.rs::node_config_vfs_and_exclude` `crates/orbivisord/src/gpu/keeper.rs::intel_share_pf_follows_the_vgpu_pool` `crates/orbivisor-driver/tests/gpu.rs::numvfs_goes_through_zero` | 시험 (실기 미확인) |
| 제외한 장치는 어느 풀에도 들지 않는다 | `crates/orbivisor-api/src/gpu_api.rs::list_gpus` `crates/orbivisord/src/gpu/keeper.rs::apply` | `crates/orbivisor-api/tests/gpu_api.rs::gpu_table_node_check_and_node_config` `crates/orbivisord/src/gpu/keeper.rs::node_config_vfs_and_exclude` | 시험 |
| CLI의 GPU 표는 모르는 값을 줄표로 보인다 | `crates/orbivisorctl/src/gpu.rs::gpu_row` `crates/orbivisorctl/src/gpu.rs::gpu` | `crates/orbivisorctl/src/gpu.rs::pools_and_gpus_tables` | 시험 |
| CLI는 점검 표와 고칠 명령을 보이고 준 설정만 바꾼다 | `crates/orbivisorctl/src/gpu.rs::node_gpu` `crates/orbivisorctl/src/gpu.rs::node_gpu_body` `crates/orbivisorctl/src/gpu.rs::check_lines` `crates/orbivisorctl/src/cli.rs::put_node` | `crates/orbivisorctl/src/gpu.rs::node_gpu_check_and_set` | 시험 |
| 웹은 GPU를 알린 노드에만 GPU 탭과 칩을 보인다 | `web/src/nodes/NodeDetailPage.tsx` `web/src/gpu/NodeGpuTab.tsx` `web/src/gpu/use/gate.ts` `web/src/nodes/NodesPage.tsx` | `web/src/gpu/NodeGpuTab.test.tsx` `web/src/gpu/use/lists.test.tsx` `web/src/gpu/use/model.test.ts` | 시험 |
| 웹의 노드 GPU 설정은 관리자만 열고 VF 수의 범위를 먼저 본다 | `web/src/gpu/NodeGpuTab.tsx` | `web/src/gpu/NodeGpuTab.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-08-gpu-design.md` §4·§5.4와 계획 94가 찾기·점검·노드 설정·CLI·웹 탭과 기능 `gpu`를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-09-accel-compat-design.md`와 계획 95가 NPU, 모델 표, MIG 배치 표, NVSwitch와 `nvlink fabric` 줄을 더했다.
  - 설계 `docs/superpowers/specs/2026-12-18-plan126-amd-intel-vgpu-design.md`와 계획 126이 AMD·Intel 몫 형식과 그 점검 줄을 더했다.
- **실기 확인**: 안내서의 모델별 호환·한계 절과 계획 94·95는 진짜 GPU·NPU로 확인하지 않았다고 적었고, AMD·Intel vGPU는 계획 126 설계 §7과 안내서 한계 절의 첫
  항목이 그렇게 적었다. 그래서 하드웨어를 읽거나 바꾸는 요구사항에 `(실기 미확인)`을 붙였다. "장치마다 쓰는 VM을 함께 알린다"는 켜진 VF 수로 지금 형식을 정하는
  시나리오 때문이다. 실험실에서 본 것은 GPU 없는 노드의 `gpus` warn 한 줄과 빈 `GET /gpus`뿐이다.
- **문서와 코드의 차이**:
  - `docs/guide/gpu.md` 모델별 호환 — `nvidia-smi`가 MIG 배치를 거절하면 노드 `gpus.error`에 보인다 — 코드는 경고 로그만 남긴다
    (`crates/orbivisord/src/gpu/keeper.rs::apply`).
  - 설계 2026-12-08 §4.1 — `vfio-pci`가 없으면 `modprobe`를 한 번 해 본다 — 찾기는 읽기만 하고 점검이 명령을 보인다.
  - 같은 절 — NVML이 없으면 `nvidia-smi mig -lgi`로 대신 읽는다 — 찾기는 NVML이 없으면 `mig`를 비운다(안내서 한계 절은 코드와 같다).
  - 설계 2026-12-08 §17 위험 표 — `boot_vga`를 기본으로 제외한다 — 자동 제외는 없다. 풀은 그 장치를 갖고, 노드는 `vfio-pci`에 묶지 않으며, 점검이 `--exclude` 명령을
    보인다. 같은 설계 §5.4는 제외 후보로 보이고 경고한다고 해 코드와 가깝다.
  - `docs/guide/gpu.md` 준비 점검 읽기 — 줄의 차례가 NVIDIA 다음에 장치다 — 그 사이에 `nvlink fabric` 줄이 있다. 항목 표에도 이 줄과 `<주소> mig layout`,
    `<주소> exclude`가 없다(앞의 둘은 모델별 호환 절에 있다).
  - `docs/guide/gpu.md` 한계 — 시험 데몬에 가짜 GPU 노드를 만들 길이 없어 웹 e2e 시험이 없다 — `[test] gpu_root`로 만든 가짜 노드에서 `web/e2e/gpu.spec.ts`가 돈다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 벤더 VFIO 형식은 VF가 모두 차도 잃지 않는다: "노드 데몬을 다시 시작했다".
  - 막힌 NVML은 2초에서 끊고 오류로 알린다: 시험은 제한을 100 ms로 줄여 본다. 2초와 글의 `2000 ms`는 코드로 확인했다.
  - 찾은 것이 바뀌었을 때만 노드 상태에 쓴다: "GPU 없이 다른 것만 보인다".
  - 장치마다 쓰는 VM을 함께 알린다: 켜는 중인 VM의 예약.
  - 모든 노드가 기능을 알 때만 GPU 리소스와 칸을 받는다: GPU 풀과 VM의 409("섞인 판에서 정책만 적은 VM을 만든다" 포함), 노드 그룹의 바꾸기와 지우기, "섞인 판에서 노드 GPU 설정을 바꾼다". 노드 그룹 만들기의 409는 앞 판이 `gpu`를
    모를 때만 도는 단언이다(기능 `upgrade-it`의 시험). CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`).
    근거로 든 시험 가운데 API의 409를 보는 것은 이 단언뿐이고, 함께 든 `gpu_step_table`은 스케줄러만 본다.
  - 클러스터 GPU 표는 장치와 풀과 쓰는 VM을 함께 보인다: "표본", "표본을 읽지 못한다", "권한이 없다", 노드 이름과 주소의 차례.
  - 준비 점검은 저장된 상태로만 셈하고 호스트를 바꾸지 않는다: "없는 노드". 노드에 묻지 않는 것은 처리기의 코드로 확인했다.
  - 점검은 호스트 줄을 정한 차례로 먼저 보인다: "NVIDIA 드라이버가 없다", `nvlink fabric` 줄이 장치 줄보다 앞인 것.
  - passthrough 풀의 장치는 격리와 드라이버로 판정한다: 그룹이 없는 장치, 노드 설정이 뺀 장치의 `excluded by node config`.
  - vgpu·mig 풀의 장치는 나눌 수 있는지로 판정한다: "형식이 없는 NVIDIA GPU" 전체, `reset_required`, MIG가 켜진 장치의 `ok`.
  - AMD·Intel vGPU 장치는 드라이버마다 까닭과 고칠 명령을 보인다: "GIM이 VF를 켜지 않았다", `amdgpu`·`i915` 줄의 상태, GVT-g가 없는 내장 GPU의 상태.
  - 점검은 노드 설정이 장치와 맞는지 보인다: SR-IOV가 없는 장치, 지원 수보다 큰 수, `gim` 장치를 vgpu 풀이 가진 때, `gim` 줄의 `fix`, 풀이 정하는 줄의 `detail`, 켜진 수가 같은 때의 `ok`.
  - 노드 GPU 설정은 노드 쓰기의 한 칸이다: "칸을 빼고 쓴다", "장치에 맞지 않는 값", "제외 장치를 정한다"의 감사 설명. 겹친 주소는 타입의 단위 시험만 본다.
  - 설정한 VF 수는 장치가 비었을 때만 맞춘다: "VM이 쓰거나 지원 수를 넘는다", "설정을 뺐다", NVIDIA의 끄기와 이미 켜진 때, `gim`에 묶인 PF를 건너뛰는 것.
  - CLI의 GPU 표는 모르는 값을 줄표로 보인다: "JSON".
  - CLI는 점검 표와 고칠 명령을 보이고 준 설정만 바꾼다: "두 칸 가운데 하나를 비운다".
  - 웹은 GPU를 알린 노드에만 GPU 탭과 칩을 보인다: 찾기 오류의 글, 주소로 장치를 고르는 것(시험은 고르기 칸을 쓴다), 형식의 쓰는 수, VF를 빼는 것.
  - 웹의 노드 GPU 설정은 관리자만 열고 VF 수의 범위를 먼저 본다: "모두 비우고 저장한다", 정수가 아닌 VF 수.
- **다루지 않는 것**:
  - GPU 풀, 제외한 장치가 풀끼리의 겹침에 들지 않는 것, vfio 묶기와 되돌리기, MIG 배치 적용, 풀의 자리와 상태, `/gpu` 화면 — `gpu-pools`
  - VM의 GPU 청구와 할당, GPU 자리로 노드를 고르는 것, 섞인 판에서 청구 `gpus`를 거절하는 것, 지표 `orbivisor_gpu_assigned`, 시작 때 남은 vGPU·VF 형식 치우기, `vm gpu` — `vm-gpus`
  - GPU 지표·차트·경보와 `node gpu history`, NVML이 막힌 동안 표본에서 GPU가 빠지는 것, GPU 탭의 차트 — `gpu-monitoring`. NVML 호출을 2초에서 끊는 규칙과 탭이 보이는 조건은
    이 스펙이 갖는다.
  - 노드 그룹의 규칙과 기능 `folder-hosts` — `node-groups`(기능 `gpu`를 모르는 노드가 있을 때 그룹 만들기·바꾸기의 409는 이 스펙이 갖는다). 같은 기능 `gpu`를 보는 할당량 `gpus` — `folder-quotas`, `gpu.use`를 주는 것 — `permissions`.
    HA 그룹과 배치 규칙의 `node_group`은 이 기능을 보지 않는다(대장 `Q-378`).
  - 원격 클러스터에 들어간 노드 화면에 GPU 탭이 없는 것 — `fleet-remote-screens`. 노드의 다른 하드웨어 — `hardware-health`. 노드 스펙 쓰기 전체 — `nodes`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: CLI로 노드 GPU 설정의 마지막 칸을 비우면 지워지지 않는다. 지금 동작 — `node gpu set`에 `--no-vfs`나 `--no-exclude`를 줘 `vfs`와 `exclude`가 모두 비면 CLI는 `gpu` 칸을
    빼고 보내고, API는 칸이 없으면 저장된 값을 지키므로 설정이 남는다. 그런데 CLI는 `GPU settings updated`를 내고 끝 코드 0이다. 의심하는 까닭 — 지우는 값은 `{}`이고 안내서의 CLI·API
    요약도 그렇게 적었으며 웹은 `{}`를 보낸다. 점검이 고칠 명령으로 권하는 `--no-vfs`(VF 설정만 있는 노드)와 `docs/guide/cluster.md` "되돌리기 전에 지울 것"의
    `node gpu set NODE --no-vfs --no-exclude`가 같은 길이다. CLI 시험은 보내는 본문만, API 시험은 `{}`만 본다. 앵커 — `crates/orbivisorctl/src/gpu.rs::node_gpu_body`,
    `crates/orbivisor-api/src/resources.rs::update_node`.
  - 결함 의심(`Q-1718`): 점검이 장치 하나 때문에 권하는 `--no-vfs`가 그 노드의 모든 VF 설정을 뺀다. 지금 동작 — `gim` 장치나 vgpu 풀이 가진 AMD·Intel PF의 `<주소> vfs` 줄이 주소 없는 `--no-vfs`를 권하고, 이
    옵션은 `vfs` 전체를 지운다. 의심하는 까닭 — 다른 PF의 설정이 함께 사라져 재부팅 뒤 그 VF가 다시 켜지지 않는데 줄에는 그 말이 없다. 앵커 —
    `crates/orbivisor-types/src/gpu/check.rs::gpu_check`, `crates/orbivisorctl/src/gpu.rs::node_gpu_body`.
  - 결함 의심: 안내서대로 NVIDIA GPU에 `--vfs <주소>=1`을 정하면 점검이 계속 `warn`이다. 지금 동작 — 노드는 VF를 모두 켜고 더 하지 않지만, 점검은 켜진 수가 1과 다르다고 본다. 의심하는
    까닭 — 안내서가 바로 그 명령을 권하고 NVIDIA는 수를 고르지 못한다. 앵커 — `crates/orbivisor-types/src/gpu/check.rs::gpu_check`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: 제외한 AMD·Intel PF의 VF 줄이 노드와 다르게 말한다. 지금 동작 — 제외한 PF(GIM에 묶인 것은 빼고)가 vgpu 풀의 조건에 맞으면 점검은 노드가 VF 설정을 무시한다고 하지만 노드는 적용한다. 의심하는
    까닭 — 점검의 다른 줄과 노드는 제외 목록을 보고 VF 줄만 보지 않는다. 앵커 — `crates/orbivisor-types/src/gpu/check.rs::gpu_check`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: MIG 상태를 모르는 GPU에 노드가 MIG를 켠다고 한다. 지금 동작 — `mig` 칸이 없는 GPU(NVML이 없거나 MIG를 할 수 없는 모델)를 mig 풀이 가지면 점검은 `MIG is off; the node
    turns it on`이라 하지만 노드는 건너뛴다. 의심하는 까닭 — 일어나지 않을 일을 알리고, NVML이 없을 때는 같은 답의 `nvml` 줄과 어긋난다. 앵커 —
    `crates/orbivisor-types/src/gpu/check.rs::gpu_check`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: 웹 GPU 설정 대화상자가 사라진 장치의 설정을 다루지 못한다. 지금 동작 — 노드에 없는 주소의 VF 수(0 아님)가 저장돼 있으면 지원 수를 0으로 보아 저장을 막는데 고칠 칸이 없고,
    제외 목록에 남은 주소도 뺄 칸이 없다. 노드에 있지만 SR-IOV가 없는 장치에 남은 VF 수도 같은 까닭으로 저장을 막는다. 의심하는 까닭 — 다른 장치의 설정까지 웹으로 바꿀 수 없고, CLI의 `--no-vfs`도 VF 설정만 있으면 첫 의심 때문에 듣지 않는다. 앵커 —
    `web/src/gpu/NodeGpuTab.tsx::GpuConfigDialog`.
  - 결함 의심: 웹의 MIG 배치 그림이 겹친다. 지금 동작 — 진짜 NVML을 읽는 코드는 인스턴스의 시작 칸 `placement`를 늘 0으로 두고 웹은 그 칸에서부터 그려, 인스턴스가 둘 이상이면 모두 첫 칸에
    겹친다. 의심하는 까닭 — 웹 코드의 주석은 노드가 알린 시작 칸을 쓴다고 하고, 시험의 가짜 값(0·4)에서는 드러나지 않는다. 앵커 — `crates/orbivisor-driver/src/gpu/nvml.rs::mig`,
    `web/src/gpu/model.ts::migBlocks`, `web/src/gpu/MigLayout.tsx::MigLayout`.
  - 결함 의심: 노드 데몬을 다시 시작하면 `status.gpus`가 비었다가 다시 찬다. 지금 동작 — 등록이 이 칸을 비워 쓰고 다음 찾기가 채운다. 그 사이 GPU 표·점검·풀에서 그 노드의 GPU가 빠지고, 기능
    `gpu`를 알리지 않는 노드가 섞여 있으면 빈 채로 남는다. 의심하는 까닭 — 같은 기록이 하드웨어·흐름·전력 칸은 지우지 않는다고 적고 지키며, 이 칸에는 까닭이 없다. 같은 함수가
    `known_ports`를 비우는 것은 대장 `Q-579`다. 앵커 — `crates/orbivisord/src/bootstrap.rs::record_node`.
  - 결함 의심(`Q-1727`, `gpu-pools`와 함께): 모델 표에 없는 GPU는 NVML이 답하지 않으면 이름이 비어 `select.model_contains`로 고르는 풀에서 들고 난다. 지금 동작 — 이름은 NVML이 알면 그 이름,
    모르면 표의 이름, 표에도 없으면 빈 글이고 풀은 그 글자로 장치를 고른다. NVML 목록 호출이 실패한 회차에는 모든 GPU의 이름이 표의 것이나 빈 글이 되어, 조건에 맞지 않게 된 장치가 풀에서
    빠졌다가 NVML이 다시 답하면 든다. 빠진 장치가 노드가 `vfio-pci`에 묶은 것이고 쓰는 VM이 없으면 원래 드라이버로 되돌린다. 의심하는 까닭 — 같은 장치의 이름이 출처에 따라 다르다. L40S(`10de:26b9`)는
    표에 없고, `20b5`는 표의 이름과 시험의 가짜 NVML 이름이 어순부터 다르다. 추론 — `vfio-pci`에 묶인 GPU를 NVML이 알리지 않는다면 passthrough 풀에서 묶기와 되돌리기가 되풀이될 수 있다. 그것과 진짜
    NVML의 이름은 저장소 밖의 사실이라 확인하지 못했다. 앵커 — `crates/orbivisor-driver/src/gpu/discover.rs::discover_with`, `crates/orbivisor-types/src/gpu/models.rs::known_model`,
    `crates/orbivisor-types/src/gpu/pool.rs::matches`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 의문: 노드만 볼 수 있는 사용자의 GPU 탭. 루트 `cluster.read` 없이 그 노드의 읽기만 있어도 탭이 뜨는데 점검과 GPU 표는 403이다. 권한은 설계대로일 수 있고, 의문은 탭을 보이는 쪽이다. 앵커 — `web/src/nodes/NodeDetailPage.tsx::NodeTabs`,
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`.
  - 의문: aarch64 노드의 인터럽트 재매핑. 아키텍처를 가리지 않고 `/proc/interrupts`의 `IR-`만 찾는데 이 표기는 x86의 것으로 안다. 그렇다면 aarch64에서는 늘 꺼짐으로 보이고 점검이 안전하지
    않은 인터럽트를 허락하라고 권한다. 실제 장비로 확인해야 한다. 앵커 — `crates/orbivisor-driver/src/gpu/discover.rs::discover_with`.
  - 의문: 점검은 저장된 상태로 답하므로 오프라인 노드의 옛 상태를 표시 없이 보인다. 앵커 — `crates/orbivisor-api/src/gpu_api.rs::node_gpu_check`.
  - 이미 대장에 있는 것과 뿌리가 같은 것: `GET /gpus`는 루트 `cluster.read`만 보고 VM을 볼 권한과 무관하게 `uses`에 VM의 이름과 id를 담는다(`Q-485`·`Q-608`, 앵커
    `crates/orbivisor-api/src/gpu_api.rs::list_gpus`). 노드 답의 `in_use_by`는 `Q-575`다.
    2초를 넘긴 호출이 바로 그 순간 끝나면 막힘 표시가 남을 수 있다(`Q-1702`, 앵커 `crates/orbivisor-driver/src/gpu/timed.rs::call`).
  - 이웃과 함께 걸리는 것: VM 목록을 읽지 못한 회차에는 쓰는 VM이 없는 것으로 보아 `in_use_by`가 비고 VF 수를 바꿀 수 있다. 장치 묶기와 MIG 배치까지 걸리므로 `gpu-pools`가 맡는다
    (`Q-1736`, 앵커 `crates/orbivisord/src/gpu/keeper.rs::round`).
