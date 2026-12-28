# migration-admission

> 기준 main `6f633c4b` (2026-12-24) · 도메인 mobility · 계보 계획 118, 121 · 안내서 `docs/guide/vms.md#이동-입장-제어`

## Purpose

입장 제어는 클러스터 안의 라이브 마이그레이션이 한꺼번에 몰려 서로 대역폭을 빼앗지 않게, 노드마다의 보내기·받기 칸과 클러스터 전체의 동시 수
안에서 이동을 차례로 시작한다. 이동은 거절되지 않고 줄에서 기다리며, 시작하면 잡은 칸만큼의 대역폭을 몫으로 받는다. 운영자는 도는·기다리는
이동과 노드마다의 이동망을 API·CLI·웹으로 보고, 동시 수와 대역폭 비율과 이동망을 클러스터 설정 `migration`으로 바꾼다.

## Requirements

### Requirement: 클러스터 안의 라이브 마이그레이션만 줄에 선다

원본 노드는 누가 만들었는지와 상관없이 모든 Task `vm-migrate`를 같은 줄에 세우고, 다른 종류의 Task는 세지도 세우지도 않아야 한다(SHALL).

#### Scenario: 사람과 비우기가 함께 옮긴다

- **GIVEN** 관리자가 `POST /vms/{key}/migrate`로 만든 `vm-migrate`와 노드 비우기가 만든 `vm-migrate`가 같은 원본 노드에 있다
- **WHEN** 두 Task가 실행된다
- **THEN** 둘은 한 줄에서 같은 순서 규칙으로 차례를 정하고 같은 보내기 칸을 나눠 쓴다

#### Scenario: 줄에 서지 않는 옮기기

- **GIVEN** `vm-move-cold`, `vm-fleet-migrate`, `vm-fleet-move`, `volume-move` Task가 돈다
- **WHEN** 새 `vm-migrate`의 자리를 셈한다
- **THEN** 그 Task들은 보내기·받기 칸과 클러스터 동시 수에 들지 않고, `GET /migrations`에도 나오지 않는다

#### Scenario: 실행을 시작하지 않은 Task

- **GIVEN** 같은 VM의 앞선 작업을 기다리느라 `pending`인 `vm-migrate`가 있다
- **WHEN** 자리를 셈한다
- **THEN** 그 Task는 칸을 잡지 않고 줄에도 없다

### Requirement: 줄에 서기 전에 메모리가 더러워지는 속도를 잰다

원본 노드는 이동을 줄에 세우기 전에 그 VM의 메모리가 더러워지는 속도를 QEMU로 1초 동안 한 번 재어 Task 진행의 `dirty_bps`(바이트/초)에 적고,
재지 못하면 0으로 보아야 한다(SHALL).

#### Scenario: 재는 동안

- **WHEN** `vm-migrate`가 실행을 시작했다
- **THEN** 진행의 `stage`는 `measuring`, `waiting`은 `measuring`이고 `dirty_bps`는 없다

#### Scenario: 다 쟀다

- **WHEN** QEMU가 100 MiB/초라고 답한다
- **THEN** `stage`는 `queued`, `dirty_bps`는 104857600이다

#### Scenario: 재지 못했다

- **WHEN** QMP `calc-dirty-rate`가 오류를 돌려준다
- **THEN** `dirty_bps`는 0이고, Task는 실패하지 않고 줄에 선다

#### Scenario: 오래 기다린다

- **GIVEN** `dirty_bps`가 104857600인 이동이 줄에서 한 시간 기다린다
- **WHEN** 그 사이 VM이 메모리를 더 빨리 바꾼다
- **THEN** 다시 재지 않아 `dirty_bps`는 104857600 그대로이고, 시작할 때의 칸도 그 값으로 정한다

### Requirement: 칸 하나의 몫은 이동망 속도와 비율과 칸 수로 정한다

입장 제어는 칸 하나의 몫을 그 노드의 이동망 링크 속도 × 사용 비율 ÷ 칸 수(원본은 보내기 칸 수, 대상은 받기 칸 수)로 셈해야 한다(SHALL).

#### Scenario: 10 Gb/s 링크의 기본 설정

- **GIVEN** 링크가 10 Gb/s이고 비율 80%, 보내기 칸이 2다
- **WHEN** 칸 하나의 몫을 셈한다
- **THEN** 초당 500,000,000바이트다

#### Scenario: 대상 링크가 느리다

- **GIVEN** 원본은 10 Gb/s, 대상은 1 Gb/s이고 설정은 기본값이다
- **WHEN** 메모리가 거의 바뀌지 않는 VM을 옮긴다
- **THEN** 이동의 몫은 느린 쪽의 칸 하나인 초당 50,000,000바이트다

### Requirement: 이동은 더러워지는 속도의 1.5배를 채우는 칸을 잡는다

입장 제어는 이동마다 몫이 `dirty_bps`의 1.5배 이상이 되는 가장 적은 수의 원본 보내기 칸과 대상 받기 칸을(적어도 하나씩) 잡아야 한다(SHALL).

#### Scenario: 칸 하나로 된다

- **GIVEN** 두 링크가 10 Gb/s이고 설정은 기본값이라 칸 하나가 초당 500 MB다
- **WHEN** 초당 100 MB가 바뀌는 VM의 칸을 셈한다
- **THEN** `send` 1, `receive` 1, `share_bps` 500000000이다

#### Scenario: 칸 둘이 든다

- **GIVEN** 같은 링크다
- **WHEN** 초당 400 MB가 바뀌는 VM의 칸을 셈한다
- **THEN** 초당 600 MB가 필요하므로 `send` 2, `receive` 2, `share_bps` 1000000000이고 `alone`은 거짓이다

### Requirement: 칸을 다 써도 몫이 모자란 VM은 모든 칸을 잡고 시작한다

입장 제어는 칸을 모두 잡아도 몫이 `dirty_bps`의 1.5배에 못 미치는 이동을 거절하지 않고, 원본의 보내기 칸과 대상의 받기 칸을 모두 잡는
이동(`alone` 참)으로 다뤄야 한다(SHALL).

#### Scenario: 링크보다 빨리 바뀌는 VM

- **GIVEN** 두 링크가 10 Gb/s이고 설정은 기본값이다
- **WHEN** 초당 700 MB가 바뀌는 VM의 칸을 셈한다
- **THEN** `send` 2, `receive` 2, `share_bps` 1000000000, `alone` 참이다

#### Scenario: 두 노드의 칸이 비었다

- **GIVEN** 원본의 보내기 칸과 대상의 받기 칸이 모두 비어 있다
- **WHEN** 그 이동의 차례가 온다
- **THEN** 시작하고, 끝날 때까지 그 원본에서 나가거나 그 대상으로 들어가는 다른 이동은 시작하지 않는다

### Requirement: 세 한도가 모두 남아야 시작한다

입장 제어는 이동이 잡을 칸이 원본의 보내기 칸과 대상의 받기 칸에 남아 있고 도는 이동 수가 클러스터 동시 수보다 적을 때만 이동을 시작해야 한다(SHALL).

#### Scenario: 원본의 보내기 칸이 찼다

- **GIVEN** 설정이 기본값(보내기 2)이고 한 원본에서 칸 하나씩 쓰는 이동 셋이 기다린다
- **WHEN** 자리를 셈한다
- **THEN** 줄의 앞 둘이 시작하고 셋째는 `source_busy`로 기다린다

