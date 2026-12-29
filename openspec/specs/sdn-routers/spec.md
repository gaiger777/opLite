# sdn-routers

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 66, 67, 139, 184, 185, 186 · 안내서 `docs/guide/network.md#라우터와-경로`

## Purpose

라우터는 오버레이 SDN 네트워크들을 잇고, 외부(공급자 네트워크)가 있으면 게이트웨이 노드를 거쳐 물리 망으로 내보낸다. 네트워크를 나눠
쓰는 테넌트와 관리자가 API·CLI·웹으로 인터페이스, 외부와 SNAT, 정적 경로, 정책을 정한다.

## Requirements

### Requirement: 라우터를 바꾸는 요청은 모든 노드가 기능을 알린 클러스터에서만 받는다

API는 `POST /routers`와 `PATCH /routers/{key}`를 모든 노드가 기능 `sdn-routing`을 알리고 SDN이 준비된 때에만, 비지 않은 정책 목록이 든 요청은
모든 노드가 기능 `router-policies`도 알린 때에만 받아야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 노드 `n2`가 `sdn-routing`을 알리지 않는다
- **WHEN** `POST /routers`로 `r1`을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: SDN을 세우지 않았다

- **GIVEN** 모든 노드가 `sdn-routing`을 알리지만 SDN이 없다
- **WHEN** `POST /routers`로 `r1`을 만든다
- **THEN** 409 `sdn_not_ready`이다

#### Scenario: 정책을 모르는 노드가 있다

- **GIVEN** 노드 `n2`가 `router-policies`를 알리지 않는다
- **WHEN** 정책 하나를 담아 `PATCH /routers/r1`을 보낸다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 정책 목록이 비어 있는 같은 요청은 이 까닭으로 거절되지 않는다

### Requirement: 라우터 만들기와 바꾸기는 폴더와 이을 네트워크의 권한을 함께 요구한다

API는 넣을 폴더(`PATCH`는 그 라우터)의 `network.config`, 새로 잇는 인터페이스 네트워크마다 `network.config`, 새 외부 네트워크의 `network.assign`이
모두 있는 `POST /routers`와 `PATCH /routers/{key}`만 받아야 한다(SHALL).

#### Scenario: 남의 네트워크를 잇는다

- **GIVEN** 사용자가 폴더 `/teamA`의 `network.config`와 다른 폴더의 네트워크 `shared`의 `network.assign`만 갖는다
- **WHEN** `shared`를 인터페이스로 하는 라우터를 `/teamA`에 만든다
- **THEN** 403이고 라우터는 생기지 않는다

#### Scenario: 폴더를 주지 않았다

- **GIVEN** 사용자가 `/teamA`에만 `network.config`를 갖고 루트에는 없다
- **WHEN** 폴더 없이 라우터를 만든다
- **THEN** 400 `folder_required`이다

#### Scenario: 있는 라우터에 남의 네트워크를 더한다

- **GIVEN** 같은 사용자의 라우터 `r-a`가 `/teamA`의 `a-net`만 잇는다
- **WHEN** `PATCH /routers/r-a`의 인터페이스 목록에 `shared`를 더한다
- **THEN** 403이고 인터페이스는 `a-net`뿐이다

### Requirement: 인터페이스는 오버레이 네트워크이고 외부는 공급자 네트워크다

API는 서브넷이 있는 오버레이 SDN 네트워크만 라우터의 인터페이스로 16개까지, 서브넷이 있는 공급자 네트워크 하나만 외부로 받아야 한다(SHALL).

#### Scenario: 공급자 네트워크를 인터페이스로 준다

- **GIVEN** `ext`가 공급자 네트워크다
- **WHEN** `ext`를 인터페이스로 하는 라우터를 만든다
- **THEN** 400 `invalid_router`이다

#### Scenario: 오버레이를 외부로 준다

- **GIVEN** `t1`이 오버레이 네트워크다
- **WHEN** 외부를 `t1`로 하는 라우터를 만든다
- **THEN** 400 `invalid_router`이다

#### Scenario: EVPN 영역의 네트워크를 준다

- **GIVEN** SDN이 준비되어 있고 관리자가 EVPN 영역에 커널 VXLAN 네트워크 `fabric-lan`을 만들었다
- **WHEN** `fabric-lan`을 라우터 인터페이스로 쓰거나 외부 게이트웨이로 지정한다
- **THEN** 두 요청 모두 400 `invalid_router`다

#### Scenario: 옮기기 다리가 놓인 네트워크

- **GIVEN** 끝나지 않은 네트워크 옮기기가 `t-lan`에 다리를 놓았다
- **WHEN** `t-lan`을 인터페이스로 더한다
- **THEN** 409 `network_migrating`이다

#### Scenario: 인터페이스가 너무 많다

- **GIVEN** 라우터 스펙에 서로 다른 인터페이스가 17개다
- **WHEN** 그 스펙을 검사한다
- **THEN** 거절한다
- **AND** 같은 네트워크를 두 번 적은 스펙도 거절한다

### Requirement: 한 네트워크는 라우터 하나의 인터페이스만 된다

API는 이미 다른 라우터의 인터페이스인 네트워크를 409 `network_in_use`로 거절하고, 그 라우터를 읽을 수 없는 요청에는 이름을 밝히지 않아야
한다(SHALL).

#### Scenario: 읽을 수 없는 라우터가 가졌다

- **GIVEN** `shared`가 다른 폴더의 라우터 `theirs`의 인터페이스이고 사용자는 `theirs`를 읽을 수 없다
- **WHEN** 사용자가 `shared`를 자기 라우터에 더한다
- **THEN** 409 `network_in_use`이고 메시지는 "a router you cannot see"라고 쓴다
- **AND** 이름 `theirs`는 나오지 않는다

### Requirement: 외부 주소는 external을 준 요청에서만 체계마다 하나씩 정한다

API는 `external`이 든 요청에서만 외부 네트워크의 IPv4·IPv6 체계마다 빈 주소 하나를 라우터에 정하고, 주지 않은 주소는 유동 IP 범위에서, 그 범위가
없으면 풀에서 골라야 한다(SHALL).

#### Scenario: 저절로 고른다

- **GIVEN** `ext`의 유동 IP 범위가 `203.0.113.100`부터이고 모두 비어 있다
- **WHEN** 주소 없이 외부를 `ext`로 하는 라우터를 만든다
- **THEN** 201이고 외부 주소는 `203.0.113.100`이다

#### Scenario: 범위 밖의 주소를 고른다

- **GIVEN** 사용자에게 루트 `cluster.admin`이 없다
- **WHEN** 유동 IP 범위 밖인 `203.0.113.5`를 외부 주소로 준다
- **THEN** 400이고 메시지는 "only a cluster administrator can choose an address outside them"을 담는다
- **AND** 루트 `cluster.admin`이 있으면 받는다

