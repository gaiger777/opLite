# load-balancers

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 67, 88, 89, 156, 177, 180, 178, 184, 199 · 안내서 `docs/guide/network.md#부하-분산`

## Purpose

부하 분산기는 가상 주소(VIP) 하나로 오는 TCP·UDP 연결을 VM NIC나 주소 여럿에 나눈다. 라우터에 이은 오버레이 네트워크를 쓰는 테넌트와 관리자가
API·CLI·웹·선언형 문서로 리스너와 멤버, 건강 검사, 물리 망에 여는 바깥 VIP를 정하고 멤버의 건강을 본다. TCP 리스너는 프록시를 거쳐 HTTP 규칙과 TLS 종료를 쓸 수도 있다.

## Requirements

### Requirement: 만들고 바꾸는 요청은 모든 노드가 기능을 알리고 SDN이 준비된 때만 받는다

API는 `POST /load-balancers`와 `PATCH /load-balancers/{key}`를 모든 노드가 기능 `sdn-services`를 알리고 SDN이 준비된 때에만, 스펙을 검사하기 전에
그것을 보고 받아야 한다(SHALL).

#### Scenario: 자동 확장을 함께 켠다

- **GIVEN** SDN은 준비됐지만 `lb-autoscale`을 알리지 않는 노드가 있다
- **WHEN** `PATCH /load-balancers/{key}`로 자동 확장을 처음 설정한다
- **THEN** 409 `cluster_upgrading`이다. 원본 선택과 확장·축소 규칙은 `lb-autoscale`이 다룬다.

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `sdn-services`를 알리지 않는 노드가 있다
- **WHEN** `POST /load-balancers`로 `web`을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: SDN을 세우지 않았다

- **GIVEN** 모든 노드가 `sdn-services`를 알리지만 SDN이 없다
- **WHEN** 네트워크 `t1`이 없는 채로 `t1`에 부하 분산기를 만든다
- **THEN** 스펙의 오류가 아니라 409 `sdn_not_ready`다

#### Scenario: 읽기와 지우기

- **GIVEN** `sdn-services`를 알리지 않는 노드가 있다
- **WHEN** `GET /load-balancers`, `GET /load-balancers/{key}`, `DELETE /load-balancers/{key}`를 부른다
- **THEN** 이 까닭으로 거절되지 않는다

### Requirement: 만들기와 바꾸기는 부하 분산기의 설정 권한과 네트워크의 할당 권한을 함께 요구한다

API는 넣을 폴더(바꾸기는 그 부하 분산기)의 `network.config`, VIP 네트워크의 `network.assign`, 새로 주는 바깥 VIP 네트워크의 `network.assign`이 모두 있는
만들기와 바꾸기만 받아야 한다(SHALL).

#### Scenario: 폴더를 주지 않았다

- **GIVEN** 사용자가 네트워크 폴더 `/lbs`에만 `network.config`를 갖고 루트에는 없다
- **WHEN** 폴더 없이 부하 분산기를 만든다
- **THEN** 400 `folder_required`다

#### Scenario: VIP 네트워크를 읽기만 한다

- **GIVEN** 사용자가 부하 분산기 `web`의 `network.config`를 갖고 VIP 네트워크 `t1`은 `system.read`만 갖는다
- **WHEN** `PATCH /load-balancers/web`으로 설명만 바꾼다
- **THEN** 403 `forbidden`이다

#### Scenario: 이미 있는 바깥 VIP

- **GIVEN** `web`에 네트워크 `ext`의 바깥 VIP가 있고, 사용자는 `t1`의 `network.assign`은 있지만 `ext`의 권한은 없다
- **WHEN** 바깥 네트워크를 `ext`로 둔 채 리스너를 바꾼다
- **THEN** `ext`의 권한이 없다는 까닭으로 거절되지 않는다

#### Scenario: 볼 수 없는 네트워크

- **WHEN** 사용자가 `system.read`도 없는 네트워크를 VIP 네트워크나 새 바깥 VIP의 네트워크로 준다
- **THEN** 403이 아니라 404 `not_found`다

### Requirement: 새 멤버는 그 멤버의 VM이나 네트워크의 권한을 요구한다

API는 새 NIC 멤버의 VM마다 `vm.config`나 `network.config` 가운데 하나를, 새 주소 멤버마다 그 네트워크의 `network.assign`을 요구하고,
볼 수 없는 멤버 VM의 404에는 요청에 담긴 VM id를 써야 한다(SHALL).

#### Scenario: VM을 읽기만 하는 사용자

- **GIVEN** 사용자가 폴더의 `network.config`와 `t1`의 `network.assign`을 갖고 VM `web`은 `system.read`만 갖는다
- **WHEN** `web`의 NIC를 멤버로 넣어 만들거나, 같은 폴더의 부하 분산기에 `PATCH`로 넣는다
- **THEN** 둘 다 403이다

#### Scenario: VM의 네트워크 권한만 있다

- **GIVEN** 다른 사용자가 같은 권한에 VM `web`의 `network.config`를 갖고 `vm.config`는 없다
- **WHEN** 같은 요청을 보낸다
- **THEN** 만들기는 201, 바꾸기는 200이다

#### Scenario: 이미 있던 멤버

- **GIVEN** VM `web`의 NIC가 리스너 `tcp/80`의 멤버이고, 사용자는 `web`의 권한이 없다
- **WHEN** 그 NIC를 다른 멤버 포트로 바꾸거나 다른 리스너에도 넣는다
- **THEN** `web`의 권한을 다시 요구하지 않는다

#### Scenario: 기본 목록의 멤버를 HTTP 규칙으로 옮긴다

- **WHEN** 기존 NIC의 VM·MAC은 유지하고 포트만 8080에서 8081로 바꿔 첫 규칙에 넣는다
- **THEN** 같은 NIC가 기존 설정 어딘가에 있어서 새 멤버로 권한을 다시 검사하지 않는다
- **AND** 규칙에 전혀 새로운 NIC를 넣으면 그 VM의 권한을 검사한다

#### Scenario: 볼 수 없는 VM을 새 멤버로 지정한다

- **GIVEN** 멤버 설정은 유효하고 사용자가 부하 분산기를 설정할 수 있지만 새 멤버 VM은 볼 수 없고 이 VM의 `vm.config`·`network.config`도 없다
- **WHEN** 해당 VM의 id와 MAC 주소를 지정해 NIC 멤버를 추가한다
- **THEN** API는 404 `not_found`를 돌려주고 `message`에는 요청한 VM id가 들어가고 저장된 VM 이름은 들어가지 않는다

### Requirement: 리스너와 멤버의 수와 꼴에 한도가 있다

API는 리스너가 1~16개이고 같은 프로토콜·포트가 한 번뿐이며, 리스너의 기본 목록과 각 HTTP 규칙마다 멤버가 0~64개이고 같은 멤버가 한 번뿐인 스펙만 받고, 어기면
400 `invalid_load_balancer`로 거절해야 한다(SHALL).

#### Scenario: 리스너의 수와 겹침

- **WHEN** 리스너가 없거나 17개이거나, `tcp/80`이 두 번이다
- **THEN** 400 `invalid_load_balancer`다
- **AND** 프록시를 쓰지 않으면 `tcp/80`과 `udp/80`은 함께 둘 수 있다

#### Scenario: 멤버의 꼴

- **WHEN** 멤버에 `vm`만 있거나, `mac`만 있거나, `vm`·`mac`과 `ip`가 함께 있거나, 셋이 다 없다
- **THEN** 400 `invalid_load_balancer`다(멤버는 `vm`과 `mac`, 또는 `ip` 하나다)
- **AND** 멤버가 65개이거나 같은 NIC·포트가 두 번이어도 같다

#### Scenario: 그 밖의 값

- **WHEN** 리스너나 멤버의 포트가 0이거나, `affinity_secs`가 0이나 65536이거나, 설명이 201자다
- **THEN** 400 `invalid_load_balancer`다

### Requirement: 건강 검사의 값은 정한 범위 안이고 빠진 값은 기본값이다

API는 리스너의 `health`에서 `interval_secs` 1~300, `timeout_secs` 1~`interval_secs`, `rise`와 `fall` 1~10만 받고, 빠진 칸은 차례로 5·3·2·3으로
채워야 한다(SHALL).

#### Scenario: 여러 게스트를 패치할 때의 건강 판정

- **WHEN** 패치한 VM이 부하 분산기에서 정상으로 돌아왔는지 본다
- **THEN** 유효한 구성에 그 VM을 포함하고 해당 멤버 상태가 `Offline`인 부하 분산기의 이름을 반환한다. 미확인이나 검사 없음은 이 목록에 넣지 않는다

#### Scenario: 빈 건강 검사

- **WHEN** 리스너에 `"health": {}`를 준다
- **THEN** 저장된 값은 `interval_secs` 5, `timeout_secs` 3, `rise` 2, `fall` 3이다

#### Scenario: 시간 제한이 간격보다 길다

- **WHEN** `interval_secs`가 2이고 `timeout_secs`가 3이다
- **THEN** 400 `invalid_load_balancer`다
- **AND** `interval_secs` 301이나 `fall` 11도 같다

### Requirement: VIP 네트워크는 라우터에 이은 IPv4 오버레이 네트워크다

API는 VIP 네트워크가 IPv4 서브넷이 있고 어떤 라우터의 인터페이스인 오버레이 SDN 네트워크가 아니면 400 `lb_network_not_routed`로 거절해야 한다(SHALL).

#### Scenario: 라우터에 잇지 않은 네트워크

