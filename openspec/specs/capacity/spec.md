# capacity

> 기준 main `79184548` (2026-12-27) · 도메인 placement · 계보 계획 75, 81, 86, 147 · 안내서 `docs/guide/capacity.md#용량-예측`

## Purpose

노드와 클러스터의 CPU·메모리·스토리지가 얼마나 할당되고 쓰이는지 지금 값으로 보여 주고(`GET /capacity`), 지표 기록의 추세로 언제 가득 차는지
예측한다(`GET /forecast`). 운영자가 API·CLI·웹의 용량 계획 화면으로 보고, 가득 찰 날이 가까우면 경보 `capacity_runway`가 알린다. 모두 읽기만 한다.

## Requirements

### Requirement: 용량은 온라인 노드가 모두 기능을 알 때만 답한다

API는 `GET /capacity`를 루트 `cluster.read`가 있는 요청에만 답하고, 온라인 노드 가운데 `operator-dashboard`를 알리지 않은 노드가 있으면 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 켜진 옛 노드가 있다

- **GIVEN** 온라인 노드 `old`가 `operator-dashboard`를 알리지 않는다
- **WHEN** 관리자가 `GET /capacity`를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `old`가 있다

#### Scenario: 꺼진 옛 노드만 있다

- **WHEN** 기능을 모르는 노드가 오프라인이다
- **THEN** 200이다

#### Scenario: 권한이 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403이다

### Requirement: 자리 잡은 VM은 QEMU가 떠 있는 노드에 센다

API는 단계가 시작·실행·정지 중·옮기는 중인 VM의 스펙 vCPU와 메모리만 `status.node`의 노드에 더해 `vcpus_allocated`·`allocated_mib`로, 그 가운데
실행 중인 것을 `vcpus_running`으로, 공유 CPU 정책인 것을 `vcpus_shared`로 답해야 한다(SHALL).

#### Scenario: 여러 단계의 VM

- **GIVEN** 노드 `a`에 실행 중 2 vCPU·2048 MiB, 정지 중 4 vCPU·1024 MiB, 시작 중 2 vCPU·512 MiB VM이 있고, 꺼진 VM과 실패한 VM도 하나씩 있다
- **WHEN** `GET /capacity`를 부른다
- **THEN** `a`의 `vcpus_allocated`는 8, `vcpus_running`은 2, `allocated_mib`는 3584다

#### Scenario: 옮기는 중인 VM

- **WHEN** VM이 라이브 마이그레이션 중이다
- **THEN** 원본 노드(`status.node`)에만 센다

### Requirement: 만든 VM은 전원과 상관없이 센다

API는 템플릿이 아닌 모든 VM을 전원과 단계에 상관없이 `status.node`의 노드에 더해 `vcpus_defined`·`defined_mib`로 답하고, 합에는 온라인 노드의 VM과
속한 노드가 없는 VM(아직 노드가 없거나 그 노드가 클러스터에서 사라진 것)만 넣어야 한다(SHALL).

#### Scenario: 꺼진 VM과 노드가 없는 VM

- **GIVEN** 온라인 노드 `a`에 켜진 1 vCPU·512 MiB와 꺼진 1 vCPU·256 MiB, 온라인 노드 `b`에 꺼진 1 vCPU·256 MiB와 실패한 2 vCPU·1024 MiB, 오프라인 노드에
  꺼진 1 vCPU·4096 MiB, 노드가 없는 1 vCPU·2048 MiB VM이 있다
- **WHEN** 용량을 센다
- **THEN** `vcpus_defined`는 `a`가 2, `b`가 3, 오프라인 노드가 1이고 합은 6이다
- **AND** 합의 `defined_mib`는 4096이고, 합의 `vcpus_allocated`는 1 그대로다

#### Scenario: 템플릿

- **GIVEN** 8 vCPU·16384 MiB 템플릿과 1 vCPU·512 MiB VM이 있다
- **WHEN** 용량을 센다
- **THEN** `vcpus_defined`는 1, `defined_mib`는 512다

### Requirement: 오버커밋 비율은 같은 몫끼리 나눈다

API는 CPU의 `overcommit`을 공유 정책 VM의 vCPU ÷ (스레드 − 예약 − 전용), 메모리의 `overcommit`을 hugepages를 쓰지 않는 VM의 할당 ÷ (노드 메모리 −
hugepages 풀)로 답하고, 나눌 공유 스레드나 노드 메모리가 0이면 그 칸을 빼야 한다(SHALL).

#### Scenario: 예약·전용 CPU와 hugepages가 있는 노드

- **GIVEN** 스레드 8개 가운데 예약 1·전용 4, 메모리 16384 MiB 가운데 2M 풀 1024 MiB인 노드에 전용 2 vCPU·512 MiB(hugepages) VM과 공유 6 vCPU·2048 MiB VM이
  돈다
- **WHEN** 용량을 센다
- **THEN** CPU `overcommit`은 6 ÷ 3 = 2.0, 메모리 `overcommit`은 2048 ÷ 15360이다

#### Scenario: 큰 hugepages 풀

- **GIVEN** 메모리 65536 MiB 가운데 1G 풀이 32768 MiB인 노드에 보통 메모리 40960 MiB VM이 돈다
- **WHEN** 용량을 센다
- **THEN** 메모리 `overcommit`은 1.25다

#### Scenario: 호스트 예약

- **WHEN** 노드에 호스트 예약이 있다
- **THEN** 예약은 `host_reserve_mib`와 `host_reserve_source`에 따로 싣고 메모리 `overcommit`의 나누는 값에서는 빼지 않는다

### Requirement: 전용 CPU·hugepages·NUMA는 도는 VM의 기록으로 센다

API는 잡힌 전용 CPU(`dedicated_used`), hugepages 크기마다의 쓴 페이지, NUMA 노드마다의 고정된 vCPU와 묶인 메모리를 그 노드에서 도는 VM이 켤 때 남긴 배치
기록에서 세야 한다(SHALL).

#### Scenario: NUMA 노드 1에 고정된 VM

- **GIVEN** CPU 4~7이 전용이고 2M 풀 512개가 NUMA 노드 1에 있으며, 512 MiB 전용 VM이 CPU 4·5와 노드 1에 놓였다
- **WHEN** 용량을 센다
- **THEN** `dedicated_used`는 2, hugepages는 `total` 512·`used` 256이다
- **AND** `numa[1]`의 `dedicated_used`는 `4-5`, `pinned_vcpus`는 2이고 `numa[0]`의 `pinned_vcpus`는 0이다

#### Scenario: 토폴로지를 모르는 노드

- **WHEN** 노드가 CPU 구성을 알리지 않았다
- **THEN** 그 노드의 `numa` 칸이 없다

### Requirement: 사용률과 사용 메모리는 리더의 부하 요약에서 온다

API는 노드의 `use_pct`와 `used_mib`를 배치 부하 요약의 1분 CPU 사용률과 사용 메모리로 채우고, 요약을 받지 못하면 그 칸만 비우고 나머지는 답해야 한다(SHALL).

#### Scenario: 노드 하나만 부하를 안다

- **GIVEN** 스레드 8개인 노드 `a`의 1분 CPU 사용률이 25.0 %, 사용 메모리가 6000 MiB이고 노드 `b`의 부하는 모른다
- **WHEN** 용량을 센다
- **THEN** `a`의 `use_pct`는 25.0이고 `b`의 `use_pct`는 없다
- **AND** 합의 `use_pct`는 아는 노드만 스레드 수로 가중 평균한 25.0이다

#### Scenario: 리더에 묻지 못한다

- **WHEN** 리더가 답하지 않는다
- **THEN** 200이고 `use_pct`·`used_mib`가 모두 없다

### Requirement: 합은 온라인 노드와 공유 풀만 더한다

API는 위트니스를 답에서 빼고 오프라인 노드는 `nodes`에 싣되, `totals`에는 온라인 노드의 값과 공유 풀만 더하고 속한 노드가 없는 VM은 `vcpus_defined`와
`defined_mib`에만 더해야 한다(SHALL).

#### Scenario: 오프라인 노드와 위트니스

- **GIVEN** 온라인 노드 `a`(스레드 8)·`b`(스레드 4), 오프라인 노드 `c`(스레드 16), 온라인 위트니스 `w`가 있다
- **WHEN** 용량을 센다
- **THEN** `nodes`는 `a`, `b`, `c` 차례고 `w`는 없다
- **AND** `totals.nodes`는 2, `totals.cpu.threads`는 12다

