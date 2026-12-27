# network-migration

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 67, 139 · 안내서 `docs/guide/network.md#단순-네트워크를-sdn으로-옮기기`

## Purpose

브리지·VLAN·VXLAN으로 만든 단순 네트워크의 VM을 주소를 지키며 SDN 네트워크로 옮긴다. 네트워크 관리자가 계획을 미리 보고 옮기기를 만들며,
옮기는 동안 원본과 대상을 잇는 다리로 옮긴 VM과 남은 VM이 서로 닿는다.

## Requirements

### Requirement: 맞지 않는 원본·대상·값의 옮기기는 받지 않는다

API는 원본이 단순 네트워크이고 대상이 서브넷이 있는 다른 SDN 네트워크이며, 준 VM이 1000개 이하로 겹치지 않고 모두 원본에 NIC를 갖고, 준 주소가 VM NIC마다
체계별 하나 이하이고, `parallel`이 1~8이며, `bridge: false`와 `bridge_node`를 함께 주지 않은 옮기기만 계획하거나 만들고, 아니면 400 `invalid_migration`으로
거절해야 한다(SHALL).

#### Scenario: 한 번에 옮길 수가 범위를 넘는다

- **WHEN** `parallel` 9로 옮기기를 만든다
- **THEN** 400 `invalid_migration`이고 옮기기는 생기지 않는다

#### Scenario: 다리 없이 옮기면서 다리 노드를 준다

- **WHEN** `bridge: false`와 `bridge_node`를 함께 준다
- **THEN** 400 `invalid_migration`이다

#### Scenario: 대상에 서브넷이 없다

- **GIVEN** 서브넷이 없는 SDN 네트워크 `t-lan`
- **WHEN** `lan`에서 `t-lan`으로 옮기기를 만든다
- **THEN** 400 `invalid_migration`이고 메시지는 `SDN network "t-lan" has no subnet; give it the source's subnet first`다

#### Scenario: 없는 네트워크

- **WHEN** 없는 네트워크를 원본이나 대상으로 준다
- **THEN** 400 `invalid_migration`이다

### Requirement: SDN 서비스가 준비된 클러스터에서만 옮긴다

API는 `sdn-services`를 알리지 않는 노드가 있으면 409 `cluster_upgrading`으로, SDN이 준비되지 않았으면 409 `sdn_not_ready`로 옮기기의 만들기·
미리 보기·시작·이어 하기·끝내기·되돌리기를 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 섞여 있다

- **GIVEN** `sdn-services`를 알리지 않는 노드가 있다
- **WHEN** `POST /network-migrations`를 보낸다
- **THEN** 네트워크가 있는지 보기 전에 409 `cluster_upgrading`이다

#### Scenario: SDN을 세우지 않았다

- **WHEN** 모든 노드가 `sdn-services`를 알리지만 SDN이 없는 클러스터에서 옮기기를 만든다
- **THEN** 409 `sdn_not_ready`다

#### Scenario: 읽기와 멈추기와 지우기

- **GIVEN** 옮기기를 만든 뒤 `sdn-services`를 알리지 않는 노드가 합류했다
- **WHEN** 그 옮기기를 읽거나 멈추거나 지운다
- **THEN** 409 `cluster_upgrading`으로 거절하지 않는다

### Requirement: 옮기려면 원본과 대상과 VM의 권한이 모두 있어야 한다

API는 옮기기를 만들거나 다루는 사용자에게 원본의 `network.config`와 대상의 `network.assign`을 요구하고, 시작·이어 하기·되돌리기에는 막히지도 되돌리지도 않은
NIC가 있는 VM(되돌리기에 `vms`를 주었으면 그 가운데)마다 `vm.config`도 요구해야 한다(SHALL).

#### Scenario: 대상에 붙일 권한이 없다

- **GIVEN** 원본의 `network.config`만 있고 대상은 읽기만 하는 사용자
- **WHEN** 옮기기를 만든다
- **THEN** 403이고 옮기기는 생기지 않는다

#### Scenario: 원본에 허용 주소를 가진 NIC가 있다

- **GIVEN** 원본의 어느 VM NIC에 `allowed_addresses`가 있다
- **WHEN** 대상의 `network.assign`만 있고 `network.config`가 없는 사용자가 옮기기를 만든다
- **THEN** 403 `forbidden`이다

#### Scenario: 만든 뒤 VM 권한을 잃었다

- **GIVEN** 옮기기를 만든 사용자가 아직 옮기지 않은 VM 하나의 `vm.config`를 잃었다
- **WHEN** `POST /network-migrations/{key}/start`를 보낸다
- **THEN** 거절되고 Task는 생기지 않는다

#### Scenario: 끝내며 라우터를 붙인다

- **WHEN** 라우터의 `network.config`가 없는 사용자가 `router`를 주어 끝내기를 시작한다
- **THEN** 거절되고 Task는 생기지 않는다

#### Scenario: 멈추기와 지우기와 끝내기

- **GIVEN** 원본의 `network.config`와 대상의 `network.assign`은 있고 옮기는 VM의 `vm.config`는 없는 사용자
- **WHEN** 옮기기를 멈추거나 지우거나 라우터 없이 끝낸다
- **THEN** VM 권한 때문에 거절하지 않는다

#### Scenario: 옮기기를 둘 폴더

- **GIVEN** 루트에 있는 원본 네트워크 객체에만 `network.config`를 받은 사용자
- **WHEN** `folder`를 주지 않고 옮기기를 만든다
- **THEN** 400 `folder_required`다
- **AND** `folder`를 주면 그 폴더에, 주지 않으면 원본의 폴더에 만들며 그 폴더의 `network.config`를 요구한다

### Requirement: 볼 수 없는 VM은 수만 알린다

API는 요청한 사용자가 읽을 수 없는 VM을 계획과 옮기기 기록에서 빼고 계획의 `hidden`에 그 수만 담으며, `GET /network-migrations`와
`GET /network-migrations/{key}`의 응답에서도 그 VM의 기록과 준 주소를 빼야 한다(SHALL).

#### Scenario: 다른 테넌트의 VM이 원본에 있다

