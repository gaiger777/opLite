# ipam-dhcp

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 65, 66, 107, 124 · 안내서 `docs/guide/network.md#주소-dhcp고정관리-안-함`

## Purpose

네트워크에 서브넷을 두면 클러스터가 VM NIC의 주소를 정하고(IPAM), 브리지·VXLAN 네트워크에서는 노드가 VM의 tap 위에서 그 주소를 DHCP로
준다(내장 DHCP). 운영자는 외부 DHCP 서버 없이 겹치지 않는 주소를 나눠 주고, 누가 어떤 주소를 쓰는지 API·CLI·웹에서 본다.

## Requirements

### Requirement: 규칙에 맞지 않는 서브넷은 받지 않는다

API는 네트워크의 서브넷이 크기·게이트웨이·할당 범위·유동 IP 범위·주소 체계·IPv6 모드 규칙을 어기면 네트워크 만들기와 서브넷 바꾸기를 400으로
거절해야 한다(SHALL).

#### Scenario: 크기

- **WHEN** 서브넷의 `cidr`가 IPv4 `/8`~`/29`나 IPv6 `/48`~`/124` 밖이다(예: `10.0.0.0/30`, `2001:db8::/125`)
- **THEN** 400 `invalid_subnet`이고 오류 글은 `subnet 1: `처럼 1부터 센 서브넷 번호로 시작한다

#### Scenario: 게이트웨이와 할당 범위

- **WHEN** `gateway`가 서브넷 밖이거나 망·브로드캐스트 주소이고, 또는 `pools`가 서브넷 밖이거나, 거꾸로이거나, 서로 겹치거나, 망·브로드캐스트·게이트웨이 주소를 품는다
- **THEN** 400 `invalid_subnet`이다
- **AND** `pools`는 16개, `dns_servers`는 4개, `description`은 200자까지다

#### Scenario: 유동 IP 범위

- **WHEN** `floating_pools`를 공급자 네트워크가 아닌 네트워크나 IPv6 서브넷에 두거나, 17개를 주거나, `pools`나 다른 `floating_pools`와 겹치게 준다
- **THEN** 400 `invalid_subnet`이다(공급자 네트워크의 IPv4 서브넷에 16개까지다)
- **AND** 서브넷 밖이거나, 거꾸로이거나, 망·브로드캐스트·게이트웨이 주소를 품은 범위도 `pools`처럼 거절한다

#### Scenario: IPv6 모드

- **WHEN** IPv4 서브넷에 `ipv6_mode`를 주거나, `2001:db8::/80`에 `slaac`이나 `dhcpv6-stateless`를 주거나, SDN 네트워크의 IPv6 서브넷에 `dhcp: true`를 준다
- **THEN** 400 `invalid_subnet`이다(`slaac`과 `dhcpv6-stateless`는 `/64`에만 준다)
- **AND** SDN 네트워크의 `2001:db8::/80`에 준 `dhcpv6-stateful`은 받는다

#### Scenario: 커널 네트워크의 IPv6

- **WHEN** 브리지나 VXLAN 네트워크의 IPv6 서브넷에 `dhcp: true`나 `ipv6_mode`를 준다
- **THEN** 400 `invalid_subnet`이다(커널 네트워크의 IPv6는 고정 주소만이다)

#### Scenario: 체계마다 하나

- **WHEN** 한 네트워크에 IPv4 서브넷 둘을 준다
- **THEN** 400이다(IPv4 하나와 IPv6 하나까지다)

### Requirement: 서브넷의 DHCP 기본값은 네트워크 종류를 따른다

API와 노드는 서브넷에 `dhcp`가 없으면 오버레이·브리지·VXLAN 네트워크의 IPv4 서브넷만 DHCP로 보고, 공급자 네트워크와 IPv6 서브넷은 DHCP가 아닌
것으로 보아야 한다(SHALL).

#### Scenario: 칸이 없을 때

- **WHEN** `dhcp` 없는 `10.0.0.0/24`를 VXLAN 네트워크와 공급자 네트워크에 각각 둔다
- **THEN** VXLAN 네트워크에서는 DHCP이고 공급자 네트워크에서는 DHCP가 아니다

#### Scenario: 준 값

- **WHEN** 같은 서브넷에 `dhcp: false`나 `dhcp: true`를 준다
- **THEN** 네트워크 종류와 관계없이 준 값을 따른다

### Requirement: 커널 네트워크의 서브넷은 모든 노드가 `kernel-ipam`을 알 때만 받는다

API는 `kernel-ipam`을 알리지 않은 노드가 하나라도 있으면 브리지·VXLAN 네트워크의 서브넷을 만들거나 바꾸는 요청과 그 네트워크 NIC의 `ips`가 든 VM
요청을 검증보다 먼저 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만들고 바꾼다

- **GIVEN** `kernel-ipam`을 알리지 않은 노드가 있다
- **WHEN** `subnets`가 든 VXLAN 네트워크를 만들거나, 서브넷 없는 VXLAN 네트워크를 `PATCH /networks/{key}`로 바꾼다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 NIC 주소를 준다

- **GIVEN** `kernel-ipam`을 알리지 않은 노드가 있다
- **WHEN** 브리지 네트워크 NIC의 `ips`를 준 `POST /vms`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 쓰는 IPv6 서브넷의 모드는 바꾸지 못한다

API는 `ipv6_mode`가 달라지는 서브넷의 주소를 VM NIC가 쓰면 409 `subnet_in_use`로 거절해야 한다(SHALL).

#### Scenario: SLAAC를 상태 있는 DHCPv6으로

- **GIVEN** `fd00:60::/64`(`ipv6_mode: slaac`)의 주소를 NIC가 쓴다
- **WHEN** `PATCH /networks/{key}`로 같은 서브넷을 `dhcpv6-stateful`로 바꾼다
- **THEN** 409 `subnet_in_use`이다

### Requirement: 더한 서브넷의 주소는 주소가 하나도 없는 NIC에만 준다

API는 서브넷을 더하는 요청에서 주소가 하나도 없는 NIC에만 새 서브넷의 주소를 주고, 채우지 못한 VM이 남으면 요청을 되돌리지 않고 경고로
알려야 한다(SHALL).

#### Scenario: 주소가 하나도 없는 NIC

- **GIVEN** 서브넷 없는 SDN 네트워크 `l2`에 VM `a`와 `b`의 주소 없는 NIC가 있다
- **WHEN** `PATCH /networks/l2`로 `10.20.0.0/29`와 `fd20::/64`를 더한다
- **THEN** 200이고 같은 요청에서 `a`의 NIC는 `10.20.0.2`·`fd20::2`, `b`의 NIC는 `10.20.0.3`·`fd20::3`을 받는다
- **AND** 켜진 VM의 NIC도 받고 템플릿의 NIC는 받지 않는다

#### Scenario: 이미 주소가 있는 NIC

- **GIVEN** NIC가 IPv4 주소만 가졌다
- **WHEN** IPv6 서브넷을 더한다
- **THEN** 그 NIC는 IPv6 주소를 받지 않는다

#### Scenario: 네트워크를 쓴 뒤 채우지 못한 VM

- **GIVEN** 네트워크를 쓴 뒤 그 사이 바뀌는, 부른 사용자가 읽을 수 있는 VM이 있다
- **WHEN** API가 VM마다 열 번까지 다시 골라도 쓰지 못한다
- **THEN** 200이고 응답 헤더 `orbivisor-warning`이 그 VM 이름과 `orbivisorctl network ips <네트워크> --fill`을 알린다

### Requirement: 새 NIC는 체계마다 가장 낮은 빈 주소를 받는다

API는 주소를 관리하는 네트워크에 새로 붙는 NIC(새 VM, 새 MAC, 바꾼 네트워크)에 서브넷마다 할당 범위에서 가장 낮은 빈 주소를 주고, 빈 주소가 없으면
409 `ip_exhausted`로 거절해야 한다(SHALL).

#### Scenario: 예약과 이미 쓰는 주소를 건너뛴다

- **GIVEN** 서브넷이 `10.10.0.0/29`와 `2001:db8::/64`이고 VM `a`가 `10.10.0.2`·`2001:db8::2`를 쓴다
- **WHEN** 그 네트워크의 NIC를 가진 VM `b`를 만든다
- **THEN** `b`의 NIC는 `10.10.0.3`·`2001:db8::3`을 받는다(망·브로드캐스트·게이트웨이 주소는 늘 예약이다)
- **AND** 다른 네트워크에 같은 `cidr`가 있으면 그쪽에서는 `10.10.0.2`부터 다시 준다

