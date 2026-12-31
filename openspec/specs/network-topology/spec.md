# network-topology

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 67, 132 · 안내서 `docs/guide/network.md#토폴로지`

## Purpose

네트워크 구성도는 사용자가 볼 수 있는 네트워크와 VM, 라우터, 부하 분산기, 유동 IP를 연결한다. 운영자는 웹에서 외부부터 VM까지의 통신 경로를 따라가거나
노드별 배치와 한 노드가 멈췄을 때의 영향을 살펴본다. CLI는 같은 API의 자료를 글 나무로 보여 준다. 구성도 자체는 연결 설정을 바꾸지 않는다.

## Requirements

### Requirement: 구성도는 부른 사람이 볼 수 있는 것만 담고 나머지는 수만 알린다

API는 `GET /network-topology`를 받으면 네트워크·라우터·부하 분산기·유동 IP·VM 가운데 부른 사람이 `system.read`를 가진 것만 담고, 가지지 못한 것은 이름
없이 종류마다 `hidden`에 수로만 적어야 한다(SHALL).

#### Scenario: 다른 팀의 네트워크가 있다

- **GIVEN** 네트워크 `a1`은 `/teamA`에, `secret`은 `/teamB`에 있고 사용자는 `/teamA`만 읽을 수 있다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** 200이고 `networks`에 `a1`이 있고 `secret`은 없다
- **AND** `hidden.networks`가 `secret`을 센다

#### Scenario: 아무 권한도 없는 사용자

- **GIVEN** 로그인은 했지만 어떤 권한도 없는 사용자다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** 403이 아니라 200이고 다섯 배열은 모두 비었다

#### Scenario: 옛 판 노드가 섞였다

- **GIVEN** 롤링 업그레이드 중이라 `sdn-services`를 알리지 않은 노드가 있다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** 409 `cluster_upgrading`으로 막지 않고 200으로 답한다

#### Scenario: 폴더로 거를 때 감춘 수

- **GIVEN** 사용자가 폴더 `tenant`는 읽지만 그 안의 부하 분산기 하나와 그 VIP 네트워크는 읽을 수 없고, 폴더 `other`에도 읽을 수 없는 부하 분산기가 둘 있다
- **WHEN** `folder`에 `tenant`의 id를 주어 구성도를 읽는다
- **THEN** `hidden.load_balancers`와 `hidden.networks`가 1이고 `other`의 것은 세지 않는다

### Requirement: 네트워크마다 종류와 주소와 물리 망을 적는다

API는 네트워크의 `kind`를 `provider`, `sdn`, `vxlan`, `vlan`, `bridge` 차례로 먼저 맞는 것으로 정하고, 서브넷의 CIDR을 `cidrs`에, 스펙에 적은 MTU를
`mtu`에, 공급자 네트워크의 물리 망 이름을 `physnet`에, 브리지 네트워크의 VLAN 태그를 `vlan`에 적어야 한다(SHALL).

#### Scenario: 브리지와 VLAN

- **GIVEN** `br0`의 네트워크 둘 가운데 하나만 VLAN 태그 10을 가졌다
- **WHEN** 구성도를 읽는다
- **THEN** 태그가 없는 것의 `kind`는 `bridge`, 있는 것은 `vlan`이고 `vlan`이 10이다

#### Scenario: 공급자 네트워크

- **GIVEN** physnet `ext`의 공급자 네트워크가 있다
- **WHEN** 구성도를 읽는다
- **THEN** `kind`는 `sdn`이 아니라 `provider`이고 `physnet`은 `ext`다

#### Scenario: MTU를 정하지 않은 네트워크

- **WHEN** 스펙에 MTU가 없는 네트워크가 있는 구성도를 읽는다
- **THEN** 기본 MTU를 채우지 않고 `mtu` 칸이 없다

### Requirement: 폴더로 거르면 그 폴더의 것과 그것이 가리키는 네트워크만 담는다

API는 `folder`를 받으면 그 폴더와 하위 폴더에 든 네트워크·라우터·부하 분산기·유동 IP, 그 라우터·부하 분산기·유동 IP가 가리키는 네트워크, 그 네트워크들에 NIC가
있는 VM만 담아야 한다(SHALL).

#### Scenario: 테넌트 폴더의 부하 분산기

- **GIVEN** 부하 분산기 `a`는 폴더 `tenant`에 있고, 그 VIP 네트워크 `t2`와 라우터 `r1`은 어느 폴더에도 없다
- **WHEN** `GET /network-topology?folder=<tenant의 id>`를 부른다
- **THEN** `load_balancers`에 `a`가 있고 `networks`에 `t2`가 있다
- **AND** `routers`는 비었다

#### Scenario: 하위 폴더

- **GIVEN** 폴더 `b`가 `a` 밑에, `c`가 `b` 밑에 있다
- **WHEN** `folder`에 `b`의 id를 준다
- **THEN** `b`와 `c`에 든 것을 담고, `a`에 바로 든 네트워크는 `b`나 `c`의 라우터·부하 분산기·유동 IP가 가리킬 때만 담는다

#### Scenario: VM 폴더

- **GIVEN** 부른 사람이 VM 폴더 `vms-a`를 읽을 수 있다
- **WHEN** `folder`에 `vms-a`의 id를 준다
- **THEN** 거절하지 않고 200이며 다섯 배열이 비고 `hidden`은 모두 0이다

### Requirement: 볼 수 없는 폴더로 거르면 없는 폴더와 같이 답한다

API는 `folder`가 없는 폴더이거나 부른 사람이 `system.read`를 갖지 못한 폴더이면 404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 남의 폴더

- **GIVEN** 사용자가 폴더 `tenant`만 읽을 수 있고 폴더 `other`가 있다
- **WHEN** `GET /network-topology?folder=<other의 id>`를 부른다
- **THEN** 404이고 감춘 수를 알리지 않는다

#### Scenario: 모르는 질의 칸

- **WHEN** `GET /network-topology?depth=2`를 부른다
- **THEN** 400이다