### Requirement: 로컬 풀은 노드마다, 공유 풀은 한 번 센다

API는 로컬 풀을 그 풀을 쓰게 한 노드마다(풀의 `nodes`가 비었으면 모든 노드), 공유 풀을 클러스터에서 한 번만 싣고, 풀마다 `used_bytes`를 전체 − 남음,
`provisioned_bytes`를 볼륨 크기의 합으로 답해야 한다(SHALL).

#### Scenario: 씬 프로비저닝

- **GIVEN** 로컬 풀 `local`이 노드 `a`에서 100 GiB 가운데 40 GiB 남았고 50 GiB 볼륨 셋이 있다
- **WHEN** 용량을 센다
- **THEN** `a`의 `local`은 `used_bytes` 60 GiB, `provisioned_bytes` 150 GiB, `volumes` 3이다

#### Scenario: 볼륨이 없고 준비되지 않은 노드

- **GIVEN** 풀 `local`의 `nodes`가 비었고, 노드 `b`에는 그 풀의 볼륨이 없으며 풀이 준비되지 않았다
- **WHEN** 용량을 센다
- **THEN** `b`에도 `local` 줄이 있고 `ready`는 `false`, `volumes`는 0이다

#### Scenario: 두 노드가 쓰는 공유 풀

- **GIVEN** NFS 풀 `nas`를 두 노드가 쓰고 하나만 준비됐다. 준비된 노드는 1000 GiB 가운데 900 GiB가 남았다고 알리고 볼륨은 300 GiB와 200 GiB다
- **WHEN** 용량을 센다
- **THEN** `shared_pools`에 `nas`가 한 번 나오고 `used_bytes` 100 GiB, `provisioned_bytes` 500 GiB, `nodes_ready` 1, `nodes` 2다
- **AND** 풀 상태에 전체·남음이 있으면 노드가 알린 값 대신 그것을 쓴다

### Requirement: 같은 장치의 풀은 디스크 하나로 센다

API는 준비된 로컬 풀을 노드가 알린 장치로 묶어 `disks`에 디스크마다 한 번만 세고, 장치를 알리지 않은 풀은 `pool:<풀 이름>`으로 따로 세야 한다(SHALL).

#### Scenario: 루트 파일시스템의 풀 셋

- **GIVEN** 38 GiB 파일시스템 하나(`dev:64768`, 남음 32 GiB)에 dir 풀 `local`·`lk78`과 백업 풀 `bk`가 있다
- **WHEN** 용량을 센다
- **THEN** 노드의 `disks`는 하나고 `total_bytes` 38 GiB, `used_bytes` 6 GiB, `pools`는 `bk`, `lk78`, `local`이다
- **AND** 합의 `disk_total_bytes`는 38 GiB, `disks`는 1이고, 풀마다 더한 `total_bytes`는 114 GiB다

#### Scenario: 볼륨의 실제 사용

- **GIVEN** 한 풀의 볼륨 셋 가운데 둘이 실제 사용 1 GiB와 0.5 GiB를 알렸고 하나는 모른다
- **AND** 노드가 그 풀 자체의 사용을 2 GiB로 알렸다
- **WHEN** 용량을 센다
- **THEN** 그 풀과 디스크의 `volumes_used_bytes`는 1.5 GiB(모르는 볼륨은 0)이고 풀의 `data_bytes`는 2 GiB다

#### Scenario: 백업이 VM 디스크와 같은 디스크에 있다

- **WHEN** 백업 풀과, 백업 풀이 아니거나 볼륨이 있는 풀이 같은 장치에 있다
- **THEN** 그 디스크의 `backups_shared`는 `true`다
- **AND** 볼륨이 없는 백업 풀이 다른 장치에 혼자 있으면 그 칸이 없다

#### Scenario: 여러 백엔드

- **GIVEN** 같은 thin pool의 LVM-thin 풀 둘(`lvm-thin:vg/tp`), ZFS 풀(`zfs:tank/vm`), 장치를 모르는 풀 `old`가 있다
- **WHEN** 용량을 센다
- **THEN** 디스크는 `lvm-thin:vg/tp`(풀 2), `pool:old`, `zfs:tank/vm`으로 나뉜다

### Requirement: 입력이 같으면 앞 결과를 다시 준다

API 노드는 상태 머신 리비전과 노드마다의 CPU 사용률·사용 메모리가 앞 요청과 같으면 용량을 다시 세지 않고 둔 결과를 답해야 한다(SHALL).

#### Scenario: 두 번 부른다

- **WHEN** 바뀐 것 없이 `GET /capacity`를 두 번 부른다
- **THEN** 두 답이 같다
- **AND** 그 사이 2 vCPU VM이 켜지면 다음 답의 `vcpus_allocated`가 2 늘어난다

### Requirement: CLI는 용량을 노드 표·공유 풀 표·한도 줄로 보인다

CLI의 `capacity`는 노드마다 한 줄(`NODE`·`ONLINE`·`SHARED`·`OVERCOMMIT`·`DEDICATED`·`CPU`·`MEMORY`·`MEM USED`·`STORAGE`)과 공유 풀 표를 보이고, 한도가 있으면
노드마다 할당과 할당 가능의 줄을 더해야 한다(SHALL).

#### Scenario: 노드 한 줄

- **GIVEN** 스레드 16(예약 2·전용 4), 공유 vCPU 18, 메모리 65536 MiB(hugepages 풀 8192), 할당 40960 MiB(hugepages 8192), 로컬 풀 둘(각 1 TiB, 프로비저닝 각
  512 GiB)인 노드
- **WHEN** `capacity`를 실행한다
- **THEN** `SHARED`는 `18/10`, `OVERCOMMIT`은 `x1.80`, `MEMORY`는 `32.0GiB/56.0GiB`, `STORAGE`는 `1.0TiB/2.0TiB`다
- **AND** 모르는 비율·사용률·사용 메모리와 풀이 없는 노드의 `STORAGE`는 `-`다
- **AND** `STORAGE`는 풀마다의 합이라 디스크 하나에 있는 풀 여럿의 전체를 겹쳐 센다

#### Scenario: 한도 줄

- **GIVEN** 설정 `overcommit`이 있고 `svc01`이 할당 가능 32 vCPU 가운데 3을 쓴다
- **WHEN** `capacity`를 실행한다
- **THEN** `svc01: vCPU allocated 3 / 32 (8 threads × 4.0, cluster)`로 시작하는 줄이 있고, 넘친 노드의 줄은 ` — over (cpu)`처럼 끝난다

#### Scenario: 한도를 권한다

- **WHEN** 답의 `overcommit_suggested`가 `true`다
- **THEN** `overcommit limits are off`로 시작해 `overcommit preview`를 권하는 줄을 보인다

### Requirement: 예측은 온라인 노드가 모두 기능을 알 때만 답한다

API는 온라인 노드 가운데 기능 `capacity-forecast`를 알리지 않은 노드가 있으면 `GET /forecast`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 켜진 옛 노드

- **GIVEN** 온라인 노드 `old`가 `capacity-forecast`를 알리지 않는다
- **WHEN** `GET /forecast`를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `old`가 있다

#### Scenario: 그 노드가 꺼졌다

- **WHEN** `old`가 오프라인이 된 뒤 다시 부른다
- **THEN** 200이고 `partial.unsupported`는 `["old"]`다

### Requirement: 예측은 볼 수 있는 풀만 답한다

API는 `GET /forecast`에 루트 `cluster.read`를 요구하고, 요청자가 볼 수 없는 풀은 `pools`와 `partial.unknown_pools` 모두에서 빼야 한다(SHALL).

#### Scenario: 클러스터 읽기만 가진 사용자

- **GIVEN** 풀 `local`(기록 있음)과 `nowhere`(준비된 노드 없음)가 있고, 사용자는 루트에 `cluster.read`만 물려받지 않게 받았다
- **WHEN** 그 사용자가 `GET /forecast`를 부른다
- **THEN** 200이고 `pools`와 `partial.unknown_pools`가 모두 비어 있으며 클러스터 추세는 그대로 있다
- **AND** 관리자에게는 `pools` 한 줄과 `unknown_pools` `["nowhere"]`가 보인다

#### Scenario: 권한이 없거나 로그인하지 않았다

- **WHEN** 루트 `cluster.read`가 없는 사용자와 로그인하지 않은 요청이 차례로 부른다
- **THEN** 각각 403과 401이다

### Requirement: 예측의 창과 비율은 정한 값만 받는다

