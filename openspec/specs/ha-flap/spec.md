# ha-flap

> 기준 main `834cb920` (2026-12-28) · 도메인 placement · 계보 계획 117, 177 · 안내서 `docs/guide/ha.md#플랩-감지`

## Purpose

플랩 감지는 클러스터 링크가 자꾸 끊겼다 붙는 노드를 찾아 "불안정"으로 표시하고 경보를 낸다. 리더가 노드마다 HA 리스가 길게 끊겼다가 돌아온
횟수를 세며, 관리자는 횟수와 기간을 정하고, 원하면 불안정한 노드의 켜진 HA VM을 더 긴 장애가 나기 전에 다른 노드로 미리 옮기게 한다.

## Requirements

### Requirement: 리스가 강제 차단 시간의 절반 이상 끊겼다 돌아오면 끊김 하나로 센다

리더는 1초마다 노드의 리스 나이(마지막 갱신 뒤 지난 시간)를 보고, 나이가 그 노드 `fence_after_secs`의 절반(적어도 1초, 그 값을 알리지 않은
노드는 `recover_after_secs`의 절반)에 닿았다가 다시 그보다 짧아지면 리스 끊김 하나로 세야 한다(SHALL).

#### Scenario: 짧은 깜빡임

- **GIVEN** 노드의 `fence_after_secs`가 10이라 문턱이 5초다
- **WHEN** 리스 나이가 3초까지 늘었다가 0초로 돌아온다
- **THEN** 끊김으로 세지 않는다

#### Scenario: 문턱을 넘은 끊김

- **GIVEN** 문턱이 5초다
- **WHEN** 리스 나이가 5초, 8초로 늘었다가 0초로 돌아온다
- **THEN** 돌아온 때에 끊김 하나로 세고 끊긴 시간은 8초다
- **AND** 끊겨 있는 동안에는 세지 않고, 돌아온 뒤 다시 세지도 않는다

#### Scenario: 강제 차단 시간이 아주 짧다

- **WHEN** 노드의 `fence_after_secs`가 1이다
- **THEN** 문턱은 0.5초가 아니라 1초다

#### Scenario: 오래 꺼졌던 노드가 돌아왔다

- **GIVEN** 노드의 전원이 끊겨 HA VM이 이미 다른 노드로 복구됐다
- **WHEN** 노드가 다시 켜져 리스를 갱신한다
- **THEN** 길이와 상관없이 끊김 하나로 센다

### Requirement: 유지보수·호스트 종료 중인 노드와 HA를 맡지 않는 노드는 세지 않는다

리더는 자기 자신, 유지보수 중인 노드, 호스트 종료 표시(`status.shutdown`)가 있는 노드, `status.ha`가 없는 노드(위트니스와 강제 차단을 끈
노드)의 리스 끊김을 세지 않아야 한다(SHALL).

#### Scenario: 유지보수 중에 다시 시작한다

- **GIVEN** 노드가 유지보수 중이다
- **WHEN** 관리자가 그 노드를 재시작해 리스가 1분 끊겼다가 유지보수 중에 돌아온다
- **THEN** 끊김으로 세지 않는다

#### Scenario: 끊긴 동안 유지보수로 바꿨다

- **GIVEN** 노드의 리스가 문턱을 넘어 끊겨 있다
- **WHEN** 관리자가 그 노드를 유지보수로 바꾼 뒤 리스가 돌아온다
- **THEN** 리더는 열린 끊김을 버리고 세지 않는다

#### Scenario: 끊긴 동안 유지보수나 얼림을 푼다

- **GIVEN** 유지보수 중이거나 `freeze`로 얼린 노드가 꺼져 있고 리스가 문턱을 넘어 끊겨 있다
- **WHEN** 그 노드가 돌아오기 전에 관리자가 유지보수를 끝내거나 `POST /nodes/{key}/unfreeze`로 종료 표시를 지운다
- **THEN** 그때부터 셈에 들어, 노드가 돌아오면 끊김 하나로 센다
- **AND** 리더의 임기가 그대로면 끊긴 초에는 유지보수나 얼림 동안의 시간도 들어간다

#### Scenario: 유지보수 없이 orbivisord를 다시 시작한다

- **GIVEN** 유지보수 중이 아닌 노드의 문턱이 5초다
- **WHEN** 호스트는 켜 둔 채 orbivisord만 멈췄다가 켜서 리스가 8초 끊겼다가 돌아온다
- **THEN** 호스트 종료가 아니라 종료 표시가 없으므로 끊김 하나로 센다
- **AND** 호스트를 껐더라도 과반수에 닿지 못해 종료 표시를 쓰지 못했으면 마찬가지로 센다

### Requirement: 리더 자신의 갱신이 멈춘 동안에는 새 끊김을 열지 않는다

리더는 이번 임기에 받은 자기 리스의 마지막 갱신이 3초 이상 지났으면 다른 노드의 리스가 문턱을 넘어도 새 끊김으로 잡지 않아야 한다(SHALL).

#### Scenario: 리더 쪽 멈춤

- **GIVEN** 리더 자신의 리스 갱신이 3초 넘게 멈췄다
- **WHEN** 다른 노드의 리스 나이가 9초로 보였다가 다음 틱에 0초가 된다
- **THEN** 그 노드의 끊김으로 세지 않는다

#### Scenario: 강제 차단을 끈 리더

- **GIVEN** 강제 차단을 끈 노드가 리더이고 2초마다 자기 리스를 갱신하고 있다
- **WHEN** 다른 노드의 리스가 문턱을 넘어 끊겼다가 돌아온다
- **THEN** 끊김 하나로 센다
- **AND** 이 리더도 자기 갱신이 3초 이상 멈춘 동안에는 새 끊김을 열지 않는다

### Requirement: 곧바로 다시 뽑힌 리더만 열린 끊김을 이어 센다

리더는 새 임기를 맞으면, 자신이 마지막으로 센 지 10초 안이면 열린 끊김을 이어 두었다가 새 임기에 그 노드의 갱신이 온 때에 끊김 하나로 세고,
10초가 넘었으면 열린 끊김을 버리고 임기 시작부터 다시 세야 한다(SHALL).

