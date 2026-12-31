# diagnose

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 138, 147, 181, 189, 194, 195 · 안내서 `docs/guide/logs.md#원인-찾기`

## Purpose

원인 찾기는 VM·노드·Task·경보 하나를 받아 증상을 고르고, 그 증상에 맞는 점검을 정해진 차례로 돌리고, 사건 시각 앞뒤 15분의 기록을 시간표 하나로
모은다. 장애를 만난 운영자와 VM 사용자가 경보·작업·노드·로그 화면을 돌지 않고 어디부터 볼지 정할 때 웹 `/diagnose`나 API로 쓴다. 이미 있는 상태와
기록만 읽고 새로 재거나 리소스를 바꾸지 않는다.

## Requirements

### Requirement: 대상 하나의 증상·점검·시간표를 한 답에 담는다

API는 `GET /diagnose`에 `kind`(`vm`·`node`·`task`·`alert`)와 `id`를 받으면 푼 대상, 고른 증상, 사건 시각과 창, 점검 결과, 시간표를 200 하나로 답해야
한다(SHALL).

#### Scenario: 실패한 켜기 Task

- **GIVEN** VM `web`의 `vm-start` Task가 실패 코드 `qemu_start_failed`로 끝났다
- **WHEN** 관리자가 `GET /diagnose?kind=task&id=<Task id>`를 부른다
- **THEN** 200이고 `target.kind`는 `task`, `target.name`은 Task의 종류 `vm-start`, `symptom`은 `vm_wont_start`다
- **AND** `checks[0]`은 `id`가 `task_failure`, `state`가 `problem`이다

#### Scenario: 이름으로 VM을 준다

- **WHEN** `GET /diagnose?kind=vm&id=web`을 부른다
- **THEN** `target.id`는 VM의 id이고 `target.name`은 `web`이다

#### Scenario: 경보

- **GIVEN** 규칙 `cpu-hot`의 경보가 노드 `node1`에 울리고 있다
- **WHEN** 경보 키 `<규칙 id>/node/<노드 id>`를 `id`로 준다
- **THEN** `target.id`는 그 키이고 `target.name`은 `cpu-hot · node1`이다
- **AND** 그 경보가 활성 경보(기다리는 중인 것 포함)가 아니면 `target.name`은 규칙 이름뿐이다

#### Scenario: 경보별 원인과 점검 시각

- **GIVEN** 같은 노드에서 경보 둘이 울리고 하나는 대기 중이다
- **WHEN** 울리는 경보 중 하나를 진단한다
- **THEN** `condition`은 대상 규칙의 조건 종류이고 `alerts`에는 대상 경보를 앞세워 울리는 두 건의 상세를 담는다. 대기 중인 경보와 관계없는 노드의 경보는 빠진다
- **AND** 해제 후에도 규칙을 찾으면 `condition`을 준다. 경보 이외의 대상은 `condition`을, 울리는 관련 경보가 없으면 `alerts`를 생략한다
- **AND** `checked_at`은 요청 처리 중 얻은 현재 시각이다. 지정한 `at`과 대상의 사건 시각이 모두 없으면 이 값을 사건 시각으로도 쓴다

### Requirement: 꼴이 틀린 조건은 400으로 거절한다

API는 `kind`가 없거나 네 종류가 아니거나, `id`가 1~200바이트가 아니거나, `at`이 유닉스 밀리초도 RFC 3339도 아니거나, 모르는 조건이 있거나, 경보의
`id`가 경보 키의 꼴이 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 틀린 조건

- **WHEN** `kind=pool`, `at=yesterday`, 201자의 `id`, `extra=1`을 저마다 넣어 부른다
- **THEN** 모두 400이다

#### Scenario: 경보 키의 꼴

- **WHEN** `id`가 `<규칙 id>/<대상 종류>/<대상 id>`이거나, 노드 대상이면서 뒤에 `/<포트>`나 `/hw/<부품>`이 붙었다
- **THEN** 받는다(포트와 부품은 1~64바이트이고 제어 문자가 없어야 하며, 포트에는 빈칸도 없어야 한다)
- **AND** VM 대상에 붙은 꼬리, 포트 뒤의 조각, 줄바꿈이 든 부품은 400이다

#### Scenario: 로그인하지 않았다

- **WHEN** 자격 증명 없이 부른다
- **THEN** 401이다

### Requirement: 볼 수 없는 대상은 없는 것과 같은 404다

API는 대상 VM·노드·Task를 읽을 권한이 없거나 경보 대상의 `alert.read`가 없으면 없는 대상과 같은 404로 답해야 한다(SHALL).

#### Scenario: 폴더만 볼 수 있는 사용자

- **GIVEN** `alice`는 폴더 `team-a`의 viewer이고 VM `secret`은 그 폴더 밖에 있다
- **WHEN** alice가 VM `secret`, 노드 `node1`, `secret`의 Task를 대상으로 부른다
- **THEN** 셋 다 404이고, 없는 VM `nope`도 404다

#### Scenario: 경보의 규칙이 없다

- **WHEN** 관리자가 없는 규칙의 id로 만든 경보 키를 준다
- **THEN** 404다
- **AND** 규칙이 있으면 그 경보가 활성이 아니어도 200이다

### Requirement: 점검할 VM과 노드를 대상에서 정해진 차례로 고른다

API는 대상에서 점검할 VM과 노드를 정해진 차례로 하나씩 고르고, 고를 것이 없거나 대상에 딸린 VM을 읽을 수 없으면 요청을 거절하지 않고 그것 없이
답해야 한다(SHALL).

#### Scenario: 점검할 VM

- **WHEN** VM, Task, VM 경보, Task 실패 경보를 대상으로 부른다
- **THEN** 점검할 VM은 차례로 그 VM, 그 Task의 대상 VM, 경보의 VM, 경보가 가리키는 Task의 대상 VM이다
- **AND** Task나 경보에 딸린 VM이 지워졌거나 읽을 수 없으면 200이고, VM이 없는 대상처럼 `qemu_log`는 `skipped`·`not_vm`이다

#### Scenario: 점검할 노드

- **WHEN** 대상에서 노드를 고른다
- **THEN** 노드와 노드 경보는 그 노드이고, 다른 활성 경보에 일어난 노드가 적혀 있고 부르는 사람이 그 노드를 읽을 수 있으면 그 노드다
- **AND** 그 밖에는 VM 상태의 노드, VM 스펙의 노드, 물은 Task나 증상의 Task가 돈 노드 차례로 처음 있는 것이다

### Requirement: 사건 시각 앞뒤 15분을 창으로 삼는다

API는 `at`을 받으면 그 시각을, 없으면 대상에서 얻은 사건 시각을, 그것도 없으면 지금을 가운데로 두고 앞뒤 15분(양 끝 포함)을 창으로 삼아야
한다(SHALL).

#### Scenario: 대상마다의 사건 시각

- **WHEN** `at` 없이 부른다
- **THEN** 활성 경보(기다리는 중인 것 포함)는 시작한 때, Task는 끝난 때(없으면 시작한 때, 그것도 없으면 id에 든 만든 때)다
- **AND** 노드와, 이미 풀려 활성이 아닌 경보는 지금이다

#### Scenario: VM의 마지막 Task가 실패했다

- **GIVEN** 꺼진 VM `web`에서 부르는 사람이 볼 수 있는 마지막 Task인 `vm-start`가 2시간 전에 실패로 끝났다
- **WHEN** `at` 없이 `web`을 대상으로 부른다
- **THEN** `at`은 그 Task가 끝난 때이고 `symptom`은 `vm_wont_start`다
- **AND** 그 뒤에 성공한 Task가 있으면 `at`은 지금이다

#### Scenario: 시각을 준다

- **WHEN** `at=1000`을 준다
- **THEN** 답의 `at`은 1000이다
- **AND** `window`는 보통 30분 길이이고 0보다 앞으로 가지 않는다

### Requirement: 작업과 경보의 증상은 종류로 정한다

API는 Task 대상이면 Task의 종류와 실패 여부로, 경보 대상이면 규칙의 조건 종류로 증상을 고르고 맞는 것이 없으면 `general`로 두어야 한다(SHALL).

#### Scenario: S3 경보의 증상 분류

- **WHEN** 경보 조건이 `s3_down`·`s3_gateway_down`·`bucket_nearly_full` 중 하나다
- **THEN** 저장소 문제로 분류한다. `bucket_key_expiring` 자체에는 증상 매핑이 없다

#### Scenario: Task

- **WHEN** 실패한 Task를 대상으로 부른다
- **THEN** `vm-start`는 `vm_wont_start`, `vm-migrate`·`vm-fleet-migrate`는 `migration_failed`, `vm-backup`·`backup-copy`·`backup-replicate`·`backup-restore`는
  `backup_failed`, `network-migrate`는 `network_problem`, `volume-`나 `snapshot-`으로 시작하는 것은 `storage_problem`이다
- **AND** `vm-ha-recover`는 실패하지 않았어도 `ha_restart`이고, 그 밖에 실패하지 않은 Task는 `general`이다

#### Scenario: 경보

- **WHEN** 경보를 대상으로 부른다
- **THEN** `node_offline`·`node_power_off`·`node_unstable`은 `node_offline`, `vm_failed`는 `vm_stopped_unexpectedly`, `ha_recovery`·`ha_capacity_insufficient`는
  `ha_restart`, `backup_job_failed`·`backup_verify_failed`·`backup_store_unavailable`은 `backup_failed`다
- **AND** `pool_usage`·`pool_lock_host_conflict`·`pool_path_down`·`node_fc_port_down`·`ceph_fs_down`·`ceph_fs_no_standby`·`hw_disk_failing`·`hw_raid_degraded`는 `storage_problem`, `node_link_down`·`bond_degraded`·`dhcp_failing`과
  `sdn_`으로 시작하는 조건은 `network_problem`, `capacity_runway`는 `capacity_runway`다
- **AND** `certificate_expiring` 같은 그 밖의 조건은 `general`이다

#### Scenario: Task 실패 경보

- **WHEN** 조건이 `task_failed`인 경보를 대상으로 부른다
- **THEN** 그 Task를 대상으로 부른 것과 같은 증상이다

### Requirement: 노드와 VM의 증상은 앞의 조건이 먼저다

API는 노드와 VM 대상의 증상을 지금 상태, 창 안의 볼 수 있는 Task, 볼 수 있는 활성 링크 경보로 정하되, 정해진 조건의 차례에서 처음 맞는 것을 골라야
한다(SHALL).

#### Scenario: 노드