#### Scenario: 대상의 받기 칸이 찼다

- **GIVEN** 서로 다른 두 원본에서 `node3`으로 가는 이동 둘이 돈다
- **WHEN** 또 다른 이동이 `node3`으로 가려 한다
- **THEN** `target_busy`로 기다리고, 다른 대상으로 가는 이동은 시작한다

#### Scenario: 클러스터 동시 수가 찼다

- **GIVEN** `migration.cluster`가 1이고 이동 하나가 시작했다
- **WHEN** 다른 노드 사이의 이동을 셈한다
- **THEN** `cluster_busy`로 기다린다

### Requirement: 줄은 HA 우선순위, 메모리, Task 순이다

입장 제어는 기다리는 이동을 HA 우선순위가 높은 VM, 메모리가 작은 VM, 먼저 만든 Task 순으로 세우고 앞에서부터 자리를 주어야 한다(SHALL).

#### Scenario: 우선순위와 메모리

- **GIVEN** 우선순위 80인 2 GiB·8 GiB VM과 우선순위가 더 낮은 1 GiB VM이 기다린다
- **WHEN** 줄을 세운다
- **THEN** 80인 2 GiB, 80인 8 GiB, 1 GiB VM 순이다

#### Scenario: HA 설정이 없는 VM

- **GIVEN** HA 설정이 없는 VM과 `ha.priority`가 40인 HA VM이 기다린다
- **WHEN** 줄을 세운다
- **THEN** HA 설정이 없는 VM은 50으로 보므로 앞에 선다

#### Scenario: 뒤의 이동이 먼저 시작한다

- **GIVEN** 줄의 첫 이동은 칸 하나를 쓰고 대상의 받기 칸이 차서 기다린다
- **WHEN** 둘째 이동은 다른 노드로 가고 자리가 있다
- **THEN** 둘째가 먼저 시작한다

### Requirement: 기다리는 큰 이동의 두 노드에는 뒤의 이동을 들이지 않는다

입장 제어는 칸을 둘 이상 잡거나 혼자 가야 하는 이동이 클러스터 동시 수가 아닌 까닭으로 기다리면, 줄에서 그 뒤에 있고 그 원본이나 대상을 쓰는
이동을 `reserved`로 기다리게 해야 한다(SHALL).

#### Scenario: 큰 이동 뒤의 작은 이동

- **GIVEN** 링크가 1 Gb/s이고, `node1`에서 이동 하나가 돌며, `node1`에서 `node2`로 갈 줄의 첫 VM은 초당 200 MB가 바뀐다
- **WHEN** `node1`에서 `node3`으로 갈 작은 이동과 `node4`에서 `node5`로 갈 이동을 셈한다
- **THEN** 첫 VM은 `source_busy`, `node1`의 작은 이동은 칸이 하나 비어 있어도 `reserved`다
- **AND** `node4`에서 `node5`로 가는 이동은 시작한다

### Requirement: 기다리는 까닭을 Task 진행에 적는다

원본 노드는 기다리는 이동의 까닭을 `measuring`, `reserved`, `source_busy`, `target_busy`, `cluster_busy` 가운데 먼저 걸린 하나로 Task 진행의
`waiting`에 적고, 까닭이 바뀔 때마다 고쳐야 한다(SHALL).

#### Scenario: 두 까닭이 함께 있다

- **GIVEN** 원본의 보내기 칸과 대상의 받기 칸이 모두 찼다
- **WHEN** 까닭을 정한다
- **THEN** `waiting`은 `source_busy`다

#### Scenario: 아직 재지 않은 이동

- **GIVEN** `dirty_bps`가 아직 없는 이동이 우선순위 100이다
- **WHEN** 자리가 비어 있다
- **THEN** 시작하지 않고 까닭은 `measuring`이며, 뒤의 이동을 막지도 않는다

### Requirement: 자리가 날 때까지 시간 제한 없이 기다린다

원본 노드는 자리가 없는 이동을 실패시키지 않고, 시간 제한 없이 1초마다 지금의 클러스터 상태와 설정으로 다시 셈해야 한다(SHALL).

#### Scenario: 칸이 찬 때의 요청

- **GIVEN** 설정이 기본값이고 한 원본에서 칸 하나씩 쓰는 이동 둘이 돈다
- **WHEN** 그 노드의 다른 VM에 `POST /vms/{key}/migrate`를 부른다
- **THEN** 거절하지 않고 202와 Task를 주며, 속도를 잰 뒤 그 Task 진행의 `waiting`이 `source_busy`다

#### Scenario: 기다린 시간은 제한 시간에 들지 않는다

- **GIVEN** `[migration] timeout`이 기본 30분이고 이동이 줄에서 40분 기다렸다
- **WHEN** 자리를 얻는다
- **THEN** 시간 초과로 실패하지 않고 시작하며, 30분은 메모리를 보내기 시작할 때부터 잰다

#### Scenario: 기다리는 동안 설정을 바꾼다

- **GIVEN** 한 원본에서 칸 하나씩 쓰는 이동 둘이 돌아, 메모리가 거의 바뀌지 않는 셋째 이동이 `source_busy`로 기다린다
- **AND** 셋째의 대상에는 받기 칸이, 클러스터에는 동시 수가 남아 있다
- **WHEN** 관리자가 `migration.send`를 2에서 4로 올린다
- **THEN** 이동을 다시 요청하지 않아도 다음 셈에서 시작한다

#### Scenario: 도는 이동이 있는데 한도를 낮춘다

- **GIVEN** 한 원본에서 칸 하나씩 쓰는 이동 둘이 돈다
- **WHEN** `migration.send`를 1로 낮춘다
- **THEN** 도는 둘은 `slots`가 바뀌지 않은 채 끝까지 가고, 새 이동은 둘이 다 끝나야 시작한다

### Requirement: 줄에서 취소한 이동은 시작하지 않는다

원본 노드는 줄에서 기다리는 이동에 취소 요청이 붙으면 다음 셈에서 VM을 건드리지 않고 Task를 `task_cancelled`로 실패시켜야 한다(SHALL).

#### Scenario: 줄에서 취소한다

- **GIVEN** `stage`가 `queued`인 `vm-migrate`가 자리가 없어 기다린다
- **WHEN** `POST /tasks/{key}/cancel`이 202로 받아들여진다
- **THEN** Task는 `failed`, `failure.code`는 `task_cancelled`다
- **AND** VM은 원본에서 계속 `running`이고 대상에는 받을 준비를 요청하지 않았다

### Requirement: 도는 이동은 끝날 때까지 칸을 잡는다

입장 제어는 시작한 이동이 잡은 칸을 Task 진행의 `slots`에 적어 Task가 끝날 때까지 세고, `slots`가 없는 도는 이동은 양쪽 칸 하나씩으로 세야
한다(SHALL).

#### Scenario: 자리를 얻었다

- **GIVEN** `stage`가 `queued`이고 `waiting`이 `source_busy`인 이동이 있다
- **WHEN** 칸이 비어 시작한다
- **THEN** 진행의 `stage`는 `migrating`이 되고 `waiting`은 없어지며, 잡은 칸 `slots`와 `eta_secs`가 함께 적힌다

