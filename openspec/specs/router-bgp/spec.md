# router-bgp

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 66, 184, 185 · 안내서 `docs/guide/network.md#라우터의-bgp`

## Purpose

클러스터 관리자가 SDN 라우터의 외부 주소로 물리 라우터와 BGP 경로를 주고받는다. 게이트웨이를 맡은 노드가 라우터별 VRF에서 세션을 맺고, 관리자는 이웃과 접두사를 지정하고 세션 상태를 살핀다.

## Requirements

### Requirement: BGP 설정을 보내려면 모든 노드가 지원해야 한다

API는 `POST /routers`의 `spec.bgp`나 `PATCH /routers/{key}`의 `bgp`가 객체이면 모든 노드가 `router-bgp`를 알릴 때만 받아야 한다(SHALL).

#### Scenario: 기능이 없는 노드

- **WHEN** 한 노드가 기능을 알리지 않을 때 BGP를 켜서 만들거나 기존 라우터에 설정한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 설정하지 않은 라우터

- **WHEN** 같은 클러스터에서 BGP 없이 만든 뒤 `{"bgp":null}`을 보낸다
- **THEN** 만들기는 201이고 `spec.bgp`가 없으며 바꾸기는 200이다

### Requirement: 물리망에 보낼 설정을 바꾸려면 루트 권한이 있어야 한다

API는 라우터 쓰기 권한에 더해 BGP를 켜거나 바꾸거나 끌 때와 켠 채로 외부 네트워크를 옮길 때 루트 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 폴더 관리자

- **WHEN** 폴더의 `network.config`·`network.assign`만으로 BGP를 켜서 만들거나 켜진 라우터에 새 설정·해제·외부 네트워크 변경을 요청한다
- **THEN** 각각 403이다

#### Scenario: 그대로 돌려준 설정

- **WHEN** 같은 사용자가 읽은 대로 비밀번호가 가려진 `bgp` 전체를 다시 보내거나 `description`만 고친다
- **THEN** 각각 200이고 저장된 비밀번호가 유지된다

#### Scenario: 비밀번호를 직접 넣었다

- **WHEN** 같은 사용자가 저장된 것과 같은 값을 직접 넣어 보낸다
- **THEN** 403이다

### Requirement: 이웃은 외부 서브넷 안의 다른 주소여야 한다

API는 라우터에 외부 네트워크가 없거나 이웃이 외부 서브넷 밖이거나 라우터 자신의 외부 주소이거나 정해진 외부 주소에 이웃과 같은 주소 체계가 없으면 400 `invalid_router`로 거절해야 한다(SHALL).

#### Scenario: 외부 네트워크가 없다

- **WHEN** 인터페이스만 있는 라우터에 BGP를 설정한다
- **THEN** 검사가 `NoExternal`로 실패한다

#### Scenario: 다른 망 또는 자기 주소

- **WHEN** 외부가 `172.24.4.0/24`인 라우터에 `192.168.9.9`나 자기 외부 주소를 이웃으로 준다
- **THEN** 400 `invalid_router`다

#### Scenario: 주소 체계가 다르다

- **WHEN** 외부 서브넷은 두 체계가 다 있는데 외부 주소는 IPv4만 정하고 IPv6 이웃을 준다
- **THEN** 400 `invalid_router`다

### Requirement: 이웃과 AS 번호의 범위를 검사한다

API는 이웃의 주소가 서로 다른 1~4개이고 각 이웃과 라우터의 `asn`이 예약 번호가 아닐 때만 받아야 한다(SHALL).

#### Scenario: 예약 번호

- **WHEN** 라우터에 0·23456·65535·4294967295 중 하나를 주거나 이웃에 0을 준다
- **THEN** `ReservedAsn`으로 검사가 실패한다

#### Scenario: 이웃 수와 중복

- **WHEN** 이웃을 0개나 5개 주거나 같은 주소를 두 번 준다
- **THEN** 각각 `NeighborCount` 또는 `DuplicateNeighbor`로 실패한다

### Requirement: 이웃 비밀번호와 설명의 길이를 제한한다

라우터 검사는 이웃의 `description`을 200자까지, 지정한 `password`를 공백 없는 출력 가능 ASCII 1~80자로 제한해야 한다(SHALL).

#### Scenario: 비밀번호 형식

- **WHEN** 빈 문자열·공백 포함·줄바꿈 포함·한글 포함·81자 중 하나를 준다
- **THEN** `Password`로 실패한다

#### Scenario: 설명이 길다

- **WHEN** 201자 설명을 준다
- **THEN** `LongDescription`으로 실패한다

### Requirement: 비밀번호 가림값은 같은 이웃에게만 쓴다

API는 이웃의 비밀번호로 가림값 `********`을 받으면 저장된 주소와 AS 번호가 둘 다 같은 이웃의 비밀번호만 이어 써야 한다(SHALL).

#### Scenario: 설명만 바뀐다

- **WHEN** 관리자가 가림값을 둔 채 설명을 바꾼다
- **THEN** 200이고 비밀번호는 그대로다

