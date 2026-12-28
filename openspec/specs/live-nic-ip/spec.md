# live-nic-ip

> 기준 main `834cb920` (2026-12-28) · 도메인 network · 계보 계획 128, 177 · 안내서 `docs/guide/network.md#켜진-vm의-주소-바꾸기`

## Purpose

켜진 VM의 NIC 주소를 끄지 않고 바꾼다. 게스트는 한동안 옛 주소를 쓰므로 서버가 옛 주소도 함께 받는 전환을 두고, 게스트가 새 주소를
쓰거나 VM을 다시 켜거나 30분이 지나면 끝낸다. 운영자는 게스트 에이전트를 거쳐 게스트 안에서 새 주소를 다시 올릴 수도 있다.

## Requirements

### Requirement: 켜진 VM의 주소를 바꾸면 옛 주소를 함께 받는 전환을 둔다

API는 무중단 이중화에 따른 편집 제한이 없는 `running` VM에서 `PUT /vms/{key}`로 같은 MAC·네트워크의 NIC 주소를 바꿔 빠지는 주소가 있으면,
`ip_transition`에 그 옛 주소와 현재의 `status.started_at`, 전환 시작 시각과 30분 뒤의 만료 시각을 적어야 한다(SHALL).

#### Scenario: 주소 하나를 바꾼다

- **GIVEN** 이중화 설정이나 보조 사본이 없는 VM `a`가 `running`이고 NIC 0의 주소가 `10.30.0.5`다
- **WHEN** `ips`를 `["10.30.0.9"]`로 바꿔 `PUT /vms/a`를 부른다
- **THEN** 200이고 `ips`는 `["10.30.0.9"]`, `ip_transition.old_ips`는 `["10.30.0.5"]`다
- **AND** `ip_transition.boot`는 `status.started_at`과 같고 `ip_transition.expires_at`은 `ip_transition.started_at`보다 1,800,000 ms 뒤다

#### Scenario: 주소만 바꾸면 핫플러그가 없다

- **GIVEN** VM `a`가 `running`이고 이중화에 따른 편집 제한이 없다
- **WHEN** NIC 주소만 바꾼 `PUT /vms/a`를 부른다
- **THEN** 200이고 응답에 `orbivisor-task` 헤더가 없다

### Requirement: 전환은 서버만 정한다

API는 요청에 든 `ip_transition`을 믿지 않고 저장된 살아 있는 전환이나 서버가 새로 셈한 전환만 저장해야 한다(SHALL).

#### Scenario: 꾸민 옛 주소

- **GIVEN** VM `a`의 NIC 0에 옛 주소 `10.30.0.5`의 전환이 있다
- **WHEN** `ip_transition.old_ips`를 `["10.30.0.77"]`로 고친 스펙으로 `PUT /vms/a`를 부른다
- **THEN** 200이고 저장된 전환은 앞의 것 그대로다

#### Scenario: 주소를 그대로 둔 고치기

- **WHEN** 전환 중인 VM의 스펙을 주소를 바꾸지 않고 다시 보낸다
- **THEN** 전환의 옛 주소와 시한은 바뀌지 않는다

### Requirement: 전환은 새 VM·템플릿·네트워크를 바꾼 NIC로 넘어가지 않는다

API는 새로 만드는 VM(만들기·복제·배포·가져오기·백업 복원), 템플릿으로 바꾼 VM, 네트워크나 MAC이 바뀐 NIC의 `ip_transition`을 비워야 한다(SHALL).

#### Scenario: 전환을 적어 VM을 만든다

- **WHEN** NIC에 `ip_transition`을 적은 스펙으로 `POST /vms`를 부른다
- **THEN** 201이고 만든 VM의 NIC에는 `ip_transition`이 없다

#### Scenario: 전환 중에 받은 백업을 새 VM으로 복원한다

- **GIVEN** 백업에 담긴 VM 스펙의 NIC 0에 옛 주소 `10.30.0.5`의 전환이 있다
- **WHEN** 그 백업을 새 VM으로 복원한다
- **THEN** 새 VM의 NIC 0에는 `ip_transition`이 없다

### Requirement: 전환이 필요 없는 주소 바꾸기에는 전환을 두지 않는다

API는 VM이 꺼져 있거나 NIC에 주소가 없었으면 전환 없이 주소를 바꾸고, 켜진 채 주소를 바꿀 수 있는 VM에서는 새 주소가 지금 주소와 살아 있는 앞 전환의 옛 주소를 모두 품을 때만 전환을 두지 않아야 한다(SHALL).

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM의 주소를 `10.30.0.20`으로 바꾼다
- **THEN** 200이고 `ip_transition`은 없다

#### Scenario: 주소가 없던 NIC

- **WHEN** 켜진 VM의 주소 없는 NIC에 `10.30.0.7`을 준다
- **THEN** 200이고 `ip_transition`은 없다

#### Scenario: 주소를 더하기만 한다

- **GIVEN** 단계가 `running`인 VM의 NIC 주소가 `10.0.0.5`이고 살아 있는 전환이 없다
- **WHEN** `ips`를 `["10.0.0.5", "fd00::5"]`로 바꾼다
- **THEN** `ip_transition`은 없다

### Requirement: QEMU가 안정되게 도는 VM만 켜진 채 주소를 바꾼다

API는 켜진 VM의 기존 NIC 주소를 바꾸거나 더할 때 마이그레이션·클러스터 간 이동 중이면 409 `vm_busy`로, 스펙 검사를 통과해도 이중화가 편집을 막으면
409 `ft_active`로, 그 밖에 단계가 `running`이 아니거나 `status.started_at`이 없으면 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 켜는 중

- **GIVEN** 이중화에 따른 편집 제한이 없는 VM의 단계가 `starting`이다
- **WHEN** NIC 주소를 `10.0.0.5`에서 `10.0.0.9`로 바꾼다
- **THEN** 409 `vm_running`이다
- **AND** `["10.0.0.5", "fd00::5"]`로 더하기만 해도 409 `vm_running`이다

#### Scenario: 켠 시각이 없다

- **GIVEN** 이중화에 따른 편집 제한이 없고 `running`이지만 `status.started_at`이 없는 VM이다
- **WHEN** NIC 주소를 바꾼다
- **THEN** 409 `vm_running`이다

#### Scenario: 라이브 마이그레이션 중

- **GIVEN** VM의 단계가 `migrating`이다
- **WHEN** NIC 주소를 바꾼다
- **THEN** 409 `vm_running`이 아니라 409 `vm_busy`다

#### Scenario: 안정적으로 돌지만 이중화가 설정된 VM

- **GIVEN** `spec.ft`가 있는 VM `a`가 `running`이고 `status.started_at`이 있으며 새 IPv4 주소를 쓸 수 있다
- **WHEN** `PUT /vms/a`로 NIC 0의 `10.30.0.5`를 `10.30.0.9`로 바꾼다
- **THEN** 주소 전환을 계산하기 전에 409 `ft_active`로 거절한다
- **AND** 주소는 `10.30.0.5` 그대로이고 새 `ip_transition`이 생기지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 켜진 채 바꾸고 적용한다