#### Scenario: 할당 범위와 유동 IP 범위

- **GIVEN** `pools`가 `10.0.0.10-10.0.0.11`과 `10.0.0.20-10.0.0.20`이고 앞의 둘은 쓰인다
- **WHEN** 새 NIC를 붙인다
- **THEN** `10.0.0.20`을 받는다
- **AND** 공급자 네트워크의 `floating_pools`에서는 NIC에 저절로 주지 않는다

#### Scenario: 다 찼다

- **GIVEN** `/29`의 줄 수 있는 주소 다섯을 모두 쓴다
- **WHEN** 주소 없이 새 NIC를 붙인다
- **THEN** 409 `ip_exhausted`이다

### Requirement: 준 주소는 서브넷 안의 빈 주소여야 한다

API는 NIC의 `ips`로 새로 준 주소가 서브넷 밖이거나 예약 주소이면 400으로, 다른 것이 쓰면 409 `ip_in_use`로, 서브넷 없는 브리지·VXLAN·`user` 네트워크의
NIC이면 400 `ips_without_subnet`으로 거절해야 한다(SHALL).

#### Scenario: 할당 범위 밖

- **GIVEN** 오버레이나 VXLAN 네트워크다
- **WHEN** 할당 범위 밖이지만 서브넷 안인 빈 주소를 준다
- **THEN** 그 주소를 받고, 주지 않은 체계는 서브넷에서 채운다

#### Scenario: 쓰는 주소

- **WHEN** VM `b`가 쓰는 주소를 준다
- **THEN** 409 `ip_in_use`이고, 부른 사용자가 `b`를 읽을 수 있을 때만 오류 글에 `b`가 나온다

#### Scenario: IPv4 대응 IPv6

- **WHEN** `::ffff:10.10.0.5`를 준다
- **THEN** `10.10.0.5`로 저장한다
- **AND** `::ffff:10.10.0.5`와 `10.10.0.6`을 함께 주면 IPv4 둘이므로 400이다

### Requirement: 물리 망에 닿는 네트워크에서는 할당 범위 안의 주소만 고른다

API는 루트 `cluster.admin`이 아닌 사용자가 공급자 네트워크나 서브넷 있는 브리지 네트워크의 NIC에 할당 범위 밖이거나 `floating_pools` 안인 주소를 주면
400으로 거절해야 한다(SHALL).

#### Scenario: 브리지 네트워크

- **GIVEN** 브리지 네트워크 `lan`의 `pools`가 `192.168.5.100-192.168.5.199`다
- **WHEN** 역할이 `operator`인 사용자가 `192.168.5.20`을 준다
- **THEN** 400이고, 주소 없이 만들면 `192.168.5.100`을 받는다
- **AND** 관리자가 `192.168.5.20`을 주면 받는다

#### Scenario: 이미 가진 주소

- **GIVEN** NIC가 할당 범위 밖 주소를 이미 가졌다
- **WHEN** 비관리자가 그 주소 그대로 VM을 고친다
- **THEN** 이 검사로 거절하지 않는다(VXLAN과 오버레이 네트워크도 이 검사를 하지 않는다)

### Requirement: 있던 NIC의 주소는 요청이 바꾸지 않는 한 그대로다

API는 MAC과 네트워크가 같은 NIC가 주소 없이 오면 저장된 주소를 그대로 두어야 한다(SHALL).

#### Scenario: 주소를 모르는 클라이언트

- **GIVEN** NIC가 `10.10.0.2`를 쓴다
- **WHEN** `ips` 없이 메모리만 바꾼 `PUT /vms/{key}`를 보낸다
- **THEN** 200이고 NIC는 `10.10.0.2`를 그대로 쓴다

#### Scenario: 주소가 없던 NIC

- **GIVEN** 있던 NIC에 주소가 없다
- **WHEN** 주소 없이 VM을 고친다
- **THEN** 주소를 저절로 채우지 않는다

#### Scenario: 할당 범위를 줄였다

- **GIVEN** 서브넷의 `pools`를 줄여 NIC의 주소가 할당 범위 밖이 되었다
- **WHEN** 주소 없이 VM을 고친다
- **THEN** 200이고 NIC는 그 주소를 그대로 쓴다

#### Scenario: 주소를 놓는다

- **WHEN** 꺼진 VM의 주소를 `10.10.0.9`로 바꾼다
- **THEN** 옛 주소 `10.10.0.2`는 풀리고 다음 새 NIC가 받는다
- **AND** 꺼진 VM의 NIC도 주소를 쥐고 있고, NIC를 떼거나 VM을 지우면 그 주소가 풀린다

### Requirement: 템플릿은 주소를 갖지 않는다

API는 VM을 템플릿으로 저장할 때 NIC의 주소를 지우고, 템플릿의 NIC는 쓰는 주소로 세지 않아야 한다(SHALL).

#### Scenario: 템플릿으로 바꾼다

- **GIVEN** VM `a`가 `10.10.0.9`를 쓴다
- **WHEN** `POST /vms/a/template`을 부른다
- **THEN** 200이고 `a`의 NIC에 `ips`가 없으며, 다른 VM이 `10.10.0.9`를 받을 수 있다

### Requirement: 한 네트워크의 주소는 하나만 쓴다

클러스터는 한 네트워크의 같은 주소를 템플릿 아닌 VM NIC, 라우터 외부 주소, 유동 IP, 부하 분산기 가운데 둘이 쓰는 쓰기를 거절하고, API는 VM을
만들거나 고칠 때 저절로 고른 주소가 그렇게 거절되면 다섯 번까지 다시 골라야 한다(SHALL).

#### Scenario: 유동 IP가 쓰는 주소

- **GIVEN** 유동 IP가 공급자 네트워크 `ext`의 `203.0.113.4`를 쓴다
- **WHEN** 같은 네트워크 NIC에 `203.0.113.4`를 준다
- **THEN** 409 `ip_in_use`이고 오류 글은 `by a router, floating IP, load balancer or network migration`이라고 한다
- **AND** 저절로 고르면 `203.0.113.4`를 건너뛴다

#### Scenario: 두 노드가 동시에 고른다

- **GIVEN** 두 API 노드가 같은 빈 주소를 동시에 골라 VM을 만든다
- **WHEN** 하나가 먼저 커밋된다
- **THEN** 나머지는 필드 `ip`의 겹침으로 거절되고 다른 주소를 다시 고른다
- **AND** 직접 준 주소였으면 409 `ip_in_use`로 끝난다

### Requirement: 옮기는 중인 주소는 다른 NIC에 주지 않는다

API는 끝나지 않은 네트워크 옮기기가 대상 네트워크에 잡아 둔 주소와, 켜진 VM의 주소 전환이 잡은 옛 주소(시한이 지나도 전환 칸이 남아 있으면 — `live-nic-ip`)를 쓰는 주소로 세어야 한다(SHALL).

#### Scenario: 네트워크 옮기기의 계획 주소

- **GIVEN** `lan`에서 `tenant`로 옮기는 중인 VM의 계획 주소가 `10.0.0.5`이고, `lan`에 남은 VM의 cloud-init 고정 주소가 대상 서브넷 안의 `10.0.0.4`다
- **WHEN** `tenant`에 새 NIC를 붙인다
- **THEN** 두 주소를 주지 않는다
- **AND** 옮기기가 끝나면 이 까닭으로는 더 막지 않는다

#### Scenario: 주소 전환

- **GIVEN** 켜진 VM의 NIC가 새 주소로 바뀌는 중이고 옛 주소 `10.30.0.5`도 아직 받는다
- **WHEN** 다른 VM NIC에 `10.30.0.5`을 준다
- **THEN** 409 `ip_in_use`이다

### Requirement: SLAAC 서브넷의 NIC 주소는 MAC에서 정해진다

API는 `ipv6_mode`가 `slaac`이나 `dhcpv6-stateless`인 서브넷의 NIC에 MAC의 EUI-64 주소를 주고 다른 주소를 주면 400으로 거절해야 한다(SHALL).

#### Scenario: EUI-64

- **GIVEN** 서브넷이 `fd00:60::/64`(`slaac`)다
- **WHEN** MAC `52:54:00:12:34:56`인 NIC를 만든다
- **THEN** 주소는 `fd00:60::5054:ff:fe12:3456`이다
- **AND** `fd00:60::5`를 주면 400이고 오류 글에 `EUI-64`가 나온다

#### Scenario: 상태 있는 DHCPv6

- **WHEN** 서브넷의 `ipv6_mode`가 `dhcpv6-stateful`이거나 없다
- **THEN** 주소는 할당 범위의 가장 낮은 빈 주소다

