# vxlan-devices

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 25, 185 · 안내서 `docs/guide/network.md#vxlan-네트워크`

## Purpose

VXLAN 네트워크를 노드 사이에 잇는 장치를 다룬다. 노드는 자기 underlay 주소를 알리고, VXLAN 네트워크마다 브리지와 VXLAN 장치를 두어 다른 노드와
잇고, 네트워크·영역·노드가 바뀌면 다시 맞추고, 없어진 네트워크의 장치를 치운다. 따로 부르는 API나 명령은 없고 네트워크를 만들거나 지우면 노드가 스스로 한다.

## Requirements

### Requirement: underlay 주소는 설정, 노드 주소, 푼 이름의 차례로 정한다

위트니스가 아닌 노드가 등록할 때, 노드는 `[network] underlay`를, 없으면 IP인 `address`를, 그것도 아니면 `address`의 이름을 푼 주소를 `status.underlay`로 알려야 한다(SHALL).

#### Scenario: 설정이 있다
- **GIVEN** `address`가 `node1.lan`이고 `[network] underlay`가 `10.1.0.5`다
- **WHEN** 노드가 등록한다
- **THEN** 이름을 풀지 않고 `status.underlay`는 `10.1.0.5`이다

#### Scenario: 이름을 푼다
- **GIVEN** `[network] underlay`가 없고 `address`가 `node1.lan`이다
- **WHEN** 이름이 `127.0.1.1`과 `10.0.0.7`로 풀린다
- **THEN** loopback·link-local·지정하지 않은 주소를 빼고 IPv4를 먼저 골라 `10.0.0.7`이다

#### Scenario: 쓸 주소가 없다
- **WHEN** 이름이 2초 안에 풀리지 않거나 `127.0.1.1`로만 풀린다
- **THEN** 노드는 경고를 남기고 underlay를 새로 정하지 않는다

#### Scenario: 지정하지 않은 주소를 설정한다
- **WHEN** `[network] underlay`가 `0.0.0.0`이나 `::`이다
- **THEN** 설정 검사가 실패하고 오류에 `network.underlay must not be an unspecified address`가 있다

### Requirement: VXLAN 네트워크마다 모든 노드에 장치를 만든다

VXLAN 네트워크가 있는 동안, underlay 주소가 있는 위트니스 아닌 노드는 브리지 `oplv<VNI>`와 VXLAN 장치 `oplx<VNI>`(UDP 4789)를 두고 위트니스가 아닌 다른 노드의 underlay 주소를 전달 표에 넣어야 한다(SHALL).

#### Scenario: 장치를 만든다
- **GIVEN** 노드의 underlay가 `10.0.0.1`이고 두 장치가 없다
- **WHEN** VNI 100, MTU 1450 네트워크를 맞춘다
- **THEN** `oplv100`과, id 100·local `10.0.0.1`·dstport 4789로 `oplv100`에 속한 `oplx100`이 생긴다
- **AND** 두 장치의 MTU는 1450이고 alias는 `opl:<클러스터 태그>`이다

#### Scenario: 주소 체계가 다른 노드가 있다
- **GIVEN** 다른 노드 하나의 underlay가 IPv6이다
- **WHEN** IPv4 underlay인 노드가 장치를 맞춘다
- **THEN** 그 노드는 전달 표에서 빠지고 경고가 남는다

#### Scenario: 외부 VTEP이 있는 EVPN 네트워크
- **GIVEN** 일반 VNI 100, EVPN VNI 200이 있고 EVPN 영역의 범위가 1~999다
- **WHEN** 영역에서 지정한 VTEP 중 `10.0.0.3`은 노드 주소이고 `10.0.0.8`은 외부 주소다
- **THEN** 외부 목록에는 VNI 200의 `10.0.0.8`만 남는다. 0 MAC 전달 항목을 맞출 때 이 주소의 관리는 FRR에 맡긴다
- **AND** 범위를 1~199로 줄이면 두 네트워크 모두 외부 목록이 빈다

