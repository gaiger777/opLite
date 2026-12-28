# numa-pinning

> 기준 main `834cb920` (2026-12-28) · 도메인 compute · 계보 계획 64, 177 · 안내서 `docs/guide/vms.md#numa전용-cpuhugepages`

## Purpose

VM의 vCPU를 호스트 CPU에 하나씩 고정하고(전용 CPU), 게스트 NUMA 노드를 호스트 NUMA 노드에 묶고, 게스트 메모리를 hugepages에서 잡는다.
스케줄러·클러스터 저장소·노드가 같은 셈으로 남은 자리를 확인해 전용 CPU와 hugepages를 두 VM에 겹쳐 주지 않고, VM마다 놓일 수 있는 노드를 보여 준다.

## Requirements

### Requirement: NUMA 칸은 모든 노드가 기능을 알 때만 받는다

API는 `cpu.policy`·`cpu.thread_policy`·`cpu.emulator`·`numa`·`hugepages` 가운데 하나라도 쓴 VM 스펙을 노드 하나라도 기능 `numa`를 알리지
않으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있는 클러스터

- **GIVEN** 노드 하나가 기능 `numa`를 알리지 않는다
- **WHEN** `cpu.policy`가 `dedicated`인 VM을 만든다
- **THEN** 409 `cluster_upgrading`이고 VM을 만들지 않는다
- **AND** 이 확인은 조합 검증보다 먼저 한다

### Requirement: 맞지 않는 조합은 거절한다

API는 CPU 정책·게스트 NUMA·hugepages의 조합이 서로 맞지 않으면 까닭을 담은 400 `invalid_numa`로 거절해야 한다(SHALL).

#### Scenario: 전용 CPU 없이 준 정책

- **WHEN** `cpu.policy`가 `shared`인 VM에 `cpu.thread_policy`나 `cpu.emulator`를 준다
- **THEN** 400 `invalid_numa`다

#### Scenario: 소켓을 나눌 수 없는 노드 수

- **WHEN** `cpu.sockets`가 1인 VM에 `numa.nodes`를 2로 준다
- **THEN** 400 `invalid_numa`이고 메시지에 `numa.nodes 2 must divide cpu.sockets 1: a guest NUMA node holds whole sockets`가 든다
- **AND** `numa.nodes`가 0이거나 8보다 커도 400 `invalid_numa`다

#### Scenario: 1G hugepages와 메모리 상한

- **WHEN** `hugepages`가 `1G`인 VM의 `max_memory_mib`를 `memory_mib`보다 크게 준다
- **THEN** 400 `invalid_numa`다

#### Scenario: 짝이 맞지 않는 require

- **WHEN** `cpu.thread_policy`가 `require`이고 소켓당 vCPU 자리가 3이다
- **THEN** 400 `invalid_numa`다

#### Scenario: 노드에 나눌 수 없는 메모리

- **GIVEN** 게스트 노드의 메모리 단위는 2 MiB이고 `hugepages`가 `1G`면 1024 MiB다
- **WHEN** 2소켓 VM에 `numa.nodes` 2와 `memory_mib` 1025를 준다
- **THEN** 400 `invalid_numa`이고 메시지는 `memory_mib 1025 cannot be split into 2 guest NUMA node(s) of whole 2 MiB units`다
- **AND** `auto`면 `memory_mib`가 단위의 배수가 아닐 때 거절한다

### Requirement: 노드 목록의 합은 VM의 크기와 같아야 한다

API는 `numa.nodes`를 목록으로 줄 때 노드마다 `cpus`가 소켓당 vCPU 자리의 양의 배수이고 그 합이 vCPU 상한과 같으며, 노드마다 `memory_mib`가
2 MiB(1G hugepages면 1024 MiB)의 양의 배수이고 그 합이 `memory_mib`와 같거나, `max_memory_mib`가 있는 VM이면 `memory_mib`보다 2 MiB의 배수만큼
작을 때만 받아야 한다(SHALL).

#### Scenario: 합이 다른 목록

- **GIVEN** 2소켓 × 4코어, 메모리 8192 MiB인 VM
- **WHEN** `numa.nodes`를 `[{cpus: 4, memory_mib: 4096}, {cpus: 4, memory_mib: 2048}]`으로 준다
- **THEN** 400 `invalid_numa`다
- **AND** 두 노드 모두 `memory_mib`가 4096이면 받는다

#### Scenario: 메모리를 늘린 핫플러그 VM

- **GIVEN** 목록의 합이 4096 MiB이고 `max_memory_mib`가 8192인 VM
- **WHEN** `memory_mib`를 6144로 늘린다
- **THEN** 목록을 그대로 두어도 받는다(목록은 켤 때 나눈 몫이다)
- **AND** 합이 `memory_mib`보다 크면 `max_memory_mib`가 있어도 400 `invalid_numa`다

#### Scenario: 늘린 뒤 다시 켠다

- **GIVEN** 목록이 2048 MiB씩 두 노드이고 `max_memory_mib`가 8192, `memory_mib`를 6144로 늘린 VM
- **WHEN** VM을 껐다 켠다
- **THEN** 늘어난 2048 MiB를 노드마다 1024씩 더해 두 노드 모두 3072 MiB로 켠다
- **AND** 2 MiB 단위로 고르게 나누고 남는 몫은 게스트 노드 0에 더한다

### Requirement: 전용 CPU와 hugepages에는 따로 권한이 든다

API는 전용 CPU나 hugepages를 쓰는 VM을 만들거나(복제·템플릿 배포·가져오기·백업 복원 포함), `cpu.policy`·`cpu.thread_policy`·`cpu.emulator`·
`hugepages`를 바꾼 결과가 여전히 전용 CPU나 hugepages를 쓰거나, 그런 VM을 다른 폴더로 옮길 때 `vm.dedicated` 권한이 없으면 `forbidden`으로 거절해야
한다(SHALL).

#### Scenario: operator의 만들기

- **GIVEN** `operator` 역할의 사용자(`vm.dedicated`가 들어 있지 않다)
- **WHEN** `cpu.policy`가 `dedicated`인 VM을 만든다
- **THEN** 403 `forbidden`(`dedicated CPUs and hugepages need the vm.dedicated privilege`)이다

#### Scenario: 다른 칸만 바꾸기

- **GIVEN** 관리자가 만든 전용 CPU VM
- **WHEN** `vm.dedicated`가 없는 사용자가 전용 CPU·hugepages 칸을 그대로 두고 다른 칸을 바꾼다
- **THEN** `vm.dedicated` 때문에 거절하지 않는다

#### Scenario: 전용 CPU와 hugepages 끄기

- **GIVEN** 관리자가 만든, hugepages를 쓰지 않는 전용 CPU VM
- **WHEN** `vm.dedicated`가 없는 사용자가 `cpu.policy`를 `shared`로 바꾼다
- **THEN** `vm.dedicated` 때문에 거절하지 않는다
- **AND** hugepages를 새로 켜면 403 `forbidden`이다

#### Scenario: 새 VM의 폴더에서 본다

- **GIVEN** 전용 CPU 템플릿과, 새 VM을 둘 폴더에서 `vm.dedicated`가 없는 사용자
- **WHEN** 배치 칸을 바꾸지 않고 그 템플릿을 배포한다
- **THEN** 원본에서 물려받은 값이어도 403 `forbidden`이다
- **AND** 이미지 카탈로그에서 전용 CPU나 hugepages를 쓰는 템플릿을 만들 때는 루트의 `vm.dedicated`를 본다

#### Scenario: 다른 폴더로 옮기기

- **GIVEN** 사용자가 옮길 폴더에서 `vm.dedicated`가 없다
- **WHEN** 전용 CPU VM과 공유 CPU VM을 `POST /folders/{id}/members` 한 번으로 그 폴더에 옮긴다
- **THEN** 200이고 전용 CPU VM의 항목은 `ok`가 거짓, `error.message`가 `dedicated CPUs and hugepages need the vm.dedicated privilege`이며 VM은 원래 폴더에 남는다
- **AND** 공유 CPU VM의 항목은 `ok`가 참이고 옮겨진다

### Requirement: 복제·배포·가져오기는 배치 칸을 골라 덮어쓴다

API는 VM 복제·템플릿 배포·가져오기와 이미지에서 템플릿 만들기 요청에 든 `cpu_policy`·`cpu_thread_policy`·`cpu_emulator`·`numa`·`hugepages`만 새 VM의
배치 칸에 쓰고, 주지 않은 칸은 원본의 값(가져오기와 이미지 템플릿은 기본값)으로 두어야 한다(SHALL).