#### Scenario: 이미 쓰는 주소를 준다

- **GIVEN** `203.0.113.101`을 유동 IP가 쓴다
- **WHEN** 그 주소를 라우터의 외부 주소로 준다
- **THEN** 409 `ip_in_use`이다

#### Scenario: 설명만 바꾼다

- **GIVEN** `r1`을 만든 뒤 `ext`에 IPv6 서브넷이 생겼다
- **WHEN** `PATCH /routers/r1`로 설명만 바꾼다
- **THEN** 200이고 `r1`은 IPv6 외부 주소를 받지 않는다

#### Scenario: 고른 주소를 다른 요청이 먼저 가져간다

- **WHEN** API가 저절로 고른 외부 주소가 저장할 때 이미 잡혀 있다
- **THEN** 주소를 다시 골라 만들기는 다섯 번, 바꾸기는 열 번까지 시도한다
- **AND** 모두 밀리면 만들기는 409 `ip_in_use`, 바꾸기는 409 `busy`다
- **AND** 요청이 준 주소가 잡혀 있으면 다시 고르지 않는다

#### Scenario: 같은 외부를 주소 없이 다시 준다

- **GIVEN** `r1`의 외부가 `ext`이고 주소가 `203.0.113.100`이다
- **WHEN** `{"external": {"network": "ext"}}`로 `PATCH /routers/r1`을 보낸다
- **THEN** 200이고 외부 주소는 `203.0.113.100` 그대로다

#### Scenario: 남은 주소가 없다

- **GIVEN** `ext`의 유동 IP 범위에 빈 주소가 없다
- **WHEN** 주소 없이 외부를 `ext`로 하는 라우터를 만든다
- **THEN** 409 `ip_exhausted`이다

#### Scenario: IPv4 주소를 둘 준다

- **WHEN** 외부 주소로 `203.0.113.1`과 `203.0.113.2`를 함께 준다
- **THEN** 400 `invalid_router`이다

### Requirement: 한 라우터에 이은 서브넷은 서로 겹치지 않는다

API는 라우터의 인터페이스와 외부 네트워크의 서브넷 가운데 둘의 CIDR이 겹치는 만들기와 바꾸기를 400 `invalid_router`로 거절해야 한다(SHALL).

#### Scenario: 같은 CIDR의 두 네트워크

- **GIVEN** `a-net`과 `b-net`의 서브넷이 둘 다 `10.10.0.0/24`다
- **WHEN** 둘을 인터페이스로 하는 라우터를 만든다
- **THEN** 400 `invalid_router`이고 메시지에 두 네트워크 이름이 나온다

### Requirement: 정적 경로의 다음 홉은 붙은 서브넷 안에 있다

API는 다음 홉이 라우터에 붙은 서브넷 밖이거나, 목적지와 체계가 다르거나, 같은 목적지가 둘이거나, 외부가 있는데 접두사가 0인 정적 경로와
64개를 넘는 경로 목록을 400 `invalid_router`로 거절해야 한다(SHALL).

#### Scenario: 붙은 서브넷 밖의 다음 홉

- **GIVEN** `r1`에 `10.10.0.0/24`만 붙어 있다
- **WHEN** 목적지 `192.168.50.0/24`, 다음 홉 `10.99.0.1`인 경로를 준다
- **THEN** 400 `invalid_router`이다

#### Scenario: 외부가 있는데 기본 경로를 준다

- **GIVEN** `r1`에 외부 `ext`가 있다
- **WHEN** 목적지가 `0.0.0.0/0`인 경로를 준다
- **THEN** 400 `invalid_router`이다
- **AND** 외부가 없는 라우터는 같은 경로를 받는다

#### Scenario: 경로가 너무 많다

- **GIVEN** 라우터 스펙에 경로가 65개다
- **WHEN** 그 스펙을 검사한다
- **THEN** 거절한다

### Requirement: 라우터 정책은 겹치지 않는 우선순위와 조건 하나 이상을 갖는다

API는 우선순위가 1~32767이 아니거나 라우터 안에서 겹치는 정책, 조건이 하나도 없는 정책, 들어온 네트워크가 그 라우터의 인터페이스가 아닌 정책,
돌릴 다음 홉이 붙은 서브넷 밖인 정책, 주소들의 체계가 섞인 정책, `tcp`·`udp`가 아닌데 포트를 준 정책과 64개를 넘는 정책 목록을
400 `invalid_router`로 거절해야 한다(SHALL).

#### Scenario: 조건이 없다

- **GIVEN** 우선순위 100에 동작이 `drop`이고 네트워크·주소·프로토콜이 모두 빈 정책이 있다
- **WHEN** 그 정책을 `PATCH /routers/r1`로 준다
- **THEN** 400 `invalid_router`이다

#### Scenario: 포트를 icmp에 준다

- **GIVEN** 프로토콜이 `icmp`이고 포트가 `80`인 정책이 있다
- **WHEN** 스펙을 검사한다
- **THEN** 거절한다

#### Scenario: 다음 홉이 붙은 서브넷 밖이다

- **GIVEN** `r1`에 `10.10.0.0/24`와 `10.30.0.0/24`가 붙어 있다
- **WHEN** 다음 홉이 `10.99.0.5`인 `reroute` 정책을 준다
- **THEN** 400 `invalid_router`이다

#### Scenario: 주소 체계가 섞였다

- **GIVEN** 보낸 주소가 `10.0.0.0/8`이고 받는 주소가 `::/0`인 정책이 있다
- **WHEN** 스펙을 검사한다
- **THEN** 거절한다

#### Scenario: 정책이 65개다

- **GIVEN** 라우터 스펙에 우선순위가 서로 다른 정책이 65개다
- **WHEN** 스펙을 검사한다
- **THEN** 거절한다
- **AND** 정책의 설명이 200자를 넘어도 거절한다

#### Scenario: 정책에 모르는 칸이 있다

- **WHEN** OVN 조건식을 담은 `match` 칸이 있는 정책을 보낸다
- **THEN** 요청을 거절하고 라우터는 바뀌지 않는다

#### Scenario: 정책이 가리키는 인터페이스를 뺀다

- **GIVEN** `r1`에 들어온 네트워크가 `t1`인 정책이 있다
- **WHEN** `PATCH /routers/r1`의 인터페이스 목록에서 `t1`만 뺀다
- **THEN** 400 `invalid_router`이고 정책을 먼저(또는 같은 요청에서) 빼야 한다

### Requirement: 라우터 바꾸기는 준 칸만 바꾼다

`PATCH /routers/{key}`는 본문에 있는 `description`·`external`·`interfaces`·`routes`·`policies`·`bgp`만 바꾸고, 목록과 BGP 설정은 통째로 갈며, 없는 칸은 그대로 두어야
한다(SHALL).

