# networks

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 7, 25, 107, 177, 183, 185 · 안내서 `docs/guide/network.md#영역에-네트워크-만들기`, `docs/guide/network.md#vxlan-네트워크`

## Purpose

VM의 NIC가 붙을 L2 네트워크를 클러스터에 이름으로 두고, 그 뒷받침(노드의 Linux 브리지, 커널 VXLAN, OVN)을 정한다.
네트워크를 만들고 서브넷을 바꾸고 지우는 규칙을 다룬다.

## Requirements

### Requirement: 네트워크의 뒷받침은 하나다

`POST /networks`를 받으면, API는 `spec`에 `bridge`·`vxlan`·`sdn` 가운데 정확히 하나가 있을 때만 네트워크를 만들어야 한다(SHALL).

#### Scenario: VXLAN 네트워크를 만든다
- **WHEN** 관리자가 `{"name": "overlay", "spec": {"vxlan": {"vni": 10}}}`로 만든다
- **THEN** 201이고 응답의 `spec`은 `{"vxlan": {"vni": 10}}`이다

#### Scenario: 뒷받침이 둘이거나 없다
- **WHEN** `spec`에 `bridge`와 `vxlan`을 함께 주거나 셋 다 주지 않는다
- **THEN** 400 `invalid_request`이고 문구에 `set exactly one of bridge, vxlan or sdn`이 있다

#### Scenario: 스펙도 영역도 없다
- **WHEN** `{"name": "x"}`만 보낸다
- **THEN** 400이고 문구는 `give spec or zone`이다

### Requirement: 태그와 MTU는 종류마다 정한 범위에서만 받는다

네트워크 스펙을 검증할 때, API는 `vlan`은 브리지 네트워크에서 1~4094, `vni`는 1~16777215, `mtu`는 VXLAN·SDN 네트워크에서 1280~9000만 받아야 한다(SHALL).

#### Scenario: VLAN이 범위를 벗어난다
- **WHEN** `{"bridge": "vmbr0", "vlan": 4095}`로 만든다
- **THEN** 400 `invalid_request`이고 문구는 `invalid VLAN tag 4095: use 1-4094`이다

#### Scenario: 브리지 네트워크에 MTU를 준다
- **WHEN** `{"bridge": "vmbr0", "mtu": 1500}`으로 만든다
- **THEN** 400이고 문구는 브리지 네트워크가 브리지의 MTU를 쓴다고 알린다

### Requirement: Orbivisor와 OVN이 쓰는 장치 이름은 브리지로 쓰지 못한다

`bridge`를 검증할 때, API는 1~15바이트의 인터페이스 이름만 받고 `oplv<숫자>`·`oplx<숫자>`·physnet 장치 이름과 `br-int`를 거절해야 한다(SHALL).

#### Scenario: OVN 통합 브리지를 가리킨다
- **WHEN** 관리자가 `{"name": "ovs", "spec": {"bridge": "br-int"}}`로 만든다
- **THEN** 400이고 문구에 `OVN integration bridge`가 있다

#### Scenario: VXLAN 브리지 이름을 가리킨다
- **WHEN** `bridge`가 `oplv100`이다
- **THEN** 400이고 문구에 `is reserved for Orbivisor VXLAN networks`가 있다

### Requirement: 네트워크 이름은 클러스터에서 하나다

네트워크를 만들 때, API는 이미 있는 이름이면 409 `name_taken`으로, 내장 NAT의 이름 `user`이거나 이름 규칙에 어긋나면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 같은 이름이 있다
- **GIVEN** 네트워크 `lan`이 있다
- **WHEN** `lan`을 다시 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 내장 NAT의 이름을 쓴다
- **WHEN** 이름 `user`로 만든다
- **THEN** 400 `invalid_request`이고 문구는 `network name "user" is reserved for user-mode NAT`이다

### Requirement: VNI는 네트워크와 포트 미러링이 나누어 쓴다

VXLAN 네트워크를 만들 때, API는 다른 네트워크나 포트 미러링이 쓰는 VNI를 409 `vni_in_use`로 거절해야 한다(SHALL).

#### Scenario: 쓰이는 VNI를 준다
- **GIVEN** 네트워크 `blue`가 VNI 1000을 쓴다
- **WHEN** 관리자가 다른 이름으로 VNI 1000 네트워크를 만든다
- **THEN** 409 `vni_in_use`이고 문구는 `VNI 1000 is used by network "blue"`이다

#### Scenario: 포트 미러링이 이미 쓰는 VNI
- **GIVEN** 포트 미러링 `ids`가 VNI 16777215를 쓴다
- **WHEN** 같은 VNI로 VXLAN 네트워크를 만든다
- **THEN** 저장소가 종류를 건너 `vni`의 겹침을 확인하고 API가 409 `vni_in_use`로 답한다

#### Scenario: 저장소가 겹침을 막는다
- **GIVEN** 저장소에 VNI 100 네트워크가 있다
- **WHEN** VNI 100 네트워크를 하나 더 쓰는 명령이 들어온다
- **THEN** 저장소가 `vni` 키의 겹침으로 거절한다
- **AND** 이 검사가 생기기 전에 겹쳐 저장된 네트워크의 서브넷 바꾸기는 받는다

### Requirement: 공급자 네트워크는 physnet과 VLAN의 짝마다 하나다

공급자 네트워크(`sdn.provider`)를 만들 때, API는 같은 `physnet`과 `vlan`을 쓰는 네트워크가 있으면 409 `physnet_conflict`로 거절해야 한다(SHALL).

#### Scenario: 같은 physnet을 다시 쓴다
- **GIVEN** physnet `ext`의 flat 네트워크 `ext`가 있다
- **WHEN** 이름만 `ext2`로 바꿔 만든다
- **THEN** 409 `physnet_conflict`이다

#### Scenario: physnet이 준비된 노드가 없다
- **WHEN** 준비된 노드가 하나도 없는 physnet `ext`로 만든다
- **THEN** 201이고 응답 헤더 `orbivisor-warning`에 `physnet ext`가 있다

### Requirement: 노드의 자원을 가리키는 네트워크는 루트 관리자만 만든다

네트워크를 만들 때, API는 만들 폴더의 `network.config`를 요구하고 브리지·공급자 네트워크에는 루트의 `cluster.admin`까지 요구해야 한다(SHALL).

#### Scenario: 폴더의 위임자가 VXLAN 네트워크를 만든다
- **GIVEN** 사용자가 네트워크 폴더의 `network.config`만 가졌다
- **WHEN** `spec.folder`에 그 폴더를 넣어 VNI 4242 네트워크를 만든다
- **THEN** 201이다

#### Scenario: 폴더의 위임자가 브리지 네트워크를 만든다
- **GIVEN** 같은 사용자다
- **WHEN** `{"bridge": "vmbr0", "vlan": 10, "folder": …}`로 만든다
- **THEN** 403이다

### Requirement: 모든 노드가 알기 전에는 새 꼴의 네트워크를 받지 않는다