- **WHEN** 노드를 대상으로 부른다
- **THEN** 오프라인이면 `node_offline`, 아니면서 준비되지 않았거나 오류가 있는 풀이 있으면 `storage_problem`, 아니면서 링크 경보(`node_link_down`·`bond_degraded`,
  기다리는 중인 것 포함)가 있으면 `network_problem`, 셋 다 아니면 `general`이다

#### Scenario: VM

- **WHEN** VM을 대상으로 부른다
- **THEN** 꺼져 있고(`stopped`·`failed`) 창 안에 실패한 `vm-start`가 있거나 상태에 `failed to start: ` 오류가 남았으면 `vm_wont_start`다
- **AND** 그다음은 창 안의 실패한 마이그레이션 `migration_failed`, 창 안의 `vm-ha-recover` `ha_restart`, 상태가 `failed`이거나 켜 두기로 한 VM이 꺼진
  `vm_stopped_unexpectedly`, 창 안의 실패한 `vm-backup`이나 `backup-restore` `backup_failed` 차례이고, 모두 아니면 `general`이다

#### Scenario: 켜기는 실패했지만 지금 돈다

- **GIVEN** 창 안에 실패한 `vm-start`가 있고 VM은 켜져 있다
- **WHEN** 그 VM을 대상으로 부른다
- **THEN** `vm_wont_start`가 아니다

### Requirement: 증상마다 정해진 점검을 정해진 차례로 답한다

API는 고른 증상의 점검 목록을 빠짐없이 정해진 차례로 `checks`에 담아야 한다(SHALL).

#### Scenario: 켜지지 않는 VM

- **WHEN** 증상이 `vm_wont_start`다
- **THEN** `checks`의 `id`는 `task_failure`, `qemu_log`, `node_capacity`, `disk_pools`, `networks`, `node_state`, `license` 차례다

#### Scenario: VM과 백업의 다른 증상

- **WHEN** 증상이 아래 가운데 하나다
- **THEN** `vm_stopped_unexpectedly`는 `qemu_log`, `node_state`, `node_capacity`, `ha_status`, `firing_alerts`, `recent_failures` 차례다
- **AND** `migration_failed`는 `task_failure`, `target_capacity`, `migration_network`, `cpu_compat`, `migration_blockers` 차례다
- **AND** `ha_restart`는 `ha_status`, `last_seen`, `task_failure`, `node_capacity`, `quorum` 차례다
- **AND** `backup_failed`는 `task_failure`, `backup_target`, `disk_pools`, `node_state` 차례다

#### Scenario: 노드와 인프라의 증상

- **WHEN** 증상이 아래 가운데 하나다
- **THEN** `node_offline`은 `last_seen`, `quorum`, `other_node_alerts`, `node_power`, `link_alerts` 차례다
- **AND** `storage_problem`은 `pool_state`, `task_failure`, `firing_alerts`, `node_state` 차례다
- **AND** `network_problem`은 `networks`, `link_alerts`, `firing_alerts`, `node_state` 차례다
- **AND** `capacity_runway`는 `capacity_forecast`, `pool_state`, `firing_alerts` 차례다
- **AND** `general`은 `task_failure`, `node_state`, `firing_alerts`, `recent_failures`, `pool_state` 차례다

### Requirement: 점검은 네 상태 가운데 하나와 까닭 코드로 답한다

API는 점검마다 `state`를 `ok`·`problem`·`unknown`·`skipped` 가운데 하나로, 그 까닭을 `detail_code`로 답해야 한다(SHALL).

#### Scenario: 점검 근거와 문제가 생긴 시각을 구별한다

- **WHEN** 사건 전후 기록을 본 `task_failure`·`recent_failures`·`other_node_alerts`를 받는다
- **THEN** `around_incident`는 참이며 다른 종류에서는 생략한다. 발생 시각을 알면 별도 `at`에 유닉스 밀리초로 적는다
- **AND** 실패 작업은 그 작업의 시각, 최근 실패 묶음은 가장 이른 작업 시각이다. 정상 종료 표시는 초를 1,000배 하고 전원 작업은 선택한 작업 시각을 쓴다
- **AND** 오프라인·다른 노드·링크·저장소 불가·울리는 경보 묶음은 해당 경보의 음수가 아닌 가장 이른 시작 시각을 쓴다. 전원 꺼짐 경보는 첫 일치 항목을 쓴다. 시각을 모르면 `at`을 생략한다

#### Scenario: 노드를 모른다

- **GIVEN** VM의 상태와 스펙에 노드가 없고 창 안에 증상의 Task도 없다
- **WHEN** 그 VM의 `node_state`, `disk_pools`를 점검한다
- **THEN** 둘 다 `unknown`이고 `detail_code`는 `node_unknown`이다

#### Scenario: VM이 아닌 대상

- **WHEN** 대상에 VM이 없는데 `qemu_log`, `ha_status`, `networks`, `disk_pools`, `migration_blockers`를 점검한다
- **THEN** `skipped`이고 `detail_code`는 `not_vm`이다

#### Scenario: HA 상태

- **WHEN** `ha_status`를 점검한다
- **THEN** HA를 켜지 않은 VM은 `skipped`·`no_ha`이고, HA 상태에 오류가 있으면 `problem`·`ha_error`이며 `text`는 그 첫 줄이다
- **AND** 오류가 없으면 `ok`·`ha_ok`이고, `params.moves`는 HA가 기억하는 옮긴 횟수다

#### Scenario: 라이선스

- **GIVEN** 부르는 사람이 클러스터 설정을 읽을 수 있다
- **WHEN** `license`를 점검한다
- **THEN** 한도를 넘었거나 끝났거나 맞지 않는 키면 `problem`(`license_over_limit`·`license_expired`·`license_invalid`)이고, 쓰는 중이거나 키가 없으면
  `ok`·`license_ok`다
- **AND** 설정을 읽을 수 없는 사용자에게는 상태 대신 `unknown`·`license_unreadable`을 준다

#### Scenario: 창 안의 실패한 Task

- **WHEN** `recent_failures`를 점검한다
- **THEN** 창 안의 볼 수 있는 실패한 Task가 있으면 `problem`·`failed_tasks`이고 `params.count`는 그 수, `href`는 `/tasks`다
- **AND** 없으면 `ok`·`no_failed_task`다

#### Scenario: 실패 코드가 없는 마이그레이션

- **WHEN** 실패한 옮기기에 실패 코드가 없다
- **THEN** `cpu_compat`은 `unknown`이고 `detail_code`는 `no_failure_code`다

### Requirement: 작업 실패 점검은 코드와 오류 첫 줄을 답한다

API는 `task_failure`에서 증상의 실패한 Task를, 없으면 창 안의 마지막 실패한 Task를 골라 종류·실패 코드·오류 첫 줄(300자까지)·Task 링크를 담고, 실패한
Task 없이 켜기에 실패한 VM이면 VM 상태에 남은 오류를 비밀을 가려 담아야 한다(SHALL).

#### Scenario: 실패한 Task

- **GIVEN** `vm-start`가 코드 `qemu_start_failed`와 여러 줄의 오류로 실패했다
- **WHEN** 점검한다
- **THEN** `problem`·`task_failed`이고 `params.op`은 `vm-start`, `params.code`는 `qemu_start_failed`, `text`는 오류의 첫 줄이다
- **AND** `href`는 `/tasks?task=<Task id>`다

#### Scenario: Task 없이 켜다 실패했다

- **GIVEN** 전원 설정으로 켜던 VM이 `failed`가 되고 상태 오류가 `failed to start: …`이며 그 안에 `password=` 값이 있다
- **WHEN** 점검한다
- **THEN** `problem`·`vm_start_failed`이고 `text`의 비밀번호 자리는 `••••`다
- **AND** VM이 다시 켜져 있으면 `ok`·`no_failed_task`다

### Requirement: 메모리 점검은 VM의 메모리를 노드의 남은 메모리와 견준다

API는 `node_capacity`에서 대상 VM의 노드를, `target_capacity`에서 `vm-migrate`의 대상 노드를 골라, 노드 메모리에서 호스트 예약과 그 노드의 켜진 다른
VM 메모리를 뺀 값보다 VM 메모리가 크면 `memory_short`로 답해야 한다(SHALL).

#### Scenario: 여유가 모자란다

- **GIVEN** 노드 메모리가 4096 MiB, 예약이 0, 켜진 다른 VM이 3548 MiB를 쓰고 대상 VM은 1024 MiB다
- **WHEN** `node_capacity`를 점검한다
- **THEN** `problem`·`memory_short`이고 `params.need_mib`는 1024다
- **AND** 다른 VM이 2048 MiB만 쓰면 `ok`·`memory_ok`이고 `params.free_mib`는 2048이다

#### Scenario: 스케줄러가 노드를 고르지 못했다

- **GIVEN** VM 상태에 스케줄 오류가 있다
- **WHEN** `node_capacity`를 점검한다
- **THEN** 메모리를 세지 않고 `problem`·`schedule_error`이며 `params.code`와 `text`는 그 오류의 코드와 첫 줄이다

#### Scenario: 견줄 수 없다

- **WHEN** 노드가 메모리 크기를 알리지 않았다
- **THEN** `unknown`·`memory_unknown`이다
- **AND** `target_capacity`에서 `vm-migrate`가 아니어서 대상 노드를 모르면 `unknown`·`target_unknown`, 대상 노드가 오프라인이면 `problem`·`node_offline`이다

### Requirement: 풀과 네트워크 점검은 쓰는 것이 노드에 준비됐는지 답한다

API는 `disk_pools`와 `networks`에서 VM이 쓰는 볼륨의 풀과 NIC의 네트워크가 그 노드에 준비됐는지를, `pool_state`에서 노드(모르면 모든 노드)의 풀이
쓸 만한지를 답해야 한다(SHALL).

#### Scenario: 디스크의 풀

- **WHEN** `disk_pools`가 VM의 디스크를 차례로 본다
- **THEN** 처음 걸린 것으로 볼륨이 없으면 `volume_missing`, 그 노드에 풀이 없으면 `pool_not_on_node`, 풀이 준비되지 않았으면 `pool_not_ready`,
  크기를 아는 풀의 남은 용량이 0이면 `pool_full`로 답하고 모두 `problem`이다
- **AND** 위 문제가 없고 준비된 풀에 오류 글이 남아 있으면 오류 글이 있는 첫 풀의 이름과 첫 줄 최대 300자를 `ok`·`pool_notice`로 알린다. 알릴 것도 없으면 `ok`·`pools_ready`다

#### Scenario: NIC의 네트워크

- **WHEN** `networks`가 사용자 모드 NAT(`user`)가 아닌 NIC를 본다
- **THEN** 네트워크가 없으면 `problem`·`network_missing`, 네트워크의 브리지가 그 노드에 없으면 `problem`·`bridge_missing`이다
- **AND** 모두 맞으면 `ok`·`networks_ok`다