#### Scenario: 원본의 값을 지운다

- **GIVEN** `cpu.policy` `dedicated`, `cpu.thread_policy` `isolate`, vNUMA와 hugepages를 쓰는 원본
- **WHEN** 복제 요청에 `cpu_policy` `shared`, `no_numa` 참, `no_hugepages` 참을 준다
- **THEN** 새 VM은 공유 CPU이고 `cpu.thread_policy`·`cpu.emulator`·`numa`·`hugepages`가 없다

#### Scenario: vNUMA는 통째로 바꾼다

- **GIVEN** `numa.nodes` 2, `numa.memory` `strict`인 원본
- **WHEN** 배포 요청의 `numa`에 `nodes` 1만 준다
- **THEN** 새 VM의 `numa.nodes`는 1이고 `numa.memory`는 없다

#### Scenario: 옛 노드가 있는 클러스터

- **GIVEN** 노드 하나가 기능 `numa`를 알리지 않는다
- **WHEN** 이 칸 가운데 하나라도 든 요청을 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: NUMA를 쓰지 않는 VM은 전과 같이 켠다

노드는 CPU 정책·NUMA·hugepages를 쓰지 않는 VM을 NUMA 인자 없는 QEMU 명령줄로 켜고, 노드에 예약 CPU나 전용 CPU 집합이 있을 때만 그 스레드를
공유 CPU 집합에 묶어야 한다(SHALL).

#### Scenario: 자원 설정이 없는 노드

- **GIVEN** 예약 CPU도 전용 CPU도 정하지 않은 노드
- **WHEN** 보통 VM을 켠다
- **THEN** 명령줄에 `-numa`가 없고 스레드를 고정하지 않으며 `status.hardware.numa`도 없다

#### Scenario: 전용 집합이 있는 노드

- **GIVEN** CPU 0-3 가운데 예약 0, 전용 2-3인 노드
- **WHEN** 보통 VM을 켠다
- **THEN** 모든 스레드가 CPU 1에서만 돈다
- **AND** 예약과 전용을 빼고 남는 CPU가 없으면 공유 집합은 온라인 CPU 전체다

### Requirement: 게스트 NUMA 노드는 소켓 단위로 나눈다

노드는 게스트 NUMA 노드를 앞 소켓부터 연속한 온전한 소켓으로 만들고, 노드 목록이 없으면 메모리를 고르게 나누며, `numa.nodes`가 `auto`면 소켓 수의
약수 가운데 호스트 NUMA 노드 수와 8을 넘지 않는 노드 수를 골라야 한다(SHALL).

#### Scenario: 한 호스트 노드에 드는 전용 VM

- **GIVEN** 호스트 NUMA 노드가 2개이고 노드마다 전용 CPU가 넉넉하다
- **WHEN** `auto`인 2소켓 전용 VM을 켠다
- **THEN** 게스트 NUMA 노드는 1개다(놓이는 가장 작은 노드 수)
- **AND** 한 호스트 노드에 들지 않으면 2개로 나눈다

#### Scenario: 묶지 않는 VM의 auto

- **WHEN** 공유 CPU VM에 `numa.memory` 없이 `numa.nodes`를 `auto`로 준다
- **THEN** 게스트 노드 하나의 vCPU 자리(핫플러그 상한까지)와 메모리가 모든 호스트 노드의 CPU 수와 hugepages 풀 밖 메모리에 저마다 드는 가장 작은 노드
  수를 고른다
- **AND** 그런 노드 수가 없으면 고를 수 있는 가장 큰 노드 수를 고른다

#### Scenario: 토폴로지가 없는 노드

- **GIVEN** 토폴로지를 알리지 않은 노드
- **WHEN** 공유 CPU VM에 `numa.memory` 없이 `numa.nodes`를 `auto`로 주고 켠다
- **THEN** 게스트 NUMA 노드 1개로 켠다
- **AND** 전용 CPU·hugepages·`numa.memory`를 쓰는 VM은 이 노드에서 켜지 못한다

#### Scenario: 나누어떨어지지 않는 메모리

- **WHEN** `numa.nodes` 2, `memory_mib` 1026인 2소켓 VM을 켠다
- **THEN** 게스트 노드는 512 MiB와 514 MiB다(2 MiB 단위로 내려 나누고 남는 몫은 마지막 게스트 노드에 더한다)

### Requirement: 묶는 VM은 게스트 노드마다 다른 호스트 노드에 놓는다

노드는 전용 CPU를 쓰거나 hugepages를 쓰거나 `numa.memory`를 준 VM의 게스트 NUMA 노드마다 서로 다른 호스트 NUMA 노드 하나를 골라 vCPU와
메모리를 그 노드에 묶어야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** `numa` 없이 `cpu.policy`가 `dedicated`인 VM을 켠다
- **THEN** `numa.nodes`는 `auto`, 메모리 묶기는 `strict`로 켠다

#### Scenario: 묶은 공유 VM

- **GIVEN** `cpu.policy`가 `shared`이고 `numa.memory`가 `strict`인 VM
- **WHEN** VM을 켠다
- **THEN** 게스트 노드마다 vCPU 스레드는 고른 호스트 노드의 공유 CPU에서 돌고 전용 CPU는 잡지 않는다

#### Scenario: 호스트 노드가 모자란다

- **GIVEN** 호스트 NUMA 노드가 1개인 노드
- **WHEN** `numa.nodes`가 2인 전용 VM을 놓는다
- **THEN** `has 1 host NUMA node(s); the VM needs 2`로 놓지 못한다

### Requirement: 가깝고 꽉 차는 호스트 노드부터 고른다

노드는 놓을 수 있는 호스트 NUMA 노드의 조합 가운데 가장 먼 두 노드의 거리가 가장 짧은 것을 고르고, 같으면 놓은 뒤 전용 CPU, hugepages,
묶을 수 있는 보통 메모리의 순서로 덜 남는 쪽을, 그것도 같으면 번호가 낮은 쪽을 골라야 한다(SHALL).

#### Scenario: 거리가 먼저

- **GIVEN** 게스트 노드 2개를 놓을 호스트 노드 조합이 거리 12인 것과 21인 것이 있다
- **WHEN** VM을 놓는다
- **THEN** 거리 12인 조합을 고른다

#### Scenario: 작은 VM을 모아 둔다

- **GIVEN** 호스트 노드 0과 1에 같은 크기의 hugepages 풀이 있고 작은 hugepages VM이 노드 0에 있다
- **WHEN** 작은 hugepages VM을 하나 더 놓는다
- **THEN** 노드 0에 놓아, 호스트 노드 하나를 다 쓰는 VM이 노드 1에 들어갈 자리를 남긴다

### Requirement: 스레드 정책대로 전용 CPU를 고른다

노드는 전용 VM의 vCPU 자리마다 전용 집합의 빈 호스트 CPU 하나를 주되, `prefer`는 SMT 형제를 먼저 채우고, `isolate`는 온전히 빈 코어만 써서
형제를 비워 두고, `require`는 형제 짝으로만 주어야 한다(SHALL).

#### Scenario: 정책마다의 CPU

- **GIVEN** 코어 2와 3의 형제가 18과 19이고 전용 집합이 2-15,18-31인 노드
- **WHEN** 4 vCPU 전용 VM을 켠다
- **THEN** `prefer`(기본)는 CPU 2, 18, 3, 19를 쓴다
- **AND** `isolate`는 CPU 2, 3, 4, 5를 쓰고 형제 18-21을 다른 VM에 주지 않는다

#### Scenario: SMT가 없는 노드의 require

- **WHEN** 코어당 스레드가 1개인 노드에 `require` VM을 놓는다
- **THEN** `has no SMT sibling threads for cpu.thread_policy require`로 놓지 못한다

#### Scenario: L3를 나누지 않는다

- **GIVEN** 호스트 노드 하나에 L3 묶음이 여럿이고 그 하나에 VM이 다 든다
- **WHEN** VM을 놓는다
- **THEN** 한 L3 묶음의 CPU만 쓴다

### Requirement: 핫플러그 상한과 에뮬레이터 몫까지 잡는다

노드는 전용 VM을 켤 때 `cpu.max_vcpus`까지의 자리에 호스트 CPU를 미리 잡고, `cpu.emulator`가 `isolate`면 게스트 노드 0의 호스트 노드에서
CPU 하나를 QEMU의 나머지 스레드용으로 더 잡아야 한다(SHALL).