네트워크를 만들거나 바꿀 때 필요한 기능을 알리지 않은 노드가 있으면, API는 스펙을 검증하기 전에 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: SDN 네트워크를 만든다
- **GIVEN** `sdn`을 알리지 않은 노드가 있다
- **WHEN** `{"sdn": {}}` 네트워크를 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: SDN 네트워크의 서브넷을 바꾼다
- **GIVEN** 같은 클러스터에 SDN 네트워크 `tenant`가 있다
- **WHEN** `tenant`에 `PATCH`로 `{"subnets": []}`를 보낸다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 라우팅을 모르는 노드가 있다
- **GIVEN** `sdn-routing`을 알리지 않은 노드가 있다
- **WHEN** 공급자 네트워크를 만들거나, 서브넷에 `floating_pools`나 `ipv6_mode`를 넣어 만들거나 `PATCH /networks/{key}`로 고친다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: SDN 네트워크는 SDN이 준비된 뒤에만 만든다

SDN이 준비되지 않은 동안 `sdn` 네트워크를 만들라는 요청을 받으면, API는 409 `sdn_not_ready`로 거절해야 한다(SHALL).

#### Scenario: SDN을 세우기 전이다
- **WHEN** 설정하지 않은 클러스터에서 `{"sdn": {}, "subnets": [{"cidr": "10.10.0.0/24"}]}`로 만든다
- **THEN** 409 `sdn_not_ready`이다

#### Scenario: SDN을 세운 뒤다
- **WHEN** SDN이 준비된 뒤 같은 요청을 보낸다
- **THEN** 201이고 `spec.sdn`은 `{}`이다

### Requirement: 영역으로 만든 네트워크는 뒷받침 칸으로 펼쳐 저장한다

`zone`이 든 만들기 요청을 받으면, API는 영역과 `tag`를 뒷받침 칸으로 펼쳐 저장하고 영역 이름은 저장하지 않아야 한다(SHALL).

#### Scenario: 브리지 영역에 태그를 준다
- **GIVEN** 브리지 `vmbr0`의 영역 `lan`이 있다
- **WHEN** `{"name": "office", "zone": "lan", "tag": 20}`으로 만든다
- **THEN** 201이고 `spec`은 `{"bridge": "vmbr0", "vlan": 20}`이다

#### Scenario: VXLAN 영역에 태그를 주지 않는다
- **GIVEN** 태그 범위가 1000~1001인 VXLAN 영역이 있고 그 VNI를 아무도 쓰지 않는다
- **WHEN** 태그 없이 만든다
- **THEN** 범위에서 비어 있는 가장 작은 VNI 1000이 저장된다
- **AND** 범위가 다 찬 뒤에는 409 `vni_in_use`이다

#### Scenario: EVPN 영역에서 외부까지 잇는다
- **GIVEN** VNI 100~101을 쓰는 EVPN 영역 `fabric`이 있고 두 번호가 모두 비었다
- **WHEN** 태그를 주지 않고 `fabric`에 네트워크를 만든다
- **THEN** `spec.vxlan`은 `{"vni":100,"evpn":true}`다. 일반 VXLAN의 거짓 표시는 저장할 때 생략한다
- **AND** EVPN을 직접 적어도 영역이 없으면 404 `zone_not_found`이고, 영역이 있지만 VNI가 범위 밖이면 400 `vni_not_allowed`다

#### Scenario: 영역에서 미러링이 쓰는 번호를 건너뛴다
- **GIVEN** 범위가 없는 VXLAN 영역에서 네트워크가 VNI 1과 2를 쓰고 포트 미러링이 3을 쓴다
- **WHEN** 서버가 태그 없는 요청에 쓸 VNI를 고른다
- **THEN** 4를 고른다

#### Scenario: 영역과 뒷받침 칸을 함께 준다
- **WHEN** `{"zone": "lan", "spec": {"bridge": "vmbr0"}}`로 만든다
- **THEN** 400 `zone_with_backing`이다

#### Scenario: 없거나 쓸 수 없는 영역을 준다
- **GIVEN** 영역 `gone`의 브리지 `vmbr9`가 어느 노드에도 없다
- **WHEN** 없는 영역 `nope`로, 그리고 `gone`으로 만든다
- **THEN** 앞은 404 `zone_not_found`이고, 뒤는 409 `zone_unusable`이며 `details.reason`은 `bridge_missing`이다

#### Scenario: 영역 없이 태그를 준다
- **WHEN** `zone` 없이 `tag`를 준다
- **THEN** 400이고 문구는 `tag is given only with zone`이다

#### Scenario: 오버레이 영역에 태그를 준다
- **GIVEN** SDN이 준비됐고 오버레이 영역 `ovl`이 있다
- **WHEN** `{"zone": "ovl", "tag": 3}`으로 만든다
- **THEN** 400이다

### Requirement: 지운 이름을 아직 가리키는 것이 있으면 그 이름으로 만들지 못한다

네트워크를 만들 때 라우터·유동 IP·부하 분산기·끝나지 않은 네트워크 옮기기가 그 이름을 가리키면, API는 409 `network_in_use`로 거절해야 한다(SHALL).

#### Scenario: 라우터가 지운 이름을 가리킨다
- **GIVEN** 네트워크 `t1`은 없고 라우터의 인터페이스가 `t1`을 가리킨다
- **WHEN** 이름 `t1`로 네트워크를 만든다
- **THEN** 409 `network_in_use`이고 문구에 `still refer to a deleted network named "t1"`이 있다
- **AND** 부른 사용자가 읽을 수 없는 라우터는 이름 대신 `1 router(s) you cannot see`로 나온다

### Requirement: 쓰는 중인 네트워크는 지우지 못한다

`DELETE /networks/{key}`를 받았을 때 VM(템플릿 포함)의 NIC, 라우터, 유동 IP, 부하 분산기, 끝나지 않은 네트워크 옮기기가 그 네트워크를 쓰면, API는 409 `network_in_use`로 거절해야 한다(SHALL).

#### Scenario: VM이 쓴다
- **GIVEN** VM `web`의 NIC가 `lan`에 붙어 있다
- **WHEN** `lan`을 지운다
- **THEN** 409 `network_in_use`이다
- **AND** 그 VM을 지운 뒤에는 204이고, 다시 읽으면 404이다

#### Scenario: 라우터와 유동 IP가 쓴다
- **GIVEN** 공급자 네트워크 `ext`가 라우터의 바깥이고 유동 IP가 있다
- **WHEN** `ext`를 지운다
- **THEN** 409 `network_in_use`이다

### Requirement: 지우기는 공급자 네트워크에만 루트 관리자를 요구한다

`DELETE /networks/{key}`를 받으면, API는 그 네트워크의 `network.config`를 요구하고 공급자 네트워크에는 루트의 `cluster.admin`까지 요구해야 한다(SHALL).

#### Scenario: 폴더의 위임자가 VXLAN 네트워크를 지운다
- **GIVEN** 사용자가 네트워크 폴더의 `network.config`를 가졌다
- **WHEN** 그 폴더의 쓰지 않는 VXLAN 네트워크를 지운다
- **THEN** 204이다