#### Scenario: 노드의 풀

- **WHEN** `pool_state`를 점검한다
- **THEN** 준비되지 않았거나 크기를 알면서 남은 용량이 0인 풀이 있으면 `problem`·`pools_not_ready`이고 `params.count`는 그런 풀만 센다
- **AND** 위 문제가 없고 오류 글만 남은 풀이 있으면 `problem`·`pools_notice`로 해당 풀을 센다. 이름은 최대 5개이며 모든 노드를 보면 노드 이름을 앞에 붙인다. 모두 정상이면 `ok`·`pools_ready`다
- **AND** 풀이 하나도 없으면 `unknown`·`no_pools`다

### Requirement: 노드 점검은 저장된 노드 상태와 전원 기록으로 답한다

API는 `node_state`·`last_seen`·`node_power`·`quorum`에서 클러스터에 저장된 온라인·유지보수·종료 표시와 창 안의 볼 수 있는 Task, 볼 수 있는 활성
경보로 답해야 한다(SHALL).

#### Scenario: 오프라인과 유지보수

- **WHEN** `node_state`를 점검한다
- **THEN** 오프라인이면 `problem`·`node_offline`, 온라인이고 유지보수면 `problem`·`node_maintenance`, 둘 다 아니면 `ok`·`node_online`이다

#### Scenario: 노드 연결

- **GIVEN** 노드를 대상으로 불렀고 창 안에 그 노드의 `node-lease-lost` Task 둘과 `node-power-off` Task 하나가 있다
- **WHEN** `last_seen`을 점검한다
- **THEN** 온라인인지에 따라 `ok`·`node_online`이나 `problem`·`node_offline`이고 `params.fenced`는 3이다

#### Scenario: 전원

- **WHEN** `node_power`를 점검한다
- **THEN** 정상 종료 때 남긴 표시가 있으면 `problem`·`node_shutdown`이고 `params.action`은 `freeze`·`failover`·`migrate` 가운데 하나다
- **AND** 표시가 없고 창 안에 `node-power-off`·`node-standby`·`node-restart` Task가 있으면 `problem`·`power_task`, 그 노드의 `node_power_off` 경보가 지금
  활성이면(창 앞에서 시작했어도) `problem`·`power_off_alert`, 모두 없으면 `ok`·`power_ok`다

#### Scenario: 정족수

- **GIVEN** 투표 노드가 둘이고 하나만 온라인이다
- **WHEN** `quorum`을 점검한다
- **THEN** 온라인인 투표 노드가 절반을 넘지 않으므로 `problem`·`quorum_lost`이고 `params.online`은 1, `params.voters`는 2다

### Requirement: 옮기기를 막는 것은 GPU·기밀 설정·로컬 ISO다

API는 `migration_blockers`에서 VM에 GPU, 기밀 컴퓨팅 설정, 공유가 아닌 풀의 ISO 가운데 있는 것을 `gpu`·`confidential`·`local_iso`로 `params.list`에 담아
`problem`·`blockers`로 답해야 한다(SHALL).

#### Scenario: 기밀 VM에 로컬 ISO가 꽂혀 있다

- **WHEN** 기밀 컴퓨팅을 켠 VM에 공유가 아닌 풀의 ISO가 꽂혀 있다
- **THEN** `params.list`는 `confidential,local_iso`다

#### Scenario: 막는 것이 없다

- **WHEN** 셋 다 없거나 ISO가 공유 풀에 있다
- **THEN** `ok`·`no_blockers`다

### Requirement: 경보 점검은 볼 수 있는 활성 경보만 센다

API는 `firing_alerts`·`other_node_alerts`·`link_alerts`·`migration_network`·`backup_target`에서 부르는 사람이 볼 수 있는 활성 경보만 근거로 삼고, 맞는 경보가
있으면 `problem`으로 답해야 한다(SHALL).

#### Scenario: 대상과 노드에서 울리는 경보

- **WHEN** `firing_alerts`를 점검한다
- **THEN** 대상 VM의 것, 그 노드를 대상으로 한 것, 물은 경보 자신 가운데 상태가 `firing`인 경보가 있으면 `problem`·`firing`이다
- **AND** `params.count`는 규칙의 수, `params.names`는 규칙 이름 다섯 개까지다

#### Scenario: 같은 때 다른 노드의 경보

- **WHEN** `other_node_alerts`를 점검하고 다른 노드의 경보가 창 안에서 시작됐다
- **THEN** `problem`·`other_nodes_alerting`이고 `params.count`는 그 노드의 수다

#### Scenario: 링크

- **WHEN** 노드에 `node_link_down`이나 `bond_degraded` 경보가 있다
- **THEN** `link_alerts`는 `problem`·`link_down`이고 `params.ports`는 `노드/포트` 다섯 개까지다
- **AND** `migration_network`는 원본 노드와 `vm-migrate`의 대상 노드를 함께 본다

#### Scenario: 백업 저장소

- **WHEN** `backup_store_unavailable` 경보가 있거나, 경보는 없지만 실패 코드가 `backup_store_denied`다
- **THEN** `backup_target`은 `problem`이고 앞은 `store_unavailable`, 뒤는 `store_failure`다

### Requirement: 용량 예측 점검은 규칙이 보는 자원의 가장 급한 것을 답한다

API는 `capacity_runway` 경보에서 규칙이 고른 자원(고르지 않았으면 기본 자원)의 예측을 보아 이미 가득 찬 것, 규칙의 날 안에 가득 찰 것, 가득 찰 날이
가장 이른 것의 차례로 하나를 골라 답해야 한다(SHALL).

#### Scenario: 규칙의 날 안에 가득 찬다

- **GIVEN** 규칙이 30일이고 풀의 `pool_provisioned`가 90 %에서 5일 뒤 가득 찬다
- **WHEN** 점검한다
- **THEN** `problem`·`forecast_full_soon`이고 `params.resource`는 `pool_provisioned`다
- **AND** `href`는 `/capacity-planning?scope=pool:<풀 id>`다
- **AND** 규칙의 날 안인지는 예측 폭의 이른 쪽으로 재므로, 35일 뒤 가득이어도 이른 쪽이 28일 뒤면 `forecast_full_soon`이고 `params.days`는 35다

#### Scenario: 추세가 흔들린다

- **GIVEN** 18 %를 쓰고 20일 뒤 가득 찰 것으로 보이지만 추세가 흔들리고(`r2` 0.25) 사용이 80 % 아래다
- **WHEN** 점검한다
- **THEN** `ok`·`forecast_unsteady`이고 `params.used_pct`는 18, `params.days`는 20, `params.r2`는 0.25다

#### Scenario: 규칙의 날 안에 가득 찰 자원이 없다

- **GIVEN** 규칙이 30일이고, 한 자원은 꾸준히 늘어 40일 뒤(이른 쪽 35일 뒤), 다른 자원은 사용 80 % 아래에서 흔들리며 60일 뒤에 가득 찬다
- **WHEN** 점검한다
- **THEN** 가득 찰 날이 이른 40일의 자원을 골라 `ok`·`forecast_full_later`다
- **AND** 흔들리는 자원이 60일이 아니라 20일 뒤에 가득 차면 그것을 골라 `ok`·`forecast_unsteady`다

#### Scenario: 그 밖의 결과

- **WHEN** 예측 상태가 이미 가득이다
- **THEN** `problem`·`forecast_already_full`이다
- **AND** 90일 뒤에 가득 차면 `ok`·`forecast_full_later`, 가득 찰 자원이 없으면 `ok`·`forecast_ok`다

#### Scenario: 볼 수 없거나 읽지 못했다

- **WHEN** 루트의 `cluster.read`가 없거나 대상 풀을 볼 수 없다
- **THEN** `skipped`·`no_forecast_permission`이고 링크도 없다
- **AND** 권한은 있지만 예측을 읽지 못했거나 대상이 예측에 없으면 `unknown`·`forecast_unavailable`이다

### Requirement: QEMU 로그 점검은 콘솔 권한이 있을 때만 로그를 읽는다

API는 대상 VM의 `vm.console`이 있을 때만 QEMU 로그의 끝 16 KiB를 비밀을 가려 읽고, 오류로 보이는 줄을 20개까지 `qemu_log`의 `text`에 담아야 한다(SHALL).

#### Scenario: 켜기에 실패한 VM

- **GIVEN** 꺼진 VM의 로그에 `qemu-system-…: … Could not open …` 한 줄과 `warning: slow` 한 줄이 있다
- **WHEN** 관리자가 부른다
- **THEN** `problem`·`log_errors`이고 `params.kind`는 `qemu`, `params.count`는 1, `text`는 그 줄이며 `secret=` 뒤의 값은 `••••`다
- **AND** `href`는 `/vms/<이름>?tab=logs`다

#### Scenario: 도는 VM

- **WHEN** VM이 `running`이나 `migrating`이다
- **THEN** 이번이 아니라 바로 앞 실행의 로그(`qemu_previous`)를 읽는다

#### Scenario: 권한이 없다

- **WHEN** `vm.console`이 없는 사용자가 부른다
- **THEN** 로그를 읽지 않고 `skipped`·`no_log_permission`이다

#### Scenario: 읽지 못했다

- **WHEN** VM의 노드가 꺼져 있거나 VM 로그를 모르는 판이다
- **THEN** `unknown`·`vm_logs_unreadable`이다
- **AND** 놓인 적이 없는 VM은 `vm_never_placed`, 로그 파일이 없으면 `vm_log_missing`이다

#### Scenario: 읽은 것을 감사에 적는다

- **WHEN** 이 길로 QEMU 로그를 읽었다
- **THEN** 부를 때마다 `path`가 `/diagnose`이고 `detail`이 `vm=web kind=qemu via=diagnose` 꼴인 `vm.logs.read` 줄이 남는다

### Requirement: 시간표는 창 안의 기록을 이른 것부터 모은다

API는 대상과 그 노드에 관한 활성 경보·알림 기록·Task·VM 설정 이력·감사·노드 로그 가운데 창 안의 것을 시각이 이른 것부터 `timeline`에 담아야 한다(SHALL).

#### Scenario: 차례와 출처

- **WHEN** 관리자가 켜기에 실패한 VM을 대상으로 부른다
- **THEN** `timeline`의 `at`은 줄어들지 않고, 실패한 Task는 `source`가 `task`, `level`이 `error`, `title_code`가 `task_failed`이며 `text`는 오류의 첫 줄이다
- **AND** 창 밖의 기록은 없다

#### Scenario: Task의 범위