### Requirement: VM은 담은 네트워크에 NIC가 있을 때만 그 NIC와 함께 담는다

API는 템플릿이 아니고 범위 안의 네트워크에 NIC가 하나라도 있는 VM을 담되, `nics`에는 부른 사람이 볼 수 있는 네트워크의 NIC만 적어야 한다(SHALL).

#### Scenario: 볼 수 없는 네트워크에도 붙은 VM

- **GIVEN** 사용자가 VM `web`과 네트워크 `t1`은 읽지만 `web`의 둘째 NIC가 붙은 `mgmt`는 읽을 수 없다
- **WHEN** 구성도를 읽는다
- **THEN** `web`의 `nics`에는 `t1`의 NIC 하나만 있고 그 NIC의 주소가 `ips`에 있다

#### Scenario: NIC가 모두 볼 수 없는 네트워크에 있다

- **GIVEN** 사용자가 VM `ghost`는 읽지만 `ghost`의 NIC가 붙은 네트워크는 하나도 읽을 수 없다
- **WHEN** 구성도를 읽는다
- **THEN** `ghost`는 `vms`에 있고 `nics`는 빈 배열이다

#### Scenario: 템플릿

- **GIVEN** 템플릿 `base`가 `t1`에 NIC를 가졌다
- **WHEN** 구성도를 읽는다
- **THEN** `base`는 `vms`에도 `hidden.vms`에도 들지 않는다

#### Scenario: 리소스가 있는 네트워크에 붙지 않은 VM

- **GIVEN** VM `nat`의 NIC가 예약 이름 `user`(사용자 모드 NAT)에만 있다
- **WHEN** 구성도를 읽는다
- **THEN** `nat`은 `vms`에도 `hidden.vms`에도 들지 않는다

### Requirement: 노드 이름은 루트를 읽을 수 있을 때만 준다

API는 부른 사람이 루트의 `cluster.read`를 갖지 못했으면 VM의 `node`를 빼고 게이트웨이의 `node`를 빈 글로 주어야 한다(SHALL).

#### Scenario: 폴더만 읽는 사용자

- **GIVEN** 사용자가 켜진 VM `web`과 게이트웨이가 살아 있는 라우터 `r1`을 읽지만 루트 `cluster.read`는 없다
- **WHEN** `GET /network-topology?live=true`를 부른다
- **THEN** `web`에 `node` 칸이 없다
- **AND** `r1`의 `gateway`는 `state`가 `active`이고 `node`는 `""`다

#### Scenario: 꺼진 VM

- **GIVEN** 관리자가 부르고 VM `db`의 `status.phase`가 `stopped`다
- **WHEN** 구성도를 읽는다
- **THEN** `db`에 `node` 칸이 없다

### Requirement: OVN의 지금 상태는 `live=true`일 때만 읽는다

API는 `live`가 참일 때만, 담을 라우터에 외부가 있으면 게이트웨이 주인을, 건강 검사를 켠 부하 분산기가 있으면 프록시와 OVN의 관측을 함께 읽고 OVN 조회 실패만으로는 구성도 응답을 실패시키지 않아야 한다(SHALL).

#### Scenario: `live`를 주지 않았다

- **GIVEN** 외부가 있고 게이트웨이 후보가 있는 라우터 `r1`과 건강 검사를 켠 부하 분산기 `web`이 있다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** `r1`의 `gateway.state`는 `unknown`이고 `web`의 닿는 멤버의 `health`는 `unchecked`다

#### Scenario: 프록시가 실제로 요청을 받고 있다

- **WHEN** `live=true`이고 건강 검사를 켠 부하 분산기에 프록시 설정과 `status.proxy.serving=true`가 있다
- **THEN** 멤버 건강을 프록시 관측으로 판정한다. 직접 분산하는 경우에는 OVN 정보를 사용한다
- **AND** OVN 조회 오류는 관측 부재로 처리하되 프록시 자료를 모으는 함수가 돌려준 API 오류는 호출자에게 전달한다

#### Scenario: OVN을 읽지 못했다

- **GIVEN** 같은 라우터가 있고 OVN northbound DB에 닿지 않는다
- **WHEN** `GET /network-topology?live=true`를 부른다
- **THEN** 200이고 `r1`의 `gateway.state`는 `unknown`이다

### Requirement: 라우터는 볼 수 있는 네트워크의 인터페이스와 외부만 적는다

API는 라우터마다 `interfaces`에 응답의 `networks`에 든 네트워크의 id만 적고, 공급자 네트워크가 `networks`에 없으면 `external`을 주소까지 통째로 빼되 `gateway`는
그대로 주어야 한다(SHALL).

#### Scenario: 인터페이스 하나를 볼 수 없다

- **GIVEN** 라우터 `r1`의 인터페이스가 `t1`과 `secret`이고 사용자는 `r1`과 `t1`만 읽을 수 있다
- **WHEN** 구성도를 읽는다
- **THEN** `r1`의 `interfaces`에는 `t1`의 id만 있다

#### Scenario: 공급자 네트워크를 볼 수 없다

- **GIVEN** `r1`의 외부가 공급자 네트워크 `ext`의 `203.0.113.5`이고 사용자는 `ext`를 읽을 수 없다
- **WHEN** 구성도를 읽는다
- **THEN** `r1`에 `external` 칸이 없고 그 주소도 나오지 않는다
- **AND** `gateway.state`는 `ext`를 볼 수 있을 때와 같다

### Requirement: 라우터의 게이트웨이는 세 상태로 알린다

API는 외부가 있는 라우터의 게이트웨이 주인을 OVN에서 읽었으면 `active`와 그 노드로, 주인을 모르고 외부의 physnet을 준비한 게이트웨이 노드가 없으면 `no-candidate`로,
그 밖에는 `unknown`으로 알려야 한다(SHALL).

#### Scenario: 게이트웨이 노드가 없다

- **GIVEN** 라우터 `r1`의 외부가 physnet `ext`이고 그 physnet을 준비한 게이트웨이 노드가 하나도 없다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** `r1`의 `gateway.state`는 `no-candidate`이고 `node` 칸이 없다