#### Scenario: 리비전이 낡았다
- **GIVEN** `If-Match`의 리비전이 지금 리비전과 다르다
- **WHEN** 쓰지 않는 네트워크를 지운다
- **THEN** 412 `revision_mismatch`이고 네트워크는 남는다

### Requirement: 만든 네트워크는 서브넷만 바꾼다

`PATCH /networks/{key}`를 받으면, API는 본문의 `subnets`로 서브넷 목록 전체를 바꾸고 다른 칸은 받지 않아야 한다(SHALL).

#### Scenario: 서브넷 목록을 바꾼다
- **GIVEN** 서브넷 `10.10.0.0/29`가 있는 네트워크 `tenant`가 있다
- **WHEN** `If-Match`에 지금 리비전을 넣고 그 서브넷에 `fd00::/64`를 더한 목록을 보낸다
- **THEN** 200이고 `spec.subnets[1].cidr`은 `fd00::/64`이다

#### Scenario: 폴더나 MTU를 바꾸려 한다
- **WHEN** 본문에 `folder`나 `mtu`를 넣는다
- **THEN** 400 `invalid_request`이고 네트워크는 그대로다

#### Scenario: 리비전이 낡았다
- **GIVEN** 다른 검사는 모두 지나는 서브넷 목록이고 `If-Match`의 리비전이 지금 리비전과 다르다
- **WHEN** 그 목록을 보낸다
- **THEN** 412 `revision_mismatch`이고 네트워크는 그대로다
- **AND** `If-Match`가 없으면 API가 처음 읽은 리비전으로 써서, 그 사이 네트워크가 바뀌었을 때 같은 412이다

#### Scenario: 선언형 문서로 다른 칸을 바꾼다
- **GIVEN** `Network` 문서가 있는 네트워크의 `mtu`를 다르게 적었다
- **WHEN** 그 문서의 적용을 계획한다
- **THEN** 그 걸음에 `immutable` 문제가 있고 문구에 `mtu cannot change; delete and recreate it by hand`가 있다

#### Scenario: 감사에 남는다
- **WHEN** `tenant`의 서브넷을 `10.10.0.0/29` 하나로 바꾼다
- **THEN** 감사 설명은 `network subnets tenant [10.10.0.0/29]`이고, 주소를 받은 NIC가 있으면 뒤에 `gave addresses to <수> interface(s)`가 붙는다

### Requirement: 물리 망에 닿는 네트워크의 서브넷은 루트 관리자만 바꾼다

`PATCH /networks/{key}`를 받으면, API는 그 네트워크의 `network.config`를 요구하고 브리지·공급자 네트워크에는 루트의 `cluster.admin`까지 요구해야 한다(SHALL).

#### Scenario: 운영자가 브리지 네트워크를 바꾼다
- **GIVEN** 브리지 네트워크 `lan`이 있다
- **WHEN** `operator` 역할의 사용자가 `{"subnets": []}`를 보낸다
- **THEN** 403이다

### Requirement: 쓰는 주소를 잃게 하는 서브넷 바꾸기는 거절한다

`PATCH /networks/{key}`의 목록에서 VM NIC, 라우터의 외부 주소, 유동 IP, 부하 분산기가 쓰는 주소가 든 서브넷이 빠지면, API는 409 `subnet_in_use`로 거절해야 한다(SHALL).

#### Scenario: VM이 주소를 쓴다
- **GIVEN** VM `a`의 NIC가 `10.10.0.2`를 쓴다
- **WHEN** `10.10.0.0/29`를 뺀 목록을 보낸다
- **THEN** 409 `subnet_in_use`이다
- **AND** 부른 사용자가 읽을 수 없는 VM은 이름 대신 `1 VM(s) you cannot see`처럼 수로만 나온다

#### Scenario: 게이트웨이를 바꾼다
- **WHEN** 같은 `cidr`의 `gateway`를 다른 주소로 보낸다
- **THEN** 400 `invalid_subnet`이다

#### Scenario: 라우터로 이어진 서브넷과 겹친다
- **GIVEN** 이 네트워크가 라우터의 인터페이스이고, 그 라우터의 다른 인터페이스나 외부 네트워크가 `10.10.0.0/24`를 쓴다
- **WHEN** 이 네트워크에 `10.10.0.0/25`를 더한다
- **THEN** 400 `invalid_subnet`이다

### Requirement: 주소가 모자란 서브넷 더하기는 통째로 거절한다

더할 서브넷에 주소 없는 NIC 모두에게 줄 빈 주소가 없으면, API는 네트워크와 VM을 바꾸지 않고 409 `ip_exhausted`로 거절해야 한다(SHALL).

#### Scenario: 빈 주소가 하나뿐이다
- **GIVEN** 서브넷 없는 네트워크 `l2`에 주소 없는 VM 둘이 붙어 있다
- **WHEN** 풀이 주소 하나뿐인 `10.20.0.0/29`를 더한다
- **THEN** 409 `ip_exhausted`이고 문구에 `2 interface(s)`와 `10.20.0.0/29 (1 free)`가 있다
- **AND** 네트워크의 리비전은 그대로다

### Requirement: 볼 수 있는 네트워크를 이름이나 id로 읽는다

`GET /networks`와 `GET /networks/{key}`를 받으면, API는 부른 사용자가 읽을 수 있는 네트워크만 주고 `key`로 이름과 id를 모두 받아야 한다(SHALL).

#### Scenario: 읽기 역할이 목록을 읽는다
- **GIVEN** 관리자가 네트워크 `lan`을 만들었다
- **WHEN** `viewer` 역할의 사용자가 목록과 `lan`을 읽는다
- **THEN** 둘 다 200이다

#### Scenario: 볼 수 없는 네트워크가 있다
- **GIVEN** 사용자가 `lan-a`가 든 폴더의 `operator`만 받았고 `lan-b`는 다른 폴더에 있다
- **WHEN** 목록과 `lan-b`를 읽는다
- **THEN** 목록에는 `lan-a`만 있고 `lan-b`는 404이다

#### Scenario: 레이블로 거른다
- **WHEN** `?label=env=prod&label=team`으로 목록을 읽는다
- **THEN** `env`가 `prod`이고 `team` 레이블이 있는 네트워크만 나온다

### Requirement: 붙을 브리지와 기본 MTU는 종류가 정한다

VM을 네트워크에 붙일 때, 노드는 브리지 네트워크면 그 브리지에, VXLAN 네트워크면 `oplv<VNI>`에, SDN 네트워크면 `br-int`에 붙이고, `mtu`가 없으면 VXLAN 1450, 오버레이 1442, 공급자 1500을 써야 한다(SHALL).

#### Scenario: VXLAN 네트워크의 기본값
- **WHEN** VNI 100, `mtu` 없는 네트워크를 쓴다
- **THEN** 브리지는 `oplv100`이고 MTU는 1450이다

