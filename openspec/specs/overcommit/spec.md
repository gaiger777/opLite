# overcommit

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 placement · 계보 계획 86, 147, 177 · 안내서 `docs/guide/capacity.md#오버커밋할당-배율`

## Purpose

노드 하나가 VM에 내주는 vCPU·메모리의 한도다. 할당 가능은 물리 몫(메모리는 호스트 예약을 뺀 것)에 할당 배율을 곱한 값이고, 켜기로 된 VM의 몫이 그 안이어야 새로 켜거나 옮겨 올 수 있다.
클러스터 관리자가 설정 `overcommit`으로 배율을 정하고, 스케줄러·라이브 마이그레이션·핫플러그·노드 비우기·최적 배치·HA가 같은 셈으로 그 한도를 본다.
한도를 넘을 때 막는 길과 표시만 하는 길, HA 복구 때만 넓어지는 천장을 함께 적는다.

## Requirements

### Requirement: 설정이 없으면 배치에서 한도를 보지 않는다

스케줄러는 설정 `overcommit`이 없으면 공유 vCPU와 보통 메모리가 넘치는 노드도 VM을 놓을 후보에 포함해야 한다(SHALL).

#### Scenario: 한도가 꺼진 클러스터에서 큰 VM 켜기

- **GIVEN** 스레드 4개·메모리 8192 MiB인 노드 하나이고 설정 `overcommit`이 없다
- **WHEN** 30 vCPU·50,000 MiB VM을 놓을 노드를 고른다
- **THEN** 스케줄러는 그 노드를 고른다

#### Scenario: 한도를 끈 뒤 만들기

- **GIVEN** CPU 배율 16.0·메모리 배율 1.0에서 메모리가 모자라 409 `no_node`로 거절되던 클러스터
- **WHEN** `PATCH /settings`에 `{"overcommit": null}`을 보낸 뒤 4 vCPU·8000 MiB VM을 켜진 채 만든다
- **THEN** 201로 만들어진다

### Requirement: 배율의 범위

API는 클러스터 값이든 노드별 덮어쓰기든 `cpu_pct`가 100~1600, `memory_pct`가 50~150을 벗어나면 400 `invalid_overcommit`으로 거절해야 한다(SHALL).

#### Scenario: 범위 밖의 클러스터 값

- **WHEN** `PATCH /settings`에 `cpu_pct` 99나 1601, 또는 `memory_pct` 49나 151을 보낸다
- **THEN** 400 `invalid_overcommit`이고 저장된 설정은 바뀌지 않는다

#### Scenario: 범위 밖의 노드별 덮어쓰기

- **GIVEN** 한도가 켜져 있다
- **WHEN** 있는 노드의 덮어쓰기로 `cpu_pct` 50을 보낸다
- **THEN** 400 `invalid_overcommit`이다

### Requirement: 설정 쓰기는 준 칸만 바꾼다

API는 `PATCH /settings`의 `overcommit` 객체를 지금 값에, 지금 값이 없으면 추천값(`cpu_pct` 400, `memory_pct` 100)에 합치고, `null`이면 그 설정을 제거해야 한다(SHALL).

#### Scenario: 처음 켜며 CPU만 주기

- **GIVEN** 설정 `overcommit`이 없다
- **WHEN** `{"overcommit": {"cpu_pct": 800}}`을 보낸다
- **THEN** 200이고 `spec.overcommit`은 `{"cpu_pct": 800, "memory_pct": 100}`이다

#### Scenario: 메모리만 바꾸고 끄기

- **GIVEN** `cpu_pct` 800, `memory_pct` 100이 저장돼 있다
- **WHEN** `{"overcommit": {"memory_pct": 90}}`을 보낸다
- **THEN** 200이고 `cpu_pct`는 800 그대로, `memory_pct`는 90이다
- **AND** 이어서 `{"overcommit": null}`을 보내면 `spec.overcommit` 칸이 없어진다

#### Scenario: 관리자가 아닌 사용자

- **WHEN** 역할이 operator나 viewer인 사용자가 `overcommit`을 바꾼다
- **THEN** 403이고 설정은 바뀌지 않는다

### Requirement: 노드별 덮어쓰기

API는 `overcommit.nodes`에 준 노드의 준 칸만 덮어쓰고(없는 칸은 클러스터 값), 없는 노드나 위트니스에 값을 주거나 한도가 꺼진 채 덮어쓰기만 준 요청은 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 한 노드의 한 칸만 바꾸기

- **GIVEN** 한 노드에 `cpu_pct` 800, 다른 노드에 `memory_pct` 90이 덮어쓰여 있다
- **WHEN** 첫 노드에 `memory_pct` 80을 보낸다
- **THEN** 첫 노드는 `{"cpu_pct": 800, "memory_pct": 80}`이고 다른 노드의 덮어쓰기는 그대로다
- **AND** 첫 노드의 두 칸을 모두 `null`로 보내면 그 노드의 항목이 없어진다

#### Scenario: 받지 않는 덮어쓰기

- **WHEN** 없는 노드 id나 위트니스 노드에 `cpu_pct` 200을 준다
- **THEN** 400 `invalid_request`이고 `message`에 `not found`나 `witness`가 있다
- **AND** 설정 `overcommit`이 없을 때 `nodes`만 주면 400 `invalid_request`이고 클러스터 한도가 켜지지 않는다
- **AND** 한도가 켜져 있을 때 없는 노드 id에 `null`만 주면(지우기) 거절하지 않는다

#### Scenario: 선언형 적용에서 빠진 노드

- **GIVEN** 두 노드에 덮어쓰기가 있다
- **WHEN** `POST /apply`의 Settings 문서가 `overcommit.nodes`에 한 노드만 담는다
- **THEN** 문서에 없는 노드의 덮어쓰기는 지워진다

#### Scenario: 덮어쓴 노드 지우기

- **GIVEN** 오프라인 노드에 덮어쓰기가 있다
- **WHEN** `DELETE /nodes/{key}`로 그 노드를 지운다
- **THEN** 설정의 `overcommit.nodes`에서 그 노드의 항목도 없어진다

### Requirement: 메모리 배율 1.0 초과의 위험 확인

API는 클러스터 값과 덮어쓰기 가운데 가장 큰 `memory_pct`가 100을 넘고 이미 확인한 `memory_ack.max_pct`보다 크면, 요청에 명시 확인이 없는 한 409 `memory_risk_unacknowledged`로 거절해야 한다(SHALL).

#### Scenario: 확인 없이 올리기와 확인하고 올리기

- **WHEN** `{"overcommit": {"memory_pct": 130}}`을 보낸다
- **THEN** 409 `memory_risk_unacknowledged`이고 설정은 바뀌지 않는다
- **AND** `acknowledge_memory_risk: true`를 함께 보내면 200이고 `memory_ack`에 `by`(요청한 사용자)·`at`(유닉스 초)·`max_pct` 130이 적힌다

#### Scenario: 확인한 값 안에서 바꾸기

- **GIVEN** `memory_ack.max_pct`가 130이다
- **WHEN** `memory_pct` 120을 확인 없이 보낸다
- **THEN** 200이고 `memory_ack`은 그대로다
- **AND** 노드별 덮어쓰기로 `memory_pct` 150을 확인 없이 보내면 409 `memory_risk_unacknowledged`다

#### Scenario: 모두 1.0 이하로 내리기

- **WHEN** 클러스터 값을 `memory_pct` 100으로 내리고 1.0을 넘는 덮어쓰기를 지운다
- **THEN** `memory_ack` 칸이 없어진다

#### Scenario: 확인만 보내기

- **WHEN** `PATCH /settings`에 `{"acknowledge_memory_risk": true}`만 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 감사 로그의 글

- **GIVEN** 클러스터 값이 4.0·1.0이다
- **WHEN** `admin`이 한 노드의 `memory_pct`를 150으로 확인하고 올린 뒤, 그 덮어쓰기를 지운다
- **THEN** 감사 로그에 `memory overcommit ×1.5 acknowledged by admin`이 있다
- **AND** 덮어쓰기를 지운 기록은 `settings overcommit cpu ×4.0 memory ×1.0 nodes=0`이다

#### Scenario: 선언형 적용과 이력 되돌리기

- **GIVEN** 지금 설정에 `memory_ack`이 없다
- **WHEN** `POST /apply`의 Settings 문서가 `memory_pct` 120과 `memory_ack`을 담았지만 주석 `orbivisor.io/acknowledge-memory-risk: "true"`가 없다
- **THEN** 409 `plan_blocked`이고 까닭에 `memory_risk_unacknowledged`가 있다
- **AND** `POST /history/settings/cluster/restore`로 120이던 판을 되돌릴 때도 `acknowledge_memory_risk: true`가 없으면 409다

