# node-maintenance

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 placement · 계보 계획 39, 101, 148, 177, 179, 180 (함께 읽음 42, 50, 94, 106, 118, 149), 199, 195 · 안내서 `docs/guide/cluster.md#노드-유지보수와-비우기`

## Purpose

노드를 손보기 전에 새 VM이 놓이지 않게 유지보수로 두고, 그 노드에서 도는 VM을 다른 노드로 옮겨 비운다. 클러스터 관리자와 호스트 폴더로
`node.maintain`을 위임받은 운영자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 유지보수 API는 표시만 바꾸고 VM을 옮기지 않는다

API는 `POST /nodes/{key}/maintenance`를 받으면 위트니스가 아닌 노드의 `spec.maintenance`만 `enabled` 값으로 바꿔 200과 노드를 돌려주고, 그
노드에서 도는 VM은 그대로 두어야 한다(SHALL).

#### Scenario: 유지보수에 들어가고 나온다

- **WHEN** `{"enabled": true}`로 `POST /nodes/n2/maintenance`를 부르고, 이어서 `{"enabled": false}`로 부른다
- **THEN** 둘 다 200이고 답의 `spec.maintenance`는 차례로 `true`, `false`다
- **AND** 노드의 폴더(`spec.folder`) 같은 다른 칸은 그대로이고 Task를 만들지 않는다
- **AND** 감사 로그의 설명은 `node.maintenance n2 on`, `node.maintenance n2 off`다

#### Scenario: 이미 그 값이다

- **GIVEN** 노드가 이미 유지보수 중이다
- **WHEN** `{"enabled": true}`로 부른다
- **THEN** 200이고 노드를 다시 쓰지 않는다

#### Scenario: 위트니스

- **WHEN** 위트니스 노드에 부른다
- **THEN** 409 `node_unavailable`이고 메시지는 `node "w1" is a witness node and runs no workloads`다

#### Scenario: 오프라인 노드

- **WHEN** 오프라인 노드에 `{"enabled": true}`로 부른다
- **THEN** 200이고 유지보수로 바뀐다(비우기만 거절한다)

#### Scenario: 노드가 계속 바뀐다

- **WHEN** 다른 쓰기와 revision이 열 번 거듭 어긋난다
- **THEN** 409 `busy`다

### Requirement: 유지보수·비우기·얼림 풀기는 그 노드의 `node.maintain`으로 한다

API는 `POST /nodes/{key}/maintenance`, `POST /nodes/{key}/drain`, `POST /nodes/{key}/unfreeze`에서 그 노드에 대한 권한 `node.maintain`을
요구해야 한다(SHALL).

#### Scenario: 호스트 폴더로 위임받은 사람

- **GIVEN** 사용자가 노드 `n2`가 든 호스트 폴더에만 `node.maintain`을 받았다
- **WHEN** `n2`와, 폴더 밖의 `node1`에 `POST /nodes/{key}/maintenance`를 부른다
- **THEN** `n2`는 200이고 `node1`은 없는 노드와 같은 404다

#### Scenario: 내장 역할

- **WHEN** 역할 `viewer`나 `operator`인 사용자가 비우기를 부르고, `operator`가 얼림 풀기를 부른다
- **THEN** 모두 403이고 노드는 유지보수로 바뀌지 않는다

### Requirement: 유지보수 중이거나 꺼지는 중인 노드에는 VM을 새로 놓지 않는다

스케줄러는 `spec.maintenance`가 참이거나 종료 표시 `status.shutdown`이 있는 노드를, 온라인이고 자리가 있어도 VM을 받을 노드로 고르지 않아야
한다(SHALL).

#### Scenario: 유지보수 노드

- **GIVEN** 다른 조건은 모두 맞는 노드 `n`이 유지보수 중이다
- **WHEN** 스케줄러가 VM을 놓을 노드를 고른다
- **THEN** `n`을 `node "n" is in maintenance`로 뺀다

#### Scenario: 호스트가 꺼지는 중인 노드

- **GIVEN** 노드 `n`이 종료 표시를 남겼고 아직 온라인이다
- **WHEN** 자동 배치, HA 복구, 비우기, 최적 배치가 대상 노드를 고른다
- **THEN** `n`을 `node "n" is shutting down`으로 뺀다

#### Scenario: 마이그레이션 대상으로 지정한다

- **WHEN** 유지보수 중인 노드와 종료 표시가 있는 노드를 대상으로 라이브 마이그레이션을 요청한다
- **THEN** 둘 다 409 `node_unavailable`이다

### Requirement: 비우기 요청은 노드를 유지보수로 바꾸고 그 노드에 Task를 만든다

API는 `POST /nodes/{key}/drain`을 받으면 노드를 유지보수로 바꾼 뒤(이미면 그대로) 그 노드에서 도는 Task `node-drain`을 만들어 202로 답해야
한다(SHALL).

#### Scenario: 마지막으로 응답하는 S3 게이트웨이를 비운다

- **GIVEN** 관리 Ceph가 준비되고 모든 노드가 `ceph-maintenance`를 지원한다. 아직 유지보수가 아닌 대상에만 응답하는 게이트웨이가 있다
- **WHEN** 다른 조건을 만족한 채 `force` 없이 비우기를 요청한다
- **THEN** 409 `ceph_not_ok_to_stop`이다. 유지보수 표시를 쓰거나 `node-drain` Task를 만들기 전에 거절한다
- **AND** 이미 유지보수 중이거나 `force=true`이면 이 검사를 생략한다. 진행 중인 비우기와 `node-drain` 기능 검사는 먼저 한다

#### Scenario: 비우기를 요청한다

- **WHEN** 관리자가 온라인 노드 `node2`에 비우기를 부른다
- **THEN** 202이고 Task의 `spec.op`은 `{"kind": "node-drain"}`, `spec.target`과 `spec.node`는 모두 `node2`의 id다
- **AND** `node2`의 `spec.maintenance`는 `true`다

#### Scenario: 다른 노드의 API로 요청한다

- **WHEN** `node2`의 API로 `node1`의 비우기를 부른다
- **THEN** Task는 `node1`에서 돈다

#### Scenario: 이미 유지보수 중이고 옮길 VM이 없다

- **GIVEN** 도는 VM이 없는 노드가 이미 유지보수 중이다
- **WHEN** 비우기를 부른다
- **THEN** 202이고 Task는 `succeeded`로 끝나며 노드는 유지보수로 남는다

#### Scenario: 없는 노드

- **WHEN** 관리자가 없는 노드 `nowhere`의 비우기를 부른다
- **THEN** 404다

### Requirement: 위트니스와 오프라인 노드는 비우지 않는다

API는 비울 노드가 위트니스이거나 오프라인이면 409 `node_unavailable`로 거절하고 노드를 유지보수로 바꾸지 않아야 한다(SHALL).

#### Scenario: 위트니스

- **WHEN** 위트니스 `witness`의 비우기를 부른다
- **THEN** 409 `node_unavailable`이고 메시지는 `node "witness" is a witness node and runs no VMs`다

#### Scenario: 오프라인 노드

- **WHEN** 꺼진 노드 `offline`의 비우기를 부른다
- **THEN** 409 `node_unavailable`이고 메시지는 `node "offline" is offline; HA recovers the HA VMs of an offline node`다
- **AND** `spec.maintenance`는 `false`로 남는다

### Requirement: 한 노드의 비우기는 한 번에 하나다

API는 그 노드의 끝나지 않은 `node-drain` Task가 있으면 새 비우기를 409 `node_busy`로 거절해야 한다(SHALL).

#### Scenario: 비우는 중에 다시 요청한다

- **GIVEN** `node2`의 비우기 Task가 끝나지 않았다
- **WHEN** `node2`를 이름 대신 id로 골라 비우기를 부른다
- **THEN** 409 `node_busy`다

#### Scenario: 서로 다른 노드의 API로 함께 왔다

- **WHEN** 같은 노드의 비우기 둘이 서로 다른 노드의 API에 함께 와 둘 다 202가 됐다
- **THEN** 실행기가 두 Task를 그 노드의 줄에 세워 앞의 것이 끝난 뒤 뒤의 것을 시작한다

### Requirement: 모든 노드가 `node-drain`을 알릴 때만 비운다

API는 위트니스를 포함해 기능 `node-drain`을 알리지 않은 노드가 하나라도 있으면 비우기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 비우기를 모르는 노드가 있다

- **GIVEN** 위트니스 `old`가 `status.features`에 `node-drain`을 적지 않았다
- **WHEN** `node1`의 비우기를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지는 `some nodes do not support node drain yet (old); upgrade them first`다
- **AND** `node1`은 유지보수로 바뀌지 않는다

#### Scenario: 판이 섞였지만 모두 비우기를 안다