#### Scenario: 브리지 네트워크의 MTU
- **WHEN** 브리지 네트워크를 쓴다
- **THEN** 네트워크가 정하는 MTU는 없고 브리지의 MTU를 따른다

#### Scenario: 게스트에 MTU를 알린다
- **GIVEN** `mtu` 없는 VXLAN 네트워크에 virtio NIC가 붙은 VM이 있다
- **WHEN** VM을 켠다
- **THEN** tap의 MTU는 1450이고 virtio 장치에 `host_mtu=1450`이 붙는다

### Requirement: Linux 브리지에 붙일 장치의 노드 쪽 MAC을 먼저 정한다

노드는 tap이나 veth를 Linux 브리지에 붙이기 전에 노드 쪽 장치의 MAC을 `fe`와 장치 이름의 해시 앞 5바이트로 정해야 한다(SHALL).

#### Scenario: 두 NIC의 tap을 만든다

- **WHEN** `op0123456789n0`과 `op0123456789n1`을 만들어 `vmbr0`에 붙인다
- **THEN** 두 장치는 `fe:`로 시작하는 서로 다른 주소를 받으며 `ip link set dev … address`는 MTU 설정과 `master vmbr0`보다 앞선다

#### Scenario: 컨테이너의 veth를 만든다

- **WHEN** 안쪽 끝이 `oc1n0`인 veth 한 쌍을 Linux 브리지에 붙인다
- **THEN** 안쪽 끝에는 스펙의 MAC을 주고 노드 쪽 끝에만 장치 이름에서 구한 `fe:` 주소를 준다

#### Scenario: OVS에서 Linux 브리지로 되돌린다

- **WHEN** `op6789abcdefn1`을 OVS에서 `oplmig0`으로 옮긴다
- **THEN** OVS 포트를 지운 뒤 tap을 다시 만들지 않고 노드 쪽 MAC을 설정한 다음 MTU 1500과 `master oplmig0`을 적용한다

### Requirement: tap은 네트워크의 VLAN과 브리지의 MTU를 따른다

VM의 NIC를 Linux 브리지에 붙일 때, 노드는 tap의 MTU를 브리지에 맞추고 `vlan`이 있으면 그 VLAN만 태그 없이 드나들게 해야 한다(SHALL).

#### Scenario: VLAN 30에 붙인다
- **GIVEN** VLAN 필터링이 켜진 브리지의 VLAN 30 네트워크가 있다
- **WHEN** 그 네트워크의 NIC가 있는 VM을 켠다
- **THEN** tap의 기본 VLAN이 빠지고 VLAN 30이 `PVID Egress Untagged`로 붙는다

#### Scenario: 브리지가 VLAN을 거르지 않는다
- **GIVEN** 브리지의 VLAN 필터링이 꺼져 있다
- **WHEN** VLAN이 있는 네트워크의 tap을 붙인다
- **THEN** 붙이기가 실패하고 오류에 `is not VLAN-aware`가 있다

#### Scenario: 노드에 브리지가 없다
- **WHEN** 이 노드에 없는 브리지 `vmbr9`에 tap을 붙인다
- **THEN** 붙이기가 실패하고 오류에 `bridge "vmbr9" not found on this node`가 있다

### Requirement: CLI는 뒷받침 하나로 네트워크를 만들고 표로 보인다

`network` 아래의 `network list`·`network get`·`network create`·`network delete`를 부르면, CLI는 만들 때 `--zone`·`--bridge`·`--vxlan`·`--sdn` 가운데 하나를 요구하고 준 값만 보내며 목록은 종류·브리지·MTU를 담은 표로 보여야 한다(SHALL).

#### Scenario: 영역과 VLAN을 함께 준다
- **WHEN** `network create lan --zone bridge-vmbr0 --vlan 20`을 부른다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 짝이 되는 값이 없다
- **WHEN** `--zone` 없이 `--tag 10`을 주거나 `--sdn` 없이 `--provider ext`를 준다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 폴더를 준다
- **WHEN** `--folder /teamA`를 함께 준다
- **THEN** 경로를 폴더 id로 바꿔 `spec.folder`에 넣어 보낸다

#### Scenario: 목록을 본다
- **WHEN** `network list`를 부른다
- **THEN** `NAME ZONE TYPE BRIDGE VLAN/VNI MTU SUBNETS` 열이 나오고, MTU를 주지 않은 VXLAN 네트워크는 1450, 브리지 네트워크는 `-`이다
- **AND** 영역을 찾지 못한 네트워크의 `ZONE`은 `-`이다

### Requirement: 웹은 네트워크마다 쓸 수 있는 노드와 쓰는 VM을 보인다

`/networks`를 열면, 웹 화면은 내장 NAT `user`를 맨 위에 두고 네트워크마다 영역·브리지·VLAN/VNI·MTU·브리지가 있는 노드를 보이며, 화면이 아는 VM·라우터·유동 IP가 쓰거나 VM 목록을 읽지 못한 네트워크의 지우기를 까닭과 함께 막아야 한다(SHALL).

#### Scenario: 브리지가 있는 노드가 없다
- **GIVEN** 네트워크 `lab`의 브리지 `br9`가 어느 노드에도 없다
- **WHEN** 목록을 연다
- **THEN** 그 줄에 `No node has this bridge`가 나온다

#### Scenario: VLAN 필터링이 꺼진 노드가 있다
- **GIVEN** VLAN 20 네트워크 `dmz`의 브리지가 `node-a`에서 VLAN을 거르지 않는다
- **WHEN** 목록을 연다
- **THEN** 그 줄에 `VLAN filtering is off on node-a`가 나온다

#### Scenario: VM이 쓰는 네트워크를 지우려 한다
- **GIVEN** VM `web`이 `lan`을 쓴다
- **WHEN** `lan`의 동작 메뉴를 연다
- **THEN** 지우기가 막혀 있고 `Remove the VM interfaces first.`가 보인다

#### Scenario: 라우터나 유동 IP가 쓴다
- **GIVEN** `ext`가 라우터의 외부이고 유동 IP가 있다
- **WHEN** `ext`의 동작 메뉴를 연다
- **THEN** 지우기가 막혀 있고 까닭은 `A router or floating IP uses it. Detach that first.`이다

#### Scenario: VM 목록을 읽지 못했다
- **WHEN** `GET /vms`가 403이다
- **THEN** 지우기가 막혀 있고 까닭은 `Can't check which VMs use this network, so it can't be deleted yet.`이다

### Requirement: 웹의 상세 서랍은 주소로 열리고 고치던 서브넷을 지킨다

`/networks?network=<이름>`을 열면, 웹 화면은 그 네트워크의 개요와 연결된 VM을 탭으로 보이고 탭을 옮겨도 저장하지 않은 서브넷 편집을 남겨야 한다(SHALL).

#### Scenario: 주소로 연다
- **GIVEN** VLAN 20 네트워크 `lan`의 브리지가 `node-a`에 있고 VM `web`의 첫 NIC가 `lan`에 붙어 있다
- **WHEN** `/networks?network=lan`을 연다
- **THEN** 개요에 브리지 `vmbr0`, VLAN 20, 노드 `node-a`가 나온다
- **AND** 연결된 VM 탭으로 옮기면 주소는 `?network=lan&tab=vms`가 되고 `web`의 줄에 `#1`과 MAC이 나온다

