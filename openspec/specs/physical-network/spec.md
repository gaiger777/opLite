# physical-network

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 52, 75, 82 · 안내서 `docs/guide/network.md#물리-네트워크-포트본딩lldp`

## Purpose

물리 네트워크는 노드가 읽은 포트·본딩·VLAN·브리지와 스위치 쪽 이웃을 "포트 → 본딩 → VLAN → 브리지 → 네트워크 → VM" 사슬로 엮어 보이고,
포트나 본딩에 장애가 나면 그 이름과 영향받는 네트워크·VM을 경보로 알린다. 랜 장애의 자리를 찾는 운영자가 API·CLI·웹으로 쓴다. 호스트의
포트나 본딩 설정은 바꾸지 않는다.

## Requirements

### Requirement: 노드는 인터페이스를 되풀이해 읽고 달라질 때만 기록한다

노드는 30초마다 `ip -j -d addr show`로 인터페이스 목록을 다시 읽고 그 사이의 5초 회차에는 sysfs로 링크·관리자 상태·속도·MTU·본딩 상태만 새로 고쳐,
저장된 값과 다를 때만 `status.interfaces`에 써야 한다(SHALL).

#### Scenario: 짧은 회차에 링크가 끊긴다

- **GIVEN** 목록에 `eno1`이 `up`이고 carrier가 있다
- **WHEN** sysfs의 carrier가 0, operstate가 `down`으로 바뀐 뒤 5초 회차가 돈다
- **THEN** `eno1`의 `state`는 `down`, `carrier`는 `false`다

#### Scenario: `ip`가 실패한다

- **GIVEN** `status.interfaces`에 `eno1`, `eno2`, `bond0`이 적혀 있다
- **WHEN** `ip`를 실행하지 못한다
- **THEN** 적힌 목록을 지우지 않는다

#### Scenario: 5초 회차에 본딩 상태를 읽지 못한다

- **GIVEN** `bond0`이 `degraded`로 적혀 있다
- **WHEN** 5초 회차에 `bond0`의 sysfs를 읽지 못한다
- **THEN** `bond0`은 지난 값인 `degraded` 그대로다

### Requirement: 노드 상태에는 호스트의 장치만 64개까지 적는다

노드는 루프백, tun·tap 장치, Orbivisor가 만든 장치(`oplv<숫자>`·`oplx<숫자>`와 physnet을 잇는 `oplp…` 장치)를 뺀 인터페이스를 노드 상태에 64개까지 적고,
넘치면 주소가 있는 인터페이스를 먼저 남겨야 한다(SHALL).

#### Scenario: VM의 tap과 VXLAN 장치가 있다

- **WHEN** 노드에 `lo`, `eno1`, `bond0`, `br0`, VM의 tap, `oplv1`, `oplx1`, `oplp0123abcdo`가 있다
- **THEN** `status.interfaces`에는 `eno1`, `bond0`, `br0`만 있다

#### Scenario: 인터페이스가 100개다

- **GIVEN** `eth0`부터 `eth99`까지 있고 `eth90`만 주소가 있다
- **WHEN** 노드가 목록을 쓴다
- **THEN** 64개를 쓰고 마지막은 `eth90`이다

### Requirement: 노드는 VLAN의 아래 장치와 관리자 상태를 알린다

노드는 인터페이스마다 `mtu`와 관리자가 올렸는지(`admin_up`)를, VLAN에는 아래 장치 `parent`와 `vlan_id`를 함께 알려야 한다(SHALL).

#### Scenario: 본딩 위의 VLAN

- **GIVEN** `bond1` 위에 이름이 `storage`인 VLAN 4094가 있다
- **WHEN** 노드가 목록을 읽는다
- **THEN** `storage`의 `kind`는 `vlan`, `parent`는 `bond1`, `vlan_id`는 4094다

#### Scenario: 이름이 비슷한 다른 값

- **WHEN** VXLAN 장치의 VNI가 70000이고 veth의 짝이 `veth2`다
- **THEN** 두 장치 모두 `parent`와 `vlan_id`가 없다

#### Scenario: 관리자가 브리지를 내렸다

- **WHEN** `vmbr0`의 플래그에 `UP`이 없다
- **THEN** `admin_up`은 `false`다(플래그를 읽지 못하면 칸이 없다)

### Requirement: 본딩은 구성 포트의 상태로 판정한다

노드는 본딩의 구성 포트마다 `down`, `lacp_mismatch`, `speed_mismatch`, `up` 가운데 하나를 정하고, 본딩을 링크가 있는 포트가 하나도 없으면 `down`, 그렇지
않고 모든 포트가 `up`이면 `up`, 그 밖이면 `degraded`로 알려야 한다(SHALL).

#### Scenario: 구성 포트 하나가 끊긴다

- **GIVEN** `active-backup` 본딩 `bond0`에 `eno1`과 `eno2`가 있다
- **WHEN** `eno2`의 링크만 끊긴다
- **THEN** `eno2`는 `down`, `bond0`은 `degraded`다

#### Scenario: 스위치에 LACP 설정이 없다

- **GIVEN** `802.3ad` 본딩의 두 포트에 링크가 있다
- **WHEN** 두 포트 모두 상대 MAC이 `00:00:00:00:00:00`이다
- **THEN** 두 포트는 `lacp_mismatch`이고 본딩은 `down`이 아니라 `degraded`다

#### Scenario: 한 포트가 느리다

- **WHEN** `eno1`은 10000, `eno2`는 1000 Mb/s로 붙는다
- **THEN** `eno2`는 `speed_mismatch`이고 본딩은 `degraded`다
- **AND** 링크가 끊긴 포트의 속도는 견주지 않는다

### Requirement: LLDP 이웃은 lldpd가 있는 노드에서만 붙는다

노드는 `lldpcli`를 찾으면 30초마다 검사 회차와 따로 3초 한도로 이웃을 물어 이름이 같은 인터페이스의 `lldp`에 붙이고, 실패하면 이웃을 비우며, 찾지
못하면 5분마다 다시 찾아야 한다(SHALL).

#### Scenario: 스위치 이웃이 보인다

- **GIVEN** `lldpcli`가 `eno1`의 이웃으로 스위치 `tor-a`, 포트 `Gi1/0/12`를 답한다
- **WHEN** 그 답이 온 다음 회차가 돈다
- **THEN** `eno1`의 `lldp.chassis_name`은 `tor-a`, `lldp.port_id`는 `Gi1/0/12`다
- **AND** 한 인터페이스에 이웃이 여럿이면 첫 이웃만 남는다

#### Scenario: lldpd가 멈춘다

- **WHEN** `lldpcli`가 오류로 끝난다
- **THEN** 모든 인터페이스의 `lldp`가 비고 인터페이스 목록은 그대로 쓴다

#### Scenario: 나중에 lldpd를 설치한다

- **GIVEN** 노드가 `lldpcli`를 찾지 못했다
- **WHEN** 찾지 못한 때부터 300초가 지난 목록 회차가 돈다
- **THEN** `PATH`에서 다시 찾으므로 orbivisord를 다시 시작하지 않아도 된다

### Requirement: 노드는 쓰던 포트를 이름으로 기억한다

노드는 역할이 `uplink`, `underlay`, `service`인 이더넷·본딩·VLAN·그 밖의 장치를 `status.known_ports`에 64개까지 기억하고, 기억한 이더넷·그 밖의 장치가
노드에서 사라지면 지우지 않고 `missing`으로 표시해야 한다(SHALL).

#### Scenario: 링크가 끊기며 주소가 떨어진다

- **GIVEN** 주소 `10.10.0.11`을 가진 `ens1f0`을 `service`로 기억한다
- **WHEN** `ens1f0`의 링크가 끊기고 주소가 떨어진다
- **THEN** 기억의 `role`은 `service`, `addresses`는 `10.10.0.11` 그대로다

#### Scenario: 장치가 사라진다

- **GIVEN** `eno1`과 그 위의 VLAN `eno1.100`을 기억한다
- **WHEN** 둘 다 목록에서 사라진다
- **THEN** `eno1`은 `missing`이 참이 되고 `last_seen_ms`는 사라진 것을 안 때다
- **AND** `eno1.100`은 기억에서 빠진다