- **GIVEN** `old`의 판은 다르지만 `status.features`에 `node-drain`이 있다
- **WHEN** `node1`의 비우기를 부른다
- **THEN** 202다

#### Scenario: 이미 비우는 노드

- **GIVEN** `node2`의 비우기가 도는 사이 비우기를 모르는 노드가 들어왔다
- **WHEN** `node2`의 비우기를 다시 부른다
- **THEN** 409 `node_busy`다(끝나지 않은 비우기를 먼저 본다)

### Requirement: 비우기는 남기기로 한 VM 말고 모두 내보낸 뒤에 성공한다

비우기 Task는 그 노드에 배정되고 `spec.power`가 `running`인 VM 가운데 `scheduled`가 아닌 미완료 클러스터 업그레이드가 `stay`로 고른 VM을 뺀 모두를(다른 클러스터와 주고받는
중인 VM은 "남은 의문") 다른 노드로 옮기거나 이중화한 상대에게 넘기거나 이동 정책대로 끄고, 그 노드로 들어오던 마이그레이션이 끝나기를 기다려 들어온 VM도 그렇게 한 뒤에만
성공으로 끝나야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 지금 요청한 노드 비우기에 예약된 업그레이드의 VM별 처리 지시를 가져오지 않는다

#### Scenario: 도는 VM을 옮긴다

- **GIVEN** `node1`에서 공유 풀 VM `app1`과 `app2`가 돈다
- **WHEN** `node1`을 비운다
- **THEN** VM마다 Task `vm-migrate`를 만들어 두 VM이 다른 노드에서 계속 돌고, 비우기 Task는 `succeeded`다
- **AND** `node1`은 유지보수로 남고, 유지보수를 끝내도 비우기는 옮긴 VM을 되돌리지 않는다

#### Scenario: 들어오던 VM

- **GIVEN** VM `app`이 `node2`에서 `node1`로 마이그레이션하는 중이다
- **WHEN** `node1`을 비운다
- **THEN** `app`이 들어온 뒤 다시 다른 노드로 옮기고 성공한다

#### Scenario: 꺼졌거나 꺼지는 중인 VM

- **GIVEN** `node1`에 배정된 VM 가운데 하나는 꺼져 있고, 하나는 `spec.power`가 `stopped`이지만 아직 꺼지는 중이다
- **WHEN** `node1`을 비운다
- **THEN** 둘 다 옮기지도 기다리지도 않으며 배정도 그대로다

#### Scenario: 클러스터 업그레이드가 처리를 고른 VM

- **GIVEN** `scheduled`가 아닌 미완료 클러스터 업그레이드가 `node1`을 비우는 차례이고, 라이브로 옮길 수 있는 공유 풀 VM `app`을 `cold`, `build`를 `stay`로 골랐다
- **WHEN** 그 비우기 Task가 돈다
- **THEN** `app`은 Task `vm-move-cold`로 다른 노드에서 다시 켜지고, `build`는 `node1`에서 계속 돌며, 비우기는 성공한다

### Requirement: 이중화한 VM은 보조에 넘기고 보조가 떠날 때까지 기다린다

비우기 Task는 다시 보호되는 중인 VM의 인계를 기한 안에서 미루고, 보호된 VM을 보조에 넘기며 비울 노드에 남은 보조가 풀릴 때까지 기다려야 한다(SHALL).

#### Scenario: 여러 VM이 동시에 다시 보호되는 중이다

- **WHEN** 이중화를 켠 두 VM 중 하나는 `seeding`이고 다른 하나는 `failed` 이외의 이유로 `unprotected` 또는 `solo`다
- **THEN** 둘 다 비우기 순서에서 뒤로 미루고, 첫 재보호 대기를 시작할 때부터 `migration_timeout` 하나를 함께 쓴다
- **AND** 비울 노드에 남은 보조를 기다리는 기한은 별도로 계산한다

#### Scenario: 실행 노드가 다시 보호되기를 기다린다

- **GIVEN** 실행 중인 VM `ft`의 `spec.ft`가 있고 상태가 `seeding`이다
- **WHEN** 실행 노드를 비우기 시작하고 1초 뒤에 작업을 읽는다
- **THEN** 상태는 `running`이고 일반 라이브 마이그레이션을 시작하지 않는다
- **AND** 이후 `unprotected`의 이유가 `failed`로 바뀌고 보조를 고르지 못해 인계도 실패하면 `fault tolerant VM not handed over`와 VM 이름을 남긴다

#### Scenario: 보조를 둘 곳이 없다는 기록이 남은 채 후보가 돌아온다

- **GIVEN** `ft`는 `unprotected`이고 이유는 `failed`지만 VM을 켠 뒤 끝난 `vm-ft-protect`의 연속 실패 횟수는 0이다
- **WHEN** 지금 보조로 고를 수 있는 `b`가 있는 상태에서 주 노드를 비운다
- **THEN** 1초 뒤에도 비우기 Task는 `running`이며 다시 보호되기를 기다린다
- **AND** 보호되기 전에 `b`가 다시 오프라인이 되고 다른 후보가 없으면 인계를 시도하고, 실패하면 `ft (fault tolerant VM not handed over`가 든 오류를 남긴다

#### Scenario: 실패 사유의 문구와 Task 실패 횟수를 구별한다

- **WHEN** `solo` 또는 `unprotected`의 사유가 `failed`이고 지금 보조를 고를 수 있다
- **THEN** 사유의 문구에 관계없이 `status.started_at` 이후 마지막 성공 뒤의 보호 시작 실패가 0회면 기다리고 1회 이상이면 기다리지 않고 인계를 시도한다
- **AND** `paused`도 재보호 대기에서 빠지며, 대기 중이던 VM도 공통 기한을 넘기면 인계를 시도한다

#### Scenario: 보조가 비울 노드에 남았다

- **GIVEN** 실행 노드는 따로 있고 이 노드가 `seeding` 또는 `protected`인 VM의 보조다
- **WHEN** 실행 노드가 짝을 풀지 못하고 `migration_timeout`이 지났다
- **THEN** `the second copy of a fault tolerant VM is still here`를 적고 남은 VM으로 센다

### Requirement: 보내기 수만큼 함께 옮긴다

비우기 Task는 다시 보호되는 중인 이중화 VM을 뒤로 미루고 HA 우선순위가 높은 VM(HA 설정 `spec.ha`가 없으면 50으로 본다), 메모리가 작은 VM, 이름 순으로 설정 `migration.send`(기본 2)만큼의 VM을 함께
옮겨야 한다(SHALL).

#### Scenario: VM이 셋이다

- **GIVEN** `migration.send`를 정하지 않았고 크기가 같은 공유 풀 VM `app1`·`app2`·`app3`이 돈다
- **WHEN** 비우기가 앞 둘을 옮기는 동안 유지보수를 끝낸다
- **THEN** `app1`은 옮겨지고 아직 시작하지 않은 `app3`은 남는다

#### Scenario: 꺼서 옮기는 VM

- **GIVEN** 이동 정책이 `restart`인 기밀 VM이 둘 돈다
- **WHEN** 노드를 비운다
- **THEN** 두 `vm-move-cold` Task가 겹쳐 돈다

#### Scenario: HA 우선순위

- **GIVEN** `ha.priority`가 90인 VM과, 메모리가 더 작고 HA 설정이 없는 VM이 돈다
- **WHEN** 노드를 비운다
- **THEN** 우선순위가 90인 VM부터 옮기기 시작한다

### Requirement: 라이브로 옮길 노드는 스케줄러의 조건과 점수로 고른다

비우기 Task는 라이브로 옮기는 VM을 받을 노드로, 스케줄러의 노드 조건을 지나고, macOS(`qemu-hvf`) 노드가 아니며, 미할당 메모리(호스트 예약을 빼고 함께 도는 옮기기가 잡은 자리도
뺀 것)가 VM 메모리 이상인 노드 가운데 HA 그룹 우선순위, soft 규칙 벌점, 부하 점수, 쓸 수 있는 복제본, 남은 메모리 순으로 가장 나은 노드를
골라야 한다(SHALL).

#### Scenario: 받을 수 없는 큰 노드

- **GIVEN** 메모리가 64 GiB인 macOS 노드 `mac`과 8 GiB인 `small`이 있다
- **WHEN** 256 MiB VM을 비운다
- **THEN** 대상은 `small`이다

#### Scenario: 덜 바쁜 노드

- **GIVEN** 메모리가 같은 두 노드의 CPU 사용률이 90%와 10%다
- **WHEN** 공유 풀 VM을 비운다
- **THEN** 10%인 노드로 옮긴다

#### Scenario: hard anti-affinity 상대가 있는 노드