- **GIVEN** 오버레이 네트워크 `t3`이 어느 라우터의 인터페이스도 아니다
- **WHEN** `t3`에 부하 분산기를 만든다
- **THEN** 400 `lb_network_not_routed`다

#### Scenario: 공급자 네트워크나 브리지 네트워크

- **WHEN** 공급자 네트워크나 SDN이 아닌 네트워크를 VIP 네트워크로 준다
- **THEN** 400 `lb_network_not_routed`다

#### Scenario: 없는 네트워크

- **WHEN** 관리자가 없는 네트워크 `nope`을 VIP 네트워크로 준다
- **THEN** 400 `invalid_load_balancer`다

### Requirement: 바깥 VIP의 네트워크는 그 라우터의 외부다

API는 `external.network`가 VIP 네트워크를 이은 라우터의 외부 네트워크가 아니면 400 `lb_network_not_routed`로 거절해야 한다(SHALL).

#### Scenario: 외부가 아닌 네트워크

- **GIVEN** 라우터 `r1`이 `t1`과 `t2`를 잇고 외부가 `ext`다
- **WHEN** VIP 네트워크 `t1`에 `external.network`를 `t2`로 준다
- **THEN** 400 `lb_network_not_routed`다

#### Scenario: BGP에 바깥 VIP를 알린다

- **GIVEN** IPv4 이웃이 있는 라우터의 인터페이스가 `t1`, 외부가 `ext`다
- **WHEN** `t1`에 둔 부하 분산기의 `external`이 `ext`의 `172.24.4.200`을 가리킨다
- **THEN** 기본 BGP 광고 목록에 `172.24.4.200/32`가 들어간다
- **AND** 부하 분산기의 안쪽 또는 바깥 네트워크가 다르거나 `advertise.load_balancers = false`이면 이 경로를 더하지 않는다

### Requirement: 멤버는 같은 라우터의 인터페이스에서 닿아야 한다

API는 NIC 멤버의 NIC가 VIP 네트워크를 이은 라우터의 인터페이스 네트워크에 있고 그 서브넷의 IPv4 주소를 가졌는지, 주소 멤버가 그 라우터의
인터페이스 서브넷 안인지 보고, 아니면 400 `lb_member_unreachable`로 거절해야 한다(SHALL).

#### Scenario: 라우터 밖의 VM

- **GIVEN** VM `other`의 NIC가 라우터에 잇지 않은 `t3`에 있다
- **WHEN** 그 NIC를 `t1`의 부하 분산기의 멤버로 준다
- **THEN** 400 `lb_member_unreachable`이고 글에 리스너 `tcp/80`과 까닭이 있다

#### Scenario: 같은 라우터의 다른 네트워크

- **GIVEN** 라우터가 `t1`과 `t2`를 잇는다
- **WHEN** VIP가 `t1`에 있는 부하 분산기에 `t2`의 NIC를 멤버로 넣는다
- **THEN** 받는다

#### Scenario: 쓸 수 없는 VM이나 NIC

- **WHEN** 멤버의 VM이 없거나 템플릿이거나, 그 MAC의 NIC가 없거나, NIC에 IPv4 주소가 없다
- **THEN** 400 `lb_member_unreachable`이다

### Requirement: VIP는 서버가 고르거나 할당 범위 안에서 받는다

API는 `vip`가 없으면 VIP 네트워크의 IPv4 할당 범위에서 빈 주소를 고르고, 있으면 유동 IP 범위를 뺀 할당 범위 안의 빈 주소일 때만 받아야 한다(SHALL).

#### Scenario: 주소를 주지 않는다

- **WHEN** `t1`(`10.10.0.0/24`)에 `vip` 없이 만든다
- **THEN** 201이고 `spec.vip`는 어느 NIC도 쓰지 않는 `10.10.0.x`다

#### Scenario: 범위 밖의 주소를 준다

- **WHEN** 루트 `cluster.admin`이 할당 범위 밖이나 유동 IP 범위 안의 주소를 `vip`로 준다
- **THEN** 400 `invalid_load_balancer`다

#### Scenario: 예약 주소를 준다

- **GIVEN** `t1`의 게이트웨이가 `10.10.0.1`이고 할당 범위를 따로 두지 않았다
- **WHEN** `vip`로 `10.10.0.1`을 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 쓰는 주소이거나 남은 주소가 없다

- **WHEN** 다른 NIC가 쓰는 주소를 `vip`로 주거나, 빈 주소가 없는 네트워크에 `vip` 없이 만든다
- **THEN** 앞은 409 `ip_in_use`, 뒤는 409 `ip_exhausted`다

### Requirement: 바깥 VIP는 유동 IP 범위에서 받는다

API는 `external.ip`가 없으면 외부 네트워크의 유동 IP 범위(없으면 할당 범위)에서 빈 주소를 고르고, 그 범위 밖의 주소를 주는 요청은 루트의
`cluster.admin`이 있을 때만 받아야 한다(SHALL).

#### Scenario: 주소를 주지 않는다

- **GIVEN** `ext`의 유동 IP 범위가 `203.0.113.100`~`203.0.113.110`이고 라우터 외부가 `203.0.113.100`을 쓴다
- **WHEN** `"external": {"network": "ext"}`로 만든다
- **THEN** `spec.external.ip`는 `203.0.113.101`이다

#### Scenario: 범위 밖의 주소를 준다

- **WHEN** 루트의 `cluster.admin`이 없는 사용자가 `203.0.113.50`을 준다
- **THEN** 400 `invalid_load_balancer`다

#### Scenario: 관리자도 줄 수 없는 주소

- **GIVEN** `ext`의 서브넷이 `203.0.113.0/24`이고 게이트웨이가 `203.0.113.1`이다
- **WHEN** 루트의 `cluster.admin`이 있는 사용자가 게이트웨이 주소나 서브넷 밖의 주소를 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 외부 네트워크에 IPv4 서브넷이 없다

- **WHEN** 라우터의 외부 네트워크에 IPv4 서브넷이 없는데 그 네트워크로 바깥 VIP를 준다
- **THEN** 400 `invalid_load_balancer`다

### Requirement: 서버가 고른 주소가 겹치면 다시 고른다

API는 스스로 고른 주소가 저장할 때 다른 쓰기와 겹쳐 거절되면 다시 골라 만들기는 다섯 번, 바꾸기는 열 번까지 시도해야 한다(SHALL).

#### Scenario: 만들기가 거듭 겹친다

- **WHEN** 고른 주소가 다섯 번 모두 먼저 쓰인다
- **THEN** 409 `ip_in_use`다

#### Scenario: 바꾸기가 거듭 밀린다

- **WHEN** 고른 주소의 겹침이나 다른 쓰기에 열 번 모두 밀린다
- **THEN** 409 `busy`다

#### Scenario: 모두 직접 준 주소다

- **WHEN** 서버가 고른 주소가 하나도 없는 만들기가 저장할 때 겹친다
- **THEN** 다시 시도하지 않고 409 `ip_in_use`다

### Requirement: 건강 검사에 필요한 네트워크마다 출발 주소를 하나씩 잡는다

API는 건강 검사를 켠 기본 목록과 규칙의 NIC 멤버 네트워크에 프록시를 쓰면 VIP 네트워크도 포함해 네트워크마다 출발 주소 하나를 할당 범위에서 골라 `spec.monitors`에 두고, 부하 분산기를 바꿀 때 쓰지
않게 된 네트워크의 주소는 놓으며, 만들 때 `monitors`를 준 요청은 400 `invalid_load_balancer`로 거절해야 한다(SHALL).

#### Scenario: 다른 네트워크의 멤버를 더한다

- **GIVEN** `t1`의 멤버와 건강 검사가 있어 `monitors`가 `t1` 하나다
- **WHEN** `t2`의 NIC를 멤버로 더한다
- **THEN** `monitors`는 둘이고 VIP는 그대로다

#### Scenario: 프록시가 VIP 네트워크에 있다

- **WHEN** `t1`에 프록시를 켜고 리스너 자체에는 건강 검사를 두지 않는다
- **THEN** `spec.monitors`에 프록시를 검사할 `t1` 주소가 하나 있다
- **AND** 건강 검사를 켠 규칙의 NIC가 `t2`에만 있어도 `t1`과 `t2`의 주소를 하나씩 잡는다

#### Scenario: 출발 주소를 직접 준다

- **WHEN** 만들기에 `"monitors": [{"network": "t1", "ip": "10.10.0.200"}]`을 준다
- **THEN** 400 `invalid_load_balancer`다
- **AND** `PATCH`에는 `monitors` 칸이 없다

### Requirement: VM을 고쳐 멤버 NIC의 네트워크가 바뀌면 출발 주소를 다시 고른다

API는 `PUT /vms/{key}`에서 이중화 편집 제한을 포함한 검사를 통과해 멤버 NIC의 네트워크가 바뀌면 그 VM을 멤버로 둔 부하 분산기의 출발 주소를
새 멤버 네트워크에 맞춰 다시 골라야 한다(SHALL).

#### Scenario: 멤버가 같은 라우터의 다른 네트워크로 간다

- **GIVEN** 이중화 편집 제한이 없는 VM의 멤버가 `t1`과 `t2`에 하나씩 있어 `monitors`가 둘이다
- **WHEN** `t2`의 멤버 NIC를 `t1`로 옮긴다
- **THEN** `monitors`는 `t1` 하나이고 `t2`의 주소 목록에 `lb-monitor`가 없다

#### Scenario: 고를 주소가 없다