#### Scenario: 64개 상한 밖에 있다

- **WHEN** 기억한 포트가 노드에는 있지만 상한 때문에 `status.interfaces`에 들지 못했다
- **THEN** `missing`으로 바꾸지 않는다

### Requirement: 다시 구성한 포트는 스스로 잊는다

노드는 기억한 포트가 감시하지 않는 역할로 다시 나타나면 그 포트를, 본딩에 그 본딩의 구성 포트로 기억하지 않은 포트가 들어오면 그 본딩의 사라진 구성 포트를
기억에서 빼야 한다(SHALL).

#### Scenario: 새 이름의 NIC로 본딩을 다시 묶는다

- **GIVEN** `bond0`의 구성 포트 `eno3`이 `missing`이다
- **WHEN** `ens2f1`이 `bond0`에 들어온다
- **THEN** `eno3`은 기억에서 빠지고 `ens2f1`이 든다
- **AND** `bond0`과 무관한 사라진 포트는 남는다

#### Scenario: 본딩에서 뺀 포트

- **WHEN** 관리자가 `eno2`를 본딩에서 빼 주소도 소속도 없는 포트가 된다
- **THEN** `eno2`는 기억에서 빠진다

### Requirement: 이어진 본딩 상태 변화만 감사와 Task로 남긴다

노드는 본딩의 새 상태가 세 회차(15초) 이어지면 감사 로그에 `node.bond-degraded`, `node.bond-down`, `node.bond-recovered` 가운데 하나를 적고, 저하나 끊김이면
이미 끝난 상태의 기록 Task `bond-degraded`도 만들어야 한다(SHALL).

#### Scenario: 구성 포트가 끊긴 채 이어진다

- **WHEN** `bond0`의 `eno2`가 세 회차 이어서 끊겨 있다
- **THEN** 감사 설명은 `bond0: eno2 down`이고, Task의 `bond`는 `bond0`, `ports`는 `["eno2: down"]`, 상태는 `succeeded`다
- **AND** 두 회차까지는 아무것도 남기지 않는다

#### Scenario: 흔들리는 포트

- **WHEN** 회차마다 `degraded`와 `up`이 번갈아 온다
- **THEN** 감사도 Task도 남기지 않는다

#### Scenario: 옛 노드가 있다

- **GIVEN** `ha-checks`를 알리지 않은 노드가 있다
- **WHEN** 본딩의 저하가 세 회차 이어진다
- **THEN** 감사만 남고 Task는 만들지 않는다

#### Scenario: 구성 포트가 노드에서 사라졌다

- **GIVEN** 노드가 `bond0`의 구성 포트 `eno2`를 `missing`으로 기억하고, 커널이 보이는 `bond0`의 남은 포트는 모두 `up`이다
- **WHEN** 그 상태가 세 회차 이어진다
- **THEN** 감사에 `node.bond-degraded`와 설명 `bond0: eno2 missing`을, Task의 `ports`에 `["eno2: missing"]`을 남긴다

#### Scenario: 시작할 때 이미 저하돼 있다

- **GIVEN** `bond0`이 저하된 채로 orbivisord가 시작한다
- **WHEN** 같은 상태가 다섯 회차 이어진다
- **THEN** 감사와 Task를 하나씩만 남긴다

### Requirement: 본딩 알림은 본딩마다 10분에 한 번이다

노드는 같은 본딩의 저하·끊김을 알린 뒤 10분 안에 다시 난 저하·끊김은 로그에만 남기되 `degraded`에서 `down`으로 나빠진 때는 바로 알리고, 회복은 그
저하·끊김을 알렸을 때만 알려야 한다(SHALL).

#### Scenario: 간격 안에 다시 끊긴다

- **GIVEN** 저하를 알리고 1분 뒤 회복을 알렸다
- **WHEN** 2분째에 본딩이 `down`이 되고 3분째에 `up`으로 돌아온다
- **THEN** 끊김도 회복도 알리지 않는다

#### Scenario: 저하가 끊김으로 커진다

- **GIVEN** 1분 전에 저하를 알렸다
- **WHEN** 본딩이 `down`이 된다
- **THEN** 10분이 지나지 않았어도 끊김을 알리고 그 회복도 알린다

### Requirement: 물리 관계는 루트를 읽을 수 있고 온라인 노드가 모두 알 때만 답한다

API는 `GET /topology/physical`을 루트 `cluster.read`가 있는 요청에만 답하고, 온라인 노드 가운데 기능 `operator-dashboard`를 알리지 않은 노드가 있으면 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 권한이 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403이다

#### Scenario: 온라인인 옛 노드가 있다

- **GIVEN** 온라인 노드 `old`가 `operator-dashboard`를 알리지 않는다
- **WHEN** 관리자가 `GET /topology/physical`을 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 꺼진 옛 노드만 있다

- **WHEN** 기능을 알리지 않은 노드가 오프라인인 `dead`뿐이다
- **THEN** 200이고 `dead`는 `legacy`가 `true`, `online`이 `false`다

### Requirement: 포트의 역할은 쓰이는 곳으로 정한다

API는 포트마다 `role`을, 브리지 아래와 본딩·구성 포트는 `uplink`, VXLAN·SDN 터널 주소를 가진 인터페이스와 그 아래는 `underlay`, 그 밖에 전역 주소를 가진 브리지
아닌 포트와 그 아래는 `service`, 묶이지 않고 주소도 없는 이더넷은 `unused`, 나머지는 `other`로 답해야 한다(SHALL).

#### Scenario: 브리지에 붙은 포트와 남는 포트

- **WHEN** `eno1`은 브리지 `vmbr0`에 붙어 있고 `eno2`는 아무 데도 쓰지 않는다
- **THEN** `eno1`은 `uplink`, `eno2`는 `unused`, `vmbr0`은 `other`다

#### Scenario: 주소만 가진 포트

- **GIVEN** `ens1f0`이 노드의 클러스터 링크 주소를, VLAN `eno3.20`이 노드의 API 주소를 가졌다
- **WHEN** 물리 관계를 읽는다
- **THEN** 셋 다 `service`이고 `uses`는 `ens1f0`이 `cluster`, `eno3.20`과 그 아래 `eno3`이 `management`다

#### Scenario: 링크 로컬 주소뿐이다

- **WHEN** `eno4`의 주소가 `fe80::2/64`와 `169.254.1.1/16`뿐이다
- **THEN** `eno4`는 `service`가 아니라 `other`다

#### Scenario: 주소를 가진 브리지

- **GIVEN** `eno1`이 업링크인 `vmbr0`이 노드의 API 주소를 가졌다
- **WHEN** 물리 관계를 읽는다
- **THEN** `vmbr0`은 `service`가 아니라 `other`, `eno1`은 `uplink`이고 둘 다 `uses`에 `management`가 있다
- **AND** `vmbr0`이 터널 주소를 가졌으면 `vmbr0`은 `underlay`다

### Requirement: 포트의 상태는 아래 사슬까지 보고 정한다

API는 포트와 브리지의 `health`를, 본딩은 본딩 상태, VLAN은 자기 링크와 아래 장치, 브리지는 업링크가 모두 끊기면 `down`이고 그렇지 않고 하나라도 성하지 않으면
`degraded`로 답하며, 관리자가 내린 브리지는 `down`으로 답해야 한다(SHALL).

#### Scenario: 업링크 둘 가운데 하나가 끊긴다

- **WHEN** `vmbr0`의 업링크 `eno1`은 끊기고 `eno2`는 살아 있다
- **THEN** `vmbr0`의 `health`는 `degraded`다
- **AND** `eno1`이 끊긴 것이 아니라 노드에서 사라져 `missing`이어도 같다

#### Scenario: 저하된 본딩 위의 VLAN

- **WHEN** `bond0`이 `degraded`이고 그 위에 `bond0.100`이 있다
- **THEN** `bond0.100`의 `health`도 `degraded`다

#### Scenario: 업링크가 없는 내부 브리지

- **WHEN** 관리자가 내리지 않은 `vmbr9`에 업링크가 없고 carrier도 없다
- **THEN** `health`는 `up`이다

