# network-topology

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 67, 132 · 안내서 `docs/guide/network.md#토폴로지`

## Purpose

네트워크 구성도는 네트워크·라우터·게이트웨이·부하 분산기·유동 IP·VM이 어떻게 이어졌는지를 그림 하나로 보인다. API가 부른 사람이 볼 수 있는
것만 담은 재료를 한 응답으로 주고, 웹이 그것을 위에서 아래로 층을 쌓은 그림이나 목록으로, CLI가 글 나무로 보인다. VM이 바깥까지 어느 길로
나가는지, 어느 네트워크에 무엇이 붙었는지 한눈에 보려는 운영자와 테넌트가 쓴다. 읽기만 하고 아무것도 바꾸지 않는다.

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

API는 `live`가 참일 때만, 담을 라우터에 외부가 있으면 게이트웨이 주인을, 담을 부하 분산기에 건강 검사가 있으면 멤버 건강을 OVN에서 읽고, 읽지 못해도 구성도를
200으로 답해야 한다(SHALL).

#### Scenario: `live`를 주지 않았다

- **GIVEN** 외부가 있고 게이트웨이 후보가 있는 라우터 `r1`과 건강 검사를 켠 부하 분산기 `web`이 있다
- **WHEN** `GET /network-topology`를 부른다
- **THEN** `r1`의 `gateway.state`는 `unknown`이고 `web`의 닿는 멤버의 `health`는 `unchecked`다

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
- **THEN** 라우터 카드에 활성 게이트웨이 `node-a`가 보인다

#### Scenario: 그사이 멤버가 바뀌었다

- **GIVEN** 살아 있는 응답의 둘째 멤버의 VM이나 주소가 그림의 둘째 멤버와 다르다
- **WHEN** 건강을 얹는다
- **THEN** 그 멤버의 건강은 그림의 값 그대로 둔다

#### Scenario: 처음부터 읽지 못한다

- **WHEN** 화면을 열어 처음 부른 `live=false`가 실패한다
- **THEN** 그림과 목록 대신 그 오류의 글이 나온다

### Requirement: 그림은 바깥에서 VM까지 위에서 아래로 층을 쌓는다

웹 화면은 공급자 네트워크, 라우터와 그 인터페이스 네트워크, 라우터 없는 SDN 네트워크, 단순 네트워크 차례로 층을 쌓고 저마다 네트워크 아래에 부하 분산기와 VM 카드를 놓되,
같은 자료이면 응답의 차례와 상관없이 같은 그림을 그려야 한다(SHALL).

#### Scenario: 층의 차례

- **GIVEN** 공급자 `ext`, 라우터 `r1`(인터페이스 `t1`·`t2`), 라우터 없는 `t3`, 단순 네트워크 `lan`이 있다
- **WHEN** 그림을 그린다
- **THEN** 위에서부터 `ext`, `r1`, `t1`, `t2`, `t3`, `lan` 차례이고 `r1`과 `ext`가 업링크 선으로 이어진다

#### Scenario: 휴대폰 폭

- **GIVEN** 공급자 네트워크 둘, 라우터 넷, VM 140대의 구성도다
- **WHEN** 그림을 폭 1440px·1024px·390px로 그린다
- **THEN** 세 폭 모두 카드끼리 겹치지 않고 그림 밖으로 나가지 않으며, 560px보다 좁은 390px에서는 카드가 한 열이다

### Requirement: 카드와 버스는 그 리소스의 지금 값을 보인다

웹 화면은 라우터 카드에 게이트웨이·NAT 주소·유동 IP 수·부하 분산기 수를, 네트워크 버스에 종류·CIDR·MTU와 옮기기의 진행 수를, VM 카드에 전원 색·그 네트워크의
주소·유동 IP를, 부하 분산기 카드에 VIP·외부 VIP·멤버 수를 보여야 한다(SHALL).

#### Scenario: 라우터 카드

- **GIVEN** `r1`의 외부 주소가 `203.0.113.2`이고 활성 게이트웨이는 `node-a`다. `r1`의 네트워크에 유동 IP가 붙은 VM 하나와 부하 분산기 하나가 있다
- **WHEN** 그림을 그린다
- **THEN** `r1`의 카드에 "활성 게이트웨이 node-a", "NAT 203.0.113.2", "유동 IP 1개", "부하 분산기 1개"가 나온다

#### Scenario: 게이트웨이 노드가 없는 라우터

- **WHEN** `gateway.state`가 `no-candidate`인 라우터를 그린다
- **THEN** 카드의 테두리가 경고 색이고 "게이트웨이 노드 없음"이 나온다

#### Scenario: VM 카드

- **GIVEN** `web`은 `t1`의 `10.10.0.2`와 `t2`의 `10.20.0.2`를 가졌고, `db`에는 유동 IP `203.0.113.120`이, `old`에는 주소가 없는 NIC 하나가 있다
- **WHEN** 그림을 그린다
- **THEN** `t1` 아래 `web`의 카드에는 `10.10.0.2`와 "NIC 2개"가, `db`의 카드에는 `203.0.113.120`이, `old`의 카드에는 주소 대신 전원 상태가 나온다
- **AND** 유동 IP의 `state`가 `unrouted`이면 그 주소가 경고 색이다

#### Scenario: 옮기는 중인 네트워크

- **GIVEN** 응답의 `lan`에 `moved`가 1, `total`이 2인 `migration`이 있다
- **WHEN** 그림이나 목록을 본다
- **THEN** `lan`의 이름 옆에 "SDN으로 옮기는 중: 2개 중 1개"가 경고 색으로 나온다

#### Scenario: 응답하지 않는 멤버

