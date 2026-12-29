# floating-ips

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 66, 67, 180, 만들기 개편(CX-4), 184 · 안내서 `docs/guide/network.md#snat와-유동-ip`

## Purpose

유동 IP는 공급자 네트워크의 IPv4 주소 하나를 VM NIC 하나에 1:1로 잇는 리소스(`floating-ip`)다. VM보다 오래 살아 다른 VM에 바꿔 붙일 수
있고, 권한과 할당량이 주소에 붙는다. 사설 네트워크의 VM을 밖에 내놓으려는 테넌트와 관리자가 API·CLI·웹·선언형 문서로 쓴다.

## Requirements

### Requirement: 만들기와 바꾸기는 모든 노드가 기능을 알리고 SDN이 준비된 때에만 받는다

API는 `POST /floating-ips`와 `PATCH /floating-ips/{key}`를 모든 노드가 기능 `sdn-routing`을 알리고 SDN이 준비된 때에만 받아야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `sdn-routing`을 알리지 않는 노드가 있다
- **WHEN** `{"spec": {"network": "ext"}}`로 `POST /floating-ips`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: SDN을 세우지 않았다

- **GIVEN** 모든 노드가 `sdn-routing`을 알리지만 SDN이 없다
- **WHEN** 유동 IP를 만들거나 바꾼다
- **THEN** 409 `sdn_not_ready`다
- **AND** `GET /floating-ips`와 `DELETE /floating-ips/{key}`는 이 까닭으로 거절되지 않는다

### Requirement: 만들기는 폴더와 공급자 네트워크의 권한을 함께 요구한다

API는 넣을 폴더(없으면 루트)의 `network.config`와 그 공급자 네트워크의 `network.assign`이 모두 있는 `POST /floating-ips`만 받아야 한다(SHALL).

#### Scenario: 외부 네트워크를 쓸 권한이 없다

- **GIVEN** 사용자가 폴더 `/teamA`의 `network.config`와 `ext`의 `system.read`만 갖는다
- **WHEN** `/teamA`에 `ext`의 유동 IP를 만든다
- **THEN** 403이고 유동 IP는 생기지 않는다

#### Scenario: 외부 네트워크나 폴더를 볼 수 없다

- **GIVEN** 사용자가 `/teamA`의 `network.config`를 갖지만 `ext`는 읽을 수 없다
- **WHEN** `/teamA`에 `ext`의 유동 IP를 만든다
- **THEN** 404다(읽을 수 없는 폴더에 만들어도 404이고, 없는 네트워크를 주면 400이다)

### Requirement: 유동 IP는 공급자 네트워크의 IPv4 주소다

API는 네트워크가 없거나 공급자 네트워크가 아니거나 IPv4 서브넷이 없거나 준 주소가 IPv4가 아닌 만들기를 400으로 거절해야 한다(SHALL).

#### Scenario: 오버레이 네트워크를 준다

- **GIVEN** `t1`이 오버레이 SDN 네트워크다
- **WHEN** `network`를 `t1`로 유동 IP를 만든다
- **THEN** 400이다

#### Scenario: IPv6 주소를 준다

- **WHEN** `ext`에 `address`를 `2001:db8::5`로 유동 IP를 만든다
- **THEN** 400이다

#### Scenario: 긴 설명

- **WHEN** 201자인 `description`을 준다
- **THEN** 400이다(상한은 200자)

### Requirement: 주소를 주지 않으면 유동 IP 범위의 가장 낮은 빈 주소를 준다

API는 `address`가 없는 만들기에 IPv4 서브넷의 `floating_pools`(없으면 할당 범위)에서 예약이 아니고 라우터·유동 IP·부하 분산기·템플릿 아닌 VM의
NIC·끝나지 않은 네트워크 옮기기가 잡지 않은 가장 낮은 주소를 정하고, 빈 주소가 없으면 409 `ip_exhausted`로 거절해야 한다(SHALL).

#### Scenario: 다음 빈 주소

- **GIVEN** `ext`의 `floating_pools`가 `203.0.113.100`~`203.0.113.102`이고 라우터가 `203.0.113.100`을 쓴다
- **WHEN** 주소 없이 유동 IP를 만든다
- **THEN** 201이고 `spec.address`는 `203.0.113.101`이다

#### Scenario: 범위를 따로 두지 않은 서브넷

- **GIVEN** `floating_pools`도 할당 범위도 없는 `203.0.113.0/24`의 게이트웨이가 `203.0.113.1`이고 아무도 주소를 쓰지 않는다
- **WHEN** 주소 없이 유동 IP를 만든다
- **THEN** `spec.address`는 게이트웨이를 건너뛴 `203.0.113.2`다

#### Scenario: 범위를 다 썼다

- **GIVEN** 세 주소가 모두 쓰인다
- **WHEN** 주소 없이 유동 IP를 만든다
- **THEN** 409 `ip_exhausted`다

#### Scenario: 고른 주소를 다른 요청이 먼저 가져간다

- **WHEN** API가 고른 주소가 쓸 때마다 이미 잡혀 있다
- **THEN** 처음을 넣어 모두 5번 고르고, 그래도 안 되면 409 `ip_in_use`다

### Requirement: 유동 IP 범위 밖의 주소는 클러스터 관리자만 고른다

API는 준 `address`가 서브넷 안의 예약이 아닌 빈 주소이고, 루트 `cluster.admin`이 없는 사용자면 `floating_pools`(없으면 할당 범위) 안일 때만 받아야 한다(SHALL).

#### Scenario: 테넌트가 범위 밖을 고른다

- **GIVEN** 사용자에게 루트 `cluster.admin`이 없고 `floating_pools`는 `203.0.113.100`부터다
- **WHEN** `address`를 `203.0.113.53`으로 만든다
- **THEN** 400이고 메시지는 `only a cluster administrator`를 담는다

#### Scenario: 관리자가 범위 밖을 고른다

- **WHEN** 관리자가 같은 주소로 만든다
- **THEN** 201이다

#### Scenario: 관리자도 고를 수 없는 주소

- **WHEN** 관리자가 서브넷 밖의 주소나 게이트웨이 주소로 만든다
- **THEN** 400이다

#### Scenario: 이미 쓰는 주소

- **GIVEN** 라우터가 `203.0.113.100`을 쓴다
- **WHEN** 그 주소로 만든다
- **THEN** 409 `ip_in_use`이고 다른 주소를 대신 고르지 않는다

### Requirement: 이름을 주지 않으면 주소에서 만든다