- **WHEN** 새 네트워크에 빈 주소가 없다
- **THEN** VM을 고친 결과는 그대로 200이고, 출발 주소는 바뀌지 않은 채 경고 로그만 남는다

#### Scenario: 이중화 중인 VM의 멤버 NIC를 옮긴다

- **GIVEN** 이중화가 설정된 `web`의 NIC가 `t2`에 있고 `t1`로 옮길 때 주소·권한과 나머지 준비 조건은 모두 맞는다
- **WHEN** 일반 VM 편집으로 이 NIC의 네트워크를 `t1`로 바꾼다
- **THEN** 409 `ft_active`이고 NIC는 `t2`에 남으며 출발 주소를 다시 고르지 않는다

### Requirement: 바꾸기는 준 칸만 바꾸고 다른 쓰기를 덮지 않는다

API는 `PATCH /load-balancers/{key}`에서 준 `description`·`external`·`listeners`·`affinity_secs`만 바꾸고, `If-Match`가 있으면 그 리비전일 때만, 없으면 그새
바뀐 값을 다시 읽어 써야 한다(SHALL).

#### Scenario: 칸을 비운다

- **WHEN** `{"description": "", "external": null, "affinity_secs": null}`을 보낸다
- **THEN** 설명, 바깥 VIP, 출발지 고정이 없어지고 리스너와 VIP는 그대로다

#### Scenario: 같은 바깥 네트워크를 주소 없이 준다

- **GIVEN** 바깥 VIP가 `ext`의 `203.0.113.101`이다
- **WHEN** `{"external": {"network": "ext"}}`를 보낸다
- **THEN** 주소는 `203.0.113.101` 그대로다
- **AND** 지금 주소를 `ip`로 적어 보내면, 그 주소가 그새 유동 IP 범위 밖이 됐어도 받는다

#### Scenario: 바꿀 수 없는 칸

- **WHEN** `network`나 `vip`, `folder`를 담아 보낸다
- **THEN** 모르는 칸이라 400 `invalid_request`다

#### Scenario: 낡은 리비전

- **WHEN** 지금과 다른 리비전을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`이고 바뀌지 않는다

### Requirement: 트래픽이 막힐 설정은 받고 경고한다

만들거나 바꾼 부하 분산기의 멤버 NIC의 보안 그룹이 클라이언트나 건강 검사를 받지 않거나 바깥 VIP의 게이트웨이 후보가 없으면, API는 거절하지
않고 응답 헤더 `orbivisor-warning`으로 알리며, 보안 그룹의 경고는 보기의 그 멤버 줄에도 주어야 한다(SHALL).

#### Scenario: HTTP 규칙의 멤버에 프록시가 닿지 않을 수 있다

- **GIVEN** VIP 네트워크 `t1`은 `10.10.0.0/24`이고 규칙 2의 NIC가 8080번에 `192.0.2.0/24`만 허용한다
- **WHEN** 프록시를 켜고 해당 멤버의 보기를 읽는다
- **THEN** `rule = 2`이고 `warning`에 `do not admit tcp/8080 from the proxies`가 나온다
- **AND** VIP 대역 전체를 허용하면 그 경고가 사라진다

#### Scenario: 건강 검사만 막힌다

- **GIVEN** 멤버 NIC의 그룹이 `tcp/8080`을 다른 그룹 `app`의 구성원에게서만 받고, `app`에 구성원이 있다
- **WHEN** 건강 검사가 있는 리스너에 그 NIC를 `8080`으로 넣어 만든다
- **THEN** 201이고 경고에 `block health checks`가 있고 `do not admit`은 없다

#### Scenario: 받을 클라이언트가 없다

- **GIVEN** 그 규칙이 가리키는 그룹에 구성원이 없다
- **WHEN** 같은 부하 분산기를 만든다
- **THEN** 201이고 경고에 `do not admit`이 있다

#### Scenario: 보안 그룹이 없는 NIC

- **WHEN** 멤버 NIC에 보안 그룹이 없다
- **THEN** 그 멤버의 경고는 없다

#### Scenario: 보기의 멤버 줄

- **GIVEN** 멤버 NIC의 그룹이 클라이언트와 건강 검사를 모두 받지 않는다
- **WHEN** 부하 분산기를 읽는다
- **THEN** 그 멤버의 `warning`에 두 경고가 `; `로 이어져 있고, 웹 서랍은 둘을 하나씩 화면 말로 옮겨 보인다

### Requirement: 목록과 조회는 볼 수 있는 부하 분산기만 준다

API는 `GET /load-balancers`에서 부른 사용자가 `system.read`를 가진 부하 분산기만 이름 차례로 주고, `GET /load-balancers/{key}`에서 id나 이름으로 찾은 것을
읽을 수 없으면 없는 것과 같은 404로 답해야 한다(SHALL).

#### Scenario: 다른 폴더의 부하 분산기

- **GIVEN** `web-a`는 네트워크 폴더 `/a`에, `web-b`는 `/b`에 있고 사용자는 `/a`의 `system.read`만 갖는다
- **WHEN** 목록을 읽고 `web-b`를 조회한다
- **THEN** 목록에는 `web-a`만 있고 조회는 404 `not_found`다

#### Scenario: 레이블로 거른다

- **GIVEN** 볼 수 있는 둘 가운데 `web-a`에만 레이블 `tier=web`이 있다
- **WHEN** `GET /load-balancers?label=tier=web`을 부른다
- **THEN** `web-a`만 온다
- **AND** 맞는 것이 없으면 200이고 목록이 비어 있다

#### Scenario: id처럼 보이는 이름

- **WHEN** UUID 꼴이거나 이름 규칙에 맞지 않는 `name`으로 만든다
- **THEN** 400 `invalid_request`다(키 하나로 id와 이름을 모두 찾는다)

#### Scenario: 서비스 중인 자동 확장 복제가 있다

- **WHEN** 원본이 속한 리스너에 `in-service`인 복제가 추가된다
- **THEN** 저장된 리스너를 바꾸지 않고 실제 표시용 설정에 해당 복제를 원본과 같은 포트로 합친다
- **AND** 조회에 적용하는 멤버 구성은 OVN 설정 계산과 `lb_member_down` 평가에도 쓰인다

### Requirement: 보기는 VIP마다 닿는지와 까닭을 알린다

API는 `GET /load-balancers`와 `GET /load-balancers/{key}`에서 VIP의 `vip_state`와, 바깥 VIP가 있으면 `external_state`를 `ready`나 까닭(`reason`)이 있는
`unrouted`로 주어야 한다(SHALL).

#### Scenario: 둘 다 닿는다

- **GIVEN** VIP 네트워크가 라우터에 이어져 있고 외부의 physnet이 준비된 게이트웨이 노드가 있다
- **WHEN** 부하 분산기를 읽는다
- **THEN** `vip_state`와 `external_state`는 `{"state": "ready"}`다

#### Scenario: 게이트웨이 노드가 없다

- **GIVEN** 외부 네트워크의 physnet `ext`가 준비된 게이트웨이 노드가 없다
- **WHEN** 부하 분산기를 읽는다
- **THEN** `external_state`는 `unrouted`이고 `reason`은 `no gateway node has physnet ext ready`다

### Requirement: 직접 나누는 멤버의 건강은 OVN에서 읽는다

API는 프록시가 VIP를 맡지 않았을 때 건강 검사가 있는 리스너의 NIC 멤버의 `health`를 OVN SB의 `Service_Monitor`에서 읽어 `online`·`offline`·`error`로 주고, 검사하지 않거나 결과가 없는
멤버는 `unchecked`로 주어야 한다(SHALL).

#### Scenario: 멤버의 서비스가 멈춘다

- **GIVEN** 건강 검사가 있는 리스너의 두 멤버가 `online`이다
- **WHEN** 한 멤버의 서비스가 멈춰 OVN이 `offline`으로 적는다
- **THEN** 보기의 그 멤버는 `offline`이다

#### Scenario: OVN을 읽지 않는다

- **WHEN** `?live=false`로 읽는다
- **THEN** OVN을 읽지 않고 닿는 멤버는 모두 `unchecked`다(`live`의 기본값은 참이다)
- **AND** `live`가 참이어도 읽는 부하 분산기에 건강 검사가 하나도 없으면 OVN을 읽지 않아 `live_error`가 없다

#### Scenario: OVN을 읽지 못한다

- **WHEN** 건강 검사가 있는 부하 분산기를 읽을 때 SB에 닿지 못한다
- **THEN** 200이고 `live_error`에 까닭이 있으며 닿는 멤버는 `unchecked`다

### Requirement: 닿지 않게 된 멤버는 스펙에 두고 트래픽에서만 뺀다

멤버의 VM이나 NIC가 없어지거나 라우터에서 닿지 않게 되면, 부하 분산기는 스펙의 멤버를 그대로 두고 OVN 행에서 빼며 보기에서 까닭이 있는
`missing`으로 보여야 한다(SHALL).

#### Scenario: 멤버 VM을 지운다

- **GIVEN** `tcp/80`의 멤버가 VM `a`·`b`와 주소 하나다
- **WHEN** `b`를 지운다
- **THEN** OVN 행의 백엔드에는 `a`와 주소만 남고, 보기의 `b` 줄은 `missing`이며 `reason`은 `VM <id> not found`다
- **AND** `spec.listeners`의 멤버는 셋 그대로다

#### Scenario: 멤버 NIC의 주소가 바뀐다

- **GIVEN** NIC 멤버의 IPv4 주소가 같은 네트워크에서 바뀐다
- **WHEN** 리더가 OVN 행을 다시 맞춘다
- **THEN** 백엔드는 새 주소다(스펙은 VM과 MAC만 갖는다)

#### Scenario: 멤버만 있는 네트워크를 라우터에서 뗀다

- **GIVEN** 라우터 `r1`이 `t1`·`t2`를 잇고, VIP가 `t1`에 있는 부하 분산기의 멤버 하나가 `t2`에 있다
- **WHEN** `r1`에서 `t2`를 뗀다
- **THEN** 이 부하 분산기 때문에 막히지 않고, 그 멤버는 백엔드에서 빠지며 `missing`이 된다

### Requirement: 보기의 멤버 줄은 읽을 수 없는 VM을 감춘다

API는 부른 사용자가 읽을 수 없는 VM의 멤버를 보기의 `members[]`에서 `vm`·`vm_name`·`mac`·`ip` 없이 건강과 함께 주어야 한다(SHALL).

#### Scenario: 부하 분산기만 읽을 수 있다

- **GIVEN** 사용자가 부하 분산기의 폴더는 읽을 수 있고 멤버 VM `web1`은 읽을 수 없다
- **WHEN** `GET /load-balancers/lb?live=false`를 부른다
- **THEN** `members[0]`에 네 칸이 없고 `health`는 `unchecked`다
- **AND** 관리자가 읽으면 `ip`가 있다

#### Scenario: 웹 서랍

- **WHEN** 같은 사용자가 웹에서 그 부하 분산기의 서랍을 연다
- **THEN** 그 줄은 주소 멤버가 아니라 "볼 수 없는 VM"으로 나온다

### Requirement: 부하 분산기는 프로토콜마다 OVN 행 하나가 된다

리더는 부하 분산기의 프로토콜마다 이름이 `opl-lb-<id>-<tcp|udp>`인 `Load_Balancer` 행 하나를, VIP와 바깥 VIP의 리스너마다 백엔드 목록을 담아 VIP
네트워크의 라우터와 그 라우터의 모든 인터페이스 스위치에 붙여야 한다(SHALL).

#### Scenario: 두 프로토콜과 바깥 VIP

- **GIVEN** 라우터 `r1`이 `t1`·`t2`를 잇고, VIP `10.10.0.50`과 바깥 VIP `203.0.113.130`에 `tcp/80`·`udp/53`이 있으며 `affinity_secs`가 300이다
- **WHEN** 행을 만든다
- **THEN** `tcp` 행의 `vips`는 `10.10.0.50:80`과 `203.0.113.130:80`이고 백엔드가 같다
- **AND** 두 행의 `options`는 `reject=true`와 `affinity_timeout=300`이고, `t1`·`t2`의 스위치와 `r1`에 붙는다

#### Scenario: 살아 있는 멤버가 없다

- **WHEN** 리스너에 멤버가 없거나 건강 검사가 멤버를 모두 뺐다
- **THEN** 클라이언트의 연결은 조용히 버려지지 않고 거절된다

#### Scenario: 출발지 고정

- **GIVEN** 두 멤버가 모두 살아 있다
- **WHEN** `affinity_secs`가 60인 부하 분산기에 한 클라이언트가 이어서 10번 연결한다
- **THEN** 모두 같은 멤버가 답한다
- **AND** `affinity_secs`가 없으면 연결마다 해시로 나눠 여러 연결에 두 멤버가 모두 답한다

#### Scenario: 프록시로 전환한다

- **WHEN** HTTP 리스너 `tcp/80`이 프록시 둘로 서비스에 들어간다
- **THEN** OVN의 목적지는 두 프록시의 80번이고 HTTP 규칙의 대상 주소는 OVN의 목적지에 넣지 않는다

#### Scenario: 라우터와 맞지 않게 됐다

- **WHEN** 바깥 VIP의 네트워크가 라우터의 외부가 아니거나, VIP 네트워크가 라우터의 인터페이스가 아니다
- **THEN** 앞은 바깥 VIP의 줄만 빠지고, 뒤는 행이 없다

### Requirement: OVN은 앞단의 NIC 멤버만 검사하고 죽은 멤버를 뺀다

리더는 OVN에 보낼 앞단 설정에서 건강 검사가 있는 리스너마다 VIP와 바깥 VIP에 검사 행을 하나씩 쓰고, NIC 멤버만 그 네트워크의 출발 주소와 짝지어 OVN이 검사하게 해야 한다(SHALL).

#### Scenario: 검사 행의 값

- **GIVEN** 리스너 `tcp/80`의 건강 검사가 기본값이고 바깥 VIP가 있다
- **WHEN** 행을 만든다
- **THEN** 검사 행은 둘이고 `interval` 5, `timeout` 3, `success_count` 2, `failure_count` 3이다

#### Scenario: 주소 멤버

- **WHEN** 직접 나누는 리스너에 주소가 어느 NIC 멤버와도 다른 주소 멤버가 있다
- **THEN** 검사 짝에 들지 않고 늘 쓰인다

#### Scenario: 멤버 하나가 죽는다

- **GIVEN** 멤버 둘이 모두 `online`이고 새 연결에 두 멤버가 모두 답한다
- **WHEN** 한 멤버의 서비스가 멈춰 `offline`이 된다
- **THEN** 새 연결은 남은 멤버만 답하고, 서비스를 되살리면 둘 다 답한다

### Requirement: 자동 확장 복제가 남지 않았을 때 지우고 주소를 푼다

API는 자동 확장 상태의 복제 목록이 비어 있고 리비전 조건이 맞으면 `network.config` 권한으로 `DELETE /load-balancers/{key}`를 받아 204로 답하고 VIP·바깥 VIP·출발 주소를 풀어야 한다(SHALL).

#### Scenario: 복제가 남은 동안 삭제

- **WHEN** 자동 확장 복제 한 대가 남은 부하 분산기를 지운다
- **THEN** 409 `autoscale_has_clones`다. 설정을 해제한 뒤에도 복제 목록이 정리되기 전이면 409 `autoscale_busy`다

#### Scenario: 멤버가 있는 부하 분산기를 지운다

- **GIVEN** `t1`에 VIP가 있는 `web`에 멤버와 건강 검사가 있다
- **WHEN** `DELETE /load-balancers/web`을 부른다
- **THEN** 204이고 `t1`의 주소 목록에 `lb-vip`가 없다

#### Scenario: 낡은 리비전

- **WHEN** 지금과 다른 리비전을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`이고 지우지 않는다