#### Scenario: 외부를 지운다

- **GIVEN** `r1`에 외부 `ext`와 인터페이스 `t1`이 있다
- **WHEN** `{"external": null}`로 `PATCH /routers/r1`을 보낸다
- **THEN** 200이고 외부가 사라지며 인터페이스 `t1`은 그대로다

#### Scenario: 낡은 리비전

- **GIVEN** 읽은 뒤 `r1`이 바뀌었다
- **WHEN** 읽은 리비전을 `If-Match`에 넣어 바꾼다
- **THEN** 412 `revision_mismatch`이고 라우터는 바뀌지 않는다

#### Scenario: If-Match 없이 보내는 동안 바뀐다

- **GIVEN** `If-Match`가 없는 `PATCH /routers/r1`을 API가 처리하는 동안 다른 요청이 `r1`을 바꿨다
- **WHEN** API가 쓰려다 리비전이 어긋난 것을 안다
- **THEN** 바뀐 `r1`을 다시 읽어 준 칸만 고쳐 다시 쓴다
- **AND** 10번 모두 어긋나면 409 `busy`이다

#### Scenario: BGP만 끈다

- **WHEN** 루트 관리자가 BGP를 쓰는 `r1`에 `{"bgp":null}`을 보낸다
- **THEN** 200이고 이후 보기에서 `bgp_state`가 사라진다

### Requirement: 경로·정책·외부를 바꾸려면 모든 인터페이스 네트워크의 권한이 있어야 한다

`PATCH /routers/{key}`가 정적 경로, 정책, 외부를 지금과 다르게 바꾸면 API는 바꾼 뒤의 인터페이스 목록에 있는 모든 네트워크의 `network.config`를
요구해야 한다(SHALL).

#### Scenario: 한 네트워크의 권한이 없다

- **GIVEN** 사용자가 라우터 `r1`과 `a-net`의 `network.config`를 갖지만 `r1`의 다른 인터페이스 `shared`에는 읽기와 `network.assign`만 있다
- **WHEN** `r1`의 정책을 바꾼다
- **THEN** 403이고 정책은 그대로다
- **AND** `shared`를 읽을 수도 없으면 404 `not_found`이다

#### Scenario: 설명은 라우터 권한이면 된다

- **GIVEN** 같은 사용자다
- **WHEN** `r1`의 설명만 바꾼다
- **THEN** 200이다

### Requirement: 유동 IP나 부하 분산기가 기대는 길은 빼지 못한다

API는 인터페이스 빼기, 외부 지우기·바꾸기로 붙어 있는 유동 IP가 길을 잃으면 409 `fip_in_use`, 부하 분산기가 길을 잃으면 409 `lb_in_use`로
거절해야 한다(SHALL).

#### Scenario: 유동 IP가 붙은 VM의 네트워크를 뺀다

- **GIVEN** `t1`의 VM NIC에 `ext`의 유동 IP가 붙어 있고 `r1`이 둘을 잇는다
- **WHEN** `r1`의 인터페이스에서 `t1`을 뺀다
- **THEN** 409 `fip_in_use`이다

#### Scenario: VIP 네트워크를 뺀다

- **GIVEN** 부하 분산기의 VIP가 `t1`에 있다
- **WHEN** `r1`의 인터페이스에서 `t1`을 뺀다
- **THEN** 409 `lb_in_use`이다

### Requirement: 네트워크 주인은 라우터 권한 없이 자기 네트워크를 뗀다

`DELETE /networks/{key}/router`는 그 네트워크의 `network.config`만 있으면 라우터를 읽을 수 없는 사용자에게도 인터페이스를 떼고, 그 네트워크에서
들어온 것을 고르던 정책도 함께 빼야 한다(SHALL).

#### Scenario: 읽을 수 없는 라우터에서 뗀다

- **GIVEN** 사용자의 네트워크 `shared`가 읽을 수 없는 라우터 `r-a`의 인터페이스이고, `r-a`에 들어온 네트워크가 `shared`인 정책이 하나 있다
- **WHEN** 사용자가 `DELETE /networks/shared/router`를 보낸다
- **THEN** 204이고 `r-a`에서 인터페이스 `shared`와 그 정책이 빠진다

#### Scenario: 붙어 있지 않다

- **GIVEN** `shared`가 어떤 라우터의 인터페이스도 아니다
- **WHEN** `DELETE /networks/shared/router`를 보낸다
- **THEN** 404이다

#### Scenario: 유동 IP가 그 길로 나간다

- **GIVEN** `a-net`의 VM NIC에 사용자가 읽을 수 없는 유동 IP가 붙어 있고 `r-a`가 그 길을 잇는다
- **WHEN** 사용자가 `DELETE /networks/a-net/router`를 보낸다
- **THEN** 409 `fip_in_use`이고 메시지는 "1 floating IP(s) you cannot see"를 담는다

### Requirement: 인터페이스가 남은 라우터는 지우지 못한다

`DELETE /routers/{key}`는 인터페이스가 하나라도 있으면 409 `router_in_use`로 거절하고, 없으면 라우터와 그 라우터에 준 권한을 함께 지워야
한다(SHALL).

#### Scenario: 인터페이스가 있다

- **GIVEN** `r1`에 인터페이스 `t1`이 있다
- **WHEN** `DELETE /routers/r1`을 보낸다
- **THEN** 409 `router_in_use`이다

#### Scenario: 외부만 남았다

- **GIVEN** `r1`에 외부 `ext`만 있고 인터페이스는 없다
- **WHEN** `DELETE /routers/r1`을 보낸다
- **THEN** 204이고 외부 주소는 다시 고를 수 있다

### Requirement: 게이트웨이 후보가 없으면 외부 포트를 닫는다

후보 노드가 하나도 없는 라우터의 외부 포트를 리더는 끄고 SNAT를 쓰지 않으며, 인터페이스 사이의 라우팅은 그대로 두어야 한다(SHALL).

#### Scenario: 후보 없이 만든다

- **GIVEN** `ext`의 physnet이 준비된 게이트웨이 노드가 없다
- **WHEN** 외부가 `ext`인 라우터를 만든다
- **THEN** 201이고 `orbivisor-warning` 헤더가 "no gateway node has physnet ext ready"로 시작한다
- **AND** 외부 포트는 꺼진 채이고 NAT 행은 없다

### Requirement: 라우터의 포트는 서브넷 게이트웨이의 주소와 네트워크의 MTU를 갖는다

리더는 라우터마다 논리 라우터 하나를 두고, 인터페이스마다 그 네트워크의 모든 서브넷 게이트웨이를 주소로 하고 그 네트워크의 MTU를 따르는 포트를
두어야 한다(SHALL).