### Requirement: 섞인 판에서는 받지 않는다

API는 기능 `overcommit`을 알리지 않은 노드가 하나라도 있으면 `overcommit` 설정 쓰기, `POST /overcommit/preview`, `overcommit_exceeded` 경보 규칙 저장을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있을 때 설정 쓰기

- **GIVEN** 노드 하나가 기능 `overcommit`을 알리지 않는다
- **WHEN** `{"overcommit": {"cpu_pct": 400}}`, 범위 밖인 `{"overcommit": {"cpu_pct": 5}}`, `{"overcommit": null}`을 차례로 보낸다
- **THEN** 셋 다 409 `cluster_upgrading`이다
- **AND** `{"voters": 3}`처럼 다른 칸만 바꾸는 요청은 200이다

#### Scenario: 옛 노드가 있을 때 미리 보기

- **WHEN** 같은 클러스터에서 `POST /overcommit/preview`에 `{}`를 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 새 클러스터만 추천값으로 시작한다

노드 데몬은 클러스터를 새로 만들 때 설정 리소스가 아직 없으면 `cpu_pct` 400·`memory_pct` 100과 `status.created_with_overcommit_defaults`를 한 번만 저장해야 한다(SHALL).

#### Scenario: 새 클러스터

- **WHEN** 첫 노드가 클러스터를 만든다
- **THEN** 설정 `overcommit`은 `{"cpu_pct": 400, "memory_pct": 100}`이고 `created_with_overcommit_defaults`는 `true`다
- **AND** 관리자가 `null`로 끈 뒤에는 정리 작업이 돌아도 다시 켜지지 않는다

#### Scenario: 업그레이드한 클러스터

- **GIVEN** 앞 판에서 만든 클러스터라 설정 `overcommit`이 없고, 켤 VM 없이 템플릿만 있다
- **WHEN** 정리 작업이 돈다
- **THEN** 설정 `overcommit`은 계속 없다

### Requirement: 할당 가능은 물리 몫에 배율을 곱해 내림한 값이다

스케줄러는 노드의 할당 가능 vCPU를 `공유 스레드(스레드 − 예약 CPU − 전용 CPU) × cpu_pct ÷ 100`, 할당 가능 메모리를 `(보통 메모리 − 호스트 예약) × memory_pct ÷ 100`으로 소수점 아래를 버려 구해야 한다(SHALL).

#### Scenario: 예약·전용 CPU와 hugepages 풀이 있는 노드

- **GIVEN** 스레드 8개 가운데 예약 1개·전용 2개, 메모리 16384 MiB 가운데 hugepages 풀 2048 MiB, 호스트 예약 0인 노드
- **WHEN** 배율이 `cpu_pct` 125, `memory_pct` 100이다
- **THEN** 할당 가능 vCPU는 6(5 × 1.25 = 6.25의 내림), 할당 가능 메모리는 14336 MiB다

#### Scenario: 호스트 예약은 배율보다 먼저 뺀다

- **GIVEN** 메모리 16384 MiB이고 호스트 예약이 자동(1843 MiB)인 노드
- **WHEN** `memory_pct`가 150이다
- **THEN** 할당 가능 메모리는 (16384 − 1843) × 1.5 = 21811 MiB다

#### Scenario: 노드별 덮어쓰기

- **GIVEN** 클러스터 값이 `cpu_pct` 400·`memory_pct` 100이고 스레드 8개인 노드에 `cpu_pct` 800만 덮어썼다
- **WHEN** 그 노드의 할당 가능을 구한다
- **THEN** 할당 가능 vCPU는 64, 메모리는 클러스터 값 그대로이고 `source`는 `node`다

### Requirement: 켜기로 된 VM의 몫

스케줄러는 한도가 있으면 노드에서 켜기로 된 VM과 그 노드로 마이그레이션 중인 VM 및 이중화 보조의 공유 vCPU와 보통 메모리를 쓴 몫으로 세되, 전용 CPU VM의 공유 vCPU와 hugepages VM의 실행 메모리는 0으로 계산하고 이중화 보조의 체크포인트는 보통 메모리로 더해야 한다(SHALL).

#### Scenario: hugepages를 쓰는 VM의 보조

- **GIVEN** 메모리 1024 MiB, 2 MiB hugepages인 VM의 보조가 `n3`에 있다
- **WHEN** 보조가 차지하는 몫을 계산한다
- **THEN** `small_mib`는 1024, `allocated_mib`는 2048이다
- **AND** `spec.power`를 `stopped`로 바꾸면 배치에서 보조의 자리도 사라진다

#### Scenario: 보조 사본이 차지하는 자리

- **GIVEN** `n1`에서 도는 1024 MiB VM의 보조로 `n2`를 지정했고 `n2`에는 일반 VM 1024 MiB가 있다
- **WHEN** 스케줄러가 두 노드의 할당 메모리를 센다
- **THEN** `n1`은 1024 MiB이고 `n2`는 보조의 실행 메모리와 체크포인트 사본을 더해 3072 MiB다
- **AND** 기록에 실제 보조가 있으면 지정한 `secondary_node`보다 그 노드를 우선한다

#### Scenario: 도는 크기와 스펙이 다른 VM

- **GIVEN** 스펙은 4 vCPU이고 핫플러그로 6 vCPU를 쓰며 도는 공유 정책 VM
- **WHEN** 그 VM의 몫을 센다
- **THEN** 6 vCPU다
- **AND** 스펙을 8 vCPU로 늘렸고 아직 적용되지 않았으면 8 vCPU다

#### Scenario: 꺼진 VM

- **GIVEN** 스레드 4개·8192 MiB·호스트 예약 0인 노드(배율 4.0·1.0)에 켜기로 된 3 vCPU·1024 MiB VM과 꺼진 4 vCPU·4096 MiB VM이 있다
- **WHEN** 남은 자리를 구한다
- **THEN** 13 vCPU·7168 MiB다

#### Scenario: 마이그레이션 중인 VM

- **GIVEN** 배율 1.0·1.0인 두 노드(스레드 4개·8192 MiB·호스트 예약 0) 사이에서 2 vCPU·2048 MiB VM이 옮겨지고 있다
- **WHEN** 두 노드의 남은 자리를 구한다
- **THEN** 원본과 대상 모두 2 vCPU·6144 MiB다

### Requirement: 한도와 같으면 들고 넘으면 들지 않는다

스케줄러는 VM의 몫이 노드의 남은 자리와 같을 때까지 받고, 하나라도 넘으면 모자란 자원과 남은 양을 적은 까닭으로 그 노드를 후보에서 제외해야 한다(SHALL).

#### Scenario: 경계

- **GIVEN** 스레드 4개·8192 MiB·호스트 예약 0·배율 1.0인 노드에 2 vCPU·4096 MiB VM이 켜져 있다
- **WHEN** 2 vCPU·4096 MiB VM을 견준다
- **THEN** 들어간다
- **AND** 3 vCPU VM은 `overcommit_cpu`, 4097 MiB VM은 `overcommit_memory`로 들지 않는다

#### Scenario: 까닭의 글

- **WHEN** 같은 노드에 3 vCPU·512 MiB VM이 들지 않는다
- **THEN** 까닭은 `node "n" has 2 of 4 allocatable vCPUs left (2 used; 4 shared threads × 1.0); the VM needs 3 vCPUs`다

#### Scenario: 몫이 0인 자원과 까닭의 차례

- **GIVEN** 쓴 메모리가 할당 가능을 넘었고 vCPU는 남은 노드
- **WHEN** 보통 메모리 몫이 0인 hugepages VM을 견준다
- **THEN** 메모리 한도로는 막지 않는다
- **AND** vCPU와 메모리가 모두 모자란 VM의 까닭은 `overcommit_cpu`다

### Requirement: 만들기와 켜기는 자리가 있는 노드로 간다

API는 VM을 켜진 채 만들거나 완전히 꺼진 VM(`phase`가 `stopped`나 `failed`)을 켤 때 한도 안에 드는 노드에만 놓고, 그런 노드가 없으면 409로 거절해야 한다(SHALL).

#### Scenario: 노드를 정하지 않은 VM

- **GIVEN** 할당 가능 4 vCPU인 두 노드가 각각 4 vCPU VM으로 찼다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 1 vCPU VM을 켜진 채 만든다
- **THEN** 409 `no_node`이고 `details.nodes`에 VM과 아키텍처가 같은 노드마다 까닭이 있다
- **AND** 그 권한이 없는 사용자가 받는 409 `no_node`에는 `details`가 없다
- **AND** 꺼진 채 만들면 201이고, 그 VM을 켜면 409 `no_node`다

