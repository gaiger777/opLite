# vm-nics

> 기준 main `834cb920` (2026-12-28) · 도메인 network · 계보 계획 54, 65, 67, 107, 139, 177 · 안내서 `docs/guide/network.md#포트-보안`, `docs/guide/ft.md`

## Purpose

VM의 NIC를 더하고 빼며, NIC마다 큐 수(멀티큐)·속도 제한과 DSCP(QoS)·허용 주소를 정한다. 노드와 OVN은 NIC가 제 MAC과 제 주소로만
보내게 하고(포트 보안), 라우터·방화벽 VM처럼 남의 패킷을 넘기는 NIC에만 네트워크 관리자가 허용 주소로 범위를 넓혀 준다. VM을 운영하는
사용자가 API·CLI·웹으로 쓴다.

이 문서에서 이중화(FT) 편집 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다. 이중화와 함께 쓸 수 없는 장치 조합은 편집 제한을 검사하기 전에 거절한다.

## Requirements

### Requirement: NIC는 16개까지이고 MAC은 겹치지 않는 유니캐스트다

API는 NIC가 16개를 넘거나 MAC이 멀티캐스트인 VM 스펙을 400 `invalid_request`로, 한 스펙의 NIC 둘이 같은 MAC을 적은 요청을 409
`mac_in_use`로 거절해야 한다(SHALL).

#### Scenario: NIC 17개

- **WHEN** MAC이 없는 NIC 17개로 VM을 만든다
- **THEN** 400이고 메시지는 `a VM can have at most 16 NICs`다

#### Scenario: 멀티캐스트 MAC

- **WHEN** NIC의 MAC을 `01:00:5e:00:00:01`로 적는다
- **THEN** 400이고 메시지는 `MAC address 01:00:5e:00:00:01 is a multicast address`다

#### Scenario: 한 요청 안에서 겹친 MAC

- **WHEN** NIC 둘에 같은 MAC `52:54:00:12:34:56`을 적어 VM을 만든다
- **THEN** 409 `mac_in_use`다

### Requirement: 새로 붙이는 네트워크마다 붙이는 권한이 있어야 한다

API는 VM을 만들거나 고칠 때 그 VM의 NIC가 아직 쓰지 않던 네트워크(`user`는 빼고)마다 `network.assign`을 요구해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 네트워크

- **GIVEN** 사용자가 VM의 `vm.config`는 있고 네트워크 `dmz`는 읽기만 할 수 있다
- **WHEN** 그 VM에 `dmz`의 NIC를 더한다
- **THEN** 403 `forbidden`이다

#### Scenario: 볼 수 없는 네트워크

- **WHEN** 볼 수 없는 네트워크의 NIC를 더한다
- **THEN** 404 `not_found`이고 메시지는 `network "…" not found`다

#### Scenario: 이미 쓰는 네트워크

- **GIVEN** 관리자가 VM의 NIC를 `dmz`에 붙여 두었다
- **WHEN** `dmz`의 `network.assign`이 없는 사용자가 그 VM의 메모리를 바꾼다
- **THEN** 네트워크 권한 때문에 거절되지 않는다

### Requirement: 큐 수는 범위와 모델과 vCPU 수 안이어야 한다

API는 NIC의 `queues`가 1~16 밖이거나(칸에 들지 않는 256 이상과 음수는 `invalid_request`), 둘 이상인데 모델이 `virtio`가 아니거나, VM의 최대 vCPU(`cpu.max_vcpus`가 있으면 그것)보다 많거나,
`user` 네트워크의 NIC에 둘 이상을 주면 400 `invalid_nic`으로 거절해야 한다(SHALL).

#### Scenario: 받지 않는 값

- **WHEN** 4 vCPU VM에 `queues` 0이나 `e1000e` NIC의 `queues` 2를, 32 vCPU VM에 `queues` 17을, 2 vCPU VM에 `queues` 4를 준다
- **THEN** 모두 400 `invalid_nic`이다

#### Scenario: 사용자 네트워크

- **WHEN** `user` 네트워크 NIC에 `queues` 2를 준다
- **THEN** 400 `invalid_nic`이다(tap이 없다)

#### Scenario: 핫플러그 상한까지

- **GIVEN** `cpu.cores`가 2이고 `cpu.max_vcpus`가 4다
- **WHEN** `queues` 4인 virtio NIC로 VM을 만든다
- **THEN** 201이다

### Requirement: 둘 이상의 큐는 모든 노드가 알 때만 받는다

API는 `queues` 1을 칸 없음으로 저장하고, 둘 이상은 모든 노드가 기능 `nic-multiqueue`를 알릴 때만 받으며 아니면 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** `nic-multiqueue`를 알리지 않은 노드가 있다
- **WHEN** `queues` 4로 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 큐 하나

- **GIVEN** 같은 클러스터다
- **WHEN** `queues` 1로 VM을 만든다
- **THEN** 201이고 답의 NIC에 `queues` 칸이 없다

### Requirement: 큐 수는 꺼진 VM에서만 바꾼다

API는 같은 MAC을 가진 NIC의 큐 수 변경을 이중화 편집 제한이 없고 VM이 꺼져 있을 때만 허용해야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** 이중화 편집 제한이 없고 큐 4개인 NIC를 쓰는 VM `a`가 돌고 있다
- **WHEN** `queues`를 2로 바꾸는 `PUT /vms/a`를 부른다
- **THEN** 409 `vm_running`이다

#### Scenario: 꺼진 뒤

- **WHEN** VM을 끈 뒤 같은 변경을 보낸다
- **THEN** 200이고 `queues`는 2다

#### Scenario: 큐가 여럿인 새 NIC

- **GIVEN** 이중화 편집 제한이 없는 4 vCPU VM이 돌고 있고 모든 노드가 `hotplug`와 `nic-multiqueue`를 알린다
- **WHEN** `queues` 4인 새 NIC를 목록 끝에 더한다
- **THEN** 큐 수 때문에 거절하지 않고, `vm-hotplug` Task가 큐 넷의 tap으로 붙인다

#### Scenario: 이중화한 VM의 큐와 NIC 변경

- **GIVEN** 꺼진 2 vCPU VM에 `spec.ft`가 있고 브리지에 붙은 virtio NIC 하나가 큐 하나를 쓰며 모든 노드가 `nic-multiqueue`를 지원한다
- **WHEN** `PUT /vms/{key}`로 같은 NIC의 `queues`를 2로 바꾼다
- **THEN** 이중화와 다중 큐가 함께 쓰일 수 없어 409 `ft_conflict`이고 `details.conflicts`에 `nic_queues`가 있다
- **AND** 대신 큐가 하나인 유효한 두 번째 NIC를 더하면 이중화 편집 제한에 걸려 409 `ft_active`다

### Requirement: 멀티큐 NIC는 큐 수만큼의 tap과 virtio 장치로 단다

노드는 큐가 둘 이상인 NIC의 tap을 `multi_queue`로 만들고 virtio 장치를 `mq=on`과 큐 수의 두 배에 2를 더한 `vectors`로 달아야 한다(SHALL).

#### Scenario: 큐 넷

- **WHEN** 큐 4개인 NIC로 VM을 켠다
- **THEN** 브리지 NIC든 SDN NIC든 tap은 `ip tuntap add … mode tap multi_queue`로 만들고, 장치 인자는 `mq=on,vectors=10`으로 끝난다

#### Scenario: 큐 하나

- **WHEN** `queues`가 없는 NIC로 VM을 켠다
- **THEN** tap 명령에 `multi_queue`가 없고 장치 인자에 `mq=`가 없다

### Requirement: 노드는 vhost-net을 쓸 수 있는지 알린다

노드는 시작할 때 가속이 KVM이면 `/dev/vhost-net`을 열어 보고 열리면 `NodeStatus.vhost_net`을 참으로 알려야 한다(SHALL).

#### Scenario: 장치를 열지 못한다

- **GIVEN** KVM 노드에 `/dev/vhost-net`이 없다
- **WHEN** 노드가 시작한다
- **THEN** 경고를 남기고 노드 상태에 `vhost_net`이 없다(거짓은 쓰지 않는다)

