# optimal-placement

> 기준 main `a4202cbb` (2026-12-30) · 도메인 placement · 계보 계획 53, 55, 64, 86, 94, 106, 133, 143, 147, 192 · 안내서 `docs/guide/ha.md#최적-배치`

## Purpose

최적 배치는 노드가 보낸 실제 부하로 노드 사이의 기울기를 재고, 도는 VM을 어느 노드로 옮기면 나아지는지 추천하거나 스스로 라이브
마이그레이션한다. 배치 규칙을 어긴 채 도는 VM도 맞는 노드로 옮긴다. 노드 부하를 고르게 하려는 운영자가 웹·CLI·API로 상태를 보고
추천을 적용하며, 클러스터 관리자가 설정 `placement`로 동작을 정한다.

## Requirements

### Requirement: 볼 수 없는 VM의 추천은 수로만 알린다

API는 요청자가 볼 수 없는 VM의 추천을 `recommendations`와 추천 목록에서 빼고, `GET /placement`에서는 뺀 수를 `hidden_recommendations`로
알려야 한다(SHALL).

#### Scenario: 같은 상태에 디스크 이동 추천이 있다

- **WHEN** `GET /placement`로 VM 배치 결과를 읽는다
- **THEN** `storage`는 응답에서 뺀다. 디스크 이동은 `GET /storage-balance`에서 별도 권한 검사 뒤 읽는다

#### Scenario: 루트의 `cluster.read`만 가진 사용자

- **GIVEN** VM `web`의 추천이 하나 있고, 사용자는 루트의 `cluster.read`만 있어 VM을 하나도 볼 수 없다
- **WHEN** 그 사용자가 `GET /placement`와 `GET /placement/recommendations`를 부른다
- **THEN** 둘 다 200이고 어느 답에도 이름 `web`이 없으며, `hidden_recommendations`는 1이다

#### Scenario: 모두 볼 수 있는 관리자

- **WHEN** 관리자가 `GET /placement`를 부른다
- **THEN** 추천이 그대로 보이고 답에 `hidden_recommendations` 칸이 없다

#### Scenario: 추천 목록을 읽을 권한이 없다

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 `GET /placement/recommendations`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 불균형은 CPU와 메모리 표준편차의 평균이다

리더는 불균형을 대상 노드들의 CPU 사용률 모표준편차와 메모리 사용률 모표준편차의 평균으로 재고, 마지막 회차의 값을 `imbalance`의
`cpu_pct`·`mem_pct`·`total_pct`로 알려야 한다(SHALL).

#### Scenario: 한 노드만 바쁘다

- **GIVEN** 노드 셋의 CPU 사용률이 90%, 10%, 10%이고 메모리 사용률은 같다
- **WHEN** 회차가 돈 뒤 `GET /placement`를 부른다
- **THEN** `cpu_pct`는 377, `mem_pct`는 0, `total_pct`는 189다

#### Scenario: 대상이 아닌 노드

- **WHEN** 위트니스이거나, 오프라인이거나, 유지보수 중이거나, 종료 표시가 있거나, macOS(HVF)이거나, 신선한 요약이 없거나, CPU 수나
  메모리를 모르는 노드가 있다
- **THEN** 그 노드는 불균형의 셈에도, 균형 옮기기의 원본과 대상에도 들지 않는다

### Requirement: 회차는 리더에서만 5분마다 돈다

리더는 자리를 10초마다 보아, 리더가 된 것을 본 60초 뒤에 첫 회차를, 그 뒤로 5분마다 회차를 돌려 추천을 새로 계산하고, 리더 자리를 잃은 것을
보면 가진 결과를 비워야 한다(SHALL).

#### Scenario: 리더가 바뀐다

- **GIVEN** 리더의 회차가 VM `web`의 추천을 냈다
- **WHEN** 다른 노드가 리더가 된다
- **THEN** 앞 리더의 추천은 사라지고, 새 리더가 리스로 부하를 다시 받아 제 회차에서 `web`을 새 `id`로 다시 추천한다

#### Scenario: 회차마다 새 추천

- **WHEN** 같은 부하로 다음 회차가 돈다
- **THEN** 추천은 새 `id`를 받고 앞 회차의 `id`는 더는 없다
- **AND** `last_run`은 이번 회차의 시각, `next_run`은 다음 회차의 시각이다

#### Scenario: 복구 보류 중

- **GIVEN** 상태 백업에서 되살린 클러스터가 아직 복구 보류 중이다
- **WHEN** 회차 때가 된다
- **THEN** 회차를 돌지 않고 VM을 옮기지 않는다

### Requirement: 쉬는 까닭이 있으면 계산하지 않고 까닭을 알린다

리더는 회차 때 쉬는 까닭이 있으면 옮기기를 계산하지 않고 정해진 차례의 첫 까닭을 `paused`에 적어야 한다(SHALL).

#### Scenario: 유지보수 중인 노드

- **GIVEN** 모드는 `auto`이고 노드 `b`가 유지보수 중이다
- **WHEN** 회차가 돈다
- **THEN** `paused`는 `node "b" is in maintenance`이고 마이그레이션 Task를 만들지 않는다
- **AND** 유지보수를 끝내면 다음 회차가 다시 옮긴다

#### Scenario: 까닭의 차례

- **WHEN** 회차가 쉬는 까닭을 본다
- **THEN** 모드 `off`, `placement`를 모르는 노드, 유지보수 중인 노드, 종료 표시가 있는 노드, 리스가 `fence_after`보다 오래됐고 켜진 HA VM이 있는 노드, HA
  되돌아가기를 기다리는 VM, 신선한 요약이 있는 대상 노드가 둘 미만, 끝나지 않은 마이그레이션 2개 이상의 차례로 본다

#### Scenario: 마이그레이션이 둘 진행 중

- **GIVEN** 누가 만들었든 끝나지 않은 `vm-migrate` Task가 둘이다
- **WHEN** 회차가 돈다
- **THEN** `paused`는 `2 migrations are in progress`이고 추천이 없다

### Requirement: HA 되돌아가기를 10분까지 기다린다

리더는 HA가 켜진 VM을 그룹의 더 우선인 살아 있는 노드로 되돌릴 수 있으면, 그 노드가 살아 있음을 본 지 10분이 지날 때까지 쉬어야
한다(SHALL).

#### Scenario: 우선 노드가 막 돌아왔다

- **GIVEN** VM `h`의 HA 그룹에서 노드 `b`가 지금 노드보다 우선순위가 높고, 리더가 `b`가 살아 있음을 본 지 1분이다
- **WHEN** 회차가 돈다
- **THEN** `paused`는 `waiting for HA failback of VM "h"`다

#### Scenario: HA가 되돌리지 못한다

- **WHEN** 그룹이 `nofailback`이거나, `b`의 남은 메모리가 모자라거나, VM에 HA 끄기 요청이 있거나, `b`가 살아 있음을 본 지 10분이 됐다
- **THEN** 되돌아가기를 기다리지 않는다

### Requirement: 기본 모드는 추천만 한다

리더는 모드가 `recommend`이면 옮기기를 5개까지 추천으로만 남기고 마이그레이션 Task를 만들지 않아야 한다(SHALL).