#### Scenario: 노드를 고정한 꺼진 VM

- **GIVEN** 고정한 노드는 찼고 다른 노드에는 자리가 있다
- **WHEN** `POST /vms/{key}/actions/start`로 그 VM을 켠다
- **THEN** 202이고 `spec.node`가 다른 노드로 바뀐다
- **AND** 다른 노드에도 자리가 없으면 409 `overcommit_cpu`나 `overcommit_memory`다
- **AND** `PUT /vms/{key}`로 `power`를 `running`으로 바꾸면 다른 노드를 고르지 않고 409 `overcommit_cpu`나 `overcommit_memory`다

#### Scenario: 노드를 주고 켜진 채 만들기

- **GIVEN** 할당 가능 4 vCPU 가운데 3 vCPU를 쓴 노드
- **WHEN** 그 노드를 주고 2 vCPU VM을 켜진 채 만든다
- **THEN** 다른 노드를 고르지 않고 409 `overcommit_cpu`다

### Requirement: 복제와 템플릿 배포는 한도 안에서만 켠다

복제·템플릿 배포 Task는 켜라고 한(`start`) 새 VM을 한도 안에서 받을 노드가 없으면 꺼진 채 만들고 까닭을 Task의 경고로 남겨야 한다(SHALL).

#### Scenario: 켤 자리가 없는 배포

- **GIVEN** 모든 노드에 할당 가능 vCPU가 1개만 남았다
- **WHEN** 2 vCPU 템플릿을 `start: true`로 `web2`라는 이름으로 배포한다
- **THEN** Task는 실패하지 않고 `web2`는 꺼진 채 만들어진다
- **AND** Task의 경고에 `start "web2" later`가 있다

#### Scenario: 노드를 준 배포

- **GIVEN** 준 노드는 한도에 막혔고 다른 노드에는 자리가 있다
- **WHEN** 그 노드를 주고 `start: true`로 배포한다
- **THEN** 다른 노드를 고르지 않고 꺼진 채 만든다

### Requirement: 라이브 마이그레이션 대상의 한도

API는 `POST /vms/{key}/migrate`의 대상 노드에 도는 VM의 몫이 한도 안에 들지 않으면 Task를 만들지 않고 409로 거절해야 한다(SHALL).

#### Scenario: 대상 노드를 준 요청

- **GIVEN** 할당 가능 4 vCPU인 `node2`가 3 vCPU를 쓰고 있다
- **WHEN** 2 vCPU VM을 `node2`로 옮긴다
- **THEN** 409 `overcommit_cpu`다
- **AND** vCPU는 넉넉하고 할당 가능 메모리가 모자라면 409 `overcommit_memory`다

#### Scenario: 대상 노드를 뺀 요청

- **GIVEN** 다른 모든 노드가 한도에 막혀 있다
- **WHEN** `node` 없이 옮기기를 요청한다
- **THEN** 409 `no_capacity`다

### Requirement: 꺼서 옮기기 대상의 한도

API는 `POST /vms/{key}/move`의 대상 노드에 VM을 새로 켤 때의 몫이 한도 안에 들지 않으면 Task를 만들지 않고 409 `no_capacity`로 거절해야 한다(SHALL).

#### Scenario: 한도를 넘는 대상

- **GIVEN** 할당 가능 4 vCPU인 `node2`가 3 vCPU를 쓰고 있고, 모든 노드가 기능 `gpu`를 알린다
- **WHEN** 공유 디스크만 쓰는 2 vCPU VM에 `{"node": "node2", "cold": true}`를 보낸다
- **THEN** 409 `no_capacity`다

#### Scenario: 끄는 동안 자리가 없어진 대상

- **GIVEN** 옮기기 Task가 도는 VM을 끄는 동안 다른 VM이 대상 노드의 남은 자리를 썼다
- **WHEN** Task가 끈 뒤 대상을 다시 본다
- **THEN** Task는 실패하고 VM은 원래 노드에서 다시 켜진다

### Requirement: 도는 VM은 한도 안에서만 늘린다

API는 켜진 VM의 vCPU나 메모리를 늘리는 고치기와 도는 크기보다 커질 재시작이 그 노드의 한도를 넘으면 409 `overcommit_cpu`나 `overcommit_memory`로 거절하고, 늘리지 않는 고치기는 한도 검사 없이 처리해야 한다(SHALL).

#### Scenario: 핫플러그로 늘리기

- **GIVEN** 할당 가능 4 vCPU·8192 MiB인 노드에 2 vCPU·1024 MiB VM `web`과 1 vCPU·5120 MiB VM이 켜져 있다
- **WHEN** `web`을 4 vCPU로 늘린다
- **THEN** 409 `overcommit_cpu`다
- **AND** 메모리를 4096 MiB로 늘리면 409 `overcommit_memory`, 3 vCPU·3072 MiB로 늘리면 받는다

#### Scenario: 다음 재시작 때 적용될 늘리기

- **GIVEN** 핫플러그를 알리지 않는 노드에서 VM이 돌고 있다
- **WHEN** 스펙을 한도를 넘게 늘린다
- **THEN** 409 `overcommit_cpu`나 `overcommit_memory`다

#### Scenario: 한도를 끈 동안 받아 둔 크기로 재시작

- **GIVEN** 한도를 끈 동안 스펙을 4 vCPU로 늘렸고 한도를 다시 켰으며, 그 크기는 노드에 들지 않는다
- **WHEN** `POST /vms/{key}/actions/reboot`을 보낸다
- **THEN** 409 `overcommit_cpu`이고 VM을 끄지 않는다

#### Scenario: 넘친 노드에서 늘리지 않는 고치기

- **GIVEN** 배율을 낮춰 할당 가능 4 vCPU인 노드가 6 vCPU를 쓰고 있다
- **WHEN** 그 노드에서 도는 3 vCPU VM을 2 vCPU로 줄인다
- **THEN** 한도로 거절하지 않는다

### Requirement: 노드 비우기는 한도를 넘겨 옮기지 않는다

노드 비우기 Task는 한도 안에서 받을 노드가 없는 VM을 원래 노드에 두고, 노드 로컬 풀 디스크가 없는 VM을 막은 것이 한도뿐이면 필요한 몫과 가장 여유 있는 노드를 까닭으로 기록해야 한다(SHALL).

#### Scenario: 한도에만 막힌 VM

- **GIVEN** `node1`에 2 vCPU·512 MiB VM `web`이 돌고, 할당 가능 4 vCPU·8192 MiB인 `node2`가 3 vCPU·512 MiB를 쓰고 있다
- **WHEN** `node1`을 비운다
- **THEN** Task는 `failed`이고 `web`은 `node1`에 남는다
- **AND** Task 오류에 `most room: node "node2" with 1 of 4 vCPUs and 7680 of 8192 MiB left`가 있다

#### Scenario: hard affinity로 묶인 VM

- **GIVEN** 2 vCPU VM 둘이 hard `affinity`로 묶여 있고 다른 노드에 3 vCPU가 남았다
- **WHEN** 두 VM의 노드를 비울 까닭을 구한다
- **THEN** 몫을 합한 4 vCPU로 견주어 들지 않는다고 적고 묶인 상대의 이름을 함께 적는다

### Requirement: 최적 배치는 한도를 넘는 옮기기를 계획하지 않는다

최적 배치는 대상 노드의 할당 가능 vCPU나 메모리를 넘는 옮기기를 계획에서 제외해야 한다(SHALL).

#### Scenario: 부하는 낮지만 할당이 찬 노드

- **GIVEN** 노드 a는 바쁘고, 스레드 4개인 노드 b는 한가하지만 켜기로 된 VM이 4 vCPU를 쓴다
- **WHEN** `cpu_pct` 100으로 옮기기를 계획한다
- **THEN** 계획이 비어 있다
- **AND** `cpu_pct`를 200으로 올리면 b로 옮기기 하나가 계획된다

### Requirement: 살아 있는 노드에서 옮기는 HA는 보통 한도를 따른다

리더는 HA 그룹 되돌아가기, 거듭 실패한 VM을 다른 노드에서 다시 켜기, HA 검사 실패로 옮기기의 대상을 비상 천장이 아니라 설정 배율의 한도로 선택해야 한다(SHALL).

#### Scenario: 우선 노드에 자리가 없는 되돌아가기