### Requirement: 건강 검사 실패는 부하 분산기마다 조건별로 한 건으로 모은다

리더는 직접 나누는 방식에서 자동 확장 복제까지 넣은 건강 검사 리스너의 NIC가 하나라도 `offline`이나 `error`이면 `sdn_lb_member_down`을, 한 리스너의 모든 멤버가 그렇게 판명되면 `sdn_lb_no_members`를 참으로 보고 관측 자료가 없으면 미상으로 두어야 한다(SHALL).

#### Scenario: 한 리스너의 마지막 멤버까지 죽었다

- **GIVEN** `web`의 `tcp/80` 멤버 둘이 각각 `offline`과 `error`이고 다른 리스너에는 살아 있는 멤버가 있다
- **WHEN** 두 조건을 평가한다
- **THEN** 둘 다 참이고 모두 응답하지 않는 리스너의 설명은 `Load balancer web has no live members on tcp/80`이다

#### Scenario: 죽었다고 확인하지 못한 멤버가 있다

- **GIVEN** 유일한 검사 리스너에 죽은 NIC 하나 외에 주소 멤버나 일치하는 관측이 없는 NIC가 있다
- **WHEN** 논리 포트와 대상 포트, 프로토콜로 관측을 찾는다(빈 프로토콜은 TCP에만 맞는다)
- **THEN** 일부 장애만 참이다. 일치하지 않는 멤버도 전체 인원에 들어간다

#### Scenario: 멤버 하나가 offline이다

- **GIVEN** 부하 분산기 `web`의 멤버 `web1`의 `8080`이 `offline`이다
- **WHEN** 규칙을 평가한다
- **THEN** 대상은 `web`이고 설명은 `Load balancer web has members down: web1:8080 (tcp/80) offline`이다

#### Scenario: 검사하지 않는 부하 분산기

- **WHEN** 직접 나누는 부하 분산기에 건강 검사가 없거나 주소 멤버뿐이다
- **THEN** 경보의 대상이 아니다

#### Scenario: 아직 관찰이 없다

- **GIVEN** 리더가 막 바뀌어 OVN을 읽은 적이 없다
- **WHEN** 규칙을 평가한다
- **THEN** 참도 거짓도 아닌 모름이다
- **AND** 마지막 관찰이 120초 넘게 낡아도 같다
- **AND** SDN이 준비되지 않았으면 대상이 없다

### Requirement: 쓰기는 바뀐 것을 감사 설명에 남긴다

API는 부하 분산기의 만들기·바꾸기·지우기마다 이름과 바뀐 리스너·멤버·바깥 VIP·출발지 고정·프록시 설정을 감사 기록의 설명에 적어야 한다(SHALL).

#### Scenario: 만든다

- **WHEN** `t1`에 바깥 VIP와 멤버 `web1`이 있는 `web`을 만든다
- **THEN** 설명은 `lb create web t1 vip <VIP> tcp/80 → web1, lb external web ext 203.0.113.101`이다

#### Scenario: 바꾼다

- **WHEN** 리스너를 바꾸고 바깥 VIP를 떼고 출발지 고정을 60초로 한다
- **THEN** 설명은 `lb listeners web …, lb external clear web, lb affinity web 60`이다
- **AND** 설명 글만 바꾸면 `lb update web`이다

