# security-group-enforcement

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 26, 66, 89, 107 · 안내서 `docs/guide/network.md#vm-방화벽-보안-그룹`, `docs/guide/network.md#sdn-nic의-보안-그룹`

## Purpose

VM NIC에 건 보안 그룹의 규칙을 실제로 거르는 부분이다. 단순 네트워크의 NIC는 노드의 nftables가, SDN 네트워크의 NIC는 OVN ACL이 같은 뜻으로 거른다. 운영자는 그룹만 고치고,
노드와 리더가 바뀐 규칙을 스스로 넣는다. 그룹을 건 단순 NIC가 있는 VM은 켜기 전에 규칙을 넣지 못하면 켜지 않고, 이미 넣은 규칙을 바꾸다 실패하면 앞 규칙으로 계속 거른다.

## Requirements

### Requirement: 단순 NIC의 그룹은 방화벽이 되는 노드에서만 돈다

스케줄러와 API는 그룹을 건 단순 네트워크 NIC가 있는 VM을 `status.firewall`이 참인 노드에만 두고, 참이 아닌 노드를 정한 VM은 409 `firewall_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 노드를 정한 VM

- **GIVEN** `status.firewall`이 거짓인 노드
- **WHEN** 그 노드를 정한 VM을 그룹과 함께 만들거나 그 VM에 그룹을 건다
- **THEN** 409 `firewall_unsupported`다

#### Scenario: SDN NIC만 그룹을 쓴다

- **WHEN** 그룹을 건 NIC가 모두 SDN NIC이고 주소(`ips`)가 있는 단순 NIC도 없다
- **THEN** 노드의 `status.firewall`을 보지 않는다

#### Scenario: 노드의 능력

- **WHEN** Linux 노드가 시작하며 자기 클러스터의 nftables 테이블을 만들어 보고 실패한다
- **THEN** `status.firewall`은 거짓이고 다시 시작할 때까지 다시 시험하지 않는다

#### Scenario: 방화벽을 두지 않는 노드

- **WHEN** 노드의 운영체제가 Linux가 아니다
- **THEN** 시험하지 않고 `status.firewall`은 거짓이다
- **AND** 위트니스 노드는 규칙을 넣지 않는다

### Requirement: 처음 맞는 규칙을 따르고 기본은 들어오기 막기다

노드와 OVN은 그룹을 건 NIC의 새 연결을 NIC의 그룹 순서, 그룹 안 규칙 순서로 보아 처음 맞는 규칙으로 판정하고, 맞는 규칙이 없으면 들어오기는 막고 나가기는 보내야 한다(SHALL).

#### Scenario: 규칙 없는 그룹

- **WHEN** 규칙 없는 그룹 하나만 건다
- **THEN** 새로 들어오는 연결은 막히고 나가는 연결은 지나간다

#### Scenario: 두 VM 사이

- **WHEN** 보내는 VM의 `out accept`에 맞는다
- **THEN** 받는 VM의 들어오기 규칙을 따로 본다

#### Scenario: 그룹 없는 NIC

- **WHEN** NIC에 그룹이 없다
- **THEN** 보안 그룹으로 거르지 않는다

### Requirement: 없는 그룹이 걸린 NIC는 나가기도 막는다

노드와 OVN은 NIC가 건 그룹 가운데 클러스터에 없는 이름이 있으면 찾은 그룹의 규칙 끝에 나가기 막기를 더해야 한다(SHALL).

#### Scenario: 하나만 없다

- **WHEN** NIC가 `["ssh", "gone"]`을 걸었고 `gone`이 없다
- **THEN** `ssh`의 규칙 다음에 모든 나가기를 막는 규칙이 놓인다

### Requirement: 기록만 그룹은 막지 않고 기록한다

노드와 OVN은 `mode: audit`인 그룹의 `drop` 규칙에 맞은 연결을 `would_deny`로 판정해 통과시키고, 들어오기 기본 막기는 NIC의 그룹이 모두 있고 모두 `audit`일 때만 통과시켜야 한다(SHALL).

#### Scenario: 모두 기록만

- **WHEN** NIC의 그룹이 모두 `audit`이다
- **THEN** 맞는 규칙이 없는 들어오기도 통과한다

#### Scenario: 집행 그룹이 섞였다

- **WHEN** `audit` 그룹과 집행 그룹을 함께 건다
- **THEN** `audit` 그룹의 `drop`만 통과하고 기본 막기는 막는다

### Requirement: 원격 그룹의 구성원은 SDN NIC의 주소다

노드와 OVN은 원격 그룹 규칙을 그 그룹을 건 SDN NIC의 `ips`로만 맞추고, 단순 NIC와 주소 없는 SDN NIC는 구성원에서 빼야 한다(SHALL).

#### Scenario: 구성원이 바뀐다

- **WHEN** 다른 SDN NIC가 `app`을 건다
- **THEN** OVN에서는 `Address_Set`만 바뀌고 `app`을 가리키는 ACL은 그대로다

#### Scenario: 단순 NIC

- **WHEN** 단순 NIC가 `app`을 건다
- **THEN** 그 주소는 집합에 들지 않는다

### Requirement: 단순 NIC에는 늘 허용하고 늘 막는 것이 있다

노드는 그룹을 건 단순 NIC에서 맺은 연결의 패킷, ARP, 들어오는 IPv6 이웃 찾기와 DHCP 응답을 규칙보다 먼저 허용하고, 보낸 MAC이 NIC의 MAC이 아닌 패킷과 `invalid` 상태의 패킷을 막아야 한다(SHALL).

#### Scenario: 허용 목록 끝의 모두 막기

- **WHEN** 나가기 규칙이 `out accept 192.168.88.2/32` 다음 `out drop`이다
- **THEN** ARP는 통해 허용한 주소로 나간다

#### Scenario: 다른 MAC

- **WHEN** 게스트가 NIC의 MAC이 아닌 MAC으로 보낸다
- **THEN** 막힌다

### Requirement: 허용을 빼면 맺은 연결은 SDN NIC에서만 끊긴다

노드는 그룹이나 규칙이 바뀌어 허용이 없어져도 단순 NIC에서 이미 맺은 연결을 끊지 않고, OVN은 SDN NIC에서 이미 맺은 연결도 끊어야 한다(SHALL).

#### Scenario: 연결을 맺은 뒤 그룹을 뗀다

- **GIVEN** tcp 22를 허용하는 `sg-ssh`를 건 두 VM(하나는 단순 NIC, 하나는 SDN NIC)에 tcp 22 연결이 맺어져 있다
- **WHEN** 두 NIC의 그룹을 `sg-icmp`로 바꾼다
- **THEN** SDN NIC의 연결은 끊기고 단순 NIC의 연결은 이어진다
- **AND** 새 tcp 22 연결은 두 쪽 모두 막힌다

### Requirement: 노드는 모든 VM의 규칙을 테이블 하나로 넣는다

노드는 VM이 어느 노드에 있든 클러스터의 그룹 건 단순 NIC를 모두 nftables 테이블 `bridge opl_<클러스터 태그>` 하나로 만들어 한 번에 바꾸고, 도는 QEMU에 아직 붙은 NIC의 규칙은 스펙에서 빠졌어도 남겨야 한다(SHALL).

#### Scenario: 게스트가 아직 내려 주지 않은 NIC

- **GIVEN** 그룹 `ssh`를 건 NIC를 스펙에서 뺐지만 `status.hardware`에 남아 있다
- **WHEN** 규칙을 만든다
- **THEN** 그 NIC는 `ssh`의 규칙으로 계속 걸러진다

#### Scenario: 거를 NIC가 없다

- **WHEN** 넣을 NIC가 하나도 없다
- **THEN** 테이블을 지운다

### Requirement: 바뀌면 곧바로, 그리고 60초마다 다시 넣는다

노드는 VM·보안 그룹·네트워크·폴더·흐름 관측이 바뀌면 0.5초 모아 규칙을 넣고, 바뀌지 않아도 60초마다 다시 넣으며, 넣기에 실패하면 앞서 넣은 규칙을 두고 다음 차례에 다시 넣어야 한다(SHALL).

#### Scenario: 그룹의 규칙을 바꾼다

- **WHEN** `web`의 포트를 80에서 443으로 바꾼다
- **THEN** 60초를 기다리지 않고 443의 규칙이 들어간다

#### Scenario: 상관없는 변경

- **WHEN** 바뀐 뒤의 규칙 글이 앞과 같다
- **THEN** 60초 차례 전에는 다시 넣지 않는다

#### Scenario: 넣기 실패

- **WHEN** `nft`가 규칙 글을 거절한다
- **THEN** 앞 규칙이 그대로 남고 노드 로그에 경고가 남는다

#### Scenario: 밖에서 지워진 테이블

- **GIVEN** 노드의 규칙 테이블이 orbivisord 밖에서 지워졌다
- **WHEN** 60초 차례가 온다
- **THEN** 규칙 글이 앞과 같아도 다시 넣어 테이블이 되살아난다

### Requirement: 규칙을 넣지 못하면 VM을 켜지 않는다

노드는 그룹을 건 단순 NIC가 있는 VM을 켜기 직전에 규칙을 넣고, 넣지 못하면 켜지 않은 채 다시 시도하다 포기하며, 방화벽이 없는 노드이면 바로 포기해야 한다(SHALL).

#### Scenario: 계속 실패한다

- **WHEN** 정해진 횟수만큼 넣기에 실패한다
- **THEN** `status.phase`는 `failed`, `status.last_error`는 `failed to start: firewall: `로 시작하고 켜기 Task의 실패 코드는 `vm_firewall_failed`다

#### Scenario: 방화벽이 없는 노드

- **WHEN** 그런 노드에서 켠다
- **THEN** 다시 시도하지 않고 `status.last_error`는 `failed to start: firewall: this node has no firewall (nftables)`, 실패 코드는 `vm_no_firewall`이다

### Requirement: 이어받거나 받거나 붙이기 전에도 규칙을 넣는다

노드는 도는 VM에 다시 붙거나 멈춘 채 남은 VM(보내다 멈춘 마이그레이션 원본은 빼고)을 이어서 실행하거나 마이그레이션을 받거나 그룹을 건 단순 NIC를 켜진 VM에 붙이기 전에 규칙을 넣고, 넣지 못하면 그 일을 하지 않아야 한다(SHALL).

#### Scenario: 멈춘 채 남은 VM

- **GIVEN** 규칙을 넣을 수 없다
- **WHEN** 노드가 멈춘 채 남은 VM을 이어서 실행하려 한다
- **THEN** VM은 멈춘 채이고 `status.last_error`는 `VM is unresponsive: firewall: `로 시작한다
- **AND** 넣을 수 있게 되면 이어서 실행한다

#### Scenario: 마이그레이션을 받는다

- **WHEN** 받는 노드가 규칙을 넣지 못한다
- **THEN** 받는 QEMU를 띄우지 않고 받기가 실패한다

#### Scenario: 확정되지 않은 마이그레이션의 원본

- **GIVEN** 보내다 멈춘 원본 VM이 아직 이 노드에 배정되어 있고 그 규칙은 이 노드의 테이블에 있다
- **WHEN** 노드가 그 원본을 이어서 실행한다
- **THEN** 규칙 넣기를 기다리지 않고 이미 있는 규칙으로 거른다

### Requirement: 데몬을 멈춰도 규칙은 남는다

노드는 orbivisord가 멈추면 규칙을 그대로 두고, 클러스터에서 빠질 때만 자기 테이블을 지워야 한다(SHALL).

#### Scenario: 다시 시작

- **WHEN** orbivisord를 멈춘다
- **THEN** 테이블이 남아 도는 VM을 계속 거른다

#### Scenario: 빠지기

- **WHEN** 노드가 클러스터에서 빠진다
- **THEN** 테이블을 지운다

### Requirement: SDN NIC는 그룹 목록마다 Port_Group 하나로 거른다

리더는 그룹을 건 SDN NIC를 순서까지 같은 그룹 목록과 같은 흐름 기록 설정마다 OVN `Port_Group` 하나에 넣고, 펼친 규칙을 앞선 규칙일수록 우선순위가 높은 ACL로, 기본 판정을 그보다 낮은 우선순위의 ACL로 써야 한다(SHALL).

#### Scenario: 목록의 순서

- **GIVEN** 흐름을 기록하는 NIC가 없다
- **WHEN** 두 NIC가 `[web, ssh]`를, 한 NIC가 `[ssh, web]`을 건다
- **THEN** 앞의 둘은 한 Port_Group에, 셋째는 다른 Port_Group에 든다

#### Scenario: 남의 ACL

- **WHEN** 관리자가 우리 Port_Group에 표시 없는 ACL을 넣었다
- **THEN** 다시 맞출 때 그 ACL을 지우지 않는다

#### Scenario: 우선순위

- **WHEN** 흐름을 기록하지 않는 NIC의 목록이 규칙 둘로 펼쳐진다
- **THEN** 규칙은 우선순위 32000과 31999, 기본 판정은 1000의 ACL이다

#### Scenario: 흐름을 기록하는 NIC

- **WHEN** 같은 목록 `[web]`을 건 두 NIC 가운데 하나만 흐름 관측이 덮는다
- **THEN** 두 NIC는 서로 다른 Port_Group에 들고, 기록하는 쪽의 규칙은 우선순위가 32000부터 둘씩 내려간다

#### Scenario: 쓰지 않게 된 목록

- **WHEN** 한 목록을 건 마지막 NIC가 그 목록을 뗀다
- **THEN** 그 Port_Group은 포트가 빈 뒤에 지워진다
- **AND** orbivisord가 넣지 않은 포트가 남아 있으면 지우지 않는다

### Requirement: Port_Group을 쓰지 못하면 포트도 바꾸지 않는다

리더는 Port_Group을 포트보다 먼저 쓰고, 그 Port_Group이 없으면 포트를 새로 만들지 않거나 앞의 Port_Group에 둔 채 다음 차례에 다시 해야 한다(SHALL).

#### Scenario: 새 VM

- **WHEN** 새 목록의 Port_Group 쓰기가 실패한다
- **THEN** 그 네트워크의 쓰기도 실패해 포트가 생기지 않고 다른 네트워크는 쓰인다

#### Scenario: 켜진 VM의 목록 바꾸기

- **WHEN** `[ssh]`에서 `[web]`으로 바꾸는데 새 Port_Group 쓰기가 실패한다
- **THEN** 포트는 `[ssh]`의 Port_Group에 남아 그 ACL로 걸러진다

### Requirement: SDN NIC에는 DHCP 응답과 IP가 아닌 프레임이 규칙과 상관없이 들어온다

리더는 그룹을 건 SDN NIC로 들어오는 DHCP 응답을 모든 그룹 규칙보다 높은 우선순위의 ACL로 허용하고, 기본 들어오기 막기를 IP 패킷에만 걸어야 한다(SHALL).

#### Scenario: DHCP 응답

- **WHEN** 규칙 없는 그룹만 건 SDN NIC가 DHCP로 주소를 묻는다
- **THEN** 응답은 우선순위 32767의 허용 ACL로 들어온다

#### Scenario: ARP

- **WHEN** 규칙 없는 그룹만 건 SDN NIC에 ARP가 들어온다
- **THEN** 기본 막기에 걸리지 않는다

### Requirement: SDN 규칙을 쓰지 못하면 앞 규칙으로 계속 거른다

리더는 이미 있는 Port_Group의 규칙 쓰기가 실패하면 앞의 ACL과 포트를 그대로 두고, 오류를 SDN 상태의 동기화 오류로 남기고 다음 차례에 다시 써야 한다(SHALL).

#### Scenario: 규칙을 좁히다 실패한다

- **GIVEN** SDN NIC가 `web`을 걸고 켜져 있다
- **WHEN** `web`의 허용 규칙을 지웠는데 그 Port_Group의 쓰기가 실패한다
- **THEN** 다음 쓰기가 될 때까지 앞 규칙으로 걸러진다
- **AND** `orbivisorctl sdn status`에 동기화 오류가 보인다
- **AND** 다른 Port_Group과 네트워크의 쓰기는 이어진다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 단순 NIC의 그룹은 방화벽이 되는 노드에서만 돈다 | `crates/orbivisor-api/src/vms.rs::check_firewall` `crates/orbivisor-types/src/vm.rs::has_simple_firewall` `crates/orbivisord/src/host.rs::detect_firewall` `crates/orbivisord/src/host.rs::probe_firewall` | `crates/orbivisor-api/tests/security_groups.rs::pinned_vms_with_groups_need_a_node_with_a_firewall` `crates/orbivisor-types/src/vm.rs::has_simple_firewall_when_a_simple_nic_has_groups` `crates/orbivisor-api/src/scheduler.rs::vms_with_security_groups_go_only_to_nodes_with_a_firewall` `crates/orbivisord/src/host.rs::the_firewall_is_on_only_when_a_probe_applies` `crates/orbivisord/src/firewall.rs::runs_only_on_a_non_witness_node_with_a_firewall` | 시험 |
| 처음 맞는 규칙을 따르고 기본은 들어오기 막기다 | `crates/orbivisor-types/src/security_group.rs::nic_policy` `crates/orbivisor-types/src/security_group.rs::NicPolicy` `crates/orbivisor-driver/src/firewall.rs::ruleset_with` `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` | `crates/orbivisor-types/src/security_group.rs::nic_policy_expands_groups_in_nic_order` `crates/orbivisor-types/src/security_group.rs::admits_in_follows_the_first_matching_in_rule` `crates/orbivisor-driver/tests/firewall.rs::security_group_rules_filter_bridged_traffic` | 시험 |
| 없는 그룹이 걸린 NIC는 나가기도 막는다 | `crates/orbivisor-types/src/security_group.rs::nic_policy` | `crates/orbivisord/src/firewall.rs::firewall_nics_expand_the_groups_of_each_nic` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::each_distinct_group_list_is_one_port_group_with_a_priority_band` | 시험 |
| 기록만 그룹은 막지 않고 기록한다 | `crates/orbivisor-types/src/security_group.rs::nic_policy` `crates/orbivisor-types/src/security_group.rs::would_deny` `crates/orbivisor-driver/src/firewall.rs::ruleset_with` `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` | `crates/orbivisor-types/src/security_group.rs::audit_groups_expand_to_would_deny` `crates/orbivisord/src/firewall.rs::audit_and_remote_groups_reach_the_firewall_nics` `crates/orbivisor-driver/tests/firewall.rs::remote_group_sets_admit_members_and_audit_groups_do_not_block` | 시험 |
| 원격 그룹의 구성원은 SDN NIC의 주소다 | `crates/orbivisor-types/src/security_group.rs::group_members` `crates/orbivisord/src/firewall.rs::remote_sets` `crates/orbivisor-api/src/ovn_sync/acl.rs::address_sets` | `crates/orbivisor-types/src/security_group.rs::group_members_take_sdn_nic_addresses_only` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::remote_groups_become_address_sets` | 시험 |
| 단순 NIC에는 늘 허용하고 늘 막는 것이 있다 | `crates/orbivisor-driver/src/firewall.rs::ruleset_with` | `crates/orbivisor-driver/tests/firewall.rs::security_group_rules_filter_bridged_traffic` `crates/orbivisor-driver/src/firewall.rs::one_nic_without_rules_drops_everything_in` | 시험 |
| 허용을 빼면 맺은 연결은 SDN NIC에서만 끊긴다 | `crates/orbivisor-driver/src/firewall.rs::ruleset_with` `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` | `crates/orbivisord/tests/sdn.rs::security_section` | 시험 |
| 노드는 모든 VM의 규칙을 테이블 하나로 넣는다 | `crates/orbivisord/src/firewall.rs::firewall_nics` `crates/orbivisor-driver/src/firewall.rs::ruleset_with` | `crates/orbivisord/src/firewall.rs::firewall_nics_expand_the_groups_of_each_nic` `crates/orbivisord/src/firewall.rs::nics_still_in_the_running_qemu_keep_their_rules` `crates/orbivisor-driver/src/firewall.rs::no_nics_only_deletes_the_table` | 시험 |
| 바뀌면 곧바로, 그리고 60초마다 다시 넣는다 | `crates/orbivisord/src/firewall.rs::run_firewall` `crates/orbivisord/src/firewall.rs::firewall_changed` `crates/orbivisord/src/firewall.rs::FIREWALL_REFRESH` `crates/orbivisord/src/firewall.rs::DEBOUNCE` | `crates/orbivisord/src/firewall.rs::reapplies_on_vm_and_group_changes` `crates/orbivisord/src/firewall.rs::skips_the_same_ruleset_unless_forced` `crates/orbivisor-driver/tests/firewall.rs::bad_ruleset_fails_and_keeps_the_old_rules` | 시험 |
| 규칙을 넣지 못하면 VM을 켜지 않는다 | `crates/orbivisor-reconciler/src/worker.rs::simple_firewall` `crates/orbivisor-reconciler/src/worker.rs::NO_FIREWALL` `crates/orbivisor-reconciler/src/worker.rs::FIREWALL_FAILED` `crates/orbivisor-types/src/task_failure.rs::VM_FIREWALL_FAILED` | `crates/orbivisor-reconciler/tests/firewall.rs::a_failing_firewall_keeps_the_vm_off` `crates/orbivisor-reconciler/tests/firewall.rs::a_node_without_a_firewall_does_not_start_the_vm` `crates/orbivisor-api/src/tasks.rs::start_failures_by_their_head` | 시험 |
| 이어받거나 받거나 붙이기 전에도 규칙을 넣는다 | `crates/orbivisor-reconciler/src/worker.rs::sync_firewall` `crates/orbivisor-reconciler/src/worker.rs::reconcile` `crates/orbivisor-api/src/incoming.rs::sync_firewall` `crates/orbivisor-api/src/tasks/hotplug.rs::apply` | `crates/orbivisor-reconciler/tests/firewall.rs::reattaching_applies_the_firewall_rules_first` `crates/orbivisor-reconciler/tests/firewall.rs::resuming_a_vm_left_paused_applies_the_firewall_rules_first` `crates/orbivisor-api/tests/incoming.rs::a_vm_with_security_groups_needs_the_firewall` | 시험 |
| 데몬을 멈춰도 규칙은 남는다 | `crates/orbivisord/src/firewall.rs::FirewallAgent` | `crates/orbivisord/src/firewall.rs::leaving_removes_the_table` | 시험 |
| SDN NIC는 그룹 목록마다 Port_Group 하나로 거른다 | `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group_name` `crates/orbivisor-api/src/ovn_sync/acl.rs::plan_port_group` `crates/orbivisor-api/src/ovn_sync/acl.rs::delete_port_group` | `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::each_distinct_group_list_is_one_port_group_with_a_priority_band` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::port_groups_reach_the_nb_before_their_ports_and_follow_changes` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::observed_nics_get_their_own_logged_port_group` | 시험 |
| Port_Group을 쓰지 못하면 포트도 바꾸지 않는다 | `crates/orbivisor-api/src/ovn_sync/acl.rs::membership_ops` `crates/orbivisor-api/src/ovn_sync/acl.rs::delete_port_group` `crates/orbivisor-api/src/ovn_sync/nb.rs::plan` | `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::a_failing_port_group_keeps_its_ports_out_or_on_the_old_rules` | 시험 |
| SDN NIC에는 DHCP 응답과 IP가 아닌 프레임이 규칙과 상관없이 들어온다 | `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` | `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::each_distinct_group_list_is_one_port_group_with_a_priority_band` | 시험 |
| SDN 규칙을 쓰지 못하면 앞 규칙으로 계속 거른다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb` `crates/orbivisor-api/src/ovn_sync/acl.rs::plan_port_group` | — | 코드 |

