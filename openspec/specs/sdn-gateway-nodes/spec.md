# sdn-gateway-nodes

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 66, 67, 186 · 안내서 `docs/guide/network.md#외부공급자-네트워크와-노드-physnet`

## Purpose

공급자 네트워크는 노드의 Linux 브리지에 이은 물리 망(physnet)으로 나가고, 라우터의 게이트웨이는 그 physnet이 준비된 게이트웨이 노드
하나가 맡는다. 클러스터 관리자는 API·CLI·웹으로 노드마다 physnet과 게이트웨이 우선순위를 정하고, 게이트웨이가 없거나 다른 노드로
넘어가거나 physnet이 준비되지 않으면 경보로 안다.

## Requirements

### Requirement: 노드의 SDN 설정은 physnet과 게이트웨이 우선순위를 검사해 받는다

`PUT /nodes/{key}`는 바뀐 `spec.sdn`에서 physnet이 8개를 넘거나, 이름이 `[a-z][a-z0-9-]{0,30}`이 아니거나 네트워크 옮기기가 쓰는 꼴(`mig` 뒤에 16진
8자리)이거나, 브리지가 1~15자의 장치 이름이 아니거나 `br-int`나 Orbivisor 장치이거나, 게이트웨이 우선순위가 1~1000이 아니면 400
`invalid_node_sdn`으로 거절해야 한다(SHALL).

#### Scenario: 우선순위가 범위 밖이다

- **GIVEN** SDN이 준비된 클러스터의 노드 `n1`이 있다
- **WHEN** `spec.sdn`의 `gateway`를 1001로 바꾼다
- **THEN** 400 `invalid_node_sdn`이다

#### Scenario: 칸을 주지 않는다

- **GIVEN** `n1`에 physnet `ext=vmbr1`이 있다
- **WHEN** `spec.sdn` 없이 `PUT /nodes/n1`로 다른 칸을 바꾼다
- **THEN** 200이고 physnet은 그대로다
- **AND** `spec.sdn`을 `{}`로 주면 설정이 지워진다

#### Scenario: 위트니스 노드

- **GIVEN** `w1`이 위트니스다
- **WHEN** `w1`에 physnet을 준다
- **THEN** 400이다
- **AND** macOS 노드도 400이다

#### Scenario: 옮기기가 쓰는 이름

- **WHEN** physnet 이름을 `mig0123abcd`로 준다
- **THEN** 400 `invalid_node_sdn`이다
- **AND** `migration`은 받는다

#### Scenario: 클러스터가 준비되지 않았다

- **WHEN** `sdn-routing`을 알리지 않는 노드가 있는데 `spec.sdn`을 바꾼다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 모든 노드가 알리지만 SDN이 없으면 409 `sdn_not_ready`이고, 설정을 지우는 `{}`는 SDN이 없어도 받는다

#### Scenario: 감사에 남는다

- **WHEN** `n1`에 physnet `ext=vmbr1`과 게이트웨이 100을 준다
- **THEN** 감사 글은 `node sdn n1 --physnet ext=vmbr1 --gateway 100`이다

### Requirement: 쓰는 중인 physnet은 빼거나 다른 브리지로 바꾸지 못한다

API는 노드에 있고 꺼지지 않은 VM이나 그 노드로 마이그레이션 중인 VM의 공급자 NIC가 쓰는 physnet을 빼거나 그 브리지를 바꾸는 요청과, 그 노드가 게이트웨이 후보인 라우터나 그 노드의 VM에 붙은
유동 IP가 쓰는 physnet의 브리지를 바꾸는 요청을 409 `physnet_in_use`로 거절해야 한다(SHALL).

#### Scenario: VM이 쓰는 physnet을 뺀다

- **GIVEN** `n1`에서 도는 `web1`의 NIC가 physnet `ext`의 공급자 네트워크에 있다
- **WHEN** `n1`에서 `ext`를 뺀다
- **THEN** 409 `physnet_in_use`이고 `details.vms`에 `web1`이 있다

#### Scenario: 게이트웨이 노드의 브리지를 바꾼다

