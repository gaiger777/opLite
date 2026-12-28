# network-migration-steps

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 54, 67 · 안내서 `docs/guide/network.md#단순-네트워크를-sdn으로-옮기기`

## Purpose

만들어 둔 옮기기를 걸음으로 다룬다. 네트워크 관리자가 시작하면 Task가 단순 네트워크의 VM을 차례로 SDN 네트워크로 옮긴다. 끝내기 전에는
멈추거나 이어 가거나 원본으로 되돌릴 수 있고, 끝내면 다리를 걷는다.

## Requirements

### Requirement: 옮기기마다 걸음은 한 번에 하나만 돈다

API는 시작·이어 하기·되돌리기·끝내기마다 Task `network-migrate`를 만들어 202로 돌려주고, 끝난 옮기기에는 409 `migration_finished`, 온라인 노드에 그 옮기기의 끝나지
않은 Task가 있으면 409 `migration_in_progress`로 답해야 한다(SHALL).

#### Scenario: 도는 중에 다시 시작한다

- **GIVEN** 옮기기의 `start` Task가 돌고 있다
- **WHEN** 되돌리기를 보낸다
- **THEN** 409 `migration_in_progress`이고 새 Task는 없다

#### Scenario: 끝난 옮기기를 다시 시작한다

- **GIVEN** 단계가 `finished`인 옮기기
- **WHEN** `POST /network-migrations/{key}/start`를 보낸다
- **THEN** 409 `migration_finished`다

#### Scenario: Task를 돌리던 노드가 꺼졌다

- **GIVEN** 옮기기의 Task가 끝나지 않았지만 그 Task의 노드가 오프라인이다
- **WHEN** 다른 노드에 이어 하기를 보낸다
- **THEN** 202이고 요청을 받은 노드가 새 Task로 이어 간다

### Requirement: 시작은 다리를 놓은 뒤 VM을 차례로 옮긴다

Task `network-migrate`의 시작 걸음은 다리가 필요하면 먼저 놓아 준비를 120초까지 기다린 뒤, 막히지 않고 아직 옮기지 못한 NIC를 `parallel`개(기본
1개)까지 함께 옮기고 그 결과로 `status.phase`를 정해야 한다(SHALL).

#### Scenario: 모두 옮긴다

- **GIVEN** 꺼진 VM과 켜진 VM이 하나씩 계획된 옮기기
- **WHEN** 시작한다
- **THEN** 단계는 `running`을 거쳐 `moved`가 되고, 두 NIC의 `state`는 `moved`다

#### Scenario: 일부가 실패한다

- **GIVEN** VM 하나를 옮기지 못한다
- **WHEN** 걸음이 끝난다
- **THEN** 나머지 VM은 옮겨졌고 단계는 `failed`이며 Task도 `1 NIC(s) failed to move`로 실패한다
- **AND** 까닭은 그 NIC의 `status.vms[].error`에 있다

#### Scenario: 다리가 준비되지 않는다

- **WHEN** 다리 노드가 120초 안에 임시 physnet을 준비했다고 알리지 않는다
- **THEN** VM을 옮기지 않고 Task가 실패하며 단계는 `failed`다

#### Scenario: 실패한 NIC를 다시 옮긴다

- **GIVEN** 단계가 `failed`이고 NIC 하나는 `moved`, 하나는 `failed`다
- **WHEN** 까닭을 고친 뒤 이어 하기를 보낸다
- **THEN** `failed`인 NIC만 다시 계획해 옮긴다

#### Scenario: 원본에 NIC가 둘인 VM

- **GIVEN** 한 VM의 NIC 둘이 모두 원본에 있다
- **WHEN** 옮긴다
- **THEN** NIC마다 계획과 기록이 따로 있고 둘 다 대상으로 옮겨지며, 먼저 옮긴 NIC 때문에 둘째가 막히지 않는다

### Requirement: VM을 옮기기 직전에 다시 계획해 달라진 VM만 실패로 둔다

Task `network-migrate`는 NIC를 옮기기 직전에 다시 계획해 막히거나 방식이나 주소가 만들 때와 달라졌으면 그 NIC를 건드리지 않고 `failed`로 두며 다음 NIC로
넘어가야 한다(SHALL).

#### Scenario: 그사이 VM을 껐다

