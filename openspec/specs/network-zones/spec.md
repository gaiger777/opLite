# network-zones

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 107, 183, 185 · 안내서 `docs/guide/network.md#영역네트워크서브넷`

## Purpose

네트워크 영역은 네트워크가 어디에 어떻게 펼쳐지는지를 묶는 클러스터 전체 리소스다. 뒷받침은 노드의 Linux 브리지, 커널 VXLAN, EVPN으로 외부까지 잇는 VXLAN, OVN 오버레이, OVN 물리망
다섯 가운데 하나다. 관리자가 영역을 두면 사용자는 네트워크를 만들 때 영역을 고르고, 영역마다 네트워크 수와 준비된 노드와 쓸 수 있는지를 본다. 이미 있는
네트워크의 영역은 리더가 저절로 만든다.

## Requirements

### Requirement: 영역의 뒷받침은 다섯 종류 가운데 하나다

API는 리소스 종류 `network-zone`의 `spec.backing`으로 `kind`가 `bridge`(칸 `bridge`), `vxlan`, `evpn`, `overlay`, `physnet`(칸 `physnet`) 가운데 하나인 것만 받고, 다른
종류이거나 칸이 빠졌거나 모르는 칸이 있는 본문을 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 브리지 영역

- **GIVEN** 위트니스가 아닌 노드 하나에 VLAN 인식 브리지 `vmbr0`가 있다
- **WHEN** 관리자가 `{"name": "lan", "spec": {"backing": {"kind": "bridge", "bridge": "vmbr0"}, "description": "office", "tags": {"start": 100, "end": 199}}}`로
  `POST /network-zones`를 부른다
- **THEN** 201이고 `networks`는 0, `nodes_ready`와 `nodes_total`은 1, `vlan_aware`와 `usable`은 참이다

#### Scenario: 외부까지 잇는 커널 VXLAN

- **WHEN** `backing.kind`가 `evpn`이다
- **THEN** `spec.evpn`에 AS 번호, 이웃과 외부 터널 종단점(VTEP)이 필요하고 `tags`에 VNI 범위를 지정해야 한다
- **AND** 생성·교체 때 모든 노드에 `evpn-zone` 기능이 있어야 한다. 없으면 409 `cluster_upgrading`이다

#### Scenario: 모르는 종류와 칸

- **WHEN** `backing`이 `{"kind": "vlan"}`이거나, `{"kind": "bridge"}`처럼 브리지 이름이 없거나, `{"kind": "vxlan", "bridge": "vmbr0"}`처럼 그 종류의 것이 아닌 칸이 있다
- **THEN** 400 `invalid_request`다

### Requirement: 뒷받침 하나에 영역은 하나다

API와 저장소는 뒷받침이 같은 영역(같은 브리지, 같은 physnet, `vxlan`끼리, `evpn`끼리, `overlay`끼리)이 이미 있으면 새 영역을 409 `zone_backing_in_use`로 거절해야 한다(SHALL).

#### Scenario: 같은 브리지의 둘째 영역

- **GIVEN** 영역 `lan`의 뒷받침이 브리지 `vmbr0`다
- **WHEN** 관리자가 브리지 `vmbr0`로 영역 `lan2`를 만든다
- **THEN** 409 `zone_backing_in_use`다

#### Scenario: 일반 VXLAN과 EVPN 및 오버레이는 클러스터에 하나씩

- **GIVEN** `vxlan` 영역이 하나 있다
- **WHEN** 이름만 다른 `vxlan` 영역을 만든다
- **THEN** 409 `zone_backing_in_use`다

#### Scenario: 두 노드에서 동시에 만든다

- **GIVEN** 두 API 노드가 같은 뒷받침의 영역 만들기를 동시에 받아 둘 다 앞 검사를 지났다
- **WHEN** 두 쓰기가 Raft에 적용된다
- **THEN** 겹침 키 `zone-backing`(예: `bridge/vmbr0`)이 먼저 적용된 하나만 받고 다른 하나는 409 `zone_backing_in_use`다

### Requirement: 영역의 이름과 칸을 검사한다

API는 영역의 이름이 리소스 이름 규칙에 맞지 않거나 id 모양이거나, `mtu`를 `vxlan`·`evpn`·`overlay`가 아닌 영역에 주었거나 1280~9000 밖이거나, `tags`를 `overlay`에 주었거나
범위가 1부터 종류의 상한(`bridge`·`physnet` 4094, `vxlan`·`evpn` 16777215) 사이가 아니거나 거꾸로이거나, `description`이 200자를 넘거나, 브리지·physnet 이름이 쓸 수 없는
것이면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 브리지 영역의 MTU

- **WHEN** 브리지 `vmbr1` 영역에 `mtu` 1400을 준다
- **THEN** 400이고 까닭은 `mtu can only be set on a vxlan, evpn or overlay zone`이다

#### Scenario: Orbivisor가 쓰는 브리지 이름

- **WHEN** 브리지 이름이 `oplv5`나 `br-int`다
- **THEN** 400이다

#### Scenario: 태그 범위

- **WHEN** 브리지 영역에 `{"start": 0, "end": 10}`이나 `{"start": 10, "end": 4095}`를, `vxlan` 영역에 `{"start": 20, "end": 10}`을, `overlay` 영역에 아무 범위나 준다
- **THEN** 모두 400이다
- **AND** `vxlan` 영역의 `{"start": 1, "end": 16777215}`는 받는다

#### Scenario: 이름

- **WHEN** 이름이 `Rack_LAN`이거나 UUID 모양이다
- **THEN** 400 `invalid_request`다
- **AND** 다른 영역이 이미 쓰는 이름이면 409 `name_taken`이다

### Requirement: 뒷받침은 만든 뒤 바꿀 수 없다

API는 `PUT /network-zones/{key}`의 `spec.backing`이 지금 값과 다르면 409 `zone_immutable`로 거절해야 한다(SHALL).

#### Scenario: 다른 브리지로 바꾸기

- **GIVEN** 영역 `lan`의 뒷받침이 브리지 `vmbr0`다
- **WHEN** 관리자가 브리지 `vmbr1`을 담은 스펙으로 바꾼다
- **THEN** 409 `zone_immutable`이고 영역은 그대로다

### Requirement: 바꾸기는 레이블과 스펙을 통째로 바꾼다

API는 `PUT /network-zones/{key}`의 검사를 통과하면 본문에 없는 선택 칸 `description`·`mtu`·`tags`를 비우고 레이블을 본문의 것으로 바꿔야 한다(SHALL).

#### Scenario: 태그 범위를 빼고 바꾼다

- **GIVEN** 영역 `lan`에 `tags` 100~199와 설명 `office`가 있다
- **WHEN** 관리자가 `{"spec": {"backing": {"kind": "bridge", "bridge": "vmbr0"}, "description": "new"}}`로 바꾼다
- **THEN** 200이고 스펙에는 뒷받침과 설명 `new`만 남는다

#### Scenario: 읽은 뒤 바뀌었다

- **WHEN** `If-Match`의 판이 지금 영역의 `revision`과 다르다
- **THEN** 412 `revision_mismatch`다
- **AND** `If-Match`가 없으면 판을 보지 않고 바꾼다

#### Scenario: 이름을 바꾸려 한다

- **WHEN** 본문에 `labels`와 `spec` 말고 `name`을 함께 준다
- **THEN** 400 `invalid_request`다(영역의 이름은 바꿀 수 없어 지우고 다시 만들어야 한다)

### Requirement: 네트워크가 있는 영역은 지우지 않는다

API는 `DELETE /network-zones/{key}`를 받으면 그 영역에 드는 네트워크가 있을 때 409 `zone_in_use`로 거절하고 `details.networks`에 그 수를 담아야 한다(SHALL).