#### Scenario: 고치다가 탭을 옮긴다
- **GIVEN** `tenant`의 서랍에서 서브넷을 더해 `10.99.0.0/24`를 적고 저장하지 않았다
- **WHEN** 연결된 VM 탭으로 갔다가 개요로 돌아온다
- **THEN** 적은 `10.99.0.0/24`가 남아 있다

#### Scenario: 권한 탭
- **WHEN** 그 네트워크의 `permission.modify`가 없는 사용자가 서랍을 연다
- **THEN** 권한 탭이 없다

### Requirement: 웹은 만들 수 있는 영역만 내어 영역 꼴로 만든다

네트워크 만들기를 열면, 웹 화면은 루트 관리자가 아닌 사용자에게 일반 VXLAN·EVPN·오버레이 영역만 보이고 고른 폴더와 함께 영역 꼴의 요청을 보내야 한다(SHALL).

#### Scenario: 폴더의 위임자가 연다
- **GIVEN** 사용자가 폴더 `teamA`의 `network.config`만 가졌고 EVPN을 뺀 네 종류의 영역이 있다
- **WHEN** 만들기를 연다
- **THEN** 폴더는 `teamA`가 골라져 있고 영역은 `vxlan`과 `overlay`만 나온다
- **AND** EVPN 영역도 있으면 `evpn`을 함께 고를 수 있다

#### Scenario: 만들기 권한이 없다
- **WHEN** `operator` 역할의 사용자가 `/networks`를 연다
- **THEN** 만들기 단추가 없다

#### Scenario: 쓸 수 없는 영역이 있다
- **GIVEN** 오버레이 영역의 까닭이 `sdn_not_ready`다
- **WHEN** 영역 고르기를 연다
- **THEN** 그 영역은 `SDN (OVN) is not ready yet`와 함께 막혀 있고 `/sdn`으로 가는 링크가 있다

#### Scenario: VLAN을 거르지 않는 브리지에 태그를 준다
- **GIVEN** 브리지 영역의 `vlan_aware`가 거짓이다
- **WHEN** VLAN 칸에 20을 적는다
- **THEN** VLAN 인식이 꺼진 노드가 있다는 경고가 나오고 만들기는 막지 않는다

### Requirement: 웹의 만들기는 겹치지 않는 첫 값을 채운다

네트워크 만들기를 열거나 "비슷하게 만들기"를 고르면, 웹 화면은 이름·VNI와 일반 VXLAN·오버레이 네트워크의 IPv4 서브넷을 화면이 읽은 네트워크와 겹치지 않는 값으로 채워야 한다(SHALL).

#### Scenario: 쓸 수 있는 영역이 하나다
- **GIVEN** 네트워크 `net-1`(VNI 120)과 서브넷 `10.10.0.0/24`인 네트워크가 있고, 쓸 수 있는 영역이 태그 범위 없는 `vxlan` 하나다
- **WHEN** 만들기를 연다
- **THEN** 이름은 `net-2`, 영역은 `vxlan`, VNI는 121이다
- **AND** 주소는 DHCP이고 서브넷은 `10.10.1.0/24`, 게이트웨이 `10.10.1.1`, 할당 범위 `10.10.1.100`~`10.10.1.199`다

#### Scenario: 물리 망의 영역을 고른다
- **WHEN** 브리지·physnet·EVPN 중 하나를 새로 고른다
- **THEN** 주소는 관리 안 함이고 서브넷을 채우지 않는다

#### Scenario: EVPN 네트워크를 본뜬다
- **WHEN** 서브넷이 있는 EVPN 네트워크에서 "비슷하게 만들기"를 고른다
- **THEN** 영역 범위에서 새 VNI를 제안하고 기존 서브넷을 유지하며 유동 IP 범위는 비운다

#### Scenario: 비슷하게 만든다
- **GIVEN** VNI 120, MTU 1400인 네트워크 `ov`가 있다
- **WHEN** `ov`에서 "비슷하게 만들기"를 고른다
- **THEN** 이름은 `ov-2`, VNI는 121이고 영역과 MTU 1400은 그대로다

### Requirement: Terraform으로 네트워크를 만들고 읽는다

`orbivisor_network` 리소스와 data source를 쓰면, Terraform provider는 네트워크를 만들고 가져오고 이름으로 읽어야 한다(SHALL).

#### Scenario: 만든 네트워크를 가져온다
- **GIVEN** `orbivisor_network`로 만든 네트워크가 있다
- **WHEN** 이름으로 가져온다
- **THEN** 가져온 상태가 만든 상태와 같다