- **GIVEN** 원본 `lan`에 읽을 수 있는 VM 하나와 읽을 수 없는 VM 하나가 있다
- **WHEN** 옮기기를 미리 본다
- **THEN** 200이고 `nics`에는 읽을 수 있는 VM만, `hidden`은 1이다
- **AND** 만든 옮기기의 `status.vms`에도 읽을 수 없는 VM이 없다

#### Scenario: 볼 수 없는 VM을 골라 준다

- **WHEN** 읽을 수 없는 VM의 id를 `vms`에 준다
- **THEN** 400이고 메시지는 없는 VM을 준 때와 같은 `VM <id> not found`다

#### Scenario: 다른 사용자가 만든 옮기기를 읽는다

- **GIVEN** 관리자가 VM 둘을 옮기기에 넣었고, 읽는 사용자는 그중 하나만 볼 수 있다
- **WHEN** 그 사용자가 목록과 옮기기를 읽는다
- **THEN** 볼 수 있는 VM의 기록만 있다

### Requirement: 만들기는 미리 보기와 같은 계획을 돌려주고 VM을 건드리지 않는다

`POST /network-migrations`는 `dry_run=true`이면 200으로 계획만 돌려주고, 아니면 단계가 `planned`인 `network-migration`과 그 계획을 201로
돌려주며, 어느 쪽에서도 VM과 다리를 바꾸지 않아야 한다(SHALL).

#### Scenario: 미리 보기

- **WHEN** `POST /network-migrations?dry_run=true`를 보낸다
- **THEN** 200이고 본문에 NIC마다의 `mode`, `ips`, `address_source`, `blockers`, `warnings`와 `bridge`가 있다
- **AND** 옮기기는 생기지 않는다

#### Scenario: 만들기

- **WHEN** 같은 본문을 `dry_run` 없이 보낸다
- **THEN** 201이고 `status.phase`는 `planned`이며 `plan`이 함께 온다
- **AND** VM의 NIC는 원본에 그대로 있다

#### Scenario: 경고가 있는 계획

- **GIVEN** 계획에 경고가 둘 있다
- **WHEN** 옮기기를 만든다
- **THEN** 201이고 응답 헤더 `orbivisor-warning`은 `the plan has 2 warning(s); see plan`이다

#### Scenario: VM을 고르지 않는다

- **GIVEN** 원본에 NIC를 가진 VM이 둘 있다
- **WHEN** `vms` 없이 옮기기를 만들고, 그 뒤 셋째 VM을 원본에 붙인다
- **THEN** 옮기기에는 만들 때의 두 VM만 들고, 시작해도 셋째 VM은 옮기지 않는다

### Requirement: 이름을 주지 않으면 원본과 대상으로 짓는다

API는 이름 없이 만든 옮기기에 `<원본>-to-<대상>`을 주고, 그 이름이 쓰였으면 63자 안에서 `-2`부터 번호를 붙여 빈 이름을 골라야 한다(SHALL).

#### Scenario: 같은 네트워크를 다시 옮긴다

- **GIVEN** 끝난 옮기기 `lan-to-t-lan`의 기록이 남아 있다
- **WHEN** 이름 없이 `lan`에서 `t-lan`으로 옮기기를 만든다
- **THEN** 201이고 이름은 `lan-to-t-lan-2`다

#### Scenario: 긴 이름

- **WHEN** 두 네트워크 이름을 이은 글이 63자를 넘는다
- **THEN** 63자 안으로 자르고 잘린 끝의 `-`를 뺀 이름을 준다

### Requirement: 끝나지 않은 옮기기는 원본과 VM과 다리 대상이 겹치지 않는다

API는 끝나거나 모두 되돌린 것을 뺀 다른 옮기기와 원본이나 VM이 같거나, 둘 다 다리를 놓을 수 있는데 대상이 같은 옮기기의 만들기를 409
`migration_overlap`으로 거절해야 한다(SHALL).

#### Scenario: 같은 원본의 둘째 옮기기

- **GIVEN** `lan`의 옮기기가 `planned`다
- **WHEN** `lan`을 다른 SDN 네트워크로 옮기는 옮기기를 만든다
- **THEN** 409 `migration_overlap`이다

#### Scenario: 다른 옮기기에 든 VM이 원본에 있다

- **GIVEN** `lan`과 `lan2`에 NIC를 하나씩 가진 VM이 `lan`의 끝나지 않은 옮기기에 들어 있다
- **WHEN** `vms`를 주지 않고 `lan2`를 옮기는 옮기기를 만든다
- **THEN** 그 VM의 NIC만이 아니라 만들기 전체가 409 `migration_overlap`이다

#### Scenario: 같은 대상으로 다리 없이 옮긴다

- **GIVEN** `lan`에서 `t-lan`으로 가는, 다리를 놓는 옮기기가 끝나지 않았다
- **WHEN** `lan2`에서 `t-lan`으로 가는 옮기기를 `bridge: false`로 만든다
- **THEN** 201이다

#### Scenario: 끝난 뒤

- **GIVEN** `lan`의 옮기기가 `finished`다
- **WHEN** `lan`의 새 옮기기를 만든다
- **THEN** 201이다

#### Scenario: 같은 공급자 네트워크로 옮긴다

- **GIVEN** `lan`에서 공급자 네트워크 `prov`로 가는 옮기기가 끝나지 않았다
- **WHEN** `lan2`에서 `prov`로 가는 옮기기를 `bridge` 없이 만든다
- **THEN** 201이고 `spec.bridge`는 `false`로 적힌다

### Requirement: 대상 주소는 준 주소, 게스트 보고, cloud-init, 새 주소 차례로 고른다

API는 옮길 NIC에 준 주소(`given`)가 있으면 그것을, 없으면 게스트 에이전트가 그 MAC에서 보고한 주소(`guest-agent`), 그 NIC의 cloud-init 고정 주소(`cloud-init`)
차례로 대상 서브넷 안의 주소를 하나라도 낸 첫 출처에서만 체계마다 하나씩 고르고, 아무 출처도 없으면 IPAM의 새 주소(`ipam`)로 계획해야 한다(SHALL).

#### Scenario: 게스트 에이전트가 보고한 주소