#### Scenario: 네트워크가 하나 있다

- **GIVEN** 영역 `lan`(브리지 `vmbr0`)에 드는 네트워크 `office`(브리지 `vmbr0`, VLAN 120)가 있다
- **WHEN** 관리자가 `lan`을 지운다
- **THEN** 409 `zone_in_use`이고 `details.networks`는 1이다

#### Scenario: 빈 영역

- **GIVEN** `overlay` 영역에 네트워크가 없다
- **WHEN** 관리자가 그 영역을 지운다
- **THEN** 204이고 그 뒤 `GET /network-zones/{key}`는 404다

#### Scenario: 읽은 뒤 바뀐 영역을 지운다

- **WHEN** `If-Match`의 판이 지금 영역의 `revision`과 다른 채로 네트워크가 없는 영역을 지운다
- **THEN** 412 `revision_mismatch`이고 영역은 그대로다
- **AND** 그 영역에 네트워크가 있으면 판을 보기 전에 409 `zone_in_use`다

### Requirement: 네트워크의 영역은 뒷받침 칸에서 셈한다

API와 CLI와 웹은 네트워크가 드는 영역을 네트워크 스펙의 칸으로 정해, `bridge`가 있으면 그 브리지의 영역, `vxlan.evpn`이 참이면 `evpn` 영역, 나머지 `vxlan`은 `vxlan` 영역, `sdn`에 공급자가 있으면 그
physnet의 영역, 없으면 `overlay` 영역으로 보아야 한다(SHALL).

#### Scenario: 네트워크마다의 영역

- **WHEN** 네트워크 스펙이 `{"bridge": "vmbr0", "vlan": 10}`, `{"vxlan": {"vni": 7}, "mtu": 1400}`, `{"sdn": {}}`,
  `{"sdn": {"provider": {"physnet": "ext", "vlan": 100}}}`이다
- **THEN** 차례로 브리지 `vmbr0`, `vxlan`, `overlay`, physnet `ext`의 영역에 든다

#### Scenario: 영역 없이 만든 네트워크

- **GIVEN** 네트워크를 `zone` 없이 뒷받침 칸으로 만들었다
- **WHEN** 같은 뒷받침의 영역을 나중에 만든다
- **THEN** 네트워크를 바꾸지 않아도 그 영역의 `networks`에 세어진다

### Requirement: 영역의 MTU와 태그 범위는 새 네트워크에 적용한다

API는 영역의 `mtu`를 새 네트워크의 기본값으로 쓰고, VNI 자동 선택에 `tags`를 적용하며 EVPN에서는 직접 지정한 VNI도 범위 안에서만 허용해야 한다(SHALL).

#### Scenario: 요청이 MTU를 준다

- **GIVEN** `vxlan` 영역 `vx`의 `mtu`는 1400이고 `tags`는 1000~1001이다
- **WHEN** 네트워크 하나는 `mtu` 없이, 다른 하나는 `mtu` 1300을 주어 `vx`에 만든다
- **THEN** 앞의 것의 `mtu`는 1400, 뒤의 것은 1300이다

#### Scenario: 범위 밖의 태그를 직접 준다

- **WHEN** 위의 일반 VXLAN 영역에 `"tag": 5`로 네트워크를 만든다
- **THEN** 201이고 VNI는 5다

#### Scenario: EVPN에서 범위 밖의 번호를 준다

- **WHEN** 100~101로 제한된 EVPN 영역에 VNI 500을 지정한다
- **THEN** 400 `vni_not_allowed`로 거절한다
- **AND** 100을 이미 쓰는 중에 범위를 101~199로 바꾸는 것도 409 `zone_in_use`로 거절한다

#### Scenario: VXLAN 태그 범위에 빈 번호가 없다

- **GIVEN** 영역의 `tags`가 101~101이고 VNI 101이 이미 쓰인다
- **WHEN** 네트워크에 줄 기본 VNI를 고른다
- **THEN** 범위 밖의 102로 넘어가지 않고 빈 번호가 없다고 판단한다

#### Scenario: 영역을 바꾼다

- **GIVEN** `vx`에 `mtu` 1400인 네트워크가 있다
- **WHEN** 관리자가 `vx`의 `mtu`를 9000으로 바꾼다
- **THEN** 그 네트워크의 `mtu`는 1400 그대로다

### Requirement: 조회는 영역마다 네트워크 수와 준비된 노드 수를 붙인다

API는 `GET /network-zones`와 `GET /network-zones/{key}`와 영역을 만들고 바꾼 답에 그 영역의 네트워크 수 `networks`(부른 사람이 볼 수 없는 것도 센다), 위트니스가 아닌 노드 수
`nodes_total`, 그 가운데 영역을 실을 수 있는 노드 수 `nodes_ready`를 붙여야 한다(SHALL).

#### Scenario: 브리지 영역

- **GIVEN** 노드 `n1`·`n2`에 브리지 `vmbr0`가 있고 `n3`에는 없으며 위트니스에도 `vmbr0`가 있고, `vmbr0`를 쓰는 네트워크가 둘이다
- **WHEN** 브리지 `vmbr0`의 영역을 본다
- **THEN** `networks`는 2, `nodes_ready`는 2, `nodes_total`은 3이다

#### Scenario: 다른 종류의 준비된 노드

- **WHEN** `vxlan` 또는 `evpn`, `overlay`, `physnet` 영역을 본다
- **THEN** `nodes_ready`는 차례로 노드 사이 주소 `status.underlay`가 있는 노드, chassis가 `ready`인 노드, 그 physnet이 준비된 노드의 수다

#### Scenario: 저장하지 않는다

- **WHEN** 노드의 브리지나 네트워크가 바뀐 뒤 영역을 다시 본다
- **THEN** 영역을 바꾸지 않아도 새 수가 나온다(영역의 `status`는 비어 있다)

#### Scenario: 열쇠는 id나 이름이다

- **WHEN** 영역 `lan`을 `GET /network-zones/lan`으로, 그리고 그 영역의 id로 읽는다
- **THEN** 같은 영역이 나온다
- **AND** 없는 이름이나 id로 읽거나 바꾸거나 지우면 404 `not_found`다

### Requirement: 쓸 수 없는 영역은 까닭을 보인다

API는 영역에 지금 네트워크를 만들 수 있는지를 `usable`로 답하고, 만들 수 없을 때만 `reason`에 `bridge_missing`(그 브리지가 있는 노드가 없음), `sdn_not_ready`(SDN이 준비되지 않은 `overlay`·`physnet`),
`physnet_missing`(SDN은 준비됐지만 그 physnet이 준비된 노드가 없음)을 담아야 한다(SHALL).

#### Scenario: 브리지가 없다

- **WHEN** 어느 노드에도 없는 브리지 `vmbr9`로 영역을 만든다
- **THEN** 201이고 `usable`은 거짓, `reason`은 `bridge_missing`이다

#### Scenario: SDN이 없다

- **GIVEN** SDN을 세우지 않았다
- **WHEN** `overlay` 영역을 만든다
- **THEN** 201이고 `usable`은 거짓, `reason`은 `sdn_not_ready`다

#### Scenario: 일부 노드에만 있다

- **GIVEN** 노드 셋 가운데 둘에만 브리지 `vmbr0`가 있다
- **WHEN** 그 영역을 본다
- **THEN** `usable`은 참이고 `reason`은 없다

#### Scenario: 일반 VXLAN과 EVPN은 늘 쓸 수 있다

- **GIVEN** `status.underlay`가 있는 노드가 하나도 없다
- **WHEN** `vxlan`이나 `evpn` 영역을 본다
- **THEN** `nodes_ready`는 0이지만 `usable`은 참이다

