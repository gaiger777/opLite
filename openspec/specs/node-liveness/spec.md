# node-liveness

> 기준 main `6f633c4b` (2026-12-24) · 도메인 cluster · 계보 계획 23, 47 · 안내서 `docs/guide/cluster.md#대규모-클러스터`

## Purpose

노드 생존 판정은 리더가 노드마다 살아 있는지 정해 Node의 `status.online`에 적는 일이다. 모든 노드가 리더에 리스를 갱신하고 리더는 마지막 갱신이
10초 안이면 온라인으로 본다. 스케줄러, HA, Task 정리, 노드 빼기가 이 값을 믿고 움직이며, 운영자는 노드 목록과 `node_offline` 경보로 본다.

## Requirements

### Requirement: 과반수에 닿는 리더만 생존을 판정한다

위트니스가 아닌 노드는 2초마다 자신이 리더인지 보고, 리더이며 과반수에게 아직 리더임을 확인한 때에만 모든 Node의 생존을 판정해야 한다(SHALL).

#### Scenario: 리더가 아닌 노드

- **WHEN** 팔로워나 관찰 노드의 감시가 돈다
- **THEN** 아무것도 판정하지 않고, 전에 리더일 때 기억한 생존 기록을 버린다

#### Scenario: 과반수를 잃은 리더

- **GIVEN** 리더가 다른 투표 멤버와 끊겨 과반수의 확인을 받지 못한다
- **WHEN** 감시가 돈다
- **THEN** 그 회차에는 어느 노드의 `status.online`도 바꾸지 않는다

### Requirement: 온라인 여부가 바뀔 때만 기록한다

리더는 판정이 Node에 적힌 `status.online`과 다를 때만 그 값을 써야 한다(SHALL).

#### Scenario: 바뀐 것이 없다

- **GIVEN** 노드 셋이 모두 온라인으로 적혀 있고 계속 리스를 갱신한다
- **WHEN** 감시가 여러 번 돈다
- **THEN** 감시 때문에 생기는 Raft 쓰기가 없다

#### Scenario: 노드가 끊겼다

- **WHEN** 온라인으로 적힌 노드의 판정이 오프라인이 된다
- **THEN** `status.online`이 `false`로 한 번 바뀌고 `status`의 다른 칸은 그대로다
- **AND** 리더의 로그에 `node availability changed`가 노드 이름, 바뀐 값과 함께 남는다

#### Scenario: 쓰지 못했다

- **WHEN** 바뀐 값의 쓰기가 제한 시간을 넘겨 실패한다
- **THEN** `cannot record node availability` 경고를 남기고 다음 감시에서 다시 판정한다

### Requirement: 모든 구성원이 `lease-liveness`를 알리면 리스로 본다

리더는 클러스터 구성원(투표 멤버, learner, 관찰 노드, 위트니스)이 모두 기능 `lease-liveness`를 알리면 노드에 묻지 않고 자기 리스 표로 생존을 판정해야 한다(SHALL).

#### Scenario: 묻는 말에는 답하지만 갱신을 멈춘 노드

- **GIVEN** 노드 셋이 모두 `lease-liveness`를 알린다
- **WHEN** 한 팔로워가 `Ping`에는 답하면서 리스 갱신만 멈춘다
- **THEN** 그 노드는 오프라인이 되고 갱신하는 다른 노드는 온라인으로 남는다
- **AND** 다시 갱신하면 온라인이 된다

#### Scenario: 빠진 노드의 남은 기록

- **GIVEN** 구성원이 아닌 노드의 Node 기록이 남아 있고 그 기록에는 `lease-liveness`가 없다
- **WHEN** 리더가 판정 방법을 고른다
- **THEN** 그 기록은 세지 않고 리스로 본다

### Requirement: 마지막 갱신에서 10초가 지나면 오프라인이다

리스로 볼 때 리더는 온라인으로 적힌 노드의 마지막 갱신을 받은 지 10초가 되지 않았으면 온라인, 10초가 지났으면 오프라인으로 판정해야 한다(SHALL).

#### Scenario: 노드가 죽었다

- **GIVEN** 온라인인 노드의 마지막 갱신을 받은 지 9초다
- **WHEN** 감시가 돈다
- **THEN** 온라인으로 남고, 10초를 넘긴 다음 감시(2초마다)에서 오프라인이 된다

#### Scenario: 강제 차단 시간이 긴 노드

- **GIVEN** 노드의 `fence_after_secs`가 30이다
- **WHEN** 마지막 갱신에서 10초가 지난다
- **THEN** 그 노드가 HA VM을 스스로 끄기 전이어도 오프라인이다

### Requirement: 새 리더는 온라인이던 노드를 10초 기다린다

