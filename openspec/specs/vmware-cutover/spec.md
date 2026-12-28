# vmware-cutover

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 72, 121 · 안내서 `docs/guide/backup.md#vcenter-일괄-이전과-따뜻한-이전`

## Purpose

VMware 이전 계획에 든 VM 하나(항목, 종류 `vmware-vm`)를 Orbivisor로 넘기는 마지막 단계다. 전환은 원본을 끄고 마지막으로 바뀐 내용을 옮긴 뒤
같은 VM을 만들어 켜며, 도중에 실패하면 원본을 되살린다. 운영자는 전환한 VM을 확인한 뒤 원본으로 되돌리거나 마무리하고, 전환하기 전의
항목은 다시 하거나 취소한다.

## Requirements

### Requirement: 항목은 루트의 읽기 권한으로 조회한다

API는 `GET /vmware-vms`와 `GET /vmware-vms/{key}`에서 루트의 `system.read`를 요구하고, `migration`을 받으면 그 계획의 항목만 돌려줘야
한다(SHALL).

#### Scenario: 계획 하나의 항목

- **GIVEN** 계획 `wave1`에 항목이 하나 있고 다른 계획에도 항목이 있다
- **WHEN** `GET /vmware-vms?migration=wave1`을 부른다
- **THEN** 200이고 `items`는 그 하나다

#### Scenario: 없는 계획

- **WHEN** `GET /vmware-vms?migration=nope`을 부른다
- **THEN** 404다

#### Scenario: 항목의 기록

- **GIVEN** 항목에 사건이 20개 넘게 생겼다
- **WHEN** `GET /vmware-vms/wave1-web01`을 부른다
- **THEN** `status.history`에는 최근 20개만 오래된 것부터 있다

### Requirement: 전원을 다루는 동작은 대상 폴더의 권한을 요구한다

API는 전환·되돌리기·마무리에 루트의 `system.read`와 대상 폴더의 `vm.create`·`vm.power`를 모두 요구하고, 다시 하기와 취소에는 루트의 `vm.create`를
요구하되 되돌림을 다시 하거나 전환을 시작했거나 원본을 끈 흔적이 남은 항목이면 앞의 셋도 함께 요구해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **WHEN** `viewer` 사용자가 `POST /vmware-vms/c1-db01/cutover`와 `POST /vmware-vms/c1-db01/finalize`를 부른다
- **THEN** 둘 다 403이다

#### Scenario: 되돌림이 실패한 항목

- **GIVEN** 항목이 `failed`이고 `cutover_step`이 남아 있다
- **WHEN** 루트의 `vm.create`만 가진 사용자가 다시 하기나 취소를 부른다
- **THEN** 403이다

#### Scenario: 대상 폴더

- **GIVEN** 계획의 폴더 규칙이 `mirror`이고 `under`가 폴더 `prod`다
- **WHEN** 덮어쓴 폴더가 없는 항목의 전환을 부른다
- **THEN** 권한은 아직 만들지 않은 하위 폴더가 아니라 `prod`에서 본다(`under`가 없으면 루트)

#### Scenario: 전원을 다루지 않는 다시 하기와 취소

- **GIVEN** 동기화가 실패해 `failed`인 항목이고 `cutover_step`과 `target_vm`이 없으며 이전이 원본을 끈 적이 없다
- **WHEN** 루트의 `vm.create`만 가진 사용자가 다시 하기나 취소를 부른다
- **THEN** 대상 폴더의 `vm.power`를 보지 않고 받는다

### Requirement: 모든 노드가 기능을 알릴 때만 항목을 움직인다

API와 Task 만들기는 기능 `vmware-migrate`를 알리지 않은 노드가 하나라도 있으면 항목 동작 다섯과 Task `vmware-cutover`·`vmware-revert`·
`vmware-cleanup`을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: Task 만들기

- **GIVEN** `vmware-migrate`를 알리지 않은 노드가 있다
- **WHEN** Task `vmware-cutover`, `vmware-revert`, `vmware-cleanup`을 만들려 한다
- **THEN** 모두 `cluster_upgrading`으로 거절되고, 그 노드가 기능을 알린 뒤에는 만들어진다

#### Scenario: 항목 동작

- **GIVEN** 같은 상태다
- **WHEN** `POST /vmware-vms/{key}/cutover`를 부른다
- **THEN** 항목을 찾기 전에 409 `cluster_upgrading`이다(`retry`·`cancel`·`revert`·`finalize`도 같다)

### Requirement: 전환은 복사를 마친 항목만 한 번에 하나씩 받는다

API는 `POST /vmware-vms/{key}/cutover`를 계획이 `running`이나 `paused`이고 항목이 `ready`·`syncing`·`rolled-back`이며 그 항목에 끝나지 않은 이전
Task가 없을 때만 받고, 요청 시각을 `cutover_requested_at`에 적은 뒤 Task `vmware-cutover`를 만들어 200으로 답해야 한다(SHALL).

#### Scenario: 전환을 받는다

- **GIVEN** 계획이 `running`이고 항목 `w1-web01`이 `syncing`이다
- **WHEN** 전환을 부른다
- **THEN** 200이고 답은 `item`과 만든 Task의 id인 `task`다
- **AND** Task는 항목의 노드에서 돈다. 그 노드가 오프라인이면 요청을 받은 노드에서 돈다

#### Scenario: 아직 복사 중이다

- **GIVEN** 항목이 `copying`이다
- **WHEN** 전환을 부른다
- **THEN** 409 `not_ready`다

#### Scenario: 계획이 돌지 않는다

- **GIVEN** 계획이 `cancelled`다
- **WHEN** 전환을 부른다
- **THEN** 409 `migration_state`다

#### Scenario: 다른 Task가 돌거나 요청이 겹친다

- **GIVEN** 항목의 `vmware-sync`가 끝나지 않았거나, 다른 요청이 그사이 항목을 바꿨다
- **WHEN** 전환을 부른다
- **THEN** 409 `migration_busy`이고 Task를 만들지 않는다

#### Scenario: 동시 수 한도가 찼다

- **GIVEN** 계획의 `limits.max_parallel`만큼 동기화나 전환이 이미 돌고 있다
- **WHEN** 다른 항목의 전환을 부른다
- **THEN** 한도를 보지 않고 받는다. 이렇게 만든 전환도 스케줄러가 한도를 셀 때는 들어간다

#### Scenario: 동기화가 멈춘 항목

- **GIVEN** 따뜻한 이전 항목이 `stop_after_days`를 넘겨 동기화가 멈춘 `syncing`이다
- **WHEN** 다시 하기 없이 전환을 부른다
- **THEN** 마지막 동기화가 언제였는지 보지 않고 받으며, 전환이 델타를 새로 돈다

### Requirement: 전환 요청은 원본 VM을 새로 읽어 막는 문제를 알린다

API는 전환 Task를 만들기 전에 대상 이름을 다른 VM이 쓰는지와, 원본에서 새로 읽은 VM에 막는 수준(`error`)의 문제가 있는지 보고, 어느 하나라도
그러면 409로 거절해야 한다(SHALL).

#### Scenario: 사용자 스냅샷이 생겼다

- **GIVEN** 따뜻한 이전 항목의 원본에 사용자 스냅샷 `nightly-backup`이 생겼다
- **WHEN** 전환을 부른다
- **THEN** 409 `preflight_blocked`이고 `details.problems[0].code`는 `vmware_snapshots`다
- **AND** 원본의 전원·설정·스냅샷은 그대로다

#### Scenario: 대상 이름을 다른 VM이 쓴다

- **WHEN** 이 항목이 만든 것이 아닌 VM이 대상 이름을 쓰는 동안 전환을 부른다
- **THEN** 원본에 묻기 전에 409 `name_taken`이다

#### Scenario: 경고 수준의 문제

- **GIVEN** 따뜻한 이전이 게스트 종료를 쓰는데 원본의 VMware Tools가 돌지 않는다
- **WHEN** 전환을 부른다
- **THEN** 요청은 받는다(이 문제는 요청에서는 경고이고 Task가 원본을 건드리기 전에 멈춘다)

#### Scenario: 원본이 다른 VM으로 바뀌었다

- **GIVEN** 항목이 가리키는 원본의 자리에 계획을 만들 때와 다른 VM이 있다
- **WHEN** 전환을 부른다
- **THEN** 409 `preflight_blocked`이고 `details.problems`에 `vmware_vm_replaced`가 있다

#### Scenario: 원본에 VM이 없다

- **GIVEN** 원본에서 그 VM이 지워졌다
- **WHEN** 전환을 부른다
- **THEN** 요청은 200이고, Task가 `vmware_vm_gone`으로 실패해 따뜻한 이전은 `syncing`, 차가운 이전은 `ready`로 남는다

#### Scenario: 원본을 읽지 못한다

- **WHEN** 원본에 연결하거나 로그인하지 못하는 동안 전환을 부른다
- **THEN** 502 `vmware_unreachable`이나 400 `vmware_auth`처럼 원본 연결의 오류로 끝나고, `cutover_requested_at`도 Task도 남지 않는다

### Requirement: 예약 전환은 정한 시각 뒤 항목마다 한 번만 한다

리더의 스케줄러는 `running`인 계획의 `cutover.at`이 지나면 회차를 하나 이상 마친 `ready`·`syncing` 항목 가운데 그 시각 뒤 전환을 요청한 적이 없는
것마다 `cutover_requested_at`을 먼저 적고 `vmware-cutover`를 만들어야 한다(SHALL).

#### Scenario: 시각이 지났다

- **GIVEN** `cutover.at`이 1000이고 `syncing` 항목과 `ready` 항목이 하나씩 있으며 계획의 동시 수 한도는 2다
- **WHEN** 1005에 스케줄러가 돈다
- **THEN** 두 항목의 전환이 새 전체 복사보다 먼저 만들어지고, 기록에 `scheduled cutover`가 남는다