#### Scenario: 실행 중 붙인 vCPU

- **GIVEN** `cores` 1, `max_vcpus` 2인 전용 VM이 돌고 `status.hardware.host_placement.vcpus`에 CPU가 2개 있다
- **WHEN** vCPU를 2개로 늘린다
- **THEN** 붙인 vCPU의 스레드는 둘째 자리의 CPU에 고정된다
- **AND** 고정하지 못하면 붙인 vCPU를 도로 뗀다

#### Scenario: 따로 둔 에뮬레이터

- **WHEN** 2 vCPU, `cpu.emulator`가 `isolate`인 전용 VM을 켠다
- **THEN** 전용 CPU 3개를 잡고 vCPU 밖의 스레드는 셋째 CPU에서만 돈다
- **AND** `shared`(기본)면 vCPU 밖의 스레드는 공유 집합에서 돈다

### Requirement: `any`는 1G를 먼저 쓴다

노드는 `hugepages`가 `any`인 VM을 놓을 때 게스트 노드 수마다 1G 페이지를 먼저, 안 되면 2M 페이지를 견주어 처음 놓이는 것으로 켜고, 실행 중 메모리를
늘릴 수 있게 켜는 VM이면 2M만 써야 한다(SHALL).

#### Scenario: 1G 풀이 모자라다

- **GIVEN** 1G 페이지는 모자라고 2M 페이지는 넉넉한 노드
- **WHEN** `hugepages`가 `any`인 VM을 켠다
- **THEN** 2M로 켜고 `status.hardware.numa.page`는 `2M`이다

#### Scenario: 나누면 1G에 드는 auto

- **GIVEN** `any`이고 `numa.nodes`가 `auto`인 2소켓 VM이 게스트 노드 1개로는 2M에만 들고, 2개로 나누면 1G에도 든다
- **WHEN** VM을 켠다
- **THEN** 게스트 노드 1개, 2M로 켠다(노드 수를 페이지 크기보다 먼저 견준다)

#### Scenario: 메모리 상한이 있는 VM

- **GIVEN** 1G 페이지 4개만 있고 2M 풀이 없는 노드
- **WHEN** `any`이고 `memory_mib` 1024, `max_memory_mib` 4096인 VM을 놓는다
- **THEN** 노드가 hugepages 메모리를 실행 중에 꽂을 수 있으면(`status.hotplug`의 `memory`와 `memory_prealloc`이 참) 놓지 못한다
- **AND** 꽂을 수 없는 노드에서는 1G로 놓는다

### Requirement: 묶은 보통 메모리는 strict일 때만 호스트 노드마다 센다

스케줄러와 노드는 hugepages 없이 메모리 묶기가 `strict`인 VM의 메모리를 묶을 호스트 NUMA 노드의 남은 보통 메모리에 들 때만 놓고, `preferred`인
VM의 메모리는 호스트 노드마다 세지 않아야 한다(SHALL).

#### Scenario: strict와 preferred

- **GIVEN** 어느 호스트 노드에도 VM 메모리만큼의 묶을 수 있는 메모리가 없다
- **WHEN** `numa.memory`가 `strict`인 VM을 놓는다
- **THEN** 놓지 못하고 까닭에 `MiB of unbound memory on host NUMA`가 든다
- **AND** `preferred`인 VM은 이 까닭으로 막지 않는다

### Requirement: 자리가 있는 노드에서만 켠다

스케줄러는 묶는 VM을 켤 노드를 고를 때 실행 중인 VM의 기록된 배치와 기동 대기 중인 VM, 들어오는 마이그레이션, 켜기로 된 VM의 이중화 보조가 차지할
몫을 반영해 전용 CPU·hugepages·묶을 메모리·호스트 NUMA 노드가 충분한 노드만 골라야 한다(SHALL).

#### Scenario: 전용 CPU가 남은 노드

- **GIVEN** 전용 CPU 4-7인 `n1`, 전용 집합이 없는 `n2`, 토폴로지를 알리지 않은 `n`
- **WHEN** 2 vCPU 전용 VM을 켤 노드를 고른다
- **THEN** `n1`을 고른다
- **AND** `n2`의 까닭은 `node "n2" has no dedicated CPUs`, `n`의 까닭은 `node "n" cannot pin vCPUs or bind memory (no topology)`다

#### Scenario: 아직 켜지 않은 VM의 몫

- **GIVEN** `n1`의 전용 CPU 4개 가운데 2개를 도는 VM이 쓰고, `n1`에 놓인 1 vCPU 전용 VM이 켜지기를 기다린다
- **WHEN** 2 vCPU 전용 VM을 켠다
- **THEN** 까닭은 `node "n1" has 1 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one`이다
- **AND** 1 vCPU 전용 VM은 `n1`에 놓인다

#### Scenario: hugepages 풀이 없는 노드

- **WHEN** 1G 풀이 없는 `n1`에 `hugepages`가 `1G`인 VM을 놓는다
- **THEN** 까닭은 `node "n1" has no 1G hugepages`다

#### Scenario: 켤 수 있는 노드가 없다

- **GIVEN** 모든 노드의 전용 CPU가 찼다
- **WHEN** 관리자가 노드를 정하지 않은 전용 VM에 `start`를 부른다
- **THEN** 409 `no_node`이고 메시지에 `has room for its dedicated CPUs, hugepages and NUMA layout`이 들며 `details.nodes`에 노드마다의 까닭이 있다

#### Scenario: 묶지 않는 VM

- **WHEN** NUMA 칸을 쓰지 않는 VM을 놓는다
- **THEN** 전용 CPU와 hugepages가 찬 노드도 이 조건으로 막지 않는다

#### Scenario: 보조를 지정한 곳과 현재 보조가 다르다

- **GIVEN** `spec.power`가 `running`인 VM의 주 노드는 `n1`이고 `spec.ft.secondary_node`는 `n2`, `status.ft.secondary`는 `n3`다
- **WHEN** 새 VM의 자리를 확인하려고 노드별 NUMA 사용량을 센다
- **THEN** 보조의 요구량은 `n3`에서만 세고, 기록된 보조가 없으면 지정한 `n2`에서 센다
- **AND** `spec.power`가 `stopped`로 바뀌면 보조의 몫은 세지 않는다

### Requirement: 클러스터 저장소가 노드의 한도를 넘는 쓰기를 거절한다

클러스터 저장소는 VM 쓰기를 커밋할 때 그 노드에서 켜기로 된 VM의 전용 CPU, 크기마다의 hugepages와 두 크기의 합, `strict`로 묶은 보통 메모리의 합이
노드의 몫을 넘고 그 쓰기로 합이 늘면 쓰기를 거절하고, API는 `start`가 다른 노드를 다시 고르는 때(`vm-power`)가 아니면 이를 409 `no_capacity`로 돌려주어야
한다(SHALL).

#### Scenario: 두 노드에서 동시에 켠다

- **GIVEN** 전용 CPU가 VM 하나만큼 남은 노드
- **WHEN** 서로 다른 API 노드가 그 노드에 전용 VM을 동시에 켠다
- **THEN** 남은 전용 CPU만큼의 VM만 커밋된다

#### Scenario: 거절의 답

- **GIVEN** 전용 CPU가 4개인 `n1`에서 전용 vCPU 4개를 쓰는 VM이 돈다
- **WHEN** 도는 VM의 스펙을 바꿔 합이 5가 된다
- **THEN** 409 `no_capacity`이고 `details`는 노드와 `resource` `dedicated_cpus`, `limit` 4, `used` 5다

#### Scenario: 크기를 고르지 않은 any

- **GIVEN** 2M 풀 1024 MiB와 1G 풀 1024 MiB가 있는 노드
- **WHEN** 아직 켜지 않은 `any` VM의 합이 2048 MiB를 넘게 되는 쓰기를 한다
- **THEN** `resource` `hugepages`, `limit` 2048로 거절한다
- **AND** 도는 `any` VM은 켤 때 고른 크기의 몫으로 센다

#### Scenario: 늘지 않는 쓰기

- **GIVEN** 전용 집합을 줄여 이미 한도를 넘은 노드
- **WHEN** 그 노드 VM의 몫이 늘지 않는 칸을 바꾼다
- **THEN** 이 한도로 거절하지 않는다
- **AND** 라이브 마이그레이션의 확정도 거절하지 않는다