#### Scenario: 외부가 없는 라우터

- **WHEN** 외부가 없는 라우터가 있는 구성도를 `live=true`로 읽는다
- **THEN** 그 라우터의 `gateway.state`는 `unknown`이고 `external` 칸이 없다

### Requirement: 부하 분산기의 멤버는 볼 수 없는 VM의 id와 주소를 뺀다

API는 부하 분산기마다 VIP·외부 VIP와 멤버의 건강을 주되, 멤버의 `vm`은 응답의 `vms`에 든 VM일 때만 적고 부른 사람이 읽을 수 없는 VM이면 `ip`도 빼야
한다(SHALL).

#### Scenario: 같은 포트에 프로토콜만 다른 리스너가 있다

- **WHEN** 443, 80, 443 포트의 리스너가 있는 부하 분산기를 구성도에 넣는다
- **THEN** `ports`에 `[80, 443]`을 담는다. 공개할 수 있는 멤버의 수와 관계없이 설정의 포트 번호를 정렬하고 중복을 뺀다

#### Scenario: 멤버 VM을 볼 수 없는 테넌트

- **GIVEN** 사용자가 폴더 `tenant`의 부하 분산기 `lb`는 읽지만 멤버인 VM `web1`은 읽을 수 없다
- **WHEN** `folder`에 `tenant`를 주어 구성도를 읽는다
- **THEN** `lb`의 그 멤버에 `vm`과 `ip`가 없다
- **AND** 관리자가 읽으면 같은 멤버의 `ip`가 있다

#### Scenario: 멤버 VM이 폴더로 거른 범위 밖에 있다

- **GIVEN** 부하 분산기 `a`는 폴더 `tenant`에 있고 VIP 네트워크는 `t2`다. 멤버 VM `web1`은 같은 라우터의 `t1`에만 붙어 있고 `t1`은 어느 폴더에도 없으며 부른 사람은 모두 읽을 수 있다
- **WHEN** `folder`에 `tenant`를 주어 구성도를 읽는다
- **THEN** `web1`은 `vms`에 없고 그 멤버에 `vm` 칸이 없지만 `ip`는 있다

### Requirement: 유동 IP는 공급자 네트워크와 볼 수 있는 VM을 함께 적는다

API는 유동 IP마다 주소와 공급자 네트워크의 id, `unattached`·`distributed`·`centralized`·`unrouted` 가운데 하나인 `state`를 주고, 붙은 VM은 응답의 `vms`에 든
VM일 때만 `vm`에 적어야 한다(SHALL).

#### Scenario: 볼 수 없는 VM에 붙은 유동 IP

- **GIVEN** 사용자가 유동 IP `203.0.113.120`과 그 공급자 네트워크는 읽지만 붙은 VM `db`는 읽을 수 없다
- **WHEN** 구성도를 읽는다
- **THEN** 그 유동 IP에 `vm` 칸이 없고 `state`는 `db`를 볼 수 있을 때와 같다

#### Scenario: 붙은 VM이 폴더로 거른 범위 밖에 있다

- **GIVEN** 유동 IP `f1`은 폴더 `tenant`에 있고, 붙은 VM `web`의 네트워크 `t1`은 어느 폴더에도 없으며 부른 사람은 모두 읽을 수 있다
- **WHEN** `folder`에 `tenant`를 주어 구성도를 읽는다
- **THEN** `networks`에는 `f1`의 공급자 네트워크만 있고 `f1`에 `vm` 칸이 없다
- **AND** `folder` 없이 읽으면 `f1`의 `vm`은 `web`의 id다

### Requirement: 옮기는 중인 네트워크에는 진행 수를 붙인다

API는 끝나지 않았고 부른 사람이 볼 수 있는 SDN 옮기기가 있는 원본 네트워크에 `migration`을 붙여 단계와 옮긴 NIC 수 `moved`, 막힌 것을 뺀 옮길 NIC 수
`total`을 주어야 한다(SHALL).

#### Scenario: 옮기는 중이다

- **GIVEN** `lan`을 `t1`으로 옮기는 `lan-to-t1`이 부른 사람이 볼 수 있는 VM들의 NIC 셋 가운데 하나를 옮겼고 하나는 막혔다
- **WHEN** 구성도를 읽는다
- **THEN** `lan`의 `migration`은 `name`이 `lan-to-t1`, `phase`가 `running`, `moved`가 1, `total`이 2이고 `target`은 `t1`의 id다

#### Scenario: 대상 네트워크를 볼 수 없다

- **GIVEN** 사용자가 `lan`과 옮기기는 읽지만 `t1`은 읽을 수 없다
- **WHEN** 구성도를 읽는다
- **THEN** `migration`은 있고 `target` 칸이 없다
- **AND** `folder`로 걸러 `t1`이 응답의 `networks`에 없을 때도 같다

#### Scenario: 되돌린 옮기기

- **GIVEN** `lan`의 옮기기 단계가 `rolled-back`이다
- **WHEN** 구성도를 읽는다
- **THEN** `lan`에 `migration` 칸이 없다

### Requirement: CLI는 라우터 아래에 네트워크와 VM을 나무로 적는다

CLI는 `orbivisorctl network topology`에서 라우터마다 게이트웨이와 외부, 그 아래 인터페이스 네트워크와 거기 붙은 부하 분산기·VM을 들여 적고, 라우터 없는 네트워크를
그 뒤에, 볼 수 없는 것의 수를 마지막 줄에 적어야 한다(SHALL).

#### Scenario: 라우터 하나와 단순 네트워크 하나

- **GIVEN** 라우터 `r1`의 외부는 `ext`의 `203.0.113.5`이고 인터페이스는 `t1`이며, `t1`에 부하 분산기 `web`과 유동 IP `203.0.113.9`가 붙은 VM `web1`이 있다. 단순 네트워크
  `lan`이 따로 있고 볼 수 없는 VM이 둘이다