#### Scenario: 되돌려진 항목

- **GIVEN** 예약 전환이 실패해 항목이 `rolled-back`이거나, `cutover_requested_at`이 1001이다
- **WHEN** 다음 회차가 돈다
- **THEN** 다시 전환하지 않는다

#### Scenario: 항목의 노드가 오프라인이다

- **WHEN** 시각이 지났지만 항목의 노드가 오프라인이거나 유지보수 모드다
- **THEN** 다른 노드로 보내지 않고 그 항목을 건너뛴다

#### Scenario: 계획이 멈춘 동안 시각이 지났다

- **GIVEN** 계획이 `paused`인 동안 `cutover.at`이 지났다
- **WHEN** 계획을 이어 간다
- **THEN** 멈춘 동안에는 전환을 만들지 않고, 이어 간 뒤 스케줄러의 다음 회차가 지난 시각의 전환을 만든다

#### Scenario: 예약한 전환이 시작하지 못했다

- **WHEN** 요청 시각을 적은 뒤 Task를 만들지 못했거나, 시작하기 전에 노드가 60초 넘게 오프라인이라 Task가 실패한다
- **THEN** 같은 시각으로는 다시 만들지 않고 항목에 오류를 남기지 않는다. 손으로 부르는 전환은 받는다

### Requirement: 전환은 걸음을 먼저 적고 끊기면 그 걸음부터 잇는다

Task `vmware-cutover`는 항목을 `cutting-over`로 바꾸고 `cutover_step`에 `preparing`, `stopping-source`, `final-sync`, `creating-vm`, `starting-vm`을 각
걸음의 일을 하기 전에 차례로 적으며, 그 Task를 돌리던 노드의 `orbivisord`가 다시 뜨면 적힌 걸음부터 이어야 한다(SHALL).

#### Scenario: 원본 보호를 적은 뒤 끊겼다

- **GIVEN** 항목이 `stopping-source`이고 바꿀 NIC와 옛 설명을 적었지만 원본은 바꾸기 전이다
- **WHEN** 전환을 잇는다
- **THEN** 원본의 지금 값과 견주어 NIC와 설명을 바꾸고 전환을 `done`까지 마친다

#### Scenario: VM을 만든 뒤 끊겼다

- **GIVEN** 항목이 `starting-vm`이고 `target_vm`의 VM이 있다
- **WHEN** 원본에 연결할 수 없는 동안 전환을 잇는다
- **THEN** 원본에 연결하지 않고 남은 걸음을 마쳐 `done`이 된다

#### Scenario: 전환할 상태가 아니다

- **GIVEN** 항목이 `done`이다
- **WHEN** 남은 `vmware-cutover` Task가 돈다
- **THEN** 아무것도 하지 않고 `skipped:`로 시작하는 경고와 함께 성공으로 끝난다

#### Scenario: 시작하기 전에 계획이 취소됐다

- **GIVEN** `vmware-cutover`가 만들어졌지만 아직 시작하지 않았다
- **WHEN** 계획이 취소된 뒤 그 Task가 돈다
- **THEN** 원본을 건드리지 않고 `skipped:`로 시작하는 경고와 함께 성공으로 끝난다

### Requirement: 원본을 건드리기 전에 다시 확인하고 켜진 채 한 번 더 옮긴다

전환 Task는 `preparing`에서 막는 문제, VMware Tools, 대상 이름, 원본 MAC의 겹침을 다시 보고 따뜻한 이전이면 원본이 켜진 채 델타 회차를 하나 돌며,
실패하면 원본을 끄지 않고 항목을 따뜻한 이전은 `syncing`, 전체 복사로 돌려보내지 않는 차가운 이전은 `ready`로 적어야 한다(SHALL).

#### Scenario: 켜진 채 델타가 실패한다

- **GIVEN** 따뜻한 이전 항목이고 원본이 스냅샷 만들기를 거절한다
- **WHEN** 전환이 돈다
- **THEN** Task는 실패하고 항목은 `syncing`, `error`는 `cutover stopped at preparing`으로 시작한다
- **AND** 원본은 켜져 있고 NIC·설명은 그대로다. 전환하기 전에 `rolled-back`이던 항목도 `syncing`이 된다

#### Scenario: Tools가 돌지 않거나 MAC이 겹친다

- **GIVEN** 게스트 종료를 쓰는데 Tools가 돌지 않거나, MAC을 지키는 규칙인데 원본의 MAC을 다른 VM이 쓴다
- **WHEN** 전환이 돈다
- **THEN** 회차를 돌기 전에 `vmware_no_tools` 또는 `mac_taken`을 담은 오류로 멈춘다

#### Scenario: 바뀐 양이 한도를 넘는다

- **GIVEN** `cutover.max_final_delta_gib`가 10이다
- **WHEN** 켜진 채 돈 회차의 델타 합이 10 GiB를 넘는다
- **THEN** `final_delta_too_large`를 담은 오류로 멈추고 원본을 끄지 않는다

### Requirement: 차가운 전환은 원본이 복사 뒤 그대로일 때만 한다

전환 Task는 차가운 이전에서 원본이 꺼져 있고 디스크 파일의 수정 시각이 복사할 때와 같을 때만 다음 걸음으로 가고, 시각이 다르면 항목을 전체 복사로
돌려보내야 한다(SHALL).

#### Scenario: 복사한 뒤 원본이 바뀌었다

- **GIVEN** 차가운 이전 항목이 `ready`가 된 뒤 원본 디스크가 바뀌었다
- **WHEN** 전환이 돈다
- **THEN** Task는 실패하고 항목은 `copying`이 되며 `error`에 `changed after the copy`가 있다
- **AND** 원본의 설명과 NIC는 바꾸지 않는다

#### Scenario: 원본이 켜져 있다

- **WHEN** 차가운 이전의 원본이 켜진 채 전환이 돈다
- **THEN** `vmware_powered_on`을 담은 오류로 멈추고 항목은 `ready`가 된다

#### Scenario: 수정 시각을 읽지 못한다

- **WHEN** 복사할 때나 지금의 수정 시각을 알 수 없다
- **THEN** 그 디스크는 견주지 않고 전환을 잇는다(지금 읽지 못한 때는 Task에 경고가 남는다)

### Requirement: 원본 보호는 옛 값을 적은 뒤 NIC와 설명을 바꾼다

전환 Task는 `cutover.protect_source`가 참(기본)이면 원본을 끄기 전에 켤 때 연결되는 NIC의 키와 옛 설명을 `source_changes`에 먼저 적고, 그 NIC의
`startConnected`를 끄고 이전했다는 설명을 옛 설명 앞에 붙여야 한다(SHALL).

#### Scenario: 전환을 마친 원본

- **GIVEN** 원본 `web01`에 NIC가 둘이고 설명이 있다
- **WHEN** 전환이 `done`이 된다
- **THEN** 두 NIC 모두 켤 때 연결되지 않고, 설명은 `Migrated to Orbivisor VM "web01"`로 시작해 옛 설명으로 끝난다
- **AND** `source_changes.old_annotation`은 옛 설명이다

#### Scenario: 보호를 껐다

- **GIVEN** 계획의 `cutover.protect_source`가 거짓이다
- **WHEN** 전환이 돈다
- **THEN** 원본의 NIC와 설명을 바꾸지 않고 끄기만 한다

### Requirement: 원본은 정한 방식으로 끄고 시간을 넘기면 켜 둔다

전환 Task는 `cutover.shutdown`이 `guest`(기본)이면 게스트 종료를 보내 `shutdown_timeout_s`(30~3600초, 기본 600)까지 기다리고 `power-off`이면 전원을
끄며, 끄지 못하면 바꾼 원본 설정을 되돌리고 항목을 따뜻한 이전은 `syncing`, 차가운 이전은 `ready`로 적어야 한다(SHALL).

#### Scenario: 게스트가 종료를 무시한다

- **GIVEN** 따뜻한 이전이고 게스트가 종료 요청에 반응하지 않는다
- **WHEN** 시간 한도가 지난다
- **THEN** 강제로 끄지 않고 항목은 `syncing`, `error`에는 `vmware_shutdown_timeout`이 있다
- **AND** 원본은 켜져 있고 NIC와 설명이 되돌려지며 대상 VM은 없다

#### Scenario: 전원 끄기

- **GIVEN** `cutover.shutdown`이 `power-off`다
- **WHEN** 전환이 원본을 끈다
- **THEN** 게스트에 묻지 않고 끄며 기록에 `source VM powered off`가 남는다

#### Scenario: 이미 꺼진 원본

- **WHEN** 차가운 이전의 전환이 이 걸음에 온다
- **THEN** 보호만 하고 끄지 않으며 `source_changes.powered_off_by_us`는 거짓으로 남는다

### Requirement: 멈춘 전환 뒤 늦게 꺼진 원본을 다시 켠다

시간을 넘긴 게스트 종료는 거둘 수 없으므로, 전환 Task는 한도와 같은 길이로 최대 120초를 더 지켜보고 그 뒤에는 보낸 시각부터 6시간 안에 이 항목의
동기화 회차가 돌면 그 회차가 원본이 꺼졌는지 보아, 꺼졌으면 다시 켜야 한다(SHALL).

#### Scenario: 더 지켜보는 동안 꺼졌다

- **WHEN** 한도를 넘긴 뒤 더 지켜보는 동안 게스트가 꺼진다
- **THEN** 전환은 `vmware_shutdown_timeout`으로 멈추고 원본은 NIC가 되돌려진 뒤 다시 켜진다

#### Scenario: 그 뒤에 꺼졌다

- **GIVEN** 계획이 `running`이고, 더 지켜본 뒤에도 켜져 있어 `shutdown_sent_at`이 적혔다
- **WHEN** 원본이 꺼지고 다음 동기화가 돈다(다음 동기화는 300초 안으로 당겨진다)
- **THEN** 동기화는 원본을 켜고 `shutdown_sent_at`을 지우며 감사 `vmware-vm.source-power-on`을 남긴다

