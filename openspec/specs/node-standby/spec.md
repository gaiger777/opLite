# node-standby

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 placement · 계보 계획 93, 101, 123, 194, 195 · 안내서 `docs/guide/energy.md#손으로-대기깨우기`

## Purpose

노드 대기는 노드 하나를 비워 운영체제를 정상 종료해 두었다가 Wake-on-LAN·BMC·PDU 콘센트·명령으로 다시 켜는 기능이다. 관리자는 손으로
대기에 넣거나 깨우고, 깨우기 시험으로 다시 켜지는지 미리 증명한다. 자동으로 끄고 깨우는 DPM도 같은 단계와 같은 Task를 쓴다. 깨우기 방법은 노드마다의
전원 관리 설정에서 읽고, 그 설정을 두고 바꾸는 것은 `node-power-settings`가 다룬다.

## Requirements

### Requirement: 대기와 깨우기는 그 노드의 `node.power`로 한다

API는 `POST /nodes/{key}/standby`·`POST /nodes/{key}/wake`·`POST /nodes/{key}/power-test`에 그 노드의 `node.power`를 요구해야 한다(SHALL).

#### Scenario: 운영자

- **WHEN** 역할 `operator`인 사용자가 대기·깨우기·깨우기 시험을 부른다
- **THEN** 셋 다 403 `forbidden`이다

#### Scenario: 호스트 폴더의 유지보수만 맡았다

- **GIVEN** 사용자가 노드 `n2`가 든 호스트 폴더에서 `node.maintain`만 받았다
- **WHEN** `POST /nodes/n2/standby`를 부른다
- **THEN** 403이다

#### Scenario: 호스트 폴더의 전원을 맡았다

- **GIVEN** 사용자가 그 폴더에서 `node.power`를 받았다
- **WHEN** 폴더 안의 노드를 대기에 넣거나 깨운다
- **THEN** 루트 권한이 없어도 받는다

### Requirement: 모든 노드가 `dpm`을 알릴 때만 재우고 깨운다

API는 `dpm`을 알리지 않은 노드가 하나라도 있으면 대기·깨우기·깨우기 시험을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 기능을 하나도 알리지 않은 노드 `old`가 있다
- **WHEN** `POST /nodes/node2/standby`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 꺼져 있는 노드

- **GIVEN** 꺼진 대기 노드가 마지막에 알린 기능에 `dpm`이 없다
- **WHEN** 다른 노드를 대기에 넣는다
- **THEN** 꺼진 노드도 세어 409 `cluster_upgrading`이다

### Requirement: 손 대기는 DPM과 같은 안전 규칙으로 거절한다

API는 `POST /nodes/{key}/standby`와 `POST /nodes/{key}/power-test`를 DPM의 끄기 판정 함수로 보아, 어긋나면 409 `dpm_refused`와 `details`의
`code`·`detail`로 거절해야 한다(SHALL).

#### Scenario: MDS나 S3 게이트웨이만 맡았다

- **GIVEN** 다른 거절 사유가 없는 `node2`를 Ceph의 `mds`나 `rgw`에만 올렸다
- **WHEN** `POST /nodes/node2/standby?dry_run=true&ignore_limits=true`를 부른다
- **THEN** 409 `dpm_refused`이고 `details.code`는 `ceph`다. 응답 없음 목록 `rgw_down`에 있어도 `rgw`에서 빠지기 전에는 게이트웨이 노드로 센다
- **AND** 이때도 `details.detail`은 `runs Ceph daemons (mon, mgr or OSD)`다. MDS나 게이트웨이는 이 설명에 나오지 않는다

#### Scenario: 거절 코드

- **WHEN** Raft 리더인 노드와 전원 관리 설정이 없는 노드를 차례로 대기에 넣는다
- **THEN** 둘 다 409 `dpm_refused`이고 `details.code`는 `leader`, `no_wake`다

#### Scenario: 한 번에 한 노드

- **GIVEN** `node2`가 `evacuating`이다
- **WHEN** `node3`을 대기에 넣는다
- **THEN** 409이고 `details.code`는 `busy`, `details.detail`에 `one node changes at a time`이 있다

#### Scenario: 판정만 본다

- **WHEN** 끌 수 있는 노드에 `POST /nodes/node2/standby?dry_run=true`를 부른다
- **THEN** 200이고 답은 `node`와, 옮길 VM 수 `moves`·끈 뒤의 `readiness_after`·`reasons`를 담은 `plan`이다
- **AND** 단계는 `active` 그대로이고 유지보수도 켜지지 않는다
- **AND** 끌 수 없으면 `dry_run`이어도 409다

#### Scenario: 그사이 단계가 바뀌었다

- **GIVEN** 판정을 지난 뒤 다른 요청이 먼저 그 노드의 단계를 `evacuating`으로 바꿨다
- **WHEN** 대기를 시작한다
- **THEN** 409 `dpm_refused`이고 까닭은 `node "node2" is no longer active`이며 `details`는 없다

### Requirement: 손 대기는 깨우기 시험 안 됨과 한도만 넘을 수 있다

API는 손 대기에서 깨우기 시험을 지나지 않은 것을 거절 까닭으로 보지 않고, `ignore_limits=true`일 때만 켜 둘 최소 노드·조절·허용 창을 넘으며,
그 밖의 규칙은 넘지 못하게 해야 한다(SHALL).

#### Scenario: 켜 둘 최소 노드

- **GIVEN** 노드가 셋이고 `min_on_hosts`가 기본값 3이며, `node2`는 깨우기 시험을 지난 적이 없다
- **WHEN** `node2`를 대기에 넣고, 이어서 `ignore_limits=true`로 다시 부른다
- **THEN** 처음은 409이고 `details.code`가 `min_hosts`이며 다음은 받는다

#### Scenario: 넘지 못하는 규칙

- **WHEN** 노드 로컬 디스크를 쓰는 VM이 있는 노드나 투표 멤버에 `ignore_limits=true`로 부른다
- **THEN** 409이고 `details.code`는 `local_disks`, `voter`다

#### Scenario: DPM에서 뺀 노드와 깨우기에 실패했던 노드

- **WHEN** `dpm`이 `exclude`인 노드나 24시간 안에 깨우기에 실패한 노드에 `ignore_limits=true`로 부른다
- **THEN** 409이고 `details.code`는 `excluded`, `wake_failed`다

### Requirement: 대기는 유지보수로 두고 비운 뒤에 끈다

API는 대기 요청을 받으면 단계를 `evacuating`으로 쓰고 노드를 유지보수로 바꾸어 `node-drain` Task를 202로 돌려주고, 리더는 그 Task가 성공하고
노드에 도는 VM이 없을 때만 단계를 `powering_off`로 옮기며 그 노드에 `node-standby` Task를 만들어야 한다(SHALL).

#### Scenario: 비우기를 시작한다

- **WHEN** `POST /nodes/node2/standby?ignore_limits=true`를 부른다
- **THEN** 202이고 답의 `spec.op.kind`는 `node-drain`이다
- **AND** 단계는 `evacuating`, `status.task`는 그 Task, `maintenance_by_power`는 `true`이고 노드는 유지보수다

#### Scenario: 비우기가 끝났다

- **GIVEN** `node-drain`이 `succeeded`이고 도는 VM이 0이다
- **WHEN** 리더가 다음 회차를 돈다
- **THEN** 단계는 `powering_off`이고 `status.task`는 `node2`에서 돌 `node-standby`다

#### Scenario: 아직 도는 VM이 있다

- **GIVEN** `node-drain`이 `succeeded`인데 그 노드에서 끄는 중인 VM이 하나 있다
- **WHEN** 리더가 다음 회차를 돈다
- **THEN** 단계는 `evacuating` 그대로다

### Requirement: 끄지 못한 노드는 `active`로 되돌린다

리더는 비우기가 실패하거나, 비우는 중에 유지보수가 풀리거나, `node-standby`가 실패하거나, `powering_off`로 10분이 지나도 노드가 온라인이면
단계를 `active`로 되돌리고 전원 관리가 켠 유지보수를 풀며 까닭을 `last_error`에 남겨야 한다(SHALL).