### Requirement: 주소를 관리하는 NIC의 cloud-init 주소 칸은 비워 둔다

API는 SDN 네트워크나 서브넷 있는 네트워크의 NIC 자리인 `cloud_init.networks[i]`에 빈 `{}`가 아닌 값이 있으면 400 `cloud_init_managed_nic`으로
거절해야 한다(SHALL).

#### Scenario: DHCP를 적었다

- **WHEN** 서브넷 있는 브리지 네트워크 NIC의 자리에 `{"ipv4": {"mode": "dhcp"}}`를 준다
- **THEN** 400 `cloud_init_managed_nic`이다

#### Scenario: 뒤 NIC만 적는다

- **GIVEN** 첫 NIC는 주소를 관리하는 네트워크, 둘째 NIC는 서브넷 없는 브리지 네트워크다
- **WHEN** `networks`에 `{}`와 둘째 NIC의 고정 주소를 준다
- **THEN** 받는다

### Requirement: 관리하는 NIC의 network-config는 IPAM 주소로 적는다

노드는 cloud-init이 있는 VM을 켤 때 주소를 관리하는 NIC를 DHCP IPv4 서브넷이면 `dhcp`로, DHCP가 아닌 IPv4 주소면 `static`으로, IPv6 주소면 `static6`이나
라우터에 이은 네트워크의 `ipv6_mode`에 맞는 항목으로 network-config에 적어야 한다(SHALL).

#### Scenario: 고정 주소 서브넷

- **GIVEN** 브리지 네트워크 서브넷이 `192.168.10.0/24`(`dhcp: false`, 게이트웨이 `192.168.10.1`, DNS `192.168.10.53`)다
- **WHEN** 주소 `192.168.10.20`인 NIC의 VM을 켠다
- **THEN** 항목은 `type` `static`, `address` `192.168.10.20/24`, `gateway` `192.168.10.1`, `dns_nameservers` `192.168.10.53`이다

#### Scenario: 게이트웨이를 주지 않은 커널 서브넷

- **GIVEN** VXLAN 네트워크의 서브넷에 `gateway`가 없다
- **WHEN** 고정 주소로 VM을 켠다
- **THEN** 항목에 `gateway`가 없다

#### Scenario: 라우터에 이은 네트워크

- **GIVEN** 라우터의 인터페이스인 오버레이 네트워크에 `10.9.0.0/24`(`dhcp: false`)와 `2001:db8::/64`(`ipv6_mode: slaac`)가 있다
- **WHEN** 두 체계의 주소를 가진 NIC의 VM을 켠다
- **THEN** IPv4 항목은 `static`이고 `gateway`가 `10.9.0.1`이며, IPv6 항목은 `ipv6_slaac`이다
- **AND** `ipv6_mode`가 `dhcpv6-stateless`면 `ipv6_dhcpv6-stateless`, `dhcpv6-stateful`이면 `ipv6_dhcpv6-stateful`이다
- **AND** 라우터에 잇지 않았으면 같은 서브넷이 `gateway` 없는 `static`과 `static6`이다

#### Scenario: 공급자 네트워크와 주소 없는 NIC

- **WHEN** 공급자 네트워크의 `203.0.113.0/24`에서 `203.0.113.10`을 가진 NIC와, 관리하는 네트워크에서 주소가 없는 NIC가 있는 VM을 켠다
- **THEN** 앞의 것은 라우터 없이도 `gateway`가 `203.0.113.1`인 `static`이고, 뒤의 것은 `dhcp`다

#### Scenario: 서브넷의 DNS만 바꿨다

- **GIVEN** `cloud_init.instance_id`가 기본값(`content`)이다
- **WHEN** 주소는 그대로 두고 서브넷의 DHCP·DNS만 바꾼 뒤 VM을 다시 켠다
- **THEN** instance-id는 그대로이고, NIC 주소가 바뀌면 instance-id도 바뀐다
- **AND** `cloud_init.instance_id`가 `vm`이면 게스트가 보는 instance-id는 주소가 바뀌어도 VM id다

### Requirement: Task는 복원한 주소만 바꿔 주고 요청이 준 주소는 바꾸지 않는다

Task는 새 VM을 만들 때 백업에 든 원래 주소는 비어 있으면 지키고 아니면 새 주소로 바꿔 Task 경고에 적으며, 복제·배포·가져오기 요청의 `ips`는 잡지
못하면 바꾸지 않고 실패해야 한다(SHALL).

#### Scenario: 주소가 이미 쓰인다

- **GIVEN** 복원할 VM의 NIC가 `10.0.0.2`를 가졌고 다른 VM이 `10.0.0.2`를 쓴다
- **WHEN** 복원한다
- **THEN** 새 주소를 받고 경고에 `10.0.0.2`와 새 주소가 나온다
- **AND** 서브넷에 빈 주소가 없으면 Task가 실패한다

#### Scenario: cloud-init 고정 주소를 가진 NIC를 옮긴다

- **GIVEN** 원본 VM NIC에 cloud-init 고정 주소가 있다
- **WHEN** 그 NIC를 서브넷 있는 네트워크로 바꿔 복제한다
- **THEN** 새 VM의 그 자리는 `{}`이고 Task 경고가 cloud-init 주소를 뺐다고 알린다

#### Scenario: 주소를 준 복제

- **WHEN** `ips`를 준 `POST /vms/{key}/clone`에서 준 주소를 다른 VM이 쓰거나 NIC보다 `ips`가 많다
- **THEN** 앞의 것은 409 `ip_in_use`, 뒤의 것은 400이고 Task를 만들지 않는다
- **AND** 새 폴더에 VM을 만들 권한이 없으면 주소를 보기 전에 403이나 404로 거절해 그 주소가 쓰이는지 알리지 않는다

#### Scenario: 요청 뒤에 준 주소가 쓰였다

- **GIVEN** `ips`를 준 복제나 가져오기 요청을 받은 뒤 다른 VM이 그 주소를 받았다
- **WHEN** Task가 새 VM을 만든다
- **THEN** 다른 주소로 바꾸지 않고 `cannot give the VM the requested addresses`로 시작하는 오류로 실패한다

#### Scenario: 주소를 주지 않은 복제

- **WHEN** `10.10.0.2`를 쓰는 VM을 `ips` 없이 복제한다
- **THEN** 새 VM은 원본의 주소를 물려받지 않고 새 주소를 받으며, 그 때문에 경고하지 않는다

### Requirement: 네트워크의 주소와 사용량을 볼 수 있다

API는 `GET /networks/{key}/ips`에서 서브넷마다 크기·사용·남음을 모든 VM·라우터·유동 IP·부하 분산기의 주소로 세어 주되, 부른 사용자가 읽을 수 없는
것의 줄은 빼고 그 수만 `hidden`에 담아야 한다(SHALL).

#### Scenario: 크기와 사용

- **GIVEN** 오버레이 네트워크의 서브넷 `10.10.0.0/29`를 VM `a`가 하나 쓴다
- **WHEN** 주소를 본다
- **THEN** 서브넷은 `size` 5, `used` 1, `free` 4이고 `allocations[0]`은 `vm_name` `a`와 `10.10.0.2`다
- **AND** `pools` 밖의 주소를 쓰면 `used`에는 들지만 `free`는 줄지 않는다

#### Scenario: 라우터·유동 IP·부하 분산기의 주소

- **GIVEN** `floating_pools`가 있는 공급자 네트워크를 라우터와 유동 IP가 쓴다
- **WHEN** 관리자가 주소를 본다
- **THEN** 줄의 `kind`는 라우터면 `router`, 유동 IP면 `floating-ip`, 부하 분산기면 `lb-vip`이나 `lb-monitor`이고, VM NIC의 줄에는 `kind`가 없다
- **AND** 서브넷의 `floating`에 유동 IP 범위의 `size`·`used`·`free`가 있고, 유동 IP의 `target`은 붙은 VM을 읽을 수 있을 때만 있다

#### Scenario: 다른 폴더의 VM

- **GIVEN** 네트워크를 다른 폴더의 VM `b1`도 쓰고 부른 사용자는 `b1`을 읽을 수 없다
- **WHEN** 그 사용자가 주소를 본다
- **THEN** `used`는 2이고 `hidden`은 1이며 답에 `b1`의 주소가 없다

#### Scenario: OVN 포트 상태