#### Scenario: 6시간이 지났다

- **WHEN** 보낸 지 6시간이 지난 뒤 동기화가 꺼진 원본을 본다
- **THEN** 켜지 않고 항목의 `warnings`에 원본이 꺼져 있다는 말을 남긴다

#### Scenario: 표시가 남은 채 다시 전환한다

- **GIVEN** `shutdown_sent_at`이 남아 있고 원본이 꺼져 있다
- **WHEN** 다시 전환한다
- **THEN** 전환이 원본을 끈 것으로 적어(`powered_off_by_us`) 되돌림이 원본을 켜게 한다

### Requirement: 마지막 델타는 꺼진 원본에서 옮긴다

전환 Task는 따뜻한 이전의 `final-sync`에서 원본이 꺼져 있을 때만 델타 회차를 하나 돌려 끄기 바로 전의 쓰기까지 대상 볼륨에 옮기고, 원본에 남은
Orbivisor 스냅샷을 지워야 한다(SHALL).

#### Scenario: 끄기 전의 쓰기

- **GIVEN** 마지막 동기화 뒤 게스트가 디스크에 썼다
- **WHEN** 전환이 `done`이 된다
- **THEN** 대상 볼륨의 내용은 원본 디스크와 바이트까지 같고 원본에 Orbivisor 스냅샷이 없다

#### Scenario: 끄는 동안 다른 스냅샷이 생겼다

- **GIVEN** 원본을 끄는 동안 백업 제품이 스냅샷 `veeam-temp`를 만들었다
- **WHEN** 마지막 델타가 돈다
- **THEN** 구역을 읽기 전에 멈추고 `cutover failed at final-sync`로 되돌리며 그 스냅샷은 지우지 않는다

#### Scenario: 원본이 다시 켜졌다

- **WHEN** 마지막 델타를 시작할 때나 대상 VM을 만들기 바로 전에 원본이 켜져 있다
- **THEN** `the source VM was powered on during the cutover`로 실패해 되돌린다

### Requirement: 대상 VM은 계획의 규칙과 원본의 지금 구성으로 만든다

전환 Task는 `creating-vm`에서 원본이 꺼진 것을 확인하고 VM의 id를 `target_vm`에 먼저 적은 뒤, 대상 볼륨을 `ready`로 바꾸고 계획의 규칙과 덮어쓰기로
맞춘 VM을 꺼진 채 만들어야 한다(SHALL).

#### Scenario: VM이 만들어진다

- **WHEN** 디스크 둘인 원본 `web01`의 전환이 이 걸음을 지난다
- **THEN** 이름이 `web01`인 VM이 `target_vm`의 id로 있고 두 대상 볼륨은 `ready`다

#### Scenario: 폴더의 할당량을 넘는다

- **GIVEN** 대상 폴더의 VM 상한이 2이고 이미 2대가 있다
- **WHEN** 전환이 VM을 만든다
- **THEN** 오류에 `cutover failed at creating-vm`과 `would use 3 of 2 VMs`가 있고 항목은 `rolled-back`이다

### Requirement: 대상 VM은 원본이 쓰던 IP를 예약한다

전환 Task는 규칙의 `reserve_ips`가 참(기본)이고 항목에 덮어쓴 `ips`가 없으면, 원본의 MAC을 지켜 SDN 네트워크에 붙는 NIC마다 VMware Tools가 그
MAC으로 알린 주소 가운데 서브넷 안의 것을 주소 체계마다 하나씩 대상 VM에 예약해야 한다(SHALL).

#### Scenario: 서브넷 안의 주소

- **GIVEN** Tools가 NIC 하나의 주소로 대상 네트워크의 서브넷 안에 있는 IPv4 주소 둘을 알렸다
- **WHEN** 전환이 VM을 만든다
- **THEN** 먼저 알린 주소 하나가 그 NIC의 `ips`에 들어간다

#### Scenario: 서브넷 밖의 주소

- **GIVEN** Tools가 알린 주소가 대상 네트워크의 서브넷 밖이다
- **WHEN** 전환이 VM을 만든다
- **THEN** 그 주소를 예약하지 않고 Task에 `is outside the subnets of network`를 담은 경고를 남기며, 전환은 이어진다

#### Scenario: 그사이 다른 VM이 쓰는 주소

- **GIVEN** 예약할 주소를 다른 VM이 이미 쓴다
- **WHEN** 전환이 VM을 만든다
- **THEN** 서브넷의 다른 빈 주소를 주고 Task에 경고를 남기며, 전환은 이어진다

#### Scenario: 덮어쓴 주소를 쓸 수 없다

- **GIVEN** 항목의 덮어쓰기에 `ips`가 있고 그 주소를 다른 VM이 이미 쓴다
- **WHEN** 전환이 VM을 만든다
- **THEN** 다른 주소로 바꾸지 않고 VM 만들기가 실패해 되돌린다

### Requirement: 폴더 따라 만들기는 원본의 폴더 경로를 다시 만든다

전환 Task는 폴더 규칙이 `mirror`이고 덮어쓴 폴더가 없으며 모든 노드가 기능 `folders`를 알리면, 데이터센터 아래 원본 VM 폴더 경로의 마디마다 `under`
아래에서 VM을 담는 폴더를 영문 대소문자를 가리지 않고 찾고, 없으면 만들어 마지막 폴더에 VM을 두어야 한다(SHALL).

#### Scenario: 경로의 일부만 있다

- **GIVEN** 원본의 폴더 경로가 `Prod/Web`이고 `under` 아래에 폴더 `prod`만 있다
- **WHEN** 전환이 VM을 만든다
- **THEN** `prod` 아래에 `Web`을 만들고 VM을 그 폴더에 둔다

#### Scenario: 이름을 쓸 수 없다

- **GIVEN** 루트에 같은 이름의 VM 폴더와 공간이 함께 있거나, 하위 자리의 이름을 VM을 담지 않는 폴더가 쓴다
- **WHEN** 전환이 VM을 만든다
- **THEN** 폴더를 고르거나 만들 수 없다는 오류로 실패해 되돌린다

#### Scenario: 다시 만들 경로가 없다

- **GIVEN** 원본 VM이 데이터센터의 VM 폴더 바로 아래에 있거나, `folders`를 알리지 않은 노드가 있다
- **WHEN** 전환이 VM을 만든다
- **THEN** 하위 폴더를 만들지 않고 VM을 `under`에 둔다(`under`가 없으면 루트)

### Requirement: 함께 쓰던 디스크는 한 공유 볼륨으로 붙인다

전환 Task는 같은 계획의 다른 항목이 복사를 맡은 multi-writer 디스크를 다시 복사하지 않고 그 공유 볼륨을 대상 VM에 붙이며, 아직 복사되지 않았으면
원본을 건드리기 전에 멈춰야 한다(SHALL).

#### Scenario: 맡은 항목이 아직 복사하지 않았다

- **GIVEN** 차가운 계획의 `qa`와 `qb`가 디스크 하나를 함께 쓰고 `qa`가 복사를 맡는다
- **WHEN** `qa`가 복사하기 전에 `qb`를 전환한다
- **THEN** 오류에 `is not copied yet`이 있고 `qb`는 `ready`로 남으며 VM을 만들지 않는다

#### Scenario: 복사한 뒤

- **GIVEN** `qa`의 복사가 끝났다
- **WHEN** `qb`와 `qa`를 차례로 전환한다
- **THEN** 두 VM의 디스크가 같은 볼륨을 가리키고 `shared`가 참이다

#### Scenario: 맡을 항목이 없어졌다

- **GIVEN** 복사를 맡던 항목이 실패하거나 취소되어 볼륨이 없고 이제 이 항목의 차례다
- **WHEN** 이 항목을 전환한다
- **THEN** 전환은 실패로 끝나고 항목은 `copying`으로 돌아가 그 디스크를 복사한다

#### Scenario: 공유 디스크를 모르는 노드가 있다

- **GIVEN** 함께 쓰던 디스크가 있는 VM이고 기능 `shared-disks`를 알리지 않은 노드가 있다
- **WHEN** 전환이 원본을 끈 뒤 VM을 만들려 한다
- **THEN** `does not support shared disks yet`를 담은 오류로 실패해 되돌린다

### Requirement: 전환은 켜진 것을 보고 내린 시간을 남긴다

전환 Task는 규칙의 `start_after`가 참(기본)이면 대상 VM을 켜 5분 안에 `running`이 된 것을 보고, 거짓이면 꺼진 채 두고, 항목을 `done`으로 적으며
`stopping-source`에 들어선 때부터의 초를 `downtime_s`와 감사 `vmware-vm.cutover`에 남겨야 한다(SHALL).

#### Scenario: 켜는 전환

- **WHEN** 따뜻한 전환이 끝난다
- **THEN** 항목은 `done`, `cutover_step`은 없음, 대상 VM은 `running`이고 원본은 꺼져 있다
- **AND** 기록에 `cut over; downtime`으로 시작하는 사건이, 감사에 `vmware-vm cutover w1-web01 (downtime …)`이 있다

#### Scenario: 켜지 않는 전환

- **GIVEN** `start_after`가 거짓이다
- **WHEN** 전환이 끝난다
- **THEN** 항목은 `done`이고 대상 VM의 `spec.power`는 `stopped`이며, `downtime_s`는 VM을 만들 때까지의 초다

#### Scenario: 끝을 적지 못한다

- **WHEN** 과반수를 잃어 `done`을 쓰지 못한다
- **THEN** 1초부터 두 배씩 최대 30초 간격으로 다시 쓰고 대상 VM을 되돌리지 않는다

### Requirement: 켜졌을 수 있는 대상 VM은 자동으로 되돌리지 않는다