### Requirement: 노드는 켜는 동안 자리를 예약한다

노드는 VM을 켜거나 마이그레이션으로 받기 전에 고른 CPU와 페이지를 예약해, 다른 VM이 같은 자리를 잡지 못하게 해야 한다(SHALL).

#### Scenario: 켜는 중인 VM이 자리를 잡고 있다

- **GIVEN** 켜는 중인 VM `a`가 남은 전용 CPU를 예약했다
- **WHEN** 같은 CPU가 필요한 VM `b`를 켠다
- **THEN** `b`는 실패로 세지 않고 `waiting for other VMs starting on this node`로 기다렸다가 다시 시도한다

#### Scenario: 실패한 켜기

- **WHEN** 예약한 뒤 QEMU를 켜지 못한다
- **THEN** 예약을 풀어 다른 VM이 그 자리를 쓴다

#### Scenario: orbivisord를 다시 시작했다

- **GIVEN** 전용 VM이 도는 노드
- **WHEN** orbivisord를 다시 시작한다
- **THEN** 도는 QEMU의 실행 기록에서 배치를 읽어 예약하고 그 CPU를 새 VM에 주지 않는다

### Requirement: 노드에 자리가 없으면 VM을 끄고 까닭을 남긴다

노드는 VM을 켤 때 실제로 비어 있는 hugepages까지 확인하고, 다른 켜기를 기다려도 놓을 수 없으면 VM을 끄고 까닭을 `failed to start: …`로 남겨야
한다(SHALL).

#### Scenario: 실제 빈 페이지가 모자라다

- **GIVEN** 스케줄러의 셈으로는 자리가 있지만 커널의 빈 2M 페이지가 100개인 노드
- **WHEN** 2M 페이지 128개가 필요한 VM을 켠다
- **THEN** VM을 끄고 `failed to start: the VM's node has 100 free 2M hugepages on host NUMA node 0; the VM needs 128 on one`을 남긴다

### Requirement: 켤 때의 모양과 배치를 기록한다

노드는 묶는 VM을 켤 때 게스트 NUMA 모양·정책·페이지 크기를 `status.hardware.numa`에, 노드·자리마다의 호스트 CPU·호스트 NUMA 노드와 `isolate`가 따로 잡은
CPU를 `status.hardware.host_placement`에 적어야 한다(SHALL).

#### Scenario: 전용 VM의 기록

- **GIVEN** CPU 0-3 가운데 예약 0, 전용 2-3인 노드
- **WHEN** 2 vCPU 전용 VM을 켠다
- **THEN** `host_placement.vcpus`는 `[2, 3]`, `host_nodes`는 `[0]`이고 `numa.policy`는 `dedicated`다
- **AND** `cpu.emulator`가 `shared`(기본)이므로 `host_placement.emulator`는 없다

#### Scenario: 따로 잡은 CPU

- **WHEN** `cpu.emulator`가 `isolate`인 전용 VM을 켠다
- **THEN** 에뮬레이터에 준 CPU가 `host_placement.emulator`에 있다
- **AND** `cpu.thread_policy`가 `isolate`면 비워 둔 형제 스레드가 `host_placement.siblings`에 있다

### Requirement: 게스트를 실행하기 전에 스레드를 고정한다

노드는 고정할 VM의 vCPU 스레드를 자리마다의 CPU에, 나머지 스레드를 에뮬레이터 CPU에 고정하고 확인한 뒤에 게스트를 실행하거나 마이그레이션을
받아야 한다(SHALL).

#### Scenario: 스레드와 스코프

- **GIVEN** 예약 0, 전용 2-3, 공유 1인 노드
- **WHEN** 2 vCPU 전용 VM을 켠다
- **THEN** vCPU 스레드는 CPU 2와 3에서 하나씩, 나머지 스레드는 CPU 1에서 돈다
- **AND** 노드의 systemd가 `AllowedCPUs`를 알면 VM 스코프의 cpuset은 `1-3`이다

#### Scenario: 고정하지 못했다

- **WHEN** vCPU 3을 CPU 7에 고정하지 못한다
- **THEN** QEMU를 강제로 끄고 `failed to start: QEMU failed to start: cannot pin vCPU 3 to CPU 7: `와 원인으로 된 까닭을 남긴다
- **AND** 다시 시도하지 않고 VM을 끈다

### Requirement: 어긋난 고정을 바로잡는다

노드는 30초마다, 그리고 노드의 `host_resources`가 바뀌면 다음 5초 회차에 도는 VM의 스레드와 스코프를 켤 때의 배치에 다시 맞춰야 한다(SHALL).

#### Scenario: 바뀐 공유 집합

- **GIVEN** 공유 집합에서 도는 보통 VM
- **WHEN** 노드의 전용 집합을 바꿔 공유 집합이 달라진다
- **THEN** VM을 다시 시작하지 않고 스레드를 새 공유 집합으로 옮긴다

#### Scenario: 고정한 적 없는 VM

- **GIVEN** 예약 CPU도 전용 CPU도 정하지 않은 노드에서 켠 보통 VM
- **WHEN** 다시 맞추는 때가 온다
- **THEN** 그 VM의 스레드는 건드리지 않는다
- **AND** 켠 뒤에 예약 CPU나 전용 집합을 정하면 그 VM도 공유 집합에 고정한다

#### Scenario: 설정을 지웠다

- **WHEN** 노드의 예약 CPU와 전용 집합을 지운다
- **THEN** 고정했던 보통 VM의 고정을 한 번 풀고 그 뒤로는 건드리지 않는다

### Requirement: 게스트 메모리를 호스트 노드에서 미리 잡는다

노드는 묶는 VM의 메모리를 게스트 NUMA 노드마다 따로 만들어 `strict`는 고른 호스트 노드에서만, `preferred`는 그 노드를 먼저 쓰게 잡고, 전용
CPU나 hugepages를 쓰는 VM의 메모리는 켤 때 모두 미리 잡아야 한다(SHALL).

#### Scenario: 1G hugepages를 쓰는 전용 VM

- **WHEN** 호스트 노드 2개에 나뉜 1G hugepages 전용 VM을 켠다
- **THEN** 메모리 백엔드 `ram-node0`·`ram-node1`이 저마다 `hugetlbsize=1G`, `policy=bind`, `prealloc=on`이고 게스트는 두 호스트 노드의 거리를 본다

#### Scenario: 큰 VM의 시간 제한

- **WHEN** 미리 잡을 메모리가 4097 MiB인 VM을 켠다
- **THEN** 켜기 시간 제한은 30초에 GiB마다 1초(올림)를 더한 35초다

### Requirement: 도는 VM의 NUMA 변경은 껐다 켤 때 적용한다

노드는 도는 VM의 CPU 정책·게스트 NUMA·메모리 묶기·hugepages 스펙이 켤 때의 기록과 다르면 도는 VM을 두고 `field`가 `numa`, `reason`이
`restart`인 보류를 남겨야 한다(SHALL).

#### Scenario: 정책을 바꿨다

- **GIVEN** 공유 CPU로 도는 VM
- **WHEN** `cpu.policy`를 `dedicated`로 바꾼다
- **THEN** 보류 `numa`가 생기고 까닭에 `shared → dedicated`가 든다

#### Scenario: 기록과 맞는 넓은 값

- **GIVEN** 2M 페이지와 게스트 노드 1개로 도는 VM
- **WHEN** `hugepages`를 `any`로, `numa.nodes`를 `auto`로 바꾼다
- **THEN** 이 두 칸 때문에 보류가 생기지 않는다

### Requirement: 스스로 다시 켤 때는 앞 모양으로 물러설 수 있다

노드는 크래시, 호스트가 보낸 종료, 게스트 감시로 스스로 다시 켜는 VM의 새 NUMA 모양이 기다려도 이 노드에 놓이지 않으면, 꺼지기 전 기록에
`status.hardware.numa`가 있고 소켓 수와 메모리가 그대로일 때 그 모양으로 켜고 보류 `numa`를 남겨야 한다(SHALL).

#### Scenario: 새 모양이 들지 않는다

- **GIVEN** 1G hugepages로 도는 VM의 스펙을 2M으로 바꿔 보류가 남은 뒤, 노드의 2M 풀이 모자라게 되었다
- **WHEN** QEMU가 죽어 노드가 VM을 다시 켠다
- **THEN** 1G hugepages로 켜고 보류 `numa`가 남는다
- **AND** 앞 모양도 놓이지 않으면 새 모양의 까닭으로 VM을 끈다