#### Scenario: 하나뿐인 업링크가 저하된 본딩이다

- **WHEN** `vmbr0`의 업링크가 `bond0` 하나이고 `bond0`이 `degraded`다
- **THEN** `vmbr0`의 `health`도 `degraded`다

### Requirement: 주소를 잃거나 사라진 기억 포트는 끊김이다

API는 기억한 포트가 전역 주소를 모두 잃고 그 주소를 다른 인터페이스도 갖지 않거나 노드에서 사라졌으면, 링크가 살아 있어도 기억한 역할 그대로
`health`를 `down`으로 답해야 한다(SHALL).

#### Scenario: 링크는 살았는데 주소가 없다

- **GIVEN** `ens1f0`을 주소 `10.10.0.11`의 `service` 포트로 기억한다
- **WHEN** `ens1f0`의 링크는 살아 있고 주소만 없다
- **THEN** `role`은 `service`, `addresses`는 `10.10.0.11`, `health`는 `down`이다

#### Scenario: 주소가 옮겨 갔다

- **WHEN** `10.10.0.11`을 `bond1`이 가졌다
- **THEN** `ens1f0`은 끊김이 아니고 `role`은 `unused`다

#### Scenario: 본딩의 구성 포트가 사라졌다

- **GIVEN** `bond0`의 `eno2`가 `missing`으로 기억돼 있고 노드가 알린 `bond0`은 `up`이다
- **WHEN** 물리 관계를 읽는다
- **THEN** 포트 목록 끝에 `eno2`가 `state` `missing`으로 있고 `bond0`의 구성 포트에도 `missing`으로 든다
- **AND** `bond0`은 `degraded`다

### Requirement: 장애마다 위로 닿는 영향을 셈한다

API는 역할이 `uplink`·`underlay`·`service`인 포트의 장애(아래 장치도 끊긴 VLAN은 뺀다)와 네트워크가 실린 채 관리자가 내린 브리지마다 `impact` 하나를 만들어, 위의
브리지·네트워크와 그 노드에서 시작·실행·정지·옮기는 중인 VM의 수를 담고, 위의 브리지·터널 주소·본딩이 모두 흐르면 `severity`를 `degraded`, 하나라도 끊겼거나 위에 아무것도
없으면 `down`으로 답해야 한다(SHALL).

#### Scenario: 본딩의 포트 하나가 끊긴다

- **GIVEN** `eno1`과 `eno2`를 묶은 `bond0` 위의 `vmbr0`에 네트워크 `lan`이 실리고 VM `web`이 붙어 있다
- **WHEN** `eno2`가 끊긴다
- **THEN** `impact`는 하나이고 `port`는 `eno2`, `bond`는 `bond0`, `severity`는 `degraded`, `bridges`는 `["vmbr0"]`, `vms`는 1이다

#### Scenario: 끊긴 구성 포트 없이 본딩이 저하됐다

- **WHEN** `eno2`의 링크는 살아 있고 `lacp_mismatch`라 `bond0`이 `degraded`다
- **THEN** `impact`의 `port`는 `bond0`이다

#### Scenario: VM이 많다

- **WHEN** 끊긴 업링크의 네트워크에 도는 VM 60개와 꺼진 VM 1개가 붙어 있다
- **THEN** `vms`는 60이고 `vm_ids`는 50개다

#### Scenario: 네트워크가 없는 브리지를 내린다

- **WHEN** 관리자가 네트워크가 하나도 실리지 않은 `vmbr0`을 내린다
- **THEN** `impact`에 들지 않는다

#### Scenario: 아래 포트가 끊겨 VLAN도 끊긴다

- **GIVEN** `eno1` 위의 VLAN `eno1.100`이 네트워크가 실린 `vmbr100`의 업링크다
- **WHEN** `eno1`이 끊겨 `eno1.100`도 끊긴다
- **THEN** `impact`는 하나이고 `port`는 `eno1`, `bridges`는 `["vmbr100"]`이다

#### Scenario: 주소만 가진 포트가 끊긴다

- **WHEN** 브리지도 본딩도 없이 클러스터 링크 주소만 가진 `ens1f0`이 끊긴다
- **THEN** `impact`의 `severity`는 `down`, `uses`는 `["cluster"]`이고 `bridges`는 비어 있다

#### Scenario: 터널 포트가 사라진다

- **GIVEN** 노드가 VXLAN의 underlay 주소를 가졌던 `eno4`를 `missing`으로 기억한다
- **WHEN** 물리 관계를 읽는다
- **THEN** `impact`의 `port`는 `eno4`이고 `missing`과 `underlay`가 모두 `true`다

### Requirement: 네트워크마다 노드별 상태를 답한다

API는 네트워크마다 위트니스가 아닌 노드의 `state`를, 실을 수단이 없으면 `absent`, 노드가 오프라인이거나 터널 주소의 인터페이스를 지금도 기억에서도 찾지
못하면 `unknown`, 그 밖에는 사슬의 상태인 `up`·`degraded`·`down`으로 답해야 한다(SHALL).

#### Scenario: 장치 종류 조회의 빈 항목

- **WHEN** 링크 종류로 걸러 조회한 JSON 목록이 `[{},{}]`처럼 빈 객체로만 이루어졌다
- **THEN** 다리 목록과 다른 관리자의 다리, 오버레이와 OVN 물리망에서 참조하는 다리 이름을 읽을 때 빈 객체를 건너뛴다

#### Scenario: 노드마다 다르다

- **GIVEN** 네트워크 `lan`이 브리지 `vmbr0`을 쓴다
- **WHEN** 노드 `a`에는 성한 `vmbr0`이 있고, `b`에는 없고, `c`는 `vmbr0`이 있지만 오프라인이다
- **THEN** `a`는 `up`, `b`는 `absent`, `c`는 `unknown`이고 위트니스는 목록에 없다

#### Scenario: VLAN 네트워크

- **WHEN** VLAN 30 네트워크의 브리지가 노드 `b`에서 VLAN을 거르지 않는다(`vlan_filtering`이 `false`)
- **THEN** `kind`는 `vlan`이고 `b`의 `state`는 `absent`다

#### Scenario: SDN 쪽이 준비되지 않았다

- **WHEN** 공급자 네트워크의 physnet이 준비되지 않았거나, 오버레이 네트워크의 노드에서 chassis가 `down`이다
- **THEN** 포트가 살아 있어도 `state`는 `down`이다

#### Scenario: 터널 주소를 가진 인터페이스가 없다

- **WHEN** VXLAN의 underlay 주소를 아무 인터페이스도 갖지 않고 그 주소를 기억한 포트만 있다
- **THEN** `state`는 `down`이고, 기억한 포트도 없으면 `unknown`이다

### Requirement: 노드에 없는 네트워크에 붙은 VM을 알린다

API는 노드에서 도는 VM의 NIC가 그 노드에 실을 수단이 없는 네트워크에 붙어 있으면 그 노드의 `unreachable`에 네트워크와 VM 수를 담아야 한다(SHALL).

#### Scenario: 브리지가 없는 노드에서 VM이 돈다

- **GIVEN** 노드 `a`에 네트워크 `lan`의 브리지가 없다
- **WHEN** `lan`에 붙은 VM 하나는 `a`에서 돌고 하나는 꺼져 있다
- **THEN** `unreachable`에 `lan`이 있고 `vms`는 1이다

### Requirement: 옛 판 노드는 이름으로 짐작하고 표시한다

API는 `operator-dashboard`를 알리지 않은 노드를 `legacy`로 표시하고, 아래 장치를 알리지 않은 VLAN은 이름의 마지막 점 앞 인터페이스가 있으면 그것을 아래
장치로 보아야 한다(SHALL).

#### Scenario: 옛 노드의 VLAN

- **GIVEN** 옛 노드가 `eno1`과 `eno1.100`을 아래 장치 없이 알렸다
- **WHEN** 물리 관계를 셈한다
- **THEN** `eno1.100`의 `parent`는 `eno1`, `vlan_id`는 100이고 `legacy`는 `true`다

### Requirement: 링크 조건은 모든 노드가 기능을 알 때만 받는다