전환 Task는 `starting-vm`에서 이어 가거나 대상 VM에 이미 켜라는 요청이 있었으면, 켜지 못해도 되돌리지 않고 항목을 `done`으로 적되 오류를 남기고 VM과
디스크를 두어야 한다(SHALL).

#### Scenario: 이어 간 켜기가 실패한다

- **GIVEN** 항목이 `starting-vm`에서 끊겼고 대상 디스크에 새 VM이 쓴 내용이 있다
- **WHEN** 전환을 잇는데 VM이 켜지지 않는다
- **THEN** Task는 실패하고 항목은 `done`, `error`에는 `it and its disks were kept`가 있다
- **AND** 대상 디스크의 내용이 남고 원본은 켜지 않는다

### Requirement: 원본을 끈 뒤의 실패는 원본을 되살린다

전환 Task는 `final-sync`나 그 뒤 걸음이 실패하면, 대상 VM이 이미 켜졌을 수 있는 때가 아니면 대상 VM을 끄고 지우되 대상 볼륨을 남기고, 원본의 NIC와
설명을 되돌린 다음 전환이 끈 원본을 켜고 항목을 `rolled-back`으로, 대상 VM을 켜 본 따뜻한 이전이면 `copying`으로 적어야 한다(SHALL).

#### Scenario: 마지막 델타가 실패한다

- **WHEN** 마지막 델타의 스냅샷 지우기가 실패한다
- **THEN** 항목은 `rolled-back`이고 `error`는 `cutover failed at final-sync`로 시작한다
- **AND** 원본은 켜져 있고 NIC와 설명이 옛 값이며, 대상 VM은 없고 대상 볼륨은 `pending`, `source_changes`는 비어 있다
- **AND** 감사에 `vmware-vm.rollback`이 남고, 따뜻한 이전이면 곧 다음 델타가 돈다

#### Scenario: 전환이 끄지 않은 원본

- **GIVEN** 차가운 이전이라 원본이 처음부터 꺼져 있었다
- **WHEN** VM 만들기가 실패해 되돌린다
- **THEN** NIC와 설명만 되돌리고 원본을 켜지 않는다

#### Scenario: 다른 VM이 붙인 공유 볼륨

- **GIVEN** 대상 볼륨 하나를 먼저 전환한 다른 VM이 함께 쓴다
- **WHEN** 이 항목의 전환을 되돌린다
- **THEN** 그 볼륨은 바꾸지 않고 나머지 대상 볼륨만 `pending`으로 되돌린다

#### Scenario: 되돌리는데 대상 VM이 꺼지지 않는다

- **WHEN** 되돌리는 동안 대상 VM이 5분 안에 꺼지지 않거나, 꺼지기를 기다리는 사이 누가 다시 켠다
- **THEN** 되돌림은 실패하고, 대상 VM이 꺼진 것을 보지 못했으므로 원본을 켜지 않는다

### Requirement: 켜 본 뒤 되돌린 따뜻한 이전은 처음부터 다시 복사한다

전환 Task는 따뜻한 이전의 대상 VM을 켜다 실패해 되돌리면 대상 볼륨의 내용을 버리고 항목을 `copying`으로 돌려 전체 복사부터 다시 하게 해야
한다(SHALL).

#### Scenario: 대상 VM이 켜지지 않는다

- **WHEN** `starting-vm`에서 새 VM의 켜기가 실패한다
- **THEN** 항목은 `copying`이고 `rounds`는 0이며 디스크마다 `change_id`가 없고 대상 볼륨의 파일이 없다
- **AND** 원본은 켜져 있고, 다시 복사하기 전의 전환은 409 `not_ready`다

#### Scenario: 차가운 이전

- **WHEN** 차가운 이전의 대상 VM이 켜지지 않아 되돌린다
- **THEN** 대상 볼륨을 버리지 않고 항목은 `rolled-back`이다

### Requirement: 되돌림이 실패하면 손으로 할 일을 남기고 다시 하기로 잇는다

전환 Task는 대상 VM을 치우거나 원본을 되살리다 실패하면 항목에 `failed`와 `cutover_step`, 손으로 할 일을 적으며, API는 그렇게 적힌 항목의
`POST /vmware-vms/{key}/retry`를 받아 되돌림만 다시 하는 `vmware-cutover`를 하나만 만들어야 한다(SHALL).

#### Scenario: 원본을 켜지 못했다

- **WHEN** 되돌림에서 원본의 전원 켜기가 실패한다
- **THEN** 항목은 `failed`, `cutover_step`은 실패한 걸음이고 `error`에 `rollback failed`와 `power on web01 in vCenter`가 있다

#### Scenario: 다시 하기가 겹친다

- **WHEN** 같은 항목에 다시 하기 둘을 함께 부른다
- **THEN** 하나는 200과 Task, 다른 하나는 409 `migration_busy`다
- **AND** 그 Task가 끝나면 원본은 켜져 있고 항목은 `rolled-back`이다

#### Scenario: 다시 하기가 만들지 않은 Task

- **GIVEN** 항목이 되돌림 실패로 `failed`다
- **WHEN** `rollback_task`에 적히지 않은 `vmware-cutover`가 돈다
- **THEN** 원본과 항목을 건드리지 않고 성공으로 끝난다

#### Scenario: 실패의 감사

- **WHEN** 되돌림이 실패한다
- **THEN** 감사 `vmware-vm.rollback`에 `vmware-vm rollback w1-web01 failed:`로 시작하는 설명이 남는다
- **AND** 원본을 끄기 전에 멈춘 전환과 실패한 되돌리기·마무리는 요청의 감사만 있고, 결과는 Task와 항목의 기록에 남는다

### Requirement: 실패하거나 멈춘 항목은 앞선 자리에서 다시 한다

API는 `POST /vmware-vms/{key}/retry`를 받으면 계획이 `running`이나 `paused`일 때 `failed` 항목이나 동기화가 멈춘 `syncing` 항목만 받아, 복사를 시작하지
않았으면 미리 확인부터, 시작했으면 마친 회차에 맞는 상태로 되돌려야 한다(SHALL).

#### Scenario: 회차를 마친 따뜻한 항목

- **GIVEN** 회차를 하나 마친 뒤 동기화가 실패해 `failed`다
- **WHEN** 다시 하기를 부른다
- **THEN** 200이고 항목은 `syncing`이며 `error`가 없고 다음 동기화가 곧 돈다

#### Scenario: 다른 상태에서의 모습

- **WHEN** 회차를 마치지 못한 항목과, 회차를 마친 차가운 항목을 다시 한다
- **THEN** 앞은 `copying`, 뒤는 `ready`가 된다

#### Scenario: 다시 할 수 없다

- **WHEN** 돌고 있는 계획의 `ready` 항목을 다시 한다
- **THEN** 409 `vmware_vm_state`다(계획이 돌지 않으면 409 `migration_state`, 도는 Task가 있으면 409 `migration_busy`)

#### Scenario: 복사를 시작하지 않은 항목

- **GIVEN** 미리 확인에서 막혀 복사를 시작하지 못한 `failed` 항목이다
- **WHEN** 다시 한다
- **THEN** 원본을 새로 읽어 미리 확인을 다시 하고, 통과하면 `pending`이 된다
- **AND** 또 막히면 답은 200이지만 항목은 `failed`이고 `error`는 `preflight:`로 시작한다

#### Scenario: 기간이 지나 멈춘 동기화

- **GIVEN** `stop_after_days`가 지나 다음 동기화가 없는 `syncing` 항목이다
- **WHEN** 다시 한다
- **THEN** 다음 동기화가 곧 돌고, 멈출 날수는 다시 한 때부터 새로 센다

### Requirement: 되돌리기는 전환한 항목과 대상 VM의 이름을 요구한다

API는 `POST /vmware-vms/{key}/revert`를 항목이 `done`일 때만 받고, 본문 `confirm`이 대상 VM의 지금 이름과 다르면 400 `confirm_mismatch`로 거절해야
한다(SHALL).

#### Scenario: 이름이 틀렸다

- **GIVEN** 대상 VM의 이름이 `web01`이다
- **WHEN** `{"confirm": "web"}`으로 되돌리기를 부른다
- **THEN** 400 `confirm_mismatch`이고 대상 VM은 계속 돈다

#### Scenario: 되돌릴 수 있는 때

- **WHEN** 항목이 `finalized`나 `reverted`인데 되돌리기를 부른다
- **THEN** 409 `vmware_vm_state`다. `done`인 동안에는 전환한 지 얼마나 지났는지 보지 않는다

#### Scenario: 대상 VM을 이미 지웠다

- **WHEN** 대상 VM이 없는 `done` 항목을 되돌린다
- **THEN** `confirm`은 항목의 `target_name`과 견준다

### Requirement: 되돌리기는 대상 VM을 끄고 원본을 켠다

Task `vmware-revert`는 대상 VM을 지우지 않고 끈 다음 원본의 NIC와 설명을 되돌려 켜고, 남은 Orbivisor 스냅샷과 이전이 켠 CBT를 치운 뒤 항목을
`reverted`로 적어야 한다(SHALL).

#### Scenario: 되돌리기

- **GIVEN** 전환한 `web01`이 돌고 원본은 꺼져 있다
- **WHEN** 되돌리기가 끝난다
- **THEN** 대상 VM은 `spec.power`가 `stopped`인 채 남고 원본은 켜져 있으며 두 NIC가 켤 때 연결되고 설명은 옛 값, CBT는 꺼져 있다
- **AND** 감사에 `vmware-vm.revert`가 남고, 대상 VM에서 쓴 내용은 원본으로 옮기지 않는다

#### Scenario: 전환이 끄지 않은 원본

- **WHEN** 차가운 이전으로 옮긴 VM을 되돌린다
- **THEN** 이전하기 전에 꺼져 있던 원본도 켠다