API는 `live-nic-ip`를 알리지 않은 노드가 하나라도 있으면 켜진 VM의 있던 주소 바꾸기(더하기만 하는 것 포함)를 409 `vm_running`으로, `POST /vms/{key}/nics/{index}/guest-apply`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** `live-nic-ip`를 알리지 않은 노드가 있고 VM `a`가 켜져 있다
- **WHEN** NIC 0의 주소를 바꾸고, 이어서 `POST /vms/a/nics/0/guest-apply`를 부른다
- **THEN** 앞은 409 `vm_running`, 뒤는 409 `cluster_upgrading`이다
- **AND** 리더는 전환을 끝내는 일도 쉰다

### Requirement: 전환 중 또 바꾸면 옛 주소를 모으되 체계마다 둘까지다

API는 전환 중인 NIC의 주소를 다시 바꾸면 앞 전환의 옛 주소와 지금 주소에서 새 주소를 뺀 것으로 30분짜리 전환을 새로 두고, 옛 주소가 IPv4나 IPv6에서 둘을 넘으면 409 `ip_transition_busy`로 거절해야 한다(SHALL).

#### Scenario: 두 번째와 세 번째 바꾸기

- **GIVEN** 주소를 `10.30.0.5`에서 `10.30.0.9`로 바꾼 전환이 살아 있다
- **WHEN** `10.30.0.11`로 바꾸고 이어서 `10.30.0.12`로 바꾼다
- **THEN** 앞은 200이고 `old_ips`는 `["10.30.0.5", "10.30.0.9"]`다
- **AND** 뒤는 409 `ip_transition_busy`다

#### Scenario: 옛 주소로 되돌린다

- **GIVEN** `10.0.0.5`에서 `10.0.0.9`로 바꾼 전환이 살아 있다
- **WHEN** 주소를 `10.0.0.5`로 되돌린다
- **THEN** `old_ips`는 `["10.0.0.9"]`다

#### Scenario: 전환 중에 주소를 더한다

- **GIVEN** `10.0.0.5`에서 `10.0.0.9`로 바꾼 전환이 살아 있다
- **WHEN** `ips`를 `["10.0.0.9", "fd00::9"]`로 바꾼다
- **THEN** `old_ips`는 `["10.0.0.5"]` 그대로이고 시한은 이때부터 다시 30분이다

### Requirement: 전환은 시작한 켜짐에서만 옛 주소를 잡는다

클러스터 저장소는 전환의 `boot`가 VM의 지금 `status.started_at`과 같은 동안에만, 시한이 지났는지는 보지 않고, 옛 주소를 그 NIC의 주소로 보아 다른 NIC가 잡지 못하게 해야 한다(SHALL).

#### Scenario: 전환 중 다른 VM이 옛 주소를 고른다

- **GIVEN** 켜진 VM `a`가 옛 주소 `10.30.0.5`의 전환에 있다
- **WHEN** `10.30.0.5`를 적은 VM `b`를 만든다
- **THEN** 409 `ip_in_use`이고, API를 거치지 않고 저장소에 바로 만들어도 거절된다

#### Scenario: VM을 끈다

- **GIVEN** VM `a`가 옛 주소 `10.30.0.11`의 전환에 있다
- **WHEN** `a`를 끄고, 리더가 전환 칸을 지우기 전에 `10.30.0.11`을 적은 VM `b`를 만든다
- **THEN** 201이다

#### Scenario: 시한이 지났지만 칸이 남았다

- **GIVEN** 켜진 VM `a`의 전환이 `expires_at`을 지났고 리더가 아직 칸을 지우지 않았다
- **WHEN** 그 옛 주소를 적은 VM `b`를 만든다
- **THEN** 409 `ip_in_use`다

#### Scenario: 라이브로 옮긴다

- **WHEN** 전환 중인 VM을 다른 노드로 라이브 마이그레이션한다
- **THEN** `status.started_at`이 그대로라 전환이 이어지고 옛 주소는 계속 잡혀 있다

#### Scenario: 한 VM의 두 NIC가 주소를 맞바꾼다

- **GIVEN** 같은 네트워크에 붙은 NIC 0이 `10.30.0.5`, NIC 1이 `10.30.0.6`이다
- **WHEN** 켜진 채 한 `PUT`에서 두 주소를 맞바꾼다
- **THEN** 409 `ip_in_use`다
- **AND** 꺼진 VM이면 200이다

### Requirement: 포트 보안은 살아 있고 시한 전인 전환의 옛 주소만 더 받는다

리더의 OVN 동기화와 노드 방화벽은 전환이 살아 있고 `expires_at` 전일 때만 옛 주소를 포트 보안의 주소에 더하고, 논리 포트의 `addresses`에는 새 주소만 써야 한다(SHALL).

#### Scenario: 전환 중인 SDN NIC

- **GIVEN** 주소가 `10.0.0.9`이고 옛 주소 `10.0.0.5`의 전환이 살아 있는 SDN NIC다
- **WHEN** 리더가 논리 포트의 행을 셈한다
- **THEN** `port_security`에는 MAC, `10.0.0.9`, `10.0.0.5`가 들고 `addresses`에는 MAC과 `10.0.0.9`만 든다

#### Scenario: 시한이 지났거나 다시 켰다

- **WHEN** `expires_at`이 지났거나 VM의 `started_at`이 `boot`와 다르다
- **THEN** 전환 칸이 남아 있어도 받는 주소는 `10.0.0.9`뿐이다

#### Scenario: 리더가 칸을 지우지 못하는 동안 시한이 지난다

- **GIVEN** `live-nic-ip`를 알리지 않는 노드가 생겨 리더가 전환을 끝내는 일을 쉰다
- **WHEN** 전환의 `expires_at`이 지난다
- **THEN** 노드 방화벽과 OVN 동기화가 60초마다 다시 셈하는 차례에 옛 주소를 뺀다

### Requirement: 리더가 까닭 셋 가운데 하나로 전환을 끝낸다

리더는 15초마다 전환이 있는 NIC를 보고 살아 있지 않으면 `restarted`, 시한이 지났으면 `timeout`, 게스트가 새 주소를 쓰면 `guest`로 `ip_transition`을 지워야 한다(SHALL).

#### Scenario: 시한이 지난다

- **WHEN** `expires_at`이 지난 전환을 리더가 본다
- **THEN** 전환 칸이 지워지고 까닭은 `timeout`이다

#### Scenario: VM을 껐다

- **WHEN** 전환 중인 VM을 끈 뒤 리더가 본다
- **THEN** 전환 칸이 지워지고 까닭은 `restarted`다

#### Scenario: 게스트 안에서 재부팅한다

- **WHEN** 전환 중인 VM의 게스트가 안에서 재부팅해 QEMU는 그대로 돈다
- **THEN** `status.started_at`이 바뀌지 않아 전환은 `restarted`로 끝나지 않는다

#### Scenario: 스냅샷이 옛 전환을 되살린다

- **WHEN** 전환 중에 찍은 스냅샷으로 VM을 되돌려 그때의 전환 칸이 스펙에 다시 든다
- **THEN** 켜짐이 달라 옛 주소를 받지도 잡지도 않고, 리더가 까닭 `restarted`로 지운다

#### Scenario: 그사이 VM이 바뀌었다

- **WHEN** 리더가 읽은 뒤 VM의 리비전이 바뀌어 쓰기가 거절된다
- **THEN** 전환은 그대로이고 다음 차례에 다시 본다

### Requirement: 게스트가 같은 MAC에 새 주소를 모두 알려야 게스트 까닭으로 끝낸다

리더는 게스트 에이전트가 모아 둔 정보에서 NIC와 MAC이 같은 첫 인터페이스에 새 주소가 모두 있을 때만 전환을 `guest`로 끝내야 한다(SHALL).