#### Scenario: 비우기가 실패했다

- **WHEN** `node-drain`이 `1 VM(s) were not moved`로 실패한다
- **THEN** 단계는 `active`이고 `last_error`는 `evacuation failed: 1 VM(s) were not moved`다

#### Scenario: 사람이 유지보수를 껐다

- **WHEN** `evacuating`인 노드의 유지보수를 끈다
- **THEN** 단계는 `active`이고 `last_error`는 `maintenance was turned off by hand; evacuation cancelled`다

#### Scenario: 노드가 꺼지지 않는다

- **GIVEN** `node-standby`는 성공했는데 노드가 계속 온라인이다
- **WHEN** `powering_off`가 된 지 600초가 지난다
- **THEN** 단계는 `active`이고 `last_error`는 `the node did not power off within 10 minutes`다

#### Scenario: 끄기 전에 orbivisord가 다시 떴다

- **WHEN** 끌 노드의 orbivisord가 `node-standby`를 돌리다 다시 뜬다
- **THEN** Task는 `interrupted: orbivisord restarted`로 시작하는 오류로 실패한다
- **AND** 단계는 `active`이고 `last_error`는 `the node refused to power off:`로 시작한다

#### Scenario: 비우기를 시작하지 못했다

- **WHEN** 단계를 `evacuating`으로 쓴 뒤 비우기가 거절된다
- **THEN** 답은 비우기가 거절한 상태와 코드 그대로다
- **AND** 단계는 `active`이고 `last_error`는 `cannot start the evacuation:`으로 시작한다

### Requirement: 끌 노드가 스스로 확인하고 WoL을 켠 뒤에 끈다

노드는 `node-standby` Task에서 자기 단계가 `powering_off`이고, 유지보수이며, 도는 VM·들어오는 마이그레이션·다른 끝나지 않은 Task가 없고, `wol`
방법마다 그 포트에 Wake-on-LAN을 켠 때만 성공을 기록한 다음 `systemctl poweroff`로 운영체제를 정상 종료해야 한다(SHALL).

#### Scenario: 다 되었다

- **GIVEN** 단계가 `powering_off`이고 유지보수이며 빈 노드의 깨우기 방법이 포트 `eno1`의 `wol`이다
- **WHEN** 노드가 `node-standby`를 돌린다
- **THEN** `ethtool -s eno1 wol g`를 부르고, Task를 `succeeded`로 쓴 뒤 운영체제를 끈다

#### Scenario: 확인에 걸린다

- **WHEN** 단계가 `active`이거나, 유지보수가 아니거나, VM `db`와 `web-1`이 아직 돈다
- **THEN** Task는 실패하고 오류는 차례로 `the node is active, not powering_off`, `the node is not in maintenance`,
  `2 VM(s) still run here: db, web-1`이며 노드는 꺼지지 않는다

#### Scenario: WoL을 켜지 못한다

- **WHEN** `ethtool`이 실패하거나, `iface`가 없는 `wol`의 `mac`을 가진 포트가 노드에 없다
- **THEN** Task는 실패하고 노드는 꺼지지 않는다

#### Scenario: 단계보다 Task가 먼저 보인다

- **GIVEN** 노드가 Task를 보았는데 자기 단계가 아직 `evacuating`이다
- **WHEN** 10초 안에 단계가 `powering_off`가 된다
- **THEN** 거절하지 않고 이어서 끈다

### Requirement: 꺼진 것을 본 뒤에 대기로 옮긴다

리더는 `powering_off`인 노드가 오프라인이 되고 BMC가 켜져 있다고 답하지 않을 때만 단계를 `standby`로 옮기고 대기 기록을 하나 더해야
한다(SHALL).

#### Scenario: 노드가 꺼졌다

- **GIVEN** 노드의 리스가 끊겨 오프라인이다
- **WHEN** BMC가 꺼짐이라고 답하거나 읽을 BMC가 없다
- **THEN** 단계는 `standby`이고 `cycles`에 `off_at`만 있는 기록이 하나 는다

#### Scenario: BMC가 아직 켜짐이라고 한다

- **WHEN** 오프라인인 노드의 BMC가 켜짐이라고 답한다
- **THEN** 단계는 `powering_off` 그대로이고 리더는 30초마다 BMC를 다시 읽는다

#### Scenario: BMC를 읽지 못한다

- **GIVEN** 노드가 오프라인이다
- **WHEN** BMC 읽기가 실패하거나 15초를 넘긴다
- **THEN** 켜짐이라는 답이 아니므로 단계는 `standby`다

### Requirement: 켜진 노드는 `active`로 돌리고 전원 관리가 켠 유지보수를 푼다

리더는 대기 노드를 유지보수 그대로 두고, `standby`·`waking`·`wake_failed`인 노드가 온라인이 되면 누가 켰든 단계를 `active`로 옮기며
`maintenance_by_power`일 때만 유지보수를 풀어야 한다(SHALL).

#### Scenario: 깨운 노드가 돌아왔다

- **GIVEN** 전원 관리가 유지보수를 켜고 재운 `node2`가 `waking`이다
- **WHEN** `node2`가 온라인이 된다
- **THEN** 단계는 `active`, `maintenance_by_power`는 `false`이고 노드의 유지보수가 꺼진다

#### Scenario: 사람이 전원 단추로 켰다

- **GIVEN** 노드가 `standby`다
- **WHEN** 깨우기 요청 없이 온라인이 된다
- **THEN** 단계는 `active`이고 열린 대기 기록에 `on_at`이 적히며 `method`는 비어 있다

#### Scenario: 대기 중에 유지보수를 끈다

- **WHEN** 꺼져 있는 `standby` 노드의 유지보수를 사람이 끈다
- **THEN** 단계는 `standby` 그대로다

### Requirement: PDU로 깨울 노드는 대기에 들어간 뒤 콘센트를 끈다

리더는 깨우기 방법에 `pdu`가 있는 노드가 `standby`가 되면 매핑한 콘센트를 끄고, 끄지 못하면 단계는 그대로 두고 감사에 까닭을 남겨야
한다(SHALL).

#### Scenario: 대기에 들어갔다

- **GIVEN** 노드의 콘센트가 `rack1-a/1`이고 노드가 꺼져 대기 전력만 쓴다
- **WHEN** 단계가 `standby`가 된다
- **THEN** 콘센트를 끄고 감사 `pdu.outlet`에 `dpm: rack1-a/1 off (node svc04)` 꼴로 남긴다

#### Scenario: 끌 수 없다

- **WHEN** 콘센트가 아직 302 W를 써서 잠금 확인에 걸린다
- **THEN** 콘센트를 끄지 않고 감사 `pdu.outlet`에 `outlets left on (…)`을 남기며 단계는 `standby`다
- **AND** 다시 끄지 않고, 뒤에 `pdu`로 깨울 때 끄고 켠다

### Requirement: 깨우기는 대기나 깨우기 실패 노드를 첫 방법부터 켠다

API는 `POST /nodes/{key}/wake`를 단계가 `standby`나 `wake_failed`일 때만 받아 단계를 `waking`으로 바꾸고 `wake`의 첫 방법으로 깨워 그 시도의
Task를 202로 돌려줘야 한다(SHALL).

#### Scenario: 대기 노드를 깨운다

- **WHEN** 단계가 `standby`이고 첫 방법이 `bmc`인 노드를 깨운다
- **THEN** 202이고 답의 `spec.op.kind`는 `node-wake`, `spec.op.method`는 `bmc`이며 단계는 `waking`이다

#### Scenario: 깨우기에 실패한 노드를 다시 깨운다

- **GIVEN** 둘째 방법까지 실패해 단계가 `wake_failed`다
- **WHEN** 다시 깨운다
- **THEN** 202이고 첫 방법부터 다시 한다

#### Scenario: 켜진 노드

- **WHEN** 단계가 `active`인 노드를 깨운다
- **THEN** 409 `node_not_standby`다

#### Scenario: 설정이 없는 노드

- **WHEN** 전원 관리 설정이 없는 노드를 깨운다
- **THEN** 404 `not_found`다