API는 `name`이 없는 만들기에 주소의 점을 `-`로 바꾼 이름을 붙여야 한다(SHALL).

#### Scenario: 이름 없는 만들기

- **WHEN** 이름 없이 만들어 `203.0.113.101`을 받는다
- **THEN** `name`은 `203-0-113-101`이다

#### Scenario: 이름을 준다

- **WHEN** 이름 규칙에 맞지 않거나 id 꼴인 `name`을 준다
- **THEN** 400이다
- **AND** 다른 유동 IP가 쓰는 `name`이면 409 `name_taken`이다

### Requirement: 외부로 라우팅되는 NIC에만 붙인다

API는 대상 NIC의 네트워크가 유동 IP의 네트워크를 외부로 가진 라우터의 인터페이스이고 NIC에 그 네트워크의 IPv4 주소가 있을 때만 붙이고, 아니면
409 `fip_not_routable`로 까닭과 함께 거절해야 한다(SHALL).

#### Scenario: 라우터가 없는 네트워크의 NIC

- **GIVEN** VM `web`의 둘째 NIC가 어느 라우터에도 이어지지 않은 `t2`에 있다
- **WHEN** 그 NIC를 `target`으로 유동 IP를 만든다
- **THEN** 409 `fip_not_routable`이다

#### Scenario: 템플릿, 없는 NIC, IPv4가 없는 NIC

- **WHEN** 템플릿이나, VM에 없는 MAC이나, 그 네트워크의 IPv4 주소가 없는 NIC를 `target`으로 준다
- **THEN** 409 `fip_not_routable`이다

#### Scenario: 없는 VM

- **WHEN** `target.vm`이 없는 VM의 id다
- **THEN** 400이다

### Requirement: NIC 하나에 유동 IP는 하나다

클러스터는 이미 유동 IP가 붙은 NIC에 다른 유동 IP를 붙이는 쓰기를 409 `fip_in_use`로 거절해야 한다(SHALL).

#### Scenario: 둘째 유동 IP

- **GIVEN** `web`의 첫 NIC에 `203.0.113.101`이 붙어 있다
- **WHEN** 같은 NIC를 `target`으로 다른 유동 IP를 만든다
- **THEN** 409 `fip_in_use`다

#### Scenario: 붙어 있는 유동 IP를 볼 수 없다

- **GIVEN** 그 NIC에 붙은 유동 IP를 사용자가 읽을 수 없다
- **WHEN** 같은 NIC에 다른 유동 IP를 붙인다
- **THEN** 409 `fip_in_use`이고 메시지는 이름 대신 `1 floating IP(s) you cannot see`를 담는다

#### Scenario: 두 노드가 동시에 붙인다

- **WHEN** 두 API 노드가 같은 NIC에 서로 다른 유동 IP를 동시에 붙인다
- **THEN** 상태 머신이 커밋 순서대로 보아 하나만 받고, 다른 하나는 409 `fip_in_use`다

### Requirement: 붙이려면 대상 VM의 설정 권한이 있어야 한다

API는 유동 IP를 만들거나 바꿀 때 새로 붙이는 VM에 `vm.config`를 요구하고, 사용자가 그 VM을 볼 수 없으면 요청에 담긴 VM id로 404를 돌려주어야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 VM

- **GIVEN** 사용자가 유동 IP의 `network.config`와 VM `web`의 `system.read`만 갖는다
- **WHEN** `PATCH /floating-ips/{key}`로 `web`의 NIC에 붙인다
- **THEN** 403이고 유동 IP는 그대로다

#### Scenario: 볼 수 없는 VM

- **WHEN** 읽을 수 없는 VM의 id와 NIC의 MAC 주소를 `target`으로 준다
- **THEN** 404 `not_found`이고 유동 IP는 그대로다
- **AND** `message`에는 요청한 VM id가 들어가고 VM의 저장된 이름은 들어가지 않는다

### Requirement: 바꾸기는 대상과 설명만 바꾼다

API는 `PATCH /floating-ips/{key}`에서 `target`(`null`이면 떼기)과 `description`(빈 글이면 지우기)만 받고 주지 않은 칸은 그대로 두어야 한다(SHALL).

#### Scenario: 다른 VM으로 바꿔 붙인다

- **WHEN** 붙어 있는 유동 IP에 라우팅되는 다른 NIC를 `target`으로 보낸다
- **THEN** 200이고 `address`와 `name`은 그대로다

#### Scenario: 대상은 그대로 두고 설명만 바꾼다

- **GIVEN** 길이 끊긴 유동 IP가 VM `web`에 붙어 있고 사용자는 유동 IP의 `network.config`만 갖는다
- **WHEN** `{"description": "x"}`를 보내거나 지금과 같은 `target`을 함께 보낸다
- **THEN** 200이다. 대상이 바뀌지 않으면 `web`의 `vm.config`와 붙일 수 있는지를 다시 보지 않는다

#### Scenario: 주소나 폴더를 바꾸려 한다

- **WHEN** 본문에 `address`, `network`, `folder` 가운데 하나를 담는다
- **THEN** 400이다

### Requirement: 붙은 VM의 주인은 떼기만 할 수 있다

API는 유동 IP의 `network.config`가 없는 사용자에게는 지금 붙은 VM의 `vm.config`가 있고 본문이 `{"target": null}`뿐인 바꾸기만 받아야 한다(SHALL).

#### Scenario: 읽을 수 없는 유동 IP를 뗀다

- **GIVEN** `bob`이 VM `web`의 `vm.config`만 갖고 `web`에 붙은 유동 IP `f1`은 읽을 수 없다
- **WHEN** `{"target": null}`로 `PATCH /floating-ips/f1`을 부른다
- **THEN** 200이고 `spec.target`이 없다
- **AND** 같은 요청을 다시 보내면 더는 붙은 VM의 주인이 아니므로 404다

#### Scenario: 설명을 바꾸려 한다

- **WHEN** `bob`이 떼기 전에 `{"description": "x"}`를 보낸다
- **THEN** 404다(유동 IP를 읽을 수 있으면 403이다)

### Requirement: 리비전을 준 쓰기는 그 리비전에만 한다

API는 `If-Match`가 있는 바꾸기와 지우기를 유동 IP의 리비전이 같을 때만 하고, 없는 바꾸기는 그새 바뀌었으면 다시 읽어 해야 한다(SHALL).

#### Scenario: 낡은 리비전