#### Scenario: 바쁜 노드의 VM

- **GIVEN** 설정이 기본값이고 노드 `a`만 CPU 90%이며 `a`에서 메모리 1024 MiB인 VM `web`이 돈다
- **WHEN** 회차가 돈다
- **THEN** 추천이 하나 있고 `vm_name`은 `web`, `from_name`은 `a`, `reason`은 `balance`, `cost_mib`는 1024이며 `gain_pct`는 0보다 크다
- **AND** `task` 칸이 없고 마이그레이션 Task가 생기지 않는다

#### Scenario: 추천 목록만 읽는다

- **WHEN** `GET /placement/recommendations`를 부른다
- **THEN** `GET /placement`의 `recommendations`와 같은 목록을 준다
- **AND** 리더가 아닌 노드가 리더에서 받지 못하면 똑같이 503 `placement_unavailable`이다

### Requirement: `auto`는 진행 중인 것과 합쳐 둘까지 스스로 옮긴다

리더는 모드가 `auto`이면 끝나지 않은 마이그레이션과 합쳐 2개가 될 때까지 `vm-migrate` Task를 만들고, 시작한 옮기기마다 감사 로그에
`placement.move`를 남겨야 한다(SHALL).

#### Scenario: 옮길 VM이 넷

- **GIVEN** 모드 `auto`, `threshold` 1이고 바쁜 노드 `a`에 옮길 수 있는 VM이 넷 있다
- **WHEN** 회차가 돈다
- **THEN** 마이그레이션 Task는 둘만 생기고 다음 회차는 쉰다
- **AND** 감사 항목은 둘이고 사용자가 비어 있으며, 대상은 `vms/<VM 이름>`이다

#### Scenario: 감사의 설명

- **WHEN** VM `v2`를 `a`에서 `b`로 옮기기 시작했고, 같은 회차에서 먼저 고른 VM `v1`은 거절됐다
- **THEN** 설명은 `auto: v2 a -> b (balance), imbalance 20.0% -> 17.0%, cost 1024 MiB` 꼴이고, 거절된 옮기기의 효과는 세지 않는다
- **AND** 상태의 `recommendations`에는 시작한 옮기기만 `task`와 함께 남는다

#### Scenario: 거절된 옮기기

- **WHEN** 고른 옮기기를 마이그레이션이 거절한다
- **THEN** 상태의 `recommendations`와 감사 로그에 남지 않고, 로그는 VM마다 한 번만 남기며, 다음 회차에 다시 본다

#### Scenario: 규칙 바로잡기의 설명

- **WHEN** 규칙 `on-b`와 `zone`을 바로잡으려고 VM을 옮긴다
- **THEN** 설명의 괄호는 `(rule on-b, zone)`이다

### Requirement: 균형 옮기기는 문턱을 넘으면 시작해 0.8배 아래에서 멈춘다

리더는 불균형이 `threshold`를 넘으면 균형 옮기기를 시작하고, 시작한 뒤에는 불균형이 `threshold`의 0.8배 아래가 될 때까지 회차를 이어
계속해야 한다(SHALL).

#### Scenario: 문턱에 못 미친 채 시작하지 않는다

- **GIVEN** `threshold`는 15이고 불균형은 약 14.4%다
- **WHEN** 균형 옮기기 중이 아닌 리더의 회차가 돈다
- **THEN** 옮기기가 없다

#### Scenario: 시작한 뒤 문턱 아래로 내려왔다

- **GIVEN** 앞 회차에서 불균형이 15%를 넘어 균형 옮기기를 시작했다
- **WHEN** 불균형이 약 12.5%인 회차가 돈다
- **THEN** 옮기기를 계속 추천한다
- **AND** 12% 아래로 내려가면 멈춘다

### Requirement: 한 노드만 뜨거우면 문턱 아래여도 던다

리더는 한 노드의 CPU나 메모리 사용률이 평균보다 `threshold`의 2배 넘게 높으면 불균형이 문턱 아래여도 그 노드의 VM을 옮길 후보로 삼아야
한다(SHALL).

#### Scenario: 열 노드 가운데 하나

- **GIVEN** `threshold`는 15이고 노드 열 가운데 하나만 CPU 90%, 나머지는 30%라 불균형은 약 9%다
- **WHEN** 회차가 돈다
- **THEN** 옮기기가 있고 모두 그 바쁜 노드에서 떠난다

### Requirement: 불균형을 넉넉히 줄이는 옮기기만 고른다

리더는 사용률이 큰 노드 5대의 VM과 작은 노드 10대의 짝 가운데 불균형을 가장 많이 줄이는 옮기기를 하나씩 고르되, 두 노드의 사용률 차이가
`threshold`보다 작거나 효과가 0.5%포인트 또는 비용 1 GiB당 0.2%포인트에 못 미치는 것은 고르지 않아야 한다(SHALL).

#### Scenario: 효과가 비용에 못 미치는 큰 VM

- **GIVEN** 바쁜 노드에 메모리 32 GiB인 VM `big`과 1 GiB인 VM `small`이 있고, `big`의 효과가 더 크지만 GiB당 약 0.12%포인트다
- **WHEN** 회차가 돈다
- **THEN** `small`만 고른다

#### Scenario: 효과가 너무 작다

- **GIVEN** `threshold`는 1이고 불균형은 약 1.6%이며, 가장 나은 옮기기가 0.16%포인트만 줄인다
- **WHEN** 회차가 돈다
- **THEN** 옮기기가 없다

#### Scenario: 두 노드가 비슷하다

- **GIVEN** `threshold`는 15이고, 옮길 수 있는 VM이 있는 노드와 받을 노드의 사용률 차이는 12%포인트다
- **WHEN** 불균형이 24%를 넘는 회차가 돈다
- **THEN** 그 옮기기를 고르지 않는다

#### Scenario: 노드가 많다

- **GIVEN** 대상 노드가 n대다
- **WHEN** 옮기기의 효과를 두 하한과 견준다
- **THEN** 줄어드는 불균형에 n / 2를 곱한 값으로 견준다. 비용은 VM의 RSS와 `memory_mib` 가운데 큰 값이다

### Requirement: `pack` 정책이면 균형 옮기기를 하지 않는다

리더는 정책이 `pack`이면 균형 옮기기를 고르지 않고 규칙 바로잡기만 해야 한다(SHALL).

#### Scenario: `pack`과 `auto`

- **GIVEN** 설정이 `{"mode": "auto", "policy": "pack"}`이고 한 노드가 바쁘지만 배치 규칙을 어긴 VM은 없다
- **WHEN** 회차가 돈다
- **THEN** `imbalance`는 있고 `paused`는 `policy is pack`이며 옮기기가 없다

### Requirement: 규칙을 어긴 채 도는 VM은 문턱과 상관없이 먼저 옮긴다

리더는 균형 옮기기보다 먼저, 살아 있는 노드에서 hard 배치 규칙이나 노드 그룹의 soft 아끼기를 어긴 채 도는 VM을 규칙에 맞는 살아 있는
노드로 옮길 것으로 골라야 한다(SHALL).

#### Scenario: hard 규칙 위반