- **WHEN** `orbivisorctl network topology`를 부른다
- **THEN** `router r1 (…) → ext 203.0.113.5` 밑에 `network t1 (sdn, 10.10.0.0/24)`, 그 밑에 `lb web vip 10.10.0.50 → …`와 `vm web1 (running) 10.10.0.11 fip 203.0.113.9`가 온다
- **AND** `network lan (bridge)`는 들여쓰지 않고 그 뒤에, 마지막 줄은 `not shown (no permission): 2 vms`다

#### Scenario: 폴더와 JSON

- **WHEN** `orbivisorctl network topology --folder /tenant-a --output json`을 부른다
- **THEN** 네트워크 폴더 `/tenant-a`의 id를 `folder`에 주어 읽고 응답을 그대로 JSON으로 찍는다

#### Scenario: 루트 폴더

- **WHEN** `--folder /`를 준다
- **THEN** `folder`를 보내지 않아 모든 폴더의 것을 읽는다

#### Scenario: 없는 폴더나 다른 종류의 폴더

- **WHEN** `--folder /none`이나 `--folder vm:/team`을 준다
- **THEN** `folder /none not found`나 `vm:/team is a vm folder; give a network folder` 오류로 끝나고 구성도를 읽지 않는다

#### Scenario: 부하 분산기의 외부 VIP와 멤버

- **GIVEN** 부하 분산기 `web`의 VIP는 `10.10.0.50`, 외부 VIP는 `203.0.113.130`이고 닿는 멤버가 볼 수 없는 VM 하나와 주소 `10.10.0.20` 하나다
- **WHEN** `orbivisorctl network topology`를 부른다
- **THEN** 그 줄은 `lb web vip 10.10.0.50 external 203.0.113.130 → - unchecked, 10.10.0.20 unchecked`다

### Requirement: 웹은 그림과 살아 있는 상태를 따로 읽는다

웹 화면은 `/networks/topology`의 그림을 `live=false`로 읽어 네트워크·라우터·부하 분산기·유동 IP·VM·옮기기 사건을 1초 모아 다시 읽고, 게이트웨이 주인과 멤버 건강은
`live=true`로 30초마다 따로 읽어 그림에 얹어야 한다(SHALL).

#### Scenario: VM이 바뀐다

- **GIVEN** 구성도가 열려 있고 살아 있는 상태를 한 번 읽었다
- **WHEN** VM 하나가 바뀌었다는 watch 사건이 온다
- **THEN** `live=false`를 다시 읽고 `live=true`는 다시 읽지 않는다

#### Scenario: 게이트웨이를 얹는다

- **GIVEN** `live=false` 응답의 `r1` 게이트웨이는 `unknown`, `live=true` 응답은 `active`에 `node-a`다
- **WHEN** 두 응답을 모두 받았다
- **THEN** `r1`을 선택하면 그림 아래 패널에 활성 게이트웨이 `node-a`가 보인다. 그림의 라우터 카드에는 연결된 네트워크 수가 보인다

#### Scenario: 그사이 멤버가 바뀌었다

- **GIVEN** 살아 있는 응답의 둘째 멤버의 VM이나 주소가 그림의 둘째 멤버와 다르다
- **WHEN** 건강을 얹는다
- **THEN** 그 멤버의 건강은 그림의 값 그대로 둔다

#### Scenario: 처음부터 읽지 못한다

- **WHEN** 화면을 열어 처음 부른 `live=false`가 실패한다
- **THEN** 두 보기 대신 그 오류의 글이 나온다

### Requirement: 웹은 빠진 것과 빈 구성도를 알린다

웹 화면은 `hidden`의 합이 0보다 크면 볼 수 없는 것의 수를, NIC가 모두 볼 수 없는 네트워크에 있는 VM이 있으면 그 수를 그림에서 빼고 따로 알리고, 네트워크가 하나도 없으면
그렇다고 알려야 한다(SHALL).

#### Scenario: 볼 수 없는 VM이 둘

- **GIVEN** 응답의 `hidden.vms`가 2이고 나머지는 0이다
- **WHEN** 구성도를 연다
- **THEN** 볼 수 없어 빠진 항목이 두 개라고 알린다

#### Scenario: 볼 수 없는 네트워크에만 있는 VM

- **GIVEN** 응답에 `nics`가 빈 VM `ghost`가 있다
- **WHEN** 구성도를 연다
- **THEN** 두 보기에 `ghost`가 없고 그런 VM이 1대라고 알린다

#### Scenario: 네트워크가 없다

- **GIVEN** 네트워크가 없고 사용자가 어딘가에 `network.config`를 가졌다
- **WHEN** 구성도를 연다
- **THEN** 네트워크가 없다는 안내가 나오고 "네트워크 만들기"가 `/networks?create=1`로 이어진다

### Requirement: 웹은 통신 경로와 노드 배치 중 고른 보기를 기억한다

`/networks/topology`는 `topology.mode`가 `nodes`일 때 노드 배치로, 나머지는 통신 경로로 열고 보기를 바꾸면 그 값을 저장해야 한다(SHALL).

#### Scenario: 보기만 바꾼다

- **WHEN** VM 이름을 검색하고 노드 배치로 전환한다
- **THEN** 두 보기에 같은 검색과 필터가 적용된다. 검색어와 필터는 주소에 쓰지 않는다
- **AND** 폴더는 서버에 보내며 네트워크·노드·전원 상태와 검색어는 받은 자료에 적용한다

### Requirement: 네트워크와 VM을 찾으면 바깥까지의 경로를 남긴다

웹은 검색어의 앞뒤 공백과 대소문자를 무시해 이름과 주소의 일부를 대조하고, 맞는 항목과 그 네트워크에 이어진 라우터와 외부를 남겨야 한다(SHALL).

#### Scenario: VM을 주소로 찾는다

- **WHEN** VM 이름·NIC 주소나 그 VM을 가리키는 유동 IP가 맞는다
- **THEN** VM과 그 NIC가 있는 네트워크를 남기고 연결된 라우터의 나머지 인터페이스를 덜어 낸다

#### Scenario: 네트워크나 서비스로 찾는다