- **GIVEN** VM `web`과 hard `anti-affinity`로 묶인 `cache`가 메모리가 더 많은 `big`에서 돈다
- **WHEN** `web`이 도는 노드를 비운다
- **THEN** `web`은 `big`이 아닌 `small`로 간다

### Requirement: 노드 로컬 디스크는 대상 노드의 같은 이름 풀로 복사한다

비우기 Task는 노드 로컬 풀에 디스크가 있는 VM을, 그 VM의 복제 대상 노드이면 복제본의 풀, 아니면 같은 이름의 풀을 쓸 수 있는 노드로만 옮기고
마이그레이션에 풀을 지정하지 않아야 한다(SHALL).

#### Scenario: 풀이 준비되지 않은 큰 노드

- **GIVEN** 메모리가 많은 `big`은 풀 `local`을 쓸 수 없고 `small`은 쓸 수 있다
- **WHEN** `local`에 디스크가 있는 VM `db`를 비운다
- **THEN** `vm-migrate`의 `node`는 `small`이고 `pool`은 없다

#### Scenario: 디스크까지 옮긴다

- **WHEN** 두 노드에 풀 `local`이 있고 `node1`의 `db`를 비운다
- **THEN** 디스크를 `node2`의 `local`로 복사해 볼륨의 `status.node`가 `node2`가 되고 `node1`의 원본은 지워진다

#### Scenario: 복제본이 있는 노드

- **GIVEN** 점수가 같은 두 노드 가운데 하나에 `db`의 쓸 수 있는 복제본이 있다
- **WHEN** `db`를 비운다
- **THEN** 복제본이 있는 노드로 옮긴다

#### Scenario: 복제본의 풀이 다르다

- **GIVEN** `node2`는 풀 `local`을 쓸 수 없고, `db`의 복제 대상으로 풀 `rp`를 쓴다
- **WHEN** `db`를 비운다
- **THEN** `node2`를 받을 수 있는 노드로 본다

### Requirement: hard affinity 묶음은 한 노드로 함께 간다

비우기 Task는 라이브로 옮길 VM과 같은 노드에서 켜기로 된 hard `affinity` 상대를 모두 묶어 한 노드를 고르되, 어느 한 구성원이라도 디스크·로컬 ISO
때문에 옮길 수 없거나 이중화 설정, GPU, 기밀 VM 또는 일반 격리 컨테이너 조건에 걸리면 묶음의 라이브 마이그레이션을 시작하지 않아야 한다(SHALL).

#### Scenario: 한 구성원이 노드에 묶였다

- **GIVEN** `web`과 `db`가 hard `affinity`이고 `db`는 `node-affinity`로 노드 `b`에만 놓인다
- **WHEN** 두 VM이 도는 노드를 비운다
- **THEN** 메모리가 더 많은 `big`을 두고 `b`로 옮긴다
- **AND** `db`의 옮기기가 실패하면 `web`은 옮기지 않고 까닭을 `affinity partner db could not move`로 남긴다

#### Scenario: 구성원의 디스크를 옮길 수 없다

- **GIVEN** `db`와 묶인 `web`의 디스크가 로컬 풀에 있고 `web`에 스냅샷이 있다
- **WHEN** 노드를 비운다
- **THEN** 마이그레이션을 하나도 만들지 않는다
- **AND** `web`의 까닭은 `disks on a local pool and snapshots`, `db`의 까닭은 `affinity partner web: disks on a local pool and snapshots`다

#### Scenario: 앞 구성원이 간 뒤 짝이 실패한다

- **WHEN** `db`가 옮겨진 뒤 `web`의 마이그레이션이 실패한다
- **THEN** `web`은 원래 노드에 남고 `db`는 되돌리지 않는다

#### Scenario: 다른 옮기기가 도는 중이다

- **WHEN** 묶음을 옮길 차례인데 다른 VM의 옮기기가 돌고 있다
- **THEN** 도는 옮기기가 모두 끝난 뒤에 묶음의 첫 VM을 옮기기 시작한다
- **AND** 그것이 도는 동안 줄의 다음이 묶음이 아닌 VM이면 보내기 수 안에서 함께 옮긴다

#### Scenario: 구성원에 GPU VM이 있다

- **GIVEN** 라이브로 옮길 VM `web`이 같은 노드에서 도는 GPU VM과 hard `affinity`이고 `web`의 차례가 먼저다
- **WHEN** 노드를 비운다
- **THEN** `web`은 옮기지 않고 까닭은 `GPU VM (not migrated live)`다(상대가 기밀 VM이면 `confidential VM (not migrated live)`)

#### Scenario: 일반 VM의 묶음에 이중화한 VM이 있다

- **GIVEN** 일반 VM `web`의 차례가 먼저이고 hard `affinity` 상대 `db`에 `spec.ft`가 있다
- **WHEN** HVF가 아닌 노드에서 앞선 로컬 ISO·디스크 검사를 통과하고 묶음을 받을 노드를 고른다
- **THEN** 대상 선택은 `ft_live_migration_unsupported`로 거절하고 `web`의 라이브 마이그레이션을 만들지 않는다
- **AND** 비우기 Task는 `web`의 까닭으로 코드 없이 `fault tolerant VM (handed over to its second copy, not migrated live)` 문구만 받는다

### Requirement: GPU VM과 기밀 VM은 이동 정책대로 한다

비우기 Task는 GPU VM과 기밀 VM을 라이브로 옮기지 않고 이동 정책(VM의 `gpu_policy`, 없으면 클러스터 설정 `gpu_policy`, 그것도 없으면 `block`)에
따라 `block`이면 남기고, `restart`면 VM을 켤 때의 노드 조건과 배치 규칙을 지나는 노드(함께 도는 옮기기가 잡은 자리는 찬 것으로 본다)로 꺼서
옮기고, `stop`이면 꺼야 한다(SHALL).

#### Scenario: 정책이 없다

- **GIVEN** GPU VM `train`에 정책이 없고 클러스터 설정에도 없다
- **WHEN** 노드를 비운다
- **THEN** `train`은 계속 돌고 Task는 `1 GPU VM(s) block the drain: train (gpu_policy block: stop it, move it with `vm move --cold` or set gpu_policy
  restart or stop)`로 실패한다
- **AND** 기밀 VM이면 `1 confidential VM(s) block the drain: …`이다

#### Scenario: 꺼서 옮긴다

- **GIVEN** `train`의 정책이 `restart`이고 `gpu2`에 GPU 자리가 있다
- **WHEN** 노드를 비운다
- **THEN** Task `vm-move-cold`로 `gpu2`에서 다시 켜지고 비우기는 성공한다

#### Scenario: 클러스터 기본 정책

- **GIVEN** VM에 정책이 없고 클러스터 설정 `gpu_policy`가 `restart`다
- **WHEN** 노드를 비운다
- **THEN** 꺼서 옮긴다

#### Scenario: 끈다

- **GIVEN** VM의 정책이 `stop`이다
- **WHEN** 노드를 비운다
- **THEN** VM은 그 노드에 배정된 채 `spec.power`가 `stopped`로 꺼지고 비우기는 성공한다

#### Scenario: 함께 도는 옮기기의 자리

- **GIVEN** 기밀 VM 자리가 하나씩인 노드 `cvm2`와 `cvm3`이 있다
- **WHEN** 이동 정책이 `restart`인 기밀 VM 둘을 함께 옮긴다
- **THEN** 하나씩 서로 다른 노드로 간다

#### Scenario: 남은 메모리가 모자란 노드

- **GIVEN** 오버커밋 한도를 켜지 않았고, 기밀 VM 자리가 있는 하나뿐인 다른 노드의 남은 메모리가 VM 메모리보다 작다
- **WHEN** 이동 정책이 `restart`인 기밀 VM의 노드를 비운다
- **THEN** 메모리로는 빼지 않고 그 노드로 꺼서 옮긴다
- **AND** GPU VM이면 한도를 켜지 않아도 메모리가 모자란 노드를 뺀다

#### Scenario: 꺼서 옮길 노드가 없다

- **GIVEN** `train`의 정책이 `restart`인데 풀 `a100`의 GPU 자리가 빈 다른 노드가 없다
- **WHEN** 노드를 비운다
- **THEN** `train`을 끄지 않고 남기며, 까닭은 `no node has 1 free GPU in gpu pool a100 (`로 시작한다

#### Scenario: 끄지 못했다

- **GIVEN** VM의 정책이 `stop`이다
- **WHEN** `[migration] timeout` 안에 꺼지지 않거나, 꺼지기를 기다리는 사이 누가 다시 켠다
- **THEN** 까닭은 차례로 `did not stop in time`, `started again during the drain`이고 비우기는 실패한다

#### Scenario: 커널을 공유하는 컨테이너의 기본 정책