#### Scenario: 앞 기록에 NUMA가 없다

- **GIVEN** NUMA 칸 없이 켠 VM을 전용 CPU로 바꿔 보류가 남아 있고, 노드에 빈 전용 CPU가 없다
- **WHEN** QEMU가 죽어 노드가 VM을 다시 켠다
- **THEN** 앞 모양으로 켜지 않고 `failed to start: `로 시작하는 까닭과 함께 VM을 끈다

#### Scenario: 메모리 스냅샷에서 켠다

- **WHEN** 메모리를 담은 스냅샷으로 VM을 켠다
- **THEN** 담을 때의 게스트 모양 그대로 두고 호스트 NUMA 노드와 CPU만 새로 고른다

### Requirement: 도는 VM은 기록된 모양 그대로 옮긴다

API는 대상 노드를 정해 도는 VM을 옮기는 요청에서 그 노드가 켤 때 기록한 게스트 모양·정책·페이지 크기와 실행 중 꽂은 메모리를 받을 수 없으면 409
`migration_unsupported`로 거절하고, 받는 노드는 그 모양에 자기 호스트 CPU와 NUMA 노드를 새로 골라야 한다(SHALL).

#### Scenario: 받는 노드의 CPU에 다시 고정한다

- **GIVEN** 전용 CPU가 2인 `node1`에서 1 vCPU 전용 VM이 돌고 `node2`의 전용 CPU는 3이다
- **WHEN** VM을 `node2`로 라이브 마이그레이션한다
- **THEN** vCPU 스레드가 `node2`의 CPU 3에 고정되고 `host_placement`는 `node2`와 `[3]`이다

#### Scenario: 대상에 자리가 없다

- **GIVEN** `n2`의 전용 CPU 2개를 `n2`로 오는 다른 VM이 쓴다
- **WHEN** 2 vCPU 전용 VM을 `n2`로 옮긴다
- **THEN** 409 `migration_unsupported`이고 까닭은 `node "n2" has 0 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one`이다

#### Scenario: 스펙만 바꾼 VM

- **GIVEN** 2 vCPU로 도는 전용 VM의 스펙을 3 vCPU로 바꿔 보류가 남아 있다
- **WHEN** 전용 CPU가 2개 남은 노드로 옮긴다
- **THEN** 기록된 2 vCPU로 보아 받는다

#### Scenario: 대상을 정하지 않았다

- **GIVEN** 기록된 모양을 받을 수 있는 노드가 없다
- **WHEN** 대상 노드를 주지 않고 도는 VM을 옮긴다
- **THEN** 409 `no_capacity`다

### Requirement: VM이 놓일 수 있는 노드를 보여 준다

API `GET /vms/{key}/numa`는 VM을 볼 수 있는 사용자에게 스펙과 켤 때 기록한 모양과 보류를, 루트 `cluster.read`도 있으면 지금 배치와 같은
아키텍처의 노드마다 놓을 수 있는지와 그 계획이나 까닭까지 돌려주어야 한다(SHALL).

#### Scenario: 관리자가 본다

- **GIVEN** 전용 VM과, 전용 CPU가 남은 노드와 찬 노드
- **WHEN** 관리자가 `GET /vms/{key}/numa`를 부른다
- **THEN** 남은 노드는 `fits`가 참이고 `plan`에 호스트 노드·CPU·페이지 크기가 있다
- **AND** 찬 노드는 `fits`가 거짓이고 `reason`이 있다
- **AND** 도는 VM이면 기록된 모양으로 옮길 수 있는지를, 꺼진 VM이면 스펙으로 켤 수 있는지를 본다

#### Scenario: 노드를 볼 수 없는 사용자

- **GIVEN** VM은 볼 수 있지만 루트 `cluster.read`가 없는 사용자
- **WHEN** 같은 요청을 부른다
- **THEN** 200이고 `placement`가 없으며 `nodes`는 빈 배열이다

#### Scenario: 켤 수 없는 상태의 노드

- **GIVEN** 전용 CPU가 남은 같은 아키텍처의 노드가 오프라인이거나 유지보수 중이다
- **WHEN** 관리자가 `GET /vms/{key}/numa`를 부른다
- **THEN** 그 노드도 `nodes`에 있고 `fits`가 참이다(NUMA 자리만 본다)
- **AND** 위트니스와 다른 아키텍처의 노드는 `nodes`에 없다

### Requirement: orbivisorctl은 여섯 옵션으로 배치 칸을 바꾼다

CLI는 VM 만들기·고치기·복제·배포·가져오기와 이미지에서 템플릿 만들기에서 `--cpu-policy`·`--cpu-threads`·`--emulator-threads`·`--numa`·`--numa-memory`·`--hugepages` 가운데 준
옵션의 칸만 요청에 넣고, 해석할 수 없거나 함께 쓸 수 없는 값이면 요청을 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 노드 목록

- **WHEN** `orbivisorctl vm set db --numa 8:16384,8:16384`를 실행한다
- **THEN** `numa.nodes`가 `[{cpus: 8, memory_mib: 16384}, {cpus: 8, memory_mib: 16384}]`가 된다

#### Scenario: vm set에서 나눔과 묶기

- **GIVEN** vNUMA가 없는 VM
- **WHEN** `orbivisorctl vm set`에 `--numa-memory strict`만 준다
- **THEN** `numa`는 `nodes` `auto`, `memory` `strict`가 된다
- **AND** 이어서 `--numa 2`만 주면 `nodes`는 2가 되고 `memory`는 `strict`로 남는다

#### Scenario: 끄기

- **WHEN** `orbivisorctl vm set`에 `--cpu-policy shared --numa none --hugepages none`을 준다
- **THEN** `cpu.policy`·`cpu.thread_policy`·`cpu.emulator`·`numa`·`hugepages` 칸을 모두 지운다
- **AND** 복제와 배포에서는 `none`이 원본의 값을 지우는 `no_numa`·`no_hugepages`로 간다

#### Scenario: 함께 쓸 수 없는 값

- **WHEN** `--numa none`과 `--numa-memory strict`를 함께 준다
- **THEN** `--numa-memory needs guest NUMA nodes; it cannot go with --numa none`으로 실패한다
- **AND** `--numa two`나 `--hugepages 4K`도 거절한다

### Requirement: orbivisorctl로 VM의 배치를 본다

CLI는 `orbivisorctl vm numa <VM>`으로 VM의 스펙·도는 모양·배치·보류와 노드마다 놓일 수 있는지를 찍고, `-o json`이면 API의 답을 그대로 찍어야 한다(SHALL).

#### Scenario: VM의 노드마다 판정

- **WHEN** 관리자가 VM `web`에 `vm numa`를 실행한다
- **THEN** `NODE`, `FITS`, `PLAN`, `REASON` 표에 노드마다 `yes`나 `no`와 계획이나 까닭을 찍는다

#### Scenario: vm get의 NUMA 줄

- **WHEN** 배치 칸을 쓰는 VM에 `orbivisorctl vm get`을 실행한다
- **THEN** 표준 출력의 VM 객체와 따로 `numa:`, 도는 VM이면 `numa running:`·`placement:`, 보류가 있으면 `numa pending:` 줄을 표준 오류에 찍는다
- **AND** 배치 칸도 기록도 보류도 없는 VM이면 이 줄이 없다

### Requirement: 웹 VM 폼은 쓸 수 없는 배치를 막는다

웹 화면은 VM 폼과 복제·배포·가져오기의 "CPU 배치와 NUMA"에서 `vm.dedicated`가 없는 사용자가 전용 CPU와 hugepages를 새로 고르지 못하게 하고, VM 폼·배포·
가져오기에서 이 칸의 입력 검사에 걸리면 요청을 보내지 않아야 한다(SHALL).

#### Scenario: vm.dedicated가 없는 사용자

- **GIVEN** `vm.dedicated`가 없는 사용자
- **WHEN** VM 만들기에서 이 칸을 펼친다
- **THEN** CPU 정책의 전용과 hugepages의 크기를 고를 수 없다
- **AND** 고치는 VM이 이미 쓰는 값은 그대로 고를 수 있다

#### Scenario: 소켓 수와 노드 수

- **GIVEN** 6 vCPU이고 `max_vcpus`가 8인 VM
- **WHEN** 소켓 수를 고른다
- **THEN** 두 수를 모두 나누는 1과 2만 보인다
- **AND** 게스트 NUMA 노드 수는 소켓 수의 약수만 보인다

