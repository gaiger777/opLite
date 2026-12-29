# host-reserve

> 기준 main `6f633c4b` (2026-12-24) · 도메인 placement · 계보 계획 64, 147 · 안내서 `docs/guide/capacity.md#호스트-예약`

## Purpose

호스트 자원 예약은 노드의 메모리와 CPU 가운데 VM에 주지 않을 몫과 hugepages로 떼어 둘 몫을 정한다. 메모리 예약은 정하지 않아도 자동으로
걸리고, 예약 CPU·전용 CPU·hugepages는 관리자가 노드마다 정한다. 호스트 OS와 orbivisord가 VM에 밀려 굶지 않게 하려는 관리자가 API·CLI·웹으로
쓰며, 노드는 설정을 스스로 적용하고 준비가 덜 된 것을 경고로 알린다.

## Requirements

### Requirement: 칸이 없으면 그대로 두고 빈 객체면 지운다

API는 `PUT /nodes/{key}`의 `spec.host_resources`가 없으면 저장된 값을 그대로 두고, 빈 객체 `{}`면 설정을 지우고, 그 밖이면 통째로 바꿔야 한다(SHALL).

#### Scenario: 이 칸을 모르는 클라이언트

- **GIVEN** `dedicated_cpus`가 `4-7`인 노드 `n1`
- **WHEN** `host_resources` 없이 `PUT /nodes/n1`을 부른다
- **THEN** 200이고 `dedicated_cpus`는 `4-7` 그대로다

#### Scenario: 설정을 지운다

- **GIVEN** 고정된 VM이 없고 `reserved_memory_mib`가 2048인 노드
- **WHEN** `{"host_resources": {}}`가 든 스펙으로 부른다
- **THEN** 200이고 답의 스펙에 `host_resources`가 없다

#### Scenario: 모르는 칸

- **WHEN** `host_resources`에 정해지지 않은 칸을 넣어 부른다
- **THEN** 400 `invalid_request`이고 설정은 바뀌지 않는다

#### Scenario: 같은 설정을 다시 보낸다

- **GIVEN** `dedicated_cpus`를 `4-7`로 저장한 뒤 CPU 7이 오프라인이 된 노드
- **WHEN** 같은 `host_resources`를 담은 채 노드의 다른 칸만 바꾸는 `PUT /nodes/{key}`를 부른다
- **THEN** 호스트 자원 때문에 거절하지 않는다(저장된 값과 같으면 토폴로지·기능·도는 VM을 보지 않는다)

### Requirement: 루트 관리자만 호스트 자원을 바꾼다

API는 루트의 `cluster.admin`이 없는 사용자의 호스트 자원 설정 쓰기를 403으로 거절해야 한다(SHALL).

#### Scenario: 보기 권한만 있다

- **WHEN** 역할이 viewer인 사용자가 `reserved_memory_mib`를 2048로 바꾸려 한다
- **THEN** 403이다

### Requirement: CPU와 hugepages는 토폴로지를 알린 노드에만 정한다

API는 `reserved_cpus`·`dedicated_cpus`·`hugepages` 가운데 하나라도 바뀌는데 노드가 토폴로지를 알리지 않았으면, 설정을 모두 지우는 `{}`를 빼고
400 `invalid_host_resources`로 거절해야 한다(SHALL).

#### Scenario: 토폴로지가 없는 노드

- **WHEN** 토폴로지를 알리지 않은 노드에 `{"dedicated_cpus": "1"}`을 쓴다
- **THEN** 400 `invalid_host_resources`다

#### Scenario: 메모리만 바꾼다

- **GIVEN** 같은 노드
- **WHEN** `{"reserved_memory_mib": 2048}`을 쓴다
- **THEN** 200이다(CPU·hugepages 칸이 그대로면 토폴로지와 도는 VM을 보지 않는다)

#### Scenario: 위트니스

- **WHEN** 위트니스 노드에 호스트 자원을 정한다
- **THEN** 메모리만이어도 400 `invalid_host_resources`다

### Requirement: CPU 집합과 hugepages 예약은 노드의 구성에 맞아야 한다

API는 CPU·hugepages 칸이 바뀌는 쓰기에서 예약·전용 CPU가 온라인이 아니거나, 서로 겹치거나, 공유 CPU를 하나도 남기지 않거나, hugepages 예약이 없는
호스트 NUMA 노드를 가리키거나, 같은 자리를 두 번 적거나, 한 크기를 노드마다와 노드 전체로 섞으면 400 `invalid_host_resources`로 거절해야 한다(SHALL).

#### Scenario: 온라인이 아닌 CPU

- **GIVEN** 온라인 CPU가 0-7인 노드 `n1`
- **WHEN** `{"dedicated_cpus": "4-9"}`를 쓴다
- **THEN** 400이고 글은 `node "n1": dedicated_cpus 8-9 are not online CPUs of this node`다

#### Scenario: 겹친 집합과 남지 않은 공유 CPU

- **WHEN** 예약 `0-4`·전용 `4-7`을 쓰거나, 전용 `0-7`을 쓴다
- **THEN** 앞은 `reserved_cpus and dedicated_cpus overlap: 4`, 뒤는 `no shared CPUs left`가 든 글로 모두 400이다

#### Scenario: hugepages 예약

- **WHEN** 호스트 노드가 0뿐인 노드에 `host_node`가 1인 예약을 쓴다
- **THEN** 400이고 글에 `this node has no host NUMA node 1`이 있다
- **AND** 2M을 `host_node` 0과 노드 전체로 함께 적거나 같은 (크기, 호스트 노드)를 두 번 적어도 400이다

### Requirement: 도는 VM이 고정된 CPU는 전용 집합에서 빼지 않는다

API는 CPU·hugepages 칸이 바뀌어(설정을 지워 없어지는 것도 든다) 도는 VM이 고정된 CPU가 새 전용 집합 밖에 놓이면 409 `host_cpus_in_use`로 거절하고
`details.vms`에 그 VM의 이름을 실어야 한다(SHALL).

#### Scenario: 전용 집합을 줄인다

- **GIVEN** 전용 CPU가 4-7인 노드 `n1`에서 VM `db`가 CPU 4-5에 고정되어 돈다
- **WHEN** `{"dedicated_cpus": "6-7"}`을 쓴다
- **THEN** 409 `host_cpus_in_use`이고 `details.vms`는 `["db"]`다

#### Scenario: 설정을 지운다

- **GIVEN** 같은 VM이 돈다
- **WHEN** `{}`로 설정을 지운다
- **THEN** 409 `host_cpus_in_use`다(공유 VM이 그 CPU로 퍼지기 때문이다)