API는 `window`가 14, 28, 56, 91이 아니거나 `vcpu_ratio`가 0보다 크고 64 이하인 수가 아니면 400 `invalid_request`로 거절하고, `window`가 없으면 28일을 써야
한다(SHALL).

#### Scenario: 범위 밖

- **WHEN** `?window=30`, `?vcpu_ratio=0`, `?vcpu_ratio=65`, `?other=1`로 부른다
- **THEN** 모두 400이다

#### Scenario: 기본값

- **WHEN** 매개변수 없이 부른다
- **THEN** `window_days`는 28이다

### Requirement: 하루 값은 가장 바쁜 6시간 칸이다

예측은 UTC 하루의 6시간 칸 넷 가운데 셋 이상 아는 날만, 사용(CPU·메모리 RSS·풀 사용·데이터 파일 시스템 사용)은 칸 평균의 최대로, 수준(할당·프로비저닝)은 칸 최대의 최대로 값을 매기고
모르는 날은 0으로 채우지 않아야 한다(SHALL).

#### Scenario: 칸을 접는다

- **GIVEN** 하루 네 칸의 평균이 1, 3, 2, 1이고 최대가 5, 4, 9, 2다
- **WHEN** 하루 값을 낸다
- **THEN** `pool_used`와 `fs_used`는 평균 중 가장 큰 3이고 `pool_prov`는 최대 중 가장 큰 9다
- **AND** 두 칸만 아는 날은 값이 없고, 최대가 없는 칸은 평균을 쓴다

#### Scenario: 창

- **WHEN** 창이 28일이다
- **THEN** 오늘을 뺀 앞 28일만 보고 `daily`에 28줄을 싣는다

### Requirement: 가득 차는 날은 관찰한 기간의 세 배 안에서만 답한다

예측은 하루 값에 맞춘 최소제곱 직선이 기준의 80 %와 100 %에 닿는 날을 `warn_at`과 `full_at`으로, 양쪽 80 % 예측 구간의 두 끝이 기준에 닿는 날을 `full_range`로
답하되, 아는 날 수의 세 배(상한 365일)를 넘는 날은 답하지 않아야 한다(SHALL).

#### Scenario: 하루에 10씩 느는 자원

- **GIVEN** 28일 동안 하루 10씩 늘어 오늘의 직선 값이 500이고 기준이 1000이다
- **WHEN** 예측한다
- **THEN** 상태는 `ok`, `horizon_days`는 84, `warn_at`은 30일 뒤, `full_at`은 50일 뒤다
- **AND** 잡음이 없으므로 `full_range`의 두 끝도 50일 뒤다

#### Scenario: 너무 먼 날

- **GIVEN** 28일 기록에서 하루 1씩 늘어 오늘의 직선 값이 500이고 100일 뒤에 기준 600에 닿는다
- **WHEN** 예측한다
- **THEN** 상태는 `beyond_horizon`이고 `full_at`과 `full_range`가 없다
- **AND** 지금 값 499가 이미 기준의 80 %(480)를 넘었으므로 `warn_at`도 없다

#### Scenario: 80 %에 닿는 날만 앞날 안에 있다

- **GIVEN** 28일 기록에서 하루 5씩 늘어 오늘의 직선 값이 500이고 기준이 1000이다
- **WHEN** 예측한다
- **THEN** 가득 차는 날(100일 뒤)은 84일 밖이라 상태는 `beyond_horizon`이고, `warn_at`은 60일 뒤로 답한다

### Requirement: 상태는 자료의 양과 추세로 정한다

예측은 아는 날이 7일보다 적으면 `insufficient_data`, 기준이 0이면 `no_baseline`, 지금 값(`current` — 창에서 가장 최근에 아는 하루 값)이 기준 이상이면
`already_full`, 늘지 않으면 `no_growth`, 가득 차는 날이 있되 아는 날이 14일보다 적으면 `low_confidence`로 답해야 한다(SHALL).

#### Scenario: 6일, 7일, 13일, 14일

- **GIVEN** 하루 10씩 늘어 10일 뒤에 기준 600에 닿는 자원
- **WHEN** 아는 날이 6, 7, 13, 14일이다
- **THEN** 상태는 차례로 `insufficient_data`(`days_needed` 1), `low_confidence`, `low_confidence`, `ok`다

#### Scenario: 늘지 않는다

- **GIVEN** 28일을 알아 앞날이 84일이다
- **WHEN** 기울기가 0 이하이거나, 그 84일 동안 늘어도 기준의 1 %보다 적다
- **THEN** `no_growth`이고 날짜가 없다

#### Scenario: 이미 가득이거나 기준이 없다

- **WHEN** 지금 값이 1201이고 기준이 1000이다
- **THEN** 줄고 있어도 `already_full`이다
- **AND** 기준이 0이면 `no_baseline`이다

#### Scenario: 오늘 가득 찼다

- **WHEN** 어제까지 기준 아래이던 자원이 오늘 처음 기준을 넘었다
- **THEN** 끝나지 않은 오늘은 창에 들지 않으므로 그날의 예측은 아직 `already_full`이 아니다

#### Scenario: 흔들리는 추세

- **WHEN** 결정 계수(`r2`)가 0.3보다 낮다
- **THEN** 상태는 그대로 두고 `unsteady`를 `true`로 한다

### Requirement: 클러스터 예측은 VM 수요의 합이다

API는 클러스터 추세를 노드마다 그 노드가 주인인 VM의 기록을 6시간 칸끼리 더한 값으로 내고, 답한 노드 가운데 하나라도 모르는 칸은 모름으로 두되 창 안에 등록한
노드의 등록 전 칸은 0으로 세야 한다(SHALL).

#### Scenario: 두 노드의 메모리

- **GIVEN** 두 노드의 VM 메모리 수요가 하루 2 MiB와 3 MiB씩 늘고, 한 노드의 호스트 몫이 50 MiB다
- **WHEN** 클러스터 메모리를 예측한다
- **THEN** 기울기는 하루 5 MiB이고 지금 값에는 호스트 몫 50 MiB가 들어 있다

#### Scenario: 창 안에 더한 노드와 꺼져 있던 노드

- **GIVEN** 28일 창에서 한 노드의 처음 2일 기록이 비었다
- **WHEN** 그 노드가 그 사이에 등록됐다
- **THEN** 앞 칸을 0으로 세어 28일을 모두 쓴다
- **AND** 창 전에 등록한 노드라면 그 2일은 모름이라 26일만 쓴다

#### Scenario: 옮긴 VM

- **WHEN** VM의 주인이 다른 노드이거나 VM을 지웠다
- **THEN** 이 노드에 기록이 남아 있어도 지난 칸까지 이 노드의 수요에 넣지 않는다
- **AND** `nodes`의 줄은 VM 수요가 아니라 그 노드가 잰 기록 그대로라 VM을 옮기면 값이 뛸 수 있다

#### Scenario: 전용 CPU와 hugepages를 쓰는 VM

- **GIVEN** 한 노드의 6시간 칸에 공유 VM `a`(할당 2 vCPU·2048 MiB, CPU 50 %, RSS 1000 MiB)와 `b`(1 vCPU·1024 MiB, 100 %, 500 MiB), 전용 CPU와 hugepages를
  쓰는 VM(2 vCPU·512 MiB, 100 %, 300 MiB)의 기록이 있다
- **WHEN** 수요를 더한다
- **THEN** 바쁜 코어는 2.0, 할당은 3 vCPU·3072 MiB로 `a`와 `b`만 세고, 실제 메모리는 셋을 모두 더한 1800 MiB다

#### Scenario: 할당 기록이 없던 칸

- **GIVEN** 사용 기록은 28일이 있고 할당은 업그레이드한 뒤 10일만 기록됐다
- **WHEN** 예측한다
- **THEN** 사용 추세의 `days_used`는 28이고 할당 추세의 `days_used`는 10이다

### Requirement: 사용과 기준은 같은 몫끼리 견준다

API는 공유 정책 VM의 바쁜 코어를 공유 스레드와, 노드 CPU를 예약만 뺀 스레드와, 메모리 사용을 hugepages 풀을 뺀 노드 메모리와, 할당 메모리를 거기서 호스트 예약까지 뺀
값과, 풀의 사용과 프로비저닝을 그 풀의 전체와 견줘야 한다(SHALL).

#### Scenario: 예약·전용 CPU와 hugepages가 있는 노드