- **GIVEN** 부른 사용자에게 보일 줄이 하나라도 있다
- **WHEN** SDN 네트워크를 보는데 API 노드가 OVN을 읽지 못한다
- **THEN** 200이고 `live`는 null, `live_error`에 까닭이 있다
- **AND** `?live=false`이거나 커널 네트워크이거나 보일 줄이 없으면 OVN을 읽지 않고 `live_error`도 없다

#### Scenario: 서브넷 없는 커널 네트워크

- **WHEN** 서브넷 없는 브리지·VXLAN 네트워크의 주소를 본다
- **THEN** 409 `network_immutable`이다

#### Scenario: 웹의 주소 열

- **WHEN** 웹에서 서브넷 `10.10.0.0/24`(DHCP)의 주소 둘을 쓰는 네트워크의 목록을 연다
- **THEN** 주소 열에 `10.10.0.0/24 · DHCP`와 사용량 `2/253`이 보이고, 웹은 `?live=false`로 읽는다

### Requirement: IP 맵은 클러스터가 아는 쓰는 주소를 보인다

API는 `GET /networks/{key}/ip-map`에서 IPv4 `/16`~`/30` 범위 안의 예약 주소와 템플릿 아닌 VM의 NIC 주소·cloud-init 고정 주소를 주소 순으로 주고,
VM 이름은 부른 사용자가 읽을 수 있을 때만 담아야 한다(SHALL).

#### Scenario: 서브넷이 있는 네트워크

- **GIVEN** 서브넷 `10.10.0.0/29`를 VM `app`이 하나 쓴다
- **WHEN** `cidr` 없이 부른다
- **THEN** `managed`는 true, `gateway`는 `10.10.0.1`이고 `used`는 `.0`·`.1`·`.7`이 `reserved`, `.2`가 `vm`(`vm` `app`)이다

#### Scenario: 서브넷 없는 네트워크

- **GIVEN** 서브넷 없는 브리지 네트워크에 cloud-init 고정 주소 `192.168.5.20`을 가진 VM이 있다
- **WHEN** `cidr` 없이 부른다
- **THEN** 400이고, `cidr=192.168.5.0/24`를 주면 `managed`가 false이며 cloud-init 고정 주소 `192.168.5.20`이 보인다

#### Scenario: 받지 않는 범위

- **WHEN** `10.0.0.0/8`, `2001:db8::/120`, `192.168.5.0/31`을 준다
- **THEN** 모두 400이다

#### Scenario: 웹에서 고른다

- **WHEN** 주소 칸 옆의 IP 맵을 연다
- **THEN** 쓰는 주소·게이트웨이·망·브로드캐스트 칸은 누를 수 없고, 빈 칸을 고른 뒤 **이 주소 쓰기**를 누르면 그 주소가 칸에 들어간다
- **AND** 여러 대를 만들 때는 고른 주소부터 쓸 빈 주소를 밝히고, 모자라면 쓰기 단추를 끈다

### Requirement: 내장 DHCP는 이 노드의 DHCP 서브넷 NIC에만 답한다

노드는 커널 네트워크의 DHCP IPv4 서브넷에 드는 주소를 가진 NIC의 tap이 자기에게 있을 때만 그 tap에서 DHCP로 답하고, VM이 켜지거나 VM·네트워크가 바뀌거나
60초가 지나면 답할 tap을 다시 맞춰야 한다(SHALL).

#### Scenario: 대상이 아닌 NIC

- **WHEN** NIC가 SDN이나 `user` 네트워크, DHCP가 꺼진 서브넷, 서브넷 없는 네트워크에 있거나 주소가 없거나, 템플릿이거나, VM이 다른 노드에 있다
- **THEN** 그 NIC에는 답하지 않는다

#### Scenario: VM이 노드를 옮겼다

- **GIVEN** VM의 `status.node`가 새 노드로 바뀌었고 `spec.node`는 아직 옛 노드다
- **WHEN** 새 노드가 대상을 셈한다
- **THEN** 새 노드가 답하고, 서버 MAC은 네트워크 id로 정해지므로 노드가 바뀌어도 같다

#### Scenario: tap이 아직 없다

- **WHEN** 대상 NIC의 tap이 이 노드에 없다
- **THEN** 오류로 적지 않고 다음에 다시 본다

### Requirement: 내장 DHCP는 NIC에 정해진 주소만 준다

노드의 내장 DHCP는 NIC의 MAC으로 온 요청에만 답하고, DISCOVER와 그 주소를 청한 REQUEST에는 NIC의 주소를 주며, 다른 주소를 청한 REQUEST에는 NAK로
답해야 한다(SHALL).

#### Scenario: 주소를 받는다

- **WHEN** NIC의 주소가 `10.0.0.5`인 게스트가 DISCOVER를 보낸다
- **THEN** 청한 주소와 관계없이 `10.0.0.5`를 OFFER로 준다

#### Scenario: 임대를 갱신한다 (실기 미확인)

- **WHEN** `ciaddr`가 `10.0.0.5`인 REQUEST를 보낸다
- **THEN** 같은 주소로 ACK한다
- **AND** 다른 주소를 청하거나 주소를 적지 않았으면 NAK이고, 다른 서버를 고른 REQUEST(옵션 54)에는 답하지 않는다

#### Scenario: 설정만 묻는다

- **WHEN** 같은 게스트가 INFORM을 보낸다
- **THEN** 주소와 임대 시간 없이 나머지 옵션만 담은 ACK로 답한다

#### Scenario: 답하지 않는 요청

- **WHEN** MAC이 다르거나 RELEASE·DECLINE이 온다
- **THEN** 답하지 않고 주소는 NIC에 그대로 남는다

### Requirement: 내장 DHCP는 서브넷에 준 것만 알린다

노드의 내장 DHCP는 임대 86400초와 서브넷 마스크·호스트 이름(VM 이름)을 알리고, 라우터는 서브넷에 `gateway`를 준 경우에만, DNS는 `dns_servers`의 IPv4가
있을 때만 알려야 한다(SHALL).

#### Scenario: 격리된 VXLAN 네트워크

- **GIVEN** 서브넷 `10.79.0.0/24`에 `gateway`가 없고 `dns_servers`가 `10.79.0.53`이며 MTU는 기본값이다
- **WHEN** 게스트가 주소를 받는다
- **THEN** 마스크 `/24`, DNS `10.79.0.53`, MTU 1450을 받고 라우터 옵션은 없다
- **AND** 서버 식별자는 예약된 첫 호스트 주소 `10.79.0.1`이다

#### Scenario: 브리지 네트워크의 MTU

- **WHEN** 브리지 네트워크의 게스트가 주소를 받는다
- **THEN** MTU는 노드 브리지의 MTU이고, 읽지 못하면 MTU 옵션을 보내지 않는다

### Requirement: 내장 DHCP NIC의 DHCP 요청은 브리지로 나가지 않는다

노드는 내장 DHCP로 답하는 NIC에서 나가는 UDP 목적 포트 67 프레임을 브리지로 넘기지 않아야 한다(SHALL).

#### Scenario: 같은 브리지에 다른 DHCP 서버가 있다

- **GIVEN** 같은 브리지에서 다른 범위를 주는 DHCP 서버가 돈다
- **WHEN** 내장 DHCP NIC의 게스트가 주소를 청한다
- **THEN** 게스트는 IPAM 주소를 받고 그 서버에는 DISCOVER가 닿지 않는다

#### Scenario: 고정 주소 서브넷

- **WHEN** NIC의 서브넷이 `dhcp: false`다
- **THEN** 이 가드를 두지 않는다

### Requirement: SDN 네트워크의 DHCP는 서브넷대로 OVN에 적는다

리더는 SDN 네트워크의 DHCP IPv4 서브넷과 `ipv6_mode`가 `dhcpv6-stateful`·`dhcpv6-stateless`인 서브넷마다 DHCP 행 하나를 두고, NIC의 논리 포트는
제 주소의 서브넷에 행이 있을 때만 그 행을 가리키게 해야 한다(SHALL).

#### Scenario: 오버레이 네트워크의 IPv4 서브넷

- **GIVEN** `mtu` 없는 오버레이 네트워크의 `10.0.0.0/24`에 DNS 서버 `10.0.0.53`·`1.1.1.1`과 IPv6 DNS 서버가 있다
- **WHEN** 리더가 행을 셈한다
- **THEN** 행은 `server_id` `10.0.0.1`, `lease_time` `86400`, `mtu` `1442`, `dns_server` `{10.0.0.53, 1.1.1.1}`이다
- **AND** `server_mac`은 네트워크 id로 정해져 리더가 바뀌어도 같다

#### Scenario: 공급자 네트워크