### Requirement: WoL은 같은 서브넷의 켜진 노드가 보낸다

깨우는 노드는 `wol` 방법에서 깨울 포트와 같은 서브넷에 주소가 있고 `dpm`을 알리며 위트니스가 아닌 온라인 노드를, IPv4가 겹치는 노드에서 먼저 찾고
없으면 IPv6에서 찾되 각각 리더 먼저, 다음은 이름 순으로 골라 `node-wake` Task를 만들고, 그 노드는 매직 패킷을 UDP 9번으로 1초 간격으로 3번 보내야
한다(SHALL).

#### Scenario: 보낼 노드가 있다

- **GIVEN** 대기 노드 `node2`의 포트 주소가 `10.0.0.12/24`이고 켜진 `node3`의 `eno1`이 `10.0.0.13/24`다
- **WHEN** `node2`를 `wol`로 깨운다
- **THEN** `node-wake`의 `spec.node`는 `node3`이고 `spec.op.wol`은 `iface`가 `eno1`, `address`가 `10.0.0.255`다
- **AND** `node3`은 102바이트(FF 여섯 뒤에 MAC 열여섯 번) 패킷을 보낸다

#### Scenario: IPv6만 겹친다

- **WHEN** 같은 IPv4 서브넷의 노드가 없고 같은 IPv6 서브넷(링크 로컬은 뺀다)의 노드가 있다
- **THEN** 그 노드가 `ff02::1`로 보낸다
- **AND** IPv4가 겹치는 노드가 있으면 IPv6만 겹치는 리더보다 그 노드가 먼저다

#### Scenario: 보낼 노드가 없다

- **WHEN** 같은 서브넷의 켜진 노드가 없거나 위트니스뿐이다
- **THEN** 깨우기는 202이고 Task는 처음부터 `failed`이며 오류에 `no awake node shares a subnet with`가 있다

### Requirement: BMC 깨우기는 강제 차단의 계정을 먼저 쓴다

깨우는 노드는 `bmc` 방법에서 강제 차단의 첫 Redfish·IPMI 방법으로 전원을 켜고, 그런 방법이 없을 때만 하드웨어 감시의 BMC 설정을 써야
한다(SHALL).

#### Scenario: 둘 다 있다

- **GIVEN** 강제 차단의 Redfish와, 주소가 다른 하드웨어 감시의 Redfish가 함께 있다
- **WHEN** 노드를 깨운다
- **THEN** 강제 차단의 BMC만 `ResetType` `On`을 받는다

#### Scenario: `On`을 모르는 BMC

- **WHEN** Redfish BMC가 허용하는 값에 `On`이 없고 `PushPowerButton`이 있다
- **THEN** `PushPowerButton`을 보내고, 둘 다 없으면 아무것도 보내지 않고 `the BMC allows neither On nor PushPowerButton`으로 실패한다

#### Scenario: IPMI로 켠다

- **GIVEN** 강제 차단의 첫 방법이 IPMI다
- **WHEN** 노드를 깨운다
- **THEN** `ipmitool`의 `chassis power on`으로 켠다

### Requirement: 매직 패킷이 아닌 깨우기 시도는 끝난 기록 Task로 남긴다

깨우는 노드는 `bmc`·`command`·`pdu` 방법의 시도를 스스로 한 뒤, 그 결과를 이미 `succeeded`나 `failed`로 끝난 `node-wake` Task로 남겨야
한다(SHALL).

#### Scenario: BMC가 받았다

- **WHEN** BMC가 켜기를 받는다
- **THEN** 답의 Task는 `status.state`가 `succeeded`이고 단계는 노드가 돌아올 때까지 `waking`이다

#### Scenario: 명령이 실패했다

- **GIVEN** `command` 방법의 `on`이 0이 아닌 값으로 끝난다
- **WHEN** 그 방법으로 깨운다
- **THEN** 기록 Task는 `failed`다

#### Scenario: PDU 콘센트

- **WHEN** 꺼진 노드를 `pdu`로 깨운다
- **THEN** 콘센트를 끄고 5초 뒤 켠 결과가 `spec.op.method`가 `pdu`인 Task로 남는다
- **AND** 노드가 온라인이면 콘센트를 건드리지 않고 실패로 남긴다

### Requirement: 깨우기는 방법마다 5분, 모두 15분까지 한다

리더는 `waking`인 노드가 돌아오지 않으면 시도가 실패한 때는 곧, 아니면 방법마다 300초 뒤에 다음 방법으로 넘어가고, 방법이 다 되거나 시작한 지
900초가 지나면 단계를 `wake_failed`로 옮겨야 한다(SHALL).

#### Scenario: 답이 없다

- **GIVEN** 방법이 `wol`, `bmc` 둘이다
- **WHEN** 300초가 지나도 노드가 오프라인이다
- **THEN** `wake_try.index`가 1이 되고 둘째 방법으로 깨운다
- **AND** 600초에도 오프라인이면 `wake_failed`이고 `wake_failed_at`이 적힌다

#### Scenario: 방법이 하나다

- **GIVEN** 방법이 `bmc` 하나이고 BMC는 켜기를 받았다
- **WHEN** 300초가 지나도 노드가 오프라인이다
- **THEN** 단계는 `wake_failed`다

#### Scenario: 시도가 실패했다

- **WHEN** 첫 방법의 `node-wake`가 실패한다
- **THEN** 300초를 기다리지 않고 다음 방법으로 깨운다
- **AND** 매직 패킷을 보내던 노드의 orbivisord가 다시 떠 Task가 `interrupted:`로 실패한 때도 같다
- **AND** 마지막 방법도 실패하면 `wake_failed`이고 `last_error`는 `every wake method failed; the last:`로 시작한다

#### Scenario: 방법이 셋이다

- **WHEN** 세 방법이 모두 5분씩 기다려 시작한 지 900초가 된다
- **THEN** `wake_failed`이고 `last_error`는 `the node did not come back within 15 minutes`다

### Requirement: 깨어난 방법과 걸린 시간을 적는다

리더는 깨운 노드가 온라인이 되면 그때 쓰던 방법과 깨우기를 시작한 뒤 걸린 초를 `wake_verified`에 적어야 한다(SHALL).

#### Scenario: 둘째 방법에서 깨어났다

- **GIVEN** 첫 방법이 300초를 넘겨 `bmc`로 넘어갔다
- **WHEN** 깨우기를 시작한 지 400초에 온라인이 된다
- **THEN** `wake_verified`는 `method`가 `bmc`, `secs`가 400이다
- **AND** 깨우기 시험이 아니어도 적는다

#### Scenario: 깨우기에 실패했다

- **GIVEN** 앞서 깨어난 기록이 있다
- **WHEN** 이번 깨우기가 `wake_failed`로 끝난다
- **THEN** `wake_verified`는 앞 기록 그대로다

### Requirement: 깨우기 시험은 대기에 넣고 정한 시간 뒤 스스로 깨운다

API는 `POST /nodes/{key}/power-test`를 받으면 손 대기와 같이 노드를 비우고, 리더는 `standby`가 된 지 `wake_after_secs`(1~3600, 기본 60)초 뒤에
그 노드를 깨워야 한다(SHALL).

#### Scenario: 시험을 지났다

- **WHEN** `POST /nodes/node2/power-test?wake_after_secs=30&ignore_limits=true`를 부른다
- **THEN** 202이고 답은 `node-drain` Task이며 `status.test_wake_after_secs`는 30이다
- **AND** `standby`가 된 지 10초에는 그대로이고 31초에는 `waking`이다
- **AND** 노드가 돌아오면 `wake_verified`가 적히고 `test_wake_after_secs`는 지워진다

#### Scenario: 범위를 벗어난 기다림

- **WHEN** `wake_after_secs`를 0이나 3601로 부른다
- **THEN** 400이다

#### Scenario: 시험에 실패했다

- **WHEN** 비우기가 실패하거나 노드가 깨어나지 않는다
- **THEN** 단계는 `active`나 `wake_failed`이고 `test_wake_after_secs`는 지워진다

### Requirement: 최근 대기 50번과 아낀 전력량을 남긴다