- **GIVEN** 대상 서브넷은 `10.0.0.0/24`이고, 게스트는 그 NIC에 `10.0.0.5`와 `192.168.9.9`를 보고하며, cloud-init 주소는 `10.0.0.7`이다
- **WHEN** 주소를 주지 않고 계획한다
- **THEN** `ips`는 `10.0.0.5` 하나이고 `address_source`는 `guest-agent`다

#### Scenario: 준 주소가 앞선다

- **GIVEN** 같은 VM
- **WHEN** 그 NIC의 주소로 `10.0.0.4`를 준다
- **THEN** `ips`는 `10.0.0.4`이고 `address_source`는 `given`이다

#### Scenario: 아는 주소가 없다

- **GIVEN** 게스트의 보고가 없고 cloud-init 주소가 대상 서브넷 밖인 VM
- **WHEN** 계획한다
- **THEN** `ips`는 비고 `address_source`는 `ipam`이며, 주소가 바뀐다는 경고가 붙는다

#### Scenario: 앞 출처에 한 체계만 있다

- **GIVEN** 대상에 IPv4와 IPv6 서브넷이 있고, 게스트는 IPv4만 보고하며, cloud-init에는 두 체계의 고정 주소가 있다
- **WHEN** 계획한다
- **THEN** `ips`는 게스트가 보고한 IPv4 하나이고, 빈 IPv6는 cloud-init 것을 쓰지 않고 옮길 때 IPAM이 채운다

### Requirement: 옮기는 방식은 전원 상태와 MTU와 주소로 고른다

API는 `mode`가 `auto`일 때 꺼진 VM을 `offline`으로 계획하고, 켜진 VM은 옮길 주소를 알고 또한 MTU가 줄지 않거나 `allow_mtu_shrink`를 준 때에만 `live`로, 그 밖에는
`restart`로 계획해야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM을 `auto`로 계획한다
- **THEN** `mode`는 `offline`이다

#### Scenario: MTU가 줄어든다

- **GIVEN** 주소를 아는 켜진 VM이 SDN chassis에서 돌고, 원본 MTU는 1500, 대상 MTU는 1442다
- **WHEN** `auto`로 계획한다
- **THEN** `mode`는 `restart`이고 `MTU shrinks from 1500 to 1442`를 담은 경고가 있다

#### Scenario: 줄어든 MTU를 받아들인다

- **GIVEN** 같은 VM
- **WHEN** `allow_mtu_shrink: true`로 계획한다
- **THEN** `mode`는 `live`다

#### Scenario: 원본의 MTU

- **GIVEN** 대상의 MTU는 1442다
- **WHEN** 브리지나 VLAN 네트워크, 또는 MTU가 1450인 VXLAN 네트워크를 원본으로 계획한다
- **THEN** 브리지와 VLAN은 노드 브리지의 실제 MTU와 상관없이 1500에서, VXLAN은 1450에서 줄어드는 것으로 셈한다

### Requirement: 계획은 게스트와 망이 겪을 변화를 경고한다

API는 막지 않는 변화도 계획에 경고로 담아, NIC마다 주소 바뀜·MTU 줄어듦·게스트 에이전트 없음·cloud-init instance-id 바뀜·보안 그룹 없음·예상 끊김을, 다리에는 원본의 DHCP
서버와 IPAM이 모르는 주소, 다리가 없을 때의 끊김을 알려야 한다(SHALL).

#### Scenario: cloud-init을 쓰는 VM

- **WHEN** cloud-init이 있는 VM을 계획한다
- **THEN** instance-id가 바뀌어 다음 부팅에 SSH 호스트 키 만들기처럼 인스턴스마다 하는 일을 다시 한다는 경고가 있다

#### Scenario: 끊김

- **WHEN** NIC를 `live`나 `restart`로 계획한다
- **THEN** `live`에는 `about a second without network`, `restart`에는 `the VM is shut down and started again` 경고가 있다

#### Scenario: 보안 그룹이 없는 NIC

- **WHEN** 보안 그룹이 없는 NIC를 계획한다
- **THEN** SDN에서도 거르지 않는다는 경고가 있고 막지 않는다

#### Scenario: 다리를 놓는다

- **WHEN** 다리를 놓는 옮기기를 계획한다
- **THEN** `bridge.warnings`에 원본의 DHCP 서버가 옮긴 VM에도 답한다는 것과, IPAM이 원본의 다른 장비가 쓰는 주소를 모른다는 것이 있다

#### Scenario: 다리를 놓지 않는다

- **WHEN** 오버레이 대상에 `bridge: false`로 계획한다
- **THEN** 옮긴 VM이 원본에 남은 VM과 닿지 못한다는 경고가 있다

### Requirement: 옮길 수 없는 NIC는 까닭과 함께 막고 나머지만 옮긴다

API는 옮길 수 없는 NIC를 `mode` `blocked`와 `blockers`의 까닭으로 계획에 남기고, 그 VM이 끝나지 않은 다른 옮기기에 든 때가 아니면 그 NIC 때문에 다른 VM의
옮기기를 거절하지 않아야 한다(SHALL).

#### Scenario: SDN chassis가 아닌 노드의 켜진 VM

- **GIVEN** VM이 chassis가 아닌 노드에서 돈다
- **WHEN** 계획한다
- **THEN** 그 NIC는 `blocked`이고 까닭에 `not an SDN (OVN) chassis`가 있다
- **AND** 다른 VM은 그대로 계획된다

#### Scenario: 방식을 정했는데 맞지 않는다

- **WHEN** `mode: offline`으로 켜진 VM을 계획하거나 `mode: live`로 라이브로 옮길 수 없는 켜진 VM을 계획한다
- **THEN** 그 VM은 다른 방식으로 바뀌지 않고 `blocked`다

#### Scenario: 꺼진 VM에 라이브를 정했다

- **WHEN** 다른 막는 까닭이 없는 꺼진 VM을 `mode: live`나 `mode: restart`로 계획한다
- **THEN** 막지 않고 `mode`는 `offline`이다

#### Scenario: 쓰는 주소와 겹친다