- **GIVEN** `threshold`는 50이고, VM `v3`는 규칙 `on-c`가 정한 노드 `c`가 아닌 `a`에서 돈다
- **WHEN** 회차가 돈다
- **THEN** `v3`를 `c`로 옮기는 하나만 고르고 `reason`은 `rule`, `rules`는 `["on-c"]`다

#### Scenario: HA 그룹 밖의 노드

- **GIVEN** HA VM의 그룹 `g`가 `restricted`이고 `nofailback`이며, VM이 그룹에 없는 노드에서 돈다
- **WHEN** 회차가 돈다
- **THEN** 그룹의 노드로 옮기는 것을 고르고 `rules`에 `ha-group:g`가 있다

#### Scenario: GPU 노드 아끼기

- **GIVEN** 노드 그룹 `gpus`가 GPU VM을 위해 soft로 아끼는 노드에서 GPU 없는 VM이 돈다
- **WHEN** 회차가 돈다
- **THEN** 그룹 밖 노드로 옮기는 것을 고르고 `rules`는 `["reserve:gpus"]`다

#### Scenario: 그 밖의 soft 규칙

- **WHEN** VM이 soft 배치 규칙만 어긴 채 돈다
- **THEN** 규칙 바로잡기로 옮기지 않는다

#### Scenario: 살아 있지 않은 노드

- **WHEN** VM이 도는 노드나 옮길 노드를 리더가 살아 있다고 보지 않는다
- **THEN** 규칙 바로잡기로 옮기지 않는다

#### Scenario: 받을 수 없는 노드

- **WHEN** 규칙에 맞는 노드의 남은 메모리가 모자라거나, 그 노드에서 이 VM에 영향을 주는 HA 검사가 실패하거나, 그 노드가 macOS(HVF)다
- **THEN** 그 노드로는 옮기지 않고, 남는 노드가 없으면 VM을 그대로 둔다

#### Scenario: 균형 옮기기와 함께 고른다

- **WHEN** 바로잡을 VM과 균형 옮기기로 옮길 VM이 함께 있다
- **THEN** 규칙 바로잡기를 먼저 고르고, 둘을 합쳐 5개까지 고른다. `auto`이면 진행 중인 마이그레이션까지 합쳐 2개다

### Requirement: 옮기면 안 되는 VM은 건드리지 않는다

리더는 균형 옮기기와 규칙 바로잡기에서 고정했거나 라이브로 옮길 수 없거나 다른 작업이 걸린 VM을 빼야 한다(SHALL).

#### Scenario: 고정하거나 옮길 수 없는 VM

- **WHEN** VM이 `placement.pinned`이거나, 템플릿이거나, 실행 중이 아니거나, GPU VM이거나, 기밀 VM이거나, 전용 CPU로 돌거나, 다른 클러스터로 옮기는
  중이다
- **THEN** 옮기지 않는다

#### Scenario: 노드 로컬 풀의 디스크

- **GIVEN** VM의 디스크가 공유가 아닌 풀에 있다
- **WHEN** 복제 대상이 없다
- **THEN** 옮기지 않는다
- **AND** 복제 대상이 있으면 쓸 수 있는 복제본이 있는 노드로만 균형 옮기기를 한다

#### Scenario: 걸린 작업

- **WHEN** VM에 끝나지 않은 스냅샷 만들기·되돌리기, 복제, 백업, 전원, 마이그레이션, 핫플러그 Task나 그 디스크의 크기 늘리기 Task가 있거나, 하드웨어
  변경이 끝나지 않았거나, HA의 끄기 요청이나 옮겨 달라는 요청이 있다
- **THEN** 옮기지 않는다

#### Scenario: 묶인 VM

- **WHEN** hard `affinity` 상대가 켜져 있고 노드에 자리 잡았다
- **THEN** 옮기지 않는다. 상대가 꺼져 있으면 옮길 수 있다

### Requirement: 한 번 옮긴 VM은 1시간 동안 다시 옮기지 않는다

리더는 1시간 안에 마이그레이션 Task를 만들었거나 HA가 복구하거나 옮겼거나 이 리더가 옮긴 VM을 옮기지 않아야 한다(SHALL).

#### Scenario: 옮긴 뒤 받은 노드가 바빠졌다

- **GIVEN** `auto`가 VM `web`을 옮겼고 그 마이그레이션이 끝났다
- **WHEN** 받은 노드가 CPU 90%가 되어 불균형이 문턱을 넘는다
- **THEN** 1시간이 지나기 전에는 `web`을 다시 옮기지 않는다

#### Scenario: 1시간이 지났다

- **WHEN** 마지막 마이그레이션 Task를 만든 지 61분이 됐다
- **THEN** 다시 옮길 수 있다

### Requirement: 받는 노드는 VM을 받을 자리와 조건이 맞아야 한다

리더는 균형 옮기기의 대상에서 남은 메모리가 모자라거나, 노드 조건에 맞지 않거나, 이 VM에 영향을 주는 HA 검사가 실패했거나, 옮기면 배치 규칙이
나빠지거나, HA 그룹 우선순위가 지금보다 낮은 노드를 빼야 한다(SHALL).

#### Scenario: HA 검사가 실패한 노드

- **GIVEN** 가장 한가한 노드 `b`에서 VM의 스토리지 풀을 보는 HA 검사가 실패한다
- **WHEN** `auto`의 회차가 돈다
- **THEN** 덜 한가한 다른 노드로 옮긴다

#### Scenario: 메모리와 규칙

- **WHEN** 대상의 남은 메모리(호스트 예약을 뺀 것)가 VM의 1024 MiB보다 1 MiB 모자라거나, 옮기면 hard 규칙을 어기거나, soft 벌점이 지금보다 는다
- **THEN** 그 노드로는 옮기지 않는다

#### Scenario: 도는 하드웨어

- **WHEN** 대상 노드가 VM이 지금 쓰는 핫플러그 배치로 켤 수 없다
- **THEN** 그 노드로는 옮기지 않는다

### Requirement: 막 돌아온 노드와 막 옮긴 노드는 균형 옮기기에 쓰지 않는다

리더는 살아 있음을 계속 본 지 90초가 되지 않은 노드를 균형 옮기기의 대상에서, 5분 안에 만들어 끝난 마이그레이션의 원본과 대상 노드를 균형
옮기기의 원본과 대상에서 빼야 한다(SHALL).

#### Scenario: 막 돌아온 노드

- **GIVEN** 한가한 노드 `b`와 `c` 가운데 `b`는 막 돌아왔다
- **WHEN** 회차가 돈다
- **THEN** 균형 옮기기는 모두 `c`로 간다

#### Scenario: 막 끝난 마이그레이션

- **GIVEN** 다른 VM이 `b`에서 바쁜 `a`로 옮긴 마이그레이션을 60초 전에 만들었고 이미 끝났다
- **WHEN** 회차가 돈다
- **THEN** `a`에서 떠나는 균형 옮기기가 없다
- **AND** 만든 지 301초가 되면 다시 있고, 규칙 바로잡기는 그동안에도 한다

### Requirement: 옮겨 가는 VM은 갈 노드에 센다