- **WHEN** 클러스터의 GPU 이동 기본값은 `block`이고 커널을 공유하는 컨테이너에 별도 정책이 없는 상태에서 노드를 비운다
- **THEN** 이 컨테이너에는 `restart`를 적용해 꺼서 옮긴다. 명시한 `gpu_policy`가 있으면 그 값을 따른다

### Requirement: 기다림마다 한도가 있고 Task 전체에는 없다

비우기 Task는 VM의 다른 작업이나 들어오는 마이그레이션이 끝나기와 끈 VM이 꺼지기를 저마다 `[migration] timeout`(기본 30분)까지, 옮기기 하나가 끝나기를 그 두 배에 1분을
더한 시간(디스크를 복사하면 `disk_timeout`을 더한다)까지만 기다리고, 일반 Task의 시간 제한은 받지 않아야 한다(SHALL).

#### Scenario: 끝나지 않는 다른 작업

- **GIVEN** `[migration] timeout`이 500밀리초이고 VM `web`에 끝나지 않는 `vm-stop` Task가 있다
- **WHEN** 노드를 비운다
- **THEN** `web`을 까닭 `busy`로 남긴다

#### Scenario: 확인한 뒤 다른 작업이 끼었다

- **WHEN** VM이 한가한 것을 보고 낸 마이그레이션 요청이 `vm_busy`로 거절된다
- **THEN** 같은 한도로 한 번 더 기다려 다시 요청하고, 또 `vm_busy`면 까닭 `busy`로 남긴다

#### Scenario: 들어오는 마이그레이션이 끝나지 않는다

- **GIVEN** 옮길 VM은 더 없고 VM `app`이 이 노드로 마이그레이션하는 중이다
- **WHEN** `[migration] timeout`이 지나도 끝나지 않는다
- **THEN** `app`을 까닭 `busy`로 남기고 비우기는 실패한다

#### Scenario: 디스크를 복사하는 옮기기

- **GIVEN** `[migration] timeout`이 30분이고 `disk_timeout`이 12시간이다
- **WHEN** 로컬 디스크 VM을 옮긴다
- **THEN** 13시간 1분까지 기다린다(디스크를 복사하지 않으면 1시간 1분)

#### Scenario: 한도를 넘긴 옮기기

- **WHEN** 옮기기 Task가 그 한도 안에 끝나지 않는다
- **THEN** 그 VM의 까닭은 `migration task did not finish`이고 다음 VM으로 간다

### Requirement: 다시 나타난 VM을 끝없이 옮기지 않는다

비우기 Task는 `spec.ft`가 없는 VM이 이미 옮겨진 뒤 같은 노드에 돌아오거나 옮기려는 사이 세 번 사라졌다 다시 나타나면 더 옮기지 않고
까닭과 함께 남겨야 한다(SHALL).

#### Scenario: 옮긴 VM이 돌아왔다

- **GIVEN** 비우기가 `web`을 다른 노드로 옮겼다
- **WHEN** 비우기가 끝나기 전에 `web`이 다시 그 노드에서 돈다
- **THEN** `web`의 까닭은 `moved back during the drain`이다

#### Scenario: 껐다 켜기를 되풀이한다

- **GIVEN** 옮기려 할 때마다 VM이 꺼져 있다가 다시 켜진다
- **WHEN** 세 번 그랬고, 처음을 넣어 네 번째로 나타난다
- **THEN** 옮기려 하지 않고 까닭을 `busy`로 남긴다

#### Scenario: 이중화한 VM이 돌아온다

- **GIVEN** 비우기가 끝나기 전에 `spec.ft`가 있는 VM이 다시 이 노드의 주 VM이 되었고 상태는 `protected`다
- **WHEN** 그 VM의 차례가 온다
- **THEN** 이미 옮긴 VM 목록(`moved`)이나 사라진 횟수(`gone`)를 검사하기 전에 보조에 인계를 시도하고 다음 회차로 넘어간다
- **AND** 인계가 실패하면 인계 실패 사유를 남기고 같은 비우기 Task에서 다시 시도하지 않는다

### Requirement: 옮기지 못한 VM은 까닭과 함께 남기고 Task를 실패로 끝낸다

비우기 Task는 VM 하나를 옮기지 못해도 나머지를 계속 옮기고, 남은 VM이 있으면 이름 순으로 까닭을 적은 오류로 실패하되 노드는 유지보수로 두어야
한다(SHALL).

#### Scenario: 일부만 옮겼다

- **GIVEN** `app`과 `db`는 옮길 수 있고 `snap`은 로컬 디스크와 스냅샷이 있다
- **WHEN** 노드를 비운다
- **THEN** `app`과 `db`는 옮겨지고 `snap`은 원래 노드에서 계속 돈다
- **AND** Task의 `status.error`는 `1 VM(s) were not moved: snap (disks on a local pool and snapshots)`다

#### Scenario: 마이그레이션이 거절되거나 실패했다

- **WHEN** VM `web`의 `vm-migrate` Task가 `this node cannot reach other nodes`로 실패한다
- **THEN** 비우기의 오류는 `1 VM(s) were not moved: web (this node cannot reach other nodes)`다

#### Scenario: 옮기려는 사이 사라졌다

- **WHEN** 옮기려는 VM이 그 사이 꺼지거나 지워지거나 다른 노드로 가고 다시 나타나지 않는다
- **THEN** 까닭을 남기지 않고 다음 VM으로 가며, 그것만으로는 비우기가 실패하지 않는다

#### Scenario: 막은 까닭이 여러 가지다

- **WHEN** 정책이 `block`인 GPU VM, 기밀 VM, 자리가 없는 VM이 함께 남는다
- **THEN** 오류는 GPU VM, 기밀 VM, 그 밖의 VM 순의 세 부분을 `; `로 이은 것이다

#### Scenario: 도중에 orbivisord가 다시 시작했다

- **WHEN** 비우기가 도는 동안 그 노드의 orbivisord가 다시 시작한다
- **THEN** 비우기 Task는 이어 하지 않고 `interrupted`로 시작하는 오류로 실패하며, 노드는 유지보수로 남아 다시 비울 수 있다

#### Scenario: 컨테이너가 비우기를 막는다

- **WHEN** 커널을 공유하는 컨테이너가 이동 정책 때문에 비우기를 막는다
- **THEN** 실패 설명에서 `container(s) block the drain`으로 따로 묶는다

### Requirement: 받을 노드가 없으면 막은 조건을 가려 적는다

비우기 Task는 VM을 받을 노드가 없으면 막은 조건(이 노드가 macOS임, 배치 규칙, 모든 후보의 CPU·QEMU 판·NUMA, 로컬 디스크의 풀, 자리)을 가려 그 VM의
까닭으로 적어야 한다(SHALL).

#### Scenario: 자리가 없다

- **GIVEN** 다른 노드의 메모리가 128 MiB뿐이다
- **WHEN** 256 MiB VM을 비운다
- **THEN** 까닭은 `no node with capacity`다(로컬 디스크 VM이고 그 노드가 풀도 쓸 수 없어도 같다)

#### Scenario: 풀만 모자라다

- **GIVEN** 자리는 있지만 풀 `local`을 쓸 수 있는 노드가 없다
- **WHEN** `local`에 디스크가 있는 VM을 비운다
- **THEN** 까닭은 `no node can take its local disks`다

#### Scenario: 디스크 복사를 모르는 노드가 있다

- **GIVEN** `storage-migration`을 알리지 않은 노드가 있다
- **WHEN** 로컬 디스크 VM을 비운다
- **THEN** 까닭은 `disks on a local pool (some nodes do not support storage migration yet)`다

#### Scenario: 배치 규칙

- **GIVEN** hard `node-anti-affinity` 규칙 `never`가 하나뿐인 다른 노드를 막는다
- **WHEN** 노드를 비운다
- **THEN** 까닭은 `placement rule never`이고 마이그레이션을 만들지 않는다
- **AND** 규칙에 맞는 노드가 있는데 메모리가 모자라면 `no node with capacity`다

#### Scenario: 모든 후보가 CPU에 막힌다

- **GIVEN** 메모리가 넉넉한 다른 노드가 모두 VM의 CPU 모델을 받지 못한다
- **WHEN** 노드를 비운다
- **THEN** 까닭은 `no node with capacity`가 아니라 그 가운데 한 노드가 CPU를 받지 못하는 까닭이다

#### Scenario: macOS 노드

- **GIVEN** 비울 노드의 `hypervisor`가 `qemu-hvf`이고, VM에 로컬 ISO도 스냅샷이 있는 로컬 디스크도 없다
- **WHEN** 노드를 비운다
- **THEN** VM마다 까닭은 `hvf node`다

### Requirement: 유지보수가 끝나면 비우기를 멈춘다