### Requirement: 브리지 영역은 VLAN 인식을 보인다

API는 `bridge` 영역에만 `vlan_aware`를 붙여, 그 브리지가 있는 노드가 하나 이상이고 그 노드들의 브리지가 모두 VLAN 인식(`vlan_filtering`)일 때만 참으로 답해야 한다(SHALL).

#### Scenario: 한 노드의 브리지만 VLAN 인식이 꺼졌다

- **GIVEN** `n1`의 `vmbr0`는 VLAN 인식이고 `n2`의 `vmbr0`는 아니다
- **WHEN** 그 영역을 본다
- **THEN** `vlan_aware`는 거짓이고 `usable`은 참이다

#### Scenario: 다른 종류

- **WHEN** `vxlan` 영역을 본다
- **THEN** 답에 `vlan_aware` 칸이 없다

### Requirement: 영역은 루트의 읽기 권한이나 공간 구성원이면 본다

API는 루트의 `system.read`가 있거나 공간의 구성원인 사용자에게만 `GET /network-zones`와 `GET /network-zones/{key}`를 답하고 그 밖의 사용자는 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 보기 역할

- **GIVEN** 전역 역할이 `viewer`인 사용자가 있다
- **WHEN** 그 사용자가 영역 목록과 영역 하나를 부른다
- **THEN** 둘 다 200이다

#### Scenario: 공간의 구성원

- **GIVEN** 사용자가 루트의 `system.read` 없이 어느 공간의 구성원이다
- **WHEN** 영역 목록을 부른다
- **THEN** 200이다(네트워크를 만들 때 영역을 고른다)

#### Scenario: 둘 다 아니다

- **WHEN** 루트의 `system.read`도 없고 공간의 구성원도 아닌 사용자가 영역 목록을 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 영역의 쓰기는 루트 관리자만 한다

API는 `/network-zones`의 만들기·바꾸기·지우기에서 루트의 `cluster.admin`이 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 운영자 역할

- **GIVEN** 전역 역할이 `operator`인 사용자가 있다
- **WHEN** 그 사용자가 `vxlan` 영역을 만들거나 영역 `ovl`을 지운다
- **THEN** 둘 다 403이다

#### Scenario: 폴더의 네트워크 권한만 있다

- **GIVEN** 사용자가 폴더의 `network.config`만 가졌다
- **WHEN** 영역을 만든다
- **THEN** 403 `forbidden`이다

### Requirement: 모든 노드가 기능을 알릴 때만 영역을 쓴다

API는 기능 `network-zones`를 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 `/network-zones`의 만들기·바꾸기·지우기와 영역으로 네트워크 만들기를 권한, 영역의 이름과 값(MTU·태그 범위·브리지 이름),
영역이 있는지를 보기 전에 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만든다

- **GIVEN** 롤링 업그레이드 중이라 `network-zones`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `vxlan` 영역을 만들거나 `{"name": "n", "zone": "vx"}`로 네트워크를 만든다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 읽는다

- **WHEN** 같은 때에 `GET /network-zones`를 부른다
- **THEN** 200이다

#### Scenario: 본문의 꼴과 네트워크 이름은 먼저 본다

- **WHEN** 같은 때에 `backing`이 `{"kind": "evpn"}`인 영역을 만들거나, `{"name": "Rack_LAN", "zone": "vx"}`로 네트워크를 만든다
- **THEN** 둘 다 409가 아니라 400 `invalid_request`다

### Requirement: 리더가 빠진 영역을 만든다

리더는 모든 노드가 기능 `network-zones`를 알리는 동안 30초마다 네트워크의 뒷받침 가운데 EVPN을 제외하고 영역이 없는 것마다 설명이 `created automatically for existing networks`이고 `mtu`와 `tags`가 없는
영역을 하나씩 만들어야 한다(SHALL).

#### Scenario: 업그레이드한 클러스터

- **GIVEN** 영역이 생기기 전에 만든 네트워크 `lan`(브리지 `vmbr0`), `dmz`(브리지 `vmbr0`, VLAN 20), `iso`(VNI 5), `wan`(physnet `ext`)이 있다
- **WHEN** 리더가 한 번 돈다
- **THEN** 브리지 `vmbr0`, `vxlan`, physnet `ext`의 영역이 하나씩 생기고 네트워크는 그대로다
- **AND** 다시 돌아도 더 만들지 않는다
- **AND** EVPN은 자동으로 만든 스펙에 필수 설정과 VNI 범위가 없어 검증에서 빠진다

#### Scenario: 옛 노드가 남았다

- **GIVEN** `network-zones`를 알리지 않은 노드가 있다
- **WHEN** 영역이 없는 브리지 `vmbr7`의 네트워크가 있는 채로 리더가 돈다
- **THEN** 영역을 만들지 않는다

#### Scenario: 만들지 못했다

- **WHEN** 다른 쓰기가 먼저 같은 뒷받침의 영역을 만들어 저장소가 거절한다
- **THEN** 리더는 오류를 알리지 않고 다음 차례에 다시 본다

#### Scenario: 네트워크가 모두 없어졌다

- **GIVEN** 저절로 만든 영역 `bridge-vmbr0`의 네트워크를 모두 지웠다
- **WHEN** 리더가 다음 차례에 돈다
- **THEN** 영역은 `networks` 0으로 남고, 관리자가 지워야 없어진다

### Requirement: 저절로 만든 영역의 이름은 뒷받침에서 정한다

리더는 저절로 만드는 영역의 이름을 `bridge-<브리지>`, `vxlan`, `overlay`, `physnet-<physnet>`으로 하되 대문자는 소문자로, 영문·숫자·`-` 밖의 글자는 `-`로 바꾸고 끝의 `-`를 떼며, 다른 영역이 쓰는
이름이면 `-2`, `-3`을 차례로 붙여야 한다(SHALL).

#### Scenario: 이름 규칙 밖의 브리지

- **WHEN** 네트워크의 브리지가 `br.LAN_10`이다
- **THEN** 영역 이름은 `bridge-br-lan-10`이다

#### Scenario: 이름이 쓰였다

- **GIVEN** 브리지 `br9`의 영역이 이름 `vxlan`을 쓴다
- **WHEN** 리더가 VXLAN 네트워크의 영역을 만든다
- **THEN** 이름은 `vxlan-2`다

### Requirement: SDN이 준비되면 오버레이 영역을 만든다

리더는 SDN이 준비된 동안 `overlay` 영역이 없으면 그 뒷받침의 네트워크가 없어도 `overlay` 영역을 만들어야 한다(SHALL).

#### Scenario: SDN이 막 준비됐다

- **GIVEN** SDN의 단계가 `ready`이고 중앙이 하나 이상이며, 오버레이 네트워크도 `overlay` 영역도 없다
- **WHEN** 리더가 한 번 돈다
- **THEN** 영역 `overlay`가 생긴다

#### Scenario: 관리자가 지웠다

- **GIVEN** SDN이 준비됐고 관리자가 네트워크 없는 `overlay` 영역을 지웠다
- **WHEN** 리더가 다음 차례에 돈다
- **THEN** 이름 `overlay`, 자동 설명, `mtu` 없음으로 다시 생긴다

### Requirement: 영역의 바뀜을 감사에 남긴다

API는 `/network-zones`의 만들기·바꾸기·지우기의 감사 줄에 한 일과 영역 이름을 `detail`로 적고, 리더는 저절로 만든 영역마다 `action`이 `network-zone.auto`인 시스템 줄을 남겨야 한다(SHALL).

#### Scenario: 관리자가 만든다