#### Scenario: 바꾼 칸만 보낸다

- **GIVEN** hugepages를 쓰는 VM
- **WHEN** 웹에서 hugepages만 끄고 복제한다
- **THEN** 배치 칸으로는 `no_hugepages` 참만 보낸다

#### Scenario: 권한 없이 전용 원본을 복제한다

- **GIVEN** 전용 CPU나 hugepages를 쓰는 VM과 어디에도 `vm.dedicated`가 없는 사용자
- **WHEN** 웹에서 그 VM의 복제 칸을 연다
- **THEN** 이 칸을 펼치고 `vm.dedicated`가 필요하다고 미리 알린다

#### Scenario: 덮어쓴 크기로 다시 본다

- **GIVEN** 2소켓이고 `numa.nodes`가 2인 템플릿
- **WHEN** 웹에서 vCPU를 8로 덮어써 배포한다
- **THEN** 새 VM은 소켓이 1개라 노드 수 2가 맞지 않으므로 칸을 펼쳐 알리고 배포하지 않는다

### Requirement: 웹 VM 상세는 호스트 CPU를 볼 수 있는 사용자에게만 보인다

웹 화면은 VM 상세의 하드웨어 탭에 배치 칸을 쓰거나 쓴 기록이 있는 VM의 "CPU 배치"를 보이되, 호스트 NUMA 노드·에뮬레이터 CPU·비운 형제·vCPU 고정 표는 루트
`cluster.read`가 있을 때만 보여야 한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** VM은 볼 수 있지만 루트 `cluster.read`가 없는 사용자
- **WHEN** 도는 전용 VM의 하드웨어 탭을 본다
- **THEN** 설정과 켤 때 모양은 보이고 호스트 NUMA 노드·에뮬레이터 CPU·vCPU 고정 표는 보이지 않는다

#### Scenario: 배치를 쓰지 않는 VM

- **WHEN** 배치 칸도 `status.hardware.numa`도 없는 VM을 본다
- **THEN** "CPU 배치"가 없다

### Requirement: 배치 칸의 변경을 감사에 적는다

API는 VM을 만들거나 고치거나 복제하거나 가져올 때 CPU 정책·스레드·에뮬레이터·게스트 NUMA·hugepages 가운데 하나라도 달라지면 새 `cpu.policy`·`numa`·
`hugepages` 값을 모두, 나머지는 값이 있을 때 감사 기록에 적고, 달라지지 않으면 적지 않아야 한다(SHALL).

#### Scenario: 전용 VM 만들기

- **WHEN** 전용 CPU, `numa.nodes` `auto`, `hugepages` `1G`인 VM을 만든다
- **THEN** 감사 기록에 `cpu.policy=dedicated numa=auto hugepages=1G`가 든다

#### Scenario: 모두 끄기

- **GIVEN** 전용 CPU와 hugepages를 쓰는 VM
- **WHEN** 배치 칸을 모두 기본값으로 바꾼다
- **THEN** 감사 기록에 `cpu.policy=shared numa=none hugepages=none`이 든다

#### Scenario: 복제와 가져오기