#### Scenario: 원본에 닿지 못한다

- **WHEN** 되돌리는 동안 원본 호출이 실패한다
- **THEN** Task는 실패하고 항목은 `done`에 `revert failed:`로 시작하는 오류를 남기며, 다시 부르면 남은 것부터 한다

#### Scenario: 대상 VM이 꺼지지 않는다

- **WHEN** 대상 VM이 5분 안에 꺼지지 않거나, 꺼지기를 기다리는 사이 누가 다시 켠다
- **THEN** Task는 실패하고 원본을 켜지 않으며, 항목은 `done`에 `revert failed:`로 시작하는 오류를 남긴다

### Requirement: 마무리는 이전의 흔적만 치우고 원본 보호를 남긴다

API는 `POST /vmware-vms/{key}/finalize`를 항목이 `done`일 때만 받고, Task `vmware-cleanup`은 원본에 남은 Orbivisor 스냅샷과 이전이 켠 CBT만 치우고 원본
VM·디스크·NIC 설정·설명을 그대로 둔 채 항목을 `finalized`로 적어야 한다(SHALL).

#### Scenario: 마무리

- **WHEN** 전환한 `db01`을 마무리한다
- **THEN** 항목은 `finalized`이고 대상 VM은 남으며, 원본은 꺼진 채 NIC가 켤 때 연결되지 않고 이전했다는 설명이 남는다

#### Scenario: 전환하지 않은 항목

- **WHEN** `syncing` 항목을 마무리한다
- **THEN** 409 `vmware_vm_state`다

#### Scenario: CBT를 끄지 못한다

- **WHEN** 마무리 중 원본이 CBT 끄기를 거절한다
- **THEN** 항목은 `done`에 오류를 남기고 대상 VM은 그대로이며, 다시 마무리할 수 있다

### Requirement: 취소는 전환하지 않은 항목만 받는다

API는 `POST /vmware-vms/{key}/cancel`을 `cutting-over`·`done`이거나 끝난 항목이면 409 `vmware_vm_state`로 거절하고, 남긴 것이 없는 항목은 바로
`cancelled`로 적고 남긴 것이 있으면 Task `vmware-cleanup`을 만들어야 한다(SHALL).

#### Scenario: 전환한 항목

- **GIVEN** 항목이 `done`이다
- **WHEN** 취소를 부른다
- **THEN** 409 `vmware_vm_state`이고 대상 VM은 그대로다

#### Scenario: 복사를 시작한 항목

- **WHEN** 원본에 스냅샷이 있는 `failed` 항목을 취소한다
- **THEN** 200이고 `task`는 `delete_target`이 참인 `vmware-cleanup`이다

#### Scenario: 시작하지 않은 항목

- **WHEN** 스냅샷도 대상 볼륨도 없고 도는 Task도 없는 `pending` 항목을 취소한다
- **THEN** Task 없이 바로 `cancelled`다

#### Scenario: 도는 Task를 멈추려 한다

- **WHEN** 도는 `vmware-cutover`, `vmware-revert`, `vmware-cleanup`에 `POST /tasks/{key}/cancel`을 부른다
- **THEN** 409 `not_cancellable`이고 Task는 계속 돈다

### Requirement: 취소 정리는 이전이 만든 것만 지운다

취소의 `vmware-cleanup`은 항목에 적힌 Orbivisor 스냅샷, 이전이 켠 CBT, 되돌림이 남긴 대상 VM, 대상 볼륨을 치우고 `source_changes`에 적힌 대로 원본의
NIC·설명·전원을 되돌린 뒤 `cancelled`로 적으며, 그사이 전환된 항목은 건드리지 않아야 한다(SHALL).

#### Scenario: 따뜻한 항목을 취소한다

- **GIVEN** 원본에 Orbivisor 스냅샷이 둘 남아 있다
- **WHEN** 취소 정리가 끝난다
- **THEN** 두 스냅샷과 CBT, 대상 볼륨이 없고 항목은 `cancelled`다. 원본 VM과 디스크는 그대로다

#### Scenario: 다른 노드의 로컬 풀에 있는 볼륨

- **GIVEN** 대상 볼륨 하나가 다른 노드의 로컬 풀에 있다
- **WHEN** 취소 정리가 끝난다
- **THEN** 그 볼륨의 기록과 파일은 남고 기록에 그 노드가 지운다는 말이 있으며, 나머지 볼륨은 지운다

#### Scenario: 다른 VM이 붙인 공유 볼륨

- **WHEN** 대상 볼륨이 다른 VM에도 붙은 공유 볼륨이다
- **THEN** 지우지 않고 기록에 남겼다고 적는다

#### Scenario: 정리가 실패한다

- **WHEN** 스냅샷을 지우지 못한다
- **THEN** 항목은 `failed`이고 `error`는 `cleanup:`으로 시작하며 `cleanup_failures`가 1 는다. 다시 취소하면 남은 것부터 한다

### Requirement: CLI는 같은 API로 보내고 기다리면 결과를 알린다

CLI의 `vmware vm` 명령은 항목의 같은 이름 API를 부르고, `--wait`를 받은 `vmware vm cutover`·`vmware vm revert`·`vmware vm finalize`는 Task가 끝난 뒤 항목을
다시 읽어 상태를 출력해야 한다(SHALL).

#### Scenario: 전환을 기다린다