- **GIVEN** 스레드 8(예약 1·전용 4), 메모리 8192 MiB(hugepages 풀 2048)인 노드의 CPU가 50 %, 잰 사용 메모리가 5000 MiB다
- **WHEN** 노드를 예측한다
- **THEN** CPU는 4.0 / 7.0, 메모리는 2952 / 6144다

#### Scenario: 온라인 노드의 합

- **GIVEN** 스레드 16(예약 2·전용 4)·65536 MiB(풀 8192)인 노드와 스레드 8·32768 MiB인 노드가 켜져 있고, 큰 노드 하나는 꺼져 있다
- **WHEN** 비율 2로 클러스터 기준을 센다
- **THEN** CPU 18, 메모리 90112 MiB, 할당 vCPU 36이고 꺼진 노드는 들지 않는다

#### Scenario: 호스트 예약

- **GIVEN** 메모리 8192 MiB, 호스트 예약 1433 MiB이고 hugepages 풀이 없는 노드 하나다
- **WHEN** 메모리 배율 없이 예측한다
- **THEN** 실제 메모리의 기준은 8192, 할당 메모리의 기준은 6759다

#### Scenario: 풀과 데이터 파일시스템

- **GIVEN** 마지막으로 알린 풀 전체가 1000 MiB이고, 사용은 하루 10 MiB씩 늘며 프로비저닝은 2000 MiB다
- **WHEN** 예측한다
- **THEN** 두 추세의 기준은 1000이고, 사용은 `ok`, 프로비저닝은 `already_full`이다
- **AND** 노드의 `data_fs`는 마지막으로 아는 파일시스템 전체를 기준으로 하고, 전체를 모르는 풀은 `insufficient_data`다

### Requirement: 질의로 준 비율은 설정의 CPU·메모리 배율을 모두 대신한다

API는 `vcpu_ratio`가 있으면 설정 `overcommit`의 배율(노드별 덮어쓰기 포함)을 쓰지 않고, 할당 vCPU의 기준을 공유 스레드 × 그 비율로, 할당 메모리의 기준을 배율 없이 보통
메모리 − 호스트 예약으로 세어 `ratio_source`를 `query`로 답해야 한다(SHALL).

#### Scenario: 설정보다 질의가 먼저다

- **GIVEN** 스레드 4개·메모리 8192 MiB(호스트 예약 1433)인 노드 하나이고, 설정의 CPU 배율은 8.0, 메모리 배율은 0.5, 그 노드의 CPU 덮어쓰기는 2.0이다
- **WHEN** `?vcpu_ratio=2`로 부른다
- **THEN** `ratio_source`는 `query`, 할당 vCPU 기준은 8, 할당 메모리 기준은 6759 MiB다
- **AND** 비율 없이 부르면 할당 메모리 기준은 3379.5 MiB(`overcommit`)이고, 실제 메모리 기준은 어느 쪽이든 8192 MiB다

### Requirement: 읽지 못한 노드와 풀을 따로 알린다

API는 기록을 답하지 않은 노드를 `partial.unreachable`, 예측을 모르는 노드를 `partial.unsupported`, 기록을 물은 노드 가운데 하나라도 답하지 못했거나 물을 노드가
없는 풀을 `partial.unknown_pools`에 싣고, 노드가 빠졌으면 클러스터 추세의 `ok`를 `low_confidence`로 낮춰야 한다(SHALL).

#### Scenario: 닿지 않는 노드와 꺼진 노드

- **GIVEN** 켜졌지만 닿지 않는 노드 `peer`, 꺼진 노드 `off`, 준비된 노드가 없는 풀 `nowhere`가 있다
- **WHEN** `GET /forecast`를 부른다
- **THEN** `partial`은 `unreachable` `["off", "peer"]`, `unsupported` `[]`, `unknown_pools` `["nowhere"]`다
- **AND** 14일 이상 자료로 가득 차는 날이 나온 클러스터 CPU의 상태는 `low_confidence`고, 노드 줄은 답한 노드만 있다

#### Scenario: 기록을 끈 노드

- **WHEN** 노드가 지표 기록을 껐다
- **THEN** 그 노드는 `unreachable`에 든다

### Requirement: 로컬 풀의 예측은 노드마다 한 줄이다

API는 노드 로컬 풀을 준비되고 켜져 있으며 기록을 아는 노드마다 한 줄씩, 공유 풀은 그런 노드 하나의 기록으로 한 줄만 답해야 한다(SHALL).

#### Scenario: 두 노드의 로컬 풀과 공유 풀

- **GIVEN** 켜진 노드 둘, 꺼진 노드 하나, 기록을 모르는 노드 하나가 로컬 풀 `local`과 NFS 풀 `nfs`를 준비했다
- **WHEN** 예측한다
- **THEN** `local`은 켜진 두 노드에 묻고 `nfs`는 이 API 노드 하나에만 묻는다

### Requirement: 같은 창의 예측은 15분 동안 다시 세지 않는다

API 노드는 창마다 예측을 15분 동안 두고, 채우는 동안 온 요청은 그 결과를 기다리게 하며, 비율만 다르면 기록을 다시 묻지 않고 할당 추세만 다시 맞춰야
한다(SHALL).

#### Scenario: 다른 비율로 다시 묻는다

- **GIVEN** 설정 `overcommit`이 없고, 비율 없이(기본 4) 받은 28일 창의 예측이 있다
- **WHEN** 15분 안에 `?window=28&vcpu_ratio=8`로 부른다
- **THEN** 노드에 기록을 다시 묻지 않고 할당 vCPU 기준만 두 배가 되며 CPU 추세는 같다
- **AND** `?window=14`는 처음이므로 다시 묻는다

### Requirement: 경보 capacity_runway는 믿을 만한 추세가 days 안에 찰 때 울린다

리더는 켜진 `capacity_runway` 규칙이 있으면 28일 창의 예측을 1시간마다 받아(실패하면 5분 뒤 다시), 고른 자원이 `already_full`이거나 `ok`이고 80 % 구간의 이른 끝이
`days`일보다 가까우면 클러스터·노드·풀마다 경보를 울려야 한다(SHALL).

#### Scenario: 기본 자원

- **GIVEN** `resources`가 비었고 `days`는 30이다. 클러스터 메모리는 `ok`이고 이른 끝이 25일 뒤·가득이 40일 뒤, 클러스터 CPU는 `low_confidence`이고 이른 끝이
  3일 뒤, 노드 `n1` 메모리의 이른 끝은 45일 뒤다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 실제 셋(`cpu`·`memory`·`pool_used`)만 보고 클러스터 경보가 `cluster memory may be full in 40 days`로 시작하는 `detail`과 `value` 40으로 울린다
- **AND** `n1`은 울리지 않는다

#### Scenario: 할당 자원과 노드 거르기

- **WHEN** `resources`에 `vcpus_alloc`을 적었고 그 추세가 `already_full`이다
- **THEN** `cluster vcpus_alloc is already full`로 울린다
- **AND** 규칙의 `nodes`에 노드를 적으면 그 노드만 보고 클러스터와 풀은 보지 않는다

#### Scenario: 흔들리는 추세

- **GIVEN** `unsteady`인 풀 사용이 30일 안에 찬다고 나왔다
- **WHEN** 지금 사용이 기준의 50 %다
- **THEN** 울리지 않고, 85 %면 울린다

#### Scenario: 여러 노드의 로컬 풀

- **GIVEN** 로컬 풀 `local`이 `n2`에서만 16일 뒤 가득 찬다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 풀 경보는 하나고 대상 노드는 `n2`, `detail`에 `pool local on n2 used`가 있다

#### Scenario: 한 대상에서 여러 자원이 찬다

- **WHEN** 클러스터 CPU는 이미 가득이고 클러스터 메모리는 40일 뒤 가득 찬다고 나와 둘 다 조건에 든다
- **THEN** 클러스터 경보는 하나고 `detail`은 두 문구를 `; `로 이은 글, `value`는 가장 이른 쪽의 0이다

### Requirement: 예측에서 빠진 대상의 경보는 그대로 둔다

리더는 예측을 아직 받지 못했거나 대상이 예측의 `partial`에 들었으면(`unreachable`·`unsupported`의 노드, 그런 노드가 있는 예측의 클러스터, `unknown_pools`의 풀) 울리던
`capacity_runway` 경보를 풀지 않아야 한다(SHALL).

#### Scenario: 노드 하나가 잠깐 답하지 않는다

- **GIVEN** 클러스터 경보가 울리고 있다
- **WHEN** 다음 예측의 `unreachable`에 `n2`가 있다
- **THEN** 클러스터와 `n2`의 경보는 그대로고, 답한 `n1`의 경보는 새로 판정한다

