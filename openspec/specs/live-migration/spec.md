# live-migration

> 기준 main `1100a375` (2026-12-31) · 도메인 mobility · 계보 계획 20, 21, 79, 143, 148, 175, 176 · 안내서 `docs/guide/vms.md#라이브-마이그레이션`

## Purpose

라이브 마이그레이션은 실행 중인 VM을 멈추지 않고 같은 클러스터의 다른 노드로 옮긴다. 운영자가 API·CLI·웹으로 대상 노드를 고르거나 서버에
맡기면, 원본 노드가 메모리를 대상 노드로 보내고 클러스터 기록의 VM 노드를 한 번에 바꿔 확정한다. 확정하기 전에 실패하면 VM은 원본에서 계속
돌고, 두 노드의 QEMU가 함께 도는 일은 없다.

## Requirements

### Requirement: 옮기기 요청은 원본 노드에서 도는 Task를 만든다

API는 `POST /vms/{key}/migrate`를 받으면 VM이 지금 있는 노드에서 돌고 대상 노드를 담은 Task `vm-migrate`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 노드를 이름으로 준다

- **GIVEN** VM `web`이 `node1`에서 돌고 `node2`가 온라인이다
- **WHEN** `{"node": "node2"}`로 `POST /vms/web/migrate`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-migrate`, `spec.op.node`가 `node2`의 id, `spec.node`가 `node1`의 id인 Task다

#### Scenario: 모르는 칸

- **WHEN** 본문에 `node`, `pool`, `pools`, `force`가 아닌 칸을 넣는다
- **THEN** 요청을 거절하고 Task를 만들지 않는다

#### Scenario: 없는 노드

- **WHEN** `{"node": "nope"}`로 부른다
- **THEN** 404다

### Requirement: 옮기기는 VM의 vm.migrate 권한이 있어야 한다

API는 옮기기와 미리 보기에 그 VM의 `vm.migrate` 권한을 요구하고, `force`가 참이면 배치 규칙을 쓰는 권한도 요구해야 한다(SHALL).

#### Scenario: 운영자가 force를 준다

- **GIVEN** `vm.migrate`는 있고 배치 규칙을 쓸 권한은 없는 운영자다
- **WHEN** `{"node": "node2", "force": true}`로 부른다
- **THEN** 403이다

#### Scenario: 볼 수 없는 VM

- **WHEN** VM을 볼 수 없는 사용자가 그 VM의 옮기기나 미리 보기를 부른다
- **THEN** 404다

#### Scenario: 기본 역할

- **WHEN** 조회 역할, 운영자, 관리자가 각각 `{"node": "node2"}`로 부른다
- **THEN** 조회 역할은 403이고 운영자와 관리자는 202다

### Requirement: 미리 보기는 요청과 같은 검사를 돌리고 아무것도 바꾸지 않는다

API는 `?dry_run=true`를 받으면 옮기기 요청과 같은 차례로 검사해, 막히면 같은 상태와 코드로 거절하고 통과하면 Task를 만들지 않은 채 200으로 대상
노드와 본 검사와 복사할 디스크 수와 경고를 답해야 한다(SHALL).

#### Scenario: 통과한 미리 보기

- **GIVEN** VM `web`이 `node1`에서 돌고 `node2`가 받을 수 있다
- **WHEN** `{"node": "node2"}`로 `POST /vms/web/migrate?dry_run=true`를 부른다
- **THEN** 200이고 `vm`은 `web`, `source`는 `node1`, `target`은 `node2`, `target_id`는 그 노드의 id다
- **AND** `checks`는 `vm_running`, `vm_not_busy`, `devices_match`, `local_disks`, `target_available`, `target_cpu_and_numa`, `target_capacity`,
  `placement_rules`이고 Task는 생기지 않는다

#### Scenario: 이미 그 노드에 있다

- **WHEN** 지금 도는 노드로 미리 보기와 옮기기를 각각 부른다
- **THEN** 둘 다 같은 본문의 400 `invalid_request`다

#### Scenario: 미리 보기를 모르는 노드가 있다

- **GIVEN** 기능 `ai-assistant`를 알리지 않는 노드가 하나 있다
- **WHEN** 미리 보기를 부른다
- **THEN** 409 `cluster_upgrading`이고, `dry_run`이 없는 요청은 이 까닭으로 막히지 않는다

### Requirement: 노드를 빼면 비우기와 같은 규칙으로 대상을 고른다

API는 `node`가 없으면 노드 비우기가 이 VM 하나를 옮길 때 고를 노드를 대상으로 삼아 감사 기록에 남기고, 받을 노드가 없으면 거절해야 한다(SHALL).

#### Scenario: 자원이 남는 노드가 있다

- **GIVEN** 여유가 큰 `node2`와 여유가 적은 `node3`이 VM을 받을 수 있다
- **WHEN** `{}`로 `POST /vms/web/migrate`를 부른다
- **THEN** 202이고 Task의 대상은 비우기가 고를 노드와 같다
- **AND** 감사 기록의 설명은 `auto target <고른 노드 이름>`이다

#### Scenario: 받을 노드가 없다

- **GIVEN** 클러스터에 노드가 하나뿐이다
- **WHEN** `{}`로 부른다
- **THEN** 409 `no_capacity`이고 메시지는 `no node can take VM "web": `로 시작한다

#### Scenario: 노드 없이 force를 준다

- **WHEN** 관리자가 `{"force": true}`로 부른다
- **THEN** 400 `invalid_request`이고 메시지는 `force needs a node; an automatically chosen node never overrides placement rules`다

### Requirement: 노드 이름을 볼 수 없는 사용자의 미리 보기는 이름을 비운다

API는 노드를 읽을 권한이 없는 사용자에게 미리 보기의 `source`와 `target`을 빈 문자열로 주고, 자동으로 고를 대상이 없으면 그 까닭을 빼고 답해야
한다(SHALL).

#### Scenario: 폴더 권한만 있는 사용자

- **GIVEN** VM의 폴더에만 `vm.migrate`가 있고 노드를 읽을 수 없는 사용자다
- **WHEN** `{}`로 미리 보기를 부른다
- **THEN** 200이고 `source`와 `target`은 빈 문자열이다

#### Scenario: 고를 노드가 없다

- **GIVEN** 같은 사용자이고 VM을 받을 노드가 없다
- **WHEN** `{}`로 부른다
- **THEN** 409 `no_capacity`이고 메시지는 까닭 없이 `no node can take VM "web"`이다

### Requirement: 실행 중인 VM만 지금과 다른 노드로 옮긴다

API는 켜져 있고 상태가 `running`이나 `migrating`인 VM을 지금 있는 노드가 아닌 노드로 옮길 때만 요청을 받아야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM에 `{"node": "node2"}`로 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 지금 도는 노드

- **WHEN** VM이 도는 노드를 `node`로 준다
- **THEN** 400 `invalid_request`이고 메시지는 `VM "web" is already on node "node1"`이다

#### Scenario: 템플릿

- **WHEN** 템플릿에 `{"node": "node2"}`로 부른다
- **THEN** 409 `vm_is_template`이다

#### Scenario: 부르는 쪽이 본 원본 노드를 VM이 떠났다

- **GIVEN** 노드 비우기나 최적 배치가 `node1`에 있던 VM의 옮기기를 시작하려 한다
- **WHEN** 그사이 VM이 다른 노드로 옮겨졌다
- **THEN** 409 `vm_moved`다

### Requirement: 라이브로 옮길 수 없는 VM은 거절한다

API는 노드 커널을 함께 쓰는 일반 격리 컨테이너, GPU를 단 VM, 기밀 VM, 라이브로 넘길 수 없는 CPU 플래그로 도는 VM, macOS(HVF) 노드가 원본이나 대상인 옮기기를 거절해야 한다(SHALL).

#### Scenario: GPU VM

- **WHEN** GPU를 단 VM을 `{"node": "node2"}`로 옮긴다
- **THEN** 409 `gpu_live_migration_unsupported`이고 메시지는 `vm move --cold`를 알려 준다

#### Scenario: 기밀 VM

- **WHEN** 기밀 VM을 `{"node": "node2"}`로 옮긴다
- **THEN** 409 `confidential_live_migration_unsupported`다

#### Scenario: invtsc를 켠 VM

- **GIVEN** VM이 CPU 플래그 `+invtsc`로 돌고 있다
- **WHEN** 노드를 정해 옮긴다
- **THEN** 409 `migration_unsupported`이고 메시지는 다른 노드에서 껐다 켜라고 알려 준다

#### Scenario: macOS 노드

- **GIVEN** 원본이나 대상 노드의 하이퍼바이저가 `qemu-hvf`다
- **WHEN** 대상 노드를 정해 옮긴다
- **THEN** 409 `migration_unsupported`다

#### Scenario: 노드를 빼고 부른다

- **WHEN** GPU VM, 기밀 VM, `+invtsc`로 도는 VM이나 macOS 노드에서 도는 VM을 `{}`로 옮긴다
- **THEN** 대상 고르기가 먼저 실패해 모두 409 `no_capacity`다

#### Scenario: 컨테이너의 격리 방식을 먼저 본다

- **WHEN** 일반 격리의 `ct`에 `POST /vms/ct/migrate`를 보낸다
- **THEN** 대상 노드 지정 여부와 관계없이 대상 선택 전에 409 `container_unsupported`다
- **AND** 강한 격리는 VM과 같은 검사를 거치므로 꺼진 상태에서 다른 노드 `node2`를 지정하면 409 `vm_not_running`이다

### Requirement: 끝나지 않은 다른 작업이 있는 VM은 옮기지 않는다

API는 VM이 전원을 바꾸거나, 이미 옮기거나, 라이브 복원·스냅샷·되돌리기·VM 복제·백업·내보내기·핫플러그·디스크 크기 바꾸기·평탄화를 하는
중이거나, 다른 클러스터로 옮기는 중이거나, HA 검사가 다른 노드에서 다시 켜려는 중이면 옮기기를 거절해야 한다(SHALL).

#### Scenario: 끝나지 않은 Task

- **GIVEN** 끝나지 않은 `vm-migrate`, `snapshot-create`, `snapshot-revert`, `vm-clone`, `vm-backup`, `vm-hotplug`, `volume-resize`, `volume-flatten` 가운데
  하나가 이 VM이나 그 디스크에 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 내보내는 중

- **GIVEN** 끝나지 않은 `vm-export`가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_exporting`이다