### Requirement: VM이 쓰는 것보다 적게 hugepages를 예약하지 않는다

API는 CPU·hugepages 칸이 바뀌는 쓰기에 적은 hugepages 예약이 이 노드의 VM이 쓰는 페이지보다 적으면 409 `hugepages_in_use`로 거절하고
`details.short`에 모자란 것을 실어야 한다(SHALL).

#### Scenario: 호스트 노드의 예약을 줄인다

- **GIVEN** 노드 `n1`의 VM이 호스트 노드 0에서 2M 페이지 128개를 쓴다
- **WHEN** 2M 100개를 `host_node` 0에 예약하는 설정을 쓴다
- **THEN** 409 `hugepages_in_use`이고 `details.short`는 `["2M@0: 100 reserved, 128 used"]`다

#### Scenario: 호스트 노드를 정하지 않은 예약

- **GIVEN** 노드의 VM들이 호스트 노드 0과 1에서 2M 페이지를 모두 합해 128개 쓴다
- **WHEN** 2M 100개를 `host_node` 없이 예약하는 설정을 쓴다
- **THEN** 409 `hugepages_in_use`이고 `details.short`는 `["2M: 100 reserved, 128 used"]`다(모든 호스트 노드의 합과 견준다)

#### Scenario: 크기를 설정에서 뺀다

- **WHEN** VM이 쓰는 크기의 예약을 설정에서 아예 뺀다
- **THEN** 이 까닭으로 거절하지 않는다(커널의 페이지 수를 줄이지 않는다)

### Requirement: force는 호스트 자원 검사 가운데 쓰는 중인 자원의 확인만 넘긴다

API는 `?force=true`면 `host_cpus_in_use`와 `hugepages_in_use`를 거절하지 않고 설정을 쓰고, 넘긴 까닭을 응답 머리 `orbivisor-warning`에 실어야 한다(SHALL).

#### Scenario: 고정된 VM이 있어도 줄인다

- **GIVEN** VM `db`가 CPU 4-5에 고정되어 돈다
- **WHEN** `PUT /nodes/n1?force=true`로 전용 집합을 `6-7`로 바꾼다
- **THEN** 200이고 `orbivisor-warning`에 `db (4-5)`가 있다

#### Scenario: 맞지 않는 설정

- **WHEN** `?force=true`로 온라인이 아닌 CPU를 적는다
- **THEN** 그대로 400 `invalid_host_resources`다

### Requirement: 모든 노드가 기능을 알릴 때만 새 값을 쓴다

API는 `reserved_memory_mib`를 새 값으로 바꾸는 쓰기는 기능 `host-reserve`를, CPU·hugepages 칸을 바꾸는 쓰기(설정을 모두 지우는 `{}`는 뺀다)는 기능
`numa`를 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 예약 메모리를 정한다

- **GIVEN** `host-reserve`를 알리지 않은 노드가 있다
- **WHEN** `reserved_memory_mib`를 4096으로 바꾼다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 지운다

- **GIVEN** 같은 클러스터
- **WHEN** `{}`로 설정을 지운다
- **THEN** 200이고 예약은 자동으로 돌아간다

#### Scenario: 섞인 판의 자동 예약

- **GIVEN** 같은 클러스터의, 예약 메모리를 정하지 않은 노드
- **WHEN** 이 판의 노드가 예약을 셈한다
- **THEN** 기능과 관계없이 자동 예약이 걸리고 출처는 `auto`다

### Requirement: 직접 정한 예약은 VM에 512 MiB를 남겨야 한다

API는 메모리를 알린 노드에 `reserved_memory_mib`를 새 값으로 쓸 때 그 값에 512를 더한 것이 보통 메모리(노드 메모리 − hugepages 풀)를 넘으면
400 `invalid_host_resources`로 거절해야 한다(SHALL).

#### Scenario: 경계

- **GIVEN** 메모리 16384 MiB이고 hugepages 풀이 없는 노드
- **WHEN** 15872와 15873을 차례로 쓴다
- **THEN** 앞은 받고, 뒤는 `leaves less than 512 MiB for VMs`가 든 글로 400이다

#### Scenario: 메모리를 아직 알리지 않은 노드

- **GIVEN** `status.memory_mib`가 0인 노드
- **WHEN** 예약을 쓴다
- **THEN** 16777216 MiB(16 TiB)까지 받고 그보다 크면 400이다

### Requirement: 바뀐 설정을 감사에 적는다

API는 호스트 자원 설정이 바뀌면 감사 설명에 노드 이름과 새 설정의 짧은 꼴을 적어야 한다(SHALL).

#### Scenario: 예약 메모리를 정한다

- **WHEN** 노드 `n1`의 `reserved_memory_mib`를 2048로 바꾼다
- **THEN** 감사 설명은 `node set n1 host_resources reserved_memory=2048MiB`다

#### Scenario: 여러 칸과 지우기

- **WHEN** 전용 `4-31`, 예약 `0-1`, 2M 1024개를 호스트 노드 0에 정한다
- **THEN** 설명에 `dedicated=4-31 reserved=0-1 hugepages=2M:1024@0`이 있다
- **AND** 설정을 지우면 `none`이고, 저장된 값과 같은 설정을 보내면 적지 않는다

### Requirement: 자동 예약은 노드 메모리에서 셈한다

스케줄러는 예약 메모리를 정하지 않은 노드의 호스트 예약을 `1024 MiB + 노드 메모리의 5 %`, `8192 MiB`, `노드 메모리의 25 %` 가운데 가장 작은 값으로
셈해야 한다(SHALL).

#### Scenario: 노드 크기마다

- **WHEN** 노드 메모리가 4096, 8192, 16384, 65536, 143360 MiB다
- **THEN** 자동 예약은 차례로 1024, 1433, 1843, 4300, 8192 MiB다

### Requirement: 노드에 정한 값이 자동 예약을 대신한다

스케줄러는 `reserved_memory_mib`가 있으면 0이어도 그 값을, 없으면 자동 값을 쓰되 보통 메모리를 넘지 않게 자르고, 위트니스의 예약은 0으로 보아야 한다(SHALL).

#### Scenario: 남기지 않는다

- **WHEN** `reserved_memory_mib`가 0이다
- **THEN** 호스트 예약은 0이고 출처는 `node`다

#### Scenario: hugepages 풀이 있는 노드

- **GIVEN** 메모리 16384 MiB 가운데 2M 풀이 2048 MiB이고 예약은 자동인 노드
- **WHEN** VM에 줄 수 있는 메모리를 셈한다
- **THEN** 14336 − 1843 = 12493 MiB다(풀과 예약을 따로 뺀다)