#### Scenario: 칸 둘을 쓰는 이동이 돈다

- **GIVEN** `slots.send`가 2인 이동이 `node1`에서 돌고 `migration.send`는 2다
- **WHEN** `node1`에서 나갈 다른 이동을 셈한다
- **THEN** `source_busy`로 기다린다

#### Scenario: 칸을 적지 않는 옛 판의 이동

- **GIVEN** `slots`를 모르는 옛 판 노드 둘이 저마다 `node3`으로 이동 하나를 보내고 있다
- **WHEN** `node3`으로 갈 이동을 셈한다
- **THEN** 받기 칸 둘이 찬 것으로 보아 `target_busy`다

#### Scenario: 이동이 끝났다

- **WHEN** 도는 `vm-migrate`가 `succeeded`나 `failed`가 된다
- **THEN** 다음 셈부터 그 칸은 비어 있다

### Requirement: 몫이 메모리 전송의 대역폭 상한이다

원본 노드는 메모리를 보낼 때 잡은 몫 `share_bps`와 자기 설정 `[migration] bandwidth_mib`(0이면 없음) 가운데 작은 값을 대역폭 상한으로 걸어야 한다(SHALL).

#### Scenario: 노드에 상한이 없다

- **GIVEN** `bandwidth_mib`이 0이고 `share_bps`가 500000000이다
- **WHEN** 메모리를 보낸다
- **THEN** 상한은 초당 500,000,000바이트다

#### Scenario: 노드의 상한이 더 작다

- **GIVEN** `bandwidth_mib`이 100이고 `share_bps`가 500000000이다
- **WHEN** 메모리를 보낸다
- **THEN** 상한은 초당 104,857,600바이트다

### Requirement: 시작할 때 걸릴 시간을 어림한다

원본 노드는 이동을 시작할 때 메모리 ÷ (몫 − 더러워지는 속도) + 2초를, 몫이 더러워지는 속도 이하이면 (메모리 ÷ 몫) × 2 + 2초를 Task
진행의 `eta_secs`에 적되, 나눗셈은 초 단위로 올려야 한다(SHALL).

#### Scenario: 몫이 넉넉하다

- **GIVEN** 메모리가 4 GiB, 몫이 초당 500 MB, 더러워지는 속도가 초당 100 MB다
- **WHEN** 이동을 시작한다
- **THEN** `eta_secs`는 13이다

#### Scenario: 몫이 모자라다

- **GIVEN** 메모리가 1 GB, 몫이 초당 100 MB, 더러워지는 속도가 초당 200 MB다
- **WHEN** 걸릴 시간을 셈한다
- **THEN** 22초다

### Requirement: 메모리를 보내는 동안 속도와 남은 시간을 알린다

원본 노드는 메모리를 보내는 동안 5초마다 QEMU가 알린 보낸 양과 전체 양과 속도, 남은 양 ÷ 속도로 셈한 남은 시간을 Task 진행의 `done_bytes`,
`total_bytes`, `rate_bps`, `eta_secs`에 적어야 한다(SHALL).

#### Scenario: 보내는 중

- **GIVEN** QEMU가 남은 양 300 MB, 속도 초당 100 MB로 알린다
- **WHEN** 5초가 지나 진행을 적는다
- **THEN** `stage`는 `migrating-memory`, `rate_bps`는 100000000, `eta_secs`는 3이다

#### Scenario: 속도가 0이다

- **WHEN** QEMU가 속도를 0으로 알린다
- **THEN** `eta_secs`는 없다

### Requirement: 이동망 링크 속도는 설정, 인터페이스, 어림 순으로 정한다

입장 제어는 노드의 이동망 링크 속도를 `migration.link_mbps`, 없으면 그 노드의 이동 주소를 가진 인터페이스가 알린 속도, 그것도 모르면 1000 Mb/s로
정하고, 마지막 경우를 어림(`assumed` 참)으로 알려야 한다(SHALL).

#### Scenario: 속도를 모른다

- **GIVEN** `link_mbps`가 없고 노드가 인터페이스 속도를 알리지 않았다
- **WHEN** `GET /migrations`를 부른다
- **THEN** 그 노드의 `link_mbps`는 1000, `assumed`는 참이다

#### Scenario: 설정에 적었다

- **WHEN** `migration.link_mbps`를 10000으로 둔다
- **THEN** 모든 노드의 `link_mbps`는 10000, `assumed`는 거짓이다

#### Scenario: 인터페이스가 알린다

- **GIVEN** `link_mbps`가 없고 이동 주소 `10.0.1.2`를 가진 인터페이스의 `speed_mbps`가 25000이다
- **WHEN** 링크 속도를 정한다
- **THEN** 25000이고 `assumed`는 거짓이다

### Requirement: 이동망을 정하면 그 안의 클러스터 링크로 보낸다

원본 노드는 `migration.network`가 있으면 대상 노드의 클러스터 링크 가운데 그 CIDR 안의 첫 주소로 디스크와 메모리를 보내고, 없거나 그 안의 링크가
없으면 대상과 지금 쓰는 클러스터 링크로 보내야 한다(SHALL).

#### Scenario: 전용 이동망

- **GIVEN** 대상의 클러스터 링크가 `10.0.0.2`와 `10.0.1.2`이고 `network`는 `10.0.1.0/24`다
- **WHEN** 이동을 시작한다
- **THEN** `10.0.1.2`로 보낸다

#### Scenario: 대상에 그 망의 링크가 없다

- **GIVEN** 대상의 클러스터 링크가 `10.0.0.2`뿐이고 `network`는 `10.0.1.0/24`다
- **WHEN** 이동을 시작한다
- **THEN** 이동은 실패하지 않고 `10.0.0.2`로 보낸다

#### Scenario: 이동망 설정이 없고 대상의 첫 링크가 끊겼다

- **GIVEN** 대상 노드에 클러스터 링크가 둘이고 `migration.network`가 없다
- **WHEN** 받을 준비 요청이 둘째 링크로 닿았다
- **THEN** 원본은 디스크와 메모리를 둘째 링크의 주소로 보낸다

### Requirement: 정하지 않은 한도는 기본값이다

입장 제어는 `migration`에 없는 칸을 보내기 2, 받기 2, 비율 80%, 클러스터 동시 수는 위트니스가 아닌 노드 수(적어도 1)로 보아야 한다(SHALL).

#### Scenario: 설정이 없는 3노드 클러스터

- **WHEN** 노드 셋과 위트니스 하나인 클러스터에서 한도를 셈한다
- **THEN** `limits`는 `send` 2, `receive` 2, `cluster` 3, `pct` 80이다

#### Scenario: 일부만 정했다

- **GIVEN** 노드가 셋이고 `migration`은 `{"send": 4, "cluster": 1, "bandwidth_pct": 50}`이다
- **WHEN** 한도를 셈한다
- **THEN** `send` 4, `receive` 2, `cluster` 1, `pct` 50이다

### Requirement: 범위를 벗어난 설정은 받지 않는다

API는 `PATCH /settings`의 `migration`에서 `send`·`receive`가 1~16, `cluster`가 1~256, `bandwidth_pct`가 10~100, `link_mbps`가 100~400000을
벗어나거나 `network`가 IPv4·IPv6 CIDR이 아니거나 모르는 칸이 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 틀린 값

