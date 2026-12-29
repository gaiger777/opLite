# sdn-two-node

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 66, 92, 142, 186 · 안내서 `docs/guide/network.md#게이트웨이-ha` · `docs/guide/network.md#자동-관리-계획-92`

## Purpose

터널이 하나뿐인 두 노드에서도 리더가 꺼진 게이트웨이를 OVN의 후보에서 빼고, 자동 관리자는 하나뿐인 중앙이 죽으면 다른 chassis에 중앙을 다시 세운다. 게이트웨이 판정은 세 노드 이상에도 적용되며 중앙 재구성 기준은 전체 노드 수가 아니라 중앙 수다.

## Requirements

### Requirement: 터널 상태를 지원하는 노드끼리 보고한다

노드는 chassis가 있으면 5초 간격으로 터널을 살피고 다른 노드가 모두 `sdn-failover`를 알릴 때만 `NodeSdn`의 터널 목록을 상태에 실어야 한다(SHALL).

#### Scenario: 옛 노드가 섞였다

- **WHEN** 다른 노드 하나가 기능을 알리지 않았거나 기능을 읽지 못했다
- **THEN** 상태를 쓸 때 `tunnels_up`과 `tunnels_down`을 비운다

### Requirement: 터널의 마지막 끊김을 잇는다

노드는 Geneve 상대의 주소를 BFD 상태별로 모으고 터널 행이 사라지거나 오프라인인 상대의 BFD 상태가 비면 앞서 보고한 끊김을 유지해야 한다(SHALL).

#### Scenario: 터널을 지웠다

- **WHEN** `10.0.0.2`가 `down`이었다가 OVS에서 행이 사라진다
- **THEN** `tunnels_down`에 남고 상대가 온라인이 되어도 행이 없으면 유지된다

#### Scenario: 다시 보인다

- **WHEN** 온라인 상대의 행이 BFD 상태 없이 나타나거나 `up`으로 바뀐다
- **THEN** 끊김 목록에서 빼고 `up`이면 `tunnels_up`에 넣는다

#### Scenario: 읽지 못한다

- **WHEN** OVS에서 터널을 읽지 못한다
- **THEN** `tunnels_up`을 비우고 알고 있는 끊김을 잇는다

#### Scenario: 노드가 목록에서 빠졌다

- **WHEN** 노드 목록을 읽었는데 종전 끊김 주소에 해당하는 `encap_ip`가 없다
- **THEN** 그 주소를 이전 기록에서 이어 쓰지 않는다

### Requirement: 다른 게이트웨이가 모두 끊겼다고 할 때만 제외한다

리더는 게이트웨이로 설정된 노드가 오프라인이거나 chassis가 `ready`가 아니고, SDN 상태를 가진 다른 온라인 게이트웨이가 하나 이상이며 모두 그 노드의 `encap_ip`를 끊김으로 알릴 때만 제외 대상으로 봐야 한다(SHALL).

#### Scenario: 다른 게이트웨이가 둘이다

- **WHEN** 꺼진 `n1`의 주소를 `n2`만 끊겼다고 보고하고 `n3`은 보고하지 않는다
- **THEN** `n1`을 제외하지 않는다

#### Scenario: 상대가 없다

- **WHEN** 두 노드 모두 오프라인이거나 남은 한 노드에 게이트웨이 설정이 없다
- **THEN** 제외할 노드가 없다

#### Scenario: 돌아오는 중이다

- **WHEN** 다른 게이트웨이가 여전히 끊겼다고 알리는 상태에서 `n1`이 온라인이 됐지만 chassis는 `down`이다
- **THEN** 제외 대상으로 남고 `ready`가 되면 빠진다

### Requirement: 게이트웨이 그룹의 마지막 후보를 남긴다

리더는 외부 physnet의 후보에서 제외 대상을 빼고 NB용 순위를 매기되 하나도 남지 않으면 빼기 전 후보를 써야 한다(SHALL).

#### Scenario: 주 노드가 죽었다

- **WHEN** `ext`를 쓰는 두 노드 중 `n1`이 오프라인이고 `n2`도 `n1`과의 터널이 끊겼다고 알린다
- **THEN** `HA_Chassis_Group`에는 `n2`만 남고 `n1`이 온라인·준비 상태로 돌아오면 다시 둘이다