#### Scenario: 아직 옛 주소만 쓴다

- **GIVEN** 새 주소가 `10.30.0.9`인 전환이다
- **WHEN** 게스트가 그 MAC에 `10.30.0.5`만 알린다
- **THEN** 전환은 그대로다

#### Scenario: 새 주소를 쓴다

- **WHEN** 게스트가 그 MAC에 `10.30.0.9`와 `fe80::1`을 알린다
- **THEN** 전환이 `guest`로 끝나고 다른 VM이 `10.30.0.5`를 받을 수 있다

#### Scenario: 다른 MAC이 새 주소를 알린다

- **WHEN** 새 주소가 다른 MAC의 인터페이스에만 보인다
- **THEN** 전환은 그대로다

#### Scenario: 에이전트가 답하지 않는다

- **WHEN** VM에 에이전트 채널이 없거나 VM이 도는 노드나 에이전트가 답하지 않는다
- **THEN** 전환은 `guest`로 끝나지 않고 다시 켜기나 시한에서만 끝난다

### Requirement: 전환의 시작과 끝을 감사에 남긴다

API는 전환을 시작한 고치기의 감사 설명에 바꾼 주소와 옛 주소를 받는 시간을 적고, 리더는 끝낸 전환마다 `vm.ip-transition.end`를 까닭과 함께 남겨야 한다(SHALL).

#### Scenario: 바꾸고 끝난다

- **WHEN** VM `a`의 주소를 `10.30.0.5`에서 `10.30.0.9`로 바꾸고 게스트가 새 주소를 알려 전환이 끝난다
- **THEN** 감사에 `nic0 ips 10.30.0.5 -> 10.30.0.9 (old 10.30.0.5 allowed for 30 min)`이 든 줄이 있다
- **AND** `vm.ip-transition.end` 줄의 설명은 `VM a NIC 0: stopped allowing its old addresses (guest)`다

### Requirement: 에이전트로 적용에는 VM 설정 권한이 든다

API는 `POST /vms/{key}/nics/{index}/guest-apply`에 그 VM의 `vm.config`를 요구해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** 역할이 `viewer`인 사용자가 `POST /vms/a/nics/0/guest-apply`를 부른다
- **THEN** 403이다

### Requirement: 적용할 수 없는 대상은 게스트에 명령을 보내기 전에 거절한다

API는 에이전트로 적용에서 없는 NIC를 404, 서브넷 주소가 없는 NIC를 400, 단계가 `running`이나 `stopping`이 아닌 VM(라이브 마이그레이션 중인 VM 포함)을 409 `vm_not_running`, 에이전트 채널이 없거나 답하지 않는 VM을 409 `guest_agent_unavailable`, 답하지 않는 노드를 503 `node_unreachable`로 거절해야 한다(SHALL).

#### Scenario: 없는 NIC

- **WHEN** NIC가 하나인 VM `a`에 `POST /vms/a/nics/7/guest-apply`를 부른다
- **THEN** 404다

#### Scenario: 주소를 관리하지 않는 네트워크

- **WHEN** 서브넷이 없는 네트워크의 NIC에 적용을 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 꺼진 VM

- **WHEN** 서브넷 주소가 있는 NIC를 가진 꺼진 VM에 적용을 부른다
- **THEN** 409 `vm_not_running`이다

### Requirement: 게스트에 보낼 값은 서버가 서브넷에서 만든다

API는 요청에서 값을 받지 않고 NIC의 MAC과 서브넷으로 요청을 만들되, DHCP 서브넷의 IPv4는 `dhcp`를 참으로만 하고, 나머지 주소는 라우터 광고가 주는 IPv6(라우터에 붙었거나 공급자인 네트워크의 `ipv6_mode` 서브넷)를 뺀 채 주소/접두사와 그 서브넷의 게이트웨이(SDN은 라우터에 붙었거나 공급자일 때, 그 밖은 서브넷에 적었을 때만)·DNS(모두 넷까지)를 넣어야 한다(SHALL).

#### Scenario: DHCP 서브넷

- **GIVEN** NIC 0이 DHCP 서브넷 `10.30.0.0/24`의 `10.30.0.5`다
- **WHEN** 적용을 부른다
- **THEN** 에이전트가 받는 인자는 그 NIC의 `mac`, `dhcp: true`와 빈 `addresses`·`gateways`·`dns`다

#### Scenario: 고정 IPv4가 없다

- **GIVEN** NIC의 주소가 IPv6뿐이다
- **WHEN** 적용을 부른다
- **THEN** 400이고 문구에 `nothing to re-apply in the guest`가 든다

#### Scenario: 고정 주소의 게이트웨이

- **GIVEN** NIC가 DHCP를 끄고 게이트웨이를 적지 않은 SDN 서브넷 `10.20.0.0/24`의 `10.20.0.9`다
- **WHEN** 네트워크가 라우터에 붙지 않은 채 적용을 부른다
- **THEN** `dhcp`는 `false`, `addresses`는 `["10.20.0.9/24"]`이고 `gateways`는 비어 있다
- **AND** 네트워크가 라우터에 붙어 있으면 `gateways`는 `["10.20.0.1"]`이다

#### Scenario: IPv6 주소가 함께 있다

- **GIVEN** NIC가 DHCP인 IPv4 서브넷과 `ipv6_mode`가 있는 IPv6 서브넷의 주소를 하나씩 가진다
- **WHEN** 네트워크가 라우터에 붙은 채 적용을 부른다
- **THEN** `dhcp`는 `true`이고 `addresses`는 비어 있다
- **AND** 라우터에 붙지 않은 오버레이 네트워크면 `addresses`에 그 IPv6 주소가 든다

#### Scenario: 전환이 없는 NIC

- **WHEN** 주소를 바꾼 적이 없는 켜진 VM의 NIC에 적용을 부른다
- **THEN** 200이고 지금 주소로 요청을 만든다

### Requirement: Orbivisor 에이전트의 명령을 먼저 쓰고 없으면 열린 guest-exec를 쓴다

API는 에이전트가 `orbivisor-net-apply`를 알리면 그것을, 아니면 `guest-exec`와 `guest-exec-status`가 열려 있을 때만 `guest-exec`를 써서 적용하고 쓴 길을 답의 `via`에 적어야 한다(SHALL).

#### Scenario: Orbivisor 에이전트

- **GIVEN** 에이전트가 `orbivisor-net-apply`를 알린다
- **WHEN** 적용을 부른다
- **THEN** 200이고 `via`는 `orbivisor-agent`다
- **AND** 감사 설명은 `vm nic apply a nic0 via orbivisor-agent nmcli` 꼴이다

#### Scenario: qemu-ga

- **GIVEN** 에이전트가 `orbivisor-net-apply`를 모르고 `guest-exec`는 열려 있다
- **WHEN** 적용을 부른다
- **THEN** 200이고 `via`는 `guest-exec`, `commands`는 돌린 명령이다

#### Scenario: 에이전트가 알린 방법 이름

- **WHEN** Orbivisor 에이전트가 `method`를 `nm cli;x`로 답한다
- **THEN** 답의 `method`는 영숫자와 `-`만 32자까지 남긴 `nmclix`다
- **AND** 에이전트가 `method`를 답하지 않으면 `unknown`이다

### Requirement: guest-exec로는 정해진 명령만 차례로 해 본다