- **WHEN** 공급자 네트워크의 `203.0.113.0/24`에 `dhcp: true`를 준다
- **THEN** 행의 `router`는 `203.0.113.1`, `mtu`는 `1500`이다
- **AND** `dhcp`를 주지 않았으면 행이 없다

#### Scenario: DHCPv6

- **GIVEN** `2001:db8:20::/64`의 `ipv6_mode`가 `dhcpv6-stateful`이다
- **WHEN** 그 서브넷의 주소를 가진 NIC가 있다
- **THEN** 포트는 그 서브넷의 DHCPv6 행을 가리키고, 행에는 서버 id와 IPv6 DNS 서버만 있다
- **AND** `dhcpv6-stateless`면 행에 `dhcpv6_stateless`가 `true`이고, `slaac`이면 행이 없다

#### Scenario: DHCP가 꺼진 서브넷의 NIC

- **WHEN** NIC의 IPv4 주소가 `dhcp: false`인 서브넷에 있다
- **THEN** 포트는 DHCP 행을 가리키지 않는다

### Requirement: 내장 DHCP NIC가 있는 VM은 `kernel-dhcp` 노드에서만 켠다

스케줄러와 API는 내장 DHCP NIC가 있는 VM을 기능 `kernel-dhcp`를 알리는 노드에만 놓고, 알맞은 노드가 없으면 409 `no_node`로 거절해야 한다(SHALL).

#### Scenario: 알리지 않는 노드뿐이다

- **GIVEN** 어느 노드도 `kernel-dhcp`를 알리지 않고, VM NIC가 DHCP 서브넷의 VXLAN 네트워크에 있다
- **WHEN** `power: running`으로 VM을 만든다
- **THEN** 409 `no_node`이고 까닭에 `kernel_dhcp_unsupported`가 나온다

#### Scenario: 고정 주소 서브넷

- **GIVEN** 같은 노드에서 NIC의 서브넷이 `dhcp: false`다
- **WHEN** VM을 켠 채 만든다
- **THEN** 이 조건으로는 막지 않는다

#### Scenario: 알리는 노드

- **WHEN** 노드가 기능 목록을 알린다
- **THEN** Linux 노드만 `kernel-dhcp`를 알리고 macOS 노드는 알리지 않는다

### Requirement: 노드는 내장 DHCP의 상태를 알린다

노드는 답하는 tap 수와 소켓을 열지 못한 tap의 까닭을 `status.dhcp`의 `serving`과 `errors`에 바뀔 때만 써야 한다(SHALL).

#### Scenario: 두 tap에 답한다

- **GIVEN** 내장 DHCP NIC 둘의 tap이 노드에 있고 모두 열렸다
- **WHEN** 노드 상태를 본다
- **THEN** `status.dhcp`는 `serving` 2이고 `errors`가 없다

#### Scenario: 답할 tap도 오류도 없다

- **WHEN** 노드에 내장 DHCP NIC의 tap이 없다
- **THEN** `status.dhcp`를 비운다

#### Scenario: 웹의 노드 화면

- **WHEN** `status.dhcp`가 있거나 `kernel-dhcp`를 알리는 노드의 상세를 연다
- **THEN** 답하는 tap 수와 열지 못한 tap의 까닭을 보인다

### Requirement: tap에 붙지 못한 내장 DHCP를 경보로 알린다

리더는 조건 `dhcp_failing`의 규칙이 있으면 온라인이고 `status.dhcp.errors`가 있는 노드마다 경보를 울리고 오류가 없어지면 풀어야 한다(SHALL).

#### Scenario: 소켓을 열지 못했다

- **GIVEN** 온라인 노드의 `status.dhcp.errors`에 `<tap>: Operation not permitted (os error 1)`이 있다
- **WHEN** 리더가 `dhcp_failing` 규칙을 평가한다
- **THEN** 그 노드를 대상으로 경보가 울리고 본문에 tap과 까닭이 나온다

#### Scenario: 기본 규칙

- **WHEN** 모든 노드가 `kernel-ipam`을 알리는 클러스터에 기본 규칙이 깔린다
- **THEN** `default-dhcp-failing`은 심각도 `warning`이고 300초 이어질 때 울린다

#### Scenario: 섞인 판

- **WHEN** `kernel-ipam`을 알리지 않은 노드가 있을 때 `dhcp_failing` 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: CLI는 서브넷 하나씩 바꾼다

CLI는 `network subnet add`·`network subnet set`·`network subnet remove`를 받으면 지금 서브넷 목록을 읽어 그 서브넷만 바꾼 목록을 읽은 리비전과 함께
보내야 한다(SHALL).

#### Scenario: 준 칸만 바꾼다

- **GIVEN** 서브넷 `10.0.0.0/24`에 DNS `1.1.1.1`이 있다
- **WHEN** `network subnet set t 10.0.0.0/24,dhcp=off`를 부른다
- **THEN** `dhcp`만 false가 되고 DNS는 그대로다

#### Scenario: 없는 서브넷이나 이미 있는 서브넷

- **WHEN** 없는 `cidr`를 바꾸거나 빼려 하거나, 이미 있는 `cidr`를 더하려 한다
- **THEN** 요청을 보내지 않고 오류로 끝난다

#### Scenario: 서브넷 표기

- **WHEN** `10.0.0.0/24,static,gw=10.0.0.254,pool=10.0.0.10-10.0.0.20+10.0.0.30-10.0.0.40`을 준다
- **THEN** `dhcp`는 false이고 게이트웨이와 할당 범위 둘을 보낸다

### Requirement: CLI는 빠진 주소를 골라 채운다

CLI는 `network ips --fill`을 받으면 그 네트워크의 템플릿 아닌 VM마다 NIC에 빠진 체계의 가장 낮은 빈 주소를 VM 스펙에 적되, 켜진 VM은 주소가 하나도 없는
NIC만 채우고 나머지는 경고해야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 꺼진 VM의 NIC가 `10.0.0.2`만 가졌고 네트워크에 `fd00::/64`가 있다
- **WHEN** `network ips t --fill`을 부른다
- **THEN** NIC는 `10.0.0.2`와 `fd00::2`를 갖는다

#### Scenario: 켜진 VM

- **GIVEN** 같은 NIC를 가진 켜진 VM이다
- **WHEN** `--fill`을 부른다
- **THEN** 그 VM을 바꾸지 않고 끄고 다시 하라는 경고를 stderr에 쓴다

#### Scenario: 주소 목록

- **WHEN** `--fill` 없이 `network ips t`를 부른다
- **THEN** 서브넷마다 크기·사용·남음과 NIC마다 VM·MAC·주소·포트 상태를 표로 보인다
- **AND** 읽을 수 없어 빠진 줄의 수는 `note:`로, OVN을 읽지 못한 까닭은 `warning:`으로 stderr에 쓴다

### Requirement: 웹은 서브넷을 더하기 전에 주소를 받을 NIC를 알린다

웹의 네트워크 서랍은 저장하지 않은 서브넷을 더할 때 볼 수 있는 VM에 주소가 하나도 없는 인터페이스가 있으면 그 수를 저장 전에 알리고, 저장은 고치기
시작할 때의 리비전을 확인하는 `PATCH /networks/{key}`로 보내야 한다(SHALL).

#### Scenario: 브리지 네트워크

- **GIVEN** 브리지 네트워크에 주소 없는 NIC가 있다
- **WHEN** 서브넷을 더한다
- **THEN** 저장하기 전에 주소를 받을 인터페이스 수와 위조 막기가 켜진다는 것을 알린다

#### Scenario: 그새 바뀌었다