- **GIVEN** 화면을 연 뒤 다른 사용자가 유동 IP를 붙였다
- **WHEN** 앞서 읽은 리비전을 `If-Match`로 주어 지운다
- **THEN** 412 `revision_mismatch`이고 유동 IP는 남는다

#### Scenario: 계속 바뀐다

- **WHEN** `If-Match` 없는 바꾸기가 10번 모두 리비전 어긋남을 만난다
- **THEN** 409 `busy`다

### Requirement: 붙어 있는 유동 IP도 지울 수 있다

API는 유동 IP의 `network.config`가 있는 `DELETE /floating-ips/{key}`를 붙어 있는지와 상관없이 받아 주소를 놓아야 한다(SHALL).

#### Scenario: 붙은 것을 지운다

- **GIVEN** `web`의 NIC에 유동 IP가 붙어 있다
- **WHEN** 그 유동 IP를 지운다
- **THEN** 204이고, 같은 주소를 다음 만들기가 받을 수 있다

### Requirement: VM을 지우면 유동 IP는 떨어져 남는다

API는 `DELETE /vms/{key}`로 VM을 지우거나 라이브 복원을 취소해 VM을 지운 뒤 그 VM에 붙은 유동 IP의 `target`을 지우고 유동 IP는 남겨야 한다(SHALL).

#### Scenario: 붙은 VM을 지운다

- **GIVEN** 꺼진 VM `web`에 유동 IP `203-0-113-101`이 붙어 있다
- **WHEN** `web`을 지운다
- **THEN** 유동 IP에 `spec.target`이 없고 `state.kind`는 `unattached`다

#### Scenario: 떼는 쓰기가 실패한다

- **WHEN** VM은 지웠지만 유동 IP를 떼는 쓰기가 실패한다
- **THEN** VM 지우기는 그대로 204이고, 유동 IP의 `state`는 `unrouted`, 까닭은 `the VM no longer exists`다

### Requirement: 보기는 지금 모양을 네 가지로 알린다

API는 `GET /floating-ips`와 `GET /floating-ips/{key}`의 `state.kind`를 붙지 않았으면 `unattached`, NAT를 만들 수 없으면 `unrouted`, 라우터의 BGP가 꺼져 있고 VM이 도는 모든 노드가 외부
physnet을 준비됨으로 알리면 `distributed`, 그 밖에는 `centralized`로 주어야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 게이트웨이 후보가 있고 유동 IP가 꺼진 VM `web`에 붙어 있다
- **WHEN** 유동 IP를 읽는다
- **THEN** `state`는 `centralized`이고 까닭은 `the VM is not running`이며 `vm_name`은 `web`이다

#### Scenario: 게이트웨이 후보가 없다

- **GIVEN** physnet `ext`를 준비한 게이트웨이 노드가 없다
- **WHEN** 붙은 유동 IP를 읽는다
- **THEN** `state`는 `unrouted`이고 까닭은 `no gateway node has physnet ext ready`다

#### Scenario: 도는 노드에 physnet이 없다

- **GIVEN** VM이 physnet `ext`가 준비되지 않은 `n3`에서 돌고 게이트웨이 후보는 있다
- **WHEN** 유동 IP를 읽는다
- **THEN** `state`는 `centralized`이고 까닭은 `node n3 does not have physnet ext ready`다

#### Scenario: 붙은 NIC를 VM에서 뺐다

- **GIVEN** VM `web`에서 유동 IP가 붙은 NIC를 뺐다
- **WHEN** 유동 IP를 읽는다
- **THEN** `spec.target`은 그대로이고 `state`는 `unrouted`, 까닭은 `VM "web" has no NIC with MAC <MAC>`이다

#### Scenario: 마이그레이션 중

- **GIVEN** VM이 `n1`에서 `n5`로 옮겨 가는 중이고 두 노드 모두 physnet이 준비됐다
- **WHEN** 유동 IP를 읽는다
- **THEN** `state`는 `distributed`이고 `node`는 두 노드의 이름을 쉼표로 이은 글이다

#### Scenario: BGP를 켠 라우터

- **WHEN** 게이트웨이 후보가 있고 BGP를 쓰는 라우터로 이어진 유동 IP를 읽는다
- **THEN** VM 노드의 physnet이 준비됐어도 `state.kind`는 `centralized`이고 까닭은 `the router uses BGP`다

### Requirement: 볼 수 없는 VM과 노드의 이름은 상태에 넣지 않는다

API는 붙은 VM의 `system.read`가 없는 사용자에게는 `vm_name`과 까닭의 VM 이름을, 루트 `cluster.read`가 없는 사용자에게는 노드 이름을 빼고 주어야 한다(SHALL).

#### Scenario: 다른 폴더의 VM

- **GIVEN** 사용자가 유동 IP는 읽지만 붙은 VM `secret-db`는 읽을 수 없고, `secret-db`에는 대상 MAC의 NIC가 없다
- **WHEN** 그 유동 IP를 읽는다
- **THEN** `vm_name`이 없고 까닭은 `the target VM has no NIC with MAC <MAC>`이다

#### Scenario: 노드를 볼 수 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 분산된 유동 IP를 읽는다
- **THEN** `state.kind`는 `distributed`이고 `node`는 빈 글이다
- **AND** 도는 노드에 physnet이 없어 `centralized`면 까닭은 `a node of the VM does not have physnet ext ready`다

### Requirement: 목록은 읽을 수 있는 유동 IP만 이름 차례로 준다

API는 `GET /floating-ips`에서 부른 사용자가 `system.read`를 가진 유동 IP만 이름 차례로 주어야 한다(SHALL).

#### Scenario: 테넌트의 목록

- **GIVEN** `/teamA`에 `f-a`가, 루트에 `f-admin`이 있고 사용자는 `/teamA`만 읽는다
- **WHEN** 목록을 부른다
- **THEN** 200이고 `items`에는 `f-a`만 있다

### Requirement: 리더는 라우팅되는 유동 IP만 OVN의 1:1 NAT로 옮긴다

리더는 게이트웨이 후보가 있는 라우터로 라우팅되는 유동 IP마다 `dnat_and_snat` 행 하나를 두고, 라우터의 BGP가 꺼져 있고 VM이 도는 모든 노드가 외부 physnet을 준비됨으로 알릴 때만
그 행에 NIC의 논리 포트와 MAC을 적어 분산시켜야 한다(SHALL).

#### Scenario: 도는 노드에 physnet이 있다