API는 경보 조건 `node_link_down`이나 `bond_degraded`를 단독 조건으로 쓰는 규칙을 기능 `link-alerts`를 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로
거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** 노드 `old`가 `link-alerts`를 알리지 않는다
- **WHEN** `{"kind": "bond_degraded"}`로 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이고, 다른 조건의 규칙은 만들 수 있다

### Requirement: `node_link_down`은 쓰는 포트의 끊김을 포트마다 낸다

리더는 `node_link_down` 규칙에서 `role`이 `uplink`(기본)면 역할이 `uplink`·`underlay`·`service`인 포트와 네트워크가 실린 채 내린 브리지를, `any`면 그에 더해 모든
이더넷·VLAN 포트를 보고, 아래 장치도 끊긴 VLAN을 뺀 끊긴 포트마다 경보 하나를 내야 한다(SHALL).

#### Scenario: 쓰지 않는 포트

- **WHEN** 터널 주소를 가진 `eno4`와 쓰지 않는 `eno1`이 함께 끊긴다
- **THEN** `uplink` 규칙은 `eno4`만, `any` 규칙은 `eno4`와 `eno1`을 낸다

#### Scenario: 늘 내려가 있는 가상 장치

- **WHEN** 어디에도 묶이지 않은 `ovs-system`과 `br-int`가 `down`이다
- **THEN** `any` 규칙도 내지 않는다

#### Scenario: 이름으로 고른다

- **WHEN** `ports`가 `eth*`이고 끊긴 포트가 `eno1`이다
- **THEN** 경보를 내지 않는다
- **AND** `ports`가 64자를 넘거나 비었거나 공백·`/`·`:`가 들면 규칙을 400으로 거절한다

#### Scenario: 대기 중에 포트가 사라진다

- **GIVEN** `for_secs`가 30인 규칙에서 `eno1`의 경보가 대기 중이다
- **WHEN** `eno1`이 노드에서 사라져 `missing`으로 기억되고 30초가 지난다
- **THEN** 경보가 울린다

#### Scenario: 아래 포트가 끊겨 VLAN도 끊긴다

- **WHEN** 주소를 가진 VLAN `eno3.20`의 아래 포트 `eno3`이 끊겨 둘 다 `down`이다
- **THEN** `eno3`의 경보 하나만 내고 `eno3.20`의 경보는 내지 않는다

#### Scenario: 지운 VLAN

- **GIVEN** `eno1.100`의 경보가 울린다
- **WHEN** 관리자가 VLAN 장치 `eno1.100`을 지운다
- **THEN** 노드가 그 VLAN을 기억하지 않으므로 경보는 해제에 들어간다

### Requirement: 본딩의 구성 포트는 이름으로 고를 때만 따로 낸다

리더는 `ports`가 없는 `node_link_down` 규칙에서 본딩 구성 포트의 끊김을 내지 않고 본딩이 통째로 끊긴 때에만 본딩 이름으로 하나를 내며, `ports`가 있으면
이름이 맞는 구성 포트도 내야 한다(SHALL).

#### Scenario: 본딩이 아직 산다

- **WHEN** `bond0`의 `eno2`만 끊긴다
- **THEN** `ports`가 없는 `node_link_down` 규칙은 아무것도 내지 않는다

#### Scenario: 본딩이 통째로 끊긴다

- **WHEN** `eno1`과 `eno2`가 모두 끊긴다
- **THEN** `ports`가 없는 규칙은 `bond0` 하나를, `ports`가 `eno*`인 규칙은 `eno1`과 `eno2`를 낸다

### Requirement: `bond_degraded`는 끊긴 동안 풀리지 않는다

리더는 `bond_degraded` 규칙에서 저하됐지만 아직 흐르는 본딩마다 경보 하나를 내고, 이미 울린 경보는 본딩이 통째로 끊긴 동안 풀지 않아야 한다(SHALL).

#### Scenario: 저하가 끊김으로 커진다

- **GIVEN** `bond0`의 `bond_degraded`가 울리고 있다
- **WHEN** 남은 구성 포트도 끊긴다
- **THEN** `node_link_down`이 `bond0`으로 새로 울리고 `bond_degraded`에는 해제가 시작되지 않는다

#### Scenario: 모두 돌아온다

- **WHEN** 두 구성 포트가 다시 올라오고 60초가 지난다
- **THEN** 두 경보가 모두 풀린다

### Requirement: 속도 낮아짐은 켠 규칙에서만 낸다

리더는 `node_link_down` 규칙의 `speed_drop`이 참일 때만, `role`과 `ports`에 맞고 링크가 살아 있는 이더넷·그 밖의 장치가 노드가 기억한 가장 높은 속도보다 낮게 붙으면
본딩의 구성 포트도 빼지 않고 포트마다 경보를 내야 한다(SHALL).

#### Scenario: 10 Gb/s 포트가 1 Gb/s로 붙는다

- **GIVEN** `ens1f0`의 기억한 속도는 10000이다
- **WHEN** 1000으로 다시 붙는다
- **THEN** `speed_drop`이 참인 규칙은 `ens1f0 runs at 1 Gb/s (was 10 Gb/s) on svc01`로 울리고, 거짓인 규칙은 울리지 않는다
- **AND** 기억한 속도는 10000 그대로다

#### Scenario: 옛 노드가 있다

- **WHEN** `hardware-health`를 알리지 않은 노드가 있는데 `speed_drop`이 참인 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 본딩의 구성 포트가 느려진다

- **GIVEN** `bond0`의 구성 포트 `eno2`의 기억한 속도는 10000이다
- **WHEN** `eno2`가 1000으로 다시 붙는다
- **THEN** `ports`가 없고 `speed_drop`이 참인 규칙이 `eno2`로 울린다

#### Scenario: 포트를 잊으면 기준이 바뀐다

- **GIVEN** 1000으로 붙은 `ens1f0`의 속도 경보가 울린다
- **WHEN** `forget-ports`로 `ens1f0`을 잊고 노드가 다시 기억한다
- **THEN** 기억한 속도는 1000이 되고 경보는 해제에 들어간다

### Requirement: 오프라인·유지보수 노드의 링크 경보는 건드리지 않는다

리더는 오프라인이거나 유지보수 중인 노드의 링크 경보를 새로 내지도, 풀지도, 되풀이해 보내지도 않아야 한다(SHALL).

#### Scenario: 경보가 울린 노드가 꺼진다

- **GIVEN** `svc01`의 `ens1f0` 경보가 울리고 `repeat_secs`는 60이다
- **WHEN** `svc01`이 오프라인이 되고 120초가 지난다
- **THEN** 경보는 남아 있고 알림을 다시 보내지 않는다

### Requirement: 링크 경보는 포트와 영향을 적는다

리더는 링크 경보의 대상을 노드로 하고 `port`에 포트나 본딩 이름을 담으며, 설명에 끊김과 본딩 저하면 `GET /topology/physical`과 같은 셈의
브리지·`underlay`·쓰임·네트워크 수·VM 수를, 속도 낮아짐이면 지금 속도와 기억한 속도를 적어야 한다(SHALL).

#### Scenario: 본딩 저하

- **WHEN** `svc01`의 `bond0`에서 `eno2`가 끊기고 `vmbr0`의 네트워크 하나에 VM 하나가 돈다
- **THEN** 설명은 `bond0 degraded on svc01 (eno2 down) — vmbr0, 1 network, 1 VM`이다
- **AND** 대상의 `port`는 `bond0`, `map`은 `/cluster/map?focus=port:svc01/bond0`이다

#### Scenario: 클러스터 링크 포트

- **WHEN** 클러스터 링크 주소를 가졌던 `ens1f0`이 끊긴다
- **THEN** 설명은 `ens1f0 down on svc01 — cluster link`이고, 노드에서 사라지면 `down` 대신 `missing`이다

### Requirement: 관리자는 노드가 기억한 포트를 잊게 한다

API는 루트 `cluster.admin`이 있는 `POST /nodes/{key}/forget-ports`를 받으면 이름이 맞는 포트를 `status.known_ports`에서 지우고 노드를 200으로 답하며, 맞는 이름이
하나도 없으면 404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 뺀 NIC를 잊는다