#### Scenario: 상대가 될 수 없는 노드가 있다
- **GIVEN** 내 underlay가 `10.0.0.1`이고, 위트니스 `10.0.0.9`, underlay가 없는 노드, underlay가 같은 `10.0.0.1`인 노드, `10.0.0.2`인 노드가 있다
- **WHEN** 장치를 맞춘다
- **THEN** 전달 표에는 `10.0.0.2`만 있다

#### Scenario: 같은 VNI가 이미 둘 저장돼 있다
- **GIVEN** VNI 100인 네트워크 `a100`(MTU 9000)과 `z100`(MTU 1400)이 저장돼 있다
- **WHEN** 장치를 맞춘다
- **THEN** 이름이 앞선 `a100`의 값만 써서 MTU는 9000이다

### Requirement: 네트워크가 바뀌면 곧 맞추고 60초마다 다시 맞춘다

Network·NetworkZone·Node가 바뀌면, 노드는 1초 동안 모아 VXLAN 장치를 맞추고, 바뀌지 않아도 60초마다 다시 맞추며, 장치를 만들거나 지웠거나 맞추기가 일부라도 실패했으면 노드의 브리지 목록을 곧바로 다시 알려야 한다(SHALL).

#### Scenario: 네트워크를 만든다
- **GIVEN** 노드가 돌고 있다
- **WHEN** VXLAN 네트워크를 만든다
- **THEN** 60초를 기다리지 않고 장치가 생기고 노드의 `status.bridges`에 `oplv<VNI>`가 나온다

#### Scenario: 한 네트워크가 실패한다
- **GIVEN** 한 VNI의 장치를 만들 수 없다
- **WHEN** 장치를 맞춘다
- **THEN** 다른 네트워크의 장치는 맞춰지고, 실패한 것은 경고를 남기고 다음 차례에 다시 한다

### Requirement: 남이 만든 장치는 건드리지 않는다

`oplv<VNI>`나 `oplx<VNI>` 이름의 장치가 이 클러스터의 alias를 갖지 않고 만들다 만 장치(alias와 포트가 없고 내려가 있음)도 아니면, 노드는 그 장치를 고치거나 지우지 않고 그 네트워크만 오류로 두어야 한다(SHALL).

#### Scenario: 다른 클러스터의 장치가 있다
- **GIVEN** 같은 이름의 장치에 다른 클러스터의 alias가 있다
- **WHEN** 그 VNI의 네트워크를 맞춘다
- **THEN** 장치는 그대로이고 오류에 `exists but is not managed by this Orbivisor cluster`가 있다
- **AND** 그 브리지는 이 노드의 브리지 목록에 나오지 않고 VM tap도 붙지 않는다

#### Scenario: 만들다 만 장치가 있다
- **GIVEN** alias와 포트가 없고 내려가 있는 `oplv100`이 있다
- **WHEN** VNI 100 네트워크를 맞춘다
- **THEN** 지우고 다시 만든다

### Requirement: 어긋난 장치는 원하는 꼴로 되돌린다

이 클러스터의 VXLAN 장치가 원하는 꼴과 다르면, 노드는 MTU와 켜짐만 다를 때는 제자리에서 고치고 id·underlay·포트·브리지가 다르면 VXLAN 장치를 다시 만들어야 한다(SHALL).

#### Scenario: underlay가 바뀌었다
- **GIVEN** `oplx100`의 local이 예전 주소다
- **WHEN** 장치를 맞춘다
- **THEN** `oplx100`을 지우고 새 주소로 다시 만든다

#### Scenario: 만들다가 실패한다
- **GIVEN** 장치가 하나도 없다
- **WHEN** `oplv100`을 만든 뒤의 명령이 실패한다
- **THEN** 이번에 만든 장치만 지우고, 원래 있던 장치는 지우지 않는다

### Requirement: 지운 네트워크의 장치는 노드가 치운다

VXLAN 네트워크가 없어지면, 노드는 이 클러스터의 alias가 있는 그 네트워크의 장치를 지우되 브리지에 포트가 남아 있으면 두 장치를 남기고 오류로 알려야 한다(SHALL).