- **WHEN** 관리자가 브리지 `vmbr0`의 영역 `lan`을 만들고 바꾸고 지운다
- **THEN** `detail`은 차례로 `network_zone.create lan (bridge/vmbr0)`, `network_zone.update lan`, `network_zone.delete lan`이다

#### Scenario: 리더가 만든다

- **WHEN** 리더가 브리지 `vmbr0`의 영역을 만든다
- **THEN** `target`은 `{"kind": "network-zones", "key": "bridge-vmbr0"}`, `detail`은 `zone bridge-vmbr0 created for backing bridge/vmbr0`이고 사용자는 없다

### Requirement: CLI는 뒷받침 하나를 받고 보내기 전에 검사한다

CLI의 `zone create`는 `--bridge`, `--vxlan`, `--evpn-asn`, `--overlay`, `--physnet` 가운데 꼭 하나를 요구하고, API와 같은 자료형 규칙으로 스펙을 검사해 어긋나면 요청을 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 브리지 영역

- **WHEN** `zone create lan --bridge vmbr0 --tags 100-199`를 부른다
- **THEN** 요청의 스펙은 `{"backing": {"kind": "bridge", "bridge": "vmbr0"}, "tags": {"start": 100, "end": 199}}`다

#### Scenario: 받지 않는 인자

- **WHEN** 뒷받침을 주지 않거나, `--vxlan --overlay`처럼 둘을 주거나, `--tags 5`처럼 범위가 아닌 값을 준다
- **THEN** 인자 오류로 끝난다

#### Scenario: 종류에 맞지 않는 값

- **WHEN** `--bridge vmbr0 --mtu 1400`이나 `--overlay --tags 1-10`이나 `--vxlan --tags 10-5`를 준다
- **THEN** 요청을 보내지 않고 까닭과 함께 실패한다

### Requirement: CLI의 바꾸기는 준 값만 바꾼다

CLI의 `zone update`는 `--mtu`·`--no-mtu`·`--tags`·`--no-tags`·`--description`·`--evpn-asn`·`--neighbor`·`--vtep` 가운데 하나 이상을 요구하고, 읽은 영역에서 준 값만 바꾼 스펙과 읽은 레이블을 그 판의 `If-Match`로 보내야 한다(SHALL).

#### Scenario: MTU를 빼고 범위를 바꾼다

- **GIVEN** `vxlan` 영역의 설명은 `old`, `mtu`는 1400, `tags`는 1~99다
- **WHEN** `zone update z --no-mtu --tags 100-200 --description ""`를 부른다
- **THEN** 보내는 스펙은 `{"backing": {"kind": "vxlan"}, "tags": {"start": 100, "end": 200}}`다

#### Scenario: 바꿀 것이 없다

- **WHEN** `zone update z`만 부르거나 `--mtu 1400 --no-mtu`를 함께 준다
- **THEN** 인자 오류로 끝난다

### Requirement: CLI의 목록은 쓸 수 없는 까닭을 한 줄에 보인다

CLI의 `zone list`는 영역마다 이름, 종류, 뒷받침 이름(없으면 `-`), 네트워크 수, 준비된 노드 `n/m`, 쓸 수 있으면 `yes`이고 아니면 `no (<까닭>)`을 한 줄로 보여야 한다(SHALL).

#### Scenario: 두 영역

- **GIVEN** 브리지 `vmbr0` 영역은 네트워크 둘에 노드 셋 가운데 둘이 준비됐고, `overlay` 영역은 SDN이 준비되지 않았다
- **WHEN** `zone list`를 부른다
- **THEN** 두 줄은 `bridge-vmbr0 bridge vmbr0 2 2/3 yes`와 `overlay overlay - 0 0/3 no (sdn_not_ready)`다

#### Scenario: 하나 보기와 지우기

- **WHEN** `zone show vxlan`과 `zone delete lan`을 부른다
- **THEN** `zone show`는 셈한 칸을 담은 JSON을 찍고, `zone delete`는 지운 뒤 `zone lan deleted`를 찍는다

### Requirement: 웹의 영역 탭은 네트워크가 있는 영역의 지우기를 막는다

웹 화면은 네트워크 화면의 영역 탭(`/networks?tab=zones`)에 영역의 종류·뒷받침·네트워크 수·노드 준비·상태를 보이고, 만들기와 지우기는 루트의 `cluster.admin`이 있는 사용자에게만 보이며, 네트워크가 있는 영역의
지우기를 까닭과 함께 막아야 한다(SHALL).

#### Scenario: 네트워크가 있는 브리지 영역

- **GIVEN** 관리자가 보는 영역 `bridge-vmbr0`에 네트워크가 하나 있고, 브리지가 있는 노드의 VLAN 인식이 꺼져 `vlan_aware`가 거짓이다
- **WHEN** 영역 탭에서 그 줄의 메뉴를 연다
- **THEN** 지우기는 눌리지 않고 네트워크를 먼저 지우라는 까닭이 보인다
- **AND** 노드 준비 칸에 VLAN 인식이 꺼진 노드가 있다는 글이 함께 보인다

#### Scenario: 서버가 막았다

- **GIVEN** 화면이 읽은 네트워크 수가 0이지만 그 사이 네트워크가 생겼다
- **WHEN** 영역 서랍(`?zone=bridge-vmbr0`)에서 지우기를 확인한다
- **THEN** 409 `zone_in_use`를 확인 창에 번역해 보인다

#### Scenario: 영역 서랍

- **GIVEN** 영역 `bridge-vmbr0`의 `networks`는 3이고 사용자가 볼 수 있는 것은 `lan` 하나다
- **WHEN** 그 영역의 서랍을 연다
- **THEN** 설명·MTU·태그 범위와 노드 준비가 보이고, `lan`은 `/networks?network=lan`으로 가는 링크이며, 볼 수 없는 네트워크가 2개라고 따로 알린다
- **AND** 까닭이 `sdn_not_ready`인 영역의 서랍에는 `/sdn`으로 가는 링크가 있다
- **AND** 영역을 바꾸는 칸이나 단추는 없다(설명·`mtu`·`tags`·`evpn`은 API·CLI·선언형으로 바꾼다)

#### Scenario: 열어 둔 화면

- **GIVEN** 영역 탭을 열어 두었다
- **WHEN** 영역이나 네트워크가 바뀐다
- **THEN** 화면은 영역 목록을 다시 읽는다
- **AND** 노드만 바뀌었을 때는 다시 읽지 않아 노드 준비 수와 상태가 앞의 값으로 남는다

### Requirement: 웹의 영역 만들기는 만들 수 없는 종류를 막는다

웹 화면의 영역 만들기는 이미 있는 `vxlan`·`evpn`·`overlay` 종류와, SDN을 읽었는데 준비되지 않았을 때의 `overlay`·`physnet` 종류를 까닭과 함께 막고, 뒷받침은 노드가 알린 브리지와 physnet에서 고르거나
직접 적게 하며, 알린 것마다 그것이 있는 노드 수를 보여야 한다(SHALL).

#### Scenario: VXLAN 영역이 있고 SDN이 없다

- **GIVEN** `vxlan` 영역이 있고, 노드 둘 가운데 하나에는 브리지 `vmbr0`, 다른 하나에는 `vmbr1`이 있으며 SDN이 준비되지 않았다
- **WHEN** 관리자가 영역 만들기를 연다
- **THEN** VXLAN은 이미 있는 영역의 이름과 함께 막히고, 오버레이와 물리망은 SDN이 준비되지 않았다는 까닭으로 막히며 `/sdn`으로 가는 링크가 있다
- **AND** 브리지 `vmbr1`에는 노드 둘 가운데 하나에 있다는 글이 붙는다

#### Scenario: 이름을 고치지 않는다