- **WHEN** `{"migration": {"send": 0}}`, `{"migration": {"bandwidth_pct": 5}}`, `{"migration": {"network": "10.0.0.0"}}`을 하나씩 보낸다
- **THEN** 모두 400 `invalid_request`이고 설정은 그대로다

#### Scenario: 모르는 칸

- **WHEN** `{"migration": {"unknown": 1}}`을 보낸다
- **THEN** 400 `invalid_request`다

### Requirement: 설정은 통째로 바꾸고 빈 설정이면 지운다

API는 `PATCH /settings`의 `migration`을 지금 값에 합치지 않고 통째로 바꾸고, 칸이 하나도 없으면 클러스터 설정에서 `migration`을 지워야 한다(SHALL).

#### Scenario: 한 칸만 보낸다

- **GIVEN** `migration`이 `{"send": 3, "receive": 1}`이다
- **WHEN** `{"migration": {"send": 4}}`를 보낸다
- **THEN** 200이고 `receive`는 기본값 2로 돌아간다

#### Scenario: 기본으로 되돌린다

- **WHEN** `{"migration": {}}`을 보낸다
- **THEN** 200이고 답의 `spec`에 `migration`이 없다

#### Scenario: 감사 기록

- **WHEN** `{"network": "10.0.1.0/24", "link_mbps": 10000, "send": 3, "receive": 1, "bandwidth_pct": 50}`으로 바꾼다
- **THEN** 감사 로그의 설명에 `settings migration send=3 receive=1 bandwidth=50% network=10.0.1.0/24 link=10000Mbps`가 있다

### Requirement: 옛 노드가 남아 있으면 설정을 바꾸지 않는다

API는 기능 `cluster-upgrade`를 알리지 않은 노드가 하나라도 있으면 `migration`을 담은 `PATCH /settings`를 값의 범위와 CIDR을 보기 전에 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `cluster-upgrade`를 모르는 노드가 있다
- **WHEN** `{"migration": {"send": 3}}`을 보낸다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 값도 틀렸다

- **GIVEN** `cluster-upgrade`를 모르는 노드가 있다
- **WHEN** 범위를 벗어난 `{"migration": {"send": 0}}`을 보낸다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 본문을 풀 때 걸리는 `{"migration": {"unknown": 1}}`은 이때도 400 `invalid_request`다

### Requirement: 이동 보기는 클러스터 읽기 권한으로 연다

API는 `GET /migrations`를 루트에 `cluster.read`가 있는 요청에만 답하고, 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 읽기 전용 사용자

- **GIVEN** 전역 역할이 `viewer`인 사용자다
- **WHEN** `GET /migrations`를 부른다
- **THEN** 200이다

#### Scenario: 폴더 권한만 있는 사용자

- **GIVEN** 전역 역할이 없고 폴더 하나에만 `operator`를 받은 사용자다
- **WHEN** `GET /migrations`를 부른다
- **THEN** 자기 VM이 옮겨지고 있어도 403 `forbidden`이다

### Requirement: 이동 보기는 도는 이동과 줄을 차례대로 알린다

`GET /migrations`는 `running`인 `vm-migrate`마다 Task, VM, 원본, 대상, 메모리와 진행을 `migrations`에 담되, 도는 이동(`state`가 `running`)을 Task가
실행을 시작한 시각(`started_at`, 재고 줄 서기보다 앞이다) 순으로 앞에, 기다리는 이동(`state`가 `waiting`)을 줄 순서대로 뒤에 놓아야 한다(SHALL).

#### Scenario: 기다리는 이동

- **GIVEN** 이동 하나가 돌고 둘이 대상의 받기 칸을 기다린다
- **WHEN** `GET /migrations`를 부른다
- **THEN** 기다리는 둘은 `position`이 1과 2이고 `waiting`은 `target_busy`이며 `slots`가 없다
- **AND** 도는 이동은 `position`과 `waiting`이 없고 `slots.share_bps`가 있다

#### Scenario: 재는 중인 이동

- **GIVEN** 우선순위 100인 VM의 이동은 속도를 재는 중이고, 우선순위 50인 VM의 이동은 대상의 받기 칸을 기다린다
- **WHEN** `GET /migrations`를 부른다
- **THEN** 재는 중인 이동은 `state`가 `waiting`, `waiting`이 `measuring`, `position`이 1이고 `dirty_bps`가 없다
- **AND** 다른 이동의 `position`은 2다

#### Scenario: 이동이 없다

- **WHEN** 도는·기다리는 이동이 없다
- **THEN** 200이고 `migrations`는 빈 배열이며 `settings`, `limits`, `links`는 그대로 담긴다

### Requirement: 이동 보기는 노드마다 이동망과 쓰는 칸을 알린다

`GET /migrations`는 위트니스가 아닌 노드마다 링크 속도, 어림인지, 이동 주소, 보내기 칸 하나의 몫 `slot_bps`, 쓰는 보내기 칸 수 `sending`과 받기 칸 수
`receiving`을 `links`에 담아야 한다(SHALL).

#### Scenario: 설정을 바꾼 뒤

- **GIVEN** `migration`이 `{"link_mbps": 10000, "send": 3, "receive": 1, "bandwidth_pct": 50}`이다
- **WHEN** `GET /migrations`를 부른다
- **THEN** `slot_bps`는 208333333이다

#### Scenario: 칸 둘을 쓰는 이동

- **GIVEN** `slots.send`와 `slots.receive`가 2인 이동 하나가 `node1`에서 `node2`로 돈다
- **WHEN** `GET /migrations`를 부른다
- **THEN** `node1`의 `sending`은 2, `node2`의 `receiving`은 2다(이동 수가 아니라 칸 수다)

### Requirement: CLI의 이동 목록은 이동 표와 노드 표를 낸다

CLI의 `orbivisorctl migrations list`는 `GET /migrations`를 읽어 이동을 `VM STATE DIRTY SHARE RATE ETA`로, 노드를 `NODE LINK HOST SLOT SEND
RECEIVE`로 출력해야 한다(SHALL).

#### Scenario: 도는 것과 기다리는 것

- **WHEN** 이동 하나는 돌고 하나는 대상을 기다리는 동안 `orbivisorctl migrations list`를 실행한다
- **THEN** 상태는 `running`과 `waiting #1 (target_busy)`이고 속도는 `500MB/s`, 남은 시간은 `13s` 꼴이며 없는 값은 `-`다

#### Scenario: 어림한 링크

- **WHEN** 속도를 모르는 노드가 있고 보내기 칸 둘 가운데 하나를 쓴다
- **THEN** 그 노드의 `LINK`는 `1000Mb/s (assumed)`, `SEND`는 `1/2`다

#### Scenario: JSON 출력

- **WHEN** `orbivisorctl -o json migrations list`를 실행한다
- **THEN** API의 답을 그대로 출력한다

### Requirement: CLI의 이동 설정은 준 칸만 바꾼다

CLI의 `orbivisorctl migrations settings`는 `--network`, `--link-mbps`, `--send`, `--receive`, `--cluster`, `--bandwidth-pct`로 준 칸을 지금 설정에 합쳐
보내고, 준 것이 없으면 바꾸지 않은 채 쓰는 값을 보여야 한다(SHALL).

#### Scenario: 한 칸만 바꾼다