- **WHEN** 원본의 배치 칸을 덮어써 VM을 복제한다
- **THEN** 복제의 감사 기록에 새 VM의 값이 든다
- **AND** 덮어쓰지 않은 복제에는 이 부분이 없고, 가져오기는 새 VM이 배치 칸을 쓸 때만 적는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| NUMA 칸은 모든 노드가 기능을 알 때만 받는다 | `crates/orbivisor-api/src/numa.rs::require_numa_feature` `crates/orbivisor-types/src/numa.rs::in_use` | `crates/orbivisor-api/tests/numa.rs::numa_fields_are_validated_and_gated` | 시험 |
| 맞지 않는 조합은 거절한다 | `crates/orbivisor-types/src/numa.rs::validate` `crates/orbivisor-api/src/numa.rs::numa_error` | `crates/orbivisor-types/src/numa.rs::validate_rejects_bad_combinations` `crates/orbivisor-api/tests/numa.rs::numa_fields_are_validated_and_gated` | 시험 |
| 노드 목록의 합은 VM의 크기와 같아야 한다 | `crates/orbivisor-types/src/numa.rs::validate` `crates/orbivisor-types/src/numa.rs::boot_split` | `crates/orbivisor-types/src/numa.rs::validate_rejects_bad_combinations` `crates/orbivisor-types/src/numa.rs::the_node_list_is_the_boot_split_and_live_growth_is_not_pending` | 시험 |
| 전용 CPU와 hugepages에는 따로 권한이 든다 | `crates/orbivisor-api/src/numa.rs::check_privilege` `crates/orbivisor-api/src/numa.rs::require_privilege` `crates/orbivisor-types/src/numa.rs::host_resources_changed` `crates/orbivisor-api/src/folders.rs::move_one` | `crates/orbivisor-api/tests/numa.rs::dedicated_vms_need_the_privilege_and_count_in_the_quota` `crates/orbivisor-api/tests/numa.rs::moving_a_dedicated_vm_needs_the_privilege_in_the_new_folder` `crates/orbivisor-types/src/numa.rs::audit_and_privilege_helpers` | 시험 |
| 복제·배포·가져오기는 배치 칸을 골라 덮어쓴다 | `crates/orbivisor-types/src/numa.rs::NumaOverrides` `crates/orbivisor-types/src/template.rs::apply_overrides` `crates/orbivisor-types/src/vm_import.rs::ImportRun` | `crates/orbivisor-types/src/template.rs::numa_overrides_set_and_clear_the_placement_fields` | 시험 |
| NUMA를 쓰지 않는 VM은 전과 같이 켠다 | `crates/orbivisor-types/src/numa.rs::pinning` `crates/orbivisor-types/src/numa.rs::HostSets` | `crates/orbivisor-reconciler/tests/numa.rs::plain_vms_stay_as_before_or_run_on_the_shared_cpus` `crates/orbivisor-qemu/src/cmdline.rs::vms_without_numa_keep_the_old_command_line` `crates/orbivisor-types/src/numa.rs::plain_vms_on_a_node_without_host_resources_are_not_pinned` | 시험 |
| 게스트 NUMA 노드는 소켓 단위로 나눈다 | `crates/orbivisor-types/src/numa.rs::layout` `crates/orbivisor-types/src/numa.rs::fit` `crates/orbivisor-types/src/numa.rs::even_split` | `crates/orbivisor-types/src/numa.rs::layout_table` `crates/orbivisor-types/src/numa.rs::fit_auto_splits_only_when_one_host_node_is_too_small` | 시험 |
| 묶는 VM은 게스트 노드마다 다른 호스트 노드에 놓는다 | `crates/orbivisor-types/src/numa.rs::fit` | `crates/orbivisor-types/src/numa.rs::bound_shared_vms_run_each_guest_node_on_its_host_node` `crates/orbivisor-types/src/numa.rs::fit_shared_bound_vm_takes_no_cpus` `crates/orbivisor-types/src/numa.rs::fit_refuses_with_one_reason` | 시험 |
| 가깝고 꽉 차는 호스트 노드부터 고른다 | `crates/orbivisor-types/src/numa.rs::fit` | `crates/orbivisor-types/src/numa.rs::fit_orders_by_distance_then_packing_then_id` `crates/orbivisor-types/src/numa.rs::small_hugepage_vms_pack_so_a_whole_node_vm_still_fits` | 시험 |
| 스레드 정책대로 전용 CPU를 고른다 | `crates/orbivisor-types/src/numa.rs::pick_cpus` | `crates/orbivisor-types/src/numa.rs::fit_dedicated_on_one_host_node_prefers_siblings_and_low_numbers` `crates/orbivisor-types/src/numa.rs::fit_thread_policies_with_and_without_smt` `crates/orbivisor-types/src/numa.rs::fit_picks_the_fewest_l3_groups` | 시험 |
| 핫플러그 상한과 에뮬레이터 몫까지 잡는다 | `crates/orbivisor-types/src/numa.rs::demand` `crates/orbivisor-types/src/numa.rs::fit` | `crates/orbivisor-types/src/numa.rs::fit_emulator_isolate_takes_one_more_on_guest_node_zero` `crates/orbivisor-types/src/numa.rs::demand_counts_slots_threads_emulator_and_pages` `crates/orbivisord/tests/numa.rs::dedicated_vms_are_pinned_and_use_hugepages` | 시험 |
| `any`는 1G를 먼저 쓴다 | `crates/orbivisor-types/src/numa.rs::fit` `crates/orbivisor-api/src/scheduler.rs::numa_plan` | `crates/orbivisor-types/src/numa.rs::fit_hugepages_2m_1g_and_any` `crates/orbivisor-api/src/scheduler.rs::any_with_a_memory_maximum_fits_1g_where_memory_hotplug_is_off` | 시험 |
| 묶은 보통 메모리는 strict일 때만 호스트 노드마다 센다 | `crates/orbivisor-types/src/numa.rs::demand` `crates/orbivisor-types/src/numa.rs::fit` | `crates/orbivisor-types/src/numa.rs::bound_memory_is_counted_per_host_node_and_packed` `crates/orbivisor-types/src/numa.rs::preferred_memory_is_soft` | 시험 |
| 자리가 있는 노드에서만 켠다 | `crates/orbivisor-api/src/scheduler.rs::host_usage` `crates/orbivisor-api/src/scheduler.rs::numa_fits` `crates/orbivisor-api/src/scheduler.rs::numa_plan` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::ft_secondary` | `crates/orbivisor-api/src/scheduler.rs::scheduler_places_dedicated_vms_only_where_cpus_are_free` `crates/orbivisor-api/src/scheduler.rs::hugepages_need_a_pool_and_leave_small_memory_alone` `crates/orbivisor-api/tests/numa.rs::starts_place_dedicated_vms_where_cpus_are_free` | 시험 |
| 클러스터 저장소가 노드의 한도를 넘는 쓰기를 거절한다 | `crates/orbivisor-types/src/numa.rs::exceeded` `crates/orbivisor-types/src/numa.rs::Demand` `crates/orbivisor-api/src/vms.rs::host_full` | `crates/orbivisor-cluster/src/hosts.rs::dedicated_cpus_are_counted_per_node` `crates/orbivisor-cluster/src/hosts.rs::writes_that_do_not_grow_pass_on_an_overfull_node` `crates/orbivisor-cluster/src/hosts.rs::migration_commit_is_not_checked_but_other_moves_are` `crates/orbivisor-cluster/tests/three_nodes.rs::concurrent_creates_and_starts_on_two_nodes_keep_the_dedicated_cpus` `crates/orbivisor-api/tests/numa.rs::a_power_cycle_needs_room_for_the_new_dedicated_cpus` | 시험 |
| 노드는 켜는 동안 자리를 예약한다 | `crates/orbivisor-reconciler/src/host_alloc.rs::claim` `crates/orbivisor-reconciler/src/host_alloc.rs::hold_saved` `crates/orbivisor-reconciler/src/host_alloc.rs::release` | `crates/orbivisor-reconciler/tests/numa.rs::a_reservation_of_a_starting_vm_makes_others_wait` `crates/orbivisor-reconciler/tests/numa.rs::a_restarted_allocator_holds_the_running_placements` | 시험 |
| 노드에 자리가 없으면 VM을 끄고 까닭을 남긴다 | `crates/orbivisor-reconciler/src/host_alloc.rs::claim` `crates/orbivisor-reconciler/src/worker.rs::numa_at_start` | `crates/orbivisor-reconciler/tests/numa.rs::hugepages_are_limited_by_the_real_free_pages` | 시험 |
| 켤 때의 모양과 배치를 기록한다 | `crates/orbivisor-reconciler/src/worker.rs::numa_at_start` `crates/orbivisor-types/src/numa.rs::HostPlacement` | `crates/orbivisor-reconciler/tests/numa.rs::dedicated_vms_are_placed_pinned_and_recorded` | 시험 |
| 게스트를 실행하기 전에 스레드를 고정한다 | `crates/orbivisor-driver/src/qemu.rs::pin_threads` `crates/orbivisor-driver/src/qemu.rs::vm_scope_args` `crates/orbivisor-driver/src/error.rs::DriverError` | `crates/orbivisord/tests/numa.rs::dedicated_vms_are_pinned_and_use_hugepages` `crates/orbivisor-driver/src/qemu.rs::pinned_vms_get_allowed_cpus_and_more_time_to_preallocate` | 시험 |
| 어긋난 고정을 바로잡는다 | `crates/orbivisord/src/checks.rs::PinWatch` `crates/orbivisor-reconciler/src/host_alloc.rs::repin` `crates/orbivisor-types/src/numa.rs::pinning` | `crates/orbivisor-reconciler/tests/numa.rs::repin_fixes_drift_and_follows_the_shared_set` `crates/orbivisor-reconciler/tests/numa.rs::repin_leaves_vms_it_never_pinned_and_releases_cleared_ones_once` | 시험 |
| 게스트 메모리를 호스트 노드에서 미리 잡는다 | `crates/orbivisor-qemu/src/cmdline.rs::numa_args` `crates/orbivisor-driver/src/qemu.rs::start_timeout` | `crates/orbivisor-qemu/src/cmdline.rs::dedicated_1g_vms_bind_preallocated_hugetlb_memory_with_distances` `crates/orbivisor-driver/src/qemu.rs::pinned_vms_get_allowed_cpus_and_more_time_to_preallocate` | 시험 |
| 도는 VM의 NUMA 변경은 껐다 켤 때 적용한다 | `crates/orbivisor-types/src/numa.rs::pending_change` | `crates/orbivisor-types/src/numa.rs::pending_change_compares_spec_with_the_record` | 시험 |
| 스스로 다시 켤 때는 앞 모양으로 물러설 수 있다 | `crates/orbivisor-reconciler/src/worker.rs::numa_at_start` `crates/orbivisor-reconciler/src/worker.rs::keep_restart_cpu` | — | 코드 |
| 도는 VM은 기록된 모양 그대로 옮긴다 | `crates/orbivisor-api/src/scheduler.rs::numa_receives` `crates/orbivisor-api/src/vms.rs::pick_migration_target` `crates/orbivisor-api/src/incoming.rs::place` | `crates/orbivisor-api/src/scheduler.rs::migrations_fit_the_recorded_shape` `crates/orbivisor-api/tests/incoming.rs::a_dedicated_vm_is_placed_again_on_the_receiving_node` `crates/orbivisord/tests/numa.rs::migration_re_pins_on_the_target` | 시험 |
| VM이 놓일 수 있는 노드를 보여 준다 | `crates/orbivisor-api/src/numa.rs::get_vm_numa` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` | 시험 |
| orbivisorctl은 여섯 옵션으로 배치 칸을 바꾼다 | `crates/orbivisorctl/src/numa.rs::NumaArgs` | `crates/orbivisorctl/src/numa.rs::numa_options_change_the_spec` `crates/orbivisorctl/src/numa.rs::request_fields_use_the_shared_names` | 시험 |
| orbivisorctl로 VM의 배치를 본다 | `crates/orbivisorctl/src/numa.rs::vm_numa` `crates/orbivisorctl/src/numa.rs::numa_lines` | — | 코드 |
| 웹 VM 폼은 쓸 수 없는 배치를 막는다 | `web/src/numa/NumaSection.tsx::NumaSection` `web/src/numa/NumaSection.tsx::NumaChoice` `web/src/numa/numa.ts::numaErrors` `web/src/numa/numa.ts::overrideErrors` | `web/src/numa/numa.test.tsx` | 시험 |
| 웹 VM 상세는 호스트 CPU를 볼 수 있는 사용자에게만 보인다 | `web/src/numa/VmPlacement.tsx::VmPlacement` | `web/src/numa/numa.test.tsx` | 시험 |
| 배치 칸의 변경을 감사에 적는다 | `crates/orbivisor-types/src/numa.rs::audit` | `crates/orbivisor-types/src/numa.rs::audit_and_privilege_helpers` | 시험 |

## 확인 메모