- **GIVEN** 부하 분산기의 멤버 둘 가운데 하나의 `health`가 `online`, 하나가 `offline`이다
- **WHEN** 그림을 그린다
- **THEN** 그 카드에 "2개 중 1개 살아 있음"이 위험 색으로 나온다

### Requirement: 여러 NIC를 가진 VM은 붙은 네트워크마다 카드가 있다

웹 화면은 VM을 NIC가 붙은 네트워크마다 카드 하나로 그리고, 꺼지거나 실패한 VM의 선은 점선으로 그려야 한다(SHALL).

#### Scenario: 두 네트워크에 붙은 VM

- **GIVEN** 켜진 VM `web`이 `t1`과 `t2`에, 꺼진 VM `db`가 `t1`에 붙어 있다
- **WHEN** 그림을 그린다
- **THEN** `web`의 카드가 `t1`과 `t2` 아래에 하나씩 있고 저마다 그 네트워크의 주소를 보인다
- **AND** `db`의 선은 점선이고 `web`의 선은 실선이다

#### Scenario: 한 네트워크에 NIC가 둘

- **WHEN** VM의 NIC 둘이 같은 네트워크에 붙어 있다
- **THEN** 카드는 하나이고 두 NIC의 주소를 함께 보인다

### Requirement: VM이 많은 네트워크는 접어 둔다

웹 화면은 한 네트워크의 VM이 24대(카드가 한 열이면 8대)를 넘으면 그보다 하나 적게만 카드로 그리고 나머지는 "VM N대 더 보기" 카드 하나로 접어야 한다(SHALL).

#### Scenario: VM 30대

- **GIVEN** `t3`에 VM 30대가 있다
- **WHEN** 넓은 화면에서 그림을 연다
- **THEN** 카드 23장과 "VM 7대 더 보기"가 있다
- **AND** 그것을 누르면 30대가 모두 보이고 끝에 "접기" 카드가 생기며, 키보드 초점은 새로 보인 첫 VM으로 간다

### Requirement: 라우터가 여럿이고 네트워크가 많으면 라우터 묶음을 접은 채 연다

웹 화면은 라우터가 둘 이상이고 라우터 아래 네트워크가 12개를 넘으면 라우터 묶음을 모두 접어 그 아래 네트워크와 VM 대신 라우터 카드에 네트워크 수와
VM 수를 보이고, 사용자가 펼치거나 접은 묶음은 다시 읽어도 그대로 두어야 한다(SHALL).

#### Scenario: 문턱

- **WHEN** 라우터 셋에 네트워크가 12개일 때와 15개일 때 그림을 연다
- **THEN** 12개면 펼친 채이고, 15개면 외부 네트워크와 라우터 카드 셋과 그 "펼치기" 단추만 있고 라우터 아래의 네트워크와 VM 카드는 없다
- **AND** 라우터가 하나면 네트워크가 20개여도 접지 않는다

#### Scenario: 펼친 뒤 VM이 늘었다

- **GIVEN** 접힌 그림에서 `r01`만 펼쳤다
- **WHEN** VM이 하나 늘어 그림을 다시 읽는다
- **THEN** `r01`은 펼친 채, 다른 라우터는 접힌 채다

### Requirement: 여러 라우터에 붙은 네트워크는 한 번만 그린다

웹 화면은 그림에서 라우터 둘 이상이 인터페이스로 가진 네트워크를 이름 차례로 펼친 첫 라우터 아래에만 그리고 "라우터 N개" 꼬리표와 나머지 라우터의 이름을 붙이되, 볼 수 있는
라우터만 세어야 한다(SHALL).

#### Scenario: 라우터 둘이 함께 쓴다

- **GIVEN** `net-00-00`이 `r00`과 `r01`에 붙어 있고 `r01`만 펼쳤다
- **WHEN** 그림을 그린다
- **THEN** `net-00-00`은 `r01` 아래에 한 번 있고 꼬리표는 "라우터 2개", 다른 라우터는 `r00`이다

#### Scenario: 다른 라우터를 볼 수 없다

- **GIVEN** 서버가 `r01`을 `hidden.routers`로만 알렸다
- **WHEN** 그림을 그린다
- **THEN** `net-00-00`에 꼬리표가 없다

### Requirement: 찾기와 거르기는 맞는 것과 바깥까지의 길만 남긴다

웹 화면은 찾는 말이 이름·주소·유동 IP에 든 VM과 그 네트워크, 이름·CIDR에 든 네트워크(이름이 맞은 라우터의 인터페이스와 이름·VIP·외부 VIP가 맞은 부하 분산기의 네트워크
포함)와 그 VM, 거기서 바깥까지의 라우터와 외부 네트워크만 남기고, 노드와 VM 상태로 거르면 VM만 거르며, 그림과 목록에 똑같이 걸어야 한다(SHALL).

#### Scenario: VM을 찾는다

- **GIVEN** VM `db`가 `t1`에 있고 `t1`은 `r1`을 거쳐 `ext`로 나간다
- **WHEN** 찾기에 `DB`를 넣는다
- **THEN** VM은 `db`만, 네트워크는 `t1`과 `ext`만, 라우터는 `r1`만 남는다
- **AND** `t1`의 부하 분산기 `web-lb`는 찾는 말에 맞지 않아도 남는다

#### Scenario: 네트워크를 찾는다

- **GIVEN** VM `web`이 `t1`과 `t2`에, `db`가 `t1`에 붙어 있고 두 네트워크 모두 `r1`을 거쳐 `ext`로 나간다
- **WHEN** 찾기에 `t2`를 넣는다
- **THEN** 네트워크는 `t2`와 `ext`만, VM은 이름이 맞지 않아도 `t2`에 붙은 `web`만 남는다