리더는 노드마다 대기에 들어간 때·깨어난 때·깨운 방법을 `cycles`에 최근 50개까지 남기고, 깨어난 기록에 대기 시간 × (유휴 W − `standby_w`)를
`saved_wh`로 적어야 한다(SHALL).

#### Scenario: 아낀 전력량

- **GIVEN** 유휴 전력이 150 W이고 `standby_w`가 10이다
- **WHEN** 두 시간 자고 깨어난다
- **THEN** `saved_wh`는 280이고, `standby_w`가 없으면 300이다
- **AND** 유휴 전력을 모르면 `saved_wh`가 없고 `standby_w`가 유휴 전력보다 크면 0이다

#### Scenario: 쉰한 번째

- **WHEN** 기록이 50개인 노드가 다시 대기에 들어간다
- **THEN** 가장 오래된 기록이 빠진다

### Requirement: 대기와 깨우기의 차례는 리더가 바뀌어도 이어진다

모든 노드는 단계·시작한 때·Task를 클러스터 상태에 두고, 리더인 노드만 상태가 바뀌면 2초 안에, 아니어도 30초마다 다음 단계를 밀어야 한다(SHALL).

#### Scenario: 비우는 중에 리더가 바뀐다

- **GIVEN** `node2`가 `evacuating`이고 `node-drain`이 돈다
- **WHEN** 다른 노드가 리더가 된다
- **THEN** 새 리더는 같은 `node-drain` Task로 이어 간다
- **AND** 옛 리더는 더 밀지 않는다

#### Scenario: DPM이 꺼져 있다

- **GIVEN** DPM 모드가 `off`다
- **WHEN** 손으로 노드를 대기에 넣는다
- **THEN** 리더는 같은 차례로 끝까지 민다

#### Scenario: 복구 보류 중이다

- **GIVEN** 상태 백업에서 되살린 클러스터가 복구 보류 중이다
- **WHEN** 단계가 `active`가 아닌 노드가 있다
- **THEN** 리더는 보류가 풀릴 때까지 단계를 밀지 않는다

### Requirement: 깨우지 못한 노드와 켜졌는데 들어오지 않는 노드를 알린다

리더는 경보 조건 `node_wake_failed`를 단계가 `wake_failed`인 노드와, `standby`인데 BMC가 켜졌다고 처음 답한 지 900초가 지나도록 오프라인인
노드에 참으로 평가해야 한다(SHALL).

#### Scenario: 깨우기에 실패했다

- **GIVEN** `node2`는 `wake_failed`, `node3`은 `standby`이고 둘 다 오프라인이다
- **WHEN** 모든 노드에 거는 `node_wake_failed` 규칙을 평가한다
- **THEN** `node2`만 울리고 까닭은 `Node node2 did not wake:` 뒤에 `last_error`다
- **AND** `node2`가 `active`가 되면 풀린다

#### Scenario: 켜졌는데 들어오지 않는다

- **GIVEN** 대기 노드의 BMC를 리더가 5분마다 읽는다
- **WHEN** BMC가 켜짐이라고 답한 지 900초가 지나도 노드가 오프라인이다
- **THEN** 울리고 까닭은 `Node node2 powered on but did not join`이다
- **AND** 그사이 BMC가 켜짐이 아닌 답을 하거나, BMC를 읽지 못하거나, 리더가 바뀌면 시간을 처음부터 다시 센다

### Requirement: 리더의 지표가 대기 노드를 보인다

리더는 `GET /metrics`에 전원 관리 설정이 있는 노드마다 `orbivisor_node_standby`를 내어, 단계가 `standby`나 `wake_failed`면 1, 아니면 0이어야
한다(SHALL).

#### Scenario: 두 노드

- **GIVEN** `node2`는 `standby`, `node3`은 `active`이고 둘 다 전원 관리 설정이 있다
- **WHEN** 리더의 `GET /metrics`를 읽는다
- **THEN** `orbivisor_node_standby{node="node2"} 1`과 `orbivisor_node_standby{node="node3"} 0`이 있다

#### Scenario: 리더가 아니다

- **WHEN** 리더가 아닌 노드의 `GET /metrics`를 읽거나, 전원 관리 설정을 둔 노드가 없다
- **THEN** `orbivisor_node_standby`의 값이 없다

### Requirement: 단계가 바뀐 것을 시스템 감사로 남긴다

노드는 대기의 비우기를 시작한 때와, 전원 관리자가 비우기를 되돌린 때를 빼고 단계가 `standby`·`waking`·`active`·`wake_failed`로 넘어간 때마다 대상이 그
노드인 시스템 감사를 `power.standby`나 `power.wake`로 남기고, 글의 앞에 시작한 쪽(`manual`·`dpm`)을 적어야 한다(SHALL).

#### Scenario: 손으로 재우고 깨운다

- **WHEN** 관리자가 노드를 대기에 넣고 깨워 노드가 돌아온다
- **THEN** `power.standby`에 `manual: standby started (evacuating)`, `manual: in standby`, `power.wake`에 `manual: waking`,
  `manual: active (back)`이 차례로 남는다
- **AND** 깨우기 시험이면 첫 글은 `manual: power test started (evacuating)`이다

#### Scenario: 비우기가 실패해 돌아왔다

- **WHEN** 비우기가 실패해 `active`가 된다
- **THEN** `power.standby`에 `manual: active (evacuation failed: …)`가 남는다

#### Scenario: 비우기를 시작하지 못했다

- **WHEN** 비우기가 거절되어 대기 요청이 실패한다
- **THEN** `power.standby`에는 아무 줄도 남지 않는다

### Requirement: CLI는 대기·깨우기·시험을 시작하고 기다리지 않는다

CLI는 `node standby`, `node wake`, `node power-test`로 요청을 보내 돌려받은 Task의 id를 보이고 끝내며, `node wake --all`이면 `standby`와
`wake_failed`인 노드를 차례로 모두 깨워야 한다(SHALL).

#### Scenario: 대기에 넣는다

- **WHEN** `orbivisorctl node standby svc02`를 실행한다
- **THEN** `node svc02: evacuating before standby (task …)`를 보이고 끝난다
- **AND** `--dry-run`이면 `node svc02: can go to standby (3 VM moves)`와 까닭마다 `note:` 줄을 보인다

#### Scenario: 모두 깨운다

- **GIVEN** `svc02`는 `standby`, `svc03`은 `active`, `svc04`는 `wake_failed`다
- **WHEN** `orbivisorctl node wake --all`을 실행한다
- **THEN** `svc02`와 `svc04`만 깨운다
- **AND** 깨울 노드가 없으면 `no node is in standby`를 보인다
- **AND** 노드 이름과 `--all`을 함께 주거나 둘 다 빼면 요청을 보내지 않고, `--json`이면 Task의 배열을 보인다

#### Scenario: 첫 시도가 실패했다

- **WHEN** 깨우기 답의 Task가 `failed`다
- **THEN** `wake attempt failed:`와 까닭, `trying the next method`를 보인다

#### Scenario: 깨우기 시험을 시작한다

- **WHEN** `orbivisorctl node power-test svc02`를 실행한다
- **THEN** `node svc02: power test started`로 시작하는 줄에 Task의 id를 보이고 끝난다

### Requirement: 웹은 저장한 설정으로만 깨우기를 시험한다

웹의 전원 관리 대화상자는 고친 것이 없고 노드가 온라인이며 단계가 `active`일 때만 깨우기 시험을 열고, 확인을 받은 뒤 60초의 시험을
보내야 한다(SHALL).

#### Scenario: 시험을 시작한다

- **WHEN** 관리자가 깨우기 시험을 누르고 노드를 비우고 끈다는 알림에서 시작을 누른다
- **THEN** `wake_after_secs=60`으로 시험을 보내고, 새 `wake_verified`가 오면 깨운 방법과 걸린 초를 보인다

#### Scenario: 시험할 수 없다

- **WHEN** 저장하지 않은 고친 칸이 있거나, 노드가 오프라인이거나, 단계가 `active`가 아니다
- **THEN** 깨우기 시험 단추가 잠겨 있다