#### Scenario: 저장된 이웃이 없다

- **WHEN** 만들 때 가림값을 주거나 주소를 바꾼 뒤 가림값을 준다
- **THEN** 400 `invalid_router`다

#### Scenario: 주소는 같고 AS가 바뀐다

- **WHEN** 이웃의 AS만 65000에서 65001로 바꾸고 가림값을 둔다
- **THEN** `keep_passwords`가 그 주소를 오류로 돌려준다

### Requirement: 비밀번호는 응답과 감사에 드러내지 않는다

API는 만들기·바꾸기·목록·단건 응답과 라우터 변경 이벤트에서 이웃의 비밀번호를 가리고 BGP 감사 설명에는 비밀번호를 적지 않아야 한다(SHALL).

#### Scenario: 응답과 변경 이벤트

- **WHEN** 비밀번호가 있는 이웃을 넣은 라우터를 쓰거나 읽거나 그 변경을 구독한다
- **THEN** 비밀번호 칸은 `********`다

#### Scenario: 감사

- **WHEN** AS 65010인 라우터에 이웃 `172.24.4.1`을 AS 65000으로 넣는다
- **THEN** 감사 설명에는 `AS65010, neighbors 172.24.4.1 AS65000`이 들어가고 비밀번호는 없다

### Requirement: 라우터의 비밀번호는 봉인 대상이다

저장소는 비밀값을 봉인할 때 라우터 스펙의 이웃별 `password`도 봉인해야 한다(SHALL).

#### Scenario: 저장한 값을 연다

- **WHEN** 비밀번호를 둔 라우터에 `seal`을 적용한 뒤 같은 키로 `open`한다
- **THEN** 봉인한 값에는 평문이 없고 열면 원래 스펙과 같다

### Requirement: 받을 접두사는 같은 체계의 이웃이 있어야 한다

라우터 검사는 `accept`에 중복 없이 64개까지, 이웃이 있는 주소 체계의 접두사만 받아야 한다(SHALL).

#### Scenario: 체계가 맞지 않는다

- **WHEN** 이웃이 IPv4뿐인데 `::/0`을 준다
- **THEN** `AcceptFamily`로 실패한다

#### Scenario: 한도를 넘거나 겹친다

- **WHEN** 서로 다른 65개를 주거나 `10.0.0.0/8`을 두 번 준다
- **THEN** 각각 `TooManyAccept`, `DuplicateAccept`로 실패한다

### Requirement: 알릴 내부 서브넷은 관리자가 직접 정한다

API는 BGP 설정을 새로 넣거나 바꿀 때 `advertise.subnets`에 SNAT를 끈 라우터의 현 인터페이스에 있는 접두사만 중복 없이 64개까지 받아야 한다(SHALL).

#### Scenario: SNAT나 중복

- **WHEN** SNAT 기본값으로 내부 서브넷을 주거나 같은 접두사를 두 번 준다
- **THEN** 각각 `SubnetsNeedNoSnat`, `DuplicateSubnet`으로 실패한다

#### Scenario: 붙지 않은 서브넷

- **WHEN** `10.10.0.0/24`만 붙은 라우터에 `10.0.5.0/24`를 알리라고 한다
- **THEN** 400 `invalid_router`다

#### Scenario: 네트워크 관리자가 서브넷을 바꾼다

- **WHEN** 알리던 `10.10.0.0/24`를 네트워크에서 `10.0.5.0/24`로 교체한다
- **THEN** 이전 주소와 새 주소 모두 `advertised`에 없다

### Requirement: 이 라우터를 지나는 주소만 알린다

노드는 이웃이 있는 주소 체계마다 선택한 현 내부 서브넷과 이 라우터의 외부 네트워크에서 내부로 이어지는 유동 IP·부하 분산 외부 VIP를 모아 중복을 없애야 한다(SHALL).

#### Scenario: 기본으로 알리는 주소

- **WHEN** 같은 외부를 쓰고 내부 인터페이스의 일반 VM NIC에 붙은 유동 IP와 그 내부 네트워크의 외부 VIP가 있다
- **THEN** 각 주소를 IPv4는 `/32`, IPv6는 `/128`로 알릴 목록에 넣는다
- **AND** 대상이 없거나 다른 네트워크로 이어진 유동 IP와 다른 외부의 VIP는 뺀다

#### Scenario: 주소 광고를 끈다

- **WHEN** `advertise.floating_ips`와 `advertise.load_balancers`를 모두 `false`로 둔다
- **THEN** 두 종류 모두 빠진다

#### Scenario: 이웃이 없는 체계

- **WHEN** IPv4 이웃만 있는데 내부의 `10.10.0.0/24`와 `fd10::/64`를 고른다
- **THEN** 목록은 `10.10.0.0/24` 하나다

### Requirement: 열린 게이트웨이에만 BGP용 경로를 만든다

리더는 BGP를 켰고 게이트웨이 후보가 있을 때만 OVN 라우터의 동적 라우팅과 VRF를 설정하고 BGP·BFD를 전용 논리 포트로 넘겨야 한다(SHALL).