#### Scenario: 두 체계의 서브넷이 있는 네트워크

- **GIVEN** `t1`의 서브넷이 `10.10.0.0/24`와 `2001:db8:10::/64`이고 MTU가 1442다
- **WHEN** `t1`을 인터페이스로 하는 `r1`을 맞춘다
- **THEN** `t1` 쪽 포트의 주소는 `10.10.0.1/24`와 `2001:db8:10::1/64`이고 `gateway_mtu`는 1442다

#### Scenario: 게이트웨이 노드를 유지보수로 둔다

- **GIVEN** `r1`의 게이트웨이 순위가 `n2`, `n1`이다
- **WHEN** `n2`를 유지보수로 두고 다시 맞춘다
- **THEN** 게이트웨이 그룹에는 `n1`만 우선순위 32767로 남는다

#### Scenario: 라우터를 지운다

- **GIVEN** 외부와 게이트웨이 그룹이 있는 라우터가 NB에 있다
- **WHEN** 라우터가 지워진다
- **THEN** 라우터, 그 포트, 게이트웨이 그룹이 한 트랜잭션으로 사라진다
- **AND** 관리자가 OVN 도구로 그 논리 라우터에 넣은 정책 행도 함께 사라진다

### Requirement: 라우터에 이은 네트워크의 게스트는 기본 경로를 저절로 받는다

리더는 라우터의 인터페이스인 네트워크에서 IPv4 DHCP에는 서브넷 게이트웨이를 `router` 옵션으로 넣고, `ipv6_mode`가 있는 IPv6 서브넷이 있으면 라우터
포트가 그 모드의 라우터 광고를 주기적으로 보내게 해야 한다(SHALL).

#### Scenario: 라우터에 잇는다

- **GIVEN** `t1`에 `10.10.0.0/24`와 `ipv6_mode`가 `slaac`인 `2001:db8:10::/64`가 있고 MTU가 1442, IPv6 DNS 서버가 `2001:db8::53`이다
- **WHEN** `t1`을 `r1`에 잇고 맞춘다
- **THEN** `10.10.0.0/24`의 DHCP 옵션 `router`는 `10.10.0.1`이다
- **AND** `t1` 쪽 라우터 포트의 광고는 `address_mode` `slaac`, `send_periodic` `true`, `mtu` 1442, `rdnss` `2001:db8::53`이다

#### Scenario: 라우터가 없는 오버레이

- **GIVEN** `t2`가 어떤 라우터의 인터페이스도 아니다
- **WHEN** 맞춘다
- **THEN** `t2`의 DHCP 옵션에 `router`가 없다

### Requirement: 외부가 있는 라우터는 BGP로 받지 않는 기본 경로를 넣고 IPv4만 SNAT한다

리더는 외부 포트가 열리고 BGP로 기본 경로를 받도록 설정한 체계를 제외한 외부 주소 체계마다 서브넷 게이트웨이로 가는 기본 경로를 두고, SNAT가 켜져 있으면 인터페이스의 IPv4 서브넷마다 라우터의 외부 IPv4
주소로 바꾸는 규칙을 두어야 한다(SHALL).

#### Scenario: IPv4와 IPv6 서브넷

- **GIVEN** `t2`에 `10.20.0.0/24`와 `fd00:20::/64`가 있고 `r1`의 외부 IPv4 주소가 `203.0.113.100`이다
- **WHEN** `r1`을 맞춘다
- **THEN** `10.20.0.0/24`를 `203.0.113.100`으로 바꾸는 규칙이 있다
- **AND** `fd00:20::/64`에는 NAT 규칙이 없다

#### Scenario: SNAT를 끈다

- **GIVEN** `r1`의 `snat`이 거짓이다
- **WHEN** `r1`을 맞춘다
- **THEN** NAT 규칙이 없고 기본 경로는 있다

#### Scenario: 기본 경로를 IPv4만 받는다

- **WHEN** 두 체계를 쓰는 외부 포트가 열렸고 BGP의 `accept`에 `0.0.0.0/0`만 기본 경로로 넣었다
- **THEN** 자동 기본 경로에는 `::/0`만 있다

### Requirement: 정책의 OVN 조건식은 서버가 칸에서 만든다

리더는 정책의 들어온 네트워크·주소·프로토콜·포트에서 OVN 조건식을 만들고, 동작이 `reroute`면 다음 홉을, `drop`·`allow`면 그 동작을 정책 행에
써야 한다(SHALL).

#### Scenario: 모든 목적지로 돌린다

- **GIVEN** 우선순위 100, 들어온 네트워크 `t1`, 목적지 `0.0.0.0/0`, 다음 홉 `10.30.0.5`인 정책이 있다
- **WHEN** `r1`을 맞춘다
- **THEN** 조건식은 `t1`의 라우터 포트와 `ip4`로 되고 다음 홉은 `10.30.0.5`이다

### Requirement: 라우터 보기는 게이트웨이와 물리 라우터에 둘 경로를 함께 준다

`GET /routers`와 `GET /routers/{key}`는 스펙에 더해 터널 끊김으로 노드를 빼기 전 게이트웨이 순위(`gateways`), 후보가 없는 까닭(`gateway_error`), 지금 주인(`hosting`), 물리
라우터가 가져야 할 경로(`upstream_routes`)를 주어야 한다(SHALL).

#### Scenario: IPv6 서브넷이 있다

- **GIVEN** `r1`이 `fd00:20::/64`를 잇고 외부 IPv6 주소가 `2001:db8::5`다
- **WHEN** `GET /routers/r1`을 읽는다
- **THEN** `upstream_routes`에 `fd00:20::/64 via 2001:db8::5`가 있다
- **AND** SNAT가 켜져 있으면 IPv4 서브넷의 줄은 없다

#### Scenario: OVN을 읽지 않는다

- **GIVEN** `r1`의 게이트웨이가 `n2`에 있다
- **WHEN** `GET /routers?live=false`를 읽는다
- **THEN** 순위는 나오고 `hosting`과 `live_error`는 없다

#### Scenario: OVN을 읽지 못한다

- **GIVEN** API 노드가 OVN NB에 닿지 못한다
- **WHEN** `GET /routers/r1`을 읽는다
- **THEN** 200이고 `live_error`에 까닭이 있으며 `hosting`은 없다
- **AND** `gateways`의 순위와 노드가 살아 있는지(`online`)는 그대로 나오고 `active`는 모두 거짓이다

#### Scenario: 꺼진 게이트웨이

- **WHEN** 1순위 노드가 오프라인이지만 physnet은 준비 상태로 남아 있고 터널 끊김 때문에 해당 노드를 NB에서만 뺀 뒤 `live=false`로 읽는다
- **THEN** `gateways`에 그 노드가 `online: false`로 남는다