### Requirement: 웹은 대기 노드를 장애와 다르게 보인다

웹은 단계가 `standby`인 노드를 노드 목록과 인프라 맵에서 오프라인이 아니라 대기로 보이고, 노드 상세의 띠에서 `standby`·`wake_failed`이면 그
노드의 `node.power`가 있는 사람에게만 깨우기 단추를 보여야 한다(SHALL).

#### Scenario: 인프라 맵

- **GIVEN** 꺼진 `n2`는 대기이고 꺼진 `n3`은 단계가 없다
- **WHEN** 인프라 맵을 그린다
- **THEN** `n2`는 대기로, `n3`은 오프라인으로 표시한다

#### Scenario: 노드 상세의 띠

- **GIVEN** DPM이 3시간 12분 전에 재운 노드다
- **WHEN** `node.power`가 있는 사람이 노드 상세를 열어 깨우기를 누른다
- **THEN** 띠에 시작한 쪽과 지난 시간이 있고 `POST /nodes/{key}/wake`를 보낸다

#### Scenario: 권한이 없다

- **WHEN** `node.power`가 없는 사람이 깨우기에 실패한 노드를 연다
- **THEN** 띠와 `last_error`는 보이고 단추는 없다

#### Scenario: 노드 목록

- **WHEN** 단계가 `standby`나 `waking`인 노드와 `evacuating`·`powering_off`·`wake_failed`인 노드를 목록에서 본다
- **THEN** 앞의 둘은 오프라인 칩 대신 단계 칩만, 뒤의 셋은 온라인·유지보수·오프라인 같은 노드 상태 칩 옆에 단계 칩을 더해 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 대기와 깨우기는 그 노드의 `node.power`로 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-types/src/authz.rs::NodePower` | `crates/orbivisor-api/tests/node_power.rs::power_settings_are_kept_per_node_for_admins` | 시험 |
| 모든 노드가 `dpm`을 알릴 때만 재우고 깨운다 | `crates/orbivisor-api/src/node_power.rs::standby_node`, `crates/orbivisor-api/src/node_power.rs::wake_node`, `crates/orbivisor-api/src/node_power.rs::power_test_node`, `crates/orbivisor-api/src/cluster.rs::missing_feature` | `crates/orbivisor-api/tests/node_power.rs::old_nodes_block_power_settings` | 시험 |
| 손 대기는 DPM과 같은 안전 규칙으로 거절한다 | `crates/orbivisor-api/src/node_power.rs::judge`, `crates/orbivisor-api/src/node_power.rs::refused`, `crates/orbivisor-types/src/dpm.rs::judge_off` `crates/orbivisor-api/src/node_power.rs::collect` `crates/orbivisor-types/src/dpm.rs::cheap_rules` | `crates/orbivisor-api/tests/node_power.rs::manual_standby_is_judged_like_dpm`, `crates/orbivisor-types/src/dpm/tests.rs::manual_standby_is_one_node_at_a_time` `crates/orbivisor-api/tests/node_power.rs::power_management_keeps_gateway_and_mds_nodes_on` | 시험 |
| 손 대기는 깨우기 시험 안 됨과 한도만 넘을 수 있다 | `crates/orbivisor-types/src/dpm.rs::cheap_rules`, `crates/orbivisor-api/src/node_power.rs::judge` | `crates/orbivisor-types/src/dpm/tests.rs::manual_standby_skips_the_wake_test_and_optionally_the_limits` | 시험 |
| 대기는 유지보수로 두고 비운 뒤에 끈다 | `crates/orbivisor-api/src/node_power.rs::begin_standby`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with`, `crates/orbivisor-types/src/dpm.rs::advance` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc`, `crates/orbivisor-types/src/dpm/tests.rs::advance_table` | 시험 (실기 미확인) |
| 끄지 못한 노드는 `active`로 되돌린다 | `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with`, `crates/orbivisor-api/src/node_power.rs::begin_standby` | `crates/orbivisor-types/src/dpm/tests.rs::advance_table` | 시험 (실기 미확인) |
| 끌 노드가 스스로 확인하고 WoL을 켠 뒤에 끈다 | `crates/orbivisor-api/src/tasks/power.rs::standby`, `crates/orbivisor-types/src/dpm.rs::standby_check`, `crates/orbivisor-types/src/dpm.rs::wol_port`, `crates/orbivisor-driver/src/wake.rs::CommandHostPower` | `crates/orbivisor-api/tests/node_power.rs::the_standby_task_checks_enables_wol_and_powers_off`, `crates/orbivisor-api/tests/node_power.rs::the_standby_task_waits_for_powering_off_after_evacuating`, `crates/orbivisor-types/src/dpm/tests.rs::standby_check_refuses_when_the_node_is_not_ready` | 시험 (실기 미확인) |
| 꺼진 것을 본 뒤에 대기로 옮긴다 | `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisor-api/src/power_manager.rs::sequence`, `crates/orbivisor-api/src/power_manager.rs::read_bmc` | `crates/orbivisor-types/src/dpm/tests.rs::advance_table` | 시험 (실기 미확인) |
| 켜진 노드는 `active`로 돌리고 전원 관리가 켠 유지보수를 푼다 | `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with`, `crates/orbivisor-api/src/drain.rs::set_maintenance_to` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc`, `crates/orbivisor-types/src/dpm/tests.rs::advance_table` | 시험 (실기 미확인) |
| PDU로 깨울 노드는 대기에 들어간 뒤 콘센트를 끈다 | `crates/orbivisor-api/src/node_power.rs::power_sequence_with`, `crates/orbivisor-api/src/pdu/mod.rs::switch_node` | — | 코드 (실기 미확인) |
| 깨우기는 대기나 깨우기 실패 노드를 첫 방법부터 켠다 | `crates/orbivisor-api/src/node_power.rs::wake_node`, `crates/orbivisor-api/src/node_power.rs::begin_wake` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc`, `crates/orbivisor-api/tests/node_power.rs::manual_standby_is_judged_like_dpm` | 시험 (실기 미확인) |
| WoL은 같은 서브넷의 켜진 노드가 보낸다 | `crates/orbivisor-types/src/dpm.rs::wake_sender`, `crates/orbivisor-api/src/node_power.rs::wol_route`, `crates/orbivisor-api/src/tasks/power.rs::wake`, `crates/orbivisor-driver/src/wake.rs::UdpWakeSender` | `crates/orbivisor-api/tests/node_power.rs::wol_wakes_from_a_node_on_the_same_subnet`, `crates/orbivisor-types/src/dpm/tests.rs::the_sender_shares_the_subnet_leader_first`, `crates/orbivisor-api/tests/node_power.rs::the_wake_task_sends_the_magic_packet`, `crates/orbivisor-driver/src/wake.rs::the_udp_sender_sends_the_magic_packet_repeatedly` | 시험 (실기 미확인) |
| BMC 깨우기는 강제 차단의 계정을 먼저 쓴다 | `crates/orbivisor-api/src/node_power.rs::bmc_method`, `crates/orbivisor-api/src/power_fence.rs::redfish_on`, `crates/orbivisor-api/src/power_fence.rs::Fencer` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc`, `crates/orbivisor-api/tests/power_fence.rs::redfish_powers_on_with_on_or_the_power_button`, `crates/orbivisor-api/tests/power_fence.rs::ipmi_powers_the_node_on` | 시험 (실기 미확인) |
| 매직 패킷이 아닌 깨우기 시도는 끝난 기록 Task로 남긴다 | `crates/orbivisor-api/src/node_power.rs::attempt`, `crates/orbivisor-api/src/node_power.rs::record` | `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc`, `crates/orbivisor-api/tests/node_power.rs::wol_wakes_from_a_node_on_the_same_subnet` | 시험 (실기 미확인) |
| 깨우기는 방법마다 5분, 모두 15분까지 한다 | `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with` | `crates/orbivisor-types/src/dpm/tests.rs::waking_tries_each_method_for_five_minutes_then_fails_after_fifteen`, `crates/orbivisor-api/tests/node_power.rs::wol_wakes_from_a_node_on_the_same_subnet` | 시험 (실기 미확인) |
| 깨어난 방법과 걸린 시간을 적는다 | `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with` | `crates/orbivisor-types/src/dpm/tests.rs::waking_tries_each_method_for_five_minutes_then_fails_after_fifteen`, `crates/orbivisor-api/tests/node_power.rs::a_node_goes_to_standby_and_wakes_by_bmc` | 시험 (실기 미확인) |
| 깨우기 시험은 대기에 넣고 정한 시간 뒤 스스로 깨운다 | `crates/orbivisor-api/src/node_power.rs::power_test_node`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with` | `crates/orbivisor-api/tests/node_power.rs::a_power_test_wakes_the_node_and_records_it`, `crates/orbivisor-types/src/dpm/tests.rs::the_power_test_mark_lasts_until_the_node_is_back` | 시험 (실기 미확인) |
| 최근 대기 50번과 아낀 전력량을 남긴다 | `crates/orbivisor-types/src/dpm.rs::push_cycle`, `crates/orbivisor-types/src/dpm.rs::saved_wh`, `crates/orbivisor-types/src/dpm.rs::fill_saved` | `crates/orbivisor-types/src/dpm/tests.rs::cycles_keep_the_last_fifty`, `crates/orbivisor-types/src/dpm/tests.rs::saved_wh_counts_idle_minus_standby_watts` | 시험 |
| 대기와 깨우기의 차례는 리더가 바뀌어도 이어진다 | `crates/orbivisor-api/src/power_manager.rs::run`, `crates/orbivisor-api/src/power_manager.rs::tick_once`, `crates/orbivisor-api/src/power_manager.rs::sequence` | `crates/orbivisor-api/tests/dpm.rs::a_new_leader_continues_or_reverts_an_evacuation` | 시험 |
| 깨우지 못한 노드와 켜졌는데 들어오지 않는 노드를 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::wake_failed_findings`, `crates/orbivisor-api/src/power_manager.rs::sequence` | `crates/orbivisor-api/tests/alerts.rs::a_node_that_failed_to_wake_raises_node_wake_failed`, `crates/orbivisor-api/tests/dpm.rs::the_bmc_of_a_standby_node_is_read_every_five_minutes` | 시험 (실기 미확인) |
| 리더의 지표가 대기 노드를 보인다 | `crates/orbivisor-api/src/prometheus.rs::standby_nodes` | — | 코드 |
| 단계가 바뀐 것을 시스템 감사로 남긴다 | `crates/orbivisor-api/src/node_power.rs::begin_standby`, `crates/orbivisor-api/src/node_power.rs::begin_wake`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with` | — | 코드 |
| CLI는 대기·깨우기·시험을 시작하고 기다리지 않는다 | `crates/orbivisorctl/src/power.rs::standby`, `crates/orbivisorctl/src/power.rs::wake`, `crates/orbivisorctl/src/power.rs::wake_all` | `crates/orbivisorctl/src/power.rs::standby_wake_and_test_post_their_queries`, `crates/orbivisorctl/src/power.rs::wake_all_wakes_every_standby_node` | 시험 |
| 웹은 저장한 설정으로만 깨우기를 시험한다 | `web/src/nodes/NodePowerDialog.tsx::NodePowerDialog`, `web/src/nodes/NodePowerDialog.tsx::TestArea` | — | 코드 |
| 웹은 대기 노드를 장애와 다르게 보인다 | `web/src/nodes/power.tsx::StandbyBand`, `web/src/energy/PhaseChip.tsx::PhaseChip`, `web/src/nodes/NodesPage.tsx` | `web/src/nodes/power.test.tsx`, `web/src/clusterMap/standby.test.ts` | 시험 |

## 확인 메모

- **문서와 코드의 차이** — `D-117`에서 다룬 거절 동작과 함께 안내 문구도 확인했다. MDS나 게이트웨이만 있어도 거절 사유에서 mon·mgr·OSD만 열거한다. `crates/orbivisor-types/src/dpm.rs::cheap_rules`가 만든 글을 `crates/orbivisor-api/src/node_power.rs::refused`가 그대로 보낸다. 해당 시험에서는 거절 코드만 확인한다.
- **계보** — 계획 194·195의 데몬 역할을 전원 관리 판정에 반영했다. 시험은 수동 대기 미리보기의 두 역할을 따로 확인하며 응답 없음과 실제 전원 차단은 실행하지 않는다. 깨우기 설정 형식은 `node-power-settings`에서 다룬다.
- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-07-energy-design.md` §8·§10·§11·§15와 계획 93이 전원 관리 설정·단계·대기와 깨우기·깨우기 시험을 만들었다.
  - 계획 101이 대기·깨우기·깨우기 시험의 권한을 루트 `cluster.admin`에서 노드의 `node.power`로 나눴다.
  - 계획 123이 깨우기 방법 `pdu`와 기능 `pdu-power`를 더했다.