- **WHEN** 저장이 `revision_mismatch`로 거절된다
- **THEN** 네트워크를 다시 읽어 지금 서브넷을 알리고, 입력한 행은 그대로 두어 다시 저장할 수 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 규칙에 맞지 않는 서브넷은 받지 않는다 | `crates/orbivisor-types/src/network.rs::validate`, `crates/orbivisor-api/src/resources.rs::create_network`, `crates/orbivisor-api/src/sdn.rs::patch_network` | `crates/orbivisor-types/src/network.rs::validates_subnets`, `crates/orbivisor-types/src/network.rs::kernel_networks_take_subnets`, `crates/orbivisor-api/tests/network_zones.rs::kernel_networks_get_ipam`, `crates/orbivisor-types/src/network.rs::validates_floating_pools_and_ipv6_modes` | 시험 |
| 서브넷의 DHCP 기본값은 네트워크 종류를 따른다 | `crates/orbivisor-types/src/network.rs::subnet_dhcp` | `crates/orbivisor-types/src/network.rs::subnet_dhcp_defaults_per_kind` | 시험 |
| 커널 네트워크의 서브넷은 모든 노드가 `kernel-ipam`을 알 때만 받는다 | `crates/orbivisor-api/src/resources.rs::create_network`, `crates/orbivisor-api/src/sdn.rs::patch_network`, `crates/orbivisor-api/src/vms.rs` | `crates/orbivisor-api/tests/network_zones.rs::mixed_versions_refuse_zones_and_kernel_subnets` | 시험 |
| 쓰는 IPv6 서브넷의 모드는 바꾸지 못한다 | `crates/orbivisor-api/src/sdn.rs::patch_network` | `crates/orbivisor-api/tests/sdn_routing.rs::slaac_subnets_give_eui64_addresses` | 시험 |
| 더한 서브넷의 주소는 주소가 하나도 없는 NIC에만 준다 | `crates/orbivisor-api/src/sdn.rs::fill_empty_nics`, `crates/orbivisor-api/src/ipam.rs::fill_empty`, `crates/orbivisor-api/src/ipam.rs::fill_shortages` | `crates/orbivisor-api/tests/sdn.rs::adding_subnets_fills_interfaces_without_addresses`, `crates/orbivisor-api/src/ipam/tests.rs::added_subnets_fill_only_nics_without_addresses` | 시험 |
| 새 NIC는 체계마다 가장 낮은 빈 주소를 받는다 | `crates/orbivisor-types/src/ipam.rs::allocate`, `crates/orbivisor-types/src/ipam.rs::reserved`, `crates/orbivisor-api/src/ipam.rs::assign` | `crates/orbivisor-api/tests/ipam.rs::sdn_nics_get_addresses_from_the_subnets`, `crates/orbivisor-types/src/ipam.rs::allocates_the_lowest_free_address`, `crates/orbivisor-types/src/ipam.rs::floating_pools_are_kept_for_routers_and_floating_ips` | 시험 |
| 준 주소는 서브넷 안의 빈 주소여야 한다 | `crates/orbivisor-api/src/ipam.rs::assign`, `crates/orbivisor-types/src/ipam.rs::allocate` | `crates/orbivisor-api/tests/ipam.rs::sdn_nics_get_addresses_from_the_subnets`, `crates/orbivisor-api/src/ipam/tests.rs::given_addresses_are_checked`, `crates/orbivisor-api/tests/sdn.rs::mapped_ipv6_addresses_count_as_ipv4`, `crates/orbivisor-api/tests/sdn.rs::folder_users_see_only_their_own_addresses` | 시험 |
| 물리 망에 닿는 네트워크에서는 할당 범위 안의 주소만 고른다 | `crates/orbivisor-api/src/ipam.rs::check_provider_ips` | `crates/orbivisor-api/tests/network_zones.rs::kernel_networks_get_ipam`, `crates/orbivisor-api/src/ipam/tests.rs::provider_nic_addresses_stay_in_the_pools` | 시험 |
| 있던 NIC의 주소는 요청이 바꾸지 않는 한 그대로다 | `crates/orbivisor-api/src/ipam.rs::assign` | `crates/orbivisor-api/tests/ipam.rs::updates_keep_or_check_the_addresses`, `crates/orbivisor-api/src/ipam/tests.rs::existing_nics_keep_their_addresses_and_are_not_filled` | 시험 |
| 템플릿은 주소를 갖지 않는다 | `crates/orbivisor-api/src/ipam.rs::assign`, `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-api/tests/ipam.rs::updates_keep_or_check_the_addresses`, `crates/orbivisor-api/src/ipam/tests.rs::templates_have_no_addresses` | 시험 |
| 한 네트워크의 주소는 하나만 쓴다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`, `crates/orbivisor-api/src/ipam.rs::held_ips`, `crates/orbivisor-api/src/ipam.rs::is_ip_taken`, `crates/orbivisor-api/src/vms.rs` | `crates/orbivisor-cluster/src/exclusive.rs::extracts_nic_addresses_per_network_except_templates`, `crates/orbivisor-cluster/src/folders.rs::routing_values_are_exclusive_across_kinds`, `crates/orbivisor-api/src/ipam/tests.rs::routers_and_floating_ips_hold_addresses` | 시험 |
| 옮기는 중인 주소는 다른 NIC에 주지 않는다 | `crates/orbivisor-api/src/ipam.rs::migration_held`, `crates/orbivisor-api/src/ipam.rs::nic_held` | `crates/orbivisor-api/src/ipam/tests.rs::unfinished_migrations_hold_their_addresses`, `crates/orbivisor-api/tests/live_nic_ip.rs::a_running_vm_changes_its_address_and_the_guest_ends_the_transition` | 시험 |
| SLAAC 서브넷의 NIC 주소는 MAC에서 정해진다 | `crates/orbivisor-types/src/ipam.rs::allocate_v6_mode`, `crates/orbivisor-types/src/ipam.rs::eui64` | `crates/orbivisor-api/tests/sdn_routing.rs::slaac_subnets_give_eui64_addresses`, `crates/orbivisor-types/src/ipam.rs::slaac_subnets_give_eui64_addresses` | 시험 |
| 주소를 관리하는 NIC의 cloud-init 주소 칸은 비워 둔다 | `crates/orbivisor-api/src/ipam.rs::assign` | `crates/orbivisor-api/tests/ipam.rs::sdn_nics_get_addresses_from_the_subnets`, `crates/orbivisor-api/tests/network_zones.rs::kernel_networks_get_ipam`, `crates/orbivisor-api/src/ipam/tests.rs::given_addresses_are_checked` | 시험 |
| 관리하는 NIC의 network-config는 IPAM 주소로 적는다 | `crates/orbivisor-types/src/cloud_init.rs::render_managed`, `crates/orbivisor-reconciler/src/resolve.rs::managed_subnets`, `crates/orbivisor-types/src/cloud_init.rs::managed_subnets` | `crates/orbivisor-types/src/cloud_init.rs::kernel_nics_take_their_addresses_from_ipam`, `crates/orbivisor-types/src/cloud_init.rs::sdn_nics_take_their_addresses_from_ipam`, `crates/orbivisor-types/src/cloud_init.rs::routed_and_provider_nics_get_gateways_and_ipv6_modes` | 시험 |
| Task는 복원한 주소만 바꿔 주고 요청이 준 주소는 바꾸지 않는다 | `crates/orbivisor-api/src/ipam.rs::assign_new`, `crates/orbivisor-api/src/ipam.rs::strip_sdn_nic_config`, `crates/orbivisor-api/src/ipam.rs::check_requested`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`, `crates/orbivisor-api/src/tasks/clone.rs::StrictIps` | `crates/orbivisor-api/src/ipam/tests.rs::restored_addresses_are_kept_when_free_and_replaced_with_a_warning`, `crates/orbivisor-api/tests/sdn.rs::clones_onto_sdn_keep_groups_and_drop_static_cloud_init`, `crates/orbivisor-api/tests/sdn.rs::clones_take_requested_addresses`, `crates/orbivisor-api/tests/sdn.rs::folder_users_see_only_their_own_addresses` | 시험 |
| 네트워크의 주소와 사용량을 볼 수 있다 | `crates/orbivisor-api/src/sdn.rs::network_ips`, `web/src/networks/NetworksPage.tsx::SubnetsCell` | `crates/orbivisor-api/tests/sdn.rs::subnets_change_and_addresses_are_listed`, `crates/orbivisor-api/tests/sdn.rs::folder_users_see_only_their_own_addresses`, `crates/orbivisor-api/tests/network_zones.rs::kernel_networks_get_ipam`, `web/src/networks/NetworksPage.test.tsx`, `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips`, `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| IP 맵은 클러스터가 아는 쓰는 주소를 보인다 | `crates/orbivisor-api/src/ip_map.rs::network_ip_map`, `web/src/sdn/IpMapPicker.tsx::IpMapPicker` | `crates/orbivisor-api/tests/vm_batches.rs::the_ip_map_shows_used_addresses_and_only_visible_vm_names`, `web/src/sdn/IpMapPicker.test.tsx` | 시험 |
| 내장 DHCP는 이 노드의 DHCP 서브넷 NIC에만 답한다 | `crates/orbivisord/src/dhcp.rs::targets`, `crates/orbivisord/src/dhcp.rs::run`, `crates/orbivisord/src/dhcp.rs::reconcile`, `crates/orbivisor-types/src/ipam.rs::server_mac`, `crates/orbivisor-types/src/network.rs::kernel_dhcp` | `crates/orbivisord/src/dhcp.rs::targets_are_kernel_dhcp_nics_of_vms_here`, `crates/orbivisor-types/src/ipam.rs::server_mac_is_stable_local_and_unicast` | 시험 |
| 내장 DHCP는 NIC에 정해진 주소만 준다 | `crates/orbivisor-driver/src/dhcp/reply.rs::reply` | `crates/orbivisor-driver/src/dhcp/reply.rs::discover_gets_an_offer_of_the_lease`, `crates/orbivisor-driver/src/dhcp/reply.rs::request_for_the_lease_is_acked_and_others_are_naked`, `crates/orbivisor-driver/src/dhcp/reply.rs::another_mac_gets_nothing`, `crates/orbivisor-driver/src/dhcp/reply.rs::release_decline_and_server_messages_get_nothing`, `crates/orbivisor-driver/src/dhcp/reply.rs::inform_gets_options_without_an_address` | 시험 |
| 내장 DHCP는 서브넷에 준 것만 알린다 | `crates/orbivisor-driver/src/dhcp/reply.rs::options`, `crates/orbivisor-types/src/network.rs::advertised_gateway`, `crates/orbivisord/src/dhcp.rs::bridge_mtu` | `crates/orbivisor-driver/src/dhcp/reply.rs::missing_values_leave_their_options_out`, `crates/orbivisord/tests/kernel_dhcp.rs::kernel_dhcp_serves_ipam_addresses_on_the_tap`, `crates/orbivisord/src/dhcp.rs::targets_are_kernel_dhcp_nics_of_vms_here` | 시험 |
| 내장 DHCP NIC의 DHCP 요청은 브리지로 나가지 않는다 | `crates/orbivisord/src/firewall.rs::port_security`, `crates/orbivisor-driver/src/firewall.rs` | `crates/orbivisord/tests/kernel_dhcp.rs::kernel_dhcp_serves_ipam_addresses_on_the_tap`, `crates/orbivisor-driver/src/firewall.rs::port_security_without_ipv6_addresses_or_guard`, `crates/orbivisord/src/firewall.rs::kernel_nics_with_addresses_get_port_security`, `crates/orbivisor-driver/src/firewall.rs::port_only_nics_check_and_pass` | 시험 |
| SDN 네트워크의 DHCP는 서브넷대로 OVN에 적는다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::dhcp_options`, `crates/orbivisor-api/src/ovn_sync/nb.rs::dhcpv6_options`, `crates/orbivisor-api/src/ovn_sync/nb.rs::desired_all` | `crates/orbivisor-api/src/ovn_sync/tests.rs::desired_has_dhcp_rows_and_a_port_per_sdn_nic`, `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::dhcpv6_ports_and_provider_dhcp` | 시험 |
| 내장 DHCP NIC가 있는 VM은 `kernel-dhcp` 노드에서만 켠다 | `crates/orbivisor-api/src/scheduler.rs::no_kernel_dhcp`, `crates/orbivisor-types/src/vm.rs::has_kernel_dhcp`, `crates/orbivisord/src/bootstrap.rs::feature_list` | `crates/orbivisor-api/tests/network_zones.rs::kernel_dhcp_nics_need_a_kernel_dhcp_node`, `crates/orbivisor-types/src/vm.rs::has_kernel_dhcp_for_kernel_dhcp_subnets`, `crates/orbivisord/src/bootstrap.rs::kernel_dhcp_is_announced_on_linux_only` | 시험 |
| 노드는 내장 DHCP의 상태를 알린다 | `crates/orbivisord/src/dhcp.rs::run`, `web/src/nodes/NodeDhcpSection.tsx::NodeDhcpSection` | `crates/orbivisord/tests/kernel_dhcp.rs::kernel_dhcp_serves_ipam_addresses_on_the_tap`, `web/src/nodes/NodeDhcpSection.test.tsx` | 시험 |
| tap에 붙지 못한 내장 DHCP를 경보로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::dhcp_findings`, `crates/orbivisor-api/src/alerts/mod.rs`, `crates/orbivisor-types/src/alert.rs` | `crates/orbivisor-api/tests/alerts.rs::a_node_whose_dhcp_cannot_open_a_tap_raises_dhcp_failing`, `crates/orbivisor-types/src/alert.rs::dhcp_failing_condition` | 시험 |
| CLI는 서브넷 하나씩 바꾼다 | `crates/orbivisorctl/src/sdn.rs::network_subnet`, `crates/orbivisorctl/src/sdn.rs::subnets_after`, `crates/orbivisorctl/src/sdn.rs::parse_subnet` | `crates/orbivisorctl/src/sdn.rs::subnet_edits_change_the_list`, `crates/orbivisorctl/src/sdn.rs::subnets_parse_with_options` | 시험 |
| CLI는 빠진 주소를 골라 채운다 | `crates/orbivisorctl/src/sdn.rs::fill`, `crates/orbivisorctl/src/sdn.rs::fill_spec`, `crates/orbivisorctl/src/sdn.rs::network_ips` | `crates/orbivisorctl/src/sdn.rs::fill_gives_missing_families_the_lowest_free_address` | 시험 |
| 웹은 서브넷을 더하기 전에 주소를 받을 NIC를 알린다 | `web/src/sdn/NetworkSheet.tsx` | `web/src/networks/NetworksPage.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- **계보**:
  - 계획 65: SDN 네트워크의 서브넷과 IPAM(Raft의 NIC `ips`), `GET /networks/{key}/ips`, CLI `network subnet`·`network ips`.
  - 계획 66: 라우터·유동 IP와 한 주소 공간, `floating_pools`, `ipv6_mode`, 물리 망 주소의 할당 범위 검사.
  - 계획 107: 서브넷을 브리지·VXLAN 네트워크로 넓힘(`kernel-ipam`), 내장 DHCP(`kernel-dhcp`), `status.dhcp`, 조건 `dhcp_failing`.
  - 계획 124: `GET /networks/{key}/ip-map`과 웹의 IP 맵. 계획 128은 주소 전환 중 옛 주소를 쓰는 주소로 세게 했다.