#### Scenario: 저장한 뒤 메모리가 줄었다

- **GIVEN** 메모리 16384 MiB인 노드에 그보다 큰 예약이 저장되어 있다
- **WHEN** 예약을 셈한다
- **THEN** 16384 MiB에서 멈추고 VM에 줄 수 있는 메모리는 0이다

### Requirement: 오버커밋 한도가 없어도 남은 메모리에서 예약을 뺀다

스케줄러는 설정 `overcommit`이 없는 클러스터에서도 노드의 남은 메모리를 호스트 예약을 뺀 값으로 셈해야 한다(SHALL).

#### Scenario: 한도가 없는 클러스터

- **GIVEN** 메모리 8192 MiB이고 예약이 자동(1433 MiB)이며 VM이 없는 노드
- **WHEN** 남은 메모리를 셈한다
- **THEN** 6759 MiB다
- **AND** 메모리가 모자라 라이브 마이그레이션이나 메모리 핫플러그를 409 `no_capacity`로 거절하는 글에 ` (after its 1433 MiB host reserve)`를 붙이고,
  예약이 0이면 붙이지 않는다

### Requirement: 노드는 시작할 때와 설정이 바뀔 때 hugepages를 예약한다

Linux 노드는 등록하기 전과 설정이 바뀐 검사 회차(5초)에, 적힌 예약 가운데 커널의 지금 수와 다른 것만 `nr_hugepages`에 써야 한다(SHALL).

#### Scenario: 호스트 노드를 정한 예약과 정하지 않은 예약

- **WHEN** 2M 1024개를 호스트 노드 1에, 또는 2M 2048개를 호스트 노드 없이 정한다
- **THEN** 앞은 `/sys/devices/system/node/node1/hugepages/hugepages-2048kB/nr_hugepages`에, 뒤는
  `/sys/kernel/mm/hugepages/hugepages-2048kB/nr_hugepages`에 그 수를 쓴다
- **AND** 이미 그 수면 쓰지 않는다

#### Scenario: 커널이 덜 잡았다

- **GIVEN** 600개를 예약했는데 풀이 512개인 노드
- **WHEN** 설정이 그대로인 채 검사가 이어진다
- **THEN** 다시 쓰지 않는다

#### Scenario: 예약을 설정에서 뺀다

- **WHEN** 설정에서 크기 하나를 빼거나 설정을 지운다
- **THEN** 그 크기의 커널 수를 그대로 둔다

#### Scenario: 설정을 읽지 못했다

- **WHEN** 검사 회차에 이 노드의 설정을 읽지 못한다
- **THEN** 그 회차는 건너뛰고 앞에 적용한 것을 되돌리지 않는다

### Requirement: 예약 CPU가 있으면 orbivisord를 거기에 고정한다

Linux 노드는 온라인인 예약 CPU가 있으면 orbivisord의 모든 스레드를 그 CPU에 고정하고, 예약이 없어지면 orbivisord가 뜰 때의 친화로 되돌려야 한다(SHALL).

#### Scenario: 예약을 정한다

- **WHEN** 도는 노드의 `reserved_cpus`를 `0-1`로 정한다
- **THEN** 다음 검사 회차에 orbivisord의 스레드가 CPU 0-1에서만 돈다

#### Scenario: 예약을 지운다

- **GIVEN** 관리자가 유닛의 `CPUAffinity=`로 orbivisord를 CPU 0-3에 좁혀 두었고, 예약 CPU 0에 고정된 상태다
- **WHEN** 예약을 지운다
- **THEN** CPU 0-3으로 되돌린다(뜰 때의 친화를 모르면 온라인 CPU 전체)

### Requirement: 고정이 없는 VM과 파일 복원 도우미는 orbivisord가 좁힌 친화를 물려받지 않는다

노드는 orbivisord가 예약 CPU로 좁혀져 있으면 고정이 없는 VM의 QEMU·swtpm과 파일 복원 도우미를 orbivisord가 뜰 때의 친화로 띄워야 한다(SHALL).

#### Scenario: 스스로 좁힌 때

- **GIVEN** CPU 0-7에서 뜬 orbivisord가 예약 CPU 0-1로 좁혀져 있다
- **WHEN** 파일 복원 도우미를 띄우거나, 예약을 지운 뒤 orbivisord가 풀리기 전에 고정이 없는 VM을 켠다
- **THEN** 띄운 프로세스의 친화는 CPU 0-7이다

#### Scenario: 좁히지 않은 때

- **WHEN** 예약 CPU가 없는 노드에서 고정이 없는 VM이나 파일 복원 도우미를 띄운다
- **THEN** 친화를 걸지 않아 orbivisord의 것을 그대로 물려받는다

### Requirement: orbivisord의 친화가 설정과 맞는지 알린다

노드는 지금 값 `live.affinity_ok`를 orbivisord의 친화가 온라인인 예약 CPU와 같을 때만, 예약이 없으면 뜰 때의 친화(모르면 온라인 CPU 전체)와 같을 때만 참으로
답해야 한다(SHALL).

#### Scenario: 예약과 다르다

- **GIVEN** 예약 CPU가 0인데 orbivisord가 온라인 CPU 전체에서 돈다
- **WHEN** 노드의 지금 값을 묻는다
- **THEN** `affinity_ok`는 거짓이다
- **AND** `orbivisorctl node topology <NODE> --live`는 `live: orbivisord does not run on the reserved CPUs`를 찍는다

#### Scenario: 고정한 뒤 밖에서 바뀌었다

- **GIVEN** 노드가 orbivisord를 예약 CPU 0-1에 고정했다
- **WHEN** 누가 `taskset`으로 orbivisord를 CPU 2-3으로 옮긴다
- **THEN** `affinity_ok`는 거짓이 되고, 온라인인 예약 CPU가 바뀌거나 orbivisord가 다시 시작할 때까지 노드는 되돌리지 않는다

### Requirement: 덜 된 호스트 준비를 경고로 알린다

Linux 노드는 호스트 자원 설정이 노드의 실제 상태와 어긋나거나 설정을 적용하지 못하면 토폴로지의 `warnings`에 까닭을 적어야 한다(SHALL).

#### Scenario: 전용 CPU가 떼어지지 않았다

- **GIVEN** 전용 CPU 4-5가 `isolcpus`에 없고 PID 1이 그 CPU에서 돌 수 있으며, 그 형제 스레드 0·1은 전용이 아니다
- **WHEN** 노드가 경고를 셈한다
- **THEN** `host processes may run on the dedicated CPUs 4-5; see the host preparation guide`와
  `the dedicated CPUs split SMT sibling groups 0,4 1,5`를 적는다