- **WHEN** 대상에 VM이 있다
- **THEN** 그 VM의 Task만 든다
- **AND** 대상에 VM이 없으면 그 노드의 Task가 든다

#### Scenario: 경보와 알림

- **WHEN** 대상이나 그 노드의 활성 경보가 창 안에서 시작했고, 대상 VM이나 볼 수 있는 그 노드의 이름으로 보낸 알림이 창 안에 있다
- **THEN** 활성 경보는 시작한 때에 `alert_firing`이나 `alert_pending`으로, 알림은 `alert_notified`, 풀림은 `alert_resolved`로 든다
- **AND** `node_offline`·`node_power_off`·`node_joined` 경보는 `source`가 `node_state`이고, 시험 알림은 들지 않는다

#### Scenario: 여러 곳에 보낸 알림

- **WHEN** 같은 때 같은 규칙과 대상의 알림을 알림 대상 셋에 보냈다
- **THEN** 시간표에는 한 줄이다

#### Scenario: VM의 설정 이력

- **WHEN** 창 안에 대상 VM의 설정이 바뀌었고, 관리자가 아니어도 그 설정 이력을 읽을 수 있는 사용자가 부른다
- **THEN** `source`가 `config`, `title_code`가 `config_changed`인 줄이 있고 `params`에 `op`, 바꾼 `user`, 바뀐 칸 다섯 개까지의 `fields`가, `text`에 바꾼 까닭이 든다

#### Scenario: 줄이 여는 곳

- **WHEN** 시간표의 줄에서 링크를 본다
- **THEN** Task는 `/tasks?task=<Task id>`, 활성 경보는 `/alerts`, 알림과 풀림은 `/alerts?tab=history`, 설정 이력은 `/history?kind=vm&key=<VM 이름>`이다
- **AND** 노드 로그는 `/nodes/<노드 이름>?tab=logs&source=<출처>&until=<그 줄의 시각>`이다

#### Scenario: 출처마다의 상한

- **WHEN** 한 출처의 기록이 많다
- **THEN** Task·알림 기록·설정 이력·감사는 저마다 100줄, 노드 로그는 모든 노드와 출처를 합쳐 50줄까지 담는다

### Requirement: 대상 노드를 볼 수 없으면 점검에서 노드 값과 노드 링크를 뺀다

API는 부르는 사람이 대상 노드를 읽을 수 없으면 점검의 `params`에서 `node`·`free_mib`·`total_mib`·`ports`·`nodes`를 빼고 노드 화면으로 가는 `href`를 비워야
한다(SHALL).

#### Scenario: 폴더만 볼 수 있는 사용자

- **GIVEN** 폴더 `team-a`의 viewer인 `alice`는 VM `web`을 볼 수 있지만 노드는 볼 수 없다
- **WHEN** alice가 `web`을 대상으로 부른다
- **THEN** 증상은 관리자가 받는 것과 같은 `vm_wont_start`다
- **AND** `node_capacity`의 `params`에 `node`와 `free_mib`가 없고, 볼 수 없는 VM의 Task는 답에 없다

### Requirement: 감사 줄과 노드 로그 줄은 각 권한에 따라 싣는다

API는 루트의 `audit.read` 또는 `cluster.admin`이 있을 때만 대상과 그 노드의 쓰기 요청을 시간표의 감사 줄에 싣고, 루트 `cluster.admin`이 있을 때만 노드 로그를 읽어 오류와 대상 VM의 경고를 실어야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 부르고 창 안의 `orbivisord` 로그에 `password=`가 든 오류 줄이 있다
- **THEN** `source`가 `log`인 줄이 있고 값은 `••••`다
- **AND** 이 줄의 `level`은 `error`, `title_code`는 `log_error`다

#### Scenario: 감사 줄

- **WHEN** 창 안에 대상 키나 경로의 한 조각이 대상 VM이나 그 노드의 id나 이름과 같은 쓰기 요청이 있다
- **THEN** `source`가 `audit`인 줄에 동작과 `params.status`가 들고, 상태가 400 이상이면 `level`이 `warning`이다
- **AND** `GET` 요청의 줄은 들지 않는다

#### Scenario: 감사 읽기 권한이 없는 조회 사용자

- **WHEN** viewer가 볼 수 있는 VM을 대상으로 부른다
- **THEN** 시간표에 `log`와 `audit`가 없고 `journalctl`도 돌지 않는다
- **AND** `notes`에 `node_logs_admin_only`가 있다

#### Scenario: 감사자

- **WHEN** 루트 `audit.read`만 있고 `cluster.admin`이 없는 감사자가 읽을 수 있는 VM의 쓰기 기록을 진단한다
- **THEN** 대상과 관련 있는 `audit` 줄은 보이지만 `log` 줄은 없고 노드 로그를 읽지 않는다

### Requirement: 노드 로그는 대상 노드부터 관련 노드 세 대까지 읽는다

API는 노드 로그를 읽을 때 대상 노드를 먼저 고르고 VM이 있으면 작업·이중화에 관련된 노드와 작은 클러스터의 일반 노드를 차례로 더해 중복과 없는 노드를 뺀 앞 세 대까지만 읽어야 한다(SHALL).

#### Scenario: 일반 노드가 세 대 이하인 클러스터

- **GIVEN** 일반 노드 `n0`과 `n1`, 위트니스 `w`가 있다
- **WHEN** 관리자가 `n1`의 VM을 진단한다
- **THEN** `n1`과 `n0`을 고르고 일반 노드를 더할 때 `w`는 뺀다
- **AND** VM이 없는 노드 `n1`의 진단에서는 `n1`만 고른다

#### Scenario: 일반 노드가 네 대 이상인 클러스터

- **WHEN** VM의 대상 노드가 `n1`, 작업 실행 노드가 `n2`, 작업 상대 노드가 `n3`, 이중화 주·보조 노드가 `n1`·`n4`다
- **THEN** `n1`·`n2`·`n3`까지 고른다
- **AND** 같은 VM에서 작업이 없으면 `n1`·`n4`만 고른다
- **AND** 세 대를 고른 뒤 `node-logs` 지원 여부를 본다. 지원하지 않는 노드가 있어도 네 번째 후보로 바꾸지 않는다

### Requirement: 노드 오류와 대상 VM의 경고를 중복 없이 모은다

API는 관련 노드의 오류와 대상 VM의 id가 적힌 데몬 경고를 모아 같은 노드의 같은 커서를 한 번만 세어야 한다(SHALL).

#### Scenario: 대상 VM의 경고가 다른 VM의 경고와 섞였다

- **WHEN** VM `web`의 진단 창에 `orbivisord` 경고 두 줄이 있고 한 줄에만 그 VM의 UUID가 있다
- **THEN** 그 줄만 `source=log`, `level=warning`, `title_code=log_warning`으로 싣고 `params`에는 `node`·`source`·`unit`을 담는다
- **AND** `orbivisord`·`storage`·`network` 오류는 UUID가 없어도 후보이고, 오류와 경고 이상 읽기에 모두 나온 같은 줄은 한 번만 담는다

### Requirement: 대상 VM이 적힌 로그 줄을 먼저 고른다

API는 중복을 걷어 낸 로그 가운데 대상 VM의 id가 있는 줄을 우선하고 같은 우선순위 안에서는 시간 창의 가운데에 가까운 순으로 총 50줄까지 골라야 한다(SHALL).

#### Scenario: 여러 노드에서 합쳐 51줄을 읽었다

- **GIVEN** 중복을 뺀 뒤 VM의 UUID가 있는 경고 1줄과 UUID 없는 오류 50줄이 있고 경고가 사건 시각에서 가장 멀다
- **WHEN** 관리자가 이 VM을 진단한다
- **THEN** 경고 1줄을 먼저 고르고 나머지는 시간 창의 가운데에 가까운 오류 49줄을 고른다
- **AND** 시간표에는 고른 줄들을 다른 기록과 함께 이른 시각부터 싣는다

### Requirement: 읽지 못한 기록은 `notes`로 알린다

API는 노드 로그·감사·설정 이력의 읽기가 오류로 끝나면 요청을 실패시키지 않고 나머지로 답하면서 까닭 코드를 `notes`에 담아야 한다(SHALL).

#### Scenario: 노드 로그를 읽지 못했다

- **WHEN** 관리자가 불렀는데 그 노드가 기능 `node-logs`를 알리지 않거나 한 출처라도 읽기에 실패했다
- **THEN** 200이고 `notes`에 `node_logs_unavailable`이 있으며 읽은 출처의 줄은 그대로 있다

#### Scenario: 감사나 설정 이력을 읽지 못했다

- **WHEN** 감사 목록이나 VM의 설정 이력을 읽는 것이 오류로 끝났다
- **THEN** 200이고 `notes`에 `audit_unavailable`이나 `config_history_unavailable`이 있다

#### Scenario: 모두 읽었다

- **WHEN** 관리자가 불렀고 읽지 못한 것이 없다
- **THEN** 답에 `notes`가 없다

### Requirement: 원인 찾기도 로그 읽기의 한도에 든다

API는 원인 찾기 요청을 같은 사용자의 로그 읽기와 같은 한도에서 세고, 노드 로그까지 읽는 요청은 그 읽기를 하나 더 세어야 한다(SHALL).

#### Scenario: 한도에 닿은 사용자

- **WHEN** 로그 읽기의 한도에 닿은 사용자가 원인 찾기를 부른다
- **THEN** 대상을 찾기 전에 429 `rate_limited`다

#### Scenario: 관리자의 노드 로그가 한도에 걸린다

- **GIVEN** 관리자의 한도가 읽기 하나만큼 남았고 대상의 노드가 기능 `node-logs`를 알린다
- **WHEN** 관리자가 원인 찾기를 부른다
- **THEN** 200이지만 노드 로그 줄이 없고 `notes`에 `node_logs_rate_limited`가 있다

#### Scenario: 노드 세 대에서 읽는다

- **WHEN** 관리자가 `node-logs`를 알리는 세 노드에 걸친 VM을 한 번 진단한다
- **THEN** 요청 한 번과 노드 로그 읽기 한 번으로 초당 5번 가운데 2번을 쓰고 세 노드의 로그는 병렬로 읽는다
- **AND** 노드마다 `node.logs.read` 한 줄씩 남기며 VM이 있으면 설명에 `level=warning`, 없으면 `level=error`를 적는다

### Requirement: 진단 머리의 대상 이름은 그 대상의 화면을 연다

웹은 진단 결과의 대상 이름을 VM·노드의 상세 화면, 경보 목록 또는 현재 화면의 작업 서랍으로 이어야 한다(SHALL).

#### Scenario: VM과 노드와 경보