#### Scenario: 후보가 있다

- **WHEN** 외부가 켜진 BGP 라우터를 NB에 쓴다
- **THEN** `dynamic-routing`은 `true`이고 라우터별 VRF 이름과 번호가 있다
- **AND** 게이트웨이의 `routing-protocols`는 `BGP,BFD`이고 `routing-protocol-redirect`가 가리키는 포트의 주소는 `unknown`이다

#### Scenario: 후보가 없다

- **WHEN** 같은 라우터에 후보가 없어졌다
- **THEN** 동적 라우팅 옵션과 전용 포트가 빠진다

### Requirement: 받기로 한 기본 경로는 자동으로 넣지 않는다

리더는 외부 포트가 열리고 `accept`에 해당 주소 체계의 `/0`이 있으면 그 체계의 서브넷 게이트웨이로 가는 기본 경로를 생략해야 한다(SHALL).

#### Scenario: IPv4만 기본 경로를 받는다

- **WHEN** 두 체계가 있는 라우터의 `accept`에 `0.0.0.0/0`을 넣고 NB를 맞춘다
- **THEN** 이웃의 실제 경로 수신 여부를 기다리지 않고 자동 기본 경로는 `::/0`만 둔다

### Requirement: 게이트웨이의 VRF가 있는 노드만 세션을 맡는다

위트니스가 아닌 Linux 노드의 BGP 에이전트는 외부 주소를 서브넷과 짝지을 수 있고 로컬에 해당 VRF가 있는 라우터만 자기 FRR에 넣어야 한다(SHALL).

#### Scenario: 게이트웨이가 넘어간다

- **WHEN** BGP 라우터가 있을 때 두 노드 중 VRF가 있는 쪽이 바뀐다
- **THEN** 구성할 라우터가 클러스터에 있으면 통상 500ms 간격으로 다시 살펴 새 노드는 외부 포트의 MAC과 외부 주소로 구성하고 앞 노드는 대상에서 뺀다

#### Scenario: 데몬을 내린다

- **WHEN** 클러스터를 떠나지 않고 에이전트를 정상 종료한다
- **THEN** FRR은 그대로 두며 클러스터를 떠나는 종료면 빈 목록으로 정리를 시도한다

### Requirement: 노드에 설치한 관리자의 FRR과 함께 돌리지 않는다

노드는 맡을 라우터가 있어도 FRR을 찾지 못하거나 `frr.service`가 동작 중이면 전용 FRR의 실행 대상을 비우고 이유를 보고해야 한다(SHALL).

#### Scenario: 서비스가 이미 돈다

- **WHEN** `systemctl is-active frr.service`가 성공한다
- **THEN** 해당 라우터의 `NodeStatus.bgp`에 오류를 넣고 `sessions`를 비운다

#### Scenario: 설치되지 않았다

- **WHEN** FRR 실행 파일을 찾지 못한다
- **THEN** `FRR is not installed`를 포함한 오류를 보고하고 실패한 구성은 통상 5초 뒤 다시 시도한다

### Requirement: FRR 설정 변경을 적용하고 실패하면 다시 띄운다

노드는 설정을 `0600`으로 만들어 `frr:frr` 소유로 교체하고, 동작 중인 bgpd에 변경 적용이 실패하거나 이전 작업이 중단됐으면 bgpd를 다시 띄워야 한다(SHALL).

#### Scenario: 실시간 변경을 거절한다

- **WHEN** `vtysh`가 새 설정 차이를 받아들이지 못한다
- **THEN** 전용 bgpd를 재시작하고 전용 단위들을 시작한 뒤 `changing` 표시를 지운다

#### Scenario: 라우터와 EVPN이 모두 빠졌다

- **WHEN** 맡은 라우터도 적용할 EVPN도 없고 전용 실행 폴더가 남은 상태에서 빈 설정을 적용한다
- **THEN** 전용 단위들을 끄고 `orbivisor_bgp` 표 삭제를 시도한 뒤 실행 폴더를 치운다
- **AND** 적용이 끝나면 `orbivisor_evpn` 표도 지우려 한다

### Requirement: 한 노드의 FRR에서 라우터와 EVPN을 구분한다

노드는 라우터별 VRF와 EVPN을 한 bgpd 설정에 담고 한쪽을 빼도 다른 쪽의 설정을 남겨야 한다(SHALL).

#### Scenario: AS가 같은 EVPN만 뺀다

- **WHEN** AS 65010의 라우터 VRF를 그대로 두고 같은 AS의 EVPN을 뺀다
- **THEN** 변경 명령에 `no router bgp 65010`과 EVPN의 AS 경로 목록 삭제가 있고 `no router bgp 65010 vrf`는 없다

#### Scenario: 라우터 없이 EVPN만 남는다

- **WHEN** 마지막 라우터 VRF가 사라져도 이 노드가 적용할 EVPN이 있다
- **THEN** EVPN 설정이 남아 빈 설정으로 전용 FRR을 멈추는 절차를 밟지 않는다
- **AND** 더는 맡지 않는 포트를 치우다 실패해도 EVPN 필터와 FRR 구성을 계속 시도한다