리스로 볼 때 리더는 온라인으로 적힌 노드의 마지막 갱신이 이 임기에 리스로 보기 시작한 때보다 이르거나 없으면, 그 시작한 때를 마지막 갱신으로 쳐야 한다(SHALL).

#### Scenario: 리더가 바뀌었다

- **GIVEN** 새 리더의 리스 표가 비어 있고 노드 셋이 온라인으로 적혀 있다
- **WHEN** 새 리더의 첫 감시가 돈다
- **THEN** 아무도 오프라인으로 바꾸지 않는다
- **AND** 그때부터 10초 동안 한 번도 갱신하지 않은 노드만 오프라인이 된다

#### Scenario: ping에서 리스로 돌아왔다

- **GIVEN** 옛 노드 때문에 ping으로 보던 리더가 있다
- **WHEN** 마지막 옛 노드가 `lease-liveness`를 알린다
- **THEN** 리스로 보기 시작한 그때부터 10초를 다시 센다

#### Scenario: 같은 임기에 과반수를 되찾았다

- **GIVEN** 리더가 임기를 유지한 채 과반수와 10초 넘게 끊겼다가 다시 닿았고, 온라인으로 적힌 노드의 새 갱신은 아직 받지 못했다
- **WHEN** 감시가 돈다
- **THEN** 시작한 때를 다시 잡지 않으므로 그 노드는 오프라인이 되고, 그 뒤의 갱신이 오면 온라인이 된다

### Requirement: 오프라인으로 적힌 노드는 그 뒤의 갱신으로만 돌아온다

리스로 볼 때 리더는 오프라인으로 적힌 노드를, 지금의 오프라인 기록(Node의 판으로 가린다)을 처음 본 뒤에 받은 갱신이 있을 때만 온라인으로 바꿔야 한다(SHALL).

#### Scenario: 스스로 오프라인으로 적고 멈춘 노드

- **GIVEN** 노드가 1초 전에 리스를 갱신했다
- **WHEN** 노드가 갱신을 멈추고 `status.online`을 `false`로 적는다
- **THEN** 마지막 갱신이 아직 10초 안이어도 온라인으로 되돌아가지 않는다
- **AND** 노드가 다시 갱신하면 온라인이 된다

#### Scenario: HA 복구 중인 노드가 돌아왔다

- **GIVEN** 오프라인으로 적힌 노드의 HA VM을 리더가 옮기는 중이라 그 노드의 갱신을 거절한다(`ha-recovery`)
- **WHEN** 노드가 갱신을 보낸다
- **THEN** 거절된 갱신은 리스 표에 남지 않으므로 거절이 풀릴 때까지 오프라인이다

### Requirement: 옛 노드가 섞이면 ping으로 본다

리더는 `lease-liveness`를 알리지 않은 구성원이 하나라도 있으면 다른 모든 구성원에게 2초마다 `Ping`을 보내, 그 id의 노드가 마지막으로 답한 지 10초가 되지 않은 구성원을 온라인으로 판정해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** 노드 셋 가운데 하나가 `lease-liveness`를 알리지 않는다
- **WHEN** 아무도 리스를 갱신하지 않은 채 10초가 넘게 지난다
- **THEN** `Ping`에 답하는 노드는 모두 온라인으로 남고, 멈춘 노드만 오프라인이 된다
- **AND** 리더는 `watching nodes by ping: these members do not renew a liveness lease yet` 경고를 막는 노드의 이름과 함께 임기마다 한 번 남긴다

#### Scenario: 새 노드가 합류했다

- **GIVEN** 노드 셋을 리스로 보던 클러스터에 넷째 노드가 합류해 아직 기능을 알리지 않았다
- **WHEN** 감시가 돈다
- **THEN** 넷째 노드가 `lease-liveness`를 알릴 때까지 모든 노드를 ping으로 본다
- **AND** 온라인으로 적힌 노드가 ping으로 바뀐 뒤 한 번도 답하지 않으면, 답하지 않은 첫 감시부터 10초 뒤 오프라인이 된다

#### Scenario: 새 리더가 오프라인 노드를 본다

- **GIVEN** 멈춘 노드가 오프라인으로 적힌 뒤 리더가 바뀌었다
- **WHEN** 새 리더가 ping으로 보기 시작한다
- **THEN** 그 노드는 답할 때까지 오프라인이다(온라인으로 적힌 노드만 10초를 기다려 준다)

#### Scenario: 그 주소에 다른 노드가 있다

- **WHEN** 노드의 주소에서 다른 id의 노드가 답한다
- **THEN** 답하지 않은 것으로 본다

### Requirement: 리더 자신은 온라인이고 구성원이 아닌 노드는 오프라인이다

리더는 리스와 ping 어느 쪽으로 보든 자기 Node를 온라인으로, 클러스터 구성원이 아닌 Node를 오프라인으로 판정해야 한다(SHALL).