- **WHEN** 네트워크 이름·CIDR, 라우터 이름, 부하 분산기 이름·VIP·외부 주소가 맞는다
- **THEN** 그 네트워크나 라우터의 내부 네트워크와 거기에 붙은 VM을 남긴다. 부하 분산기와 유동 IP는 남긴 네트워크 기준으로 거른다

#### Scenario: 다른 네트워크에 있는 대상을 찾는다

- **WHEN** `t1`의 부하 분산기 이름으로 검색하고 그 대상 VM은 `t2`에 있다
- **THEN** 대상 VM과 그 NIC의 네트워크도 남긴다. 반대로 대상 VM을 검색해도 그 VM으로 보내는 부하 분산기의 네트워크를 남긴다

#### Scenario: 노드나 전원 상태로 거른다

- **WHEN** 실행 중인 VM이 없는 노드에서 실행 중 상태로 거른다
- **THEN** VM만 제외되며 네트워크와 라우터는 남는다. `running`·`stopped`·`failed` 이외의 전원 값은 `busy`로 묶는다

### Requirement: 통신 경로는 외부와 라우터를 거쳐 네트워크로 이어진다

통신 경로는 공급자 네트워크를 이름순으로 놓고 각각에 연결된 라우터와 그 내부 네트워크를 배치해야 한다(SHALL).

#### Scenario: 내부 네트워크에 이르는 길이 여럿이다

- **WHEN** 서로 다른 라우터가 같은 네트워크를 가리킨다
- **THEN** 외부 묶음을 순회하면서 처음 만난 쪽에 네트워크를 한 번만 놓는다. 같은 외부 안에서 라우터는 이름순이다
- **AND** 공급자 네트워크에 VM이나 부하 분산기가 직접 붙으면 그 네트워크도 내부 열에 따로 나온다

#### Scenario: 라우터 응답에 외부 정보가 일부만 있다

- **WHEN** 한 라우터는 `external.network`가 네트워크 목록에 없고 다른 라우터는 `external`이 없다
- **THEN** 앞 라우터는 가려진 외부(`hidden`), 뒤 라우터는 외부 연결 없음(`none`)에 놓는다. 라우터에 붙지 않은 일반 네트워크는 격리된 망과 브리지·VLAN으로 나눈다

### Requirement: 대상을 부하 분산기 조합에 따라 묶고 나머지는 직접 연결로 보인다

웹은 한 네트워크 안에서 같은 부하 분산기들의 대상이 되는 멤버를 묶고, 어디에도 속하지 않는 VM을 별도로 놓아야 한다(SHALL).

#### Scenario: 한 VM에 리스너와 NIC가 여럿이다

- **WHEN** 같은 VM이 같은 네트워크의 두 NIC와 여러 리스너에 나온다
- **THEN** 한 네트워크 안에서 VM을 중복 표시하지 않고, 다른 네트워크에도 붙어 있으면 거기에도 표시한다
- **AND** 대상은 VM id, 없으면 주소로 합치며 둘 다 없으면 항목마다 남긴다. `offline`·`error`·`missing`이 있으면 그 상태를 우선한다

#### Scenario: 부하 분산기가 라우터를 거쳐 보낸다

- **WHEN** `t1`의 `web-lb`가 `r1`을 거쳐 `t2`의 `api`에 보낸다
- **THEN** `t1`에는 `t2` 대상 묶음을, `t2`에는 출발 부하 분산기와 대상 VM을 보인다. 부하 분산기를 선택하면 두 네트워크와 경유 라우터, 대상 VM을 함께 확인할 수 있다
- **AND** 대상 주소가 있는 NIC의 망을 먼저 택한다. 맞는 주소가 없으면 VIP와 같은 망, 보이는 라우터로 이어진 망, 첫 NIC의 망, VIP의 망 순으로 찾는다
- **AND** 대상 VM이나 그 망을 현재 그림에서 찾지 못하면 VIP 쪽에 멤버 정보만 둔다

#### Scenario: 대상마다 확인한 건강 상태가 다르다

- **WHEN** 화면에 VIP와 리스너 포트, 대상 상태를 표시한다
- **THEN** 모두 온라인인 경우와 장애 대상이 있는 경우를 구별하고, 장애 없이 확인하지 않은 대상이 섞이면 수만 보인다

### Requirement: 규모가 크면 네트워크마다 한 줄로 줄인다

통신 경로는 필터를 적용한 뒤 네트워크가 8개를 넘으면 기본적으로 네트워크마다 한 줄로 줄여야 한다(SHALL).

#### Scenario: 경계와 펼치기

- **WHEN** 네트워크가 8개에서 9개가 된다
- **THEN** 한 줄 표시로 바뀐다. 실패한 VM부터 최대 40개의 칸을 그리며 장애가 있는 대상을 구별한다
- **AND** 직접 펼치거나 그 안의 VM 또는 부하 분산기를 선택하면 해당 네트워크를 펼친다

#### Scenario: 펼친 묶음에 VM이 많다

- **WHEN** 묶음 안에 VM이 7~12대 있다
- **THEN** 처음 여섯 대와 그 밖의 선택된 VM을 보여 주고 전체 목록을 펼치거나 줄일 수 있다

#### Scenario: VM 수만 많다

- **WHEN** 네트워크 하나에서 VM 150대가 한 묶음에 속한다
- **THEN** 네트워크는 한 줄로 줄이지 않는다. 12대가 넘는 묶음은 상태별 수와 노드별 막대를 보이고 실패·응답 없는 대상 중 처음 6대와 거기에 없는 선택 VM을 카드로 보인다
- **AND** 노드는 처음 8개를 보이고 더 펼칠 수 있다. 50대인 노드를 고르면 24대씩 나누고 마지막 쪽에는 49~50번째가 보인다

### Requirement: 선택은 주소에 남으며 연결된 항목을 강조한다

웹은 `focus`의 종류가 `outside`·`external`·`router`·`network`·`lb`·`vm` 중 하나이고 콜론 뒤에 영문자·숫자·붙임표가 1~64자이면 현재 보기에서 해당 항목을 찾아 연결된 경로를 강조하고 나머지는 그대로 보여야 한다(SHALL).