- **WHEN** VM `web`, 노드 `svc01`, 경보 `cpu-high`의 진단 결과에서 각각 대상 이름을 누른다
- **THEN** 차례로 `/vms/web`, `/nodes/svc01`, `/alerts`를 연다

#### Scenario: 작업 서랍

- **WHEN** `/diagnose?kind=task&id=t1`에서 `vm-start`를 누른다
- **THEN** `/diagnose?kind=task&id=t1&task=t1`로 진단 화면 위에 그 작업을 연다

### Requirement: 원인 찾기는 경보와 문제의 원인 및 조치를 먼저 보인다

웹 `/diagnose`는 대상·증상·점검 시각을 머리에 보이고 원인과 조치, 점검 결과, 접힌 관련 기록으로 구분해야 한다(SHALL).

#### Scenario: 발생 시각과 점검 시각

- **WHEN** VM `web`을 사건 한 시간 뒤에 진단한다
- **THEN** 발생과 점검 시각을 함께 보인다. 두 값이 같으면 점검 시각만 보인다
- **AND** 점검 줄은 번호와 상태를 붙이고 처음에는 모두 접는다. 발생 시각을 모르는 문제에는 기록이 없다고 표시한다. 건너뛴 줄 외에는 펼치면 현재 상태와 사건 전후 기록 중 판단 근거가 보인다

#### Scenario: 경보와 중복되는 점검

- **WHEN** 울리는 경보 상세와 `firing_alerts` 문제가 함께 온다
- **THEN** 경보마다 심각도·제목·대상·시작 시각, 있는 값과 조건, 사전의 원인과 조치를 먼저 보인다. 같은 경보를 집계한 점검은 원인 목록에 반복하지 않는다
- **AND** `os_security_updates`는 `/patches`로, `node_unknown_executable`은 노드의 `?tab=security#exec-watch`로 잇는다
- **AND** 후자는 이름으로 찾은 노드의 신뢰 뷰, 없으면 노드 상태의 감시 자료를 쓴다. 사유가 있으면 사유를, 없으면 서로 다른 경로를 최대 5개까지 보이고 전체 수에서 보인 수를 뺀 나머지를 알린다

#### Scenario: 경보가 해제됐다

- **WHEN** 대상 규칙의 조건이 있고 그 경보는 해제되어 울리는 목록에 없다
- **THEN** 해제 안내와 해당 조건의 원인·조치를 보인다

#### Scenario: 작업이 실패했다

- **WHEN** `task_failure` 문제의 링크에서 읽은 작업을 목록에서 찾고 실패 사전이 설명을 제공한다
- **THEN** 실패 제목과 원인·조치를 쓰고 점검 상세와 오류 원문, 이동 링크가 있으면 함께 보인다
- **AND** 사전 설명이 없으면 점검 제목과 까닭 코드별 조치를 쓴다. 문제·울리는 경보·해제 안내가 모두 없으면 관련 기록 확인을 안내한다

#### Scenario: 관련 기록을 거른다

- **WHEN** 기록 수를 누른 뒤 변경을 고른다
- **THEN** `audit`·`config` 줄만 남는다. 기록이 있는 갈래에만 수와 선택 단추가 있다
- **AND** 기록이 없으면 빈 안내만 보인다. `notes`는 시간표 아래에 두고 `node_logs_admin_only`는 관리자 전용 로그를 제외했다고 알린다

### Requirement: 화면은 주소에 대상이 있을 때만 한 번 묻는다

웹은 주소에 맞는 `kind`와 비지 않은 `id`가 있을 때만 `GET /diagnose`를 부르고, 사용자가 새로 읽기를 누르기 전에는 스스로 다시 부르지 않아야 한다(SHALL).

#### Scenario: 대상이 없다

- **WHEN** `/diagnose`를 조건 없이 연다
- **THEN** API를 부르지 않고 경보·작업·노드·VM 화면에서 열라는 글을 보인다

#### Scenario: 다시 읽기

- **WHEN** 결과를 받은 뒤 다른 창에 갔다가 돌아온다
- **THEN** 다시 부르지 않는다
- **AND** "새로 읽기"를 누르면 같은 조건으로 다시 부른다

#### Scenario: 읽지 못했다

- **WHEN** 답이 404나 429다
- **THEN** 스스로 다시 시도하지 않고 오류 글을 보인다
- **AND** "새로 읽기"는 그대로 누를 수 있다

### Requirement: 경보·작업·노드·VM 화면에서 원인 찾기를 연다

웹은 경보 화면의 경보 줄, 실패한 Task의 서랍, 노드와 VM 상세의 ⋯ 메뉴에 그 대상의 `/diagnose` 주소를 여는 "원인 찾기"를 두어야 한다(SHALL).

#### Scenario: 경보 줄

- **WHEN** 규칙 `r1`의 노드 `n1` 경보를 경보 화면에서 본다
- **THEN** 링크는 `/diagnose?kind=alert&id=r1%2Fnode%2Fn1`이다
- **AND** 홈과 종의 짧은 경보 목록에는 링크가 없다

#### Scenario: 작업 서랍

- **WHEN** 실패한 Task의 서랍을 연다
- **THEN** 링크는 `/diagnose?kind=task&id=<Task id>`다
- **AND** 실패하지 않은 Task의 서랍에는 없다

### Requirement: 요약 단추는 도우미가 로그 도구를 쓸 수 있을 때만 보인다

웹은 사용자가 루트의 `assistant.use`를 가졌고 도우미가 켜져 있고 허용된 도구 묶음에 `logs`가 있을 때만, 원인 찾기 화면에 로그가 가는 곳과 함께
"요약·원인 추정" 단추를 보여야 한다(SHALL).

#### Scenario: 단추를 누른다

- **GIVEN** 도우미가 보내는 자료의 공개를 확인한 관리자다
- **WHEN** VM `web`의 화면에서 단추를 누른다
- **THEN** 도우미가 열리고, 서버가 답한 대상의 `kind`·`id`와 사건 시각을 넣은 질문이 바로 보내진다
- **AND** 아직 확인하지 않았으면 공개를 확인한 뒤에 보내진다

#### Scenario: 단추가 없다

- **WHEN** 도우미가 꺼져 있거나, `logs` 묶음이 없거나, 사용자에게 `assistant.use`가 없다
- **THEN** 단추도 로그가 가는 곳의 글도 없다
- **AND** 서버가 답한 대상의 `id`에 빈칸이나 줄바꿈처럼 영문·숫자·`._:/@+-` 밖의 글자가 있어도 없다

#### Scenario: 로그가 가는 곳