#### Scenario: 라이브 복원 중

- **GIVEN** `status.live_restore`가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_restoring`이다

#### Scenario: 다른 클러스터로 옮기는 중

- **GIVEN** 켜진 VM에 `status.fleet_move`가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: HA 검사가 다시 켜는 중

- **GIVEN** `status.ha.evict`가 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`이고 메시지는 `the VM is being restarted elsewhere by an HA check`다

### Requirement: 도는 장치가 기록과 다르면 옮기지 않는다

API와 원본 노드는 VM 스펙의 장치와 cloud-init이 도는 하드웨어 기록과 다르거나 도는 QEMU의 장치가 그 기록과 다르면, 대상 QEMU를 켜지 않고 옮기기를
끝내야 한다(SHALL).

#### Scenario: 스펙의 장치가 아직 적용되지 않았다

- **GIVEN** 실행 중에 스펙에 더한 디스크가 도는 VM에 아직 붙지 않았다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`이고 메시지는 `vm hotplug`를 돌리거나 다시 켜라고 알려 준다

#### Scenario: 뗀 디스크나 NIC을 게스트가 놓지 않았다

- **GIVEN** 스펙에서 뗀 디스크 `data`를 게스트가 놓지 않아 도는 하드웨어 기록에는 남아 있다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: cloud-init을 실행 중에 바꿨다

- **WHEN** cloud-init을 바꾸고 다시 켜지 않은 VM을 옮긴다
- **THEN** 409 `restart_required`다

#### Scenario: 도는 QEMU의 장치가 기록과 다르다

- **GIVEN** API 검사는 통과했지만 도는 QEMU가 가진 장치가 기록과 다르다
- **WHEN** 원본 노드가 Task를 실행한다
- **THEN** 대상 노드에 받을 준비를 시키지 않고 Task가 실패하며 VM은 원본에서 계속 돈다

### Requirement: 대상은 VM을 켤 수 있는 상태의 노드다

API는 대상이 오프라인이거나, 유지보수나 종료 중이거나, 위트니스이거나, HA VM인데 펜싱이 꺼져 있거나, VM의 머신과 아키텍처가 다르면 옮기기를 거절해야
한다(SHALL).

#### Scenario: 오프라인이거나 유지보수 중

- **WHEN** 오프라인이거나 유지보수 중인 노드로 옮긴다
- **THEN** 409 `node_unavailable`이고 메시지는 `node "node2" is offline or in maintenance`다

#### Scenario: 종료 중이거나 위트니스

- **WHEN** 종료 중인 노드나 위트니스 노드로 옮긴다
- **THEN** 409 `node_unavailable`이다

#### Scenario: 펜싱이 꺼진 노드로 HA VM을 옮긴다

- **WHEN** HA를 켠 VM을 펜싱이 꺼진 노드로 옮긴다
- **THEN** 409 `ha_unsupported`다

#### Scenario: 아키텍처가 다르다

- **GIVEN** 머신이 `virt`인 VM이다
- **WHEN** `x86_64` 노드로 옮긴다
- **THEN** 400 `machine_arch_mismatch`다

### Requirement: 대상은 도는 하드웨어와 켤 때의 CPU를 받을 수 있어야 한다

API는 스펙이 아니라 도는 하드웨어 기록으로 대상 노드를 보아, 대상이 그 장치나 호스트 NUMA 배치를 받을 수 없거나 VM을 켤 때 정한 CPU를 켤 수
없으면 옮기기를 거절해야 한다(SHALL).

#### Scenario: virtio-mem이 없는 노드

- **GIVEN** VM이 virtio-mem으로 메모리를 더해 돌고 있다
- **WHEN** virtio-mem이 없는 `node2`로 옮긴다
- **THEN** 409 `migration_unsupported`이고 메시지는 `cannot migrate VM "web": node "node2" has no virtio-mem`이다

#### Scenario: 줄인 vCPU를 게스트가 놓지 않았다

- **GIVEN** vCPU를 4개에서 2개로 줄였지만 게스트가 놓지 않아 `status.hardware.unplugging`이 `["cpu2", "cpu3"]`이다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `migration_unsupported`이고 메시지는 `vm hotplug`를 다시 돌리라고 알려 준다

#### Scenario: 켤 때의 CPU 모델을 켤 수 없다

- **GIVEN** VM이 `Icelake-Server-v7`로 돌고 `n4`의 CPU에 `avx512vbmi`가 없다
- **WHEN** `n4`로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지는 `node "n4" cannot run CPU model Icelake-Server-v7 (missing avx512vbmi)`다

#### Scenario: 대상의 CPU 카탈로그를 모른다

- **GIVEN** 업그레이드가 끝난 클러스터에서 `n4`가 아직 CPU 카탈로그를 알리지 않았다
- **WHEN** `Icelake-Server-v7`로 도는 VM을 `n4`로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지는 `host`와 `max` 모델만 돌릴 수 있다고 알려 준다

#### Scenario: 숨긴 CPU 기능이 대상에서 드러난다

- **GIVEN** VM을 켠 QEMU가 이름을 몰라 숨기지 못한 CPU 플래그를 대상의 QEMU는 안다
- **WHEN** 그 대상으로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지는 드러날 플래그와 껐다 켜라는 안내를 담는다

#### Scenario: 전용 CPU 자리가 없다

- **GIVEN** 전용 CPU를 쓰는 VM이고 대상에 남은 전용 CPU가 모자란다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `migration_unsupported`다

### Requirement: 대상에 VM의 메모리만큼 미할당 메모리가 있어야 한다

API는 호스트 예약을 뺀 대상의 미할당 메모리가 VM의 메모리(스펙의 값과 지금 도는 메모리 가운데 큰 쪽)보다 적으면 오버커밋 한도가 없어도 옮기기를 거절해야
한다(SHALL).

#### Scenario: 메모리가 모자란다

- **GIVEN** 대상의 미할당 메모리가 VM의 메모리보다 적다
- **WHEN** 옮기기를 부른다
- **THEN** 409 `no_capacity`이고 메시지는 `node "node2" has`로 시작해 남은 MiB를 알려 준다

#### Scenario: 메모리를 줄이는 중인 VM

- **GIVEN** 스펙의 메모리는 2048 MiB로 줄였지만 4096 MiB로 돌고 있고, 대상의 미할당 메모리는 3000 MiB다
- **WHEN** 옮기기를 부른다
- **THEN** 4096 MiB로 견주어 409 `no_capacity`다

#### Scenario: hugepages VM

- **GIVEN** hugepages를 쓰는 VM이다
- **WHEN** 대상의 미할당 메모리를 견준다
- **THEN** 일반 메모리의 필요량은 0으로 보고, 대상의 hugepages 자리는 따로 본다

### Requirement: 대상은 VM의 디스크·네트워크·펌웨어 조건을 갖춘 노드다

API는 대상이 VM의 디스크 풀, 네트워크와 방화벽과 NIC 속도 제한, TPM과 Secure Boot, 암호화 키, 강화·신뢰 노드 조건 가운데 하나라도 갖추지 못하면 409
`no_capacity`와 그 까닭으로 옮기기를 거절해야 한다(SHALL).

#### Scenario: 디스크 풀을 쓸 수 없다

- **GIVEN** VM의 디스크가 공유 풀 `nas`에 있고 `node2`에서 `nas`가 준비되지 않았다
- **WHEN** `node2`로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지는 `node "node2" cannot use the storage pools of the VM's disks`다

#### Scenario: 네트워크가 없다

- **GIVEN** VM의 NIC이 쓰는 브리지가 `node2`에 없거나, SDN 네트워크인데 `node2`가 준비된 SDN 노드가 아니다
- **WHEN** `node2`로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지가 빠진 것을 알려 준다

#### Scenario: 보안 그룹, TPM, 암호화 키

- **GIVEN** `node2`에 VM의 보안 그룹에 쓸 `nftables`가 없거나, TPM에 쓸 `swtpm`이 없거나, VM이나 그 디스크 볼륨의 암호화에 쓴 키 암호화 키(KEK)가 없다
- **WHEN** `node2`로 옮긴다
- **THEN** 409 `no_capacity`이고 `force`를 주어도 같다

### Requirement: hard 배치 규칙은 force로만 넘는다

API는 대상이 hard 배치 규칙을 어기면 409 `placement_rule`로 거절하고, `force`가 참이면 규칙만 넘긴 채 나머지 검사를 그대로 해야 한다(SHALL).

#### Scenario: 규칙을 어긴다

- **GIVEN** hard 규칙 `spread`가 `node2`에 `web`을 두지 못하게 한다
- **WHEN** `{"node": "node2"}`로 부른다
- **THEN** 409 `placement_rule`이고 `details.rules`는 `["spread"]`다

#### Scenario: 관리자가 규칙을 넘긴다

- **WHEN** 관리자가 같은 요청에 `"force": true`를 더한다
- **THEN** 202이고 감사 기록의 설명은 `force rules=spread`다

#### Scenario: 규칙을 넘기는 미리 보기

- **WHEN** 관리자가 `{"node": "node2", "force": true}`로 미리 보기를 부른다
- **THEN** 200이고 `warnings`에 `code`가 `placement_rules_overridden`, `params.rules`가 `spread`인 항목이 있다

#### Scenario: 함께 두는 VM이 남는다