리더는 회차의 계산에서 끝나지 않은 마이그레이션의 VM을 원본이 아니라 대상 노드의 CPU와 메모리에 세야 한다(SHALL).

#### Scenario: 갈 자리가 이미 약속됐다

- **GIVEN** 가장 한가한 `b`로 메모리 7 GiB인 VM이 옮겨 가는 중이라 `b`의 남은 자리가 모자란다
- **WHEN** 바쁜 `a`의 VM을 옮길 노드를 고른다
- **THEN** 다음으로 한가한 `c`를 고른다

### Requirement: 추천 적용은 리더에서 마이그레이션 Task를 만든다

API는 `POST /placement/recommendations/{id}/apply`를 리더 노드에서만 받아, 그 추천의 VM을 추천한 노드로 옮기는 `vm-migrate` Task를 만들고 202로
답해야 한다(SHALL).

#### Scenario: 적용

- **WHEN** VM의 `vm.migrate`가 있는 운영자가 리더에서 추천을 적용한다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-migrate`, `spec.op.node`가 추천의 `to`인 Task다
- **AND** 게시된 추천의 `task`가 그 Task의 id이고, 감사 설명은 `placement recommendation <id>`다

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드에 적용을 부른다
- **THEN** 409 `recommendation_stale`이고 문구가 요청을 보낼 리더 노드의 이름을 적는다. 리더로 대신 보내지 않는다

#### Scenario: 사라진 추천

- **WHEN** 지금 추천에 없는 id나 UUID가 아닌 글로 적용을 부른다
- **THEN** 404 `recommendation_not_found`다

### Requirement: 추천을 적용하려면 그 VM의 마이그레이션 권한이 있어야 한다

API는 추천을 적용할 때 추천된 VM의 `vm.migrate`를 요구해야 한다(SHALL).

#### Scenario: 뷰어

- **WHEN** 어디에도 `vm.migrate`가 없는 뷰어가 추천을 적용한다
- **THEN** 403이고 Task를 만들지 않는다

### Requirement: 적용할 때 지금 상태로 조건을 다시 본다

API는 추천을 적용하기 직전에 한 번에 하나씩 지금 상태로 모드, 진행 중인 마이그레이션 수, 쉬는 까닭, VM, 받는 노드를 다시 보고, 맞지 않으면
Task를 만들지 않고 409로 거절해야 한다(SHALL).

#### Scenario: 같은 추천을 다시 적용한다

- **GIVEN** 추천을 적용해 만든 마이그레이션 Task를 원본 노드가 아직 시작하지 않았다
- **WHEN** 같은 추천을 다시 적용한다
- **THEN** 409 `recommendation_stale`이고 문구에 `busy with a task`가 있다
- **AND** Task가 시작돼 VM이 옮기는 중이면 코드는 같고 문구에 `not running`이 있다

#### Scenario: 고정한 VM

- **GIVEN** 추천이 나온 뒤 그 VM을 고정했다
- **WHEN** 추천을 적용한다
- **THEN** 409 `vm_pinned`다

#### Scenario: 마이그레이션이 둘 진행 중

- **GIVEN** 끝나지 않은 마이그레이션이 하나 있다
- **WHEN** 추천 둘을 동시에 적용한다
- **THEN** 하나는 202이고 다른 하나는 409 `placement_busy`다

#### Scenario: 그사이 유지보수를 시작했다

- **GIVEN** 추천이 나온 뒤 노드 `b`를 유지보수로 두었다
- **WHEN** 추천을 적용한다
- **THEN** 409 `recommendation_stale`이고 문구에 `balancer paused: node "b" is in maintenance`가 있다

#### Scenario: 균형 추천의 받는 노드가 맞지 않는다

- **GIVEN** 추천의 `reason`이 `balance`다
- **WHEN** 받는 노드에서 이 VM의 HA 검사가 실패하거나, 남은 메모리나 오버커밋 한도의 자리가 모자라거나, 옮기면 배치 규칙이 나빠지거나, 리더가 그
  노드가 살아 있음을 본 지 90초가 되지 않았다
- **THEN** 409 `recommendation_stale`이고 문구가 까닭을 적는다
- **AND** 불균형과 옮기기의 효과, 5분 안에 끝난 마이그레이션의 노드인지는 다시 보지 않는다

#### Scenario: 규칙 추천의 받는 노드가 맞지 않는다

- **GIVEN** 추천의 `reason`이 `rule`이다
- **WHEN** 리더가 받는 노드가 살아 있다고 보지 않거나, 그 노드에서 이 VM의 HA 검사가 실패한다
- **THEN** 409 `recommendation_stale`이다
- **AND** 살아 있음을 본 지 90초가 되지 않은 것으로는 거절하지 않는다

#### Scenario: 다시 보기를 지난 뒤 마이그레이션이 거절한다

- **WHEN** VM이 그사이 다른 노드에서 켜졌거나, 규칙 추천의 받는 노드에 메모리가 모자라거나 그 노드가 hard 배치 규칙을 어긴다
- **THEN** 마이그레이션의 코드 그대로 409 `vm_moved`, `no_capacity`, `placement_rule`이다

### Requirement: 설정은 준 값만 바꾸고 기본값은 적지 않는다

API는 `PATCH /settings`의 `placement`에서 준 값만 바꾸고, 1~50을 벗어난 `threshold`는 400 `invalid_request`로 거절하며, 모두 기본값(`balance`,
`recommend`, 15)이면 설정에 적지 않아야 한다(SHALL).

#### Scenario: 정책만 바꾼다

- **GIVEN** 설정이 `{"mode": "auto", "threshold": 20}`이다
- **WHEN** 관리자가 `{"placement": {"policy": "pack"}}`를 보낸다
- **THEN** 200이고 `placement`는 `{"policy": "pack", "mode": "auto", "threshold": 20}`이다

#### Scenario: 범위 밖의 값과 모르는 칸

- **WHEN** `threshold`에 0이나 51을, `policy`에 `spread`를, 또는 모르는 칸 `interval`을 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 기본값으로 되돌린다

- **WHEN** 세 값을 모두 기본값으로 보낸다
- **THEN** 200이고 답의 `spec`에 `placement` 칸이 없다

#### Scenario: 운영자

- **WHEN** 루트의 `cluster.admin`이 없는 운영자가 `placement`를 바꾼다
- **THEN** 403 `forbidden`이다

### Requirement: 모든 노드가 기능을 알릴 때만 설정과 고정을 받는다

API는 `placement`를 알리지 않은 노드가 하나라도 있으면 설정 `placement` 바꾸기와 VM의 `spec.placement` 저장을 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 롤링 업그레이드 중의 설정

- **GIVEN** `placement`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `{"placement": {"mode": "off"}}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 설정은 그대로다

#### Scenario: VM 고정

- **WHEN** 같은 상태에서 VM의 `placement.pinned`를 `true`로 저장한다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `pinned: false`만 담은 `placement`는 저장하지 않으므로 받는다

#### Scenario: 받은 백업의 고정

- **WHEN** 같은 상태에서 고정한 VM의 백업을 받는다
- **THEN** 거절하지 않고 `placement`를 버린 채 저장한다

### Requirement: 최적 배치 설정을 바꾸면 추천을 곧 비운다