- **실기 확인**: 계획 107 실행 기록은 실험실에서 dhcpcd 10.0.6으로 주소·임대 86400·MTU 1450을 받고 DHCP 요청이 다른 포트에 보이지 않는 것을
  확인했다고 적었다. 같은 기록이 "못 본 것"으로 적은 것은 실제 게스트 OS의 MTU 적용과 임대 갱신, 이주 뒤 tap에 다시 붙기, 웹 화면이다
  (`docs/superpowers/plans/2026-12-15-plan107-network-zones.md`의 "실험실" 절). 그 가운데 이주 뒤 tap의 DHCP와 게스트 MTU 1442는 2026-12-21 실험실 확인에 들었다
  (`docs/superpowers/plans/2026-12-04-remaining-work.md`).
  계획 107의 실험실 확인은 VXLAN 네트워크에서만 했고 브리지 네트워크에서는 하지 않았다.
- **문서와 코드의 차이**:
  - 계획 124 설계 6.1절 — IP 지도가 라우터·유동 IP·부하 분산기의 주소도 쓰는 것으로 보인다 — 코드는 VM의 주소와 예약 주소만 본다(아래 결함
    의심 "IP 맵이 쓰는 주소를 빈 주소로").
  - `create_network`의 API 설명 — 서브넷 검증은 400 `invalid_subnet` — 한 체계의 서브넷 둘은 `POST`에서 400 `invalid_request`이고 `PATCH`에서만
    `invalid_subnet`이다.
  - CLI 도움말 — `--fill`은 꺼진 VM만 채운다 — 코드는 켜진 VM의 주소가 하나도 없는 NIC도 채운다.
  - `Subnet` 타입의 주석 — SDN 네트워크의 서브넷이고 OVN이 DHCP로 준다 — 커널 네트워크의 서브넷과 내장 DHCP도 같은 타입을 쓴다.
  - `Subnet.dhcp`의 API 설명 — 없으면 IPv4는 참이다 — 공급자 네트워크의 IPv4 서브넷은 거짓이다. `crates/orbivisor-types/src/network.rs::subnet_dhcp`.
  - `docs/guide/vms.md`의 IP 맵 — SDN NIC 주소 칸 옆 IP 맵은 `/22`보다 넓으면 `/24` 묶음부터 고른다 — 그 칸은 범위를 넘기지 않아 묶음 고르기가
    나오지 않는다(아래 결함 의심 "넓은 서브넷의 웹 IP 맵").
  - `NetworkIps.hidden`의 API 설명 — 읽을 수 없는 VM의 NIC 수다 — 읽을 수 없는 라우터·유동 IP·부하 분산기의 줄도 센다.
    `crates/orbivisor-api/src/sdn.rs::network_ips`.