#### Scenario: 풀만 읽지 못했다

- **WHEN** `unknown_pools`에 `ceph`만 있다
- **THEN** `ceph`의 경보만 그대로 두고 클러스터는 새로 판정한다

### Requirement: capacity_runway 규칙은 모든 노드가 기능을 알 때만 받는다

API는 `capacity-forecast`를 알리지 않은 노드가 하나라도 있으면(오프라인 포함) `capacity_runway` 규칙의 저장을 409 `cluster_upgrading`으로, `days`가 1~365를 벗어나면
400으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** 노드 하나가 `capacity-forecast`를 알리지 않는다
- **WHEN** `{"kind": "capacity_runway", "days": 14}` 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 값의 범위

- **WHEN** `days`를 0이나 366으로 보낸다
- **THEN** 거절되고, 빼면 30이다
- **AND** 모르는 자원 `disk`도 거절된다

#### Scenario: 조건 트리에 넣는다

- **WHEN** `any` 조건 안에 `capacity_runway`를 넣은 규칙을 저장한다
- **THEN** 규칙 하나로 따로 두라는 메시지(`keep it as its own rule`)로 거절된다

### Requirement: CLI는 예측을 자원마다 한 줄로 보인다

CLI의 `forecast`는 클러스터 자원 넷, 노드마다 다섯(`data_fs` 포함), 풀마다 둘(`used`·`provisioned`)을 지금 값·기준·하루 증가·주의·가득(80 % 구간)·상태의 줄로 보이고
빠진 노드와 풀을 그 아래에 적어야 한다(SHALL).

#### Scenario: 표의 값

- **GIVEN** 클러스터 CPU가 `ok`이고 흔들리며, 할당 메모리는 하루 512 MiB씩 늘고 늦은 끝이 없다
- **WHEN** `forecast`를 실행한다
- **THEN** CPU의 `FULL (80% RANGE)`는 `2024-11-06 (2024-11-03 ~ 2024-11-13)` 꼴이고 `STATUS`는 `ok (unsteady)`다
- **AND** 할당 메모리의 하루 증가는 `+512.0MiB`, 구간의 끝은 `later`다

#### Scenario: 창과 비율

- **WHEN** 옵션 없이 실행한다
- **THEN** `window=28`만 보내고, `--vcpu-ratio`를 줄 때만 `vcpu_ratio`를 보낸다

### Requirement: 용량 계획 화면은 예측을 범위와 창으로 보인다

웹의 `/capacity-planning`은 기본으로 예측 탭을 열어 범위(클러스터·노드·풀)와 창·비율을 고르게 하고, 창을 바꾸는 동안 앞 답을 그대로 보이며, 409 `cluster_upgrading`이면
업그레이드 안내를 보여야 한다(SHALL).

#### Scenario: 범위와 창을 바꾼다

- **WHEN** 범위를 `node-b`의 로컬 풀로, 창을 91일로 바꾼다
- **THEN** 풀의 사용과 디스크 할당 두 자원만 보이고 `window=91`로 다시 묻는다
- **AND** 답이 올 때까지 앞 차트가 남고 "Refreshing…"이 보인다

#### Scenario: 만약의 비율

- **GIVEN** 서버가 `ratio_source`를 알린다
- **WHEN** 비율을 8로 고른다
- **THEN** `vcpu_ratio=8`로 묻고, 설정은 그대로라는 안내를 보인다

#### Scenario: 빠진 노드와 읽지 못한 답

- **WHEN** 답의 `partial.unreachable`이 `["node-c"]`다
- **THEN** 예측을 보이면서 `Nodes not answering: node-c`를 함께 적는다
- **AND** 예측이 403으로 거절되면 다시 묻지 않고 오류를 보인다

#### Scenario: 노드를 읽을 권한이 없다

- **WHEN** 노드를 읽을 권한이 없는 사용자가 메뉴를 연다
- **THEN** 메뉴에 용량 계획이 없다

#### Scenario: 디스크를 나눠 쓰는 풀

- **WHEN** 고른 로컬 풀이 그 노드에서 다른 풀과 디스크 하나를 나눠 쓴다
- **THEN** `GET /capacity`로 읽은 다른 풀의 이름과 디스크 전체 크기를 한 줄로 알리고, 용량을 읽지 못하면 그 줄만 없다

#### Scenario: 전원 탭

- **WHEN** 모든 노드가 `dpm`을 안다
- **THEN** 넷째 탭으로 전원(`?tab=power`)이 있다
- **AND** 모르는 노드가 하나라도 있으면 그 탭이 없고 `?tab=power`는 예측 탭을 연다

### Requirement: HA 대비 탭은 리더의 판정을 노드마다 한 줄로 보인다

웹의 `/capacity-planning?tab=ha`는 `GET /ha/readiness`를 15초마다 물어, N+1 판정 띠와 노드마다 그 노드가 죽을 때의 판정·HA VM 수·옮길 수·못 켤 수·넘치는 노드·남는 메모리를 한
줄로 보여야 한다(SHALL).

#### Scenario: 노드 하나를 펼친다

- **GIVEN** `node-b`가 죽으면 HA VM 하나를 켤 곳이 없고, `node-a`가 죽으면 `node-b`의 메모리가 넘친다
- **WHEN** 탭을 열고 `node-b` 줄을 펼친다
- **THEN** 띠는 `If node-b fails, 1 HA VM can't restart`, `node-b`의 판정은 `Short`, `node-a`의 판정은 `At risk`다
- **AND** `node-b`의 장애 하나만 `readiness: false`로 `POST /simulate`에 물어 VM마다 옮겨 갈 노드나 못 켜는 까닭을 보인다

#### Scenario: 새 판정이 나온다

- **GIVEN** `?tab=ha&node=node-b`로 열어 `node-b`가 펼쳐져 있다
- **WHEN** 다음 답의 `computed_at`이 바뀌었다
- **THEN** 앞 결과를 그대로 보인 채 `node-b`의 장애를 다시 묻고, `computed_at`이 같으면 다시 묻지 않는다

#### Scenario: 판정이 없거나 낡았다

- **WHEN** 답에 `readiness`가 없다
- **THEN** 표 대신 리더가 아직 판정하지 않았다는 안내를 보인다
- **AND** `stale`이 `true`면 판정과 함께 낡았다는 표시를 붙인다

### Requirement: 용량 계획 화면은 시뮬레이션을 읽기로만 돌린다

웹의 용량 계획 화면은 HA 대비 탭에서 펼친 노드와 시뮬레이션 탭의 상황 카드·단계 편집을 `POST /simulate`로만 묻고, 채우지 않은 단계는 보내지 않아야 한다(SHALL).

#### Scenario: 상황 카드를 누른다

- **WHEN** "What if a node fails?" 카드를 누른다
- **THEN** 지금 클러스터에서 고른 노드의 `fail` 단계를 `readiness: true`, `use_load: true`로 보내고 결과를 문장으로 보인다

#### Scenario: 빈 단계

- **WHEN** VM 더하기 단계의 메모리를 비운 채 돌린다
- **THEN** 요청을 보내지 않고 잘못을 알린다

#### Scenario: 바쁜 서버