- **GIVEN** `migration`이 `{"receive": 4}`다
- **WHEN** `orbivisorctl migrations settings --send 3`을 실행한다
- **THEN** `{"migration": {"receive": 4, "send": 3}}`으로 `PATCH /settings`를 보내고, 다시 읽은 `send`, `receive`, `cluster`, `bandwidth_pct`의 쓰는 값을
  보인다

#### Scenario: 값만 본다

- **GIVEN** 위트니스가 아닌 노드가 셋이고 `migration` 설정이 없다
- **WHEN** `orbivisorctl migrations settings`를 옵션 없이 실행한다
- **THEN** `PATCH /settings`를 보내지 않고 `network`와 `link_mbps`는 `-`, `send` 2, `receive` 2, `cluster` 3, `bandwidth_pct` 80을 보인다
- **AND** `-o json`이면 `GET /migrations`의 `settings`와 `limits`만 담은 JSON을 낸다

#### Scenario: 모두 기본으로

- **WHEN** `orbivisorctl migrations settings --reset`을 실행한다
- **THEN** `{"migration": {}}`을 보낸다
- **AND** `--reset`을 다른 옵션과 함께 주면 서버에 보내지 않고 인자 오류로 끝난다

### Requirement: 웹의 이동 카드는 범위를 확인하고 기본값을 빼고 저장한다

웹의 설정 화면은 "라이브 마이그레이션" 카드에서 빈 칸과 기본값인 칸을 빼고 `migration`을 보내며, 범위를 벗어난 숫자 칸이나 "주소/숫자" 꼴이 아닌
이동망이 있으면 저장하지 않아야 한다(SHALL).

#### Scenario: 기본값을 적었다

- **WHEN** 보내기 2, 받기 4, 비율 80, 이동망 `10.0.1.0/24`를 넣고 저장한다
- **THEN** 보내는 `migration`은 `{"receive": 4, "network": "10.0.1.0/24"}`다

#### Scenario: 틀린 칸

- **WHEN** 보내기 0, 비율 5, 이동망 `lan`을 넣고 저장을 누른다
- **THEN** 요청을 보내지 않고, 저장 막대가 이 카드의 입력을 고쳐야 한다고 알린다
- **AND** 틀린 칸의 오류는 펼친 줄에만 보인다(보내기·비율과 이동망은 다른 줄이고 한 번에 한 줄만 펼친다)

#### Scenario: 꼴만 맞는 이동망

- **WHEN** 이동망 `10.0.0.0/99`를 넣고 저장을 누른다
- **THEN** 그대로 보내고, 서버의 400 `invalid_request`를 카드에 오류로 보인다

#### Scenario: 지금 이동 표