- **GIVEN** `n1`이 외부가 `ext`인 라우터 `r1`의 게이트웨이 후보이고 `ext`를 쓰는 VM은 없다
- **WHEN** `n1`의 `ext`를 `vmbr1`에서 `vmbr2`로 바꾼다
- **THEN** 409 `physnet_in_use`이고 `details.routers`에 `r1`이 있다
- **AND** `ext`를 빼는 요청은 받는다

### Requirement: 노드는 관리자 브리지를 고치지 않고 physnet을 잇는다

이 클러스터의 chassis인 노드는 설정한 physnet마다 관리자의 Linux 브리지에 veth 짝 하나를 매달아 자기 OVS 브리지와 잇고 결과를 `ready`와 `error`로
알리고, 설정에서 빠진 physnet은 자기가 만든 것만 걷으며, 남이 먼저 만든 physnet 매핑은 덮지 않아야 한다(SHALL).

#### Scenario: 새 physnet을 잇는다

- **GIVEN** chassis `n1`에 Linux 브리지 `vmbr1`이 있다
- **WHEN** `n1`에 `ext=vmbr1`과 게이트웨이 100을 준다
- **THEN** `n1`은 veth와 OVS 브리지를 만들고 `ext`의 매핑을 더하며 `ext`를 `ready: true`로 알린다
- **AND** 자기 chassis를 게이트웨이로 표시한다

#### Scenario: 남의 매핑이 있다

- **GIVEN** `n1`의 OVS에 다른 도구가 `ext`를 `br-ex`로 매핑해 두었다
- **WHEN** `n1`에 `ext=vmbr1`을 준다
- **THEN** 그 매핑은 그대로이고 `ext`는 `ready: false`이며 `error`가 "mapped to br-ex by someone else"를 담는다

#### Scenario: chassis가 아니다

- **GIVEN** `n1`이 SDN chassis가 아니다
- **WHEN** `n1`에 `ext=vmbr1`을 준다
- **THEN** 아무 장치도 만들지 않고 `ext`를 "this node is not an SDN (OVN) chassis"와 함께 `ready: false`로 알린다

#### Scenario: VLAN 인식 브리지

- **GIVEN** `vmbr1`이 VLAN 인식 브리지이고 MTU가 9000이다
- **WHEN** `ext=vmbr1`을 처음 잇는다
- **THEN** 브리지 쪽 veth에 VLAN 2~4094를 열고 veth 둘의 MTU를 9000으로 한다
- **AND** VLAN 인식이 아닌 브리지에는 VLAN을 열지 않는다

#### Scenario: physnet을 뺀다

- **GIVEN** `n1`에 `ext`가 이어져 있고 매핑에 다른 도구의 `physnet1:br-ex`도 있다
- **WHEN** `n1`의 설정에서 `ext`를 뺀다
- **THEN** `ext`의 매핑, veth, OVS 브리지가 사라진다
- **AND** `physnet1:br-ex`와 `br-ex`는 그대로다

#### Scenario: 이어진 뒤 Linux 브리지가 없어졌다

- **GIVEN** `n1`에 `ext=vmbr1`이 이어진 뒤 `vmbr1`이 사라졌다
- **WHEN** `n1`이 다시 맞춘다
- **THEN** 만든 OVS 브리지와 매핑은 그대로 두고 `ext`를 `ready: false`, `error` `Linux bridge vmbr1 does not exist`로 알린다

### Requirement: 공급자 네트워크의 VM은 physnet이 준비된 노드에서만 돈다

스케줄러는 VM의 공급자 네트워크 NIC마다 그 physnet이 준비된 노드에만 VM을 두어야 한다(SHALL).

#### Scenario: physnet이 없는 노드를 고른다

- **GIVEN** `web1`의 NIC가 physnet `ext`의 공급자 네트워크에 있고 `n3`에는 `ext`가 준비되지 않았다
- **WHEN** `web1`을 `n3`에 두려 한다
- **THEN** "does not have physnet"이 든 까닭으로 거절한다

### Requirement: 게이트웨이는 준비된 후보를 우선순위로 줄 세운 앞 다섯 노드다