- **GIVEN** hard 함께 두기 규칙의 다른 VM이 원본 노드에서 돈다
- **WHEN** 한 VM만 옮긴다
- **THEN** 409 `placement_rule`이다

### Requirement: 호스트 CPU VM은 플래그가 모자란 대상을 경고한다

API는 CPU 모델이 `host`나 `max`인 VM을 원본의 CPU 플래그 가운데 일부가 없는 대상으로 옮기면, 막지 않고 미리 보기의 경고와 감사 기록에 빠진 플래그를
남겨야 한다(SHALL).

#### Scenario: 미리 보기의 경고

- **GIVEN** `host` VM `db`가 돌고 `n4`에는 원본의 `avx512vbmi`가 없다
- **WHEN** `{"node": "n4"}`로 미리 보기를 부른다
- **THEN** 200이고 `warnings`의 항목은 `code`가 `cpu_differs`, `params.flags`가 `avx512vbmi`다

#### Scenario: 감사에 남는 경고

- **WHEN** 같은 옮기기를 실제로 부른다
- **THEN** 202이고 감사 기록의 설명은 `cpu-warning: target node "n4" lacks avx512vbmi that the guest may be using`이다

### Requirement: 옮기는 동안 VM의 다른 동작을 받지 않는다

API는 `vm-migrate` Task가 끝나지 않았거나 상태가 `migrating`인 VM의 전원 동작(강제 정지 포함)·편집·지우기·스냅샷·VM 복제·백업·내보내기·템플릿으로
바꾸기·디스크 크기 바꾸기·핫플러그와 또 다른 옮기기를 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 옮기는 중에 끄기

- **GIVEN** `web`을 옮기는 Task가 돌고 있다
- **WHEN** `POST /vms/web/actions/stop`이나 `POST /vms/web/actions/stop?mode=force`를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 옮기는 중에 고치거나 지우기

- **GIVEN** `web`의 상태가 `migrating`이다
- **WHEN** 메모리를 바꾸거나, 지우거나, 스냅샷을 찍거나, 디스크 크기를 늘리려 한다
- **THEN** 모두 409 `vm_busy`다

#### Scenario: 옮기는 중에 또 옮기기

- **WHEN** 같은 VM에 `POST /vms/web/migrate`를 다시 부른다
- **THEN** 409 `vm_busy`이고 두 번째 Task는 생기지 않는다

#### Scenario: 옮기는 중에 풀을 로컬로 바꾸기

- **GIVEN** `web`의 디스크가 공유 풀 `nas`에 있고 `web`을 옮기는 Task가 돌고 있다
- **WHEN** `nas`를 노드 로컬 풀로 바꾼다
- **THEN** 409 `pool_in_use`다

### Requirement: 원본 노드는 옮기기 직전에 VM을 다시 본다

원본 노드는 VM이 아직 이 노드에서 도는지 다시 본 뒤에만 상태를 `migrating`으로 바꾸고 대상과 Task를 `status.migration`에 적으며, 적은 다음 끝나지 않은
다른 작업이 있으면 메모리를 보내지 않고 되돌려야 한다(SHALL).

#### Scenario: 그사이 VM이 꺼졌다

- **GIVEN** 요청을 받은 뒤 Task가 시작되기 전에 VM이 꺼졌다
- **WHEN** 원본 노드가 Task를 실행한다
- **THEN** Task는 `vm_not_running`으로 실패하고 VM의 상태는 `migrating`이 되지 않는다

#### Scenario: 요청과 함께 다른 작업이 들어왔다

- **GIVEN** 상태를 바꾼 직후 끝나지 않은 스냅샷 Task가 이 VM에 있다
- **WHEN** 원본 노드가 이어서 확인한다
- **THEN** Task는 `target_busy`로 실패하고 VM은 원본에서 `running`으로 돌아온다

### Requirement: 같거나 더 새 QEMU로만 옮긴다

API와 받는 노드는 VM이 도는 QEMU보다 옛 판인 노드로 옮기지 않아야 하고, 더 새 판인 노드로는 모든 노드가 기능 `migrate-machine-pin`을 알리고 원본이 도는
머신 꼴의 이름을 보낼 때만 옮겨야 하며, `a.b.c`가 같고 판 문자열만 다르면 배포판 릴리스 번호로 새것과 옛것을 가려야 한다(SHALL).

#### Scenario: 더 새 QEMU

- **GIVEN** VM이 QEMU 9.2.3으로 돌고 모든 노드가 `migrate-machine-pin`을 알린다
- **WHEN** QEMU 10.0.0인 노드로 옮긴다
- **THEN** 받는 노드는 원본이 보낸 머신 꼴 이름으로 QEMU를 켜고 옮기기를 받는다

#### Scenario: 더 옛 QEMU

- **GIVEN** 같은 VM이다
- **WHEN** QEMU 9.2.0인 노드로 옮긴다
- **THEN** 409 `no_capacity`이고 메시지는 대상의 QEMU가 `older than the source's 9.2.3`이라고 알려 준다

#### Scenario: 배포판 릴리스만 다르다

- **GIVEN** VM이 `9.2.0 (qemu-9.2.0-5.el10)`으로 돌고 모든 노드가 `migrate-machine-pin`을 알린다
- **WHEN** `9.2.0 (qemu-9.2.0-3.el10)`인 노드로 옮긴다
- **THEN** 더 옛 판이라 거절하고, 두 문자열 가운데 하나라도 릴리스 번호를 읽지 못하면 문자열이 같은 노드로만 옮긴다

#### Scenario: 업그레이드 중인 클러스터

- **GIVEN** `migrate-machine-pin`을 알리지 않는 노드가 하나 있다
- **WHEN** 판이 다른 노드로 옮긴다
- **THEN** 대상이 더 새 판이어도 받지 않고, 판이 같은 노드로는 옮긴다

#### Scenario: 요청 때 판을 몰랐다

- **GIVEN** VM의 하드웨어 기록에 QEMU 판이 없다
- **WHEN** 더 옛 QEMU인 노드로 옮긴다
- **THEN** 요청은 이 까닭으로 막히지 않고, 받는 노드가 거절해 Task가 실패하며 VM은 원본에서 계속 돈다

### Requirement: 받는 노드는 이 Task로 오는 VM만 받는다

받는 노드는 그 VM이 요청한 Task로 이 노드에 옮겨 오는 중이라고 클러스터 기록에 적혀 있을 때만 QEMU를 켜고, 앞선 Task가 남긴 받는 QEMU는 끈 뒤 받아야
한다(SHALL).

#### Scenario: 기록이 늦게 도착한다

- **GIVEN** 받는 노드의 기록에 아직 `migrating`이 보이지 않는다
- **WHEN** 받을 준비 요청이 온다
- **THEN** 10초까지 기다려 기록이 오면 받고, 오지 않으면 거절한다

#### Scenario: 앞선 Task의 QEMU가 남아 있다

- **GIVEN** 같은 VM을 앞선 Task로 받던 QEMU가 남아 있다
- **WHEN** 새 Task의 받을 준비 요청이 온다
- **THEN** 남은 QEMU를 끄고 새로 켠다

#### Scenario: 보안 그룹을 쓰는데 방화벽이 없다

- **GIVEN** VM의 NIC에 보안 그룹이 있고 받는 노드에 `nftables` 방화벽이 없다
- **WHEN** 받을 준비 요청이 온다
- **THEN** 받는 노드는 QEMU를 켜지 않고 거절한다

### Requirement: 대상 QEMU는 원본의 도는 하드웨어로 켠다

받는 노드는 원본의 도는 하드웨어 기록과 같은 장치로 멈춘 QEMU를 켜고, 전용 CPU와 hugepages는 게스트가 보는 모양을 바꾸지 않은 채 자기 노드에서 다시
골라야 한다(SHALL).

#### Scenario: 실행 중에 디스크를 더한 VM

- **GIVEN** 실행 중에 디스크 `data`를 붙인 VM이다
- **WHEN** 다른 노드로 옮긴다
- **THEN** 옮긴 뒤 `status.hardware`의 장치 배치는 옮기기 전과 같고 붙인 디스크는 같은 포트에 있다

#### Scenario: 전용 CPU VM

- **GIVEN** 전용 CPU 2개를 쓰는 VM이다
- **WHEN** 다른 노드가 받는다
- **THEN** 받는 노드의 빈 물리 CPU로 배치를 새로 고르고, 게스트의 vCPU와 NUMA 모양은 그대로다

#### Scenario: 받을 때는 전용 CPU 자리가 없다

- **GIVEN** 요청의 검사는 통과했지만 그사이 다른 VM이 받는 노드의 빈 물리 CPU를 썼다
- **WHEN** 받을 준비 요청이 온다
- **THEN** 받는 노드는 QEMU를 켜지 않고 `cannot place the VM on this node`로 시작하는 까닭으로 거절한다

### Requirement: 메모리는 노드 인증서의 TLS로 정한 포트에 보낸다

노드는 받는 QEMU를 `[migration] ports` 범위(기본 `60000-60099`)의 첫 빈 포트에서 듣게 하고, 원본과 대상 QEMU가 노드 인증서로 서로를 확인하는 TLS로만
메모리를 보내야 한다(SHALL).

#### Scenario: 빈 포트

- **GIVEN** 범위의 첫 포트를 다른 프로그램이 쓰고 있다
- **WHEN** 받을 준비를 한다
- **THEN** 그다음 빈 포트에서 듣는다

#### Scenario: 포트가 모두 찼다

- **WHEN** 범위의 모든 포트를 쓰고 있다
- **THEN** Task는 `migration_no_port`와 `no free migration port in 60000-60099`로 실패하고 VM은 원본에서 계속 돈다

#### Scenario: 대상 인증서의 이름이 다르다

- **WHEN** 대상 QEMU가 내민 인증서에 접속한 주소가 없다
- **THEN** 메모리를 보내지 않고 실패하며 원본 QEMU는 `running`이다

#### Scenario: QEMU에 TLS가 없다