### Requirement: 라우터 보기는 읽을 수 없는 노드와 라우터의 이름을 감춘다

API는 루트 `cluster.read`가 없는 사용자에게 게이트웨이 노드 이름을 빈 글로 주고, 읽을 수 없는 라우터는 목록에서 빼되 읽을 수 있는 네트워크가
인터페이스인 사실만 `routed`로 알려야 한다(SHALL).

#### Scenario: 테넌트가 목록을 읽는다

- **GIVEN** 사용자가 네트워크 `shared`는 읽지만 그것을 가진 라우터 `r-a`와 노드는 읽을 수 없다
- **WHEN** `GET /routers`를 읽는다
- **THEN** `items`에 `r-a`가 없고 `routed`에 `shared`가 있다
- **AND** 읽을 수 있는 라우터의 `gateways[].node`는 빈 글이고 순위는 나온다

### Requirement: 라우터 쓰기는 CLI 명령 꼴의 감사로 남는다

API는 라우터를 만들고 바꾸고 떼고 지운 요청마다 바뀐 것을 CLI 명령 꼴로 적은 감사 기록을 남겨야 한다(SHALL).

#### Scenario: 인터페이스와 정책을 바꾼다

- **GIVEN** `r1`의 인터페이스가 `a`이고 정책이 없다
- **WHEN** 인터페이스를 `b`로, 정책을 두 개로 바꾼다
- **THEN** 감사 글에 `router interface add r1 b`, `router interface remove r1 a`, `router policies r1 (2)`가 있다

#### Scenario: 네트워크 쪽에서 뗀다

- **GIVEN** `shared`가 `r-a`의 인터페이스다
- **WHEN** 네트워크 주인이 뗀다
- **THEN** 감사 글은 `router interface remove r-a shared (by the network)`로 시작한다

#### Scenario: 범위 밖의 외부 주소

- **GIVEN** 관리자가 유동 IP 범위 밖인 `203.0.113.5`를 고른다
- **WHEN** `r1`의 외부를 `ext`와 그 주소로 바꾼다
- **THEN** 감사 글은 `router external set r1 ext (203.0.113.5) admin override`이다

### Requirement: orbivisorctl router는 읽은 라우터에서 준 항목만 고쳐 쓴다

`orbivisorctl router`의 항목 명령은 지금 라우터를 읽어 목록에서 준 항목만 더하거나 빼고(`router interface`의 `router interface add`·
`router interface remove`, `router route`의 `router route add`·`router route remove`, `router policy`의 `router policy add`·`router policy remove`),
`router external`의 `router external set`·`router external clear`는 `external` 칸을 통째로 바꾸며, 읽은 리비전으로 써야 한다(SHALL).

#### Scenario: 이미 있는 인터페이스를 더한다

- **GIVEN** `t1`이 `r1`의 인터페이스다
- **WHEN** `orbivisorctl router interface add r1 t1`을 부른다
- **THEN** 쓰기를 보내지 않고 "t1 is already an interface of r1"로 실패한다

#### Scenario: 그사이 라우터가 바뀌었다

- **GIVEN** `router policy add`가 읽은 뒤 `r1`의 리비전이 바뀌었다
- **WHEN** 쓰기를 보낸다
- **THEN** 412로 실패하고 다시 시도하지 않는다

#### Scenario: 게이트웨이 없이 폴더에 만든다

- **GIVEN** 네트워크 폴더 `/teamA`가 있고 `ext`의 physnet이 준비된 게이트웨이 노드가 없다
- **WHEN** `orbivisorctl router create r1 --external ext --folder /teamA`를 부른다
- **THEN** 폴더 경로를 id로 풀어 보내고 `router r1 created`와 외부 주소를 쓴다
- **AND** 서버의 경고를 stderr에 `warning:`으로 쓴다

### Requirement: 웹 라우터 화면은 서버가 거절할 것을 먼저 거른다

웹 `/routers` 화면은 SDN이 준비되기 전에는 만들기를 막고, 인터페이스로는 사용자가 `network.config`를 갖고 서브넷이 있으며 다른 라우터가 갖지 않은
오버레이 네트워크만, 외부로는 사용자가 `network.assign`을 갖고 서브넷이 있는 공급자 네트워크만 고르게 해야 한다(SHALL).

#### Scenario: 읽을 수 없는 라우터가 가진 네트워크

- **GIVEN** `t2`가 사용자가 읽을 수 없는 라우터의 인터페이스다
- **WHEN** 라우터 만들기에서 인터페이스를 고른다
- **THEN** `t1`은 보이고 `t2`는 보이지 않는다

#### Scenario: OVN을 읽지 못했다

- **GIVEN** `GET /routers/{key}`의 응답에 `live_error`가 있다
- **WHEN** 라우터 서랍을 연다
- **THEN** 게이트웨이 표는 대기가 아니라 모름으로 보이고 그 까닭이 나온다

#### Scenario: 외부 망이 하나도 없다

- **GIVEN** 고를 수 있는 공급자 네트워크가 없고 사용자가 루트 `cluster.admin`을 갖는다
- **WHEN** 라우터 만들기에서 외부를 고른다
- **THEN** 그 자리에서 공급자 네트워크를 먼저 만들 수 있고, 만든 것이 외부로 골라진다
- **AND** 고를 수 있는 공급자 네트워크가 하나면 처음부터 그것이 골라져 있다

#### Scenario: 만들 폴더를 고른다

- **WHEN** 라우터 만들기에서 네트워크 폴더를 고르고 만든다
- **THEN** 만들기 요청의 스펙에 그 `folder`가 들어간다

#### Scenario: 조건 없는 정책을 더한다

- **WHEN** 라우터 서랍의 정책 폼에 조건을 하나도 적지 않고 더한다
- **THEN** 요청을 보내지 않고 폼에 오류를 보인다

#### Scenario: 인터페이스가 남은 라우터를 지운다

- **GIVEN** `r1`에 인터페이스가 하나 있다
- **WHEN** 목록에서 `r1`의 지우기를 본다
- **THEN** 지우기는 막혀 있고 인터페이스를 먼저 빼라는 까닭이 나온다

### Requirement: Terraform은 라우터를 그 자리에서 고친다

Terraform의 `orbivisor_router`는 설명, 외부, 인터페이스, 정적 경로를 속성으로 갖고, 이 속성이 바뀌면 라우터를 다시 만들지 않고 고쳐야 한다(SHALL).

#### Scenario: 설명을 바꾼다

- **GIVEN** `orbivisor_router`로 만든 라우터 `acc-router`가 있다
- **WHEN** `description`만 바꿔 적용한다
- **THEN** 계획은 바꾸기(update)이고 외부로 쓰는 네트워크는 그대로다