#### Scenario: 쓰지 않는 네트워크를 지운다
- **WHEN** VXLAN 네트워크를 지운다
- **THEN** 두 장치가 사라지고 노드의 브리지 목록에서도 빠진다

#### Scenario: 브리지에 포트가 남았다
- **GIVEN** 네트워크는 없고 `oplv100`에 포트가 붙어 있다
- **WHEN** 장치를 맞춘다
- **THEN** `oplv100`과 `oplx100`이 남고 오류에 `bridge oplv100 still has ports`가 있다

### Requirement: 멈추거나 underlay를 모르는 동안 장치를 그대로 둔다

노드가 자기 underlay 주소를 모르거나 `orbivisord`가 멈추면, 노드는 VXLAN 장치를 고치지도 지우지도 않고, 클러스터에서 빠질 때만 모두 지워야 한다(SHALL).

#### Scenario: underlay를 모른다
- **GIVEN** 노드에 기록된 underlay가 없다
- **WHEN** 네트워크가 바뀐다
- **THEN** 장치를 맞추지 않는다

#### Scenario: 클러스터에서 빠진다
- **WHEN** 노드가 클러스터를 떠나며 멈춘다
- **THEN** 이 클러스터의 VXLAN 장치를 모두 지운다

#### Scenario: 맞추는 도중에 멈춘다
- **GIVEN** 노드가 장치를 맞추고 있다
- **WHEN** `orbivisord`에 멈춤 신호가 온다
- **THEN** 하던 맞추기를 끝낸 뒤 멈추고 장치는 남는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| underlay 주소는 설정, 노드 주소, 푼 이름의 차례로 정한다 | `crates/orbivisord/src/config.rs::underlay_source` `crates/orbivisord/src/config.rs::underlay_with` `crates/orbivisord/src/config.rs::pick_underlay` `crates/orbivisord/src/bootstrap.rs::register_node` | `crates/orbivisord/src/config.rs::underlay_comes_from_the_setting_or_the_address` `crates/orbivisord/src/config.rs::resolved_underlay_skips_local_addresses_and_prefers_ipv4` `crates/orbivisord/src/config.rs::underlay_resolves_a_name_or_is_none` `crates/orbivisord/src/config.rs::underlay_gives_up_a_slow_lookup` `crates/orbivisord/src/bootstrap.rs::registration_records_the_underlay` | 시험 |
| VXLAN 네트워크마다 모든 노드에 장치를 만든다 | `crates/orbivisord/src/overlay.rs::desired_overlays` `crates/orbivisor-driver/src/net.rs::device_plan` `crates/orbivisord/src/overlay.rs::fabric` `crates/orbivisor-driver/src/net.rs::IpRoute::sync_overlay` `crates/orbivisor-types/src/evpn.rs::EvpnFabric::outside` | `crates/orbivisor-driver/src/net.rs::creates_missing_devices` `crates/orbivisord/src/overlay.rs::desired_overlays_cover_vxlan_networks_with_the_other_nodes_as_peers` `crates/orbivisord/tests/vxlan.rs::vxlan_networks_get_devices_and_vm_nics_join_them` `crates/orbivisor-driver/tests/overlay.rs::overlay_connects_vms_across_nodes` | 시험 |
| 네트워크가 바뀌면 곧 맞추고 60초마다 다시 맞춘다 | `crates/orbivisord/src/overlay.rs::run_overlays` `crates/orbivisord/src/overlay.rs::OVERLAY_REFRESH` `crates/orbivisord/src/overlay.rs::Overlays` `crates/orbivisor-driver/src/net.rs::sync_overlays` | `crates/orbivisord/src/overlay.rs::syncs_on_network_and_node_changes_and_records_the_bridges` `crates/orbivisord/tests/vxlan.rs::vxlan_networks_get_devices_and_vm_nics_join_them` `crates/orbivisor-driver/tests/overlay.rs::devices_of_others_are_left_alone` | 시험 |
| 남이 만든 장치는 건드리지 않는다 | `crates/orbivisor-driver/src/net.rs::device_plan` `crates/orbivisor-driver/src/net.rs::foreign_bridges` | `crates/orbivisor-driver/src/net.rs::foreign_devices_are_left_alone` `crates/orbivisor-driver/src/net.rs::only_my_managed_bridges_take_taps` `crates/orbivisor-driver/src/net.rs::half_made_devices_are_recreated` `crates/orbivisor-driver/tests/overlay.rs::devices_of_others_are_left_alone` | 시험 |
| 어긋난 장치는 원하는 꼴로 되돌린다 | `crates/orbivisor-driver/src/net.rs::device_plan` `crates/orbivisor-driver/src/net.rs::rollback_links` | `crates/orbivisor-driver/src/net.rs::mismatched_vxlan_is_recreated` `crates/orbivisor-driver/src/net.rs::mtu_and_down_devices_are_adjusted_in_place` `crates/orbivisor-driver/src/net.rs::rollback_removes_only_the_links_added_so_far` | 시험 |
| 지운 네트워크의 장치는 노드가 치운다 | `crates/orbivisor-driver/src/net.rs::stale_devices` | `crates/orbivisor-driver/src/net.rs::only_my_unwanted_devices_are_stale` `crates/orbivisor-driver/src/net.rs::bridges_that_still_have_ports_are_kept` `crates/orbivisord/tests/vxlan.rs::vxlan_networks_get_devices_and_vm_nics_join_them` `crates/orbivisor-driver/tests/overlay.rs::overlay_connects_vms_across_nodes` | 시험 |
| 멈추거나 underlay를 모르는 동안 장치를 그대로 둔다 | `crates/orbivisord/src/overlay.rs::OverlayAgent` `crates/orbivisord/src/overlay.rs::Overlays` | `crates/orbivisord/src/overlay.rs::skips_sync_without_my_underlay` `crates/orbivisord/src/overlay.rs::leaving_removes_the_devices` `crates/orbivisord/src/overlay.rs::shutdown_waits_for_the_sync_in_progress` | 시험 |