API는 `guest-exec` 길에서 게스트 OS와 주소 방식마다 정해진 절대 경로 명령만 셸 없이 보내고, 에이전트가 명령을 거절하거나 명령이 0이 아닌 값으로 끝날 때만 다음 갈래로 넘어가 처음 끝까지 된 갈래에서 멈춰야 한다(SHALL).

#### Scenario: Linux의 DHCP

- **WHEN** 인터페이스 `eth0`의 DHCP 주소를 적용한다
- **THEN** `/usr/bin/networkctl reconfigure eth0`, `/usr/bin/nmcli device up eth0`, `/usr/sbin/dhclient -r eth0` 뒤 `/usr/sbin/dhclient eth0`의 차례로 해 본다
- **AND** 첫 명령이 0으로 끝나면 `method`는 `networkctl`이고 나머지는 돌리지 않는다

#### Scenario: Linux의 고정 주소

- **WHEN** `10.0.0.9/24`를 고정 주소로 적용한다
- **THEN** 명령은 `/usr/bin/nmcli device modify eth0 ipv4.method manual ipv4.addresses 10.0.0.9/24`로 시작하는 하나뿐이다

#### Scenario: Windows

- **WHEN** Windows 게스트의 어댑터 `Ethernet`에 고정 주소 `10.0.0.9/24`, 게이트웨이 `10.0.0.1`, DNS `10.0.0.53`을 적용한다
- **THEN** `netsh.exe interface ipv4 set address name=Ethernet static 10.0.0.9 255.255.255.0 10.0.0.1` 뒤 `set dnsservers`로 첫 IPv4 DNS 하나를 적는다
- **AND** DHCP면 `ipconfig.exe /release Ethernet` 뒤 `ipconfig.exe /renew Ethernet`이다

#### Scenario: OS를 알 수 없는 게스트

- **WHEN** 에이전트가 `guest-get-osinfo`를 거절해 OS를 알 수 없다
- **THEN** 정해진 명령이 없어 409 `guest_apply_refused`다

### Requirement: 게스트가 알린 인터페이스 이름은 걸러서 쓴다

API는 `guest-exec` 길에서 게스트가 그 MAC에 알린 이름이 없거나 이름 규칙(Linux는 영숫자와 `_.:@-`의 1~15바이트이고 `-`로 시작하지 않음)에 맞지 않으면 명령을 보내지 않고 409 `guest_apply_refused`로 거절해야 한다(SHALL).

#### Scenario: 이상한 이름

- **GIVEN** 게스트가 NIC 0의 MAC에 이름 `-x;reboot`를 알린다
- **WHEN** 적용을 부른다
- **THEN** 409 `guest_apply_refused`다

### Requirement: 게스트가 막거나 실패하면 까닭과 콘솔 안내로 답한다

API는 에이전트가 두 길을 모두 막았거나 `orbivisor-net-apply`를 오류로 답하거나 `guest-exec`의 모든 갈래가 거절되거나 0이 아닌 값으로 끝나면 까닭과 콘솔에서 하라는 안내를 담아 409 `guest_apply_refused`로 답하고, 명령이 시한을 넘기거나 에이전트와 끊기면 남은 갈래를 해 보지 않고 409 `guest_agent_unavailable`로 답해야 한다(SHALL).

#### Scenario: 두 길이 모두 막혔다

- **GIVEN** 에이전트가 `orbivisor-net-apply`를 모르고 `guest-exec`를 막는다
- **WHEN** 적용을 부른다
- **THEN** 409 `guest_apply_refused`이고 문구에 `console`이 든다

#### Scenario: 모든 갈래가 실패한다

- **WHEN** 정해진 명령이 모두 0이 아닌 값으로 끝난다
- **THEN** 409 `guest_apply_refused`이고 문구에 명령마다 끝난 값과 표준 오류가 든다

#### Scenario: 명령이 시한을 넘긴다

- **WHEN** `guest-exec`의 첫 명령이 60초 안에 끝나지 않거나 `orbivisor-net-apply`가 45초 안에 답하지 않는다
- **THEN** 다음 갈래로 가지 않고 409 `guest_agent_unavailable`이며 콘솔 안내는 없다

### Requirement: 답은 다시 켠 뒤에도 남는지를 알린다

API는 `guest-exec`로 DHCP를 다시 받았거나 Windows에서 적용했으면 `persistent`를 참으로, Linux 고정 주소면 거짓으로 답하고, Orbivisor 에이전트를 썼으면 에이전트가 알린 값을 그대로 답해야 한다(SHALL).

#### Scenario: guest-exec의 DHCP

- **WHEN** Linux 게스트의 DHCP 주소를 `guest-exec`로 적용한다
- **THEN** `persistent`는 `true`다

#### Scenario: 에이전트가 이번 켜짐에만 적용했다

- **WHEN** Orbivisor 에이전트가 `persistent: false`로 답한다
- **THEN** 답의 `persistent`도 `false`다

### Requirement: 에이전트로 적용은 클러스터의 기록을 바꾸지 않는다

API는 에이전트로 적용이 성공하든 실패하든 VM 스펙의 주소와 `ip_transition`을 고치지 않아야 한다(SHALL).

#### Scenario: 적용에 성공한다

- **GIVEN** 전환 중인 NIC다
- **WHEN** 적용이 200으로 끝난다
- **THEN** 전환은 그대로이고, 리더가 게스트가 알린 새 주소를 본 뒤에 끝난다

#### Scenario: 적용에 실패한다

- **WHEN** 적용이 409 `guest_apply_refused`로 끝난다
- **THEN** `ips`는 새 주소 그대로이고 옛 주소도 전환의 시한까지 받는다

### Requirement: Orbivisor 에이전트는 받은 값을 다시 검사하고 MAC으로 장치 하나를 고른다

Orbivisor 에이전트는 `orbivisor-net-apply`의 MAC·주소·개수(목록마다 넷까지)가 맞지 않거나, Linux에서 그 MAC의 장치를 하나로 정할 수 없거나, Windows에서 그 MAC의 어댑터가 없으면 명령을 돌리지 않고 오류로 답해야 한다(SHALL).

#### Scenario: 틀린 MAC

- **WHEN** `mac`이 `52:54:00:00:00:01; reboot`인 요청을 받는다
- **THEN** 오류 `Invalid parameter 'mac'`이다

#### Scenario: MAC이 같은 장치가 여럿이다

- **WHEN** Linux 게스트에서 같은 MAC의 `br0`, `eth0`, `eth0.100` 가운데 `eth0`만 실제 장치다
- **THEN** `eth0`을 고른다
- **AND** 실제 장치가 둘이거나 하나도 없이 여럿이면 오류다

### Requirement: Orbivisor 에이전트는 그 장치를 다루는 도구로 적용한다

Orbivisor 에이전트는 Linux에서 DHCP면 NetworkManager, systemd-networkd, `dhclient` 차례로, 고정 주소면 NetworkManager, `ip` 차례로 쓸 수 있는 첫 도구를 고르고, Windows에서는 DHCP에 `ipconfig`, 고정 주소에 `netsh`를 써야 한다(SHALL).

#### Scenario: systemd-networkd가 다루는 장치

- **WHEN** networkd가 다루는 `eth0`에 DHCP를 적용한다
- **THEN** `networkctl reconfigure eth0`을 돌리고, 고정 주소면 `ip`로 이번 켜짐에만 적용한다