- **실기 확인**: 안내서 "한계"가 밝힌 것은 둘이다. BMC의 전력 경로·`ethtool` WoL·실제 매직 패킷은 가짜와 문서로만 시험했고 실험실이 VM이라 진짜
  대기·깨우기를 할 수 없다. 스마트 PDU는 가짜와 net-snmp로만 시험했다. 노드를 끄고 켜는 흐름과 실제 BMC 전원 읽기에 기대는 요구사항에 "(실기 미확인)"을
  붙였다. 여러 데몬 시험 `crates/orbivisord/tests/dpm.rs::dpm_puts_a_learner_to_standby_and_wakes_it_for_need`(기능 `dpm-it`)는 호스트를 끄는 대신
  프로세스만 끝낸다.
- **문서와 코드의 차이**:
  - `docs/guide/energy.md` 권한과 `docs/guide/web-ui.md` 대기 띠 — 대기·깨우기·깨우기 시험은 루트 `cluster.admin`이고 새 권한은 없다 — 코드는 그 노드의
    `node.power`를 보며 호스트 폴더로 맡길 수 있다(계획 101). `orbivisorctl`의 도움말도 admin이라고만 적는다.
  - `docs/guide/energy.md` 깨우기 준비와 설계 §11.3 — `bmc`는 리더가 보내고 `command`는 리더 노드에서 돈다 — 손으로 깨우면 첫 시도(`pdu`도)는 요청을 받은
    API 노드가 한다. 다음 방법부터와 DPM·깨우기 시험의 깨우기는 리더가 한다. `crates/orbivisor-types/src/dpm.rs`의 `Command` 주석도 리더라고 한다.
  - `docs/guide/energy.md` 단계 표와 `docs/guide/glossary.md` 깨우기 실패 — 15분 안에 깨우지 못한 단계 — 방법이 하나면 5분, 둘이면 10분에 `wake_failed`가
    되고 시도가 실패하면 더 빠르다.
  - 설계 §8.2의 그림 — `powering_off`에서 리스가 끊기고 전원 꺼짐을 확인하거나 10분이 지나면 `standby` — 10분이 지나 `standby`로 가는 길이 없다. 10분은
    온라인인 노드를 `active`로 되돌릴 때만 쓴다.
  - 설계 §8.2와 `docs/guide/energy.md` 단계 그림 — BMC가 있으면 꺼짐을 확인한 뒤 `standby` — 켜짐이라는 답일 때만 막고, 읽지 못하면 모름으로 보아 옮긴다.
  - `docs/guide/energy.md` 깨우기 시험 — 실패하면 `wake_failed`와 경보 — 비우기나 끄기에서 실패하면 `active`로 돌아가고 경보가 없다.
  - `docs/guide/energy.md` DPM: 모드와 설정 — `dpm: exclude`여도 손 대기는 된다 — 손 대기도 409 `dpm_refused`(`excluded`)다. 같은 문서의 안전 규칙 표는
    코드와 같다.
  - `docs/guide/energy.md` DPM: 모드와 설정 — `bmc`는 하드웨어 감시의 BMC이고 없으면 강제 차단의 첫 방법 — 강제 차단이 먼저다. 같은 문서의 깨우기 준비는
    코드와 같다.
  - `docs/guide/energy.md` 단계와 리더 바뀜 — 유휴 W를 모르면 아낀 Wh는 0 — `saved_wh`를 적지 않는다.
  - 깨우기 방법을 늘어놓는 문서가 `pdu`를 빠뜨린 것은 대장 D-398(`node-power-settings`)이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 대기와 깨우기는 그 노드의 `node.power`로 한다: "호스트 폴더의 전원을 맡았다". "호스트 폴더의 유지보수만 맡았다"는
    `crates/orbivisor-api/tests/node_folders.rs`가 단언한다.
  - 모든 노드가 `dpm`을 알릴 때만 재우고 깨운다: 깨우기·깨우기 시험의 409와 "꺼져 있는 노드".
  - 손 대기는 DPM과 같은 안전 규칙으로 거절한다: 끌 수 없는 노드의 `dry_run` 409, 깨우기 시험의 `dpm_refused`, "그사이 단계가 바뀌었다".
  - 손 대기는 깨우기 시험 안 됨과…: "DPM에서 뺀 노드와 깨우기에 실패했던 노드"(시험은 DPM의 판정으로만 두 코드를 본다).
  - 끄지 못한 노드는 `active`로 되돌린다: 유지보수를 푸는 것, 유지보수를 끈 때의 `last_error` 글, "끄기 전에 orbivisord가 다시 떴다", "비우기를 시작하지
    못했다".
  - 끌 노드가 스스로 확인하고…: 성공을 먼저 쓰고 끄는 차례, 맞는 포트가 없는 `wol`. 실제 `ethtool`·`systemctl`은 부르지 않고 인자만 단언한다.
  - 꺼진 것을 본 뒤에 대기로 옮긴다: BMC를 30초마다 다시 읽는 것, "BMC를 읽지 못한다".
  - 깨우기는 대기나 깨우기 실패 노드를 첫 방법부터 켠다: "설정이 없는 노드".
  - WoL은 같은 서브넷의 켜진 노드가 보낸다: 1초 간격(시험은 간격을 줄인다), 위트니스를 빼는 것.
  - BMC 깨우기는…: 강제 차단이 없어 하드웨어 감시의 BMC로 켜는 것.
  - 매직 패킷이 아닌 깨우기 시도는…: "PDU 콘센트"의 기록 Task. 콘센트를 끄고 켜는 것과 온라인 거절은 `crates/orbivisor-api/tests/pdu.rs`가 본다.
  - 깨우기는 방법마다 5분…: "방법이 하나다"의 300초(시험은 60초와 901초만 본다), orbivisord가 다시 떠 실패한 `node-wake`.
  - 깨어난 방법과 걸린 시간을 적는다: "깨우기에 실패했다".
  - 깨우기 시험은…: 3601초의 400.
  - 대기와 깨우기의 차례는…: "DPM이 꺼져 있다", "복구 보류 중이다", 2초와 30초 간격.
  - 깨우지 못한 노드와…: 900초가 지난 뒤 경보가 울리는 것(시험은 처음 켜짐을 본 때를 적고 지우는 것까지다).
  - CLI는 대기·깨우기·시험을…: "첫 시도가 실패했다", 노드 이름과 `--all`을 함께 준 때.
  - 웹은 대기 노드를 장애와 다르게 보인다: "노드 목록".
  - 근거가 `코드`인 웹·지표 요구사항에도 일부를 보는 시험이 있다. `web/src/nodes/NodePowerDialog.test.tsx`는 시험의 확인 알림과 60초와 결과를 보지만,
    단추가 잠기는 것은 보지 않는다.
    `crates/orbivisor-api/src/prometheus.rs::renders_standby_lines`는 줄의 모양만 본다.