- **GIVEN** `svc01`이 `ens1f0`을 `missing`으로 기억해 링크 경보가 울린다
- **WHEN** `{"ports": ["ens1f0"]}`로 부른다
- **THEN** 200이고 기억에서 빠지며 그 경보는 해제에 들어간다
- **AND** 감사 설명은 `forgot ens1f0`이다

#### Scenario: 이미 잊었다

- **WHEN** 같은 요청을 다시 보낸다
- **THEN** 404 `not_found`다

#### Scenario: 받지 않는 요청

- **WHEN** `ports`가 비었거나 64개를 넘는다
- **THEN** 400이고, 개수가 맞아도 `link-alerts`를 알리지 않은 노드가 있으면 409 `cluster_upgrading`이다

#### Scenario: 지금 쓰는 포트를 잊는다

- **WHEN** 링크와 주소가 성한 업링크의 이름으로 부른다
- **THEN** 200이고, 노드의 다음 기록이 그 포트를 다시 기억한다

#### Scenario: 노드의 기록과 계속 부딪힌다

- **WHEN** 지우려고 할 때마다 노드의 상태가 먼저 바뀌는 일이 열 번 이어진다
- **THEN** 409 `busy`이고 기억은 그대로다

### Requirement: CLI는 인터페이스를 표로 보이고 기억을 지운다

CLI는 `node interfaces <NODE>`에서 인터페이스마다 한 줄과 본딩의 구성 포트마다 그 아래 한 줄을 보이고, `node forget-ports <NODE> <PORTS>...`에서 적은 이름을 한
요청으로 보내야 한다(SHALL).

#### Scenario: 본딩이 있는 노드

- **WHEN** `node interfaces n1`을 실행한다
- **THEN** 열은 `NAME KIND STATE CARRIER SPEED MASTER ADDRESSES`이고 `bond0` 아래에 `port eno1`, `port eno2` 줄이 있다

#### Scenario: 포트 둘을 잊는다

- **WHEN** `node forget-ports n1 eno2 eno3`을 실행한다
- **THEN** `node n1: forgot eno2, eno3`을 출력하고, 포트를 적지 않으면 요청을 보내지 않고 실패한다

#### Scenario: JSON으로 본다

- **WHEN** `node interfaces n1 -o json`을 실행한다
- **THEN** 노드의 `status.interfaces`를 배열로 내고, 알린 인터페이스가 없으면 `[]`를 낸다

### Requirement: 웹의 인터페이스 대화상자는 본딩의 이상한 포트를 드러낸다

웹 화면은 노드의 인터페이스 대화상자에서 본딩 아래에 구성 포트를 줄마다 보이고, `up`도 `unknown`도 아닌 포트를 이상으로 표시해야 한다(SHALL).

#### Scenario: 저하된 본딩

- **WHEN** `bond0`이 `degraded`이고 `eno2`가 `down`인 노드의 대화상자를 연다
- **THEN** `bond0`에 저하 배지가 붙고 `eno2` 줄은 빨간 글자로 링크가 없다고 적는다

#### Scenario: 기억보다 느리다

- **WHEN** 기억한 속도가 10000인 `eno1`이 1000으로 붙어 있다
- **THEN** 속도 옆에 `10G→1G` 표시가 붙는다

### Requirement: 웹은 사라진 포트에만 잊기를 내놓는다

웹 화면은 노드를 바꿀 수 있는 사용자에게 사라진 포트에만 "잊기"를 보이고, 확인을 받은 뒤 그 포트 하나를 잊는 요청을 보내야 한다(SHALL).

#### Scenario: 사라진 포트를 잊는다

- **GIVEN** `node-a`의 `eno9`가 `missing`이다
- **WHEN** 물리 장애 목록에서 "잊기"를 누르고 확인한다
- **THEN** `node-a`에 `{"ports": ["eno9"]}`를 보낸다

#### Scenario: 바꿀 권한이 없다

- **WHEN** 노드를 바꿀 수 없는 사용자가 같은 목록을 본다
- **THEN** "잊기"가 없다

### Requirement: 웹은 물리 관계를 읽지 못하면 장애가 없다고 하지 않는다

웹 화면은 `GET /topology/physical`을 읽지 못하면 장애가 없다고 적지 않고, 받은 답이 없으면 물리 상태를 모른다고 적고 다시 물을 길을 주며, 전에 받은 답이 있으면 그
답과 함께 새로 고치지 못했다고 적어야 한다(SHALL).

#### Scenario: 서버가 500을 답한다

- **WHEN** 홈이 물리 관계를 읽다가 500을 받는다
- **THEN** 배지와 자세히 판은 물리 상태를 모른다고 적고 "장애가 없습니다"를 보이지 않는다
- **AND** 배지를 누르면 다시 묻는다

#### Scenario: 한 번 받은 뒤 다시 읽지 못한다

- **GIVEN** 홈이 장애가 없는 답을 받아 "장애가 없습니다"를 보인다
- **WHEN** 다음 읽기가 500으로 실패한다
- **THEN** 그 글이 사라지고 배지 줄과 자세히 판이 다시 읽지 못해 마지막 답을 보인다고 적는다

#### Scenario: 첫 답을 기다린다