## 확인 메모

- **계보**: 설계 2026-11-03(네트워크와 SDN) §3과 계획 26이 단순 NIC의 nftables 방화벽을, 설계 66 §11과 계획 66이 SDN NIC의 OVN ACL을, 계획 89가 원격 그룹·기록만 모드를 더했다.
  주소만 있는 단순 NIC도 방화벽 노드를 찾게 한 것은 계획 107의 것이다. 이 스펙은 `security-groups`에서 나눴다.
- **문서와 코드의 차이**: 대장에 올린 것은 없다(그룹의 권한과 폴더, 맞은 수의 권한에 관한 넷은 `security-groups`에 있다). SDN NIC의 IPv6 이웃 찾기를 양쪽으로
  허용한다는 문서의 말은 의문(아래 남은 의문)으로 올렸다.
- **시험이 없는 시나리오**(코드로만 확인한 것):
  - 단순 NIC의 그룹은 방화벽이 되는 노드에서만 돈다: 다시 시작할 때까지 다시 시험하지 않는 것과 Linux가 아닌 노드.
  - 바뀌면 곧바로, 그리고 60초마다 다시 넣는다: "밖에서 지워진 테이블". 이어받거나 받거나 붙이기 전에도 규칙을 넣는다: 켜진 VM에 붙이기, "확정되지 않은 마이그레이션의 원본".
  - SDN NIC에는 DHCP 응답과 IP가 아닌 프레임이 규칙과 상관없이 들어온다: ARP는 기본 막기의 조건이 `ip`인 것으로만 보았다. 같은 자리의 IPv6 이웃 찾기를 양쪽으로 허용하는 것은 설계 66 §11.4와 안내서에만
    있고 우리 ACL에는 없어 적지 않았다.
  - 허용을 빼면 맺은 연결은 SDN NIC에서만 끊긴다: 시험은 `orbivisord_sets_up_ovn`이 부르는 묶음이고 OVN을 둔 Linux에서만 돈다.
  - SDN 규칙을 쓰지 못하면 앞 규칙으로 계속 거른다: 모두.