- **GIVEN** `live`로 계획된 VM을 시작하기 전에 껐다
- **WHEN** 옮기기를 시작한다
- **THEN** 그 NIC는 원본에 남은 채 `failed`이고 오류에 방식이 바뀌었다는 까닭이 있다
- **AND** 다른 VM은 옮겨진다

#### Scenario: 주소를 아는 곳만 달라졌다

- **GIVEN** 게스트 에이전트의 보고로 주소 `10.0.0.5`를 계획했다
- **WHEN** 옮기기 직전에 같은 주소와 방식으로 다시 계획된다
- **THEN** 달라진 것으로 보지 않고 옮긴다

#### Scenario: 그사이 VM을 지웠다

- **GIVEN** `pending`인 NIC의 VM을 시작하기 전에 지웠다
- **WHEN** 옮기기를 시작한다
- **THEN** 그 NIC의 `mode`는 `blocked`, 오류는 `the VM was deleted; skipped`이고 나머지를 옮긴 뒤 단계는 `moved`다

#### Scenario: NIC가 원본에 없다

- **GIVEN** 만든 뒤 그 NIC를 원본에서 뗐거나 MAC을 바꿨다
- **WHEN** 옮기기를 시작한다
- **THEN** 그 NIC만 `failed`이고 오류에 `is no longer on network`가 있다

### Requirement: 꺼진 VM은 스펙만 바꾼다

Task `network-migrate`는 `offline`으로 계획한 NIC의 스펙에서 네트워크와 주소만 대상의 것으로 바꾸고 그 NIC의 cloud-init 주소 설정을 비우며, MAC·모델·
보안 그룹·속도 제한은 그대로 두어야 한다(SHALL).

#### Scenario: cloud-init 고정 주소를 가진 VM

- **GIVEN** NIC 하나가 원본에 있고 cloud-init 고정 주소가 `10.0.0.11/24`인 꺼진 VM
- **WHEN** 옮긴다
- **THEN** NIC의 `network`는 대상, `ips`는 `10.0.0.11`이고 `cloud_init.networks`의 그 항목은 비었다
- **AND** MAC·모델·보안 그룹은 그대로다

#### Scenario: 그사이 켜졌다

- **WHEN** 다시 계획한 뒤 스펙을 쓰기 전에 VM이 켜진다
- **THEN** 스펙을 바꾸지 않고 그 NIC는 `failed`다

### Requirement: 라이브로 옮기는 VM은 tap만 다른 브리지로 옮긴다

노드는 `live`로 옮기는 NIC의 tap을 원본 브리지에서 떼어 OVS 통합 브리지에 붙이고 OVN이 포트를 켠 뒤 게스트의 링크를 내렸다 올리며, 30초 안에 포트가
켜지지 않으면 tap을 원본 브리지로 되돌리고 실패해야 한다(SHALL).

#### Scenario: 라이브로 옮긴다

- **GIVEN** `live`로 계획된 VM이 돌고 있다
- **WHEN** 옮긴다
- **THEN** 같은 QEMU 프로세스가 계속 돌고 NIC 장치를 빼거나 붙이지 않는다
- **AND** tap은 통합 브리지에 있고, 링크를 내렸다 올려 게스트가 DHCP를 다시 묻게 한다

#### Scenario: OVN이 포트를 켜지 않는다

- **WHEN** 30초 안에 포트가 켜지지 않는다
- **THEN** tap은 원본 브리지로 돌아가고, VM 스펙의 NIC도 원본 네트워크로 되돌아가며, 그 NIC는 `failed`다

#### Scenario: 앞서 만든 핫플러그 Task가 먼저 돈다

- **GIVEN** 스펙을 바꾸기 전에 만든 핫플러그 Task가 그 VM에 남아 있다
- **WHEN** 그 Task가 tap을 옮기지 않고 끝난다
- **THEN** 새 핫플러그 Task로 한 번 더 옮긴다

### Requirement: 껐다 켜서 옮기다 켜지지 않으면 원본에서 다시 켠다

Task `network-migrate`는 `restart`로 계획한 VM을 끄고 NIC와 전원을 한 번에 바꿔 켜며, 대상 네트워크에서 켜지지 못하거나 15분 안에 켜지지 않으면 원본
네트워크로 되돌려 켜고 그 NIC를 `failed`로 두어야 한다(SHALL).

