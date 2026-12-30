# vm-power

> 기준 main `a4202cbb` (2026-12-30) · 도메인 compute · 계보 계획 2, 4, 5, 12, 96-8, 175, 176, 177, 191 · 안내서 `docs/guide/access.md`, `docs/guide/glossary.md#표준-용어`, `docs/guide/ft.md`

## Purpose

VM 켜기·끄기·재시작은 운영자가 VM의 원하는 전원 상태(`spec.power`)를 바꾸고, VM이 배정된 노드의 reconciler가 실제 QEMU를 거기에 맞추는
일이다. 요청은 API·CLI·웹으로 받고 결과는 Task로 알린다. 게스트가 스스로 꺼졌을 때, QEMU가 크래시했을 때, 켜지 못했을 때, 디스크가 자리가
없거나 오류를 낼 때 노드가 무엇을 하고 VM 상태에 무엇을 남기는지도 여기서 정한다.

아래에서 일반 VM은 무중단 이중화(FT) 설정과 기록이 모두 없고 HA를 쓰지 않으며 라이브 복원 중이 아닌 VM이다. 이중화한 VM의 주·보조 역할은 `status.ft`에 기록된다.

## Requirements

### Requirement: 전원 동작은 원하는 전원 상태를 쓰고 Task로 답한다

API는 `POST /vms/{key}/actions/{action}`에서 `start`·`stop`·`reboot`을 받으면 검사를 지난 뒤 `start`는 `spec.power`를 `running`으로,
`stop`은 `stopped`로 쓰고 결과를 지켜볼 Task를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 켜기