리더는 최적 배치 설정이 바뀌면 다음 회차를 기다리지 않고 게시된 추천을 비워야 한다(SHALL).

#### Scenario: 문턱을 바꾼다

- **GIVEN** 추천이 하나 있고 다음 회차는 멀었다
- **WHEN** 관리자가 `threshold`를 50으로 바꾼다
- **THEN** 다음 회차 전에 추천이 빈다
- **AND** `ha_start_concurrency` 같은 다른 설정을 바꾸면 추천은 그대로다

### Requirement: CLI는 같은 API로 추천을 보이고 적용한다

CLI는 `placement recommendations`·`placement set`·`placement apply`로 같은 API를 부르고, `placement apply`의 id는 전체, 앞부분, 끝부분
가운데 하나로 추천 하나를 찾아야 한다(SHALL).

#### Scenario: 준 값만 보낸다

- **WHEN** `orbivisorctl placement set --mode auto`를 실행한다
- **THEN** `PATCH /settings`의 본문은 `{"placement": {"mode": "auto"}}`이고 `placement settings updated`를 출력한다
- **AND** 옵션을 하나도 주지 않으면 요청 없이 `give --mode, --policy or --threshold`로 실패한다

#### Scenario: 표의 짧은 id로 적용한다

- **GIVEN** `placement recommendations`의 표는 추천 id의 끝 12자를 보인다
- **WHEN** 그 12자로 `placement apply`를 실행한다
- **THEN** 맞는 추천을 적용하고 `vm web: moving from a to b (task <id>)`를 출력한다

#### Scenario: 맞는 추천이 없거나 여럿이다

- **WHEN** 준 id에 맞는 추천이 없거나 둘 이상이다
- **THEN** 적용 요청을 보내지 않고 실패한다

### Requirement: 웹 화면은 추천을 권한이 있는 사람에게만 적용하게 한다

웹 화면 `/placement`는 상태를 15초마다 다시 읽고, 적용 단추는 어느 한 곳에라도 `vm.migrate`가 있는 사용자에게만, 설정 단추는 설정을 바꿀 수 있는 사용자에게만
보여야 한다(SHALL).

#### Scenario: 뷰어

- **WHEN** 뷰어가 화면을 연다
- **THEN** 노드 부하와 추천은 보이고 적용 단추와 설정 단추는 없다

#### Scenario: `auto` 모드

- **WHEN** 모드가 `auto`인 상태를 연다
- **THEN** 추천 대신 시작한 옮기기와 그 Task id를 보이고 적용 단추가 없다

#### Scenario: 추천이 바뀌었다

- **WHEN** 운영자가 적용했는데 404 `recommendation_not_found`가 온다
- **THEN** 추천이 바뀌었다고 알리고 상태를 다시 읽는다

#### Scenario: 추천이 더는 맞지 않는다

- **WHEN** 운영자가 적용했는데 409 `recommendation_stale`이 온다
- **THEN** 서버가 준 까닭과 함께 추천이 지금 클러스터에 맞지 않는다고 알리고 상태를 다시 읽는다

#### Scenario: 쉬는 까닭

- **WHEN** 상태에 `paused`가 있다
- **THEN** `mode is off`, `policy is pack`, `fewer than two nodes have a recent load summary`는 화면 언어의 문장으로, 나머지는 서버 문구 그대로 보인다

#### Scenario: 리더에서 읽지 못한다

- **WHEN** 상태를 읽는 요청이 503 `placement_unavailable`이다
- **THEN** 클러스터 리더에서 배치 상태를 읽지 못했다고 알린다

#### Scenario: 설정 저장