- **WHEN** 원본의 QEMU가 TLS를 모르고 빌드되었다
- **THEN** Task는 `migration_tls_missing`으로 실패하고, 대상의 QEMU가 그러면 `migration_target_tls_missing`이다

#### Scenario: 인증서와 키 파일

- **WHEN** 노드가 시작한다
- **THEN** 상태 디렉터리의 `migration-tls`를 0700으로, 그 안의 키를 0600으로 쓴다

### Requirement: 제한 시간 안에 끝나지 않으면 취소한다

원본 노드는 메모리를 보내는 동안 게스트를 점점 늦추는 자동 수렴을 켜고, `[migration] timeout`(기본 30분) 안에 끝나지 않으면 보내기를 취소하고 Task를
실패로 끝내야 한다(SHALL).

#### Scenario: 시간을 넘겼다

- **GIVEN** 게스트가 메모리를 보내는 속도보다 빨리 바꾼다
- **WHEN** 30분이 지난다
- **THEN** QEMU에 취소를 보내고 `cancelled`가 든 오류로 실패하며 VM은 원본에서 계속 돈다

#### Scenario: 취소하는 사이에 끝났다

- **WHEN** 취소를 보내는 사이에 보내기가 끝났다
- **THEN** 성공으로 보고 확정으로 넘어간다

### Requirement: VM 노드를 바꾸는 한 번의 쓰기가 확정이다

원본 노드는 대상이 메모리를 다 받은 것을 확인한 뒤, VM이 아직 이 노드의 것이고 이 Task의 표시가 그대로이며 VM을 켜 두라는 설정이 남아 있을 때만
`spec.node`를 대상으로 바꿔 확정해야 한다(SHALL).

#### Scenario: 확정

- **WHEN** 대상이 메모리를 다 받았다고 답한다
- **THEN** `spec.node`가 대상 노드의 id로 바뀌고 Task는 성공한다

#### Scenario: 옮기는 동안 정지가 적용됐다

- **GIVEN** 보내는 동안 VM의 `power`가 꺼짐으로 바뀌었다
- **WHEN** 원본 노드가 확정하려 한다
- **THEN** Task는 `migration_vm_stopped`로 실패하고 `spec.node`는 원본이다

#### Scenario: 쓰기의 결과를 모른다

- **WHEN** 과반을 잃어 확정 쓰기가 되었는지 알 수 없다
- **THEN** 60초 동안 기록을 다시 읽고 다시 쓴 뒤, 그래도 모르면 되돌리기로 넘어가 이미 확정됐는지 먼저 본다

#### Scenario: 되돌리는 쓰기의 결과도 모른다

- **GIVEN** 메모리를 다 보낸 뒤 과반을 잃어 확정도 되돌리기도 기록할 수 없다
- **WHEN** 과반이 돌아오지 않는다
- **THEN** 돌아올 때까지 다시 시도하고, 그동안 VM은 두 노드에서 모두 멈춰 있다

#### Scenario: 그사이 다른 칸이 바뀌었다

- **WHEN** 확정 쓰기가 VM 기록의 판이 달라 거절됐다
- **THEN** 다시 읽어 위 조건이 그대로면 새 판으로 확정한다

### Requirement: 확정된 뒤에만 대상에서 이어 돌고 원본을 끈다

대상 노드는 `spec.node`가 자기로 바뀐 뒤에만 받은 QEMU를 이어서 실행하고, 원본 노드는 확정되면 멈춘 원본 QEMU와 이 노드 쪽 디스크를 꺼야 한다(SHALL).

#### Scenario: 확정 전

- **GIVEN** 대상이 메모리를 다 받았지만 `spec.node`는 아직 원본이다
- **WHEN** 대상 노드의 reconciler가 VM을 본다
- **THEN** 받은 QEMU는 멈춘 채로 있다

#### Scenario: 확정 뒤

- **WHEN** `spec.node`가 대상으로 바뀐다
- **THEN** 대상은 새로 켜지 않고 받은 QEMU를 이어서 실행하며 `status.started_at`은 그대로다
- **AND** 원본의 `postmigrate` QEMU는 꺼지고 원본 쪽 디스크도 꺼진다

#### Scenario: 확정된 HA VM

- **GIVEN** HA를 켠 VM이 대상으로 확정됐지만 대상 노드가 HA 리스를 쥐지 못했다
- **WHEN** 대상 노드의 reconciler가 VM을 본다
- **THEN** 받은 QEMU는 멈춘 채이고 상태는 `starting`, 까닭은 `status.last_error`에 있으며, 리스를 쥐면 이어서 실행한다

#### Scenario: 확정 직후 원본 노드가 멈췄다

- **GIVEN** 확정한 뒤 상태를 고치기 전에 원본의 `orbivisord`가 죽었다
- **WHEN** 대상 노드가 VM을 맡는다
- **THEN** 대상이 표시를 지우고 `running`으로 고쳐 VM은 대상에서 돈다
- **AND** 원본 노드가 다시 시작하면 남은 원본 QEMU를 끄고, Task는 `interrupted`로 시작하는 오류로 실패한 채 남는다

### Requirement: 확정하면 VM의 기록을 대상의 것으로 고친다

원본 노드는 확정한 뒤 VM의 상태를 `running`, `status.node`를 대상으로 바꾸고, 도는 하드웨어 기록의 호스트 배치와 QEMU 판, UEFI VM의 펌웨어 노드도 대상의
것으로 고쳐야 한다(SHALL).

#### Scenario: UEFI VM

- **GIVEN** `status.firmware_node`가 원본인 UEFI VM이다
- **WHEN** 옮기기가 끝난다
- **THEN** `status.firmware_node`는 대상이고, QEMU가 넘긴 UEFI 변수가 대상 노드의 변수 파일에 있다

#### Scenario: vTPM VM

- **WHEN** vTPM이 있는 VM을 옮긴다
- **THEN** 대상 노드의 TPM 상태 파일은 원본과 같고, 원본의 `swtpm`은 원본 QEMU와 함께 끝난다

#### Scenario: 더 새 QEMU로 옮긴 뒤

- **GIVEN** 확정한 뒤 원본 노드가 VM의 상태를 직접 고쳤다
- **WHEN** QEMU 9.2.3에서 10.0.0인 노드로 옮긴다
- **THEN** `status.hardware.qemu_version`은 `10.0.0`이고, 그 뒤에는 9.2.3인 노드로 옮길 수 없다

### Requirement: 확정 전에 실패하면 원본이 계속 돈다

원본 노드는 확정하기 전에 실패하면 옮기는 표시를 먼저 지워 확정을 막은 뒤, 보내기를 취소하고 대상의 QEMU를 버리게 하고 멈춘 원본을 이어서 실행해야
한다(SHALL).

#### Scenario: 같은 클러스터에서 USB 연결 인계

- **WHEN** 대상 준비 후 이동이 취소되어 원본으로 되돌리는 데 성공한다
- **THEN** 대상에 전달한 슬롯의 인계 준비를 해제한다. 정상 전환에서는 USB 훅으로 연결을 넘긴 뒤 이동 처리를 끝낸다

#### Scenario: 보내기가 실패한다

- **WHEN** 메모리를 보내다 연결이 끊긴다
- **THEN** VM은 원본에서 `running`이고 `status.migration`은 없으며 대상의 QEMU는 꺼지고 Task의 오류에 QEMU가 알린 까닭이 있다

#### Scenario: 대상이 받을 준비를 하지 못한다

- **WHEN** 대상이 듣는 주소를 열지 못하거나, 그 밖의 까닭으로 받을 준비를 거절한다
- **THEN** Task의 `status.failure.code`는 각각 `migration_listen_failed`, `migration_target_refused`이고 VM은 원본에서 계속 돈다
- **AND** 공유 스토리지의 잠금을 대상과 함께 쓰게 바꾸지 못했으면 `migration_storage_not_shared`다

#### Scenario: 다 보낸 뒤 대상이 실패한다

- **GIVEN** 원본 QEMU가 다 보내고 `postmigrate`로 멈춰 있다
- **WHEN** 대상이 받기를 끝내지 못한다
- **THEN** 원본 QEMU를 이어서 실행한다

#### Scenario: HA VM

- **GIVEN** HA를 켠 VM이고 다 보낸 뒤 대상이 실패했다
- **WHEN** 원본 노드가 되돌린다
- **THEN** 원본 노드가 HA 리스를 쥐고 있을 때만 이어서 실행하고, 쥐지 못했으면 원본 QEMU를 끈다

#### Scenario: 원본을 이어서 실행하지 못한다

- **GIVEN** 되돌리는 중에 멈춘 원본 QEMU가 이어서 실행하라는 명령에 실패했다
- **WHEN** Task가 끝난다
- **THEN** Task의 오류 끝에 `; the source VM could not be resumed: `와 까닭이 붙고, 그 뒤 원본 노드의 reconciler가 이어서 실행한다

#### Scenario: 옮기는 중에 원본 QEMU가 죽었다

- **WHEN** 옮기기 Task가 도는 동안 원본 QEMU가 비정상으로 끝난다
- **THEN** 옮기기가 끝난 뒤 원본 노드가 VM의 재시작 정책대로 다룬다

### Requirement: 중간에 끊긴 옮기기는 기록이 가리키는 쪽만 남긴다

노드는 다시 시작했을 때 자기 VM에 남은 보내기를 취소한 뒤 옮기는 표시를 지우고 원본을 이어서 실행하며, 시작할 때와 30분마다 다른 노드로 확정됐거나 지워진
VM의 멈춘 원본 QEMU와 주인 없는 받는 QEMU를 꺼야 한다(SHALL).

#### Scenario: 확정 전에 원본 노드가 다시 시작했다