- **WHEN** 공급자가 OpenAI 호환이고 주소가 이 노드의 루프백이며 바깥 MCP 서버가 없다
- **THEN** "클러스터 밖으로 나가지 않음"이다
- **AND** 그 밖에는 사설 주소라도 "로그 일부가 <호스트>(으)로 갑니다"다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 대상 하나의 증상·점검·시간표를 한 답에 담는다 | `crates/orbivisor-api/src/diagnose.rs::get_diagnose` `crates/orbivisor-api/src/diagnose.rs::resolve` `crates/orbivisor-api/src/diagnose.rs::resolve_alert` `crates/orbivisor-types/src/diagnose.rs::Diagnosis` `crates/orbivisor-api/src/diagnose.rs::firing` | `crates/orbivisor-api/tests/diagnose.rs::a_failed_start_is_diagnosed_as_wont_start` `crates/orbivisor-api/src/diagnose.rs::firing_alerts_put_the_diagnosed_one_first` | 시험 |
| 꼴이 틀린 조건은 400으로 거절한다 | `crates/orbivisor-api/src/diagnose.rs::DiagnoseParams` `crates/orbivisor-api/src/diagnose.rs::get_diagnose` `crates/orbivisor-api/src/diagnose.rs::parse_alert_key` `crates/orbivisor-api/src/audit.rs::parse_time` | `crates/orbivisor-api/tests/diagnose.rs::bad_requests_are_refused` `crates/orbivisor-api/src/diagnose.rs::alert_keys_must_have_a_real_shape` | 시험 |
| 볼 수 없는 대상은 없는 것과 같은 404다 | `crates/orbivisor-api/src/diagnose.rs::require_read` `crates/orbivisor-api/src/diagnose.rs::resolve_alert` `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/diagnose.rs::hidden_targets_and_objects_stay_hidden` `crates/orbivisor-api/tests/diagnose.rs::bad_requests_are_refused` | 시험 |
| 점검할 VM과 노드를 대상에서 정해진 차례로 고른다 | `crates/orbivisor-api/src/diagnose.rs::resolve` `crates/orbivisor-api/src/diagnose.rs::resolve_alert` `crates/orbivisor-api/src/diagnose.rs::readable` `crates/orbivisor-api/src/diagnose.rs::gather` | — | 코드 |
| 사건 시각 앞뒤 15분을 창으로 삼는다 | `crates/orbivisor-api/src/diagnose.rs::last_failed_task_time` `crates/orbivisor-api/src/diagnose.rs::task_time` `crates/orbivisor-types/src/diagnose.rs::DiagnoseWindow` | `crates/orbivisor-api/tests/diagnose.rs::a_vm_without_time_is_seen_at_its_last_failed_task` `crates/orbivisor-types/src/diagnose.rs::window_and_uuid_time` | 시험 |
| 작업과 경보의 증상은 종류로 정한다 | `crates/orbivisor-types/src/diagnose.rs::task_symptom` `crates/orbivisor-types/src/diagnose.rs::alert_symptom` `crates/orbivisor-types/src/diagnose.rs::select_symptom` | `crates/orbivisor-types/src/diagnose.rs::task_symptoms_follow_the_table` `crates/orbivisor-types/src/diagnose.rs::alert_symptoms_follow_the_table` | 시험 |
| 노드와 VM의 증상은 앞의 조건이 먼저다 | `crates/orbivisor-types/src/diagnose.rs::select_symptom` `crates/orbivisor-api/src/diagnose.rs::symptom_facts` `crates/orbivisor-api/src/diagnose.rs::start_error` | `crates/orbivisor-types/src/diagnose.rs::node_and_vm_symptoms` `crates/orbivisor-api/src/diagnose.rs::symptom_facts_from_a_failed_start` | 시험 |
| 증상마다 정해진 점검을 정해진 차례로 답한다 | `crates/orbivisor-types/src/diagnose.rs::checks_for` | `crates/orbivisor-types/src/diagnose.rs::every_symptom_has_checks_without_repeats` | 시험 |
| 점검은 네 상태 가운데 하나와 까닭 코드로 답한다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-types/src/diagnose.rs::DiagnoseCheckState` `crates/orbivisor-types/src/diagnose.rs::DiagnoseCheck` `crates/orbivisor-api/src/diagnose.rs::earliest` `crates/orbivisor-api/src/diagnose.rs::offline_since` | `crates/orbivisor-api/src/diagnose.rs::node_state_quorum_and_unknowns` `crates/orbivisor-api/src/diagnose.rs::qemu_log_check_reads_error_lines` `crates/orbivisor-api/tests/diagnose.rs::hidden_targets_and_objects_stay_hidden` `crates/orbivisor-api/src/diagnose.rs::firing_alerts_put_the_diagnosed_one_first` | 시험 |
| 작업 실패 점검은 코드와 오류 첫 줄을 답한다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-api/src/diagnose.rs::first_line` `crates/orbivisor-types/src/log_mask.rs::mask_secrets` | `crates/orbivisor-api/src/diagnose.rs::task_failure_reports_the_code_and_first_line` `crates/orbivisor-api/src/diagnose.rs::a_start_failure_without_a_task_comes_from_the_vm_status` | 시험 |
| 메모리 점검은 VM의 메모리를 노드의 남은 메모리와 견준다 | `crates/orbivisor-api/src/diagnose.rs::capacity` `crates/orbivisor-api/src/diagnose.rs::free_mib` `crates/orbivisor-api/src/scheduler.rs::memory_less_reserve_mib` | `crates/orbivisor-api/src/diagnose.rs::memory_short_pool_and_network_problems` `crates/orbivisor-api/src/diagnose.rs::healthy_vm_checks_are_ok` | 시험 |
| 풀과 네트워크 점검은 쓰는 것이 노드에 준비됐는지 답한다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-api/src/diagnose.rs::gather` | `crates/orbivisor-api/src/diagnose.rs::memory_short_pool_and_network_problems` | 시험 |
| 노드 점검은 저장된 노드 상태와 전원 기록으로 답한다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-types/src/node.rs::NodeShutdown` | `crates/orbivisor-api/src/diagnose.rs::node_state_quorum_and_unknowns` | 시험 |
| 옮기기를 막는 것은 GPU·기밀 설정·로컬 ISO다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-api/src/diagnose.rs::gather` | — | 코드 |
| 경보 점검은 볼 수 있는 활성 경보만 센다 | `crates/orbivisor-api/src/diagnose.rs::check` `crates/orbivisor-api/src/diagnose.rs::link_check` `crates/orbivisor-api/src/diagnose.rs::on_node` `crates/orbivisor-api/src/alerts/mod.rs::list_alerts` | — | 코드 |
| 용량 예측 점검은 규칙이 보는 자원의 가장 급한 것을 답한다 | `crates/orbivisor-api/src/diagnose.rs::runway_check` `crates/orbivisor-api/src/diagnose.rs::runway_facts` `crates/orbivisor-api/src/diagnose.rs::runway_trends` | `crates/orbivisor-api/src/diagnose.rs::capacity_forecast_check_explains_the_runway` `crates/orbivisor-api/src/diagnose.rs::runway_trends_follow_the_rule_resources` | 시험 |
| QEMU 로그 점검은 콘솔 권한이 있을 때만 로그를 읽는다 | `crates/orbivisor-api/src/diagnose.rs::read_qemu_log` `crates/orbivisor-api/src/diagnose.rs::error_lines` `crates/orbivisor-api/src/vm_logs.rs::mask_text` | `crates/orbivisor-api/tests/diagnose.rs::a_failed_start_is_diagnosed_as_wont_start` `crates/orbivisor-api/tests/diagnose.rs::hidden_targets_and_objects_stay_hidden` `crates/orbivisor-api/src/diagnose.rs::qemu_log_check_reads_error_lines` | 시험 |
| 시간표는 창 안의 기록을 이른 것부터 모은다 | `crates/orbivisor-api/src/diagnose.rs::get_diagnose` `crates/orbivisor-api/src/diagnose.rs::timeline` `crates/orbivisor-api/src/diagnose.rs::alert_history_entries` `crates/orbivisor-api/src/diagnose.rs::config_entries` `crates/orbivisor-types/src/diagnose.rs::MAX_PER_SOURCE` | `crates/orbivisor-api/tests/diagnose.rs::a_failed_start_is_diagnosed_as_wont_start` | 시험 |
| 대상 노드를 볼 수 없으면 점검에서 노드 값과 노드 링크를 뺀다 | `crates/orbivisor-api/src/diagnose.rs::redact` `crates/orbivisor-api/src/diagnose.rs::gather` | `crates/orbivisor-api/tests/diagnose.rs::hidden_targets_and_objects_stay_hidden` `crates/orbivisor-api/src/diagnose.rs::hidden_nodes_are_redacted` | 시험 |
| 감사 줄과 노드 로그 줄은 각 권한에 따라 싣는다 | `crates/orbivisor-api/src/diagnose.rs::get_diagnose` `crates/orbivisor-api/src/diagnose.rs::audit_entries` `crates/orbivisor-api/src/diagnose.rs::log_entries` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/diagnose.rs::hidden_targets_and_objects_stay_hidden` `crates/orbivisor-api/tests/diagnose.rs::a_failed_start_is_diagnosed_as_wont_start` `crates/orbivisor-api/tests/diagnose.rs::an_auditor_sees_audit_lines_but_no_node_logs` | 시험 |
| 노드 로그는 대상 노드부터 관련 노드 세 대까지 읽는다 | `crates/orbivisor-api/src/diagnose.rs::gather` `crates/orbivisor-api/src/diagnose.rs::log_nodes` | `crates/orbivisor-api/src/diagnose.rs::logs_are_read_from_every_node_the_failure_may_come_from` | 시험 |
| 노드 오류와 대상 VM의 경고를 중복 없이 모은다 | `crates/orbivisor-api/src/diagnose.rs::read_node_logs` `crates/orbivisor-api/src/diagnose.rs::log_entries` `crates/orbivisor-api/src/diagnose.rs::get_diagnose` | `crates/orbivisor-api/tests/diagnose.rs::warnings_that_name_the_target_are_in_the_timeline` | 시험 |
| 대상 VM이 적힌 로그 줄을 먼저 고른다 | `crates/orbivisor-api/src/diagnose.rs::log_entries` `crates/orbivisor-api/src/diagnose.rs::get_diagnose` | — | 코드 |
| 읽지 못한 기록은 `notes`로 알린다 | `crates/orbivisor-api/src/diagnose.rs::log_entries` `crates/orbivisor-api/src/diagnose.rs::audit_entries` `crates/orbivisor-api/src/diagnose.rs::config_entries` | — | 코드 |
| 원인 찾기도 로그 읽기의 한도에 든다 | `crates/orbivisor-api/src/diagnose.rs::get_diagnose` `crates/orbivisor-api/src/diagnose.rs::log_entries` `crates/orbivisor-api/src/log_reads.rs::check` | — | 코드 |
| 진단 머리의 대상 이름은 그 대상의 화면을 연다 | `web/src/diagnose/DiagnosePage.tsx::DiagnosePage` `web/src/tasks/taskLink.ts::useTaskHref` | `web/src/diagnose/DiagnosePage.test.tsx` | 시험 |
| 원인 찾기는 경보와 문제의 원인 및 조치를 먼저 보인다 | `web/src/diagnose/DiagnosePage.tsx::DiagnosePage` `web/src/diagnose/DiagnosePage.tsx::CheckRow` `web/src/diagnose/DiagnosePage.tsx::Timeline` `web/src/diagnose/Conclusion.tsx::Conclusion` `web/src/diagnose/Conclusion.tsx::CheckFinding` `web/src/diagnose/Conclusion.tsx::UnknownFilesOf` `web/src/diagnose/Conclusion.tsx::actionHref` `web/src/diagnose/fill.ts::useFill` | `web/src/diagnose/DiagnosePage.test.tsx` | 시험 |
| 화면은 주소에 대상이 있을 때만 한 번 묻는다 | `web/src/diagnose/DiagnosePage.tsx::DiagnosePage` | `web/src/diagnose/DiagnosePage.test.tsx` | 시험 |
| 경보·작업·노드·VM 화면에서 원인 찾기를 연다 | `web/src/diagnose/link.ts::diagnoseHref` `web/src/diagnose/link.ts::alertKey` `web/src/alerts/AlertList.tsx` `web/src/tasks/TaskDrawer.tsx` `web/src/nodes/NodeHeader.tsx` `web/src/vms/detail/VmHeader.tsx` | `web/src/alerts/AlertsPage.test.tsx` `web/src/tasks/TaskDrawer.test.tsx` `web/src/nodes/NodeDetailPage.test.tsx` `web/src/vms/VmDetailPage.test.tsx` `web/src/diagnose/DiagnosePage.test.tsx` | 시험 |
| 요약 단추는 도우미가 로그 도구를 쓸 수 있을 때만 보인다 | `web/src/diagnose/AiSummary.tsx::AiSummary` `web/src/diagnose/AiSummary.tsx::staysInCluster` `web/src/diagnose/AiSummary.tsx::isLoopbackHost` `web/src/assistant/AssistantDrawer.tsx::AssistantDrawer` | `web/src/diagnose/DiagnosePage.test.tsx` `web/src/assistant/AssistantDrawer.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 저장소 증상에 들어가는 세 조건을 확인했다. 증상 분류는 코드 대조다.

- **419a61f6 대조** — 두 MDS 경보는 `storage_problem`으로 진단한다. 이 분기에서 함께 다루는 기존 FC 포트 경보도 목록에 보완했다. 조건별 진단 결과는 코드 근거다.

- **계보**: 설계 `docs/superpowers/specs/2026-12-19-plan138-logs-diagnosis-design.md` §3·§4가 화면과 API의 꼴, 증상, 점검 차례를 정했다. 계획
  `docs/superpowers/plans/2026-12-19-plan138-3-diagnose.md`가 증상 표와 점검 표를 확정해 만들었고, `2026-12-19-plan138-4-ai-diagnose.md`가 요약 단추를 더하고
  경보 키의 꼴을 좁혔다. 그 뒤의 고침이 VM의 마지막 실패 시각과 `capacity_runway` 증상·`capacity_forecast` 점검을 더했고, 계획 147이 메모리 여유에서
  호스트 예약을 빼게 했다.
- **문서와 코드의 차이**:
  - `docs/guide/logs.md#원인-찾기`는 노드 로그를 볼 수 없다는 안내를 시간표 위에 둔다고 한다. 웹은 시간표 아래에 `node_logs_admin_only` 안내를 둔다(`web/src/diagnose/DiagnosePage.tsx::DiagnosePage`).
  - `docs/guide/logs.md#원인-찾기` — 점검마다 "보기" 링크가 있다 — `quorum`, `networks`, `ha_status`, `cpu_compat`, `migration_blockers`와 `disk_pools`의 대부분에는 링크가
    없다(`crates/orbivisor-api/src/diagnose.rs::check`).
  - `docs/guide/logs.md#원인-찾기` — 전부 정상이면 "문제를 찾지 못했습니다"를 보인다 — 문제·발화 경보·해제 안내가 없으면 모두 `unknown`이나 `skipped`여도 보인다
    (`web/src/diagnose/Conclusion.tsx::Conclusion`).
  - `docs/guide/logs.md#원인-찾기` — 권한이 없는 점검은 "건너뜀"이다 — `qemu_log`와 `capacity_forecast`만 그렇다. `license`는 `unknown`이고(같은 절의 뒤쪽은 맞게 적었다)
    경보 점검은 아래 남은 의문을 본다(`crates/orbivisor-api/src/diagnose.rs::check`).
  - `docs/guide/logs.md#원인-찾기`의 용량 예측 — 이미 가득, 규칙의 날 안에 가득, 추세를 믿기 어려움, 그 뒤에 가득의 차례로 급한 것을 보인다 — 뒤의 둘에는 차례가 없다. 남은 자원 가운데 가득 찰
    날이 가장 이른 것을 고르고, 그것이 흔들리는지로 둘을 가른다(`crates/orbivisor-api/src/diagnose.rs::runway_check`).
  - `docs/guide/logs.md#원인-찾기`의 증상 표 — 실패한 옮기기 작업이면 마이그레이션 실패다 — `vm-migrate`와 `vm-fleet-migrate`만 그렇고 `vm-move-cold`와 `vm-fleet-move`의 실패는 `general`이다
    (`crates/orbivisor-types/src/diagnose.rs::task_symptom`).
  - 같은 표의 고르는 때 — 스토리지는 풀 경보와 풀에 문제가 있는 노드, 네트워크는 링크 경보, 백업은 실패한 백업 작업, 노드 오프라인은 꺼진 노드뿐이다 — 실패한 `volume-`·`snapshot-`·`network-migrate`
    Task, 디스크·RAID·DHCP·SDN 경보, 백업 경보 셋, `node_unstable`도 그 증상이다(`crates/orbivisor-types/src/diagnose.rs::alert_symptom`).
  - `docs/guide/logs.md`의 "예: 디스크 파일이 없어 켜지지 않는 VM" — 첫 문제 "VM을 켜지 못했습니다"의 "보기"가 VM 로그 탭을 연다 — 그 결과(`vm_start_failed`)에는 링크가 없고, 로그 탭은 다음 점검
    `qemu_log`의 링크가 연다(`crates/orbivisor-api/src/diagnose.rs::check`).
  - `docs/guide/logs.md#비밀-가리기감사속도-제한` — 로그 읽기와 원인 찾기를 합쳐 초당 5번 — 관리자의 원인 찾기는 노드 로그를 읽을 때 한 번을 더 센다
    (`crates/orbivisor-api/src/diagnose.rs::log_entries`).
  - `GET /diagnose`의 API 설명 — 쓰는 것은 노드 로그를 읽은 노드마다 감사 `node.logs.read` 한 줄뿐이다 — QEMU 로그를 읽으면 `vm.logs.read`도 적는다
    (`crates/orbivisor-api/src/diagnose.rs::read_qemu_log`).
  - 계획 138-3의 시간표 — 노드의 `maintenance`가 바뀐 설정 이력을 `node_state`로 싣는다 — 노드는 설정 이력이 없는 종류라 묻지 않고, 유지보수 바꾸기는 감사 읽기 권한을 가진 사용자의 감사 줄로만
    든다(`crates/orbivisor-api/src/diagnose.rs::config_entries`).
  - 계획 138-3의 점검 표 — 볼륨이나 풀 상태가 없으면 `disk_pools`는 `unknown`이고, `last_seen`은 경보도 본다 — `disk_pools`는 `problem`(`volume_missing`·`pool_not_on_node`)이고 `last_seen`은 Task만
    센다(`crates/orbivisor-api/src/diagnose.rs::check`).
  - 계획 138-3의 결과 — 노드 로그 탭은 링크의 `source`와 `until`을 읽지 않는다 — 지금은 읽어 그 출처의 그 시각 무렵을 연다(`web/src/nodeLogs/NodeLogsTab.tsx::NodeLogsTab`).