#### Scenario: 껐다 켜서 옮긴다

- **GIVEN** `restart`로 계획된 켜진 VM
- **WHEN** 옮긴다
- **THEN** VM은 꺼졌다가 대상 네트워크에서 다시 켜져 있고 NIC는 `moved`다

#### Scenario: 대상에서 켜지 못한다

- **WHEN** 네트워크를 바꾼 VM이 켜지지 못한다
- **THEN** VM은 원본 네트워크에서 다시 켜지고 오류는 `the VM did not start on network "t-lan" and was started on "lan" again`으로 시작한다

#### Scenario: 켜는 데 너무 오래 걸린다

- **WHEN** 네트워크를 바꾼 VM이 15분이 지나도 켜지지 않는다
- **THEN** 끄고 원본 네트워크로 되돌려 켠다

### Requirement: 멈추면 옮기던 VM까지만 마치고 멈춘다

`POST /network-migrations/{key}/pause`는 도는 옮기기의 단계를 `paused`로 바꾸고, Task는 옮기고 있던 VM을 마친 뒤 새 VM을 시작하지 않고 끝나야
한다(SHALL).

#### Scenario: 도는 중에 멈춘다

- **GIVEN** VM 여럿을 차례로 옮기고 있다
- **WHEN** 멈춘다
- **THEN** 옮기던 VM은 끝까지 옮기고 남은 NIC는 `pending`이며, 단계는 `paused`다
- **AND** Task는 경고 `paused`와 함께 성공한다

#### Scenario: 이어서 한다

- **GIVEN** 단계가 `paused`인 옮기기
- **WHEN** `POST /network-migrations/{key}/resume`을 보낸다
- **THEN** 202이고 남은 NIC부터 옮긴다

#### Scenario: 돌지 않는 옮기기를 멈춘다

- **GIVEN** 단계가 `planned`인 옮기기
- **WHEN** 멈춘다
- **THEN** 409 `migration_not_running`이다

### Requirement: 노드가 다시 시작돼도 옮기기를 이어 간다

노드는 돌던 Task `network-migrate`를 다시 시작한 뒤 이어서 하고, 옮기는 중으로 적힌 NIC는 다시 계획하지 않고 마저 옮겨야 한다(SHALL).

#### Scenario: 옮기는 도중 노드가 다시 시작됐다

- **GIVEN** NIC 하나의 `state`가 `moving`일 때 Task를 돌리던 노드가 다시 시작됐다
- **WHEN** 노드가 Task를 이어서 한다
- **THEN** 그 NIC와 남은 NIC를 모두 옮기고 단계는 `moved`다

### Requirement: 다리 노드를 잃으면 다른 노드로 이어 간다

API는 다리 노드가 클러스터에서 지워지면 끝나지 않은 옮기기를 `paused`로 두고, 시작과 이어 하기의 `bridge_node`는 다리를 놓는 옮기기에서 다리가 아직 없거나 놓인
다리의 노드가 지워졌거나 오프라인일 때만 다른 노드로 바꾸도록 받아야 한다(SHALL).

#### Scenario: 다리 노드를 지웠다

- **GIVEN** 다리 노드가 `n1`인 끝나지 않은 옮기기
- **WHEN** `n1`을 클러스터에서 지운다
- **THEN** 지우기는 200이고 `warnings`에 그 옮기기가 멈췄다는 줄이 있다
- **AND** 옮기기는 `paused`이고 `status.bridge`가 없다

#### Scenario: 다른 노드로 이어 한다

- **GIVEN** 다리 노드가 지워져 `paused`인 옮기기
- **WHEN** `bridge_node` `n2`로 이어 하기를 보낸다
- **THEN** 202이고 다리는 `n2`에 놓인다

#### Scenario: 다리 노드가 꺼졌다

- **GIVEN** 다리 노드가 오프라인이고 도는 Task가 없는 옮기기
- **WHEN** 다른 `bridge_node`로 이어 하기를 보낸다
- **THEN** 202이고 새 노드에 다리를 놓는다

#### Scenario: 살아 있는 다리 노드를 바꾼다

- **GIVEN** 다리가 놓인 노드 `n1`이 온라인이다
- **WHEN** `bridge_node` `n2`로 이어 하기를 보낸다
- **THEN** 409 `migration_bridge_laid`다