- **GIVEN** 메모리를 보내던 중 원본의 `orbivisord`가 다시 시작했다
- **WHEN** reconciler가 `status.migration`이 남은 VM을 본다
- **THEN** 보내던 마이그레이션을 취소한 뒤 표시를 지우고, 원본 QEMU가 `postmigrate`면 이어서 실행한다
- **AND** HA VM은 원본 노드가 HA 리스를 쥐고 있을 때만 이어서 실행한다

#### Scenario: 확정 뒤 원본 QEMU가 남았다

- **GIVEN** `spec.node`가 다른 노드인 VM의 QEMU가 이 노드에 `postmigrate`로 남아 있다
- **WHEN** 정리가 돈다
- **THEN** 그 QEMU를 끈다

#### Scenario: 낡은 원본이 이 노드의 VM이 됐다

- **GIVEN** 다른 노드로 확정된 VM이 그 노드에서 꺼진 뒤 이 노드로 다시 배정됐고, 옛 원본 QEMU가 `postmigrate`로 남아 있다
- **WHEN** 노드가 그 VM을 켠다
- **THEN** 옛 QEMU를 이어서 실행하지 않고 끈 뒤 새로 켠다

#### Scenario: 주인 없는 받는 QEMU

- **GIVEN** 받는 QEMU가 있지만 VM이 이 노드로 확정되지도, 그 Task로 이 노드에 오는 중도 아니다
- **WHEN** 정리가 돈다
- **THEN** 받는 QEMU를 끄고 켠 디스크를 끈다

### Requirement: CLI의 옮기기는 끝까지 기다린다

CLI는 `orbivisorctl vm migrate VM NODE`를 받으면 대상 노드의 CPU와 NUMA 경고를 stderr에 먼저 보이고 Task가 끝날 때까지 24시간까지 기다린 뒤 결과를 출력해야
한다(SHALL).

#### Scenario: 옮기기가 끝난다

- **WHEN** `orbivisorctl vm migrate web n2`를 돌리고 Task가 성공한다
- **THEN** stdout에 `vm web: migrated to n2`를 출력한다

#### Scenario: CPU 플래그가 모자란 노드

- **WHEN** `host` VM을 `avx512vbmi`가 없는 `n4`로 옮긴다
- **THEN** 요청을 보내기 전에 stderr에 `warning: target node "n4" lacks avx512vbmi that the guest may be using`을 출력한다

#### Scenario: 준 옵션만 보낸다

- **WHEN** `--pool`과 `--force` 없이 돌린다
- **THEN** 요청 본문에 `pool`과 `force`가 없다

#### Scenario: 진행 줄을 쓰지 못한다

- **WHEN** 기다리는 동안 stderr가 닫힌다
- **THEN** 옮기기를 계속 기다리고 끝나면 결과를 출력한다

### Requirement: 웹의 옮기기 대화상자는 받을 수 없는 대상으로 보내지 않는다

웹 화면은 온라인이고 유지보수 중이거나 위트니스가 아니며 VM의 머신과 아키텍처가 맞는 다른 노드만 고르게 하고, 처음에는 서버가 고르는 자동을 골라 두며, 미리 보기가 막히거나
고른 노드가 후보에서 빠졌으면 보내지 못하게 해야 한다(SHALL).

#### Scenario: 자동

- **GIVEN** 미리 보기가 `node-b`를 돌려준다
- **WHEN** VM 상세에서 옮기기 대화상자를 열고 그대로 보낸다
- **THEN** 대상 칸에 `node-b`를 함께 보이고 요청 본문은 `{}`다

#### Scenario: 자동으로 고를 노드가 없다

- **WHEN** 미리 보기가 409 `no_capacity`로 답한다
- **THEN** 까닭을 보이고 보내기 단추를 막으며, 노드를 직접 고르면 보낼 수 있다

#### Scenario: 배치 규칙 무시

- **WHEN** 관리자가 노드를 직접 고른다
- **THEN** "배치 규칙 무시"를 고를 수 있고 고르면 `force: true`를 보낸다. 운영자에게는 이 칸이 없고, 자동일 때는 관리자에게도 없다

#### Scenario: 고른 노드가 그사이 빠졌다

- **GIVEN** 미리 고른 노드가 오프라인이 됐다
- **WHEN** 대화상자를 연다
- **THEN** 다른 노드로 바꾸지 않고 알린 뒤 다시 고를 때까지 보내기를 막는다

#### Scenario: CPU나 NUMA가 맞지 않는 노드

- **GIVEN** `node-c`가 VM의 CPU를 돌릴 수 없거나 NUMA 모양을 받을 수 없다
- **WHEN** 노드를 직접 고르려 한다
- **THEN** `node-c`는 고를 수 없고, 그 확인을 읽는 동안에는 보내기 단추가 막혀 있다

#### Scenario: 지금 옮길 수 없는 VM의 메뉴

- **WHEN** VM이 옮기는 중이거나, 라이브 복원 중이거나, 템플릿이거나, 전원·스냅샷·VM 복제 Task가 끝나지 않았다
- **THEN** 옮기기 메뉴를 까닭과 함께 막는다. 라이브만 막히고 꺼서 옮길 수는 있으면 메뉴를 막지 않는다
- **AND** 노드를 읽을 수 없는 사용자의 행 메뉴에는 옮기기가 없다

### Requirement: 웹은 지도에서 끌거나 여러 VM을 골라 옮긴다

웹 화면은 홈과 큰 인프라 맵에서 켜진 VM을 끌거나 `m`으로 옮길 때 받을 수 있는 노드를 미리 보이고 해당 노드에 놓으면 대상을 고른 옮기기 대화상자를 열며, 노드 상세에서 고른 여러 VM은 옮길 수 있는 VM마다 요청을 하나씩 보내야 한다(SHALL).

#### Scenario: 홈 맵에서 다른 노드로 끈다

- **GIVEN** 화면 폭이 768px이고 `n1`의 실행 중인 VM `web`에 `vm.migrate`가 있으며 옮기기를 막는 작업이 없고 맵의 이동 판정과 안내 문구가 준비됐다
- **WHEN** 마우스나 펜의 주 단추로 타일을 눌러 4px보다 멀리 끈 뒤 받을 수 있는 `n2`에 놓는다
- **THEN** `n2`를 미리 선택한 `web`의 옮기기 대화상자가 열린다. 놓는 동작만으로 `POST /vms/{key}/migrate`를 보내지 않는다

#### Scenario: 손가락으로 길게 누른다

- **WHEN** 홈 맵에서 `web` 타일을 손가락으로 400ms 누른다
- **THEN** VM을 들지 않고 한 손가락의 세로 스크롤을 허용한다. 화면 폭이 767px 이하인 홈에서는 마우스와 펜으로도 VM을 끌 수 없다
- **AND** 큰 맵은 손가락으로 타일을 350ms 길게 눌러 끌 수 있다

#### Scenario: 키보드로 옮길 노드를 고른다

- **GIVEN** 큰 맵이나 화면 폭이 767px를 넘을 때의 홈 맵에서 옮길 수 있는 `web` 타일에 초점이 있다
- **WHEN** `m`을 누른 뒤 화살표로 노드를 골라 Enter를 누른다
- **THEN** 유지보수 중인 `n3`이면 막힌 이유를 알리고 창을 열지 않는다. 받을 수 있는 `n2`이면 끌어 놓을 때와 같은 대화상자를 연다
- **AND** 노드를 고르다가 Esc를 누르면 취소한다. VM에 `vm.migrate`가 없으면 `m`을 눌러도 옮길 수 없는 이유만 알린다

#### Scenario: 받을 수 없는 노드 위에 끈다

- **GIVEN** 끄는 VM의 hard 배치 규칙을 `n2`가 어긴다
- **WHEN** 운영자가 VM을 `n2` 위로 끈다
- **THEN** 놓을 수 없다고 규칙 이름과 함께 보인다. 관리자에게는 경고만 하고 놓을 수 있다

#### Scenario: 메모리가 적은 노드 위에 끈다

- **GIVEN** `n2`의 할당하지 않은 메모리가 1 GiB이고 VM은 2 GiB를 쓴다
- **WHEN** VM을 `n2` 위로 끈다
- **THEN** 놓을 수 있지만 남은 메모리와 필요한 메모리를 경고로 보인다

#### Scenario: 노드 상세에서 고른 VM