- **시험의 값**: 시험은 실패 코드로 `node_memory_short`를 넣지만 Task의 실패 코드 표에 없는 값이라, 시나리오에는 표에 있는 `qemu_start_failed`를 썼다. 점검은 코드를 그대로 옮긴다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 대상 하나의 증상·점검·시간표를 한 답에 담는다: "경보".
  - 볼 수 없는 대상은 없는 것과 같은 404다: 경보 대상의 `alert.read`가 없는 때, "경보의 규칙이 없다"의 활성이 아닌 경보.
  - 사건 시각 앞뒤 15분을 창으로 삼는다: "대상마다의 사건 시각"(id에 든 만든 때를 셈하는 것만 `window_and_uuid_time`이 본다).
  - 작업과 경보의 증상은 종류로 정한다: `backup-copy`·`backup-replicate`, `node_unstable`, `ha_capacity_insufficient`, `backup_verify_failed`, `backup_store_unavailable`,
    `pool_lock_host_conflict`, `pool_path_down`, `node_fc_port_down`, `ceph_fs_down`, `ceph_fs_no_standby`, `hw_disk_failing`, `hw_raid_degraded`, `bond_degraded`, `dhcp_failing`.
  - 노드와 VM의 증상은 앞의 조건이 먼저다: 기다리는 중인 링크 경보.
  - 증상마다 정해진 점검을 정해진 차례로 답한다: `vm_wont_start` 밖의 전체 차례(시험은 `general`의 첫 점검과 모든 목록이 비지 않고 겹치지 않는 것을 본다).
  - 점검은 네 상태 가운데 하나와 까닭 코드로 답한다: "HA 상태"의 `ha_error`·`ha_ok`, "라이선스"의 `problem` 셋, "창 안의 실패한 Task", "실패 코드가 없는 마이그레이션", `networks`·`disk_pools`·
    `migration_blockers`의 `not_vm`.
  - 작업 실패 점검은 코드와 오류 첫 줄을 답한다: 창 안의 마지막 실패한 Task를 고르는 것.
  - 메모리 점검은 VM의 메모리를 노드의 남은 메모리와 견준다: "스케줄러가 노드를 고르지 못했다", "견줄 수 없다", 호스트 예약을 빼는 것(시험은 예약이 0이다).
  - 풀과 네트워크 점검은 쓰는 것이 노드에 준비됐는지 답한다: `pool_not_on_node`, `pool_full`, 노드의 풀 수와 이름 한도.
  - 노드 점검은 저장된 노드 상태와 전원 기록으로 답한다: "노드 연결", "전원".
  - 용량 예측 점검은 규칙이 보는 자원의 가장 급한 것을 답한다: 예측 폭의 이른 쪽이 가득 찰 날과 규칙의 날을 사이에 둔 때, "규칙의 날 안에 가득 찰 자원이 없다", 루트의 `cluster.read`와 풀의 권한을 보는 것(시험은 권한이 없다는 값을 넣는다).
  - QEMU 로그 점검은 콘솔 권한이 있을 때만 로그를 읽는다: "도는 VM", "읽지 못했다"의 `vm_never_placed`, "읽은 것을 감사에 적는다".
  - 시간표는 창 안의 기록을 이른 것부터 모은다: "경보와 알림", "여러 곳에 보낸 알림", "VM의 설정 이력", "줄이 여는 곳", "출처마다의 상한", "Task의 범위"의 VM이 없는 대상.
  - 감사 줄과 노드 로그 줄은 각 권한에 따라 싣는다: "감사 줄".
  - 관련 노드 선택은 작업 상대 노드와 이중화 보조를 각각 시험한다. 후보가 세 대를 넘거나 없는 id가 섞인 때는 코드로 확인했다.
  - 노드 오류와 대상 VM의 경고를 중복 없이 모은다. 시험은 경고의 UUID와 중복 제거를 본다. 노드가 다르고 커서가 같은 경우는 코드로 확인했다.
  - 원인 찾기는 경보와 문제의 원인 및 조치를 먼저 보인다: 점검 전부 접기, 패치 링크, 실패 사전 적용과 같은 시각 표시 생략, 기록 없음 및 필터별 일부 분기는 코드로 확인했다. API의 점검 종류별 시각과 빈 필드 생략도 일부만 시험한다.
  - 화면은 주소에 대상이 있을 때만 한 번 묻는다: "다시 읽기", "읽지 못했다".
  - 경보·작업·노드·VM 화면에서 원인 찾기를 연다: 짧은 경보 목록과 실패하지 않은 Task에 링크가 없는 것, 노드와 VM의 메뉴가 여는 주소(시험은 항목이 있는 것만 본다).
- **다루지 않는 것**:
  - 대상 종류에 맞춘 메뉴와 이동 경로 — `web-shell`
  - 노드 로그와 VM 로그의 출처·읽기·가리는 규칙, 로그 읽기의 한도(수·세는 자리·답), 링크로 연 로그 탭 — `system-logs`, 로그 읽기의 감사 줄(노드 로그 줄의 `path`와 `via=diagnose` 포함) — `audit-recording`,
    감사 로그의 읽기와 화면 — `audit-log`
  - 활성 경보와 보낸 기록을 모으고 거르는 것 — `alerts`, 규칙의 조건 — `alert-rules`, 예측의 계산과 `capacity_runway` 경보 — `capacity`
  - Task의 실패 코드와 읽을 권한 — `tasks`, 설정 이력 — `config-history`, 라이선스 상태 — `license`
  - 도우미의 도구 `diagnose`·`read_logs`와 도구 묶음 — `ai-tools`, 대화 자체의 규칙 — `ai-chat`, 도우미의 공급자와 공개 — `ai-settings`
  - 노드가 오프라인인지의 판정 — `node-liveness`, 종료 표시 — `host-shutdown`, 유지보수 — `node-maintenance`, 리스 끊김 기록 — `ha-flap`, 펜싱 기록 — `node-fencing`, 대기와 깨우기 — `node-standby`
  - 옮기기를 실제로 막는 규칙 — `live-migration`·`confidential-vm`, 권한 계산 — `effective-permissions`