- **GIVEN** HA 그룹의 더 우선인 노드가 돌아왔으나 VM의 몫이 그 노드의 설정 배율 한도를 넘는다
- **WHEN** 리더가 되돌아갈 노드를 고른다
- **THEN** 그 노드를 고르지 않고 VM은 지금 노드에 남는다

#### Scenario: 거듭 실패한 VM

- **GIVEN** 살아 있는 노드에서 거듭 실패한 HA VM이 있고, 다른 노드는 `cpu_pct` 100 한도로 꽉 찼다
- **WHEN** 리더가 옮겨 켤 노드를 고른다
- **THEN** CPU 배율 16.0까지 넓히지 않으므로 그 노드를 고르지 않는다

### Requirement: 죽은 노드의 HA 복구는 비상 천장까지 켠다

리더는 한도가 있으면 죽은 노드의 HA VM을 다시 켤 때 노드마다 CPU는 공유 스레드 × 16.0, 메모리는 `(보통 메모리 − 호스트 예약) × max(memory_pct, 100) ÷ 100`까지 받고, 꺼진 채 두는 HA VM(`state: stopped`)은 한도와 상관없이 옮기도록 해야 한다(SHALL).

#### Scenario: CPU는 넘기고 메모리는 넘기지 않는다

- **GIVEN** 배율 1.0·1.0이고, 남은 두 노드(스레드 4개·8192 MiB)는 각각 4 vCPU·512 MiB를 쓴다
- **WHEN** 1 vCPU·3072 MiB HA VM 다섯이 켜져 있던 노드가 죽는다
- **THEN** 두 노드에 둘씩 켜지고 하나는 죽은 노드에 남는다
- **AND** 남은 VM의 `status.last_error`에 `no node has memory room even for a failover restart`가 있다

#### Scenario: 메모리 배율이 1.0보다 낮거나 높을 때

- **GIVEN** 공유 스레드 6개·보통 메모리 7168 MiB·호스트 예약 0인 노드
- **WHEN** 비상 천장을 구한다
- **THEN** `memory_pct` 50이면 96 vCPU·7168 MiB, `memory_pct` 125이면 96 vCPU·8960 MiB다

#### Scenario: 꺼진 채 두는 HA VM

- **GIVEN** 받을 노드의 메모리가 비상 천장까지 찼다
- **WHEN** `state: stopped`인 HA VM의 노드가 죽는다
- **THEN** 그 VM은 받을 노드로 옮겨지고 꺼진 채로 있다

#### Scenario: 한도가 없는 클러스터

- **GIVEN** 설정 `overcommit`이 없고, 죽은 노드의 HA VM 둘을 모두 받으면 받을 노드의 메모리가 넘친다
- **WHEN** 받을 노드를 고른다
- **THEN** 비상 천장 없이 두 VM을 모두 놓는다

### Requirement: HA 용량 예약은 할당 가능 메모리로 센다

API는 한도와 HA 용량 예약(`ha_reserve`)이 함께 있으면 예약의 용량을 노드들의 할당 가능 메모리 합으로, 쓴 양을 보통 메모리 몫으로 세어 HA VM 켜기를 받을지 정해야 한다(SHALL).

#### Scenario: 메모리 배율을 낮춘 클러스터

- **GIVEN** 8192 MiB인 HA 노드 둘(호스트 예약 0), `ha_reserve`는 노드 1대, 켜진 HA VM이 4096 MiB를 쓴다
- **WHEN** `memory_pct` 50에서 4096 MiB HA VM을 켠다
- **THEN** 용량 8192 MiB, 예약 4096 MiB, 사용 4096 MiB로 세어 409 `ha_capacity`다
- **AND** 설정 `overcommit`이 없으면 같은 VM이 예약 안에 든다

### Requirement: VM 미리 확인은 막지 않고 알린다

API는 `POST /vm-checks`가 받은, 노드를 정하지 않고 꺼진 채 만들 VM을 켤 노드가 한도 때문에만 없으면 루트 `cluster.read`가 있는 사용자에게 `ok`를 바꾸지 않고 경고 `overcommit`을 더해야 한다(SHALL).

#### Scenario: 어느 노드에도 들지 않는 크기

- **GIVEN** 할당 가능이 4 vCPU인 노드 둘
- **WHEN** 8 vCPU·512 MiB VM을 꺼진 채 만들 스펙으로 확인한다
- **THEN** 200이고 `ok`는 `true`, `problems`에 `level` `warn`·`at` `placement`·`code` `overcommit`이 있다
- **AND** `params`에 `need_vcpus` `8`, `need_mib` `512`와 가장 여유 있는 노드의 `node`·`left_vcpus`·`vcpus`·`left_mib`·`total_mib`가 있다

#### Scenario: 아키텍처가 맞는 노드가 없는 VM

- **WHEN** 맞는 아키텍처의 노드가 없는 VM을 확인한다
- **THEN** 경고 `overcommit`은 없다

#### Scenario: 경고를 받지 않는 요청

- **GIVEN** 어느 노드의 한도에도 들지 않는 크기의 VM
- **WHEN** 노드를 정해 꺼진 채 만들 스펙으로 확인하거나, 루트 `cluster.read`가 없는 사용자가 확인한다
- **THEN** 경고 `overcommit`은 없다

### Requirement: 넘친 노드는 표시만 하고 도는 VM은 그대로 둔다

API는 배율을 지금 할당 아래로 낮추는 설정도 받고, `GET /capacity`의 노드별 `limits`에 할당 가능과 쓴 몫, 넘침(`over_cpu`·`over_memory`)을 표시해야 한다(SHALL).

#### Scenario: 메모리 배율 낮추기

- **GIVEN** 8192 MiB 노드(호스트 예약 0)에서 6000 MiB VM이 켜져 있다
- **WHEN** `memory_pct`를 100에서 50으로 낮춘다
- **THEN** 200이고 그 노드는 `memory_allocatable_mib` 4096, `over_memory` `true`이며 합의 `over_nodes`는 1이다
- **AND** VM의 `spec.node`는 바뀌지 않는다

#### Scenario: 한도가 없는 클러스터

- **GIVEN** 모든 노드가 기능 `overcommit`을 알리지만 설정이 없다
- **WHEN** `GET /capacity`를 부른다
- **THEN** `limits` 칸이 없고 `overcommit_suggested`가 `true`다
- **AND** 기능을 알리지 않는 노드가 있으면 `overcommit_suggested`도 없다

### Requirement: 미리 보기는 쓰지 않고 바뀔 것을 답한다

API는 `POST /overcommit/preview`를 받으면 아무것도 쓰지 않고, 제안의 클러스터 값은 지금 값(없으면 추천값)에 합치고 노드 덮어쓰기는 준 노드의 것을 통째로 바꿔, 노드마다 지금과 제안의 한도, 바로 넘칠 노드, 더는 켜지 못할 꺼진 VM, HA N+1 판정을 답해야 한다(SHALL).

#### Scenario: 메모리 배율을 낮추는 제안

- **GIVEN** 배율 1.0·1.0인 두 노드(8192 MiB, 호스트 예약 0)에 켜진 6000 MiB VM(`node1`)과 꺼진 5000 MiB VM `db`가 있다
- **WHEN** 루트 `cluster.read`만 있는 viewer가 `{"memory_pct": 50}`을 보낸다
- **THEN** 200이고 `node1`의 `memory_allocatable_mib`는 `before` 8192, `after` 4096이다
- **AND** `over`는 `["node1"]`, `blocked_vms`에는 `db`가 있고 클러스터 리비전과 설정은 그대로다

#### Scenario: 노드 덮어쓰기 제안

- **GIVEN** 클러스터 값이 4.0·1.0이고 한 노드에 `{"cpu_pct": 800, "memory_pct": 80}`이 덮어쓰여 있다
- **WHEN** `nodes`에 그 노드의 `{"cpu_pct": 400}`만 보낸다
- **THEN** 그 노드의 `after`는 `cpu_pct` 400, `memory_pct` 100이다(`PATCH /settings`라면 `memory_pct` 80이 남는다)
- **AND** 그 노드에 `{}`를 보내면 덮어쓰기가 없는 것으로 센다

#### Scenario: 답에 드는 노드

- **GIVEN** 온라인 노드 둘, 오프라인 노드 하나, 위트니스 하나가 있다
- **WHEN** 미리 보기를 부른다
- **THEN** `nodes`는 위트니스를 뺀 노드 셋이 이름 순으로 있고, `totals_before`·`totals_after`는 온라인 노드 둘의 합이다
- **AND** 저장된 설정에 지운 노드의 덮어쓰기가 남아 있어도 거절하지 않고 무시한다