- **GIVEN** 노드 상세에서 켜진 VM `web`, `app`과 꺼진 VM `off`를 고르고 대상으로 `node-c`를 고른다
- **WHEN** 라이브로 보낸다
- **THEN** `web`과 `app`에 `{"node": <node-c의 id>}`로 요청을 하나씩 보내고, `off`는 꺼져 있다는 까닭과 함께 건너뛴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 옮기기 요청은 원본 노드에서 도는 Task를 만든다 | `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/vms.rs::MigrateRequest` `crates/orbivisor-api/src/vms.rs::start_migration_warned` | `crates/orbivisor-api/tests/migrate.rs::migrate_creates_a_task_on_the_source_node` | 시험 |
| 옮기기는 VM의 vm.migrate 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vms.rs::migrate_vm` | `crates/orbivisor-api/tests/migrate.rs::hard_rules_refuse_the_target_unless_an_admin_forces_it` `crates/orbivisor-api/tests/ai_proposals.rs::the_two_dry_runs_check_without_writing` `crates/orbivisor-api/tests/migrate.rs::migrate_creates_a_task_on_the_source_node` | 시험 |
| 미리 보기는 요청과 같은 검사를 돌리고 아무것도 바꾸지 않는다 | `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/vms.rs::VmMigratePreview` `crates/orbivisor-api/src/vms.rs::MIGRATION_CHECKS` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/ai_proposals.rs::the_two_dry_runs_check_without_writing` `crates/orbivisor-api/tests/migrate.rs::without_a_node_the_target_is_picked` `crates/orbivisor-api/tests/cpu_models.rs::a_weaker_node_lowers_the_auto_baseline_and_running_vms_avoid_it` | 시험 |
| 노드를 빼면 비우기와 같은 규칙으로 대상을 고른다 | `crates/orbivisor-api/src/vms.rs::pick_migration_target` `crates/orbivisor-api/src/tasks/drain.rs::target` | `crates/orbivisor-api/tests/migrate.rs::without_a_node_the_target_is_picked` | 시험 |
| 노드 이름을 볼 수 없는 사용자의 미리 보기는 이름을 비운다 | `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/vms.rs::pick_migration_target` `crates/orbivisor-api/src/cpu.rs::sees_node_names` | `crates/orbivisor-api/tests/migrate.rs::an_automatic_target_hides_node_names_from_folder_users` | 시험 |
| 실행 중인 VM만 지금과 다른 노드로 옮긴다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::check_not_template` | `crates/orbivisor-api/tests/migrate.rs::migrate_needs_a_running_vm` `crates/orbivisor-api/tests/migrate.rs::migrate_creates_a_task_on_the_source_node` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 라이브로 옮길 수 없는 VM은 거절한다 | `crates/orbivisor-api/src/scheduler.rs::cold_only` `crates/orbivisor-api/src/vms.rs::confidential_live_migration` `crates/orbivisor-types/src/cpu.rs::migration_blockers` `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/containers.rs::check_op` | `crates/orbivisor-api/tests/migrate.rs::gpu_vms_do_not_migrate_live` `crates/orbivisor-api/tests/confidential.rs::confidential_vm_is_never_migrated_live` `crates/orbivisor-api/tests/migrate.rs::migrate_checks_the_nodes` `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so` `crates/orbivisor-api/src/scheduler.rs::containers_are_moved_by_a_restart` | 시험 |
| 끝나지 않은 다른 작업이 있는 VM은 옮기지 않는다 | `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/vms.rs::check_no_resize_task` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/migrate.rs::migrate_task_makes_the_vm_busy` `crates/orbivisor-api/tests/migrate.rs::migrate_waits_for_snapshot_and_resize_tasks` `crates/orbivisor-api/tests/migrate.rs::a_disk_being_flattened_makes_the_vm_busy` `crates/orbivisor-api/tests/migrate.rs::a_vm_being_restarted_elsewhere_by_an_ha_check_is_busy` `crates/orbivisor-api/tests/hotplug.rs::migration_and_hotplug_exclude_each_other` | 시험 |
| 도는 장치가 기록과 다르면 옮기지 않는다 | `crates/orbivisor-types/src/hotplug.rs::devices_match` `crates/orbivisor-types/src/hotplug.rs::seed_matches` `crates/orbivisor-driver/src/qemu.rs::check_devices` `crates/orbivisor-api/src/tasks/migrate.rs::send` | `crates/orbivisor-api/tests/migrate.rs::cdroms_with_local_isos_do_not_migrate` `crates/orbivisor-api/tests/two_nodes.rs::devices_are_checked_before_the_target_starts` `crates/orbivisor-driver/src/qemu.rs::migrate_refuses_when_the_running_devices_differ_from_the_record` `crates/orbivisor-api/tests/cloud_init.rs::cloud_init_changed_while_running_is_pending` `crates/orbivisor-api/tests/hotplug.rs::a_vm_whose_devices_differ_from_its_spec_does_not_migrate` `crates/orbivisor-api/tests/hotplug.rs::a_disk_the_guest_keeps_is_removed_by_the_next_task` | 시험 |
| 대상은 VM을 켤 수 있는 상태의 노드다 | `crates/orbivisor-api/src/vms.rs::check_not_witness` `crates/orbivisor-api/src/vms.rs::check_ha_capable` `crates/orbivisor-api/src/vms.rs::check_node_arch` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/migrate.rs::migrate_checks_the_nodes` `crates/orbivisor-api/tests/migrate.rs::ha_vms_migrate_only_to_ha_capable_nodes` | 시험 |
| 대상은 도는 하드웨어와 켤 때의 CPU를 받을 수 있어야 한다 | `crates/orbivisor-types/src/hotplug.rs::can_receive` `crates/orbivisor-api/src/scheduler.rs::migration_fits` `crates/orbivisor-api/src/scheduler.rs::numa_receives` `crates/orbivisor-api/src/scheduler.rs::cpu_fits` | `crates/orbivisor-api/tests/hotplug.rs::a_vm_with_virtio_mem_does_not_move_to_a_node_without_it` `crates/orbivisor-api/tests/cpu_models.rs::a_weaker_node_lowers_the_auto_baseline_and_running_vms_avoid_it` `crates/orbivisor-api/src/scheduler.rs::migrations_fit_the_recorded_shape` `crates/orbivisor-api/src/scheduler.rs::named_cpu_models_need_a_node_whose_catalog_can_run_them` `crates/orbivisor-api/src/scheduler.rs::hidden_flags_unknown_to_an_old_qemu_neither_break_starts_nor_leak_on_migration` | 시험 |
| 대상에 VM의 메모리만큼 미할당 메모리가 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` `crates/orbivisor-api/src/scheduler.rs::free_memory_mib` | `crates/orbivisor-api/tests/migrate.rs::migrate_checks_the_nodes` | 시험 |
| 대상은 VM의 디스크·네트워크·펌웨어 조건을 갖춘 노드다 | `crates/orbivisor-api/src/scheduler.rs::migration_fits` `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/scheduler.rs::missing_kek` | `crates/orbivisor-api/tests/migrate.rs::migrate_checks_the_nodes` | 시험 |
| hard 배치 규칙은 force로만 넘는다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::RuleCheck` `crates/orbivisor-api/src/placement.rs::hard_violations` | `crates/orbivisor-api/tests/migrate.rs::hard_rules_refuse_the_target_unless_an_admin_forces_it` `crates/orbivisor-api/tests/migrate.rs::a_vm_with_a_running_affinity_partner_does_not_move_alone` | 시험 |
| 호스트 CPU VM은 플래그가 모자란 대상을 경고한다 | `crates/orbivisor-api/src/scheduler.rs::host_cpu_warning` `crates/orbivisor-api/src/scheduler.rs::host_cpu_lacks` `crates/orbivisor-api/src/vms.rs::migrate_vm` | `crates/orbivisor-api/tests/cpu_models.rs::a_weaker_node_lowers_the_auto_baseline_and_running_vms_avoid_it` `crates/orbivisor-api/src/scheduler.rs::host_vms_warn_when_the_target_lacks_flags_of_the_source` | 시험 |
| 옮기는 동안 VM의 다른 동작을 받지 않는다 | `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` `crates/orbivisor-api/src/resources.rs::check_pool_local` | `crates/orbivisor-api/tests/migrate.rs::migrate_task_makes_the_vm_busy` `crates/orbivisor-api/tests/migrate.rs::migrating_phase_makes_the_vm_busy` `crates/orbivisord/tests/migration.rs::migrates_a_running_vm_between_two_nodes` `crates/orbivisor-api/tests/hotplug.rs::migration_and_hotplug_exclude_each_other` | 시험 |
| 원본 노드는 옮기기 직전에 VM을 다시 본다 | `crates/orbivisor-api/src/tasks/migrate.rs::mark_migrating` `crates/orbivisor-api/src/tasks/migrate.rs::check_no_other_task` | `crates/orbivisor-api/tests/two_nodes.rs::task_started_alongside_stops_the_migration` | 시험 |
| 같거나 더 새 QEMU로만 옮긴다 | `crates/orbivisor-types/src/qemu_version.rs::may_receive` `crates/orbivisor-api/src/scheduler.rs::qemu_fits` `crates/orbivisor-api/src/incoming.rs::incoming` `crates/orbivisor-types/src/node.rs::MIGRATE_MACHINE_PIN` | `crates/orbivisor-api/src/scheduler.rs::scheduler_skips_older_qemu_nodes` `crates/orbivisor-api/tests/incoming.rs::incoming_accepts_newer_target_with_machine` `crates/orbivisor-api/tests/incoming.rs::incoming_rejects_older_target` `crates/orbivisor-api/tests/incoming.rs::old_source_without_machine_needs_same_version` `crates/orbivisor-api/tests/two_nodes.rs::different_qemu_versions_do_not_migrate` `crates/orbivisor-types/src/qemu_version.rs::qemu_version_compares_distro_release` | 시험 |
| 받는 노드는 이 Task로 오는 VM만 받는다 | `crates/orbivisor-api/src/incoming.rs::wait_migrating_here` `crates/orbivisor-api/src/incoming.rs::stop_earlier` `crates/orbivisor-api/src/incoming.rs::sync_firewall` | `crates/orbivisor-api/tests/incoming.rs::waits_for_the_migrating_status_to_arrive` `crates/orbivisor-api/tests/incoming.rs::refuses_a_vm_not_migrating_here_or_another_qemu` `crates/orbivisor-api/tests/incoming.rs::receiving_qemu_of_another_task_is_replaced` `crates/orbivisor-api/tests/incoming.rs::a_vm_with_security_groups_needs_the_firewall` | 시험 |
| 대상 QEMU는 원본의 도는 하드웨어로 켠다 | `crates/orbivisor-api/src/incoming.rs::receive` `crates/orbivisor-api/src/incoming.rs::place` | `crates/orbivisor-api/tests/two_nodes.rs::the_target_starts_with_the_running_hardware` `crates/orbivisor-api/tests/incoming.rs::a_dedicated_vm_is_placed_again_on_the_receiving_node` `crates/orbivisord/tests/migration.rs::a_vm_with_a_disk_added_while_running_migrates` | 시험 |
| 메모리는 노드 인증서의 TLS로 정한 포트에 보낸다 | `crates/orbivisor-driver/src/migration.rs::pick_port` `crates/orbivisor-driver/src/migration.rs::write_migration_tls` `crates/orbivisor-driver/src/qemu.rs::setup_migration` `crates/orbivisor-api/src/tasks/migrate.rs::target_failure` `crates/orbivisord/src/config.rs::MigrationSection` | `crates/orbivisor-driver/tests/qemu_migration.rs::migrates_a_running_vm_over_tls` `crates/orbivisor-driver/tests/qemu_migration.rs::failed_migration_keeps_the_source_running` `crates/orbivisor-driver/src/migration.rs::picks_first_port_that_is_free` `crates/orbivisor-driver/src/migration.rs::writes_tls_files_with_private_keys` `crates/orbivisor-api/src/tasks/migrate.rs::target_failures` `crates/orbivisord/tests/migration.rs::migrates_a_running_vm_between_two_nodes` `crates/orbivisor-driver/src/qemu.rs::migrate_sets_up_tls_and_waits_for_completion` | 시험 |
| 제한 시간 안에 끝나지 않으면 취소한다 | `crates/orbivisor-driver/src/qemu.rs::setup_migration` `crates/orbivisor-driver/src/qemu.rs::wait_or_cancel` `crates/orbivisord/src/config.rs::MigrationSection` | `crates/orbivisor-driver/src/qemu.rs::migration_is_cancelled_after_timeout` `crates/orbivisor-driver/src/qemu.rs::migrate_sets_up_tls_and_waits_for_completion` | 시험 |
| VM 노드를 바꾸는 한 번의 쓰기가 확정이다 | `crates/orbivisor-api/src/tasks/migrate.rs::commit` `crates/orbivisor-api/src/tasks/migrate.rs::COMMIT_TIMEOUT` | `crates/orbivisor-api/tests/two_nodes.rs::running_vm_migrates_to_the_other_node` `crates/orbivisor-api/tests/two_nodes.rs::vm_stopped_during_the_migration_is_not_committed` | 시험 |
| 확정된 뒤에만 대상에서 이어 돌고 원본을 끈다 | `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-driver/src/qemu.rs::finish_incoming` `crates/orbivisor-api/src/tasks/migrate.rs::stop_source` | `crates/orbivisor-reconciler/tests/migration.rs::received_vm_is_continued_after_the_commit` `crates/orbivisor-api/tests/two_nodes.rs::running_vm_migrates_to_the_other_node` `crates/orbivisor-api/tests/two_nodes.rs::source_stopping_after_the_commit_is_finished_by_both_nodes` `crates/orbivisor-reconciler/tests/ha.rs::received_ha_vm_is_continued_only_with_the_lease` | 시험 |
| 확정하면 VM의 기록을 대상의 것으로 고친다 | `crates/orbivisor-api/src/tasks/migrate.rs::finish` `crates/orbivisor-types/src/firmware.rs::move_firmware_node` | `crates/orbivisor-api/tests/two_nodes.rs::running_vm_migrates_to_the_other_node` `crates/orbivisord/tests/migration.rs::migrates_a_running_vm_between_two_nodes` `crates/orbivisor-driver/tests/qemu_migration.rs::a_tpm_vm_migrates_with_its_state` `crates/orbivisor-driver/tests/qemu_migration.rs::migrates_a_running_vm_over_tls` | 시험 |
| 확정 전에 실패하면 원본이 계속 돈다 | `crates/orbivisor-api/src/tasks/migrate.rs::migrate` `crates/orbivisor-api/src/usb_agent.rs::begin_move` `crates/orbivisor-api/src/tasks/migrate.rs::roll_back` `crates/orbivisor-api/src/incoming.rs::abort` `crates/orbivisor-api/src/tasks/migrate.rs::target_failure` | `crates/orbivisor-api/tests/two_nodes.rs::failed_send_keeps_the_vm_running_on_the_source` `crates/orbivisor-api/tests/two_nodes.rs::failed_receive_resumes_the_source` `crates/orbivisor-api/tests/two_nodes.rs::failed_receive_of_an_ha_vm_resumes_the_source_with_the_lease` `crates/orbivisor-api/tests/two_nodes.rs::failed_receive_of_an_ha_vm_without_the_lease_stops_the_source` `crates/orbivisor-reconciler/tests/migration.rs::source_left_paused_after_a_rollback_is_resumed` `crates/orbivisor-reconciler/tests/migration.rs::crash_while_held_follows_the_restart_policy` `crates/orbivisor-api/src/tasks/migrate.rs::target_failures` | 시험 |
| 중간에 끊긴 옮기기는 기록이 가리키는 쪽만 남긴다 | `crates/orbivisor-reconciler/src/worker.rs::clear_migration` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_every` `crates/orbivisor-api/src/tasks/migrate.rs::sweep` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_incoming` | `crates/orbivisor-reconciler/tests/migration.rs::migration_left_by_a_restart_is_rolled_back` `crates/orbivisor-reconciler/tests/migration.rs::active_migration_left_by_a_restart_is_cancelled` `crates/orbivisor-reconciler/tests/migration.rs::stale_source_of_a_committed_migration_is_restarted_fresh` `crates/orbivisor-api/tests/incoming.rs::sweep_stops_a_receiving_qemu_left_behind` `crates/orbivisor-api/tests/incoming.rs::sweep_stops_a_source_qemu_committed_elsewhere` `crates/orbivisor-api/tests/incoming.rs::sweep_stops_a_source_qemu_of_a_deleted_vm` | 시험 |
| CLI의 옮기기는 끝까지 기다린다 | `crates/orbivisorctl/src/cli.rs::vm_migrate` `crates/orbivisorctl/src/cpu.rs::migrate_warnings` `crates/orbivisorctl/src/numa.rs::migrate_reason` `crates/orbivisorctl/src/client.rs::MIGRATE_WAIT` | `crates/orbivisorctl/src/cli.rs::vm_migrate_sends_the_pool_and_shows_progress` `crates/orbivisorctl/src/cli.rs::vm_migrate_ignores_a_broken_stderr` `crates/orbivisorctl/src/cpu.rs::commands_print_tables` | 시험 |
| 웹의 옮기기 대화상자는 받을 수 없는 대상으로 보내지 않는다 | `web/src/vms/VmMigrateDialog.tsx::VmMigrateDialog` `web/src/vms/migrate.ts::migrationTargets` `web/src/vms/actions.ts::availability` `web/src/vms/actions.ts::moveAvailability` `web/src/vms/VmMenu.tsx` | `web/src/vms/VmMigrateDialog.test.tsx` `web/src/vms/actions.test.ts` | 시험 |
| 웹은 지도에서 끌거나 여러 VM을 골라 옮긴다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/sceneMove.ts::onMoveKey` `web/src/components/data-table/DataTable.tsx::useIsPhone` `web/src/dnd/core.ts::step` `web/src/clusterMap/drop.ts::dropCheck` `web/src/clusterMap/drop.ts::dragBlock` `web/src/clusterMap/useMapDrag.ts::useMapDrag` `web/src/vms/bulk.ts::bulkReason` `web/src/vms/VmBulkDialog.tsx::VmBulkDialog` | `web/src/clusterMap/drop.test.ts` `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/src/nodes/NodeDetailPage.test.tsx` `web/src/vms/bulk.test.ts` | 시험 |