#### Scenario: 같은 물리망의 다른 후보가 없다

- **WHEN** 같은 조건에서 `n2`에 `ext`가 없다
- **THEN** `ext`의 그룹에는 `n1`을 남긴다

### Requirement: 준비된 SDN에서 하나뿐인 중앙이 꺼졌을 때만 다시 세운다

자동 관리자는 다른 중앙 작업이 없고 OVN 정족수가 없을 때 노드 목록에 남은 단일 중앙이 오프라인이고 유지보수 중이 아니며 모든 노드가 `sdn-failover`를 알릴 때만 재구성을 검토해야 한다(SHALL).

#### Scenario: 유지보수나 판 섞임

- **WHEN** `n1`이 유일한 중앙이고 꺼졌지만 유지보수 중이거나 한 노드가 기능을 알리지 않는다
- **THEN** `RebuildCentral`을 고르지 않는다

#### Scenario: 중앙이 여럿이다

- **WHEN** 중앙 목록에 두 노드가 있는데 모두 꺼졌다
- **THEN** `RebuildCentral`을 고르지 않는다

### Requirement: 살아 있는 터널이 있으면 기다린다

자동 관리자는 온라인 노드가 옛 중앙으로 가는 터널이 살아 있다고 보고하면 기다리고 그런 보고가 없으면 게이트웨이 제외 대상은 즉시, 나머지는 `replace_after_secs`가 지나면 재구성 대상으로 삼아야 한다(SHALL).

#### Scenario: 터널이 살아 있다

- **WHEN** 오프라인 1800초가 지났지만 한 온라인 노드의 `tunnels_up`에 옛 중앙의 `encap_ip`가 있다
- **THEN** `waiting`에 `tunnels are up`이 들어간다

#### Scenario: 터널 끊김도 확인했다

- **WHEN** 다른 온라인 게이트웨이가 모두 끊김을 알리고 옛 중앙도 게이트웨이다
- **THEN** 오프라인으로 센 시간이 0초여도 후보를 찾는다

#### Scenario: 게이트웨이가 없다

- **WHEN** 기본값에서 중앙이 꺼진 지 1799초에서 1800초로 넘어간다
- **THEN** 전에는 `no quorum`과 대기 사유가 나오고 1800초부터 후보가 있으면 다시 세운다

### Requirement: 재구성 후보는 SB에 연결되지 않은 chassis도 된다

자동 관리자는 중앙 추가 후보의 조건 중 chassis가 `ready`여야 한다는 조건만 `missing`이 아니면 되도록 바꾸고 투표 멤버·기존 중앙과 겹치지 않는 영역·이름 순으로 첫 노드를 골라야 한다(SHALL).

#### Scenario: SB와 끊겼다

- **WHEN** 다른 조건에 맞는 유일한 노드 `n2`의 chassis가 `down`이다
- **THEN** `n2`에 `RebuildCentral`을 계획한다

#### Scenario: 다른 후보가 없다

- **WHEN** `n2`가 `no_central`에 있다
- **THEN** 중앙 작업을 계획하지 않고 `no node can replace central n1`을 보인다

### Requirement: 재구성도 중앙 작업 자리를 잡는다

자동 관리자는 `sdn-central-rebuild` Task를 만들 때 중앙 작업의 자리를 잡고 대상 노드의 자동 시도를 `central`로 기록해야 한다(SHALL).

#### Scenario: 작업을 만드는 사이 돌아왔다

- **WHEN** 옛 중앙이 다시 온라인이거나 유일한 교체 대상이 아니다
- **THEN** 내부 요청이 409 `sdn_exists`로 거절된다

#### Scenario: 시도가 끝난다

- **WHEN** 만든 Task가 끝났다
- **THEN** 자동 관리 기록에 결과를 반영하고 `pending`이 이 Task이면 비운다

### Requirement: 옛 중앙이 답하면 진행하지 않는다

실행 노드는 작업 시작 때와 새 NB·SB의 리더를 기다린 뒤에 옛 중앙이 온라인이거나 3초 안에 옛 SB에 TCP로 연결되면 교체를 중단해야 한다(SHALL).

#### Scenario: 데몬만 멈췄다