- **시험이 없는 시나리오**(코드로만 확인했다): "섞인 판에서 NIC 주소를 준다", "할당 범위를 줄였다", "주소가 하나도 없는 NIC"의 켜진 VM, "네트워크를 쓴 뒤
  채우지 못한 VM", "주소를 놓는다"의 꺼진 VM과 NIC 떼기, "두 노드가 동시에 고른다"의 다시 고르기(거절을 가려내는 함수만 `raft_ip_rejections_are_retried`가
  본다), "요청 뒤에 준 주소가 쓰였다", "주소를 주지 않은 복제", "크기와 사용"의 `pools` 밖 주소, "라우터·유동
  IP·부하 분산기의 주소"의 `target`, "OVN 포트 상태"의 보일 줄이 없는 때, "tap이 아직 없다", "DHCPv6"의 행 내용과 `dhcpv6-stateless`·`slaac`, "섞인 판"(경보 규칙)과
  꺼진 노드, "답할 tap도 오류도 없다", CLI "주소 목록"과 stderr 경고.
- **다루지 않는 것**:
  - 네트워크 만들기·지우기·MTU·VNI, 서브넷 목록 바꾸기의 권한·리비전(412)·게이트웨이·겹침(400)·쓰는 서브넷 빼기와 더할 때 모자란 주소, `floating_pools`·
    `ipv6_mode`에 필요한 `sdn-routing`(409) — `networks`, 영역 — `network-zones`
  - NIC 붙이기·바꾸기·허용 주소 — `vm-nics`, 켜진 VM의 주소 바꾸기와 그 전환의 끝 — `live-nic-ip`
  - 보낸 주소·MAC 검사(포트 보안)와 그 때문에 노드가 방화벽을 알려야 하는 조건 — `vm-nics`
  - SDN 네트워크의 DHCP 행을 NB로 옮기는 주기와 자기 행만 고치기 — `sdn-chassis`, 라우터에 이은 네트워크의 DHCP `router` 옵션과 라우터 광고 —
    `sdn-routers`, 옮기기 다리가 있는 동안의 `router` 옵션 — `network-migration`. 이 스펙의 내장 DHCP 요구사항은 커널 네트워크에만 해당한다
  - 라우터 외부 주소·유동 IP·부하 분산기 주소를 고르는 규칙 — `sdn-routers`, `floating-ips`, `load-balancers`
  - 네트워크 옮기기의 계획과 주소 물려받기 — `network-migration`
  - 복제·템플릿의 나머지 — `templates-clones`, cloud-init 문서의 나머지 — `install-media`, 묶음 만들기의 범위 — `vm-batch`
  - 백업 복원의 고정 주소와 경고(README 6절 Q-1027, Q-1031) — `backup-restore`, 게스트가 쓰던 주소를 예약하는 전환 — `vmware-cutover`
- **남은 의문**:
  - 결함 의심: IP 맵이 쓰는 주소를 빈 주소로 보인다. 라우터 외부 주소·유동 IP·부하 분산기(계획 124 설계 6.1절이 쓰는 중으로 적은 셋)와 네트워크
    옮기기가 잡은 주소, 전환 중인 옛 주소(설계에 말이 없다)가 빠지며, 고르면 VM 만들기가 409 `ip_in_use`로 끝난다. 할당은 모두 쓰는 것으로 센다. `crates/orbivisor-api/src/ip_map.rs::network_ip_map`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심: `network ips --fill`이 빈 주소를 고를 때 읽을 수 없는 VM·라우터·유동 IP·부하 분산기·옮기기가 쓰는 주소를 모르고, SLAAC 서브넷에도 할당
    범위의 주소를 고른다. 앞은 같은 주소를 거듭 골라 `addresses on network … kept changing`으로, 뒤는 서버의 400으로 끝날 수 있다.
    `crates/orbivisorctl/src/sdn.rs::fill`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 커널 네트워크에 첫 서브넷을 더하면 그 NIC 자리에 남은 cloud-init 주소 설정 때문에, 채운 NIC든 아니든 그 뒤의 `PUT /vms/{key}`와 `network ips
    --fill`이 상관없는 칸만 바꿔도 400 `cloud_init_managed_nic`이 된다. 복제·복원은 같은 설정을 빼고 경고한다. `crates/orbivisor-api/src/ipam.rs::assign`,
    `crates/orbivisor-api/src/ipam.rs::fill_empty`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 할당이 cloud-init 고정 주소를 모른다. 서브넷을 더한 커널 네트워크에서 다른 VM이 cloud-init으로 쓰는 주소를 새 NIC나 채우는 NIC에 줄 수 있다.
    IP 맵과 네트워크 옮기기는 같은 주소를 쓰는 것으로 본다. 안내서는 서브넷을 더하기 전에 게스트의 정적 주소를 맞추라고만 한다.
    `crates/orbivisor-api/src/ipam.rs::used_ips`, `crates/orbivisor-api/src/ip_map.rs::cloud_init_ipv4`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 넓은 서브넷의 웹 IP 맵이 비어 있다. NIC 주소 칸은 범위를 넘기지 않아, 서브넷이 `/16`~`/21`이면 칸이 하나도 없고 `/8`~`/15`면 서버가 400으로
    거절한다. 두 크기 모두 받는 서브넷이고 안내서는 묶음부터 고른다고 한다. `web/src/vmBuilder/Inspector.tsx`, `web/src/sdn/ipMap.ts::cells`,
    `crates/orbivisor-api/src/ip_map.rs::network_ip_map`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: CLI `network subnet`이 응답 헤더 `orbivisor-warning`을 버려, 주소를 채우지 못한 VM이 있어도 알리지 않는다. API는 그 경고로만 알린다.
    `crates/orbivisorctl/src/sdn.rs::network_subnet`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `pools` 없이 `floating_pools`만 둔 서브넷에서 `/ips`의 `size`·`free`가 유동 IP 범위까지 센다. NIC는 그 범위에서 저절로 받지 않으므로 `free`가
    남아도 409 `ip_exhausted`가 난다. `crates/orbivisor-api/src/sdn.rs::pool_size`, `crates/orbivisor-types/src/ipam.rs::allocate`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 템플릿 되돌리기에서 네트워크 하나의 빈 주소가 모자라면 다른 네트워크 NIC의 주소까지 모두 비운다. 받을 수 있던 NIC도 주소를 잃고, 경고는
    커널 네트워크 NIC에도 OVN 포트가 꺼진다고 한다. `crates/orbivisor-api/src/tasks/template.rs`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 서브넷을 더한 응답의 경고가 부른 사용자가 읽을 수 없는 VM의 이름을 담는다. 같은 처리기의 409 `subnet_in_use`는 그런 VM을 수로만 알린다.
    `crates/orbivisor-api/src/sdn.rs::fill_empty_nics`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 서브넷을 더하기 전에 만든 스냅샷으로 되돌리면 NIC가 주소 없이 남는다. API는 되돌릴 스펙에 주소를 채워 검증하지만 Task는 채운 것을 쓰지 않고
    스냅샷의 스펙을 그대로 쓴다. SDN NIC면 주소 없는 포트가 꺼진다. VM 고치기는 같은 검증이 채운 주소를 저장한다.
    `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`, `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec`. 코드로만 확인, 재현하지 않음.
  - 의문(같은 주소가 두 VM에): 주소의 겹침은 네트워크마다 따로 본다. 같은 브리지와 VLAN을 가리키는 네트워크 둘이 같은 `cidr`의 서브넷을 가지면 같은 망의
    두 VM이 같은 주소를 받을 수 있다. `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`. 코드로만 확인, 재현하지 않음.
  - 의문: 서브넷을 빼는 검사와 VM 만들기는 서로의 리비전을 보지 않으므로 동시에 하면 뺀 서브넷의 주소가 NIC에 남을 수 있고, 빼는 검사는 전환 중인 옛
    주소와 네트워크 옮기기가 잡은 주소를 보지 않는다. `crates/orbivisor-api/src/sdn.rs::patch_network`,
    `crates/orbivisor-api/src/routing.rs::check_subnet_unused`. 코드로만 확인, 재현하지 않음.
  - 의문: 웹은 브리지·VXLAN 네트워크에 서브넷을 더할 때 템플릿의 NIC도 주소를 받을 수로 센다. 서버는 템플릿을 채우지 않으므로 알리는 수가 실제보다 많다.
    `web/src/sdn/NetworkSheet.tsx`. 코드로만 확인, 재현하지 않음.