- **GIVEN** VM 둘이 같은 주소로 계획된다
- **WHEN** 계획한다
- **THEN** 둘 다 `blocked`이고 까닭에 `also planned`가 있다

#### Scenario: 그 밖에 막는 것

- **WHEN** NIC가 템플릿의 것이거나 아직 MAC이 없거나, 같은 VM의 다른 NIC가 이미 대상에 있거나, 정한 주소가 서브넷 밖이거나 예약되었거나 대상에서 이미 쓰인다
- **THEN** 그 NIC는 `blocked`다

#### Scenario: 읽을 수만 있는 VM

- **GIVEN** 원본에 `vm.config`가 있는 VM 하나와 읽기만 되는 VM 하나가 있다
- **WHEN** 옮기기를 만든다
- **THEN** 201이고 읽기만 되는 VM의 NIC는 까닭 `no permission: vm.config on the VM is needed`로 `blocked`다

### Requirement: 원본에 남는 VM이 보고한 주소도 끝날 때까지 잡아 둔다

API는 옮기기를 만들 때 계획에 들지 않고 원본에 남는 켜진 VM의 게스트 에이전트가 보고한 대상 서브넷 안의 주소를 적어, 옮기기가 끝나거나 모두 되돌려질 때까지 대상
네트워크에서 쓰는 주소로 셈해야 한다(SHALL).

#### Scenario: 옮기기에서 뺀 VM의 주소

- **GIVEN** 원본에 남는 VM의 게스트 에이전트가 만들 때 `10.0.0.9`를 보고했다
- **WHEN** 대상 네트워크에서 `10.0.0.9`를 쓰려 한다
- **THEN** 409 `ip_in_use`다
- **AND** 그 주소를 잡아 둔 기록은 API 응답에 나오지 않는다

#### Scenario: 옮기는 VM 자신

- **GIVEN** 옮기기가 VM `a`의 주소로 `10.66.0.2`를 계획해 다른 VM은 그 주소를 받지 못한다
- **WHEN** `a`를 옮긴다
- **THEN** `a`는 `10.66.0.2`로 옮겨 간다

### Requirement: 다리는 원본 브리지가 있는 SDN chassis 하나에 놓는다

API는 대상이 오버레이이고 `bridge`가 `false`가 아니면 원본 브리지가 있고 chassis가 준비된 노드 가운데 `bridge_node`를, 주지 않았으면 옮길 NIC가 가장
많은 노드를 다리 노드로 계획해야 한다(SHALL).

#### Scenario: 노드를 고른다

- **GIVEN** 원본 브리지가 있는 chassis `n1`, `n2`와 chassis가 아닌 `n3`이 있고, 옮길 켜진 VM은 `n2`에 있다
- **WHEN** 다리 노드를 주지 않고 계획한다
- **THEN** `bridge.needed`는 참이고 `bridge.node`는 `n2`다

#### Scenario: 다리 노드가 될 수 없는 노드

- **WHEN** `bridge_node`로 chassis가 아닌 노드를 준다
- **THEN** `bridge.node`는 비고 `bridge.error`에 `cannot be the bridge node`가 있다

#### Scenario: 공급자 네트워크로 옮긴다

- **GIVEN** 대상이 공급자 네트워크다
- **WHEN** `bridge`를 주지 않고 계획한다
- **THEN** `bridge.needed`는 거짓이고 다리가 없다는 경고가 있다

#### Scenario: 다리를 놓을 수 없는 계획으로 시작한다

- **GIVEN** 원본 브리지가 있는 chassis가 없거나, 공급자 대상에 `bridge: true`를 주어 `bridge.error`가 있는 계획
- **WHEN** 옮기기를 만들고 시작한다
- **THEN** 만들기는 201이고, 시작한 Task는 VM을 옮기지 않은 채 `cannot lay the migration bridge:`로 시작하는 오류로 실패한다

### Requirement: 다리는 옮긴 VM과 남은 VM을 같은 L2로 잇는다

노드와 OvnSync는 다리를 놓은 옮기기가 끝날 때까지 다리 노드의 원본 브리지를 임시 physnet으로 대상 스위치의 `l2gateway` 포트에 잇고, 대상 서브넷의
IPv4 DHCP에 게이트웨이 주소를 `router`로 주어야 한다(SHALL).

#### Scenario: 다리가 놓인 동안

- **GIVEN** `lan`에서 `t-lan`으로 가는 옮기기가 다리 노드 `n1`에 다리를 놓았다
- **WHEN** 중앙의 논리 스위치와 `n1`의 매핑을 본다
- **THEN** 스위치에 `opl-l2gw-<옮기기 id>` 포트가 하나 있고 `l2gateway-chassis`는 `n1`이다
- **AND** `n1`의 매핑에 이름이 `mig`로 시작하는 physnet이 있다

#### Scenario: 옮긴 VM과 남은 VM

- **GIVEN** VM `a`는 옮겼고 `b`는 원본에 남았다
- **WHEN** `a`와 `b`가 서로 옛 주소로 통신한다
- **THEN** 양쪽 모두 닿는다

#### Scenario: 원본이 VLAN이다

- **GIVEN** 원본이 VLAN 100인 네트워크
- **WHEN** 다리를 놓는다
- **THEN** 다리 포트의 `tag`는 100이다

### Requirement: 다리가 놓인 동안 대상을 라우터에 붙이지 못한다

API는 옮기기 다리가 놓인 네트워크를 인터페이스로 넣는 라우터의 만들기와 바꾸기를 409 `network_migrating`으로 거절해야 한다(SHALL).

#### Scenario: 옮기는 중에 라우터에 붙인다

- **GIVEN** `t-lan`에 옮기기 다리가 놓였다
- **WHEN** 라우터의 인터페이스에 `t-lan`을 더한다
- **THEN** 409 `network_migrating`이고 메시지는 `network migration finish --router`로 끝내라고 한다

#### Scenario: 이미 라우터에 붙어 있는 대상

- **GIVEN** `t-lan`이 이미 라우터의 인터페이스다
- **WHEN** 다리를 놓는 옮기기를 시작한다
- **THEN** 다리를 놓지 않고 Task가 실패하며 오류는 떼거나 다리 없이 옮기라고 한다