- **WHEN** 관리자가 모드와 문턱만 고쳐 저장한다
- **THEN** 바뀐 두 값만 읽은 revision의 `If-Match`로 보낸다
- **AND** 문턱이 1~50의 정수가 아니면 보내지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 볼 수 없는 VM의 추천은 수로만 알린다 | `crates/orbivisor-api/src/placement_api.rs::get_placement` `crates/orbivisor-api/src/simulate_api.rs::hidden_vms` `crates/orbivisor-api/src/simulate_api.rs::recommendations` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/placement.rs` | `crates/orbivisor-api/tests/placement.rs::recommends_moving_a_vm_off_the_busy_node` `crates/orbivisor-api/tests/storage_balance.rs::a_recommended_move_is_applied_by_the_volume_api` | 시험 |
| 불균형은 CPU와 메모리 표준편차의 평균이다 | `crates/orbivisor-api/src/balance.rs::imbalance` `crates/orbivisor-api/src/balance.rs::target_node` `crates/orbivisor-api/src/balancer.rs::view` | `crates/orbivisor-api/src/balance.rs::imbalance_is_the_mean_of_the_cpu_and_memory_deviations` `crates/orbivisor-api/tests/placement.rs::recommends_moving_a_vm_off_the_busy_node` | 시험 |
| 회차는 리더에서만 5분마다 돈다 | `crates/orbivisor-api/src/balancer.rs::BalancerConfig` `crates/orbivisor-api/src/balancer.rs::tick` `crates/orbivisor-api/src/balancer.rs::FIRST_RUN` `crates/orbivisor-api/src/balancer.rs::run_once` `crates/orbivisor-api/src/restore_hold.rs::active` | — | 코드 |
| 쉬는 까닭이 있으면 계산하지 않고 까닭을 알린다 | `crates/orbivisor-api/src/balance.rs::paused` `crates/orbivisor-api/src/balancer.rs::run_once` | `crates/orbivisor-api/src/balance.rs::the_balancer_pauses_for_these_reasons` `crates/orbivisor-api/tests/placement.rs::pauses_while_a_node_is_in_maintenance` `crates/orbivisor-api/tests/placement.rs::pauses_while_a_node_does_not_support_placement` | 시험 |
| HA 되돌아가기를 10분까지 기다린다 | `crates/orbivisor-api/src/balance.rs::awaits_failback` `crates/orbivisor-api/src/balance.rs::FAILBACK_WAIT` | `crates/orbivisor-api/src/balance.rs::the_balancer_pauses_for_these_reasons` | 시험 |
| 기본 모드는 추천만 한다 | `crates/orbivisor-api/src/balancer.rs::run_once` `crates/orbivisor-api/src/balance.rs::MAX_RECOMMENDATIONS` `crates/orbivisor-api/src/placement_api.rs::list_recommendations` `crates/orbivisor-types/src/settings.rs::PlacementMode` | `crates/orbivisor-api/tests/placement.rs::recommends_moving_a_vm_off_the_busy_node` | 시험 |
| `auto`는 진행 중인 것과 합쳐 둘까지 스스로 옮긴다 | `crates/orbivisor-api/src/balancer.rs::start_moves` `crates/orbivisor-api/src/balancer.rs::settle` `crates/orbivisor-api/src/balance.rs::MAX_CONCURRENT` | `crates/orbivisor-api/tests/placement.rs::auto_starts_at_most_two_migrations_and_audits_them` `crates/orbivisor-api/src/balancer.rs::the_audited_imbalance_subtracts_only_started_moves` | 시험 |
| 균형 옮기기는 문턱을 넘으면 시작해 0.8배 아래에서 멈춘다 | `crates/orbivisor-api/src/balance.rs::plan` `crates/orbivisor-api/src/balance.rs::STOP_RATIO` | `crates/orbivisor-api/src/balance.rs::balancing_starts_over_the_threshold_and_goes_on_to_four_fifths_of_it` `crates/orbivisor-api/tests/placement.rs::balancing_goes_on_until_four_fifths_of_the_threshold` | 시험 |
| 한 노드만 뜨거우면 문턱 아래여도 던다 | `crates/orbivisor-api/src/balance.rs::hot_slot` `crates/orbivisor-api/src/balance.rs::HOT_RATIO` | `crates/orbivisor-api/src/balance.rs::one_hot_node_among_many_is_relieved` | 시험 |
| 불균형을 넉넉히 줄이는 옮기기만 고른다 | `crates/orbivisor-api/src/balance.rs::best_move` `crates/orbivisor-api/src/balance.rs::MIN_GAIN` `crates/orbivisor-api/src/balance.rs::MIN_GAIN_PER_GIB` `crates/orbivisor-api/src/balance.rs::SOURCE_NODES` `crates/orbivisor-api/src/balance.rs::TARGET_NODES` | `crates/orbivisor-api/src/balance.rs::a_small_vm_wins_over_a_big_one_whose_gain_per_gib_is_too_low` `crates/orbivisor-api/src/balance.rs::moves_below_the_minimum_gain_are_not_taken` `crates/orbivisor-api/src/balance.rs::a_move_between_nodes_closer_than_the_threshold_is_not_taken` | 시험 (실기 미확인) |
| `pack` 정책이면 균형 옮기기를 하지 않는다 | `crates/orbivisor-api/src/balance.rs::plan` `crates/orbivisor-api/src/balancer.rs::PACK_PAUSED` | `crates/orbivisor-api/tests/placement.rs::mode_off_and_the_pack_policy_move_nothing` | 시험 |
| 규칙을 어긴 채 도는 VM은 문턱과 상관없이 먼저 옮긴다 | `crates/orbivisor-api/src/balance.rs::fix_rules` `crates/orbivisor-api/src/placement.rs::hard_violations` `crates/orbivisor-api/src/placement.rs::reserve_penalties` | `crates/orbivisor-api/src/balance.rs::a_vm_on_a_node_its_hard_rules_forbid_moves_regardless_of_the_threshold` `crates/orbivisor-api/src/balance.rs::gpu_vms_stay_and_soft_gpu_reserves_are_fixed` `crates/orbivisor-api/src/balance.rs::nodes_not_alive_long_enough_take_no_moves` | 시험 |
| 옮기면 안 되는 VM은 건드리지 않는다 | `crates/orbivisor-api/src/balance.rs::movable` `crates/orbivisor-api/src/balance.rs::dedicated` `crates/orbivisor-api/src/balance.rs::partnered` `crates/orbivisor-api/src/scheduler.rs::cold_only` | `crates/orbivisor-api/src/balance.rs::vms_the_balancer_must_not_move` `crates/orbivisor-api/src/balance.rs::dedicated_vms_are_not_balanced` `crates/orbivisor-api/src/balance.rs::a_replicated_vm_moves_only_to_its_replica_nodes` `crates/orbivisor-api/tests/placement.rs::pinned_local_and_busy_vms_stay` | 시험 |
| 한 번 옮긴 VM은 1시간 동안 다시 옮기지 않는다 | `crates/orbivisor-api/src/balance.rs::movable` `crates/orbivisor-api/src/balance.rs::VM_COOLDOWN` | `crates/orbivisor-api/tests/placement.rs::a_moved_vm_is_not_moved_again_within_the_hour` `crates/orbivisor-api/src/balance.rs::vms_the_balancer_must_not_move` | 시험 |
| 받는 노드는 VM을 받을 자리와 조건이 맞아야 한다 | `crates/orbivisor-api/src/balance.rs::target_ok` `crates/orbivisor-api/src/scheduler.rs::replica_migration_fits_with` | `crates/orbivisor-api/src/balance.rs::targets_that_break_rules_fail_checks_or_lack_memory_are_not_taken` `crates/orbivisor-api/src/balance.rs::targets_that_cannot_run_the_running_hardware_are_not_taken` `crates/orbivisor-api/tests/placement.rs::does_not_move_to_a_node_failing_a_check_on_the_vm` | 시험 |
| 막 돌아온 노드와 막 옮긴 노드는 균형 옮기기에 쓰지 않는다 | `crates/orbivisor-api/src/balancer.rs::observe` `crates/orbivisor-api/src/balancer.rs::BalancerConfig` `crates/orbivisor-api/src/balance.rs::MIGRATION_SETTLE` | `crates/orbivisor-api/src/balance.rs::nodes_not_alive_long_enough_take_no_moves` `crates/orbivisor-api/src/balance.rs::nodes_of_a_just_finished_migration_take_no_balance_moves` `crates/orbivisor-api/tests/placement.rs::nodes_seen_alive_only_briefly_take_no_balance_moves` | 시험 |
| 옮겨 가는 VM은 갈 노드에 센다 | `crates/orbivisor-api/src/balance.rs::Model` | `crates/orbivisor-api/src/balance.rs::a_migration_in_flight_holds_memory_on_its_target` | 시험 |
| 추천 적용은 리더에서 마이그레이션 Task를 만든다 | `crates/orbivisor-api/src/placement_api.rs::apply_recommendation` `crates/orbivisor-api/src/placement_board.rs::set_task` `crates/orbivisor-api/src/vms.rs::start_migration` | `crates/orbivisor-api/tests/placement.rs::applying_a_recommendation_starts_the_migration` `crates/orbivisor-api/tests/two_nodes.rs::a_new_leader_recommends_again` | 시험 |
| 추천을 적용하려면 그 VM의 마이그레이션 권한이 있어야 한다 | `crates/orbivisor-api/src/placement_api.rs::apply_recommendation` | `crates/orbivisor-api/tests/placement.rs::applying_a_recommendation_starts_the_migration` | 시험 |
| 적용할 때 지금 상태로 조건을 다시 본다 | `crates/orbivisor-api/src/placement_api.rs::recheck` `crates/orbivisor-api/src/placement_api.rs::apply_recommendation` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/placement.rs::applying_checks_the_recommendation_again` `crates/orbivisor-api/tests/placement.rs::applying_on_the_leader_checks_why_the_balancer_would_pause` `crates/orbivisor-api/tests/placement.rs::applying_on_the_leader_waits_until_the_target_settles` `crates/orbivisor-api/tests/placement.rs::concurrent_applies_are_checked_one_at_a_time` `crates/orbivisor-api/tests/placement.rs::applying_a_recommendation_starts_the_migration` | 시험 |
| 설정은 준 값만 바꾸고 기본값은 적지 않는다 | `crates/orbivisor-api/src/settings.rs::PlacementPatch` `crates/orbivisor-types/src/settings.rs::PlacementSettings` `crates/orbivisor-types/src/settings.rs::MAX_PLACEMENT_THRESHOLD` | `crates/orbivisor-api/tests/settings.rs::placement_settings_merge_and_wait_for_the_feature` | 시험 |
| 모든 노드가 기능을 알릴 때만 설정과 고정을 받는다 | `crates/orbivisor-types/src/node.rs::PLACEMENT` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/vm.rs::VmPlacement` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` | `crates/orbivisor-api/tests/settings.rs::placement_settings_merge_and_wait_for_the_feature` `crates/orbivisor-api/tests/vms.rs::pinned_vms_are_stored_only_when_pinned_and_wait_for_all_nodes` `crates/orbivisor-api/tests/backup_receive.rs::a_pinned_vm_stays_pinned_only_when_every_node_knows_placement` | 시험 |
| 최적 배치 설정을 바꾸면 추천을 곧 비운다 | `crates/orbivisor-api/src/balancer.rs::tick` | `crates/orbivisor-api/tests/placement.rs::changing_the_settings_clears_the_recommendations` | 시험 |
| CLI는 같은 API로 추천을 보이고 적용한다 | `crates/orbivisorctl/src/cli.rs::placement` `crates/orbivisorctl/src/cli.rs::placement_set_body` `crates/orbivisorctl/src/cli.rs::find_recommendation` `crates/orbivisorctl/src/cli.rs::recommendation_row` | `crates/orbivisorctl/src/cli.rs::placement_set_body_sends_only_given_values` `crates/orbivisorctl/src/cli.rs::find_recommendation_by_prefix_or_suffix` `crates/orbivisorctl/src/cli.rs::recommendation_rows` | 시험 |
| 웹 화면은 추천을 권한이 있는 사람에게만 적용하게 한다 | `web/src/placement/PlacementPage.tsx::PlacementPage` `web/src/placement/balance.ts::placementPatch` `web/src/placement/balance.ts::thresholdError` `web/src/placement/balance.ts::pausedText` | `web/src/placement/PlacementPage.test.tsx` `web/src/placement/balance.test.ts` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §8.3과 계획 53이 부하 요약, 점수, 균형 조정기를 넣었다. 뒤 계획은
  코드의 계획 번호 주석으로 확인했다: 55(복제본이 있는 VM), 64(전용 CPU VM), 86(오버커밋 한도), 94(GPU VM, `reserve:` 아끼기), 106(기밀 VM),
  143(복구 보류), 147(호스트 예약). 계획 133은 인프라 지도에 이 상태를 보인다.
  한도가 없으면 최적 배치가 hugepages 풀을 빼지 않고 남은 메모리를 세어, 고른 대상을 마이그레이션이 409로 거절할 수 있는 것은 오버커밋 설계
  `docs/superpowers/specs/2026-12-03-overcommit-design.md` §1이 알고 남긴 한계다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md#최적-배치` — 상태와 추천은 "로그인한 누구나" 읽는다(핸들러의 API 설명도 같다) — 루트의 `cluster.read`가 있어야 하고 없으면 403이다.
  - 같은 절 — 노드 로컬 풀에 디스크가 있는 VM은 옮기지 않는다 — 복제 대상이 있으면 쓸 수 있는 복제본이 있는 노드로 균형 옮기기를 한다.
  - 같은 절 — 규칙 바로잡기는 "soft 위반은 바로잡지 않는다" — 노드 그룹의 soft 아끼기(`reserve:<그룹>`)는 바로잡는다.
  - 같은 절의 옮기지 않는 VM 목록에 전용 CPU VM, GPU VM, 기밀 VM, 템플릿, 다른 클러스터로 옮기는 VM, 핫플러그 Task와 끝나지 않은 하드웨어 변경이 없다.
  - 같은 절의 쉬는 때에 복구 보류가 없다.
  - 같은 절의 "한계" — 리더가 바뀌면 "1분 반쯤" 균형 옮기기를 받는 노드가 없다 — 첫 회차(60초 뒤)는 받는 노드가 갖춰야 할 90초보다 이르고 다음 회차는
    5분 뒤라, 기본값에서 균형 추천은 리더가 바뀐 뒤 약 6분에 처음 나올 수 있다. 규칙 바로잡기는 첫 회차부터 한다.
  - 같은 절의 추천 적용 — 받는 노드 조건(살아 있음을 본 시간 포함)을 다시 보고 맞지 않으면 `recommendation_stale`이다(핸들러의 API 설명도 같다) — 규칙
    추천은 받는 노드가 살아 있는지와 HA 검사만 다시 보고, 메모리와 규칙은 마이그레이션이 제 코드로 거절한다.
  - 설계 §8.3 — 로컬 디스크 VM은 옮기지 않고 문턱은 0.15로 적는다 — 복제본이 있으면 옮기고, 설정 `threshold`는 정수 백분율이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 볼 수 없는 VM의 추천은 수로만 알린다: "추천 목록을 읽을 권한이 없다".
  - 불균형은 CPU와 메모리 표준편차의 평균이다: "대상이 아닌 노드"는 요약이 없는 노드만
    `nodes_without_a_summary_are_neither_sources_nor_targets`가 단언한다.
  - 쉬는 까닭이 있으면 계산하지 않고 까닭을 알린다: 까닭의 차례 전체와 종료 표시가 있는 노드. 시험은 까닭을 하나씩 단언한다.
  - 기본 모드는 추천만 한다: 추천이 5개까지인 것, 리더가 아닌 노드가 읽는 추천 목록.
  - `auto`는 진행 중인 것과 합쳐 둘까지 스스로 옮긴다: 거절된 옮기기를 다음 회차에 다시 보는 것.
  - 불균형을 넉넉히 줄이는 옮기기만 고른다: 원본 5대와 대상 10대.
  - 규칙을 어긴 채 도는 VM은 문턱과 상관없이 먼저 옮긴다: "HA 그룹 밖의 노드", "그 밖의 soft 규칙", "받을 수 없는 노드", 합친 상한.
  - 옮기면 안 되는 VM은 건드리지 않는다: 다른 클러스터로 옮기는 VM, HA의 옮겨 달라는 요청.
  - 막 돌아온 노드와 막 옮긴 노드는 균형 옮기기에 쓰지 않는다: 90초라는 값. 시험은 0초와 3600초를 쓴다.
  - 추천 적용은 리더에서 마이그레이션 Task를 만든다: 문구에 적힌 리더의 이름, 감사 설명.
  - 추천을 적용하려면 그 VM의 마이그레이션 권한이 있어야 한다: 다른 VM에만 `vm.migrate`가 있는 사용자. 시험은 뷰어의 403만 본다.
  - 적용할 때 지금 상태로 조건을 다시 본다: 남은 메모리와 오버커밋 한도, `not running` 문구, 규칙 추천의 두 시나리오.
  - CLI는 같은 API로 추천을 보이고 적용한다: 출력 문장 둘.
  - 웹 화면은 추천을 권한이 있는 사람에게만 적용하게 한다: 15초마다 다시 읽는 것.
  - 근거가 `코드`인 "회차는 리더에서만 5분마다 돈다" 가운데 "리더가 바뀐다"는 `crates/orbivisor-api/tests/two_nodes.rs::a_new_leader_recommends_again`이
    단언한다. 5분·60초·10초와 복구 보류는 단언하는 시험이 없다.