- **GIVEN** HA 대비 탭에서 노드 하나를 펼쳤다
- **WHEN** 첫 답이 429 `simulation_busy`이고 다음 답이 503이다
- **THEN** 429는 잠시 뒤 다시 묻고 503은 다시 시도 단추와 함께 까닭을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 용량은 온라인 노드가 모두 기능을 알 때만 답한다 | `crates/orbivisor-api/src/dashboard.rs::get_capacity` `crates/orbivisor-api/src/dashboard.rs::require_dashboard` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/dashboard.rs::physical_topology_follows_the_chain_and_caches_until_the_input_changes` | 시험 |
| 자리 잡은 VM은 QEMU가 떠 있는 노드에 센다 | `crates/orbivisor-types/src/capacity.rs::placed_on` `crates/orbivisor-types/src/capacity.rs::node_capacity` | `crates/orbivisor-types/src/capacity.rs::matches_the_web_capacity_widget` `crates/orbivisor-api/tests/dashboard.rs::capacity_counts_vcpus_memory_and_thin_provisioning` | 시험 |
| 만든 VM은 전원과 상관없이 센다 | `crates/orbivisor-types/src/capacity.rs::build` `crates/orbivisor-types/src/capacity.rs::totals` | `crates/orbivisor-types/src/capacity.rs::defined_counts_every_vm_whatever_its_power_state` `crates/orbivisor-types/src/capacity.rs::templates_are_not_allocated_cpu_or_memory` | 시험 |
| 오버커밋 비율은 같은 몫끼리 나눈다 | `crates/orbivisor-types/src/capacity.rs::node_capacity` `crates/orbivisor-types/src/capacity.rs::normal_overcommit` | `crates/orbivisor-types/src/capacity.rs::reserved_dedicated_and_hugepages` `crates/orbivisor-types/src/capacity.rs::memory_overcommit_leaves_out_the_hugepage_pool` | 시험 |
| 전용 CPU·hugepages·NUMA는 도는 VM의 기록으로 센다 | `crates/orbivisor-types/src/capacity.rs::node_capacity` | `crates/orbivisor-types/src/capacity.rs::reserved_dedicated_and_hugepages` | 시험 |
| 사용률과 사용 메모리는 리더의 부하 요약에서 온다 | `crates/orbivisor-api/src/dashboard.rs::get_capacity` `crates/orbivisor-api/src/score.rs::status` `crates/orbivisor-types/src/capacity.rs::totals` | — | 코드 |
| 합은 온라인 노드와 공유 풀만 더한다 | `crates/orbivisor-types/src/capacity.rs::build` `crates/orbivisor-types/src/capacity.rs::totals` | `crates/orbivisor-types/src/capacity.rs::matches_the_web_capacity_widget` | 시험 |
| 로컬 풀은 노드마다, 공유 풀은 한 번 센다 | `crates/orbivisor-types/src/capacity.rs::node_capacity` `crates/orbivisor-types/src/storage.rs::pool_listed_on` `crates/orbivisor-types/src/capacity.rs::build` | `crates/orbivisor-types/src/capacity.rs::thin_provisioning_local_and_shared_pools` `crates/orbivisor-types/src/capacity.rs::shared_pool_prefers_the_pool_status` | 시험 |
| 같은 장치의 풀은 디스크 하나로 센다 | `crates/orbivisor-types/src/capacity.rs::disks_of` `crates/orbivisor-types/src/capacity.rs::totals` | `crates/orbivisor-types/src/capacity.rs::pools_on_one_filesystem_are_one_disk` `crates/orbivisor-types/src/capacity.rs::pools_on_different_filesystems_are_separate_disks` `crates/orbivisor-types/src/capacity.rs::mixed_backends_group_by_their_backing_device` | 시험 |
| 입력이 같으면 앞 결과를 다시 준다 | `crates/orbivisor-api/src/dashboard.rs::Memo` `crates/orbivisor-api/src/dashboard.rs::get_capacity` | `crates/orbivisor-api/src/dashboard.rs::memo_keeps_the_value_while_the_key_stays` `crates/orbivisor-api/tests/dashboard.rs::capacity_counts_vcpus_memory_and_thin_provisioning` | 시험 |
| CLI는 용량을 노드 표·공유 풀 표·한도 줄로 보인다 | `crates/orbivisorctl/src/cli.rs::capacity` `crates/orbivisorctl/src/cli.rs::capacity_node_row` `crates/orbivisorctl/src/cli.rs::capacity_limit_line` | `crates/orbivisorctl/src/cli.rs::capacity_rows` `crates/orbivisorctl/src/cli.rs::capacity_limit_lines_read_allocated_over_allocatable` | 시험 |
| 예측은 온라인 노드가 모두 기능을 알 때만 답한다 | `crates/orbivisor-api/src/forecast.rs::get_forecast` `crates/orbivisor-types/src/node.rs::CAPACITY_FORECAST` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_needs_every_online_node_upgraded` | 시험 |
| 예측은 볼 수 있는 풀만 답한다 | `crates/orbivisor-api/src/forecast.rs::get_forecast` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_needs_cluster_read_and_hides_pools` | 시험 |
| 예측의 창과 비율은 정한 값만 받는다 | `crates/orbivisor-api/src/forecast.rs::get_forecast` `crates/orbivisor-types/src/forecast.rs::WINDOWS` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_sums_demand_and_reads_nodes_and_pools` | 시험 |
| 하루 값은 가장 바쁜 6시간 칸이다 | `crates/orbivisor-types/src/forecast.rs::fold_daily` `crates/orbivisor-api/src/forecast.rs::compute` `crates/orbivisor-api/src/forecast.rs::node_forecast` | `crates/orbivisor-types/src/forecast.rs::days_fold_the_busiest_cell_and_need_three_of_four` `crates/orbivisor-types/src/forecast.rs::cells_come_from_an_hour6_column` `crates/orbivisor-types/src/forecast.rs::missing_and_nan_days_are_skipped` | 시험 |
| 가득 차는 날은 관찰한 기간의 세 배 안에서만 답한다 | `crates/orbivisor-types/src/forecast.rs::fit` | `crates/orbivisor-types/src/forecast.rs::a_known_line_gives_exact_days` `crates/orbivisor-types/src/forecast.rs::dates_beyond_three_times_the_observation_are_refused` | 시험 |
| 상태는 자료의 양과 추세로 정한다 | `crates/orbivisor-types/src/forecast.rs::fit` | `crates/orbivisor-types/src/forecast.rs::data_boundaries_6_7_13_14` `crates/orbivisor-types/src/forecast.rs::flat_and_shrinking_are_no_growth` `crates/orbivisor-types/src/forecast.rs::already_full_wins_over_the_line` `crates/orbivisor-types/src/forecast.rs::steps_and_spikes_are_unsteady` `crates/orbivisor-types/src/forecast.rs::missing_and_nan_days_are_skipped` | 시험 |
| 클러스터 예측은 VM 수요의 합이다 | `crates/orbivisor-api/src/forecast.rs::cluster_forecast` `crates/orbivisord/src/metrics/history.rs::demand` | `crates/orbivisor-api/src/forecast.rs::demands_add_up_per_cell` `crates/orbivisord/src/metrics/history.rs::demand_sums_the_owned_vms_once` | 시험 |
| 사용과 기준은 같은 몫끼리 견준다 | `crates/orbivisor-types/src/forecast.rs::node_baseline` `crates/orbivisor-types/src/forecast.rs::cluster_baseline` `crates/orbivisor-api/src/forecast.rs::node_forecast` `crates/orbivisor-api/src/forecast.rs::compute` | `crates/orbivisor-api/src/forecast.rs::hugepages_and_dedicated_threads_are_counted_on_both_sides` `crates/orbivisor-types/src/forecast.rs::baselines_use_shared_threads_and_normal_memory` `crates/orbivisor-api/tests/forecast.rs::the_forecast_ratio_defaults_to_the_overcommit_setting` `crates/orbivisor-api/tests/forecast.rs::the_forecast_sums_demand_and_reads_nodes_and_pools` | 시험 |
| 질의로 준 비율은 설정의 CPU·메모리 배율을 모두 대신한다 | `crates/orbivisor-api/src/forecast.rs::effective` `crates/orbivisor-api/src/forecast.rs::cached` `crates/orbivisor-api/src/forecast.rs::with_ratio` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_ratio_defaults_to_the_overcommit_setting` | 시험 |
| 읽지 못한 노드와 풀을 따로 알린다 | `crates/orbivisor-api/src/forecast.rs::compute` `crates/orbivisor-types/src/forecast.rs::lower_if_partial` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_sums_demand_and_reads_nodes_and_pools` | 시험 |
| 로컬 풀의 예측은 노드마다 한 줄이다 | `crates/orbivisor-api/src/metrics_history.rs::pool_readers` | `crates/orbivisor-api/src/metrics_history.rs::the_forecast_reads_a_local_pool_on_every_node_and_a_shared_pool_once` | 시험 |
| 같은 창의 예측은 15분 동안 다시 세지 않는다 | `crates/orbivisor-api/src/forecast.rs::cached` `crates/orbivisor-api/src/forecast.rs::with_ratio` `crates/orbivisor-api/src/forecast.rs::with_limits` | `crates/orbivisor-api/src/forecast.rs::the_cache_keeps_fifteen_minutes` `crates/orbivisor-api/src/forecast.rs::a_ratio_refits_only_the_vcpu_trends` `crates/orbivisor-api/tests/forecast.rs::the_forecast_sums_demand_and_reads_nodes_and_pools` | 시험 |
| 경보 capacity_runway는 믿을 만한 추세가 days 안에 찰 때 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::runway_forecast` `crates/orbivisor-api/src/alerts/engine.rs::runway_left` | `crates/orbivisor-api/src/alerts/engine.rs::runway_findings_fire_only_on_confident_or_full_trends_within_the_days` `crates/orbivisor-api/src/alerts/engine.rs::an_unsteady_trend_fires_only_above_the_warn_line` `crates/orbivisor-api/src/alerts/engine.rs::a_local_pool_on_several_nodes_gives_one_alert_naming_the_node` `crates/orbivisor-api/tests/alerts.rs::capacity_runway_fires_for_a_pool_filling_within_the_days` | 시험 |
| 예측에서 빠진 대상의 경보는 그대로 둔다 | `crates/orbivisor-api/src/alerts/engine.rs::runway_unknown` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule_keeping` | — | 코드 |
| capacity_runway 규칙은 모든 노드가 기능을 알 때만 받는다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::CapacityRunway` `crates/orbivisor-types/src/alert/tree.rs` | `crates/orbivisor-api/tests/alerts.rs::capacity_default_rules_are_added_once_after_every_node_knows_capacity_forecast` `crates/orbivisor-types/src/alert.rs::capacity_conditions` | 시험 |
| CLI는 예측을 자원마다 한 줄로 보인다 | `crates/orbivisorctl/src/cli.rs::forecast` `crates/orbivisorctl/src/cli.rs::forecast_rows` | `crates/orbivisorctl/src/cli.rs::forecast_rows_show_values_dates_and_status` | 시험 |
| 용량 계획 화면은 예측을 범위와 창으로 보인다 | `web/src/capacity/CapacityPlanningPage.tsx` `web/src/capacity/ForecastTab.tsx` `web/src/capacity/api.ts::useForecast` `web/src/layout/nav.ts::pageVisible` | `web/src/capacity/CapacityPlanningPage.test.tsx` `web/src/capacity/PowerTab.test.tsx` | 시험 |
| HA 대비 탭은 리더의 판정을 노드마다 한 줄로 보인다 | `web/src/capacity/HaTab.tsx::HaTab` `web/src/capacity/api.ts::useHaReadiness` `web/src/capacity/parts.tsx::ComputedAt` | `web/src/capacity/CapacityPlanningPage.test.tsx` | 시험 |
| 용량 계획 화면은 시뮬레이션을 읽기로만 돌린다 | `web/src/capacity/api.ts::simulate` `web/src/capacity/api.ts::useStepPreview` `web/src/capacity/ScenarioTab.tsx` `web/src/capacity/model.ts` | `web/src/capacity/CapacityPlanningPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 75(설계 `docs/superpowers/specs/2026-11-26-operator-dashboard-design.md` §3.3)가 `GET /capacity`와 CLI `capacity`를 만들었다. 할당 셈은 그때의 웹 용량 위젯과 같은
    규칙이다.
  - 계획 81(설계 `docs/superpowers/specs/2026-12-01-capacity-forecast-design.md`)이 할당 기록, `GET /forecast`, `capacity_runway`, `/capacity-planning`을 만들었다. 리뷰에서
    사용과 기준을 같은 몫끼리 견주게 하고, 기준 0을 `no_baseline`으로, 빠진 예측의 클러스터 경보를 그대로 두게 고쳤다.
  - 계획 86이 한도(`limits`)와 비율의 기준(`ratio_source`)을, 계획 147이 `host_reserve_mib`와 할당 메모리 기준의 예약 빼기를 더했다.