API는 라우터 보기를 만들 때 게이트웨이 우선순위가 있고 유지보수가 아니며 외부 네트워크의 physnet이 준비된 노드를, 우선순위가 큰 순으로, 같으면 라우터와 노드의
해시 순으로 앞 5개까지 그 라우터의 게이트웨이로 정해야 한다(SHALL).

#### Scenario: 우선순위가 다르다

- **GIVEN** `n2`의 우선순위가 200, `n3`이 100이고 둘 다 `ext`가 준비됐다
- **WHEN** 외부가 `ext`인 라우터의 순위를 셈한다
- **THEN** `n2`가 32767, `n3`이 32766을 받는다

#### Scenario: 유지보수로 둔다

- **GIVEN** 위와 같은 상태에서 `n2`가 유지보수다
- **WHEN** 순위를 다시 셈한다
- **THEN** 후보는 `n3`뿐이다

#### Scenario: 우선순위가 같다

- **GIVEN** 게이트웨이 노드 여럿의 우선순위가 모두 100이다
- **WHEN** 라우터 여럿의 순위를 셈한다
- **THEN** 1순위가 여러 노드에 나뉜다
- **AND** 노드 하나를 빼면 그 노드가 순위에 든 라우터만 순위가 달라진다

#### Scenario: 조회 순위와 NB의 차이

- **GIVEN** `ext`의 1순위 `n1`이 꺼졌지만 physnet은 준비로 남아 있고 나머지 후보 `n2`가 터널 끊김을 보고했다
- **WHEN** API로 라우터를 읽고 리더가 NB를 맞춘다
- **THEN** `gateways`에는 `n1`이 `online: false`로 남고 NB의 그룹에는 `n2`만 남는다

### Requirement: 게이트웨이가 없는 라우터는 경보를 낸다

경보 조건 `sdn_gateway_unavailable`은 외부가 있는 라우터의 게이트웨이 후보가 없거나 후보가 모두 오프라인일 때 그 라우터를 대상으로 참이어야
한다(SHALL).

#### Scenario: 후보가 없다

- **GIVEN** `r1`의 외부가 `ext`이고 `ext`가 준비된 게이트웨이 노드가 없다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 문구는 `Router r1 has no gateway to ext: no gateway node has physnet ext ready`이다

#### Scenario: 외부가 없는 라우터

- **GIVEN** `r2`에 외부가 없다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** `r2`는 대상이 아니다

### Requirement: 게이트웨이 주인이 바뀌면 넘김 경보를 한 번 보낸다

경보 조건 `sdn_gateway_failover`는 같은 임기의 두 관찰에서 라우터의 게이트웨이 주인 노드가 다르면 옛 노드와 새 노드를 적은 이벤트를 내되, 같은
라우터의 같은 문구는 규칙의 `repeat_secs` 안에 한 번만 내야 한다(SHALL).

#### Scenario: 노드가 넘어간다

- **GIVEN** 앞 관찰에서 `r1`의 주인이 `node1`이다
- **WHEN** 같은 임기의 다음 관찰에서 주인이 `node2`이다
- **THEN** 문구는 `The gateway of router r1 moved from node1 to node2`이다

#### Scenario: 주인이 없던 관찰을 지난다

- **GIVEN** 주인이 `node1`이던 관찰 뒤에 주인이 없는 관찰이 하나 있었다
- **WHEN** 같은 임기의 다음 관찰에서 주인이 `node2`이다
- **THEN** 이벤트를 낸다

#### Scenario: 리더가 바뀌었다

- **GIVEN** 앞 관찰이 지난 임기의 것이다
- **WHEN** 새 임기의 첫 관찰에서 주인이 다르다
- **THEN** 이벤트를 내지 않는다

#### Scenario: 두 노드 사이를 오간다

- **GIVEN** `repeat_secs` 안에 `r1`의 주인이 `node1`에서 `node2`로, 다시 `node1`로 바뀌어 이벤트를 한 번씩 냈다
- **WHEN** 같은 시간 안에 주인이 다시 `node1`에서 `node2`로 바뀐다
- **THEN** 이벤트를 내지 않는다

#### Scenario: 관찰이 낡았다

- **GIVEN** 마지막 관찰이 120초보다 오래됐다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 그 관찰로는 이벤트를 내지 않는다