#### Scenario: 돌아온 노드가 다시 뽑기를 일으켰다

- **GIVEN** 노드의 마지막 갱신은 0초이고, 9초에 끊김이 열려 있다
- **WHEN** 11초에 같은 리더가 새 임기로 다시 뽑히고, 13초에 그 노드의 새 임기 첫 갱신이 온다
- **THEN** 11초와 12초에는 세지 않고, 13초에 13초짜리 끊김 하나로 센다

#### Scenario: 오래 리더가 아니었다

- **GIVEN** 앞 임기에 열린 끊김이 있다
- **WHEN** 58초 뒤 새 임기의 리더가 되어 보니 그 노드의 리스가 새롭다
- **THEN** 앞의 끊김을 세지 않는다

#### Scenario: 다른 노드가 리더를 넘겨받았다

- **WHEN** 끊긴 노드가 있는 동안 다른 노드가 새 리더가 된다
- **THEN** 새 리더는 그 노드의 리스 나이를 임기 시작부터 재고, 그 나이가 문턱에 닿은 뒤 돌아와야 끊김으로 센다

### Requirement: 끊김마다 기록 Task를 남긴다

리더는 끊김 하나를 셀 때마다 대상과 `node`가 그 노드이고 끊긴 초(틱마다 본 리스 나이 가운데 가장 긴 것, 새 임기로 이어 센 끊김이면 끊기기
전 마지막 갱신부터 돌아온 갱신까지, 소수는 버림)를 `secs`에 담은 Task `node-lease-lost`를 `succeeded` 상태로 만들어야 한다(SHALL).

#### Scenario: 20초 끊김

- **GIVEN** `svc02`의 `fence_after_secs`가 30이다
- **WHEN** 1초 틱에 본 `svc02`의 리스 나이가 20초까지 늘었다가 0초로 돌아온다
- **THEN** `spec.op`가 `{"kind": "node-lease-lost", "secs": 20}`이고 `status.state`가 `succeeded`인 Task가 생긴다
- **AND** Task 실행기는 이 Task를 실행하지 않는다

#### Scenario: 기록을 쓰지 못했다

- **WHEN** Task를 만드는 쓰기가 실패한다
- **THEN** 리더는 경고 로그만 남기고 끊김의 셈은 그대로 한다

### Requirement: 최근 끊김의 시각은 노드 상태에 남는다

리더는 끊김을 센 때의 유닉스 초를 노드 상태 `lease_losses`에 오래된 것부터 적고, 센 지 `window_secs` 이상 지난 것과 최근 것부터 세어
`count`의 두 배를 넘는 것을 빼야 한다(SHALL).

#### Scenario: 창 밖의 끊김

- **GIVEN** `window_secs`가 600이고 `lease_losses`가 `[100, 200, 300, 400]`이다
- **WHEN** 시각이 700이 된다
- **THEN** `lease_losses`는 `[200, 300, 400]`이다

#### Scenario: 끊김이 아주 잦다

- **GIVEN** `count`가 3이다
- **WHEN** 창 안에서 일곱 번 끊긴다
- **THEN** `lease_losses`에는 최근 6개만 남는다
- **AND** `unstable.losses`와 경보의 값 글에 나오는 횟수도 7이 아니라 6이다

#### Scenario: 리더가 바뀌거나 노드가 다시 등록한다

- **GIVEN** `lease_losses`에 두 시각이 있다
- **WHEN** 다른 노드가 리더가 되거나, 그 노드의 orbivisord가 다시 시작해 노드 상태를 새로 등록한다
- **THEN** 두 시각은 그대로 남고, 다음 끊김은 세 번째로 센다

### Requirement: 창 안의 끊김이 문턱 이상인 동안 노드는 불안정이다

리더는 `lease_losses`의 수가 `count` 이상이면 노드 상태에 `unstable`(`since`는 문턱을 처음 넘은 때, `losses`는 지금 수)을 두고, `count` 아래로
내려가면 `unstable`을 지워야 한다(SHALL).

#### Scenario: 10분에 세 번

- **GIVEN** 설정이 기본값(600초에 3번)이다
- **WHEN** 100초, 200초, 300초에 끊김을 센다
- **THEN** 두 번째까지는 `unstable`이 없고, 세 번째에 `{"since": 300, "losses": 3}`이 된다

#### Scenario: 불안정한 동안 또 끊겼다

- **GIVEN** `unstable`이 `{"since": 300, "losses": 3}`이다
- **WHEN** 400초에 한 번 더 끊긴다
- **THEN** `losses`는 4가 되고 `since`는 300 그대로다

#### Scenario: 저절로 풀린다

- **GIVEN** 끊김이 100초, 200초, 300초, 400초에 있었다
- **WHEN** 더 끊기지 않고 시간이 간다
- **THEN** 700초에는 세 개가 남아 아직 불안정이고, 801초에는 두 개가 남아 `unstable`이 사라진다

#### Scenario: 문턱을 올린다

- **GIVEN** 창 안의 끊김이 3개라 불안정이다
- **WHEN** 관리자가 `count`를 5로 바꾼다
- **THEN** 다음 틱에 이미 적힌 시각을 새 설정으로 다시 세어 `unstable`이 사라진다

#### Scenario: 노드가 돌아오지 않는다

- **GIVEN** 끊김이 100초, 200초, 300초에 있어 불안정한 노드가 350초에 꺼지거나 유지보수로 바뀐다
- **WHEN** 끊김을 더 세지 않고 700초가 된다
- **THEN** 그전까지는 `unstable`이 남아 있고, 700초에는 두 개가 남아 노드가 아직 꺼져 있거나 유지보수 중이어도 사라진다

#### Scenario: 저장된 설정을 쓸 수 없다

- **GIVEN** 저장된 `ha_flap`이 허용 범위 밖이거나 리더가 클러스터 설정을 읽지 못한다
- **WHEN** 리더의 틱이 온다
- **THEN** 기본값인 600초에 3번으로 세고 VM은 미리 옮기지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 센다