#### Scenario: 리더가 자기 갱신에 실패했다

- **GIVEN** 과반수에 닿는 리더의 마지막 자기 갱신이 10초를 넘겼다
- **WHEN** 감시가 돈다
- **THEN** 리더의 `status.online`은 `true`로 남는다

#### Scenario: 멤버십에서 빠진 노드의 기록

- **WHEN** 멤버십에서는 빠졌고 Node 기록이 남은 노드를 본다
- **THEN** `Ping`에 답할 수 있어도 오프라인이다

### Requirement: 강제 차단을 쓰지 않는 노드도 리스를 갱신한다

노드는 `[ha] fencing`이 `off`이거나 위트니스이면 2초마다 리스만 갱신하고, 강제 차단을 쓰면 HA 리스의 갱신을 생존 표시로 함께 써야 한다(SHALL).

#### Scenario: 위트니스

- **WHEN** 위트니스가 2초마다 리스를 갱신한다
- **THEN** 갱신을 이어 가는 동안 `online`이 `true`로 남는다(다시 시작할 때 `true`로 적는 것은 등록이다)

#### Scenario: 강제 차단을 쓰는 노드

- **WHEN** `fence_after_secs`가 10인 노드가 돈다
- **THEN** 갱신 간격은 1초이고(`ha-recovery`) 생존만을 위한 갱신은 따로 보내지 않는다

#### Scenario: 갱신이 끝나지 않는다

- **WHEN** 생존 갱신 하나가 4초(간격의 두 배) 안에 끝나지 않는다
- **THEN** 실패로 보고 다음 갱신을 보내며, `cannot renew the liveness lease` 경고는 다시 성공할 때까지 한 번만 남긴다

### Requirement: 정상 종료하는 노드는 스스로 오프라인으로 적는다

orbivisord는 클러스터를 떠나지 않고 정상 종료할 때 리스 갱신을 멈춘 뒤 자기 `status.online`을 `false`로 적되, 적지 못해도 종료를 계속해야 한다(SHALL).

#### Scenario: 서비스를 멈춘다

- **GIVEN** 리더가 리스로 보고 있다
- **WHEN** 온라인인 노드에서 orbivisord가 정상 종료한다
- **THEN** 10초를 기다리지 않고 오프라인이 되고 `pools` 같은 `status`의 다른 칸은 남는다

#### Scenario: 리더가 종료한다

- **WHEN** 리더 노드에서 orbivisord가 정상 종료한다
- **THEN** 자기를 늘 온라인으로 판정하는 감시를 먼저 멈춘 뒤 `status.online`을 `false`로 적는다

#### Scenario: 과반수가 없을 때 종료한다

- **WHEN** 오프라인 기록의 쓰기가 10초 안에 확정되지 않는다
- **THEN** `cannot mark node offline` 경고만 남기고 종료를 계속한다
- **AND** 과반수가 돌아온 뒤 리더가 마지막 갱신으로 판정한다

### Requirement: 판정은 그 사이 바뀐 노드 상태를 덮지 않는다

리더는 `status.online`을 쓰기 직전에 Node를 다시 읽어, 목록을 읽은 뒤 온라인 여부가 바뀌었거나 읽은 판이 쓰는 순간 바뀌었으면 쓰지 않고 다음 감시로 미뤄야 한다(SHALL).

#### Scenario: 노드가 방금 자기 상태를 썼다

- **GIVEN** 리더가 노드를 온라인으로 바꾸려고 Node를 다시 읽었다
- **WHEN** 쓰기 전에 노드가 자기 `status`의 풀 상태를 바꾼다
- **THEN** 리더의 쓰기는 버려지고 풀 상태는 노드가 쓴 값이다
- **AND** 2초 뒤 감시에서 다시 판정한다

#### Scenario: 판정하는 동안 리더가 바뀌었다

- **WHEN** 답을 기다리는 사이 이 노드가 리더가 아니게 된다
- **THEN** 남은 노드의 판정을 쓰지 않고 기억한 생존 기록을 버린다

### Requirement: 리스 표는 리더의 메모리에 임기마다 새로 둔다

리더는 노드마다 갱신을 받은 시각을 Raft에 쓰지 않고 메모리에만 두며, 임기가 바뀌면 그때까지의 갱신 시각과 함께 실려 온 검사 결과·부하 요약을 모두 버려야 한다(SHALL).

#### Scenario: 갱신을 받는다

- **WHEN** 팔로워와 리더가 한 번씩 리스를 갱신한다
- **THEN** 리더의 표에 두 노드가 받은 시각과 함께 있고 팔로워의 표는 비어 있다

#### Scenario: 리더십을 잃었다 되찾았다