### Requirement: 켜진 VM의 NIC를 고쳐서는 SDN으로 옮기지 못한다

API는 켜진 VM에서 순번과 MAC이 같은 NIC의 네트워크를 단순 네트워크와 SDN 네트워크 사이에서 바꾸는 `PUT /vms/{key}`를, 스펙의 값과 주소 검사를 지나고 노드·게스트 OS·NIC 큐 수·기밀 컴퓨팅 설정이 그대로면
그 NIC의 모델이 함께 바뀌었는지와 상관없이 409 `nic_network_live`로 거절해야 한다(SHALL).

#### Scenario: VM 스펙으로 바꾼다

- **GIVEN** `lan`의 NIC를 가지고 그 NIC의 cloud-init 정적 주소 항목이 없는 켜진 VM
- **WHEN** 그 NIC의 `network`만 SDN 네트워크 `t-lan`으로 바꿔 `PUT /vms/{key}`를 보낸다
- **THEN** 409 `nic_network_live`이고 메시지는 `network migrate lan --to t-lan`을 쓰라고 한다

### Requirement: 기록을 지워도 옮긴 VM은 그대로다

`DELETE /network-migrations/{key}`는 도는 Task가 있으면 409 `migration_in_progress`로 거절하고, 아니면 VM을 바꾸지 않고 옮기기 기록만 지워 204로 답해야
한다(SHALL).

#### Scenario: 도는 옮기기를 지운다

- **GIVEN** 옮기기의 Task가 돌고 있다
- **WHEN** 옮기기를 지운다
- **THEN** 409 `migration_in_progress`다

#### Scenario: 끝난 옮기기를 지운다

- **GIVEN** 단계가 `finished`인 옮기기
- **WHEN** 지운다
- **THEN** 204이고 옮긴 VM의 NIC는 대상 네트워크에 그대로 있다

#### Scenario: 끝나지 않은 옮기기를 지운다

- **GIVEN** 다리가 놓였고 도는 Task가 없는 `moved` 옮기기
- **WHEN** 지운다
- **THEN** 204이고 다리가 걷히며, 잡아 둔 주소가 풀리고 그 원본과 VM으로 새 옮기기를 만들 수 있다
- **AND** 옮긴 VM은 대상에 남고 이 옮기기로는 되돌릴 수 없다

### Requirement: 옮기기와 걸음은 감사에 명령 꼴로 남는다

API는 옮기기의 만들기·시작·이어 하기·멈추기·끝내기·되돌리기·지우기가 받아들여지면 감사 설명에 원본(지우기는 옮기기 이름)과 한 일을 CLI 명령 꼴로 남기고, 미리 보기는
`dry_run`으로 표시해야 한다(SHALL).

#### Scenario: 만들기

- **WHEN** VM 셋을 `live` 둘, `restart` 하나로 옮기는 옮기기를 만든다
- **THEN** 감사 설명은 `network migrate lan → t-lan (3 VMs, live 2, restart 1)`이다

#### Scenario: 다리 노드를 바꿔 이어 한다

- **WHEN** `bridge_node`로 `node1`을 주어 이어 하기를 보낸다
- **THEN** 감사 설명은 `network migrate lan resume --bridge-node node1`이다

#### Scenario: 되돌리기와 지우기

- **WHEN** VM `web1`을 되돌리고, 그 뒤 옮기기 `lan-to-t-lan`을 지운다
- **THEN** 감사 설명은 차례로 `network migrate lan rollback web1`, `network migration delete lan-to-t-lan`이다

### Requirement: CLI로 한 번에 옮기고 기록을 다룬다

CLI `network migrate`는 `--vm`의 VM, `--bridge-node`의 노드, `--ip`의 NIC를 id와 MAC으로 풀어 옮기기를 만들고 곧바로 시작하며, `network migration`의
`network migration list`, `network migration get`, `network migration delete`는 준 이름을 그대로 API에 보내 그 옮기기를 다뤄야 한다(SHALL).

#### Scenario: 계획만 본다

- **WHEN** `network migrate lan --to t-lan --vm web --ip web=10.0.0.5 --dry-run`을 실행한다
- **THEN** `web`을 id로, 주소의 NIC를 MAC으로 바꾼 스펙을 `dry_run`으로 보내고, NIC마다 방식·주소·출처와 막는 까닭이나 경고를 표로 보인다
- **AND** 옮기기는 생기지 않는다

#### Scenario: 만들고 기다린다

- **WHEN** `network migrate lan --to t-lan`을 실행한다
- **THEN** 만든 옮기기를 시작하고 Task가 끝날 때까지 기다린다

#### Scenario: 기다리지 않는다

- **WHEN** `--no-wait`를 준다
- **THEN** 시작한 Task의 id를 찍고 곧바로 끝난다

#### Scenario: NIC를 고른 주소

- **WHEN** `--ip web:1=10.0.0.5+fd00::5`를 준다
- **THEN** `web`의 1번 NIC에 IPv4와 IPv6 주소를 하나씩 준다

### Requirement: 웹은 화면에 보인 계획대로만 옮기기를 시작한다

웹 화면은 계획을 본 뒤 방식이나 주소를 바꾸면 다시 계획할 때까지 시작 단추를 막고, 만들 때 서버가 다시 한 계획이 화면의 것과 다르면 시작하기 전에 확인을
받아야 한다(SHALL).

#### Scenario: 네트워크 목록에서 연다

- **GIVEN** SDN이 준비된 클러스터의 단순 네트워크 `lan`
- **WHEN** `lan`을 고칠 수 있고 루트의 `cluster.read`가 있는 사용자가 `lan`의 메뉴를 연다
- **THEN** 끝나지 않은 옮기기가 없으면 "SDN으로 옮기기"가 있다
- **AND** 끝나지 않은 옮기기가 있으면 그 항목 대신 이름 옆에 옮긴 NIC와 옮길 NIC의 수를 담은 칩이 있다

#### Scenario: 클러스터를 읽을 수 없는 사용자

- **GIVEN** `lan`을 고칠 수 있지만 루트의 `cluster.read`가 없어 `GET /sdn`을 읽지 못하는 사용자
- **WHEN** `lan`의 메뉴를 연다
- **THEN** "SDN으로 옮기기"가 없다