#### Scenario: 한 라우터의 포트를 준비하지 못한다

- **WHEN** 라우터 하나의 포트 준비에 실패하고 FRR 설정 자체는 적용된다
- **THEN** 그 라우터를 설정에 남기고 상태에는 오류를 적으며 다른 라우터와 EVPN 세션은 따로 읽는다

### Requirement: 라우터용 BGP 장치에서 받을 패킷을 제한한다

노드는 라우터 BGP 장치를 준비하기 전에 `orbivisor_bgp` 표로 `oplb*`·`oplr*`의 입력을 제한하고 이 장치로 들어오거나 나가는 전달 패킷을 버려야 한다(SHALL).

#### Scenario: 라우터 장치로 들어오는 트래픽

- **WHEN** 라우터 BGP 장치나 그 VRF에서 노드로 들어오는 패킷을 이 표가 검사한다
- **THEN** 목적지 TCP 179, 출발지 TCP 179인 기존 연결, 목적지 UDP 3784·3785와 IPv6 이웃 요청·광고만 통과시킨다
- **AND** 노드는 해당 장치와 VRF를 firewalld의 실행 중인 `trusted` 영역으로 옮기려 시도한다

#### Scenario: EVPN도 함께 쓴다

- **WHEN** 라우터 장치에서 받은 TCP 179 패킷을 `orbivisor_evpn` 표가 검사한다
- **THEN** EVPN 이웃 주소를 검사하기 전에 이 표에서 돌아간다. 라우터 장치의 입력 제한은 그대로다

### Requirement: FRR에는 허용한 경로만 넣고 내보낸다

노드는 내부·외부 서브넷 및 광고 주소와 같거나 그보다 좁은 경로를 먼저 거르고 `accept`의 접두사와 그 아래만 받되 `/0`은 그 자체만 받으며 내보내기는 광고 목록과 정확히 같은 접두사만 허용해야 한다(SHALL).

#### Scenario: 허용 목록과 자기 서브넷

- **WHEN** 자기 서브넷이 `10.10.0.0/24`이고 IPv4에서 `0.0.0.0/0`과 `203.0.113.0/24`를 받는다
- **THEN** 수신 목록은 `deny 10.10.0.0/24 le 32`를 허용 줄보다 먼저 두고 `permit 0.0.0.0/0`, `permit 203.0.113.0/24 le 32`를 쓴다

#### Scenario: 허용하지 않은 경로

- **WHEN** 설정 생성기에 IPv6 이웃은 있지만 `own`·`accept`·광고 목록에 IPv6 접두사가 없는 입력을 준다
- **THEN** 수신과 송신의 IPv6 목록에 각각 `deny any`만 있다

### Requirement: 세션별 BFD와 접두사 한도를 설정한다

노드는 이웃마다 기본으로 BFD를 켜고 그 이웃의 주소 체계에 `maximum-prefix 1000 restart 10`을 설정해야 한다(SHALL).

#### Scenario: 이웃 둘

- **WHEN** 하나는 기본값이고 다른 하나는 `bfd: false`다
- **THEN** 첫 이웃에만 BFD 설정이 있고 양쪽 모두 접두사 한도 1000과 재시도 10분을 설정한다
- **AND** 타이머는 `3 9`, 접속 타이머는 5이고 라우터에 `graceful-restart`를 설정한다

### Requirement: 세션 상태가 달라질 때 시작 시각을 바꾼다

노드는 같은 라우터·이웃의 연결 여부가 그대로면 `since`를 유지해야 한다(SHALL). 라우터와 EVPN을 합쳐 수신·송신 수만 달라진 보고는 데몬의 첫 기록 또는 마지막 기록 뒤 60초가 지난 차례에 반영해야 한다(SHALL).

#### Scenario: 경로 수만 바뀐다

- **WHEN** 마지막 기록 뒤 60초가 되기 전에 `since`가 100인 연결에서 수신 수만 5에서 6으로 바뀐다
- **THEN** 시작 시각은 100이고 수 비교를 생략한 차례에는 기록을 바꾸지 않는다

#### Scenario: 끊어진다

- **WHEN** 같은 연결을 시각 200에 끊긴 것으로 읽는다
- **THEN** `established`는 `false`, `since`는 200이고 수 비교 없이도 변경으로 본다

#### Scenario: EVPN의 연결 상태도 달라진다

- **WHEN** 마지막 기록 뒤 60초 안에 라우터의 수신 수만 바뀌고 같은 차례에 EVPN 이웃의 연결이 끊긴다
- **THEN** 두 보고를 함께 갱신해 새 수신 수는 `NodeStatus.bgp`에, EVPN 세션은 `NodeStatus.evpn`에 적는다

#### Scenario: FRR 요약의 연결과 수

- **WHEN** 이웃이 `state=Established`, `pfxRcd=3`, `pfxSnt=2`이고 다른 이웃은 `Active`다
- **THEN** 첫 이웃의 `established`는 참이고 수신 3·송신 2이며 다른 이웃은 거짓이다