비우기 Task는 그 노드의 유지보수가 끝나면 이미 시작한 옮기기가 끝나기를 기다린 뒤 새 VM을 옮기지 않고 `drain stopped: maintenance ended`로 실패해야
한다(SHALL).

#### Scenario: 옮기는 동안 유지보수를 끝낸다

- **GIVEN** VM 셋 가운데 `app1`이 옮겨 가는 중이고 `app3`은 시작하지 않았다
- **WHEN** 노드의 `spec.maintenance`를 `false`로 바꾼다
- **THEN** `app1`은 다른 노드로 가고 `app3`은 남으며, Task의 오류는 `drain stopped: maintenance ended`다

#### Scenario: Task를 취소한다

- **WHEN** 도는 비우기 Task에 `POST /tasks/{key}/cancel`을 부른다
- **THEN** 409 `not_cancellable`이고 비우기는 계속 돈다

### Requirement: 비우기는 그 노드의 파일 복원 세션을 먼저 닫는다

비우기 Task는 VM을 옮기기 전에 그 노드에서 도는 파일 복원 세션마다 닫기를 요청하고, 닫지 못한 세션이 있어도 이어서 VM을 옮겨야 한다(SHALL).

#### Scenario: 열린 세션이 있다

- **GIVEN** 노드에 VM `web-1`의 파일 복원 세션이 열려 있다
- **WHEN** 그 노드를 비운다
- **THEN** 세션이 닫히고 세션 Task는 `succeeded`로 끝난다

### Requirement: CLI의 유지보수 끄기는 멈추는 비우기를 알린다

CLI `node maintenance`는 노드를 읽어 `spec.maintenance`만 바꿔 읽은 revision으로 다시 쓰고(어긋나면 세 번까지 다시 읽는다), 끌 때 그 노드의 끝나지
않은 비우기가 있으면 멈춘다고 stderr에 알려야 한다(SHALL).

#### Scenario: 비우는 중에 끈다

- **GIVEN** 노드 `n1`의 비우기 Task `t3`이 돈다
- **WHEN** `orbivisorctl node maintenance n1 off`를 실행한다
- **THEN** stdout은 `node n1: maintenance off`, stderr는 `warning: the running drain of n1 stops (task t3)`다

#### Scenario: Task 목록을 읽지 못한다

- **WHEN** 유지보수를 끈 뒤 Task 목록 조회가 실패한다
- **THEN** `warning: cannot check for a running drain:`으로 시작하는 경고만 남기고 성공으로 끝난다

#### Scenario: revision이 어긋났다

- **WHEN** 노드 쓰기가 412 `revision_mismatch`다
- **THEN** 노드를 다시 읽어 쓴다

### Requirement: CLI의 비우기는 기다리거나 따라갈 방법을 알린다

CLI `node drain`은 비우기 Task를 만들고, `--wait`이면 Task가 끝나기를 24시간까지 기다려 실패를 그 오류로 알리고, 아니면 Task를 따라갈 명령을
출력해야 한다(SHALL).

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl node drain n1`을 실행한다
- **THEN** ``drain of n1 started (task t1); follow it with `orbivisorctl task get t1` ``을 출력하고 끝난다

#### Scenario: 기다린다

- **WHEN** `orbivisorctl node drain n1 --wait`을 실행하고 Task가 성공한다
- **THEN** `node n1 drained`를 출력한다

#### Scenario: 기다린 비우기가 실패했다

- **WHEN** `--wait`으로 기다린 Task가 옮기지 못한 VM 때문에 실패한다
- **THEN** `task t2 failed:` 뒤에 Task의 오류를 붙인 오류로 끝난다

### Requirement: 웹은 비울 수 없는 노드의 비우기를 막고 까닭을 보인다

웹 화면은 노드가 오프라인이거나 macOS 노드이거나 이미 비우는 중이면 "노드 비우기…" 메뉴를 까닭과 함께 막고, 비울 수 있으면 옮길 VM 수를 알리며
먼저 물어야 한다(SHALL).

#### Scenario: 막힌 메뉴

- **WHEN** 비우는 중인 노드, 오프라인 노드, macOS 노드의 메뉴를 연다
- **THEN** "노드 비우기…"가 막혀 있고 저마다의 까닭이 붙는다
- **AND** 위트니스의 메뉴에는 그 항목이 없다

#### Scenario: 비우기를 확인한다

- **GIVEN** 노드에 켜 둔 VM 둘과 꺼진 VM 하나가 있다
- **WHEN** "노드 비우기…"를 고른다
- **THEN** 확인 대화상자가 옮길 VM을 2대로 세고 로컬 디스크 VM은 디스크를 복사해 옮긴다고 알린다

#### Scenario: 노드에 GPU VM이 있다

- **WHEN** 비울 노드에 GPU VM이 둘 있어 확인 대화상자를 연다
- **THEN** VM마다 지금 이동 정책을 보이고, `vm.config`가 있는 VM의 `gpu_policy`를 고른 값 하나로 한 번에 바꿀 수 있다

### Requirement: 웹은 맡은 노드의 유지보수만 바꾸게 하고 켜기 전에 묻는다

웹 화면은 그 노드의 `node.maintain`이 있을 때만 유지보수와 비우기 동작을 보이고, 유지보수를 켤 때와 비우는 중인 노드의 유지보수를 끝낼 때는 무엇이
바뀌는지 알리며 먼저 물어야 한다(SHALL).

#### Scenario: 유지보수를 켠다

- **GIVEN** 켜 둔 VM 하나가 도는 노드 `node-b`가 있다
- **WHEN** "유지보수"를 누른다
- **THEN** 유지보수만으로는 VM을 옮기지 않으며 켜 둔 VM 1대가 그대로 돈다고 알리고, 확인하기 전에는 요청을 보내지 않는다

#### Scenario: 비우는 중이 아닌 노드의 유지보수를 끝낸다

- **WHEN** 비우는 중이 아닌 노드의 "유지보수 끝내기"를 누른다
- **THEN** 묻지 않고 바로 요청을 보낸다

#### Scenario: 비우는 중에 유지보수를 끝낸다

- **WHEN** 비우는 중인 노드의 "유지보수 끝내기"를 누른다
- **THEN** 진행 중인 비우기가 멈춘다고 묻고, 확인하기 전에는 요청을 보내지 않는다

#### Scenario: 답이 오기 전과 실패했을 때

- **WHEN** 유지보수를 켜거나 끄는 요청을 보낸다
- **THEN** 답이 오기 전에 화면의 유지보수 표시를 먼저 바꾸고, 요청이 실패하면 표시를 되돌리고 까닭을 알린다

#### Scenario: 위임받은 사람

- **GIVEN** 사용자가 `node-b`가 든 호스트 폴더의 `node.maintain`만 받았다
- **WHEN** 노드 화면에서 `node-b`의 유지보수를 켠다
- **THEN** `POST /nodes/{key}/maintenance`로 `{"enabled": true}`를 보내고(루트 `cluster.admin`이 있으면 `PUT /nodes/{key}`를 쓴다), 맡지 않은
  `node-a`에는 유지보수 동작이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 유지보수 API는 표시만 바꾸고 VM을 옮기지 않는다 | `crates/orbivisor-api/src/drain.rs::set_node_maintenance` `crates/orbivisor-api/src/drain.rs::set_maintenance_to` `crates/orbivisor-api/src/drain.rs::MaintenanceRequest` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` | 시험 |