#### Scenario: 공급자 네트워크로 거른다

- **WHEN** 네트워크 거르기에서 `ext`를 고른다
- **THEN** `ext`와 그것을 외부로 쓰는 라우터만 남고 그 라우터의 다른 네트워크는 남지 않는다

#### Scenario: 맞는 것이 없다

- **WHEN** 찾기에 `no-such-thing`을 넣는다
- **THEN** 그림 대신 맞는 것이 없다는 한 줄이 나온다

#### Scenario: 감추기

- **WHEN** "단순 네트워크 감추기"와 "VM 감추기"를 켠다
- **THEN** 그림에 단순 네트워크와 VM 카드가 없고 부하 분산기 카드는 남는다

#### Scenario: 네트워크 폴더로 거른다

- **GIVEN** 네트워크 폴더 `/tenant-a`가 있다
- **WHEN** 네트워크 폴더 거르기에서 `/tenant-a`를 고른다
- **THEN** 그 폴더의 id를 `folder`에 주어 구성도를 다시 읽는다

#### Scenario: 고를 것이 없는 거르기

- **GIVEN** 노드를 볼 수 없어 응답의 VM에 `node`가 하나도 없고, 볼 수 있는 네트워크 폴더와 공간도 없다
- **WHEN** 구성도를 연다
- **THEN** 거르기에 노드와 네트워크 폴더가 없고 네트워크와 VM 상태만 있다

#### Scenario: 화면을 다시 연다

- **GIVEN** 찾기에 `db`를 넣고 라우터 `r1`에 초점을 두었다
- **WHEN** 같은 주소로 화면을 새로 연다
- **THEN** 초점은 `r1`에 그대로이고 찾기와 거르기는 비어 있다

### Requirement: 초점 보기는 고른 것과 바로 이웃만 남긴다

웹 화면은 라우터·네트워크·VM에서 F 키나 과녁 표시를 누르면 주소에 `?focus=<router|network|vm>:<id>`를 적고 라우터 묶음을 접지 않은 채 그것과 바로
이웃만 보이며, Esc나 "전체로"로 돌아가야 한다(SHALL).

#### Scenario: 라우터에 초점

- **GIVEN** `r00`에 네트워크 5개와 VM 10대가 있다
- **WHEN** `r00`에서 F를 누른다
- **THEN** 라우터는 `r00` 하나, 네트워크는 그 다섯과 외부만 보이고 위에 "네트워크 5개 · VM 10대"가 나온다

#### Scenario: 주소로 바로 연다

- **WHEN** `/networks/topology?focus=vm:<web의 id>`를 연다
- **THEN** `web`과 그 네트워크·라우터·외부, 그 네트워크의 부하 분산기 가운데 `web`을 멤버로 둔 것만 보이고 목록 보기도 같은 범위다

#### Scenario: VM이 많은 네트워크에 초점

- **GIVEN** 네트워크 `t3`에 VM 30대가 있다
- **WHEN** 넓은 화면에서 `t3`에 초점을 둔다
- **THEN** 카드 23장과 "VM 7대 더 보기"가 있다

#### Scenario: 초점 보기 안에서 찾고 접는다

- **GIVEN** `r00`에 초점을 두었다
- **WHEN** 찾기에 말을 넣거나 `r00`의 묶음을 접는다
- **THEN** 찾기는 `r00`과 그 이웃 안에서만 걸리고, 전체로 돌아가면 `r00`의 묶음은 초점을 두기 전에 펼치거나 접은 대로다

#### Scenario: 초점을 둘 수 없는 것과 키보드 초점

- **WHEN** `r00`에서 F를 눌러 초점 보기로 들어간다
- **THEN** 키보드 초점은 `r00`에 있고, `r00`과 부하 분산기에는 과녁 표시와 F가 없다
- **AND** 접힌 묶음 안의 네트워크에 초점을 두었다가 Esc로 돌아가면 키보드 초점은 그림의 첫 원소로 간다

#### Scenario: 볼 수 없는 대상

- **GIVEN** 주소의 라우터가 받은 구성도에 없다
- **WHEN** 화면을 연다
- **THEN** 이름 없이 "고른 항목이 구성도에 없습니다"라고 알리고 전체를 보인다

### Requirement: 구성도의 원소를 누르면 그 리소스의 화면이 열린다

웹 화면은 원소를 누르거나 Enter나 스페이스를 치면 SDN 네트워크와 공급자 네트워크는 그 자리의 서랍을, 라우터와 부하 분산기는 그 목록의 `?open=<id>`를, VM은 상세를, 단순 네트워크는 네트워크 목록을
열어야 한다(SHALL).

#### Scenario: 라우터

- **WHEN** 라우터 `r1`에 초점을 두고 Enter를 친다
- **THEN** `/routers?open=<r1의 id>`로 간다

#### Scenario: 단순 네트워크

- **WHEN** 단순 네트워크 `lan`을 누른다
- **THEN** `/networks`로 간다

#### Scenario: 목록의 유동 IP

- **WHEN** 목록 보기에서 유동 IP `203.0.113.120`을 누른다
- **THEN** `/floating-ips`로 간다

### Requirement: 그림의 탭 차례는 하나이고 화살표로 옮긴다

웹 화면은 그림의 원소 가운데 하나만 탭 차례에 두고, 왼쪽·오른쪽 화살표는 같은 줄의 이웃으로, 위·아래 화살표는 이웃 줄에서 가장 가까운 원소로 초점을 옮겨야 한다(SHALL).