- **WHEN** 첫 확인 때 옛 SB의 6642 포트가 연결을 받는다
- **THEN** `still running` 오류이고 새 클러스터를 만들지 않는다

#### Scenario: 작업 도중 돌아온다

- **WHEN** 새 DB의 리더를 확인한 뒤 옛 노드가 온라인으로 보인다
- **THEN** 교체 전에 멈추고 새로 세운 DB를 정리한다

### Requirement: 먼저 실패한 시도의 DB를 남겨 둔다

실행 노드는 목록에 없는 자기 노드의 종전 DB를 옮겨 둔 뒤 새 중앙을 세우고 새 중앙을 세우는 단계가 실패하면 만든 DB도 멈추고 옮겨야 한다(SHALL).

#### Scenario: 앞 시도가 남았다

- **WHEN** 새 후보에 `nb.db`가 남아 있다
- **THEN** `nb.db.left-`로 시작하는 이름으로 보관하고 새 NB·SB를 만든다

#### Scenario: 리더가 서지 않는다

- **WHEN** `waiting-for-leader`에서 실패한다
- **THEN** Task는 `failed`이고 기존 중앙과 NB id를 유지하며 `filling`을 세우지 않는다
- **AND** 새 노드의 `nb.db`와 `sb.db`가 제자리에 남지 않는다

### Requirement: 중앙과 두 DB의 식별자를 함께 바꾼다

실행 노드는 옛 중앙 목록과 Task의 자리가 그대로일 때 새 중앙 한 곳과 `nb_cid`·`sb_cid`를 함께 기록하고 `filling`을 켜야 한다(SHALL).

#### Scenario: 새 중앙이 섰다

- **WHEN** 새 NB와 SB가 리더가 되고 옛 중앙도 여전히 응답하지 않는다
- **THEN** Task가 `succeeded`이고 중앙 목록은 새 노드 하나이며 두 id가 바뀌고 `filling`은 참이다
- **AND** Task가 직접 `ovn-remote`를 바꾸지 않는다

#### Scenario: 잠긴 SDN

- **WHEN** 잠금이 켜진 상태에서 교체한다
- **THEN** 옛 노드의 잠금 표시를 빼고 새 중앙의 적용 표시를 넣는다

#### Scenario: 결과를 확신할 수 없다

- **WHEN** 기록 성공을 확인하지 못한다
- **THEN** 10초 한도의 `read_index` 뒤 새 노드와 두 id가 맞으면 성공으로 보고 아니면 실패하되 바로 DB를 치우지 않는다

### Requirement: 새 중앙을 채우는 동안 chassis를 옮기지 않는다

노드의 SDN 에이전트는 `filling`이 참이면 새 중앙으로 chassis의 `ovn-remote`를 바꾸지 않아야 한다(SHALL).

#### Scenario: SB가 비어 있다

- **WHEN** 새 중앙을 채우는 동안 에이전트가 돈다
- **THEN** `ovs-vsctl set Open_vSwitch`로 새 중앙을 쓰지 않는다

#### Scenario: 리더의 재시도

- **WHEN** `filling`을 본 동기화가 아직 채우기를 마치지 못했다
- **THEN** 목록 밖 주소의 NB 연결은 재사용하지 않고 다음 주기 대기는 통상 2초다

### Requirement: northd가 옮기고 나서 채우기를 끝낸다

리더는 NB 쓰기를 마친 뒤 `NB_Global.nb_cfg`가 정수이고 `sb_cfg`와 같으며 여전히 같은 NB 클러스터를 채우는 중일 때만 `filling`을 꺼야 한다(SHALL).

#### Scenario: SB 반영이 늦다

- **WHEN** northd가 아직 NB를 옮기지 않았다
- **THEN** `filling`은 참으로 남고 옮긴 뒤 다음 동기화에서 거짓이 된다

#### Scenario: 복사를 기다린다

- **WHEN** 두 수가 다르다
- **THEN** 200ms 간격으로 확인하고 10초 기한에 이르거나 읽기가 실패하면 이번 차례에는 끝내지 않는다

### Requirement: 일부 객체가 거절돼도 다섯 번째부터는 옮길 수 있다

리더는 같은 NB에서 중간에 멈추지 않고 마친 쓰기가 다섯 번 이상이고 이번 쓰기의 토큰이 `(0, 0)`이 아니면 오류나 연기가 있어도 복사 완료 확인으로 넘어가야 한다(SHALL).