#### Scenario: 볼 수 없는 VM

- **GIVEN** 더는 켜지 못할 꺼진 VM이 둘이고 사용자는 그 가운데 하나만 볼 수 있다
- **WHEN** 그 사용자가 미리 보기를 부른다
- **THEN** `blocked_vms`에는 볼 수 있는 VM만 있고 `hidden_vms`는 1이다

#### Scenario: 받지 않는 제안

- **WHEN** `{"cpu_pct": 50}`을 보낸다
- **THEN** 400 `invalid_overcommit`이다
- **AND** 메모리 배율이 1.0을 넘는 제안에는 위험 확인을 요구하지 않는다

### Requirement: 미리 보기의 재사용과 동시 실행 제한

API는 같은 클러스터 리비전의 같은 제안에 저장된 지 5초가 안 된 결과가 있으면 다시 쓰고(결과는 8개까지 두며 넘으면 오래된 것부터 버린다), 다시 셈해야 하는데 같은 주체의 미리 보기가 아직 셈하는 중이면 429 `busy`로 거절해야 한다(SHALL).

#### Scenario: 같은 제안과 다른 제안

- **GIVEN** 리비전 7에서 한 제안의 결과가 5초 안에 저장됐다
- **WHEN** 리비전 7에서 같은 제안을 다시 부른다
- **THEN** 저장된 결과를 쓴다
- **AND** 리비전이 8이거나 `cpu_pct`가 다르면 다시 셈한다

#### Scenario: 한 주체의 동시 요청

- **GIVEN** 한 주체의 미리 보기를 셈하고 있다
- **WHEN** 같은 주체가 저장되지 않은 다른 제안을 보낸다
- **THEN** 429 `busy`이고 다시 시도할 때까지의 시간은 1초다
- **AND** 다른 주체의 요청은 받는다

### Requirement: 용량 예측의 할당 기준은 설정 배율이다

API는 `GET /forecast`에 `vcpu_ratio`가 없으면 노드별 실효 배율로 할당 vCPU와 할당 메모리의 기준을 세고, 설정 `overcommit`이 없으면 CPU 배율 4.0을 적용해야 한다(SHALL).

#### Scenario: 설정이 있을 때와 없을 때

- **GIVEN** 스레드 4개·8192 MiB(자동 호스트 예약 1433 MiB)인 노드 하나
- **WHEN** `cpu_pct` 800·`memory_pct` 50에서 `GET /forecast`를 부른다
- **THEN** `ratio_source`는 `settings`, 할당 vCPU 기준은 32, 할당 메모리 기준은 3379.5 MiB이고 실제 메모리 기준은 8192 MiB다
- **AND** 설정이 없으면 `ratio_source`는 `default`, 할당 vCPU 기준은 16이다

### Requirement: 경보 overcommit_exceeded

리더는 조건 `overcommit_exceeded` 규칙이 있으면 온라인이고 위트니스가 아닌 노드마다 `resource`(`cpu`·`memory`·`any`, 기본 `any`)의 쓴 몫이 할당 가능을 넘는 동안 경보를 울리고, 넘침이 사라지거나 한도가 꺼지면 해제해야 한다(SHALL).

#### Scenario: 울리고 풀리기

- **GIVEN** `resource` `memory` 규칙이 있고 한 노드에 할당 가능을 넘는 메모리의 VM이 켜져 있으나 한도가 없다
- **WHEN** 한도를 켠다
- **THEN** 그 노드를 대상으로 `firing` 알림이 가고 `detail`에 `is over its overcommit limit`이 있다
- **AND** `{"overcommit": null}`로 끄면 `resolved` 알림이 간다

#### Scenario: 오프라인 노드

- **GIVEN** 넘친 노드가 오프라인이다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 그 노드에는 울리지 않는다

#### Scenario: 규칙의 노드 거르기

- **GIVEN** 규칙의 `nodes`가 `["b"]`이고 노드 `a`가 넘쳤다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** `a`는 보지 않으므로 울리지 않는다

#### Scenario: 기본 규칙과 조건 묶음

- **GIVEN** 기본 규칙 `default-overcommit-exceeded`를 아직 깐 적이 없다
- **WHEN** 모든 노드가 기능 `overcommit`·`alert-safety`·`rule-builder`를 알린다
- **THEN** 그 규칙(`any`, `warning`, 300초)이 만들어지고, 사용자가 지운 뒤에는 다시 만들지 않는다
- **AND** `overcommit_exceeded`를 `any` 묶음 조건 안에 넣은 규칙은 400이다

### Requirement: CLI는 배율을 배수로 주고받는다

CLI는 `settings set overcommit.cpu`·`settings set overcommit.memory`, `node overcommit`, `overcommit preview`가 받은 배수를 1 % 단위 정수로 바꿔 보내고, 소수 둘째 자리보다 잘게 준 값은 보내지 않고 거절해야 한다(SHALL).

#### Scenario: 배수 바꾸기

- **WHEN** `settings set overcommit.cpu=x1.25 overcommit.memory=0.9`를 실행한다
- **THEN** 본문은 `{"overcommit": {"cpu_pct": 125, "memory_pct": 90}}`이다
- **AND** `overcommit.memory=1.234`는 `at most two decimals` 오류로 끝난다

#### Scenario: 한도 켜고 끄기

- **WHEN** `settings set overcommit=on`이나 `settings set overcommit=off`를 실행한다
- **THEN** 본문은 각각 `{"overcommit": {}}`와 `{"overcommit": null}`이다
- **AND** `overcommit=off overcommit.cpu=4`처럼 끄기 뒤에 배율을 주면 거절한다

#### Scenario: 노드 하나의 배율

- **GIVEN** 클러스터 값은 4.0·1.0이고 `n1`에 CPU 8.0이 덮어쓰여 있다
- **WHEN** `node overcommit n1`을 실행한다
- **THEN** `node n1: CPU ×8.0 (this node), memory ×1.0 (cluster)`를 보인다
- **AND** `--reset`은 그 노드의 덮어쓰기를 `null`로 보내고 `--cpu`·`--memory`와 함께 줄 수 없다

#### Scenario: 미리 보기 표

- **GIVEN** 지금 한도가 없다
- **WHEN** `overcommit preview`를 실행한다
- **THEN** 노드마다 `NODE`·`VCPU`·`MEMORY`·`RATIO`·`OVER` 열을 보이고 지금 값은 `unlimited`다
- **AND** `overcommit preview --node n1`처럼 배수 없이 노드만 주면 그 노드의 덮어쓰기를 지운 결과를 보인다

#### Scenario: 메모리 위험 확인

- **WHEN** `settings set overcommit.memory=1.3 --acknowledge-memory-risk`를 실행한다
- **THEN** 본문은 `{"overcommit": {"memory_pct": 130}, "acknowledge_memory_risk": true}`다
- **AND** `node overcommit`도 배수와 함께 준 `--acknowledge-memory-risk`를 같은 칸으로 보낸다

### Requirement: 메모리 배율과 보장 합의 한도

회수와 한도가 켜지고 용량을 계산할 수 있는 일반 입장에서는 CPU와 할당량에 이어 양수인 추가 보장을 물리 메모리의 VM 몫과 비교해야 한다(SHALL).

#### Scenario: 보장 합이 1 MiB 넘는다