#### Scenario: 오프라인이 된 CPU

- **WHEN** 전용 CPU 7이 오프라인이다
- **THEN** `dedicated CPUs 7 are offline`을 적는다
- **AND** 예약과 전용이 온라인 CPU를 모두 덮으면 `no shared CPU is online`으로 시작하는 줄을 적는다

#### Scenario: 모자란 hugepages 예약

- **WHEN** 호스트 노드 0에 2M 600개를 정했는데 커널에 512개뿐이다
- **THEN** `node 0: 2M hugepages 600 wanted, 512 reserved`를 적는다
- **AND** `nr_hugepages`를 쓰지 못했으면 `cannot reserve 8 2M hugepages on node 7: `로 시작하는 줄을 다음에 적용할 때까지 남긴다

#### Scenario: orbivisord를 고정하지 못했다

- **WHEN** orbivisord를 예약 CPU 0-1에 고정하지 못한다
- **THEN** `cannot pin orbivisord to the reserved CPUs 0-1: `로 시작하는 줄을 적고 30초마다 다시 고정해 본다
- **AND** 고정되면 그 줄을 지운다

#### Scenario: 옛 systemd

- **GIVEN** systemd 241이고 cgroup에 `cpuset`이 있으며 VM 스코프를 쓰는 노드
- **WHEN** 호스트 자원 설정이 있다
- **THEN** 토폴로지의 `cpuset`은 거짓이고 `systemd 241 cannot limit VM scopes to CPUs`로 시작하는 줄을 적는다

### Requirement: 유닛이 orbivisord를 굶주림에서 지킨다

deb 패키지의 `orbivisord.service`는 `OOMScoreAdjust=-900`, `CPUWeight=1000`, `MemoryMin=256M`, `MemoryLow=512M`을 두어야 한다(SHALL).

#### Scenario: 설치한 유닛

- **WHEN** 패키지의 유닛 파일을 읽는다
- **THEN** 네 줄이 모두 있다

### Requirement: QEMU는 orbivisord의 OOM 점수를 물려받지 않는다

Linux 노드는 VM의 QEMU, 복제를 받는 QEMU, 파일 복원 도우미를 실행하기 전에 그 프로세스의 `oom_score_adj`를 0으로 되돌려야 한다(SHALL).

#### Scenario: VM을 켠다

- **GIVEN** `oom_score_adj`가 -900인 orbivisord
- **WHEN** VM의 QEMU를 띄운다
- **THEN** QEMU의 `oom_score_adj`는 0이다

#### Scenario: 되돌리지 못했다

- **WHEN** 점수 파일을 열거나 쓰지 못한다
- **THEN** 실패를 무시하고 프로세스를 띄운다

### Requirement: CLI는 준 칸만 바꾼다

CLI `orbivisorctl node resources <NODE>`는 노드를 읽어 준 옵션의 칸만 바꾼 설정을 읽은 판의 `If-Match`로 써야 한다(SHALL).

#### Scenario: 한 칸을 바꾼다

- **GIVEN** `reserved_cpus`가 `0-1`인 노드
- **WHEN** `--dedicated-cpus 4-31 --hugepages 2M:1024@0,1G:4`를 준다
- **THEN** 예약은 그대로이고 전용과 hugepages가 더해진다
- **AND** 빈 값(`--reserved-cpus ""`)은 그 칸을 뺀다

#### Scenario: 틀린 hugepages 예약

- **WHEN** `--hugepages 3M:1`이나 `--hugepages 2M:x`를 준다(꼴은 `SIZE:COUNT[@NODE]`이고 크기는 2M과 1G뿐이다)
- **THEN** `invalid --hugepages`가 든 오류로 끝나고 설정을 쓰지 않는다

#### Scenario: 예약 메모리

- **WHEN** `--reserved-memory 2048`, `--reserved-memory 0`, `--reserved-memory auto`를 준다
- **THEN** 차례로 2048, 0으로 정하고, 마지막은 칸을 빼 자동으로 돌린다
- **AND** `2G`나 `-1`은 명령을 보내지 않고 거절한다

#### Scenario: 모두 지운다

- **WHEN** `--clear`를 준다
- **THEN** `{}`를 보낸다
- **AND** `--clear`를 칸 옵션과 함께 주면 명령을 거절한다

#### Scenario: 옵션 없이 부른다

- **WHEN** 설정이 없는 노드에 옵션 없이 실행한다
- **THEN** 바꾸지 않고 `none`을 찍는다
- **AND** 설정이 있으면 `dedicated=4-31 reserved=0-1 hugepages=2M:1024@0 reserved_memory=2048MiB`처럼 정한 칸만 찍고 자동 예약의 값은 보이지 않는다

#### Scenario: JSON으로 받는다

- **WHEN** `-o json`을 주고 옵션 없이, 이어서 `--reserved-memory 2048`과 함께 실행한다
- **THEN** 앞은 `host_resources`만(설정이 없으면 `null`), 뒤는 바뀐 노드 전체를 JSON으로 찍는다

#### Scenario: 확인을 넘긴다

- **WHEN** `--force`를 주어 서버가 `orbivisor-warning`을 돌려준다
- **THEN** 표준 오류에 `warning: `과 그 글을 찍는다

### Requirement: 웹은 격자에서 누른 CPU를 고른 쪽의 목록에 넣고 뺀다

웹의 호스트 자원 설정 대화상자는 CPU 격자에서 누른 CPU가 고른 쪽(예약이나 전용)의 목록에 없으면 더하면서 다른 쪽 목록에서 빼고, 있으면 그 목록에서 빼야
한다(SHALL).

#### Scenario: 전용으로 옮긴다

- **GIVEN** 예약이 `0-1`, 전용이 `4-7`이고 고른 쪽이 전용이다
- **WHEN** 격자에서 CPU 1을 누른다
- **THEN** 전용 칸은 `1,4-7`, 예약 칸은 `0`이 된다

#### Scenario: 전용에서 뺀다

- **GIVEN** 전용이 `8-15`이고 고른 쪽이 전용이다
- **WHEN** 격자에서 CPU 8과 9를 누른다
- **THEN** 전용 칸은 `10-15`가 된다

#### Scenario: 고치는 중인 목록

- **GIVEN** 전용 칸에 `8-`까지만 적었다
- **WHEN** 격자에서 CPU 10을 누른다
- **THEN** 칸의 값은 `8-` 그대로이고 목록을 먼저 고치라는 오류가 그 칸에 보인다
- **AND** 칸을 고치면 오류가 사라진다