#### Scenario: 다리 없는 옮기기

- **GIVEN** `bridge: false`로 만든 옮기기
- **WHEN** `bridge_node`를 주어 시작한다
- **THEN** 400 `invalid_migration`이다

### Requirement: 되돌리면 VM이 원본과 옛 설정으로 돌아간다

`POST /network-migrations/{key}/rollback`은 옮기거나 실패한 NIC를, `vms`를 주었으면 그 VM의 것만 원본 네트워크와 옮기기 전의 cloud-init 주소·보안 그룹으로
되돌리고, 모두 되돌렸으면 다리를 걷어 단계를 `rolled-back`으로 해야 한다(SHALL).

#### Scenario: VM 하나만 되돌린다

- **GIVEN** VM 둘을 옮겨 `moved`인 옮기기
- **WHEN** `vms`에 하나를 주어 되돌린다
- **THEN** 그 VM의 NIC는 원본에 있고 `ips`가 비며, `state`는 `rolled-back`이다
- **AND** 단계는 `moved`로 남고 다리도 그대로다

#### Scenario: 모두 되돌린다

- **WHEN** `vms` 없이 되돌린다
- **THEN** 단계는 `rolled-back`이고 다리가 걷힌다
- **AND** 그 원본으로 새 옮기기를 만들 수 있다

#### Scenario: 라이브로 옮긴 켜진 VM

- **GIVEN** `live`로 옮긴 VM이 켜져 있다
- **WHEN** 되돌린다
- **THEN** 끄지 않고 tap만 원본 브리지로 옮긴다

#### Scenario: 옮기기에 없는 VM

- **WHEN** 이 옮기기에 들지 않은 VM을 `vms`에 준다
- **THEN** 400 `invalid_migration`이다

#### Scenario: 껐다 켜야 돌아가는 VM

- **GIVEN** `restart`로 옮긴 켜진 VM이고 원본은 MTU 1400인 VXLAN, 대상 MTU는 1442다
- **WHEN** 되돌린다
- **THEN** VM을 껐다 켠다
- **AND** 원본 MTU가 대상보다 작지 않으면 켠 채로 되돌린다

#### Scenario: 옮긴 뒤 바꾼 설정

- **GIVEN** 옮긴 뒤 NIC의 보안 그룹을 바꾸고 `qos`에 `dscp`와 `out_mbps`를 주었다
- **WHEN** 되돌린다
- **THEN** 보안 그룹은 옮기기 전의 것이고, `qos`는 `dscp`가 빠지고 `out_mbps`만 남는다

#### Scenario: 일부를 되돌리니 옮긴 것이 없다

- **GIVEN** `paused`인 옮기기에서 VM `a`는 `moved`, `b`는 `pending`이다
- **WHEN** `a`만 되돌린다
- **THEN** 다리를 걷고 단계는 `rolled-back`이며, `b`를 옮기려면 새 옮기기를 만든다
- **AND** 다른 옮긴 NIC와 `pending`인 NIC가 함께 남으면 단계는 `paused`이고, 이어 하기는 되돌린 NIC를 다시 옮기지 않는다

### Requirement: 끝내면 다리를 걷고 라우터를 붙인다

`POST /network-migrations/{key}/finish`의 Task는 옮기거나 되돌리는 중으로 적힌 NIC가 없으면 다리를 걷은 뒤 `router`를 주었을 때 대상 네트워크를 그 라우터에 붙이고 단계를
`finished`로 하며, 그런 NIC가 있으면 다리를 그대로 두고 실패해야 한다(SHALL).

#### Scenario: 라우터를 주고 끝낸다

- **GIVEN** 단계가 `moved`인 옮기기와 라우터 `r1`
- **WHEN** `router`를 `r1`로 주어 끝낸다
- **THEN** 다리가 없어지고 `r1`의 인터페이스에 대상 네트워크가 있으며 단계는 `finished`다

#### Scenario: 원본에 남은 VM이 있다

- **GIVEN** NIC 하나가 원본에 남아 있다
- **WHEN** 끝낸다
- **THEN** Task는 성공하고 경고는 `1 NIC(s) are still on network "lan"`이다

#### Scenario: 다리 노드가 꺼져 있다