#### Scenario: 부하 분산기를 선택하고 해제한다

- **WHEN** 부하 분산기를 누른다
- **THEN** `focus=lb:<id>`를 기록하고 네트워크와 라우터·외부, 멤버 VM을 강조한다. 대상이 아닌 VM은 흐려지지 않는다
- **AND** 같은 항목을 다시 누르거나 닫으면 다른 주소 인자는 유지하고 `focus`를 지운다

#### Scenario: 외부 묶음을 고른다

- **GIVEN** 호스트 브리지에 이어진 단순 네트워크 `lan`과 그 위의 VM `web`이 있다
- **WHEN** 통신 경로에서 물리 네트워크(호스트 브리지)를 누른다
- **THEN** `focus=outside:bridge`가 되고 묶음의 네트워크와 거기에 붙은 VM·부하 분산기를 강조한다
- **AND** 외부 연결 없음(`outside:none`)이나 가려진 외부(`outside:hidden`)를 고르면 그 묶음의 라우터와 화면 자료에 남은 모든 인터페이스의 네트워크도 포함한다

#### Scenario: 공급자 네트워크와 격리된 망을 구별한다

- **WHEN** 공급자 네트워크의 외부 카드를 누른다
- **THEN** `focus=external:<id>`로 그 네트워크와 거기에 연결된 라우터·내부망, 해당 망에 붙은 VM·부하 분산기를 강조한다
- **AND** `outside:provider`는 선택 대상으로 인정하지 않는다. 격리된 망에는 외부 단추를 그리지 않는다

#### Scenario: 네트워크 상자의 빈 곳을 누른다

- **WHEN** 한 줄로 줄인 네트워크나 펼친 네트워크의 빈 곳을 누른다
- **THEN** `focus=network:<id>`로 그 네트워크를 고른다. 펼치기·접기와 VM·부하 분산기 카드는 각각 따로 누를 수 있다

#### Scenario: 강조된 경로에 연결선을 그린다

- **WHEN** 출발 상자의 오른쪽과 도착 상자의 왼쪽 사이에 가로로 16픽셀 이상 여유가 있다
- **THEN** 양쪽이 모두 강조된 선은 굵기 3.5로 일반 선(1.75) 위에 그린다. 부하 분산기에서 대상 묶음으로 가는 선은 출발 부하 분산기의 강조를 따른다
- **AND** 외부 연결 없음에서 라우터로 가는 선은 화살표 없는 점선이다. 두 상자가 세로로 쌓여 가로 여유가 부족하면 선을 생략한다

#### Scenario: 주소가 가리키는 항목이 보이지 않는다

- **WHEN** 고른 id가 받은 자료에 없거나 현재 필터 밖이다
- **THEN** 전체 자료에도 없으면 이름 없이 찾을 수 없다고 알린다. 전체에는 있으나 필터 밖이면 선택 패널을 그리지 않는다

### Requirement: 선택 패널에서 경로 단계와 상세 화면을 연다

웹은 통신 경로 그림이나 노드 배치 표 아래에 선택 패널을 두고 연결된 항목을 단계별로 보여 주며, 개별 자원에는 상세 화면을 여는 단추를 제공해야 한다(SHALL).

#### Scenario: 주소에서 격리망 묶음을 선택한다

- **WHEN** `provider`·브리지·VLAN을 제외한 라우터 미배치 망이 있고 `?focus=outside:isolated`로 연다
- **THEN** 선택 패널 제목에 번역 키 대신 라우터 없는 네트워크를 뜻하는 이름이 표시된다

#### Scenario: 외부 묶음에서 연결된 자원으로 간다

- **WHEN** 물리 네트워크(호스트 브리지)를 고른다
- **THEN** 패널 제목은 그 묶음의 이름이고 상세 화면 열기 단추는 없다. 단계에는 공급자 네트워크·라우터·내부망·부하 분산기·VM 중 해당하는 것만 차례로 보인다
- **AND** 경로에서 VM을 고르면 VM의 전원 상태와 상세 화면 열기 단추가 보인다

#### Scenario: 경로에서 다른 항목을 고른다

- **WHEN** 해당 단계에 항목이 일곱 개 이상이다
- **THEN** 여섯 개까지 이름으로 표시하고 나머지 수를 알린다. 항목을 누르면 그쪽으로 선택이 바뀐다

#### Scenario: 상세 화면을 연다

- **WHEN** 라우터·부하 분산기·VM 가운데 하나를 선택하고 열기를 누른다
- **THEN** 라우터와 부하 분산기는 각각 목록의 `open` 인자로 id를 보내고 VM은 이름으로 상세 주소를 연다
- **AND** 목록에 있는 SDN·공급자 네트워크는 서랍을 열고, 단순 네트워크나 목록에 없는 네트워크는 네트워크 목록으로 이동한다

### Requirement: 문제 요약은 전체 응답에서 세 항목까지 이름을 보인다

웹은 폴더 범위로 읽은 자료에 네트워크가 있으면 화면 필터를 적용하기 전의 전체 수와 문제가 있는 항목을 요약해야 한다(SHALL).

#### Scenario: 문제가 네 건이다

- **GIVEN** 게이트웨이 후보가 없는 라우터 하나와 장애 대상이 있는 부하 분산기 하나, 실패 VM 두 대가 있다
- **WHEN** 요약을 표시한다
- **THEN** 라우터·부하 분산기·VM 순서로 처음 세 이름과 남은 한 건의 수를 보인다

### Requirement: 노드 배치는 네트워크별로 VM을 나눠 보인다

노드 배치는 네트워크 이름을 행으로, 응답에서 확인한 VM의 노드 이름을 열로 놓아야 한다(SHALL).

#### Scenario: 노드가 표시되지 않는 VM도 있다