- **WHEN** 브리지 `vmbr0`를 고르고 이름을 고치지 않은 채 만든다
- **THEN** 요청은 `{"name": "bridge-vmbr0", "spec": {"backing": {"kind": "bridge", "bridge": "vmbr0"}}}`다

#### Scenario: 이미 쓰인 뒷받침과 이름

- **GIVEN** 브리지 `vmbr0`의 영역 `lan`이 있다
- **WHEN** 관리자가 브리지로 `vmbr0`를 고르거나 이름을 `lan`으로 적는다
- **THEN** 그 칸에 오류가 붙고 요청을 보내지 않는다
- **AND** 노드가 알리지 않은 `vmbr9`는 직접 적어 만들 수 있다

### Requirement: 선언형 적용은 영역을 네트워크보다 먼저 맞춘다

API는 선언형 적용에서 종류 `NetworkZone`의 문서를 `Network` 문서보다 먼저 적용하고, 문서가 선언한 칸만 지금 값에 얹은 스펙을 `/network-zones`와 같은 값 검사로 저장해야 한다(SHALL).

#### Scenario: 영역과 네트워크를 함께 적용한다

- **GIVEN** 문서 묶음에 브리지 `vmbr0`의 `Network` `office`가 앞에, 그 브리지의 `NetworkZone` `lan`이 뒤에 있다
- **WHEN** `POST /apply?dry_run=true`로 계획을 본다
- **THEN** `NetworkZone`의 단계가 `Network`의 단계보다 앞이다
- **AND** 적용 묶음에서 둘을 함께 빼고 `prune`으로 적용하면 네트워크를 영역보다 먼저 지운다

#### Scenario: 선언하지 않은 칸

- **GIVEN** `vxlan` 영역 `vx`의 `mtu`는 1400이다
- **WHEN** 묶음 없이 `spec`이 `{"backing": {"kind": "vxlan"}, "description": "new"}`인 문서를 적용한다
- **THEN** 설명만 바뀌고 `mtu`는 1400으로 남는다(`PUT /network-zones/{key}`는 비운다)
- **AND** 문서에 `"mtu": null`을 적으면 `mtu`를 비운다

#### Scenario: 꼴과 값이 틀린 문서

- **WHEN** 문서의 `backing`이 `{"kind": "vlan"}`이다
- **THEN** 요청 전체가 400 `manifest_invalid`다
- **AND** 꼴은 맞지만 새 브리지 영역에 `mtu`를 주거나 새 EVPN 영역에서 `evpn` 설정을 빠뜨린 문서는 그 단계가 `invalid_request` 문제로 막히고, 적용은 409 `plan_blocked`로 아무것도 바꾸지 않는다

#### Scenario: 뒷받침을 바꾼 문서

- **GIVEN** 영역 `lan`의 뒷받침이 브리지 `vmbr0`다
- **WHEN** 관리자가 뒷받침을 브리지 `vmbr1`로 바꾼 `lan` 문서를 적용한다
- **THEN** 계획은 `update`로 지나고 Task `apply`가 그 단계에서 `zone_immutable`로 실패하며 영역은 그대로다

### Requirement: Terraform은 뒷받침이 바뀌면 영역을 새로 만든다

Terraform 공급자는 자원 `orbivisor_network_zone`을 매니페스트 종류 `NetworkZone`으로 적용하면서, 필수 칸 `backing`이 바뀌면 자원을 지우고 새로 만들고 `description`·`mtu`·`tags`는 그 자리에서 바꿔야 한다(SHALL).

#### Scenario: 칸의 성질

- **WHEN** 공급자의 스키마를 읽는다
- **THEN** `backing`은 필수이고 바뀌면 새로 만드는 칸이며, `description`·`mtu`·`tags`는 선택이고 그 자리에서 바뀐다

#### Scenario: 네트워크가 있는 영역의 뒷받침