#### Scenario: VLAN을 바꾼다
- **WHEN** 리소스의 `vlan`을 바꾼다
- **THEN** 계획은 네트워크를 지우고 다시 만든다고 나온다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 네트워크의 뒷받침은 하나다 | `crates/orbivisor-types/src/network.rs::NetworkSpec` `crates/orbivisor-api/src/resources.rs::create_network` | `crates/orbivisor-api/tests/networks.rs::vxlan_networks_need_their_own_vni` `crates/orbivisor-types/src/network.rs::validates_the_three_kinds` | 시험 |
| 태그와 MTU는 종류마다 정한 범위에서만 받는다 | `crates/orbivisor-types/src/network.rs::NetworkSpec` | `crates/orbivisor-types/src/network.rs::validates_the_kind_and_its_fields` `crates/orbivisor-api/tests/networks.rs::admins_manage_networks_and_others_read` `crates/orbivisor-types/src/network.rs::validates_bridge_and_vlan` `crates/orbivisor-types/src/network.rs::validates_the_three_kinds` | 시험 |
| Orbivisor와 OVN이 쓰는 장치 이름은 브리지로 쓰지 못한다 | `crates/orbivisor-types/src/network.rs::check_bridge` `crates/orbivisor-types/src/network.rs::is_managed_ifname` | `crates/orbivisor-api/tests/sdn.rs::sdn_fields_are_gated_and_need_a_ready_sdn` `crates/orbivisor-types/src/network.rs::recognizes_managed_interface_names` `crates/orbivisor-types/src/network.rs::physnet_devices_are_managed_names` | 시험 |
| 네트워크 이름은 클러스터에서 하나다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-api/tests/networks.rs::admins_manage_networks_and_others_read` | 시험 |
| VNI는 네트워크와 포트 미러링이 나누어 쓴다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-cluster/src/exclusive.rs::SHARED_VNI_KINDS` `crates/orbivisor-cluster/src/state_machine.rs::check_exclusive` `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisor-api/tests/networks.rs::vxlan_networks_need_their_own_vni` `crates/orbivisor-api/tests/port_mirrors.rs::a_mirror_is_created_changed_and_deleted` `crates/orbivisor-cluster/src/folders.rs::zone_backings_and_vnis_are_exclusive` | 시험 |
| 공급자 네트워크는 physnet과 VLAN의 짝마다 하나다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-cluster/src/exclusive.rs` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 노드의 자원을 가리키는 네트워크는 루트 관리자만 만든다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-api/src/resources.rs::require_host_admin` | `crates/orbivisor-api/tests/permissions.rs::host_pools_and_bridges_need_cluster_admin` `crates/orbivisor-api/tests/sdn_routing.rs::routers_follow_network_folders` | 시험 |
| 모든 노드가 알기 전에는 새 꼴의 네트워크를 받지 않는다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-api/src/sdn.rs::patch_network` | `crates/orbivisor-api/tests/sdn.rs::sdn_fields_are_gated_and_need_a_ready_sdn` `crates/orbivisor-api/tests/sdn_routing.rs::routing_needs_every_node_and_a_ready_sdn` `crates/orbivisor-api/tests/network_zones.rs::mixed_versions_refuse_zones_and_kernel_subnets` | 시험 |
| SDN 네트워크는 SDN이 준비된 뒤에만 만든다 | `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/tests/sdn.rs::sdn_fields_are_gated_and_need_a_ready_sdn` | 시험 |
| 영역으로 만든 네트워크는 뒷받침 칸으로 펼쳐 저장한다 | `crates/orbivisor-api/src/network_zones.rs::expand` `crates/orbivisor-api/src/network_zones.rs::next_free_vni` `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-api/src/network_zones.rs::check_evpn_network` `crates/orbivisor-types/src/network.rs::Vxlan` `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::expand` | `crates/orbivisor-api/tests/network_zones.rs::networks_are_created_in_zones` `crates/orbivisor-api/src/network_zones.rs::picks_the_lowest_free_vni_in_the_range` `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` | 시험 |
| 지운 이름을 아직 가리키는 것이 있으면 그 이름으로 만들지 못한다 | `crates/orbivisor-api/src/routing.rs::check_name_unreferenced` `crates/orbivisor-api/src/routing.rs::network_users` | `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| 쓰는 중인 네트워크는 지우지 못한다 | `crates/orbivisor-api/src/resources.rs::delete_network` `crates/orbivisor-api/src/routing.rs::check_network_unused` | `crates/orbivisor-api/tests/networks.rs::vms_use_existing_networks_which_cannot_be_deleted_while_used` `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 지우기는 공급자 네트워크에만 루트 관리자를 요구한다 | `crates/orbivisor-api/src/resources.rs::delete_network` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |
| 만든 네트워크는 서브넷만 바꾼다 | `crates/orbivisor-api/src/sdn.rs::patch_network` `crates/orbivisor-api/src/sdn.rs::NetworkPatch` `crates/orbivisor-api/src/declarative/kinds/network.rs::updatable` | `crates/orbivisor-api/tests/sdn.rs::subnets_change_and_addresses_are_listed` | 시험 |
| 물리 망에 닿는 네트워크의 서브넷은 루트 관리자만 바꾼다 | `crates/orbivisor-api/src/sdn.rs::patch_network` `crates/orbivisor-api/src/resources.rs::require_host_admin` | `crates/orbivisor-api/tests/network_zones.rs::kernel_networks_get_ipam` | 시험 |
| 쓰는 주소를 잃게 하는 서브넷 바꾸기는 거절한다 | `crates/orbivisor-api/src/sdn.rs::patch_network` `crates/orbivisor-api/src/routing.rs::check_subnet_unused` `crates/orbivisor-api/src/routing.rs::check_router_overlap` | `crates/orbivisor-api/tests/sdn.rs::subnets_change_and_addresses_are_listed` `crates/orbivisor-api/tests/sdn.rs::subnet_in_use_hides_other_folders` `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 주소가 모자란 서브넷 더하기는 통째로 거절한다 | `crates/orbivisor-api/src/sdn.rs::patch_network` `crates/orbivisor-api/src/sdn.rs::fill_empty_nics` | `crates/orbivisor-api/tests/sdn.rs::adding_subnets_fills_interfaces_without_addresses` | 시험 |
| 볼 수 있는 네트워크를 이름이나 id로 읽는다 | `crates/orbivisor-api/src/resources.rs::list` `crates/orbivisor-api/src/resources.rs::lookup` `crates/orbivisor-api/src/resources.rs::LabelFilter` | `crates/orbivisor-api/tests/networks.rs::admins_manage_networks_and_others_read` `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 붙을 브리지와 기본 MTU는 종류가 정한다 | `crates/orbivisor-types/src/network.rs::bridge_name` `crates/orbivisor-types/src/network.rs::DEFAULT_VXLAN_MTU` `crates/orbivisor-reconciler/src/resolve.rs::runtime_nic` | `crates/orbivisor-types/src/network.rs::names_the_bridge_and_mtu_of_each_kind` `crates/orbivisor-types/src/network.rs::names_the_bridge_and_mtu_of_sdn_networks` `crates/orbivisor-types/src/network.rs::validates_provider_networks` `crates/orbivisord/tests/vxlan.rs::vxlan_networks_get_devices_and_vm_nics_join_them` | 시험 |
| Linux 브리지에 붙일 장치의 노드 쪽 MAC을 먼저 정한다 | `crates/orbivisor-driver/src/net.rs::high_mac` `crates/orbivisor-driver/src/net.rs::tap_commands` `crates/orbivisor-driver/src/net.rs::device_add` `crates/orbivisor-driver/src/net.rs::relink_commands` | `crates/orbivisor-driver/src/net.rs::taps_have_their_own_high_mac` `crates/orbivisor-driver/src/net.rs::plain_tap_joins_the_bridge` `crates/orbivisor-driver/src/net.rs::tap_takes_the_bridge_mtu_before_joining` `crates/orbivisor-driver/src/net.rs::a_container_nic_is_a_veth_pair` `crates/orbivisor-driver/src/net.rs::relinking_moves_the_tap_without_recreating_it` | 시험 |
| tap은 네트워크의 VLAN과 브리지의 MTU를 따른다 | `crates/orbivisor-driver/src/net.rs::tap_commands` `crates/orbivisor-driver/src/net.rs::linux_bridge` | `crates/orbivisor-driver/src/net.rs::vlan_tap_replaces_the_default_pvid` `crates/orbivisor-driver/src/net.rs::tap_takes_the_bridge_mtu_before_joining` `crates/orbivisord/tests/bridge.rs::vm_nics_join_the_bridge_with_their_vlan` | 시험 |
| CLI는 뒷받침 하나로 네트워크를 만들고 표로 보인다 | `crates/orbivisorctl/src/cli.rs::NetworkCreate` `crates/orbivisorctl/src/cli.rs::network_row` `crates/orbivisorctl/src/zone.rs::zone_of` | `crates/orbivisorctl/src/cli.rs::parses_network_create` `crates/orbivisorctl/src/cli.rs::network_list_shows_kind_bridge_and_mtu` | 시험 |
| 웹은 네트워크마다 쓸 수 있는 노드와 쓰는 VM을 보인다 | `web/src/networks/NetworksPage.tsx::NetworksPage` `web/src/networks/networks.ts::bridgeNodes` | `web/src/networks/NetworksPage.test.tsx` | 시험 |
| 웹의 상세 서랍은 주소로 열리고 고치던 서브넷을 지킨다 | `web/src/networks/NetworkSheet.tsx::NetworkSheet` | `web/src/networks/NetworksPage.test.tsx` | 시험 |
| 웹은 만들 수 있는 영역만 내어 영역 꼴로 만든다 | `web/src/networks/create/network.ts::pickableZones` `web/src/networks/create/NetworkCreate.tsx::ZoneCards` `web/src/networks/create/NetworkCreate.tsx::VlanForm` `web/src/networks/zones.ts::DELEGATED_ZONE_KINDS` | `web/src/networks/NetworksPage.test.tsx` `web/src/networks/create/network.test.ts` | 시험 (실기 미확인) |
| 웹의 만들기는 겹치지 않는 첫 값을 채운다 | `web/src/networks/create/network.ts::initialNetwork` `web/src/networks/create/network.ts::withZone` `web/src/networks/create/network.ts::fromNetwork` `web/src/networks/zones.ts::suggestVni` `web/src/networks/create/network.ts::defaultAddressing` | `web/src/networks/create/network.test.ts` `web/src/networks/NetworksPage.test.tsx` | 시험 (실기 미확인) |
| Terraform으로 네트워크를 만들고 읽는다 | `terraform/internal/resources/kinds.go` `terraform/internal/datasources/datasources.go` | `terraform/internal/provider/acc_test.go::TestAccNetworking` `terraform/internal/provider/acc_test.go::TestAccDataSources` | 시험 |

## 확인 메모

- **EVPN 영역**: 계획 185의 `evpn-zone` 기능은 EVPN 네트워크를 직접 지정해도 필요하다. 만들 때 폴더의 `network.config`를 확인하고 일반 VXLAN과 같은 독점 VNI를 쓴다. EVPN의 권한·웹 기본값과 복제는 코드로 확인했다. 외부 구간과 범위 검사는 `evpn-zones`에서 다룬다.

- **계보**: 계획 7이 브리지 네트워크를, 계획 25가 VXLAN 네트워크를, 계획 107이 영역 꼴의 만들기와 커널 네트워크의 서브넷, 저장소의 VNI 겹침 막기를
  다룬다(번호는 지도의 값이고 계획 본문은 통독하지 않고 검색했다). 까닭은 `docs/superpowers/specs/2026-11-03-network-sdn-design.md`와
  `docs/superpowers/specs/2026-12-15-network-zones-design.md`에 있다. 계획 25 가운데 노드의 장치는 `vxlan-devices`로 나눴다.
- **계획 183**: `docs/superpowers/specs/2026-12-29-plan183-port-mirror-design.md` §3이 네트워크와 미러링 사이의 VNI 충돌 방지를 더했다. 높은 번호부터 고르는 반대쪽은 `port-mirroring`이 다룬다.
- **브리지 MAC** — `docs/superpowers/specs/2026-12-27-plan177-ft-design.md` 3절은 VM 인계 때 브리지 MAC이 바뀌어 기존 연결이 멎은 사례를 기록했다. 변경은 일반 VM에도 적용한다. `fe:` 주소는 Linux 브리지 쪽 포트에 주며 브리지 자체의 MAC을 고정하지 않는다. OVS에 바로 붙이는 `crates/orbivisor-driver/src/net.rs::ovs_tap_commands`에는 이 단계가 없다.
- **실기 미확인의 까닭**: 계획 107의 "실험실" 절과 "107-4" 절이 네트워크 만들기 화면을 직접 보지 못했다고 적었다(대장 `U-87`).
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` "노드 자원" — 폴더의 `network.config`로 네트워크를 지울 수 있다 — 공급자 네트워크의 지우기는 루트 `cluster.admin`도 요구한다
    (`docs/guide/network.md`의 공급자 절은 코드와 같다). `crates/orbivisor-api/src/resources.rs::delete_network`.
  - `docs/guide/network.md` "영역에 네트워크 만들기"의 오류 — `--zone`과 `--bridge`·`--vlan` 따위를 함께 주면 400 `zone_with_backing`이다 — CLI는 요청을 보내지 않고
    인자 오류로 끝난다. 이 400은 API를 직접 부를 때만 나온다. `crates/orbivisorctl/src/cli.rs::NetworkCreate`.
  - `docs/guide/network.md` "외부(공급자) 네트워크와 노드 physnet", `docs/guide/web-ui.md`의 네트워크 작성기 두 줄 — 웹은 종류 카드에서 고르고 physnet을 적으며
    공급자 네트워크의 MTU(기본 1500)를 받는다 — 웹은 영역 카드로 고르고, physnet 입력이 없으며, physnet 영역의 네트워크에는 MTU를 보내지 않는다.
    `web/src/networks/create/network.ts::networkRequest`.
  - `docs/guide/network.md` "외부(공급자) 네트워크와 노드 physnet" — physnet이 준비된 노드가 없으면 경고(`orbivisor-warning`)가 나온다 — API는 헤더를 주고 웹은 보이지만
    CLI의 `network create`는 헤더를 버린다. `crates/orbivisorctl/src/client.rs::send`.