#### Scenario: KVM이 아닌 노드와 위트니스

- **WHEN** TCG 노드나 위트니스 노드가 시작한다
- **THEN** 노드 상태에 `vhost_net`이 없다

#### Scenario: 웹의 노드 목록

- **WHEN** `vhost_net`이 참인 노드를 노드 목록에서 본다
- **THEN** 하이퍼바이저 칸에 vhost-net 줄이 보인다

### Requirement: QoS 값은 정해진 범위 안이어야 한다

API는 NIC의 `qos`에 `out_mbps`·`in_mbps`·`dscp`가 하나도 없거나, 속도가 1~100000 Mbit/s 밖이거나, `burst_kbit`가 1~10000000 밖이거나
속도 없이 주어졌거나, `dscp`가 0~63 밖이면 400 `invalid_qos`로(칸에 들지 않는 음수와 256 이상의 `dscp` 따위는 400 `invalid_request`로)
거절해야 한다(SHALL).

#### Scenario: 빈 qos

- **WHEN** `qos`를 `{}`로 준다
- **THEN** 400 `invalid_qos`다

#### Scenario: 범위 밖

- **WHEN** `out_mbps` 0, `in_mbps` 100001, `burst_kbit` 10000001, `dscp` 64 가운데 하나를 준다
- **THEN** 400 `invalid_qos`다

#### Scenario: 속도 없는 버스트

- **WHEN** `{"dscp": 1, "burst_kbit": 10}`을 준다
- **THEN** 400이고 메시지에 `qos burst_kbit needs out_mbps or in_mbps`가 있다

### Requirement: QoS는 tap이 있는 NIC에, DSCP는 SDN NIC에만 건다

API는 `sdn-services`를 알리지 않은 노드가 있으면 `qos`가 있는 VM을 409 `cluster_upgrading`으로, `user` 네트워크 NIC의 `qos`를 400
`invalid_qos`로, SDN이 아닌 네트워크 NIC의 `dscp`를 400 `qos_dscp_needs_sdn`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** `sdn-services`를 알리지 않은 노드가 있다
- **WHEN** `{"out_mbps": 100}`인 NIC로 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 사용자 네트워크

- **WHEN** `user` 네트워크 NIC에 `{"out_mbps": 100}`을 준다
- **THEN** 400 `invalid_qos`다

#### Scenario: 브리지 네트워크의 DSCP

- **GIVEN** 네트워크 `lan`은 브리지 네트워크다
- **WHEN** `lan` NIC에 `{"out_mbps": 100, "dscp": 46}`을 준다
- **THEN** 400 `qos_dscp_needs_sdn`이다
- **AND** `{"out_mbps": 100, "in_mbps": 200}`이면 201이다

### Requirement: 단순 NIC의 속도 제한은 tc를 걸 수 있는 노드에서만 돈다