- **실기 확인**: 계획 81의 실행 기록은 노드 두 대 실험실에서 `GET /forecast`가 클러스터 사용 `beyond_horizon`, 할당 `no_growth`(배포한 날부터 기록)로 답하고 기본 규칙이 깔린
  것을 봤다. 그 뒤 실제 클러스터에서 18 %만 쓴 풀이 흔들리는 추세로 울린 것(2026-12-20, `crates/orbivisor-api/src/alerts/engine.rs::runway_left`의 주석)과, 실험실에서 리더가 아닌 노드의
  로컬 풀이 약 16일 뒤 가득인데 울리지 않은 것(2026-12-21, 커밋 `210a645d`)을 보고 고쳤다. 고친 뒤 그 풀의 경보가 실험실에서 울렸는지는 문서와 커밋에 적혀 있지 않다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 용량 요약의 CLI `MEMORY` — 메모리 합 / 노드 메모리 — hugepages를 쓰는 VM과 hugepages 풀을 뺀 보통 메모리끼리 나눈다.
  - `docs/guide/cluster.md` 용량 요약의 응답 칸 — 한도와 호스트 예약이 없다 — `host_reserve_mib`·`host_reserve_source`·`limits`·`overcommit_suggested`도 답한다.
  - `docs/guide/cluster.md` 용량 요약과 `crates/orbivisor-types/src/capacity.rs`의 머리 주석 — `vcpus_allocated`·`allocated_mib`를 오버커밋·배치·HA·예측이 쓴다 — 같은 답의 `overcommit`
    비율에만 쓴다. 배치·HA·한도는 `crates/orbivisor-api/src/placement.rs::committed`, 예측은 `crates/orbivisord/src/metrics/history.rs::count_allocs`로 따로 센다.
  - `docs/guide/capacity.md` 예측 표의 메모리 할당 기준 — 보통 메모리 × 배율 — 호스트 예약도 빼고(같은 안내서의 호스트 예약 절은 맞게 적었다), `vcpu_ratio`를 주면 설정이 있어도 배율을
    곱하지 않는다. `crates/orbivisor-types/src/forecast.rs`의 타입 주석(할당 메모리의 기준은 실제 메모리와 같다)도 옛 셈이다.
  - `docs/guide/capacity.md` 예측의 API 응답 칸 — `ratio_source`와 `memory_ratio`가 없다 — 둘 다 답한다(같은 절의 표에는 나온다).
  - `docs/guide/capacity.md`와 계획 81 설계 §4의 홈 위젯 — 창의 하루 값 스파크라인이 있다 — 위젯에는 차트가 없고 용량 계획 화면에만 있다.
  - `docs/guide/web-ui.md` 용량 계획 화면의 상태 칩 — 일곱 가지를 적음 — `no_baseline`의 "기준 없음" 칩도 있다(`web/src/capacity/model.ts::statusKey`).
  - `crates/orbivisor-types/src/capacity.rs`의 시험 주석 — 합은 오프라인 노드의 VM도 센다 — 코드와 단언은 뺀다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 하루 집계에서 풀 사용과 파일 시스템 사용을 평균으로 분류하는 부분은 API 코드에서 확인했다.
  - 용량은 온라인 노드가 모두 기능을 알 때만 답한다: 409 메시지에 노드 이름이 있는 것(시험은 코드만 본다).
  - 만든 VM은 전원과 상관없이 센다: 클러스터에서 사라진 노드를 가리키는 VM.
  - 오버커밋 비율은 같은 몫끼리 나눈다: "호스트 예약".
  - 로컬 풀은 노드마다, 공유 풀은 한 번 센다: "볼륨이 없고 준비되지 않은 노드".
  - CLI는 용량을 노드 표·공유 풀 표·한도 줄로 보인다: "한도를 권한다"와 줄을 잇는 차례.
  - 예측의 창과 비율은 정한 값만 받는다: 오류 코드 `invalid_request`(시험은 400만 본다).
  - 클러스터 예측은 VM 수요의 합이다: 지운 VM.
  - 사용과 기준은 같은 몫끼리 견준다: 전체를 모르는 풀의 `insufficient_data`.
  - 읽지 못한 노드와 풀을 따로 알린다: "기록을 끈 노드"(노드가 거절하는 것까지만 시험이 있다).
  - 같은 창의 예측은 15분 동안 다시 세지 않는다: 채우는 동안 온 요청이 기다리는 것.
  - 경보 capacity_runway는 믿을 만한 추세가 days 안에 찰 때 울린다: "한 대상에서 여러 자원이 찬다"와, 1시간마다 받고 실패하면 5분 뒤 다시 받는 간격.
  - capacity_runway 규칙은 모든 노드가 기능을 알 때만 받는다: 오프라인 노드도 막는 것과 "조건 트리에 넣는다"(시험은 같은 갈래의 `ha_capacity_insufficient`로 본다).
  - CLI는 예측을 자원마다 한 줄로 보인다: 보내는 질의 글과 빠진 노드·풀의 줄.
  - 용량 계획 화면은 예측을 범위와 창으로 보인다: 403, "디스크를 나눠 쓰는 풀", "노드를 읽을 권한이 없다".
  - HA 대비 탭은 리더의 판정을 노드마다 한 줄로 보인다: 15초 간격과 "판정이 없거나 낡았다".