- **GIVEN** 다리 노드가 오프라인이다
- **WHEN** 끝낸다
- **THEN** 다리 노드를 기다리지 않고 경고와 함께 `finished`가 된다

#### Scenario: 옮기는 중인 NIC가 있다

- **GIVEN** Task를 돌리던 노드가 꺼져 NIC 하나의 `state`가 `moving`으로 남았다
- **WHEN** 끝낸다
- **THEN** Task는 `is still being moved; resume or roll back first`를 담은 오류로 실패하고 다리는 그대로다

#### Scenario: 다 옮기기 전에 끝낸다

- **WHEN** 단계가 `planned`, `paused`, `failed`인 옮기기를 끝낸다
- **THEN** 남은 NIC를 원본에 둔 채 `finished`가 된다

### Requirement: CLI의 걸음 명령은 준 이름을 그대로 보낸다

CLI `network migration`의 `network migration start`, `network migration resume`, `network migration pause`, `network migration finish`,
`network migration rollback`은 준 이름을 그대로 API에 보내 그 옮기기를 다뤄야 한다(SHALL).

#### Scenario: VM 하나를 되돌린다

- **WHEN** `network migration rollback mig mig-q`를 실행한다
- **THEN** `POST /network-migrations/mig/rollback`에 `vms`로 `mig-q`를 이름 그대로 보내 옮기기 `mig`에서 그 VM만 되돌린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 옮기기마다 걸음은 한 번에 하나만 돈다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::start_step` `crates/orbivisor-api/src/tasks/network_migrate.rs::live_task` | `crates/orbivisor-api/tests/network_migrate.rs::steps_do_not_overlap` `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` | 시험 |
| 시작은 다리를 놓은 뒤 VM을 차례로 옮긴다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::start` `crates/orbivisor-api/src/tasks/network_migrate.rs::lay_bridge` `crates/orbivisor-api/src/tasks/network_migrate.rs::settled` | `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` `crates/orbivisor-api/tests/network_migrate.rs::a_failed_live_move_keeps_the_vm_on_its_network` `crates/orbivisor-api/tests/network_migrate.rs::a_vm_with_two_source_nics_moves_both` | 시험 |
| VM을 옮기기 직전에 다시 계획해 달라진 VM만 실패로 둔다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::replan` `crates/orbivisor-types/src/network_migration.rs::plan_changed` | `crates/orbivisor-api/tests/network_migrate.rs::a_changed_plan_fails_only_that_vm_and_put_cannot_relink` `crates/orbivisor-types/src/network_migration.rs::plan_changes_are_reported` | 시험 |
| 꺼진 VM은 스펙만 바꾼다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::offline` `crates/orbivisor-types/src/network_migration.rs::move_nic` | `crates/orbivisor-types/src/network_migration.rs::move_and_restore_round_trip_the_nic` `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` | 시험 |
| 라이브로 옮기는 VM은 tap만 다른 브리지로 옮긴다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::live` `crates/orbivisor-api/src/tasks/hotplug.rs::apply` `crates/orbivisor-driver/src/qemu.rs::relink_nic` `crates/orbivisor-driver/src/net.rs::relink_commands` | `crates/orbivisor-driver/src/qemu.rs::relinking_a_nic_moves_its_tap_and_toggles_the_link` `crates/orbivisor-driver/src/net.rs::relinking_moves_the_tap_without_recreating_it` `crates/orbivisor-types/src/hotplug.rs::relinking_a_nic_between_simple_and_sdn_is_a_step` `crates/orbivisor-api/tests/network_migrate.rs::a_failed_live_move_keeps_the_vm_on_its_network` `crates/orbivisor-api/tests/network_migrate.rs::a_stale_hotplug_task_does_not_leave_the_spec_moved` | 시험 (실기 미확인) |
| 껐다 켜서 옮기다 켜지지 않으면 원본에서 다시 켠다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::restart` `crates/orbivisor-api/src/tasks/network_migrate.rs::back_and_start` | `crates/orbivisor-api/tests/network_migrate.rs::restart_moves_stop_and_start_the_vm` `crates/orbivisor-api/tests/network_migrate.rs::a_restart_that_times_out_goes_back` | 시험 |
| 멈추면 옮기던 VM까지만 마치고 멈춘다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::pause_migration` `crates/orbivisor-api/src/tasks/network_migrate.rs::start` | — | 코드 |
| 노드가 다시 시작돼도 옮기기를 이어 간다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks/network_migrate.rs::try_move` | `crates/orbivisor-api/tests/network_migrate.rs::an_interrupted_migration_task_resumes` | 시험 |
| 다리 노드를 잃으면 다른 노드로 이어 간다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::drop_bridge_node` `crates/orbivisor-api/src/tasks/network_migrate.rs::forget_bridge` `crates/orbivisor-api/src/network_migrations.rs::set_bridge_node` | `crates/orbivisor-api/tests/network_migrate.rs::a_removed_bridge_node_pauses_the_migration` `crates/orbivisor-api/tests/network_migrate.rs::an_offline_bridge_node_can_be_replaced` | 시험 |
| 되돌리면 VM이 원본과 옛 설정으로 돌아간다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::rollback` `crates/orbivisor-api/src/tasks/network_migrate.rs::try_back` `crates/orbivisor-types/src/network_migration.rs::restore_nic` `crates/orbivisor-api/src/network_migrations.rs::rollback_network_migration` | `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` `crates/orbivisor-types/src/network_migration.rs::move_and_restore_round_trip_the_nic` | 시험 |
| 끝내면 다리를 걷고 라우터를 붙인다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::finish` `crates/orbivisor-api/src/tasks/network_migrate.rs::take_bridge` `crates/orbivisor-api/src/routing.rs::attach_interface` | `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` | 시험 |
| CLI의 걸음 명령은 준 이름을 그대로 보낸다 | `crates/orbivisorctl/src/migration.rs::migration` | `crates/orbivisord/tests/sdn.rs::migration_section` | 시험 |

## 확인 메모

- **계보**
  - 계획 67이 옮기기 전체(계획·다리·Task·API·CLI·웹)를 넣었다. 코드 주석이 가리키는 계획: 54(라이브 옮기기가 기대는 핫플러그). 2026-12-26에
    `network-migration`에서 나눴다.
  - `(실기 미확인)`은 `docs/guide/network.md#한계`를 따랐다. 라이브 옮기기는 실제 OVN을 쓴 한 노드 시험과 컨테이너 셋 시험이 보았고, 게스트 OS의 응답(게스트가
    DHCP를 다시 묻는지)은 보지 않았다고 적혀 있다.
  - 설계 안에서 스테이지 보고가 앞 절을 바꾼 것은 차이로 세지 않았다: OVN 포트 기다리기 10초(§9.4)는 30초로. 코드는 보고를 따른다.