- **WHEN** 현재 필터에 노드 이름이 없는 VM이 있다
- **THEN** 이름 있는 노드 열에 더해 별도 열을 둔다. 한 칸에는 고른 VM, 실패한 VM, 나머지 순으로 처음 네 대를 보인다. 더 보기를 누를 때마다 최대 20대씩 늘리고 모두 보이면 다시 네 대로 접을 수 있다
- **AND** 같은 네트워크에 NIC가 둘인 VM은 그 칸에 한 번만 넣는다

#### Scenario: 경로를 고른 채 장애 영향을 살핀다

- **GIVEN** 노드 배치 표에 선택한 경로의 네트워크 행과 관련 VM 카드가 강조되어 있다
- **WHEN** 열 머리의 노드 이름을 누른다
- **THEN** 행 강조를 끄고 해당 노드의 VM 카드만 배경으로 강조한다. `focus`와 선택 패널은 유지된다
- **AND** 같은 노드를 다시 누르면 원래 경로를 다시 강조한다

### Requirement: 노드를 고르면 그 노드가 멈출 때의 영향을 계산한다

노드 배치는 고른 노드의 VM과 게이트웨이, 그 VM을 잃으면 남은 대상 수가 줄어드는 부하 분산기를 조회 가능한 전체 구성도에서 계산하되 전체 응답이 없을 때는 검색 전의 현재 범위를 써야 한다(SHALL).

#### Scenario: 검색 또는 폴더 선택으로 대상 하나가 가려진다

- **WHEN** 노드의 정상 대상 두 대 중 한 대만 보이고 전체 구성도 조회가 끝난 뒤 노드를 선택한다
- **THEN** 화면 강조는 현재 보기 안에서 하고 장애 영향은 두 대를 모두 잃는 2→0으로 보인다. 폴더 밖이라도 전체 조회에서 읽을 수 있는 대상은 계산에 포함한다

#### Scenario: 남는 대상 수에 따라 나눈다