#### Scenario: 키보드로 움직인다

- **GIVEN** CPU 16개인 노드의 격자에서 첫 CPU에 초점이 있다
- **WHEN** 오른쪽 화살표를 누르고, 이어서 End를 누른다
- **THEN** 초점이 다음 CPU로, 이어서 마지막 CPU로 간다(Tab으로는 격자에 한 번만 멈춘다)

### Requirement: 웹은 저장하기 전에 설정을 검사한다

웹의 호스트 자원 설정 대화상자는 틀린 CPU 목록, 온라인이 아닌 CPU, 겹친 집합, 남지 않은 공유 CPU, 틀리거나 겹치거나 섞인 hugepages 예약, 1~9자리
숫자가 아닌 예약 메모리가 있으면 요청을 보내지 않고 그 칸에 오류를 보여야 한다(SHALL).

#### Scenario: 틀린 값

- **GIVEN** 온라인 CPU가 0-7인 노드
- **WHEN** 예약 `0-1`·전용 `1-3`을 적거나 예약 메모리에 `2G`나 `9999999999`를 적는다
- **THEN** 전용 칸이나 예약 메모리 칸에 오류가 보이고 저장되지 않는다
- **AND** VM에 512 MiB가 남는지는 미리 보지 않고 서버의 400으로 보인다

#### Scenario: 비운 예약 메모리

- **GIVEN** 메모리 16384 MiB인 노드
- **WHEN** 대화상자를 연다
- **THEN** 예약 메모리 칸은 비어 있고 도움말이 자동 값 1843 MiB를 보인다

#### Scenario: 토폴로지가 없는 노드

- **WHEN** 토폴로지를 알리지 않은 노드의 상세를 연다
- **THEN** 호스트 자원 설정 단추가 없다(루트 `cluster.admin`이 없을 때도 없다)

### Requirement: 웹은 남의 변경을 덮거나 묻지 않고 지우지 않는다

웹의 호스트 자원 설정 대화상자는 연 때의 판으로 저장하고, 모든 칸을 비워 설정을 지우게 되면 한 번 더 물은 뒤에만 보내야 한다(SHALL).

#### Scenario: 연 뒤에 다른 곳에서 바뀌었다

- **GIVEN** 판 5에서 대화상자를 열었고 그사이 노드가 판 6이 되었다
- **WHEN** 저장한다
- **THEN** `If-Match: 5`로 보내고, 서버의 412를 먼저 바뀌었다는 글로 보인다

#### Scenario: 모두 비웠다

- **WHEN** 모든 칸을 비우고 저장을 누른다
- **THEN** 요청을 보내지 않고 묻고, 다시 누르면 `{}`를 보낸다

#### Scenario: 지울 설정이 없다

- **GIVEN** 호스트 자원 설정이 없는 노드
- **WHEN** 모든 칸을 비운 채 저장을 누른다
- **THEN** 묻지도 보내지도 않고 대화상자를 닫는다

### Requirement: 웹은 막힌 자원을 보인 뒤 그래도 저장하게 한다

웹의 호스트 자원 설정 대화상자는 409 `host_cpus_in_use`나 `hugepages_in_use`를 받으면 막는 VM이나 모자란 예약을 보이고 단추를 `?force=true`로 다시 보내는
"그래도 저장"으로 바꿔야 한다(SHALL).

#### Scenario: 고정된 VM이 있다

- **GIVEN** VM `db`가 전용 CPU 8-9에 고정된 노드
- **WHEN** 전용 집합을 `10-15`로 줄여 저장한다
- **THEN** `db`가 보이고, "그래도 저장"을 누르면 `force=true`로 다시 보낸다
- **AND** 저장되면 응답의 `orbivisor-warning`을 알림으로 보인다

#### Scenario: 막힌 뒤 값을 고친다