#### Scenario: 쓸 도구가 없다

- **WHEN** DHCP를 적용할 도구가 하나도 없다
- **THEN** 오류로 답한다

#### Scenario: 고정 주소는 그 장치의 IPv4를 통째로 바꾼다

- **GIVEN** NetworkManager가 다루지 않는 Linux 장치 `eth0`에 게스트가 손으로 더한 `10.0.0.50`이 있다
- **WHEN** 고정 주소 `10.0.0.9/24`를 적용한다
- **THEN** `eth0`의 전역 IPv4 주소를 모두 지운 뒤 `10.0.0.9/24`를 더해 `10.0.0.50`은 남지 않는다

#### Scenario: 남는지를 알린다

- **WHEN** DHCP를 적용했거나 Windows에서 적용했다
- **THEN** 답의 `persistent`는 `true`다
- **AND** Linux 고정 주소면 `false`다

### Requirement: 에이전트의 주소 명령은 기본으로 열려 있고 정책으로 막는다

Orbivisor 에이전트는 `orbivisor-net-apply`를 기본으로 열어 `guest-info`에 알리고, 정책의 `deny`에 있으면 거절해야 한다(SHALL).

#### Scenario: 정책으로 막는다

- **GIVEN** 정책에 `deny = ["orbivisor-net-apply"]`가 있다
- **WHEN** 그 명령을 받는다
- **THEN** 오류 문구에 `denied by the agent policy`가 든다

### Requirement: CLI로 적용하고 남는지를 보인다

CLI의 `vm guest net-apply`는 `--nic`(기본 0)의 NIC에 적용을 요청하고 방법과 쓴 길을 한 줄로 보이며, 남지 않는 적용이면 `(until the guest restarts)`를 붙여야 한다(SHALL).

#### Scenario: 이번 켜짐에만 적용했다

- **WHEN** `orbivisorctl vm guest net-apply web`의 답이 `via: orbivisor-agent`, `method: nmcli`, `persistent: false`다
- **THEN** `vm web: nic 0 re-applied in the guest by nmcli via orbivisor-agent (until the guest restarts)`를 출력한다

### Requirement: CLI의 VM 조회는 살아 있는 전환을 보인다

CLI의 `vm get`은 이 켜짐에서 시작했고 시한 전인 전환이 있는 NIC의 주소 줄에 옛 주소와 남은 분을 붙여야 한다(SHALL).

#### Scenario: 27분 남았다

- **WHEN** 옛 주소 `10.0.0.5`의 전환이 27분 남은 VM을 조회한다
- **THEN** `nic 0 (t): 10.0.0.9 (old 10.0.0.5 allowed for 27 min)`을 보인다
- **AND** VM을 다시 켰으면 괄호가 없다

### Requirement: 웹은 바꿀 수 있을 때만 주소 칸을 열고 게스트에서 할 일을 보인다

웹의 VM 고치기 화면은 켜진 VM의 저장된 NIC 가운데 주소가 있던 것의 주소 칸을 모든 노드가 `live-nic-ip`를 알릴 때만 열고(주소가 없던 NIC의 칸은 늘 열고), 있던 주소를 바꾸면 서브넷 방식에 맞는 게스트 명령을 보여야 한다(SHALL).

#### Scenario: DHCP 서브넷의 주소를 바꾼다

- **WHEN** 모든 노드가 기능을 알리고 주소를 `10.10.0.9`로 고친다
- **THEN** 옛 주소도 30분 동안 받는다는 알림과 `sudo networkctl reconfigure <if>`가 보인다

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** `live-nic-ip`를 알리지 않은 노드가 있다
- **THEN** 주소 칸이 잠기고 VM을 멈추라는 설명이 붙는다

#### Scenario: 주소가 없던 NIC

- **GIVEN** `live-nic-ip`를 알리지 않은 노드가 있다
- **WHEN** 켜진 VM에서 주소가 하나도 없던 저장된 NIC의 고치기 화면을 연다
- **THEN** 주소 칸은 열려 있고, 주소를 적어도 게스트에서 할 일의 알림은 나오지 않는다

### Requirement: 웹은 살아 있는 전환과 적용 단추를 함께 보인다

웹의 VM 상세 NIC 표는 살아 있는 전환이 있는 NIC에만 남은 분을 보이고, 사용자가 VM을 고칠 수 있고 스펙에 `guest_agent`가 있으면 "에이전트로 적용" 단추를 함께 보여야 한다(SHALL).

#### Scenario: 거절된 적용