- **다루지 않는 것**:
  - 그룹의 만들기·바꾸기·지우기와 권한, 규칙의 꼴과 차례, 한 NIC에 8개까지라는 한도, 원격 그룹과 기록만 모드를 받는 조건, 켜진 VM의 그룹을 Task 없이 바꾸는 것, 그룹을 쓰는 NIC 수와
    `status.unresolved_members`, 규칙마다 맞은 수, 저장 전 돌려 보기, 통신 확인, CLI·웹·선언형 문서 — `security-groups`. 계약 항목은 모두 그쪽이 갖고 이 스펙은 갖지 않는다(`owns = []`).
  - `security-groups`에 기대는 곳 — 규칙의 꼴·차례·8개 한도는 그쪽이 받을 때 확인한 것이다. 그쪽의 맞은 수는 이 스펙이 기록하는 NIC에 둔 ACL과 규칙에서 나온다.
  - 어느 NIC를 관측하나(기록만 그룹의 NIC가 저절로 관측되는 것 포함) — `flow-watches`, 흐름을 모아 노드에 두는 것 — `flow-collect`, 호스트 방화벽 — `security-baseline`
  - 주소·MAC 속이기를 막는 포트 보안과 그 노드 조건, 허용 주소, QoS — `vm-nics`, 주소 주기와 내장 DHCP — `ipam-dhcp`, 켜진 VM의 주소 바꾸기 — `live-nic-ip`
  - 켜진 VM의 NIC 붙이기·떼기 — `vm-hotplug`, 단순 네트워크와 SDN 사이 옮기기 — `network-migration`·`network-migration-steps`(옮기는 동안의 규칙 빈틈은 대장 `Q-1286`), OVN 설치와 중앙 — `sdn-setup`, NB 동기화의 차례와 상태 — `sdn-chassis`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 그룹을 건 SDN NIC를 켜진 VM에 붙일 때도 노드의 nftables를 요구한다. 지금 동작 — 핫플러그의 NIC 붙이기는 네트워크를 가리지 않고 그룹이 있으면 규칙 넣기를 거쳐, 방화벽이 없는
    노드에서는 실패한다. 의심하는 까닭 — 켜기·받기·다시 잇기는 단순 NIC만 보고 안내서는 SDN NIC에 `status.firewall`이 필요 없다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/hotplug.rs::apply`,
    `crates/orbivisor-types/src/vm.rs::has_simple_firewall`.
  - 주소가 있고 그룹이 없는 단순 NIC를 켜진 VM에 붙일 때 규칙을 먼저 넣지 않는 것은 `vm-nics`의 확인 메모가 결함 의심으로 다룬다.
  - 의문: Port_Group의 쓰기는 원격 그룹의 `Address_Set`이 있는지 기다리지 않는다. 집합 쓰기만 실패했을 때 OVN이 그 규칙을 어떻게 다루는지는 확인하지 못했다. 앵커 —
    `crates/orbivisor-api/src/ovn_sync/acl.rs::address_sets`.
  - 의문(확신 낮음, 대장 `Q-1411`): SDN NIC의 IPv6 이웃 찾기를 양쪽으로 늘 허용하는 것은 OVN의 판에 기댄다. 우리 ACL에는 그 줄이 없고 기본 막기의 조건은 `ip`다. 설계 66 §4·§11.4는 OVN이 우선순위 65532로 보낸다고 하고,
    `docs/architecture.md` 19절은 OVN 24.03.8에서 본 동작이라 다른 판에서는 다시 봐야 한다고 적었다. 단언하는 시험은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group`.
  - 누가 nftables 테이블을 지우면 다음 넣기(길어야 60초쯤)까지 그 노드의 단순 NIC는 걸러지지 않는다. 안내서가 밝힌 한계다.