#### Scenario: 계획을 본 뒤 방식을 바꾼다

- **GIVEN** 계획이 화면에 있다
- **WHEN** 방식을 바꾼다
- **THEN** 다시 계획할 때까지 시작 단추를 누를 수 없다

#### Scenario: 만들 때 계획이 달라졌다

- **GIVEN** 화면에서 `live`였던 VM이 만들 때는 `restart`로 계획됐다
- **WHEN** 시작을 누른다
- **THEN** 껐다 켤 VM을 앞세운 확인 창이 뜬다
- **AND** 취소하면 옮기기는 `planned`로 남고 VM은 옮겨지지 않는다

#### Scenario: 다리 노드를 다시 고른다

- **GIVEN** 다리 노드가 꺼졌거나 지워진 옮기기
- **WHEN** 진행 화면을 연다
- **THEN** 원본 브리지가 있고 준비된 chassis만 새 다리 노드로 고를 수 있다

#### Scenario: 새 대상을 만든다

- **WHEN** 대상 단계에서 "같은 서브넷으로 새 SDN 네트워크"를 골라 이름과 CIDR을 주고 계획한다
- **THEN** 원본의 폴더에 그 서브넷을 가진 SDN 네트워크를 만든 뒤 그 네트워크를 대상으로 계획한다

#### Scenario: VM을 뺀다