## 확인 메모

- **계보**:
  - `935c6bdd`에서 홈 맵에도 큰 맵의 옮기기 판정을 연결했다. `docs/guide/web-ui.md`의 ‘인프라 지도’와 ‘끌어 옮기기’를 대조했다. `web/src/clusterMap/useMapDrag.ts::useMapDrag`가 대상 노드를 옮기기 대화상자에 넘기며, `vm.migrate`는 VM마다 확인한다.
  - 설계 `docs/superpowers/specs/2026-10-30-live-migration-design.md`와 계획 20이 공유 풀 위의 옮기기(Task, 확정, 되돌리기, 정리)를, 계획 21이 UEFI
    변수가 VM을 따라가는 것을 만들었다. 로컬 디스크 복사는 뒤의 `docs/superpowers/specs/2026-11-10-storage-migration-design.md`(계획 42)다.
  - 설계 `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md`(143-4)가 같은 QEMU 판만 받던 규칙을 머신 꼴을 보내고 더 새 판을 받는 것으로
    바꾸고 `migrate-machine-pin`을 더했다.
  - 설계 `docs/superpowers/specs/2026-12-23-plan148-node-bulk-migrate-design.md`(계획 148)가 노드 상세에서 고른 VM을 한꺼번에 옮기는 화면을 만들었다.