- **GIVEN** VM `a`가 physnet `ext`가 준비된 `n1`에서 돈다
- **WHEN** 리더가 OVN을 맞춘다
- **THEN** 행의 바깥 주소는 유동 IP, 안쪽 주소는 NIC의 IPv4이고 `external_mac`은 NIC의 MAC이다

#### Scenario: 꺼졌거나 physnet이 없는 노드가 끼어 있다

- **WHEN** VM이 꺼졌거나, 도는 노드나 옮겨 갈 노드에 physnet이 없다
- **THEN** 행은 있지만 논리 포트와 MAC이 비어 게이트웨이 노드가 NAT를 맡는다

#### Scenario: 라우팅되지 않는다

- **WHEN** 유동 IP가 붙지 않았거나, NIC가 없거나, NIC의 네트워크가 그 라우터의 인터페이스가 아니다
- **THEN** 행을 두지 않는다

#### Scenario: BGP가 경로를 배운다

- **WHEN** 게이트웨이가 있고 분산할 수 있던 라우터에 BGP를 켠다
- **THEN** `dnat_and_snat` 행의 `logical_port`를 비워 게이트웨이에서 처리한다

### Requirement: 유동 IP를 바꾸는 요청은 주소와 대상을 감사에 남긴다

API는 `/floating-ips` 요청으로 한 만들기·붙이기·떼기·지우기마다 이름과 주소나 대상을 담은 감사 설명을 남기고, 만들 때 유동 IP 범위 밖의 주소면
`admin override`를 붙여야 한다(SHALL).

#### Scenario: 관리자가 범위 밖 주소로 만들어 붙인다

- **WHEN** 관리자가 `fq`를 `203.0.113.53`으로 만들어 VM `q`에 붙인다
- **THEN** 설명은 `fip create fq --network ext --ip 203.0.113.53 admin override --attach q/<MAC>`이다

#### Scenario: 붙이기·떼기·지우기

- **WHEN** 유동 IP를 붙이고, 떼고, 지운다
- **THEN** 설명은 차례로 `fip attach <이름> <VM>/<MAC>`, `fip detach <이름> (<주소>)`, `fip delete <이름> (<주소>)`다

#### Scenario: 대상이 바뀌지 않는다

- **WHEN** 설명만 바꾸거나, 지금 대상을 다시 보내거나, 붙지 않은 유동 IP를 뗀다
- **THEN** 설명은 `fip update <이름>`이고 주소와 대상은 없다

#### Scenario: 유동 IP 요청이 아닌 길로 바뀐다

- **WHEN** 선언형 적용으로 유동 IP를 만들거나 바꾸거나 지우고, 또는 VM을 지워 유동 IP가 떨어진다
- **THEN** 위의 `fip …` 설명은 남지 않는다

### Requirement: CLI는 NIC를 순번이나 MAC으로 가리킨다

CLI는 `fip attach`와 `fip create`의 `--attach`에서 `VM[:NIC]`의 NIC를 0부터 세는 순번이나 MAC으로 받고, 없으면 첫 NIC로 풀어야 한다(SHALL).

#### Scenario: 순번과 MAC

- **GIVEN** VM `web`에 NIC가 둘 있다
- **WHEN** `web:1`이나 둘째 NIC의 MAC을 적는다
- **THEN** 둘 다 둘째 NIC의 MAC으로 풀린다
- **AND** `web:2`는 VM을 읽은 뒤 `has no NIC 2` 오류로 끝나고, 유동 IP를 만들거나 바꾸는 요청은 보내지 않는다

#### Scenario: 만들기

- **WHEN** `fip create --network ext --ip 203.0.113.120 --name web --folder /teamA --attach web:0`을 쓴다
- **THEN** 폴더 경로는 id로, `web:0`은 첫 NIC의 MAC으로 풀어 보내고 `floating IP web created (203.0.113.120)`을 찍는다

#### Scenario: 나머지 명령

- **WHEN** `fip` 아래의 `fip list`, `fip get`, `fip detach`, `fip delete`를 쓴다
- **THEN** 목록과 보기의 STATE 칸은 `distributed <노드>`, `centralized`, `unrouted`, `unattached` 가운데 하나다
- **AND** VM 칸은 `web/<MAC>`이고, VM을 볼 수 없으면 이름 자리에 VM의 id를 적는다
- **AND** `fip get`은 `centralized`와 `unrouted`일 때만 `<상태>: <까닭>` 줄을 더 적는다
- **AND** `fip detach`는 `{"target": null}`을 보낸다

### Requirement: 웹은 붙일 수 없는 인터페이스를 까닭과 함께 막는다

웹 화면은 `/floating-ips`의 붙이기와 만들기에서 오버레이 SDN 인터페이스만 보이고, 템플릿이거나, 외부로 나가는 라우터에 없거나, IPv4가 없거나, 다른 유동 IP가 붙었거나,
VM의 `vm.config`가 없는 것은 까닭을 붙여 고를 수 없게 해야 한다(SHALL).

#### Scenario: 막힌 인터페이스

- **GIVEN** `t1`만 `ext`로 나가는 라우터에 있고 `db`의 NIC에는 `203.0.113.120`이 붙어 있다
- **WHEN** 다른 유동 IP의 붙이기를 연다
- **THEN** `web #1 (t1)`은 고를 수 있고, `web #2`는 `t2 is not on a router to ext`, `db #1`은 `has 203.0.113.120`으로 막힌다

#### Scenario: 볼 수 없는 라우터 뒤의 인터페이스

- **GIVEN** 라우터는 볼 수 없지만 서버의 `routed`가 `t1`의 외부를 `ext`로 알린다
- **WHEN** 붙이기를 연다
- **THEN** `t1`의 인터페이스를 고를 수 있고, 공급자 네트워크에 곧바로 붙은 인터페이스는 보이지 않는다

### Requirement: 웹의 만들기 카드는 빈 주소를 미리 채운다

웹 화면은 유동 IP 만들기 카드에 화면이 아는 유동 IP와 라우터 외부 주소를 뺀 `floating_pools`의 첫 주소를 채우고, 채울 주소가 없거나 사용자가 비우면
주소 없이 보내야 한다(SHALL).

#### Scenario: 자동으로 채운 주소

- **GIVEN** `203.0.113.100`은 라우터가, `203.0.113.101`은 유동 IP가 쓴다
- **WHEN** 만들기 카드를 열어 Enter를 누른다
- **THEN** 요청의 `spec.address`는 `203.0.113.102`다
- **AND** 주소를 비우고 만들면 본문은 `{"spec": {"network": "ext"}}`다