#### Scenario: 지운다

- **WHEN** VIP가 `10.10.0.50`인 `web`을 지운다
- **THEN** 설명은 `lb delete web (10.10.0.50)`이다

#### Scenario: 자동 확장 설정을 바꾼다

- **WHEN** 기존 설정을 일시정지하거나 없앤다
- **THEN** 감사 설명에 일시정지 시 `lb autoscale`과 이름·`paused`·원본·상한·문턱·기간을 더하고 해제 시 `lb autoscale clear`와 이름을 더한다

#### Scenario: 프록시와 TLS를 켠다

- **WHEN** `front`에 기본 크기로 프록시를 켜고 TLS 리스너를 둔다
- **THEN** 설정 설명에 `lb proxy front on count 2 vcpus 1 memory 256 folder /`가 들어간다
- **AND** 리스너에는 `tcp/443 tls`처럼 TLS 사용 여부를 붙이고 규칙의 멤버도 함께 적는다

### Requirement: orbivisorctl lb는 읽은 부하 분산기에서 준 항목만 고쳐 쓴다

`orbivisorctl`의 `lb member add`·`lb member remove`·`lb health set`·`lb external set`·`lb external clear`는 부하 분산기를 읽어 준 항목만 고치고, 읽은 리비전을
`If-Match`로 보내야 한다(SHALL).

#### Scenario: 만들고 멤버를 더한다

- **WHEN** `lb create web-lb --network t1 --listener tcp/80 --affinity 60`과 `lb member add web-lb tcp/80 web1@8080`을 부른다
- **THEN** 앞은 멤버 없는 리스너로 만들고, 뒤는 `web1`의 첫 NIC의 MAC과 포트 8080을 읽은 리비전으로 보낸다
- **AND** `lb create`는 `--listener`가 하나 이상 있어야 한다

#### Scenario: 멤버를 적는 법

- **WHEN** 멤버로 `web2:1@8080`, `web2`, `10.20.0.30:80`을 적는다
- **THEN** 차례로 `web2`의 둘째 NIC의 8080, 첫 NIC의 리스너 포트, 주소 `10.20.0.30`의 80이다

#### Scenario: 이미 있거나 없는 멤버

- **WHEN** 이미 있는 멤버를 더하거나 없는 멤버를 빼거나, 없는 리스너를 적는다
- **THEN** 바꾸는 요청을 보내지 않고 실패한다

#### Scenario: 건강 검사의 일부만 준다

- **WHEN** `lb health set web-lb tcp/80 --interval 10`을 부른다
- **THEN** 나머지는 지금 값, 없으면 시간 제한 3초·`rise` 2·`fall` 3이다
- **AND** `--off`는 건강 검사를 없애고 다른 값과 함께 쓸 수 없다

#### Scenario: 목록과 보기

- **WHEN** `lb list`와 `lb get`을 부른다
- **THEN** 목록의 `MEMBERS`는 `2 (1/2 up)`처럼 수와 살아 있는 수이고, 보기는 멤버마다 건강과 까닭, 경고를 보인다
- **AND** 닿지 않는 VIP의 까닭은 `lb get`이, `live_error`는 둘 다 표준 오류로 알린다
- **AND** `lb delete`는 확인을 묻지 않고 지운다

#### Scenario: 바깥 VIP

- **WHEN** `lb create web-lb --network t1 --listener tcp/80 --external ext,ip=203.0.113.130 --folder /tenant-a`와 `lb external set web-lb ext`를 부른다
- **THEN** 앞은 폴더 경로를 id로 바꿔 보내고 정해진 VIP와 바깥 VIP를 알리며, 뒤는 바꾼 뒤 다시 읽어 저장된 바깥 VIP를 알린다
- **AND** 응답의 `orbivisor-warning`은 표준 오류로 알린다

### Requirement: 웹은 서버가 거절할 입력을 보내기 전에 거른다

웹의 부하 분산기 화면(`/load-balancers`)은 만들고 고칠 때 리스너의 겹침·포트·건강 검사 범위를 먼저 검사하고, 닿는 네트워크의 NIC만 멤버
후보로 내놓으며 그 가운데 템플릿의 것과 MAC이나 IPv4 주소가 없는 것은 까닭과 함께 막아야 한다(SHALL).

#### Scenario: SDN을 세우기 전이다

- **WHEN** SDN이 준비되지 않은 클러스터에서 화면을 연다
- **THEN** 만들기 단추가 막히고 SDN을 먼저 세우라는 안내가 나온다

#### Scenario: 멤버를 고른다

- **GIVEN** `t1`에 IPv4 주소가 없는 NIC의 VM `bare`와 템플릿 `gold`가 있고, 같은 라우터의 `t2`에 VM `api`가 있다
- **WHEN** VIP 네트워크 `t1`의 리스너에서 멤버를 고른다
- **THEN** `api`는 고를 수 있고 `bare`와 `gold`는 까닭과 함께 막혀 있다
- **AND** 그 라우터에 잇지 않은 네트워크의 NIC는 목록에 없다

#### Scenario: 라우터를 읽을 수 없다

- **GIVEN** 사용자가 라우터를 읽을 수 없고, `t1`과 `t2`가 저마다 어떤 라우터에 이어져 있다
- **WHEN** VIP 네트워크 `t1`의 리스너에서 멤버를 고른다
- **THEN** 라우터에 이어진 오버레이 네트워크 모두의 NIC가 후보이고, 닿지 않는 것을 고르면 서버가 400 `lb_member_unreachable`로 거절한다

#### Scenario: 비슷하게 만든다

- **GIVEN** 부하 분산기 `web-lb`에 VIP와 `ext`의 바깥 VIP가 있다
- **WHEN** 그 줄의 메뉴에서 "비슷하게 만들기"를 골라 그대로 만든다
- **THEN** 네트워크·리스너·멤버·외부 네트워크는 같고, 이름은 `web-lb-2`이며, VIP와 바깥 VIP의 주소는 보내지 않아 서버가 고른다

#### Scenario: 같은 리스너를 두 번 둔다

- **WHEN** `tcp/80`이 있는데 둘째 리스너도 `tcp/80`으로 두고 만든다
- **THEN** 요청을 보내지 않고 둘째 리스너에 오류를 보인다

#### Scenario: 새 부하 분산기의 자동 확장 원본을 제외했다

- **WHEN** VIP 네트워크를 고르고 리스너 대상 VM 중 하나를 원본으로 선택한 뒤 모든 리스너에서 해당 VM을 뺀다
- **THEN** 원본 후보에는 현재 선택한 대상 VM만 남고, 제거한 VM은 원본을 고르지 않은 것으로 처리해 만들기를 막는다
- **AND** VIP 네트워크를 고르기 전에는 네트워크 선택을 먼저 안내한다

#### Scenario: 자동 확장 설정이 있는 항목으로 비슷하게 만들기

- **WHEN** 기존 부하 분산기를 바탕으로 새 항목을 만든다
- **THEN** 중복되지 않는 이름을 고르고 VIP와 외부 주소를 비운다. 자동 확장 설정도 복사하지 않는다

### Requirement: 웹의 고치기는 바깥 VIP를 바꿨을 때만 보낸다

웹은 부하 분산기를 고치거나 지울 때 읽은 리비전을 `If-Match`로 보내고, 고칠 때 `external`은 사용자가 바깥 VIP를 바꿨을 때만 보내야 한다(SHALL).

#### Scenario: 외부 네트워크를 볼 수 없는 사용자

- **GIVEN** 사용자가 라우터와 외부 네트워크를 읽을 수 없고 `web-lb`에 `ext`의 바깥 VIP가 있다
- **WHEN** 설명만 바꿔 저장한다
- **THEN** 요청에 `external`이 없다
- **AND** 바깥 VIP의 주소를 바꾸면 `ext`와 새 주소를 보낸다

#### Scenario: 지운다

- **WHEN** 리비전 9로 읽은 `web-lb`의 메뉴에서 지우기를 고르고 확인 창에서 지우기를 누른다
- **THEN** 그때 `If-Match: 9`로 `DELETE`를 보낸다

### Requirement: 웹 목록은 멤버의 건강을 30초마다 따로 읽는다

웹은 부하 분산기 목록을 `live=false`로 읽어 변경 알림마다 다시 읽고, 멤버의 건강은 현재 상태를 읽는 요청으로 30초마다 따로 읽어 얹어야 한다(SHALL).

#### Scenario: 목록에 초당 새 연결 추이를 얹는다

- **WHEN** 목록에 부하 분산기가 하나 이상 있다
- **THEN** 건강 조회와 별개로 `GET /metrics/load-balancers`를 60초 간격으로 읽고, 각 id의 값에 `start + i × step_ms`를 붙여 그린다
- **AND** 값 배열이 없으면 `—`를 보인다. 상세 모니터 탭의 기간별 조회와 대상별 몫은 `lb-metrics`에서 다룬다

#### Scenario: 변경 알림이 온다

- **WHEN** 부하 분산기의 변경 알림이 온다
- **THEN** `live=false`인 목록만 다시 읽고 OVN을 읽는 요청은 늘지 않는다

### Requirement: 선언형 문서와 Terraform은 멤버 VM을 이름으로 적고 서버가 고른 주소를 지킨다

API는 종류 `LoadBalancer`의 문서에서 멤버의 `vm`을 VM 이름으로 읽고, 문서에 없는 VIP의 주소와 외부 네트워크가 그대로인 바깥 VIP의 주소는
지금 값을 두어야 한다(SHALL).