리더는 꺼진 노드와 위트니스를 포함한 모든 노드가 기능 `ha-flap`을 알릴 때만 끊김을 세고, 기록하고, 노드 상태에 표시하고, VM을 미리 옮겨야
한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** 노드 셋 가운데 하나가 `ha-flap`을 알리지 않는 옛 판이다
- **WHEN** 다른 노드의 리스가 문턱을 넘어 끊겼다가 돌아온다
- **THEN** Task `node-lease-lost`도 `lease_losses`도 생기지 않는다

### Requirement: 리더만 세고 복구 보류 중에는 세지 않는다

노드는 리더가 아니거나 되살린 상태의 확인을 기다리는 복구 보류 중이면 끊김을 세지 않고 VM을 미리 옮기지 않아야 한다(SHALL).

#### Scenario: 복구 보류

- **GIVEN** 상태 백업에서 되살린 뒤 확인 전이다
- **WHEN** 노드의 리스가 끊겼다가 돌아온다
- **THEN** 끊김으로 세지 않는다
- **AND** `premigrate`가 켜져 있어도 되살린 상태의 `unstable`로 VM을 옮기지 않는다

### Requirement: 플랩 설정은 통째로 바꾸고 기본값은 저장하지 않는다

API는 `PATCH /settings`의 `ha_flap`으로 `count` 2~20(기본 3), `window_secs` 60~86400(기본 600), `premigrate`(기본 `false`)를 받아 통째로
바꾸고, 범위 밖이면 400 `invalid_request`로 거절하며, 세 값이 모두 기본값이면 칸을 저장하지 않아야 한다(SHALL).

#### Scenario: 범위 밖

- **WHEN** `ha_flap`에 `{"count": 1}`, `{"count": 21}`, `{"window_secs": 59}`, `{"window_secs": 86401}`을 하나씩 보낸다
- **THEN** 모두 400 `invalid_request`이고, 문구는 `ha_flap.count must be 2-20 and ha_flap.window_secs 60-86400`이다

#### Scenario: 저장한다

- **WHEN** `{"ha_flap": {"count": 5, "window_secs": 1800, "premigrate": true}}`를 보낸다
- **THEN** 200이고 답의 `spec.ha_flap`은 보낸 값 그대로다

#### Scenario: 기본값으로 되돌린다

- **WHEN** `{"ha_flap": {"count": 3, "window_secs": 600, "premigrate": false}}`를 보낸다
- **THEN** 200이고 답의 `spec`에 `ha_flap`이 없다

#### Scenario: 칸을 빼고 보낸다

- **GIVEN** 저장된 값이 `{"count": 5, "window_secs": 1800, "premigrate": true}`다
- **WHEN** `{"ha_flap": {"count": 4}}`를 보낸다
- **THEN** 빠진 칸은 지금 값이 아니라 기본값이 되어 `window_secs`는 600, `premigrate`는 `false`다

### Requirement: 옛 노드가 남아 있으면 설정과 경보 규칙을 받지 않는다

API는 `ha-flap`을 알리지 않은 노드가 하나라도 있으면 `ha_flap`을 바꾸는 요청과 조건에 `node_unstable`이 든 경보 규칙의 쓰기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판의 설정