- **GIVEN** 전환이 12분 남은 NIC다
- **WHEN** 단추를 눌러 409 `guest_apply_refused`를 받는다
- **THEN** 콘솔에서 하라는 안내와 서버의 까닭이 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 켜진 VM의 주소를 바꾸면 옛 주소를 함께 받는 전환을 둔다 | `crates/orbivisor-api/src/ip_transition.rs::apply`, `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-types/src/hotplug.rs::hardware_changed`, `crates/orbivisor-api/src/ft_api.rs::holds`, `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/live_nic_ip.rs::a_running_vm_changes_its_address_and_the_guest_ends_the_transition`, `crates/orbivisor-api/src/ip_transition.rs::changing_a_running_nic_starts_a_transition`, `crates/orbivisor-api/src/vms.rs::addresses_are_not_hotplug_changes` | 시험 |
| 전환은 서버만 정한다 | `crates/orbivisor-api/src/vms.rs::prepare_with`, `crates/orbivisor-api/src/ip_transition.rs::apply` | `crates/orbivisor-api/tests/live_nic_ip.rs::a_running_vm_changes_its_address_and_the_guest_ends_the_transition`, `crates/orbivisor-api/src/ip_transition.rs::changing_a_running_nic_starts_a_transition` | 시험 |
| 전환은 새 VM·템플릿·네트워크를 바꾼 NIC로 넘어가지 않는다 | `crates/orbivisor-api/src/vms.rs::create_vm`, `crates/orbivisor-api/src/vms.rs::prepare_with`, `crates/orbivisor-api/src/ipam.rs::assign_new`, `crates/orbivisor-api/src/ipam.rs::assign`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`, `crates/orbivisor-api/src/ip_transition.rs::apply` | — | 코드 |
| 전환이 필요 없는 주소 바꾸기에는 전환을 두지 않는다 | `crates/orbivisor-api/src/ip_transition.rs::apply` | `crates/orbivisor-api/tests/live_nic_ip.rs::stopping_or_timing_out_ends_the_transition`, `crates/orbivisor-api/tests/sdn.rs::running_vms_may_give_an_address_to_an_interface_without_one`, `crates/orbivisor-api/src/ip_transition.rs::changing_again_during_a_transition` | 시험 |
| QEMU가 안정되게 도는 VM만 켜진 채 주소를 바꾼다 | `crates/orbivisor-api/src/ip_transition.rs::apply`, `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-api/src/snapshots.rs::check_no_migration`, `crates/orbivisor-api/src/ft_api.rs::holds`, `crates/orbivisor-api/src/ft_api.rs::check_edit`, `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` | `crates/orbivisor-api/src/ip_transition.rs::running_changes_are_refused_when_not_possible` | 시험 |
| 모든 노드가 기능을 알릴 때만 켜진 채 바꾸고 적용한다 | `crates/orbivisor-api/src/vms.rs::write_spec`, `crates/orbivisor-api/src/guest.rs::guest_apply`, `crates/orbivisor-api/src/ip_transition.rs::tick_once` | `crates/orbivisor-api/tests/live_nic_ip.rs::a_mixed_version_cluster_keeps_refusing` | 시험 |
| 전환 중 또 바꾸면 옛 주소를 모으되 체계마다 둘까지다 | `crates/orbivisor-api/src/ip_transition.rs::apply` | `crates/orbivisor-api/tests/live_nic_ip.rs::stopping_or_timing_out_ends_the_transition`, `crates/orbivisor-api/src/ip_transition.rs::changing_again_during_a_transition` | 시험 |
| 전환은 시작한 켜짐에서만 옛 주소를 잡는다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`, `crates/orbivisor-api/src/ipam.rs::nic_held`, `crates/orbivisor-cluster/src/state_machine.rs::check_exclusive` | `crates/orbivisor-cluster/src/exclusive.rs::live_address_transitions_hold_the_old_addresses`, `crates/orbivisor-api/tests/live_nic_ip.rs::stopping_or_timing_out_ends_the_transition` | 시험 |
| 포트 보안은 살아 있고 시한 전인 전환의 옛 주소만 더 받는다 | `crates/orbivisor-types/src/vm.rs::allowed_ips`, `crates/orbivisor-api/src/ovn_sync/nb.rs::desired`, `crates/orbivisord/src/firewall.rs::port_security`, `crates/orbivisor-api/src/ovn_sync/mod.rs::run`, `crates/orbivisord/src/firewall.rs::run_firewall` | — | 코드 |
| 리더가 까닭 셋 가운데 하나로 전환을 끝낸다 | `crates/orbivisor-api/src/ip_transition.rs::end_reason`, `crates/orbivisor-api/src/ip_transition.rs::end_vm`, `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` | `crates/orbivisor-api/tests/live_nic_ip.rs::stopping_or_timing_out_ends_the_transition`, `crates/orbivisor-api/src/ip_transition.rs::transitions_end_on_guest_restart_or_timeout` | 시험 |
| 게스트가 같은 MAC에 새 주소를 모두 알려야 게스트 까닭으로 끝낸다 | `crates/orbivisor-api/src/ip_transition.rs::guest_uses`, `crates/orbivisor-api/src/guest.rs::cached_info` | `crates/orbivisor-api/src/ip_transition.rs::transitions_end_on_guest_restart_or_timeout`, `crates/orbivisor-api/tests/live_nic_ip.rs::a_running_vm_changes_its_address_and_the_guest_ends_the_transition` | 시험 |
| 전환의 시작과 끝을 감사에 남긴다 | `crates/orbivisor-api/src/ip_transition.rs::audit`, `crates/orbivisor-api/src/ip_transition.rs::end_vm` | `crates/orbivisor-api/tests/live_nic_ip.rs::a_running_vm_changes_its_address_and_the_guest_ends_the_transition`, `crates/orbivisor-api/src/ip_transition.rs::changing_a_running_nic_starts_a_transition` | 시험 |
| 에이전트로 적용에는 VM 설정 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 |
| 적용할 수 없는 대상은 게스트에 명령을 보내기 전에 거절한다 | `crates/orbivisor-api/src/guest.rs::guest_apply`, `crates/orbivisor-api/src/guest.rs::net_apply_request`, `crates/orbivisor-api/src/guest.rs::vm_restore_caps`, `crates/orbivisor-api/src/guest.rs::agent_error`, `crates/orbivisor-api/src/guest.rs::running_node` | — | 코드 |
| 게스트에 보낼 값은 서버가 서브넷에서 만든다 | `crates/orbivisor-api/src/guest.rs::net_apply_request`, `crates/orbivisor-types/src/guest_net.rs::validate`, `crates/orbivisor-types/src/network.rs::advertised_gateway` | `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent`, `crates/orbivisor-types/src/network.rs::advertised_gateway_per_kind` | 시험 |
| Orbivisor 에이전트의 명령을 먼저 쓰고 없으면 열린 guest-exec를 쓴다 | `crates/orbivisor-api/src/guest.rs::guest_apply`, `crates/orbivisor-types/src/file_restore.rs::guest_restore_caps`, `crates/orbivisor-driver/src/qemu.rs::guest_file_once` | `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 |
| guest-exec로는 정해진 명령만 차례로 해 본다 | `crates/orbivisor-types/src/guest_net.rs::exec_plan`, `crates/orbivisor-api/src/guest.rs::guest_apply`, `crates/orbivisor-types/src/file_restore.rs::guest_os_kind` | `crates/orbivisor-types/src/guest_net.rs::exec_plans_are_fixed_argv`, `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 (실기 미확인) |
| 게스트가 알린 인터페이스 이름은 걸러서 쓴다 | `crates/orbivisor-types/src/guest_net.rs::valid_ifname`, `crates/orbivisor-api/src/guest.rs::guest_apply` | `crates/orbivisor-types/src/guest_net.rs::interface_names_from_the_guest_are_checked`, `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 |
| 게스트가 막거나 실패하면 까닭과 콘솔 안내로 답한다 | `crates/orbivisor-api/src/guest.rs::apply_refused`, `crates/orbivisor-api/src/guest.rs::guest_apply`, `crates/orbivisor-api/src/guest.rs::agent_error`, `crates/orbivisor-driver/src/qemu.rs::guest_file`, `crates/orbivisor-driver/src/qemu.rs::guest_file_once` | `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 |
| 답은 다시 켠 뒤에도 남는지를 알린다 | `crates/orbivisor-api/src/guest.rs::guest_apply` | `crates/orbivisor-api/tests/live_nic_ip.rs::applying_the_address_through_the_guest_agent` | 시험 (실기 미확인) |
| 에이전트로 적용은 클러스터의 기록을 바꾸지 않는다 | `crates/orbivisor-api/src/guest.rs::guest_apply` | — | 코드 |
| Orbivisor 에이전트는 받은 값을 다시 검사하고 MAC으로 장치 하나를 고른다 | `crates/orbivisor-agent/src/netapply.rs::parse`, `crates/orbivisor-agent/src/netapply.rs::pick_device`, `crates/orbivisor-agent/src/netapply.rs::apply_os` | `crates/orbivisor-agent/src/netapply.rs::requests_are_checked`, `crates/orbivisor-agent/src/netapply.rs::pick_device_prefers_the_one_real_device_and_refuses_ambiguity` | 시험 (실기 미확인) |
| Orbivisor 에이전트는 그 장치를 다루는 도구로 적용한다 | `crates/orbivisor-agent/src/netapply.rs::plan_linux`, `crates/orbivisor-agent/src/netapply.rs::plan_windows` | `crates/orbivisor-agent/src/netapply.rs::linux_plans_pick_the_manager_of_the_device`, `crates/orbivisor-agent/src/netapply.rs::windows_plans_use_netsh_and_ipconfig` | 시험 (실기 미확인) |
| 에이전트의 주소 명령은 기본으로 열려 있고 정책으로 막는다 | `crates/orbivisor-agent/src/agent.rs` | `crates/orbivisor-agent/src/agent.rs::net_apply_is_announced_checked_and_deniable` | 시험 |
| CLI로 적용하고 남는지를 보인다 | `crates/orbivisorctl/src/firmware.rs::GuestCmd` | — | 코드 |
| CLI의 VM 조회는 살아 있는 전환을 보인다 | `crates/orbivisorctl/src/cli.rs::nic_ip_lines` | `crates/orbivisorctl/src/cli.rs::nic_ip_lines_show_sdn_addresses` | 시험 |
| 웹은 바꿀 수 있을 때만 주소 칸을 열고 게스트에서 할 일을 보인다 | `web/src/vms/form/NicsSection.tsx`, `web/src/vms/nicIp.ts::renewGuide` | `web/src/vms/nicIp.test.tsx` | 시험 |
| 웹은 살아 있는 전환과 적용 단추를 함께 보인다 | `web/src/vms/detail/HardwareTab.tsx::NicTransition`, `web/src/vms/nicIp.ts::liveTransition` | `web/src/vms/nicIp.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 128(`docs/superpowers/plans/2026-12-18-plan128-live-nic-ip.md`)이 전환, 리더의 끝내기, 에이전트로 적용을 함께 넣었다. 그 전에는
  켜진 VM의 주소 바꾸기가 늘 409 `vm_running`이었다. 따로 된 설계 문서는 찾지 못했다.
- **문서와 코드의 차이**:
  - 계획 128 §2 — 마이그레이션 중의 주소 바꾸기는 409 `vm_running` — 코드는 앞선 검사가 409 `vm_busy`로 거절한다.
  - 계획 128 §2 — 감사 문구 `(old allowed until …)` — 코드는 `(old 10.30.0.5 allowed for 30 min)` 꼴이다.
  - 계획 128 §6 — DHCP는 `networkctl renew`, Windows는 `ipconfig /renew`만 — 코드는 `networkctl reconfigure`, `/release` 뒤 `/renew`다(안내서는 코드와 같다).
  - 계획 128 §6 — 에이전트 인자의 이름이 `gateway` — 코드는 목록 `gateways`다.
  - 계획 128 §6 — Windows 인터페이스 이름은 256자까지 — 코드는 128글자까지다.
  - 계획 128 §7 — 단추는 에이전트가 답하고 `net_apply`나 `exec`가 될 때만 보인다 — 웹은 스펙의 `guest_agent`와 쓰기 권한만 보고, 되는지는 눌러야 안다.
  - `docs/guide/network.md#켜진-vm의-주소-바꾸기` — 새 주소만 보는 것은 유동 IP의 NAT와 원격 그룹 주소다 — 부하 분산기의 백엔드도 새 주소만 본다.