#### Scenario: 채울 주소가 없다

- **GIVEN** 외부 네트워크의 서브넷에 `floating_pools`가 없거나, 화면이 아는 주소로 그 범위가 다 찼다
- **WHEN** 만들기 카드를 연다
- **THEN** 주소 칸은 비어 있고, 그대로 만들면 서버가 주소를 고른다

#### Scenario: 외부 네트워크를 고른다

- **WHEN** 카드에서 외부 네트워크를 바꾼다
- **THEN** 고를 수 있는 것은 `network.assign`이 있는 공급자 네트워크뿐이고, 고른 인터페이스는 비워지며, 사람이 고치지 않은 주소는 새 네트워크의 것으로 바뀐다

### Requirement: 웹 목록은 붙은 곳과 상태를 보이고 읽은 리비전으로만 바꾼다

웹 화면은 `/floating-ips`의 줄마다 주소·네트워크·붙은 VM·상태를 까닭과 함께 보이고, 붙이기·떼기·지우기를 그 유동 IP의 `network.config`가 있는 줄에만 두어 읽은
리비전을 `If-Match`로 보내야 한다(SHALL).

#### Scenario: 목록의 줄

- **GIVEN** 유동 IP 셋이 `node-a`에서 도는 `web`, 꺼진 `db`, 볼 수 없는 VM에 붙어 있다
- **WHEN** 목록을 연다
- **THEN** `web`은 VM 상세로 가는 링크이고 상태는 "분산 · node-a", `db`의 상태는 "중앙"과 화면 말로 옮긴 까닭이다
- **AND** 볼 수 없는 VM은 이름 대신 "볼 수 없는 VM"과 MAC으로 보인다

#### Scenario: 줄의 동작

- **WHEN** 사용자가 그 유동 IP의 `network.config`를 갖는다
- **THEN** 줄의 주 동작은 붙어 있으면 떼기, 아니면 붙이기이고 메뉴에 지우기가 있다
- **AND** `network.config`가 없으면 셋 다 없고, 권한 서랍은 `permission.modify`가 있을 때만 나온다

#### Scenario: 확인을 연 사이 바뀐다

- **GIVEN** 지우기 확인을 연 뒤 다른 사용자가 그 유동 IP를 붙였다
- **WHEN** 확인을 누른다
- **THEN** 읽은 리비전을 `If-Match`로 보내므로 412이고 유동 IP는 남는다
- **AND** 이미 붙어 있는 것을 지울 때의 확인 글은 밖에서 들어오던 길이 사라진다고 알린다

#### Scenario: SDN이 준비되지 않았다

- **GIVEN** 사용자가 SDN 상태를 읽을 수 있고 SDN이 준비되지 않았다
- **WHEN** 화면을 연다
- **THEN** 만들기 단추가 막히고 먼저 SDN을 설정하라는 안내가 보인다

### Requirement: 웹의 VM 상세는 NIC의 유동 IP를 보이고 뗄 수 있게 한다

웹 화면은 오버레이 SDN NIC가 있는 VM의 하드웨어 탭에 NIC마다 붙은 유동 IP를 `/floating-ips`로 가는 링크로 보이고, VM의 `vm.config`나 그 유동 IP의
`network.config`가 있으면 떼기 단추를 주어야 한다(SHALL).

#### Scenario: VM 주인이 뗀다

- **GIVEN** 사용자가 `web`의 `vm.config`를 갖고 유동 IP의 `network.config`는 없다
- **WHEN** `web`의 하드웨어 탭에서 `203.0.113.120`의 떼기를 눌러 확인한다
- **THEN** 읽은 리비전을 `If-Match`로 하여 `{"target": null}`을 보낸다

#### Scenario: 보일 유동 IP가 없다

- **WHEN** NIC에 유동 IP가 붙지 않았거나, 붙은 유동 IP를 사용자가 읽을 수 없다
- **THEN** 그 칸은 `—`이고 떼기 단추가 없다
- **AND** 오버레이 SDN NIC가 하나도 없는 VM에는 유동 IP 칸이 없고 목록도 읽지 않는다

### Requirement: 선언형 문서는 VM을 이름으로 적고 대상과 설명만 바꾼다

API는 종류 `FloatingIp`의 문서에서 `target.vm`을 VM 이름으로 읽고, 문서에 없는 주소는 지금 값을 두며, 있는 유동 IP에서는 `target`과 `description`만
바꿔야 한다(SHALL).

#### Scenario: 주소를 적지 않은 문서

- **GIVEN** 주소 없는 문서로 만들어 `203.0.113.101`을 받았다
- **WHEN** 같은 문서를 다시 적용한다
- **THEN** 주소는 그대로이고 바뀌는 것이 없다

#### Scenario: 네트워크나 주소를 바꾼다

- **WHEN** 있는 유동 IP의 문서에서 `network`나 `address`를 다른 값으로 적는다
- **THEN** 계획은 문제 `immutable`로 막히고 유동 IP는 그대로다

#### Scenario: 적었던 칸을 뺀다

- **GIVEN** 앞 선언에 `target`과 `description`이 있었다
- **WHEN** 문서에서 둘을 빼고 적용한다
- **THEN** 유동 IP는 떨어지고 설명은 지워진다

#### Scenario: VM의 주인이 적용한다

- **GIVEN** 사용자가 붙은 VM의 `vm.config`만 갖고 유동 IP의 `network.config`는 없다
- **WHEN** `target`을 뺀 문서를 적용한다
- **THEN** 계획이 막힌다(떼기만 하는 요청의 예외는 `PATCH /floating-ips/{key}`에만 있다)

#### Scenario: Terraform