- **WHEN** 409를 받은 뒤 칸을 고친다
- **THEN** 단추는 다시 보통 저장이 된다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 칸이 없으면 그대로 두고 빈 객체면 지운다 | `crates/orbivisor-api/src/numa.rs::host_resources_change` `crates/orbivisor-api/src/resources.rs::update_node` `crates/orbivisor-types/src/numa.rs::HostResources` `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` | 시험 |
| 루트 관리자만 호스트 자원을 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::update_node` | `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` | 시험 |
| CPU와 hugepages는 토폴로지를 알린 노드에만 정한다 | `crates/orbivisor-api/src/numa.rs::host_resources_change` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` | 시험 |
| CPU 집합과 hugepages 예약은 노드의 구성에 맞아야 한다 | `crates/orbivisor-types/src/numa.rs::HostResources` `crates/orbivisor-types/src/numa.rs::HostResourcesError` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `crates/orbivisor-types/src/numa.rs::host_resources_validate_against_the_topology` | 시험 |
| 도는 VM이 고정된 CPU는 전용 집합에서 빼지 않는다 | `crates/orbivisor-api/src/numa.rs::pinned_outside` `crates/orbivisor-api/src/numa.rs::pinned_conflict` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` | 시험 |
| VM이 쓰는 것보다 적게 hugepages를 예약하지 않는다 | `crates/orbivisor-api/src/numa.rs::hugepages_short` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` | 시험 |
| force는 호스트 자원 검사 가운데 쓰는 중인 자원의 확인만 넘긴다 | `crates/orbivisor-api/src/numa.rs::host_resources_change` `crates/orbivisor-api/src/resources.rs::UpdateNodeQuery` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` | 시험 |
| 모든 노드가 기능을 알릴 때만 새 값을 쓴다 | `crates/orbivisor-api/src/numa.rs::host_resources_change` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::HOST_RESERVE` `crates/orbivisor-types/src/overcommit.rs::host_reserve` | `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 직접 정한 예약은 VM에 512 MiB를 남겨야 한다 | `crates/orbivisor-types/src/overcommit.rs::check_host_reserve` `crates/orbivisor-types/src/overcommit.rs::MIN_VM_MEMORY_MIB` `crates/orbivisor-types/src/overcommit.rs::MAX_RESERVE_UNKNOWN_MIB` | `crates/orbivisor-types/src/overcommit.rs::a_set_host_reserve_must_leave_memory_for_vms` `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` | 시험 |
| 바뀐 설정을 감사에 적는다 | `crates/orbivisor-api/src/numa.rs::host_resources_change` `crates/orbivisor-types/src/numa.rs::HostResources` | `crates/orbivisor-api/tests/numa.rs::the_host_memory_reserve_is_checked_gated_and_shown` `crates/orbivisor-types/src/numa.rs::audit_and_privilege_helpers` | 시험 |
| 자동 예약은 노드 메모리에서 셈한다 | `crates/orbivisor-types/src/overcommit.rs::auto_host_reserve_mib` | `crates/orbivisor-types/src/overcommit.rs::the_automatic_host_reserve_grows_with_memory_and_is_capped` | 시험 |
| 노드에 정한 값이 자동 예약을 대신한다 | `crates/orbivisor-types/src/overcommit.rs::host_reserve` `crates/orbivisor-types/src/overcommit.rs::vm_memory_mib` `crates/orbivisor-types/src/overcommit.rs::normal_memory_mib` | `crates/orbivisor-types/src/overcommit.rs::host_reserve_is_automatic_unless_the_node_sets_one` | 시험 |
| 오버커밋 한도가 없어도 남은 메모리에서 예약을 뺀다 | `crates/orbivisor-api/src/scheduler.rs::small_memory_mib` `crates/orbivisor-api/src/scheduler.rs::memory_less_reserve_mib` `crates/orbivisor-api/src/scheduler.rs::reserve_note` `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::check_hotplug_memory` | `crates/orbivisor-api/src/scheduler.rs::the_host_reserve_comes_out_of_the_room_and_refusals_name_it` | 시험 |
| 노드는 시작할 때와 설정이 바뀔 때 hugepages를 예약한다 | `crates/orbivisord/src/topology.rs::reserve_hugepages` `crates/orbivisord/src/topology.rs::nr_hugepages` `crates/orbivisord/src/topology.rs::TopologyWatch` `crates/orbivisord/src/checks.rs::run_once` `crates/orbivisord/src/member.rs::start_inner` | `crates/orbivisord/src/topology.rs::reserves_hugepages_by_writing_nr_hugepages` `crates/orbivisord/src/topology.rs::the_watch_applies_settings_and_keeps_the_time_when_nothing_changes` `crates/orbivisord/src/checks.rs::the_topology_probe_waits_for_the_feature_and_applies_host_resources` | 시험 |
| 예약 CPU가 있으면 orbivisord를 거기에 고정한다 | `crates/orbivisord/src/topology.rs::TopologyWatch` `crates/orbivisord/src/topology.rs::pin_self` `crates/orbivisor-driver/src/affinity.rs::pin_tasks` `crates/orbivisor-driver/src/affinity.rs::remember_start` | — | 코드 |
| 고정이 없는 VM과 파일 복원 도우미는 orbivisord가 좁힌 친화를 물려받지 않는다 | `crates/orbivisor-driver/src/affinity.rs::unpinned_child` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu.rs::pin_child` `crates/orbivisor-driver/src/tpm.rs::start` `crates/orbivisor-driver/src/file_restore.rs::launch_qemu` | `crates/orbivisor-driver/src/affinity.rs::unpinned_children_get_the_start_affinity_only_when_opld_narrowed_itself` | 시험 |
| orbivisord의 친화가 설정과 맞는지 알린다 | `crates/orbivisord/src/topology.rs::live` `crates/orbivisord/src/topology.rs::LiveSource` `crates/orbivisord/src/topology.rs::TopologyWatch` `crates/orbivisorctl/src/numa.rs::node_topology` | `crates/orbivisord/src/topology.rs::live_values_are_read_per_host_node` | 시험 |
| 덜 된 호스트 준비를 경고로 알린다 | `crates/orbivisord/src/topology.rs::warnings` `crates/orbivisord/src/topology.rs::TopologyWatch` | `crates/orbivisord/src/topology.rs::warns_about_host_preparation` `crates/orbivisord/src/topology.rs::the_watch_applies_settings_and_keeps_the_time_when_nothing_changes` `crates/orbivisord/src/topology.rs::old_systemd_gets_no_allowed_cpus` | 시험 |
| 유닛이 orbivisord를 굶주림에서 지킨다 | `packaging/deb/orbivisord.service` | `packaging/tests/build-deb-test.sh` | 시험 (실기 미확인) |
| QEMU는 orbivisord의 OOM 점수를 물려받지 않는다 | `crates/orbivisor-driver/src/qemu.rs::reset_oom_score` `crates/orbivisor-driver/src/qemu.rs::reset_oom_child` `crates/orbivisor-driver/src/qemu.rs::spawn_detached` `crates/orbivisor-driver/src/qemu.rs::launch_receiver` `crates/orbivisor-driver/src/file_restore.rs::launch_qemu` | — | 코드 (실기 미확인) |
| CLI는 준 칸만 바꾼다 | `crates/orbivisorctl/src/numa.rs::node_resources` `crates/orbivisorctl/src/numa.rs::resources_body` `crates/orbivisorctl/src/numa.rs::parse_reserves` `crates/orbivisorctl/src/numa.rs::resources_text` `crates/orbivisorctl/src/numa.rs::ResourcesArgs` | `crates/orbivisorctl/src/numa.rs::node_resources_merge_the_given_fields` `crates/orbivisorctl/src/numa.rs::reserved_memory_sets_or_clears_the_host_reserve` `crates/orbivisorctl/src/numa.rs::node_resources_send_labels_as_a_map` | 시험 |
| 웹은 격자에서 누른 CPU를 고른 쪽의 목록에 넣고 뺀다 | `web/src/numa/NodeTopologySection.tsx::HostResourcesDialog` `web/src/numa/NodeTopologySection.tsx::CpuGrid` | `web/src/numa/numa.test.tsx` | 시험 |
| 웹은 저장하기 전에 설정을 검사한다 | `web/src/numa/numa.ts::resourcesTo` `web/src/numa/numa.ts::autoHostReserveMib` `web/src/numa/NodeTopologySection.tsx::HostResourcesDialog` | `web/src/numa/numa.test.tsx` | 시험 |
| 웹은 남의 변경을 덮거나 묻지 않고 지우지 않는다 | `web/src/numa/NodeTopologySection.tsx::HostResourcesDialog` | `web/src/numa/numa.test.tsx` | 시험 |
| 웹은 막힌 자원을 보인 뒤 그래도 저장하게 한다 | `web/src/numa/NodeTopologySection.tsx::HostResourcesDialog` | `web/src/numa/numa.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 64(설계 `docs/superpowers/specs/2026-11-19-numa-pinning-design.md` §7)가 `host_resources`의 예약·전용 CPU와 hugepages, 노드의 적용·경고, `node resources`를
    만들었다.
  - 계획 147(설계 `docs/superpowers/specs/2026-12-23-plan147-host-reserve-design.md`)이 예약 메모리와 자동 셈, 기능 `host-reserve`, 유닛의 보호 값과 QEMU의 OOM 점수
    되돌리기를 더했다.
- **실기 확인**: 계획 147의 실행 기록은 굶김 시험(`scripts/starvation-lab.py`) 실행을 남은 일로 적었다. 그래서 유닛의 보호와 OOM 점수 두 요구사항에만 "실기 미확인"을
  붙였다. 계획 64 설계는 호스트 노드가 둘 이상인 장비와 1G 페이지, SMT를 고정물·Mock 시험으로만 본다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 세 CPU 집합 — 토폴로지가 없는 노드(macOS·아직 알리지 않음)에는 설정을 줄 수 없다 — 예약 메모리만 바꾸는 것은 받는다(위트니스만 막는다).
  - 같은 절의 검증 목록 — 같은 (크기, 호스트 노드)를 두 번 주지 않음까지만 적었다 — 한 크기를 노드마다와 노드 전체로 섞는 것도 400이다.
  - `docs/guide/cluster.md` orbivisord가 보이는 경고 — 표에 없다 — 코드는 `no shared CPU is online …`과 `systemd … cannot limit VM scopes to CPUs …`도 적는다.
  - `docs/guide/cluster.md` OpenStack에서 오면 — 호스트 예약 메모리(`reserved_host_memory_mb`)에 해당하는 것은 없다 — `host_resources.reserved_memory_mib`와 자동 예약이
    있다(같은 안내서가 `--reserved-memory`를 소개한다).
  - `docs/guide/cluster.md` 한계 — 호스트 예약 메모리는 없다 — 위와 같다.
  - `docs/guide/capacity.md` 호스트 예약 "섞인 판" — 지우기(자동으로)는 늘 된다 — 기능은 보지 않지만 고정된 VM이 있으면 409 `host_cpus_in_use`로 막힐 수 있다.
  - `docs/guide/web-ui.md` NUMA 화면의 "호스트 자원 설정" 대화상자 — 예약 메모리 칸이 없고, 모두 비우면 설정을 지운다고만 적었다 — 예약 메모리 칸이 있고, 지우기 전에 한 번 묻는다.
  - `PUT /nodes/{key}`의 API 설명(`crates/orbivisor-api/src/resources.rs::update_node`) — 바꾸려면 모든 노드가 `numa`를 알고 토폴로지에 맞아야 한다 — 예약 메모리만
    바꾸면 `host-reserve`만 보고 토폴로지는 보지 않는다. 512 MiB 규칙은 설명에 없다.
  - CLI 도움말 `--reserved-memory`(`crates/orbivisorctl/src/numa.rs::ResourcesArgs`) — 자동은 1 GiB + 5 %, 8 GiB까지 — 노드 메모리의 25 % 상한도 있다.
  - 계획 147 설계 §2.1 검증(과 `check_host_reserve`의 주석) — 노드가 메모리를 알리지 않았으면 보지 않는다 — 16777216 MiB(16 TiB)를 넘으면 400이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 칸이 없으면 그대로 두고 빈 객체면 지운다: "모르는 칸", "같은 설정을 다시 보낸다". CPU와 hugepages는 토폴로지를 알린 노드에만 정한다: "위트니스".
  - VM이 쓰는 것보다 적게 hugepages를 예약하지 않는다: "호스트 노드를 정하지 않은 예약", "크기를 설정에서 뺀다".
  - force는 호스트 자원 검사 가운데 쓰는 중인 자원의 확인만 넘긴다: "맞지 않는 설정"과 `hugepages_in_use`를 넘기는 것.
  - 모든 노드가 기능을 알릴 때만 새 값을 쓴다: CPU·hugepages 칸의 `numa` 확인. `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 `host-reserve`를 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 예약 메모리의 409는 API 시험이 따로 본다.
  - 직접 정한 예약은 VM에 512 MiB를 남겨야 한다: 메모리를 모르는 노드의 정확한 경계(시험은 1048576을 받고 `u64::MAX`를 거절하는 것만 본다).
  - 바뀐 설정을 감사에 적는다: 같은 설정을 보내면 적지 않는 것.
  - 오버커밋 한도가 없어도 남은 메모리에서 예약을 뺀다: 409 `no_capacity`의 글에 예약이 붙는 것(시험은 붙일 글을 만드는 함수만 본다).
  - 노드는 시작할 때와 설정이 바뀔 때 hugepages를 예약한다: 등록 전 적용, "예약을 설정에서 뺀다", "설정을 읽지 못했다".
  - 고정이 없는 VM과 파일 복원 도우미는 orbivisord가 좁힌 친화를 물려받지 않는다: 시험은 친화를 고르는 함수만 본다. 띄운 프로세스의 친화는 코드로 확인했다.
  - orbivisord의 친화가 설정과 맞는지 알린다: CLI의 줄, "고정한 뒤 밖에서 바뀌었다"에서 되돌리지 않는 것.
  - 덜 된 호스트 준비를 경고로 알린다: 예약 CPU의 오프라인 줄, hugepages를 쓰지 못한 까닭이 경고로 남는 것, "orbivisord를 고정하지 못했다".
  - 유닛이 orbivisord를 굶주림에서 지킨다: 시험은 유닛 파일의 네 줄만 본다. 커널이 실제로 orbivisord를 지키는지는 보지 않는다.
  - CLI는 준 칸만 바꾼다: "옵션 없이 부른다"의 `none`, "JSON으로 받는다", "확인을 넘긴다". "틀린 hugepages 예약"은 값을 푸는 함수만 시험이 보고, 쓰지 않는 것은 코드로 확인했다.
  - 웹은 격자에서 누른 CPU를 고른 쪽의 목록에 넣고 뺀다: "전용으로 옮긴다".
  - 웹은 저장하기 전에 설정을 검사한다: `cluster.admin`이 없을 때 단추가 없는 것, 512 MiB 규칙을 미리 보지 않는 것.
  - 웹은 남의 변경을 덮거나 묻지 않고 지우지 않는다: "지울 설정이 없다". 웹은 막힌 자원을 보인 뒤 그래도 저장하게 한다: `hugepages_in_use`, "막힌 뒤 값을 고친다".
  - 이 스펙을 쓰고 검증하면서 시험을 돌리지 않았다.