- **시험이 없는 시나리오**(코드로만 확인했다):
  - "네트워크의 뒷받침은 하나다"의 "스펙도 영역도 없다", "영역으로 만든 네트워크는…"의 `tag is given only with zone` 문구(시험은 400만 단언).
  - "VNI는 네트워크와 포트 미러링이 나누어 쓴다"의 두 API 노드가 동시에 만드는 경우는 저장소 단위 시험으로만 본다.
  - "모든 노드가 알기 전에는…"의 네트워크 `folder` 기능, "라우팅을 모르는 노드가 있다"의 만들기에 넣은 `floating_pools`와 `PATCH`로 넣은 `ipv6_mode`.
  - "지운 이름을 아직 가리키는…"의 유동 IP·부하 분산기·네트워크 옮기기와 `still refer to a deleted network named` 문구.
  - "쓰는 중인 네트워크는…"의 부하 분산기·네트워크 옮기기, "쓰는 주소를 잃게 하는…"의 라우터로 이어진 서브넷 겹침.
  - "지우기는 공급자 네트워크에만…"의 위임자 지우기는 `crates/orbivisor-api/tests/permissions.rs::host_pools_and_bridges_need_cluster_admin`이 단언하지만, 핵심인
    종류에 따른 권한 차이와 412는 코드로만 확인해 근거를 `코드`로 두었다.
  - "만든 네트워크는 서브넷만 바꾼다"의 폴더·MTU 거절, 낡은 리비전의 412, 선언형 문서의 `immutable`(다른 종류의 시험만 있다), 감사 설명.
    `crates/orbivisor-api/tests/sdn.rs::subnets_change_and_addresses_are_listed`의 낡은 리비전은 쓰는 서브넷 검사에 먼저 걸려 409다.
  - "볼 수 있는 네트워크를…"의 id로 읽기와 레이블 거르기.
  - "tap은…"의 VLAN을 거르지 않는 브리지와 없는 브리지, "CLI는…"의 `--sdn` 없는 `--provider`와 `--folder`.
  - "웹의 상세 서랍은…"의 권한 탭이 없는 경우, "Terraform으로…"의 `vlan` 바꾸기(스키마).