- **WHEN** `orbivisorctl vmware vm cutover w-web01 --wait`가 성공한다
- **THEN** `vmware-vm w-web01 is done (downtime 42s)`처럼 상태와 내린 시간을 출력한다

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl vmware vm revert w-web01 --confirm web01`을 부른다
- **THEN** 본문 `{"confirm": "web01"}`을 보내고 `is being reverted`와 Task id를 출력한다

#### Scenario: 다시 하기와 취소

- **WHEN** `vmware vm retry w-web01`과 `--wait` 없는 `vmware vm cancel w-web01`을 부른다
- **THEN** 앞은 `is syncing again`처럼 새 상태를, 뒤는 정리 Task가 있으면 `is being cancelled`와 그 id를 출력한다

### Requirement: 웹은 원본에 할 일을 보이고 되돌리기에 이름을 받는다

웹의 이전 상세 화면은 항목의 상태와 사용자의 권한에 맞는 동작만 두고, 전환 창에 VM마다 예상 내린 시간과 원본을 끄는 방식·보호 여부를 보이며,
되돌리기는 대상 VM의 이름을 그대로 적은 뒤에만 보내야 한다(SHALL).

#### Scenario: 전환 창

- **GIVEN** 예상 시간이 252초이고 게스트 종료를 쓰는 항목이다
- **WHEN** 항목을 골라 전환 창을 연다
- **THEN** 예상 시간 `4m 12s`, 마지막 델타, 게스트 종료의 한도, NIC를 끊어 둔다는 말이 보이고 확인해야 요청을 보낸다

#### Scenario: 전환할 수 없는 항목

- **WHEN** `copying` 항목을 고른다
- **THEN** 전환 단추는 눌리지 않고 취소 단추는 눌린다

#### Scenario: 되돌리기 창

- **WHEN** `done` 항목의 되돌리기 창을 연다
- **THEN** 전환 뒤 새 VM에 쓴 데이터가 돌아가지 않는다고 알리고, 이름을 적기 전에는 단추가 눌리지 않는다

#### Scenario: 항목의 서랍

- **WHEN** 항목 하나를 연다
- **THEN** 원본의 호스트·전원·Tools·IP, 디스크마다 크기와 복사한 만큼과 마지막 델타, 경고와 오류, 최근 것부터의 기록이 보인다
- **AND** 되돌리기와 마무리는 `done`에서만 보이고, 마무리는 그 뒤 되돌릴 수 없다고 알리는 창에서 확인해야 보낸다
- **AND** `vm.create`가 없는 사용자에게는 동작이 하나도 없다

#### Scenario: 되돌림이 실패한 항목

- **GIVEN** 항목이 `failed`이고 `cutover_step`이 남아 있다
- **WHEN** 서랍을 연다
- **THEN** 손으로 할 일이 알림으로 보이고 다시 하기 단추는 되돌림을 다시 한다고 말한다
- **AND** 대상 폴더의 `vm.power`가 없는 사용자에게는 다시 하기와 취소가 없다

#### Scenario: 여러 대 가운데 하나가 거절된다

- **WHEN** 여러 대를 골라 전환하거나 취소하는데 하나가 거절된다
- **THEN** 나머지도 모두 보내고, 거절된 VM의 이름과 까닭을 알린다
- **AND** 모두 거절되면 창이 닫히지 않고 까닭을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 항목은 루트의 읽기 권한으로 조회한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vmware_migrations.rs::list_items` `crates/orbivisor-api/src/vmware_migrations.rs::get_item` | — | 코드 |
| 전원을 다루는 동작은 대상 폴더의 권한을 요구한다 | `crates/orbivisor-api/src/vmware_migrations.rs::require_item_power` `crates/orbivisor-api/src/vmware_migrations.rs::touches_power` `crates/orbivisor-api/src/vmware_migrations/plan.rs::target_folder` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vmware_cutover.rs::cold_cutover_and_finalize` `crates/orbivisor-api/tests/vmware_cutover.rs::a_failed_rollback_reports_manual_steps_and_retry_finishes_it` | 시험 |
| 모든 노드가 기능을 알릴 때만 항목을 움직인다 | `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item` `crates/orbivisor-api/src/vmware_migrations.rs::retry_item` | `crates/orbivisor-api/src/tasks.rs::vmware_and_export_tasks_need_every_node` | 시험 |
| 전환은 복사를 마친 항목만 한 번에 하나씩 받는다 | `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item` `crates/orbivisor-api/src/vmware_migrations.rs::require_busy_free` `crates/orbivisor-api/src/vmware_migrations.rs::item_node` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` | 시험 |
| 전환 요청은 원본 VM을 새로 읽어 막는 문제를 알린다 | `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item` `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems` | `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` | 시험 (실기 미확인) |
| 예약 전환은 정한 시각 뒤 항목마다 한 번만 한다 | `crates/orbivisor-api/src/vmware_scheduler.rs::cutover_due` `crates/orbivisor-api/src/vmware_scheduler.rs::plan` `crates/orbivisor-api/src/vmware_scheduler.rs::act` | `crates/orbivisor-api/src/vmware_scheduler.rs::scheduled_cutovers_run_once_per_item_after_the_time` `crates/orbivisor-api/tests/vmware_cutover.rs::the_scheduler_cuts_over_at_the_scheduled_time` | 시험 |
| 전환은 걸음을 먼저 적고 끊기면 그 걸음부터 잇는다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::cutover` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::steps` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::set_step` `crates/orbivisor-api/src/tasks.rs::start` | `crates/orbivisor-api/tests/vmware_cutover.rs::a_resumed_stop_applies_the_recorded_protection` `crates/orbivisor-api/tests/vmware_cutover.rs::a_resumed_start_never_rolls_back_a_running_vm` | 시험 (실기 미확인) |
| 원본을 건드리기 전에 다시 확인하고 켜진 채 한 번 더 옮긴다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::prepare` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::target_problems` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_before_source` | `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` | 시험 (실기 미확인) |
| 차가운 전환은 원본이 복사 뒤 그대로일 때만 한다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::prepare` `crates/orbivisor-api/src/tasks/vmware.rs::flat_mtime` | `crates/orbivisor-api/tests/vmware_cutover.rs::cold_cutover_and_finalize` | 시험 (실기 미확인) |
| 원본 보호는 옛 값을 적은 뒤 NIC와 설명을 바꾼다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::protect_note` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisor-api/tests/vmware_cutover.rs::a_resumed_stop_applies_the_recorded_protection` | 시험 (실기 미확인) |
| 원본은 정한 방식으로 끄고 시간을 넘기면 켜 둔다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_before_source` `crates/orbivisor-types/src/vmware.rs::VmwareCutoverPolicy` | `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` `crates/orbivisor-api/tests/vmware_cutover.rs::the_scheduler_cuts_over_at_the_scheduled_time` | 시험 (실기 미확인) |
| 멈춘 전환 뒤 늦게 꺼진 원본을 다시 켠다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::shutdown_watch` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::recheck_shutdown` | `crates/orbivisor-api/tests/vmware_cutover.rs::a_slow_guest_shutdown_is_powered_on_again` `crates/orbivisor-api/tests/vmware_cutover.rs::a_shutdown_finishing_after_the_watch_is_powered_on_by_the_next_sync` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::a_late_shutdown_is_powered_on_only_within_the_watch` | 시험 (실기 미확인) |
| 마지막 델타는 꺼진 원본에서 옮긴다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::final_sync` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::require_source_off` `crates/orbivisor-api/src/tasks/vmware.rs::warm_round` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisor-api/tests/vmware_cutover.rs::a_snapshot_taken_during_the_cutover_rolls_it_back` `crates/orbivisord/tests/vmware_migration.rs::warm_migration_syncs_deltas_cuts_over_and_reverts` | 시험 (실기 미확인) |
| 대상 VM은 계획의 규칙과 원본의 지금 구성으로 만든다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target` `crates/orbivisor-api/src/vmware_migrations/plan.rs::map_vm` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisor-api/tests/vmware_cutover.rs::a_quota_exceeded_at_creation_rolls_back` | 시험 (실기 미확인) |
| 대상 VM은 원본이 쓰던 IP를 예약한다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::reserve_ips` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/ipam.rs::assign_new` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::tools_ips_are_reserved_on_sdn_networks_inside_the_subnets` | 시험 (실기 미확인) |
| 폴더 따라 만들기는 원본의 폴더 경로를 다시 만든다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::mirror_folder` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target` `crates/orbivisor-api/src/vmware_migrations/plan.rs::mirror_path` | — | 코드 (실기 미확인) |
| 함께 쓰던 디스크는 한 공유 볼륨으로 붙인다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::shared_volume` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::not_copied` `crates/orbivisor-api/src/vmware_migrations/plan.rs::shared_ready` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target` | `crates/orbivisor-api/tests/vmware_cutover.rs::multi_writer_disks_become_one_shared_volume` | 시험 (실기 미확인) |
| 전환은 켜진 것을 보고 내린 시간을 남긴다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_and_finish` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_target` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::finish` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::record_done` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::set_step` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisord/tests/vmware_migration.rs::warm_migration_syncs_deltas_cuts_over_and_reverts` | 시험 (실기 미확인) |
| 켜졌을 수 있는 대상 VM은 자동으로 되돌리지 않는다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_and_finish` | `crates/orbivisor-api/tests/vmware_cutover.rs::a_resumed_start_never_rolls_back_a_running_vm` | 시험 (실기 미확인) |
| 원본을 끈 뒤의 실패는 원본을 되살린다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::roll_back` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::remove_target_vm` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::restore_source` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_vm` | `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` `crates/orbivisor-api/tests/vmware_cutover.rs::a_quota_exceeded_at_creation_rolls_back` | 시험 (실기 미확인) |
| 켜 본 뒤 되돌린 따뜻한 이전은 처음부터 다시 복사한다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::roll_back` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::discard_target` | `crates/orbivisor-api/tests/vmware_cutover.rs::every_failing_step_leaves_the_source_running` | 시험 (실기 미확인) |
| 되돌림이 실패하면 손으로 할 일을 남기고 다시 하기로 잇는다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::fail_rollback` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::manual_steps` `crates/orbivisor-api/src/vmware_migrations.rs::retry_item` `crates/orbivisor-api/src/vmware_migrations.rs::rollback_pending` | `crates/orbivisor-api/tests/vmware_cutover.rs::a_failed_rollback_reports_manual_steps_and_retry_finishes_it` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::manual_steps_list_what_is_left` | 시험 (실기 미확인) |
| 실패하거나 멈춘 항목은 앞선 자리에서 다시 한다 | `crates/orbivisor-api/src/vmware_migrations.rs::retry_item` `crates/orbivisor-api/src/vmware_migrations.rs::not_started` `crates/orbivisor-api/src/vmware_migrations.rs::admit` | `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` | 시험 |
| 되돌리기는 전환한 항목과 대상 VM의 이름을 요구한다 | `crates/orbivisor-api/src/vmware_migrations.rs::revert_item` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` | 시험 |
| 되돌리기는 대상 VM을 끄고 원본을 켠다 | `crates/orbivisor-api/src/tasks/vmware/cutover.rs::revert` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_vm` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::restore_source` | `crates/orbivisor-api/tests/vmware_cutover.rs::warm_cutover_then_revert` `crates/orbivisord/tests/vmware_migration.rs::warm_migration_syncs_deltas_cuts_over_and_reverts` | 시험 (실기 미확인) |
| 마무리는 이전의 흔적만 치우고 원본 보호를 남긴다 | `crates/orbivisor-api/src/vmware_migrations.rs::finalize_item` `crates/orbivisor-api/src/tasks/vmware.rs::cleanup` `crates/orbivisor-api/src/tasks/vmware.rs::run_cleanup` | `crates/orbivisor-api/tests/vmware_cutover.rs::cold_cutover_and_finalize` `crates/orbivisor-api/tests/vmware_cutover.rs::cancelling_a_migration_keeps_cut_over_vms` | 시험 (실기 미확인) |
| 취소는 전환하지 않은 항목만 받는다 | `crates/orbivisor-api/src/vmware_migrations.rs::cancel_item` `crates/orbivisor-api/src/vmware_migrations.rs::holds_nothing` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | `crates/orbivisor-api/tests/vmware_cutover.rs::cancelling_a_migration_keeps_cut_over_vms` `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` `crates/orbivisor-api/src/vmware_migrations.rs::only_items_that_hold_nothing_count_as_not_started` | 시험 |
| 취소 정리는 이전이 만든 것만 지운다 | `crates/orbivisor-api/src/tasks/vmware.rs::cleanup` `crates/orbivisor-api/src/tasks/vmware.rs::run_cleanup` `crates/orbivisor-api/src/tasks/vmware.rs::elsewhere` | `crates/orbivisor-api/tests/vmware_sync.rs::cbt_reset_snapshot_failures_and_user_snapshots` `crates/orbivisor-api/tests/vmware_cutover.rs::cancel_leaves_volumes_on_another_nodes_local_pool` | 시험 (실기 미확인) |
| CLI는 같은 API로 보내고 기다리면 결과를 알린다 | `crates/orbivisorctl/src/vmware.rs::vm` | `crates/orbivisorctl/src/vmware.rs::vm_cutover_waits_and_revert_sends_the_confirmation` `crates/orbivisorctl/src/vmware.rs::vm_retry_and_cancel_post_to_the_item` | 시험 |
| 웹은 원본에 할 일을 보이고 되돌리기에 이름을 받는다 | `web/src/vmware/CutoverDialog.tsx` `web/src/vmware/RevertDialog.tsx` `web/src/vmware/MigrationPage.tsx` `web/src/vmware/VmDrawer.tsx` `web/src/vmware/inventory.ts` | `web/src/vmware/MigrationPage.test.tsx` | 시험 |

## 확인 메모

- 계보
  - 계획 72가 전환·되돌리기·마무리·취소를 만들고 같은 계획의 리뷰에서 끊긴 전환을 잇는 길을 다듬었다. 계획 121이 multi-writer 디스크를 공유 볼륨
    하나로 옮기는 것을 더했다.
  - 설계는 `docs/superpowers/specs/2026-11-25-vmware2-design.md`의 10절, 13절과 18절 "스테이지 5"다.
- 실기 확인
  - `(실기 미확인)`은 원본 vSphere를 부르거나 실제 게스트를 켜는 흐름의 요구사항에 붙였다. 전환 받기와 예약 전환은 우리 쪽 상태와 시각만 보므로 붙이지
    않았다.
  - 실제 vCenter·ESXi에서 끄기·마지막 델타·NIC와 설명 바꾸기·되돌리기·마무리: 실험실에 vCenter·ESXi가 없어 가짜 vSphere와 vcsim으로만 시험했다.
    `docs/guide/backup.md`의 "실제 vCenter에서 손으로 확인하기" 3번·4번.
  - 실제 VMware 게스트의 부팅(바이트가 같은 것까지만 시험했다 — 대장 `U-81`)과 Tools가 알린 주소로 예약한 IP가 게스트에서 쓰이는 것(대장 `U-83`). `docs/guide/backup.md`의 "한계."
- 문서와 코드의 차이
  - 안내서 "vCenter 일괄 이전과 따뜻한 이전"의 전환 점검표 3 — 원본 보호를 먼저 하고 켜진 채 델타를 옮긴다 — 코드는 `preparing`에서 켜진 채 델타를
    먼저 돌고 보호는 `stopping-source`에서 한다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::steps`
  - 안내서의 "원본 안전" — 누가 원본을 켜도 같은 MAC·IP가 둘이 되지 않는다 — `protect_source`가 참일 때만 그렇다.
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source`
  - CLI 도움말 `vmware vm cutover` — 어느 걸음에서 실패해도 원본을 다시 켜서 되돌린다 — 처음부터 꺼져 있던 원본은 켜지 않고, 켜졌을 수 있는 대상
    VM은 되돌리지 않는다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_and_finish`
  - 설계 10.1절 — 전환은 `ready`·`syncing`만 받고 켜기 실패는 늘 되돌린다 — `rolled-back`도 받고, 이어 간 켜기의 실패는 `done`에 오류로 남는다.
    같은 문서 18절의 "스테이지 5"와 "리뷰 2"가 바꿨다고 적었으나 10.1절은 옛 글 그대로다. `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item`
  - 설계 10.2절 — 되돌린 따뜻한 항목은 다음 델타로 잇는다 — 대상 VM을 켜 본 뒤에는 전체 복사부터 한다. 18절의 "리뷰 1"이 바꿨다고 적었으나 10.2절은 옛
    글 그대로다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::discard_target`
  - 안내서 "권한."의 전환 — 전환에는 대상 폴더의 `vm.create`와 `vm.power`가 든다 — 예약 전환은 어느 때에도 `vm.power`를 보지 않는다.
    `crates/orbivisor-api/src/vmware_scheduler.rs::act`
  - 안내서 "권한."의 다시 하기·취소 — 원본 전원을 다루는 것은 대상 폴더의 두 권한이라고만 적었다 — 루트의 `vm.create`도 함께 있어야 한다.
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
  - 안내서 전환 점검표 3과 전환의 오류 글 — 늦게 꺼진 원본은 6시간 안의 다음 동기화가 켠다 — 계획이 `running`이고 항목이 동기화되는 상태일 때만 그렇다.
    `crates/orbivisor-api/src/vmware_scheduler.rs::plan`
  - 안내서 "상태." — 전환은 끊겨도 적힌 걸음부터 잇고 리더가 바뀌어도 이어진다 — Task를 돌리던 노드가 돌아올 때만 잇고, 다른 노드가 이어받지 않는다.
    `crates/orbivisor-api/src/janitor.rs::decide`
  - 안내서 전환 점검표 4 — `final-sync` 뒤에 실패하면 원본을 다시 켠다 — 처음부터 꺼져 있던 원본(차가운 이전)은 켜지 않는다.
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::restore_source`
  - 전환 API의 설명(API 문서) — 노드가 담아 둔 인벤토리로 보고 Tools 문제도 막는다 — 원본 VM을 새로 읽고, Tools가 돌지 않는 것은 요청에서 막지 않는다.
    `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item`