- **WHEN** 첫 답이 아직 오지 않았다
- **THEN** 노드 표의 문제 열은 링크를 확인하는 중이라고 적고 정상이라고 적지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 인터페이스를 되풀이해 읽고 달라질 때만 기록한다 | `crates/orbivisord/src/checks.rs::refresh_interfaces` `crates/orbivisord/src/checks.rs::write_status` `crates/orbivisor-driver/src/hostcheck.rs::refresh_interfaces` | `crates/orbivisor-driver/src/hostcheck.rs::lists_interfaces_from_ip_and_sysfs` `crates/orbivisord/src/checks.rs::interfaces_are_recorded_and_feed_the_auto_checks` | 시험 |
| 노드 상태에는 호스트의 장치만 64개까지 적는다 | `crates/orbivisor-driver/src/hostcheck.rs::reported` `crates/orbivisor-driver/src/hostcheck.rs::reported_interfaces` `crates/orbivisor-types/src/network.rs::is_managed_ifname` | `crates/orbivisor-driver/src/hostcheck.rs::lists_interfaces_from_ip_and_sysfs` `crates/orbivisor-driver/src/hostcheck.rs::interface_list_is_capped_for_the_node_status` `crates/orbivisor-types/src/network.rs::physnet_devices_are_managed_names` | 시험 |
| 노드는 VLAN의 아래 장치와 관리자 상태를 알린다 | `crates/orbivisor-driver/src/hostcheck.rs::parse_ip_addr` `crates/orbivisor-driver/src/hostcheck.rs::refresh_interfaces` | `crates/orbivisor-driver/src/hostcheck.rs::vlan_parents_ids_and_mtu` `crates/orbivisor-driver/src/hostcheck.rs::admin_up_comes_from_the_flags` `crates/orbivisor-driver/tests/host_check.rs::sees_real_links_bonds_and_interfaces` | 시험 |
| 본딩은 구성 포트의 상태로 판정한다 | `crates/orbivisor-driver/src/hostcheck.rs::bond_status` | `crates/orbivisor-driver/src/hostcheck.rs::active_backup_bond` `crates/orbivisor-driver/src/hostcheck.rs::lacp_port_states` `crates/orbivisor-driver/src/hostcheck.rs::a_bond_without_any_lacp_partner_is_degraded_not_down` `crates/orbivisor-driver/src/hostcheck.rs::slower_port_is_a_speed_mismatch` `crates/orbivisor-driver/tests/host_check.rs::sees_real_links_bonds_and_interfaces` | 시험 (실기 미확인) |
| LLDP 이웃은 lldpd가 있는 노드에서만 붙는다 | `crates/orbivisord/src/checks.rs::ask_lldp` `crates/orbivisord/src/checks.rs::take_lldp` `crates/orbivisor-driver/src/hostcheck.rs::lldp_neighbors` | `crates/orbivisord/src/checks.rs::lldp_neighbors_are_attached_to_the_interfaces` `crates/orbivisor-driver/src/hostcheck.rs::parses_lldp_neighbors` | 시험 |
| 노드는 쓰던 포트를 이름으로 기억한다 | `crates/orbivisor-types/src/physical.rs::remember_ports` `crates/orbivisord/src/checks.rs::write_status` | `crates/orbivisor-types/src/physical.rs::remember_ports_tracks_roles_addresses_and_missing_ports` | 시험 |
| 다시 구성한 포트는 스스로 잊는다 | `crates/orbivisor-types/src/physical.rs::remember_ports` | `crates/orbivisor-types/src/physical.rs::remember_ports_tracks_roles_addresses_and_missing_ports` | 시험 |
| 이어진 본딩 상태 변화만 감사와 Task로 남긴다 | `crates/orbivisord/src/checks.rs::notify_bonds` `crates/orbivisord/src/checks.rs::record_bond` `crates/orbivisor-types/src/physical.rs::mark_missing_members` | `crates/orbivisord/src/checks.rs::bond_changes_are_audited_and_recorded` `crates/orbivisord/src/checks.rs::bond_changes_must_be_steady` `crates/orbivisord/src/checks.rs::a_bond_degraded_at_start_is_reported_once` `crates/orbivisor-types/src/physical.rs::a_missing_bond_member_degrades_the_bond` | 시험 |
| 본딩 알림은 본딩마다 10분에 한 번이다 | `crates/orbivisord/src/checks.rs::observe` | `crates/orbivisord/src/checks.rs::bond_alerts_are_limited_per_bond` `crates/orbivisord/src/checks.rs::a_bond_going_down_is_reported_within_the_alert_interval` | 시험 |
| 물리 관계는 루트를 읽을 수 있고 온라인 노드가 모두 알 때만 답한다 | `crates/orbivisor-api/src/dashboard.rs::physical_topology` `crates/orbivisor-api/src/dashboard.rs::require_dashboard` | `crates/orbivisor-api/tests/dashboard.rs::physical_topology_follows_the_chain_and_caches_until_the_input_changes` | 시험 |
| 포트의 역할은 쓰이는 곳으로 정한다 | `crates/orbivisor-types/src/physical.rs::role` `crates/orbivisor-types/src/physical.rs::uses_of` | `crates/orbivisor-types/src/physical.rs::bridge_with_a_direct_uplink` `crates/orbivisor-types/src/physical.rs::addressed_ports_are_service_ports` `crates/orbivisor-types/src/physical.rs::vxlan_follows_the_underlay_interface` | 시험 |
| 포트의 상태는 아래 사슬까지 보고 정한다 | `crates/orbivisor-types/src/physical.rs::health_at` `crates/orbivisor-types/src/physical.rs::redundant` | `crates/orbivisor-types/src/physical.rs::bridge_health_needs_every_uplink_down` `crates/orbivisor-types/src/physical.rs::vlan_on_a_bond_under_a_bridge` `crates/orbivisor-types/src/physical.rs::an_admin_down_bridge_is_down` `crates/orbivisor-types/src/physical.rs::bond_member_down_is_degraded_then_down` | 시험 |
| 주소를 잃거나 사라진 기억 포트는 끊김이다 | `crates/orbivisor-types/src/physical.rs::Host` `crates/orbivisor-types/src/physical.rs::ports` | `crates/orbivisor-types/src/physical.rs::underlay_falls_back_to_the_last_seen_port` `crates/orbivisor-types/src/physical.rs::a_service_port_that_lost_its_address_stays_watched` `crates/orbivisor-types/src/physical.rs::a_missing_bond_member_degrades_the_bond` | 시험 |
| 장애마다 위로 닿는 영향을 셈한다 | `crates/orbivisor-types/src/physical.rs::build` `crates/orbivisor-types/src/physical.rs::link_severity` `crates/orbivisor-types/src/physical.rs::link_faults` | `crates/orbivisor-api/tests/dashboard.rs::physical_topology_follows_the_chain_and_caches_until_the_input_changes` `crates/orbivisor-types/src/physical.rs::bond_degraded_without_a_link_down_is_reported_on_the_bond` `crates/orbivisor-types/src/physical.rs::impact_caps_vm_ids` `crates/orbivisor-types/src/physical.rs::an_admin_down_bridge_is_down` `crates/orbivisor-types/src/physical.rs::old_nodes_guess_the_vlan_parent_from_the_name` `crates/orbivisor-types/src/physical.rs::addressed_ports_are_service_ports` `crates/orbivisor-types/src/physical.rs::underlay_falls_back_to_the_last_seen_port` | 시험 |
| 네트워크마다 노드별 상태를 답한다 | `crates/orbivisor-types/src/physical.rs::build` `crates/orbivisor-types/src/physical.rs::carrier` `crates/orbivisor-driver/src/net.rs::links_of_type` `crates/orbivisor-driver/src/net.rs::parse_bridges` `crates/orbivisor-driver/src/net.rs::foreign_bridges` `crates/orbivisor-driver/src/net.rs::parse_overlay_links` `crates/orbivisor-driver/src/ovn/physnet.rs::parse_links` | `crates/orbivisor-types/src/physical.rs::missing_bridge_offline_and_witness_nodes` `crates/orbivisor-types/src/physical.rs::vlan_network_needs_a_vlan_aware_bridge` `crates/orbivisor-types/src/physical.rs::provider_physnet_follows_the_node_bridge` `crates/orbivisor-types/src/physical.rs::sdn_overlay_follows_the_encap_address` `crates/orbivisor-types/src/physical.rs::underlay_falls_back_to_the_last_seen_port` `crates/orbivisor-driver/src/net.rs::parses_bridges` `crates/orbivisor-driver/src/ovn/physnet/tests.rs::links_are_read_without_details` | 시험 |
| 노드에 없는 네트워크에 붙은 VM을 알린다 | `crates/orbivisor-types/src/physical.rs::build` | `crates/orbivisor-types/src/physical.rs::nics_on_networks_missing_from_the_node_are_unreachable` | 시험 |
| 옛 판 노드는 이름으로 짐작하고 표시한다 | `crates/orbivisor-types/src/physical.rs::Host` `crates/orbivisor-types/src/physical.rs::build` | `crates/orbivisor-types/src/physical.rs::old_nodes_guess_the_vlan_parent_from_the_name` | 시험 |
| 링크 조건은 모든 노드가 기능을 알 때만 받는다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_link` | `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` | 시험 |
| `node_link_down`은 쓰는 포트의 끊김을 포트마다 낸다 | `crates/orbivisor-types/src/physical.rs::link_faults` `crates/orbivisor-api/src/alerts/engine.rs::link_findings` `crates/orbivisor-types/src/physical.rs::valid_port_glob` | `crates/orbivisor-types/src/physical.rs::vxlan_follows_the_underlay_interface` `crates/orbivisor-types/src/physical.rs::any_role_skips_unattached_virtual_devices` `crates/orbivisor-types/src/alert.rs::link_conditions` `crates/orbivisor-api/tests/alerts.rs::a_port_that_vanishes_while_pending_still_fires` `crates/orbivisor-types/src/physical.rs::a_vlan_service_address_recalls_the_lower_port` `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` | 시험 |
| 본딩의 구성 포트는 이름으로 고를 때만 따로 낸다 | `crates/orbivisor-types/src/physical.rs::link_faults` | `crates/orbivisor-types/src/physical.rs::bond_member_down_is_degraded_then_down` `crates/orbivisor-types/src/physical.rs::globs_see_bond_members_and_down_bonds_stay_in_bond_faults` | 시험 |
| `bond_degraded`는 끊긴 동안 풀리지 않는다 | `crates/orbivisor-types/src/physical.rs::bond_faults` `crates/orbivisor-api/src/alerts/engine.rs::link_findings` | `crates/orbivisor-api/tests/alerts.rs::link_alerts_fire_per_port_with_the_impact_and_resolve` | 시험 |
| 속도 낮아짐은 켠 규칙에서만 낸다 | `crates/orbivisor-types/src/physical.rs::speed_drops` `crates/orbivisor-types/src/alert.rs::is_hardware` | `crates/orbivisor-api/tests/alerts.rs::link_alerts_see_speed_drops` `crates/orbivisor-types/src/physical.rs::speed_drops_against_the_remembered_top_speed` | 시험 |
| 오프라인·유지보수 노드의 링크 경보는 건드리지 않는다 | `crates/orbivisor-api/src/alerts/engine.rs::link_findings` | `crates/orbivisor-api/tests/alerts.rs::link_alerts_hold_vanished_ports_and_stay_quiet_offline` | 시험 |
| 링크 경보는 포트와 영향을 적는다 | `crates/orbivisor-types/src/physical.rs::describe` `crates/orbivisor-types/src/physical.rs::describe_bond` `crates/orbivisor-api/src/alerts/engine.rs::link_findings` | `crates/orbivisor-api/tests/alerts.rs::link_alerts_fire_per_port_with_the_impact_and_resolve` `crates/orbivisor-api/tests/alerts.rs::link_alerts_hold_vanished_ports_and_stay_quiet_offline` `crates/orbivisor-api/tests/alerts.rs::link_alerts_see_speed_drops` | 시험 |
| 관리자는 노드가 기억한 포트를 잊게 한다 | `crates/orbivisor-api/src/dashboard.rs::forget_ports` | `crates/orbivisor-api/tests/alerts.rs::link_alerts_hold_vanished_ports_and_stay_quiet_offline` | 시험 |
| CLI는 인터페이스를 표로 보이고 기억을 지운다 | `crates/orbivisorctl/src/cli.rs::interface_rows` `crates/orbivisorctl/src/cli.rs::node_forget_ports` `crates/orbivisorctl/src/cli.rs::node_part` | `crates/orbivisorctl/src/cli.rs::node_interfaces_lists_the_interfaces_and_bond_ports` `crates/orbivisorctl/src/cli.rs::node_forget_ports_posts_the_names` | 시험 |
| 웹의 인터페이스 대화상자는 본딩의 이상한 포트를 드러낸다 | `web/src/nodes/NodeInterfacesDialog.tsx::NodeInterfacesDialog` | `web/src/nodes/NodesPage.test.tsx` `web/src/hardware/surfaces.test.tsx` | 시험 |
| 웹은 사라진 포트에만 잊기를 내놓는다 | `web/src/physical/ForgetPort.tsx::ForgetPort` `web/src/dashboard/DetailPanel.tsx::ClusterSummary` `web/src/dashboard/ChainDiagram.tsx::ChainDiagram` `web/src/clusterMap/netUi.tsx::PortCard` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 웹은 물리 관계를 읽지 못하면 장애가 없다고 하지 않는다 | `web/src/dashboard/NodesOverview.tsx::NodesOverview` `web/src/dashboard/DetailPanel.tsx::ClusterSummary` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 장치 종류 조회의 빈 항목 조건을 반영했다. 파서와 시험 입력을 대조했다. 커널 모듈이 없는 장비에서는 확인하지 않았다.

- **계보**:
  - 계획 52가 인터페이스 보고, 본딩 포트 상태, 본딩 알림(감사와 Task `bond-degraded`), CLI `node interfaces`를 만들었다.
  - 설계 `docs/superpowers/specs/2026-11-26-operator-dashboard-design.md`와 계획 75가 VLAN·MTU·LLDP 수집, 물리 관계 끝점, 링크 경보를 만들었다. 리뷰 1이
    역할 `service`와 "꺼진 옛 노드는 막지 않음"을, 리뷰 2가 기억하는 포트와 `forget-ports`를 더했다.
  - 계획 82가 기억한 속도와 `speed_drop`을 더했다.
- **실기 확인**:
  - `docs/superpowers/plans/2026-11-14-plan52-ha-checks.md`의 "다음 계획으로 넘길 사항"은 실제 본딩 포트 뽑기와 LACP 어긋남의 판정을 손으로 확인하지 않았다고 적었다.
    `docs/guide/ha.md`의 한계도 실제 본딩과 LACP 어긋남은 자동 시험 없이 손으로 확인한다고 한다. 그래서 본딩 판정의 근거에 `(실기 미확인)`을 붙였다.
  - 그 뒤 계획 75의 "실험실 장애 시험"은 dummy 둘을 묶은 `active-backup` 본딩에서 저하·끊김·회복·장치 삭제·`forget-ports`의 경보를 확인했다고 적었다. LACP 어긋남·속도
    어긋남과 실제 NIC에서 보았다는 기록은 찾지 못했다.
  - `crates/orbivisor-driver/tests/host_check.rs`는 기능 `net-it`과 root가 있어야 돌고, 본딩이나 VLAN 모듈이 없는 커널에서는 그 부분을 건너뛴다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` 물리 네트워크 "노드가 알리는 것" — 구성 포트의 "사라짐"도 `status.interfaces`에 쓴다 — 노드가 쓰는 본딩 상태에는 `missing`이 없다.
    사라진 구성 포트는 물리 관계의 답과 본딩 알림에서만 `known_ports`로 더해진다. 그래서 `node interfaces`와 인터페이스 대화상자는 그 본딩을 `up`으로 보일 수 있다.
  - `docs/guide/cluster.md` 링크 경보와 `docs/guide/network.md` — 기억은 다시 시작해도 남는다 — 대장 `Q-579`.
  - `docs/guide/cluster.md` 링크 경보 — 본딩이 통째로 끊기면 `bond_degraded`를 새로 내지 않는다 — 아직 대기 중(`pending`)인 경보도 이어 가므로, 저하된 지
    `for_secs`가 지나기 전에 끊기면 끊긴 뒤에 `bond_degraded`가 처음 울린다(코드로만 확인).
  - `crates/orbivisor-types/src/node.rs`의 `OPERATOR_DASHBOARD` 주석 — 모든 노드가 알릴 때만 받는다 — 온라인 노드만 본다.
  - `docs/guide/cluster.md` 링크 경보 "노드가 기억하는 포트" — 본딩 밖 브리지 업링크가 사라지면 그 브리지도 끊김이다 — 살아 있는 다른 업링크가 있으면 `degraded`다.
  - `docs/guide/cluster.md` 링크 경보와 `docs/guide/network.md` "노드가 알리는 것" — 인터페이스를 30초마다 쓴다 — 30초를 기다리는 것은 주소·소속·새 장치·사라진 장치이고
    링크·관리자 상태·속도·MTU·본딩 상태는 5초 회차마다 새로 고친다(`docs/guide/ha.md`는 5초를 적었다).
  - `docs/architecture.md` §12.7 — `keep_missing_bond_ports`와 `NodeStatus.underlay_ports`가 사라진 구성 포트와 underlay 주인을 기억한다 — 두 이름은 코드에 없고
    `known_ports`가 대신한다.
  - `docs/guide/hardware.md` 포트 속도 낮아짐 — 가장 높은 속도를 포트마다 기억한다 — 역할이 `uplink`·`underlay`·`service`인 포트만 기억하므로 `role`이 `any`인 규칙도 쓰지
    않는 포트의 속도 낮아짐은 내지 않는다.
  - `docs/guide/cluster.md` 링크 경보 "상태" — 지운 VLAN의 경보는 `eno1.100 is no longer on svc01`로 풀린다 — 엔진이 그 문구를 만들지만 해제 알림에는 설명을 싣지 않아
    어디에도 보이지 않는다.
  - `docs/guide/ha.md` "인터페이스 보고" — 빼는 것은 `lo`·tap·`oplv*`·`oplx*`다 — physnet을 잇는 `oplp…` 장치와 종류가 tun인 다른 장치도 뺀다.
  - `docs/guide/web-ui.md` 운영자 대시보드(주인은 `alert-defaults`) — 링크 경보 카드는 링크 규칙이 하나도 없을 때만 보인다 — 링크 규칙이 모두 알림 대상이 없을 때도 대상을
    붙이라고 보인다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 노드는 인터페이스를 되풀이해 읽고 달라질 때만 기록한다: 30초·5초 간격, 다를 때만 쓰는 것, "5초 회차에 본딩 상태를 읽지 못한다".
  - LLDP 이웃은 lldpd가 있는 노드에서만 붙는다: 3초 한도가 실제로 끊는지.
  - 이어진 본딩 상태 변화만 감사와 Task로 남긴다: "구성 포트가 노드에서 사라졌다"의 감사와 Task(시험은 본딩을 저하로 바꾸는 것까지 본다).
  - 포트의 역할은 쓰이는 곳으로 정한다: "주소를 가진 브리지".
  - 포트의 상태는 아래 사슬까지 보고 정한다: 업링크 둘 가운데 하나가 사라진 때(시험은 하나뿐인 업링크가 사라진 때를 본다).
  - `node_link_down`은 쓰는 포트의 끊김을 포트마다 낸다: `ports`의 `:` 거절, "지운 VLAN".
  - 속도 낮아짐은 켠 규칙에서만 낸다: "옛 노드가 있다"(`is_hardware`가 참인 것만 시험이 있다), "본딩의 구성 포트가 느려진다", "포트를 잊으면 기준이 바뀐다".
  - 오프라인·유지보수 노드의 링크 경보는 건드리지 않는다: 유지보수 노드.
  - 관리자는 노드가 기억한 포트를 잊게 한다: 권한, 감사 설명, "받지 않는 요청", "지금 쓰는 포트를 잊는다", "노드의 기록과 계속 부딪힌다".
  - CLI는 인터페이스를 표로 보이고 기억을 지운다: "JSON으로 본다"(시험은 같은 함수를 `node checks`로 본다).
  - 웹은 사라진 포트에만 잊기를 내놓는다: "바꿀 권한이 없다".