### Requirement: 지금 설정한 이웃만 상태에 보인다

API는 BGP를 켠 라우터에 온라인 노드의 보고가 있으면 맺어진 세션 수가 가장 많은 보고를 골라 지금 이웃만 `bgp_state.sessions`에 남겨야 한다(SHALL).

#### Scenario: 이웃에서 빠졌다

- **WHEN** 온라인 노드가 이웃 둘을 보고했지만 하나만 설정에 남아 있을 때 `GET /routers/{key}`를 `live=false`로 읽는다
- **THEN** 남은 이웃 하나의 `neighbor`, `established`, `since`, `received`, `sent`를 준다

#### Scenario: 보고 전이나 해제 뒤

- **WHEN** 노드가 아직 알리지 않았거나 BGP를 끈 뒤 읽는다
- **THEN** `bgp_state`가 없다

### Requirement: 루트 읽기 권한에 따라 광고 목록과 노드 정보를 가린다

API는 루트 `cluster.read`가 없으면 `advertised`를 빼고 보고한 노드 이름과 구체적인 오류를 감춰야 한다(SHALL).

#### Scenario: 라우터만 읽을 수 있다

- **WHEN** 노드가 실행 오류를 알렸을 때 `GET /routers`로 읽는다
- **THEN** `bgp_state.node`는 빈 글이고 오류는 `the gateway node cannot run BGP`다

### Requirement: 연결이 없는 이웃은 게이트웨이 노드의 경보로 센다

리더는 `router_bgp_down`을 노드별로 평가해 BGP 실행 오류가 있거나 설정된 이웃에 맺어진 세션이 없으면 그 노드에 참으로 판정해야 한다(SHALL).

#### Scenario: 이웃이 끊겼다

- **WHEN** 온라인 노드가 `edge`의 두 이웃 중 `172.24.4.2`만 끊겼다고 알린다
- **THEN** 경보에 라우터와 끊긴 주소가 들어가고 그 이웃을 설정에서 빼면 남은 보고만으로는 울리지 않는다

#### Scenario: 보고한 노드가 없다

- **WHEN** 온라인 노드 중 라우터를 보고한 곳이 없고 외부 physnet에 게이트웨이 후보가 있다
- **THEN** 후보 순위 첫 노드에 `no node runs BGP for it`을 적는다

#### Scenario: 규칙을 만든다

- **WHEN** `router-bgp`를 모두 지원하는 클러스터에서 기본 규칙을 구성한다
- **THEN** `default-router-bgp-down`은 `critical`, 60초이고 SDN 전용 규칙 묶음에 속하지 않는다

### Requirement: CLI는 BGP 전체를 교체하면서 지정하지 않은 이웃 비밀번호를 잇는다

CLI는 `router bgp set`에서 `--asn`과 `--neighbor`로 BGP 전체를 만들고 이전과 주소 문자열 및 AS가 같은 이웃의 비밀번호는 별도 지시가 없으면 가림값을 이어 보내야 한다(SHALL).

#### Scenario: 유지하거나 빼거나 다시 읽는다

- **WHEN** 같은 이웃에 비밀번호를 생략하거나 `password=none`을 주거나 `password-file`로 파일을 준다
- **THEN** 각각 기존 가림값을 보내거나 칸을 빼거나 파일 끝의 줄바꿈을 뺀 값을 보낸다
- **AND** 새 값은 `password-env`로도 읽고 명령줄의 직접 입력은 거절한다

#### Scenario: 이웃의 AS가 없다

- **WHEN** `--neighbor 172.24.4.1`을 준다
- **THEN** `asn=N is required`로 거절한다

#### Scenario: 광고와 수신을 고른다

- **WHEN** `--no-floating-ips --no-load-balancers --advertise-subnet 10.10.0.0/24 --accept 0.0.0.0/0`을 준다
- **THEN** 두 주소 광고를 끄고 지정한 내부 서브넷과 받을 접두사를 각각 배열로 보낸다

### Requirement: CLI의 조회와 해제는 기존 라우터를 읽는다

CLI는 `router bgp`에서 조회는 `live=false`의 라우터를 보여 주고 해제는 읽은 판으로 `bgp`를 비워야 한다(SHALL).

#### Scenario: 세션 조회

- **WHEN** `router bgp show edge`를 부른다
- **THEN** 글 출력에는 이웃별 연결 상태와 수신·송신 수 등이 있고 JSON 출력은 읽은 라우터 전체다

#### Scenario: 설정 해제

- **WHEN** `router bgp clear edge`를 부른다
- **THEN** `If-Match`로 읽은 판을 주고 `{"bgp":null}`을 보낸다

### Requirement: 웹은 권한과 입력을 확인하고 해제 전에 되묻는다

웹은 외부가 있는 라우터의 BGP 설정을 루트 `cluster.admin`에게만 열고 입력 오류가 있으면 저장을 막으며 해제는 확인을 거쳐야 한다(SHALL).

#### Scenario: 읽기 사용자