#### Scenario: 라우터에서 아래로

- **GIVEN** 초점이 `r1`에 있다
- **WHEN** 아래 화살표를 누른다
- **THEN** 초점은 `r1`의 네트워크로 가고 그 원소만 `tabindex`가 0이다

#### Scenario: 줄의 끝

- **WHEN** 줄의 첫 원소에서 왼쪽 화살표를 누른다
- **THEN** 초점이 그대로다

#### Scenario: 화면 읽기 이름

- **GIVEN** `r1`에 인터페이스 둘이 있고 활성 게이트웨이가 `node-a`다
- **WHEN** 화면 읽기 프로그램이 `r1`의 카드를 읽는다
- **THEN** 이름은 "라우터 r1, 인터페이스 2개, 활성 게이트웨이 node-a"다

### Requirement: 가리킨 원소와 이어진 길을 밝힌다

웹 화면은 원소를 가리키거나 초점이 가면 그 원소에서 외부까지의 길, 바로 아래 것, 같은 VM의 다른 카드, 부하 분산기와 멤버의 짝을 밝게 하고 나머지를 옅게
해야 한다(SHALL).

#### Scenario: NIC가 둘인 멤버 VM

- **GIVEN** VM `web`이 `t1`과 `t2`에 붙어 있고 `web-lb`의 멤버다
- **WHEN** `t1` 아래의 `web` 카드를 가리킨다
- **THEN** `t2` 아래의 `web`, `t1`, `t2`, `r1`, `ext`, `web-lb`가 밝고 `db`와 `lan`은 옅다

### Requirement: 목록 보기는 그림과 같은 자료를 나무로 준다

웹 화면은 "목록"을 고르면 같은 구성도를 공급자 네트워크, 라우터, 라우터 없는 SDN 네트워크, 단순 네트워크의 나무 목록으로 보이고 고른 보기를 그 브라우저에 기억해야
한다(SHALL).

#### Scenario: 단순 네트워크만 있는 클러스터

- **GIVEN** SDN을 세우지 않았고 `lan`에 VM `web`이 있다
- **WHEN** 구성도를 열고 "목록"을 고른다
- **THEN** 단순 네트워크 묶음에 `lan`과 `web`이 있다

#### Scenario: 공급자 네트워크에 바로 붙은 VM

- **GIVEN** VM `edge`의 NIC가 공급자 네트워크 `ext`에만 있다
- **WHEN** 그림과 목록을 본다
- **THEN** 두 보기 모두 `ext` 아래에 `edge`가 있다

#### Scenario: 붙지 않은 유동 IP

- **GIVEN** 공급자 네트워크 `ext`에 어디에도 붙지 않은 유동 IP `203.0.113.121`이 있다
- **WHEN** 그림과 목록을 본다
- **THEN** 목록은 `ext` 아래에 그 주소와 상태를 적고, 그림은 `ext` 버스의 유동 IP 수에만 센다

#### Scenario: 다시 열기

- **GIVEN** 앞서 "목록"을 골랐다
- **WHEN** 같은 브라우저에서 구성도를 다시 연다
- **THEN** 목록으로 열린다

### Requirement: 웹은 빠진 것과 빈 구성도를 알린다

웹 화면은 `hidden`의 합이 0보다 크면 볼 수 없는 것의 수를, NIC가 모두 볼 수 없는 네트워크에 있는 VM이 있으면 그 수를 그림에서 빼고 따로 알리고, 네트워크가 하나도 없으면
그렇다고 알려야 한다(SHALL).

#### Scenario: 볼 수 없는 VM이 둘

- **GIVEN** 응답의 `hidden.vms`가 2이고 나머지는 0이다
- **WHEN** 구성도를 연다
- **THEN** "볼 수 없는 것 2개는 빠져 있습니다."가 나온다

#### Scenario: 볼 수 없는 네트워크에만 있는 VM

- **GIVEN** 응답에 `nics`가 빈 VM `ghost`가 있다
- **WHEN** 구성도를 연다
- **THEN** 그림과 목록에 `ghost`가 없고 그런 VM이 1대라고 알린다

#### Scenario: 네트워크가 없다

- **GIVEN** 네트워크가 없고 사용자가 어딘가에 `network.config`를 가졌다
- **WHEN** 구성도를 연다
- **THEN** 네트워크가 없다는 안내가 나오고 "네트워크 만들기"가 `/networks?create=1`로 이어진다

### Requirement: 큰 구성도는 좁혀 보라고 권한다

웹 화면은 받은 네트워크가 200개를 넘거나 볼 수 있는 네트워크에 NIC가 있는 VM이 2000대를 넘으면 초점 보기가 아닐 때 네트워크 폴더로 거르거나 VM을 감추라고 권하는 띠를 보여야 한다(SHALL).

#### Scenario: 네트워크 201개