- **GIVEN** 계획 표에 VM `web`과 `db`가 있다
- **WHEN** `db`를 빼고 시작한다
- **THEN** 만들 때 `vms`에 `web`만 보내고, 미리 보기는 늘 원본의 모든 VM을 계획해 `db`를 다시 넣을 수 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 맞지 않는 원본·대상·값의 옮기기는 받지 않는다 | `crates/orbivisor-types/src/network_migration.rs::validate` `crates/orbivisor-api/src/tasks/network_migrate.rs::load_world` `crates/orbivisor-api/src/network_migrations.rs::create_network_migration` | `crates/orbivisor-types/src/network_migration.rs::storage_format_round_trips_and_validates` | 시험 |
| SDN 서비스가 준비된 클러스터에서만 옮긴다 | `crates/orbivisor-api/src/network_migrations.rs::require_services` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` | 시험 |
| 옮기려면 원본과 대상과 VM의 권한이 모두 있어야 한다 | `crates/orbivisor-api/src/network_migrations.rs::require_networks` `crates/orbivisor-api/src/network_migrations.rs::require_step` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/network_migrations.rs::finish_network_migration` `crates/orbivisor-api/src/vms.rs::require_allowed_addresses` | — | 코드 |
| 볼 수 없는 VM은 수만 알린다 | `crates/orbivisor-api/src/network_migrations.rs::sees_vm` `crates/orbivisor-api/src/network_migrations.rs::redact` `crates/orbivisor-api/src/network_migrations.rs::create_network_migration` | `crates/orbivisor-api/tests/network_migrate.rs::unreadable_vms_are_left_out_of_plans_and_records` | 시험 |
| 만들기는 미리 보기와 같은 계획을 돌려주고 VM을 건드리지 않는다 | `crates/orbivisor-api/src/network_migrations.rs::create_network_migration` `crates/orbivisor-api/src/tasks/network_migrate.rs::plan_migration` `crates/orbivisor-api/src/tasks/network_migrate.rs::create_migration` | `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` | 시험 |
| 이름을 주지 않으면 원본과 대상으로 짓는다 | `crates/orbivisor-api/src/network_migrations.rs::pick_name` | `crates/orbivisor-api/src/network_migrations.rs::free_names_count_up_and_fit` `crates/orbivisor-api/tests/network_migrate.rs::one_bridge_per_target_and_free_names` | 시험 |
| 끝나지 않은 옮기기는 원본과 VM과 다리 대상이 겹치지 않는다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/tasks/network_migrate.rs::create_migration` `crates/orbivisor-api/src/error.rs::from` | `crates/orbivisor-api/tests/network_migrate.rs::provider_targets_take_no_bridge_key_and_odd_names_are_400` `crates/orbivisor-api/tests/network_migrate.rs::one_bridge_per_target_and_free_names` `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` `crates/orbivisor-cluster/src/exclusive.rs::extracts_sdn_service_values` `crates/orbivisor-api/src/error.rs::values_used_by_another_vm_are_conflicts` | 시험 |
| 대상 주소는 준 주소, 게스트 보고, cloud-init, 새 주소 차례로 고른다 | `crates/orbivisor-types/src/network_migration.rs::address_for` | `crates/orbivisor-types/src/network_migration.rs::address_for_follows_the_order` | 시험 |
| 옮기는 방식은 전원 상태와 MTU와 주소로 고른다 | `crates/orbivisor-types/src/network_migration.rs::plan` | `crates/orbivisor-types/src/network_migration.rs::plan_picks_modes_addresses_blockers_and_the_bridge` | 시험 |
| 계획은 게스트와 망이 겪을 변화를 경고한다 | `crates/orbivisor-types/src/network_migration.rs::plan` `crates/orbivisor-types/src/network_migration.rs::plan_bridge` | `crates/orbivisor-types/src/network_migration.rs::plan_picks_modes_addresses_blockers_and_the_bridge` `crates/orbivisor-types/src/network_migration.rs::plan_bridge_choices` | 시험 |
| 옮길 수 없는 NIC는 까닭과 함께 막고 나머지만 옮긴다 | `crates/orbivisor-types/src/network_migration.rs::plan` | `crates/orbivisor-types/src/network_migration.rs::plan_picks_modes_addresses_blockers_and_the_bridge` `crates/orbivisor-types/src/network_migration.rs::plan_blocks_address_conflicts` | 시험 |
| 원본에 남는 VM이 보고한 주소도 끝날 때까지 잡아 둔다 | `crates/orbivisor-api/src/tasks/network_migrate.rs::remaining_ips` `crates/orbivisor-api/src/network_migrations.rs::guests` `crates/orbivisor-api/src/ipam.rs::migration_held` `crates/orbivisor-api/src/ipam.rs::load_held_except` | `crates/orbivisor-api/tests/network_migrate.rs::addresses_of_vms_left_on_the_source_are_held` `crates/orbivisor-api/tests/network_migrate.rs::planned_addresses_are_held_on_the_target` `crates/orbivisor-api/src/ipam/tests.rs::unfinished_migrations_hold_their_addresses` | 시험 |
| 다리는 원본 브리지가 있는 SDN chassis 하나에 놓는다 | `crates/orbivisor-types/src/network_migration.rs::plan_bridge` | `crates/orbivisor-types/src/network_migration.rs::plan_bridge_choices` `crates/orbivisor-types/src/network_migration.rs::plan_picks_modes_addresses_blockers_and_the_bridge` | 시험 |
| 다리는 옮긴 VM과 남은 VM을 같은 L2로 잇는다 | `crates/orbivisor-api/src/ovn_sync/migration.rs::add_bridges` `crates/orbivisord/src/sdn.rs::migration_physnets` `crates/orbivisor-types/src/sdn.rs::migration_physnet` | `crates/orbivisor-api/src/ovn_sync/migration_tests.rs::a_laid_bridge_is_an_l2gateway_port_and_a_dhcp_router` `crates/orbivisor-api/src/ovn_sync/migration_tests.rs::one_target_switch_gets_one_bridge` `crates/orbivisord/src/sdn.rs::lays_the_migration_bridge_on_its_node` `crates/orbivisord/tests/sdn.rs::migration_section` | 시험 (실기 미확인) |
| 다리가 놓인 동안 대상을 라우터에 붙이지 못한다 | `crates/orbivisor-api/src/routing.rs::check_router` `crates/orbivisor-api/src/tasks/network_migrate.rs::bridged_networks` `crates/orbivisor-api/src/tasks/network_migrate.rs::lay_bridge` | `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` | 시험 |
| 켜진 VM의 NIC를 고쳐서는 SDN으로 옮기지 못한다 | `crates/orbivisor-api/src/vms.rs::check_running_network` | `crates/orbivisor-api/tests/network_migrate.rs::a_changed_plan_fails_only_that_vm_and_put_cannot_relink` | 시험 |
| 기록을 지워도 옮긴 VM은 그대로다 | `crates/orbivisor-api/src/network_migrations.rs::delete_network_migration` `crates/orbivisor-api/src/ovn_sync/migration.rs::add_bridges` `crates/orbivisord/src/sdn.rs::migration_physnets` | — | 코드 |
| 옮기기와 걸음은 감사에 명령 꼴로 남는다 | `crates/orbivisor-api/src/network_migrations.rs::plan_summary` `crates/orbivisor-api/src/network_migrations.rs::create_network_migration` `crates/orbivisor-api/src/network_migrations.rs::start_or_resume` `crates/orbivisor-api/src/network_migrations.rs::rollback_network_migration` `crates/orbivisor-api/src/network_migrations.rs::delete_network_migration` | `crates/orbivisor-api/src/network_migrations.rs::plan_summaries_count_vms_and_modes` `crates/orbivisor-api/tests/network_migrate.rs::a_removed_bridge_node_pauses_the_migration` | 시험 |
| CLI로 한 번에 옮기고 기록을 다룬다 | `crates/orbivisorctl/src/migration.rs::migration_spec` `crates/orbivisorctl/src/migration.rs::migrate` `crates/orbivisorctl/src/migration.rs::migration` | `crates/orbivisorctl/src/migration.rs::dry_run_sends_the_resolved_spec` `crates/orbivisorctl/src/migration.rs::ip_arguments_parse` `crates/orbivisorctl/src/migration.rs::plan_rows_prefer_blockers` `crates/orbivisord/tests/sdn.rs::migration_section` | 시험 |
| 웹은 화면에 보인 계획대로만 옮기기를 시작한다 | `web/src/migration/MigrationWizard.tsx` `web/src/migration/migration.ts` `web/src/networks/NetworksPage.tsx` | `web/src/migration/MigrationWizard.test.tsx` `web/src/networks/NetworksPage.test.tsx` | 시험 |

## 확인 메모

- **계보**
  - 계획 67이 옮기기 전체(계획·다리·Task·API·CLI·웹)를 넣었다. 코드 주석이 가리키는 계획: 139-2(원본에 허용 주소가 있으면 대상의
    `network.config`). 걸음과 Task는 2026-12-26에 `network-migration-steps`로 나눴다.
  - `(실기 미확인)`은 `docs/guide/network.md#한계`를 따랐다. 다리는 실제 OVN을 쓴 한 노드 시험과 컨테이너 셋 시험이 보았고, 실제 물리 VLAN 스위치는 보지
    않았다고 적혀 있다.
  - 설계 안에서 스테이지 보고가 앞 절을 바꾼 것은 차이로 세지 않았다: instance-id 유지(§9.3)는 바뀜으로, 브리지 원본의 MTU(§9.4)는 1500으로. 코드는 보고를
    따른다.
- **문서와 코드의 차이**
  - `docs/guide/network.md#단순-네트워크를-sdn으로-옮기기`의 예시 표는 막힌 까닭을 `the VM runs on n4, which is not an OVN chassis`로, `live` 줄의 경고와 막힌 줄의 출처를 `-`로 보인다. 코드의
    글에는 노드 이름이 없고(`the VM runs on a node that is not an SDN (OVN) chassis: …`), `live`에는 늘 끊김 경고가 붙으며, 막힌 NIC에도 출처를 적는다(`crates/orbivisor-types/src/network_migration.rs::plan`).
  - 같은 절의 권한은 원본 `network.config`·대상 `network.assign`·VM마다 `vm.config`다. 코드는 원본에 `allowed_addresses`를 가진 NIC가 있으면 대상의 `network.config`도 본다
    (`crates/orbivisor-api/src/network_migrations.rs::require_networks`). 이 조건은 같은 안내서의 허용 주소 절에만 있다.
  - 같은 권한 줄에는 옮기기를 둘 폴더의 `network.config`도 없다(`crates/orbivisor-api/src/network_migrations.rs::create_network_migration`).
  - 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §13과 안내서의 권한 표는 끝내기에도 VM마다 `vm.config`를 적는다. 코드의 끝내기는 네트워크 권한만 본다
    (`crates/orbivisor-api/src/network_migrations.rs::finish_network_migration`).
  - 안내서의 같은 절은 "다른 옮기기 중"을 NIC를 막고 건너뛰는 까닭으로 들면서 같은 VM의 겹침은 409 `migration_overlap`이라고도 적는다. 코드는 미리 보기에서 그 NIC만 `blocked`로 보이고
    만들기는 전체를 409로 거절한다(`crates/orbivisor-api/src/tasks/network_migrate.rs::create_migration`, `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`).
  - `docs/guide/web-ui.md`는 새 SDN 네트워크의 CIDR을 사용자가 쓴다고 한다. 화면은 값을 미리 권한다(`web/src/migration/MigrationWizard.tsx::suggestCidr`).
  - 옮기기와 닿는 이웃 문서의 차이는 대장 `D-530`, `D-608`, `D-611`, `D-627`, `D-628`에 있다.