API와 스케줄러는 SDN도 `user`도 아닌 네트워크의 NIC에 속도 제한이 있는 VM을 `NodeStatus.qos`가 참인 노드에만 놓고, 그렇지 않은 노드를
지정한 요청은 409 `qos_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 노드를 고른다

- **GIVEN** 남은 메모리가 많은 노드는 `qos`를 알리지 않고, 적은 노드는 `qos`가 참이다
- **WHEN** 브리지 NIC에 속도 제한을 둔 VM의 노드를 고른다
- **THEN** `qos`가 참인 노드로 간다

#### Scenario: 못 하는 노드를 지정했다

- **WHEN** 같은 VM을 `qos`가 참이 아닌 노드로 지정해 만든다
- **THEN** 409 `qos_unsupported`다

#### Scenario: SDN NIC의 속도 제한

- **WHEN** 속도 제한이 SDN NIC에만 있다
- **THEN** 노드의 `qos`를 보지 않는다

### Requirement: 노드는 tc 능력을 시험해 보고 알린다

노드는 시작할 때 시험 장치에 tc `clsact`를 달아 보고 되면, 모든 노드가 `sdn-services`를 알린 뒤에 `NodeStatus.qos`를 참으로 알려야
한다(SHALL).

#### Scenario: 시험 장치

- **WHEN** Linux 노드가 능력을 시험한다
- **THEN** 장치 `oplqosprobe`를 만들어 `clsact`를 달아 본 뒤 지운다

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 노드 `n2`가 `sdn-services`를 알리지 않는다
- **WHEN** tc를 걸 수 있는 노드가 상태를 쓴다
- **THEN** `qos`는 거짓이고, `n2`가 `sdn-services`를 알리면 참이 된다

### Requirement: 단순 NIC의 속도 제한은 넘는 패킷을 버리는 tc로 건다

노드는 속도 제한이 있는 단순 NIC의 tap에 `clsact`와 우선순위 49152의 police 필터를 두어 VM이 보내는 쪽은 `out_mbps`, 받는 쪽은
`in_mbps`를 넘는 패킷을 버리고, 바꿀 때는 달라진 쪽만 다시 걸며 다른 우선순위의 필터는 건드리지 않아야 한다(SHALL).

#### Scenario: 새 tap

- **WHEN** `{"out_mbps": 100, "in_mbps": 50}`인 브리지 NIC의 tap을 만든다
- **THEN** tap의 `ingress`에 100 Mbit/s, `egress`에 50 Mbit/s의 police가 걸린다

#### Scenario: 버스트를 주지 않았다

- **WHEN** `out_mbps`가 100이고 `burst_kbit`가 없다
- **THEN** 버스트는 속도의 80%인 80000 kbit다

#### Scenario: 한쪽만 바꾼다

- **GIVEN** 위의 tap이다
- **WHEN** `in_mbps`만 20으로 바꾼다
- **THEN** `egress` 필터만 지우고 다시 넣는다

#### Scenario: 모두 뺀다

- **WHEN** `qos`를 뺀다
- **THEN** 남의 필터가 없으면 `clsact`째 지우고, 있으면 우리 필터만 지운다

#### Scenario: 새 tap에 걸지 못한다

- **WHEN** VM을 켜거나 마이그레이션을 받거나 NIC를 붙이며 만든 tap에 tc를 거는 명령이 실패한다
- **THEN** 그 tap을 지우고 켜기·받기·붙이기는 실패한다

### Requirement: SDN NIC의 QoS는 OVN의 QoS 행으로 건다

리더의 OVN 동기화는 SDN NIC의 `qos`를 그 네트워크 스위치의 우선순위 2000 `QoS` 행으로 쓰고, 바뀐 행만 넣고 빼며 관리자가 넣은 행은
남겨야 한다(SHALL).

#### Scenario: 보내기·받기·DSCP

- **WHEN** SDN NIC의 `qos`가 `{"out_mbps": 100, "in_mbps": 200, "dscp": 46}`이다
- **THEN** `from-lport` 행은 `rate` 100000, `burst` 80000, `dscp` 46이고 `to-lport` 행은 `rate` 200000, `burst` 160000이다

#### Scenario: DSCP만

- **WHEN** `qos`가 `{"dscp": 10}`이다
- **THEN** `from-lport` 행 하나만 있고 IP 패킷에만 맞으며 속도는 없다

#### Scenario: QoS를 뺀다

- **GIVEN** 같은 스위치에 관리자가 넣은 `QoS` 행이 있다
- **WHEN** NIC의 `qos`를 뺀다
- **THEN** Orbivisor가 넣은 행만 사라진다

### Requirement: 허용 주소는 겹치지 않는 대역 16개까지다

API는 NIC의 `allowed_addresses`가 16개를 넘거나, 두 대역이 겹치거나, IPv4 대응 IPv6 대역이면 400 `invalid_nic`으로, 호스트 비트가 켜진
대역이면 400으로 거절해야 한다(SHALL).

#### Scenario: 겹치는 대역

- **WHEN** `["10.0.0.0/8", "10.1.0.0/16"]`을 준다
- **THEN** 400 `invalid_nic`이고 메시지에 `overlap`이 있다

#### Scenario: 개수

- **WHEN** 겹치지 않는 `/16` 대역 17개를 준다
- **THEN** 400 `invalid_nic`이고, 16개면 201이다

#### Scenario: IPv4 대응 IPv6

- **WHEN** `::ffff:10.0.0.0/104`를 준다
- **THEN** 400 `invalid_nic`이고 메시지는 IPv4 꼴로 쓰라고 한다

#### Scenario: 호스트 비트

- **WHEN** `10.0.0.5/8`을 준다
- **THEN** 400이고 메시지에 `bits set after`가 있다

### Requirement: 허용 주소는 주소가 있는 NIC에만 둔다

API는 주소 할당을 마친 뒤에도 `ips`가 빈 NIC에 `allowed_addresses`가 있으면 400 `invalid_nic`으로 거절하되, 템플릿은 주소 없이 허용 주소를
지니게 해야 한다(SHALL).

#### Scenario: 주소가 없는 네트워크

- **WHEN** `user` 네트워크 NIC에 `["0.0.0.0/0"]`을 준다
- **THEN** 400 `invalid_nic`이고 메시지에 `allowed addresses need NIC addresses`가 있다

#### Scenario: 템플릿으로 바꾸고 배포한다

- **GIVEN** 허용 주소가 `0.0.0.0/0`인 SDN NIC의 VM `fw`가 있다
- **WHEN** `fw`를 템플릿으로 바꾼 뒤 `network.config`가 있는 사용자가 복제한다
- **THEN** 템플릿의 NIC에는 `ips`가 없고 허용 주소는 남으며, 새 VM의 NIC는 주소 하나와 같은 허용 주소를 가진다

### Requirement: 허용 주소는 모든 노드가 알 때만 받는다

API는 `nic-allowed-addresses`를 알리지 않은 노드가 하나라도 있으면 허용 주소가 있는 VM 스펙을 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** `nic-allowed-addresses`를 알리지 않은 노드가 있다
- **WHEN** 허용 주소 `0.0.0.0/0`으로 VM을 만든다
- **THEN** 409 `cluster_upgrading`이고, 허용 주소가 없는 VM은 201이다

### Requirement: 허용 주소를 넣거나 넓히려면 네트워크 설정 권한이 있어야 한다

API는 VM을 만들거나 고치거나 복제하거나 스냅샷으로 되돌릴 때 지금의 같은 NIC(같은 MAC·같은 네트워크)의 목록에 없는 대역이 하나라도 있는
NIC마다 그 네트워크의 `network.config`를 요구하고, 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: VM 권한만 있는 사용자

- **GIVEN** `alice`는 `vm.create`·`vm.config`·`network.assign`이 있고 `network.config`는 없다
- **WHEN** 네트워크 `t`의 NIC에 허용 주소 `10.0.0.0/8`을 두어 VM을 만들거나, 있던 NIC에 넣거나, 그런 NIC를 더한다
- **THEN** 모두 403이고 메시지에 `allowed addresses on network "t" need network.config`가 있다

#### Scenario: 그대로 두거나 뺀다

- **GIVEN** 관리자가 `fw`의 허용 주소를 `10.0.0.0/8`, `192.168.0.0/16`으로 두었다
- **WHEN** `alice`가 메모리만 바꾸거나 `10.0.0.0/8`을 뺀다
- **THEN** 200이다
- **AND** 뺀 대역을 다시 넣으면 403이다

#### Scenario: 다른 대역으로 갈아 끼운다

- **GIVEN** 허용 주소가 `10.0.0.0/8`이다
- **WHEN** `alice`가 그 안의 `10.1.0.0/16`으로 바꾼다
- **THEN** 저장된 목록에 없던 대역이므로 403이다

#### Scenario: 복제

- **GIVEN** `fw`의 NIC에 허용 주소가 있다
- **WHEN** `alice`가 `fw`를 복제한다
- **THEN** 새 VM에는 견줄 NIC가 없으므로 403이고, `network.config`도 있는 사용자의 복제는 202다

#### Scenario: 스냅샷으로 되돌리기

- **GIVEN** 스냅샷을 찍을 때 허용 주소가 `10.0.0.0/8`이었고 그 뒤에 뺐다
- **WHEN** 스냅샷을 되돌릴 수 있지만 `network.config`가 없는 사용자가 그 스냅샷으로 되돌린다
- **THEN** 지금 VM에 없는 대역이 되살아나므로 403이고 되돌리기 Task를 만들지 않는다

### Requirement: 허용 주소는 켜진 채로도 바꾼다

API는 실행 중인 VM의 허용 주소 변경을 핫플러그 Task 없이 받아 저장해야 한다(SHALL).

#### Scenario: 실행 중 변경

- **GIVEN** 주소가 있는 NIC의 VM이 돌고 있다
- **WHEN** `network.config`가 있는 사용자가 그 NIC의 `allowed_addresses`만 바꾼다
- **THEN** 200이고 응답 헤더 `orbivisor-task`가 없다

### Requirement: 주소가 있는 단순 NIC는 제 MAC과 주소로만 보낸다

노드는 SDN이 아닌 네트워크에서 주소(`ips`)가 있는 NIC가 보내는 프레임 가운데 보낸 MAC이 NIC의 MAC이 아니거나, 보낸 IPv4·ARP 주소가 NIC
주소(켜진 채 주소를 바꾸는 동안에는 옛 주소도 — `live-nic-ip`)·`0.0.0.0`·허용 주소 밖이거나, 보낸 IPv6 주소가 NIC 주소(옛 주소도
같다)·`fe80::/10`·`::`·허용 주소 밖인 것을 버려야 한다(SHALL).

#### Scenario: 허용 주소가 없다

- **GIVEN** NIC 주소가 `192.168.10.20` 하나다
- **WHEN** 노드가 그 NIC의 방화벽 규칙을 만든다
- **THEN** 노드의 nftables 규칙은 IPv4와 ARP에서 `192.168.10.20`과 `0.0.0.0`만, IPv6에서 `fe80::/10`과 `::`만 받는다

#### Scenario: 허용 주소가 있다

- **GIVEN** NIC 주소가 `10.0.0.5`와 `2001:db8::5`이고 허용 주소가 `192.168.0.0/16`, `10.10.0.0/16`, `fd00::/8`이다
- **WHEN** 노드가 그 NIC의 방화벽 규칙을 만든다
- **THEN** IPv4·ARP는 `10.0.0.5`, `10.10.0.0/16`, `192.168.0.0/16`, `0.0.0.0`을, IPv6는 `2001:db8::5`, `fd00::/8`, `fe80::/10`, `::`를 받는다
- **AND** 보낸 MAC 검사는 그대로다

#### Scenario: 보안 그룹이 없다

- **GIVEN** 그 NIC에 보안 그룹이 없다
- **WHEN** 노드가 그 NIC의 방화벽 규칙을 만든다
- **THEN** 보내는 쪽 검사만 하고 들어오는 패킷은 거르지 않는다

#### Scenario: 보안 그룹이 나가기를 모두 허용한다

- **GIVEN** 그 NIC에 모든 나가기를 허용하는 보안 그룹이 걸려 있다
- **WHEN** 게스트가 NIC 주소도 허용 주소도 아닌 주소로 보낸다
- **THEN** 그룹의 허용과 상관없이 버린다

#### Scenario: 스펙에서 뺐지만 아직 붙어 있다

- **GIVEN** 주소가 있는 NIC를 스펙에서 뺐지만 게스트가 아직 내려 주지 않아 `status.hardware`에 남아 있다
- **WHEN** 노드가 방화벽 규칙을 만든다
- **THEN** 그 NIC는 기록된 MAC과 주소로 계속 검사한다

### Requirement: 주소가 있는 단순 NIC의 VM은 방화벽 노드에서만 돈다

API와 스케줄러는 SDN이 아닌 네트워크의 주소가 있는 NIC를 가진 VM을 `NodeStatus.firewall`이 참인 노드에만 놓고, 그렇지 않은 노드를 지정한
요청은 409 `firewall_unsupported`로 거절해야 한다(SHALL).

#### Scenario: nftables가 없는 노드를 지정했다

- **GIVEN** 서브넷이 있는 VXLAN 네트워크의 NIC가 주소를 받았고 보안 그룹은 없다
- **WHEN** 방화벽이 없는 노드로 지정해 VM을 만든다
- **THEN** 409 `firewall_unsupported`다

#### Scenario: SDN NIC

- **WHEN** 주소가 있는 NIC가 SDN 네트워크에만 있다
- **THEN** 노드의 방화벽을 보지 않는다

### Requirement: 주소가 있는 단순 NIC의 규칙은 VM이 돌기 전에 넣는다

노드는 보안 그룹이 없어도 주소가 있는 단순 NIC를 가진 VM을 켜거나, 마이그레이션으로 받거나, 다시 붙거나 멈춘 채 남은 것(보내다 멈춘
마이그레이션 원본은 빼고)을 이어서 실행하기 전에 포트 보안 규칙을 넣고, 넣지 못하면 그 일을 하지 않아야 한다(SHALL).

#### Scenario: 켤 때 넣지 못한다

- **GIVEN** 보안 그룹이 없고 주소가 있는 VXLAN 네트워크 NIC의 VM이다
- **WHEN** 켜기 직전에 규칙을 넣지 못한다
- **THEN** QEMU를 띄우지 않고 `status.last_error`는 `failed to start: firewall: `로 시작한다
- **AND** nftables가 없는 노드면 다시 시도하지 않고 포기한다

#### Scenario: 받는 노드가 넣지 못한다

- **WHEN** 같은 VM을 받는 노드가 규칙을 넣지 못한다
- **THEN** 받는 QEMU를 띄우지 않고 받기가 `firewall: `로 시작하는 까닭으로 실패한다

#### Scenario: 멈춘 채 남은 VM

- **GIVEN** 규칙을 넣을 수 없다
- **WHEN** 노드가 멈춘 채 남은 같은 VM을 이어서 실행하려 한다
- **THEN** VM은 멈춘 채이고 `status.last_error`는 `VM is unresponsive: firewall: `로 시작한다

### Requirement: SDN NIC는 OVN 포트 보안으로 제 MAC과 주소로만 보낸다

리더의 OVN 동기화는 SDN NIC의 논리 포트 `port_security`에 NIC의 MAC과 주소(켜진 채 주소를 바꾸는 동안에는 옛 주소도 — `live-nic-ip`)를 쓰고
허용 주소를 그 끝에 더하되, DHCP·ARP 응답이 쓰는 `addresses`에는 허용 주소를 넣지 않아야 한다(SHALL).

#### Scenario: 허용 주소가 있다

- **GIVEN** NIC의 MAC이 `52:54:00:00:00:01`, 주소가 `10.0.0.5`, 허용 주소가 `0.0.0.0/0`과 `2001:db8::/32`다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** `port_security`는 `52:54:00:00:00:01 10.0.0.5 0.0.0.0/0 2001:db8::/32`이고 `addresses`는 `52:54:00:00:00:01 10.0.0.5`다

#### Scenario: 허용 주소를 뺀다

- **WHEN** 허용 주소를 비운다
- **THEN** `port_security`는 `52:54:00:00:00:01 10.0.0.5`로 돌아간다

#### Scenario: 서브넷이 있는데 주소가 없다

- **GIVEN** 네트워크에 서브넷이 있는데 NIC가 주소를 받지 못했다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** 그 논리 포트는 꺼진 채(`enabled` 거짓)다

#### Scenario: 서브넷이 없는 네트워크

- **GIVEN** SDN 네트워크에 서브넷이 없어 NIC에 주소가 없다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** 논리 포트는 켜져 있고 `port_security`는 NIC의 MAC뿐이다

### Requirement: SDN NIC의 VM은 OVN이 포트를 깐 뒤에 받는다

노드는 마이그레이션을 받을 때만 SDN NIC마다 OVN의 포트 설치 알림(`ovn-installed`)을 최대 30초 기다려 확인한 뒤 QEMU를 띄워야 하며, 리더는 이중화한 VM의 포트를 배정할 때 실행을 맡은 노드를 지정하고 대기 중인 보조를 제외해야 한다(SHALL).

#### Scenario: 받는 노드에 포트가 깔리지 않는다

- **WHEN** 받는 노드에서 30초 안에 알림이 오지 않는다
- **THEN** 받는 QEMU를 띄우지 않고 만든 tap을 지우며, 받기는 `OVN did not activate the SDN port`가 든 오류로 실패한다

#### Scenario: 켤 때

- **WHEN** SDN NIC의 VM을 켜는데 10초가 지나도 알림이 없다
- **THEN** QEMU는 기다리지 않고 띄우며, 노드 로그에 경고만 남긴다

#### Scenario: 옮기는 동안의 논리 포트

- **GIVEN** 이중화 기록이 없는 SDN NIC의 VM을 노드 `n1`에서 `n3`으로 라이브 마이그레이션하고 있다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** 논리 포트의 `requested-chassis`는 `n1`과 `n3`의 id를 이 차례로 쉼표로 이은 값이고 `activation-strategy`는 `rarp`다
- **AND** 옮기지 않는 켜진 VM이면 `requested-chassis`는 그 노드 하나이고 `activation-strategy`는 없다

#### Scenario: 꺼진 VM과 켜는 중인 VM의 논리 포트

- **GIVEN** 이중화 기록이 없는 SDN NIC의 VM이 꺼져 있고 `spec.power`도 `running`이 아니다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** 논리 포트에 `requested-chassis`가 없다
- **AND** 켜라고 했지만 노드가 아직 상태를 쓰지 않았으면 `requested-chassis`는 배정된 노드(`spec.node`) 하나다

#### Scenario: 이중화한 VM의 주 노드가 바뀐다

- **GIVEN** 실행 중인 VM의 `status.ft.state.kind`는 `protected`이고 주는 `n1`, 보조는 `n2`다
- **WHEN** 리더가 OVN의 `requested-chassis`를 정한다
- **THEN** `n1`의 id만 넣고 대기하는 `n2`를 덧붙이지 않는다
- **AND** `n2`가 인계받아 `status.ft.primary`가 `n2`이고 `overlay`가 남아 있으면 `spec.node`와 `status.node`가 아직 `n1`이어도 `n2`만 넣는다
- **AND** 기록이 남아 있어도 `protected`가 아니고 덧씌움도 없으면 `spec.node`를 따르며, 전원이 꺼지고 `spec.power`도 `stopped`이면 아무 노드도 넣지 않는다

### Requirement: QoS와 허용 주소의 변경을 감사 로그에 남긴다

API는 VM을 만들거나 고칠 때 바뀐 QoS를 `nic-qos <번호> …`로, 바뀐 허용 주소를 `nic[<번호>].allowed=…`로 감사 설명에 적어야 한다(SHALL).

#### Scenario: QoS

- **WHEN** NIC 0에 `{"out_mbps": 100, "in_mbps": 200}`을 두어 VM을 만든다
- **THEN** 감사 설명에 `nic-qos 0 out=100 in=200`이 있다
- **AND** 나중에 `qos`를 빼면 `nic-qos 0 clear`다

#### Scenario: 허용 주소

- **WHEN** NIC 0에 `0.0.0.0/0`을 두어 VM을 만든다
- **THEN** 감사 설명에 `nic[0].allowed=0.0.0.0/0`이 있다
- **AND** 대역이 여럿이면 `+`로 잇고, 모두 빼면 `none`이다

### Requirement: CLI는 NIC를 끝에 붙이고 번호나 MAC으로 뗀다

CLI의 `vm nic add`는 새 NIC를 목록 끝에 붙이고, `vm nic remove`는 0부터 센 번호나 대소문자를 가리지 않는 MAC으로 찾은 NIC를 빼야
한다(SHALL).

#### Scenario: 붙이기

- **WHEN** `vm nic add web lan,sg=web+db --model e1000e --mac 52:54:00:aa:bb:03`을 부른다
- **THEN** 스펙의 마지막 NIC는 네트워크 `lan`, 모델 `e1000e`, 그 MAC, 보안 그룹 `web`·`db`다
- **AND** 네트워크 뒤에 `qos-out=100`을 더 적으면 그 NIC의 `qos.out_mbps`는 100이다

#### Scenario: 큐와 허용 주소를 함께

- **WHEN** `--queues 4`나 여러 번의 `--allowed-address`를 준다
- **THEN** 새 NIC의 `queues`는 4이고 `allowed_addresses`는 준 차례대로다
- **AND** `--queues 17`이나 `--allowed-address 10.0.0.5/8`은 서버에 보내기 전에 거절한다

#### Scenario: 떼기

- **GIVEN** NIC가 둘인 VM `web`이다
- **WHEN** `vm nic remove web 52:54:00:AA:BB:01`을 부른다
- **THEN** 그 MAC의 NIC가 빠진다
- **AND** `vm nic remove web 2`는 `VM web has no NIC 2 (2 NICs, numbered from 0)`로 실패한다

### Requirement: CLI는 있는 NIC의 큐와 허용 주소를 준 것만 바꾼다

CLI의 `vm nic set`은 `--queues`, `--allowed-address`, `--no-allowed-addresses` 가운데 하나 이상을 받아 준 칸만 바꿔야 한다(SHALL).

#### Scenario: 허용 주소를 바꾼다

- **GIVEN** `fw`의 NIC 1 허용 주소가 `10.9.0.0/16`이다
- **WHEN** `vm nic set fw 1 --allowed-address 0.0.0.0/0`을 부른다
- **THEN** 허용 주소는 `0.0.0.0/0` 하나가 된다(더하지 않고 바꾼다)
- **AND** `--no-allowed-addresses`면 칸이 없어진다

#### Scenario: 큐를 하나로

- **WHEN** `--queues 1`을 준다
- **THEN** 보내는 스펙에서 `queues` 칸을 뺀다

#### Scenario: 맞지 않는 옵션

- **WHEN** 옵션을 하나도 주지 않거나 `--allowed-address`와 `--no-allowed-addresses`를 함께 준다
- **THEN** 서버를 부르기 전에 사용법 오류로 끝난다

### Requirement: CLI는 QoS에서 준 값만 바꾼다

CLI의 `vm nic-qos`는 `out`·`in`·`burst`·`dscp` 가운데 준 값만 지금 QoS에 덮어쓰고, `--clear`는 그 NIC의 QoS를 모두 빼야 한다(SHALL).

#### Scenario: 일부만 바꾼다

- **GIVEN** NIC 1의 QoS가 `in_mbps` 10, `dscp` 8이다
- **WHEN** `vm nic-qos web 1 out=50 burst=400`을 부른다
- **THEN** QoS는 `out_mbps` 50, `in_mbps` 10, `burst_kbit` 400, `dscp` 8이다

#### Scenario: 받지 않는 입력

- **WHEN** `up=1`을 주거나 `out=1`과 `--clear`를 함께 준다
- **THEN** 서버를 부르기 전에 거절한다
- **AND** 값도 `--clear`도 없으면 `give out=MBPS, in=MBPS, burst=KBIT or dscp=N, or --clear`로 실패한다

### Requirement: `vm get`은 NIC마다 큐와 QoS와 허용 주소를 보인다

CLI의 `vm get`은 `-o json`이 아니면 큐가 둘 이상이거나 QoS나 허용 주소가 있는 NIC마다 그 값을 표준 오류에 한 줄씩 적어야 한다(SHALL).

#### Scenario: 값이 있는 NIC

- **GIVEN** 네트워크 `lan`의 NIC 0은 큐 4개에 QoS가 `out_mbps` 100·`in_mbps` 200이고, NIC 1은 허용 주소가 `10.9.0.0/16`이다
- **WHEN** `orbivisorctl vm get fw`를 부른다
- **THEN** 표준 오류에 `nic 0 (lan): qos out=100 in=200`, `nic 0 (lan): queues 4`, `nic 1 (lan): allowed 10.9.0.0/16`이 있다

#### Scenario: 값이 없는 NIC

- **WHEN** 큐가 하나이고 QoS도 허용 주소도 없는 NIC만 있다
- **THEN** 이 줄들이 없다

### Requirement: 웹은 서버가 거절할 NIC 값을 미리 막는다

웹의 VM 편집 화면은 큐 수나 QoS가 서버의 범위 밖이거나 허용 주소가 16개를 넘거나 대역 꼴이 아니거나 같은 글을 되풀이하면 저장하지 않고 그 칸에
오류를 보이며, 허용 주소 칸은 그 네트워크의 `network.config`가 없으면 잠가야 한다(SHALL).

#### Scenario: 큐 수

- **GIVEN** 4 vCPU VM이다
- **WHEN** 두 NIC의 큐를 17과 5로 적는다
- **THEN** 첫 칸은 범위 오류, 둘째 칸은 vCPU 수 오류다
- **AND** `e1000e`나 `user` 네트워크 NIC에는 큐 칸이 없고 값을 보내지도 않는다

#### Scenario: 겹치는 허용 주소

- **WHEN** 허용 주소를 `10.0.0.0/8, 10.1.0.0/16`처럼 겹치게 적거나 `10.0.0.5/8`처럼 호스트 비트를 켜 적는다
- **THEN** 칸에 오류를 보이지 않고, 저장하면 서버의 400이 막는다

#### Scenario: 허용 주소 권한이 없다

- **WHEN** `network.config`가 없는 사용자가 허용 주소가 있는 NIC를 연다
- **THEN** 값은 보이지만 칸이 잠겨 있다

#### Scenario: 허용 주소를 적었다

- **WHEN** 네트워크 관리자가 `0.0.0.0/0`을 적는다
- **THEN** 이 NIC가 다른 주소로 보낼 수 있다는 경고가 보인다

#### Scenario: 속도 제한을 걸 수 없는 노드

- **GIVEN** 고른 노드가 `qos`를 알리지 않는다
- **WHEN** 단순 NIC에 속도 제한을 적는다
- **THEN** 그 노드에서 걸 수 없다는 글이 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| NIC는 16개까지이고 MAC은 겹치지 않는 유니캐스트다 | `crates/orbivisor-types/src/vm.rs::MAX_NICS` `crates/orbivisor-types/src/vm.rs::validate` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-types/src/vm.rs::validate_rejects_bad_values` | 시험 |
| 새로 붙이는 네트워크마다 붙이는 권한이 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/authz/mod.rs::require_networks` | — | 코드 |
| 큐 수는 범위와 모델과 vCPU 수 안이어야 한다 | `crates/orbivisor-types/src/vm.rs::nic_queues` `crates/orbivisor-api/src/vms.rs::check_nic_queues` `crates/orbivisor-api/src/cpu.rs::validation_error` | `crates/orbivisor-api/tests/nic_queues.rs::nic_queues_are_checked_and_gated` | 시험 |
| 둘 이상의 큐는 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/vms.rs::check_nic_queues` `crates/orbivisor-types/src/node.rs::NIC_MULTIQUEUE` | `crates/orbivisor-api/tests/nic_queues.rs::nic_queues_are_checked_and_gated` | 시험 |
| 큐 수는 꺼진 VM에서만 바꾼다 | `crates/orbivisor-api/src/vms.rs::nic_queues_changed` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-driver/src/qemu.rs::add_nic` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | `crates/orbivisor-api/tests/nic_queues.rs::nic_queues_are_checked_and_gated` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | 시험 |
| 멀티큐 NIC는 큐 수만큼의 tap과 virtio 장치로 단다 | `crates/orbivisor-driver/src/net.rs::tuntap_add` `crates/orbivisor-qemu/src/cmdline.rs::netdev_args` `crates/orbivisor-driver/src/net.rs::open_tap_device` | `crates/orbivisor-driver/src/net.rs::multi_queue_taps` `crates/orbivisor-qemu/src/cmdline.rs::multi_queue_and_vhost_netdevs` | 시험 |
| 노드는 vhost-net을 쓸 수 있는지 알린다 | `crates/orbivisord/src/host.rs::detect_vhost_net` `crates/orbivisor-types/src/node.rs::vhost_net` `web/src/nodes/NodesPage.tsx::NodesPage` | — | 코드 (실기 미확인) |
| QoS 값은 정해진 범위 안이어야 한다 | `crates/orbivisor-types/src/qos.rs::validate` `crates/orbivisor-api/src/cpu.rs::validation_error` | `crates/orbivisor-types/src/qos.rs::storage_format_round_trips_and_validates` `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` | 시험 |
| QoS는 tap이 있는 NIC에, DSCP는 SDN NIC에만 건다 | `crates/orbivisor-api/src/vms.rs::check_nic_qos` | `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` | 시험 |
| 단순 NIC의 속도 제한은 tc를 걸 수 있는 노드에서만 돈다 | `crates/orbivisor-types/src/vm.rs::has_simple_qos` `crates/orbivisor-api/src/vms.rs::check_qos_node` `crates/orbivisor-api/src/scheduler.rs::base_fits` | `crates/orbivisor-api/src/scheduler.rs::vms_with_plain_nic_rate_limits_go_only_to_nodes_with_tc` `crates/orbivisor-types/src/vm.rs::has_simple_qos_only_for_rates_on_simple_tap_nics` | 시험 |
| 노드는 tc 능력을 시험해 보고 알린다 | `crates/orbivisor-driver/src/net.rs::probe_qos` `crates/orbivisord/src/host.rs::detect_qos` | `crates/orbivisor-driver/tests/host_net.rs::tap_rate_limits_use_tc_police` `crates/orbivisord/src/checks.rs::the_qos_capability_waits_for_sdn_services` | 시험 |
| 단순 NIC의 속도 제한은 넘는 패킷을 버리는 tc로 건다 | `crates/orbivisor-types/src/qos.rs::tc_commands` `crates/orbivisor-types/src/qos.rs::burst_for` `crates/orbivisor-driver/src/net.rs::set_tap_qos` `crates/orbivisor-driver/src/net.rs::create_tap` `crates/orbivisor-reconciler/src/resolve.rs::runtime_nic` | `crates/orbivisor-types/src/qos.rs::tc_commands_add_change_and_remove_only_what_differs` `crates/orbivisor-driver/tests/host_net.rs::tap_rate_limits_use_tc_police` `crates/orbivisor-reconciler/tests/resolve.rs::only_plain_nic_rates_reach_the_runtime_tap` | 시험 |
| SDN NIC의 QoS는 OVN의 QoS 행으로 건다 | `crates/orbivisor-types/src/qos.rs::nic_rows` `crates/orbivisor-api/src/ovn_sync/qos.rs::rows` `crates/orbivisor-api/src/ovn_sync/qos.rs::plan` | `crates/orbivisor-api/src/ovn_sync/services_tests.rs::nic_qos_becomes_qos_rows_on_its_switch` `crates/orbivisor-api/src/ovn_sync/services_tests.rs::qos_rows_go_with_the_port_and_follow_changes` | 시험 |
| 허용 주소는 겹치지 않는 대역 16개까지다 | `crates/orbivisor-types/src/vm.rs::MAX_ALLOWED_ADDRESSES` `crates/orbivisor-types/src/vm.rs::validate` | `crates/orbivisor-api/tests/nic_allowed_addresses.rs::allowed_addresses_are_validated` | 시험 |
| 허용 주소는 주소가 있는 NIC에만 둔다 | `crates/orbivisor-types/src/vm.rs::check_allowed_addresses_have_ips` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/nic_allowed_addresses.rs::allowed_addresses_are_validated` `crates/orbivisor-api/tests/nic_allowed_addresses.rs::a_template_keeps_allowed_addresses` | 시험 |
| 허용 주소는 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-types/src/node.rs::NIC_ALLOWED_ADDRESSES` | `crates/orbivisor-api/tests/nic_allowed_addresses.rs::a_mixed_version_cluster_refuses_allowed_addresses` | 시험 |
| 허용 주소를 넣거나 넓히려면 네트워크 설정 권한이 있어야 한다 | `crates/orbivisor-api/src/vms.rs::widened_allowed_addresses` `crates/orbivisor-api/src/vms.rs::require_allowed_addresses` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` | `crates/orbivisor-api/tests/nic_allowed_addresses.rs::setting_allowed_addresses_needs_network_config` | 시험 |
| 허용 주소는 켜진 채로도 바꾼다 | `crates/orbivisor-types/src/hotplug.rs::same_nic` `crates/orbivisor-types/src/hotplug.rs::hardware_changed` `crates/orbivisor-api/src/vms.rs::check_running_devices` | — | 코드 |
| 주소가 있는 단순 NIC는 제 MAC과 주소로만 보낸다 | `crates/orbivisor-driver/src/firewall.rs::port_lines` `crates/orbivisor-driver/src/firewall.rs::only_chains` `crates/orbivisord/src/firewall.rs::port_security` `crates/orbivisord/src/firewall.rs::firewall_nics` | `crates/orbivisor-driver/src/firewall.rs::port_security_heads_the_out_chain_of_a_grouped_nic` `crates/orbivisor-driver/src/firewall.rs::port_security_without_ipv6_addresses_or_guard` `crates/orbivisor-driver/src/firewall.rs::allowed_prefixes_join_the_source_sets` `crates/orbivisor-driver/src/firewall.rs::port_only_nics_check_and_pass` `crates/orbivisord/src/firewall.rs::allowed_addresses_become_port_security_prefixes` `crates/orbivisord/src/firewall.rs::kernel_nics_with_addresses_get_port_security` | 시험 |
| 주소가 있는 단순 NIC의 VM은 방화벽 노드에서만 돈다 | `crates/orbivisor-types/src/vm.rs::has_simple_firewall` `crates/orbivisor-api/src/vms.rs::check_firewall` `crates/orbivisor-api/src/scheduler.rs::base_fits` | — | 코드 |
| 주소가 있는 단순 NIC의 규칙은 VM이 돌기 전에 넣는다 | `crates/orbivisor-reconciler/src/worker.rs::simple_firewall` `crates/orbivisor-reconciler/src/worker.rs::sync_firewall` `crates/orbivisor-api/src/incoming.rs::sync_firewall` `crates/orbivisor-types/src/vm.rs::has_simple_firewall` | — | 코드 |
| SDN NIC는 OVN 포트 보안으로 제 MAC과 주소로만 보낸다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::port_security` `crates/orbivisor-types/src/vm.rs::allowed_ips` | `crates/orbivisor-api/src/ovn_sync/tests.rs::allowed_addresses_extend_port_security_only` `crates/orbivisor-api/src/ovn_sync/tests.rs::addressless_nics_on_subnetted_networks_are_disabled` `crates/orbivisor-api/src/ovn_sync/tests.rs::desired_has_dhcp_rows_and_a_port_per_sdn_nic` | 시험 |
| SDN NIC의 VM은 OVN이 포트를 깐 뒤에 받는다 | `crates/orbivisor-driver/src/qemu.rs::wait_ovn_ports` `crates/orbivisor-driver/src/qemu.rs::OVN_INCOMING_WAIT` `crates/orbivisor-api/src/ovn_sync/nb.rs::chassis` `crates/orbivisor-api/src/ovn_sync/nb.rs::chassis_nodes` `crates/orbivisor-types/src/ft.rs::owner` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-driver/src/qemu.rs::incoming_waits_for_the_ovn_port_before_qemu` `crates/orbivisor-driver/src/qemu.rs::start_does_not_wait_for_ovn_and_plain_taps_never_look` `crates/orbivisor-api/src/ovn_sync/tests.rs::desired_has_dhcp_rows_and_a_port_per_sdn_nic` `crates/orbivisor-api/src/ovn_sync/tests.rs::the_port_follows_the_ft_primary` | 시험 |
| QoS와 허용 주소의 변경을 감사 로그에 남긴다 | `crates/orbivisor-api/src/vms.rs::qos_notes` `crates/orbivisor-api/src/vms.rs::allowed_address_notes` | `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` `crates/orbivisor-api/tests/nic_allowed_addresses.rs::setting_allowed_addresses_needs_network_config` | 시험 |
| CLI는 NIC를 끝에 붙이고 번호나 MAC으로 뗀다 | `crates/orbivisorctl/src/cli.rs::nic_add_spec` `crates/orbivisorctl/src/cli.rs::nic_remove_spec` `crates/orbivisorctl/src/cli.rs::nic_index` | `crates/orbivisorctl/src/cli.rs::nic_commands_append_and_remove_nics` `crates/orbivisorctl/src/cli.rs::nic_allowed_addresses_commands` | 시험 |
| CLI는 있는 NIC의 큐와 허용 주소를 준 것만 바꾼다 | `crates/orbivisorctl/src/cli.rs::nic_queues_spec` `crates/orbivisorctl/src/cli.rs::nic_allowed_update` | `crates/orbivisorctl/src/cli.rs::nic_allowed_addresses_commands` `crates/orbivisorctl/src/cli.rs::nic_commands_append_and_remove_nics` | 시험 |
| CLI는 QoS에서 준 값만 바꾼다 | `crates/orbivisorctl/src/cli.rs::nic_qos_update` `crates/orbivisorctl/src/cli.rs::parse_qos_setting` | `crates/orbivisorctl/src/cli.rs::nic_qos_parses_and_updates_one_nic` | 시험 |
| `vm get`은 NIC마다 큐와 QoS와 허용 주소를 보인다 | `crates/orbivisorctl/src/cli.rs::vm_get` `crates/orbivisorctl/src/cli.rs::nic_queue_lines` `crates/orbivisorctl/src/cli.rs::nic_qos_lines` `crates/orbivisorctl/src/cli.rs::nic_allowed_lines` | `crates/orbivisorctl/src/cli.rs::nic_commands_append_and_remove_nics` `crates/orbivisorctl/src/cli.rs::nic_qos_parses_and_updates_one_nic` `crates/orbivisorctl/src/cli.rs::nic_allowed_addresses_commands` | 시험 |
| 웹은 서버가 거절할 NIC 값을 미리 막는다 | `web/src/vms/form.ts::validate` `web/src/vms/form.ts::queuesError` `web/src/vms/form.ts::qosErrors` `web/src/vms/form.ts::tcMissing` `web/src/vms/form/NicsSection.tsx::NicsSection` | `web/src/vms/form.test.ts` `web/src/vms/form/NicsSection.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 54가 실행 중 NIC 붙이기·떼기와 `vm nic`를, 계획 65가 SDN NIC의 논리 포트와 받을 때의 기다리기를, 계획 67이 NIC QoS
    (`docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §8)를 만들었다.
  - 계획 107이 주소가 있는 단순 NIC의 포트 보안을(`docs/superpowers/specs/2026-12-15-network-zones-design.md` §6), 계획 139가 멀티큐·vhost-net(139-1)과
    허용 주소(139-2)를 더했다(`docs/superpowers/specs/2026-12-20-plan139-nfv-design.md`). 계획 54·65·67·107은 이 규칙에 닿는 절만 읽었다.