### Requirement: 준비되지 않은 physnet은 노드 경보를 낸다

경보 조건 `sdn_physnet_not_ready`는 위트니스가 아닌 온라인 노드가 알린 physnet(관리자가 설정한 것과 네트워크 옮기기의 다리) 가운데 준비되지 않은
것이 있으면 그 노드를 대상으로 참이고, 오프라인 노드는 앞의 판정을 그대로 두어야 한다(SHALL).

#### Scenario: 브리지가 없다

- **GIVEN** 온라인 노드 `n2`의 physnet `ext`가 `Linux bridge vmbr1 does not exist`로 준비되지 않았다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 문구는 `physnets not ready on n2: ext (Linux bridge vmbr1 does not exist)`이다

#### Scenario: 옮기기 다리가 준비되지 않았다

- **GIVEN** physnet을 설정하지 않은 온라인 노드 `n3`이 옮기기 다리의 `mig0123abcd`를 `ready: false`로 알린다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** `n3`을 대상으로 참이다

#### Scenario: SDN이 준비되지 않았다

- **GIVEN** SDN의 단계가 `ready`가 아니다
- **WHEN** 리더가 `sdn_gateway_unavailable`·`sdn_gateway_failover`·`sdn_physnet_not_ready`를 평가한다
- **THEN** 셋 모두 대상이 없다

### Requirement: orbivisorctl node sdn은 준 physnet과 게이트웨이만 바꾼다

`orbivisorctl node sdn`은 노드의 지금 설정을 읽어 준 physnet과 게이트웨이만 바꾸고, 쓰기가 `revision_mismatch`로 거절되면 다시 읽어 같은 것을 다시
바꿔 써야 한다(SHALL).

#### Scenario: 노드에 physnet 하나를 더한다

- **GIVEN** `n1`에 physnet `ext=vmbr1`과 게이트웨이 100이 있다
- **WHEN** `orbivisorctl node sdn n1 --physnet dmz=vmbr2`를 부른다
- **THEN** `dmz`가 더해지고 `ext`와 게이트웨이 100은 그대로다

#### Scenario: 그사이 노드가 바뀌었다

- **GIVEN** `node sdn`이 읽은 뒤 노드의 리비전이 바뀌었다
- **WHEN** 쓰기가 `revision_mismatch`로 거절된다
- **THEN** 다시 읽어 준 칸만 바꿔 다시 쓴다

#### Scenario: 우선순위 없이 게이트웨이로 둔다

- **WHEN** `orbivisorctl node sdn n1 --gateway`를 부른다
- **THEN** 게이트웨이 우선순위는 100이다

### Requirement: 웹 노드 상세는 physnet의 상태를 보이고 관리자만 고치게 한다

웹의 노드 상세는 위트니스와 macOS가 아닌 노드에서 physnet마다 브리지, 준비됨이나 준비 안 됨과 그 까닭, 게이트웨이 우선순위를 보이고, 고치기는 루트
`cluster.admin`에게만 내놓아야 한다(SHALL).

#### Scenario: 볼 것이 없다

- **GIVEN** 노드에 physnet과 게이트웨이 설정이 없고 사용자가 루트 `cluster.admin`이 아니다
- **WHEN** 노드 상세를 연다
- **THEN** 이 카드가 없다

#### Scenario: 모두 지운다

- **GIVEN** `n1`에 physnet `ext=vmbr1`이 있다
- **WHEN** 대화상자에서 줄을 모두 빼고 게이트웨이를 끈 뒤 저장한다
- **THEN** 대화상자를 연 때의 리비전으로 `spec.sdn`을 `{}`로 보낸다

#### Scenario: 쓰는 physnet을 뺀다