- **WHEN** BGP가 있는 라우터를 연다
- **THEN** 설정 변경과 끄기 단추가 없다

#### Scenario: 입력이 바뀐다

- **WHEN** 주소 없이 저장하거나 가려진 비밀번호를 둔 채 이웃의 AS를 바꾼다
- **THEN** 주소 입력이나 비밀번호 재입력을 요구한다

#### Scenario: 끄기를 확인한다

- **WHEN** 관리자가 끄기를 누르고 확인한다
- **THEN** `bgp: null`을 보낸다

### Requirement: 웹은 물리 라우터의 설정 예를 보인다

웹은 세션과 광고 목록을 보이고 이웃과 같은 체계의 외부 주소로 물리 라우터의 설정 예를 만들어야 한다(SHALL).

#### Scenario: 물리 라우터가 볼 주소

- **WHEN** 라우터 AS가 65010이고 외부 주소가 `203.0.113.100`일 때 예를 연다
- **THEN** `neighbor 203.0.113.100 remote-as 65010`이 있고 실제 비밀번호와 가림값은 없다

#### Scenario: 체계가 다르다

- **WHEN** IPv4 이웃에 맞는 외부 주소가 없고 IPv6 주소만 있다
- **THEN** 그 이웃의 예는 빈 글이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| BGP 설정을 보내려면 모든 노드가 지원해야 한다 | `crates/orbivisor-api/src/routing.rs::change_bgp` `crates/orbivisor-api/src/routing.rs::create_router` `crates/orbivisor-api/src/routing.rs::patch_router` | `crates/orbivisor-api/tests/router_bgp.rs::bgp_needs_every_node` | 시험 |
| 물리망에 보낼 설정을 바꾸려면 루트 권한이 있어야 한다 | `crates/orbivisor-api/src/routing.rs::change_bgp` `crates/orbivisor-api/src/routing.rs::require_bgp_admin` `crates/orbivisor-api/src/routing.rs::check_bgp_moves` `crates/orbivisor-api/src/routing.rs::patch_router` | `crates/orbivisor-api/tests/router_bgp.rs::only_the_cluster_admin_changes_bgp` | 시험 |
| 이웃은 외부 서브넷 안의 다른 주소여야 한다 | `crates/orbivisor-types/src/router/bgp.rs::validate` `crates/orbivisor-api/src/routing.rs::check_router` | `crates/orbivisor-types/src/router/bgp.rs::validates` `crates/orbivisor-api/tests/router_bgp.rs::neighbors_and_advertised_subnets_are_checked` | 시험 |
| 이웃과 AS 번호의 범위를 검사한다 | `crates/orbivisor-types/src/router/bgp.rs::validate` `crates/orbivisor-types/src/router/bgp.rs::check_asn` `crates/orbivisor-types/src/router/bgp.rs::check_neighbors` `crates/orbivisor-api/src/routing.rs::check_router` | `crates/orbivisor-types/src/router/bgp.rs::validates` | 시험 |
| 이웃 비밀번호와 설명의 길이를 제한한다 | `crates/orbivisor-types/src/router/bgp.rs::validate` `crates/orbivisor-types/src/router/bgp.rs::check_neighbors` | `crates/orbivisor-types/src/router/bgp.rs::validates` | 시험 |
| 비밀번호 가림값은 같은 이웃에게만 쓴다 | `crates/orbivisor-api/src/routing.rs::change_bgp` `crates/orbivisor-types/src/router/bgp.rs::keep_passwords` `crates/orbivisor-types/src/router/bgp.rs::redact` | `crates/orbivisor-types/src/router/bgp.rs::passwords_are_hidden_and_kept_for_the_same_neighbor` `crates/orbivisor-api/tests/router_bgp.rs::the_password_stays_hidden_and_with_its_neighbor` | 시험 |
| 비밀번호는 응답과 감사에 드러내지 않는다 | `crates/orbivisor-api/src/routing.rs::shown` `crates/orbivisor-api/src/routing.rs::bgp_note` `crates/orbivisor-api/src/routing.rs::router_change` `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-types/src/router/bgp.rs::redact_json` | `crates/orbivisor-api/tests/router_bgp.rs::the_password_stays_hidden_and_with_its_neighbor` `crates/orbivisor-types/src/router/bgp.rs::passwords_are_hidden_and_kept_for_the_same_neighbor` | 시험 |
| 라우터의 비밀번호는 봉인 대상이다 | `crates/orbivisor-types/src/sealed.rs::fields` `crates/orbivisor-types/src/sealed.rs::seal` | `crates/orbivisor-types/src/sealed.rs::every_secret_is_sealed_and_opens_again` | 시험 |
| 받을 접두사는 같은 체계의 이웃이 있어야 한다 | `crates/orbivisor-types/src/router/bgp.rs::validate` `crates/orbivisor-types/src/router/bgp.rs::speaks` | `crates/orbivisor-types/src/router/bgp.rs::validates` | 시험 |
| 알릴 내부 서브넷은 관리자가 직접 정한다 | `crates/orbivisor-types/src/router/bgp.rs::validate` `crates/orbivisor-api/src/routing.rs::change_bgp` `crates/orbivisor-types/src/router/bgp.rs::advertised` | `crates/orbivisor-types/src/router/bgp.rs::validates` `crates/orbivisor-api/tests/router_bgp.rs::neighbors_and_advertised_subnets_are_checked` | 시험 |
| 이 라우터를 지나는 주소만 알린다 | `crates/orbivisor-types/src/router/bgp.rs::advertised` `crates/orbivisord/src/router_bgp.rs::speakers` | `crates/orbivisor-types/src/router/bgp.rs::advertises_only_what_goes_through_the_router` | 시험 |
| 열린 게이트웨이에만 BGP용 경로를 만든다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::desired_observed` `crates/orbivisor-api/src/ovn_sync/nb.rs::router_row` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_bgp_router_gets_a_vrf_and_a_redirect_port` | 시험 |
| 받기로 한 기본 경로는 자동으로 넣지 않는다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::router_row` | `crates/orbivisor-api/src/ovn_sync/routing_tests.rs::a_bgp_router_gets_a_vrf_and_a_redirect_port` | 시험 |
| 게이트웨이의 VRF가 있는 노드만 세션을 맡는다 | `crates/orbivisord/src/router_bgp.rs::spawn` `crates/orbivisord/src/router_bgp.rs::run` `crates/orbivisord/src/router_bgp.rs::tick` `crates/orbivisord/src/router_bgp.rs::speakers` `crates/orbivisord/src/router_bgp.rs::shutdown` `crates/orbivisor-driver/src/bgp/mod.rs::vrfs` `crates/orbivisor-driver/src/bgp/mod.rs::ensure_port` `crates/orbivisor-driver/src/bgp/mod.rs::sync` | — | 코드 |
| 노드에 설치한 관리자의 FRR과 함께 돌리지 않는다 | `crates/orbivisor-driver/src/bgp/mod.rs::unsupported` `crates/orbivisor-driver/src/bgp/mod.rs::apply` `crates/orbivisord/src/router_bgp.rs::tick` `crates/orbivisord/src/router_bgp.rs::report` | — | 코드 |
| FRR 설정 변경을 적용하고 실패하면 다시 띄운다 | `crates/orbivisor-driver/src/bgp/mod.rs::sync` `crates/orbivisor-driver/src/bgp/mod.rs::apply` `crates/orbivisor-driver/src/bgp/mod.rs::write_config` `crates/orbivisor-driver/src/bgp/config.rs::changes` | — | 코드 |
| 한 노드의 FRR에서 라우터와 EVPN을 구분한다 | `crates/orbivisord/src/router_bgp.rs::tick` `crates/orbivisord/src/router_bgp.rs::report` `crates/orbivisor-driver/src/bgp/mod.rs::sync` `crates/orbivisor-driver/src/bgp/config.rs::config` `crates/orbivisor-driver/src/bgp/config.rs::changes` | `crates/orbivisor-driver/src/bgp/config.rs::evpn_changes_touch_only_what_changed` | 시험 |
| 라우터용 BGP 장치에서 받을 패킷을 제한한다 | `crates/orbivisor-driver/src/bgp/mod.rs::sync` `crates/orbivisor-driver/src/bgp/mod.rs::FILTER` `crates/orbivisor-driver/src/bgp/mod.rs::evpn_filter` `crates/orbivisor-driver/src/bgp/mod.rs::ensure_port` | — | 코드 |
| FRR에는 허용한 경로만 넣고 내보낸다 | `crates/orbivisord/src/router_bgp.rs::speakers` `crates/orbivisor-driver/src/bgp/config.rs::speaker` | `crates/orbivisord/src/router_bgp.rs::own_subnets_and_advertised_addresses_are_never_learned` `crates/orbivisor-driver/src/bgp/config.rs::the_config_filters_both_ways` | 시험 |
| 세션별 BFD와 접두사 한도를 설정한다 | `crates/orbivisor-types/src/router/bgp.rs::bfd` `crates/orbivisor-driver/src/bgp/config.rs::neighbor` `crates/orbivisor-driver/src/bgp/config.rs::speaker` | `crates/orbivisor-types/src/router/bgp.rs::storage_format_round_trips` `crates/orbivisor-driver/src/bgp/config.rs::the_config_filters_both_ways` | 시험 |
| 세션 상태가 달라질 때 시작 시각을 바꾼다 | `crates/orbivisord/src/router_bgp.rs::tick` `crates/orbivisord/src/router_bgp.rs::report` `crates/orbivisord/src/router_bgp.rs::keep_since` `crates/orbivisord/src/router_bgp.rs::differs` `crates/orbivisor-driver/src/bgp/mod.rs::parse_sessions` | `crates/orbivisord/src/router_bgp.rs::a_session_keeps_its_time_until_it_changes` `crates/orbivisor-driver/src/bgp/mod.rs::sessions_are_read_from_the_summary` | 시험 |
| 지금 설정한 이웃만 상태에 보인다 | `crates/orbivisor-api/src/routing.rs::bgp_state` `crates/orbivisor-api/src/routing.rs::router_view` | `crates/orbivisor-api/tests/router_bgp.rs::the_view_shows_the_gateway_nodes_sessions` | 시험 |
| 루트 읽기 권한에 따라 광고 목록과 노드 정보를 가린다 | `crates/orbivisor-api/src/routing.rs::get_router` `crates/orbivisor-api/src/routing.rs::list_routers` `crates/orbivisor-api/src/routing.rs::router_view` `crates/orbivisor-api/src/routing.rs::bgp_state` `crates/orbivisor-api/src/routing.rs::node_label` | — | 코드 |
| 연결이 없는 이웃은 게이트웨이 노드의 경보로 센다 | `crates/orbivisor-api/src/alerts/engine.rs::bgp_findings` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::AlertCondition` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/alerts.rs::a_gateway_without_its_bgp_session_raises_router_bgp_down` `crates/orbivisor-types/src/alert.rs::router_bgp_condition` | 시험 |
| CLI는 BGP 전체를 교체하면서 지정하지 않은 이웃 비밀번호를 잇는다 | `crates/orbivisorctl/src/routing.rs::router` `crates/orbivisorctl/src/routing.rs::patch_router` `crates/orbivisorctl/src/routing.rs::parse_neighbor` `crates/orbivisorctl/src/routing.rs::with_kept` `crates/orbivisorctl/src/routing.rs::bgp` | `crates/orbivisorctl/src/routing.rs::bgp_neighbors_keep_or_replace_their_password` | 시험 |
| CLI의 조회와 해제는 기존 라우터를 읽는다 | `crates/orbivisorctl/src/routing.rs::router` `crates/orbivisorctl/src/routing.rs::patch_router` `crates/orbivisorctl/src/routing.rs::print_bgp` | — | 코드 |
| 웹은 권한과 입력을 확인하고 해제 전에 되묻는다 | `web/src/routing/RoutersPage.tsx::RouterSheet` `web/src/routing/bgp/BgpSection.tsx::BgpSection` `web/src/routing/bgp/BgpSection.tsx::BgpEditor` `web/src/routing/bgp/NeighborFields.tsx::NeighborFields` `web/src/routing/bgp/form.ts::peeringErrors` `web/src/routing/bgp/form.ts::toNeighbors` `web/src/routing/bgp/form.ts::bgpErrors` `web/src/routing/bgp/form.ts::toBgp` | `web/src/routing/bgp/BgpSection.test.tsx` | 시험 |
| 웹은 물리 라우터의 설정 예를 보인다 | `web/src/routing/bgp/BgpSection.tsx::BgpState` `web/src/routing/bgp/form.ts::peerExample` | `web/src/routing/bgp/BgpSection.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 66의 라우터·외부 게이트웨이를 바탕으로 `docs/superpowers/specs/2026-12-29-plan184-bgp-design.md`가 이웃·광고·수신과 노드별 FRR을 더했다. 계획 185에서 같은 FRR이 EVPN도 맡으며, 이웃 검사·비밀번호 유지와 웹 입력란을 함께 쓴다.
- **문서와 코드의 차이**:
  - D-1419 — `docs/guide/network.md`의 IPv6 경로 설명과 한계에는 BGP 광고가 없다고 남아 있다. 같은 문서의 "라우터의 BGP"와 구현은 IPv6 이웃과 허용된 IPv6 접두사도 다룬다.