#### Scenario: 인터페이스가 남은 채 지운다

- **GIVEN** 정책과 정적 경로가 없는 `orbivisor_router`에 인터페이스가 하나 있다
- **WHEN** 그 리소스를 지운다
- **THEN** 서버가 인터페이스를 먼저 뗀 뒤 라우터를 지운다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 라우터를 바꾸는 요청은 모든 노드가 기능을 알린 클러스터에서만 받는다 | `crates/orbivisor-api/src/routing.rs::require_routing` `crates/orbivisor-api/src/routing.rs::require_policies` | `crates/orbivisor-api/tests/sdn_routing.rs::routing_needs_every_node_and_a_ready_sdn` `crates/orbivisor-api/tests/router_policies.rs::policies_need_every_node` | 시험 |
| 라우터 만들기와 바꾸기는 폴더와 이을 네트워크의 권한을 함께 요구한다 | `crates/orbivisor-api/src/routing.rs::create_router` `crates/orbivisor-api/src/routing.rs::patch_router` | `crates/orbivisor-api/tests/sdn_routing.rs::routers_follow_network_folders` `crates/orbivisor-api/tests/sdn_routing.rs::review1_router_interfaces_and_chosen_addresses` | 시험 |
| 인터페이스는 오버레이 네트워크이고 외부는 공급자 네트워크다 | `crates/orbivisor-types/src/network.rs::is_sdn` `crates/orbivisor-types/src/network.rs::is_provider` `crates/orbivisor-api/src/routing.rs::check_router` `crates/orbivisor-types/src/router.rs::validate` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/tests/network_migrate.rs::offline_and_live_moves_rollback_and_finish` `crates/orbivisor-types/src/router.rs::validates` | 시험 |
| 한 네트워크는 라우터 하나의 인터페이스만 된다 | `crates/orbivisor-api/src/routing.rs::check_router` `crates/orbivisor-cluster/src/exclusive.rs` | `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` `crates/orbivisor-cluster/src/exclusive.rs::extracts_routing_values` | 시험 |
| 외부 주소는 external을 준 요청에서만 체계마다 하나씩 정한다 | `crates/orbivisor-api/src/routing.rs::fill_external` `crates/orbivisor-api/src/routing.rs::pick_address` `crates/orbivisor-api/src/routing.rs::patch_router` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/tests/sdn_routing.rs::review1_router_interfaces_and_chosen_addresses` `crates/orbivisor-api/src/routing.rs::only_auto_picked_external_addresses_retry` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` `crates/orbivisor-types/src/router.rs::validates` | 시험 |
| 한 라우터에 이은 서브넷은 서로 겹치지 않는다 | `crates/orbivisor-api/src/routing.rs::check_router` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 정적 경로의 다음 홉은 붙은 서브넷 안에 있다 | `crates/orbivisor-types/src/router.rs::validate` `crates/orbivisor-api/src/routing.rs::check_router` | `crates/orbivisor-types/src/router.rs::validates` `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 라우터 정책은 겹치지 않는 우선순위와 조건 하나 이상을 갖는다 | `crates/orbivisor-types/src/router.rs::validate` `crates/orbivisor-api/src/routing.rs::check_router` | `crates/orbivisor-types/src/router.rs::policies_are_checked` `crates/orbivisor-api/tests/router_policies.rs::policies_are_written_and_checked` | 시험 |
| 라우터 바꾸기는 준 칸만 바꾼다 | `crates/orbivisor-api/src/routing.rs::patch_router` `crates/orbivisor-api/src/routing.rs::change_bgp` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/tests/router_bgp.rs::the_view_shows_the_gateway_nodes_sessions` | 시험 |
| 경로·정책·외부를 바꾸려면 모든 인터페이스 네트워크의 권한이 있어야 한다 | `crates/orbivisor-api/src/routing.rs::patch_router` `crates/orbivisor-api/src/routing.rs::external_changes` | `crates/orbivisor-api/tests/router_policies.rs::policies_need_every_interface_network` `crates/orbivisor-api/src/routing.rs::only_real_external_changes_count` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| 유동 IP나 부하 분산기가 기대는 길은 빼지 못한다 | `crates/orbivisor-api/src/routing.rs::check_lost_fips` `crates/orbivisor-api/src/routing.rs::check_lost_lbs` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 네트워크 주인은 라우터 권한 없이 자기 네트워크를 뗀다 | `crates/orbivisor-api/src/routing.rs::detach_network_router` | `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` `crates/orbivisor-api/tests/router_policies.rs::policies_need_every_interface_network` | 시험 |
| 인터페이스가 남은 라우터는 지우지 못한다 | `crates/orbivisor-api/src/routing.rs::delete_router` `crates/orbivisor-api/src/permissions.rs::drop_orphans` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 게이트웨이 후보가 없으면 외부 포트를 닫는다 | `crates/orbivisor-api/src/ovn_sync/nb.rs` `crates/orbivisor-api/src/routing.rs::create_router` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::without_gateway_candidates_the_gateway_port_is_closed_and_nat_is_not_written` `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 라우터의 포트는 서브넷 게이트웨이의 주소와 네트워크의 MTU를 갖는다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::router_row` `crates/orbivisor-api/src/ovn_sync/nb.rs::plan_router` `crates/orbivisor-api/src/ovn_sync/nb.rs::delete_router` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_router_becomes_router_rows_with_a_ranked_gateway_group_and_snat` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::router_rows_reach_the_nb_and_follow_changes` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::deleting_a_router_with_a_gateway_group_is_one_transaction` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::router_policies_reach_the_nb` | 시험 |
| 라우터에 이은 네트워크의 게스트는 기본 경로를 저절로 받는다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::dhcp_options` `crates/orbivisor-api/src/ovn_sync/nb.rs::ra_configs` `crates/orbivisor-api/src/ovn_sync/nb.rs::desired_observed` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_router_becomes_router_rows_with_a_ranked_gateway_group_and_snat` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::dhcpv6_ports_and_provider_dhcp` | 시험 |
| 외부가 있는 라우터는 BGP로 받지 않는 기본 경로를 넣고 IPv4만 SNAT한다 | `crates/orbivisor-api/src/ovn_sync/nb.rs` `crates/orbivisor-api/src/ovn_sync/nb.rs::router_row` `crates/orbivisor-api/src/ovn_sync/nb.rs::router_nat` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_router_becomes_router_rows_with_a_ranked_gateway_group_and_snat` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::without_gateway_candidates_the_gateway_port_is_closed_and_nat_is_not_written` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_bgp_router_gets_a_vrf_and_a_redirect_port` | 시험 |
| 정책의 OVN 조건식은 서버가 칸에서 만든다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::policy_match` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::policy_matches_are_built_from_fields` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::router_policies_reach_the_nb` | 시험 |
| 라우터 보기는 게이트웨이와 물리 라우터에 둘 경로를 함께 준다 | `crates/orbivisor-api/src/routing.rs` `crates/orbivisor-api/src/routing.rs::router_view` `crates/orbivisor-api/src/routing.rs::list_routers` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::the_hosting_read_selects_only_gateway_ports` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| 라우터 보기는 읽을 수 없는 노드와 라우터의 이름을 감춘다 | `crates/orbivisor-api/src/routing.rs` `crates/orbivisor-api/src/routing.rs::routed_networks` `crates/orbivisor-api/src/routing.rs::node_label` | `crates/orbivisor-api/tests/sdn_routing.rs::review1_router_interfaces_and_chosen_addresses` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| 라우터 쓰기는 CLI 명령 꼴의 감사로 남는다 | `crates/orbivisor-api/src/routing.rs::router_change` `crates/orbivisor-api/src/routing.rs::detach_network_router` `crates/orbivisor-api/src/routing.rs::external_note` | `crates/orbivisor-api/src/routing.rs::router_changes_read_like_the_cli` `crates/orbivisor-api/tests/router_policies.rs::policies_are_written_and_checked` `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| orbivisorctl router는 읽은 라우터에서 준 항목만 고쳐 쓴다 | `crates/orbivisorctl/src/routing.rs::router` `crates/orbivisorctl/src/routing.rs::patch_router` `crates/orbivisorctl/src/routing.rs::parse_external` | — | 코드 |
| 웹 라우터 화면은 서버가 거절할 것을 먼저 거른다 | `web/src/routing/attachable.ts::useAttachable` `web/src/routing/RoutersPage.tsx::RoutersPage` `web/src/routing/create/RouterCreate.tsx::NewExternal` `web/src/routing/policies.ts::policyError` | `web/src/routing/RoutersPage.test.tsx` `web/src/routing/policies.test.ts` | 시험 |
| Terraform은 라우터를 그 자리에서 고친다 | `terraform/internal/resources/kinds.go` `crates/orbivisor-api/src/declarative/kinds/router.rs::RouterAdapter` | `terraform/internal/provider/acc_test.go::TestAccNetworking` | 시험 |

## 확인 메모

- **이번 반영**: 계획 184의 BGP 전체 교체와 기본 경로, 계획 185의 EVPN 네트워크 구분, 계획 186의 조회 순위와 NB 구성 차이를 반영했다.
- **계보**: 계획 66(라우터·외부·SNAT, 라우터에 이은 네트워크의 DHCP `router`와 라우터 광고 — 설계 `docs/superpowers/specs/2026-11-20-sdn-ovn-plan66-design.md`
  9·10절), 67(네트워크 주인의 떼기에 부하 분산기 검사), 139-3(정책 — 설계 `docs/superpowers/specs/2026-12-20-plan139-nfv-design.md`). 노드의 physnet과 게이트웨이, 경보 셋은
  2026-12-26에 `sdn-gateway-nodes`로 나눴다.
- **실기 확인**: 안내서 `docs/guide/network.md`의 "게이트웨이 HA"와 "한계" 절은 넘김·SNAT를 한 러너의 컨테이너 셋으로만 보았고 실제 하드웨어 장애의 넘김 시간은
  보지 않았다고 적는다. 이 스펙의 요구사항이 아니어서 `(실기 미확인)`을 붙인 시나리오는 없다. 실제 물리 VLAN 스위치는 `sdn-gateway-nodes`에 적었다.
- **문서와 코드의 차이**:
  - `POST /routers`의 API 설명 — 409의 까닭을 나열하면서 `network_migrating`을 적지 않는다 — 코드는 옮기기 다리가 놓인 네트워크를 409 `network_migrating`으로
    거절한다(`crates/orbivisor-api/src/routing.rs::check_router`).
  - 설계 `docs/superpowers/specs/2026-12-20-plan139-nfv-design.md` 139-3 "권한" — 정책은 라우터의 `network.config`면 된다 — 코드는 모든 인터페이스 네트워크의 `network.config`를
    요구하고 시험이 단언한다(`crates/orbivisor-api/src/routing.rs::patch_router`).
- **시험이 없는 시나리오**: 코드로만 확인했다.
  - EVPN 영역의 네트워크를 인터페이스나 외부로 지정하는 경우.
  - 꺼진 게이트웨이에서 NB 제외와 라우터 조회를 함께 보는 경우.
  - 외부 주소: "이미 쓰는 주소를 준다"(같은 거절의 시험은 유동 IP와 NIC 쪽에만 있다), "같은 외부를 주소 없이 다시 준다", "남은 주소가 없다"(유동 IP 쪽 시험만 있다),
    "고른 주소를 다른 요청이 먼저 가져간다"(다시 고를지의 판정만 단언한다),
    "범위 밖의 주소를 고른다"의 문구와 관리자가 받는 부분(라우터 시험은 400만 단언한다).
  - 라우터 바꾸기: "낡은 리비전", "If-Match 없이 보내는 동안 바뀐다". 권한: "한 네트워크의 권한이 없다"의 403(시험은 읽을 수 없는 네트워크의 404만 단언한다).
  - 지우기: "외부만 남았다"와 권한 함께 지우기. 보기: "IPv6 서브넷이 있다"의 `upstream_routes`(웹 시험은 가짜 응답을 쓴다). 감사: "범위 밖의 외부 주소".
  - CLI: `orbivisorctl router`의 요구사항은 통째로 `코드`다.
  - 웹: "만들 폴더를 고른다". Terraform: "인터페이스가 남은 채 지운다". `TestAccNetworking`은 개발 서버가 있어야 돈다.
- **CLI의 나머지**: `router get`·`router list`·`router delete`·`router detach`는 API를 그대로 부르므로 요구사항을 따로 두지 않았다.
- **다루지 않는 것**:
  - EVPN 영역의 L2 연결 — `evpn-zones`. BGP 권한·비밀번호·이웃과 광고·수신 — `router-bgp`. 터널 끊김을 반영한 NB 후보 — `sdn-two-node`.
  - 노드의 SDN 설정(physnet·게이트웨이 우선순위)과 409 `physnet_in_use`, `orbivisorctl node sdn`, physnet 잇기, 공급자 네트워크의 VM이 도는 노드, 게이트웨이 후보와 순위,
    경보 `sdn_gateway_unavailable`·`sdn_gateway_failover`·`sdn_physnet_not_ready`, 웹 노드 상세의 SDN 카드 — `sdn-gateway-nodes`. 여기서는 그 순위를 라우터의 게이트웨이 그룹과 외부
    포트, 보기의 `gateways`에 쓰는 것만 다룬다.
  - OVN 맞추기의 일반 규칙(바뀐 뒤와 60초마다 맞추기, 표시 없는 행 두기, 자기 행만 고치기, 묶음마다의 실패) — `sdn-chassis`. 이 스펙에는 라우터 행의 내용만 있다.
  - 유동 IP — `floating-ips`. 부하 분산기 — `load-balancers`. 공급자 네트워크 만들기, 네트워크 지우기 막기, 라우터에 이은 네트워크에 서브넷을 더할 때의 겹침 — `networks`.
    서브넷 값의 규칙과 주소 고르기 — `ipam-dhcp`. NIC 주소 — `vm-nics`. 옮기기 끝내기의 인터페이스 잇기 — `network-migration-steps`.
    다리와 409 `network_migrating`의 규칙 — `network-migration`.
  - SDN 네트워크의 DHCP 가운데 `router` 옵션 밖의 칸(서버 주소·임대 시간·MTU·DNS)과 DHCPv6 행 — `ipam-dhcp`.
  - SDN 세우기 — `sdn-setup`. chassis 깔기, 동기화 오류 보기 — `sdn-chassis`. OVN 접근 잠금 — `sdn-lockdown`. 토폴로지 — `network-topology`.
  - 라우터의 폴더는 `PATCH /routers/{key}`의 칸이 아니다. 폴더로 옮기기 — `folder-members`. 할당량 `routers` — `folder-quotas`. 권한의 뜻 — `permissions`. 감사 기록의
    저장 — `audit-recording`. 선언형 문서의 계획과 적용 — `declarative-apply`.
- **남은 의문**:
  - 대장에 있는 것: `Q-1051`·`Q-1101`(시험 거품에 뒤에 붙는 라우터), `Q-452`(DPM이 게이트웨이 노드를 끌 수 있다), `Q-819`(볼 수 없는 네트워크 이름과 폴더 id),
    `Q-1303`(외부 주소를 고를 때 전환 중인 NIC의 옛 주소를 모른다), `Q-1413`(이은 네트워크에 서브넷을 더할 때의 겹침 오류가 볼 수 없는 네트워크와 라우터의 이름을 담는다).
  - 결함 의심: 네트워크를 떼면 못 쓰게 된 경로가 남는다. 지금 동작 — `DELETE /networks/{key}/router`는 들어온 네트워크가 그 네트워크인 정책만 빼고, 다음 홉이 그 서브넷
    안인 정적 경로와 `reroute` 정책은 남긴다. 그 뒤의 `PATCH /routers/{key}`는 경로와 정책을 함께 고치지 않으면 설명만 바꿔도 400 `invalid_router`가 된다. 의심하는 까닭 — 같은
    함수가 들어온 네트워크의 정책은 스펙이 검사를 넘도록 빼고 있다. 앵커 — `crates/orbivisor-api/src/routing.rs::detach_network_router`,
    `crates/orbivisor-api/src/routing.rs::check_router`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 외부 네트워크에 서브넷을 더할 때 겹침을 보지 않는다. 지금 동작 — 서브넷 더하기의 검사는 그 네트워크가 라우터의 인터페이스일 때만 겹침을 본다. 겹치면 그 라우터의
    뒤 `PATCH`가 모두 400이 된다. 의심하는 까닭 — 라우터 쪽 검사는 외부 서브넷도 겹치면 거절하고, 설계 66의 9.1절도 인터페이스와 외부 서브넷이 서로 겹치지 않는다고
    적는다. 앵커 — `crates/orbivisor-api/src/routing.rs::check_router_overlap`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 선언형으로 라우터를 지우지 못하는 경우가 있다. 지금 동작 — 지우기는 먼저 인터페이스만 비우는데, 들어온 네트워크로 고르는 정책이 있거나 경로·정책의 다음
    홉이 인터페이스 서브넷 안이면 그 걸음이 400 `invalid_router`가 되어 라우터가 남는다. 의심하는 까닭 — 인터페이스가 남은 라우터도 지우려고 넣은 걸음이다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/router.rs::RouterAdapter`, `crates/orbivisor-api/src/routing.rs::check_router`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 선언형 문서에서 라우터의 목록 칸을 빼도 비워지지 않는다. 지금 동작 — 문서에서 `interfaces`·`routes`·`policies`를 빼면 계획은 바뀐 칸으로 잡고 적용은 `null`을
    보내는데, `PATCH`는 목록의 `null`을 주지 않은 것으로 읽어 그대로 둔다(빈 목록을 적어도 저장 꼴에서 빠져 같다). 의심하는 까닭 — 보안 그룹의 같은 길은 `null`이
    "그대로"라서 기본값을 따로 적고, 안내서는 뺀 칸이 서버 기본값으로 돌아간다고 적는다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/router.rs::patch_body`,
    `crates/orbivisor-api/src/routing.rs::RouterPatch`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `orbivisor_router`에 `policies` 속성이 없다. 지금 동작 — Terraform으로 라우터 정책을 적을 수 없다. 의심하는 까닭 — 같은 패키지의 시험은 스펙의 모든 칸이
    속성이거나 까닭과 함께 `Excluded`에 있어야 한다고 적는데 둘 다 아니다(그 시험은 `ORBIVISOR_OPENAPI`가 없으면 건너뛴다). 앵커 —
    `terraform/internal/resources/kinds.go`, `terraform/internal/resources/schema_test.go::TestSchemasMatchTheServer`. 코드로만 확인, 재현하지 않음.
  - 의문: `live_error`는 OVN 연결 오류의 글을 그대로 준다. 그 글에는 중앙의 주소가 들어갈 수 있는데 루트 `cluster.read`가 없는 사용자에게도 간다. 앵커 —
    `crates/orbivisor-driver/src/ovn/ovsdb.rs::OvsdbError`. 코드로만 확인.
  - 의문: 정적 경로의 목적지가 붙은 서브넷과 겹치거나 다음 홉이 라우터 자신의 주소여도 받는다. 앵커 — `crates/orbivisor-api/src/routing.rs::check_router`. 코드로만 확인.
  - 의문: 두 체계의 외부 주소 가운데 하나만 같은 값으로 주어도 외부가 바뀐 것으로 보아 모든 인터페이스 네트워크의 권한을 요구한다. 앵커 —
    `crates/orbivisor-api/src/routing.rs::external_changes`. 코드로만 확인.
  - 의문: `external`을 주면서 `snat`을 빼면 꺼 둔 SNAT가 다시 켜진다. 주소는 지금 것을 잇는데 SNAT는 잇지 않고, `router external set`의 도움말은 주소를 잇는다고만 적는다.
    앵커 — `crates/orbivisor-api/src/routing.rs::patch_router`, `crates/orbivisor-types/src/router.rs::RouterExternal`. 코드로만 확인.