| 유지보수·비우기·얼림 풀기는 그 노드의 `node.maintain`으로 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::NodeMaintain` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` `crates/orbivisor-api/tests/drain.rs::drain_puts_the_node_in_maintenance_and_creates_a_task` `crates/orbivisor-api/tests/ha.rs::a_frozen_offline_node_is_not_recovered_until_unfrozen` | 시험 |
| 유지보수 중이거나 꺼지는 중인 노드에는 VM을 새로 놓지 않는다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/balance.rs::target_node` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/src/scheduler.rs::node_fits_names_why_a_node_cannot_run_the_vm` `crates/orbivisor-api/tests/migrate.rs::migrate_checks_the_nodes` | 시험 |
| 비우기 요청은 노드를 유지보수로 바꾸고 그 노드에 Task를 만든다 | `crates/orbivisor-api/src/drain.rs::drain_node` `crates/orbivisor-api/src/drain.rs::start_drain` `crates/orbivisor-api/src/ceph.rs::check_ok_to_stop` | `crates/orbivisor-api/tests/drain.rs::drain_puts_the_node_in_maintenance_and_creates_a_task` `crates/orbivisor-api/tests/drain.rs::drain_of_an_empty_node_succeeds` `crates/orbivisor-api/tests/two_nodes.rs::drain_moves_running_vms_to_the_other_node` | 시험 |
| 위트니스와 오프라인 노드는 비우지 않는다 | `crates/orbivisor-api/src/drain.rs::start_drain` | `crates/orbivisor-api/tests/drain.rs::drain_needs_an_online_node_that_is_not_a_witness` | 시험 |
| 한 노드의 비우기는 한 번에 하나다 | `crates/orbivisor-api/src/drain.rs::start_drain` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` | `crates/orbivisor-api/tests/drain.rs::drain_puts_the_node_in_maintenance_and_creates_a_task` | 시험 |
| 모든 노드가 `node-drain`을 알릴 때만 비운다 | `crates/orbivisor-api/src/drain.rs::start_drain` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-api/tests/drain.rs::drain_needs_every_node_to_support_it` | 시험 |
| 비우기는 남기기로 한 VM 말고 모두 내보낸 뒤에 성공한다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::upgrade_vm_actions` `crates/orbivisor-api/src/tasks/drain.rs::incoming` `crates/orbivisor-api/src/tasks/drain.rs::wait_for_incoming` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-api/tests/two_nodes.rs::drain_moves_running_vms_to_the_other_node` `crates/orbivisor-api/tests/two_nodes.rs::drain_also_moves_a_vm_that_was_coming_in` `crates/orbivisord/tests/migration.rs` | 시험 |
| 이중화한 VM은 보조에 넘기고 보조가 떠날 때까지 기다린다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::being_protected` `crates/orbivisor-types/src/ft.rs::ft_pairs_on` `crates/orbivisor-api/src/ft/keep.rs::failed_starts` `crates/orbivisor-api/src/ft/keep.rs::started_at` `crates/orbivisor-api/src/scheduler.rs::pick_ft_secondary` | `crates/orbivisor-api/tests/drain.rs::an_unprotected_ft_vm_stops_the_drain` `crates/orbivisor-api/tests/drain.rs::the_drain_waits_for_an_ft_vm_that_is_being_protected_again` `crates/orbivisor-api/tests/drain.rs::the_drain_waits_when_the_node_for_the_second_copy_is_back` | 시험 |
| 보내기 수만큼 함께 옮긴다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::priority` `crates/orbivisor-types/src/admission.rs::limits` | `crates/orbivisor-api/tests/confidential.rs::a_drain_moves_cold_vms_together_and_counts_their_slots` `crates/orbivisor-api/tests/two_nodes.rs::ending_maintenance_stops_the_drain` | 시험 |
| 라이브로 옮길 노드는 스케줄러의 조건과 점수로 고른다 | `crates/orbivisor-api/src/tasks/drain.rs::pick_target` `crates/orbivisor-api/src/tasks/drain.rs::mark_planned` `crates/orbivisor-api/src/scheduler.rs::migration_fits_with` `crates/orbivisor-api/src/placement.rs::score_with` `crates/orbivisor-api/src/placement.rs::small_free` `crates/orbivisor-api/src/placement.rs::compare` | `crates/orbivisor-api/tests/drain.rs::drain_skips_nodes_that_cannot_take_the_vm` `crates/orbivisor-api/tests/drain.rs::drain_picks_the_less_busy_node` `crates/orbivisor-api/tests/drain.rs::drain_keeps_anti_affinity` | 시험 |
| 노드 로컬 디스크는 대상 노드의 같은 이름 풀로 복사한다 | `crates/orbivisor-api/src/tasks/drain.rs::begin_move` `crates/orbivisor-api/src/tasks/drain.rs::pick_target` `crates/orbivisor-api/src/scheduler.rs::migration_moves` `crates/orbivisor-api/src/scheduler.rs::replica_moves` | `crates/orbivisor-api/tests/drain.rs::local_disk_vms_go_to_a_node_that_can_use_the_same_pool` `crates/orbivisor-api/tests/drain.rs::local_disk_vms_go_to_their_replica_node_first` `crates/orbivisor-api/tests/drain.rs::a_replication_target_fits_with_its_replica_pool` `crates/orbivisor-api/tests/two_nodes.rs::drain_moves_vms_with_local_disks` | 시험 |
| hard affinity 묶음은 한 노드로 함께 간다 | `crates/orbivisor-api/src/tasks/drain.rs::bundle` `crates/orbivisor-api/src/tasks/drain.rs::begin_move` `crates/orbivisor-api/src/tasks/drain.rs::disks_blocked` `crates/orbivisor-api/src/tasks/drain.rs::target` `crates/orbivisor-api/src/placement.rs::affinity_partners` `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/scheduler.rs::cold_only` | `crates/orbivisor-api/tests/drain.rs::drain_moves_an_affinity_bundle_to_one_node` `crates/orbivisor-api/tests/drain.rs::drain_keeps_a_bundle_whose_partner_cannot_move_its_disks` `crates/orbivisor-api/tests/two_nodes.rs::a_partner_whose_migration_fails_stays_behind` | 시험 |
| GPU VM과 기밀 VM은 이동 정책대로 한다 | `crates/orbivisor-api/src/tasks/drain.rs::move_gpu_vm` `crates/orbivisor-api/src/tasks/drain.rs::mark_planned` `crates/orbivisor-api/src/scheduler.rs::schedule_with` `crates/orbivisor-api/src/scheduler.rs::gpu_step` `crates/orbivisor-api/src/scheduler.rs::cold_only` `crates/orbivisor-api/src/scheduler.rs::gpu_policy` `crates/orbivisor-api/src/scheduler.rs::cluster_gpu_policy` `crates/orbivisor-api/src/tasks/drain.rs::drain` | `crates/orbivisor-api/tests/gpu_moves.rs::a_drain_follows_the_gpu_policy_of_each_vm` `crates/orbivisor-api/tests/gpu_moves.rs::a_drain_uses_the_cluster_gpu_policy_when_the_vm_has_none` `crates/orbivisor-api/tests/confidential.rs::a_drain_follows_the_gpu_policy_for_confidential_vms` `crates/orbivisor-api/tests/confidential.rs::a_drain_moves_cold_vms_together_and_counts_their_slots` `crates/orbivisor-api/src/scheduler.rs::containers_are_moved_by_a_restart` | 시험 |
| 기다림마다 한도가 있고 Task 전체에는 없다 | `crates/orbivisor-api/src/tasks/drain.rs::settle` `crates/orbivisor-api/src/tasks/drain.rs::migration_wait` `crates/orbivisor-api/src/tasks/drain.rs::wait_migration` `crates/orbivisor-api/src/tasks/drain.rs::wait_for_incoming` `crates/orbivisor-api/src/tasks/drain.rs::begin_move` `crates/orbivisor-api/src/tasks.rs::execute` | `crates/orbivisor-api/tests/drain.rs::a_vm_that_stays_busy_is_reported` `crates/orbivisor-api/src/tasks/drain.rs::waiting_for_a_disk_copy_adds_the_disk_timeout` | 시험 |
| 다시 나타난 VM을 끝없이 옮기지 않는다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::MAX_GONE` `crates/orbivisor-api/src/tasks/drain.rs::outcome_reason` `crates/orbivisor-api/src/tasks/drain.rs::being_protected` `crates/orbivisor-api/src/ft.rs::yield_to_partner` | — | 코드 |
| 옮기지 못한 VM은 까닭과 함께 남기고 Task를 실패로 끝낸다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::settle_outcome` `crates/orbivisor-api/src/tasks/drain.rs::rejected` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/scheduler.rs::cold_only` | `crates/orbivisor-api/tests/drain.rs::vms_that_cannot_move_are_reported` `crates/orbivisor-api/tests/two_nodes.rs::drain_moves_vms_with_local_disks` `crates/orbivisor-api/tests/drain.rs::drain_skips_nodes_that_cannot_take_the_vm` | 시험 |
| 받을 노드가 없으면 막은 조건을 가려 적는다 | `crates/orbivisor-api/src/tasks/drain.rs::target` `crates/orbivisor-api/src/tasks/drain.rs::without_disks` `crates/orbivisor-api/src/tasks/drain.rs::disks_blocked` `crates/orbivisor-api/src/scheduler.rs::blocks_every_move` | `crates/orbivisor-api/tests/drain.rs::vms_that_cannot_move_are_reported` `crates/orbivisor-api/tests/drain.rs::local_disk_vms_that_cannot_move_are_reported` `crates/orbivisor-api/tests/drain.rs::local_disk_vms_without_room_anywhere_lack_capacity` `crates/orbivisor-api/tests/drain.rs::drain_reports_the_rules_that_leave_no_node` `crates/orbivisor-api/tests/drain.rs::a_partner_left_behind_without_room_lacks_capacity` | 시험 |
| 유지보수가 끝나면 비우기를 멈춘다 | `crates/orbivisor-api/src/tasks/drain.rs::in_maintenance` `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | `crates/orbivisor-api/tests/two_nodes.rs::ending_maintenance_stops_the_drain` | 시험 |
| 비우기는 그 노드의 파일 복원 세션을 먼저 닫는다 | `crates/orbivisor-api/src/tasks/drain.rs::drain` `crates/orbivisor-api/src/file_restore.rs::close_node_sessions` | `crates/orbivisor-api/tests/file_restore.rs::draining_the_node_closes_its_sessions` | 시험 |
| CLI의 유지보수 끄기는 멈추는 비우기를 알린다 | `crates/orbivisorctl/src/cli.rs::node_maintenance` `crates/orbivisorctl/src/cli.rs::put_node_at` `crates/orbivisorctl/src/cli.rs::SpecRetries` | `crates/orbivisorctl/src/cli.rs::node_maintenance_off_warns_about_a_running_drain` `crates/orbivisorctl/src/cli.rs::node_maintenance_off_succeeds_when_tasks_cannot_be_read` `crates/orbivisorctl/src/cli.rs::node_maintenance_retries_a_revision_mismatch` | 시험 |
| CLI의 비우기는 기다리거나 따라갈 방법을 알린다 | `crates/orbivisorctl/src/cli.rs::node_drain` `crates/orbivisorctl/src/client.rs::DRAIN_WAIT` | `crates/orbivisorctl/src/cli.rs::node_drain_starts_the_task` | 시험 |
| 웹은 비울 수 없는 노드의 비우기를 막고 까닭을 보인다 | `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/gpu/use/DrainGpu.tsx::DrainGpu` | `web/src/nodes/NodesPage.test.tsx` `web/src/gpu/use/DrainGpu.test.tsx` | 시험 |
| 웹은 맡은 노드의 유지보수만 바꾸게 하고 켜기 전에 묻는다 | `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/api/optimistic.ts::optimistic` | `web/src/nodes/NodesPage.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 195의 S3 인계 조건을 비우기 전에 확인한다. 유지보수 요청의 거절과 강제 진행은 `crates/orbivisor-api/tests/ceph.rs::the_last_gateway_node_warns_before_maintenance`의 단언이고, 비우기 자체와 사전 검사 순서는 코드 대조다. 후보 판정은 `ceph-lifecycle`에서 다룬다.
- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **이번 증분** — 계획 177·179에서 인계와 재보호 대기를 추가했다. 보조 후보가 돌아왔을 때의 대기와 다시 사라졌을 때의 실패를 모의 시험에서 단언한다. 계획 180의 노드 종료 미리 보기는 `change-rehearsal`에서 다룬다. 실제 비우기와 예행의 순서 차이는 `Q-420`이다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-09-node-maintenance-design.md`와 계획 39가 비우기·유지보수 CLI·기능 `node-drain`을 만들었다. 처음에는
    하나씩 옮기고 로컬 디스크 VM은 남겼다. 계획 42가 디스크 복사를, 계획 94·106이 GPU·기밀 VM의 이동 정책을, 계획 118이 보내기 수만큼 함께
    옮기기와 줄 순서를, 계획 149가 꺼서 옮기기까지 함께 옮기기를 더했다(118은 규칙 부분을 읽었고 94·106은 설계의 비우기 부분만 읽었다.
    42·149는 코드 주석과 안내서로 짚었다).
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 8절·17절과 계획 50이 종료 정책, 종료 표시, 얼림 풀기, systemd 순서를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`(계획 101)가 권한 `node.maintain`과 `POST /nodes/{key}/maintenance`를 더했다.
  - 설계 `docs/superpowers/specs/2026-12-23-plan148-node-bulk-migrate-design.md`는 노드를 유지보수로 두지 않고 고른 VM만 옮기는 화면이다.
    서버를 바꾸지 않아 이 스펙에는 요구사항이 없다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 노드 유지보수와 비우기, "함께 옮기기(계획 118)" — 친화 묶음·GPU·기밀 VM은 혼자 옮긴다 — 도는 옮기기가 끝나기를 기다려 시작하는 것은 친화 묶음뿐이고
    꺼서 옮기는 GPU·기밀 VM은 보내기 수 안에서 함께 간다(같은 절의 "무엇을, 어떻게"는 코드와 같다).
    `crates/orbivisor-api/src/tasks/drain.rs::drain`
  - 같은 절 — 비우기는 admin이고 유지보수 켜기·끄기는 노드 수정 `PUT /nodes/{key}`(admin)다 — 유지보수는 `POST /nodes/{key}/maintenance`로도 되고, 둘 다
    권한은 그 노드의 `node.maintain`이다(`docs/guide/folders.md`에는 있다). `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
  - 같은 절의 머리와 `POST /nodes/{key}/drain`의 API 설명, CLI `node drain`의 도움말, 웹 비우기 확인 문구(`nodes.drain.description`) — VM을 하나씩 옮긴다 — 보내기 수(기본 2)만큼 함께 옮긴다.
  - CLI `node drain`의 도움말 — 로컬 풀 디스크 VM은 옮기지 못한다 — 디스크를 같은 이름의 풀로 복사해 옮긴다.
    `crates/orbivisorctl/src/cli.rs::NodeCmd`
  - `docs/guide/cluster.md` 노드 유지보수와 비우기의 머리 — 로컬 디스크 VM은 복제본이 있는 노드를 먼저 고른다 — HA 그룹 우선순위, soft 벌점, 부하 점수가
    모두 같을 때만 복제본이 있는 노드가 먼저다. `crates/orbivisor-api/src/tasks/drain.rs::pick_target`
  - 같은 절 "무엇을, 어떻게"와 설계 2026-11-09 §7 — 사라졌다 다시 나타난 VM을 세 번까지 다시 본다 — 처음을 넣어 세 번까지만 옮기려 하고(다시 보는 것은
    두 번), 세 번째로 다시 나타나면 `busy`다. `crates/orbivisor-api/src/tasks/drain.rs::MAX_GONE`
  - 웹 유지보수 확인 문구 `nodes.maintenance.noNew`(`web/src/i18n/ko.json`) — 이 노드에 고정한 꺼진 VM은 유지보수를 끝낼 때까지 켤 수 없다 — 켤 수 있는 다른
    노드가 있으면 그 노드로 바꿔 켠다(`vm-power`). `crates/orbivisor-api/src/vms.rs::start_spec`