- 시험이 없는 시나리오
  - 항목은 루트의 읽기 권한으로 조회한다: 권한 자체와 "항목의 기록". 계획으로 거르기와 없는 계획의 404는
    `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled`가 본다.
  - 전원을 다루는 동작은 대상 폴더의 권한을 요구한다: "대상 폴더", "전원을 다루지 않는 다시 하기와 취소", 되돌리기 요청의 403.
  - 모든 노드가 기능을 알릴 때만 항목을 움직인다: "항목 동작".
  - 전환은 복사를 마친 항목만 한 번에 하나씩 받는다: "계획이 돌지 않는다", "다른 Task가 돌거나 요청이 겹친다", "동시 수 한도가 찼다", "동기화가 멈춘
    항목", 오프라인 노드.
  - 전환 요청은 원본 VM을 새로 읽어 막는 문제를 알린다: "대상 이름을 다른 VM이 쓴다", "경고 수준의 문제", "원본이 다른 VM으로 바뀌었다"(문제를 가리는
    함수만 시험한다), "원본에 VM이 없다", "원본을 읽지 못한다".
  - 예약 전환은 정한 시각 뒤 항목마다 한 번만 한다: 유지보수 모드인 노드, "계획이 멈춘 동안 시각이 지났다", "예약한 전환이 시작하지 못했다".
  - 전환은 걸음을 먼저 적고 끊기면 그 걸음부터 잇는다: "전환할 상태가 아니다", "시작하기 전에 계획이 취소됐다". 끊긴 전환은 새 Task로 잇는 시험만 있다.
    끊긴 `vmware-revert`와 `vmware-cleanup`을 잇는 시험은 없다.
  - 원본을 건드리기 전에 다시 확인하고 켜진 채 한 번 더 옮긴다: "Tools가 돌지 않거나 MAC이 겹친다", "바뀐 양이 한도를 넘는다", `rolled-back`에서 다시
    멈춘 전환.
  - 차가운 전환은 원본이 복사 뒤 그대로일 때만 한다: "원본이 켜져 있다", "수정 시각을 읽지 못한다".
  - 원본 보호는 옛 값을 적은 뒤 NIC와 설명을 바꾼다: "보호를 껐다".
  - 멈춘 전환 뒤 늦게 꺼진 원본을 다시 켠다: "6시간이 지났다"의 경고(때를 가르는 함수만 시험한다), 감사 `vmware-vm.source-power-on`.
  - 마지막 델타는 꺼진 원본에서 옮긴다: "원본이 다시 켜졌다".
  - 대상 VM은 원본이 쓰던 IP를 예약한다: "그사이 다른 VM이 쓰는 주소", "덮어쓴 주소를 쓸 수 없다". 앞의 둘은 주소를 고르는 함수만 시험한다.
  - 함께 쓰던 디스크는 한 공유 볼륨으로 붙인다: "맡을 항목이 없어졌다", "공유 디스크를 모르는 노드가 있다".
  - 전환은 켜진 것을 보고 내린 시간을 남긴다: "끝을 적지 못한다".
  - 원본을 끈 뒤의 실패는 원본을 되살린다: "전환이 끄지 않은 원본", "다른 VM이 붙인 공유 볼륨", "되돌리는데 대상 VM이 꺼지지 않는다", 감사
    `vmware-vm.rollback`.
  - 켜 본 뒤 되돌린 따뜻한 이전은 처음부터 다시 복사한다: "차가운 이전".
  - 되돌림이 실패하면 손으로 할 일을 남기고 다시 하기로 잇는다: "실패의 감사".
  - 실패하거나 멈춘 항목은 앞선 자리에서 다시 한다: "다른 상태에서의 모습", "다시 할 수 없다"의 코드 셋, "복사를 시작하지 않은 항목", "기간이 지나 멈춘
    동기화".
  - 되돌리기는 전환한 항목과 대상 VM의 이름을 요구한다: "대상 VM을 이미 지웠다", `finalized` 항목의 409.
  - 되돌리기는 대상 VM을 끄고 원본을 켠다: "전환이 끄지 않은 원본", "대상 VM이 꺼지지 않는다", 감사 `vmware-vm.revert`. "원본에 닿지 못한다"는 실패한 뒤
    다시 부르는 것만 시험하고 `done`과 오류 글은 보지 않는다.
  - 취소는 전환하지 않은 항목만 받는다: "도는 Task를 멈추려 한다".
  - 취소 정리는 이전이 만든 것만 지운다: "다른 VM이 붙인 공유 볼륨", "정리가 실패한다".
  - 웹은 원본에 할 일을 보이고 되돌리기에 이름을 받는다: 마무리 창, "여러 대 가운데 하나가 거절된다"의 전환 쪽과 모두 거절된 때(취소 쪽의 하나가 거절된
    때는 시험이 있다).
- 다루지 않는 것
  - 계획 만들기와 취소, `retry-failed` — `vmware-migration`. 미리 확인, 매핑 규칙, 공유 디스크를 막는 조건 — `vmware-preflight`.
  - 동기화 회차, 동시 수와 노드 고르기, 대상 볼륨을 만들고 복사하는 것, 취소된 계획의 정리 만들기, 계획의 끝남 — `vmware-sync`. 되돌려진 항목이
    기간 때문에 멈추면 다시 하기를 받지 않는 의심도 그 스펙의 "남은 의문"에 있다.
  - 원본 연결과 그 오류 — `vmware-sources`. 한 대 가져오기 — `vm-import`.
  - 복구 보류 중 스케줄러가 쉬는 것 — `cluster-restore`. Task의 줄과 이어 하기, Task 실패의 경보(이전만의 경보는 없다) — `tasks`. 공유 볼륨 자체 —
    `shared-disks`.
  - 대장에 있는 동작이라 요구사항으로 적지 않은 것 — `Q-856`(전환 뒤 켜기가 호스트 신뢰를 보지 않는다), `D-6`과 `Q-4`(전환의 켜기가 overcommit 한도를
    보지 않는다), `D-641`·`Q-771`(폴더 따라 만들기의 폴더 종류와 개수 상한), `Q-899`(감사에 오류 글이 섞인다).