- **WHEN** 배율 적용 후 할당 공간은 충분하지만 8192 MiB 가운데 4097 MiB를 이미 보장하고 4096 MiB가 더 필요하다
- **THEN** `memory_guarantee`로 거부한다. 비상 복구와 한도 없는 입장은 이 비교를 건너뛴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 설정이 없으면 배치에서 한도를 보지 않는다 | `crates/orbivisor-api/src/scheduler.rs::room` `crates/orbivisor-api/src/scheduler.rs::room_check_as` | `crates/orbivisor-api/src/scheduler.rs::fits_refuses_nodes_over_the_vcpu_or_memory_limit_at_the_boundary` `crates/orbivisor-api/tests/overcommit.rs::creates_and_starts_go_where_the_limit_leaves_room` `crates/orbivisor-api/src/overcommit_equivalence.rs::decisions_without_an_overcommit_setting_match_the_code_before_plan_86` | 시험 |
| 배율의 범위 | `crates/orbivisor-types/src/overcommit.rs::validate` `crates/orbivisor-api/src/settings.rs::check_overcommit` | `crates/orbivisor-types/src/overcommit.rs::validation_checks_ranges_and_override_nodes` `crates/orbivisor-api/tests/overcommit.rs::overcommit_settings_are_validated_merged_and_cleared` `crates/orbivisor-api/tests/overcommit.rs::node_overrides_merge_and_follow_node_removal` | 시험 |
| 설정 쓰기는 준 칸만 바꾼다 | `crates/orbivisor-api/src/settings.rs::OvercommitPatch` `crates/orbivisor-types/src/overcommit.rs::DEFAULT_CPU_PCT` `crates/orbivisor-types/src/overcommit.rs::DEFAULT_MEMORY_PCT` | `crates/orbivisor-api/tests/overcommit.rs::overcommit_settings_are_validated_merged_and_cleared` `crates/orbivisor-api/tests/overcommit.rs::only_cluster_admins_change_the_overcommit_settings` | 시험 (실기 미확인) |
| 노드별 덮어쓰기 | `crates/orbivisor-api/src/settings.rs::NodeOvercommitPatch` `crates/orbivisor-api/src/settings.rs::forget_overcommit_node` `crates/orbivisor-api/src/declarative/kinds/settings.rs::write` `crates/orbivisor-types/src/overcommit.rs::effective` | `crates/orbivisor-api/tests/overcommit.rs::node_overrides_merge_and_follow_node_removal` | 시험 (실기 미확인) |
| 메모리 배율 1.0 초과의 위험 확인 | `crates/orbivisor-api/src/settings.rs::settle_memory_ack` `crates/orbivisor-api/src/settings.rs::overcommit_note` `crates/orbivisor-api/src/declarative/kinds/settings.rs::memory_raise` | `crates/orbivisor-api/tests/overcommit.rs::memory_overcommit_needs_an_acknowledgement_that_is_recorded` `crates/orbivisor-api/tests/overcommit.rs::declarative_apply_and_history_restore_need_an_explicit_memory_acknowledgement` | 시험 (실기 미확인) |
| 섞인 판에서는 받지 않는다 | `crates/orbivisor-types/src/node.rs::OVERCOMMIT` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/alert.rs::is_overcommit` | `crates/orbivisor-api/tests/overcommit.rs::overcommit_waits_for_every_node_to_know_it` `crates/orbivisor-api/tests/overcommit.rs::preview_changes_nothing_and_names_what_would_change` | 시험 |
| 새 클러스터만 추천값으로 시작한다 | `crates/orbivisor-api/src/overcommit_api.rs::install_new_cluster_overcommit` | `crates/orbivisor-api/tests/overcommit.rs::new_clusters_start_with_the_recommended_limits` `crates/orbivisor-api/tests/overcommit.rs::upgraded_clusters_never_get_limits_even_without_vms` `crates/orbivisord/tests/web.rs::browser_sets_overcommit_limits` | 시험 |
| 할당 가능은 물리 몫에 배율을 곱해 내림한 값이다 | `crates/orbivisor-types/src/overcommit.rs::allocatable` `crates/orbivisor-types/src/overcommit.rs::shared_threads` `crates/orbivisor-types/src/overcommit.rs::normal_memory_mib` `crates/orbivisor-types/src/overcommit.rs::host_reserve` | `crates/orbivisor-types/src/overcommit.rs::allocatable_is_shared_threads_and_normal_memory_times_the_ratio` `crates/orbivisor-types/src/overcommit.rs::allocatable_memory_leaves_the_host_reserve_out_before_the_ratio` `crates/orbivisor-types/src/overcommit.rs::node_overrides_replace_only_the_given_ratio` | 시험 |
| 켜기로 된 VM의 몫 | `crates/orbivisor-api/src/placement.rs::committed` `crates/orbivisor-api/src/placement.rs::occupied` `crates/orbivisor-types/src/overcommit.rs::shared_vcpus` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::Load::of` | `crates/orbivisor-types/src/overcommit.rs::shared_vcpus_skip_dedicated_vms_and_count_hotplugged_cpus` `crates/orbivisor-api/src/scheduler.rs::room_is_the_old_free_memory_without_limits_and_allocatable_minus_committed_with_them` `crates/orbivisor-api/src/scheduler.rs::a_migrating_vm_counts_on_both_nodes` `crates/orbivisor-api/src/scheduler.rs::dedicated_cpus_and_hugepages_are_never_overcommitted` `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place` | 시험 |
| 한도와 같으면 들고 넘으면 들지 않는다 | `crates/orbivisor-api/src/scheduler.rs::room_check_as` `crates/orbivisor-api/src/scheduler.rs::RoomRefusal` `crates/orbivisor-api/src/scheduler.rs::fits_as` | `crates/orbivisor-api/src/scheduler.rs::fits_refuses_nodes_over_the_vcpu_or_memory_limit_at_the_boundary` `crates/orbivisor-api/src/scheduler.rs::the_host_reserve_comes_out_of_the_room_and_refusals_name_it` | 시험 |
| 만들기와 켜기는 자리가 있는 노드로 간다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::start_spec` `crates/orbivisor-api/src/vms.rs::no_node_error` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` `crates/orbivisor-api/src/scheduler.rs::room_starts` `crates/orbivisor-api/src/scheduler.rs::schedule_with` | `crates/orbivisor-api/tests/overcommit.rs::creates_and_starts_go_where_the_limit_leaves_room` `crates/orbivisor-api/tests/overcommit.rs::pinned_starts_move_or_refuse_with_the_overcommit_code` `crates/orbivisor-api/tests/overcommit.rs::growing_a_running_vm_for_the_next_restart_stays_within_the_limits` | 시험 (실기 미확인) |
| 복제와 템플릿 배포는 한도 안에서만 켠다 | `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks/clone.rs::start_node` | — | 코드 |
| 라이브 마이그레이션 대상의 한도 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::pick_migration_target` `crates/orbivisor-api/src/scheduler.rs::room_receives` `crates/orbivisor-api/src/tasks/drain.rs::target` | `crates/orbivisor-api/tests/overcommit.rs::migrations_into_a_full_node_are_refused` `crates/orbivisor-api/src/scheduler.rs::migrations_need_room_for_the_running_size` | 시험 |
| 꺼서 옮기기 대상의 한도 | `crates/orbivisor-api/src/vms.rs::start_cold_move` `crates/orbivisor-api/src/vms.rs::cold_move_fits` `crates/orbivisor-api/src/tasks/move_cold.rs::run` | — | 코드 |
| 도는 VM은 한도 안에서만 늘린다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_hotplug_memory` `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/scheduler.rs::RoomNeed` | `crates/orbivisor-api/tests/overcommit.rs::hotplug_growth_stays_within_the_limits` `crates/orbivisor-api/tests/overcommit.rs::growing_a_running_vm_for_the_next_restart_stays_within_the_limits` | 시험 |
| 노드 비우기는 한도를 넘겨 옮기지 않는다 | `crates/orbivisor-api/src/tasks/drain.rs::target` `crates/orbivisor-api/src/tasks/drain.rs::pick_target` `crates/orbivisor-api/src/scheduler.rs::overcommit_bundle_hint` | `crates/orbivisor-api/tests/overcommit.rs::drains_leave_vms_that_no_node_has_room_for` `crates/orbivisor-api/src/scheduler.rs::overcommit_hints_for_a_bundle_add_up_the_members` | 시험 |
| 최적 배치는 한도를 넘는 옮기기를 계획하지 않는다 | `crates/orbivisor-api/src/balance.rs::target_ok` `crates/orbivisor-api/src/balance.rs::fix_rules` | `crates/orbivisor-api/src/balance.rs::balancing_never_moves_a_vm_past_the_overcommit_limit` | 시험 |
| 살아 있는 노드에서 옮기는 HA는 보통 한도를 따른다 | `crates/orbivisor-api/src/ha.rs::relocate_vm` `crates/orbivisor-api/src/ha.rs::pick_live` `crates/orbivisor-api/src/ha_health.rs::restart_elsewhere` `crates/orbivisor-api/src/ha_health.rs::migrate` `crates/orbivisor-api/src/balance.rs::awaits_failback` `crates/orbivisor-api/src/scheduler.rs::replica_migration_fits_with` | — | 코드 |
| 죽은 노드의 HA 복구는 비상 천장까지 켠다 | `crates/orbivisor-types/src/overcommit.rs::failover` `crates/orbivisor-api/src/ha.rs::recovery_admission` `crates/orbivisor-api/src/ha.rs::recovery_pick` `crates/orbivisor-api/src/scheduler.rs::failover_shortfall` | `crates/orbivisor-types/src/overcommit.rs::failover_ceiling_is_cpu_x16_and_memory_never_beyond_normal_unless_acknowledged` `crates/orbivisor-api/tests/ha.rs::limits_keep_failover_starts_under_the_emergency_ceiling_but_never_strand_a_stopped_ha_vm` `crates/orbivisor-api/src/simulate.rs::a_stopped_ha_vm_is_never_stranded_by_the_limits` `crates/orbivisor-api/src/simulate.rs::failover_restarts_go_past_the_cpu_ratio_but_not_past_normal_memory` | 시험 |
| HA 용량 예약은 할당 가능 메모리로 센다 | `crates/orbivisor-api/src/scheduler.rs::ha_capacity` `crates/orbivisor-api/src/scheduler.rs::ha_room` `crates/orbivisor-api/src/vms.rs::check_ha_capacity` | `crates/orbivisor-api/src/scheduler.rs::ha_reserve_counts_allocatable_memory_under_limits` | 시험 |
| VM 미리 확인은 막지 않고 알린다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vm_checks.rs::start_node` `crates/orbivisor-api/src/scheduler.rs::overcommit_shortfall` | `crates/orbivisor-api/tests/overcommit.rs::vm_checks_warn_when_no_node_has_room_within_the_limits` `crates/orbivisor-api/src/scheduler.rs::overcommit_hints_name_the_node_with_most_room` | 시험 |
| 넘친 노드는 표시만 하고 도는 VM은 그대로 둔다 | `crates/orbivisor-types/src/overcommit.rs::NodeLimits` `crates/orbivisor-api/src/overcommit_api.rs::attach` `crates/orbivisor-api/src/dashboard.rs::get_capacity` | `crates/orbivisor-api/tests/overcommit.rs::capacity_shows_limits_overrides_and_overflow` `crates/orbivisor-types/src/overcommit.rs::node_limits_flag_overflow_past_the_boundary_and_sum` | 시험 (실기 미확인) |
| 미리 보기는 쓰지 않고 바뀔 것을 답한다 | `crates/orbivisor-api/src/overcommit_api.rs::preview` `crates/orbivisor-api/src/overcommit_api.rs::compute_full` `crates/orbivisor-api/src/overcommit_api.rs::hide` `crates/orbivisor-types/src/overcommit.rs::OvercommitPreviewRequest` | `crates/orbivisor-api/tests/overcommit.rs::preview_changes_nothing_and_names_what_would_change` `crates/orbivisor-api/tests/overcommit.rs::preview_names_only_the_vms_a_folder_scoped_user_can_see` `crates/orbivisor-api/src/overcommit_api.rs::preview_shows_before_after_over_nodes_and_blocked_vms` | 시험 (실기 미확인) |
| 미리 보기의 재사용과 동시 실행 제한 | `crates/orbivisor-api/src/overcommit_api.rs::PreviewCache` `crates/orbivisor-api/src/overcommit_api.rs::PREVIEW_TTL` `crates/orbivisor-api/src/overcommit_api.rs::preview` | `crates/orbivisor-api/src/overcommit_api.rs::preview_cache_keys_on_revision_and_proposal_and_runs_one_per_principal` | 시험 |
| 용량 예측의 할당 기준은 설정 배율이다 | `crates/orbivisor-api/src/forecast.rs::effective` `crates/orbivisor-api/src/forecast.rs::with_limits` | `crates/orbivisor-api/tests/forecast.rs::the_forecast_ratio_defaults_to_the_overcommit_setting` | 시험 |
| 경보 overcommit_exceeded | `crates/orbivisor-api/src/overcommit_api.rs::exceeded_findings` `crates/orbivisor-types/src/alert.rs::OvercommitExceeded` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-api/tests/alerts.rs::overcommit_alerts_fire_per_node_and_resolve` `crates/orbivisor-api/src/overcommit_api.rs::exceeded_findings_follow_the_resource_and_clear_without_limits` | 시험 |
| CLI는 배율을 배수로 주고받는다 | `crates/orbivisorctl/src/cli.rs::overcommit_pct` `crates/orbivisorctl/src/cli.rs::settings_set_body` `crates/orbivisorctl/src/cli.rs::node_overcommit` `crates/orbivisorctl/src/cli.rs::overcommit_preview` | `crates/orbivisorctl/src/cli.rs::settings_set_body_maps_overcommit_ratios` `crates/orbivisorctl/src/cli.rs::settings_set_sends_the_memory_risk_acknowledgement` `crates/orbivisorctl/src/cli.rs::node_overcommit_shows_and_overrides_one_node` `crates/orbivisorctl/src/cli.rs::overcommit_preview_args_rows_and_lines` | 시험 |
| 메모리 배율과 보장 합의 한도 | `crates/orbivisor-api/src/scheduler.rs::room_check` `crates/orbivisor-api/src/placement.rs::occupied_guaranteed` | `crates/orbivisor-api/src/scheduler.rs::guaranteed_memory_stays_within_the_physical_memory` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177의 `vm-ft`가 보조를 정한다. `crates/orbivisor-api/src/overcommit_api.rs::defined_on`은 꺼진 VM도 포함하는 정의량에서 주 노드와 다른 보조의 몫을 더한다. 이 분기는 코드로 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-03-overcommit-design.md`: 1절의 길 목록과, 막는 곳의 표에서 복제·VMware 이전 줄만 읽었다. 구현 전 조사라 "넘으면 막나" 칸은 지금 코드와 다르다.
  - 계획 86 `docs/superpowers/plans/2026-12-03-plan86-overcommit.md`: 설정, 하나의 셈, 비상 천장, 미리 보기, 경보를 더했다. 단계 표, 알고 받아들인 제한, 실행 후 기록을 읽었다.
  - 계획 147 `docs/superpowers/plans/2026-12-23-plan147-host-reserve.md`: 할당 가능 메모리에서 호스트 예약을 먼저 빼게 고쳤다. 문서는 읽지 않았고 코드·시험·안내서로 확인했다.
- **실기 미확인**: 계획 86은 실험실 확인(권유 → 미리 보기 → 저장 → 노드 덮어쓰기로 켜기 막힘 → 메모리 확인 → 되돌리기)이 남았다고 적었다. 그 흐름에 드는 요구사항에만 표시했다. 다른 요구사항도 실제 장비 확인 기록을 찾은 것은 아니다.
- **시험이 없는 시나리오**: 근거가 `시험`인 요구사항 가운데 다음은 코드로만 확인했다.
  - 대상 노드를 뺀 마이그레이션의 409 `no_capacity`
  - 섞인 판에서 `overcommit_exceeded` 규칙 저장을 막는 것
  - HA 용량 예약의 HTTP 응답 `ha_capacity`(셈은 단위 시험이 단언한다)
  - 미리 보기의 HTTP 응답 429 `busy`와 1초(주체마다 하나라는 제한은 단위 시험이 단언한다)
  - 최적 배치가 할당 가능 메모리를 넘는 옮기기를 빼는 것(시험은 vCPU만 단언한다)과 규칙 바로잡기 경로
  - 덮어쓰기: 없는 노드 id의 `null`을 받는 것, 선언형 적용에서 빠진 노드의 덮어쓰기를 지우는 것
  - "몫이 0인 자원과 까닭의 차례" 전체
  - 만들기와 켜기: `cluster.read`가 없는 사용자에게 `details`를 빼는 것, `PUT /vms/{key}`로 켜면 다른 노드를 고르지 않는 것
  - "넘친 노드에서 늘리지 않는 고치기" 전체(시험의 줄이기는 한도 안에서만 한다)
  - "경고를 받지 않는 요청" 전체(VM 미리 확인)
  - 미리 보기의 "노드 덮어쓰기 제안"과 "답에 드는 노드" 전체, 저장된 결과를 8개까지 두는 것
  - 지운 기본 경보 규칙을 다시 만들지 않는 것
  - CLI `overcommit preview --node`에 배수를 주지 않는 것
- **문서와 코드의 차이**:
  - `docs/guide/capacity.md` "전원(DPM)", `docs/guide/energy.md`의 거절 까닭 표 — 남은 노드가 보통 한도에 들지 않으면 까닭 `overcommit`으로 끄지 않는다 — 끄지 않는 것은 같지만 까닭은 `unmovable_vm`이다. `crates/orbivisor-api/src/simulate_api.rs::simulate_off`가 `admission_ok`를 늘 `true`로 채우고, 옮기지 못한 VM이 있으면 `crates/orbivisor-types/src/dpm.rs`가 먼저 `unmovable_vm`으로 거절한다. `false`인 때는 모르는 노드뿐인데 그때도 `blocked`가 먼저 걸린다.
  - `docs/guide/capacity.md` "어디서 막나" — 노드를 고정한 VM은 다른 노드로 켠다 — 꺼진 VM을 켤 때만 그렇다. 노드를 주고 켜진 채 만들면 다른 노드를 찾지 않고 409 `overcommit_cpu`·`overcommit_memory`다.
  - `docs/guide/capacity.md` "어디서 막나" — 라이브 마이그레이션은 409 `overcommit_*`다 — 대상 노드를 뺀 요청은 409 `no_capacity`다. 끄고 옮기기(`POST /vms/{key}/move`)도 한도에 막히면 `no_capacity`다.
  - `docs/guide/ha.md` HA 용량 예약 — 할당 가능 메모리 = 보통 메모리 × 메모리 배율 — 코드는 호스트 예약을 먼저 뺀다(계획 147 전의 식이 남았다).
  - `docs/guide/capacity.md` "어디서 막나" — VMware 이전은 꺼진 채 들여오므로 켤 때 막힌다 — 이전 규칙이 `start_after`이면 전환 Task가 한도를 보지 않고 바로 켠다(`crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_target`). 사람이 나중에 켤 때는 문서대로다.
  - `docs/guide/capacity.md` "어디서 막나", 설계 5절의 표(M18) — 복제·템플릿 배포의 켜기는 같은 길로 실패한다 — Task는 실패하지 않고 VM을 꺼진 채 만들며 경고를 남긴다(`crates/orbivisor-api/src/tasks/clone.rs::clone`).
  - `docs/guide/capacity.md` "어디서 막나" — 복원의 켜기도 같은 길로 실패한다 — 보통 복원은 늘 꺼진 VM을 만들고, 라이브 복원은 한도를 보지 않고 켜진 VM을 만든다(`crates/orbivisor-api/src/tasks/live_restore.rs::begin`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`).
  - `docs/guide/capacity.md` "섞인 판" — 막는 것으로 설정 쓰기와 미리 보기만 적었다 — `overcommit_exceeded` 규칙 저장도 409 `cluster_upgrading`이다(`crates/orbivisor-types/src/alert.rs::is_overcommit`).
  - 코드 주석 `crates/orbivisor-api/src/scheduler.rs::schedule_with` — "메모리가 모자라도 고른다(오버커밋 정책은 범위 밖)" — 한도가 있으면 후보 거르기가 한도를 보므로 고르지 않는다. 한도가 없을 때만 맞는 주석이다.