- **WHEN** 네트워크 201개의 구성도를 연다
- **THEN** 띠가 보이고, 한 라우터로 초점 보기에 들어가면 사라진다
- **AND** 네트워크가 200개이고 VM이 2000대면 띠가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 구성도는 부른 사람이 볼 수 있는 것만 담고 나머지는 수만 알린다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoHidden` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |
| 네트워크마다 종류와 주소와 물리 망을 적는다 | `crates/orbivisor-api/src/topology.rs::network_kind` `crates/orbivisor-api/src/topology.rs::network_topology` | `crates/orbivisor-api/src/topology.rs::network_kinds` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 폴더로 거르면 그 폴더의 것과 그것이 가리키는 네트워크만 담는다 | `crates/orbivisor-api/src/topology.rs::subtree` `crates/orbivisor-api/src/topology.rs::network_topology` | `crates/orbivisor-api/src/topology.rs::subtrees_follow_parents_and_stop_on_cycles` `crates/orbivisor-api/tests/sdn_services.rs::load_balancers` | 시험 |
| 볼 수 없는 폴더로 거르면 없는 폴더와 같이 답한다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopologyQuery` | `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` | 시험 |
| VM은 담은 네트워크에 NIC가 있을 때만 그 NIC와 함께 담는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoVm` | — | 코드 |
| 노드 이름은 루트를 읽을 수 있을 때만 준다 | `crates/orbivisor-api/src/routing.rs::sees_nodes` `crates/orbivisor-api/src/topology.rs::network_topology` | — | 코드 |
| OVN의 지금 상태는 `live=true`일 때만 읽는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/routing.rs::hosting_all` `crates/orbivisor-api/src/load_balancers.rs::live_monitors` | — | 코드 |
| 라우터는 볼 수 있는 네트워크의 인터페이스와 외부만 적는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/topology.rs::TopoRouter` | — | 코드 |
| 라우터의 게이트웨이는 세 상태로 알린다 | `crates/orbivisor-api/src/topology.rs::GatewayState` `crates/orbivisor-api/src/routing.rs::routers_without_gateway` | — | 코드 |
| 부하 분산기의 멤버는 볼 수 없는 VM의 id와 주소를 뺀다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/load_balancers.rs::lb_view` | `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` | 시험 |
| 유동 IP는 공급자 네트워크와 볼 수 있는 VM을 함께 적는다 | `crates/orbivisor-api/src/topology.rs::network_topology` `crates/orbivisor-api/src/routing.rs::fip_state_names` | — | 코드 |
| 옮기는 중인 네트워크에는 진행 수를 붙인다 | `crates/orbivisor-api/src/topology.rs::TopoMigration` `crates/orbivisor-types/src/network_migration.rs::is_done` | — | 코드 |
| CLI는 라우터 아래에 네트워크와 VM을 나무로 적는다 | `crates/orbivisorctl/src/routing.rs::topology_lines` `crates/orbivisorctl/src/routing.rs::topology` `crates/orbivisorctl/src/access.rs::resolve_folder` | `crates/orbivisorctl/src/routing.rs::topology_groups_networks_under_routers` | 시험 |
| 웹은 그림과 살아 있는 상태를 따로 읽는다 | `web/src/topology/topology.ts::useTopology` `web/src/topology/topology.ts::TOPOLOGY_LIVE_MS` `web/src/topology/topology.ts::withLive` `web/src/api/live.ts::REFRESH_ON` `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/components/ListPending.tsx::ListPending` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 그림은 바깥에서 VM까지 위에서 아래로 층을 쌓는다 | `web/src/topology/vertical.ts::layoutVertical` | `web/src/topology/vertical.test.ts` | 시험 |
| 카드와 버스는 그 리소스의 지금 값을 보인다 | `web/src/topology/shapes.tsx::RouterCard` `web/src/topology/shapes.tsx::Bus` `web/src/topology/shapes.tsx::VmCard` `web/src/topology/shapes.tsx::LbCard` `web/src/topology/vertical.ts::layoutVertical` `web/src/topology/vertical.ts::networkDetail` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 여러 NIC를 가진 VM은 붙은 네트워크마다 카드가 있다 | `web/src/topology/vertical.ts::layoutVertical` | `web/src/topology/vertical.test.ts` | 시험 |
| VM이 많은 네트워크는 접어 둔다 | `web/src/topology/vertical.ts::layoutVertical` `web/src/topology/VerticalScene.tsx::VerticalScene` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 라우터가 여럿이고 네트워크가 많으면 라우터 묶음을 접은 채 연다 | `web/src/topology/vertical.ts::GROUP_FOLD_AT` `web/src/topology/VerticalScene.tsx::VerticalScene` `web/src/topology/shapes.tsx::RouterCard` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 여러 라우터에 붙은 네트워크는 한 번만 그린다 | `web/src/topology/vertical.ts::layoutVertical` | `web/src/topology/vertical.test.ts` | 시험 |
| 찾기와 거르기는 맞는 것과 바깥까지의 길만 남긴다 | `web/src/topology/vertical.ts::filterGraph` `web/src/topology/TopologyPage.tsx::TopologyPage` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 초점 보기는 고른 것과 바로 이웃만 남긴다 | `web/src/topology/vertical.ts::focusGraph` `web/src/topology/vertical.ts::focusOf` `web/src/topology/vertical.ts::parseFocus` `web/src/topology/TopologyPage.tsx::FocusBar` `web/src/topology/VerticalScene.tsx::VerticalScene` `web/src/topology/shapes.tsx::Shape` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 구성도의 원소를 누르면 그 리소스의 화면이 열린다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/shapes.tsx::Shape` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 그림의 탭 차례는 하나이고 화살표로 옮긴다 | `web/src/topology/vertical.ts::neighbor` `web/src/topology/shapes.tsx::Shape` `web/src/topology/labels.ts::itemLabels` | `web/src/topology/vertical.test.ts` `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 가리킨 원소와 이어진 길을 밝힌다 | `web/src/topology/vertical.ts::related` `web/src/topology/VerticalScene.tsx::glowStyle` | `web/src/topology/vertical.test.ts` `web/src/topology/vertical.perf.test.tsx` | 시험 |
| 목록 보기는 그림과 같은 자료를 나무로 준다 | `web/src/topology/TopologyList.tsx::TopologyList` `web/src/topology/TopologyPage.tsx::TopologyPage` | `web/src/topology/TopologyPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 웹은 빠진 것과 빈 구성도를 알린다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/topology.ts::withoutNicless` | `web/src/topology/TopologyPage.test.tsx` | 시험 |
| 큰 구성도는 좁혀 보라고 권한다 | `web/src/topology/TopologyPage.tsx::TopologyPage` `web/src/topology/topology.ts::withoutNicless` | — | 코드 |