- **GIVEN** 영역에 네트워크가 있다
- **WHEN** 설정의 `backing`을 바꿔 적용한다
- **THEN** `terraform plan`은 서버의 미리 확인 없이 바꿔 만들기로 보이고, 적용은 지우기의 409 `zone_in_use`로 실패하며 영역은 그대로다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 영역의 뒷받침은 다섯 종류 가운데 하나다 | `crates/orbivisor-types/src/network_zone.rs::ZoneBacking` `crates/orbivisor-api/src/network_zones.rs::create_network_zone` `crates/orbivisor-api/src/error.rs::Json` `crates/orbivisor-api/src/network_zones.rs::check_fabric` `crates/orbivisor-types/src/network_zone.rs::NetworkZoneSpec::validate` | `crates/orbivisor-types/src/network_zone.rs::round_trips_the_four_kinds_without_empty_fields` `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` `crates/orbivisor-api/tests/evpn_zone.rs::evpn_needs_every_node` | 시험 |
| 뒷받침 하나에 영역은 하나다 | `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::key` `crates/orbivisor-api/src/network_zones.rs::create_network_zone` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` `crates/orbivisor-cluster/src/folders.rs::zone_backings_and_vnis_are_exclusive` | 시험 |
| 영역의 이름과 칸을 검사한다 | `crates/orbivisor-types/src/network_zone.rs::NetworkZoneSpec::validate` `crates/orbivisor-types/src/network.rs::check_bridge` `crates/orbivisor-types/src/sdn.rs::valid_physnet` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-types/src/network_zone.rs::validates_zones` `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 뒷받침은 만든 뒤 바꿀 수 없다 | `crates/orbivisor-api/src/network_zones.rs::update_network_zone` | `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 바꾸기는 레이블과 스펙을 통째로 바꾼다 | `crates/orbivisor-api/src/network_zones.rs::update_network_zone` `crates/orbivisor-api/src/resources.rs::UpdateRequest` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 네트워크가 있는 영역은 지우지 않는다 | `crates/orbivisor-api/src/network_zones.rs::delete_network_zone` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 네트워크의 영역은 뒷받침 칸에서 셈한다 | `crates/orbivisor-types/src/network_zone.rs::NetworkSpec::zone_backing` `crates/orbivisor-types/src/network_zone.rs::NetworkSpec::zone_key` `crates/orbivisorctl/src/zone.rs::zone_of` `web/src/networks/zones.ts::zoneKeyOf` | `crates/orbivisor-types/src/network_zone.rs::networks_know_their_zone` `crates/orbivisorctl/src/zone.rs::list_rows_show_backing_and_usability` `web/src/networks/create/network.test.ts` | 시험 |
| 영역의 MTU와 태그 범위는 새 네트워크에 적용한다 | `crates/orbivisor-api/src/network_zones.rs::expand` `crates/orbivisor-api/src/network_zones.rs::update_network_zone` `crates/orbivisor-api/src/network_zones.rs::next_free_vni` `crates/orbivisor-api/src/network_zones.rs::check_evpn_network` `crates/orbivisor-api/src/network_zones.rs::check_fabric` | `crates/orbivisor-api/tests/network_zones.rs::networks_are_created_in_zones` `crates/orbivisor-api/src/network_zones.rs::picks_the_lowest_free_vni_in_the_range` `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` | 시험 |
| 조회는 영역마다 네트워크 수와 준비된 노드 수를 붙인다 | `crates/orbivisor-api/src/network_zones.rs::view` `crates/orbivisor-api/src/network_zones.rs::list_network_zones` `crates/orbivisor-api/src/network_zones.rs::get_network_zone` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/src/network_zones.rs::views_count_networks_and_ready_nodes` `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 쓸 수 없는 영역은 까닭을 보인다 | `crates/orbivisor-api/src/network_zones.rs::view` `crates/orbivisor-api/src/network_zones.rs::ZoneUnusable` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/src/network_zones.rs::views_count_networks_and_ready_nodes` `crates/orbivisor-api/tests/network_zones.rs::networks_are_created_in_zones` | 시험 |
| 브리지 영역은 VLAN 인식을 보인다 | `crates/orbivisor-api/src/network_zones.rs::view` | `crates/orbivisor-api/src/network_zones.rs::views_count_networks_and_ready_nodes` | 시험 |
| 영역은 루트의 읽기 권한이나 공간 구성원이면 본다 | `crates/orbivisor-api/src/network_zones.rs::list_network_zones` `crates/orbivisor-api/src/network_zones.rs::get_network_zone` `crates/orbivisor-api/src/authz/mod.rs::require_root_or_member` | — | 코드 |
| 영역의 쓰기는 루트 관리자만 한다 | `crates/orbivisor-api/src/network_zones.rs::require_writer` `crates/orbivisor-api/src/authz/mod.rs::require_root` | `crates/orbivisor-api/tests/network_zones.rs::zones_crud_permissions_and_views` | 시험 |
| 모든 노드가 기능을 알릴 때만 영역을 쓴다 | `crates/orbivisor-api/src/network_zones.rs::require_writer` `crates/orbivisor-api/src/network_zones.rs::expand` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::NETWORK_ZONES` `crates/orbivisor-api/src/error.rs::Json` `crates/orbivisor-api/src/resources.rs::create_network` | `crates/orbivisor-api/tests/network_zones.rs::mixed_versions_refuse_zones_and_kernel_subnets` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 리더가 빠진 영역을 만든다 | `crates/orbivisor-api/src/zone_keeper.rs::ZoneTicker::tick_once` `crates/orbivisor-api/src/zone_keeper.rs::ZONE_KEEPER_INTERVAL` `crates/orbivisor-api/src/zone_keeper.rs::AUTO_DESCRIPTION` | `crates/orbivisor-api/tests/network_zones.rs::the_keeper_makes_zones_for_existing_networks` | 시험 |
| 저절로 만든 영역의 이름은 뒷받침에서 정한다 | `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::auto_name` `crates/orbivisor-api/src/zone_keeper.rs::free_name` | `crates/orbivisor-types/src/network_zone.rs::keys_and_auto_names` `crates/orbivisor-api/src/zone_keeper.rs::names_get_a_suffix_when_taken` `crates/orbivisor-api/tests/network_zones.rs::the_keeper_makes_zones_for_existing_networks` | 시험 |
| SDN이 준비되면 오버레이 영역을 만든다 | `crates/orbivisor-api/src/zone_keeper.rs::ZoneTicker::tick_once` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/tests/network_zones.rs::the_keeper_makes_zones_for_existing_networks` | 시험 |
| 영역의 바뀜을 감사에 남긴다 | `crates/orbivisor-api/src/network_zones.rs::create_network_zone` `crates/orbivisor-api/src/network_zones.rs::update_network_zone` `crates/orbivisor-api/src/network_zones.rs::delete_network_zone` `crates/orbivisor-api/src/zone_keeper.rs::ZoneTicker::tick_once` `crates/orbivisor-api/src/audit.rs::system_entry` | — | 코드 |
| CLI는 뒷받침 하나를 받고 보내기 전에 검사한다 | `crates/orbivisorctl/src/zone.rs::ZoneCreate` `crates/orbivisorctl/src/zone.rs::create_spec` `crates/orbivisorctl/src/zone.rs::parse_tags` | `crates/orbivisorctl/src/zone.rs::create_parsing_and_spec` | 시험 |
| CLI의 바꾸기는 준 값만 바꾼다 | `crates/orbivisorctl/src/zone.rs::ZoneUpdate` `crates/orbivisorctl/src/zone.rs::update_spec` `crates/orbivisorctl/src/gpu.rs::put_spec_at` | `crates/orbivisorctl/src/zone.rs::update_changes_given_values` | 시험 |
| CLI의 목록은 쓸 수 없는 까닭을 한 줄에 보인다 | `crates/orbivisorctl/src/zone.rs::row` `crates/orbivisorctl/src/zone.rs::zone` | `crates/orbivisorctl/src/zone.rs::list_rows_show_backing_and_usability` | 시험 |
| 웹의 영역 탭은 네트워크가 있는 영역의 지우기를 막는다 | `web/src/networks/zones/ZonesTab.tsx::ZonesTab` `web/src/networks/zones/ZonesTab.tsx::ZoneSheet` `web/src/networks/NetworksPage.tsx::NetworksPage` `web/src/api/live.ts` | `web/src/networks/NetworksPage.test.tsx` | 시험 |
| 웹의 영역 만들기는 만들 수 없는 종류를 막는다 | `web/src/networks/zones/ZoneCreate.tsx::zoneErrors` `web/src/networks/zones/ZoneCreate.tsx::KindCards` `web/src/networks/zones/ZoneCreate.tsx::BackingPicker` `web/src/networks/zones/ZoneCreate.tsx::zoneRequest` | `web/src/networks/NetworksPage.test.tsx` `web/e2e/create.spec.ts` | 시험 (실기 미확인) |
| 선언형 적용은 영역을 네트워크보다 먼저 맞춘다 | `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::NetworkZoneAdapter` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/plan.rs::order` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/diff.rs::overlay` `crates/orbivisor-api/src/declarative/apply.rs::run_step` | — | 코드 |
| Terraform은 뒷받침이 바뀌면 영역을 새로 만든다 | `terraform/internal/resources/kinds.go::KindByType` `terraform/internal/resources/resource.go::Schema` `terraform/internal/resources/resource.go::ModifyPlan` `terraform/internal/resources/resource.go::Delete` `terraform/internal/client/client.go::DeleteManifest` | `terraform/internal/resources/network_zone_test.go::TestNetworkZoneKind` | 시험 |

## 확인 메모

- **EVPN 영역**: 계획 185에서 `evpn`을 더했다. 안내서 "영역 다섯"의 MTU 설명과 달리 EVPN에도 MTU를 줄 수 있다(대장 `D-1434`). EVPN의 준비 수·사용 가능 판정과 자동 생성 제외는 코드로 확인했다. 이웃과 VTEP 및 세션은 `evpn-zones`에서 다룬다.

- **계보**: 설계 `docs/superpowers/specs/2026-12-15-network-zones-design.md`와 계획 107이 영역·자동 만들기·영역으로 네트워크 만들기를 함께 만들었다. 계획의 실행 기록은 설계 뒤에 정한 것(공간 구성원의
  읽기, `zone_backing_in_use`, `PUT`의 통째 꼴, 영어 자동 설명, `usable`에 기능을 넣지 않은 것)을 적었다. 뒤 계획이 영역의 규칙을 고친 것은 찾지 못했다.
- **계획 183**: `docs/superpowers/specs/2026-12-29-plan183-port-mirror-design.md` §3에 따라 영역에서 번호를 고를 때 저장된 미러링도 센다. 네트워크를 만드는 쪽은 `networks`, 미러링을 만드는 쪽은 `port-mirroring`이 다룬다.
- **실기 확인**: 계획 107의 실험실 기록은 업그레이드한 두 노드에서 `bridge-vmbr0`와 `overlay` 영역이 저절로 생기는 것, `vxlan` 영역을 만들어 VNI를 저절로 고르는 것을 확인했다고 적었다.
- **실기 미확인의 까닭**: `docs/superpowers/plans/2026-12-15-plan107-network-zones.md`의 "실험실" 절이 웹 화면의 눈 확인을 "못 본 것"으로 적었고, "107-4" 절도 화면을 직접 보지 못했다고 적었다.
  영역 보기 화면은 계획 110이 실험실에서 찍었다(`docs/superpowers/plans/2026-12-16-plan110-ux.md` "실험실 배포"). 그래서 영역 만들기 화면에만 (실기 미확인)이 남는다.
- **문서와 코드의 차이**:
  - `NetworkZoneSpec.tags`의 API 설명, CLI `--tags` 도움말, Terraform 자원의 `tags` 설명 — 태그를 저절로 고를 범위이고 `bridge`·`physnet`은 VLAN이다 — 서버가 태그를 저절로 고르는 것은 `vxlan`과 `evpn`뿐이고, `bridge`·`physnet`에
    태그를 주지 않으면 태그 없는 네트워크가 된다. VLAN 범위는 웹의 검사만 쓴다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::expand`.
  - `docs/guide/network.md` "영역 다섯"의 MTU·태그 범위 — 범위 밖 태그를 직접 주는 것은 막지 않는다 — API는 EVPN만 범위 밖의 태그를 거절하며 웹은 다른 영역의 태그도 범위 안에서만 받는다. 앵커 — `web/src/networks/create/network.ts::networkErrors`.
  - `NetworkZoneView.vlan_aware`의 API 설명과 `docs/guide/network.md`의 "영역 화면의 셈" — 태그 네트워크를 만들 수 있는지다 — `vlan_aware`가 거짓이어도 API는 태그 네트워크를 만들어 준다. 그 네트워크의 VM은
    브리지가 VLAN 인식인 노드에만 놓이고, 그런 노드가 없으면 놓을 곳이 없다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::expand`, `crates/orbivisor-api/src/resources.rs::create_network`,
    `crates/orbivisor-api/src/scheduler.rs`.
  - `DELETE /network-zones/{key}`의 API 설명 — 저절로 만든 영역은 네트워크가 남아 있으면 리더가 다시 만든다 — 네트워크가 남은 영역은 지울 수 없고, 실제로 다시 생기는 것은 SDN이 준비된 동안 지운 `overlay` 영역이다. 앵커 —
    `crates/orbivisor-api/src/zone_keeper.rs::ZoneTicker::tick_once`.
  - `docs/guide/network.md` "영역 다섯" — 영역 이름의 규칙은 네트워크 이름 규칙과 같다 — 네트워크는 `user`를 더 막지만 영역은 막지 않는다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::create_network_zone`.
  - 계획 107 설계 §3(대장 `D-881`)은 웹과 서버의 셈이 같다고 적었다. 범위가 없으면 서버는 1부터 가장 작은 빈 VNI를, 웹은 네트워크가 쓰는 번호 다음(100 이상)을 제안한다. 범위가 있어도 서버만 미러링이 쓰는 번호를 뺀다(대장 `Q-1983`). `web/src/networks/zones.ts::suggestVni`, `crates/orbivisor-api/src/network_zones.rs::next_free_vni`.
  - 설계 §2.1·§2.3·§2.4 — 읽기는 `system.read`이고, 자동 영역의 설명은 "자동으로 만든 영역"이며, `overlay`·`physnet`의 `usable`은 기능 `sdn`·`sdn-routing`도 본다 — 공간의 구성원도 읽고, 설명은
    `created automatically for existing networks`이며, `usable`은 SDN이 준비됐는지만 본다(기능은 네트워크를 만들 때 409 `cluster_upgrading`으로 본다). 계획 107의 "107-2" 실행 기록이 셋을 바꿨다고 적었고 안내서도
    맞으므로 설계 문서만 낡았다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::view`, `crates/orbivisor-api/src/zone_keeper.rs::AUTO_DESCRIPTION`.
  - `POST /apply`의 API 설명과 선언형 설계(2026-11-25) §13 — 단계마다 그 종류의 지금 쓰기 권한을 보고 없으면 그 단계가 `blocked: forbidden`이다 — 영역의 단계는 쓰기 권한이 없어도 계획에서 막히지 않는다(아래 결함 의심
    둘). 앵커 — `crates/orbivisor-api/src/declarative/kinds/mod.rs::check_route`, `crates/orbivisor-api/src/authz_routes.rs::check`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 영역의 뒷받침은 다섯 종류 가운데 하나다: "모르는 종류와 칸"의 400(시험은 자료형이 풀리지 않는 것만 본다).
  - 뒷받침 하나에 영역은 하나다: "두 노드에서 동시에 만든다"의 409 코드(저장소의 거절만 시험이 있다).
  - 영역의 이름과 칸을 검사한다: "이름", "브리지 영역의 MTU"의 API 문구와 `br-int`·physnet·설명 길이의 HTTP 상태(자료형 시험만 있다).
  - 바꾸기는 레이블과 스펙을 통째로 바꾼다: "읽은 뒤 바뀌었다", "이름을 바꾸려 한다", 레이블.
  - 네트워크가 있는 영역은 지우지 않는다: "읽은 뒤 바뀐 영역을 지운다".
  - 네트워크의 영역은 뒷받침 칸에서 셈한다: "영역 없이 만든 네트워크"의 앞뒤 차례(지우기 시험이 저장된 네트워크를 세는 것은 본다).
  - 영역의 MTU와 태그 범위는 새 네트워크에 적용한다: "영역을 바꾼다".
  - 조회는 영역마다 네트워크 수와 준비된 노드 수를 붙인다: 볼 수 없는 네트워크도 세는 것, "저장하지 않는다", "열쇠는 id나 이름이다"의 id와 바꾸기·지우기의 404.
  - 쓸 수 없는 영역은 까닭을 보인다: "일반 VXLAN과 EVPN은 늘 쓸 수 있다"의 underlay가 없는 노드만 있는 때(시험은 노드가 없는 때를 본다).
  - 영역의 쓰기는 루트 관리자만 한다: "폴더의 네트워크 권한만 있다", 바꾸기의 403.
  - 모든 노드가 기능을 알릴 때만 영역을 쓴다: 바꾸기와 지우기, 권한보다 먼저 보는 차례, "본문의 꼴과 네트워크 이름은 먼저 본다". `rolling_upgrade_from_the_previous_build`는 앞 판이 이 기능을 모를 때만 단언한다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 두 만들기의 409는 API 시험이 따로 본다.
  - 리더가 빠진 영역을 만든다: 30초 간격, 리더가 아닌 노드는 만들지 않는 것, "만들지 못했다", "네트워크가 모두 없어졌다". 설명은 비어 있지 않은 것만 단언한다.
  - SDN이 준비되면 오버레이 영역을 만든다: "관리자가 지웠다".
  - CLI의 바꾸기는 준 값만 바꾼다: 레이블과 `If-Match`.
  - CLI의 목록은 쓸 수 없는 까닭을 한 줄에 보인다: "하나 보기와 지우기".
  - 웹의 영역 탭은 네트워크가 있는 영역의 지우기를 막는다: 관리자가 아닌 사용자에게 만들기와 지우기가 없는 것, "영역 서랍"의 네트워크 링크 말고 나머지, "열어 둔 화면".
  - 웹의 영역 만들기는 만들 수 없는 종류를 막는다: "이미 쓰인 뒷받침과 이름".
  - Terraform은 뒷받침이 바뀌면 영역을 새로 만든다: "네트워크가 있는 영역의 뒷받침", 매니페스트로 적용하는 것.
  - 근거가 `코드`인 셋(영역은 루트의 읽기 권한이나 공간 구성원이면 본다 · 영역의 바뀜을 감사에 남긴다 · 선언형 적용은 영역을 네트워크보다 먼저 맞춘다)은 시나리오 모두 코드로만 확인했다. 첫째의 "보기 역할"만
    `zones_crud_permissions_and_views`가 200을 단언한다.
- **다루지 않는 것**:
  - `POST /networks`의 영역 꼴(`zone`·`tag`를 뒷받침 칸으로 펼치기, 비어 있는 VNI 고르기, 400 `zone_with_backing`, 404 `zone_not_found`, 409 `zone_unusable`), 브리지·물리망 영역의 네트워크를 루트 관리자만 만드는 것, VNI의 겹침, CLI `network create --zone`과
    `network list`의 `ZONE` 열, 웹의 네트워크 만들기 — `networks`
  - 커널 네트워크의 서브넷과 내장 DHCP, 배치의 `kernel-dhcp` 조건 — `ipam-dhcp`. 네트워크를 다른 뒷받침으로 옮기기 — `network-migration`
  - 영역은 놓을 노드를 고르는 데 쓰이지 않는다. VM을 놓을 때 네트워크의 브리지와 VLAN 인식을 보는 것 — `placement-rules`, SDN chassis — `sdn-chassis`, SDN 세우기 — `sdn-setup`, 공급자 네트워크의 physnet — `sdn-gateway-nodes`.
    영역에 드는 네트워크를 쓰는 VM은 영역이 보지 않는다. VM이 쓰는 네트워크를 지우지 못하는 것 — `networks`
  - 노드의 physnet 설정(`node sdn`) — `sdn-gateway-nodes`
  - 구성원인지 셈하는 법 — `effective-permissions`. 범위가 좁은 토큰도 주인이 구성원이면 영역을 읽는 것 — 대장 `Q-776`
  - `network-zone`의 구독과 그 권한 — `watch-stream`(목록과 구독의 권한이 다른 것은 대장 `Q-648`). 원격 화면이 읽는 영역 목록의 403 — `fleet-remote-screens`(대장 `Q-632`)
  - 감사 줄의 공통 규칙 — `audit-recording`
  - 선언형의 공통 규칙(계획과 적용의 두 단계, 낡은 계획, 적용 단계의 감사 줄) — `declarative-apply`, 선언한 칸만 얹기와 앞 선언에서 빠진 칸, 레이블과 관리자 표시 — `declarative-compare`, 내보내기 — `manifest-export`. 이 스펙은 종류 `NetworkZone`에만 있는 것(차례, 값 검사,
    뒷받침)을 적는다. 적용 묶음 — `apply-sets`, 영역의 바꾼 이력과 되돌리기 — `config-history`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음): 선언형 적용으로 영역의 레이블만 바꾸는 데에는 `cluster.admin`이 들지 않는다. 지금 동작 — 스펙은 그대로이고 레이블만 다른 단계는 영역의 바꾸기 처리기를 거치지 않고 레이블을 바로 저장하므로, 루트의
    `system.read`만 있는 사용자도 적용으로 영역의 레이블(적용 묶음과 Terraform의 관리 표시 포함)을 바꾸고, 기능 `network-zones`도 보지 않는다. 스펙을 바꾸는 단계와 만들기·지우기는 처리기가 403으로 막는다. 의심하는 까닭 —
    `PUT /network-zones/{key}`는 레이블만 바꿔도 `cluster.admin`을 보고, 선언형 설계 §8.1·§13은 쓰기가 지금 길과 지금 권한만 지난다고 정했다. 바꾸기 권한을 경로표만으로 다 보지 못하는 다른 종류(폴더·유동 IP·grant)는 어댑터가
    그 권한을 따로 보는데 영역에는 그 확인이 없다. 앵커 — `crates/orbivisor-api/src/declarative/apply.rs::run_step`, `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::NetworkZoneAdapter`,
    `crates/orbivisor-api/src/declarative/kinds/mod.rs::write_labels_as`.
  - 결함 의심(확신 높음): 선언형 계획이 영역의 쓰기 권한, 기능, 겹친 뒷받침을 미리 알리지 않는다. 지금 동작 — `cluster.admin`이 없거나 `network-zones`를 모르는 노드가 있거나 같은 뒷받침의 영역이 다른 이름으로 이미 있어도(업그레이드한
    클러스터의 `bridge-vmbr0` 같은 저절로 만든 영역) 계획은 막힘 없이 나오고, 적용하는 도중에 그 단계가 403이나 409로 실패한다. 앞선 단계가 있으면 그것은 이미 적용된 뒤다. 권한을 넘는 만들기·바꾸기·지우기는 일어나지 않는다. 의심하는 까닭 — 설계 §8.2는 권한과 기능을 계획에서 막는다고 정했고,
    배치 규칙·노드 그룹·GPU 풀은 경로표의 권한으로, 네트워크와 저장소 풀의 만들기는 어댑터의 확인으로 계획에서 막힌다. 백업 잠금 정책의 비슷한 줄은 대장 `Q-1047`이다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::NetworkZoneAdapter`, `crates/orbivisor-api/src/authz_routes.rs::check`, `crates/orbivisor-api/src/declarative/plan.rs::delete_step`.
  - 결함 의심(확신 높음): 웹이 이름 규칙에 맞지 않는 영역 이름을 저절로 채운다. 지금 동작 — 브리지 `br_lan`·`br.10`·`br.LAN`이나 `-`로 끝나는 physnet `ext-`를 고르면 자동 이름이 `bridge-br_lan`·`physnet-ext-` 꼴이 되어 이름 오류로
    막히고, 사용자가 직접 이름을 적어야 만들 수 있다. 의심하는 까닭 — 두 주석이 서버의 자동 이름과 같다고 적었지만 서버는 대문자를 소문자로, 규칙 밖의 글자를 `-`로 바꾸고 끝의 `-`를 뗀다. 앵커 —
    `web/src/networks/zones.ts::autoZoneName`, `web/src/networks/zones/ZoneCreate.tsx::autoName`, `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::auto_name`.
  - 결함 의심(확신 중간): 웹 영역 탭의 VLAN 인식 알림이 실제와 맞지 않는다. 지금 동작 — `vlan_aware`가 거짓이면 늘 "VLAN 인식이 꺼진 노드가 있어 태그 네트워크를 쓸 수 없습니다"를 보여, 그 브리지가 어느 노드에도 없는 영역
    (`bridge_missing`)에도 꺼진 노드가 있다고 하고, 일부 노드만 꺼졌을 때도 쓸 수 없다고 한다. 의심하는 까닭 — 앞의 경우 꺼진 노드가 없고, 뒤의 경우 나머지 노드에서는 쓸 수 있다. 같은 웹의 네트워크 만들기는 "그 노드에서 통하지
    않습니다"라고 적는다. 앵커 — `web/src/networks/zones/ZonesTab.tsx::ZoneNodes`, `crates/orbivisor-api/src/network_zones.rs::view`.
  - 의문(확신 낮음): 꺼진 노드도 준비된 노드로 센다. `nodes_ready`와 `usable`은 노드가 마지막으로 알린 상태만 보고 온라인인지 보지 않으므로, 브리지가 있는 노드가 모두 꺼져 있어도 `usable`이 참이다. 설계 §2.4의 정의("노드
    `status.bridges`에 그 이름이 있는 노드")와는 맞고, 노드가 꺼진 때를 적은 문서는 찾지 못했다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::view`.
  - 의문(확신 낮음): 영역 지우기와 그 영역에 네트워크를 만드는 것이 겹치면 네트워크가 있는데 영역이 지워질 수 있다. 저장소는 이 겹침을 보지 않는다. 리더가 다음 차례(30초)에 영역을 다시 만드는 것은 설계 §2.3의 뜻이지만, 직접 지은
    이름과 `mtu`·`tags`·설명은 돌아오지 않는다. 앵커 — `crates/orbivisor-api/src/network_zones.rs::delete_network_zone`.