- **문서와 코드의 차이**
  - 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §9.6은 원본 네트워크가 지워졌으면 되돌리기를 400으로 막는다고 한다. 코드는 202로 받고 Task가 실패한다(`crates/orbivisor-api/src/tasks/network_migrate.rs::rollback`).
  - `parallel`을 OpenAPI 설명과 CLI 도움말과 웹은 한 번에 옮기는 VM 수라고 한다. 코드는 NIC 수로 센다(`crates/orbivisor-api/src/tasks/network_migrate.rs::start`).
  - 안내서 `docs/guide/network.md#단순-네트워크를-sdn으로-옮기기`는 `network-migrate` Task의 오류가 VM id 없이 수만 적는다고 한다. 끝내기의 오류는 옮기는 중인 NIC의 VM id를 담는다(`crates/orbivisor-api/src/tasks/network_migrate.rs::finish`).
- **시험이 없는 시나리오**(이 스펙을 쓰며 읽은 시험에서 찾지 못한 것)
  - 시작: 다리가 준비되지 않는 경우, 실패한 NIC를 다시 옮기는 경우.
  - 다시 계획: 그사이 지운 VM, 원본에 없는 NIC. 꺼진 VM: 그사이 켜진 경우. 껐다 켜기: 대상에서 켜지 못하는 경우(시험은 시간이 다 된 갈래를 본다).
  - 걸음: Task를 돌리던 노드가 꺼진 경우. 다리 노드: 다리 없는 옮기기의 400.
  - 멈추기: 도는 중에 멈추고 이어 가기. `crates/orbivisor-api/tests/network_migrate.rs::steps_do_not_overlap`이 돌지 않는 옮기기의 409만 보아 근거를 코드로 두었다.
  - 되돌리기: 옮기기에 없는 VM, 껐다 켜야 돌아가는 VM, 일부를 되돌려 닫히는 경우. 끝내기: 다리 노드가 꺼진 경우, 옮기는 중인 NIC, 다 옮기기 전.
  - CLI: `network migration`의 시작·이어 하기·멈추기.