## 확인 메모

- **계보**: 계획 67이 `GET /network-topology`, CLI, 2.5D 그림과 목록을 만들었다(`docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §12와 뒤의 리뷰 기록 — 살아 있는 상태를
  따로 읽기 I3, 멤버 주소와 폴더 404 M6). `docs/superpowers/specs/2026-11-30-vertical-topology-design.md`가 그림을 세로 층으로 바꾸고 2.5D 그림을 지웠다(안내서는 이것을 계획 78이라
  부르는데 `docs/superpowers/plans`의 계획 78은 백업 문서이고, 같은 가지에 함께 든 요청으로 한 줄만 적는다). 계획 132(`docs/superpowers/specs/2026-12-18-plan132-topology-scale-design.md`)가 라우터 묶음 접기, 초점 보기, "라우터 N개"
  꼬리표를 더했다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` "토폴로지"와 "한계" — 여러 라우터에 붙은 네트워크는 이름 차례로 처음 라우터 밑에 놓인다 — 접히지 않은 첫 라우터 밑에 놓인다(`docs/guide/web-ui.md`는 코드와
    같다). `web/src/topology/vertical.ts::layoutVertical`.
  - `docs/guide/network.md` "토폴로지" — "볼 수 없는 네트워크에만 있는 VM N대는 그리지 않습니다" — 화면의 글은 "볼 수 없는 네트워크에만 있는 VM N대는 표시하지 않습니다."다.
    `web/src/i18n/ko.json`.
  - `docs/guide/network.md` "토폴로지"의 CLI 설명 — `network topology`는 같은 자료를 글 나무로 보인다 — 글은 붙지 않은 유동 IP와 `nics`가 빈 VM, MTU·VLAN·physnet, VM의 노드, 유동 IP의
    상태를 적지 않고, 살아 있는 상태를 읽지 않는다(남은 의문). `crates/orbivisorctl/src/routing.rs::topology_lines`.
  - `docs/guide/web-ui.md`의 네트워크(옮기기) 줄과 계획 67 설계 §18 — 네트워크 목록 칩의 수는 구성도의 진행 수와 같다 — 칩은 볼 수 없는 VM의 기록을 뺀 것을, 구성도는 모두를 세어 그런 VM이
    있으면 다르다(남은 의문). `crates/orbivisor-api/src/network_migrations.rs::redact`, `crates/orbivisor-api/src/topology.rs::network_topology`.
  - `docs/guide/network.md` "토폴로지"와 `docs/guide/web-ui.md` 구성도 줄 — 유동 IP와 라우터 이름으로 찾는다 — 응답에 `vm`이 있는 유동 IP와 볼 수 있는 인터페이스가 있는 라우터만
    찾는다(남은 의문). `web/src/topology/vertical.ts::filterGraph`.
  - `docs/guide/network.md` "토폴로지"와 `docs/guide/web-ui.md` 구성도 줄 — "목록"이 같은 정보를 준다 — 목록에는 MTU·physnet·VLAN, 외부 VIP, 라우터의 유동 IP·부하 분산기 수가 없고, 붙지
    않은 유동 IP의 주소와 유동 IP의 상태 이름은 목록에만 있다(그림은 라우팅되지 않는 유동 IP를 경고색으로만 가른다). `web/src/topology/TopologyList.tsx::TopologyList`.
  - `docs/guide/web-ui.md` "SDN 화면" — 메뉴 항목의 이름이 "토폴로지 그림"이다 — "네트워크 구성도"다. `web/src/i18n/ko.json`.
  - `docs/superpowers/specs/2026-11-30-vertical-topology-design.md` "결정" — 물리 네트워크의 버스에 이름·physnet·VLAN·CIDR을 적는다 — CIDR이 있으면 physnet을 적지 않고 VLAN은 어느 때도
    나오지 않는다(남은 의문). `web/src/topology/vertical.ts::networkDetail`.
  - API 설명의 `TopoFip.vm`과 `TopoLbMember.vm` — 읽을 수 있을 때만 있다 — 읽을 수 있어도 폴더로 걸러 응답의 `vms`에 없으면 빠진다. `crates/orbivisor-api/src/topology.rs::network_topology`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - "네트워크마다 종류와…": `vlan`의 값, VXLAN, physnet과 MTU 칸. 브리지·VLAN·SDN과 공급자 네트워크는 `kind`만 단언한다.
  - "폴더로 거르면…": 하위 폴더는 폴더를 고르는 함수의 단위 시험만 있고, `t2`가 `networks`에 드는 것은 그 부하 분산기가 남는 것으로만 드러난다. "VM 폴더".
  - "볼 수 없는 폴더로…": 없는 폴더의 404와 "모르는 질의 칸". 시험은 상태 404만 본다.
  - "부하 분산기의 멤버는…": 시험의 단언은 `vm`과 `ip`가 null인지 보므로 부하 분산기가 통째로 빠져도 지난다. 시험의 사용자는 폴더 권한을 가진 공간 구성원이고 VIP 네트워크는 폴더가 없는
    공용 자원이라 그 자료에서는 빠지지 않는다. 부하 분산기가 남고 건강이 있는 것과 폴더로 거른 범위 밖의 멤버는 코드로 확인했다.
  - "CLI는…": "폴더와 JSON", "루트 폴더", "없는 폴더나 다른 종류의 폴더", "부하 분산기의 외부 VIP와 멤버". 시험 자료의 게이트웨이 `active`는 CLI가 실제로 받는 응답에는 나오지 않는다(남은
    의문).
  - "웹은 그림과…": 사건을 1초 모으는 것, 30초 주기, VM 밖의 사건, "그사이 멤버가 바뀌었다", "처음부터 읽지 못한다". 시험은 화면의 질의를 직접 버려 다시 읽게 한다.
  - "카드와 버스는…": 시험은 카드에 넘기는 값과 화면 읽기 이름을 단언한다. 색과 카드에 찍히는 글, "옮기는 중인 네트워크", "응답하지 않는 멤버"는 코드로만 봤다.
  - "여러 NIC를…": "한 네트워크에 NIC가 둘", 실패한 VM의 점선.
  - "찾기와 거르기는…": 부하 분산기의 이름·VIP·외부 VIP로 찾기, 맞지 않은 부하 분산기가 남는 것, "고를 것이 없는 거르기", "화면을 다시 연다".
  - "초점 보기는…": 과녁 표시를 누르기, 부하 분산기가 남는 것, "VM이 많은 네트워크에 초점", "초점 보기 안에서 찾고 접는다".
  - "구성도의 원소를…": 라우터 밖의 모두와 스페이스. "가리킨 원소와…": 나머지가 옅어지는 것. "목록 보기는…": "다시 열기", "붙지 않은 유동 IP".
  - "웹은 빠진 것과…": 만들기 단추가 `network.config`를 요구하는 것.
- **다루지 않는 것**:
  - 포트·본딩·VLAN·브리지에서 네트워크까지의 물리 사슬(`GET /topology/physical`)과 랜 장애 — `physical-network`. NUMA 토폴로지 — `node-topology`
  - 네트워크·라우터·부하 분산기·유동 IP의 목록과 바꾸기 — `networks`, `sdn-routers`, `load-balancers`, `floating-ips`. 멤버 건강의 뜻과 VIP 상태, 부하 분산기 보기의 멤버 가림 —
    `load-balancers`, 유동 IP 네 상태를 정하는 규칙 — `floating-ips`, 게이트웨이 후보와 주인을 정하는 규칙 — `sdn-gateway-nodes`
  - 한 네트워크가 라우터 하나의 인터페이스만 되는 규칙 — `sdn-routers`. API와 상태 머신(`crates/orbivisor-cluster/src/exclusive.rs`의 `router-net`)이 모두 막으므로 "여러 라우터에 붙은
    네트워크는…"의 두 시나리오는 시험이 꾸민 자료에서만 나온다
  - 옮기기의 기록과 계획, 막힌 까닭, 만들기와 지우기 — `network-migration`. 단계를 바꾸는 시작·멈춤·이어 하기·되돌리기·끝내기 — `network-migration-steps`. 변경 구독과 연결 — `watch-stream`
  - 폴더가 없는 네트워크를 공간 구성원이 볼 수 있는 규칙과 권한 셈 — `effective-permissions`, `permissions`. AI 도우미가 구성도를 읽는 도구 — `ai-tools`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: CLI의 글이 옮기는 중인 네트워크를 표시하지 않는다. 지금 동작 — `topology_lines`는 `migration`이 글일 때만 ` migrating: …`을 붙이는데 API는 객체를 준다. 의심하는 까닭 —
    표시하려는 코드와 시험이 있고, 시험은 `migration`을 글로 꾸민 자료를 써서 지난다. 앵커 — `crates/orbivisorctl/src/routing.rs::topology_lines`,
    `crates/orbivisor-api/src/topology.rs::TopoMigration`.
  - 결함 의심: 볼 수 있는 부하 분산기나 유동 IP가 알리지 않고 빠질 수 있다. 지금 동작 — VIP 네트워크나 공급자 네트워크를 볼 수 없으면 그 부하 분산기·유동 IP를 담지 않고
    `hidden.load_balancers`·`hidden.floating_ips`에도 세지 않는다. 그 네트워크가 읽을 수 없는 폴더에 있거나, 부른 사람이 폴더 권한 없이 그 객체에만 권한을 받았을 때 그렇다(폴더가 없는
    네트워크는 공간 구성원이 모두 읽는다). 의심하는 까닭 — 응답과 안내서는 뺀 것을 `hidden`에 센다고 하고, 같은 처지의 VM은 `nics`를 비워 남긴다. 앵커 —
    `crates/orbivisor-api/src/topology.rs::network_topology`, `crates/orbivisor-types/src/authz_eval.rs::object_target`.
  - 결함 의심: 공급자 네트워크의 VLAN 태그가 응답에 없다. 지금 동작 — `vlan`은 브리지 네트워크의 태그만 읽는데 공급자 네트워크의 태그는 `sdn.provider.vlan`에 있어, 태그가 있어도 `vlan` 칸이
    없고 그림에도 나오지 않는다. 의심하는 까닭 — 칸의 설명이 "VLAN 태그(VLAN·공급자)"이고 세로 층 설계와 웹 코드가 physnet과 함께 그리려 하며, 웹 시험은 공급자에 `vlan`을 넣은 꾸민 자료를 쓴다.
    앵커 — `crates/orbivisor-api/src/topology.rs::network_topology`, `crates/orbivisor-types/src/network.rs::Provider`, `web/src/topology/vertical.ts::networkDetail`.
  - 결함 의심: 옮기기의 진행 수가 볼 수 없는 VM의 NIC까지 센다. 지금 동작 — 옮기기는 볼 수 있고 그 안의 일부 VM은 볼 수 없는 사용자에게도 `moved`와 `total`이 모든 NIC의 수다. 이름은 나가지
    않는다. 의심하는 까닭 — `GET /network-migrations`는 같은 사용자에게 그 VM의 기록을 빼고, 안내서와 설계는 두 수가 같다고 한다. 앵커 —
    `crates/orbivisor-api/src/topology.rs::network_topology`, `crates/orbivisor-api/src/network_migrations.rs::redact`.
  - 결함 의심: 찾기가 화면에 있는 유동 IP와 라우터를 찾지 못한다. 지금 동작 — 붙지 않았거나 붙은 VM이 응답에 없는 유동 IP의 주소, 볼 수 있는 인터페이스가 하나도 없는 라우터의 이름은 맞는 것으로
    세지 않아 다른 것이 맞지 않으면 "맞는 것이 없습니다"가 나온다. 의심하는 까닭 — 거르지 않은 화면에는 있고 안내서는 유동 IP와 라우터 이름으로 찾는다고 한다. 앵커 —
    `web/src/topology/vertical.ts::filterGraph`.
  - 결함 의심: 건강을 모르는 멤버가 죽은 것처럼 보인다. 지금 동작 — 건강 검사가 없거나 OVN을 읽지 못해 멤버가 모두 `unchecked`이면 카드와 목록과 화면 읽기 이름이 "2개 중 0개 살아 있음"이라고
    한다. 의심하는 까닭 — `unchecked`인 멤버는 쓰이는 멤버이고 부하 분산기 목록은 검사하지 않은 수를 따로 센다. 앵커 — `web/src/topology/shapes.tsx::LbCard`,
    `web/src/topology/TopologyList.tsx::TopologyList`, `crates/orbivisor-api/src/load_balancers.rs::MemberHealth`.
  - 결함 의심: 네트워크가 없다는 안내가 맞지 않는 때가 있다. 지금 동작 — 응답의 `networks`가 비기만 하면 "네트워크가 없습니다"가 나온다. 볼 수 있는 라우터가 있어도 그리지 않고, 폴더로 거른 결과가
    비었을 때도 다른 폴더에 네트워크가 있는데 같은 글이다. 의심하는 까닭 — 찾기로 비었을 때는 맞는 것이 없다고 따로 알린다. 앵커 — `web/src/topology/TopologyPage.tsx::TopologyPage`.
  - 결함 의심: 단순 네트워크만 있는 구성도에서 "단순 네트워크 감추기"를 켜면 까닭 없이 빈 그림이나 빈 목록이 된다. 의심하는 까닭 — 찾기·거르기로 비었을 때는 한 줄로 알린다. 앵커 —
    `web/src/topology/TopologyPage.tsx::TopologyPage`, `web/src/topology/vertical.ts::layoutVertical`.
  - 의문: CLI는 `live`를 보내지 않아 게이트웨이는 늘 `unknown`이나 `no-candidate`이고 멤버는 `unchecked`나 `missing`뿐이다. 글에는 활성 노드를 적는 자리가 있어 `live`를 빠뜨린 것인지 OVN을
    읽지 않으려는 것인지 정하지 못했다. 앵커 — `crates/orbivisorctl/src/routing.rs::topology`.
  - 의문: OVN을 읽지 못해도 구성도의 응답과 화면에는 그 까닭이 없다(라우터 보기와 부하 분산기 보기에는 `live_error`가 있다). 화면에서는 게이트웨이를 모른다는 글만 보인다. 앵커 —
    `crates/orbivisor-api/src/topology.rs::network_topology`, `web/src/topology/topology.ts::useTopology`.
  - 의문: 초점 보기에서는 외부 네트워크 버스의 유동 IP 수가 전체 그림보다 작다. 붙지 않은 유동 IP와 남지 않은 VM의 유동 IP를 빼기 때문이다. 공급자 네트워크에 초점을 두면 라우터 카드의 유동
    IP·부하 분산기 수도 사라진다. 앵커 — `web/src/topology/vertical.ts::focusGraph`.
  - 의문: 목록 보기는 같은 네트워크에 NIC가 둘인 VM에서 첫 NIC의 주소만 보인다. 그림의 카드는 두 NIC의 주소를 모두 보이고, 안내서는 목록이 같은 정보를 준다고 한다. 앵커 —
    `web/src/topology/TopologyList.tsx::TopologyList`.
  - 의문: 외부가 없는 라우터도 카드와 목록에 "게이트웨이 읽지 않음"으로 나온다. API의 `unknown`이 외부가 없는 것과 읽지 않은 것을 함께 뜻해 화면이 가르지 않는다. 앵커 —
    `web/src/topology/TopologyList.tsx::gatewayText`, `crates/orbivisor-api/src/topology.rs::GatewayState`.
  - 의문: 아무 권한이 없는 사용자도 `folder` 없이 부르면 클러스터 전체에서 감춘 것의 수를 종류마다 받는다. 폴더로 거를 때는 남의 폴더의 감춘 수를 알 수 없게 404로 막으므로 전체 수는 괜찮다고 정한
    것인지 근거를 찾지 못했다. 앵커 — `crates/orbivisor-api/src/topology.rs::network_topology`.
  - 의문: 공급자 네트워크가 많으면 카드가 그림의 오른쪽을 넘는다. 왼쪽 여백이 공급자 네트워크마다 14px씩 늘어, 상수로 셈하면 라우터 아래의 카드가 폭 560px에서 22개부터 넘는다. 시험은 공급자 둘까지만
    본다. 앵커 — `web/src/topology/vertical.ts::layoutVertical`.