- **다루지 않는 것**: 할당 가능 셈·`limits`·`overcommit_suggested`·경보 `overcommit_exceeded`와 비율 질의가 없을 때의 기준은 `overcommit`, 호스트 예약의 셈은 `host-reserve`, 노드 부하 요약과 그 신선도는 `placement-scoring`,
  N+1 판정·`GET /ha/readiness`·`POST /simulate`·경보 `ha_capacity_insufficient`는 `ha-simulation`, HA 용량 예약은 `ha-recovery`, 풀의 전체·남음을 재는 것은 `storage-pools`, 지표 기록의
  층과 보존·풀 성능 기록은 `metrics-history`, 기본 규칙 `default-capacity-runway`(30일, 심각도 `warning`, 하루마다 되풀이)를 까는 때와 지운 규칙은 `alert-defaults`, 심각도·지속·알림과 경보
  목록의 예측 링크는 `alerts`, 전원 탭의 내용과 권한은 `dpm`, 대기 노드를 끄고 켜는 것은 `node-standby`, GPU 남은 자리 표는 `gpu-pools`, 홈의 "용량 여유" 위젯과 자원 카드·메뉴의 권한은
  `web-shell`, 노드 상세의 "이 노드가 죽으면" 칸과 비우기 미리 보기는 `nodes`, 오버커밋 안내서의 한도 줄 식은 차이 대장 Q-9.
- **의도로 본 것**: 할당을 세 벌로 센다. 오버커밋 설계(`docs/superpowers/specs/2026-12-03-overcommit-design.md`)가 옛 칸은 뜻을 바꾸지 않고 한도만 스케줄러의 셈을 쓴다고 적었고, 계획 81 설계가
  기록하는 할당을 공유 정책·보통 메모리로 정했다.
  - `limits`는 `spec.power`가 켜짐인 VM을 `spec.node`에, `vcpus_allocated`·`allocated_mib`는 QEMU가 떠 있는 VM을 `status.node`에 센다. 그래서 옮기는 중(한도는 원본과 대상 둘 다),
    끄는 중(할당에만), 켜기로 됐지만 안 뜬 VM(한도에만)에서 다르다. 실패했지만 `spec.power`가 켜짐인 VM도 한도에만 드는데, 이 경우는 설계에 적혀 있지 않고 실패가 이어지는 동안 계속된다.
  - 예측의 할당 추세는 할당과 같은 VM을 세되 전용 CPU와 hugepages 몫을 뺀다. 메모리는 스펙과 도는 크기 가운데 큰 것이라, 핫플러그로 줄이기가 덜 됐거나 실패한 VM에서만
    `allocated_mib`보다 크다. 한도도 도는 크기를 본다. 늘리기는 스펙도 함께 커져 다르지 않다.
  - `cpu.vcpus_defined`는 `status.node`와 모든 CPU 정책으로, `limits.vcpus_defined`는 `spec.node`와 공유 정책만으로 센다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 꺼진 노드가 하나라도 있으면(DPM 대기 포함) 클러스터 `capacity_runway`는 이미 가득일 때만 새로 울린다. 꺼진 노드는 `partial.unreachable`에 들어 클러스터 추세가 `ok`에서
    `low_confidence`로 낮아지고 경보는 `ok`와 `already_full`만 본다. 의심하는 까닭 — 노드가 잠깐 빠질 때 낮추는 것은 계획 81 설계의 의도지만, 비운 뒤 늘 꺼져 있는 대기 노드는 빠질 VM 수요가
    없는데도 낮아지고 용량 예측 설계·에너지 설계·안내서가 이 영향을 적지 않았다. 앵커 — `crates/orbivisor-types/src/forecast.rs::lower_if_partial`,
    `crates/orbivisor-api/src/alerts/engine.rs::runway_left`, `crates/orbivisor-types/src/dpm.rs::advance`.
  - 결함 의심: 꺼진 노드의 로컬 풀 때문에 울리던 풀 경보가 풀린다. 다른 노드가 하나라도 답하면 꺼졌거나 기록을 모르는 노드의 같은 풀은 묻지도 `unknown_pools`에 싣지도 않아, 남은 노드가
    여유로우면 조건이 풀린 것으로 본다. 의심하는 까닭 — 설계 §3.7은 예측에서 빠진 풀의 경보를, 커밋 `210a645d`는 한 노드라도 읽지 못한 풀의 경보를 그대로 둔다고 했다. 앵커 —
    `crates/orbivisor-api/src/metrics_history.rs::pool_readers`, `crates/orbivisor-api/src/alerts/engine.rs::runway_unknown`.
  - 결함 의심: CLI `forecast`의 풀 줄에 로컬 풀의 노드 이름이 없어 노드마다 같은 `pool <이름>` 줄이 나온다. 의심하는 까닭 — 로컬 풀을 노드마다 답하게 한 커밋 `210a645d`가 웹과 경보에는
    노드를 붙이고 CLI는 고치지 않았다. 앵커 — `crates/orbivisorctl/src/cli.rs::forecast_rows`.
  - 결함 의심: CLI `forecast`가 한 노드만 읽지 못한 로컬 풀도 `pools with no node to read their history`라고 적는다. 의심하는 까닭 — `unknown_pools`의 뜻은 한 노드라도 읽지 못한 풀이고 읽은
    노드의 줄은 표에 있다. 앵커 — `crates/orbivisorctl/src/cli.rs::forecast`, `crates/orbivisor-api/src/forecast.rs::compute`.
  - 결함 의심: 경보 문구가 늦은 끝을 모르면 늘 `over a year`로 적는다. 의심하는 까닭 — 늦은 끝은 앞날(아는 날의 세 배, 14일이면 42일) 안에 닿지 않을 때 없으므로 1년보다 가까울 수 있고, CLI는
    `later`, 웹은 이른 끝만 적는다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::runway_left`.
  - 결함 의심: 로컬 풀 경보의 예측 링크가 노드 없는 `pool:<id>` 범위로 열려, 먼저 차는 노드가 아니라 이름순 첫 노드의 추세를 보일 수 있다. 의심하는 까닭 — 경보의 대상에 노드가 있고 화면의
    범위 값은 `pool:<id>@<노드>`인데 링크가 노드를 넘기지 않는다. 노드 없는 주소를 첫 줄로 여는 것은 옛 주소를 위한 것이다(커밋 `210a645d`). 앵커 —
    `web/src/alerts/AlertList.tsx::forecastHref`, `web/src/capacity/model.ts::scopeOf`.
  - 결함 의심: `GET /capacity`가 풀을 권한으로 거르지 않는다. 루트 `cluster.read`만 있으면 읽을 권한(`system.read`)이 없는 풀의 이름·크기·볼륨 수도 `storage`·`disks`·`shared_pools`에 나온다.
    의심하는 까닭 — `GET /storage-pools`, `GET /forecast`, `GET /metrics/cluster`, `GET /fleet/inventory`는 같은 사용자에게 볼 수 있는 풀만 준다. 다만 계획 75 설계는 권한을 `cluster.read`로만 적었고,
    `GET /nodes`의 `status.pools`도 거르지 않고 풀 이름과 크기를 준다. 앵커 — `crates/orbivisor-api/src/dashboard.rs::get_capacity`.
  - 결함 의심: 기록을 답하는 노드가 VM 목록을 읽지 못하면 주인인 VM이 없는 것으로 보고 수요 0을 아는 칸으로 답한다. 의심하는 까닭 — 같은 실패를 할당 기록 쪽(`allocs`)은 모름으로 둔다. 앵커 —
    `crates/orbivisord/src/metrics/history.rs::owned_vms`.
  - 결함 의심: 웹은 이른 끝이 30일 이하면 위험 색인데 경보는 30일보다 가까울 때만 울려 꼭 30일인 날이 다르다. 의심하는 까닭 — 웹의 주석은 경보의 기본값과 같다고 한다. 앵커 —
    `web/src/capacity/model.ts::statusTone`, `crates/orbivisor-api/src/alerts/engine.rs::runway_left`.
  - 의문: 메모리 `overcommit`의 나누는 값은 호스트 예약을 빼지 않는데 한도와 예측은 뺀다. 한도가 찬 노드의 비율이 1보다 작게 보인다. 계획 147 설계는 예약 칸 둘을 더한다고만 적었다. 앵커 —
    `crates/orbivisor-types/src/capacity.rs::normal_overcommit`.