- **다루지 않는 것**:
  - 호스트 예약의 자동 값·직접 정하기·검증, 기능 `host-reserve` — `host-reserve`
  - GPU VM의 메모리를 배율과 상관없이 1.0으로 세는 것 — `vm-gpus`. 설정이 없어도 적용되고 까닭 코드 `overcommit_memory`를 함께 쓴다(꺼서 옮기기도 이때만 `overcommit_memory`다).
  - 설정이 없을 때도 미할당 메모리(호스트 예약을 뺀 것)가 모자라면 막는 것 — 라이브 마이그레이션 `live-migration`과 메모리 핫플러그 `vm-hotplug`(409 `no_capacity`), 비우기 `node-maintenance`, 최적 배치 `optimal-placement`
  - 전원 관리의 끄기 판정(남은 노드가 보통 한도에 드는지)과, 자리가 없어 409 `no_node`가 난 만들기·켜기가 대기 노드를 깨우는 신호 — `dpm`
  - 꺼서 옮기기의 나머지 조건과 순서 — `cold-move`
  - HA 복구의 순서·규칙 — `ha-recovery`, 복제본 — `local-replication`. HA N+1 판정과 `POST /simulate` — `ha-simulation`. 시뮬레이션의 `overcommitted`는 비상 천장이 아니라 설정 배율을 넘은 노드의 표시다.
  - 복구 보류를 풀 때(`POST /cluster/restore-confirm`) 이미 다른 노드에서 도는 VM을 그 노드에 켜진 채 배정하는 것 — `cluster-restore`. 도는 자리를 기록에 맞추는 일이라 한도를 보지 않는다.
  - 묶음 만들기가 앞 VM의 자리를 센 채 다음 VM의 노드를 고르는 것 — `vm-batch`. 다른 클러스터에서 받을 때 꺼서 옮기는 VM도 켜질 VM으로 세는 것 — `fleet-incoming`
  - 배치 점수와 `GET /placement`의 메모리 기준이 한도가 있으면 보통 메모리로 바뀌는 것 — `placement-scoring`. 추천 적용이 한도를 다시 보고 409 `recommendation_stale`로 거절하는 것 — `optimal-placement`
  - `GET /capacity`·`GET /forecast`의 나머지 칸과 셈, CLI `capacity`의 한도 줄과 권유 줄 — `capacity`
  - 웹 화면의 배율 설정 카드 — `settings-ui`, 노드 배율 대화상자 — `nodes`