- **실기 확인**: 계획 20은 공유 LVM의 옮기기 시험이 한 호스트라 두 호스트의 잠금을 확인하지 못했다고 적었지만, 계획 91의 실험실 기록(2026-12-08)이 두 노드 사이에서
  스냅샷이 있는 공유 LVM VM을 옮겼다가 되돌린 것을 적었다. 그래서 `(실기 미확인)`을 붙인 요구사항이 없다.
  - 설계 176 §7에서 강한 격리는 기존 VM의 라이브 마이그레이션 검사를 따르도록 바뀌었다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` 라이브 마이그레이션(옮기는 동안, 로컬 디스크 복사의 진행률)과 설계 `2026-10-30-live-migration-design.md` 8절 — "취소는 없다" — Task가 시작하기
    전, 줄에서 기다리는 동안, 디스크를 복사하는 동안에는 `POST /tasks/{key}/cancel`로 취소할 수 있다(대장 `D-428`). 메모리를 보내는 단계부터 취소할 수 없다.
  - 같은 안내서의 요구 사항 — "두 노드의 QEMU 버전이 같고 CPU가 같아야 한다", "CPU는 확인하지 않으므로" — 더 새 QEMU로는 옮길 수 있고, 켤 때 정한 CPU를
    대상이 켤 수 있는지 보며, `host`·`max` VM은 빠진 플래그를 경고한다.
  - 같은 안내서의 거절 목록 — 오프라인·메모리 등만 적는다 — `ha_unsupported`, `placement_rule`, `vm_is_template`, `restart_required`, `vm_restoring`,
    `vm_exporting`, `overcommit_cpu`, `overcommit_memory`, `confidential_live_migration_unsupported`도 있다.
  - 같은 안내서의 로컬 디스크 복사 — "디스크마다 다른 풀은 고를 수 없다" — `pools`와 `--disk-pool`로 고른다(`local-disk-migration`, 대장 `D-429`).
  - `crates/orbivisor-peer/src/migration.rs`의 `qemu_version` 주석 — 대상 노드의 QEMU와 같아야 한다 — 받는 쪽은 같거나 더 새 판을 받는다.
  - `docs/guide/patching.md`의 QEMU 올리기와 설계 `2026-12-22-plan143-state-backup-patching-design.md`(143-4) — 판을 견줄 때 배포판 꼬리는 뗀다 —
    `a.b.c`가 같으면 배포판 릴리스 번호를 견주고, 읽지 못하면 같은 문자열만 받는다. `crates/orbivisor-types/src/qemu_version.rs::may_receive`
  - `docs/guide/vms.md` 라이브 마이그레이션 — 원본은 대상의 `address`로 접속한다 — 이동망 안의 링크, 없으면 받을 준비 요청이 닿은 링크의 주소로 보낸다.
- **시험이 없는 시나리오**:
  - 홈에서 마우스로 옮길 때 대상 노드가 선택된 창이 뜨고 손가락으로 길게 눌러도 끌기가 시작되지 않는 것은 모의 화면 시험이 확인한다. 펜, 767px 경계, 창을 열 때 옮기기 요청을 보내지 않는 점은 코드로 확인했다. 키보드와 차단 사유는 큰 맵에서 시험했고 실제 터치 기기와 홈의 키보드 동작은 미확인이다.
  - 옮기기 요청은 원본 노드에서 도는 Task를 만든다 — "모르는 칸"
  - 미리 보기는 요청과 같은 검사를 돌리고 아무것도 바꾸지 않는다 — "미리 보기를 모르는 노드가 있다"
  - 라이브로 옮길 수 없는 VM은 거절한다 — "invtsc를 켠 VM"(고르는 쪽의 까닭만 단위 시험이 본다)
  - 끝나지 않은 다른 작업이 있는 VM은 옮기지 않는다 — "내보내는 중", "라이브 복원 중", "다른 클러스터로 옮기는 중", 되돌리기·VM 복제·백업·전원 Task
  - 미리 보기는 요청과 같은 검사를 돌리고 아무것도 바꾸지 않는다 — 답의 `checks`와 `target_id`
  - 노드를 빼면 비우기와 같은 규칙으로 대상을 고른다 — 여유가 다른 두 노드 가운데 고르기(같은 함수 `drain::target`을 쓰는 것은 코드로 확인)
  - 실행 중인 VM만 지금과 다른 노드로 옮긴다 — "부르는 쪽이 본 원본 노드를 VM이 떠났다"
  - 라이브로 옮길 수 없는 VM은 거절한다 — "노드를 빼고 부른다"
  - 대상은 VM의 디스크·네트워크·펌웨어 조건을 갖춘 노드다 — "네트워크가 없다", "보안 그룹, TPM, 암호화 키"
  - hard 배치 규칙은 force로만 넘는다 — "규칙을 넘기는 미리 보기"
  - 옮기는 동안 VM의 다른 동작을 받지 않는다 — "옮기는 중에 풀을 로컬로 바꾸기", 백업·내보내기·템플릿으로 바꾸기
  - 같거나 더 새 QEMU로만 옮긴다 — 더 옛 QEMU인 대상의 409 코드
  - 대상은 도는 하드웨어와 켤 때의 CPU를 받을 수 있어야 한다 — "줄인 vCPU를 게스트가 놓지 않았다", 전용 CPU 자리 없음의 409 코드
  - 대상에 VM의 메모리만큼 미할당 메모리가 있어야 한다 — "hugepages VM", "메모리를 줄이는 중인 VM", 호스트 예약을 빼는 것
  - 원본 노드는 옮기기 직전에 VM을 다시 본다 — "그사이 VM이 꺼졌다"
  - 메모리는 노드 인증서의 TLS로 정한 포트에 보낸다 — "QEMU에 TLS가 없다"의 원본 쪽
  - 대상 QEMU는 원본의 도는 하드웨어로 켠다 — "받을 때는 전용 CPU 자리가 없다"
  - 제한 시간 안에 끝나지 않으면 취소한다 — "취소하는 사이에 끝났다"
  - VM 노드를 바꾸는 한 번의 쓰기가 확정이다 — "쓰기의 결과를 모른다", "되돌리는 쓰기의 결과도 모른다", "그사이 다른 칸이 바뀌었다"
  - 확정하면 VM의 기록을 대상의 것으로 고친다 — "더 새 QEMU로 옮긴 뒤"
  - CLI의 옮기기는 끝까지 기다린다 — "CPU 플래그가 모자란 노드"의 순서(경고 글은 시험이 본다)
  - 웹의 옮기기 대화상자 — "CPU나 NUMA가 맞지 않는 노드"
  - 일반 격리로 대상을 생략했을 때의 409는 코드로 확인했다. 강한 격리 시험은 꺼진 대상의 거절까지만 단언한다.
- **다루지 않는 것**:
  - 홈에서 클릭한 원소의 선택과 범례 — `infra-map`, 마우스 조작 안내와 보기 이동 — `infra-map-controls`
  - 노드 로컬 풀의 디스크를 복사하는 것, `pool`과 `pools`, 디스크 복사 중의 취소, 스냅샷이 있는 로컬 디스크의 거절, 기능 `storage-migration` —
    `local-disk-migration`. 복제본이 있는 노드로 옮길 때 바뀐 블록만 보내는 것 — `local-replication`
  - 동시에 도는 옮기기의 한도와 줄, 단계 `queued`, 속도와 남은 시간, 이동망과 보내는 주소, `GET /migrations` — `migration-admission`. Task를 취소하는 API와 권한 —
    `volume-move`
  - 꺼서 옮기기와 이동 정책 — `cold-move`, 다른 클러스터로 옮기기 — `fleet-move`, 받기 — `fleet-incoming`·`fleet-receive`
  - 옮기기를 부르는 쪽의 규칙 — 비우기는 `node-maintenance`, HA 검사는 `ha-checks`, 최적 배치는 `optimal-placement`, 전원 관리는 `dpm`, 플랩은 `ha-flap`
  - 오버커밋 한도의 `overcommit_cpu`·`overcommit_memory` — `overcommit`, 로컬 ISO의 `cdrom_local` — `install-media`, 게스트 도구를 설치하는 중의 거절 —
    `guest-tools`, CPU 모델의 해석 — `cpu-models`, 전용 CPU의 배치 규칙 — `numa-pinning`
  - 옮기는 동안 공유 LVM의 LV 잠금 — `shared-lvm`, 증분 백업의 비트맵 — `incremental-backups`, QEMU가 읽는 자격 증명 파일의 격리 — `qemu-isolation`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - `결함 의심`: 노드를 빼고 `pool`이나 `pools`를 주면 그 풀을 보지 않고 대상을 고른다. 고른 노드가 그 풀을 쓸 수 없으면 쓸 수 있는 다른 노드가 있어도 요청이
    409로 끝날 수 있다. `crates/orbivisor-api/src/vms.rs::pick_migration_target`. 코드로만 확인, 재현하지 않음.
  - `결함 의심`: 노드를 볼 수 없는 사용자에게 노드 이름이 보일 수 있다. CPU 경고의 글은 `node "`로 시작할 때만 이름을 지우는데 실제 글은 `target node "`로
    시작하고, 이어지는 검사의 거절 까닭은 미리 보기와 진짜 요청 모두 이름을 담는다. 주석과 안내서는 이름을 비운다고 한다.
    `crates/orbivisor-api/src/vms.rs::cpu_reason`, `crates/orbivisor-api/src/vms.rs::hide_node_reasons`, `crates/orbivisor-api/src/vms.rs::migrate_vm`,
    `crates/orbivisor-reconciler/src/cpu.rs::without_node_name`. 코드로만 확인, 재현하지 않음.
  - `결함 의심`: 확정한 뒤 `status.hardware.qemu_version`에 옛 판이 남을 수 있다. 이 값을 대상의 판으로 고치는 곳은 원본의 마무리뿐인데, 대상의 reconciler가 옮기는
    표시를 먼저 지우면 마무리는 고치지 않고 끝난다. 설계 143-4는 이 판으로 다음 대상을 거른다고 하므로, 그 뒤 옛 판과 지금 판 사이의 노드로 옮기는 요청을 받아들이고
    Task가 실패한다(VM은 계속 돈다). `crates/orbivisor-api/src/tasks/migrate.rs::finish`, `crates/orbivisor-reconciler/src/worker.rs::clear_migration`.
    코드로만 확인, 재현하지 않음.
  - 줄에서 오래 기다린 옮기기가 시작할 때 대상의 종료 중, 미할당 메모리, 배치 규칙을 다시 보지 않는다. 의도인지 문서에서 찾지 못했다.
    `crates/orbivisor-api/src/tasks/migrate.rs::migrate`. 코드로만 확인, 재현하지 않음.
  - CLI와 웹은 단계 `measuring`·`queued`·`migrating`에 아무것도 보이지 않아, 줄에서 기다리는 것이 시작한 화면에서 보이지 않는다. 의도인지 적은 곳을 찾지 못했다.
    `crates/orbivisorctl/src/cli.rs::migrate_progress`.
  - 웹의 옮기기 메뉴는 기밀 VM의 라이브는 막지만 GPU VM은 막지 않는다(대장 `Q-507`, `cold-move`와 함께). 서버가 거절하므로 옮겨지지는 않는다. 의도인지 적은 곳을 찾지 못했다.
    `web/src/vms/actions.ts::availability`.
  - 시작하는 순간에 붙은 취소를 듣지 않는 것은 `Q-490`이다.
  - 최적 배치가 옮기기가 거절할 VM을 추천하는 것은 `Q-397`이다.