- **WHEN** Terraform `orbivisor_floating_ip`의 `network`를 바꿔 적용한다
- **THEN** 유동 IP를 지우고 다시 만든다. `target`과 `description`은 그 자리에서 고친다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 만들기와 바꾸기는 모든 노드가 기능을 알리고 SDN이 준비된 때에만 받는다 | `crates/orbivisor-api/src/routing.rs::require_routing` | `crates/orbivisor-api/tests/sdn_routing.rs::routing_needs_every_node_and_a_ready_sdn` | 시험 |
| 만들기는 폴더와 공급자 네트워크의 권한을 함께 요구한다 | `crates/orbivisor-api/src/routing.rs::create_floating_ip` `crates/orbivisor-api/src/authz/mod.rs::require_networks` | — | 코드 |
| 유동 IP는 공급자 네트워크의 IPv4 주소다 | `crates/orbivisor-api/src/routing.rs::create_floating_ip` `crates/orbivisor-types/src/floating_ip.rs::validate` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-types/src/floating_ip.rs::storage_format_round_trips_and_validates` | 시험 |
| 주소를 주지 않으면 유동 IP 범위의 가장 낮은 빈 주소를 준다 | `crates/orbivisor-api/src/routing.rs::pick_address` `crates/orbivisor-types/src/ipam.rs::allocate_from` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-types/src/ipam.rs::floating_pools_are_kept_for_routers_and_floating_ips` | 시험 |
| 유동 IP 범위 밖의 주소는 클러스터 관리자만 고른다 | `crates/orbivisor-api/src/routing.rs::pick_address` `crates/orbivisor-types/src/ipam.rs::in_floating_range` | `crates/orbivisor-api/tests/sdn_routing.rs::review1_router_interfaces_and_chosen_addresses` `crates/orbivisor-types/src/ipam.rs::floating_range_is_the_floating_pools_else_the_pools` | 시험 |
| 이름을 주지 않으면 주소에서 만든다 | `crates/orbivisor-api/src/routing.rs::create_floating_ip` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 외부로 라우팅되는 NIC에만 붙인다 | `crates/orbivisor-api/src/routing.rs::routable` `crates/orbivisor-api/src/routing.rs::check_target` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| NIC 하나에 유동 IP는 하나다 | `crates/orbivisor-api/src/routing.rs::check_target` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisor-cluster/src/exclusive.rs::extracts_routing_values` | 시험 |
| 붙이려면 대상 VM의 설정 권한이 있어야 한다 | `crates/orbivisor-api/src/routing.rs::check_target` `crates/orbivisor-api/src/authz/mod.rs::require_keyed` | — | 코드 |
| 바꾸기는 대상과 설명만 바꾼다 | `crates/orbivisor-api/src/routing.rs::FloatingIpPatch` `crates/orbivisor-api/src/routing.rs::patch_floating_ip` | — | 코드 |
| 붙은 VM의 주인은 떼기만 할 수 있다 | `crates/orbivisor-api/src/routing.rs::check_fip_patch` | `crates/orbivisor-api/tests/sdn_services.rs::vm_owners_detach_floating_ips` | 시험 |
| 리비전을 준 쓰기는 그 리비전에만 한다 | `crates/orbivisor-api/src/routing.rs::patch_floating_ip` `crates/orbivisor-api/src/routing.rs::delete_floating_ip` | — | 코드 |
| 붙어 있는 유동 IP도 지울 수 있다 | `crates/orbivisor-api/src/routing.rs::delete_floating_ip` | `crates/orbivisord/tests/sdn_multinode.rs::security_group_section` | 시험 |
| VM을 지우면 유동 IP는 떨어져 남는다 | `crates/orbivisor-api/src/routing.rs::detach_vm` `crates/orbivisor-api/src/vms.rs::delete_vm` `crates/orbivisor-api/src/tasks/live_restore.rs::cancel` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` | 시험 |
| 보기는 지금 모양을 네 가지로 알린다 | `crates/orbivisor-api/src/routing.rs::fip_state` `crates/orbivisor-api/src/routing.rs::routable` `crates/orbivisor-api/src/routing.rs::routed_by_bgp` | `crates/orbivisor-api/tests/sdn_routing.rs::provider_networks_routers_and_floating_ips` `crates/orbivisord/tests/sdn_multinode.rs::routing_section` | 시험 |
| 볼 수 없는 VM과 노드의 이름은 상태에 넣지 않는다 | `crates/orbivisor-api/src/routing.rs::fip_state` `crates/orbivisor-api/src/routing.rs::fip_view` | `crates/orbivisor-api/src/routing.rs::fip_reasons_hide_unreadable_vm_names` | 시험 |
| 목록은 읽을 수 있는 유동 IP만 이름 차례로 준다 | `crates/orbivisor-api/src/routing.rs::list_floating_ips` `crates/orbivisor-api/src/authz/mod.rs::filter` | — | 코드 |
| 리더는 라우팅되는 유동 IP만 OVN의 1:1 NAT로 옮긴다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::router_nat` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::floating_ips_are_distributed_only_when_every_bound_node_has_the_physnet` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::router_rows_reach_the_nb_and_follow_changes` `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_bgp_router_gets_a_vrf_and_a_redirect_port` | 시험 |
| 유동 IP를 바꾸는 요청은 주소와 대상을 감사에 남긴다 | `crates/orbivisor-api/src/routing.rs::create_floating_ip` `crates/orbivisor-api/src/routing.rs::patch_floating_ip` `crates/orbivisor-api/src/routing.rs::delete_floating_ip` | `crates/orbivisor-api/tests/sdn_routing.rs::review2_provider_nics_router_owners_and_gateway_bridges` | 시험 |
| CLI는 NIC를 순번이나 MAC으로 가리킨다 | `crates/orbivisorctl/src/routing.rs::fip_target` `crates/orbivisorctl/src/routing.rs::pick_nic` `crates/orbivisorctl/src/routing.rs::fip` | `crates/orbivisorctl/src/routing.rs::nics_are_picked_by_index_or_mac` | 시험 |
| 웹은 붙일 수 없는 인터페이스를 까닭과 함께 막는다 | `web/src/routing/routing.ts::nicChoices` `web/src/routing/fipNics.tsx::useNicChoices` | `web/src/routing/FloatingIpsPage.test.tsx` `web/src/routing/routing.test.ts` | 시험 |
| 웹의 만들기 카드는 빈 주소를 미리 채운다 | `web/src/routing/create/FipQuick.tsx::freeAddress` `web/src/routing/create/FipQuick.tsx::fipRequest` | `web/src/routing/FloatingIpsPage.test.tsx` | 시험 |
| 웹 목록은 붙은 곳과 상태를 보이고 읽은 리비전으로만 바꾼다 | `web/src/routing/FloatingIpsPage.tsx::FloatingIpsPage` `web/src/routing/routing.ts::serverText` | `web/src/routing/FloatingIpsPage.test.tsx` | 시험 |
| 웹의 VM 상세는 NIC의 유동 IP를 보이고 뗄 수 있게 한다 | `web/src/vms/detail/HardwareTab.tsx::NicFip` `web/src/routing/routing.ts::fipOn` | `web/src/sdn/vmNics.test.tsx` | 시험 |
| 선언형 문서는 VM을 이름으로 적고 대상과 설명만 바꾼다 | `crates/orbivisor-api/src/declarative/kinds/floating_ip.rs::FipAdapter` `crates/orbivisor-api/src/declarative/kinds/router.rs::patch_body` `terraform/internal/resources/kinds.go` | — | 코드 |

## 확인 메모

- **이번 반영**: 계획 184에서 BGP 라우터를 지나는 유동 IP의 중앙 NAT와 상태 설명이 바뀌었다.
- **계보**:
  - 계획 66 설계 `docs/superpowers/specs/2026-11-20-sdn-ovn-plan66-design.md` §9.5·§12·§13이 리소스, 붙일 수 있는 NIC, 분산·중앙 고르기, 권한을 만들었다.
    §18의 리뷰 1이 범위 밖 주소를 관리자만 고르게 하고 VM과 노드의 이름을 감췄으며(M-4), 리뷰 2가 감사 설명에 이름·주소·`admin override`·`--attach`를 더했다(m-8 — §13의
    예시는 옛 꼴이다). 같은 리뷰의 I-2는 NIC를 빼면 유동 IP의 길이 끊긴다는 것을 알고 둔 동작으로 적었다.
  - 계획 67 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §2·§13·§18이 VM 주인의 떼기와 VM 상세의 떼기 단추를 더했다(계획 66 §12의 떼기 권한을 바꿨다).
  - 만들기 개편 `docs/superpowers/plans/2026-12-06-create-ux.md`의 CX-4가 만들기 대화상자를 빈 주소를 채우는 카드로 바꿨다.
- **문서와 코드의 차이**:
  - 안내서 `docs/guide/network.md` "폴더 권한과 할당량"의 표와 계획 66 설계 §12 — 유동 IP를 지우려면 바깥 네트워크의 `network.assign`도 있어야 한다 — 유동 IP의
    `network.config`만 본다(같은 설계 §18 스테이지 5는 코드와 같다).
  - 안내서 `docs/guide/network.md` "SNAT와 유동 IP"와 `docs/guide/web-ui.md`의 "VM 상세 › 하드웨어" 줄 — 떼기는 유동 IP 보기에서 한다 — VM 상세의 하드웨어 탭에서도 뗀다
    (`web-ui.md`의 계획 67 줄은 맞다).
  - 안내서 `docs/guide/network.md` "SNAT와 유동 IP" — 웹 VM 상세는 유동 IP가 있을 때만 30초마다 다시 읽는다 — 주기가 없다. 오버레이 SDN NIC가 있으면 목록을 읽고 변경
    알림으로 다시 읽는다.
  - 안내서 `docs/guide/web-ui.md`의 SDN 화면 절(`web/src/routing/routing.ts::useFloatingIps`의 주석도) — 네트워크 사건이 오면 유동 IP 상태를 다시 읽는다 — 라우터·유동 IP·VM
    사건에만 다시 읽는다.
  - 안내서 `docs/guide/network.md` "SNAT와 유동 IP" — 분산과 중앙이 바뀌는 때는 VM이 노드를 옮길 때와 노드의 physnet이 바뀔 때뿐이다 — VM을 켜고 끌 때나 BGP를 설정·해제할 때도 바뀐다(D-943). BGP를 켜면 중앙으로 고정된다(꺼진 VM은
    `centralized`이고, 같은 절의 앞 문장도 그렇게 적는다).
  - Terraform `orbivisor_floating_ip`의 `target` 설명(`terraform/docs/resources/floating_ip.md`) — 예가 `{ vm = "web01", nic = 0 }`이다 — 서버의 대상은 `vm`과 `mac`뿐이고
    모르는 칸을 받지 않으며, `nic`을 MAC으로 바꾸는 코드가 없다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - BGP를 켠 라우터의 조회 결과와 까닭. 시험은 NB의 논리 포트가 빠지는 것을 본다.
  - 만들기와 바꾸기는 …준비된 때에만 받는다: "SDN을 세우지 않았다"(라우터 쪽 시험만 있다). 바꾸기의 게이트.
  - 유동 IP는 공급자 네트워크의 IPv4 주소다: "긴 설명"의 HTTP 400(타입 검증만 시험이 있다).
  - 주소를 주지 않으면 …: "고른 주소를 다른 요청이 먼저 가져간다".
  - 유동 IP 범위 밖의 주소는 …: "관리자도 고를 수 없는 주소"(고르는 함수의 시험만 있다), "이미 쓰는 주소"의 코드 `ip_in_use`(409만 단언한다).
  - 이름을 주지 않으면 …: "이름을 준다".
  - 외부로 라우팅되는 NIC에만 붙인다: "템플릿, 없는 NIC, IPv4가 없는 NIC", "없는 VM".
  - NIC 하나에 유동 IP는 하나다: "붙어 있는 유동 IP를 볼 수 없다", "두 노드가 동시에 붙인다"(겹침 키를 뽑는 것만 시험이 있다).
  - 붙어 있는 유동 IP도 지울 수 있다: 놓은 주소를 다음 만들기가 받는 것. 이 시험은 실제 OVN이 있어야 돈다.
  - VM을 지우면 …: "떼는 쓰기가 실패한다", 라이브 복원 취소.
  - 보기는 지금 모양을 네 가지로 알린다: "게이트웨이 후보가 없다", "붙은 NIC를 VM에서 뺐다", "마이그레이션 중"(끝난 뒤의 노드만
    `crates/orbivisord/tests/sdn_multinode.rs::migration_section`이 본다). "꺼진 VM"과 "도는 노드에 physnet이 없다"의 까닭 글.
  - 볼 수 없는 VM과 노드의 이름은 …: `vm_name`이 빠지는 것, "노드를 볼 수 없다".
  - 유동 IP를 바꾸는 요청은 …: "붙이기·떼기·지우기", "대상이 바뀌지 않는다", "유동 IP 요청이 아닌 길로 바뀐다".
  - CLI는 …: "만들기"와 "나머지 명령"의 출력 글(`fip create`·`get`·`detach`·`delete`가 되는 것은 `crates/orbivisord/tests/sdn.rs::routing_section`이, `distributed` 줄의 꼴은 `rows_show_gateways_and_states`가 본다. `fip list`와 `fip attach`는 부르지 않는다),
    `web:2`의 오류 글(오류인 것만 단언한다).
  - 웹은 붙일 수 없는 …: `vm.config`가 없어 막히는 것.
  - 웹의 만들기 카드는 …: "채울 주소가 없다", "외부 네트워크를 고른다".
  - 웹 목록은 …: "줄의 동작"의 권한이 없는 경우와 권한 서랍, 붙은 것을 지울 때의 확인 글, 목록에서 떼기의 `If-Match`, "SDN이 준비되지 않았다".
  - 웹의 VM 상세는 …: 유동 IP를 읽을 수 없는 경우, 칸이 없는 VM.
- **다루지 않는 것**:
  - 게이트웨이 노드의 BGP 세션과 유동 IP 광고 — `router-bgp`.
  - 유동 IP가 붙은 길을 라우터에서 빼지 못하는 것(409 `fip_in_use`), SNAT, 외부 주소 — `sdn-routers`. 게이트웨이 노드와 physnet, 유동 IP가 쓰는 physnet을 바꾸지 못하는 것 —
    `sdn-gateway-nodes`. 유동 IP의 행을 OVN에 맞추는 방식과 차례 — `sdn-chassis`
  - `floating_pools`의 값 규칙, 주소를 한 주인만 쓰는 것, `/networks/{key}/ips`와 IP 맵(대장 `Q-1245`·`Q-1246`·`Q-1251`) — `ipam-dhcp`. 유동 IP가 있는 네트워크 지우기와
    서브넷 빼기 — `networks`
  - 부하 분산기의 바깥 VIP — `load-balancers`. 네트워크 구성도의 유동 IP — `network-topology`. 흐름의 상대로 푸는 것 — `flow-collect`
  - 할당량 `floating_ips` — `folder-quotas`. 폴더 옮기기와 만들기 화면의 폴더 — `folder-members`. 폴더를 주지 않은 만들기의 400 `folder_required` — `effective-permissions`
  - 변경 알림에 `state`·`vm_name`이 없는 것 — `watch-stream`. 인벤토리의 유동 IP 찾기 — `inventory-view`(AI 도구의 찾기도 이 검색을 부른다 — `ai-tools`).
    종류 `FloatingIp`를 받지 않는 AI 제안 — `ai-proposals`. 선언형 적용의 계획·감사 — `declarative-apply`. Terraform 공급자의 공통 동작은 맡은 스펙이 없다. VM 상세의 나머지 — `vm-config`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - `Q-923`에서 유동 IP 대상은 제외했다. `check_target`은 요청한 id로 404를 만든다. 공통 검사를 거치는 예행은 `crates/orbivisor-api/tests/rehearsals.rs::an_id_does_not_give_away_a_hidden_name`으로 확인했고 실제 저장 경로는 코드로 대조했다.
  - 대장 `Q-514`: 다른 클러스터로 옮긴 VM의 유동 IP. VM의 기록만 지우고 떼지 않는 길이 둘 더 있다 — VMware 이전의 전환 되돌리기
    (`crates/orbivisor-api/src/tasks/vmware/cutover.rs::remove_target_vm`)와 다른 클러스터에서 받던 VM의 예약 거두기
    (`crates/orbivisor-api/src/fleet_incoming.rs::remove_records`).
  - 결함 의심: 주소를 고를 때 전환 중인 NIC의 옛 주소를 모른다. 지금 동작 — 공급자 네트워크에 붙은 NIC의 주소를 켜진 채 바꾸면 전환이 끝날 때까지 옛 주소도 겹침 키가
    잡는데, 유동 IP와 라우터 외부 주소를 고르는 셈은 NIC의 지금 주소만 본다. 그 옛 주소가 범위의 가장 낮은 빈 주소로 보이면 다시 고를 때마다 같은 주소를 골라, 주소 없는
    만들기가 전환이 끝날 때까지 409 `ip_in_use`로 막힌다. 의심하는 까닭 — NIC 할당과 부하 분산기의 셈은 옛 주소도 쓰는 것으로 센다. 앵커 —
    `crates/orbivisor-api/src/routing.rs::pick_address`, `crates/orbivisor-api/src/ipam.rs::nic_held`, `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`.
  - 결함 의심: `unrouted`의 까닭이 볼 수 없는 네트워크의 이름을 담는다. 지금 동작 — 붙은 VM을 읽을 수 없는 사용자에게 VM 이름은 가리지만, 라우터에 없거나 IPv4가 없다는
    까닭에는 그 NIC의 네트워크 이름이 그대로 있다. 의심하는 까닭 — 같은 파일의 `routed_networks`는 읽을 수 없는 네트워크의 이름을 빼고, 이 보기도 VM과 노드의 이름은 가린다.
    리뷰 1 M-4는 네트워크 이름을 말하지 않는다. 가까운 줄은 대장 `Q-819`다. 앵커 — `crates/orbivisor-api/src/routing.rs::routable`,
    `crates/orbivisor-api/src/routing.rs::fip_state`.
  - 의문: 주소에서 만든 이름을 다른 유동 IP가 이미 쓰면 이름 없는 만들기가 409 `name_taken`이다. 다시 불러도 같은 빈 주소를 골라 같은 답이고, 이름을 주면 된다. 주소 겹침만
    다시 고른다. 앵커 — `crates/orbivisor-api/src/routing.rs::create_floating_ip`.
  - 의문: 웹의 만들기 카드는 화면이 아는 유동 IP와 라우터 외부 주소만 빼고 주소를 채워 보낸다. 볼 수 없는 유동 IP·라우터, 부하 분산기의 바깥 VIP, 관리자가 범위 안에 둔 VM
    NIC, 끝나지 않은 네트워크 옮기기가 그 주소를 쓰면 409 `ip_in_use`이고, 주소를 준 요청이라 서버가 다시 고르지 않는다. 가까운 줄은 대장 `Q-1246`이다. 앵커 —
    `web/src/routing/create/FipQuick.tsx::freeAddress`.
  - 의문: 웹 목록은 노드 사건에 다시 읽지 않는다. 노드의 physnet 준비나 게이트웨이 후보가 바뀌면 서버의 상태는 바뀌지만 화면의 상태는 다음 사건까지 그대로다. 노드 사건이 잦아
    뺀 것일 수 있다(대장 `Q-818`과 같은 꼴). 앵커 — `web/src/api/live.ts::REFRESH_ON`.
  - 의문: Terraform에서 다시 만들기로 표시된 유동 IP의 칸은 `network`뿐이다. `address`도 서버가 바꾸지 못하므로 바꾸면 교체 대신 `immutable`로 막히는 것으로 보인다(대장
    `Q-1229`와 같은 꼴). 앵커 — `terraform/internal/resources/kinds.go`.