- **GIVEN** `ha-flap`을 알리지 않은 노드가 있다
- **WHEN** 관리자가 `PATCH /settings`에 `{"ha_flap": {"count": 5}}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 설정은 바뀌지 않는다

#### Scenario: 섞인 판의 경보 규칙

- **GIVEN** `ha-flap`을 알리지 않은 노드가 있다
- **WHEN** 조건이 `{"kind": "node_unstable"}`인 규칙으로 `POST /alert-rules`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 불안정한 노드마다 경보 조건이 참이 된다

리더의 경보 엔진은 `node_unstable` 규칙을 위트니스가 아니고 규칙이 고른 노드마다 평가해, 노드 상태에 `unstable`이 있는 동안 참으로 하고 값 글에
노드 이름과 끊김 수를 적어야 한다(SHALL).

#### Scenario: 불안정한 노드

- **GIVEN** 노드를 고르지 않은(모든 노드) `node_unstable` 규칙이 켜져 있다
- **WHEN** `svc02`의 `unstable.losses`가 3이다
- **THEN** 대상이 노드 `svc02`인 경보의 조건이 참이고, 값 글은 `The HA lease of node svc02 was lost 3 times within the flap window`로 시작한다
- **AND** `unstable`이 사라지면 조건이 거짓이 된다

#### Scenario: 불안정한 노드가 꺼지거나 유지보수에 들어갔다

- **GIVEN** `svc02`에 `unstable`이 있어 경보의 조건이 참이다
- **WHEN** `svc02`가 오프라인이 되거나 유지보수로 바뀐다
- **THEN** `unstable`이 남아 있는 동안 조건은 그대로 참이다

#### Scenario: 규칙이 다른 노드만 고른다

- **GIVEN** 규칙의 `nodes`가 `["svc01"]`이다
- **WHEN** `svc02`가 불안정해진다
- **THEN** 이 규칙으로는 경보가 생기지 않는다

### Requirement: 기본 안전 규칙은 경고이고 기다리지 않는다

리더의 경보 엔진은 모든 노드가 `ha-flap`을 알리면 조건이 `node_unstable`, 심각도가 `warning`, `for_secs`가 0인 기본 안전 규칙
`default-node-unstable`을 깔아야 한다(SHALL).

#### Scenario: 모든 노드가 새 판이 됐다

- **GIVEN** 다른 기본 안전 규칙은 이미 깔았고 `default-node-unstable`은 아직 깐 적이 없는 클러스터다
- **WHEN** 모든 노드가 `ha-flap`을 알린다
- **THEN** `default-node-unstable`이 생기고, 노드가 불안정으로 표시되면 더 기다리지 않고 울린다

### Requirement: 미리 옮기기는 켰을 때만 켜진 HA VM에 한다

리더는 `ha_flap.premigrate`가 `true`일 때만 불안정한 노드에서 실행 중인 HA VM 가운데 이중화가 소유권을 정하는 VM을 빼고 라이브 마이그레이션을
시도해야 한다(SHALL).

#### Scenario: 기본값

- **GIVEN** `premigrate`가 꺼져 있다
- **WHEN** 노드가 불안정으로 표시된다
- **THEN** 표시, 기록, 경보만 있고 VM은 그 노드에서 계속 돈다

#### Scenario: 미리 옮기기를 켰다

- **GIVEN** `premigrate`가 켜져 있고 불안정한 `svc02`에서 HA VM `db`가 돌며, `svc01`이 `db`를 받을 수 있다
- **WHEN** 리더의 다음 틱이 온다
- **THEN** `db`를 `svc01`로 옮기는 Task `vm-migrate`가 생긴다

#### Scenario: 건드리지 않는 VM

- **WHEN** 불안정한 노드에 HA가 아닌 VM, `ha.state`가 `ignored`인 HA VM, 꺼진 HA VM, 켜진 채 HA를 켠 뒤 노드가 아직 맡지 않은 VM이 있다
- **THEN** 이 VM들은 미리 옮기지 않는다

#### Scenario: 이중화로 보호 중이거나 합칠 쓰기가 남았다

- **GIVEN** `premigrate`가 켜진 불안정한 노드에서 `status.ft.state.kind`가 `protected`인 HA VM과 `status.ft.overlay`가 남은 HA VM이 돈다
- **WHEN** 리더가 미리 옮길 후보를 추린다
- **THEN** 두 VM 모두 후보에서 빼고 `vm-migrate` Task를 만들지 않는다

### Requirement: 미리 옮길 곳은 안정되고 리스가 새로운 노드다

리더는 미리 옮길 대상을 `unstable`이 없고 리스 나이가 `fence_after_secs`(알리지 않은 노드는 `recover_after_secs`)보다 짧은 HA 노드 가운데
라이브 마이그레이션으로 VM을 받을 수 있는 노드에서만 골라야 한다(SHALL).

#### Scenario: 두 노드가 함께 불안정하다

- **GIVEN** 노드 셋 가운데 `svc02`와 `svc03`이 불안정하고 `svc01`은 안정됐다
- **WHEN** `svc02`의 HA VM을 옮길 곳을 고른다
- **THEN** `svc03`에 자리가 더 많아도 `svc01`만 후보다

#### Scenario: 옮길 곳이 없다

- **GIVEN** 불안정한 노드에 켜진 HA VM이 하나 있고, 그 VM을 받을 수 있는 노드가 없다
- **WHEN** 리더의 틱이 온다
- **THEN** 마이그레이션을 시작하지 않고 VM은 그 노드에서 계속 돌며, 다음 틱에 다시 고른다

#### Scenario: 배치 규칙에 막힌다

- **GIVEN** 불안정한 `svc02`에 켜진 HA VM은 `db` 하나이고, `db`는 `svc02`에서 도는 HA가 아닌 VM `app`과 hard 규칙 `affinity`로 묶여 있다
- **WHEN** 자리가 있는 안정된 `svc01`이 있는 채로 리더의 틱이 온다
- **THEN** 규칙을 어기며 `db`만 옮기지 않고, `db`는 `svc02`에서 계속 돈다

### Requirement: 미리 옮기기는 한 틱에 노드마다 하나씩 시작한다

리더는 한 틱에 불안정한 노드마다 VM 하나까지만 미리 옮기기 시작하고, 시작한 VM의 `phase`가 그 노드에서 아직 `running`이면(Task가 기다리는
중이면) 시작한 때부터 60초 동안 그 노드에서 다른 VM을 시작하지 않아야 한다(SHALL).

#### Scenario: VM이 셋이다

- **GIVEN** 불안정한 노드에서 HA VM `app`, `db`, `web`이 돌고 모두 옮길 수 있다
- **WHEN** 첫 틱에 `app`의 Task `vm-migrate`가 생기고, 다음 틱에도 그 Task가 아직 시작되지 않아 `app`의 `phase`가 `running`이다
- **THEN** 다음 틱에는 `db`와 `web`을 시작하지 않는다
- **AND** 60초가 지나도 `app`의 Task가 아직 기다리면 `app`을 다시 고르고, 이 시작은 `vm_busy`로 거절되어 `db`와 `web`은 여전히 시작하지 않는다

### Requirement: CLI는 준 칸만 바꾼다

CLI는 `settings set`에 `ha_flap.count`, `ha_flap.window_secs`, `ha_flap.premigrate`를 받으면 저장된 설정을 읽어 주지 않은 칸을 지금 값으로 채운
`ha_flap`을 보내야 한다(SHALL).

#### Scenario: 두 칸만 준다

- **GIVEN** 저장된 값이 `{"count": 3, "window_secs": 1200, "premigrate": false}`다
- **WHEN** `orbivisorctl settings set ha_flap.count=5 ha_flap.premigrate=true`를 부른다
- **THEN** 본문은 `{"ha_flap": {"count": 5, "window_secs": 1200, "premigrate": true}}`다

#### Scenario: 저장된 값이 없다

- **WHEN** 기본값을 쓰는 클러스터에서 `orbivisorctl settings set ha_flap.window_secs=900`을 부른다
- **THEN** 본문은 `{"ha_flap": {"window_secs": 900}}`이고 나머지는 서버의 기본값이 된다

#### Scenario: 값의 모양이 틀렸다

- **WHEN** `ha_flap.count=many`나 `ha_flap.premigrate=yes`를 준다
- **THEN** 지금 설정을 읽은 뒤(`GET /settings`) `PATCH /settings`를 보내지 않고 실패하며, 앞의 것은
  `ha_flap.count must be a number (2-20; got "many")`를, 뒤의 것은 `ha_flap.premigrate must be true or false (got "yes")`를 알린다

### Requirement: 웹은 기간을 분으로 받아 세 칸을 함께 보낸다

웹의 고가용성 설정 화면은 "불안정 노드 판단" 줄에서 기간을 분(1~1440)으로, 끊긴 횟수를 2~20으로 받아 미리 옮기기와 함께 `ha_flap`의 세 칸을 모두
보내고, 범위 밖이면 오류를 보이고 보내지 않아야 한다(SHALL).

#### Scenario: 저장하지 않은 설정

- **WHEN** `ha_flap`이 저장되지 않은 클러스터에서 화면을 연다
- **THEN** 줄에 10분에 3번과 기본값 배지가 보인다

#### Scenario: 범위 밖

- **WHEN** 횟수에 1, 기간에 0을 적고 저장한다
- **THEN** 두 칸에 허용 범위가 보이고 요청을 보내지 않는다

#### Scenario: 바꾼다

- **WHEN** 횟수 5, 기간 30분, 미리 옮기기를 켜고 저장한다
- **THEN** `{"ha_flap": {"count": 5, "window_secs": 1800, "premigrate": true}}`를 보낸다

#### Scenario: 소수로 적은 기간

- **WHEN** 기간에 1.5를 적고 저장한다
- **THEN** `window_secs`는 90이다
- **AND** 초로 떨어지지 않는 1.01(60.6초)은 범위 밖과 같은 오류를 보이고 보내지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 리스가 강제 차단 시간의 절반 이상 끊겼다 돌아오면 끊김 하나로 센다 | `crates/orbivisor-api/src/flap.rs::loss_after` `crates/orbivisor-api/src/flap.rs::observe` `crates/orbivisor-api/src/ha.rs::flap_ages` `crates/orbivisor-api/src/ha.rs::lease_age` | `crates/orbivisor-api/src/flap.rs::a_gap_counts_once_when_the_lease_comes_back` | 시험 |
| 유지보수·호스트 종료 중인 노드와 HA를 맡지 않는 노드는 세지 않는다 | `crates/orbivisor-api/src/ha.rs::flap_ages` `crates/orbivisor-api/src/flap.rs::observe` `crates/orbivisord/src/config.rs::node_ha` `crates/orbivisord/src/bootstrap.rs::register_witness` `crates/orbivisord/src/member.rs::prepare_shutdown` `crates/orbivisor-api/src/drain.rs::unfreeze_node` | — | 코드 |
| 리더 자신의 갱신이 멈춘 동안에는 새 끊김을 열지 않는다 | `crates/orbivisor-api/src/ha.rs::LEADER_FRESH` `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/flap.rs::observe` `crates/orbivisor-peer/src/monitor.rs::renew_liveness` `crates/orbivisord/src/member.rs::LIVENESS_RENEW` | `crates/orbivisor-api/src/flap.rs::leader_stalls_and_new_terms_do_not_count` | 시험 |
| 곧바로 다시 뽑힌 리더만 열린 끊김을 이어 센다 | `crates/orbivisor-api/src/flap.rs::KEEP_ACROSS_TERMS` `crates/orbivisor-api/src/flap.rs::observe` `crates/orbivisor-api/src/ha.rs::base_at` | `crates/orbivisor-api/src/flap.rs::a_quick_reelection_keeps_the_open_gap` `crates/orbivisor-api/src/flap.rs::leader_stalls_and_new_terms_do_not_count` | 시험 |
| 끊김마다 기록 Task를 남긴다 | `crates/orbivisor-api/src/flap.rs::record` `crates/orbivisor-api/src/flap.rs::tick` `crates/orbivisor-types/src/task.rs::NodeLeaseLost` `crates/orbivisor-api/src/tasks.rs::perform` | — | 코드 |
| 최근 끊김의 시각은 노드 상태에 남는다 | `crates/orbivisor-api/src/flap.rs::next_status` `crates/orbivisor-api/src/flap.rs::write` `crates/orbivisor-types/src/node.rs::lease_losses` `crates/orbivisord/src/bootstrap.rs::register_node` | `crates/orbivisor-api/src/flap.rs::the_window_count_sets_and_clears_unstable` | 시험 |
| 창 안의 끊김이 문턱 이상인 동안 노드는 불안정이다 | `crates/orbivisor-api/src/flap.rs::next_status` `crates/orbivisor-api/src/flap.rs::tick` `crates/orbivisor-types/src/node.rs::NodeUnstable` `crates/orbivisor-types/src/settings.rs::ha_flap` | `crates/orbivisor-api/src/flap.rs::the_window_count_sets_and_clears_unstable` | 시험 |
| 모든 노드가 기능을 알릴 때만 센다 | `crates/orbivisor-api/src/flap.rs::tick` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-types/src/node.rs::HA_FLAP` | — | 코드 |
| 리더만 세고 복구 보류 중에는 세지 않는다 | `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/restore_hold.rs::active` | — | 코드 |
| 플랩 설정은 통째로 바꾸고 기본값은 저장하지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::HaFlap` | `crates/orbivisor-api/tests/settings.rs::ha_flap_is_checked_and_admin_only` | 시험 |
| 옛 노드가 남아 있으면 설정과 경보 규칙을 받지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_ha_flap` | `crates/orbivisor-api/tests/settings.rs::ha_flap_is_checked_and_admin_only` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 불안정한 노드마다 경보 조건이 참이 된다 | `crates/orbivisor-api/src/alerts/engine.rs::unstable_findings` `crates/orbivisor-types/src/alert.rs::NodeUnstable` | — | 코드 |
| 기본 안전 규칙은 경고이고 기다리지 않는다 | `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-types/src/alert.rs::node_unstable_condition` `crates/orbivisor-api/tests/alerts.rs::plan79_marks_become_a_list_without_reinstalling` | 시험 |
| 미리 옮기기는 켰을 때만 켜진 HA VM에 한다 | `crates/orbivisor-api/src/flap.rs::tick` `crates/orbivisor-api/src/flap.rs::premigrate` `crates/orbivisor-api/src/ha.rs::runs_ha` `crates/orbivisor-api/src/ha.rs::protected` `crates/orbivisor-types/src/ft.rs::ft_decides` `crates/orbivisor-types/src/ft.rs::decides` | — | 코드 |
| 미리 옮길 곳은 안정되고 리스가 새로운 노드다 | `crates/orbivisor-api/src/flap.rs::premigrate` `crates/orbivisor-api/src/ha.rs::ready` `crates/orbivisor-api/src/ha.rs::pick_live` `crates/orbivisor-api/src/ha.rs::pick_by` `crates/orbivisor-api/src/placement.rs::hard_violations` | — | 코드 |
| 미리 옮기기는 한 틱에 노드마다 하나씩 시작한다 | `crates/orbivisor-api/src/flap.rs::premigrate` `crates/orbivisor-api/src/flap.rs::PREMIGRATE_HOLD` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` | — | 코드 |
| CLI는 준 칸만 바꾼다 | `crates/orbivisorctl/src/cli.rs::settings` `crates/orbivisorctl/src/cli.rs::settings_set_body` `crates/orbivisorctl/src/cli.rs::fill_ha_flap` | `crates/orbivisorctl/src/cli.rs::settings_set_ha_flap` | 시험 |
| 웹은 기간을 분으로 받아 세 칸을 함께 보낸다 | `web/src/settings/HaSection.tsx::HaSection` `web/src/settings/HaSection.tsx::haPatch` `web/src/settings/HaSection.tsx::haErrors` `web/src/settings/HaSection.tsx::flapSecs` | `web/src/settings/SettingsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-17-operator-experience-design.md`의 경우 표 6번이 "10분에 3번이면 불안정 표시, 경보, 고르면 미리
  옮기기"를 정했고, 계획 117이 만들었다(결정 (b)와 실행 기록만 찾아 읽었다). 계획 117의 실험실 실행에서 끊김마다 임기가 바뀌어 하나도 세지 못한
  것을 찾아, 10초 안에 다시 뽑힌 리더가 이어 세게 고쳤다.
- **실기 확인**(문서의 기록이며 다시 재지 않았다): `docs/reliability.md`의 HA 경우 표 실측에서 `safe`와 wdmd를 쓰는 노드의 망을 16초씩 세 번 끊어
  기록 20·20·20초와 `unstable` 표시를 보았다. 미리 옮기기를 켠 실측은 그 표에 없다.
- **불안정 표시가 막는 것**: 미리 옮길 대상에서 빼는 것뿐이다. `unstable`을 읽는 제품 코드는 `crates/orbivisor-api/src/flap.rs`, 경보 엔진, 장애 미리보기이고,
  VM 켜기의 배치, HA 복구, 되돌아가기, 비우기, 최적 배치는 불안정한 노드를 빼지 않는다. 웹의 노드 화면도 이 칸을 따로 보이지 않고 경보와 작업으로만 알린다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` 플랩 감지 — "창 하나 동안 끊김이 없어 문턱 아래로 내려가면 지운다" — 코드는 창 안의 수가 문턱 아래가 되는 때에 지운다. 끊김이 100·200·300초에
    있었으면 마지막 끊김에서 400초 뒤인 700초에 풀린다. `crates/orbivisor-api/src/flap.rs::next_status`
  - `web/src/tasks/failures/i18n/ko.json`의 `node_unstable` 설명 — "강제 차단할 만큼 길지는 않았지만" — 코드는 강제 차단이나 복구까지 간 긴 끊김도 돌아오면 함께 센다.
  - `crates/orbivisor-api/src/flap.rs::write`의 주석 — 바뀌었으면 다시 읽어 그 값에서 다시 센다 — 코드는 다시 읽은 상태에 처음 셈한 값을 그대로 쓴다.
  - `web/src/tasks/failures/i18n/ko.json`·`en.json`의 `node_unstable` 해결 방법 — "창 하나 동안 끊김이 없으면 저절로 풀립니다" — 첫 줄과 같다. 창 안의 수가 문턱
    아래가 되면 풀리므로 더 일찍 풀릴 수 있다. `crates/orbivisor-api/src/flap.rs::next_status`
  - `docs/guide/ha.md` 경우 표 3번과 플랩 감지, Task `node-lease-lost`의 설명 — 절반 "넘게" 끊겨야 센다 — 코드는 나이가 절반과 같아도 연다.
    `crates/orbivisor-api/src/flap.rs::observe`
  - `docs/guide/ha.md` 플랩 감지와 계획 117 결정 (b) — 끊긴 "동안" 리더 자신의 리스가 새로웠을 때만 센다 — 코드는 끊김을 여는 틱에만 본다. 연 뒤에 리더의 갱신이 멈춰도
    그 끊김을 센다. `crates/orbivisor-api/src/flap.rs::observe`
  - `docs/superpowers/plans/2026-12-17-plan117-ha-cases.md` 결정 (b) — 미리 옮기기는 HA 검사의 옮기기와 같은 `relocate_vm` 길이고 비우기의 대상 고르기를 쓴다 — 코드는 따로 쓴
    함수가 `pick_live`로 고른다. HA 검사의 옮기기에 있는 검사 실패 노드 거르기, 옮긴 횟수 세기, 거절된 뒤 다음 VM 보기가 없다. `crates/orbivisor-api/src/flap.rs::premigrate`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 미리 옮기기는 근거가 `코드`다. `crates/orbivisor-api/src/ha.rs::ha_leaves_ft_vms_alone`은 `runs_ha`의 이중화 제외를 확인하며, `premigrate`에서 Task를 만들지 않는 데까지는 확인하지 않는다.
  - 리스가 강제 차단 시간의 절반 이상 끊겼다 돌아오면 끊김 하나로 센다: "오래 꺼졌던 노드가 돌아왔다", `fence_after_secs`를 알리지 않은 노드.
  - 리더 자신의 갱신이 멈춘 동안에는 새 끊김을 열지 않는다: "강제 차단을 끈 리더". 3초라는 값도 코드로만 보았다(시험은 새로운지 여부를 넣어 준다). 새 임기에 리더의 첫 갱신이
    아직 적히지 않았으면 새로운 것으로 본다(`crates/orbivisor-api/src/ha.rs::tick`).
  - 곧바로 다시 뽑힌 리더만 열린 끊김을 이어 센다: "다른 노드가 리더를 넘겨받았다".
  - 최근 끊김의 시각은 노드 상태에 남는다: "끊김이 아주 잦다", "리더가 바뀌거나 노드가 다시 등록한다".
  - 창 안의 끊김이 문턱 이상인 동안 노드는 불안정이다: "문턱을 올린다", "노드가 돌아오지 않는다", "저장된 설정을 쓸 수 없다". 시험은 순수 함수만 보고, 노드 상태에 쓰는 것까지 이은 시험은 찾지 못했다.
  - 플랩 설정은 통째로 바꾸고 기본값은 저장하지 않는다: "칸을 빼고 보낸다", 오류 문구.
  - 옛 노드가 남아 있으면 설정과 경보 규칙을 받지 않는다: "섞인 판의 경보 규칙"은 앞 판이 `ha-flap`을 모를 때만 `rolling_upgrade_from_the_previous_build`가 본다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 함께 든 API 시험은 설정의 409만 본다.
  - 기본 안전 규칙은 경고이고 기다리지 않는다: 노드가 불안정으로 표시된 뒤 울리는 것까지 이은 시험은 찾지 못했다(시험은 규칙의 값과 까는 것을 본다).
  - CLI는 준 칸만 바꾼다: "값의 모양이 틀렸다"에서 `PATCH /settings`를 보내지 않는 것과 `premigrate`의 오류 문구(시험은 본문 만들기와 `count`의 문구를 본다).
  - 웹은 기간을 분으로 받아 세 칸을 함께 보낸다: "소수로 적은 기간".