- **시험이 없는 시나리오**(이 스펙을 쓰며 읽은 시험에서 찾지 못한 것)
  - 맞지 않는 값: API의 400 응답(시험은 검증 함수를 본다). SDN 준비: 읽기와 멈추기와 지우기.
  - 만들기: 경고 헤더, 만든 뒤 붙인 VM. 겹침: 다른 옮기기에 든 VM이 원본에 있는 경우.
  - 주소: 앞 출처에 한 체계만 있는 경우. 방식: VXLAN 원본의 MTU. 경고: cloud-init, 끊김, 보안 그룹이 없는 NIC, 다리를 놓는 경우.
  - 막기: 꺼진 VM에 라이브를 정한 경우, MAC이 없는 NIC. 다리: 놓을 수 없는 계획으로 시작한 경우.
  - 라우터: 이미 라우터에 붙어 있는 대상.
  - 감사: 만들기의 전체 글(시험은 괄호 안을 본다), 되돌리기와 지우기.
  - CLI: `--no-wait`, 그리고 `network migration`의 목록·지우기. 웹: 클러스터를 읽을 수 없는 사용자.
- **다루지 않는 것**
  - 옮기기의 걸음(시작·이어 하기·멈추기·끝내기·되돌리기)과 Task `network-migrate`가 VM을 옮기는 방식, 걸음의 409(`migration_in_progress`·`migration_finished`·
    `migration_not_running`·`migration_bridge_laid`), 다리 노드를 잃은 옮기기를 이어 가는 것, CLI의 걸음 명령 — `network-migration-steps`. 걸음의 권한과 SDN 서비스 게이트와
    감사는 여기 있다.
  - 네트워크의 만들기와 지우기(끝나지 않은 옮기기가 쓰는 네트워크의 409 `network_in_use` 포함) — `networks`. 대상 서브넷, 새 주소 고르기, 옮기기가 잡은 주소를 다른 NIC에 주지 않는 셈, DHCP —
    `ipam-dhcp`. 서브넷을 뺄 때 옮기기가 잡은 주소를 보지 않는 것은 대장 `Q-1256`에 있다.
  - 관리자 physnet, 게이트웨이 노드, `mig`로 시작하는 이름 막기, 경보 `sdn_physnet_not_ready` — `sdn-gateway-nodes`. 공급자 네트워크 — `networks`. 라우터 자체 — `sdn-routers`.
  - SDN 세우기 — `sdn-setup`. chassis와 NB 맞추기 — `sdn-chassis`. VXLAN 장치 — `vxlan-devices`.
  - NIC의 값과 QoS — `vm-nics`. 켜진 VM의 주소 바꾸기 — `live-nic-ip`. NIC의 보안 그룹 — `security-groups`. 그 규칙의 집행 — `security-group-enforcement`.
  - 변경 구독의 거르기 — `watch-stream`. 옮기기를 대상으로 하는 grant와 폴더 — `permissions`·`folder-members`. 토폴로지의 진행 표시 — `network-topology`(볼 수 없는 VM까지 세는 것은 대장 `Q-1345`).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음)
  - 대장에 있는 것: `Q-923`(볼 수 없는 VM·라우터의 이름이 404 글에 담긴다), `Q-787`(CLI의 대상 인자), `Q-1057`(복구 시험이 다리를 보지 않는다).
  - 의문(중간): 대상이 이미 라우터의 인터페이스여도 미리 보기와 만들기가 알리지 않고, 시작한 Task가 실패해야 드러난다. 앵커 — `crates/orbivisor-types/src/network_migration.rs::plan_bridge`, `crates/orbivisor-api/src/tasks/network_migrate.rs::lay_bridge`.
  - 의문(낮음): 켜진 VM의 NIC를 SDN에서 단순 네트워크로 바꿀 때도 409 `nic_network_live`의 글이 `network migrate`를 권하지만, 원본이 SDN인 옮기기는 400이다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::check_running_network`.
  - 의문(중간): 준 주소의 MAC이 원본의 NIC가 아니면 오류도 경고도 없이 그 주소를 버리고 다른 출처로 계획한다. 앵커 — `crates/orbivisor-types/src/network_migration.rs::address_for`, `crates/orbivisor-api/src/tasks/network_migrate.rs::load_world`.
  - 의문(낮음): 웹의 "같은 서브넷" 새 네트워크는 원본 NIC에 저장된 주소가 없으면 원본과 상관없는 빈 `/24`를 권한다. 앵커 — `web/src/migration/MigrationWizard.tsx::suggestCidr`.
  - 결함 의심(높음, 대장 `Q-1414`): 계획이 대상 NIC의 전환 중인 옛 주소를 쓰는 주소로 세지 않는다. 지금 동작 — 미리 보기와 만들기, 옮기기 직전의 다시 계획이 모두 통과하고, 스펙을 쓸 때에야 그 NIC가 `failed`가 된다. 의심하는 까닭 — 스펙을 쓸 때의 셈은 옛 주소도 센다. 앵커 —
    `crates/orbivisor-api/src/tasks/network_migrate.rs::taken_on`, `crates/orbivisor-api/src/ipam.rs::nic_held`.