#### Scenario: 네트워크 하나가 계속 거절된다

- **WHEN** 둘 중 하나만 써지는 채로 네 차례가 끝나고 다섯 번째에 northd의 복사를 확인한다
- **THEN** 네 번째까지 `filling`이 남고 다섯 번째에는 스위치 하나만 들어간 채 해제된다

#### Scenario: 연결을 잃었다

- **WHEN** 쓰기 도중 연결이 끊겨 `stopped`가 참이다
- **THEN** 그 차례는 다섯 번에 세지 않는다

### Requirement: 다른 노드가 있으면 하나뿐인 중앙의 부팅 자동 시작을 끈다

SDN 에이전트는 노드가 여럿이거나 노드 수를 모를 때 하나뿐인 중앙의 SB가 꺼졌으면 과반에 확인해 여전히 중앙일 때만 켜고, 잠금 전환이 없는 일반 조정에서는 부팅 자동 시작을 꺼야 한다(SHALL).

#### Scenario: 하나뿐인 중앙을 다시 켠다

- **WHEN** 노드 둘이고 과반에 확인한 중앙이 이 노드이며 이번 차례에는 잠금 전환이 없다
- **THEN** SB를 시작하고 중앙 단위에 `systemctl disable`을 적용해 실행은 유지한다

#### Scenario: 확인하지 못한다

- **WHEN** 멈춘 SB를 켜기 전 5초 한도의 `read_index`가 실패한다
- **THEN** 중앙 시작을 미루고 이유를 남긴다

### Requirement: 교체된 옛 중앙은 DB를 보관한다

에이전트는 준비된 SDN에서 목록 밖의 로컬 DB가 현 클러스터의 DB나 합류 중인 DB로 판정되지 않고 확인된 클러스터 id가 다른 DB가 있으면 과반에 중앙 목록과 id를 다시 확인하고 자기 중앙 작업이 없을 때 단위를 멈추고 DB 이름을 바꿔야 한다(SHALL).

#### Scenario: 옛 중앙이 돌아온다

- **WHEN** 목록 밖 노드의 `nb.db`가 저장된 id와 같다
- **THEN** 그 이유로 치우지 않고 다른 id로 확인되면 단위를 멈춰 `nb.db`를 옮긴다

#### Scenario: 빼기 Task로 치운다