- **다루지 않는 것**:
  - 경보의 평가 주기·대기·해제 60초·되풀이 — `alerts`, 규칙의 만들기와 조건 트리 안의 링크 조건 — `alert-rules`, 링크 규칙 묶음(`POST /alert-rules/link-defaults`)과
    홈의 "링크 경보 켜기" — `alert-defaults`, 알림 보내기 — `notification-targets`
  - 링크 상태를 보는 HA 검사와 대응, 대화상자의 검사 표 — `ha-checks`. 노드 목록과 상세 — `nodes`
  - `GET /capacity`와 그 화면 — `capacity`. 인터페이스별 트래픽·오류 표본 — `metrics`. 하드웨어 상태와 기능 `hardware-health` — `hardware-health`
  - 네트워크·브리지의 설정 — `networks`, VXLAN의 underlay 주소와 `oplv`·`oplx` 장치 — `vxlan-devices`, 관리자 physnet과 게이트웨이 노드 — `sdn-gateway-nodes`,
    SDN chassis — `sdn-chassis`, SDN 구성도 — `network-topology`
  - 홈의 배치 — `home-dashboard`, 물리 장애 배지와 목록·네트워크 사슬도·포트 표·VM 경로 — `home-nodes`, 인프라 맵의 포트 줄과 네트워크 레일 — `infra-map-layers`, `?focus=port:` 초점 — `infra-map-controls`
  - Task의 공통 규칙 — `tasks`, 감사 기록 — `audit-recording`