- **GIVEN** 꺼진 VM `web`
- **WHEN** `POST /vms/web/actions/start`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-start`인 Task다
- **AND** Task가 끝나면 `state`는 `succeeded`, VM의 `status.phase`는 `running`이다

#### Scenario: 끄기의 두 방식

- **WHEN** `POST /vms/web/actions/stop`과 `POST /vms/web/actions/stop?mode=force`를 부른다
- **THEN** 앞은 Task `vm-stop`(게스트에 종료 요청), 뒤는 Task `vm-force-stop`이다(`mode`의 기본은 `acpi`)

#### Scenario: 재시작

- **WHEN** 도는 VM에 `POST /vms/web/actions/reboot`을 부른다
- **THEN** 202이고 Task `vm-reboot`이다. 전원 상태는 API가 아니라 Task가 바꾼다

#### Scenario: 받지 않는 요청

- **WHEN** `start?mode=force`를 부르거나, 없는 동작 `pause`를 부른다
- **THEN** 앞은 400(`mode=force applies only to stop`), 뒤는 404 `not_found`(`unknown action "pause" (start, stop, reboot, hotplug)`)다

#### Scenario: 배치된 적 없는 VM을 끈다

- **GIVEN** `spec.node`가 없는 꺼진 VM
- **WHEN** `stop`을 부른다
- **THEN** 202이고 요청을 받은 노드가 Task를 맡아 곧 `succeeded`로 끝낸다

#### Scenario: VM이 계속 바뀐다

- **WHEN** `spec.power`를 쓰는 사이 다른 쓰기가 VM을 거듭 바꿔 10번 다시 읽어 써도 쓰지 못한다
- **THEN** 409 `busy`(`the VM kept changing while being updated; try again`)이고 Task를 만들지 않는다

### Requirement: 전원 동작을 부르려면 vm.power 권한이 있어야 한다

API는 `POST /vms/{key}/actions/{action}`을 부른 사용자에게 그 VM의 `vm.power`가 없으면 403으로, 그 VM을 볼 권한도 없으면 없는 VM과 같은 404로 거절해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자와 `operator`인 사용자
- **WHEN** 둘이 `POST /vms/web/actions/start`를 부른다
- **THEN** `viewer`는 403이고 `operator`의 켜기 Task는 `succeeded`로 끝난다

### Requirement: 다른 작업이 걸린 VM의 전원은 바꾸지 않는다

API는 VM이 옮기는 중(`vm-migrate` Task나 VM 상태의 마이그레이션·클러스터 사이 옮기기 표시)이거나 `snapshot-create`·`snapshot-revert`·
`vm-clone`·`vm-backup`·`vm-export` Task가 끝나지 않았으면 전원 동작을, `vm-untemplate`·`vm-template-tools`·`vm-firmware-reset`·`vm-encrypt`·`vm-decrypt` Task가
끝나지 않았으면 `start`와 `reboot`을 409로 거절하되, 강제 정지는 옮기는 중과 스냅샷 되돌리기 중에만 거절해야 한다(SHALL).

#### Scenario: 스냅샷을 만드는 중의 끄기

- **GIVEN** VM `web`의 스냅샷 만들기 Task가 메모리를 저장하는 중이다
- **WHEN** `stop`과 `stop?mode=force`를 차례로 부른다
- **THEN** `stop`은 409 `vm_busy`이고, 강제 정지는 202로 받아 VM을 끈다. 저장이 끝나기 전에 QEMU가 끝나면 스냅샷 만들기는 실패한다
- **AND** 복제·백업 Task가 끝나지 않았을 때도 `start`·`stop`·`reboot`은 409 `vm_busy`다

#### Scenario: 되돌리는 중

- **GIVEN** VM `web`의 스냅샷 되돌리기 Task가 끝나지 않았다
- **WHEN** `start`나 `stop?mode=force`를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 옮기는 중

- **GIVEN** VM의 `status.phase`가 `migrating`이거나 마이그레이션 Task가 끝나지 않았다
- **WHEN** 어느 전원 동작이든 부른다
- **THEN** 강제 정지까지 409 `vm_busy`다

#### Scenario: 켜기와 재시작만 막는 작업

- **GIVEN** 펌웨어 초기화나 디스크 암호화·풀기 Task, 또는 템플릿 표시를 이미 지운 템플릿 되돌리기 Task가 끝나지 않았다
- **WHEN** `start`나 `reboot`을 부른다
- **THEN** 409 `vm_busy`다
- **AND** 템플릿 되돌리기 Task가 아직 표시를 지우지 않았으면 409 `vm_is_template`이다

#### Scenario: 내보내는 중

- **GIVEN** VM의 `vm-export` Task가 끝나지 않았다
- **WHEN** `start`를 부른다
- **THEN** 409 `vm_exporting`이다

#### Scenario: 게스트 에이전트를 넣는 중이다

- **WHEN** `vm-template-tools`가 끝나기 전에 `POST /vms/web/actions/start` 또는 `reboot`를 부른다
- **THEN** 409 `vm_busy`다

### Requirement: 템플릿은 켜지 않는다

API는 템플릿의 `start`·`reboot`을 409 `vm_is_template`으로 거절하고, 노드는 `spec.power`가 `running`인 템플릿이 있어도 켜지 않고 까닭을 VM
상태에 남겨야 한다(SHALL).

#### Scenario: 템플릿 켜기

- **WHEN** 템플릿 `tmpl`에 `start`와 `reboot`을 부른다
- **THEN** 둘 다 409 `vm_is_template`이다

#### Scenario: 켜짐으로 적힌 템플릿

- **GIVEN** 저장소에 `template: true`, `power: running`인 VM이 있다
- **WHEN** 배정된 노드가 맞춘다
- **THEN** QEMU를 띄우지 않고 `phase`는 `stopped`, `last_error`는 `the VM is a template and is never started; deploy a VM from it or convert it back`이다

### Requirement: 켜기는 노드가 없는 VM에 노드를 정한다

API는 `spec.node`가 없는 VM의 `start`를 받으면 스케줄러로 노드를 골라 `spec.node`에 쓰고 Task를 그 노드에 맡기며, 켤 수 있는 노드가 없으면
409로 거절해야 한다(SHALL).

#### Scenario: 덜 바쁜 노드

- **GIVEN** 온라인 노드 셋 가운데 `node3`의 부하만 낮다
- **WHEN** 노드를 정하지 않은 VM을 켠다
- **THEN** 202이고 Task의 `spec.node`와 VM의 `spec.node`가 `node3`이다

#### Scenario: 켤 수 있는 노드가 없다

- **GIVEN** 하나뿐인 노드가 유지보수 중이다
- **WHEN** 노드를 정하지 않은 VM을 켠다
- **THEN** 409 `no_node`다

#### Scenario: 노드마다의 까닭

- **GIVEN** 노드 `n1`에 전용 CPU가 남지 않았고 다른 노드도 켤 수 없다
- **WHEN** 관리자가 전용 CPU 2개를 쓰는 VM을 켠다
- **THEN** 409 `no_node`이고 `details.nodes.n1`은 `node "n1" has 0 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one`이다
- **AND** 루트 `cluster.read`가 없는 사용자에게는 `details`와 노드마다의 까닭을 뺀다

#### Scenario: 고른 노드의 자리를 다른 켜기가 먼저 잡았다

- **WHEN** 고른 노드의 전용 CPU나 hugepages가 모자라다고 클러스터 저장소가 쓰기를 거절한다
- **THEN** 그 노드를 빼고 한 번만 다시 골라, 켤 수 있는 다른 노드가 있으면 202로 그 노드에서 켠다

### Requirement: 고정된 노드가 켤 수 없으면 꺼진 VM만 다른 노드에서 켠다

API는 `start`를 받은 VM이 꺼져 있고 `spec.node`의 노드가 유지보수 중이거나, hard 배치 규칙을 어기거나, VM의 CPU·NUMA·GPU·보안(강화·기밀·호스트
신뢰)·내장 DHCP·오버커밋 한도 조건을 받을 수 없으면 켤 수 있는 다른 노드로 `spec.node`를 바꾸고, 그런 노드가 없으면 VM을 그대로 둔 채 409로
거절해야 한다(SHALL).

#### Scenario: 유지보수 노드에 고정된 VM

- **GIVEN** 꺼진 VM `web`이 유지보수 중인 `node2`에 고정돼 있고 `node1`이 켤 수 있다
- **WHEN** `start`를 부른다
- **THEN** 202이고 VM의 `spec.node`가 `node1`로 바뀐다

#### Scenario: 갈 곳이 없다

- **GIVEN** 유지보수 중인 `node1`이 하나뿐인 노드다
- **WHEN** `node1`에 고정된 꺼진 VM을 켠다
- **THEN** 409 `node_unavailable`(`node "node1" is in maintenance and no other node can run this VM; end maintenance first`)이고
  `spec.power`는 `stopped` 그대로다

#### Scenario: 규칙이나 자리에 막혔다

- **WHEN** 고정된 노드가 hard 배치 규칙을 어기고 다른 노드도 없다
- **THEN** 409 `placement_rule`이다
- **AND** CPU 모델이나 전용 CPU 자리 때문이면 409 `no_capacity`와 고정된 노드의 까닭이다

#### Scenario: 이미 도는 VM

- **GIVEN** VM이 도는 노드가 나중에 유지보수가 됐거나 새 배치 규칙을 어긴다
- **WHEN** `start`를 다시 부른다
- **THEN** 옮기지 않고 Task가 곧 `succeeded`로 끝난다

### Requirement: 장치를 바꾼 채 꺼지는 중인 VM은 다 꺼진 뒤에 켠다

API는 끄는 중이라 QEMU가 남은 VM의 스펙이 디스크, NIC(보안 그룹 제외), CD-ROM의 수와 매체, cloud-init 유무, TPM, Secure Boot, 게스트 에이전트
채널 가운데 하나라도 도는 QEMU와 다르면 `start`를 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 끄는 사이 디스크를 바꿨다

- **GIVEN** `phase`가 `stopping`인 VM `web`의 디스크 목록을 바꿨다
- **WHEN** `start`를 부른다
- **THEN** 409 `vm_busy`(`VM "web" is stopping with changed devices; start it after it stops`)다

### Requirement: 재시작은 도는 VM을 같은 노드에서 껐다 켠다

API는 `spec.power`와 `status.phase`가 모두 `running`인 VM의 `reboot`만 받고, 지금 노드가 다음에 켤 스펙의 CPU 모델이나 NUMA 배치를 받을 수
없거나 커진 vCPU·메모리가 그 노드의 오버커밋 한도를 넘으면 끄기 전에 409로 거절해야 한다(SHALL).

#### Scenario: 껐다 켜기

- **WHEN** 도는 VM `web`을 재시작한다
- **THEN** Task `vm-reboot`이 게스트에 종료를 요청해 끈 뒤 다시 켜고 `succeeded`로 끝나며 `status.pid`가 바뀐다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM에 `reboot`을 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 새 CPU를 켤 수 없는 노드

- **GIVEN** 도는 VM의 CPU 모델을 그 노드가 켤 수 없는 것으로 바꿔 두었다
- **WHEN** `reboot`을 부른다
- **THEN** 409 `no_capacity`이고 VM은 계속 돈다

### Requirement: 미리 보기는 스펙과 Task를 쓰지 않는다

API는 `start`·`stop`·`reboot`에 `dry_run=true`가 오면 스펙과 Task를 쓰지 않고, 할 일을 `VmActionPreview`로 담아 200으로 답해야 한다(SHALL).

#### Scenario: 강제 정지 미리 보기

- **GIVEN** 도는 HA VM `web`
- **WHEN** `POST /vms/web/actions/stop?mode=force&dry_run=true`를 부른다
- **THEN** 200이고 `power`는 `running`, `power_after`는 `stopped`, `task`는 `vm-force-stop`, `force`는 `true`다
- **AND** `warnings`의 `code`는 `ha_not_restarted`, `force_stop_data_loss` 차례다

#### Scenario: 이미 그 상태다

- **WHEN** 꺼진 VM에 `stop?dry_run=true`를 부른다
- **THEN** `warnings`에 `already_in_state`(`params.power`는 `stopped`)가 든다

#### Scenario: 받지 않는 미리 보기

- **WHEN** `hotplug?dry_run=true`를 부르거나, `ai-assistant`를 알리지 않은 노드가 있을 때 미리 본다
- **THEN** 앞은 400, 뒤는 409 `cluster_upgrading`이다

#### Scenario: 할 수 없는 동작의 미리 보기

- **WHEN** 꺼진 VM에 `reboot?dry_run=true`를 부른다
- **THEN** 실제 `reboot`과 같은 409 `vm_not_running`이다

#### Scenario: 미리 보기와 감사 로그

- **WHEN** 권한이 있는 사용자와 `vm.power`가 없는 사용자가 `stop?dry_run=true`를 부른다
- **THEN** 앞의 200은 감사 로그에 남지 않고, 뒤의 403은 남는다

### Requirement: 전원 Task는 VM이 원하는 상태에 닿으면 성공한다

Task 실행기는 `vm-start`를 `spec.power`와 `status.phase`가 모두 `running`이 되면, `vm-stop`·`vm-force-stop`을 `spec.power`가 `stopped`이고
`status.phase`가 `stopped`나 `failed`가 되면 성공으로 끝내고, 노드가 켜기를 포기해 VM이 꺼지면 VM의 `last_error`를 오류로 담아 켜기 Task를
실패로 끝내야 한다(SHALL).

#### Scenario: 끄기가 끝났다

- **GIVEN** 도는 VM `web`의 `vm-stop` Task
- **WHEN** 게스트가 꺼져 `spec.power`와 `status.phase`가 모두 `stopped`가 된다
- **THEN** Task는 `succeeded`다

#### Scenario: QEMU가 켜자마자 끝났다

- **WHEN** QEMU가 `no firmware`로 시작하지 못한다
- **THEN** Task는 `failed`이고 `error`는 `failed to start: QEMU failed to start: no firmware`, `failure.code`는 `qemu_start_failed`다
- **AND** VM의 `spec.power`는 `stopped`다

#### Scenario: 켜는 중에 껐다

- **GIVEN** 켜는 중인 VM의 `spec.power`가 `stopped`가 되고 `last_error`가 없다
- **WHEN** 그 상태가 5초 이어진다
- **THEN** Task는 `VM was stopped`로 실패한다(5초 안에 오류가 적히면 그 오류로 실패한다)

#### Scenario: 10분 안에 켜지지 않는다

- **GIVEN** 스토리지 풀이 준비되지 않아 노드가 켜기를 되풀이한다
- **WHEN** Task가 돈 지 600초가 지난다
- **THEN** Task는 `timed out after 600s`로 실패하지만 `spec.power`는 `running` 그대로라 풀이 준비되면 VM은 켜진다

### Requirement: 뒤에 온 전원 요청이 앞의 전원 Task를 대체한다

Task 실행기는 `vm-reboot`이 끄기 전이나 다시 켜기 전에 같은 VM의 더 늦은 전원 Task나 스냅샷 되돌리기 Task가 있으면 VM의 전원을 더 바꾸지 않고
실패로 끝내고, `vm-stop`·`vm-force-stop`은 VM을 다시 켜라는 요청이 오면 실패로 끝내야 한다(SHALL).

#### Scenario: 재시작 중 강제 정지

- **GIVEN** 게스트가 ACPI를 무시해 `vm-reboot`이 꺼지기를 기다린다
- **WHEN** `stop?mode=force`를 부른다
- **THEN** 강제 정지는 기다리지 않고 성공하고, 재시작은 `superseded by a later request for this VM`으로 실패하며 VM은 꺼진 채다

#### Scenario: 재시작 중 스냅샷 만들기

- **GIVEN** 스냅샷 만들기 요청이 재시작보다 먼저 409 `vm_busy` 검사를 지났다
- **WHEN** `vm-reboot`이 도는 동안 그 만들기 Task가 생긴다
- **THEN** 재시작은 그대로 이어져 `succeeded`로 끝난다

#### Scenario: 끄는 중 다시 켜기

- **GIVEN** `vm-stop`이 VM이 꺼지기를 기다린다
- **WHEN** `start`를 부른다
- **THEN** `vm-stop`은 `VM was started again`으로 실패한다

### Requirement: 노드는 자기에게 배정된 VM만 켜고 실제 상태를 적는다

노드의 reconciler는 `spec.node`가 자기인 VM에만 작업자를 두고 이중화 기록이 있으면 실행 소유권까지 확인한 뒤에만 `spec.power`가 `running`인 VM을 켜고 실제 `phase`·`node`·`pid`·`started_at`을 기록해야 한다(SHALL).

#### Scenario: 배정된 VM

- **WHEN** 이 노드에 배정된 일반 VM의 `spec.power`가 `running`이 된다
- **THEN** QEMU가 뜨고 `status.node`와 `status.pid`가 이 노드와 실제 프로세스를 가리키며 `phase`는 `running`, `last_error`는 없으며 `started_at`은 켠 시각이다
- **AND** 끄면 `pid`와 `started_at`이 지워진다. 게스트 안의 재부팅은 `started_at`을 바꾸지 않는다

#### Scenario: 남의 VM

- **WHEN** 다른 노드에 배정됐거나 노드가 없는 켜짐 VM이 있다
- **THEN** 이 노드는 켜지 않고 그 VM의 상태도 쓰지 않는다

#### Scenario: 배정이 없는데 돌고 있다

- **GIVEN** 이 노드에 배정되지 않은 일반 VM의 QEMU가 이 노드에서 돈다
- **WHEN** 노드가 전체를 다시 맞춘다(30초마다)
- **THEN** 경고만 남기고 끄지 않는다

#### Scenario: 배정되지 않은 보조 QEMU

- **GIVEN** `spec.node`는 `n1`이고 `status.ft.secondary`는 `n2`이며 이중화 상태는 `seeding` 또는 `protected`다
- **WHEN** `n2`가 전체 동기화에서 이 VM의 QEMU를 발견한다
- **THEN** `n2`는 이 VM을 켜는 작업자를 만들지 않고 이 QEMU에 대해 미배정 경고도 남기지 않는다

#### Scenario: 배정 변경보다 이중화 기록이 앞선다

- **GIVEN** `spec.node`는 아직 `n1`이지만 `status.ft.primary`가 `n2`로 바뀌었고 `overlay`가 남아 있다
- **WHEN** `n1`의 작업자가 자기 QEMU의 종료나 크래시를 처리한다
- **THEN** `n1`은 VM을 다시 켜지 않고 `spec.power`와 VM 상태도 바꾸지 않는다
- **AND** 소유 노드는 `protected`이거나 덧씌움이 남아 있으면 `status.ft.primary`, 그 밖에는 `spec.node`로 정한다

### Requirement: 끄기는 게스트에 종료를 요청하고 시간이 지나면 강제로 끈다

노드는 실행 중인 VM의 일반 종료(`spec.power=stopped`)를 처리할 때 이중화 관리자가 있고 상태가 `seeding` 또는 `protected`이면 먼저 짝을 풀고, 여전히 자신이 맡은 VM에 QMP를 점유하는 작업이 없을 때 종료를 요청해 `phase`를 `stopping`으로 기록한 뒤 `[reconciler] acpi_timeout_secs`(기본 60초) 안에 꺼지지 않으면 강제로 꺼야 한다(SHALL).

#### Scenario: 게스트가 따른다

- **GIVEN** 짝을 풀 필요가 없거나 이미 풀었고 이 노드가 VM을 맡고 있다
- **WHEN** 게스트가 ACPI 또는 에이전트(`guest-agent`)로, 일반 격리 컨테이너는 지킴이로 종료 요청을 받고 스스로 꺼진다
- **THEN** 60초를 기다리지 않고 `phase`가 `stopped`가 되고 `last_error`는 없다

#### Scenario: 게스트가 무시한다

- **WHEN** 60초가 지나도 QEMU가 남아 있다
- **THEN** QEMU를 강제로 끝내고 `phase`는 `stopped`, `pid`는 없다

#### Scenario: QMP가 답하지 않는다

- **GIVEN** QMP로 다룰 수 없어 ACPI 요청이 실패한다
- **WHEN** 60초가 지난다
- **THEN** 똑같이 강제로 끈다

#### Scenario: 에이전트로 끄는 VM

- **GIVEN** `guest_agent.shutdown`이 `agent`(기본값)이고 지금 QEMU에서 게스트 에이전트가 답한 적이 있다
- **WHEN** VM을 끈다
- **THEN** ACPI 대신 에이전트에 종료를 요청하고 `phase`는 `stopping`이다
- **AND** 60초가 지나도 QEMU가 남아 있으면 똑같이 강제로 끈다

#### Scenario: 보호 중에 종료를 요청한다

- **GIVEN** 주 노드의 이중화 관리자가 회차 4의 `protected` 기록을 보고 있다
- **WHEN** 사용자가 일반 종료 또는 강제 종료를 요청한다
- **THEN** 주는 먼저 `solo`와 `reason.code=stopped`를 회차 5에 기록하고 다시 읽어 자신이 소유할 때만 종료 절차를 진행한다
- **AND** `seeding` 중이면 `unprotected`와 `reason.code=stopped`를 기록한다
- **AND** 짝을 풀지 못하면 종료를 미루고, 보조가 먼저 이어 갔으면 기존 주의 작업자는 종료를 요청하지 않는다

### Requirement: 강제 정지는 게스트를 기다리지 않는다

노드는 Task `vm-force-stop`의 명령을 받으면 `spec.power`가 `stopped`인 VM의 QEMU를 종료 요청이나 남은 기다림 없이 끝내고, `spec.power`가
`running`이면 그 명령을 버려야 한다(SHALL).

#### Scenario: 게스트가 꺼지기를 기다리던 VM

- **GIVEN** `acpi_timeout_secs`가 60이고 VM이 `stopping`이다
- **WHEN** 강제 정지 명령이 온다
- **THEN** 60초를 채우지 않고 `phase`가 `stopped`가 된다

#### Scenario: 켜 두라는 VM

- **GIVEN** `spec.power`가 `running`이다
- **WHEN** 강제 정지 명령이 온다
- **THEN** VM은 계속 돌고, 나중의 보통 끄기도 종료 요청부터 시작한다

#### Scenario: QEMU가 끝나지 않는다

- **WHEN** QMP `quit`을 보내고(답은 최대 5초 기다린다) 10초가 지나도 프로세스가 남아 있다
- **THEN** 드라이버가 SIGKILL을 보내고 10초를 더 기다린다
- **AND** 그래도 남아 있으면 `phase`를 `stopped`로 적지 않고 2초 뒤 다시 강제로 끈다

#### Scenario: 일반 격리 컨테이너가 이미 종료됐다

- **WHEN** 드라이버가 종료 요청을 받아 컨테이너가 이미 종료된 것을 확인한다
- **THEN** 추가 신호 없이 성공으로 끝낸다

#### Scenario: 일반 격리 컨테이너의 감시 작업이 끝나지 않는다

- **WHEN** 강제 종료 신호를 보낸 뒤 남아 있는 감시 작업이 20초 안에 끝나지 않는다
- **THEN** 감시 작업을 다시 등록하고 `DriverError::Timeout`을 돌려준다

### Requirement: 끄기를 취소한 VM은 게스트가 꺼져도 다시 켠다

노드는 끄기를 요청한 뒤 `spec.power`가 다시 `running`이 되면 그 끄기를 취소하고, 요청한 지 `acpi_timeout_secs` 안에 게스트가 앞선 요청대로
꺼지면 VM을 다시 켜야 한다(SHALL).

#### Scenario: 마음을 바꿨다

- **GIVEN** `stopping`이던 VM의 `spec.power`를 `running`으로 되돌렸다
- **WHEN** 게스트가 앞서 받은 ACPI 요청대로 꺼진다
- **THEN** `spec.power`는 `running` 그대로이고 VM이 새 `pid`로 다시 돈다

#### Scenario: 취소한 뒤의 새 끄기

- **WHEN** 취소한 지 한참 뒤 다시 끈다
- **THEN** 앞 요청의 시각을 잇지 않고 종료 요청부터 새로 시작한다

### Requirement: QMP를 붙잡는 작업 중에는 끄기를 미룬다

노드는 메모리 스냅샷처럼 QMP를 붙잡는 작업이 도는 VM을 끌 때 종료 요청도 시간 초과의 강제 종료도 하지 않고 작업이 끝난 뒤 종료 요청부터 시작해야
한다(SHALL).

#### Scenario: 메모리를 저장하는 중

- **GIVEN** 스냅샷 저장이 `acpi_timeout_secs`보다 오래 걸린다
- **WHEN** 그 사이 `spec.power`가 `stopped`가 된다
- **THEN** `phase`는 `stopping`이고 QEMU는 저장이 끝날 때까지 돌며, `last_error`는 없다
- **AND** 저장이 끝나면 게스트에 종료를 요청해 끈다. 사용자의 강제 정지는 기다리지 않는다

### Requirement: 요청하지 않은 종료는 게스트가 껐는지로 가른다

노드는 요청하지 않은 정상 종료가 게스트의 결정이고 VM이 여전히 자기 소유일 때만 `spec.power`를 `stopped`로 바꾸고, 외부 종료라면 `running`을 유지한 채 소유권과 기동 조건이 허용할 때 다시 켜야 한다(SHALL).

#### Scenario: 게스트 안에서 껐다

- **WHEN** 일반 VM의 게스트 OS가 스스로 전원을 끈다
- **THEN** `spec.power`와 `phase`가 `stopped`가 되고 `last_error`는 없다

#### Scenario: 호스트가 QEMU를 끝냈다

- **WHEN** 호스트의 SIGTERM으로 일반 VM의 QEMU가 끝난다
- **THEN** `spec.power`는 `running` 그대로이고 실패로 세지 않은 채 새 `pid`로 다시 켠다

#### Scenario: 종료 이벤트가 오지 않는다

- **GIVEN** 노드가 보고 있던 실행 중인 일반 VM의 QEMU가 사라졌는데 종료 이벤트가 없다
- **WHEN** 6초가 지난다
- **THEN** 그때까지 켜지 않고 기다리다가 `spec.power`가 `running`이면 실패로 세지 않고 다시 켠다

#### Scenario: 이중화한 게스트가 스스로 꺼진다

- **GIVEN** `status.ft.state.kind`가 `protected`이고 게스트가 스스로 종료했다
- **WHEN** 주 노드가 짝을 풀고 VM 기록을 다시 읽는다
- **THEN** 여전히 주라면 `spec.power`와 `phase`를 `stopped`로 쓰며, 짝을 풀 때까지는 전원 변경을 미룬다
- **AND** 그 사이 보조가 이어 갔으면 기존 주는 전원이나 상태를 덮어쓰지 않아 `spec.power`와 `phase`가 `running`으로 남는다

### Requirement: 크래시한 VM은 재시작 정책대로 다룬다

노드는 `spec.power`가 `running`인 VM이 크래시하면 이중화 상태가 `protected`일 때는 보조의 인계를 먼저 기다리고, 일반 VM은 `spec.restart`가 `never`(기본값)이면 전원을 `stopped`로 하고 `phase`를 `failed`로 바꾸며 `on-failure`이면 다시 켜야 한다(SHALL).

#### Scenario: 정책이 없다

- **WHEN** `restart`를 정하지 않은 일반 VM이 크래시한다
- **THEN** `phase`는 `failed`, `spec.power`는 `stopped`, `last_error`는 `VM crashed`다

#### Scenario: 다시 켜기

- **GIVEN** 일반 VM의 정책이 `restart: on-failure`다
- **WHEN** VM이 크래시한다
- **THEN** `spec.power`는 `running` 그대로이고 새 `pid`로 돌며 `last_error`는 없다

#### Scenario: 보호 중인 주의 QEMU가 크래시한다

- **GIVEN** `restart`는 `never`이고 회차 4의 `protected` 기록에 주 `n1`과 보조 `n2`가 있다
- **WHEN** `n1`의 QEMU가 크래시한다
- **THEN** `n1`은 재시작에 쓸 CPU 해석 결과와 NUMA 배치를 기억한다. 실패 횟수를 늘리거나 `failed`로 바꾸지 않고 `spec.power`를 `running`으로 유지한다
- **AND** 이중화 관리자는 이 회차의 첫 재기동 확인부터 10초 동안 보조가 이어 갈 기회를 주며 `n2`가 인계받으면 `n1`은 다시 켜지 않는다
- **AND** 10초 뒤에도 같은 회차의 주가 `n1`이면 `solo`와 `reason.code=restarted`를 기록하는 데 성공한 뒤에만 다시 켤 수 있다

### Requirement: 거듭 실패하면 기다림을 늘리다 포기한다

노드는 다시 켤 크래시와 일시적인 기동 실패마다 1초·2초·4초·8초로 늘려 기다렸다 다시 켜고, 10분 안에 5번째로 실패하면 VM을 `failed`로 두고
`spec.power`를 `stopped`로 바꿔야 한다(SHALL).

#### Scenario: 기다리는 동안

- **WHEN** `on-failure`인 VM이 처음 크래시한다
- **THEN** 다시 켤 때까지 `phase`는 `starting`, `last_error`는 `VM crashed; retrying in 1s`다

#### Scenario: 포기

- **WHEN** 10분 안에 다섯 번 크래시한다
- **THEN** `phase`는 `failed`, `last_error`는 `VM crashed; gave up after 5 failures`이고 더 켜지 않는다

#### Scenario: 포기한 뒤 다시 켰다

- **GIVEN** 다섯 번 실패해 포기한 `on-failure` VM을 사용자가 다시 켰다
- **WHEN** VM이 다시 크래시한다
- **THEN** 앞의 실패를 잇지 않고 첫 실패로 세어 1초 뒤 다시 켠다

#### Scenario: 일시적인 기동 실패

- **GIVEN** `restart: never`인 VM
- **WHEN** QMP 시간 초과로 켜기가 한 번 실패한다
- **THEN** 정책과 관계없이 다시 켜 `running`이 된다

### Requirement: 다시 해도 같은 기동 오류는 곧바로 실패로 끝낸다

노드는 스펙이 가리키는 볼륨·풀·네트워크가 없거나, 노드가 풀을 지원하지 않거나, QEMU가 켜지지 못하고 끝나면 다시 켜지 않고 `spec.power`를
`stopped`로, `phase`를 `failed`로 바꾸고 까닭을 `last_error`에 남겨야 한다(SHALL).

#### Scenario: 없는 볼륨

- **WHEN** 디스크가 없는 볼륨 `missing`을 가리키는 VM을 켠다
- **THEN** `phase`는 `failed`, `last_error`는 `volume "missing" not found`다

#### Scenario: 실패가 남는 동안

- **GIVEN** `phase`가 `failed`인 VM
- **WHEN** 노드가 여러 번 다시 맞춘다
- **THEN** 사용자가 다시 켤 때까지 `failed`와 까닭이 남는다

### Requirement: 기다리면 풀리는 까닭은 실패로 세지 않는다

노드는 풀이 준비되지 않았거나, 디스크 이미지를 다른 프로세스가 잠갔거나, 볼륨을 늘리거나 평탄화하거나 옮기는 중이거나, 암호화 키가 아직 노드에 없으면
`phase`를 `starting`으로 두고 2초마다 다시 켜 보며 횟수 때문에 포기하지 않아야 한다(SHALL).

#### Scenario: 준비되지 않은 풀

- **GIVEN** 풀 `local`이 이 노드에서 `pool directory not responding`으로 준비되지 않았다
- **WHEN** 그 풀의 디스크를 쓰는 VM을 켠다
- **THEN** `last_error`에 그 까닭이 있고 `spec.power`는 `running` 그대로다
- **AND** 풀이 준비되면 VM이 켜지고 `last_error`가 지워진다

#### Scenario: 잠긴 이미지

- **WHEN** 죽은 노드의 NFS 잠금이 남아 QEMU가 이미지를 열지 못한다
- **THEN** `last_error`는 `disk image is locked by another process; retrying`이고, 포기할 횟수를 넘겨도 잠금이 풀리면 켜진다

#### Scenario: 기다리는 VM을 끈다

- **GIVEN** 잠긴 이미지를 기다리느라 `phase`가 `starting`인 VM
- **WHEN** `stop`을 부른다
- **THEN** 노드가 다시 켜 보기를 그만두고 `phase`는 `stopped`가 된다

### Requirement: orbivisord가 다시 시작해도 VM은 계속 돈다

노드는 `orbivisord`를 다시 시작하면 살아 있는 QEMU에 다시 연결하고, QEMU가 없는 켜짐 VM은 배정과 소유권을 확인한 뒤 이중화 설정이나 기록이 있으면 이중화 기동 검사까지 통과했을 때만 새로 켜야 한다(SHALL).

#### Scenario: 데몬 다시 시작

- **GIVEN** 일반 VM이 `pid` P로 돈다
- **WHEN** orbivisord가 끝났다가 다시 뜬다
- **THEN** VM은 같은 `pid` P로 돌고 `status`가 그대로다
- **AND** 그 뒤의 끄기가 이 QEMU를 끈다

#### Scenario: 호스트가 다시 켜졌다

- **GIVEN** 돌던 일반 VM의 `spec.power`가 `running`인 채 호스트가 재부팅됐다
- **WHEN** orbivisord가 뜬다
- **THEN** 실패로 세지 않고 VM을 새 `pid`로 켠다

#### Scenario: 켜다 만 QEMU

- **GIVEN** orbivisord가 일반 VM을 켜는 도중 죽어 QEMU가 멈춘 채 남았고, 스펙의 디스크 하나를 지금은 찾을 수 없다
- **WHEN** 노드가 그 QEMU에 다시 붙는다
- **THEN** 디스크를 다시 해석하지 않고 같은 `pid`로 이어서 실행하며 `last_error`는 없다

#### Scenario: 이중화한 VM의 데몬을 다시 시작한다

- **GIVEN** 보호 중인 주·보조의 QEMU가 살아 있고 데몬을 차례로 다시 시작하는 동안 짝이 유지된다
- **WHEN** 각 노드의 드라이버가 QMP에 다시 연결한다
- **THEN** 두 QEMU의 `pid`는 그대로이고 `colo=true`, `left=false`이며 새 모니터는 `COLO_EXIT`를 받으면 `left=true`로 표시한다
- **AND** 주의 작업자는 `spec.ft`가 있는 실행 중 VM을 새 이중화 관리자가 아직 모르면 실행 스펙을 읽어 알린다

#### Scenario: 다시 켜진 호스트가 이전 주다

- **GIVEN** `spec.power`는 `running`이지만 기존 주의 QEMU가 없고 이중화 관리자가 있다
- **WHEN** 이전 주가 VM을 새로 켜려 한다
- **THEN** 과반이 아는 기록을 확인할 수 없거나 그 기록이 다른 노드에 실행 소유권을 주면 켜지 않는다
- **AND** 자기 노드에 합칠 덧씌움이 남아 있으면 디스크에 먼저 합치고 실패하면 꺼진 채 둔다

### Requirement: 응답하지 않는 VM은 켜 둔 채 알린다

노드는 켜 두라는 VM의 QEMU가 살아 있지만 QMP로 다룰 수 없으면 끄거나 새로 띄우지 않고 `last_error`에 알리며 다시 붙기를 되풀이해야
한다(SHALL).

#### Scenario: QMP가 끊겼다

- **WHEN** 도는 VM의 QMP가 답하지 않는다
- **THEN** `phase`는 `running`, `pid`는 그대로이고 `last_error`는 `VM is unresponsive:`로 시작한다
- **AND** 다시 붙으면 `last_error`가 지워진다

### Requirement: 과반수를 잃어도 VM을 다시 켠다

노드는 과반수 상실로 상태를 쓰지 못해도 HA와 이중화 설정·기록이 모두 없는 VM은 재시작 정책에 따라 다시 켜고, 과반수가 돌아오면 실제 상태를 기록해야 한다(SHALL).

#### Scenario: 과반수가 없는 동안의 크래시

- **GIVEN** HA와 `spec.ft`·`status.ft`가 모두 없는 VM이 돌고 있고, 노드 둘 가운데 하나가 내려가 쓰기가 되지 않는다
- **WHEN** `restart: on-failure`인 VM이 크래시한다
- **THEN** VM은 새 `pid`로 다시 돌고 저장소의 `status.pid`는 옛 값이다
- **AND** 내려간 노드가 돌아오면 `status.pid`가 새 값이 된다

#### Scenario: 이중화 설정 또는 기록이 남아 있다

- **GIVEN** `spec.ft` 또는 `status.ft`가 있고 노드에 이중화 관리자가 있다
- **WHEN** 과반수를 잃은 노드가 새 QEMU를 띄우려 한다
- **THEN** `before_start`가 `read_index`로 과반의 기록을 확인하지 못해 기동을 보류하며, 이 거절을 기동 실패 횟수에 넣지 않고 다시 시도한다
- **AND** 관리자가 없는 노드는 `spec.ft`가 있거나 `seeding`·`protected` 상태이거나 덧씌움이 남아 있으면 켜지 않되, 이중화를 끈 뒤 이 조건에 해당하지 않는 기록만 남으면 기동을 허용한다

#### Scenario: 상태 쓰기 도중 이중화 기록이 바뀐다

- **GIVEN** 작업자가 회차 4의 `protected`를 읽은 뒤 시험에서 회차 5의 `paused` 기록을 별도로 써서 동시 갱신을 모의했다
- **WHEN** 작업자의 상태 쓰기가 리비전 충돌로 실패한다
- **THEN** 여전히 이 노드에 배정된 VM이면 최신 `status.ft`를 다시 읽어 회차 5와 `paused`를 보존한 채 상태 쓰기를 재시도한다
- **AND** 다른 노드로 배정이 바뀌었으면 상태를 쓰지 않는다

### Requirement: 자리가 없어 멈춘 디스크를 상태에 알린다

노드는 쓸 자리가 없어 QEMU가 멈추고 `make_room`이 `PoolFull`을 돌려주면 VM을 멈춘 채 두고, 멈춘 디스크·볼륨과 그 볼륨 그룹이나 스토리지 풀을 `last_error`에
적어야 한다(SHALL).

#### Scenario: 볼륨을 키울 수 있는 경우

- **WHEN** 공간 부족 디스크가 하나이며 라이브 복원과 FT 조정의 제한이 없는 VM에서 드라이버가 `Grown`을 돌려준다
- **THEN** 노드는 VM을 이어서 실행하려고 한다. 늘리기 한도, 실패와 재개 보류의 처리 조건은 [공유 LVM 자동 확장](../volume-autogrow/spec.md)을 따른다

#### Scenario: 공유 LVM의 자리가 없다

- **GIVEN** 공유 LVM 풀(VG `sanvg`)의 볼륨 `db`를 첫 디스크로 쓰는 VM
- **WHEN** 디스크가 가득 차 VM이 멈추고 풀에서 더 확보할 자리가 없다
- **THEN** `last_error`는 `disk 0 (volume db) ran out of space in volume group sanvg; the VM is paused until the volume has room`이다
- **AND** `phase`는 `running`이고 `pid`는 그대로다

#### Scenario: 다른 종류의 풀

- **WHEN** 디렉터리 풀 `local`의 볼륨에서 같은 일이 난다
- **THEN** 자리 이름은 `storage pool local`이다

#### Scenario: 다시 돈다

- **WHEN** 자리를 늘린 뒤 VM이 다시 돈다
- **THEN** `last_error`가 지워진다

### Requirement: 디스크 I/O 오류를 VM이 도는 동안 상태에 알린다

노드는 자리 부족이 아닌 디스크 I/O 오류가 최근 60초 안에 난 VM을 계속 돌리면서, 가장 최근에 오류가 난 디스크의 볼륨·풀과 마지막 오류의
동작·까닭, 노드가 그 QEMU에 붙은 뒤 그 디스크에서 난 오류의 수를 `last_error`에 적어야 한다(SHALL).

#### Scenario: 쓰기 오류

- **GIVEN** 풀 `flaky`의 볼륨 `data`를 첫 디스크로 쓰는 VM
- **WHEN** 이 디스크의 오류가 모두 7번이고 마지막은 1초 전의 쓰기 `Input/output error`다
- **THEN** `last_error`는 `disk 0 (volume data) in storage pool flaky failed to write: Input/output error (7 errors); the guest sees the errors and the VM keeps running`이다
- **AND** `phase`는 `running`이다

#### Scenario: 오류가 멎었다

- **WHEN** 마지막 오류가 60초보다 오래됐다
- **THEN** `last_error`가 지워진다

### Requirement: 실패한 VM은 경보 조건 vm_failed에 걸린다

VM의 노드는 `vm_failed` 조건의 경보 규칙을 평가할 때 VM의 `status.phase`가 `failed`이면 조건이 맞은 것으로, 다른 값이면 맞지 않은 것으로 보아야
한다(SHALL).

#### Scenario: 포기한 VM

- **GIVEN** `vm_failed` 규칙이 있고 VM이 크래시로 `failed`가 됐다
- **WHEN** VM의 `status.node`(없으면 `spec.node`)인 노드가 규칙을 평가한다
- **THEN** 그 VM을 대상으로 조건이 맞는다
- **AND** 다시 켜 `phase`가 `failed`에서 벗어나면 맞지 않는다

### Requirement: CLI는 전원 동작이 끝날 때까지 기다린다

CLI는 `vm start`·`vm stop`·`vm reboot`을 같은 API로 보내고 Task가 끝날 때까지 최대 15분 기다려, 성공하면 한 줄을 출력하고 실패하거나 시간이
지나면 오류로 끝나야 한다(SHALL).

#### Scenario: 강제 정지

- **WHEN** `orbivisorctl vm stop "web 1" --force`를 실행한다
- **THEN** `POST /api/v1/vms/web%201/actions/stop?mode=force`를 보내고 Task가 성공하면 `vm web 1: stop done`을 출력한다

#### Scenario: Task가 실패했다

- **WHEN** `orbivisorctl vm start web`의 Task가 실패한다
- **THEN** `task <id> failed: <까닭>` 오류로 끝난다

### Requirement: 웹은 지금 할 수 있는 전원 동작만 연다

웹 화면은 VM의 상태나 끝나지 않은 Task 때문에 할 수 없는 시작·정지·재시작·강제 정지를 까닭과 함께 막아야 한다(SHALL).

#### Scenario: 전원 Task가 끝나지 않았다

- **GIVEN** 도는 VM의 `vm-stop` Task가 끝나지 않았다(`vm-start`·`vm-force-stop`·`vm-reboot`·`vm-move-cold`도 같다)
- **WHEN** 동작 메뉴를 연다
- **THEN** 시작·정지·재시작은 막혀 있고 강제 정지는 고를 수 있다

#### Scenario: 상태에 따른 단추

- **WHEN** 끝나지 않은 Task가 없는 VM의 동작 메뉴를 연다
- **THEN** 꺼진 VM(`spec.power`가 `stopped`, `phase`가 `stopped`나 `failed`)은 시작만, 도는 VM은 정지·강제 정지·재시작만 고를 수 있다
- **AND** `spec.power`가 `stopped`이고 `phase`가 `stopping`이면 강제 정지만, `spec.power`는 `running`인데 아직 `stopped`나 `failed`면 정지와 강제 정지만 고를 수 있다

#### Scenario: 되돌리거나 옮기는 중

- **WHEN** VM의 스냅샷 되돌리기나 마이그레이션 Task가 끝나지 않았다
- **THEN** 강제 정지도 막힌다

#### Scenario: 정지 알림의 다시 켜기

- **GIVEN** 웹에서 요청한 정지나 강제 정지 Task가 성공해 10초 동안 뜨는 성공 알림에 다시 켜기 단추가 있다
- **WHEN** 단추를 누른다
- **THEN** 그때의 VM 상태를 다시 보아 켤 수 있으면 `start`를 보내고, 이미 켜졌거나 지워졌으면 보내지 않고 까닭을 알린다

### Requirement: 일반 격리 컨테이너의 종료 원인을 다시 시작한 데몬에도 알린다

노드는 일반 격리 컨테이너의 실행 서비스를 이어받으며 데몬이 없는 사이에 스스로 끈 컨테이너를 게스트의 정상 종료로 보고해야 한다(SHALL).

#### Scenario: 실행 중에 데몬이 다시 뜬다

- **WHEN** 같은 일반 컨테이너를 두 번 시작하고 드라이버를 다시 만든다
- **THEN** 실행 서비스는 한 번만 시작되고 새 드라이버의 목록에도 1개가 있다
- **AND** 일반 종료는 지킴이에 `TERM`, 강제 정지는 서비스 전체에 `KILL`을 보내며 강제로 끝낸 경우 `guest_initiated=false`다

#### Scenario: 데몬이 없는 동안 스스로 껐다

- **WHEN** 새 드라이버가 `Halt` 기록을 발견한다
- **THEN** 처음에는 `Busy`로 보이고 `Stopped` 사건에 `guest_initiated=true`를 실어 알린 뒤 목록에서 사라진다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 전원 동작은 원하는 전원 상태를 쓰고 Task로 답한다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/vms.rs::modify_spec` | `crates/orbivisor-api/tests/vms.rs::start_schedules_and_stop_completes` `crates/orbivisor-api/tests/vms.rs::force_stop_does_not_wait_for_acpi` | 시험 |
| 전원 동작을 부르려면 vm.power 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/vms.rs::operators_manage_vms_and_viewers_only_read` | 시험 |
| 다른 작업이 걸린 VM의 전원은 바꾸지 않는다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/vm_firmware.rs::check_no_firmware_reset_task` `crates/orbivisor-api/src/snapshots.rs::check_no_migration` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | `crates/orbivisor-api/tests/snapshot_tasks.rs::force_stop_during_a_memory_snapshot_fails_it_and_removes_the_tag` `crates/orbivisor-api/tests/snapshot_tasks.rs::revert_blocks_power_changes_and_stops_if_started_meanwhile` `crates/orbivisor-api/tests/templates_api.rs::an_unfinished_untemplate_blocks_start_update_and_delete` `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` `crates/orbivisor-api/tests/migrate.rs::migrate_task_makes_the_vm_busy` `crates/orbivisor-api/tests/migrate.rs::migrating_phase_makes_the_vm_busy` `crates/orbivisor-api/tests/clones.rs::unfinished_clone_blocks_power_and_changes_of_the_source` `crates/orbivisor-api/tests/backups.rs::an_unfinished_backup_holds_the_vm` `crates/orbivisor-api/tests/vtpm_api.rs::secure_boot_changes_with_a_reset_of_the_uefi_variables` `crates/orbivisor-api/tests/template_tools.rs::refused_before_a_task_is_made` | 시험 |
| 템플릿은 켜지 않는다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-reconciler/src/worker.rs::start_stopped` | `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` `crates/orbivisor-reconciler/tests/reconcile.rs::never_starts_a_template` | 시험 |
| 켜기는 노드가 없는 VM에 노드를 정한다 | `crates/orbivisor-api/src/vms.rs::start_spec` `crates/orbivisor-api/src/vms.rs::no_node_error` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` `crates/orbivisor-api/src/vms.rs::host_full` | `crates/orbivisor-api/tests/vms.rs::start_picks_the_less_busy_node` `crates/orbivisor-api/tests/vms.rs::start_fails_when_no_node_can_run_the_vm` `crates/orbivisor-api/tests/numa.rs::starts_place_dedicated_vms_where_cpus_are_free` | 시험 |
| 고정된 노드가 켤 수 없으면 꺼진 VM만 다른 노드에서 켠다 | `crates/orbivisor-api/src/vms.rs::start_spec` `crates/orbivisor-api/src/vms.rs::starts_on` | `crates/orbivisor-api/tests/vms.rs::a_vm_pinned_to_a_maintenance_node_starts_elsewhere` `crates/orbivisor-api/tests/vms.rs::start_fails_when_only_the_maintenance_node_can_run_the_vm` `crates/orbivisor-api/tests/vms.rs::a_maintenance_node_cannot_be_chosen` `crates/orbivisor-api/tests/vms.rs::a_node_outside_node_affinity_is_refused_or_replaced_at_start` | 시험 |
| 장치를 바꾼 채 꺼지는 중인 VM은 다 꺼진 뒤에 켠다 | `crates/orbivisor-api/src/vms.rs::check_stopping_devices` `crates/orbivisor-types/src/hotplug.rs::devices_match` | `crates/orbivisor-api/tests/hotplug.rs::a_vm_stopping_with_changed_devices_starts_after_it_stops` | 시험 |
| 재시작은 도는 VM을 같은 노드에서 껐다 켠다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/tasks.rs::reboot` | `crates/orbivisor-api/tests/vms.rs::reboot_restarts_the_vm` `crates/orbivisor-api/tests/cpu_models.rs::a_power_cycle_is_refused_when_the_node_cannot_run_the_new_cpu` `crates/orbivisor-api/tests/numa.rs::a_power_cycle_needs_room_for_the_new_dedicated_cpus` | 시험 |
| 미리 보기는 스펙과 Task를 쓰지 않는다 | `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-api/src/vms.rs::vm_action` | `crates/orbivisor-api/tests/ai_proposals.rs::the_two_dry_runs_check_without_writing` | 시험 |
| 전원 Task는 VM이 원하는 상태에 닿으면 성공한다 | `crates/orbivisor-api/src/tasks.rs::started_at` `crates/orbivisor-api/src/tasks.rs::stopped` `crates/orbivisor-api/src/tasks.rs::start_failure` | `crates/orbivisor-api/tests/vms.rs::start_schedules_and_stop_completes` `crates/orbivisor-api/tests/vms.rs::failed_start_fails_the_task` `crates/orbivisor-api/src/tasks.rs::a_stopped_vm_without_an_error_waits_for_the_error` | 시험 |
| 뒤에 온 전원 요청이 앞의 전원 Task를 대체한다 | `crates/orbivisor-api/src/tasks.rs::superseded` `crates/orbivisor-api/src/tasks.rs::reboot` `crates/orbivisor-api/src/tasks.rs::stopped` | `crates/orbivisor-api/tests/vms.rs::force_stop_during_reboot_wins` `crates/orbivisor-api/tests/vms.rs::start_right_after_reboot_leaves_the_vm_running` `crates/orbivisor-api/tests/snapshot_tasks.rs::snapshot_tasks_do_not_supersede_a_reboot` | 시험 |
| 노드는 자기에게 배정된 VM만 켜고 실제 상태를 적는다 | `crates/orbivisor-reconciler/src/worker.rs::start_stopped` `crates/orbivisor-reconciler/src/reconciler.rs::full_sync` `crates/orbivisor-reconciler/src/worker.rs::unassigned` `crates/orbivisor-reconciler/src/worker.rs::step` `crates/orbivisor-reconciler/src/worker.rs::is_secondary` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-types/src/ft.rs::owner` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-reconciler/tests/reconcile.rs::starts_assigned_vm_and_records_status` `crates/orbivisor-reconciler/tests/reconcile.rs::ignores_vms_not_assigned_to_this_node` `crates/orbivisor-reconciler/tests/reconcile.rs::the_start_time_is_set_on_start_and_cleared_on_stop` `crates/orbivisor-reconciler/tests/ft.rs::the_loser_writes_nothing` | 시험 |
| 끄기는 게스트에 종료를 요청하고 시간이 지나면 강제로 끈다 | `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-reconciler/src/worker.rs::stop_mode` `crates/orbivisord/src/config.rs::ReconcilerSection` `crates/orbivisor-reconciler/src/worker.rs::end_pair` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-api/src/ft.rs::before_stop` `crates/orbivisor-types/src/ft.rs::step` | `crates/orbivisor-reconciler/tests/reconcile.rs::acpi_stop_completes_when_guest_shuts_down` `crates/orbivisor-reconciler/tests/reconcile.rs::stop_escalates_to_force_when_guest_ignores_acpi` `crates/orbivisor-reconciler/tests/reconcile.rs::unresponsive_vm_is_forced_off_after_acpi_timeout` `crates/orbivisor-reconciler/tests/tpm.rs::an_answering_agent_is_polled_and_shuts_the_vm_down` `crates/orbivisor-reconciler/tests/ft.rs::stopping_ends_the_pair_first` `crates/orbivisor-reconciler/tests/ft.rs::the_loser_writes_nothing` `crates/orbivisor-api/tests/ft.rs::stopping_does_not_fail_over` | 시험 (실기 미확인) |
| 강제 정지는 게스트를 기다리지 않는다 | `crates/orbivisor-reconciler/src/reconciler.rs::force_stop` `crates/orbivisor-driver/src/qemu.rs::stop` `crates/orbivisor-driver/src/container/driver.rs::stop` | `crates/orbivisor-reconciler/tests/reconcile.rs::force_stop_does_not_wait_for_acpi` `crates/orbivisor-reconciler/tests/reconcile.rs::force_stop_is_ignored_while_power_is_running` | 시험 |
| 끄기를 취소한 VM은 게스트가 꺼져도 다시 켠다 | `crates/orbivisor-reconciler/src/worker.rs::on_event` | `crates/orbivisor-reconciler/tests/reconcile.rs::cancelled_stop_restarts_vm_when_guest_finishes_shutdown` `crates/orbivisor-reconciler/tests/reconcile.rs::new_stop_after_cancelled_stop_sends_acpi_again` | 시험 |
| QMP를 붙잡는 작업 중에는 끄기를 미룬다 | `crates/orbivisor-reconciler/src/worker.rs::reconcile` | `crates/orbivisor-reconciler/tests/reconcile.rs::busy_vm_is_neither_unresponsive_nor_forced_off` | 시험 |
| 요청하지 않은 종료는 게스트가 껐는지로 가른다 | `crates/orbivisor-reconciler/src/worker.rs::on_event` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` `crates/orbivisor-reconciler/src/worker.rs::step` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-reconciler/src/worker.rs::end_pair` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-api/src/ft.rs::before_stop` `crates/orbivisor-api/src/ft.rs::before_start` | `crates/orbivisor-reconciler/tests/reconcile.rs::guest_shutdown_turns_power_off` `crates/orbivisor-reconciler/tests/reconcile.rs::host_kill_does_not_turn_power_off` `crates/orbivisor-reconciler/tests/ft.rs::stopping_ends_the_pair_first` `crates/orbivisor-reconciler/tests/ft.rs::losing_while_stopping_leaves_the_winner_running` `crates/orbivisor-reconciler/tests/ft.rs::the_loser_writes_nothing` | 시험 (실기 미확인) |
| 크래시한 VM은 재시작 정책대로 다룬다 | `crates/orbivisor-reconciler/src/worker.rs::on_event` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` `crates/orbivisor-types/src/vm.rs::RestartPolicy` `crates/orbivisor-reconciler/src/worker.rs::keep_restart_cpu` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-api/src/ft.rs::before_start` `crates/orbivisor-api/src/ft.rs::claim_cold` `crates/orbivisor-types/src/ft.rs::step` | `crates/orbivisor-reconciler/tests/reconcile.rs::crash_without_restart_policy_marks_failed` `crates/orbivisor-reconciler/tests/reconcile.rs::crash_restarts_vm_with_on_failure_policy` `crates/orbivisor-reconciler/tests/ft.rs::a_protected_crash_waits_for_the_other_node` `crates/orbivisor-api/tests/ft.rs::a_cold_start_lets_the_other_side_win` | 시험 (실기 미확인) |
| 거듭 실패하면 기다림을 늘리다 포기한다 | `crates/orbivisor-reconciler/src/worker.rs::record_failure` `crates/orbivisor-reconciler/src/backoff.rs::record_up_to` `crates/orbivisor-reconciler/src/config.rs::RestartBackoff` | `crates/orbivisor-reconciler/tests/reconcile.rs::repeated_crashes_give_up` `crates/orbivisor-reconciler/tests/reconcile.rs::transient_start_failure_is_retried` `crates/orbivisor-reconciler/src/backoff.rs::doubles_up_to_max_then_gives_up` | 시험 |
| 다시 해도 같은 기동 오류는 곧바로 실패로 끝낸다 | `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-driver/src/error.rs::is_transient` | `crates/orbivisor-reconciler/tests/reconcile.rs::permanent_start_failure_marks_failed` `crates/orbivisor-reconciler/tests/reconcile.rs::unresolvable_volume_marks_failed` | 시험 |
| 기다리면 풀리는 까닭은 실패로 세지 않는다 | `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-reconciler/src/worker.rs::reconcile` | `crates/orbivisor-reconciler/tests/reconcile.rs::unavailable_pool_is_retried_without_powering_off` `crates/orbivisor-reconciler/tests/reconcile.rs::locked_image_is_retried_without_counting_failures` | 시험 |
| orbivisord가 다시 시작해도 VM은 계속 돈다 | `crates/orbivisor-driver/src/qemu.rs::attach` `crates/orbivisor-driver/src/qemu.rs::resume_left_stopped` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-driver/src/qemu.rs::monitor` `crates/orbivisor-driver/src/qemu/ft.rs::progress` `crates/orbivisor-reconciler/src/worker.rs::tell_ft` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-reconciler/src/worker.rs::owns` `crates/orbivisor-api/src/ft.rs::before_start` | `crates/orbivisor-reconciler/tests/reconcile.rs::restarted_reconciler_keeps_running_vms` `crates/orbivisor-reconciler/tests/qemu_restart.rs::vm_survives_opld_restart_and_is_controlled_again` `crates/orbivisor-reconciler/tests/reconcile.rs::vm_left_paused_continues_without_resolving_disks` `crates/orbivisor-reconciler/tests/ft.rs::an_ft_vm_starts_only_when_the_guard_agrees` `crates/orbivisor-driver/tests/qemu_ft.rs::restarting_either_daemon_keeps_both_guests` `crates/orbivisor-api/tests/ft.rs::starting_needs_the_record` `crates/orbivisor-api/tests/ft.rs::a_lagging_store_neither_starts_nor_kills` | 시험 (실기 미확인) |
| 응답하지 않는 VM은 켜 둔 채 알린다 | `crates/orbivisor-reconciler/src/worker.rs::reattach` | `crates/orbivisor-reconciler/tests/reconcile.rs::unresponsive_vm_is_reattached_and_reported` | 시험 |
| 과반수를 잃어도 VM을 다시 켠다 | `crates/orbivisor-reconciler/src/worker.rs::start_stopped` `crates/orbivisor-reconciler/src/worker.rs::write_status` `crates/orbivisor-reconciler/src/worker.rs::start` `crates/orbivisor-api/src/ft.rs::before_start` `crates/orbivisor-types/src/ft.rs::ft_busy` | `crates/orbivisor-reconciler/tests/no_quorum.rs::vm_is_restarted_without_quorum_and_status_catches_up` `crates/orbivisor-api/tests/ft.rs::a_lagging_store_neither_starts_nor_kills` `crates/orbivisor-reconciler/tests/ft.rs::the_worker_never_writes_the_record_back` `crates/orbivisor-reconciler/tests/ft.rs::a_node_without_the_guard_does_not_start_ft_vms` `crates/orbivisor-reconciler/tests/ft.rs::a_vm_with_fault_tolerance_off_starts_anywhere` `crates/orbivisor-reconciler/tests/reconcile.rs::status_is_not_written_after_the_vm_moved_away_meanwhile` | 시험 |
| 자리가 없어 멈춘 디스크를 상태에 알린다 | `crates/orbivisor-reconciler/src/worker.rs::make_room` `crates/orbivisor-reconciler/src/worker.rs::disk_place` | `crates/orbivisor-reconciler/tests/reconcile.rs::vm_paused_without_space_names_the_disk_and_volume_group` `crates/orbivisor-reconciler/tests/reconcile.rs::a_vm_paused_without_space_goes_on_once_its_volume_has_grown` | 시험 |
| 디스크 I/O 오류를 VM이 도는 동안 상태에 알린다 | `crates/orbivisor-reconciler/src/worker.rs::io_error_text` `crates/orbivisor-driver/src/qemu.rs::record_io_error` | `crates/orbivisor-reconciler/tests/reconcile.rs::disk_io_errors_name_the_disk_and_pool_while_the_vm_runs` | 시험 |
| 실패한 VM은 경보 조건 vm_failed에 걸린다 | `crates/orbivisor-api/src/alerts/engine.rs::observe` `crates/orbivisor-types/src/alert.rs::AlertCondition` | — | 코드 |
| CLI는 전원 동작이 끝날 때까지 기다린다 | `crates/orbivisorctl/src/cli.rs::act` `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisorctl/src/cli.rs::vm_stop_force_keeps_the_query` | 시험 |
| 웹은 지금 할 수 있는 전원 동작만 연다 | `web/src/vms/actions.ts::availability` `web/src/vms/actions.ts::allowedByState` `web/src/tasks/TaskToasts.tsx::TaskToasts` | `web/src/vms/actions.test.ts` | 시험 |
| 일반 격리 컨테이너의 종료 원인을 다시 시작한 데몬에도 알린다 | `crates/orbivisor-driver/src/split.rs::start` `crates/orbivisor-driver/src/container/driver.rs::with_units` `crates/orbivisor-driver/src/container/driver.rs::watch` `crates/orbivisor-driver/src/container/driver.rs::stop` | `crates/orbivisor-driver/src/container/driver.rs::starting_twice_is_starting_once` `crates/orbivisor-driver/src/container/driver.rs::a_halt_without_a_daemon_is_still_reported` `crates/orbivisor-driver/src/split.rs::calls_go_to_the_side_that_runs_the_vm` | 시험 |

## 확인 메모

- **계보**:
  - 계획 177과 `docs/guide/ft.md`의 인계·데몬 재시작 절을 이중화 관리자 및 작업자의 전원 처리와 대조했다.
  - 계획 2·4·5(설계 `docs/superpowers/specs/2026-10-20-opl-node-core-design.md` 5절)가 드라이버, reconciler, 전원 API·Task·CLI를 만들었다.
  - 계획 12(설계 `docs/superpowers/specs/2026-10-27-robustness-design.md` 4절)가 스냅샷을 만드는 중의 강제 정지를 열었다. 이 절은 QEMU가
    저장을 마치기 전에는 `quit`을 처리하지 않아, 강제 정지를 기다리는 약 15초 안에 끝난 저장은 성공한다고 적는다(QEMU의 이 거동은 문서로만 보았다).
  - 계획 84(6.3절)가 `dry_run` 미리 보기를 더했다.
- **실기 확인**: 계획 2·4·5·12의 본문에는 "실기"나 "실험실"이라는 말이 없어 실기로 확인했는지 알 수 없다. 실제 QEMU로 도는 시험은
  `crates/orbivisor-reconciler/tests/qemu_restart.rs`(기능 `qemu-it`)를 보았다. 이중화 종료·인계·재연결의 KVM 속도와 안정성은 실기 미확인이다(대장 `U-163`).
  - 계획 96-8의 템플릿 작업과 설계 175 §5·176 §5의 전원 처리 방식을 대조했다.
- **문서와 코드의 차이**:
  - 노드 코어 설계 5.1절은 켜기 Task가 실패하는 때를 "reconciler가 포기하면"으로만 적었다 — 코드는 600초가 지나도 실패로 끝내고, 이때
    reconciler는 포기하지 않았다.
  - 노드 코어 설계 5.1절은 `node`가 비어 있을 때 스케줄러가 노드를 고른다고 적었다 — 코드는 고정된 노드가 켤 수 없는 꺼진 VM의 노드도 다시
    고른다(`crates/orbivisor-api/src/vms.rs::start_spec`).
  - `docs/guide/vms.md`의 펌웨어 "한계"는 노드가 이미 정해진 VM의 `vm start`가 스케줄러를 거치지 않는다고 적었다 — 코드는 고정된 노드가 유지보수,
    배치 규칙, CPU·NUMA·GPU 같은 조건에 막히면 스케줄러로 다른 노드를 고른다. 펌웨어 능력은 이 조건에 없어 그 줄의 결론(켜다 실패)은 맞다.
- **시험이 없는 시나리오**(코드로만 확인): 일반 격리 컨테이너의 강제 종료 뒤 감시 작업 시간 초과, 전원 동작에서 그 VM을 볼 권한도 없을 때의 404, 배치된 적 없는 VM의 끄기, 409 `busy`, 복제·백업 중의 `stop`·`reboot` 거절, 디스크 암호화·풀기 중의
  거절, 표시가 남은 템플릿 되돌리기 중의 거절, 켜기에서 노드마다의 까닭을 숨기는 것(같은 함수를 VM 만들기로 본 시험은
  `crates/orbivisor-api/tests/permissions.rs`에 있다), 저장소가 거절한 노드를 빼고 다시 고르는 것, GPU·보안·내장 DHCP 때문에 다른 노드를 고르는 것,
  디스크·NIC 밖의 장치를 바꾼 채 꺼지는 VM, 재시작 전의 오버커밋 한도 검사, HA VM의 미리 보기 경고 차례, 미리 보기의 409 `cluster_upgrading`,
  600초를 넘긴 켜기, 옮기는 중인 볼륨의 다시 켜 보기, `vm-stop` 중 다시 켜기의 오류 글, 배정 없이 도는 VM의 경고, 에이전트에 종료를 요청한 VM을 60초 뒤 강제로 끄는 것(시험은
  에이전트로 요청하는 것까지만 본다), SIGKILL까지의 10초와 그 뒤 다시 끄기, 종료 이벤트가 오지 않은
  VM의 6초, 포기한 뒤 다시 센 횟수, 기다리는 VM의 끄기, 호스트 재부팅 뒤의 켜기, 기본값(60초·5번·10분 — 시험은 줄인 값을 쓴다), CLI의 실패 출력,
  웹 정지 알림의 다시 켜기.
  - `vm-template-tools` 대기 중 재시작 거부와 일반 격리에서 종료 신호의 구분은 코드로 확인했다.
  - 보조 노드의 미배정 경고 제외, 보호 중 크래시 때 CPU·NUMA를 기억하는 동작, 재연결한 모니터의 `COLO_EXIT` 처리, 설정 없이 기록만 남은 VM의 과반 확인은 코드로 확인했다.
- **다루지 않는 것**:
  - 이중화 보호 시작, 인계 판정, 보조 사본과 덧씌움 정리는 `vm-ft`에서 다룬다.
  - 켜기를 막는 오버커밋 한도의 셈 — `overcommit`
  - 켜기 조건의 내용: TPM 상태(409 `tpm_state_unavailable`)와 펌웨어 능력 — `vm-firmware`, 전용 CPU·NUMA — `numa-pinning`, GPU 자리(409
    `insufficient_gpu`) — `vm-gpus`, GPU 할당량 — `folder-quotas`, 강화 — `hardened-vm`, 기밀 — `confidential-vm`, 호스트 신뢰 — `host-trust`,
    내장 DHCP — `ipam-dhcp`
  - 방화벽 규칙을 넣지 못한 노드의 켜기 실패(`vm_no_firewall`·`vm_firewall_failed`) — `security-group-enforcement`
  - 복제본 승격을 기다리는 켜기 — `local-replication`
  - 자리가 없을 때 대기 노드를 깨우는 것 — `dpm`
  - 꺼서 옮기기(`vm-move-cold`)가 하는 끄기와 켜기 — `cold-move`
  - 끄기 직전의 계량기 읽기 — `usage-metering`
  - 옮기는 중인 볼륨을 열지 않는 것 — `volume-move`
  - 공유 디스크의 활성화 — `shared-disks`
  - Task의 줄·시간 제한·재시작으로 끊긴 Task — `tasks`
  - 동작 `hotplug` — `vm-hotplug`
  - 템플릿 만들기·되돌리기 — `templates-clones`
  - 복구 보류 중의 켜기(409 `restore_hold`) — `cluster-restore`
  - HA VM의 재시작·펜싱과 409 `ha_capacity` — `ha-recovery`, `ha-groups`
  - 라이브 복원 중의 켜기·끄기 — `live-restore`
  - 스냅샷으로 되돌리기와 그 태그로 켜기 — `vm-snapshots`
  - 배치 규칙 — `placement-rules`
  - 노드가 스스로 다시 켤 때 보류된 CPU 대신 쓰던 CPU로 켜는 것 — `cpu-models`
  - 에이전트로 끌지 정하는 것과 에이전트로 끄지 못할 때 — `guest-agent`. 호스트가 꺼질 때 도는 HA VM을 끄는 것(늘 ACPI로 요청한 뒤 강제) —
    `host-shutdown`
  - 그 밖에 기다렸다 다시 켜는 까닭: CPU 카탈로그 — `cpu-models`, 다른 켜기의 자리 예약 — `numa-pinning`, TPM 상태 — `vm-firmware`
  - 켤 수 없는 CPU나 NUMA 자리 때문에 같은 꼴(`spec.power`는 `stopped`, `phase`는 `failed`)로 끝나는 켜기 — `cpu-models`, `numa-pinning`
  - 경보의 평가 — `alerts`, 알림 보내기 — `notification-targets`, 기본 규칙 — `alert-defaults`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - 대장 Q-1: 꺼지는 중인 VM의 켜기가 한도를 넘는다(`crates/orbivisor-api/src/vms.rs::start_spec`). 같은 갈래라 CPU·NUMA·GPU 조건에 막힌 때도
    409 없이 `power`를 `running`으로 쓴다.
  - 대장 Q-16·Q-62: `phase`가 `failed`인 꺼진 VM을 다른 코드가 켜진 것으로 본다. 이 스펙의 `is_stopped`는 꺼짐으로 본다.
  - 대장 Q-37: 꺼진 VM의 볼륨을 찍거나 복사하는 동안 켤 수 있다(`crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task`).
  - 대장 Q-237: `PUT /vms/{key}`와 `POST /vms`로 `spec.power`를 바꾸는 길은 `vm.power`를 보지 않는다. 그래서 권한 요구사항은 전원 동작에만
    한정했다. `vm-config`의 남은 의문에 있다.
  - 600초로 실패한 켜기 Task: Task는 `failed`인데 VM은 뒤에 켜질 수 있다. 전원 Task가 기다리기만 한다는 설계대로인지, 사용자에게 알려야 하는지
    문서에서 찾지 못했다 · `crates/orbivisor-api/src/tasks.rs::wait_vm` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 켜기 미리 보기가 대기 노드를 깨울 수 있다. `start?dry_run=true`가 `no_node`나 `ha_capacity`로 거절되면 전원 관리(DPM)가 켜진
    클러스터의 리더에 자리 부족을 알리고, DPM이 `auto`면 이것을 까닭으로 대기 노드를 깨운다(켜진 채 만들 VM의 `POST /vm-checks`도 같은 길이다) ·
    API 설명은 미리 보기가 아무것도 바꾸지 않는다고 한다 · `crates/orbivisor-api/src/vms.rs::no_node_error`,
    `crates/orbivisor-api/src/vms.rs::check_ha_capacity`, `crates/orbivisor-api/src/power_manager.rs::record_shortfall` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 켜기 미리 보기가 복구 보류를 보지 않는다. 보류 중 루트 `cluster.admin`이 없는 사용자의 `start`는 409 `restore_hold`인데 같은
    사용자의 `start?dry_run=true`는 이 검사를 건너뛴다 · API 설명은 미리 보기가 같은 검사를 지난다고 한다 ·
    `crates/orbivisor-api/src/vms.rs::act_on_vm` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 재시작 도중 orbivisord가 다시 뜨면 VM이 꺼진 채 남는다. `vm-reboot`은 이어 하지 않는 종류라 실패로 끝나고, 이미 `stopped`로 쓴
    `spec.power`를 되돌리지 않는다. 끄기를 기다리다 600초를 넘겨도 같다 · 사용자는 켜진 VM을 바랐고, 같은 파일의 주석은 꺼서 옮기기를 버리면
    VM이 꺼진 채 남는다며 시간 제한을 두지 않는다 · `crates/orbivisor-api/src/tasks.rs::reboot`, `crates/orbivisor-api/src/tasks.rs::start` ·
    코드로만 확인, 재현하지 않음.
  - 결함 의심: 재시작이 GPU 자리를 보지 않고 VM을 끈다. 도는 VM에 노드가 줄 수 없는 GPU를 더해 두고 `reboot`하면 202로 끈 뒤 노드가 켜지 못해
    `failed`로 남는다 · 같은 자리의 주석은 끈 뒤 켜지 못해 꺼진 채 남는 것을 막으려고 CPU를 끄기 전에 본다고 하고, `start`는 GPU도 본다 ·
    `crates/orbivisor-api/src/vms.rs::act_on_vm`, `crates/orbivisor-reconciler/src/worker.rs::start` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 끈 직후 VM을 지우면 끄기 Task가 실패로 남는다. 지우기는 끝나지 않은 전원 Task를 보지 않고, 실행기는 200ms마다 VM을 읽으므로 그
    사이 지워지면 `VM was deleted`로 끝낸다 · VM은 바란 대로 꺼졌는데 실패로 보인다 · `crates/orbivisor-api/src/vms.rs::delete_vm`,
    `crates/orbivisor-api/src/tasks.rs::wait_vm` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 오프라인 노드에 고정된 VM의 켜기가 받아들여진다. 유지보수 노드와 달리 다른 노드를 고르지도 거절하지도 않고 202로 `power`를
    `running`으로 쓴다. Task는 오프라인 유예 뒤 실패하지만 `power`는 그대로라 노드가 돌아오면 VM이 켜진다 · 켤 수 없는 노드에 고정된 꺼진
    VM은 다른 노드에서 켠다는 같은 함수의 규칙과 어긋난다 · `crates/orbivisor-api/src/vms.rs::start_spec` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: orbivisord가 내려간 동안 꺼진 VM은 까닭을 보지 않고 다시 켠다. 그동안 게스트가 스스로 끈 VM도, `restart`가 `never`인데 크래시한
    VM도 켠다 · 노드 코어 설계 5.3절은 게스트가 끈 VM을 다시 켜지 않게 하고 `never`의 크래시는 끈 채 둔다고 한다. 다만 5.4절은 다시 뜬 뒤 원하는
    상태에 맞춘다고만 한다 · `crates/orbivisor-reconciler/src/worker.rs::reconcile` · 코드로만 확인, 재현하지 않음.
  - 결함 의심: 끈 VM에 돌거나 기다리던 때의 글이 남는다. 끄기 갈래가 `last_error`를 지우지 않아, 자리 부족이나 잠긴 이미지로 글이 있던 VM을
    끄면 `phase`가 `stopped`인데 `…the VM is paused until the volume has room`이나 `…; retrying`이 남는다 · 주석이 글을 남긴다고 한 것은 포기한
    `failed` VM뿐이다 · `crates/orbivisor-reconciler/src/worker.rs::reconcile` · 코드로만 확인, 재현하지 않음.