- **다루지 않는 것**:
  - 종류 `node-power`의 설정 쪽: 깨우기 방법의 수·차례·형식과 받지 않는 방법, `dpm`·`standby_w` 칸, 설정을 읽고 쓰는 API·CLI·웹 대화상자와 그 권한, 단계에
    따라 지우기를 막는 것, `wake`를 바꾸면 `wake_verified`를 지우는 것(적는 것은 이 스펙) — `node-power-settings`. 답의 `status`에 담긴 단계는 이 스펙이 다룬다.
  - 언제 끄고 깨울지, 안전 규칙마다의 문턱과 거절 코드 표, 비우는 중에 다시 보고 되돌리는 것(손 대기도)과 그 감사, 추천, 설정 `energy.dpm`, `GET /dpm`, 기능
    `dpm` — `dpm`
  - 비우기가 VM을 옮기는 방법과 유지보수 표시의 뜻 — `node-maintenance`, 끈 노드의 리스가 끝난 뒤 HA가 하는 일 — `ha-recovery`·`node-fencing`(VM이 하나도 없을 때만 끄므로 옮길 HA VM은 없다)
  - BMC·명령 호출의 제한 시간과 비밀번호 처리, 강제 차단의 끄기 — `node-fencing`, 하드웨어 감시의 BMC 설정 — `hardware-health`
  - 콘센트 매핑·잠금 확인의 문턱·제어 자격 증명 — `pdu`, 노드의 유휴 W와 `/energy`의 대기 시간 — `energy`
  - 호스트를 손으로 끌 때의 정책과, 대기로 끌 때도 남는 노드의 종료 표시 — `host-shutdown`, 노드가 온라인인지의 판정 — `node-liveness`
  - 기본 안전 규칙 `default-node-wake-failed` — `alert-defaults`, 경보의 지속 시간과 알림 — `alerts`, 지표 끝점의 켜기와 권한 — `prometheus`
  - 복구 보류 — `cluster-restore`
  - Task의 줄과 600초 제한 — `tasks`. 매직 패킷이 아닌 시도의 기록 Task에 요청자가 없는 것은 대장 Q-184다.
  - 최적 배치가 대기 노드 때문에 쉬는 것 — `optimal-placement`(대장 Q-395). 전원 관리가 켠 유지보수를 최적 배치가 관리자의 유지보수와 같게 본다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 관리 주소가 브리지나 본딩에 있는 노드는 WoL로 깨우지 못하는 것으로 보인다. 지금 동작 — 깨울 노드의 인터페이스 가운데 그 `mac`을 가진 첫
    인터페이스의 주소만 서브넷 비교에 쓴다. 물리 포트를 브리지에 넣으면 주소는 브리지에 있고 포트에는 없어, 같은 서브넷의 노드가 있어도
    `no awake node shares a subnet with`로 실패한다. 본딩은 웹이 채우는 포트의 고유 MAC과 노드 상태의 MAC이 달라 맞는 인터페이스가 없을 수도 있다. 의심하는
    까닭 — 가상화 호스트에서 흔한 구성인데 설계와 안내서에 이 제한이 없다. 시험은 주소가 물리 포트에 있는 경우만 본다. 앵커 —
    `crates/orbivisor-types/src/dpm.rs::wake_sender`, `crates/orbivisor-driver/src/hostcheck.rs::interfaces`.
  - 결함 의심: 오프라인이 된 노드의 BMC가 켜짐이라고 계속 답하면 `powering_off`에 머문다. 지금 동작 — 10분 한도는 노드가 온라인일 때만 보므로, BMC의 답이
    바뀌거나 노드가 다시 온라인이 될 때까지 스스로 나오지 않는다. 그동안 깨우기는 409 `node_not_standby`, 설정 지우기는 409 `node_power_busy`이고, 다른
    노드의 대기는 `busy`로 거절되며, `node_wake_failed`도 울리지 않는다. 의심하는 까닭 — 설계 §8.2의 그림은 10분이 지나면 `standby`로 간다고 하고, 종료 중에
    멈춘 서버가 이 모양이다. 앵커 — `crates/orbivisor-types/src/dpm.rs::advance`.
  - 결함 의심: 손 대기의 허용 창을 UTC로 본다. 지금 동작 — 손 대기와 깨우기 시험의 판정은 시간대를 `UTC`로 고정하고, 전원 관리자는
    `energy.carbon.timezone`을 쓴다. 한국 시간의 창을 두면 창 안의 손 대기가 `window`로 거절되고 창 밖에서 받을 수 있다. 의심하는 까닭 — 안내서는 창이 탄소
    설정의 시간대라고 하고 API 설명은 DPM과 똑같은 판정이라고 한다. 계획 93은 시간대를 정하는 곳이 `power_manager::timezone` 하나라고 적었다. 같은 함수가
    Raft 멤버 바꾸는 중을 늘 거짓으로 넘기는 것은 계획 93이 근사로 받아들였다. 앵커 — `crates/orbivisor-api/src/node_power.rs::Collected`,
    `crates/orbivisor-api/src/power_manager.rs::timezone`.
  - 결함 의심: BMC가 없거나 읽지 못하는 노드는 호스트가 다 꺼지기 전에 `standby`가 될 수 있다. 지금 동작 — orbivisord는 종료 신호를 받아 닫히며 스스로
    오프라인으로 적고, 리더는 그것만으로 `standby`로 옮긴다. 그 직후에 깨우면 아직 켜져 있는 서버가 신호를 흘려 다음 방법까지 5분을 기다릴 수 있고,
    `pdu` 방법이면 아직 쓰는 전력이 잠금 확인에 걸려 콘센트가 켜진 채 남는다. 의심하는 까닭 — 설계는 전원이 꺼진 것을 확인하고 옮긴다고 한다. 실제 종료에
    걸리는 시간은 보지 못했다. 앵커 — `crates/orbivisor-types/src/dpm.rs::advance`, `crates/orbivisord/src/bootstrap.rs::mark_offline`,
    `crates/orbivisor-api/src/pdu/mod.rs::switch_node`.
  - `wake_failed`에서 전원 관리 설정을 지우면 유지보수를 풀 주인이 없어지는 것은 대장 Q-469(`node-power-settings`)다.
  - 결함 의심(낮음): 비우기를 시작하지 못하면 `maintenance_by_power`가 참으로 남는다. 지금 동작 — 뒤에 관리자가 켠 유지보수를 전원 관리가 켠 것으로 보아 안전
    규칙 `maintenance`를 지나칠 수 있다. 유지보수를 켠 뒤 Task 만들기가 실패했으면 유지보수도 풀지 않고, 다시 대기에 넣었다 깨어나도 풀리지 않는다. 의심하는
    까닭 — 다른 되돌리기는 모두 이 칸을 지운다. 앵커 — `crates/orbivisor-api/src/node_power.rs::begin_standby`,
    `crates/orbivisor-types/src/dpm.rs::cheap_rules`.
  - 결함 의심(낮음): `node wake --all`은 한 노드의 깨우기가 거절되면 멈춰 뒤 노드를 깨우지 않는다. 의심하는 까닭 — 업그레이드 전에 모두 깨우는 명령이고,
    목록을 읽은 뒤 스스로 돌아온 노드 하나로도 409가 난다. 앵커 — `crates/orbivisorctl/src/power.rs::wake_all`.
  - 결함 의심(낮음): 손 대기의 시작과 리더의 회차가 겹치면 단계는 `active`인데 노드는 비워질 수 있다. 지금 동작 — `evacuating`을 먼저 쓰고 유지보수를 나중에
    켠다. 그 사이 리더가 회차를 돌면 사람이 유지보수를 끈 것으로 읽어 `active`로 되돌리고, 요청은 이어서 유지보수를 켜고 `node-drain`을 만들어 202로 답한다.
    의심하는 까닭 — 답과 단계가 어긋나고 유지보수를 풀 주인이 없다. 앵커 — `crates/orbivisor-api/src/node_power.rs::begin_standby`,
    `crates/orbivisor-types/src/dpm.rs::advance`.
  - 결함 의심(낮음): `evacuating`에 시간 한도가 없다. 지금 동작 — `node-drain`을 만들고 `status.task`를 쓰기 전에 요청을 받은 노드가 죽으면 Task를 모르는 채
    `evacuating`에 남고, 그동안 다른 노드의 대기는 `busy`다. 유지보수를 끄면 풀린다. 의심하는 까닭 — `powering_off`와 `waking`에는 한도가 있다. 앵커 —
    `crates/orbivisor-api/src/node_power.rs::begin_standby`, `crates/orbivisor-types/src/dpm.rs::advance`.
  - 결함 의심(낮음): 손으로 시작한 대기를 되돌린 감사가 `dpm: standby cancelled (…)`로 남는다. 의심하는 까닭 — 안내서는 글이 누가(`dpm`·`manual`)를 적는다고
    하고 같은 노드의 다른 글은 모두 시작한 쪽을 적는다. 되돌린 쪽이 전원 관리자라는 뜻일 수도 있다. 앵커 —
    `crates/orbivisor-api/src/power_manager.rs::revert`.
  - 결함 의심(낮음): `node-standby` Task가 두 번 만들어질 수 있다. 지금 동작 — Task를 만든 뒤 단계를 쓰다 다른 쓰기(예: 설정 바꾸기)와 부딪치면 다음 회차에
    하나를 더 만든다. 의심하는 까닭 — 주석은 같은 노드의 대기 Task가 있으면 다시 만들지 않는다고 하지만 그 검사가 이 함수에도 `create_task`에도 없고, 끌 노드는
    끝나지 않은 다른 Task가 있으면 끄지 않는다. 앵커 — `crates/orbivisor-api/src/node_power.rs::power_sequence_with`,
    `crates/orbivisor-api/src/tasks.rs::create_task`.
  - 의문: 켜지는 데 5분이 넘는 서버는 방법이 하나면 `wake_failed`와 경보를 거쳐 돌아오고, 둘이면 실제로 깨운 첫 방법이 아니라 둘째 방법이 `wake_verified`에
    적힌다. 방법마다 5분은 설계가 정했으나 이 기록이 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-types/src/dpm.rs::advance`.
  - 의문: 호스트 폴더의 `node.power`만 받은 사용자는 대기·깨우기를 시작하고도 돌려받은 `node-drain`·`node-wake` Task와 단계를 읽지 못한다. Task 주인 표에 세
    Task가 없고(대장 Q-17·Q-170과 같은 뿌리), 단계를 보이는 두 `GET`은 루트의 `cluster.read`를 본다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::task`.
  - 의문: `waking`을 쓴 뒤 시도를 하기 전에 그 노드가 죽으면 새 리더는 시도를 다시 하지 않고 5분을 기다린다. 다음 방법으로 넘어갈 때도 같다. 앵커 —
    `crates/orbivisor-api/src/node_power.rs::begin_wake`, `crates/orbivisor-api/src/node_power.rs::power_sequence_with`.
  - 의문: 복구 보류 중에도 손 대기와 깨우기 요청을 받아 비우기나 첫 시도까지 하고, 단계는 보류가 풀릴 때까지 멈춘다. 전원 관리자의 주석은 보류 중에 노드를
    끄거나 비우지 않는다고 한다. 앵커 — `crates/orbivisor-api/src/node_power.rs::standby_node`,
    `crates/orbivisor-api/src/power_manager.rs::tick_once`.
  - 의문: 깨우기에 실패해도 `wake_verified`가 남아, 돌아온 노드를 24시간 뒤 자동 모드가 다시 끌 수 있다. 앵커 —
    `crates/orbivisor-types/src/dpm.rs::cheap_rules`.
  - 의문: `standby`·`wake_failed`에서 스스로 돌아온 노드는 `last_error`를 지우지 않아, `active`인데 앞 실패의 까닭이 남고 감사도 `active (back)` 대신
    `active (<앞 까닭>)`이 된다. 깨우기로 돌아온 노드는 지운다. 앵커 — `crates/orbivisor-types/src/dpm.rs::advance`.
  - 의문: 클러스터 업그레이드의 미리 확인과 원인 찾기는 대기 노드를 오프라인으로만 본다. 미리 확인은 `some nodes are offline; bring them back or remove them first`로
    막고 깨우라는 말이 없다. 막는 것은 맞고 안내가 모자란 것이다. 대기 단계를 보지 않는 것은 Q-395·Q-431과 같고 고칠 자리는 다르다. 앵커 —
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs`, `crates/orbivisor-api/src/diagnose.rs`.