- **다루지 않는 것**:
  - 노드의 토폴로지 읽기와 `GET /nodes/{key}/topology`·`GET /topology/usage`, `node topology`, 웹의 NUMA 탭과 예약 CPU를 권하는 줄 — `node-topology`.
  - VM을 전용 CPU·hugepages에 놓기, 공유 집합이 바뀐 뒤 도는 VM의 스레드 다시 고정, 공유 CPU가 비면 온라인 CPU 전체에서 돌리는 것, 기능 `numa` — `numa-pinning`.
  - 한도가 있을 때 배율보다 예약을 먼저 빼는 것, HA 비상 천장, 409 `overcommit_memory`·`overcommit_cpu`, 예약을 늘려 넘친 노드 — `overcommit`.
  - 한도가 없을 때 남은 메모리가 모자라면 막는 것 — 라이브 마이그레이션은 `live-migration`, 메모리 핫플러그는 `vm-hotplug`, 비우기는 `node-maintenance`, 최적 배치는 `optimal-placement`.
  - `GET /capacity`의 `host_reserve_mib`·`host_reserve_source` — `capacity`. 홈의 자원 줄·VM별 사용량 — `home-usage`, 노드별 현황 — `home-nodes`. HA 대비와 시뮬레이션 — `ha-simulation`.
  - `PUT /nodes/{key}`의 나머지 칸(주소·역할·유지보수·SDN·GPU)과 `If-Match` — `nodes`. 유지보수에 들어갈 때 같은 `force`가 넘기는 Ceph 확인 — `ceph-lifecycle`.
  - QEMU의 seccomp·사용자·스코프 — `qemu-isolation`. 로컬 디스크 복제를 받는 QEMU의 나머지 동작 — `local-replication`. 역할과 권한 — `permissions`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - `Q-269` 예약 CPU에 한 번도 고정하지 못한 채 예약을 지우면 고정하지 못한 경고가 남는다. 차이 대장에 있다.
  - `Q-324` 라이브 복원의 백업 도우미가 orbivisord의 OOM 점수(-900)를 되돌리지 않는다. 차이 대장에 있다. 도우미는 청크 캐시가 기본 256 MiB이고
    `[backup] serve_cache_mib`로 1048576 MiB까지 늘릴 수 있으며, 디스크를 다 옮길 때까지 돈다. 계획 147 설계에는 이름이 없어 의도인지 모른다(확신 중간).
  - swtpm·qemu-img처럼 작거나 짧은 다른 자식이 -900을 물려받는 것은 계획 147 설계 §2.2·§6이 받아들인 한계라 결함 의심에 넣지 않는다.
  - 결함 의심(중간): hugepages 예약에 상한이 없어 호스트 몫까지 가져갈 수 있다. 지금 동작 — API·CLI·웹 어디서도 페이지 수를 노드 메모리와 견주지 않고, 노드는 적힌 수를
    그대로 `nr_hugepages`에 쓴다. 풀이 노드 메모리에 가까워지면 호스트 예약은 남은 보통 메모리에서 잘려 자동 값보다 작아지고, 경고는 커널이 덜 잡은 수만 알린다. 의심하는 까닭 —
    예약 메모리는 512 MiB 규칙으로 막으면서 이쪽은 막지 않고, 안내서는 풀을 크게 잡으면 공유 VM의 메모리가 준다고만 한다. 커널이 실제로 얼마까지 잡는지는 보지 않았다.
    앵커 — `crates/orbivisor-types/src/numa.rs::HostResources`, `crates/orbivisord/src/topology.rs::reserve_hugepages`, `crates/orbivisor-types/src/overcommit.rs::host_reserve`.
  - 결함 의심(중간): 예약 메모리만 있는 설정을 지울 때 고정된 VM 때문에 막힐 수 있다. 지금 동작 — `force`로 전용 집합을 지운 뒤에도 VM은 기록된 CPU에 고정된 채 돈다. 그 노드에 예약
    메모리만 정했다가 `{}`나 `--reserved-memory auto`로 되돌리면 전용 집합이 바뀌지 않는데도 409 `host_cpus_in_use`다. 의심하는 까닭 — 계획 147의 Review Focus 3은 메모리만 바뀐
    `PUT`이 CPU·hugepages 검사를 건너뛴다고 하고, 예약 메모리를 정하거나 바꾸는 쪽은 실제로 건너뛴다. 앵커 — `crates/orbivisor-api/src/numa.rs::host_resources_change`.
  - 결함 의심(중간): `force`로 넘긴 것이 감사에 남지 않는다. 지금 동작 — 감사 설명은 새 설정만 적고, 확인을 넘겼다는 것과 걸린 VM은 응답 머리에만 있다. 감사의 경로에도 `?force=true`가
    없다. 의심하는 까닭 — 같은 요청의 같은 `force`로 Ceph 확인을 넘기거나 노드 비우기를 `force`로 부르면 감사에 적는다. 앵커 —
    `crates/orbivisor-api/src/numa.rs::host_resources_change`, `crates/orbivisor-api/src/resources.rs::update_node`, `crates/orbivisor-api/src/drain.rs::drain_node`.
  - 의문(중간): 예약 메모리의 512 MiB 규칙은 노드가 지금 알린 hugepages 풀로만 본다. 메모리 16384 MiB이고 풀이 없는 노드에 예약 8192 MiB와 2M 4096개를 한 번에 쓰면 받지만, 커널이 다
    잡으면 VM 몫은 0이다. 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-types/src/overcommit.rs::check_host_reserve`.
  - 의문(중간, 대장 `Q-342`): 로컬 디스크 복제를 받는 QEMU와 라이브 복원의 백업 도우미는 친화를 다시 걸지 않아, orbivisord가 좁혀져 있으면 예약 CPU에서만 돈다. 파일 복원 도우미는 다시 걸고 안내서도 QEMU가
    예약 CPU에 갇히지 않는다고 하지만, 둘 다 vCPU가 없고 예약 CPU는 호스트와 Orbivisor의 몫이라 의도일 수 있다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::launch_receiver`,
    `crates/orbivisor-driver/src/backup_serve.rs::start_backup_serve`.
  - `Q-403`(주인은 `placement-scoring`) 한도가 없으면 `GET /placement`의 `mem_use_pct`는 예약을 빼지 않은 노드 메모리로 나누고 `mem_total_mib`는 예약을 뺀다. 차이 대장에 있다.
  - 의문(낮음): 파일 복원 도우미는 공유 집합이 아니라 orbivisord가 뜰 때의 친화를 받아 전용 CPU에서도 돌 수 있다. 안내서는 전용 CPU에 전용 VM의 스레드만 돈다고 하지만, 호스트 준비
    (`CPUAffinity=`나 `isolcpus`)를 마친 노드에서는 뜰 때의 친화에 전용 CPU가 들지 않는다. 앵커 — `crates/orbivisor-driver/src/file_restore.rs::launch_qemu`,
    `crates/orbivisor-driver/src/affinity.rs::unpinned_child`.