## 확인 메모

- **EVPN 영역**: 계획 185에서 영역 변경도 구독하고 외부 VTEP은 고정 전달 목록과 나눈다. 시험은 외부 목록의 계산까지 확인하며 실제 전달 표 적용과 영역 변경 감시는 코드로 확인했다. 경로 필터는 `evpn-zones`가 다룬다.

- **계보**: 계획 25가 VXLAN 네트워크와 노드의 장치를 다룬다(번호는 지도의 값이고 계획 본문은 통독하지 않고 검색했다). 까닭은
  `docs/superpowers/specs/2026-11-03-network-sdn-design.md`에 있다. `networks`에서 노드의 장치만 나눈 스펙이다.
- **문서와 코드의 차이**: 찾지 못함(나누기 전 스펙의 차이는 모두 `networks`의 요구사항에 딸려 그쪽에 있다).
- **시험이 없는 시나리오**(코드로만 확인했다):
  - "underlay 주소는…"의 경고. "네트워크가 바뀌면…"의 1초·60초 값(시험은 주기를 3600초로 둔다), 실패의 경고와 다음 차례에 다시 하기.
- **다루지 않는 것**:
  - 네트워크의 만들기와 지우기, VNI 하나를 네트워크 하나만 쓰는 것, `mtu`의 범위와 기본값 1450, `oplv<숫자>`·`oplx<숫자>`를 브리지 이름으로 쓰지 못하는 것 — `networks`
  - VM의 NIC가 붙을 브리지를 정하는 것, tap의 VLAN과 MTU, 게스트에 알리는 `host_mtu` — `networks`
  - 60초마다의 브리지 목록 갱신과 이름을 풀지 못한 노드가 기록된 underlay를 지키는 것 — `nodes`. 노드가 클러스터를 떠나는 차례 — `cluster-membership`
- **남은 의문**: 없음(나누기 전 스펙의 결함 의심과 의문은 모두 `networks`에 있다).