- **GIVEN** 노드 `a`가 리더일 때 `b`의 갱신을 받았고, 그 뒤 `b`가 리더였다가 `a`가 더 높은 임기에 다시 리더가 됐다
- **WHEN** `c`만 갱신한다
- **THEN** `a`의 표에는 `c`만 있고 앞 임기에 받은 `b`의 갱신·검사 결과·부하 요약은 없다

#### Scenario: 확인하는 사이 임기가 바뀌었다

- **WHEN** 갱신의 과반수 확인이 끝났을 때 이 노드가 리더가 아니거나 임기가 다르다
- **THEN** 그 갱신은 리더가 아니라는 오류로 끝나고 표에 남지 않는다

#### Scenario: 노드에는 실패로 끝난 갱신

- **GIVEN** 팔로워가 리더에 갱신을 보낼 수 있지만 Raft 복제는 받지 못한다
- **WHEN** 팔로워가 갱신한다
- **THEN** 팔로워의 갱신은 시간 초과로 실패하지만 리더의 표에는 받은 시각이 남는다
- **AND** 리스로 보는 리더는 그 노드를 온라인으로 판정한다(노드는 HA 리스를 얻지 못한다 — `ha-recovery`)

### Requirement: 갱신은 자기보다 늦게 시작한 리더 확인만 나눠 쓴다

리더는 HA와 VIP의 리스 갱신이 시각을 적기 전과 적은 뒤에 한 번씩 청하는 과반수 확인을 여러 갱신이 나눠 쓰게 하되, 청할 때마다 그 뒤에 시작한 확인의 결과만 써야 한다(SHALL).

#### Scenario: 확인이 도는 동안 갱신이 몰린다

- **GIVEN** 첫 갱신의 앞 확인이 돌고 있다
- **WHEN** 갱신 100개가 더 온다
- **THEN** 100개의 앞 확인은 도는 확인에 끼지 않고 다음 확인 하나를 함께 쓴다
- **AND** 시각을 적은 뒤의 확인은 다시 그보다 늦게 시작한 것을 쓰므로, 갱신 101개가 모두 끝날 때까지 확인은 적어도 세 번이다(나눠 쓰지 않으면 202번)

#### Scenario: 확인이 실패한다

- **GIVEN** 리더가 과반수와 끊겼다
- **WHEN** HA와 VIP 갱신이 한꺼번에 온다
- **THEN** 그 확인을 기다린 갱신이 모두 실패하고 표의 시각은 바뀌지 않는다

#### Scenario: 하나만 제한 시간을 넘긴다

- **WHEN** 같은 확인을 기다리는 갱신 가운데 하나의 제한 시간이 먼저 지난다
- **THEN** 그 갱신만 시간 초과로 끝나고 뒤의 갱신은 결과를 받는다

### Requirement: 리더 확인이 비정상으로 끝나도 다음 갱신을 막지 않는다

리더는 확인 작업이 도중에 죽거나 버려지면 기다리던 갱신에 곧바로 오류를 주고, 그 뒤에 온 갱신에는 확인을 새로 시작해야 한다(SHALL).

#### Scenario: 확인 작업이 panic했다

- **GIVEN** 확인 하나가 돌고 갱신 둘이 다음 확인을 기다린다
- **WHEN** 도는 확인이 panic한다
- **THEN** 세 갱신이 모두 오류를 받고, 그 뒤에 온 갱신은 새 확인으로 성공한다

#### Scenario: 실행기가 멈췄다

- **WHEN** 확인을 돌리던 실행기가 멈춘다
- **THEN** 기다리던 갱신과 그 뒤의 갱신은 제한 시간을 다 기다리지 않고 오류를 받는다

### Requirement: `node_offline`은 유지보수가 아닌 오프라인 노드마다 울린다

리더의 경보 엔진은 `node_offline` 규칙을 유지보수가 아니고 규칙의 `nodes`가 고른 노드(위트니스 포함)마다 평가해, `status.online`이 `false`인 동안 참으로 해야 한다(SHALL).

#### Scenario: 노드가 꺼졌다

- **GIVEN** `for_secs`가 0이고 `nodes`가 빈 `node_offline` 규칙이 있다
- **WHEN** `node2`가 오프라인이다
- **THEN** 대상이 노드 `node2`인 경보가 `firing`이 되고 규칙의 `status.active`와 `GET /alerts`에 보인다

#### Scenario: 울린 뒤 리더가 바뀌었다

- **WHEN** 새 리더의 경보 엔진이 같은 규칙을 평가한다
- **THEN** 이미 알린 `node2`의 경보를 이어받아 다시 보내지 않는다
- **AND** `node2`가 온라인이 되고 60초가 지나면 해제를 알린다

#### Scenario: 유지보수 노드