- **남은 의문**: 아래는 모두 코드로만 확인했고 재현하지 않았다.
  - 결함 의심: 노드가 정해진 VM이 아직 꺼지는 중일 때 `start`를 보내면, 노드가 한도에 막혀도 409 없이 `power`를 `running`으로 쓴다. 꺼지는 VM은 쓴 몫에서 빠지므로 그 사이 다른 VM이 자리를 쓰면 한도를 넘는다. 주석은 이런 VM을 옮기지 않는다고만 하고 한도를 넘겨도 된다고는 하지 않는다. `crates/orbivisor-api/src/vms.rs::start_spec`
  - 결함 의심: 라이브 복원은 한도를 보지 않고 켜진 VM을 만들고, 복원 중 강제로 끈 VM의 `start`도 한도를 보지 않는다. 주석은 자리를 다시 고르지 않는 까닭만 적었고, 안내서는 복원의 켜기도 막힌다고 한다. `crates/orbivisor-api/src/tasks/live_restore.rs::begin`, `crates/orbivisor-api/src/vms.rs::act_on_vm`
  - 결함 의심: 메모리를 담은 스냅샷으로 되돌리면 한도를 보지 않고 켠다. 꺼져 있던 VM이거나 스냅샷의 크기가 지금보다 크면 한도를 넘을 수 있다. 재시작은 커질 크기를 끄기 전에 본다. `crates/orbivisor-api/src/tasks/snapshot.rs`가 부르는 `crates/orbivisor-api/src/tasks.rs::set_power`
  - 결함 의심: VMware 전환의 `start_after`가 한도를 보지 않고 켠다. 계획 86의 목표와 안내서는 켤 때 막힌다고 한다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_target`
  - 결함 의심: 단순 네트워크를 SDN으로 옮기며 VM을 껐다 켤 때, 스펙이 도는 크기보다 커도 한도를 보지 않는다. 재시작 동작은 같은 경우를 거절한다. `crates/orbivisor-api/src/tasks/network_migrate.rs::restart`
  - 결함 의심: 한도에는 자리가 있고 hard 배치 규칙만 막은 VM에도 `POST /vm-checks`가 경고 `overcommit`을 붙인다. 함수의 주석은 한도 말고 막는 것이 있으면 까닭을 내지 않는다고 한다. `crates/orbivisor-api/src/scheduler.rs::overcommit_hint_for`, `crates/orbivisor-api/src/vm_checks.rs::start_node`
  - 결함 의심: 노드 로컬 풀 디스크가 있는 VM은 한도에만 막혀도 비우기의 까닭이 `no node with capacity`다. 까닭을 셈할 때 옮길 디스크를 빈 목록으로 넘겨 모든 노드가 디스크 조건에서 떨어진다. 비우기의 주석은 한도에만 막히면 그 까닭을 적는다고 한다. `crates/orbivisor-api/src/scheduler.rs::overcommit_hint_for`, `crates/orbivisor-api/src/tasks/drain.rs::target`
  - 결함 의심: CLI `settings set overcommit.cpu=4 overcommit=off`처럼 끄기가 뒤에 오면 거절하지 않고 `null`만 보낸다. 순서를 바꾸면 거절한다. `crates/orbivisorctl/src/cli.rs::settings_set_body`
  - 결함 의심: CLI `capacity`의 메모리 한도 줄은 셈을 `보통 메모리 × 배율`로 적고 호스트 예약을 빼지 않아, 예약이 있으면 적힌 셈과 할당 가능 값이 맞지 않는다. 거절 글과 경보 글은 예약을 적는다. `crates/orbivisorctl/src/cli.rs::capacity_limit_line`
  - 의문: 미리 보기의 `over`에는 오프라인 노드도 들어가지만 합의 `over_nodes`와 경보는 온라인 노드만 센다. 의도인지 정하지 못했다. `crates/orbivisor-api/src/overcommit_api.rs::compute_full`