#### Scenario: 포트만 바꾼다

- **GIVEN** VIP를 적지 않은 문서로 만든 `web`에 서버가 고른 VIP가 있다
- **WHEN** 리스너 포트를 80에서 81로 바꿔 적용한다
- **THEN** 계획은 바꾸기 하나이고 VIP는 그대로다
- **AND** 같은 문서를 다시 적용하면 바뀌는 것이 없다

#### Scenario: 내보낸다

- **WHEN** `web`을 문서로 내보낸다
- **THEN** 멤버의 `vm`은 `web1`이고 `monitors`는 없다

#### Scenario: 바꿀 수 없는 칸

- **WHEN** 있는 부하 분산기의 `network`나 `vip`을 다른 값으로 적은 문서를 계획한다
- **THEN** 그 칸의 `immutable` 문제로 막힌다

#### Scenario: Terraform에서 VIP 네트워크를 바꾼다

- **WHEN** `orbivisor_load_balancer`의 `network`를 바꿔 적용한다
- **THEN** 부하 분산기를 지우고 다시 만든다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 만들고 바꾸는 요청은 모든 노드가 기능을 알리고 SDN이 준비된 때만 받는다 | `crates/orbivisor-api/src/load_balancers.rs::check_autoscale` `crates/orbivisor-api/src/load_balancers.rs::require_services` | `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` `crates/orbivisor-api/tests/lb_autoscale.rs::settings_are_checked` | 시험 |
| 만들기와 바꾸기는 부하 분산기의 설정 권한과 네트워크의 할당 권한을 함께 요구한다 | `crates/orbivisor-api/src/load_balancers.rs::create_load_balancer` `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` `crates/orbivisor-api/src/authz/mod.rs::require_networks` `crates/orbivisor-api/src/authz/mod.rs::require` | — | 코드 |
| 새 멤버는 그 멤버의 VM이나 네트워크의 권한을 요구한다 | `crates/orbivisor-api/src/load_balancers.rs::require_members` `crates/orbivisor-api/src/authz/mod.rs::require_keyed` | `crates/orbivisor-api/tests/sdn_services.rs::network_config_on_a_vm_adds_it_as_a_member` | 시험 |
| 리스너와 멤버의 수와 꼴에 한도가 있다 | `crates/orbivisor-types/src/load_balancer.rs::validate` `crates/orbivisor-api/src/load_balancers.rs::check_lb` | `crates/orbivisor-types/src/load_balancer.rs::validates` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 건강 검사의 값은 정한 범위 안이고 빠진 값은 기본값이다 | `crates/orbivisor-types/src/load_balancer.rs::LbHealth` `crates/orbivisor-types/src/load_balancer.rs::validate` `crates/orbivisor-api/src/load_balancers.rs::down_in` | `crates/orbivisor-types/src/load_balancer.rs::validates` `crates/orbivisor-types/src/load_balancer.rs::storage_format_round_trips_and_validates` `crates/orbivisor-api/tests/guest_patches.rs::vms_of_one_balancer_wait_for_each_other` | 시험 |
| VIP 네트워크는 라우터에 이은 IPv4 오버레이 네트워크다 | `crates/orbivisor-api/src/load_balancers.rs::vip_router` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 바깥 VIP의 네트워크는 그 라우터의 외부다 | `crates/orbivisor-api/src/load_balancers.rs::check_lb` `crates/orbivisor-types/src/router/bgp.rs::advertised` `crates/orbivisord/src/router_bgp.rs::speakers` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` `crates/orbivisor-types/src/router/bgp.rs::advertises_only_what_goes_through_the_router` | 시험 |
| 멤버는 같은 라우터의 인터페이스에서 닿아야 한다 | `crates/orbivisor-api/src/load_balancers.rs::member_target` `crates/orbivisor-api/src/load_balancers.rs::check_lb` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| VIP는 서버가 고르거나 할당 범위 안에서 받는다 | `crates/orbivisor-api/src/load_balancers.rs::fill_addresses` `crates/orbivisor-types/src/ipam.rs::in_nic_range` `crates/orbivisor-api/src/routing.rs::ipam_error` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 바깥 VIP는 유동 IP 범위에서 받는다 | `crates/orbivisor-api/src/load_balancers.rs::fill_addresses` `crates/orbivisor-types/src/ipam.rs::allocate_from` `crates/orbivisor-types/src/ipam.rs::in_floating_range` `crates/orbivisor-api/src/routing.rs::ipam_error` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 서버가 고른 주소가 겹치면 다시 고른다 | `crates/orbivisor-api/src/load_balancers.rs::create_load_balancer` `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` `crates/orbivisor-api/src/ipam.rs::RETRIES` | — | 코드 |
| 건강 검사에 필요한 네트워크마다 출발 주소를 하나씩 잡는다 | `crates/orbivisor-api/src/load_balancers.rs::monitor_networks` `crates/orbivisor-api/src/load_balancers.rs::fill_addresses` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| VM을 고쳐 멤버 NIC의 네트워크가 바뀌면 출발 주소를 다시 고른다 | `crates/orbivisor-api/src/load_balancers.rs::refresh_monitors` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/ft_api.rs::holds` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 바꾸기는 준 칸만 바꾸고 다른 쓰기를 덮지 않는다 | `crates/orbivisor-api/src/load_balancers.rs::LoadBalancerPatch` `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 트래픽이 막힐 설정은 받고 경고한다 | `crates/orbivisor-api/src/load_balancers.rs::write_warnings` `crates/orbivisor-api/src/load_balancers.rs::member_warnings` `crates/orbivisor-api/src/load_balancers.rs::external_unrouted` `crates/orbivisor-api/src/load_balancers.rs::lb_view` | `crates/orbivisor-api/tests/sdn_services.rs::lb_warnings_count_remote_group_members` `crates/orbivisor-api/tests/lb_proxy.rs::members_say_their_rule_and_whether_proxies_reach_them` | 시험 |
| 목록과 조회는 볼 수 있는 부하 분산기만 준다 | `crates/orbivisor-api/src/load_balancers.rs::list_load_balancers` `crates/orbivisor-api/src/load_balancers.rs::get_load_balancer` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::LabelFilter` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/ovn_sync/lb.rs::desired_rows` `crates/orbivisor-types/src/alert/sdn.rs::lb_member_down` | `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec_adds_clone_members_for_each_source_listener` | 시험 |
| 보기는 VIP마다 닿는지와 까닭을 알린다 | `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/load_balancers.rs::external_unrouted` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 직접 나누는 멤버의 건강은 OVN에서 읽는다 | `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/load_balancers.rs::live_health` `crates/orbivisor-api/src/ovn_sync/mod.rs::read_monitors` | `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| 닿지 않게 된 멤버는 스펙에 두고 트래픽에서만 뺀다 | `crates/orbivisor-api/src/ovn_sync/lb.rs::desired_rows` `crates/orbivisor-types/src/load_balancer.rs::vips` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/routing.rs::check_lost_lbs` | `crates/orbivisor-api/src/ovn_sync/services_tests.rs::load_balancers_reach_the_nb_attach_and_go` `crates/orbivisor-types/src/load_balancer.rs::vips_cover_both_vips_per_protocol` | 시험 |
| 보기의 멤버 줄은 읽을 수 없는 VM을 감춘다 | `crates/orbivisor-api/src/load_balancers.rs::lb_view` `web/src/lb/MemberTable.tsx::MemberTable` | `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` `web/src/lb/LoadBalancersPage.test.tsx` | 시험 |
| 부하 분산기는 프로토콜마다 OVN 행 하나가 된다 | `crates/orbivisor-api/src/ovn_sync/lb.rs::desired_rows` `crates/orbivisor-types/src/load_balancer.rs::nb_name` `crates/orbivisor-types/src/load_balancer.rs::vips` `crates/orbivisor-types/src/lb_proxy.rs::front_spec` | `crates/orbivisor-api/src/ovn_sync/services_tests.rs::a_load_balancer_becomes_a_row_per_protocol_attached_to_the_router_and_its_switches` `crates/orbivisor-api/src/ovn_sync/services_tests.rs::load_balancers_reach_the_nb_attach_and_go` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisor-types/src/lb_proxy.rs::ovn_sees_the_proxies_only_once_they_serve` | 시험 |
| OVN은 앞단의 NIC 멤버만 검사하고 죽은 멤버를 뺀다 | `crates/orbivisor-types/src/load_balancer.rs::health_rows` `crates/orbivisor-types/src/load_balancer.rs::ip_port_mappings` | `crates/orbivisor-types/src/load_balancer.rs::health_rows_and_mappings` `crates/orbivisor-api/src/ovn_sync/services_tests.rs::a_load_balancer_becomes_a_row_per_protocol_attached_to_the_router_and_its_switches` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| 자동 확장 복제가 남지 않았을 때 지우고 주소를 푼다 | `crates/orbivisor-api/src/load_balancers.rs::delete_load_balancer` | `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` `crates/orbivisor-api/tests/lb_autoscale.rs::turning_it_off_keeps_the_clones_as_members` | 시험 |
| 건강 검사 실패는 부하 분산기마다 조건별로 한 건으로 모은다 | `crates/orbivisor-types/src/alert/sdn.rs::lb_member_down` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-types/src/alert/sdn/tests.rs::lb_member_down_per_load_balancer` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` `crates/orbivisor-types/src/alert/sdn/tests.rs::lb_no_members_needs_every_member_dead` | 시험 |
| 쓰기는 바뀐 것을 감사 설명에 남긴다 | `crates/orbivisor-api/src/load_balancers.rs::listener_note` `crates/orbivisor-api/src/load_balancers.rs::lb_change` `crates/orbivisor-api/src/load_balancers.rs::delete_load_balancer` `crates/orbivisor-api/src/load_balancers.rs::autoscale_note` `crates/orbivisor-api/src/load_balancers.rs::proxy_note` | — | 코드 |
| orbivisorctl lb는 읽은 부하 분산기에서 준 항목만 고쳐 쓴다 | `crates/orbivisorctl/src/lb.rs::patch_lb` `crates/orbivisorctl/src/lb.rs::member_value` `crates/orbivisorctl/src/lb.rs::lb` `crates/orbivisorctl/src/lb.rs::print_lb` | `crates/orbivisorctl/src/lb.rs::create_and_member_add_send_the_spec` `crates/orbivisorctl/src/lb.rs::listeners_and_externals_parse` `crates/orbivisorctl/src/lb.rs::rows_show_health_and_reasons` | 시험 |
| 웹은 서버가 거절할 입력을 보내기 전에 거른다 | `web/src/lb/lb.ts::checkListeners` `web/src/lb/lb.ts::memberChoices` `web/src/lb/LoadBalancersPage.tsx::LoadBalancersPage` `web/src/lb/lb.ts::memberNetworks` `web/src/lb/create/LbCreate.tsx::fromLb` `web/src/lb/create/LbCreate.tsx::autoscaleSources` `web/src/lb/create/LbCreate.tsx::checkedAutoscale` | `web/src/lb/LoadBalancersPage.test.tsx` | 시험 |
| 웹의 고치기는 바깥 VIP를 바꿨을 때만 보낸다 | `web/src/lb/create/LbCreate.tsx::externalChanged` `web/src/lb/create/LbCreate.tsx::lbRequest` `web/src/lb/LoadBalancersPage.tsx::LoadBalancersPage` | `web/src/lb/LoadBalancersPage.test.tsx` | 시험 |
| 웹 목록은 멤버의 건강을 30초마다 따로 읽는다 | `web/src/lb/lb.ts::useLoadBalancers` `web/src/lb/lb.ts::withHealth` `web/src/lb/monitor/monitor.ts::useLbRates` `web/src/lb/LoadBalancersPage.tsx` | `web/src/lb/LoadBalancersPage.test.tsx` `web/src/lb/monitor/MonitorTab.test.tsx` | 시험 |
| 선언형 문서와 Terraform은 멤버 VM을 이름으로 적고 서버가 고른 주소를 지킨다 | `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::LbAdapter` `terraform/internal/resources/kinds.go` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::load_balancers_name_their_member_vms_and_keep_server_addresses` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 여러 게스트를 패치할 때의 건강 판정 조건을 반영했다. 같은 부하 분산기의 VM 간 대기는 모의 시험, 결과 미상은 코드에서 확인했다.

- **계보**: 계획 67(부하 분산기·바깥 VIP·건강 검사·경보 — 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` 7·11·13절과 18절의 스테이지 보고, 리뷰에서 고친 것), 88(멤버
  권한에 VM의 `network.config`, 울타리 레이블, 레이블 거르기), 89(원격 그룹 규칙의 경고). 계획 문서 셋은 부하 분산을 말하는 줄만 검색해 읽었다. 계획 178의 프록시·TLS·관찰과 계획 184의 바깥 VIP 광고도 대조했다.