- **WHEN** 유지보수로 둔 노드가 오프라인이 된다
- **THEN** 이 규칙으로는 경보가 생기지 않는다

#### Scenario: 여러 조건의 한 조건

- **GIVEN** 조건이 `node_offline`과 `node_joined` 가운데 하나(`any`)인 규칙이 있다
- **WHEN** `node2`가 오프라인이다
- **THEN** `node2`에 한 번 울리고 `matched[0].text`는 `node_offline`이다

#### Scenario: 여러 조건 규칙이 울린 노드를 유지보수로 뒀다

- **GIVEN** 조건이 `node_offline`과 `node_power_off` 둘 다(`all`)이고 `send_resolved`인 규칙이 `node2`에 `firing`이다
- **WHEN** `node2`를 유지보수로 둔다
- **THEN** 두 조건 모두 `node2`를 보지 않게 되어 `detail`이 `The subject no longer applies to this condition.`인 해제를 보낸다
- **AND** 이 규칙의 `firing` 알림에는 단일 조건 규칙이 싣는 전원 `detail`이 없고 맞은 조건이 `matched`에 실린다

#### Scenario: 정상 종료한 노드

- **WHEN** 유지보수가 아닌 노드에서 orbivisord가 정상 종료해 오프라인으로 남는다
- **THEN** 장애와 가리지 않고 대상이 되어, `for_secs`가 0인 규칙은 다음 평가에 울리고 60인 규칙은 60초를 기다린다

#### Scenario: 과반수를 잃었다

- **GIVEN** 투표 멤버의 과반이 한꺼번에 꺼졌다
- **WHEN** 남은 노드의 경보 엔진이 돈다
- **THEN** `status.online`도 규칙의 `status`도 쓸 수 없으므로 `node_offline` 알림을 새로 보내지 않는다

### Requirement: 더 보지 않는 노드의 `node_offline`은 노드를 뺀 때만 해제를 알린다

리더의 경보 엔진은 조건이 `node_offline` 하나인 규칙이 울린 노드의 Node 기록이 지워지면 `send_resolved`인 켜진 규칙의 해제를 알리고, 유지보수·규칙의 `nodes`·규칙 끄기 때문에 보지 않게 되면 알림 없이 경보를 없애야 한다(SHALL).

#### Scenario: 죽은 노드를 뺐다

- **GIVEN** `node2`의 `node_offline`이 `firing`이다
- **WHEN** `node2`를 클러스터에서 뺀다
- **THEN** 60초를 기다리지 않고 `detail`이 `The node was removed from the cluster.`인 해제를 보낸다
- **AND** 멤버십에서만 빠지고 Node 기록이 남아 있으면 해제하지 않고 계속 울린다

#### Scenario: 울리는 동안 유지보수로 바꿨다

- **GIVEN** `node2`의 `node_offline`이 `firing`이다
- **WHEN** `node2`를 유지보수로 둔다
- **THEN** 경보가 `status.active`에서 사라지고 해제 알림은 가지 않는다

### Requirement: 기본 안전 규칙은 1분 넘게 꺼진 노드를 심각으로 알린다

리더의 경보 엔진은 모든 노드가 기능 `alert-safety`를 알리면 조건이 `node_offline`, 심각도가 `critical`, `for_secs`가 60, 알림 대상이 없는 기본 안전 규칙 `default-node-offline`을 한 번 깔아야 한다(SHALL).

#### Scenario: 새 클러스터

- **WHEN** 모든 노드가 `alert-safety`를 알리는 클러스터에서 엔진이 처음 돈다
- **THEN** `default-node-offline`이 생기고, 노드가 60초 동안 오프라인이면 `critical`로 울린다

#### Scenario: 옛 노드가 남아 있다