- **다루지 않는 것**: 영역의 정의·쓸 수 있는지·저절로 생기는 영역과 새 네트워크가 물려받는 영역의 MTU는 `network-zones`, 서브넷 값의 규칙과 `kernel-ipam` 조건, 쓰는 IPv6 서브넷의 모드
  바꾸기, 더한 서브넷의 주소를 NIC에 주기, 주소 고르기·DHCP·`network subnet`·`network ips`는 `ipam-dhcp`, NIC의 모델·MAC·속도 제한과 NIC를 붙일 때의 `network.assign`은 `vm-nics`,
  라우터·유동 IP는 `sdn-routers`·`floating-ips`, 노드의 physnet은 `sdn-gateway-nodes`, 노드의 물리 포트는 `physical-network`, 단순 네트워크를 SDN으로 옮기기는 `network-migration`, 네트워크 구성도는
  `network-topology`가 다룬다. NIC가 요구하는 브리지로 노드를 고르는 규칙은 `placement-rules`, 60초마다의 브리지 목록 갱신은 `nodes`에 있다.
  VXLAN 네트워크의 노드 장치(underlay 주소를 정하기, `oplv<VNI>`·`oplx<VNI>`를 만들고 맞추고 되돌리고 치우기, 남이 만든 장치를 그대로 두기)는 `vxlan-devices`가 다룬다.
  폴더 없이 만들 때의 400 `folder_required`, 볼 수 없는 폴더의 404, 공용 네트워크의 `network.assign`은 `effective-permissions`, 지운 네트워크에 건 grant의 정리는 `permissions`,
  폴더 옮기기는 `folder-members`, 네트워크 수의 상한은 `folder-quotas`, 선언형 적용은 `declarative-apply`에 있다.
  만들기 요청의 감사 설명은 차이 대장 Q-905, 이름으로 네트워크가 있는지 드러나는 것은 Q-779다. 라우터의 외부 네트워크에 서브넷을 더할 때의 겹침은 `sdn-routers`의 결함 의심이다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 지우기의 409 `network_in_use`가 볼 수 없는 VM의 이름을 담는다. 지금 동작 — 그 네트워크를 쓰는 VM의 이름을 부른 사용자의 읽기 권한과 상관없이 적는다. 의심하는 까닭 — 같은
    처리기가 라우터·유동 IP·부하 분산기·옮기기는 읽을 수 없으면 수로만 알리고 `subnet_in_use`도 VM을 그렇게 가린다. 가까운 줄은 Q-221이고 Q-923과는 뿌리가 다르다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::delete_network`.
  - 결함 의심(확신 낮음): 지우기와 VM 붙이기가 겹치면 없는 네트워크를 가리키는 NIC가 남을 수 있다. 지금 동작 — 지우기는 VM이 쓰는지 본 뒤 따로 지우고 저장소의 지우기 검사는 폴더만 본다. 의심하는
    까닭 — 지운 이름을 다시 쓰지 못하게 하는 검사가 라우터·유동 IP만 보고 VM은 보지 않아, 남은 NIC가 뒤에 같은 이름으로 만든 네트워크를 가리키게 된다. Q-96·Q-1115와 같은 꼴이다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::delete_network`, `crates/orbivisor-cluster/src/folders.rs::check_delete`, `crates/orbivisor-api/src/routing.rs::network_users`.
  - 결함 의심: 라우터에 이은 네트워크의 마지막 서브넷을 빼도 받는다. 지금 동작 — 서브넷 빼기는 라우터의 외부 주소만 보고 인터페이스는 보지 않는다. 의심하는 까닭 — 라우터 쪽 검사는 서브넷 없는
    인터페이스를 400 `invalid_router`로 거절하므로, 그 뒤 그 라우터의 바꾸기는 설명만 바꿔도 거절된다. 앵커 — `crates/orbivisor-api/src/routing.rs::check_subnet_unused`,
    `crates/orbivisor-api/src/routing.rs::check_router`.
  - 의문(확신 낮음, 대장 `Q-1412`): 네트워크를 만들 권한이 없어도 영역이 있는지 응답 코드로 안다. 만들기가 영역을 먼저 풀고 `network.config`를 나중에 보아, 없는 영역이면 404 `zone_not_found`, 쓸 수 없는
    영역이면 409 `zone_unusable`이 403보다 먼저 나온다. 앵커 — `crates/orbivisor-api/src/resources.rs::create_network`, `crates/orbivisor-api/src/network_zones.rs::expand`.
  - 결함 의심(대장 `Q-1413`): 서브넷 겹침 오류가 볼 수 없는 네트워크와 라우터의 이름을 담는다. 지금 동작 — 라우터에 이은 네트워크에 서브넷을 더할 때 겹치면 400의 글에 다른 네트워크의 이름·서브넷과
    라우터 이름이 나오고, 부른 사용자가 그것을 읽을 수 있는지는 보지 않는다. 의심하는 까닭 — 같은 처리기의 409 `subnet_in_use`는 읽을 수 없는 VM을 수로만 적는다. 앵커 —
    `crates/orbivisor-api/src/routing.rs::check_router_overlap`, `crates/orbivisor-api/src/sdn.rs::patch_network`.
  - 결함 의심(대장 `Q-1983`): 웹은 네트워크만 보고 VNI를 채우므로 영역의 첫 빈 번호를 미러링이 쓰면 제안대로 보낸 요청이 409가 될 수 있다. 서버는 태그를 생략하면 그 번호를 건너뛴다. `web/src/networks/create/network.ts::withZone`, `web/src/networks/zones.ts::suggestVni`, `crates/orbivisor-api/src/network_zones.rs::next_free_vni`. 코드로만 확인, 재현하지 않음.
  - 의문(대장 `Q-1227`): 만들기의 409 `vni_in_use`가 VNI를 쥔 네트워크의 이름을 읽기 권한과 상관없이 담는다. 안내서가 이름이 든 문구를 싣지만 읽을 수 없는 네트워크일 때를 말한 글은 없다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::create_network`.
  - 의문: 웹은 부하 분산기나 끝나지 않은 옮기기만 쓰는 네트워크의 지우기를 막지 않고, 누른 뒤 서버의 409로 알린다. 앵커 — `web/src/networks/NetworksPage.tsx::NetworksPage`.
  - 의문: Terraform에서 다시 만들기로 표시된 칸은 `vlan`뿐이다. `bridge`·`vxlan`·`sdn`·`mtu`도 서버가 바꾸지 못하는데 표시가 없어, 바꾸면 교체 대신 서버의 `immutable` 문제로 막히는 것으로
    보인다. 앵커 — `terraform/internal/resources/kinds.go`.