- **WHEN** 카드를 열어 둔다
- **THEN** 5초마다 `GET /migrations`를 다시 읽어 이동의 상태, 변경 속도, 몫, 남은 시간과 노드마다의 링크 속도와 칸의 몫을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 클러스터 안의 라이브 마이그레이션만 줄에 선다 | `crates/orbivisor-api/src/admission.rs::snapshot` `crates/orbivisor-api/src/tasks/migrate.rs::migrate` `crates/orbivisor-api/src/tasks/migrate.rs::admit` | — | 코드 |
| 줄에 서기 전에 메모리가 더러워지는 속도를 잰다 | `crates/orbivisor-api/src/tasks/migrate.rs::admit` `crates/orbivisor-driver/src/qemu.rs::dirty_rate` `crates/orbivisor-driver/src/qemu.rs::DIRTY_RATE_SECS` `crates/orbivisor-qemu/src/qmp.rs::query_dirty_rate` | — | 코드 |
| 칸 하나의 몫은 이동망 속도와 비율과 칸 수로 정한다 | `crates/orbivisor-types/src/admission.rs::slot_bps` `crates/orbivisor-types/src/admission.rs::link_bytes` | `crates/orbivisor-types/src/admission.rs::slots_follow_the_dirty_rate` `crates/orbivisor-api/tests/cluster_upgrades.rs::migration_settings_and_view` | 시험 |
| 이동은 더러워지는 속도의 1.5배를 채우는 칸을 잡는다 | `crates/orbivisor-types/src/admission.rs::slots_for` `crates/orbivisor-types/src/admission.rs::needed_bps` `crates/orbivisor-types/src/admission.rs::DIRTY_MARGIN` | `crates/orbivisor-types/src/admission.rs::slots_follow_the_dirty_rate` | 시험 |
| 칸을 다 써도 몫이 모자란 VM은 모든 칸을 잡고 시작한다 | `crates/orbivisor-types/src/admission.rs::slots_for` `crates/orbivisor-types/src/admission.rs::grant` | `crates/orbivisor-types/src/admission.rs::slots_follow_the_dirty_rate` `crates/orbivisor-types/src/admission.rs::a_big_mover_is_not_starved` | 시험 |
| 세 한도가 모두 남아야 시작한다 | `crates/orbivisor-types/src/admission.rs::grant` | `crates/orbivisor-types/src/admission.rs::grant_fills_slots_in_queue_order` | 시험 |
| 줄은 HA 우선순위, 메모리, Task 순이다 | `crates/orbivisor-types/src/admission.rs::queue_order` `crates/orbivisor-api/src/admission.rs::snapshot` | `crates/orbivisor-types/src/admission.rs::queue_order_prefers_ha_priority_then_small_memory` `crates/orbivisor-types/src/admission.rs::grant_fills_slots_in_queue_order` | 시험 |
| 기다리는 큰 이동의 두 노드에는 뒤의 이동을 들이지 않는다 | `crates/orbivisor-types/src/admission.rs::grant` | `crates/orbivisor-types/src/admission.rs::a_big_mover_is_not_starved` | 시험 |
| 기다리는 까닭을 Task 진행에 적는다 | `crates/orbivisor-types/src/admission.rs::WaitReason` `crates/orbivisor-types/src/admission.rs::grant` `crates/orbivisor-api/src/tasks/migrate.rs::admit` `crates/orbivisor-types/src/task.rs::TaskProgress` | — | 코드 |
| 자리가 날 때까지 시간 제한 없이 기다린다 | `crates/orbivisor-api/src/tasks/migrate.rs::admit` `crates/orbivisor-api/src/tasks/migrate.rs::send` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig` `crates/orbivisor-api/src/vms.rs::start_migration_warned` | — | 코드 |
| 줄에서 취소한 이동은 시작하지 않는다 | `crates/orbivisor-api/src/tasks/migrate.rs::admit` `crates/orbivisor-types/src/task.rs::cancel_requested` `crates/orbivisor-api/src/tasks/failure.rs::CANCELLED` | — | 코드 |
| 도는 이동은 끝날 때까지 칸을 잡는다 | `crates/orbivisor-api/src/tasks/migrate.rs::admit` `crates/orbivisor-api/src/admission.rs::snapshot` `crates/orbivisor-types/src/admission.rs::Active` `crates/orbivisor-types/src/admission.rs::grant` | — | 코드 |
| 몫이 메모리 전송의 대역폭 상한이다 | `crates/orbivisor-api/src/tasks/migrate.rs::send` `crates/orbivisord/src/member.rs` | — | 코드 |
| 시작할 때 걸릴 시간을 어림한다 | `crates/orbivisor-types/src/admission.rs::eta_secs` `crates/orbivisor-types/src/admission.rs::FINISH_SECS` `crates/orbivisor-api/src/tasks/migrate.rs::admit` | `crates/orbivisor-types/src/admission.rs::eta_and_makespan` | 시험 |
| 메모리를 보내는 동안 속도와 남은 시간을 알린다 | `crates/orbivisor-api/src/tasks/migrate.rs::report_memory` `crates/orbivisor-driver/src/qemu.rs::migration_progress` | — | 코드 |
| 이동망 링크 속도는 설정, 인터페이스, 어림 순으로 정한다 | `crates/orbivisor-api/src/admission.rs::link_mbps` `crates/orbivisor-types/src/admission.rs::ASSUMED_LINK_MBPS` | `crates/orbivisor-api/tests/cluster_upgrades.rs::migration_settings_and_view` | 시험 |
| 이동망을 정하면 그 안의 클러스터 링크로 보낸다 | `crates/orbivisor-api/src/tasks/migrate.rs::migration_network_host` `crates/orbivisor-api/src/tasks/migrate.rs::send` `crates/orbivisor-api/src/admission.rs::migration_host` `crates/orbivisor-types/src/admission.rs::in_cidr` | — | 코드 |
| 정하지 않은 한도는 기본값이다 | `crates/orbivisor-types/src/admission.rs::limits` `crates/orbivisor-api/src/admission.rs::snapshot` | `crates/orbivisor-types/src/admission.rs::defaults_and_validation` | 시험 |
| 범위를 벗어난 설정은 받지 않는다 | `crates/orbivisor-types/src/admission.rs::validate` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/admission.rs::parse_cidr` | `crates/orbivisor-types/src/admission.rs::defaults_and_validation` `crates/orbivisor-api/tests/cluster_upgrades.rs::migration_settings_and_view` | 시험 |
| 설정은 통째로 바꾸고 빈 설정이면 지운다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/admission.rs::is_default` | `crates/orbivisor-api/tests/cluster_upgrades.rs::migration_settings_and_view` | 시험 |
| 옛 노드가 남아 있으면 설정을 바꾸지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::CLUSTER_UPGRADE` `crates/orbivisor-types/src/admission.rs::MigrationSettings` | `crates/orbivisor-api/tests/cluster_upgrades.rs::mixed_versions_refuse_upgrades_and_migration_settings` | 시험 |
| 이동 보기는 클러스터 읽기 권한으로 연다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz/mod.rs::require_root` `crates/orbivisor-api/src/admission.rs::list_migrations` | — | 코드 |
| 이동 보기는 도는 이동과 줄을 차례대로 알린다 | `crates/orbivisor-api/src/admission.rs::list_migrations` `crates/orbivisor-api/src/admission.rs::MigrationEntry` `crates/orbivisor-api/src/tasks.rs::begin` `crates/orbivisor-types/src/admission.rs::queue_order` | — | 코드 |
| 이동 보기는 노드마다 이동망과 쓰는 칸을 알린다 | `crates/orbivisor-api/src/admission.rs::list_migrations` `crates/orbivisor-api/src/admission.rs::MigrationLink` | `crates/orbivisor-api/tests/cluster_upgrades.rs::migration_settings_and_view` | 시험 |
| CLI의 이동 목록은 이동 표와 노드 표를 낸다 | `crates/orbivisorctl/src/upgrade.rs::migrations` `crates/orbivisorctl/src/upgrade.rs::MigrationsCmd` | — | 코드 |
| CLI의 이동 설정은 준 칸만 바꾼다 | `crates/orbivisorctl/src/upgrade.rs::migrations` `crates/orbivisorctl/src/upgrade.rs::MigrationsCmd` | — | 코드 |
| 웹의 이동 카드는 범위를 확인하고 기본값을 빼고 저장한다 | `web/src/settings/MigrationSection.tsx::parseMigration` `web/src/settings/MigrationSection.tsx::MigrationSection` `web/src/settings/MigrationSection.tsx::useMigrations` `web/src/settings/parts.tsx::SettingRow` `web/src/settings/draft.tsx::useSaveUnit` | `web/src/settings/ClusterUpgradeSection.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-17-operator-experience-design.md` §4가 동시 이동과 몫의 규칙을, 계획 118이 원본 노드의 Task가 스스로 차례를
    정하는 방식과 `GET /migrations`, 설정 `migration`, `orbivisorctl migrations`, 웹 카드를 만들었다. `orbivisorctl migrations`는 `migrations list`와
    `migrations settings` 둘이다.
  - 계획 121이 줄에서 기다리는 이동의 취소를 더했다.
- **실기 확인**: 계획 118의 시험 목록에 "실험실 2노드: 입장 제어로 라이브 이동 하나"가 있지만 결과 절에는 그 이동을 했다는 말이 없다. 결과 절과
  `docs/reliability.md`가 적은 것은 가짜 하이퍼바이저로 돈 `crates/orbivisord/tests/rolling.rs`이고, 이 시험은 이동 하나 이상이 데몬 기록에
  `migration admitted`를 남겼는지만 본다. "실기 미확인"이라고 밝힌 동작은 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` 이동 입장 제어와 `docs/guide/cluster.md` 노드 상세의 일괄 마이그레이션 — 콜드도 네 개씩 보낼 뿐이고 그 뒤의 차례는 입장 제어 줄이
    정한다 — `vm-move-cold`는 줄에 서지 않는다(대장 `D-414`). 앵커 `crates/orbivisor-api/src/vms.rs::start_cold_move`
  - `docs/guide/vms.md` 이동 입장 제어 — 몫은 대역폭 × 비율 ÷ "그 링크에서 함께 도는 이동 수"다 — 코드는 도는 이동 수가 아니라 설정의 칸 수로 나눈다.
    혼자 도는 이동도 필요한 칸만 잡으면 칸 하나의 몫만 받는다.
  - 같은 절 — 몫이 1.5배 이상일 때만 시작하고 "아니면 기다린다"(설계 §4, `docs/guide/cluster.md`의 "함께 옮기기", 웹 카드의 설명 `limitsShort`도 같다) —
    코드는 칸을 더 잡아 몫을 키우고, 칸이 비어 있으면 바로 시작한다.
  - 같은 절 — 몫이 모자란 VM은 "원본·대상에 다른 이동이 없을 때" 혼자 시작한다 — 코드는 원본에서 나가는 이동과 대상으로 들어가는 이동만 본다. 원본으로
    들어오거나 대상에서 나가는 이동이 돌고 있어도 시작한다.
  - 같은 절 — 뒤의 이동을 들이지 않는 것은 혼자 가는 VM이 기다릴 때다 — 코드는 칸을 둘 이상 잡는 이동이 기다릴 때도 그렇게 한다.
  - 같은 절 — 시작한 이동은 몫을 대역폭 상한으로 쓴다 — 메모리 전송만 그렇고 로컬 디스크 복사는 아니다(남은 의문).
  - `docs/guide/vms.md`의 `[migration]` 설정 예 — `bandwidth_mib = 0`이면 QEMU 기본값이다 — 메모리 전송은 몫이 상한이 된다.
  - `orbivisorctl migrations settings --cluster`의 도움말 — 기본은 "노드 수 × 보내기"다 — 코드는 위트니스가 아닌 노드 수다.
  - `crates/orbivisor-types/src/admission.rs`의 `Waiting::ha_priority` 주석 — HA가 아니면 0이다 — 채우는 쪽(`snapshot`)은 50을 넣는다. 비우기의 순서도 50으로
    본다.
  - 같은 파일의 `MigrationSettings::network` 주석 — 없으면 지금 쓰는 클러스터 링크다 — 보내는 주소는 그렇지만 `GET /migrations`의 `host`와 인터페이스
    속도는 노드의 첫 클러스터 링크로 정한다.
  - `PATCH /settings`의 `migration` 설명(`crates/orbivisor-api/src/settings.rs::SettingsPatch`) — "모두 기본이면 지운다" — 칸이 하나도 없을 때만 지운다.
    `{"send": 2}`처럼 기본과 같은 값을 적으면 그대로 남는다.
  - 웹 카드의 `reserved` 문구 — "몫 모자람"(`share too small`)이다 — 코드의 뜻은 앞에 선 큰 이동이 그 노드의 칸을 기다린다는 것이고, 그 VM 자신의 몫은
    모자라지 않다.
  - 설계 §4 — 설정으로 허용하면 post-copy로 마무리한다 — 없다. 계획 118과 안내서도 미뤘다고 적었다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 칸을 다 써도 몫이 모자란 VM은 모든 칸을 잡고 시작한다: "두 노드의 칸이 비었다"의 대상 쪽(시험은 같은 원본의 뒤 이동만 본다).
  - 줄은 HA 우선순위, 메모리, Task 순이다: "HA 설정이 없는 VM".
  - 시작할 때 걸릴 시간을 어림한다: 셈한 값을 진행에 적는 것.
  - 이동망 링크 속도는 설정, 인터페이스, 어림 순으로 정한다: "인터페이스가 알린다".
  - 정하지 않은 한도는 기본값이다: 위트니스를 세지 않는 것(시험은 노드 수를 인자로 준다).
  - 범위를 벗어난 설정은 받지 않는다: API 시험은 4xx인지만 보고 400과 `invalid_request`는 보지 않는다.
  - 설정은 통째로 바꾸고 빈 설정이면 지운다: "한 칸만 보낸다", "감사 기록".
  - 옛 노드가 남아 있으면 설정을 바꾸지 않는다: "값도 틀렸다".
  - 이동 보기는 노드마다 이동망과 쓰는 칸을 알린다: "칸 둘을 쓰는 이동", 위트니스를 빼는 것, `host`.
  - 웹의 이동 카드는 범위를 확인하고 기본값을 빼고 저장한다: "틀린 칸"의 저장 막대와 오류 표시, "꼴만 맞는 이동망", "지금 이동 표"(시험은 칸 글을 설정으로
    바꾸는 함수와 보내기 한 칸의 저장, 이동이 없을 때의 글만 본다).