- **WHEN** `alert-safety`를 알리지 않은 노드가 있다
- **THEN** 기본 안전 규칙을 깔지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 과반수에 닿는 리더만 생존을 판정한다 | `crates/orbivisor-peer/src/monitor.rs::tick` `crates/orbivisor-peer/src/monitor.rs::NodeMonitorConfig` `crates/orbivisor-cluster/src/cluster.rs::read_barrier` `crates/orbivisord/src/member.rs::Services` | — | 코드 |
| 온라인 여부가 바뀔 때만 기록한다 | `crates/orbivisor-peer/src/monitor.rs::tick` | — | 코드 |
| 모든 구성원이 `lease-liveness`를 알리면 리스로 본다 | `crates/orbivisor-peer/src/monitor.rs::tick` `crates/orbivisor-peer/src/monitor.rs::LEASE_LIVENESS` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-peer/tests/grpc.rs::with_lease_liveness_the_leader_follows_renewals_not_pings` `crates/orbivisor-peer/tests/grpc.rs::a_leftover_record_of_a_removed_node_does_not_keep_pinging` | 시험 |
| 마지막 갱신에서 10초가 지나면 오프라인이다 | `crates/orbivisor-peer/src/monitor.rs::by_leases` `crates/orbivisor-peer/src/monitor.rs::NodeMonitorConfig` | — | 코드 |
| 새 리더는 온라인이던 노드를 10초 기다린다 | `crates/orbivisor-peer/src/monitor.rs::by_leases` `crates/orbivisor-peer/src/monitor.rs::Seen` | — | 코드 |
| 오프라인으로 적힌 노드는 그 뒤의 갱신으로만 돌아온다 | `crates/orbivisor-peer/src/monitor.rs::by_leases` `crates/orbivisor-cluster/src/lease.rs::renew` | `crates/orbivisor-peer/tests/grpc.rs::with_lease_liveness_the_leader_follows_renewals_not_pings` | 시험 |
| 옛 노드가 섞이면 ping으로 본다 | `crates/orbivisor-peer/src/monitor.rs::by_pings` `crates/orbivisor-peer/src/monitor.rs::tick` `crates/orbivisor-peer/src/client.rs::ping` | `crates/orbivisor-peer/tests/grpc.rs::a_cluster_with_an_old_node_keeps_pinging` `crates/orbivisor-peer/tests/grpc.rs::leader_records_when_nodes_go_offline_and_come_back` `crates/orbivisor-peer/tests/grpc.rs::new_leader_does_not_revive_nodes_recorded_offline` | 시험 |
| 리더 자신은 온라인이고 구성원이 아닌 노드는 오프라인이다 | `crates/orbivisor-peer/src/monitor.rs::by_leases` `crates/orbivisor-peer/src/monitor.rs::by_pings` `crates/orbivisor-cluster/src/cluster.rs::Members` | — | 코드 |
| 강제 차단을 쓰지 않는 노드도 리스를 갱신한다 | `crates/orbivisor-peer/src/monitor.rs::renew_liveness` `crates/orbivisord/src/member.rs::LIVENESS_RENEW` `crates/orbivisord/src/member.rs::start_witness` `crates/orbivisord/src/config.rs::renew_interval` | — | 코드 |
| 정상 종료하는 노드는 스스로 오프라인으로 적는다 | `crates/orbivisord/src/member.rs::close` `crates/orbivisord/src/member.rs::Services` `crates/orbivisord/src/member.rs::WRITE_TIMEOUT` `crates/orbivisord/src/bootstrap.rs::mark_offline` | `crates/orbivisord/src/bootstrap.rs::node_status_writes_keep_pools_written_meanwhile` | 시험 |
| 판정은 그 사이 바뀐 노드 상태를 덮지 않는다 | `crates/orbivisor-peer/src/monitor.rs::tick` `crates/orbivisor-cluster/src/cluster.rs::update_status_checked` | — | 코드 |
| 리스 표는 리더의 메모리에 임기마다 새로 둔다 | `crates/orbivisor-cluster/src/lease.rs::LeaseTable` `crates/orbivisor-cluster/src/lease.rs::enter` `crates/orbivisor-cluster/src/lease.rs::renew` | `crates/orbivisor-cluster/tests/lease.rs::leader_records_renewals_from_followers_and_itself` `crates/orbivisor-cluster/tests/lease.rs::table_is_cleared_when_the_term_changes` `crates/orbivisor-cluster/tests/lease.rs::renewal_waits_until_the_leaders_index_is_applied_here` | 시험 |
| 갱신은 자기보다 늦게 시작한 리더 확인만 나눠 쓴다 | `crates/orbivisor-cluster/src/lease.rs::renew` `crates/orbivisor-cluster/src/vip.rs::renew` `crates/orbivisor-cluster/src/lease.rs::ConfirmBatch` `crates/orbivisor-cluster/src/lease.rs::drive` `crates/orbivisor-cluster/src/lease.rs::confirm_leader` | `crates/orbivisor-cluster/src/lease.rs::concurrent_requests_share_one_or_two_confirmations` `crates/orbivisor-cluster/src/lease.rs::a_request_never_uses_a_confirmation_that_started_before_it` `crates/orbivisor-cluster/src/lease.rs::a_request_times_out_without_breaking_the_round` `crates/orbivisor-cluster/tests/lease.rs::concurrent_renewals_on_an_isolated_leader_all_fail` | 시험 |
| 리더 확인이 비정상으로 끝나도 다음 갱신을 막지 않는다 | `crates/orbivisor-cluster/src/lease.rs::DriveGuard` | `crates/orbivisor-cluster/src/lease.rs::a_panicking_confirmation_does_not_wedge_the_batch` `crates/orbivisor-cluster/src/lease.rs::a_stopped_runtime_does_not_wedge_the_batch` | 시험 |
| `node_offline`은 유지보수가 아닌 오프라인 노드마다 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::node_offline` `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-api/src/alerts/engine.rs::tree_rule` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-types/src/alert.rs::advance` | `crates/orbivisor-api/tests/alerts.rs::a_leader_change_does_not_resend_leader_alerts` `crates/orbivisor-api/tests/alerts.rs::a_leader_tree_rule_fires_per_node` | 시험 |
| 더 보지 않는 노드의 `node_offline`은 노드를 뺀 때만 해제를 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::node_offline` | — | 코드 |
| 기본 안전 규칙은 1분 넘게 꺼진 노드를 심각으로 알린다 | `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-02-ha-fencing-witness-design.md` 3.2절과 계획 23이 리더 메모리의 리스 표를 만들었다.
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 5절과 계획 47이 리더 확인 묶기, 기능 `lease-liveness`, 리스로 보는 감시를 더했다. 그 전의
    감시는 ping이었고 섞인 판에서만 남았다.
  - 계획 23과 47은 범위·설계 결정·실행 기록과 해당 Task의 머리만 읽었다(코드 블록은 검색만 했다).
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "리스로 노드 감시"와 관찰 노드의 "예외"(노드당 초당 약 0.5 RPC) — 모든 노드가 2초마다 갱신한다고 한다 — 강제 차단을 쓰는 노드는 `fence_after_secs`의 10분의 1(0.2~2초, 10초면 1초)마다
    갱신한다. 앵커 — `crates/orbivisord/src/config.rs::renew_interval`.
  - `docs/guide/cluster.md` 경보의 "상태 기계" — 노드를 지우면 경보가 알림 없이 끝난다고 한다 — `node_offline`은 해제를 알린다(같은 절의 "리더 경보"는 맞다). 앵커 —
    `crates/orbivisor-api/src/alerts/engine.rs::node_offline`.
  - `docs/guide/cluster.md` "리스로 노드 감시" — 새 리더는 10초를 기다린 뒤 판단한다고 한다 — 기다려 주는 것은 온라인으로 적힌 구성원뿐이다. 오프라인으로 적힌 노드는 10초
    안에도 새 갱신으로 온라인이 되고, 구성원이 아닌 노드는 첫 감시에 오프라인이 된다. 앵커 — `crates/orbivisor-peer/src/monitor.rs::by_leases`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 오프라인으로 적힌 노드는…: "HA 복구 중인 노드가 돌아왔다"(갱신을 거절하고 표를 바꾸지 않는 것은 `ha-recovery`의 시험이 본다).
  - 옛 노드가 섞이면…: 실제 10초와 2초(시험은 3초와 0.3초를 쓴다), 경고 로그, "새 노드가 합류했다", "그 주소에 다른 노드가 있다".
  - 정상 종료하는 노드는…: 갱신과 감시를 먼저 멈추는 차례(시험은 기록 함수만 본다), "리더가 종료한다", "과반수가 없을 때 종료한다".
  - 리스 표는…: "확인하는 사이 임기가 바뀌었다", "노드에는 실패로 끝난 갱신"의 온라인 판정(시험은 갱신의 실패와 표에 남는 것을 본다).
  - 갱신은 자기보다…: 갱신 단위의 "적어도 세 번"(시험은 확인 요청 1개와 100개가 확인 두 번으로 끝나는 것을 본다).
  - `node_offline`은…: "유지보수 노드", 규칙의 `nodes`, 위트니스, "여러 조건 규칙이 울린 노드를 유지보수로 뒀다", "정상 종료한 노드", "과반수를 잃었다".
  - 기본 안전 규칙은…: 심각도와 60초(시험은 이름과 까는 때만 본다).