- **관련 관찰** `Q-1959` — 비우기 창에서 실행 요청 수와 옮길 수 있는 수가 달랐던 관찰이다. 실제 비우기는 실행하지 않았다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - "다시 나타난 VM을 끝없이 옮기지 않는다"는 근거가 `코드`다. 이중화 인계 실패를 보는 시험은 있으나 돌아온 VM에 대한 `moved`·`gone` 검사 순서를 확인하는 시험은 찾지 못했다.
  - 유지보수 API는 표시만 바꾸고 VM을 옮기지 않는다: 도는 VM이 남는 것과 감사 설명, "이미 그 값이다", "위트니스", "오프라인 노드", "노드가 계속 바뀐다".
  - 유지보수 중이거나 꺼지는 중인 노드에는 VM을 새로 놓지 않는다: "호스트가 꺼지는 중인 노드"는 공통 조건 함수만 시험하고 부르는 곳마다 보지는 않는다.
  - 한 노드의 비우기는 한 번에 하나다: "서로 다른 노드의 API로 함께 왔다".
  - 이중화 재보호 대기의 공통 기한, `solo` 및 연속 실패 1회 이상일 때의 분기, `paused`와 남은 보조 대기 만료는 코드로만 확인했다.
  - 비우기는 남기기로 한 VM 말고 모두 내보낸 뒤에 성공한다: "꺼졌거나 꺼지는 중인 VM", "클러스터 업그레이드가 처리를 고른 VM".
  - 보내기 수만큼 함께 옮긴다: "HA 우선순위"(메모리·이름 차례도 직접 단언하는 시험을 찾지 못했다). 시험의 수는 기본값 2다.
  - 라이브로 옮길 노드는 스케줄러의 조건과 점수로 고른다: HA 그룹 우선순위와 soft 벌점의 차례, 함께 도는 라이브 옮기기가 잡은 자리.
  - hard affinity 묶음은 한 노드로 함께 간다: "다른 옮기기가 도는 중이다", "구성원에 GPU VM이 있다", "일반 VM의 묶음에 이중화한 VM이 있다", 일반 격리 컨테이너와 로컬 ISO가 든 구성원(혼자인 VM은
    `crates/orbivisor-api/tests/drain.rs::vms_with_a_local_iso_are_reported`가 본다).
  - GPU VM과 기밀 VM은 이동 정책대로 한다: "남은 메모리가 모자란 노드", "꺼서 옮길 노드가 없다", "끄지 못했다".
  - 기다림마다 한도가 있고 Task 전체에는 없다: "확인한 뒤 다른 작업이 끼었다", "들어오는 마이그레이션이 끝나지 않는다", "한도를 넘긴 옮기기", 600초 제한을 받지 않는 것.
  - 옮기지 못한 VM은 까닭과 함께 남기고 Task를 실패로 끝낸다: "옮기려는 사이 사라졌다", "막은 까닭이 여러 가지다", "도중에 orbivisord가 다시 시작했다".
  - 받을 노드가 없으면 막은 조건을 가려 적는다: "모든 후보가 CPU에 막힌다"(까닭을 고르는 함수만 `scheduler.rs`의 단위 시험이 본다).
  - 유지보수가 끝나면 비우기를 멈춘다: "Task를 취소한다".
  - 비우기는 그 노드의 파일 복원 세션을 먼저 닫는다: 옮기기보다 먼저인 것과 닫지 못한 세션.
  - CLI의 비우기는 기다리거나 따라갈 방법을 알린다: 24시간 한도.
  - 웹은 맡은 노드의 유지보수만 바꾸게 하고 켜기 전에 묻는다: "답이 오기 전과 실패했을 때"(시험은 실패의 까닭을 알리는 것만 본다).