- **다루지 않는 것**:
  - 리스 갱신, 자기 강제 차단, `fence_after_secs`와 `recover_after_secs`를 정하는 프로필, 죽은 노드의 HA VM 복구 — `ha-recovery`. 노드의 온라인 판정 — `node-liveness`
  - 전원 끄기와 Task `node-power-off` — `node-fencing`. 상태 검사가 실패한 노드에서 옮기기 — `ha-checks`
  - `POST /ha/simulate`와 경우 `flap`(기능 `ha-flap`을 함께 쓴다) — `ha-simulation`. 우선 노드로 되돌아가기 — `ha-groups`
  - 유지보수 — `node-maintenance`. 호스트 종료 표시 — `host-shutdown`. 복구 보류의 시작과 끝 — `cluster-restore`
  - `PATCH /settings`의 권한(관리자만 쓰며 운영자는 403 `forbidden`)과 `If-Match` — `cluster-settings`
  - 매니페스트가 바꿀 수 있는 설정 칸의 목록에 `ha_flap`이 없는 것 — `declarative-apply`, 대장 `Q-286`(같은 목록)
  - 경보 규칙의 형식과 조건 트리 — `alert-rules`, 울림·풀림과 무음 — `alerts`, 기본 안전 규칙을 한 번만 까는 표지 — `alert-defaults`
  - 라이브 마이그레이션의 조건과 거절 — `live-migration`, 옮기기의 줄 — `migration-admission`, 배치 규칙 — `placement-rules`
  - 막는 규칙이 모두 `ha_may_violate`면 대상으로 고르고도 시작이 거절되는 것 — `placement-rules`(결함 의심, 대장 `Q-387`). 오프라인 노드의 시작하지 않은 Task를 실패로 끝내는 것 — `tasks`
  - 기록 Task의 보관·조회 권한과 화면의 작업 이름 — `tasks`, 홈의 "지난 24시간"에 끊김 기록을 보이는 것 — `home-attention`, 원인 찾기가 이 기록과 경보를 읽는 것 — `diagnose`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 이름이 앞선 VM 하나를 옮길 수 없으면 그 노드의 다른 HA VM도 미리 옮기지 않는다. 지금 동작 — 이름 순 첫 VM만 본다. 그 VM이 GPU·기밀 VM이거나 받을
    노드가 없거나 hard 배치 규칙에 막히면 틱마다 그대로 끝나고, 마이그레이션 시작이 거절되면(라이브 복원 중, 끝나지 않은 작업 등) 60초를 기다린 뒤 같은 VM을 다시 고른다.
    의심하는 까닭 — HA 검사의 옮기기와 되돌아가기는 그런 VM을 건너뛰고 다음 VM을 본다. 앵커 — `crates/orbivisor-api/src/flap.rs::premigrate`,
    `crates/orbivisor-api/src/ha.rs::fail_back`, `crates/orbivisor-api/src/ha_health.rs::migrate`
  - 결함 의심: 앞 VM이 마이그레이션에 들어가면 끝나기 전에 다음 VM을 시작한다. 지금 동작 — `phase`가 `running`인 VM만 추린 뒤 진행 중인 마이그레이션이 있는지 보는데, 마이그레이션
    Task는 `phase`를 `migrating`으로 함께 바꾸므로 옮기는 중인 VM은 이 확인에 들지 않는다. 의심하는 까닭 — 함수의 주석과 `docs/guide/ha.md`는 그 노드에 마이그레이션 중인 VM이
    있으면 다음 것을 시작하지 않는다고 한다. 실제 전송은 옮기기의 줄(`migration-admission`)이 따로 세우므로 영향은 작다. 앵커 — `crates/orbivisor-api/src/flap.rs::premigrate`,
    `crates/orbivisor-api/src/tasks/migrate.rs::mark_migrating`
  - 결함 의심: HA 그룹의 우선 노드가 불안정하면 미리 옮긴 VM이 곧 되돌아갈 수 있다. 지금 동작 — 되돌아가기는 리스가 `recover_after_secs`보다 새로운 채 30초 이어진 우선 노드면 고르고
    `unstable`을 보지 않는다. 짧은 끊김은 이 30초를 끊지 않는다(임기가 바뀌면 다시 잰다). 의심하는 까닭 — 표시가 남아 있는 동안 두 규칙이 같은 VM을 번갈아 옮길 수 있다. HA 검사의 옮기기는
    옮긴 기록(`status.ha.relocations`)을 남겨 10분 동안 되돌아가기를 막지만 미리 옮기기는 남기지 않아 `max_relocate`에도 걸리지 않는다. 앵커 —
    `crates/orbivisor-api/src/ha.rs::fail_back`, `crates/orbivisor-api/src/ha.rs::relocated_recently`, `crates/orbivisor-api/src/flap.rs::premigrate`
  - 결함 의심: 노드 상태를 쓰지 못한 끊김은 다시 세지 않는다. 지금 동작 — 돌아온 끊김은 메모리에서 지운 뒤 상태를 쓰고, 그 쓰기가 실패하거나 revision이 세 번 어긋나면 다음 틱에는 더할
    끊김이 없다. 기록 Task는 남고 `lease_losses`에는 빠진다. 의심하는 까닭 — 로그는 다시 시도하겠다고 한다. 창 밖의 시각을 빼는 셈은 다음 틱에 다시 하므로 잃는 것은 그 끊김 하나다.
    앵커 — `crates/orbivisor-api/src/flap.rs::write`, `crates/orbivisor-api/src/flap.rs::tick`
  - 결함 의심: 미리 옮길 곳에서 HA 검사가 실패한 노드를 빼지 않는다. 지금 동작 — 대상은 다른 노드이고 안정됐고 리스가 새로운지만 보며, 그 VM에 영향을 주는 `storage`·`vm` 검사가
    실패한 노드도 고른다. 마이그레이션 시작도 이것을 보지 않는다. 의심하는 까닭 — 복구, 재시작 옮기기, 되돌아가기, 검사의 옮기기, 최적 배치는 모두 그런 노드를 빼고, `docs/guide/ha.md`는
    그런 노드가 복구·옮기기·되돌아가기의 대상에서 빠진다고 한다. 앵커 — `crates/orbivisor-api/src/flap.rs::premigrate`, `crates/orbivisor-api/src/ha_health.rs::blocks`
  - 결함 의심: 지금 끊겨 있는 노드에서도 미리 옮기기를 시작한다. 지금 동작 — 원본 노드의 리스와 온라인 여부를 보지 않는다. 불안정한 노드가 다시 끊겨도 VM의 기록은 `running`으로 남아 그
    노드가 실행할 Task `vm-migrate`가 생기고, 그동안 VM의 다른 작업은 `vm_busy`다. 이 Task는 노드가 오프라인으로 보인 지 60초가 지나면 리더가 실패로 끝내고, 그전에 노드가
    돌아왔어도 스스로 HA VM을 껐으면 실패한다. 의심하는 까닭 — 실행될 수 없는 Task가 끊길 때마다 생길 수 있고, 재시작 옮기기는 원본 노드가 살아 있을 때만 한다. VM이 두 번 켜지는 길은 찾지 못했다.
    앵커 — `crates/orbivisor-api/src/flap.rs::premigrate`, `crates/orbivisor-api/src/vms.rs::check_migration`, `crates/orbivisor-api/src/janitor.rs::decide`
  - 결함 의심: 실패한 미리 옮기기를 횟수 제한 없이 되풀이한다. 지금 동작 — 마이그레이션이 실패해 VM이 `running`으로 돌아오면, 시작한 때부터 60초가 지난 뒤 이름 순 첫 VM인 그 VM을 다시
    옮긴다. 실패를 기억하지 않고 옮긴 횟수에도 세지 않는다. 의심하는 까닭 — 되돌아가기는 실패한 VM을 다시 하지 않고 HA 검사의 옮기기는 `max_relocate`에서 멈춘다. 노드가 불안정한 동안
    실패한 Task가 거듭 남고 다른 VM의 차례가 오지 않는다. 앵커 — `crates/orbivisor-api/src/flap.rs::premigrate`, `crates/orbivisor-api/src/tasks/migrate.rs::roll_back`,
    `crates/orbivisor-api/src/ha.rs::fail_back`
  - 결함 의심: 표시를 바꾼 틱에는 바뀌기 전의 표시로 미리 옮긴다. 지금 동작 — 노드 상태를 쓴 뒤에도 그 틱의 처음에 읽은 목록을 써서, `unstable`을 막 지운 노드에서 VM 하나를 더 옮기기
    시작할 수 있고 막 불안정이 된 노드를 대상으로 고를 수 있다. 의심하는 까닭 — 이미 안정된 노드의 VM은 옮길 까닭이 없다. 다음 틱에는 맞으므로 영향은 작다. 앵커 —
    `crates/orbivisor-api/src/flap.rs::tick`, `crates/orbivisor-api/src/flap.rs::premigrate`
  - 결함 의심: 기간이 분으로 떨어지지 않으면 웹에서 고가용성 카드를 저장하지 못할 수 있다. 지금 동작 — 화면은 초를 60으로 나눠 보이고 저장할 때 다시 60을 곱해 정수인지 보는데, 허용된 60~86400초
    가운데 3,272개(예: 62, 123, 500초)는 소수 오차로 정수가 되지 않는다. 의심하는 까닭 — CLI나 API로 500초를 저장하면 같은 카드의 다른 줄만 바꿔도 기간 칸이 오류라 보내지 않는다. 분으로
    떨어지는 값에는 없다(식만 따로 계산했고 화면을 돌리지 않았다). 앵커 — `web/src/settings/HaSection.tsx::flapSecs`, `web/src/settings/HaSection.tsx::haErrors`
  - 의문: 다른 노드를 복구하는 틱에도 미리 옮기기를 시작한다. 지금 동작 — 플랩 단계가 복구할 노드를 고르기 전에 돈다. HA 검사의 대응과 되돌아가기는 복구할 노드가 있는 틱에 쉰다. 의도인지 적힌 곳을
    찾지 못했다. 앵커 — `crates/orbivisor-api/src/ha.rs::tick`
  - 의문: 불안정한 노드가 있는 채로 `ha-flap`을 알리지 않는 노드가 생기면 리더가 세기를 멈추므로 `unstable`과 경보가 지워지지 않고 남는다. 가장 낮은 판보다 낮은 노드의 합류는 409
    `version_too_old`로 막히므로, 이미 든 노드를 옛 판으로 되돌릴 때만 생길 수 있다. 되돌린 노드가 실제로 뜨는지는 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/flap.rs::tick`,
    `crates/orbivisor-api/src/cluster.rs::check_version`