- **실기 확인**: 안내서와 설계 18절은 노드 하나의 OVN 시험과 한 러너의 컨테이너 셋에서 잰 값을 적고, 계획 88 실행 기록은 실험실에서 쿠버네티스의 부하 분산 서비스에 닿은 것을 한 번 적는다.
  `docs/architecture.md`의 "계획 67에서 확인하지 못한 것"은 죽은 멤버를 빼는 시간을 간격 2초·`fall` 2로만 쟀고 기본값(5초·3번, 약 15초)은 재지 않았다고 적는다. 실제 하드웨어 장애의
  넘김 시간은 대장의 `U-88`이다. 둘 다 이 스펙의 요구사항이 아니어서 `(실기 미확인)`을 붙인 것은 없다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` 폴더 권한과 할당량의 표, `lb member add`의 도움말 — NIC 멤버는 그 VM의 `vm.config`가 있어야 한다 — `network.config`로도 된다(`docs/guide/folders.md`는
    맞게 적는다). `crates/orbivisor-api/src/load_balancers.rs::require_members`
  - 같은 표 — 바깥 VIP는 공급자 네트워크의 `network.assign`이 있어야 한다 — 외부 네트워크가 그대로면 주소만 바꿔도 그 권한을 보지 않는다. `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer`
  - `docs/guide/network.md` 부하 분산의 API — 보기의 멤버에 `address`가 있다 — 칸 이름은 `ip`다. `crates/orbivisor-api/src/load_balancers.rs::LbMemberView`
  - 같은 절 — 읽을 수 없는 VM의 멤버는 VM id·MAC·주소 없이 건강만 나온다 — 그 줄에 `reason`과 `warning`도 남고, 같은 답의 `spec.listeners`에는 VM id와 MAC이 그대로다. `crates/orbivisor-api/src/load_balancers.rs::lb_view`
  - 같은 절의 `lb get` 출력 예 — `MEMBER`가 `web2:1`이나 멤버의 주소다 — `<VM 이름>/<MAC>`이나 `address`이고, 표 앞에 리스너마다 한 줄이 더 나온다. `crates/orbivisorctl/src/lb.rs::member_row`
  - 같은 절 — 웹 고치기는 바꾼 칸만 `PATCH`한다 — 설명·리스너·출발지 고정은 늘 보내고, 바깥 VIP와 프록시는 바꿨을 때만 보낸다. `web/src/lb/create/LbCreate.tsx::lbRequest`
  - `docs/guide/web-ui.md`의 부하 분산 줄 — 만들기·고치기가 대화상자이고 멤버 후보는 읽을 수 있는 같은 라우터의 NIC만이다 — 옆 서랍의 작성기이고, 라우터를 읽을 수 없으면 라우터에 이어진 오버레이
    네트워크 모두의 NIC를 내놓는다. `web/src/lb/lb.ts::memberNetworks`
  - `lb member`의 도움말 — VM NIC 멤버의 포트도 뒤에 `:PORT`로 적는다 — VM 멤버는 `@PORT`이고 `:` 뒤는 NIC 순번이나 MAC으로 읽는다(`lb member add`의 도움말은 맞게 적는다). `crates/orbivisorctl/src/lb.rs::member_value`
- **시험 범위** 여러 리스너의 결합과 빈 프로토콜의 UDP 제외, 작은 그래프의 조회 간격·빈 칸은 코드로 확인했다.
- **시험이 없는 시나리오**: 근거가 `시험`인 요구사항 안에서 코드로만 확인한 것이다. 자동 확장 변경 감사와 비슷하게 만들기의 설정 초기화도 코드로 확인했다.
  - HTTP 규칙으로 옮긴 멤버의 권한, 프록시 네트워크의 출발 주소, BGP의 실제 전달과 단독 광고 해제는 코드로 보았다. BGP 시험은 유동 IP와 부하 분산기 광고를 함께 끈다.
  - 기능: "읽기와 지우기". 새 멤버: "이미 있던 멤버". VIP 네트워크: "공급자 네트워크나 브리지 네트워크", "없는 네트워크". 멤버가 닿는지: "쓸 수 없는 VM이나 NIC".
  - VIP: "범위 밖의 주소를 준다", "예약 주소를 준다", "쓰는 주소이거나 남은 주소가 없다"(시험은 VM이 VIP를 달라는 쪽만 본다). 바깥 VIP: "범위 밖의 주소를 준다", "관리자도 줄 수 없는 주소",
    "외부 네트워크에 IPv4 서브넷이 없다". 출발 주소 다시 고르기: "고를 주소가 없다".
  - 경고: "보안 그룹이 없는 NIC", "보기의 멤버 줄"(웹 시험은 가짜 응답의 경고를 하나씩 옮기는 것만 본다). 보기: "게이트웨이 노드가 없다"(웹 시험은 가짜 응답을 쓴다), "OVN을 읽지 못한다".
  - 닿지 않게 된 멤버: "멤버 NIC의 주소가 바뀐다", "멤버만 있는 네트워크를 라우터에서 뗀다". 지우기: "낡은 리비전". CLI: "이미 있거나 없는 멤버", "건강 검사의 일부만 준다".
  - 선언형 문서와 Terraform: "Terraform에서 VIP 네트워크를 바꾼다", "바꿀 수 없는 칸".
  - 일부만 시험이 보는 것: 바꾸기의 기능 게이트, 주소 멤버의 `network.assign`, 게이트웨이 후보가 없다는 경고, 상태 `error`, 건강 검사가 없으면 OVN을 읽지 않는 것, `missing`의 보기, `network.config`만으로 지우기,
    주소 멤버뿐인 부하 분산기의 경보와 120초(부하 분산기 조건으로는 없음)·SDN 미준비, CLI의 NIC 순번·표준 오류·`lb external`과 `lb delete`, 웹의 30초 주기와 라우터 밖 NIC가 빠지는 것.
  - 근거가 `코드`인 요구사항에서 시험이 보는 것: 바꾸기의 VIP 유지와 `external: null`, 만들기의 감사 설명(`load_balancers`), 맞는 레이블이 없는 목록(`crates/orbivisor-api/tests/k8s_fence.rs`).
  - Terraform의 `TestAccNetworking`은 개발 서버가 있어야 돌고, 멤버 없는 부하 분산기를 만들고 지우는 것만 보아 근거로 적지 않았다.
  - “볼 수 없는 VM을 새 멤버로 지정한다”의 저장 요청은 코드로 확인했다. 같은 검사를 쓰는 예행의 404는 `crates/orbivisor-api/tests/rehearsals.rs::an_id_does_not_give_away_a_hidden_name`이 확인한다.
  - “이중화 중인 VM의 멤버 NIC를 옮긴다”의 편집 거절과 출발 주소 유지 여부는 코드로 확인했다.
- **다루지 않는 것**:
  - 프록시의 VM과 HTTP 규칙은 `lb-proxy`, 인증서는 `lb-tls`, 프록시의 멤버 건강·경보는 `lb-proxy-metrics`, 외부 VIP의 BGP 세션과 경로 교환은 `router-bgp`가 다룬다.
  - VIP 네트워크를 라우터에서 떼기와 외부 바꾸기를 막는 409 `lb_in_use` — `sdn-routers`. 부하 분산기가 쓰는 네트워크의 지우기 — `networks`. 게이트웨이 후보 — `sdn-gateway-nodes`.
  - 한 네트워크의 주소를 둘이 쓰지 못하는 규칙, 옮기는 중인 주소, 주소 목록의 `lb-vip`·`lb-monitor` — `ipam-dhcp`. 유동 IP — `floating-ips`.
  - OVN 행을 옮기는 방식(묶음, 실패, 다시 맞추기, 남의 행) — `sdn-chassis`. 여기에는 행의 내용과 붙이는 곳만 있다.
  - 할당량 `load_balancers`와 바깥 VIP가 `floating_ips`로도 세지는 것 — `folder-quotas`. 폴더 옮기기와 웹 만들기의 폴더 칸 — `folder-members`. 객체 권한과 지운 뒤의 정리 — `permissions`.
  - 기능 `sdn-services`로 함께 여는 것: NIC `qos` — `vm-nics`, 옮기기 — `network-migration`, OVN 접근 잠금 — `sdn-lockdown`, 경보 규칙의 SDN 조건 — `alert-rules`.
  - 권하는 규칙 `sdn-lb-member-down`(warning, 30초)과 `sdn-lb-no-members`(critical, 30초) — `alert-defaults`. 경보의 지속 시간과 해제 — `alerts`. 변경 알림에 `vip_state`·`members`가 없는 것 — `watch-stream`.
  - 문서의 계획과 적용 — `declarative-apply`. 쿠버네티스 서비스가 만드는 부하 분산기 — `kubernetes`. 토큰의 울타리 레이블 — `api-tokens`. 구성도 — `network-topology`. 흐름의 상대 — `flow-collect`.
  - 내장 VIP(클러스터 API의 주소)는 다른 것이다 — `api-availability`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 의문(`Q-1979`): 프록시 통신의 허용 여부는 각 프록시 주소 대신 VIP로 검사한다. VIP만 허용하거나 프록시 주소만 허용한 보안 그룹이면 실제 통신과 경고가 다를 수 있다. `crates/orbivisor-api/src/load_balancers.rs::member_warnings`.
  - `Q-923`에서 멤버 VM은 제외했다. `require_members`가 `require_keyed`에 멤버 id를 넘긴다. 자동 확장 원본은 `check_autoscale`이 VM을 찾은 뒤 권한을 보므로 여전히 해당한다. 별개로 `Q-1241`(`live_error`의 글 — 부하 분산기의 보기도 OVN 오류를 그대로 준다).
  - 결함 의심: 닿지 않는 멤버가 하나라도 남아 있으면 다른 칸도 바꾸지 못한다. 지금 동작 — `PATCH`는 설명만 바꾸거나 바깥 VIP만 떼도 모든 멤버를 다시 보아 400 `lb_member_unreachable`이고, 그 멤버를 뺀
    `listeners`를 함께 주어야 받는다. CLI `lb member remove`는 먼저 VM을 읽으므로 지운 VM의 멤버를 빼지 못한다. 의심하는 까닭 — 설계 7.1절은 깨진 멤버를 스펙에 남겨 두기로 했다. 앵커 —
    `crates/orbivisor-api/src/load_balancers.rs::check_lb`, `crates/orbivisorctl/src/lb.rs::member_value`.
  - 결함 의심: 멤버 NIC가 `PUT`의 네트워크 바꾸기가 아닌 길로 네트워크를 떠나면 출발 주소를 다시 고르지 않는다. 지금 동작 — 스냅샷 되돌리기로 네트워크가 바뀌면 새 네트워크에 출발 주소가 없는 멤버는
    검사 없이 늘 쓰인다. 되돌리기, NIC 빼기, VM 지우기 뒤에는 쓰지 않는 출발 주소가 다음 부하 분산기 쓰기까지 잡혀 있어 그 네트워크 지우기가 409 `network_in_use`가 된다. 의심하는 까닭 — VM 고치기
    (`update_vm`) 쪽은 같은 증상 둘을 고치려고 넣은 것이다. 앵커 — `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec`, `crates/orbivisor-api/src/vms.rs::update_vm`,
    `crates/orbivisor-api/src/load_balancers.rs::refresh_monitors`.
  - 결함 의심: 읽을 수 없는 라우터의 이름이 글에 나온다. 지금 동작 — 멤버가 라우터에서 닿지 않거나 외부가 맞지 않을 때 만들기·바꾸기의 400 글과 보기의 `reason`에 라우터 이름이 있고, 부른 사용자가 그 라우터를
    읽을 수 있는지는 보지 않는다. 의심하는 까닭 — 안내서의 권한 표는 오류 글이 읽을 수 없는 라우터를 이름 없이 센다고 적고, 라우터 쪽 409는 이름을 가린다. 앵커 —
    `crates/orbivisor-api/src/load_balancers.rs::member_target`, `crates/orbivisor-api/src/load_balancers.rs::check_lb`, `crates/orbivisor-api/src/load_balancers.rs::external_unrouted`.
  - 결함 의심: 멤버 VM의 권한을 보기 전에 그 VM의 사정이 든 400이 나간다. 지금 동작 — 부하 분산기를 쓸 수 있는 사용자가 읽을 수 없는 VM을 멤버로 주면, 닿지 않을 때의 400 글에서 VM이 있는지, 템플릿인지, NIC의
    네트워크 이름이 드러난다(VM 이름은 가린다). 의심하는 까닭 — 볼 수 없는 객체는 없는 것과 같게 답하는 것이 권한 확인의 뜻이다. `Q-923`은 권한 확인의 404 글이고 이것은 차례가 뿌리라 `Q-1272`와 가깝다.
    앵커 — `crates/orbivisor-api/src/load_balancers.rs::create_load_balancer`, `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer`.
  - 결함 의심(`Q-1372`): 웹이 같은 목록에서 감춘 멤버들의 건강을 하나로 합친다. 지금 동작 — 구분 열쇠에 규칙 번호가 생겼지만 읽을 수 없는 VM의 멤버가 같은 리스너의 같은 규칙 또는 기본 목록에 같은 멤버 포트로 둘 이상이면, 목록의 건강 막대와 서랍에서 모두 마지막 멤버의 건강으로 보인다.
    의심하는 까닭 — 서버는 멤버마다 건강을 준다. 앵커 — `web/src/lb/lb.ts::memberKey`, `web/src/lb/lb.ts::withHealth`.
  - 결함 의심(`Q-1373`): CLI가 읽을 수 없는 VM의 멤버를 주소 멤버로 보인다. 지금 동작 — `lb get`의 `MEMBER`가 `address`다. 의심하는 까닭 — 웹은 같은 응답을 "볼 수 없는 VM"으로 가른다. 앵커 —
    `crates/orbivisorctl/src/lb.rs::member_row`.
  - 의문: 읽을 수 없는 VM의 멤버에 남는 글. 설계 18절(리뷰 2 m1)은 건강과 까닭, 스펙의 `listeners`를 일부러 남긴다고 적지만(웹의 고치기가 되돌려 보낸다), 까닭과 경고의 글에 든 MAC과 네트워크 이름까지 뜻한
    것인지는 적지 않았다. 앵커 — `crates/orbivisor-api/src/load_balancers.rs::lb_view`.
  - 의문: 웹은 `vm.config`가 없는 VM의 NIC를 멤버 후보에서 막는데 서버는 `network.config`로도 받는다. 앵커 — `web/src/lb/create/LbCreate.tsx::choicesOf`.
  - 의문: Terraform의 `vip`에 다시 만들기 표시가 없어, 바꾸면 교체 대신 서버의 `immutable` 문제로 막힌다(네트워크의 `Q-1229`와 같은 꼴). 앵커 — `terraform/internal/resources/kinds.go`.
  - 의문: 웹 서랍은 지운 VM의 멤버도 "볼 수 없는 VM"으로 적는다. 서버는 지운 VM이면 `vm`을 남기고 까닭 글도 함께 나온다. 앵커 — `web/src/lb/MemberTable.tsx::MemberTable`.
  - 의문: 검사 짝의 열쇠가 멤버 포트 없는 IPv4 주소라, 같은 프로토콜에서 NIC 멤버와 주소가 같은 주소 멤버는 그 짝을 함께 쓴다. OVN이 그 주소 멤버도 검사하는지는 확인하지 않았다. 앵커 —
    `crates/orbivisor-types/src/load_balancer.rs::ip_port_mappings`.