- **WHEN** 목록 밖 노드에 다른 id의 DB가 확인되어 `sdn-central-remove`를 실행한다
- **THEN** `ovs-appctl`로 탈퇴시키지 않고 멈춰서 옮기며 현재 중앙 목록은 그대로다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 터널 상태를 지원하는 노드끼리 보고한다 | `crates/orbivisord/src/sdn.rs::run` `crates/orbivisord/src/sdn.rs::failover_ready` `crates/orbivisord/src/checks.rs::write_status` `crates/orbivisord/src/sdn.rs::set_tunnels` | — | 코드 |
| 터널의 마지막 끊김을 잇는다 | `crates/orbivisord/src/sdn.rs::last` `crates/orbivisord/src/sdn.rs::known_down` `crates/orbivisord/src/sdn.rs::tunnels` `crates/orbivisor-driver/src/ovn/host.rs::tunnels` `crates/orbivisor-driver/src/ovn/status.rs::parse_tunnels` | `crates/orbivisor-driver/src/ovn/status.rs::tunnels_with_bfd_down_are_reported_by_address` `crates/orbivisord/src/sdn.rs::a_dead_peer_stays_down_until_it_is_back` | 시험 |
| 다른 게이트웨이가 모두 끊겼다고 할 때만 제외한다 | `crates/orbivisor-types/src/sdn.rs::dead_gateways` | `crates/orbivisor-types/src/sdn.rs::a_gateway_is_dead_only_when_it_is_offline_and_its_tunnels_are_down` | 시험 |
| 게이트웨이 그룹의 마지막 후보를 남긴다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::live_candidates` `crates/orbivisor-api/src/ovn_sync/nb.rs::desired_observed` `crates/orbivisor-types/src/sdn.rs::gateway_ranking` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_dead_gateway_node_leaves_the_group_and_comes_back` | 시험 |
| 준비된 SDN에서 하나뿐인 중앙이 꺼졌을 때만 다시 세운다 | `crates/orbivisor-types/src/sdn/auto.rs::plan` `crates/orbivisor-types/src/sdn/auto.rs::quorum` `crates/orbivisor-types/src/sdn/auto.rs::central_busy` `crates/orbivisor-types/src/sdn/auto.rs::rebuild` | `crates/orbivisor-types/src/sdn/auto/tests.rs::a_dead_sole_central_is_rebuilt` | 시험 |
| 살아 있는 터널이 있으면 기다린다 | `crates/orbivisor-types/src/sdn/auto.rs::rebuild` `crates/orbivisor-types/src/sdn.rs::dead_gateways` | `crates/orbivisor-types/src/sdn/auto/tests.rs::a_dead_sole_central_is_rebuilt` | 시험 |
| 재구성 후보는 SB에 연결되지 않은 chassis도 된다 | `crates/orbivisor-types/src/sdn/auto.rs::rebuild` `crates/orbivisor-types/src/sdn/auto.rs::candidates` | `crates/orbivisor-types/src/sdn/auto/tests.rs::a_dead_sole_central_is_rebuilt` | 시험 |
| 재구성도 중앙 작업 자리를 잡는다 | `crates/orbivisor-api/src/sdn_auto.rs::tick_once` `crates/orbivisor-api/src/sdn_auto.rs::started` `crates/orbivisor-api/src/sdn_ops.rs::rebuild_central` `crates/orbivisor-api/src/sdn.rs::create_exclusive` `crates/orbivisor-api/src/tasks/sdn.rs::finished` | — | 코드 |
| 옛 중앙이 답하면 진행하지 않는다 | `crates/orbivisor-api/src/tasks/sdn.rs::rebuild_central` `crates/orbivisor-api/src/tasks/sdn.rs::new_central` `crates/orbivisor-api/src/tasks/sdn.rs::still_down` | `crates/orbivisor-api/tests/sdn_tasks.rs::a_failed_central_rebuild_changes_nothing` | 시험 |
| 먼저 실패한 시도의 DB를 남겨 둔다 | `crates/orbivisor-api/src/tasks/sdn.rs::rebuild_central` `crates/orbivisor-api/src/tasks/sdn.rs::retire_unlisted` `crates/orbivisor-api/src/tasks/sdn.rs::new_central` `crates/orbivisor-driver/src/ovn/host.rs::retire_dbs` | `crates/orbivisor-api/tests/sdn_tasks.rs::central_rebuild_replaces_the_dead_one` `crates/orbivisor-api/tests/sdn_tasks.rs::a_failed_central_rebuild_changes_nothing` | 시험 |
| 중앙과 두 DB의 식별자를 함께 바꾼다 | `crates/orbivisor-api/src/tasks/sdn.rs::replace_central` `crates/orbivisor-api/src/tasks/sdn.rs::rebuild_central` `crates/orbivisor-api/src/tasks/sdn.rs::finished` | `crates/orbivisor-api/tests/sdn_tasks.rs::central_rebuild_replaces_the_dead_one` | 시험 |
| 새 중앙을 채우는 동안 chassis를 옮기지 않는다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisor-api/src/ovn_sync/mod.rs::run` `crates/orbivisor-api/src/ovn_sync/mod.rs::leader` `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` | `crates/orbivisord/src/sdn.rs::a_sole_central_does_not_start_at_boot` `crates/orbivisor-api/tests/sdn_tasks.rs::central_rebuild_replaces_the_dead_one` | 시험 |
| northd가 옮기고 나서 채우기를 끝낸다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` `crates/orbivisor-api/src/ovn_sync/mod.rs::filled` | `crates/orbivisor-api/tests/ovn_sync.rs::filling_ends_only_after_northd_copied_the_nb` | 시험 |
| 일부 객체가 거절돼도 다섯 번째부터는 옮길 수 있다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb` `crates/orbivisor-api/src/ovn_sync/mod.rs::filled` | `crates/orbivisor-api/tests/ovn_sync.rs::one_rejected_object_does_not_hold_the_filling_forever` | 시험 |
| 다른 노드가 있으면 하나뿐인 중앙의 부팅 자동 시작을 끈다 | `crates/orbivisord/src/sdn.rs::keep_central` `crates/orbivisord/src/sdn.rs::confirmed_sdn` `crates/orbivisor-driver/src/ovn/host.rs::central_active` `crates/orbivisor-driver/src/ovn/host.rs::set_central_autostart` | `crates/orbivisord/src/sdn.rs::a_sole_central_does_not_start_at_boot` | 시험 |
| 교체된 옛 중앙은 DB를 보관한다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisord/src/sdn.rs::retire_replaced` `crates/orbivisor-driver/src/ovn/host.rs::has_cluster_db` `crates/orbivisor-driver/src/ovn/host.rs::has_replaced_db` `crates/orbivisor-api/src/tasks/sdn.rs::remove_central` | `crates/orbivisord/src/sdn.rs::a_replaced_central_is_stopped` `crates/orbivisor-api/tests/sdn_tasks.rs::removing_a_replaced_central_only_stops_it` | 시험 |