- **실기 미확인**: `(실기 미확인)`은 Windows 부분에만 해당한다. Linux 쪽은 같은 문서가 2026-12-21 실험실 확인을 적었다.
  - Windows 게스트의 실행 중 IP 바꾸기 — `docs/superpowers/plans/2026-12-04-remaining-work.md`의 "장비·환경이 있어야 하는 확인".
  - 웹이 안내하는 Windows 명령(`/release` 뒤 `/renew`)이 새 DHCP를 보내는지 — 같은 문서의 "확인 안 한 안내". NetworkManager 쪽은 2026-12-23 실험실에서 `reapply`가 DHCP를
    다시 하지 않는 것을 보고 `nmcli device up`으로 바꿨다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 켜진 VM의 주소를 바꾸면 옛 주소를 함께 받는 전환을 둔다: 응답에 `orbivisor-task`가 없는 것(시험은 주소가 하드웨어 변경이 아님만 본다).
  - QEMU가 안정되게 도는 VM만 켜진 채 주소를 바꾼다: 더하기만 할 때의 409, "라이브 마이그레이션 중", "안정적으로 돌지만 이중화가 설정된 VM".
  - 모든 노드가 기능을 알릴 때만 켜진 채 바꾸고 적용한다: 더하기만 할 때의 409.
  - 전환 중 또 바꾸면 옛 주소를 모으되 체계마다 둘까지다: "전환 중에 주소를 더한다".
  - 전환은 시작한 켜짐에서만 옛 주소를 잡는다: "시한이 지났지만 칸이 남았다", "한 VM의 두 NIC가 주소를 맞바꾼다", "라이브로 옮긴다"(`crates/orbivisor-reconciler/tests/migration.rs`는 `started_at`이 그대로인 것만 단언).
  - 리더가 까닭 셋 가운데 하나로 전환을 끝낸다: "그사이 VM이 바뀌었다", "게스트 안에서 재부팅한다", "스냅샷이 옛 전환을 되살린다", 15초 간격.
  - 전환의 시작과 끝을 감사에 남긴다: 끝 줄의 설명 전체(시험은 `vm.ip-transition.end`가 있는지만 본다).
  - 게스트에 보낼 값은 서버가 서브넷에서 만든다: 고정 주소의 요청 전체(게이트웨이를 고르는 셈만 시험), "IPv6 주소가 함께 있다", "고정 IPv4가 없다"의 API 답.
  - Orbivisor 에이전트의 명령을 먼저 쓰고 없으면 열린 guest-exec를 쓴다: "에이전트가 알린 방법 이름".
  - guest-exec로는 정해진 명령만 차례로 해 본다: 다음 갈래로 넘어가는 것, "OS를 알 수 없는 게스트"의 API 답(명령이 없는 것만 시험).
  - 게스트가 막거나 실패하면 까닭과 콘솔 안내로 답한다: "모든 갈래가 실패한다", "명령이 시한을 넘긴다".
  - 답은 다시 켠 뒤에도 남는지를 알린다: Linux 고정 주소와 Windows.
  - Orbivisor 에이전트는 받은 값을 다시 검사하고 MAC으로 장치 하나를 고른다: Windows에 그 MAC의 어댑터가 없을 때.
  - Orbivisor 에이전트는 그 장치를 다루는 도구로 적용한다: "고정 주소는 그 장치의 IPv4를 통째로 바꾼다", DHCP와 Windows의 `persistent`.
  - 웹은 바꿀 수 있을 때만 주소 칸을 열고 게스트에서 할 일을 보인다: "주소가 없던 NIC".
  - 웹은 살아 있는 전환과 적용 단추를 함께 보인다: 권한이나 `guest_agent`가 없을 때 단추가 없는 것.
  - OVN `port_security`와 노드 방화벽에 전환의 옛 주소가 드는 것 — 계획 128 §9가 두겠다고 한 시험이 없고 받는 주소의 셈만 시험한다.
- **다루지 않는 것**:
  - 주소를 고르고 잡는 규칙, 409 `ip_in_use`의 검사, 내장 DHCP — `ipam-dhcp`(전환 중인 옛 주소를 빠뜨리는 곳은 대장 `Q-1245`·`Q-1256`·`Q-1303`). 포트 보안의 나머지와 허용 주소, NIC의 값·붙이기·떼기 — `vm-nics`
  - 네트워크를 바꾸는 것과 409 `nic_network_live` — `network-migration`. 옮기기의 걸음이 전환을 지우는 것 — `network-migration-steps`(옮기지 않는 NIC의 전환까지 지우는 것은 대장 `Q-1409`, 되돌린 뒤 대상에서 생긴 전환이 남는 것은 대장 `Q-1410`). 핫플러그 Task — `vm-hotplug`
  - 전환 중에도 새 주소만 보는 것: 유동 IP의 NAT — `floating-ips`, 부하 분산기의 백엔드 — `load-balancers`, 원격 그룹의 구성원 주소 — `security-group-enforcement`
  - `status.started_at`을 적고 지우는 것 — `vm-power`, 라이브 마이그레이션이 잇는 것 — `live-migration`. 스냅샷 되돌리기 — `vm-snapshots`. 복제·템플릿 — `templates-clones`. 백업 복원 — `backup-restore`
  - 게스트 에이전트의 채널·정보 모으기·정책 파일 — `guest-agent`. 파일 쓰기와 `GET /vms/{key}/guest/restore-caps` — `guest-file-restore`. 기능 표시와 섞인 판의 공통 규칙 — `version-compat`