- **WHEN** 선택한 노드의 VM이 한 부하 분산기의 마지막 사용 가능 대상이고 다른 부하 분산기에는 다른 노드의 대상이 남는다
- **THEN** 남은 수가 0인 경우와 감소만 한 경우를 나누고 해당 노드가 게이트웨이인 라우터를 함께 보인다
- **AND** 장애로 분류한 멤버는 계산에서 제외하며 HA로 다른 노드에 다시 켜질지 예측하지 않는다. 같은 노드를 다시 누르면 선택을 푼다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 구성도는 부른 사람이 볼 수 있는 것만 담고 나머지는 수만 알린다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoHidden` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |
| 네트워크마다 종류와 주소와 물리 망을 적는다 | `crates/orbivisor-api/src/topology.rs::network_kind` `crates/orbivisor-api/src/topology.rs::network_topology` | `crates/orbivisor-api/src/topology.rs::network_kinds` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 폴더로 거르면 그 폴더의 것과 그것이 가리키는 네트워크만 담는다 | `crates/orbivisor-api/src/topology.rs::subtree` `crates/orbivisor-api/src/topology.rs::network_topology` | `crates/orbivisor-api/src/topology.rs::subtrees_follow_parents_and_stop_on_cycles` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 볼 수 없는 폴더로 거르면 없는 폴더와 같이 답한다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopologyQuery` | `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` | 시험 |
| VM은 담은 네트워크에 NIC가 있을 때만 그 NIC와 함께 담는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoVm` | — | 코드 |
| 노드 이름은 루트를 읽을 수 있을 때만 준다 | `crates/orbivisor-api/src/routing.rs::sees_nodes` `crates/orbivisor-api/src/topology.rs::network_topology` | — | 코드 |
| OVN의 지금 상태는 `live=true`일 때만 읽는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/routing.rs::hosting_all` `crates/orbivisor-api/src/load_balancers.rs::live_health` `crates/orbivisor-api/src/load_balancers.rs::views` `crates/orbivisor-api/src/load_balancers.rs::lb_view` | — | 코드 |
| 라우터는 볼 수 있는 네트워크의 인터페이스와 외부만 적는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoRouter` | — | 코드 |
| 라우터의 게이트웨이는 세 상태로 알린다 | `crates/orbivisor-api/src/topology.rs::GatewayState` `crates/orbivisor-api/src/routing.rs::routers_without_gateway` | — | 코드 |
| 부하 분산기의 멤버는 볼 수 없는 VM의 id와 주소를 뺀다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/topology.rs::TopoLb` | `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` | 시험 |
| 유동 IP는 공급자 네트워크와 볼 수 있는 VM을 함께 적는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/routing.rs::fip_state_names` | — | 코드 |
| 옮기는 중인 네트워크에는 진행 수를 붙인다 | `crates/orbivisor-api/src/topology.rs::TopoMigration` `crates/orbivisor-types/src/network_migration.rs::is_done` | — | 코드 |
| CLI는 라우터 아래에 네트워크와 VM을 나무로 적는다 | `crates/orbivisorctl/src/routing.rs::topology_lines` `crates/orbivisorctl/src/routing.rs::topology` `crates/orbivisorctl/src/access.rs::resolve_folder` | `crates/orbivisorctl/src/routing.rs::topology_groups_networks_under_routers` | 시험 |
| 웹은 그림과 살아 있는 상태를 따로 읽는다 | `web/src/topology/topology.ts::useTopology` `web/src/topology/topology.ts::TOPOLOGY_LIVE_MS` `web/src/topology/topology.ts::withLive` `web/src/api/live.ts::REFRESH_ON` `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/components/ListPending.tsx::ListPending` `web/src/topology/PathView.tsx::PathView` `web/src/topology/SelectionPanel.tsx::SelectionPanel` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 웹은 빠진 것과 빈 구성도를 알린다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/topology.ts::withoutNicless` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 웹은 통신 경로와 노드 배치 중 고른 보기를 기억한다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/model.ts::filterGraph` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 네트워크와 VM을 찾으면 바깥까지의 경로를 남긴다 | `web/src/topology/model.ts::filterGraph` `web/src/topology/model.ts::powerGroup` `web/src/topology/TopologyPage.tsx::TopologyPage` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 통신 경로는 외부와 라우터를 거쳐 네트워크로 이어진다 | `web/src/topology/model.ts::pathBands` `web/src/topology/PathView.tsx::PathView` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 대상을 부하 분산기 조합에 따라 묶고 나머지는 직접 연결로 보인다 | `web/src/topology/model.ts::membersOf` `web/src/topology/model.ts::isDown` `web/src/topology/model.ts::insides` `web/src/topology/model.ts::vmsByNetwork` `web/src/topology/parts.tsx::healthText` `web/src/topology/parts.tsx::vipText` `web/src/topology/PathView.tsx::PathView` `web/src/topology/model.ts::targetNetwork` `web/src/topology/model.ts::routerBetween` `web/src/topology/PathView.tsx::NetworkBlock` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 규모가 크면 네트워크마다 한 줄로 줄인다 | `web/src/topology/model.ts::isMany` `web/src/topology/PathView.tsx::PathView` `web/src/topology/PathView.tsx::NetworkLine` `web/src/topology/PathView.tsx::VmList` `web/src/topology/PathView.tsx::VmSummary` `web/src/topology/model.ts::byNode` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 선택은 주소에 남으며 연결된 항목을 강조한다 | `web/src/topology/model.ts::parseSelection` `web/src/topology/model.ts::relatedTo` `web/src/topology/model.ts::pathBands` `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/PathView.tsx::PathView` `web/src/topology/PathView.tsx::OutsideBox` `web/src/topology/PathView.tsx::NetworkBlock` `web/src/topology/PathView.tsx::NetworkLine` `web/src/topology/PathView.tsx::Wires` `web/src/topology/parts.tsx::Card` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 선택 패널에서 경로 단계와 상세 화면을 연다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/SelectionPanel.tsx::SelectionPanel` `web/src/topology/model.ts::relatedTo` `web/src/i18n/ko.json` `web/src/topology/model.ts::pathBands` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 문제 요약은 전체 응답에서 세 항목까지 이름을 보인다 | `web/src/topology/model.ts::problemsOf` `web/src/topology/model.ts::isDown` `web/src/topology/TopologyPage.tsx::TopologyPage` | `web/src/topology/model.test.ts` | 시험 |
| 노드 배치는 네트워크별로 VM을 나눠 보인다 | `web/src/topology/NodeView.tsx::NodeView` `web/src/topology/model.ts::vmsByNetwork` `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/parts.tsx::VmCard` `web/src/topology/parts.tsx::Card` `web/src/topology/NodeView.tsx::CellVms` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 노드를 고르면 그 노드가 멈출 때의 영향을 계산한다 | `web/src/topology/model.ts::impactOf` `web/src/topology/model.ts::membersOf` `web/src/topology/NodeView.tsx::NodeView` `web/src/topology/NodeView.tsx::ImpactPanel` `web/src/topology/TopologyPage.tsx::TopologyPage` | `web/src/topology/model.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 67의 조회와 CLI를 유지한다. `637688b3`에서 계획 132의 세로 그림·목록과 접기 방식을 통신 경로·노드 배치로 교체했다.
  `470d77ca`에서 외부 묶음도 고를 수 있게 하고 관련 항목만 강조하며 패널을 그림 아래에 놓았다.
- **문서 대조** — `D-968`~`D-974`·`D-976`·`D-977`. 안내서의 예전 크기 경고와 새 보기의 접기 경계를 구분한다(`D-1430`).
  `docs/guide/web-ui.md`에는 옆 칸과 관련 항목만 남는다는 설명이 남아 있다(`D-1448`). `docs/guide/network.md`의 선택 종류와 상세 열기 설명에는 `outside` 예외가 빠졌다(`D-1449`).
  `docs/guide/network.md`의 한계 절은 네트워크마다 약 24장이라고 하나 `web/src/topology/PathView.tsx::VmSummary`의 24대는 펼친 노드의 한 쪽 기준이다.
- **시험이 없는 시나리오** — `ports`의 정렬·중복 제거, 이름 없는 멤버의 키, 칸·단계별 최대 표시 수, 필터 밖 선택과 상세 이동의 모든 조합은 코드로 대조했다.
  `web/src/topology/TopologyPage.test.tsx`는 브리지 선택·VM 강조·상세 단추 생략과 부하 분산기 선택 시 비대상 VM의 표시를 단언한다.
  NIC 선택 순위, 12대·8개 경계와 접은 뒤의 수, 외부 종류별 주소, 상자의 빈 곳 클릭 범위, 선 굵기·생략, 패널 배치, 노드 선택 시 강조 우선순위는 코드로 확인했다.
  `web/src/topology/model.test.ts`의 `hidden`은 외부 id를 남기고 공급자 네트워크만 뺀 모의 자료다.
- **다루지 않는 것** — 물리 포트·네트워크 레일은 `infra-map-layers`, 네트워크 변경은 `networks`와 `sdn-routers`, 실제 접속 통계는 `lb-metrics`가 맡는다.
- **기존 의문** — `Q-1342`~`Q-1345`·`Q-1350`·`Q-1351`·`Q-1355`의 API·CLI 범위는 유지한다. `Q-1346`~`Q-1349`·`Q-1352`~`Q-1354`·`Q-1356`은 대장에서 새 화면과 구분했다.
- **남은 의문** — `Q-1354`에서 API는 읽지 못하는 공급자의 `external`을 통째로 뺀다. 화면은 이를 `none`으로 묶지만 라우터를 선택하면 게이트웨이 상태가 활성일 수도 있다.
- **재검증** — `Q-1988` 검색·폴더 범위와 장애 계산을 분리했다. `Q-2001` 격리망 묶음을 직접 여는 경우 제목 번역을 추가했다.
- **이전 의문** — `Q-1989` 이전 응답처럼 `ports`를 빼면 `vipText`에서 `TypeError`가 난다. 펼친 네트워크와 관련 부하 분산기를 담은 선택 패널이 이 함수를 부르며, 접힌 줄과 노드 배치 표 자체는 부르지 않는다.