## 확인 메모

- **계보**: 계획 66의 게이트웨이와 계획 92의 자동 관리에 `docs/superpowers/specs/2026-12-29-plan186-sdn-two-node-design.md` §2의 후보 제외와 §3의 단일 중앙 교체가 더해졌다. 계획 142의 제어부 넘겨받기와 독립적으로 판정한다.
- **문서와 코드의 차이**:
  - D-1420 — 계획 186 §2는 노드가 돌아오면 마지막 끊김을 지운다고 적는다. `crates/orbivisor-driver/src/ovn/status.rs::parse_tunnels`는 터널 행이 사라진 상태에서는 온라인이 되어도 끊김 기록을 유지한다. 게이트웨이 후보 제외는 별도의 chassis 준비 상태도 본다.
  - D-1421 — 계획 186 §2는 오프라인과 터널 끊김을 함께 요구한다. `crates/orbivisor-types/src/sdn.rs::dead_gateways`는 온라인이어도 chassis가 `ready`가 아니면 같은 끊김 검사를 한다. 관찰자를 해당 physnet으로 좁히지도 않는다.
  - D-1422 — 계획 186 §3과 안내서 "자동 관리"는 BFD가 없는 경우를 시간 기준의 예로 든다. `crates/orbivisor-types/src/sdn/auto.rs::rebuild`는 살아 있다는 보고가 없고 즉시 교체 조건을 채우지 못한 모든 경우에 시간을 본다.
- **시험이 없는 시나리오**: "읽지 못한다"의 터널 조회 실패, "노드가 목록에서 빠졌다", "작업 도중 돌아온다", "잠긴 SDN", "결과를 확신할 수 없다", "리더의 재시도", "복사를 기다린다"의 시간, "연결을 잃었다", "확인하지 못한다". "데몬만 멈췄다"의 시험은 6642 포트를 열 수 있을 때만 그 분기를 실행한다.
- **다루지 않는 것**: 제어부 승격은 `two-node-failover`, 기본 후보와 경보는 `sdn-gateway-nodes`, 일반 자동 관리와 재시도는 `sdn-auto`, 중앙 설치는 `sdn-setup`, NB 동기화 일반은 `sdn-chassis`, 접근 잠금은 `sdn-lockdown`.
- **남은 의문**: Q-1980 — `crates/orbivisor-api/src/ovn_sync/mod.rs::filled`는 `filling` 해제의 상태 기록에 실패해도 경고 뒤 참을 돌려준다. `sync`는 로컬 채우기 표시를 내려 다음 주기 대기가 2초에서 평시 값으로 바뀔 수 있다. 실제 재시도 지연은 재현하지 않았다. 이름공간 시험 결과로 실제 장비의 전원·링크 장애에서 걸릴 시간을 정할 수 없다(U-88).
  - Q-1982 결함 의심 — 단일 중앙의 잠금을 바꾸는 차례에는 `crates/orbivisord/src/sdn.rs::keep_central`이 `crates/orbivisord/src/sdn.rs::switch_lockdown` 뒤 바로 돌아온다. `crates/orbivisor-driver/src/ovn/host.rs::start_central`이 부팅 자동 시작을 켜고 다음 일반 조정까지 유지할 수 있어 계획 186 §3의 부팅 전 과반 확인과 어긋날 수 있다. 코드로만 확인, 재현하지 않음.