- **시험이 없는 시나리오**: "주소 체계가 다르다", "응답과 변경 이벤트"의 실제 watch 전달, "감사"의 로컬 AS 표기, "기본으로 알리는 주소"의 IPv6 호스트 길이, "보고한 노드가 없다", "유지하거나 빼거나 다시 읽는다"의 환경 변수, "광고와 수신을 고른다"의 전체 옵션 조합. 자료형 시험은 검사 결과를 보며 각 거절의 HTTP 변환까지 보지 않는다. FRR 시험은 설정 글과 변경 명령을 확인한다. "라우터 없이 EVPN만 남는다", "한 라우터의 포트를 준비하지 못한다", "EVPN의 연결 상태도 달라진다", 세션 수만 바뀐 보고의 60초 간격과 첫 기록은 코드로 확인했다. 구성 직후에는 곧바로 보고하고 보통 5초마다 세션을 읽는다.
- **다루지 않는 것**: 라우터와 폴더 권한은 `sdn-routers`, 유동 IP의 중앙 처리는 `floating-ips`, 외부 VTEP과 EVPN 이웃은 `evpn-zones`, 일반 봉인 절차는 `stored-secrets`, 경보 규칙 배포는 `alert-defaults`, 게이트웨이 후보 제외는 `sdn-two-node`.
- **남은 의문**: 이번 검토에서는 실제 FRR·OVN에서 게이트웨이를 바꾸거나 물리 라우터로 경로가 전파되는 시간과 패킷 흐름을 재지 않았다. `advertised`는 설정과 리소스에서 계산한 목록이며 이웃이 실제로 수신한 결과는 아니다.