- 남은 의문
  - 모두 코드로만 확인했고 재현하지 않았다. 시스템이 스스로 원본과 대상 VM을 함께 켜는 길은 찾지 못했다. 되돌림과 되돌리기는 대상 VM이 꺼진 것을 본 뒤에만
    원본을 켠다.
  - 결함 의심(대장 `Q-1165`): 대상 VM의 노드는 규칙의 노드를 항목의 노드보다 앞세운다. 멈춘 사이 규칙을 바꾸면 볼륨이 없는 노드에 만들 수 있다. 앵커 —
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`.
  - 의문(대장 `Q-1171`): 항목 조회(`GET /vmware-vms`, `GET /vmware-vms/{key}`)는 루트의 `system.read`만 보고 원본의 정보와 오류 글이 든 상태를 모두 준다. 앵커 —
    `crates/orbivisor-api/src/vmware_migrations.rs::list_items`, `crates/orbivisor-api/src/vmware_migrations.rs::get_item`.
  - 결함 의심: 되돌림의 다시 하기가 계속 409일 수 있다. 조건 — `rollback_task`에 적은 Task의 기록이 없다. Task 만들기가 실패했거나, 앞서 다시 한 Task의
    기록이 정리(7일 또는 끝난 Task 1000개)로 지워진 뒤다. 결과 — 만든 때(밀리초)와 지금(초)을 견주어 60초 기한이 사실상 끝나지 않으므로 다시 하기는
    늘 409 `migration_busy`이고 `retry-failed`는 건너뛴다. 원본은 꺼진 채일 수 있고, 남는 길은 대상 볼륨까지 버리는 취소뿐이다. 확신 높음.
    `crates/orbivisor-api/src/vmware_migrations.rs::rollback_pending`
  - 결함 의심: 항목이 도는 Task 없이 `cutting-over`에 갇힌다. 조건 — 전환을 돌리던 노드를 클러스터에서 뺐거나, 전환 중에 뜬 상태 백업으로 복구했거나,
    과반수를 잃어 걸음과 되돌림을 모두 적지 못했다. 결과 — 항목의 동작 다섯과 계획 지우기가 모두 409이고 스케줄러도 새 전환을 만들지 않는다. 원본은
    꺼진 채일 수 있다. 확신 높음. `crates/orbivisor-api/src/janitor.rs::decide`, `crates/orbivisor-api/src/restore_hold.rs::fail_restored_tasks`,
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::fail_rollback`
  - 결함 의심: 차가운 전환에서 복사한 뒤의 쓰기가 빠질 수 있다. 조건 — `preparing`의 확인을 지난 뒤 원본을 끄기 전에, 또는 `stopping-source`에서 끊긴 사이에
    누가 원본을 켠다. 결과 — 수정 시각은 `preparing`에서만 견주므로, 전환이 원본을 다시 끄고 옛 복사본으로 VM을 만들어 경고 없이 `done`이 된다. 확신 높음.
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::steps`, `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source`
  - 결함 의심: 늦게 꺼진 원본이 꺼진 채 남는다. 조건 — 게스트 종료가 시간을 넘겨 멈춘 뒤, 원본이 꺼지기 전에 계획이 `paused`가 되거나 항목이나 계획이
    취소되거나 동기화가 세 번 실패해 `failed`가 된다. 결과 — 확인할 회차가 돌지 않고 취소 정리도 `shutdown_sent_at`을 보지 않아, 운영 중이던 원본이
    꺼져도 켜지도 알리지도 않는다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::recheck_shutdown`,
    `crates/orbivisor-api/src/tasks/vmware.rs::run_cleanup`
  - 결함 의심: 예약 전환은 건 사람의 전환 권한을 어느 때에도 보지 않는다. 조건 — 루트의 `vm.create`만 가진 사용자가 `cutover.at`이 든 계획을 만들거나 바꾸고
    시작한다. 결과 — 만들기·바꾸기·시작과 실행 어디에서도 `vm.power`를 보지 않고 시각이 되면 원본을 끄고 대상 VM을 켠다. 설계 18절은 예약 전환에 묻는
    주체가 없다고만 적었다. 확신 높음(동작), 의도인지는 모른다. `crates/orbivisor-api/src/vmware_scheduler.rs::act`,
    `crates/orbivisor-api/src/vmware_migrations.rs::require_item_power`
  - 결함 의심: 원본 vCenter를 없애면 마무리할 수 없다. 조건 — 항목에 스냅샷, 이전이 켠 CBT, `source_changes` 가운데 하나라도 남아 있다. 마무리가 치울
    것이 없는 `source_changes`만 있어도 원본에 로그인한다. 결과 — 항목이 `done`에 머물러 계획(409 `migration_active`)과 원본 연결(409 `source_in_use`)을
    지울 수 없다. 보호를 끈 차가운 이전은 된다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware.rs::run_cleanup`
  - 결함 의심: 전환 권한만 가진 사용자가 Task를 읽지 못한다. VMware Task 넷(`vmware-sync`, `vmware-cutover`, `vmware-revert`, `vmware-cleanup`)이 Task 주인
    표에 없어 루트 `cluster.read`로 본다. `Q-17`과 같은 뿌리다. 확신 높음. `crates/orbivisor-api/src/authz/owners.rs::task`
  - 의문: 원본과 옮긴 VM이 함께 돌 수 있다. 조건 — `done` 뒤 누가 원본을 켜거나, 대상 VM을 만든 뒤 끊긴 전환을 잇는 사이 원본이 켜졌거나, 되돌린
    뒤(또는 되돌리기가 원본을 켠 다음 실패한 뒤) 남은 대상 VM을 누가 켠다. 결과 — 어느 쪽도 막거나 알리지 않는다. MAC을 지키는 규칙이고 원본의 NIC가
    연결되어 있으면 MAC이 같은 두 VM이 네트워크에 있다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_and_finish`,
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::revert`
  - 의문: 마무리는 되돌리기를 영영 막는데 대상 VM이 있는지, 도는지, `done`에 오류가 남았는지 보지 않는다. 확신 높음.
    `crates/orbivisor-api/src/vmware_migrations.rs::finalize_item`
  - 의문: 되돌리기가 대상 VM을 끈 뒤 원본에서 실패하면 두 VM이 모두 꺼진 채 `done`으로 남는다. 다시 부르면 잇지만 대상 VM을 도로 켜지 않는다. 확신 높음.
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::revert`
  - 의문: 복구 보류 중 손으로 부른 전환은 거절되지 않는다. 조건 — `start_after`가 참이다. 결과 — 노드는 보류의 `started`에 없는 VM을 켜지 않으므로 원본을 끈 뒤
    켜기가 시간을 넘겨 되돌려지고, 따뜻한 이전은 대상 볼륨을 버려 전체 복사부터 다시 한다. 확신 높음.
    `crates/orbivisor-api/src/vmware_migrations.rs::cutover_item`, `crates/orbivisor-reconciler/src/worker.rs::restore_held`
  - 의문: 끊긴 전환을 이을 때 원본이 그사이 켜졌다 꺼졌는지 모른다. 조건 — 마지막 델타의 스냅샷을 만든 뒤나 `creating-vm`에서 끊긴 사이 누가 원본을 켜서
    쓰고 다시 껐다. 결과 — 지금 꺼져 있는지만 보므로 그 쓰기 없이 `done`이 된다. 확신 중간.
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::require_source_off`, `crates/orbivisor-api/src/tasks/vmware.rs::warm_round`
  - 의문: 공유 디스크의 복사를 맡은 항목이 막힐 수 있다. 조건 — 함께 쓰는 VM을 먼저 전환해 공유 볼륨이 `ready`가 된 뒤, 맡은 항목의 전환이 원본 디스크가
    바뀌었다며 전체 복사로 돌려보낸다. 결과 — 볼륨이 `pending`이 아니라 복사가 바로 `failed`이고 다시 해도 같다. 쓰는 중인 볼륨을 덮어쓰지는 않는다.
    확신 중간. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::prepare`, `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks`
  - 의문: 원본 VM의 설명이 `source_changes.old_annotation`에 원문대로 남아 루트의 `system.read`로 읽힌다. 인벤토리는 루트의 `vm.create`를 요구한다(`Q-1127`과
    닿는다). 되돌리지 않으면 마무리 뒤에도 남는다. 확신 높음. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::stop_source`,
    `crates/orbivisor-api/src/vmware_migrations.rs::get_item`
  - 의문: 항목의 노드가 오프라인이어도 손으로 부른 전환을 받는다. 결과 — Task는 요청을 받은 노드에서 원본을 끄지만 대상 VM은 오프라인 노드에 만들어져 5분 안에
    켜지지 않고 되돌려진다. 따뜻한 이전은 전체 복사부터 다시 한다. 예약 전환은 노드가 온라인일 때만 만든다. 확신 중간.
    `crates/orbivisor-api/src/vmware_migrations.rs::item_node`, `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 의문: CLI로 되돌림을 다시 하면 결과를 알기 어렵다. `vmware vm retry`는 항목이 아직 `failed`라 `is failed again`을 출력하고 만든 Task를 알리지 않으며 `--wait`도
    없다. 확신 높음. `crates/orbivisorctl/src/vmware.rs::vm`
  - 의문: VM 만들기의 응답을 잃으면 주인 없는 VM이 남을 수 있다. 조건 — 만들기가 시간 초과로 끝나 되돌린 뒤 그 요청이 늦게 적용된다. 결과 — 항목은 그 VM을
    모르므로 다음 전환이 `name_taken`으로 막힌다. 확신 낮음. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`,
    `crates/orbivisor-api/src/tasks/vmware/cutover.rs::remove_target_vm`
