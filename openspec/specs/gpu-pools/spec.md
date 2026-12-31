# gpu-pools

> 기준 main `6f633c4b` (2026-12-24) · 도메인 accel · 계보 계획 94, 126 · 안내서 `docs/guide/gpu.md#gpu-풀`

## Purpose

GPU 풀은 같은 방식(통째로·vGPU·MIG)으로 쓰는 같은 종류 GPU의 모음이다. 관리자는 노드의 PCI 주소를 외우는 대신 조건이나 목록으로 장치를
풀에 넣고, 노드는 비어 있는 장치를 풀의 방식대로 맞추며, 리더는 풀이 가진 장치·준비·자리를 셈해 보인다. VM은 풀 이름으로 GPU를 청한다
(청하고 받는 규칙은 `vm-gpus`).

## Requirements

### Requirement: 풀은 클러스터 권한으로 읽고 쓴다

API는 `GET /gpu-pools`와 `GET /gpu-pools/{key}`에 루트의 `cluster.read`를, `POST /gpu-pools`·`PUT /gpu-pools/{key}`·`DELETE /gpu-pools/{key}`에 루트의
`cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **GIVEN** 전역 역할이 `viewer`인 사용자가 있다
- **WHEN** 그 사용자가 `GET /gpu-pools`와 `POST /gpu-pools`를 부른다
- **THEN** 목록은 200이고 만들기는 403이다

#### Scenario: 관리자가 만들고 바꾸고 지운다

- **WHEN** 관리자가 풀 `a100`을 만들고, 바꾸고, 지운다
- **THEN** 차례로 201(만든 풀), 200(바뀐 풀), 204다
- **AND** 감사 설명은 `gpu_pool.create a100 (passthrough)`처럼 한 일(`create`·`update`·`delete`)과 이름, 방식을 적는다
- **AND** `enabled`를 적지 않고 만든 풀은 켜져 있다(`enabled: true`)

#### Scenario: 통째로 바꾼다

- **GIVEN** 풀 `a100`에 레이블과 `description`, `allowed_folders`가 있다
- **WHEN** 관리자가 `mode`와 `select`만 담은 spec으로 `PUT /gpu-pools/a100`을 부른다
- **THEN** 200이고 본문에 없는 레이블과 칸은 남지 않는다. 이름은 그대로다

#### Scenario: 그 사이 바뀐 풀

- **GIVEN** 풀의 revision이 이미 `If-Match`에 적은 값과 다르다
- **WHEN** 그 `If-Match`로 `PUT`이나 `DELETE`를 부른다
- **THEN** 412 `revision_mismatch`이고 풀은 그대로다

### Requirement: 장치는 조건이나 목록 가운데 하나로만 고른다

API는 풀 spec에 `select`와 `devices` 가운데 정확히 하나가 있고 그 안의 값이 정한 꼴일 때만 받고, 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 둘 다 있거나 둘 다 없다

- **WHEN** `select`와 `devices`를 함께 적거나 둘 다 빼고 풀을 만든다
- **THEN** 400이고 메시지는 `give exactly one of select and devices`다

#### Scenario: 값의 꼴이 틀리다

- **WHEN** `select.vendor_id`가 `10DE`이거나 `device_ids`에 `20b`가 있거나 `devices`의 주소가 `0000:41:00.9`다
- **THEN** 400이다. PCI id는 소문자 16진 네 자리(`10de`), 주소는 `0000:41:00.0` 꼴이어야 한다
- **AND** `select.model_contains`가 빈칸뿐이어도 400이다

#### Scenario: 같은 것을 두 번 적었다

- **WHEN** `select.nodes`에 같은 노드를, `devices`에 같은 노드와 주소를 두 번 적는다
- **THEN** 400이다

### Requirement: 조건은 적은 칸을 모두 만족하는 장치만 고른다

풀의 `select`는 `vendor_id`가 같고 적어 둔 `device_ids`·`model_contains`·`node_group`·`nodes`에 모두 맞으며 `vf`가 장치의 종류와 같은 장치만 골라야 한다(SHALL).

#### Scenario: 모델 이름의 일부

- **GIVEN** 노드 `n1`에 모델이 `NVIDIA L40S`인 장치가 있다
- **WHEN** `{"vendor_id": "10de", "model_contains": "l40s"}`로 고른다
- **THEN** 대소문자와 상관없이 그 장치를 고른다
- **AND** `nodes: ["n2"]`를 더하면 고르지 않는다

#### Scenario: 노드 그룹

- **WHEN** `node_group: "gpu"`를 적었다
- **THEN** 노드 그룹 `gpu`에 든 노드의 장치만 고른다

#### Scenario: SR-IOV VF

- **WHEN** `vf`를 적지 않은 조건과 `vf: true`인 조건으로 고른다
- **THEN** 앞의 것은 VF를 고르지 않고, 뒤의 것은 VF만 고른다

### Requirement: 방식마다 받는 칸이 다르다

API는 `mode`가 `passthrough`면 `vgpu_types`와 `mig_layout`을, `vgpu`면 `mig_layout`을 받지 않고, `mig`면 MIG 프로필 1~7개의 `mig_layout`을 요구하며,
이에 어긋나거나 형식 이름과 설명이 정한 꼴이 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: passthrough에 형식을 적었다

- **WHEN** `mode`가 `passthrough`인 풀에 `vgpu_types: ["L40S-4Q"]`를 적는다
- **THEN** 400이고 메시지는 `passthrough pools take no vgpu_types or mig_layout`이다

#### Scenario: MIG 배치

- **WHEN** `mode`가 `mig`인 풀의 `mig_layout`이 비었거나 `1g.10gb`를 8개 적었거나 `3g.40GB`를 적었다
- **THEN** 400이다
- **AND** `["3g.40gb", "2g.20gb", "2g.20gb"]`는 받는다

#### Scenario: VF는 통째로만 준다

- **WHEN** `mode`가 `vgpu`인 풀에 `select.vf: true`를 적는다
- **THEN** 400이고 메시지는 `select.vf is only for passthrough pools`다

#### Scenario: 형식 이름과 설명

- **WHEN** `vgpu` 풀의 `vgpu_types`에 공백이 든 `L40S 4Q`나 64바이트를 넘는 이름을 적거나 같은 이름을 두 번 적는다
- **THEN** 400이다
- **AND** `description`이 200자를 넘어도 400이다

### Requirement: 풀이 가리키는 노드·노드 그룹·폴더는 있어야 한다

API는 `select.nodes`·`devices`의 노드, `select.node_group`, `allowed_folders`의 VM 폴더나 공간이 지금 있을 때만 풀을 저장하고, 없으면 400으로 거절해야 한다(SHALL).

#### Scenario: 없는 노드

- **WHEN** `devices`에 `{"node": "nope", "address": "0000:41:00.0"}`을 적어 만든다
- **THEN** 400이고 메시지는 `node "nope" not found`다

#### Scenario: 없는 노드 그룹

- **WHEN** `select.node_group`에 없는 그룹 `gpu`를 적는다
- **THEN** 400이고 메시지는 `node group "gpu" not found`다

#### Scenario: 네트워크 폴더를 적었다

- **WHEN** `allowed_folders`에 종류가 `network`인 폴더의 id를 적는다
- **THEN** 400이고 메시지는 `VM folder <id> not found`다

### Requirement: 손으로 적은 장치는 다른 풀의 장치와 겹칠 수 없다

API는 풀을 저장할 때 다른 풀과 `devices` 목록끼리 같은 장치가 있거나, 한쪽이 목록이고 노드가 지금 알린 장치 하나에 두 풀이 모두 맞으면 409 `gpu_device_taken`으로
거절해야 한다(SHALL).

#### Scenario: 조건으로 고른 장치를 목록에 적었다

- **GIVEN** 풀 `a100`의 조건이 노드 `gpu1`의 `0000:41:00.0`을 고른다
- **WHEN** 그 장치를 `devices`에 적은 풀 `pinned`를 만든다
- **THEN** 409 `gpu_device_taken`이고 `details`는 `{"pool": "a100", "node": "gpu1", "address": "0000:41:00.0"}`이다

#### Scenario: 목록끼리 겹친다

- **GIVEN** 풀 `x`와 새 풀 `y`의 `devices`에 같은 노드와 주소가 있다
- **WHEN** `y`를 만든다
- **THEN** 그 장치가 노드의 GPU 목록에 지금 없어도 409 `gpu_device_taken`이다

#### Scenario: 제외한 장치

- **GIVEN** 노드 설정 `gpu.exclude`에 든 장치를 풀 `a100`의 조건이 고른다
- **WHEN** 그 장치를 목록에 적은 풀을 만든다
- **THEN** 겹친 것으로 보지 않는다

### Requirement: 여러 풀에 맞는 장치는 먼저 만든 풀이 갖는다

저장된 둘 이상의 풀이 같은 장치에 맞으면 장치는 먼저 만든 풀이 가지며, 리더는 갖지 못한 풀의 `status.warnings`에 그 장치를 적어야 한다(SHALL).

#### Scenario: 더 넓은 조건의 풀을 나중에 만들었다

- **GIVEN** 먼저 만든 풀 `a100`이 `20b5`를, 나중에 만든 풀 `any`가 `10de`의 모든 장치를 고른다. 조건끼리의 겹침은 저장을 막지 않는다
- **WHEN** 리더가 상태를 셈한다
- **THEN** 장치는 `a100`의 `status.nodes`에만 있고 `any`의 `status.nodes`는 비어 있다
- **AND** `any`의 경고는 `device 0000:41:00.0 on node "a" also matches gpu pool "a100", which was created first and owns it` 꼴이다

#### Scenario: 저장한 뒤에 나타난 장치

- **GIVEN** 먼저 만든 풀 `a100`은 조건으로 고르고, 나중에 만든 풀 `pinned`는 노드가 아직 알리지 않은 `gpu1`의 `0000:41:00.0`을 목록에 적어 둘 다 저장됐다
- **WHEN** `gpu1`이 `a100`의 조건에 맞는 그 장치를 알리고 리더가 상태를 셈한다
- **THEN** 장치는 `a100`의 것이고 `pinned`의 `status.warnings`에 그 장치가 적힌다

### Requirement: vgpu 풀이 가진 GPU의 VF는 어느 풀에도 들지 않는다

SR-IOV PF를 `vgpu` 풀이 가지면, 그 VF는 조건이 맞는 다른 풀이 있어도 어느 풀에도 들지 않아야 한다(SHALL).

#### Scenario: 같은 GPU의 PF와 VF를 두 풀이 고른다

- **GIVEN** `vgpu` 풀 `flex`가 PF `0000:4d:00.0`을, `select.vf: true`인 passthrough 풀 `vfs`가 그 VF `0000:4d:00.1`을 고른다
- **WHEN** 장치의 주인을 정한다
- **THEN** PF는 `flex`의 것이고 VF는 어느 풀의 것도 아니다

#### Scenario: PF를 통째로 주는 풀이 가졌다

- **GIVEN** PF를 passthrough 풀 `whole`이 가졌다
- **WHEN** VF의 주인을 정한다
- **THEN** VF는 조건이 맞는 `vfs`의 것이다

### Requirement: 청한 VM의 프로필을 깨는 변경은 거절한다

API는 풀을 바꿀 때 그 풀을 `spec.gpus`로 청한 VM의 프로필이 새 설정에서 허용되지 않으면 409 `gpu_pool_in_use`로 거절해야 한다(SHALL).

#### Scenario: 방식을 바꾼다

- **GIVEN** VM `train`이 passthrough 풀 `a100`을 프로필 없이 청했다
- **WHEN** `a100`을 `mode: vgpu`로 바꾼다
- **THEN** 409 `gpu_pool_in_use`이고 `details.vms`는 `["train"]`이다. VM이 꺼져 있어도 같다
- **AND** 걸리는 VM이 여럿이어도 `details.vms`에는 처음 찾은 하나만 든다

#### Scenario: 프로필이 그대로 된다

- **GIVEN** 같은 VM이 있다
- **WHEN** `select`에 노드 그룹만 더한다
- **THEN** 200이다

#### Scenario: 쓰는 장치를 풀에서 뺀다

- **GIVEN** 켜진 VM `train`이 풀 `a100`의 장치 `0000:41:00.0`을 쓴다
- **WHEN** 방식은 두고 조건이나 목록을 바꿔 그 장치를 뺀다
- **THEN** 200이고 VM의 `status.gpus`는 그대로다

### Requirement: 청하거나 쓰는 VM이 있는 풀은 지울 수 없다

API는 풀을 `spec.gpus`로 청했거나 `status.gpus`에 그 풀의 할당이 남은 VM이 있으면 지우기를 409 `gpu_pool_in_use`로 거절해야 한다(SHALL).

#### Scenario: 청한 VM이 있다

- **GIVEN** VM `train`이 풀 `a100`을 청했다
- **WHEN** `DELETE /gpu-pools/a100`을 부른다
- **THEN** 409 `gpu_pool_in_use`이고 `details.vms`는 `["train"]`이다. 걸리는 VM이 여럿이면 모두 든다
- **AND** VM을 지운 뒤에는 204다

#### Scenario: 청구를 뺐지만 아직 쓰고 있다

- **GIVEN** 켜진 VM의 spec에서는 청구를 뺐고 `status.gpus`에는 `a100`의 할당이 남아 있다
- **WHEN** 풀을 지운다
- **THEN** 409 `gpu_pool_in_use`다

### Requirement: 미리 보기는 저장하지 않고 가질 장치와 묶을 함수를 답한다

API는 `POST /gpu-pools?dry_run=true`와 `PUT /gpu-pools/{key}?dry_run=true`를 받으면 spec 검사(모양, 가리키는 것, 겹침, 청한 VM의 프로필)를 저장할 때와 같이 한 뒤 풀을 쓰지 않고, 풀이 가질
장치를 `devices`에, 노드가 vfio-pci에 묶을 장치와 그 함수를 `bind`에 담아 200으로 답해야 한다(SHALL).

#### Scenario: passthrough 풀을 미리 본다

- **GIVEN** 노드 `gpu1`에 `nvidia` 드라이버에 묶인, 비어 있고 격리된 A100 둘이 있고 저마다 같은 슬롯의 `.1` 함수가 있다
- **WHEN** 풀 `a100`을 `dry_run=true`로 만든다
- **THEN** 200이고 `devices`는 장치 둘이며 `bind`의 첫 줄은 `{"node": "gpu1", "address": "0000:40:00.0", "functions": ["0000:40:00.0", "0000:40:00.1"]}`이다
- **AND** `GET /gpu-pools/a100`은 404다
- **AND** 이름 겹침(409 `name_taken`)과 `PUT`의 `If-Match`(412 `revision_mismatch`)는 미리 보기가 아니라 저장할 때 본다

#### Scenario: 묶지 않을 장치

- **WHEN** 가질 장치가 이미 vfio-pci에 묶였거나, 격리되지 않았거나, 호스트 콘솔(`boot_vga`)이거나, 쓰는 VM이 있다
- **THEN** `devices`에는 있고 `bind`에는 없다
- **AND** `vgpu`와 `mig` 풀의 `bind`는 늘 비어 있다

### Requirement: 풀 상태는 리더가 바뀔 때만 쓴다

리더는 2초마다 클러스터 revision이 바뀌었으면, 바뀌지 않았어도 30초마다 풀 상태를 다시 셈하고, 셈한 값이 저장된 것과 다를 때만 써야 한다(SHALL).

#### Scenario: 바뀐 것이 없다

- **GIVEN** 리더가 풀 상태를 한 번 썼다
- **WHEN** 노드와 VM이 그대로인 채 다시 셈한다
- **THEN** 쓰지 않고 클러스터 revision도 그대로다

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드에서 같은 때가 된다
- **THEN** 셈하지도 쓰지도 않는다

### Requirement: 풀 상태는 노드마다 가진 장치와 준비를 보인다

리더는 풀이 가진 장치가 있는 노드마다 `status.nodes`에 장치 주소를 적고, 노드가 온라인이고 GPU 찾기 오류가 없으며 그 장치가 모두 방식대로 준비됐을 때만 `ready`를 참으로 해야 한다(SHALL).

#### Scenario: passthrough

- **GIVEN** 노드 `a`의 장치는 `vfio-pci`에, 노드 `b`의 장치는 `nvidia`에 묶여 있다
- **WHEN** 상태를 셈한다
- **THEN** `a`는 `ready: true`, `b`는 `ready: false`다

#### Scenario: vgpu와 mig

- **WHEN** 풀의 방식이 `vgpu`이거나 `mig`다
- **THEN** `vgpu`의 NVIDIA 장치는 노드에 vGPU 관리자가 있을 때, AMD·Intel 장치는 MIG 바탕이 아닌 vGPU 형식을 낼 때 준비된 것이다
- **AND** `mig`는 장치의 MIG가 켜졌을 때 준비된 것이다

#### Scenario: 노드 설정에서 제외한 장치

- **GIVEN** 조건에 맞는 장치 `0000:42:00.0`이 노드 `a`의 `gpu.exclude`에 있다
- **WHEN** 상태를 셈한다
- **THEN** `a`의 `devices`에 그 장치가 없다

### Requirement: 풀 자리는 프로필마다 채워 본 수와 할당 수다

리더는 풀의 프로필마다 `status.capacity`에 노드가 켤 때 쓰는 자리 셈으로 하나씩 채워 들어간 수를 `total`로, 그 풀과 프로필이 적힌 VM 할당의 수를 `used`로 적어야 한다(SHALL).

#### Scenario: 아직 쓰는 VM이 없는 passthrough 풀

- **GIVEN** 풀 `a100`이 노드 `gpu1`의 빈 장치 둘과 `gpu2`의 빈 장치 하나를 가졌다
- **WHEN** 상태를 셈한다
- **THEN** `capacity`는 프로필 없는 한 줄이고 `total`은 3, `used`는 0이다

#### Scenario: 허용 형식을 적지 않은 vgpu 풀

- **GIVEN** GPU 하나가 `L40S-4Q`(최대 12)와 `L40S-12Q`(최대 4)를 낸다
- **WHEN** `vgpu_types`를 비운 풀의 상태를 셈한다
- **THEN** 줄은 `L40S-12Q`의 `total` 4와 `L40S-4Q`의 `total` 12다. 저마다 빈 GPU를 그 형식으로만 채운 수다

#### Scenario: mig 풀

- **WHEN** `mig_layout`이 `["3g.40gb", "2g.20gb", "2g.20gb"]`인 풀의 상태를 셈한다
- **THEN** 줄은 `2g.20gb`와 `3g.40gb` 둘이다

#### Scenario: 준비되지 않은 노드의 장치

- **GIVEN** passthrough 풀이 노드 `a`와 아직 `ready: false`인 노드 `b`에서 빈 장치를 하나씩 가졌다
- **WHEN** 상태를 셈한다
- **THEN** `total`은 2다. `b`가 오프라인이어도 같다
- **AND** 다른 장치와 IOMMU 그룹을 나누는 장치는 `status.nodes`에는 있고 `total`에는 들지 않는다

### Requirement: 노드는 비어 있고 격리된 passthrough 장치를 vfio-pci에 묶어 둔다

노드는 passthrough 풀이 가진 장치가 격리됐고 쓰는 VM이 없으며 호스트 콘솔(`boot_vga`)이 아니고 아직 vfio-pci가 아니면, 그 장치와 같은 슬롯의 함수를 vfio-pci에 묶고 감사 `node.gpu-bind`를
남겨야 한다(SHALL).

#### Scenario: 빈 장치

- **GIVEN** 격리된 장치 `0000:02:00.0`이 `nvidia`에 묶여 있다
- **WHEN** 그 장치를 고르는 passthrough 풀이 생긴다
- **THEN** `driver_override`에 `vfio-pci`를 쓰고, `nvidia`에서 풀고, `drivers_probe`에 주소를 쓴다
- **AND** 이미 vfio-pci에 묶인 함수 `0000:02:00.1`에는 쓰지 않는다

#### Scenario: 건드리지 않는 장치

- **WHEN** 장치가 다른 장치와 IOMMU 그룹을 나누거나 VM이 쓰는 중이다
- **THEN** 드라이버를 바꾸지 않는다

### Requirement: 노드가 묶은 장치는 풀에서 빠지면 되돌린다

노드는 자기가 vfio-pci에 묶은 장치의 주소를 데이터 디렉터리의 `gpu/bound`에 적어 두고, 적어 둔 장치를 어느 passthrough 풀도 갖지 않고 쓰는 VM도 없으면 원래 드라이버로 되돌려야 한다(SHALL).

#### Scenario: 풀을 지웠다

- **GIVEN** 노드가 `0000:02:00.0`을 묶어 `bound`에 적었다
- **WHEN** 풀이 지워진다
- **THEN** `driver_override`를 비우고 vfio-pci에서 풀어 커널이 드라이버를 다시 고르게 하고, `bound`에서 그 줄을 지운다

#### Scenario: 풀은 있는데 장치가 빠졌다

- **GIVEN** 노드가 묶은 장치 `0000:02:00.0`을 쓰는 VM이 없다
- **WHEN** 그 장치를 노드 설정 `gpu.exclude`에 넣거나, 풀의 방식이나 조건을 바꾸거나, 노드가 풀의 `node_group`에서 빠져 passthrough 풀이 더는 갖지 않는다
- **THEN** 풀을 지웠을 때와 같이 되돌린다

#### Scenario: 아직 VM이 쓴다

- **GIVEN** 노드가 묶은 장치를 VM이 쓰는 동안 그 장치가 풀에서 빠졌다
- **WHEN** 노드가 장치를 맞춘다
- **THEN** 드라이버를 바꾸지 않고, VM이 장치를 놓은 뒤의 회차에 되돌린다

#### Scenario: 사람이 묶은 장치

- **GIVEN** 노드가 보았을 때 이미 vfio-pci에 묶여 있던 장치가 있다
- **WHEN** 그 장치를 가진 풀이 지워진다
- **THEN** 드라이버를 되돌리지 않는다

### Requirement: MIG 배치는 GPU가 비었을 때만 맞춘다

노드는 `mig` 풀이 가진 GPU의 인스턴스가 차례를 무시하고 `mig_layout`과 다르면, 쓰는 VM이 없을 때만 MIG를 켜고 배치대로 다시 만들어야 한다(SHALL).

#### Scenario: 배치가 다르다

- **GIVEN** MIG가 켜진 빈 GPU 0에 `7g.80gb` 하나가 있고 풀의 배치는 `["3g.40gb", "3g.40gb"]`다
- **WHEN** 노드가 장치를 맞춘다
- **THEN** 계산 인스턴스와 GPU 인스턴스를 지우고 `nvidia-smi mig -i 0 -cgi 3g.40gb,3g.40gb -C`를 돌린다
- **AND** 감사 `node.mig-layout`을 남긴다

#### Scenario: 쓰는 VM이 있다

- **WHEN** 같은 GPU를 VM이 쓰고 있다
- **THEN** 명령을 돌리지 않고 장치 상태의 `mig.layout_pending`을 참으로 알린다

#### Scenario: GPU 리셋이 필요하다

- **WHEN** MIG를 켜는 명령의 답에 `pending`이 있다
- **THEN** 인스턴스를 만들지 않고 멈추며 `mig.reset_required`를 참으로 알린다

#### Scenario: 풀이 없어졌다

- **WHEN** `mig` 풀을 지우거나 GPU가 풀에서 빠진다
- **THEN** 노드는 MIG 명령을 돌리지 않아 MIG 모드와 인스턴스가 그대로 남는다

### Requirement: 꺼진 풀도 장치를 그대로 가진다

풀의 `enabled`가 거짓이어도 노드는 장치를 풀의 방식대로 맞추고, API와 리더는 그 장치를 그 풀의 것으로 보아야 한다(SHALL).

#### Scenario: 풀을 껐다

- **GIVEN** passthrough 풀 `a100`을 `enabled: false`로 바꿨다
- **WHEN** 노드가 장치를 맞추고 리더가 상태를 셈한다
- **THEN** 묶어 둔 장치를 원래 드라이버로 되돌리지 않고 `status.nodes`에도 그대로 있다
- **AND** 그 장치를 목록에 적은 다른 풀은 409 `gpu_device_taken`으로 거절된다

### Requirement: 노드에서 사라진 GPU를 경보로 알린다

리더는 `gpu_missing` 규칙마다, 온라인이고 유지보수가 아니며 위트니스가 아닌 노드에서 풀의 `devices`에 적었거나 VM에 준 장치가 노드의 GPU 목록에 없으면 그 노드와 주소를 대상으로 울려야 한다(SHALL).

#### Scenario: 풀이 적은 장치가 빠졌다

- **GIVEN** 풀 `pt`의 `devices`에 `node1`의 `0000:41:00.0`과 `0000:42:00.0`이 있고 노드는 앞의 것만 알린다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상 `node1`, `component`가 `0000:42:00.0`인 경보 하나가 울리고 글은 `GPU 0000:42:00.0 on node node1 is gone (GPU pool pt uses it)`이다

#### Scenario: VM에 준 장치가 빠졌다

- **GIVEN** 조건으로 고르는 풀의 장치를 VM `train`이 쓰는데 노드의 목록에서 그 장치가 빠졌다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 울리고 글은 `(VM train uses it)`로 끝난다

#### Scenario: 규칙의 노드 목록

- **GIVEN** 규칙의 `nodes`가 `["node2"]`다
- **WHEN** `node1`의 장치가 빠졌다
- **THEN** 울리지 않는다

### Requirement: 꽉 찬 풀을 기다리는 VM이 있으면 경보로 알린다

리더는 `gpu_pool_exhausted` 규칙마다, 풀 상태의 한 프로필이 `total`이 0보다 크고 `used`가 `total` 이상이며 그 풀과 프로필을 청한 VM이 켜기로 되어 있는데 돌지 않으면 그 풀을 대상으로 울려야 한다(SHALL).

#### Scenario: 기다리는 VM이 있다

- **GIVEN** 풀 `l40s`의 상태에 프로필 `L40S-4Q`의 `total` 12와 `used` 12가 적혀 있다
- **AND** `power`가 `running`인 VM `train`이 `l40s`의 `L40S-4Q`를 청했고 아직 돌지 않는다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상 종류 `gpu_pool`, `component`가 `L40S-4Q`인 경보가 울리고 글은 `GPU pool l40s profile L40S-4Q is full (12 of 12); waiting: train`이다

#### Scenario: 기다리는 VM이 없다

- **GIVEN** 상태는 같고 그 프로필을 청한 VM이 모두 돌고 있다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 울리지 않는다

### Requirement: 풀 지표는 리더 노드만 낸다

Prometheus 내보내기는 리더 노드에서만 풀 상태의 `total`을 `orbivisor_gpu_pool_capacity`로, `used`를 `orbivisor_gpu_pool_used`로 풀과 프로필마다 내야 한다(SHALL).

#### Scenario: 리더의 지표

- **GIVEN** passthrough 풀 `pt`의 상태가 `total` 4, `used` 1이다
- **WHEN** 리더 노드의 지표를 읽는다
- **THEN** `orbivisor_gpu_pool_capacity{pool="pt",profile=""} 4`와 `orbivisor_gpu_pool_used{pool="pt",profile=""} 1`이 있다

#### Scenario: 리더가 아닌 노드의 지표

- **WHEN** 리더가 아닌 노드의 지표를 읽는다
- **THEN** 두 지표의 값이 없다

### Requirement: CLI 풀 목록은 자리와 준비를 한 줄에 보인다

CLI는 `gpu pools`에서 풀마다 방식, 장치를 고르는 법, 프로필, `쓰임/전체` 자리, 준비된 노드 수, 켬을 한 줄로 보여야 한다(SHALL).

#### Scenario: 풀 셋

- **WHEN** passthrough 풀 `a100`(노드 둘 가운데 하나 준비), 형식 둘의 vgpu 풀 `l40s`, 장치 하나를 목록에 적은 mig 풀 `mig`가 있을 때 `gpu pools`를 돌린다
- **THEN** `CAPACITY`는 `1/2`, `L40S-4Q 3/12, L40S-12Q 0/4`, `-`이고 `a100`의 `NODES`는 `1/2 ready`다
- **AND** `DEVICES`는 `10de:20b5`, `10de group=gpu`, `1 by hand`다

### Requirement: CLI 풀 만들기는 모양을 먼저 보고 미리 볼 수 있다

CLI는 `gpu pool create`에서 풀 spec의 모양이 틀리면 만들기 요청을 보내지 않고 끝내고, `--dry-run`이면 풀을 만들지 않고 노드가 vfio-pci에 묶을 함수를 보여야 한다(SHALL).

#### Scenario: 배치가 없는 mig 풀

- **WHEN** `gpu pool create p --mode mig --vendor 10de`를 돌린다
- **THEN** `mig pools need a mig_layout`으로 실패한다

#### Scenario: 미리 보기

- **WHEN** `--dry-run`을 붙여 만든다
- **THEN** `POST /gpu-pools?dry_run=true`를 부르고 `would bind to vfio-pci:` 아래에 노드·주소·함수 표를 보인다
- **AND** 묶을 것이 없으면 `nothing to bind to vfio-pci`다

#### Scenario: 장치를 하나씩 적는다

- **WHEN** `--pci svc01/0000:41:00.0`을 여러 번 적는다
- **THEN** `devices` 목록의 풀이 된다. `--pci`는 `--vendor`·`--device`·`--node-group`·`--vf`와 함께 쓸 수 없다

#### Scenario: 허용 폴더

- **WHEN** `--allowed-folder /team`을 적는다
- **THEN** 폴더 목록에서 경로를 풀어 그 id를 `allowed_folders`로 보낸다. 폴더 id를 적어도 된다
- **AND** `--allowed-folder /`이면 만들기 요청을 보내지 않고 `the root is every folder; leave the option out`으로 실패한다

### Requirement: CLI 풀 바꾸기는 준 값만 바꾼다

CLI는 `gpu pool set`에서 `gpu pool get`과 같은 조회로 읽은 풀에 준 옵션만 덮어쓰고, 읽은 revision을 `If-Match`로 실어 보내야 한다(SHALL).

#### Scenario: 노드 그룹을 빼고 끈다

- **GIVEN** revision 4인 vgpu 풀 `l40s`에 노드 그룹과 설명이 있다
- **WHEN** `gpu pool set l40s --node-group "" --vgpu-type L40S-4Q,L40S-12Q --description "" --disable`을 돌린다
- **THEN** 노드 그룹과 설명이 빠지고 형식 목록이 통째로 바뀌고 `enabled`가 거짓이 되며, 라벨과 다른 칸은 그대로다
- **AND** `PUT`의 `If-Match`는 `4`다

#### Scenario: 고르는 법은 바꾸지 못한다

- **WHEN** 장치를 목록에 적은 풀에 `--device`를, 조건으로 고르는 풀에 `--pci`를 준다
- **THEN** 풀을 읽은 뒤 바꾸기 요청을 보내지 않고 실패한다

#### Scenario: 목록을 비운다

- **WHEN** `--no-allowed-folders`나 `--no-vgpu-types`를 준다
- **THEN** 보내는 spec에서 `allowed_folders`나 `vgpu_types`가 빠진다
- **AND** `mode`와 `select.vf`를 바꾸는 옵션은 없다

#### Scenario: 지우기

- **WHEN** `gpu pool delete l40s`를 돌린다
- **THEN** `DELETE /gpu-pools/l40s`를 부르고 `gpu pool l40s deleted`를 보인다

### Requirement: 웹 GPU 화면은 풀과 장치, 준비되지 않은 노드를 보인다

웹 화면 `/gpu`는 풀마다 방식·모델·프로필별 쓰임·준비된 노드 수·경고를 카드로, 클러스터의 GPU를 표로 보이고, 준비되지 않은 노드를 까닭과 함께 그 노드의 GPU 탭으로 이어야 한다(SHALL).

#### Scenario: 장치 표

- **GIVEN** VM `train`이 쓰는 장치 `0000:41:00.0`의 최근 표본이 사용률 87%, 온도 61°C, 전력 250.5 W다
- **WHEN** 화면을 연다
- **THEN** 그 줄에 노드, 주소, 모델(VF와 NPU는 표시를 붙인다), 드라이버, 풀, 쓰는 VM, 사용률, 메모리, 온도, 전력이 있다
- **AND** VM은 `/vms/train?tab=gpu`로, 노드는 `/nodes/<이름>?tab=gpu`로 잇고, 표는 30초마다 다시 읽는다

#### Scenario: 준비되지 않은 노드

- **GIVEN** `node-b`가 풀 `l40s`의 상태에서 `ready: false`이고 다른 까닭으로 IOMMU가 꺼진 노드도 있다
- **WHEN** 화면을 연다
- **THEN** `l40s` 카드에 준비된 노드가 1개 가운데 0개라고 보인다
- **AND** 준비되지 않은 노드 칸에 두 까닭이 있고 `/nodes/node-b?tab=gpu`로 잇는다

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** `cluster.admin`이 없는 사용자가 화면을 연다
- **THEN** 풀 만들기·고치기·지우기 단추가 없다

#### Scenario: GPU도 풀도 없다

- **WHEN** 찾은 GPU와 풀이 하나도 없다
- **THEN** 빈 화면 안내를 보인다

#### Scenario: GPU 화면의 탭

- **GIVEN** GPU를 알린 노드가 없다
- **WHEN** 사용자가 노드와 클러스터의 다른 화면(`/node-groups`)을 연다
- **THEN** 화면 탭에 GPU가 없다. 주소로 `/gpu`를 연 화면에서는 탭이 남는다
- **AND** 노드 목록을 읽다가 실패했으면 탭을 감추지 않는다

### Requirement: 웹 용량 화면은 풀의 남은 자리를 보인다

웹의 용량 화면은 GPU를 알린 노드가 있고 풀이 있으면 풀과 프로필마다 상태의 `total`에서 `used`를 뺀 수를 남은 자리로 보여야 한다(SHALL).

#### Scenario: passthrough 풀

- **GIVEN** 풀 `a100`의 상태에 `total` 2, `used` 1이 적혀 있다
- **WHEN** 클러스터 범위의 용량 화면을 연다
- **THEN** `a100`의 줄에 GPU 통째로 2개 중 1개가 남았다고 보인다

#### Scenario: GPU가 없는 클러스터

- **WHEN** GPU를 알린 노드가 없다
- **THEN** 표를 그리지 않고 `GET /gpu-pools`도 부르지 않는다

### Requirement: 웹은 찾은 모델로 풀을 만들고 저장 전에 미리 보인다

웹의 풀 만들기는 노드가 찾은 장치를 모델로 묶어 고르게 하고, 고른 모델이 내는 vGPU 형식과 MIG 프로필을 고를 것으로 내며, 저장하기 전에 가질 장치와 vfio-pci에 묶을 함수를
미리 볼 수 있게 해야 한다(SHALL).

#### Scenario: 모델을 골라 미리 보고 만든다

- **GIVEN** `node-a`에 PCI id가 `10de:20b5`인 A100이 두 장 있다
- **WHEN** 방식을 MIG로, 모델을 그 A100으로 고르고, 찾은 프로필 `3g.40gb`와 `2g.20gb`를 눌러 배치를 채운 뒤 "미리 보기"를 누른다
- **THEN** `dry_run=true`로 보내고, 답의 장치 수와 노드, 묶을 함수를 대화상자에 보인다
- **AND** "만들기"를 누르면 같은 spec(`select`는 `{"vendor_id": "10de", "device_ids": ["20b5"]}`, `mig_layout`은 `["3g.40gb", "2g.20gb"]`)을 `dry_run` 없이 보낸다

#### Scenario: 고를 것

- **WHEN** 풀 만들기를 연다
- **THEN** 모델마다 VF를 뺀 장치 수를 보이고, VF만 있는 모델은 목록에 없다
- **AND** Intel Flex 170을 `vgpu`로 고르면 형식은 `FLEX170-1`, `FLEX170-2`, `FLEX170-4`, `FLEX170-8`, `FLEX170-16` 차례다

#### Scenario: 비었거나 틀린 칸

- **WHEN** 이름이 없거나, 모델이나 장치를 고르지 않았거나, MIG 배치가 비었거나 꼴이 틀린 채 "미리 보기"나 "만들기"를 누른다
- **THEN** 그 칸에 까닭을 보이고 요청을 보내지 않는다

#### Scenario: 미리 본 뒤에 칸을 바꿨다

- **GIVEN** 미리 보기의 결과가 보인다
- **WHEN** 보낼 spec이 달라지게 칸을 바꾼다
- **THEN** 앞의 결과를 거둔다. 미리 보기를 다시 하지 않아도 만들 수 있다

#### Scenario: 그 자리에서 노드 그룹을 만든다

- **WHEN** 노드 그룹 칸 아래의 단추로 GPU 자동 노드 그룹을 만든다
- **THEN** 이름 `gpu-nodes`와 GPU 자동(`auto_gpu: {}`)이 채워진 대화상자가 열리고, 만들고 나면 풀의 노드 그룹 칸에 `gpu-nodes`가 골라져 있다

### Requirement: 웹 풀 대화상자는 막힌 까닭을 이름으로 말한다

웹의 풀 만들기·고치기·지우기는 409 `gpu_device_taken`과 `gpu_pool_in_use`를 받으면 막은 풀과 장치, 또는 막은 VM의 이름을 보여야 한다(SHALL).

#### Scenario: 이미 다른 풀의 장치다

- **WHEN** 풀을 저장하다가 `details`가 풀 `other`, 노드 `node-b`, 주소 `0000:81:00.0`인 409 `gpu_device_taken`을 받는다
- **THEN** 대화상자가 그 장치가 이미 풀 `other`에 있다고 말하고 닫히지 않는다

#### Scenario: VM이 쓰는 풀을 지운다

- **WHEN** `details.vms`가 `["train", "eval"]`인 409 `gpu_pool_in_use`를 받는다
- **THEN** 두 VM의 이름을 들어 먼저 GPU를 빼라고 말한다

### Requirement: 웹 풀 대화상자는 화면에 없는 칸을 지우지 않는다

웹의 풀 고치기는 대화상자에 칸이 없는 `select.model_contains`와 `select.nodes`를 읽은 값 그대로 보내야 한다(SHALL).

#### Scenario: 노드 목록이 있는 풀을 고친다

- **GIVEN** 풀의 `select.nodes`가 `["node-a"]`다
- **WHEN** 웹에서 방식과 노드 그룹만 바꿔 저장한다
- **THEN** 보내는 spec의 `select.nodes`는 `["node-a"]` 그대로다

#### Scenario: 장치를 하나씩 고르는 것으로 바꾼다

- **WHEN** 장치를 하나씩 고르기로 바꾸고 장치 하나를 고른다
- **THEN** 보내는 spec에는 `devices`만 있고 `select`가 없다

#### Scenario: 장치 id가 여럿인 조건

- **GIVEN** 풀의 `select.device_ids`가 `["20b5", "20f1"]`이다
- **WHEN** 모델을 새로 고르지 않고 다른 칸만 바꿔 저장한다
- **THEN** 보내는 `device_ids`는 그대로다. 모델을 고르면 그 모델의 id 하나로 바뀐다

#### Scenario: 지금 보이지 않는 장치

- **GIVEN** 풀의 `devices`에 적은 장치를 노드가 지금 알리지 않는다
- **WHEN** 그 풀을 고치려고 연다
- **THEN** 그 장치도 고른 채로 목록에 있어, 빼지 않으면 그대로 보낸다

### Requirement: 선언형 풀은 허용 폴더를 경로로 적는다

매니페스트 `GpuPool`과 Terraform `orbivisor_gpu_pool`은 저장된 풀 spec과 같은 칸을 받고, `allowed_folders`만 VM 폴더나 공간의 경로로 적고 내보내야 한다(SHALL).

#### Scenario: 적용하고 내보낸다

- **GIVEN** VM 폴더 `/team`이 있다
- **WHEN** 노드 그룹 `gpus`, 그 그룹을 고르고 `allowed_folders: ["/team"]`인 `GpuPool`, 그 풀을 청하는 VM을 한 번에 적용한다
- **THEN** 저장된 풀의 `allowed_folders`는 폴더의 id다
- **AND** 내보낸 문서에는 다시 `/team`이 있다. 매니페스트에 폴더 id를 적어도 받고, 지금 없는 폴더는 id 그대로 내보낸다

#### Scenario: 모르는 경로

- **WHEN** `allowed_folders`에 없는 경로 `/nope`를 적는다
- **THEN** 계획이 `allowed_folders: VM folder "/nope" not found`를 알린다

#### Scenario: 고르는 노드 그룹이 같은 계획에 있다

- **GIVEN** `GpuPool`의 `select.node_group`이 가리키는 노드 그룹의 문서가 같은 계획에 있다
- **WHEN** 계획을 만든다
- **THEN** 계획은 풀 spec의 모양만 본다. 없는 노드, 없는 폴더 id, 다른 풀과 겹친 장치는 적용할 때 그 풀의 단계에서 실패한다

#### Scenario: Terraform 칸

- **WHEN** `orbivisor_gpu_pool` 자원을 쓴다
- **THEN** `mode`는 꼭 있어야 하고 `select`, `devices`, `vgpu_types`, `mig_layout`, `allowed_folders`, `description`, `enabled`를 받으며 모두 자원을 다시 만들지 않고 바꾼다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 풀은 클러스터 권한으로 읽고 쓴다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/gpu/pool.rs::GpuPoolSpec` `crates/orbivisor-api/src/gpu_api.rs::create_gpu_pool` `crates/orbivisor-api/src/gpu_api.rs::update_gpu_pool` `crates/orbivisor-api/src/gpu_api.rs::delete_gpu_pool` `crates/orbivisor-api/src/gpu_api.rs::describe` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 장치는 조건이나 목록 가운데 하나로만 고른다 | `crates/orbivisor-types/src/gpu/pool.rs::validate` | `crates/orbivisor-types/src/gpu/pool.rs::pool_validation_table` | 시험 |
| 조건은 적은 칸을 모두 만족하는 장치만 고른다 | `crates/orbivisor-types/src/gpu/pool.rs::matches` | `crates/orbivisor-types/src/gpu/pool.rs::selector_matches_devices_and_first_pool_owns` | 시험 |
| 방식마다 받는 칸이 다르다 | `crates/orbivisor-types/src/gpu/pool.rs::validate` `crates/orbivisor-types/src/gpu/mod.rs::is_type_name` `crates/orbivisor-types/src/gpu/mod.rs::check_description` | `crates/orbivisor-types/src/gpu/pool.rs::pool_validation_table` | 시험 |
| 풀이 가리키는 노드·노드 그룹·폴더는 있어야 한다 | `crates/orbivisor-api/src/gpu_api.rs::check` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 손으로 적은 장치는 다른 풀의 장치와 겹칠 수 없다 | `crates/orbivisor-api/src/gpu_api.rs::check` `crates/orbivisor-api/src/gpu_api.rs::taken` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 여러 풀에 맞는 장치는 먼저 만든 풀이 갖는다 | `crates/orbivisor-types/src/gpu/pool.rs::owner` `crates/orbivisor-api/src/gpu_status.rs::compute` | `crates/orbivisor-api/src/gpu_status.rs::computes_members_and_pool_capacity` | 시험 |
| vgpu 풀이 가진 GPU의 VF는 어느 풀에도 들지 않는다 | `crates/orbivisor-types/src/gpu/pool.rs::owner_on` | `crates/orbivisor-types/src/gpu/pool.rs::vfs_of_a_vgpu_pf_belong_to_no_pool` | 시험 |
| 청한 VM의 프로필을 깨는 변경은 거절한다 | `crates/orbivisor-api/src/gpu_api.rs::check` `crates/orbivisor-types/src/gpu/pool.rs::check_profile` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 청하거나 쓰는 VM이 있는 풀은 지울 수 없다 | `crates/orbivisor-api/src/gpu_api.rs::delete_gpu_pool` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 미리 보기는 저장하지 않고 가질 장치와 묶을 함수를 답한다 | `crates/orbivisor-api/src/gpu_api.rs::preview` `crates/orbivisor-api/src/gpu_api.rs::PoolWriteQuery` | `crates/orbivisor-api/tests/gpu_api.rs::pools_and_groups_crud_conflicts_and_dry_run` | 시험 |
| 풀 상태는 리더가 바뀔 때만 쓴다 | `crates/orbivisor-api/src/gpu_status.rs::GpuStatusKeeperConfig` `crates/orbivisor-api/src/gpu_status.rs::run` `crates/orbivisor-api/src/gpu_status.rs::tick_once` | `crates/orbivisor-api/tests/gpu_placement.rs::the_leader_computes_group_members_and_pool_capacity` | 시험 |
| 풀 상태는 노드마다 가진 장치와 준비를 보인다 | `crates/orbivisor-api/src/gpu_status.rs::compute` | `crates/orbivisor-api/src/gpu_status.rs::computes_members_and_pool_capacity` `crates/orbivisor-api/tests/gpu_placement.rs::intel_share_vgpu_is_placed_like_nvidia_vgpu` | 시험 |
| 풀 자리는 프로필마다 채워 본 수와 할당 수다 | `crates/orbivisor-api/src/gpu_status.rs::fill` `crates/orbivisor-api/src/gpu_status.rs::profiles` `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits` | `crates/orbivisor-api/src/gpu_status.rs::vgpu_capacity_counts_instances_per_profile` `crates/orbivisor-api/src/gpu_status.rs::computes_members_and_pool_capacity` `crates/orbivisor-api/tests/gpu_placement.rs::the_leader_computes_group_members_and_pool_capacity` | 시험 |
| 노드는 비어 있고 격리된 passthrough 장치를 vfio-pci에 묶어 둔다 | `crates/orbivisord/src/gpu/keeper.rs::apply` `crates/orbivisor-driver/src/gpu/bind.rs::bind_vfio` | `crates/orbivisord/src/gpu/keeper.rs::passthrough_pool_binds_free_isolated_devices` `crates/orbivisor-driver/tests/gpu.rs::bind_vfio_write_order` | 시험 (실기 미확인) |
| 노드가 묶은 장치는 풀에서 빠지면 되돌린다 | `crates/orbivisord/src/gpu/keeper.rs::apply` `crates/orbivisord/src/gpu/keeper.rs::save_bound` `crates/orbivisor-driver/src/gpu/bind.rs::restore_driver` | `crates/orbivisord/src/gpu/keeper.rs::passthrough_pool_binds_free_isolated_devices` | 시험 (실기 미확인) |
| MIG 배치는 GPU가 비었을 때만 맞춘다 | `crates/orbivisord/src/gpu/keeper.rs::apply` `crates/orbivisor-driver/src/gpu/nvidia.rs::apply_mig_layout` | `crates/orbivisord/src/gpu/keeper.rs::mig_pool_applies_layout_unless_in_use` `crates/orbivisor-driver/src/gpu/nvidia.rs::mig_layout_commands` | 시험 (실기 미확인) |
| 꺼진 풀도 장치를 그대로 가진다 | `crates/orbivisor-types/src/gpu/pool.rs::owner_on` `crates/orbivisord/src/gpu/keeper.rs::apply` `crates/orbivisor-api/src/gpu_api.rs::check` | — | 코드 |
| 노드에서 사라진 GPU를 경보로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::gpu_missing_findings` | `crates/orbivisor-api/tests/alerts.rs::gpu_xid_and_missing_gpus_raise_alerts` | 시험 |
| 꽉 찬 풀을 기다리는 VM이 있으면 경보로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::gpu_pool_exhausted_findings` | — | 코드 |
| 풀 지표는 리더 노드만 낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::gpu_families` | — | 코드 |
| CLI 풀 목록은 자리와 준비를 한 줄에 보인다 | `crates/orbivisorctl/src/gpu.rs::pool_row` `crates/orbivisorctl/src/gpu.rs::select_cell` | `crates/orbivisorctl/src/gpu.rs::pools_and_gpus_tables` | 시험 |
| CLI 풀 만들기는 모양을 먼저 보고 미리 볼 수 있다 | `crates/orbivisorctl/src/gpu.rs::PoolCreate` `crates/orbivisorctl/src/gpu.rs::pool_create_spec` `crates/orbivisorctl/src/gpu.rs::folder_ids` `crates/orbivisorctl/src/gpu.rs::bind_lines` | `crates/orbivisorctl/src/gpu.rs::pool_create_and_dry_run` | 시험 |
| CLI 풀 바꾸기는 준 값만 바꾼다 | `crates/orbivisorctl/src/gpu.rs::pool_set_spec` `crates/orbivisorctl/src/gpu.rs::put_spec_at` `crates/orbivisorctl/src/gpu.rs::gpu` | `crates/orbivisorctl/src/gpu.rs::pool_set_changes_given_values` | 시험 |
| 웹 GPU 화면은 풀과 장치, 준비되지 않은 노드를 보인다 | `web/src/gpu/GpuPage.tsx::GpuPage` `web/src/gpu/GpuPage.tsx::PoolCard` `web/src/gpu/GpuPage.tsx::notReadyNodes` `web/src/gpu/api.ts::useGpus` `web/src/layout/menuGate.ts::useMenuGate` `web/src/layout/PageTabs.tsx::areaTabs` | `web/src/gpu/GpuPage.test.tsx` `web/src/routes.test.tsx` | 시험 |
| 웹 용량 화면은 풀의 남은 자리를 보인다 | `web/src/capacity/GpuRoom.tsx::GpuRoom` `web/src/gpu/use/model.ts::profilesOf` | `web/src/capacity/CapacityPlanningPage.test.tsx` | 시험 |
| 웹은 찾은 모델로 풀을 만들고 저장 전에 미리 보인다 | `web/src/gpu/PoolDialog.tsx::PoolDialog` `web/src/gpu/model.ts::modelsOf` | `web/src/gpu/GpuPage.test.tsx` `web/src/gpu/model.test.ts` | 시험 |
| 웹 풀 대화상자는 막힌 까닭을 이름으로 말한다 | `web/src/gpu/model.ts::poolErrorText` `web/src/gpu/PoolDialog.tsx::PoolDialog` | `web/src/gpu/GpuPage.test.tsx` | 시험 |
| 웹 풀 대화상자는 화면에 없는 칸을 지우지 않는다 | `web/src/gpu/PoolDialog.tsx::specOf` `web/src/gpu/PoolDialog.tsx::modelKey` `web/src/gpu/PoolDialog.tsx::PoolDialog` | `web/src/gpu/model.test.ts` `web/src/gpu/GpuPage.test.tsx` | 시험 |
| 선언형 풀은 허용 폴더를 경로로 적는다 | `crates/orbivisor-api/src/declarative/kinds/gpu_pool.rs::GpuPoolAdapter` `crates/orbivisor-api/src/declarative/kinds/gpu_pool.rs::map_folders` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::gpu_kinds_apply_in_order_and_round_trip` `terraform/internal/resources/gpu_test.go::TestGpuKindsAndVmGpuFields` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-08-gpu-design.md` 5절과 계획 94가 풀·노드 맞추기·상태·경보·화면을 만들었다. 계획 126(설계
  `docs/superpowers/specs/2026-12-18-plan126-amd-intel-vgpu-design.md`)이 AMD·Intel vGPU 풀과 그 PF의 VF를 다른 풀에 주지 않는 규칙을 더했다.
- **실기 확인**: 안내서의 한계 절과 두 계획은 진짜 GPU로 확인하지 않았다고 적는다. 장치를 묶고 되돌리기, MIG 배치에 `(실기 미확인)`을 붙였다. 계획 94의 실험실 기록(2026-12-09, GPU 없는
  노드)은 빈 목록과 가짜 풀의 미리 보기·만들기·지우기, 화면이 열리는 것만 보았다. vfio 묶기는 흉내 IOMMU 위의 QEMU `edu` 장치로 확인했다.
- **문서와 코드의 차이**:
  - 설계 5.3절 — 붙은 VM이 있는데 장치가 풀에서 빠지면 409 `gpu_pool_in_use`다 — 코드는 풀을 바꿀 때 청한 VM의 프로필만 보고(안내서도 그렇게 적는다), 쓰는 중인 장치를 조건이나 목록에서
    빼도 200이다. 노드는 VM이 놓을 때까지 그 장치를 두었다가 되돌린다.
  - 설계 5.2절과 API 스키마의 `warnings` 설명 — 모델이 섞인 풀에 `mixed_models` 경고를 낸다 — 코드는 다른 풀과 겹친 장치만 경고한다.
  - 설계 5.3절 — vGPU 관리자가 없으면 풀 노드 상태에 `nvidia vGPU manager not found`를 보인다 — 풀 상태의 `error`에는 GPU 찾기 오류만 들어가 `ready: false`의 까닭이 비고, 이 글은
    `GET /nodes/{key}/gpu-check`에만 나온다.
  - 안내서 GPU 풀 절 — vgpu의 준비는 vGPU 관리자가 있는 것이다 — AMD·Intel 장치는 vGPU 형식을 내는지로 본다.
  - 안내서 GPU 풀의 "웹" — 화면에 "GPU 노드 그룹 만들기"가 있고, `allowed_folders`와 손 장치는 화면에 없는 칸이다 — 노드 그룹은 풀 대화상자의 노드 그룹 칸에서 만들고,
    허용 폴더와 손 장치는 대화상자에서 고친다. 화면에 없는 칸은 `model_contains`·`nodes`와 `vf`(passthrough일 때만 남긴다)다.
  - 안내서의 한계 절("화면 빈틈") — 웹 용량 계획 화면에 풀의 남은 자리가 없다 — 용량 화면에 풀·프로필마다의 표가 있다.
  - 안내서의 한계 절("화면 빈틈") — GPU 탭은 GPU가 없는 클러스터에도 보인다 — GPU를 알린 노드가 없으면 GPU 화면의 탭을 감춘다(노드 그룹 탭은 보인다).
  - 안내서의 한계 절 — 웹 e2e 시험이 없고 가짜 GPU 노드를 만들 길이 없다 — `web/e2e/gpu.spec.ts`가 가짜 GPU 노드에서 vgpu 풀과 GPU VM을 만든다(`D-1246`).
  - Terraform 문서 `terraform/docs/resources/gpu_pool.md`의 `mode` — `vgpu`는 NVIDIA 시분할 형식이다 — 코드는 AMD·Intel이 내는 SR-IOV 몫과 GVT-g 형식도 받는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 풀은 클러스터 권한으로 읽고 쓴다: 감사 설명, "통째로 바꾼다", "그 사이 바뀐 풀", 바꾸기·지우기·하나 읽기의 권한(시험은 목록 읽기와 만들기만 본다)
  - 장치는 조건이나 목록 가운데 하나로만 고른다, 방식마다 받는 칸이 다르다: 답이 400인 것과 `give exactly one of select and devices`·`select.vf is only for passthrough pools`의 글(시험은 `validate`의 오류
    종류를 본다)
  - 조건은 적은 칸을 모두 만족하는 장치만 고른다: `vendor_id`나 `device_ids`가 다른 장치를 고르지 않는 것
  - 방식마다 받는 칸이 다르다: 64바이트를 넘는 형식 이름
  - 풀이 가리키는 노드·노드 그룹·폴더는 있어야 한다: "없는 노드 그룹", "네트워크 폴더를 적었다"와 "없는 노드"의 메시지, `select.nodes`의 없는 노드(시험은 `devices`의 노드만 본다)
  - 손으로 적은 장치는 다른 풀의 장치와 겹칠 수 없다: "목록끼리 겹친다", "제외한 장치"
  - 여러 풀에 맞는 장치는 먼저 만든 풀이 갖는다: 겹친 조건의 풀을 API가 둘 다 저장하는 것(시험은 셈만 본다), "저장한 뒤에 나타난 장치"
  - 청한 VM의 프로필을 깨는 변경은 거절한다: "방식을 바꾼다"의 `details.vms`(시험은 409와 코드만 본다), "프로필이 그대로 된다", "쓰는 장치를 풀에서 뺀다"
  - 청하거나 쓰는 VM이 있는 풀은 지울 수 없다: "청구를 뺐지만 아직 쓰고 있다", 걸리는 VM이 여럿이면 모두 드는 것
  - 미리 보기는 저장하지 않고 가질 장치와 묶을 함수를 답한다: "묶지 않을 장치", `PUT`의 미리 보기, 저장할 때만 보는 것, 미리 보기에서도 spec 검사로 거절하는 것
  - 풀 상태는 리더가 바뀔 때만 쓴다: 2초와 30초의 간격, "리더가 아닌 노드"
  - 풀 상태는 노드마다 가진 장치와 준비를 보인다: `mig`의 준비와 NVIDIA `vgpu`의 준비, 노드가 오프라인이거나 찾기 오류가 있을 때 `ready`가 거짓인 것
  - 풀 자리는 프로필마다 채워 본 수와 할당 수다: "mig 풀", "준비되지 않은 노드의 장치" 가운데 오프라인 노드와 그룹을 나누는 장치
  - 노드는 비어 있고 격리된 passthrough 장치를 vfio-pci에 묶어 둔다: 호스트 콘솔(`boot_vga`)을 묶지 않는 것
  - 노드가 묶은 장치는 풀에서 빠지면 되돌린다: "풀은 있는데 장치가 빠졌다", "아직 VM이 쓴다", "사람이 묶은 장치"
  - MIG 배치는 GPU가 비었을 때만 맞춘다: "풀이 없어졌다", 감사 `node.mig-layout`(노드의 감사는 시험에서 꺼져 있다. `node.gpu-bind`도 같다)
  - 노드에서 사라진 GPU를 경보로 알린다: "VM에 준 장치가 빠졌다", "규칙의 노드 목록", 꺼지거나 유지보수인 노드를 보지 않는 것
  - CLI 풀 만들기는 모양을 먼저 보고 미리 볼 수 있다: "허용 폴더"의 경로 풀기와 루트 거절
  - CLI 풀 바꾸기는 준 값만 바꾼다: "목록을 비운다"의 `--no-vgpu-types`, "지우기"
  - 웹 GPU 화면은 풀과 장치, 준비되지 않은 노드를 보인다: 카드의 경고, 표를 30초마다 다시 읽는 것, 노드 목록을 읽다 실패했을 때의 탭, 장치 표의 노드 링크와 드라이버·풀·메모리, VF·NPU 표시
  - 웹은 찾은 모델로 풀을 만들고 저장 전에 미리 보인다: VF만 있는 모델이 빠지는 것, "비었거나 틀린 칸" 가운데 이름·모델·MIG 배치, "미리 본 뒤에 칸을 바꿨다"
  - 웹 풀 대화상자는 화면에 없는 칸을 지우지 않는다: `model_contains`, "장치 id가 여럿인 조건", "지금 보이지 않는 장치"
  - 선언형 풀은 허용 폴더를 경로로 적는다: 폴더 id를 적거나 모르는 폴더를 내보내는 것, "모르는 경로", "고르는 노드 그룹이 같은 계획에 있다"의 적용할 때 실패하는 것
  - 근거가 `코드`인 "풀 지표는 리더 노드만 낸다"에서 지표 두 줄의 꼴은 `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines`가 단언한다(리더만 내는 것은 보지 않는다).
- **이 capability가 다루지 않는 것**:
  - VM의 청구와 할당(청구의 모양, `gpu.use`, `allowed_folders`로 막기, 자리 고르기, 켤 때 vGPU 만들기와 놓기, 노드가 다시 뜰 때 남은 vGPU 치우기, `vm gpu`, `orbivisor_gpu_assigned`) — `vm-gpus`
  - GPU 찾기, 준비 점검, 노드 GPU 설정(`exclude`·`vfs`), 기능 `gpu`가 모든 노드에 있을 때만 풀을 쓰는 것(409 `cluster_upgrading`), `GET /gpus`와 CLI `gpu list` — `gpu-inventory`
  - GPU 지표와 Xid·ECC·온도 경보 — `gpu-monitoring`. 경보 규칙의 공통 칸 — `alert-rules`, 울림과 해제 — `alerts`, 기본 규칙 — `alert-defaults`
  - 노드 그룹과, 한 번에 적용할 때 노드 그룹·풀·VM을 만드는 차례 — `node-groups`. `/gpu` 화면의 이동 정책 칸과 CLI `gpu policy`(`gpu_policy`) — `cold-move`. 폴더마다 GPU 상한 — `folder-quotas`
  - 매니페스트의 공통 규칙 — `declarative-apply`·`manifest-export`, Prometheus 내보내기의 공통 규칙 — `prometheus`, 용량 화면의 나머지 — `capacity`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 풀 자리의 `total`이 이미 쓰는 장치를 빼고 센다. 지금 동작 — 노드가 알린 `in_use_by`가 든 채로 채워 보므로 passthrough 장치 4장 가운데 1장을 쓰면 `total` 3·`used` 1, 2장이면 2·2,
    모두 쓰면 0·4다. vGPU는 VM이 하나씩 받아 자리가 다 찬 GPU와 다른 형식이 쓰는 GPU가 0으로 세어진다(`mig`는 아니다). 결과로 다 찬 풀에서 `gpu_pool_exhausted`가 울리지 않고, 반대로 빈 장치가 남아도
    `used`가 `total` 이상이면(passthrough는 절반) 그 풀을 청하고 아직 돌지 않는 VM이 있을 때 울린다. 용량 화면은 쓰는 장치를 두 번 빼고, CLI·웹·지표도 이 값을 그대로 보인다. 까닭 — 안내서는 `total`이 빈 노드에
    하나씩 채운 수라고 하고 예가 `1/4`다. 자리를 단언하는 시험은 모두 `in_use_by`가 비어 있다. 앵커 — `crates/orbivisor-api/src/gpu_status.rs::fill`, `crates/orbivisor-types/src/gpu/fit.rs::passthrough_used`,
    `crates/orbivisord/src/gpu/keeper.rs::discover`, `crates/orbivisor-api/src/alerts/engine.rs::gpu_pool_exhausted_findings`, `web/src/capacity/GpuRoom.tsx::GpuRoom`.
  - 결함 의심: mig 풀을 MIG 바탕 vGPU 형식 이름(`A100D-3-40C`)으로 청한 할당은 자리의 `used`에 잡히지 않는다. 지금 동작 — 할당에는 형식 이름이 적히는데 자리의 줄은 `mig_layout`의 프로필
    (`3g.40gb`)이라 이름이 같지 않다. `gpu_pool_exhausted`가 기다리는 VM을 찾는 견줌도 같다. 까닭 — 안내서는 두 이름을 모두 받는다. 앵커 —
    `crates/orbivisor-api/src/gpu_status.rs::compute`, `crates/orbivisor-api/src/gpu_status.rs::profiles`.
  - 결함 의심: 장치를 vfio-pci에 묶다 실패해도 묶은 것으로 기록한다. 지금 동작 — sysfs 쓰기가 실패해도 감사 `node.gpu-bind`에 `ADDR -> vfio-pci`를 적고 `bound`에도 넣으며, 적어도 60초마다 되풀이한다. 그 뒤
    사람이 그 장치를 vfio-pci에 묶으면 풀에서 빠질 때 되돌려진다. 까닭 — 기록이 사실과 다르다. 앵커 — `crates/orbivisord/src/gpu/keeper.rs::log`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: 장치만 vfio-pci이고 같은 슬롯의 함수가 아니면 노드가 다시 묶지 않는다. 지금 동작 — 노드는 장치 자신의 드라이버만 보고 건너뛴다. 함수의 묶기만 실패했거나 사람이 장치만 묶어 둔 때 풀 상태는 `ready: true`인데
    VM은 `GPU <함수> is not bound to vfio-pci yet`으로 켜지지 못하고 기다린다. 까닭 — 켜기는 함수까지 묶였는지 본다. 앵커 — `crates/orbivisord/src/gpu/keeper.rs::apply`,
    `crates/orbivisor-reconciler/src/gpu_alloc.rs::passthrough`, `crates/orbivisor-api/src/gpu_status.rs::compute`.
  - 결함 의심: 원래 드라이버로 되돌리다 실패하면 다시 시도하지 않는다. 지금 동작 — 되돌리기의 결과와 상관없이 `bound`에서 주소를 지운다. 그 장치는 풀이 없는데도 vfio-pci에 남을 수 있다.
    까닭 — 묶은 것을 적어 두는 목적이 되돌리는 것이다. 앵커 — `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: 장치를 되돌릴 때 노드가 묶지 않은 함수까지 되돌린다. 지금 동작 — `bound`에는 장치 주소만 있어, 노드가 보기 전부터 vfio-pci였던 같은 슬롯의 함수도 함께 원래 드라이버로 간다. 까닭 — 코드 설명은
    사람이 묶은 것은 그대로 둔다고 한다. 시험 `passthrough_pool_binds_free_isolated_devices`는 그런 함수가 풀리는 것을 단언하지만 뜻한 것인지는 적지 않았다. 앵커 —
    `crates/orbivisor-driver/src/gpu/bind.rs::restore_driver`, `crates/orbivisord/src/gpu/keeper.rs::apply`.
  - 결함 의심: passthrough 풀이 가진 PF를, 그 VF를 통째로 받은 VM이 있는데도 vfio-pci에 묶는다. 지금 동작 — 묶기와 미리 보기의 `bind`, 자리 셈은 PF 자신을 쓰는 VM만 본다. PF가 격리돼 있고 그 VF를
    passthrough 풀(`select.vf` 풀이나 `devices`에 VF 주소를 적은 풀)로 받은 VM만 있으면 PF의 드라이버가 바뀐다(VF에 미치는 영향은 확인하지 않음). vGPU로 받은 VF면 할당의 주소가 PF라 막힌다. 까닭 —
    노드 설정의 VF 수를 바꿀 때는 VF를 쓰는 VM이 있으면 멈춘다. 앵커 — `crates/orbivisord/src/gpu/keeper.rs::apply`, `crates/orbivisor-api/src/gpu_api.rs::preview`.
  - 결함 의심(`Q-1736`): 노드가 VM이나 노드 그룹 목록을 읽지 못한 회차에도 장치를 맞춘다. 지금 동작 — 풀 목록을 읽지 못하면 그만두는데, VM 목록은 빈 것으로 보아 쓰는 장치도 묶기·되돌리기·MIG 배치·VF 수 바꾸기의 대상이 되고(켜는
    중인 VM의 예약은 지킨다), 노드 그룹은 빈 것으로 보아 `node_group`으로 고른 장치가 풀에서 빠진 것이 된다. 시작한 첫 회차면 도는 VM의 vGPU도 예약에
    없으면 치우기 대상이 된다(`vm-gpus`). 목록은 한 줄만 풀지 못해도 통째로 실패한다. 까닭 — 쓰는 장치는 건드리지 않는다는 규칙이 깨진다. 앵커 —
    `crates/orbivisord/src/gpu/keeper.rs::round`, `crates/orbivisor-reconciler/src/gpu_alloc.rs::node_groups`, `crates/orbivisor-cluster/src/cluster.rs::list`.
  - 결함 의심: 노드 그룹을 만들거나 바꾼 직후의 풀 검사와 미리 보기는 새 멤버를 모른다. 지금 동작 — 둘은 리더가 적은 `status.members`를 보므로 리더가 셈하기 전(보통 2초 안)에는 `node_group`으로 고르는 풀의 미리 보기가
    비고, 손 목록과의 겹침도 거절되지 않는다. 저장된 뒤에는 먼저 만든 풀이 갖는 규칙으로 풀린다. 까닭 — 같은 요청의 답이 잠깐 다르고, 선언형으로 그룹과 풀을 함께 적용하면 닿기 쉽다. 앵커 —
    `crates/orbivisor-api/src/gpu_api.rs::devices`, `crates/orbivisor-types/src/gpu/group.rs::groups_of`.
  - 의문: 끈 풀의 자리는 `total`이 0이 되어, 붙은 VM이 있으면 `3/0`처럼 보인다. `vgpu_types`를 비운 vgpu 풀에는 같은 노드의 풀 밖 장치나 제외한 장치가 내는 형식도 `total` 0인 줄로 나온다. 뜻한 것인지 적은 문서를
    찾지 못했다. 앵커 — `crates/orbivisor-api/src/gpu_status.rs::profiles`, `crates/orbivisor-types/src/gpu/fit.rs::gpu_fits`.
  - 의문: 노드 설정에서 제외한 PF라도 vgpu 풀의 조건에 맞으면 그 VF는 어느 풀에도 들지 않는다. 제외는 장치 자신에게만 적용되고 PF의 주인을 볼 때는 적용되지 않는다. 뜻한 것인지 적은 문서를 찾지 못했다. 앵커 —
    `crates/orbivisor-types/src/gpu/pool.rs::owner_on`.
  - 이웃과 함께 걸리는 것: 풀을 지울 때 노드 그룹의 `auto_gpu.pool`이 그 풀을 가리키는지 보지 않는다(`Q-1711`). 노드가 묶지 않는 호스트 콘솔 장치(`boot_vga`)도 자리의 `total`에 들고, 그 노드의
    `ready`는 거짓으로 남는다(`Q-1742`). `select.model_contains`로 고르는 풀은 모델 표에 없는 GPU의 이름이 NVML이 답하지 않는 동안 비어 그 장치가 들고 나며, 노드가 묶은 장치면 쓰는 VM이 없을 때
    되돌려진다(`Q-1727`, `gpu-inventory`).
  - 이미 대장에 있는 것: 지운 폴더가 `allowed_folders`에 남아 풀을 저장하지 못한다(`Q-768`, 합쳐진 폴더는 `Q-808`), 노드가 꺼지기만 해도 `gpu_missing`이 지웠다는 글로 풀린다(`Q-1479`),
    `gpu_pool_exhausted` 규칙의 `nodes`를 받지만 쓰지 않는다(`Q-1502`), 선언형 계획이 권한을 보기 전에 `allowed_folders`의 이름을 푼다(`Q-1665`),
    선언형의 기능 거절(`D-1205`).
  - 최소 내보내기에서 `enabled: false`를 생략하던 문제(`Q-1655`)는 `1100a375`에서 저장 값 비교로 보완했다. [재검토 범위](../../revision-1100a375.md)는 VM과 라우터이며 GPU 풀에서는 다시 실행하지 않았다.