- **알려진 한계**(계획 128이 적은 것이라 의심으로 두지 않는다):
  - 호스트는 `orbivisor-net-apply`를 45초 기다리고 에이전트는 단계마다 30초까지 쓴다. 두 단계인 길은 호스트가 실패로 알린 뒤에도 게스트에서 끝까지 돌 수
    있다. `crates/orbivisor-driver/src/qemu.rs::NET_APPLY_TIMEOUT`, `crates/orbivisor-agent/src/netapply.rs::STEP_TIMEOUT`.
  - 노드가 `live-nic-ip`를 알리지 않게 되면 리더가 쉬어 전환 칸이 30분을 넘어 남는다. 포트 보안은 60초마다 시각을 보고 다시 셈해 옛 주소를 빼지만, 주소
    잡기는 시각을 보지 않아 칸이 지워지거나 VM을 끌 때까지 이어진다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 적용하지 않은 값이 있어도 성공으로 답한다. 지금 동작 — 서버는 고정 IPv6 주소도 요청에 넣지만, IPv4가 DHCP면 에이전트와 `guest-exec` 길이
    모두 IPv6를 보지 않고, 고정 IPv4면 Windows와 `guest-exec` 길이 보지 않는다. 에이전트의 `ip` 길은 DNS와 IPv6 게이트웨이를, `nmcli` 길은 IPv6 DNS를 뺀다.
    답은 200이고 빠진 것을 알리지 않는다. 의심하는 까닭 — 요청 칸의 주석은 DHCP일 때 IPv6 고정 주소를 넣는다고 하고, 사용자는 새 주소가 모두
    적용됐다고 읽는다. 앵커 — `crates/orbivisor-api/src/guest.rs::net_apply_request`, `crates/orbivisor-agent/src/netapply.rs::plan_linux`,
    `crates/orbivisor-agent/src/netapply.rs::plan_windows`, `crates/orbivisor-types/src/guest_net.rs::exec_plan`.
  - 결함 의심: 적용이 중간에 실패하면 게스트가 주소를 잃은 채 남을 수 있다. 지금 동작 — `ip` 길은 주소를 비운 뒤 새로 더하고 `dhclient`·`ipconfig` 길은
    임대를 놓은 뒤 다시 받는데, 뒤 단계가 실패해도 앞 단계를 되돌리지 않고 409만 답한다. 의심하는 까닭 — 문구는 다시 올리지 않았다고만 하여 게스트가
    그대로인 것으로 읽히고, 계획이 받아들인 것은 다른 IPv4까지 지우는 것뿐이다. 앵커 — `crates/orbivisor-agent/src/netapply.rs::apply_os`,
    `crates/orbivisor-api/src/guest.rs::guest_apply`.
  - 결함 의심: `guest-exec`가 막혔을 때의 까닭이 파일 복원의 문구다. 지금 동작 — `restore-caps`의 `reason`을 그대로 실어 디렉터리와 덮어쓰기를 말하고, 파일
    쓰기도 막힌 게스트에서는 `guest-file-*`만 열라고 하여 `guest-exec`를 말하지 않는다. 의심하는 까닭 — 적용에 드는 것은 `guest-exec`이고, 이 길을 위해
    둔 문구는 `exec`가 막히면 `reason`이 늘 있어 쓰이지 않는다. 앵커 — `crates/orbivisor-types/src/file_restore.rs::guest_restore_caps`,
    `crates/orbivisor-api/src/guest.rs::guest_apply`.
  - 결함 의심: 한 `PUT`에서 같은 VM의 다른 NIC로 주소를 넘긴 결과가 NIC 순번에 달렸다. 지금 동작 — 켜진 VM에서 앞 NIC가 놓은 주소를 뒤 NIC가 받으면
    409 `ip_in_use`인데, 뒤 NIC가 놓은 주소를 앞 NIC가 받으면 200이고 전환 동안 두 NIC가 그 주소를 함께 받는다. 의심하는 까닭 — 안내서는 옛 주소를 같은
    VM의 다른 NIC에도 주지 않는다고 한다. 앵커 — `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`, `crates/orbivisor-api/src/ipam.rs::assign`.
  - 결함 의심: 끈 VM의 끝난 전환이 같은 VM의 다른 NIC를 막는다. 지금 동작 — 같은 VM의 다른 NIC를 볼 때는 켜짐을 견주지 않아, 리더가 칸을 지울 때까지(섞인
    판이면 계속) 409 `ip_in_use`다. 의심하는 까닭 — 다른 VM은 끄자마자 그 주소를 받을 수 있고, 저장소도 켜짐이 다르면 잡지 않는다. 앵커 —
    `crates/orbivisor-api/src/ipam.rs::assign`, `crates/orbivisor-api/src/ipam.rs::nic_held`.
  - 결함 의심: Windows 에이전트는 MAC이 같은 어댑터가 여럿이어도 첫 것을 쓴다. 지금 동작 — Linux만 하나로 정할 수 없으면 거절한다. 의심하는 까닭 — 계획 128의
    보안 검토 S9는 첫 것을 고르던 것을 고쳤다고 하고, `docs/guide/guest-tools.md`는 게스트를 가리지 않고 여럿이면 거절한다고 한다. 앵커 —
    `crates/orbivisor-agent/src/netapply.rs::apply_os`, `crates/orbivisor-agent/src/netapply.rs::pick_device`.
  - 결함 의심: 웹의 고정 주소 안내가 없는 게이트웨이를 적는다. 지금 동작 — 서브넷에 게이트웨이가 없으면 첫 호스트 주소를 명령에 넣는다. 의심하는 까닭 —
    서버는 라우터에 붙지 않은 SDN 네트워크와 게이트웨이를 적지 않은 커널 네트워크에는 게이트웨이를 알리지 않는다(없는 기본 경로를 주지 않으려는 것이다).
    앵커 — `web/src/vms/nicIp.ts::renewGuide`, `crates/orbivisor-types/src/network.rs::advertised_gateway`.
  - 의문: 웹은 주소를 더하기만 해도 옛 주소를 30분 동안 함께 받는다고 알린다. 서버는 이때 전환을 두지 않는다. `web/src/vms/form/NicsSection.tsx::NicsSection`.
  - 의문: 게스트의 여러 인터페이스가 MAC을 같이 쓰면(브리지·본딩) 첫 인터페이스만 본다. 새 주소가 뒤의 것에 있으면 전환은 `guest`로 끝나지 않고 시한까지
    가며, `guest-exec` 길의 이름도 첫 인터페이스의 것이다. `crates/orbivisor-api/src/ip_transition.rs::guest_uses`,
    `crates/orbivisor-api/src/guest.rs::guest_apply`.
  - 핫플러그 Task가 실패하면 켜진 채 바꾼 주소와 전환이 도는 장치 기록의 옛 값으로 돌아간다 — 대장 `Q-229`(주인 `vm-hotplug`). 되돌리기는 기록에서 NIC를
    되살리며 보안 그룹과 QoS만 지금 스펙의 것을 둔다.