- **다루지 않는 것**
  - 옮기기의 계획(방식·주소·막는 까닭·경고)과 만들기·미리 보기·목록·보기·지우기, 겹침의 409 `migration_overlap`, 다리를 놓을 노드 고르기와 다리가 잇는 것, 409
    `network_migrating`과 `nic_network_live`, CLI `network migrate`, 웹 화면 — `network-migration`. 걸음은 그 계획이 적은 `status.vms`의 `mode`와 `ips`를 따르고, 걸음이 정한 `status.phase`와
    `status.bridge`로 겹침과 잡은 주소와 다리가 풀리는 것도 그쪽에 있다.
  - 걸음의 권한(`network.config`·`network.assign`·`vm.config`), 기능 `sdn-services`의 게이트(409 `cluster_upgrading`·`sdn_not_ready`), 걸음의 감사 설명 — `network-migration`.
  - 핫플러그 Task의 나머지 단계 — `vm-hotplug`. 보안 그룹 규칙의 집행 — `security-group-enforcement`. 라우터 자체 — `sdn-routers`. 노드 제거의 나머지 — `cluster-membership`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음)
  - 대장에 있는 것: `Q-5`(껐다 켜기가 한도를 보지 않는다), `Q-857`(껐다 켜기가 호스트 신뢰를 보지 않는다), `Q-923`(볼 수 없는 VM·라우터의 이름이 404 글에 담긴다), `Q-188`(스스로 떠난
    다리 노드의 옮기기가 `paused`가 되지 않는다).
  - 결함 의심(높음): 껐다 켜서 옮기다 스펙을 쓰지 못하면 VM이 꺼진 채 남는다. 지금 동작 — VM을 끈 뒤 주소를 고르지 못하거나 쓰기가 실패하거나 끄기가 15분을 넘기면 NIC만 `failed`로 두고 전원은
    `stopped`로 남긴다. 이어 해도 꺼진 VM은 방식이 `offline`으로 바뀌어 다시 실패하므로 사용자가 직접 켜야 한다. 의심하는 까닭 — 대상에서 켜지 못한 때는 원본에서 다시 켜고, 주석은 VM이 꺼진
    채 남지 않게 한다고 적었다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::restart`, `crates/orbivisor-api/src/tasks/network_migrate.rs::write_leg`, `crates/orbivisor-api/src/tasks/network_migrate.rs::settle_spec`.
  - 결함 의심(높음): 옮기지 못한 VM을 지우면 옮기기가 `failed`에서 벗어나지 못한다. 지금 동작 — 이어 하면 그 NIC를 막힌 것으로 바꾸지만 상태는 `failed`로 두어 단계가 계속 `failed`이고 오류는
    `0 NIC(s) failed to move`다. 그 VM만 되돌리려 하면 VM을 찾지 못해 400이다. 상태가 `moving`인 채 VM을 지웠으면 끝내기도 실패한다. 의심하는 까닭 — 지운 VM은 건너뛴다고 적혀 있다. 모두 되돌리기로는
    벗어난다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::try_move`, `crates/orbivisor-api/src/tasks/network_migrate.rs::settled`.
  - 결함 의심(낮음): 거절된 시작이 다리 노드를 바꿔 둔다. 지금 동작 — `bridge_node`를 스펙에 쓴 뒤에 409 `migration_in_progress`·`migration_finished`를 본다. 의심하는 까닭 — 거절된 요청은
    아무것도 바꾸지 않아야 한다. 앵커 — `crates/orbivisor-api/src/network_migrations.rs::start_or_resume`, `crates/orbivisor-api/src/network_migrations.rs::set_bridge_node`.
  - 결함 의심(중간): 멈춘 옮기기가 노드가 다시 시작된 뒤 계속 옮긴다. 지금 동작 — 멈추기를 받은 Task가 옮기던 NIC를 마치기 전에 노드가 다시 시작되면, 이어서 도는 Task가 단계를 조건 없이 `running`으로
    되돌려 쓴다. 의심하는 까닭 — 멈추면 이어 하기를 부를 때까지 멈춘다고 적혀 있다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::start`.
  - 결함 의심(중간): `parallel`이 2 이상이면 한 VM의 NIC 둘을 함께 껐다 켤 수 있다. 지금 동작 — NIC마다 따로 전원을 써서, 한 NIC를 옮겨 켜는 VM을 다른 NIC의 걸음이 다시 끄면 앞의 걸음은 켜기 실패로
    본다. 의심하는 까닭 — 문서는 한 번에 옮기는 VM 수라고 해 한 VM을 둘이 다루는 일을 생각하지 않는다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::start`, `crates/orbivisor-api/src/tasks/network_migrate.rs::restart`.
  - 결함 의심(중간): 라이브로 옮기는 동안 노드의 보안 그룹 규칙이 tap보다 먼저 빠질 수 있다. 지금 동작 — Task가 NIC의 네트워크를 SDN으로 먼저 쓰고, 노드 방화벽은 스펙의 네트워크가 SDN인 NIC를 규칙
    대상에서 뺀다. 그때 tap은 핫플러그가 옮길 때까지 원본 브리지에 있다. 의심하는 까닭 — 되돌릴 때는 tap을 옮기기 전에 규칙을 먼저 넣고, 이 틈을 의도라고 적은 문서를 찾지 못했다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::live`,
    `crates/orbivisord/src/firewall.rs::firewall_nics`.
  - 결함 의심(중간, 대장 `Q-1409`): 네트워크 옮기기가 옮기지 않는 NIC의 주소 전환까지 지운다. 지금 동작 — 켜진 VM을 라이브로 옮길 때 대상 쪽 스펙을 쓰며 그 VM의 모든 NIC에서 `ip_transition`을 비워, 게스트가 아직
    쓰는 다른 NIC의 옛 주소가 허용 주소와 겹침 키에서 빠진다. 껐다 켜서 옮기는 VM은 전환이 어차피 끝나 해당하지 않는다. 의심하는 까닭 — 전환을 비우는 것은 새 VM을 위한 것이라고 주석이 적고, 옮기는 NIC에만
    까닭이 맞는다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::write_leg`, `crates/orbivisor-api/src/ipam.rs::assign_new`.
  - 결함 의심(중간, 대장 `Q-1410`): 옮기기를 되돌리면 대상에서 생긴 주소 전환이 남는다. 지금 동작 — 되돌릴 때 주소만 비우고 전환 칸을 두어, 라이브로 되돌린 NIC의 옛 대상 주소가 원본 네트워크의 주소로 잡힌다.
    다시 켜거나 시한이 지나 리더가 칸을 지우면 풀린다. 의심하는 까닭 — 대상으로 옮길 때는 전환을 지우고 안내서도 네트워크 옮기기는 전환을 지운다고 한다. 앵커 —
    `crates/orbivisor-types/src/network_migration.rs::restore_nic`, `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`.
  - 의문(낮음): 일부만 되돌렸는데 다른 NIC가 옮기기에 실패한 채 남아 있으면 오류가 `0 NIC(s) failed to roll back`이고 Task도 실패한다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::rollback`.
  - 의문(중간): 끝내기가 라우터에 붙일 수 있는지 보기 전에 다리를 걷는다. 붙이지 못하면 `failed`이고 다리는 이미 없어, 옮긴 VM과 남은 VM이 끊긴다. 다시 끝낼 수는 있다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::finish`.
  - 의문(낮음): 멈추기는 VM이 아니라 NIC 사이에서 멈춘다. NIC가 둘인 VM은 하나만 옮긴 채 멈출 수 있다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::start`.
  - 의문(낮음): 되돌리던 노드가 돌아오지 않아 단계가 `rolling-back`에 머물면 웹에는 누를 단추가 없다. API와 CLI는 걸음을 받는다. 앵커 — `web/src/migration/MigrationWizard.tsx::ProgressStep`.
  - 의문(낮음): Task는 시작할 때만 자기가 옮기기의 주인인지 본다. 노드가 잠깐 오프라인으로 보여 다른 노드가 새 걸음을 하면 돌아온 Task가 남은 NIC를 계속 다룰 수 있다. 앵커 — `crates/orbivisor-api/src/tasks/network_migrate.rs::perform`.