- **다루지 않는 것**:
  - 갱신의 과반수 확인과 노드가 그 상태까지 따라와야 성공인 것, 복구 중인 노드의 갱신 거절, `fence_after_secs`·`recover_after_secs`, 오프라인이 된 노드의 HA VM 복구 —
    `ha-recovery`. 리스 끊김을 세는 것 — `ha-flap`, 끊긴 노드의 전원 끄기와 `node_offline` 알림의 `detail`에 붙는 전원 — `node-fencing`
  - 갱신에 실리는 검사 결과 — `ha-checks`, 부하 요약 — `placement-scoring`
  - 투표 멤버를 고를 때의 3초·10초·30초 문턱(저쪽의 "오프라인"은 리스가 30초 넘게 끊긴 것이고 `status.online`을 쓰지 않는다)과 관찰 노드가 갱신을 리더로 보내는 것 —
    `raft-voters`, 노드 2대의 넘겨받기 — `two-node-failover`
  - 헬스 체크의 과반수·적용 지연(`crates/orbivisor-cluster/src/health.rs`)과 VIP 리스 — `api-availability`, 갱신을 다른 링크로 다시 보내는 것 — `multi-link`
  - 노드가 시작하며 `online`을 `true`로 적는 등록과 노드 목록의 표시 — `nodes`, 합류를 받은 API가 온라인으로 적는 것과 온라인 노드를 빼지 못하는 것 — `cluster-membership`
  - 오프라인 노드의 Task를 끝내는 유예와 원인 코드 `node_offline`(`crates/orbivisor-api/src/janitor.rs`) — `tasks`. 다른 API의 409 `node_offline`은 그 API를 가진 capability
  - 기능을 알리고 협상하는 공통 규칙 — `version-compat`, 유지보수로 둔 대기 노드 — `node-standby`
  - 경보 규칙 만들기와 여러 조건 — `alert-rules`, `for_secs`·되풀이·60초 해제와 알림 보내기의 공통 규칙 — `alerts`, 기본 안전 규칙의 표지와 대상 붙이기 — `alert-defaults`
  - 오프라인 노드의 원인 찾기 — `diagnose`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(낮음): ping으로 볼 때 정상 종료한 노드가 잠시 온라인으로 되돌아간다. 지금 동작 — 노드가 스스로 오프라인으로 적어도 같은 리더의 기억에 남은 마지막 답이 10초 안이면
    다음 감시가 `status.online`을 `true`로 되돌리고, 마지막 답에서 10초가 지나야 다시 오프라인이 된다. 의심하는 까닭 — `Seen`의 주석은 오프라인으로 적힌 노드는 응답해야
    온라인이 된다고 하고, 설계 `2026-11-11-availability-scale-design.md` 14절은 정상 종료한 노드가 되살아나지 않게 한다는 규칙을 리스에만 적었다. ping으로 보는 때가 노드를 하나씩
    다시 시작하는 롤링 업그레이드다. 앵커 — `crates/orbivisor-peer/src/monitor.rs::by_pings`.
  - 의문(낮음): 다시 온라인으로 적힌 노드에는 기다려 주는 시간이 없다. 지금 동작 — 다시 시작한 노드의 등록이나 예비 멤버의 재합류가 `online`을 `true`로 적었는데 이 임기의
    마지막 갱신(없으면 리스로 보기 시작한 때)이 10초를 넘겼으면, 새 갱신이 오기 전에 도는 감시가 곧 오프라인으로 되돌린다. 합류를 받은 API는 Node를 온라인으로 적은 뒤에
    learner로 더하므로(링크를 바꾼 재합류는 뺐다가 더한다) 그 사이의 감시도 구성원이 아니라며 오프라인으로 적는다. 새 갱신이나 답이 오면 온라인이 되므로 잠깐이다. 합류 코드의
    주석은 첫 확인 전에 빠지지 않게 온라인으로 적는다고 한다. 앵커 — `crates/orbivisor-peer/src/monitor.rs::by_leases`, `crates/orbivisor-api/src/cluster.rs::join`,
    `crates/orbivisord/src/bootstrap.rs::register_node`.
  - 의문(낮음): 새 노드가 합류할 때마다 기능을 알리기 전까지 클러스터 전체를 ping으로 본다. 합류하자마자 죽어 등록하지 못한 learner가 있으면 등록하거나 뺄 때까지 이어진다.
    문서는 ping을 롤링 업그레이드로만 설명하고, 투표 멤버 고르기는 그런 learner를 세지 않는데 감시에는 그 예외가 없다. 리스로 돌아오며 10초를 다시 세는 것은 설계 14절이 적은
    의도다. 앵커 — `crates/orbivisor-peer/src/monitor.rs::tick`, `crates/orbivisor-cluster/src/voters.rs::blocking_members`.
  - 의문(낮음): 같은 임기에 과반수를 되찾은 리더는 살아 있는 노드도 새 갱신이 오기 전이면 잠깐 오프라인으로 적고, 그동안 `for_secs`가 0인 `node_offline`이 울릴 수 있다. 기준을 임기마다
    한 번 잡는 것은 설계 14절이 적은 규칙이라 결함 의심으로 두지 않았다. 다만 이 경우를 따로 말한 글은 찾지 못했고, 전원 끄기(`node-fencing`)는 리더 자신의 리스가 새로울 때만 한다.
    앵커 — `crates/orbivisor-peer/src/monitor.rs::by_leases`, `crates/orbivisor-api/src/ha.rs::power_off_due`.
  - 의문(낮음): 울린 노드를 유지보수로 두면 단일 조건 규칙은 알림 없이 경보를 없애고, 여러 조건 규칙은 해제를 알린다. 두 함수의 주석이 저마다 그렇게 적었지만 다르게 둔 까닭을 적은
    글은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::node_offline`, `crates/orbivisor-api/src/alerts/engine.rs::tree_rule`.