- **계보**: 계획 64(NUMA·전용 CPU·hugepages). 설계 `docs/superpowers/specs/2026-11-19-numa-pinning-design.md`.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` "NUMA·전용 CPU·hugepages": 토폴로지가 없는 노드의 까닭을 `node "n3" cannot pin vCPUs (no topology)`라고 한다. 코드의 문구는
    `cannot pin vCPUs or bind memory (no topology)`다(`crates/orbivisor-types/src/numa.rs::NumaRefusal`).
  - `docs/guide/vms.md`의 같은 절과 `docs/guide/web-ui.md` "NUMA 화면": "CPU 배치"가 VM 상세의 요약에 있다고 한다. 코드는 하드웨어 탭에 그린다
    (`web/src/vms/detail/HardwareTab.tsx::HardwareTab`).
- **시험이 없는 시나리오**(코드로만 확인):
  - "보조를 지정한 곳과 현재 보조가 다르다"에서 보조의 요구량을 NUMA 사용량에 넣는 과정. `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place`는 보조 선택에 따른 메모리 합을 확인한다.
  - "전용 CPU와 hugepages에는 따로 권한이 든다"의 복제·배포·가져오기·백업 복원·이미지 템플릿. "복제·배포·가져오기는 배치 칸을 골라 덮어쓴다"의
    "vNUMA는 통째로 바꾼다"와 가져오기·이미지 템플릿의 기본값, "옛 노드가 있는 클러스터".
  - "게스트 NUMA 노드는 소켓 단위로 나눈다"의 "토폴로지가 없는 노드", "`any`는 1G를 먼저 쓴다"의 "나누면 1G에 드는 auto".
  - "게스트를 실행하기 전에 스레드를 고정한다"의 "고정하지 못했다", "핫플러그 상한과 에뮬레이터 몫까지 잡는다"의 "고정하지 못하면 붙인 vCPU를 도로 뗀다",
    "어긋난 고정을 바로잡는다"의 켠 뒤에 집합을 정한 VM.
  - "도는 VM은 기록된 모양 그대로 옮긴다"의 "대상을 정하지 않았다". "VM이 놓일 수 있는 노드를 보여 준다"의 `fits`가 거짓인 노드, "노드를 볼 수 없는
    사용자"(시험은 VM도 볼 수 없는 사용자의 404만 본다), "켤 수 없는 상태의 노드".
  - 웹 폼의 "덮어쓴 크기로 다시 본다"는 검사 함수와 칸 펼치기만, "배치 칸의 변경을 감사에 적는다"는 `audit` 함수만 시험한다. `vm get`의 줄은 내용만
    시험한다(`crates/orbivisorctl/src/numa.rs::vm_get_lines_show_the_placement`).
  - 실제 QEMU 시험(`crates/orbivisord/tests/numa.rs`)은 `numa-it` 기능을 켠 CI에서만 돈다. 이 스펙을 쓰면서 시험을 돌리지 않았다.
- **실제 장비로 확인되지 않은 것**: hugepages VM에 실행 중 더하는 메모리의 백엔드가 페이지를 미리 예약하지 않는 것(`reserve=off`). 설계 §18 "리뷰 1에서 고친 것
  (서버)" I3이 `HugePages_Rsvd`를 확인하지 못했다고 밝힌다. 메모리를 더하는 동작은 `vm-hotplug`의 몫이라 이 스펙의 근거 등급에는 표시하지 않았다.
- **다루지 않는 것**:
  - 노드의 CPU·NUMA 구성 알리기와 그 구성·쓰인 자리의 조회(`GET /nodes/{key}/topology`, `GET /topology/usage`, `node topology`), 웹 노드 목록의 전용 CPU·hugepages 열과
    노드 상세의 NUMA 탭 — `node-topology`.
  - 노드의 예약 CPU·전용 집합·hugepages 풀 설정과 검증, `node resources`와 웹의 호스트 자원 설정, 호스트 준비 경고, orbivisord 자신의 친화 — `host-reserve`.
  - 전용 vCPU와 hugepages를 뺀 오버커밋 셈 — `overcommit`. 전용 vCPU 할당량 — `folder-quotas`.
  - 켜기 순서와 고정 노드가 막혔을 때 다른 노드 고르기, 저장소가 거절한 뒤 다시 고르기, 재시작 전 확인 — `vm-power`.
  - 실행 중 vCPU·메모리 늘리기와 묶인 VM의 메모리 한도 — `vm-hotplug`. VM의 그 밖의 칸 — `vm-config`. 만들기 화면의 그 밖의 칸 — `vm-create-wizard`.
    만들기 전 미리 확인 — `vm-create-check`. 복제·배포의 그 밖의 칸 — `templates-clones`. 가져오기의 그 밖의 칸 — `vm-import`.
  - CPU 모델·플래그 — `cpu-models`. 마이그레이션 절차와 대화상자 — `live-migration`. 꺼진 VM 옮기기 — `cold-move`. 전용 VM을 균형 조정에서 빼는 규칙 —
    `optimal-placement`. 폴더로 옮기기의 그 밖의 규칙 — `folder-members`.
  - 묶인 호스트 노드의 GPU 고르기 — `vm-gpus`. HA 복구의 노드 고르기 — `ha-recovery`. 역할과 권한 — `permissions`.
- **남은 의문**:
  - 결함 의심: 호스트 CPU 번호가 노드를 볼 수 없는 사용자에게 나간다. `GET /vms/{key}/numa`는 루트 `cluster.read`가 없으면 `placement`를 빼지만, `GET /vms`·
    `GET /vms/{key}`와 변경 감시는 VM의 `spec`만 가려 `status.hardware.host_placement`의 `node`(노드 id)·`vcpus`·`siblings`·`emulator`·`host_nodes`가 VM을
    볼 수 있는 사용자에게 그대로 간다. 메모리 스냅샷의 `spec.hardware`도 같다. 설계 §18은 "서버는 VM 객체를 거르지 않는다(웹만 숨김)"고 적어 알고 남긴 것일 수
    있다. `crates/orbivisor-api/src/vms.rs::mask_spec` `crates/orbivisor-api/src/numa.rs::get_vm_numa`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 스냅샷 되돌리기가 `vm.dedicated`를 보지 않는다. `vm.snapshot`만 있는 사용자가 전용 CPU·hugepages를 쓰던 때의 스냅샷으로 되돌리면 그 칸이 되살아난다.
    같은 함수가 허용 주소는 "뒤에 줄인 것을 되돌려 열지 않게" 권한을 보고, `PUT`은 이 권한을 본다. 켜기 검사를 건너뛰는 Q-3·Q-208과는 뿌리가 다르다(꺼진 채 되돌려도
    생긴다). `PUT`이 보는 제한된 CPU 플래그와 다시 붙는 자원의 권한도 되돌리기는 보지 않는다(대장 Q-264, `vm-snapshots`·`cpu-models`).
    `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 다른 클러스터에서 받는 VM도 `vm.dedicated`를 보지 않는다. 받는 쪽은 `vm.fleet_move`·`vm.create`와 풀·붙이는 자원의 권한만 보아 전용 CPU VM이 이 권한 없이 폴더에 생긴다.
    새 VM을 만드는 다른 길(복제·가져오기·백업 복원)은 모두 새 폴더에서 본다. `crates/orbivisor-api/src/fleet_incoming.rs`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `1G`이고 `max_memory_mib`가 `memory_mib`와 같은 VM의 노드 목록을 검증은 받지만 켜지 못한다. 예: `memory_mib` 3072, 목록 1024 + 1024이면 남는 1024를
    512씩 더해 1024의 배수가 아니므로 모든 노드에서 `cannot split 3072 MiB into 2 guest NUMA node(s) of whole 1024 MiB units`다. `crates/orbivisor-types/src/numa.rs::validate`
    `crates/orbivisor-types/src/numa.rs::boot_split`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `orbivisorctl vm numa`의 `running:` 줄이 게스트 노드의 vCPU를 소켓 수로 센다. CPU 기록을 넘기지 않아 소켓당 자리를 1로 본다. 1소켓 4코어 VM이 `1 vCPU`다. `vm get`의
    같은 줄은 CPU 기록을 넘긴다. `crates/orbivisorctl/src/numa.rs::vm_numa`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `orbivisorctl`의 복제·배포에서 `--numa-memory`만 주면 원본의 노드 나눔이 `auto`로 바뀌고 `--numa N`만 주면 원본의 묶기가 사라진다. `vm set`은 둘 다 남기고, 안내서는
    복제·배포가 같은 여섯 플래그를 받는다고만 한다. `crates/orbivisorctl/src/numa.rs::NumaArgs`. 코드로만 확인, 재현하지 않음.
  - 차이 대장 D-163(안내서의 "노드가 정해진 VM의 start는 스케줄러를 거치지 않는다")은 고정 노드가 NUMA 조건에 막힐 때도 해당한다. 대상을 뺀 라이브 마이그레이션의 답은 D-3과 같은
    갈래다. 차이 대장 Q-1(꺼지는 중인 VM의 켜기)이 NUMA 조건에도 미치는지는 `vm-power`의 몫이다.