- **GIVEN** 서버가 409 `physnet_in_use`와 `details.vms`로 답한다
- **WHEN** 저장한다
- **THEN** 그 physnet을 쓰는 VM의 이름을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드의 SDN 설정은 physnet과 게이트웨이 우선순위를 검사해 받는다 | `crates/orbivisor-api/src/sdn.rs::check_node_sdn` `crates/orbivisor-types/src/sdn.rs::validate` | `crates/orbivisor-api/tests/sdn_routing.rs::node_sdn_settings` `crates/orbivisor-types/src/sdn.rs::node_sdn_config_validates_and_round_trips` `crates/orbivisor-api/tests/sdn_routing.rs::routing_needs_every_node_and_a_ready_sdn` `crates/orbivisor-types/src/sdn.rs::migration_physnets_are_valid_and_reserved` | 시험 |
| 쓰는 중인 physnet은 빼거나 다른 브리지로 바꾸지 못한다 | `crates/orbivisor-api/src/sdn.rs::check_node_sdn` | `crates/orbivisor-api/tests/sdn_routing.rs::node_sdn_settings` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| 노드는 관리자 브리지를 고치지 않고 physnet을 잇는다 | `crates/orbivisor-driver/src/ovn/physnet.rs::reconcile_physnets` `crates/orbivisord/src/sdn.rs::not_ready` `crates/orbivisor-driver/src/ovn/physnet.rs::physnet_commands` | `crates/orbivisor-driver/src/ovn/physnet/tests.rs::connects_a_physnet_and_marks_the_gateway` `crates/orbivisor-driver/src/ovn/physnet/tests.rs::refuses_foreign_mappings_and_missing_bridges` `crates/orbivisord/src/sdn.rs::connects_physnets_on_a_chassis` `crates/orbivisor-driver/src/ovn/physnet/tests.rs::commands_for_a_new_physnet` `crates/orbivisor-driver/src/ovn/physnet/tests.rs::removes_only_its_own_physnets` `crates/orbivisor-driver/src/ovn/physnet/tests.rs::keeps_an_existing_connection_and_reports_failures` | 시험 |
| 공급자 네트워크의 VM은 physnet이 준비된 노드에서만 돈다 | `crates/orbivisor-api/src/scheduler.rs::missing_physnet` | `crates/orbivisor-api/src/scheduler.rs::provider_vms_need_their_physnet` | 시험 |
| 게이트웨이는 준비된 후보를 우선순위로 줄 세운 앞 다섯 노드다 | `crates/orbivisor-types/src/sdn.rs::gateway_candidates` `crates/orbivisor-types/src/sdn.rs::gateway_ranking` `crates/orbivisor-api/src/routing.rs::router_view` `crates/orbivisor-api/src/ovn_sync/nb.rs::live_candidates` | `crates/orbivisor-types/src/sdn.rs::gateway_ranking_orders_by_priority_then_hash` `crates/orbivisor-types/src/sdn.rs::gateway_ranking_spreads_routers_and_moves_few` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::equal_priority_gateways_are_spread_by_hrw` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_router_becomes_router_rows_with_a_ranked_gateway_group_and_snat` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::router_rows_reach_the_nb_and_follow_changes` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_dead_gateway_node_leaves_the_group_and_comes_back` | 시험 |
| 게이트웨이가 없는 라우터는 경보를 낸다 | `crates/orbivisor-types/src/alert/sdn.rs::gateway_unavailable` | `crates/orbivisor-types/src/alert/sdn/tests.rs::gateway_unavailable_per_router` | 시험 |
| 게이트웨이 주인이 바뀌면 넘김 경보를 한 번 보낸다 | `crates/orbivisor-types/src/alert/sdn.rs::gateway_failover` `crates/orbivisor-types/src/alert/sdn.rs::OBSERVATION_STALE_MS` `crates/orbivisor-api/src/alerts/engine.rs::merge_hosting` `crates/orbivisor-api/src/alerts/engine.rs::damp_events` | `crates/orbivisor-types/src/alert/sdn/tests.rs::gateway_failover_compares_observations` `crates/orbivisor-api/src/alerts/engine.rs::hosting_is_remembered_across_observations_without_it` `crates/orbivisor-api/src/alerts/engine.rs::events_are_damped_per_subject` `crates/orbivisor-api/tests/alerts.rs::sdn_alerts_fire_from_node_state_and_observations` | 시험 |
| 준비되지 않은 physnet은 노드 경보를 낸다 | `crates/orbivisor-types/src/alert/sdn.rs::physnet_not_ready` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-types/src/alert/sdn/tests.rs::physnet_not_ready_per_node` | 시험 |
| orbivisorctl node sdn은 준 physnet과 게이트웨이만 바꾼다 | `crates/orbivisorctl/src/routing.rs::node_sdn` `crates/orbivisorctl/src/routing.rs::node_sdn_after` | `crates/orbivisorctl/src/routing.rs::node_sdn_flags_change_only_what_is_given` `crates/orbivisorctl/src/routing.rs::node_sdn_retries_a_revision_mismatch` | 시험 |
| 웹 노드 상세는 physnet의 상태를 보이고 관리자만 고치게 한다 | `web/src/nodes/NodeSdnSection.tsx::NodeSdnSection` `web/src/nodes/NodeSdnSection.tsx::NodeSdnDialog` | `web/src/nodes/NodeSdnSection.test.tsx` | 시험 |

## 확인 메모

- **이번 반영**: 계획 186에서 API가 보여 주는 후보와 실제 NB에 쓰는 후보를 구분한다.
- **계보**: 계획 66(physnet·게이트웨이 — 설계 `docs/superpowers/specs/2026-11-20-sdn-ovn-plan66-design.md` 7·9절), 67(경보 셋). 2026-12-26에 `sdn-routers`에서 나눴다.
- **실기 확인**: 안내서 `docs/guide/network.md`의 "게이트웨이 HA"와 "한계" 절은 넘김·SNAT를 한 러너의 컨테이너 셋으로만 보았고 실제 하드웨어 장애의 넘김 시간과 실제
  물리 VLAN 스위치는 보지 않았다고 적는다. 둘 다 이 스펙의 요구사항이 아니어서 `(실기 미확인)`을 붙인 시나리오는 없다.
- **문서와 코드의 차이**:
  - `PUT /nodes/{key}`의 API 설명 — 409 `physnet_in_use`는 빠지는 physnet을 쓰는 VM이 그 노드에서 돌 때이고 `details.vms`를 준다 — 코드는 브리지만 바꿀 때도 막고, 그때는
    게이트웨이 후보인 라우터(`details.routers`)와 유동 IP(`details.floating_ips`)로도 막는다(`crates/orbivisor-api/src/sdn.rs::check_node_sdn`). 안내서는 맞다.
- **시험이 없는 시나리오**: 코드로만 확인했다.
  - 조회 순위와 NB의 차이에서 API 순위 유지. 시험은 NB 그룹을 직접 확인한다.
  - 노드: "위트니스 노드"와 macOS, "감사에 남는다", 마이그레이션해 오는 VM이 붙드는 physnet. 경보: "SDN이 준비되지 않았다".
  - CLI: "우선순위 없이 게이트웨이로 둔다". 웹: "볼 것이 없다".
- **다루지 않는 것**:
  - 터널 끊김을 보고 NB에 쓸 후보를 좁히는 규칙 — `sdn-two-node`.
  - 기능 `sdn-routing`의 게이트(409 `cluster_upgrading`)와 라우터의 외부 네트워크, 게이트웨이 순위를 OVN의 게이트웨이 그룹에 쓰는 것, 후보가 없을 때 외부 포트를 닫는 것,
    라우터 보기의 `gateways`·`gateway_error`·`hosting` — `sdn-routers`. 노드의 SDN 설정도 같은 게이트를 쓴다.
  - `PUT /nodes/{key}`의 나머지와 노드 상세의 다른 칸 — `nodes`. VM 배치의 다른 조건 — `placement-rules`. 물리 포트 — `physical-network`.
  - 유동 IP — `floating-ips`. 공급자 네트워크 만들기 — `networks`. 영역의 physnet 상태 — `network-zones`. 옮기기 다리가 쓰는 임시 physnet(`mig…`)을 잇고 걷는 것 —
    `network-migration`.
  - SDN 세우기 — `sdn-setup`. chassis 깔기 — `sdn-chassis`. 권한의 뜻 — `permissions`. 감사 기록의 저장 — `audit-recording`. 경보 규칙과 보내기는 경보의 주인 capability가
    맡는다.
- **남은 의문**:
  - 대장에 있는 것: `Q-452`(DPM이 게이트웨이 노드를 끌 수 있다).