- **다루지 않는 것**:
  - 호스트 종료 정책 `shutdown_policy`, 종료 표시 `status.shutdown`을 쓰고 지우는 때, 정책이 켜고 끄는 유지보수, 얼린 노드의 HA VM, 얼림 풀기의 동작(CLI `node unfreeze`와
    웹의 메뉴) — `host-shutdown`(얼림 풀기의 권한과 종료 표시가 있는 노드에 VM을 새로 놓지 않는 것은 이 스펙이 다룬다)
  - 유지보수·비우기 전에 Ceph에 묻기(409 `ceph_not_ok_to_stop`, `force`, CLI `--force`)와 `noout` — `ceph-lifecycle`(종료 정책이 묻지 않는 것은 `host-shutdown`)
  - 오버커밋 한도에 막힌 비우기와 그 까닭 — `overcommit`, 노드 로컬 ISO가 든 VM을 남기는 것 — `install-media`
  - 노드 쓰기 `PUT /nodes/{key}`와 노드 목록의 유지보수·종료 표시 칸 — `nodes`
  - 유지보수 노드에 고정된 꺼진 VM 켜기 — `vm-power`, 만들기·고치기에서 유지보수 노드 고르기 — `vm-config`
  - 라이브 마이그레이션의 나머지 거절 — `live-migration`, 디스크 복사 — `local-disk-migration`, 옮기기의 줄과 `migration.send`의 뜻 — `migration-admission`, 꺼서 옮기기와
    `gpu_policy` — `cold-move`, 노드 상세에서 고른 VM 옮기기(계획 148) — 라이브는 `live-migration`, 꺼서 옮기기는 `cold-move`
  - 배치 규칙과 HA 그룹의 뜻 — `placement-rules`·`ha-groups`, 부하 점수 — `placement-scoring`, 유지보수 중 최적 배치가 쉬는 것 — `optimal-placement`, 복제본 — `local-replication`,
    호스트 예약 — `host-reserve`, 전용 CPU·hugepages — `numa-pinning`
  - 죽은 노드의 HA VM 복구와 watchdog — `ha-recovery`, 유지보수 중인 노드의 상태 검사 — `ha-checks`(끄기 요청을 넘기지 않는 것)·`ha-check-conditions`(트리 검사의
    대응을 하지 않는 것), 끊김을 세지 않는 것 — `ha-flap`, 비우기 미리 보기의 셈 — `ha-simulation`, 그것을 보이는 노드 상세 화면 — `nodes`
  - 노드 재우기·깨우기가 켜고 끄는 유지보수 — `node-standby`·`dpm`, 클러스터 업그레이드가 VM마다 고를 수 있는 처리와 그 기본, 노드를 비우는
    차례 — `cluster-upgrade`(비우기 Task가 `stay`·`cold`를 따르는 것은 이 스펙이 다룬다), 클러스터 사이 옮기기 — `fleet-move`·`fleet-incoming`
  - 유지보수가 다른 기능에 미치는 것: 노드 경보가 조용한 것 — `alert-rules`·`alerts`, 헬스 체크의 `maintenance` — `api-availability`, SDN 중앙 후보에서 빠지는
    것 — `sdn-auto`, 진단의 `node_maintenance` — `diagnose`, HA 용량 예약이 그 노드의 VM을 세는 것 — `ha-recovery`, 볼륨 만들기와 백업의 노드
    고르기가 유지보수를 보지 않는 것 — `volumes`·`backups`
  - Task의 공통 규칙 — `tasks`, 파일 복원 세션 — `file-restore`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 위임받은 사람은 CLI로 유지보수를 바꿀 수 없다. 지금 동작 — `node maintenance`는 `PUT /nodes/{key}`로 쓰는데 이 경로는 루트의
    `cluster.admin`을 요구해, `node.maintain`만 가진 사람은 403이다. 의심하는 까닭 — 계획 101이 그 사람을 위해 `POST /nodes/{key}/maintenance`를 만들었고 웹은
    권한에 따라 그 길을 쓰며, `docs/guide/folders.md`의 예는 위임받은 사람이 노드를 유지보수에 넣고 뺀다고 한다. CLI의 비우기와 얼림 풀기는 위임으로도
    된다. 앵커 — `crates/orbivisorctl/src/cli.rs::node_maintenance`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`,
    `web/src/nodes/NodeActions.tsx::useNodeActions`.
  - 결함 의심(대장 `Q-359`): 손으로 한 비우기와 종료 정책 `migrate`의 비우기도 업그레이드의 `stay`·`cold`를 따른다. 지금 동작 — `scheduled`가 아닌 미완료(일시정지·막힘 포함) 업그레이드의
    노드 목록에 그 노드가 있기만 하면, 그 노드의 차례가 아니거나 이미 끝났어도 `stay`인 VM을 남긴 채 성공하고 남긴 VM을 알리지 않는다. 의심하는 까닭 —
    계획 118은 그 노드를 지금 올리는 업그레이드의 처리를 읽는다고 하고, 안내서는 비우기의 성공이 노드가 빈 것이라고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/drain.rs::upgrade_vm_actions`.
  - 결함 의심: 다른 클러스터와 주고받는 중인 VM을 두고 비우기가 성공한다. 지금 동작 — 받는 예약(`incoming`)과 보내는 중(`fleet_move`)인 VM을 옮기지도 기다리지도
    않아, 보내는 VM이 아직 이 노드에서 돌아도 성공한다. 의심하는 까닭 — 설계 `docs/superpowers/specs/2026-12-06-fleet-design.md` §10.3은 보내는 노드와 받는 노드의
    비우기가 그 VM을 기다린다고 하고, 클러스터 안의 들어오는 마이그레이션은 기다린다. 앵커 — `crates/orbivisor-api/src/tasks/drain.rs::drain`,
    `crates/orbivisor-types/src/vm.rs::fleet_held`.
  - 결함 의심(대장 `Q-361`): 업그레이드에서 `cold`를 고른 GPU VM·기밀 VM이 그대로 비우기를 막는다. 지금 동작 — `cold`는 라이브로 옮길 수 있는 VM에만 먹고, GPU VM·기밀 VM은 고른
    값과 상관없이 `gpu_policy`를 따라 기본 `block`이면 비우기가 실패해 업그레이드가 멈춘다. 의심하는 까닭 — 업그레이드 계획은 GPU VM·기밀 VM에도 `cold`를 고르게
    하고 계획 118은 `cold`를 꺼서 옮기기로 적는다. 앵커 — `crates/orbivisor-api/src/tasks/drain.rs::drain`(`force_cold`),
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::classify`.
  - 결함 의심(대장 `Q-394`, 주인은 `placement-scoring`): 비우기는 VM마다의 부하를 비운 점수를 써서 노드 메모리를 두 번 세어 덜 나은 노드를 고를 수 있다. 앵커 —
    `crates/orbivisor-api/src/score.rs::node_use`, `crates/orbivisor-api/src/score.rs::without_vms`.
  - 위트니스의 유지보수: 유지보수 API는 끄기까지 409로 거절하지만 `PUT /nodes/{key}`는 위트니스에도 받고, 웹은 위트니스에도 유지보수 메뉴를 보인다.
    둘 가운데 무엇이 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/drain.rs::set_node_maintenance`,
    `crates/orbivisor-api/src/resources.rs::update_node`.
  - 원하는 상태는 `running`인데 켜지지 못한 VM(phase가 `failed` 등)이 있으면 비우기가 그 VM을 `[migration] timeout`까지 기다린 뒤 `busy`로 남기고, 그동안 다음 VM을
    시작하지 않는다. 이런 VM까지 기다리는 것이 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/tasks/drain.rs::settle`.