- **남은 의문**(코드로만 확인, 재현하지 않음):
  - 결함 의심(대장 `Q-579`): 다시 등록하면 노드가 기억한 포트가 지워진다. 앵커 — `crates/orbivisord/src/bootstrap.rs::record_node`,
    `crates/orbivisor-types/src/physical.rs::remember_ports`.
  - 결함 의심: 주소가 여럿인 포트의 일부나 브리지의 주소가 없어진 것을 놓친다. 지금 동작 — 전역 주소가 하나라도 남은 포트는 잃은 것으로 보지 않고 기억을 남은 주소로
    바꾸며, 브리지는 주소가 하나뿐이어도 기억하지 않는다. 링크가 살아 있으면 끊김 경보가 없고, 없어진 것이 터널 주소면 네트워크의 상태가 `down`이 아니라 `unknown`이 되며,
    클러스터 링크·관리 주소면 `uses`에서 그 쓰임이 빠진다. 의심하는 까닭 — `docs/guide/network.md`는 아무 인터페이스도 터널 주소를 갖지 않으면 `down`이라 하고, 설계
    `docs/superpowers/specs/2026-11-26-operator-dashboard-design.md` §3.2도 기억한 주소를 아무도 갖지 않으면 끊김이라고만 적어 예외가 없다. 앵커 —
    `crates/orbivisor-types/src/physical.rs::Host`, `crates/orbivisor-types/src/physical.rs::remember_ports`, `crates/orbivisor-types/src/physical.rs::underlay_health`.
  - 결함 의심: 터널 주소만 실린 브리지를 관리자가 내리면 영향도 경보도 없다. 지금 동작 — 바로 실린 브리지·VLAN·공급자 네트워크가 있는 브리지만 "네트워크가 실린" 것으로 세므로,
    터널 주소를 가진 브리지를 내리면 VXLAN·오버레이 네트워크의 `state`는 `down`인데 `impact`가 비고 `node_link_down`도 나지 않는다. 의심하는 까닭 — 같은 답 안에서
    둘이 어긋나고, `docs/guide/network.md`는 VXLAN·오버레이 네트워크가 터널 주소를 가진 인터페이스에 실린다고 한다. 앵커 —
    `crates/orbivisor-types/src/physical.rs::used_bridges`, `crates/orbivisor-types/src/physical.rs::link_faults`.
  - 결함 의심: physnet이 가리키는 브리지가 노드에 없어도 공급자 네트워크가 `up`일 수 있다. 지금 동작 — physnet 설정만 있으면 실을 수단이 있다고 보고 없는 브리지의 상태를
    `up`으로 본다. 노드가 그 physnet을 준비되지 않았다고 알린 뒤에야 `down`이 된다. 의심하는 까닭 — 브리지 네트워크는 같은 경우 `absent`다. 앵커 —
    `crates/orbivisor-types/src/physical.rs::carrier`, `crates/orbivisor-types/src/physical.rs::health_at`.
  - 의문: 구성 포트가 없는 본딩도 역할이 `uplink`이고 상태가 `down`이라 기본 `node_link_down` 규칙이 울리고, 세 회차 뒤 감사와 `ports`가 빈 Task도 남는다. 쓰지 않는 본딩
    장치가 있는 노드에서 의도인지 적은 글을 찾지 못했다. 앵커 — `crates/orbivisor-driver/src/hostcheck.rs::bond_status`, `crates/orbivisor-types/src/physical.rs::role`.
  - 의문: `forget-ports`에 기억에 없는 이름을 섞어 보내면 맞는 것만 지우고 200이며, 감사 설명과 CLI 출력은 보낸 이름을 모두 잊었다고 적는다. 앵커 —
    `crates/orbivisor-api/src/dashboard.rs::forget_ports`, `crates/orbivisorctl/src/cli.rs::node_forget_ports`.
  - 의문: 포트의 속도를 일부러 낮추면 속도 경보가 스스로 풀리지 않는다. 기억한 속도가 오르기만 하는 것은 주석과 시험이 적은 의도지만, 기준을 낮추려면 그 포트를 잊어야 한다는
    안내가 없고 웹은 사라진 포트에만 "잊기"를 보인다. 앵커 — `crates/orbivisor-types/src/physical.rs::top_speed`, `web/src/physical/ForgetPort.tsx::ForgetPort`.
  - 의문: 30초 목록 회차에 본딩 상태를 읽지 못하면 지난 값을 두지 않고 본딩 정보가 빈다. 주석은 한 번 실패로 정보가 없어지지 않게 한다고 하지만 목록을 새로 만드는 회차에는
    지난 값이 없다. 앵커 — `crates/orbivisor-driver/src/hostcheck.rs::interfaces`, `crates/orbivisor-driver/src/hostcheck.rs::refresh_interfaces`.
  - 의문: 알림 간격 안에 다시 난 저하는 10분이 지나도 이어지는 동안 감사도 Task도 남지 않는다. 상태가 바뀔 때만 알릴지 정하기 때문이며, `down`으로 나빠질 때만 그때 알린다.
    의도라고 적은 글을 찾지 못했다. 앵커 — `crates/orbivisord/src/checks.rs::BondWatch`.