- **실기 확인**: `docs/superpowers/plans/2026-12-20-plan139-1-vhost-multiqueue.md`(시험)는 멀티큐 tap을 여는 Linux 전용 함수와 `mq=on` 게스트 부팅을 실험실
  몫으로, vhost-net 길을 KVM 장비가 들어온 뒤로 남겼다. 앞의 것은 그 뒤 실험실에서 큐 둘 NIC의 VM이 로그인 프롬프트까지 돈 기록이 있다(`packaging/deb/selinux/orbivisor.cil`의 주석, 커밋 `7f134001`).
  vhost-net 길의 기록은 없어 "노드는 vhost-net을…"에만 `(실기 미확인)`을 붙였다.
  높은 속도·실제 NIC에서의 QoS 정확도, 물리 스위치의 DSCP 처리, 재부팅 뒤 단순 NIC의 tc는 `docs/architecture.md`와 `docs/guide/network.md`(한계)가 보지 않았다고 적었다(대장 `U-116`).
  QoS 요구사항은 행과 명령을 쓰는 것만 말하므로 근거에 표시를 붙이지 않았다.
  허용 주소도 설계 139가 실험실 항목으로 들었지만 돌리지 못했다는 글은 없다. 주소가 있는 단순 NIC의 포트 보안은 계획 107의 실험실 기록이 있다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` QoS "실행 중 바꾸기" — SDN NIC는 OVN 동기화 한 차례이고 핫플러그 Task는 단순 NIC의 것이다 — 코드는 네트워크를 가리지 않고 `qos`가
    바뀌면 `vm-hotplug` Task를 만들고, SDN NIC면 그 단계가 아무것도 하지 않는다(`crates/orbivisor-types/src/hotplug.rs::hardware_changed`,
    `crates/orbivisor-driver/src/qemu.rs::set_nic_qos`).
  - 같은 문서 "vhost-net과 멀티큐" — 큐 칸은 virtio일 때만 보인다 — 웹은 `user` 네트워크 NIC에서도 숨긴다(`web/src/vms/form/NicsSection.tsx::NicsSection`).
  - `orbivisorctl vm nic add` 도움말의 값 꼴 — `NETWORK[,sg=GROUP+...][,ip=ADDRESS+...]`뿐이다 — `qos-out`·`qos-in`·`qos-burst`·`dscp`도 받는다
    (`crates/orbivisorctl/src/cli.rs::parse_nic`).
  - 넘기기의 권한은 `D-792`, 미리 확인의 자리(`nics.N.allowed_addresses`)는 `D-173`이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 이중화한 VM의 다중 큐와 새 NIC 거절 순서 및 HTTP 응답은 코드로 확인했다. `ft_conflicts`는 `queues=2`에 `nic_queues`가 나오는 것까지, `the_port_follows_the_ft_primary`는 포트에 넣을 노드 목록까지 단언한다.
  - NIC는 16개까지이고…: "한 요청 안에서 겹친 MAC"의 409. 시험은 스펙 검증 함수가 NIC 수·멀티캐스트·겹침을 거절하는 것만 보고 HTTP 상태는 보지 않는다.
  - 큐 수는 범위와…, QoS 값은…: 칸에 들지 않는 수의 `invalid_request`. QoS는 빈 `qos` 말고는 검증 함수의 오류만 단언하고 HTTP 코드는 보지 않는다.
  - 큐 수는 꺼진 VM에서만…: "큐가 여럿인 새 NIC". 드라이버 시험(`crates/orbivisor-driver/src/qemu.rs::multi_queue_nics_pass_a_tap_and_vhost_fd_per_queue`)이 큐마다 tap을 여는 것만 본다.
  - 멀티큐 NIC는…: 시험은 명령 글만 본다. 실제로 켠 QEMU와 tap은 보지 않는다.
  - 단순 NIC의 속도 제한은 tc를 걸 수 있는…: "못 하는 노드를 지정했다"의 409.
  - 단순 NIC의 속도 제한은 넘는 패킷을…: "새 tap에 걸지 못한다". 남의 필터가 있을 때는 `crates/orbivisord/tests/sdn.rs::plain_tc_section`이 실제 `tc`의 출력으로 본다(root로 도는 시험. 이 부분은 속도를 재지 않는다).
  - 허용 주소를 넣거나 넓히려면…: "다른 대역으로 갈아 끼운다", "스냅샷으로 되돌리기".
  - 주소가 있는 단순 NIC는…: "스펙에서 뺐지만 아직 붙어 있다". 시험은 그룹을 건 NIC로만 본다.
  - SDN NIC는 OVN 포트 보안으로…: 시험은 가짜 OVSDB에 쓴 행만 본다.
  - QoS와 허용 주소의 변경을…: `clear`, `none`, 여러 대역을 잇는 `+`.
  - CLI는 NIC를 끝에…: `qos-out`을 함께 준 붙이기. CLI는 QoS에서 준 값만…: 값도 `--clear`도 없을 때의 오류.
  - 웹은 서버가 거절할…: "겹치는 허용 주소".
- **근거가 `코드`인 요구사항에 닿는 시험**: 볼 수 없는 네트워크의 404는 `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403`이 VM 만들기로
  본다(`network.assign`이 없는 403을 VM의 NIC로 보는 시험은 찾지 못했다). 방화벽 노드 조건은 `crates/orbivisor-types/src/vm.rs::kernel_nics_with_addresses_need_the_firewall_and_maybe_kernel_dhcp`가 판정 함수만
  보고, 409와 노드 고르기와 규칙의 차례는 그룹을 건 NIC로만 시험한다(`security-group-enforcement`의 근거 표).
- **다루지 않는 것**:
  - 이중화 설정과 보호 상태 전환은 `vm-ft`에서 다룬다.
  - 켜진 VM에서 NIC를 붙이고 떼는 자리(루트 포트 8개), 409 `vm_running`·`hotplug_unavailable`, QoS 단계의 실패와 되돌리기, CLI가 Task를 기다리는 것 — `vm-hotplug`
  - MAC 자동 할당과 다른 VM의 MAC과 겹침, `vm get`의 나머지 출력 — `vm-config`. 주소 할당·고정 주소·내장 DHCP와 그 가드 — `ipam-dhcp`
  - 켜진 VM의 주소 바꾸기와 전환 동안 받는 옛 주소 — `live-nic-ip`. 단순 네트워크와 SDN 사이 옮기기(409 `nic_network_live`)와 그 권한 — `network-migration`
  - 보안 그룹과 그 규칙, 거는 권한 — `security-groups`. 규칙의 집행(노드의 nftables 테이블을 넣는 차례와 주기, 넣기 실패의 다시 시도와 실패 코드, 그룹이 있는 NIC의 방화벽 노드
    조건, 주소 없이 그룹만 있는 단순 NIC의 MAC 검사, OVN `Port_Group`) — `security-group-enforcement`. 포트 보안도 같은 테이블에 든다.
  - 네트워크의 종류와 권한 이름 `network.assign`·`network.config` — `networks`. VXLAN 네트워크의 장치 — `vxlan-devices`
  - tap과 vhost-net 장치를 노드가 열어 QEMU에 넘기기 — `qemu-isolation`. SDN NIC가 있는 VM을 준비된 chassis에만 놓는 것과 NB 동기화의 차례·실패 — `sdn-chassis`. 게이트웨이 노드와 physnet —
    `sdn-gateway-nodes`
  - 복제·되돌리기의 나머지 규칙 — `templates-clones`, `vm-snapshots`. 허용 주소 권한을 함께 보는 다른 길 — `backup-restore`(라이브 복원 포함), `fleet-incoming`, `network-migration`,
    `recovery-checks`(넘기기). `declarative-apply`와 `config-history`의 되돌리기, `vm-batch`는 VM 만들기·고치기를 거치므로 여기의 규칙이 그대로 걸린다. 다만 `vm-batch`의 대마다의
    감사에는 QoS·허용 주소 설명이 남지 않는다.
  - 주소도 보안 그룹도 없는 단순 NIC는 이 스펙의 포트 보안 대상이 아니다(안내서의 포트 보안 절과 같다).
  - 옮길 때 대상 노드의 방화벽·속도 제한 조건 — `live-migration`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 주소는 있고 보안 그룹은 없는 단순 NIC를 켜진 VM에 붙이거나 단순 네트워크로 다시 이을 때 포트 보안 규칙이 들어갔는지 기다리지 않는다. 지금 동작 — 핫플러그 Task의
    붙이기와 다시 잇기(`RelinkNic`, 옮기기를 되돌릴 때)는 보안 그룹이 있는 NIC만 규칙을 먼저 넣고, 넣지 못하면 하지 않는다. 주소만 있는 NIC의 규칙은 노드가 스펙의 변경을 보고 0.5초를
    모은 뒤나 60초 차례에 넣고, 실패해도 경고만 남고 NIC는 붙은 채다. 의심하는 까닭 — 켜기·받기·이어서 실행하기는 주소만 있는 NIC도 규칙이 먼저이고 안내서는 포트 보안을 OVN과 같은 보장이라
    한다. 계획 107이 조건을 넓힐 때 이 두 자리가 빠진 것으로 보이고, 일부러 뺐다는 글은 찾지 못했다. 다만 안내서는 켜진 VM의 네트워크에 서브넷을 더하면 포트 보안이 몇 초 안에 켜진다고 해
    뒤따르는 것을 받아들인 곳도 있다. 앵커 — `crates/orbivisor-api/src/tasks/hotplug.rs::AddNic`, `crates/orbivisor-api/src/tasks/hotplug.rs::RelinkNic`,
    `crates/orbivisor-types/src/vm.rs::has_simple_firewall`.
  - 결함 의심: 켜져 있어야 하는데 QEMU가 없는 VM은 보안 그룹을 건 NIC가 하나라도 있으면 QoS를 바꾸지 못한다. 지금 동작 — `power`는 `running`이지만 켜지지 못해 하드웨어 기록이 없는 VM의 QoS
    변경이 409 `vm_running`(`only security groups can change`)이고, 그룹이 없으면 받는다. 의심하는 까닭 — 그 검사는 도는 tap과 규칙이 어긋나지 않게 하려는 것인데 QoS는 tap을 바꾸지 않고,
    안내서도 QoS 바꾸기는 장치 변경이 아니라고 한다. 같은 까닭의 주소와 허용 주소는 검사에서 뺐다. 안내서의 다른 절은 그룹을 건 VM은 실행 중에 그룹만 바꾼다고도 한다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::check_running_devices`.
  - 의문: 복구 시험을 만들 때 허용 주소의 권한을 보지 않는다. 지금 동작 — 시험의 네트워크 맵이 있는 네트워크를 가리키면 `network.assign`만 보고, 복원은 주체 없이 돌아 백업의 허용 주소가
    `network.config` 없이 그 네트워크에서 되살아난다. 계획 139-2는 복구 시험 Task의 복원은 시작한 관리자를 대신하므로 보지 않는다고 적어 의도로 보이지만, `network.config`가 없는 `operator`도 시험을
    만들 수 있고 넘기기는 `network.config`를 본다. 앵커 — `crates/orbivisor-api/src/recovery_checks/mod.rs::create_check`,
    `crates/orbivisor-api/src/backups.rs::start_restore`.
  - 의문: QoS의 감사 설명은 NIC를 순번으로 견준다. QoS가 있는 앞 NIC를 빼면 남은 NIC의 QoS를 바꾼 것처럼 적히고, 맨 뒤 NIC를 빼면 없어진 QoS가 적히지 않는다. 허용 주소는 MAC으로 견준다.
    앵커 — `crates/orbivisor-api/src/vms.rs::qos_notes`, `crates/orbivisor-api/src/vms.rs::allowed_address_notes`.
  - 의문(낮음): 409 `firewall_unsupported`의 메시지는 주소만 있는 NIC에도 `has no firewall (nftables) for security groups`라고 해 까닭을 보안 그룹으로 알린다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::check_firewall`.
  - 이미 대장에 있는 것: 볼 수 없는 네트워크는 404, 없는 네트워크는 400이라 이름이 있는지 드러난다 `Q-779`, 되돌리기가 다시 붙는 네트워크의 `network.assign`을 보지 않는다 `Q-264`,
    실패한 핫플러그 Task가 허용 주소를 되돌린다 `Q-229`, 하지 않은 QoS 단계가 보류로 남지 않는다 `Q-228`, 시험 VM의 NIC 바꾸기 `Q-1050`, 화면이 허용 주소 문제를 NIC에 붙이지 못한다
    `Q-218`, 내보내기가 `queues`를 말없이 뺀다 `Q-1149`.