- **다루지 않는 것**:
  - 이동 한 건의 검사와 대상 고르기, 메모리 전송의 제한 시간과 되돌리기, `vm.migrate` 권한 — `live-migration`
  - 로컬 디스크를 대상 노드로 복사하는 것, 그 시간·정체·대역폭 한도, 복사 중의 취소 — `local-disk-migration`, 복제본이 있는 노드로 옮길 때 바뀐 블록만 보내는
    것 — `local-replication`
  - 취소 요청을 받는 단계와 권한(재는 중과 메모리 전송 중은 409 `not_cancellable`) — `volume-move`
  - 꺼서 옮기기 — `cold-move`, 다른 클러스터로 옮기기와 그 대역폭 — `fleet-move`, `fleet-incoming`, 같은 노드의 디스크 옮기기 — `volume-move`
  - 부르는 쪽의 순서와 수와 기다림: 비우기가 `migration.send`만큼 함께 내는 것과 기다리는 시간 — `node-maintenance`, 최적 배치의 둘까지 — `optimal-placement`,
    미리 옮기기 — `ha-flap`, HA 검사 — `ha-checks`, 전원 절약 — `dpm`
  - 업그레이드 계획의 예상 시간과 `assumed_links`, 사전 점검이 도는 이동을 막는 것 — `cluster-upgrade`
  - 같은 VM의 작업 줄, 재시작으로 끊긴 Task와 꺼진 노드의 Task — `tasks`, `PATCH /settings`의 권한과 판 확인 — `cluster-settings`
  - 노드가 알리는 인터페이스 속도 — `physical-network`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 의문(대장 `Q-556`, `live-migration`과 함께): 줄에서 기다리는 것이 옮기기를 시작한 CLI와 웹의 화면에 보이지 않는다. 단계 `measuring`·`queued`·`migrating`에는
    아무것도 내지 않는다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisorctl/src/cli.rs::migrate_progress`, `web/src/tasks/tasks.ts::migrationPercent`.
  - 결함 의심: `GET /migrations`가 요청자가 볼 수 없는 VM을 가리지 않는다. 지금 동작 — 루트의 `cluster.read`만 있으면 모든 이동의 VM id, 이름, 메모리와 원본·대상
    노드를 답한다. 루트에만 걸고 아래로 내리지 않은(`propagate`가 거짓) 권한은 VM을 읽을 수 없는데도 그렇다. 의심하는 까닭 — 같은 권한으로 여는
    `GET /placement`와 `POST /simulate`는 그런 VM을 이름 없이 수로만 알리고(시험도 그 권한으로 확인한다) `GET /placement/recommendations`는 뺀다. 이동
    보기에서 가리지 않는 것을 의도로 적은 설계·계획·안내서는 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/admission.rs::list_migrations`, `crates/orbivisor-api/src/simulate_api.rs::hidden_vms`.
  - `list_migrations`가 부르는 `require_root_or_member`는 내장 권한에서는 거절하는 일이 없다(경로 표가 먼저 `cluster.read`를 보고, 권한이 하나라도 있으면
    `system.read`를 품는다). 권한 플러그인을 쓰면 경로 표의 루트 확인을 핸들러의 `AppState::authorize`에 맡기는데 이 핸들러는 부르지 않아 플러그인이 답을
    정하지 못한다. 플러그인을 쓰는 곳은 시험뿐이라 의문으로만 남긴다. 앵커 — `crates/orbivisor-api/src/authz_routes.rs::check`,
    `crates/orbivisor-api/src/authz/mod.rs::require_root_or_member`.
  - 결함 의심: 거의 함께 시작하는 이동이 한도를 넘을 수 있다. 지금 동작 — 이동마다 자기 노드에 적용된 상태로 셈하고, 시작했다는 기록은 자기 Task의 판만
    확인한다. 두 셈이 같은 줄을 보면 앞의 하나만 시작하지만, 줄을 다르게 보면 둘 다 마지막 칸을 잡는다. 예를 들어 뒤의 이동 쪽에서는 앞의 이동이 아직
    `measuring`이라 자기가 시작하고, 앞의 이동 쪽에는 그 시작이 아직 보이지 않아 자기도 시작한다. 얼마나 잦은지는 모른다. 의심하는 까닭 — 계획 118은 모든
    노드가 같은 상태에서 같은 답을 얻는다는 것을 전제로 하지만, 두 셈이 같은 상태를 본다는 보장이 없다. 앵커 —
    `crates/orbivisor-api/src/tasks/migrate.rs::admit`, `crates/orbivisor-api/src/tasks/migrate.rs::update_progress`,
    `crates/orbivisor-types/src/admission.rs::grant`.
  - 결함 의심: 진행 쓰기가 한 번 실패하면 이동이 줄에서 풀려나지 못한다. 지금 동작 — 쓰기가 판 어긋남이 아닌 오류(과반수 상실 등)로 끝나면 경고만 남기고
    다시 쓰지 않는다. `waiting: measuring`을 쓰지 못하면 그 이동은 도는 것으로 세어져 자기 차례를 얻지 못하고 취소할 때까지 `queued`로 남는다. `dirty_bps`를
    쓰지 못하면 `stage`가 `measuring`에 머물고, 이 단계의 취소는 409 `not_cancellable`이라 원본의 orbivisord가 다시 뜨거나 그 노드가 제거될 때까지 남는다.
    시작 기록을 쓰지 못하면 보내는 중인데도 줄에 있는 것으로 세어져, 줄에서 그 앞에 선 이동은 그 칸이 빈 것으로 본다. 의심하는 까닭 — 차례를 정하는 값이
    진행률에 있는데 쓰기 함수는 잃어도 되는 진행률처럼 다룬다. 앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::update_progress`,
    `crates/orbivisor-api/src/tasks/migrate.rs::admit`, `crates/orbivisor-api/src/admission.rs::snapshot`,
    `crates/orbivisor-api/src/disk_move.rs::cancellable`.
  - 결함 의심: 꺼진 원본 노드의 이동이 칸을 계속 잡는다. 지금 동작 — 자리를 셈할 때 원본 노드가 살아 있는지 보지 않는다. 꺼진 노드의 `running` Task는 정리가
    그대로 두므로, 돌던 이동은 대상의 받기 칸과 클러스터 동시 수를 계속 쓴다. 줄에 있던 이동도 다른 노드의 셈에서는 차례가 오면 시작한 것으로 세어 칸을 쓰고,
    큰 이동이면 기다리는 동안 두 노드를 `reserved`로 묶는다. 노드가 돌아오거나 제거되거나 HA가 그 VM을 옮겨야 풀린다. 의심하는 까닭 — 줄에 있던 이동은 보내는
    것이 없는데 산 노드 사이의 이동을 막는다. 정리의 주석은 네트워크만 끊긴 노드가 아직 돌리고 있을 수 있어 Task를 남긴다고 하지만, 칸까지 잡아 둔다고 적은
    곳은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/admission.rs::snapshot`, `crates/orbivisor-types/src/admission.rs::grant`,
    `crates/orbivisor-api/src/janitor.rs::decide`.
  - 결함 의심: 시작하는 순간에 붙은 취소를 202로 받고도 듣지 않는다. 지금 동작 — 원본 노드는 셈하기 전에만 취소를 본다. 그 뒤 시작 기록을 쓰기 전에 취소가
    붙으면 판이 어긋나 다시 읽지만, 취소는 보지 않고 `migrating`으로 적는다. 복사할 디스크가 없는 이동은 그 뒤로 취소를 보는 곳이 없어 끝까지 간다. 틈은 셈 한
    번과 기록이 퍼지는 동안으로 짧다. 의심하는 까닭 — 취소 요청의 설명은 Task가 `failed`(`task_cancelled`)로 끝난다고 하고, API는 판이 어긋나면 단계를 다시
    본다. 계획 121이 한계로 적은 늦은 취소는 `volume-move`의 복사가 1초 안에 끝난 경우이고 이 경우를 적은 곳은 없다. 앵커 —
    `crates/orbivisor-api/src/tasks/migrate.rs::admit`, `crates/orbivisor-api/src/tasks/migrate.rs::update_progress`,
    `crates/orbivisor-api/src/disk_move.rs::cancel_task`.
  - 결함 의심: 이동이 도는 중에 칸 수를 올리면 몫의 합이 링크 × 비율을 넘는다. 지금 동작 — 도는 이동은 잡은 칸의 수만 세고 몫과 상한은 시작할 때 값으로 둔다.
    10 Gb/s, 80%, 보내기·받기 2에서 둘이 초당 500 MB씩 쓸 때 보내기와 받기를 4로 올리면 칸 하나가 초당 250 MB가 되고, 클러스터 동시 수가 남아 있으면 이동 둘이 더
    시작해 합이 초당 1,500 MB가 된다(한도는 1,000 MB). 먼저 돌던 이동이 끝나면 풀린다. 의심하는 까닭 — `crates/orbivisor-types/src/admission.rs`의 머리 주석은
    링크마다 몫의 합이 링크 × 비율을 넘지 않는다고 한다. 앵커 — `crates/orbivisor-types/src/admission.rs::grant`,
    `crates/orbivisor-types/src/admission.rs::slots_for`, `crates/orbivisor-api/src/admission.rs::snapshot`.
  - 결함 의심: 로컬 디스크 복사가 몫을 지키지 않는다. 지금 동작 — 디스크 미러와 따라잡기는 `[migration] bandwidth_mib`만 상한으로 쓰고 그것이 0이면 상한이
    없다. 시작할 때의 `eta_secs`도 디스크를 0으로 셈해, 디스크를 복사하는 동안 `GET /migrations`의 남은 시간은 메모리만의 어림이다. 의심하는 까닭 —
    `crates/orbivisor-types/src/admission.rs`의 머리 주석은 링크마다 몫의 합이 링크 × 비율을 넘지 않는다고 하고, 업그레이드 계획의 예상 시간은 디스크도 몫으로 나눈다.
    앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::copy_disks`, `crates/orbivisor-api/src/tasks/migrate.rs::catch_up`,
    `crates/orbivisor-api/src/tasks/migrate.rs::admit`.
  - 결함 의심: 감사 로그에 클러스터 동시 수가 없다. 지금 동작 — `migration.cluster`만 바꿔도 설명은 `send`, `receive`, `bandwidth`와 이동망, 링크 속도만 적는다.
    의심하는 까닭 — 나머지 다섯 칸은 모두 적는다. 앵커 — `crates/orbivisor-api/src/settings.rs::patch_settings`.
  - CLI의 `migrations settings`는 읽은 설정에 합쳐 보내면서 읽은 판을 `If-Match`로 보내지 않는다. 그 사이 다른 사람이 바꾼 `migration`의 칸은 덮인다(웹은 판을
    보낸다). 앵커 — `crates/orbivisorctl/src/upgrade.rs::migrations`.
  - 비우기가 옮기기 하나를 기다리는 시간에는 줄에서 기다린 시간도 든다. 다른 노드의 이동이 대상의 칸을 오래 잡으면 비우기는 `migration task did not finish`로
    그 VM을 남기지만 Task는 줄에 남아 나중에 옮길 수 있다. 의도인지는 정하지 못했다. 앵커 — `crates/orbivisor-api/src/tasks/drain.rs::wait_migration`.
  - `migration.network`가 어느 노드의 클러스터 링크와도 맞지 않아도 그대로 저장하고, 이동은 알리지 않고 지금 쓰는 링크로 간다. `GET /migrations`의 `host`로만 알 수
    있다. 의도인지는 정하지 못했다. 앵커 — `crates/orbivisor-api/src/settings.rs::patch_settings`,
    `crates/orbivisor-api/src/tasks/migrate.rs::migration_network_host`.