- **다루지 않는 것**:
  - 노드의 부하 요약과 30초 신선도, 노드 사용률의 셈, 규칙 바로잡기가 노드를 고르는 배치 점수(`balance`·`pack`) — `placement-scoring`
  - `GET /placement`를 리더가 만들어 답하는 것과 읽는 권한, 그 답의 노드 부하 칸(`nodes`), CLI `placement status` — `placement-scoring`
  - 노드를 거르는 조건, hard·soft 규칙의 뜻, 후보를 견주는 차례(우선순위 → 벌점 → 점수 → 메모리)와 부하를 아는 후보가 없을 때 점수를 0으로 두는 것 —
    `placement-rules`
  - 인프라 지도의 추천 화살표와 적용 단추 — `web-shell`
  - 할당 가능 vCPU·메모리의 셈과 한도를 넘는 옮기기를 계획에서 빼는 것 — `overcommit`, 호스트 예약 — `host-reserve`
  - 유지보수와 비우기 — `node-maintenance`, 노드 대기와 깨우기 — `node-standby`, 한가한 노드 끄기 — `dpm`
  - HA 검사 — `ha-checks`, 되돌아가기 — `ha-groups`, 복구 — `ha-recovery`
  - 마이그레이션의 검사·실행과 `vm.migrate` 권한 — `live-migration`, 취소의 요청과 권한 — `volume-move`, 취소의 처리 — `migration-admission`·`local-disk-migration`,
    동시 이동의 입장 제어 — `migration-admission`
  - 복제본의 준비 — `local-replication`, 전용 CPU와 고정 — `numa-pinning`, 노드 그룹 — `node-groups`
  - 복구 보류 — `cluster-restore`, 감사 로그의 조회 — `audit-log`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 대기 노드가 하나라도 있으면 최적 배치가 내내 쉰다. 지금 동작 — 전원 관리가 재운 노드는 `active`로 돌아올 때까지 유지보수 표시를 그대로
    가진다(대기, 깨우는 중, 깨우기 실패). 최적 배치는 유지보수 중인 노드가 있으면 쉬므로 그동안 균형 옮기기도 규칙 바로잡기도 하지 않고, 추천 적용도 409
    `recommendation_stale`이다. 의심하는 까닭 — 유지보수에서 쉬는 것은 비우기와 겹치지 않게 하려는 것이고(설계 §8.3), 대기 노드는 비우기를 이미
    마쳤다. 에너지 설계와 안내서에 이 영향이 없다. 앵커 — `crates/orbivisor-api/src/balance.rs::paused`,
    `crates/orbivisor-api/src/node_power.rs::begin_standby`, `crates/orbivisor-types/src/dpm.rs::advance`.
  - 결함 의심: `auto`에서 늘 거절되는 VM이 회차의 자리를 계속 차지한다. 지금 동작 — 거절된 VM은 로그만 한 번 남기고 다음 회차에 똑같이 다시 고른다.
    회차마다 고르는 수는 2개까지라, 거절되는 VM이 둘이면 다른 옮기기가 시작되지 않는다. 의심하는 까닭 — HA 되돌아가기는 거절된 VM을 한동안 뒤로
    미룬다. 앵커 — `crates/orbivisor-api/src/balancer.rs::settle`, `crates/orbivisor-api/src/ha.rs::fail_back`.
  - 결함 의심: 마이그레이션이 거절할 VM을 다 거르지 않는다. 지금 동작 — `movable`은 라이브 복원 중인 VM(409 `vm_restoring`), 디스크를 평탄화하는 VM과
    게스트 도구 CD로 설치 중인 VM(409 `vm_busy`)을 보지 않아 추천하지만, 적용과 `auto`는 거절된다. 의심하는 까닭 — `balance.rs`의 머리 주석은
    마이그레이션이 거절할 것을 미리 거른다고 하고, HA 되돌아가기는 라이브 복원 중인 VM을 거른다. 앵커 —
    `crates/orbivisor-api/src/balance.rs::movable`, `crates/orbivisor-api/src/snapshots.rs::check_not_restoring`,
    `crates/orbivisor-api/src/vms.rs::check_no_resize_task`, `crates/orbivisor-api/src/vms.rs::check_migration`.
  - 결함 의심: 규칙 바로잡기는 도는 VM의 조건이 아니라 새로 켜는 조건으로 노드를 고른다. 지금 동작 — `candidates_with`는 `vm_fits`를 쓰므로 복제본이
    있는 노드 로컬 디스크 VM은 맞는 노드를 찾지 못해 바로잡히지 않고, 필요한 메모리도 도는 메모리가 아니라 `memory_mib`로 견준다(한도가 없을 때).
    의심하는 까닭 — 같은 파일의 균형 옮기기와 HA 되돌아가기는 `replica_migration_fits`를 쓴다. 앵커 — `crates/orbivisor-api/src/balance.rs::fix_rules`,
    `crates/orbivisor-api/src/balance.rs::target_ok`.
  - 결함 의심: 규칙 추천을 적용할 때 VM이 아직 규칙을 어기는지 보지 않는다. 지금 동작 — 추천이 나온 뒤 규칙을 지우거나 레이블을 바꿔 위반이 풀려도, 다음
    회차 전에 적용하면 VM을 옮긴다. 의심하는 까닭 — API 설명은 추천을 지금 상태로 다시 본다고 한다. 앵커 —
    `crates/orbivisor-api/src/placement_api.rs::recheck`.
  - 결함 의심: `paused`가 볼 수 없는 VM의 이름을 보인다. 지금 동작 — `waiting for HA failback of VM "<이름>"`이 요청자가 그 VM을 볼 수 있는지와 상관없이
    나간다. 의심하는 까닭 — 같은 답의 추천과 HA 대비는 볼 수 없는 VM을 이름 없이 수로만 알린다. 앵커 —
    `crates/orbivisor-api/src/balance.rs::paused`, `crates/orbivisor-api/src/simulate_api.rs::placement`.
  - 되돌아가기를 기다리는 조건이 HA의 조건과 다 같지는 않다. `awaits_failback`은 GPU VM·기밀 VM의 이동 정책과 라이브 복원을 보지 않아 HA가 되돌리지
    않을 VM을 10분까지 기다릴 수 있다. 앞서 거절·실패한 되돌아가기를 모르는 것은 계획 53이 알고 남긴 것이다. 앵커 —
    `crates/orbivisor-api/src/balance.rs::awaits_failback`, `crates/orbivisor-api/src/ha.rs::fail_back`.
  - 불균형의 메모리 사용률은 요약에 없는 VM의 할당을 실제 사용에 더하지 않아 `mem_use_pct`와 다를 수 있다. `balance.rs`의 머리 주석은 같은 셈이라고
    한다. 다음 요약이 오면 풀린다. 앵커 — `crates/orbivisor-api/src/balance.rs::Slot`, `crates/orbivisor-api/src/score.rs::node_use`.
  - 복구 보류 중에는 회차가 돌지 않지만 `paused`에 까닭을 적지 않아 상태만으로는 왜 멈췄는지 알 수 없다.
  - 효과와 비용의 하한, 원본 5대와 대상 10대는 실제 다중 노드 부하로 확인하지 않았다(계획 53이 밝힘).