- **남은 의문**(대기 중인 경보의 모의 화면을 제외하고 코드로 확인):
  - 결함 의심: 볼 수 없는 노드와 풀의 값이 점검에 남는다. 지금 동작 — 가리기는 대상 노드 하나의 읽기 권한만 보고 정해진 `params` 다섯 칸과 노드 링크만 뺀다. 그래서 대상 노드를 볼 수 없는 사용자에게
    `pool_state`의 `params.names`(그 노드의 풀 이름, 노드를 모르면 모든 노드의 `노드/풀` 이름), `disk_pools`의 풀 이름과 풀 오류 글, `networks`의 브리지, `quorum`의 투표 노드 수가 나간다. 거꾸로 옮기기의
    원본 노드만 볼 수 있으면 `target_capacity`에 볼 수 없는 대상 노드의 이름·메모리 여유·링크가 남는다. 의심하는 까닭 — 계획 138-3은 노드를 볼 수 없으면 노드 이름·여유·포트를 뺀다고 하고, `GET /nodes`와
    `GET /storage-pools`는 볼 수 있는 것만 주며 `GET /cluster`는 루트의 `cluster.read`를 요구한다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::redact`, `crates/orbivisor-api/src/diagnose.rs::gather`,
    `crates/orbivisor-api/src/diagnose.rs::check`.
  - 결함 의심: 볼 권한이 없어 거른 경보와 읽지 못한 노드의 기록을 "없다"로 답한다. 지금 동작 — 노드나 저장소의 `alert.read`가 없는 사용자에게 `link_alerts`·`migration_network`·`other_node_alerts`·`backup_target`이 `ok`다(대장 `Q-1530`).
    답하지 않은 노드의 경보·알림 기록·감사는 빠진 채 `notes`에 남지 않고, 알림 기록 전체를 읽지 못한 것도 알리지 않는다. 의심하는 까닭 — 설계 §3과 계획 138-3은 읽지 못하면 `unknown`이라 하고, 계획과
    안내서는 권한이 없으면 건너뜀이라고 한다. 감사 목록은 읽지 못한 노드를 `unreachable`로 알리는데 원인 찾기가 버린다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::check`,
    `crates/orbivisor-api/src/diagnose.rs::alert_history_entries`, `crates/orbivisor-api/src/diagnose.rs::audit_entries`.
  - 결함 의심: `cpu_compat`은 문제를 답할 수 없다. 지금 동작 — 실패 코드에 `cpu`가 들었는지 보는데 Task의 실패 코드 표에 그런 코드가 없어, 코드가 있는 실패는 모두 `ok`·`cpu_ok`("CPU 때문에
    실패하지 않았습니다")다. 의심하는 까닭 — 계획은 CPU 계열 코드를 문제로 적었다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::check`, `crates/orbivisor-types/src/task_failure.rs`.
  - 결함 의심: `backup_target`이 저장소 실패를 코드의 글자로 잘못 가른다. 지금 동작 — 실패 코드에 `store`가 들었는지 보므로 `restore_name_taken`은 `problem`·`store_failure`이고, 저장소의 자료나 키가 문제인
    `backup_corrupt`와 `backup_key_mismatch`는 `ok`·`store_ok`다. 의심하는 까닭 — 앞의 뜻은 복원할 VM 이름을 이미 쓴다는 것이고, 뒤의 둘은 코드 표가 저장소 이름을 함께 싣는 저장소 실패다. 앵커 —
    `crates/orbivisor-api/src/diagnose.rs::check`, `crates/orbivisor-types/src/task_failure.rs`.
  - 결함 의심: 증상과 다른 Task를 점검할 수 있다. 지금 동작 — 켜져 있는 VM의 창 안에 실패한 켜기와 실패한 옮기기가 있으면 증상은 `migration_failed`인데 점검이 보는 Task는 켜기다.
    그래서 `task_failure`는 켜기의 까닭을, `target_capacity`는 `target_unknown`을 답한다. 의심하는 까닭 — Task를 고르는 차례가 VM이 꺼졌는지를 보지 않아 증상의 차례와 다르다. 앵커 —
    `crates/orbivisor-api/src/diagnose.rs::gather`, `crates/orbivisor-types/src/diagnose.rs::select_symptom`.
  - 결함 의심: HA가 다시 켠 VM의 점검이 멈춘 노드를 보지 않는다. 지금 동작 — `last_seen`은 VM이 지금 있는 새 노드를 보아 온라인이면 `ok`이고, VM 대상의 Task에는 노드의 `node-power-off`·`node-lease-lost`가
    들지 않아 `params.fenced`도 0이다. 의심하는 까닭 — 이 점검은 노드를 마지막으로 본 때와 펜싱 기록을 보려는 것이고, `vm-ha-recover`는 멈춘 노드를 `from`에 담는다. 앵커 —
    `crates/orbivisor-api/src/diagnose.rs::gather`, `crates/orbivisor-api/src/diagnose.rs::check`, `crates/orbivisor-api/src/ha.rs`.
  - 결함 의심: 포트·부품 경보의 알림과 풀림이 시간표에 들지 않는다. 지금 동작 — 이런 알림 기록의 대상은 `노드/포트`나 `노드/부품`인데 시간표는 VM이나 노드의 이름과 똑같은 기록만 고른다. 풀린 링크·본딩·
    하드웨어 경보는 활성 목록에도 없어 흔적이 남지 않고, 풀 같은 다른 대상의 경보를 물으면 그 경보 자신의 알림도 빠진다. 의심하는 까닭 — 설계 §3은 대상과 그 노드의 경보를 시간표에 싣는다고 하고 활성 경보는
    포트까지 맞춘다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::alert_history_entries`, `crates/orbivisor-api/src/alerts/send.rs::record_of`, `crates/orbivisor-types/src/alert.rs::label`.
  - 결함 의심: 오류가 많은 노드에서 사건 무렵의 로그 줄이 빠질 수 있다. 지금 동작 — 노드별·조회 조건별로 창 끝에서부터 새 50줄까지만 읽은 뒤 대상 VM의 id가 있는 줄과 창의 가운데에 가까운 줄을 우선한다. 한 출처의 오류가 사건 뒤에 50줄을 넘으면 사건
    무렵의 줄은 읽히지 않고 `notes`에도 없다. 의심하는 까닭 — 안내서의 우선순위를 적용하기 전에 후보가 잘린다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::read_node_logs`, `crates/orbivisor-api/src/diagnose.rs::log_entries`,
    `crates/orbivisor-driver/src/journal.rs::journal_args`.
  - 결함 의심(낮음): 보지 못한 것을 정상으로 답하는 점검이 있다. 지금 동작 — 노드를 모르면 `networks`가 브리지를 보지 않고 `ok`이고, 대상에 VM이 없으면 `node_capacity`가 필요한 메모리를 0으로 보아 `ok`다.
    의심하는 까닭 — 계획 138-3의 표는 앞을 `unknown`으로 적었고, 대상에 맞지 않는 점검은 `skipped`라고 한다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::check`,
    `crates/orbivisor-api/src/diagnose.rs::capacity`.
  - 결함 의심(낮음): 결과에 쓰지 않는 QEMU 로그도 읽는다. 지금 동작 — `vm.console`이 있으면 `qemu_log`가 없는 증상에서도 로그를 읽고 `vm.logs.read` 줄을 남긴다. 의심하는 까닭 — 읽은 글이 답에
    들지 않는데 읽었다는 기록이 남고 다른 노드에 묻는다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::get_diagnose`.
  - 결함 의심(모의 화면 재현) — `resolve_alert`는 대기 중인 경보에도 `condition`을 준다. `crates/orbivisor-api/src/diagnose.rs::firing`은 발화한 경보만 반환하지만 `web/src/diagnose/Conclusion.tsx::Conclusion`은 대상이 여기 없으면 해제로 판단한다. 경보 하나가 `alert_pending`인 모의 응답에서 관련 기록에는 대기, 원인에는 이미 해제되었다는 글이 함께 보였다. 실제 클러스터는 확인하지 않았다.
  - 의문: 메모리 점검의 셈이 오버커밋 한도를 보지 않는다. 계획 138-3이 정한 셈에서 호스트 예약만 더 뺀 것이지만, 노드의 메모리 비율이 100 %를 넘으면 켤 수 있는 VM도 `memory_short`이고 100 % 아래면 한도에 막힌 VM도 `memory_ok`일 수
    있다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::free_mib`, `crates/orbivisor-api/src/scheduler.rs::memory_less_reserve_mib`.
  - 의문: 상한이 새 기록을 버린다. Task는 id 차례(오래된 것 먼저)로 100개를 고르므로 창 안에 노드의 Task가 100개를 넘으면 새 것이 빠지고, `recent_failures`와 `task_failure`도 그 안에서만 본다. 감사는 클러스터
    전체의 새 1000줄, 알림 기록은 새 500줄에서 대상을 거른다. 잘린 것은 `notes`에 없다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::gather`, `crates/orbivisor-api/src/diagnose.rs::audit_entries`.
  - 의문(낮음, 대장 `Q-1542`): 같은 노드에서 일어난 다른 VM의 경보도 이 VM의 `firing_alerts`와 시간표에 든다. 함수의 주석은 일어난 노드로 맞춘다고 하지만 다른 VM의 것까지 뜻했는지는 적지 않았다. 볼 수 있는 경보만이다.
    앵커 — `crates/orbivisor-api/src/diagnose.rs::on_node`.
  - 의문(낮음): 프로그램 이름이 붙은 QEMU의 경고 줄도 오류로 센다. 계획 138-3이 고르는 낱말에 `qemu-system`을 넣었고, 시험은 이름이 붙지 않은 경고만 정상으로 본다. 실제 로그에 그런 줄이 얼마나 남는지는 확인하지
    못했다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::error_lines`.
  - 의문(낮음): 같은 QEMU 오류를 한쪽만 가린다. VM 상태에서 온 켜기 오류는 비밀을 가리지만, Task의 오류로 온 것(`task_failure`와 시간표)과 `ha_error`·`schedule_error`·`pool_not_ready`의 글은 가리지 않는다. 같은
    원문은 Task와 VM의 읽기에서도 보인다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::check`, `crates/orbivisor-api/src/diagnose.rs::timeline`.
  - 의문(낮음): `task_failed`·`ha_recovery` 같은 한 번 알리는 경보는 활성 목록에 남지 않아 `at` 없이 부르면 Task가 끝난 때가 아니라 지금을 본다. 앵커 — `crates/orbivisor-api/src/diagnose.rs::resolve_alert`.
  - 데몬은 이제 저널 출력에 등급을 붙인다. 이미 정보 수준으로 기록한 오류·경고는 진단의 수준 조건에 들지 않는다(대장 `Q-1549`, `system-logs`).
  - 대장에 이미 있는 것: 시간표의 감사 링크(`/audit?id=`)를 화면이 읽지 않는 것 `Q-844`, 노드 로그를 읽지 못해도 감사의 상태가 200인 것 `Q-913`, 대기 노드를 오프라인으로만 보는 것 `Q-484`.
