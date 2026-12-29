# sdn-setup

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 65, 67, 74, 92, 186 · 안내서 `docs/guide/network.md#설정하기`

## Purpose

SDN은 Orbivisor가 노드에 설치하고 구성하는 OVN이다. 이 capability는 그 중앙(NB·SB 데이터베이스의 Raft 클러스터와 northd)을 손으로
세우고, 더하고, 빼고, 꺼진 중앙을 내쫓고, 상태와 정족수를 보는 일을 맡는다. 클러스터 관리자가 API·CLI(`sdn`)·웹 `/sdn`으로 쓰며,
자동 관리도 같은 작업을 만든다.

## Requirements

### Requirement: SDN의 상태는 설정 전에도 읽을 수 있다

API는 `GET /sdn`에 단계(`phase`), 중앙마다의 주소와 Raft 역할·northd, OVN 판, 마지막 동기화, 끝나지 않은 SDN Task, 위트니스가 아닌
노드마다의 chassis 상태를 200으로 답하고, SDN을 세운 적이 없으면 `phase`를 빼야 한다(SHALL).

#### Scenario: 설정 전

- **GIVEN** `Sdn` 리소스가 없다
- **WHEN** `GET /sdn`을 부른다
- **THEN** 200이고 `phase`가 없으며 `centrals`는 빈 배열이다
- **AND** `chassis`에는 위트니스를 뺀 노드가 이름 순으로 있다

#### Scenario: 세우는 중

- **GIVEN** `sdn-init` Task가 만들어졌고 끝나지 않았다
- **WHEN** `GET /sdn`을 부른다
- **THEN** `phase`는 `bootstrapping`이고 `tasks`는 그 Task의 id 하나다

#### Scenario: 준비된 뒤

- **WHEN** 중앙이 있는 준비된 SDN을 읽는다
- **THEN** `phase`는 `ready`이고 `centrals[]`마다 `node`·`name`·`address`와, 노드가 알렸으면 `health`의 `nb`·`sb`·`northd_active`가 있다
- **AND** 중앙 노드의 기록이 없으면 `name`은 노드 id다

#### Scenario: 중앙 노드가 꺼졌다

- **GIVEN** `leader`를 알리던 중앙 노드가 오프라인이 됐다
- **WHEN** `GET /sdn`을 부른다
- **THEN** 그 중앙의 `health`는 마지막으로 알린 값 그대로다(온라인인지는 노드 상태로 본다)

### Requirement: 목록 밖에서 중앙 DB를 가진 노드를 따로 보인다

API는 준비된 SDN에서 중앙 목록에 없는데 이 SDN의 NB·SB DB를 알린 노드와, 클러스터에서 지웠지만 아직 내쫓지 않은 노드를 `GET /sdn`의
`strays`에 담고 뒤의 것에 `gone: true`를 붙여야 한다(SHALL).

#### Scenario: 끝나지 않은 중앙 더하기가 남긴 노드

- **GIVEN** 노드 `node4`가 중앙 목록에 없고 노드 상태의 `sdn.central`이 있다
- **WHEN** `GET /sdn`을 부른다
- **THEN** `strays`는 `[{"node": <node4의 id>, "name": "node4"}]`이고 `gone` 칸은 없다

#### Scenario: 그 노드를 클러스터에서 지웠다

- **WHEN** `node4`를 지운 뒤 `GET /sdn`을 부른다
- **THEN** 같은 항목에 `gone: true`가 있다

#### Scenario: 그 노드에서 중앙 작업이 돈다

- **GIVEN** 중앙 작업의 자리(`pending`)를 잡은 노드가 `node4`다
- **WHEN** `GET /sdn`을 부른다
- **THEN** `node4`는 `strays`에 없다

#### Scenario: 다른 OVN 클러스터의 데이터베이스

- **GIVEN** 중앙 목록에 없는 노드의 NB·SB 데이터베이스가 이 SDN과 다른 클러스터 id를 가졌다
- **WHEN** 노드가 SDN 상태를 알린다
- **THEN** `sdn.central`을 알리지 않아 `strays`에 나오지 않는다

### Requirement: 상태는 `cluster.read`로 읽고 중앙은 `cluster.admin`으로 바꾼다

API는 `GET /sdn`에 루트의 `cluster.read`를, `POST /sdn`·`POST /sdn/centrals`·`DELETE /sdn/centrals/{node}`에 루트의 `cluster.admin`을
요구하고 없으면 403으로 거절해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 사용자의 역할이 `viewer`다
- **WHEN** `GET /sdn`과 `POST /sdn/centrals`를 부른다
- **THEN** 앞은 200이고 뒤는 403 `forbidden`이다

### Requirement: 모든 노드가 `sdn`을 알 때만 중앙을 바꾼다

API는 기능 `sdn`을 알리지 않은 노드가 하나라도 있으면 중앙을 세우고 더하고 빼는 요청을 권한 검사 다음, 노드와 상태를 보기 전에 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** 롤링 업그레이드 중이라 `sdn`을 알리지 않은 노드가 있다
- **WHEN** 관리자가 `POST /sdn`에 `{"node": "node1"}`을 보낸다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 읽기는 막지 않는다

- **GIVEN** 같은 클러스터다
- **WHEN** `GET /sdn`을 부른다
- **THEN** 200이다

### Requirement: 중앙은 OVN을 돌릴 수 있는 온라인 노드에만 둔다

API는 첫 중앙을 세우거나 중앙을 더할 노드가 없거나, 위트니스이거나, macOS 노드이거나, underlay 주소가 없거나, 유지보수 중이면 400으로,
오프라인이면 409 `node_offline`으로 거절해야 한다(SHALL).

#### Scenario: underlay 주소가 없는 노드

- **WHEN** `NodeStatus.underlay`가 없는 `node1`로 `POST /sdn`을 부른다
- **THEN** 400이고 메시지가 `[network] underlay`를 정하라고 알린다

#### Scenario: 없는 노드와 꺼진 노드

- **WHEN** 없는 노드 `nope`와 오프라인인 `node2`로 `POST /sdn`을 차례로 부른다
- **THEN** 앞은 400, 뒤는 409 `node_offline`이다

#### Scenario: 유지보수 중인 노드

- **WHEN** 유지보수 중이고 온라인인 노드로 `POST /sdn/centrals`를 부른다
- **THEN** 400이고 메시지가 유지보수를 끝낸 뒤 중앙으로 만들라고 알린다

### Requirement: 중앙 주소는 다른 노드가 닿는 그 노드의 주소다

API는 `POST /sdn`에 준 `address`가 그 노드의 주소(노드 주소와 클러스터 링크의 IP)가 아니거나, 준 주소든 저절로 고른 주소든 지정 안 함·멀티캐스트·
링크 로컬이거나 노드의 주소가 모두 루프백인 것이 아닌데 루프백이면 첫 세우기와 중앙 더하기를 400으로 거절해야 한다(SHALL).

#### Scenario: 노드의 것이 아닌 주소

- **WHEN** `node1`에 `{"node": "node1", "address": "192.0.2.7"}`로 `POST /sdn`을 부른다
- **THEN** 400이고 메시지에 `not in the certificate`가 있다

#### Scenario: 닿을 수 없는 주소

- **GIVEN** 노드의 클러스터 링크 주소가 `10.1.0.5`다
- **WHEN** `address`를 `::1`, `0.0.0.0`, `169.254.1.1`로 바꿔 가며 부른다
- **THEN** 모두 400이다

#### Scenario: 주소를 주지 않았다

- **GIVEN** 그 노드에서 끝나지 않은 첫 세우기가 없다
- **WHEN** `address` 없이 `POST /sdn`을 부르거나 `POST /sdn/centrals`를 부른다
- **THEN** 노드 주소의 호스트가 IP면 그것, 아니면 underlay 주소를 쓴다

#### Scenario: 저절로 고른 주소가 루프백이다

- **GIVEN** 노드 주소가 `127.0.0.1`이고 클러스터 링크 주소가 `10.1.0.5`다
- **WHEN** `address` 없이 첫 세우기를 부르거나 그 노드를 중앙으로 더한다
- **THEN** 400이고 메시지에 `is a loopback address`가 있다

### Requirement: 첫 세우기는 한 노드에 중앙과 chassis를 함께 세운다

노드의 `sdn-init` Task는 중앙 꾸러미를 깔고, NB·SB 데이터베이스를 새 Raft 클러스터로 만들고, northd와 함께 켜고, 두 데이터베이스의 리더가
선 것을 확인한 뒤에만 그 노드를 중앙 목록에 넣고 `phase`를 `ready`로 바꾼 다음 그 노드를 chassis로 구성해야 한다(SHALL).

#### Scenario: 첫 세우기 요청

- **WHEN** 관리자가 `{"node": "node1", "address": "127.0.0.1"}`로 `POST /sdn`을 부른다(노드 주소가 `127.0.0.1`인 한 기계 클러스터)
- **THEN** 202이고 답은 `spec.op`가 `{"kind": "sdn-init", "address": "127.0.0.1"}`인 Task다
- **AND** `Sdn` 리소스의 `init_node`는 그 노드이고 `pending`은 그 Task를 가리킨다

#### Scenario: 단계

- **WHEN** `sdn-init`이 끝까지 돈다
- **THEN** 진행률의 `stage`는 `checking`, `installing-packages`, `writing-tls`, `creating-cluster`, `starting`, `waiting-for-leader`,
  `configuring-chassis` 차례다
- **AND** 끝나면 `centrals`에 이 노드와 주소가, `release`에 깔린 OVN 판이 있고 `pending`과 `last_error`가 비어 있다

#### Scenario: 중앙이 듣는 포트

- **WHEN** 첫 중앙이 `127.0.0.1`에 선다
- **THEN** NB·SB의 Raft 주소는 `ssl:127.0.0.1:6643`과 `ssl:127.0.0.1:6644`다
- **AND** NB 단위는 네트워크로는 `pssl:6641:127.0.0.1`로만 듣고, 노드 안의 소켓 `/run/orbivisor/ovn/nb.sock`도 연다

#### Scenario: 까는 꾸러미

- **GIVEN** `[sdn] central_packages`를 바꾸지 않았다
- **WHEN** 노드에서 `sdn-init`이나 `sdn-central-add`가 돈다
- **THEN** `ovn-central`·`ovn-host`·`openvswitch-switch` 가운데 빠진 것을 깐다
- **AND** 설정에 다른 목록을 적었으면 그 목록을 쓴다

#### Scenario: 중앙은 섰는데 chassis 구성이 실패했다

- **WHEN** 두 데이터베이스의 리더가 선 뒤 `configuring-chassis` 단계가 실패한다
- **THEN** Task는 실패하고 `last_error`에 그 오류가 남지만, `phase`는 `ready`이고 `centrals`에 이 노드가 있다

#### Scenario: 리더를 기다리는 한도

- **WHEN** 데이터베이스 하나가 60초 안에 리더를 뽑지 못한다
- **THEN** Task는 실패하고 `phase`는 `bootstrapping`으로 남는다

#### Scenario: 인증서 고정을 쓰는 첫 중앙

- **WHEN** 고정을 지원하는 새 클러스터에서 첫 중앙과 chassis를 세운다
- **THEN** 노드는 자체 서명한 OVN 인증서를 신뢰 묶음에 포함하고 그 인증서를 고정본으로 알린다

### Requirement: 실패한 첫 세우기는 같은 노드로 다시 부르면 이어서 한다

API와 노드는 끝나지 않은 첫 세우기를 같은 노드로 다시 부르면 실패한 까닭(`last_error`)을 남긴 채 이미 만든 데이터베이스를 이어 쓰고, 주소를
주지 않았으면 지난번 주소로 하며, 다른 주소를 주었으면 쓰이지 않은 데이터베이스를 이름만 바꿔 치우고 새로 만들어야 한다(SHALL).

#### Scenario: 리더가 서지 않아 실패했다

- **GIVEN** 첫 세우기가 SB의 리더를 기다리다 실패했다
- **WHEN** 같은 노드로 다시 세운다
- **THEN** 실패한 뒤에는 `last_error`가 Task의 오류와 같고 `phase`는 `bootstrapping`이며 자리는 놓여 있다
- **AND** 다시 할 때 데이터베이스를 다시 만들지 않고 `ready`가 되며 `last_error`가 지워진다

#### Scenario: 주소 없이 다시 한다

- **GIVEN** 앞 요청이 `address: "10.1.0.5"`였고 그 Task가 실패했다
- **WHEN** `{"node": "node1"}`로 `POST /sdn`을 다시 부른다
- **THEN** 202이고 새 Task의 `spec.op.address`는 `10.1.0.5`다

#### Scenario: 다른 주소로 다시 한다

- **GIVEN** 끝나지 않은 첫 세우기가 남긴 데이터베이스의 Raft 주소가 `127.0.0.1`이다
- **WHEN** 주소 `10.2.0.7`로 `sdn-init`이 다시 돈다
- **THEN** 중앙 단위를 멈춘 뒤 NB·SB 데이터베이스가 `nb.db.left-<유닉스 초>`와 `sb.db.left-<유닉스 초>`로 바뀌고 새 주소로 다시 만들어진다

### Requirement: 첫 세우기는 첫 노드가 꺼졌고 중앙이 없을 때만 다른 노드로 옮긴다

API는 준비되지 않은 SDN을 다른 노드에서 세우라는 요청을, 첫 노드가 오프라인이거나 지워졌고 중앙 목록이 비었을 때만 받아 `init_node`를
바꾸고 옛 노드의 끝나지 않은 중앙 Task를 실패로 끝내며, 아니면 409 `sdn_exists`로 거절해야 한다(SHALL).

#### Scenario: 꺼진 첫 노드에서 옮긴다

- **GIVEN** `node2`에서 세우다 멈춘 SDN에 중앙이 없고 `node2`가 오프라인이다
- **WHEN** `node1`로 `POST /sdn`을 부른다
- **THEN** 202이고 `init_node`는 `node1`이다

#### Scenario: 첫 노드가 온라인이다

- **WHEN** 첫 노드가 온라인인데 다른 노드로 부른다
- **THEN** 409 `sdn_exists`이고 메시지가 첫 노드에서 다시 하라고 알린다

#### Scenario: 옮긴 뒤 옛 노드가 돌아왔다

- **WHEN** 옛 첫 노드에서 `sdn-init` Task가 돌기 시작하는데 `init_node`가 다른 노드다
- **THEN** 그 Task는 아무 명령도 부르지 않고 `was moved off node`로 실패하며 `last_error`를 덮지 않는다

### Requirement: 이미 선 SDN에 둘째 OVN 클러스터를 만들지 않는다

API는 준비된 SDN의 `POST /sdn`을 요청한 노드가 첫 세우기를 한 노드이고 아직 중앙이며 `address`가 없거나 지금 중앙 주소와 같을 때만 받아 고치기로
돌리고 아니면 409 `sdn_exists`로 거절하며, 노드는 그때 데이터베이스가 없으면 새로 만들지 않고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 첫 노드에서 다시 한다

- **GIVEN** 준비된 SDN의 첫 노드 `node1`이 아직 중앙이다
- **WHEN** `{"node": "node1"}`로 `POST /sdn`을 부른다
- **THEN** 202이고 Task는 이미 있는 데이터베이스를 다시 만들지 않은 채 성공한다

#### Scenario: 다른 노드로 다시 세우기

- **GIVEN** 준비된 SDN의 중앙이 `node2`뿐이다
- **WHEN** `node1`로 `POST /sdn`을 부른다
- **THEN** 409 `sdn_exists`이고 메시지가 `sdn central add`를 쓰라고 알린다

#### Scenario: 다른 주소로 다시 세우기

- **GIVEN** 준비된 SDN의 첫 노드가 아직 중앙이다
- **WHEN** 그 노드에 지금 중앙 주소와 다른, 노드의 다른 주소를 주어 부른다
- **THEN** 409 `sdn_exists`이고 메시지가 주소 없이 다시 하라고 알린다

#### Scenario: 데이터베이스가 사라졌다

- **GIVEN** 준비된 SDN의 중앙 노드에서 NB 데이터베이스 파일이 없어졌다
- **WHEN** 그 노드로 `sdn-init`이 다시 돈다
- **THEN** Task는 `is missing`이 든 오류로 실패하고 새 클러스터를 만들지 않으며 `Sdn`의 클러스터 id는 그대로다

### Requirement: 중앙을 바꾸는 작업은 클러스터에서 한 번에 하나다

API는 중앙을 세우고 더하고 빼거나 다시 세우는 Task를 만들기 전에 `Sdn` 리소스의 자리(`pending`)를 리비전 확인 쓰기로 잡고, 잡힌 자리의 Task가 끝나지
않았으면 409 `sdn_busy`로 거절해야 한다(SHALL).

#### Scenario: 중앙 더하기가 도는 동안

- **GIVEN** `node1`을 중앙으로 더하는 `sdn-central-add` Task가 끝나지 않았다
- **WHEN** `node3`으로 `POST /sdn/centrals`를 부른다
- **THEN** 409 `sdn_busy`다

#### Scenario: 자리를 잡은 노드가 꺼졌다

- **GIVEN** 끝나지 않은 중앙 Task의 노드가 오프라인이다
- **WHEN** 다른 중앙 작업을 부른다
- **THEN** 409 `sdn_busy`이고 메시지가 그 노드를 되살리거나 `cluster remove-node`로 빼라고 알린다

#### Scenario: 자리만 잡히고 Task가 없다

- **GIVEN** 자리를 잡은 요청이 Task를 만들기 전에 끊겼다
- **WHEN** 다른 중앙 작업을 부른다
- **THEN** 자리를 잡은 지 60초 안이면 409 `sdn_busy`이고, 그 뒤에는 새 요청이 자리를 넘겨받는다

#### Scenario: 자리 없이 도는 Task

- **WHEN** 자리를 갖지 않은 `sdn-central-add` Task가 노드에서 돈다
- **THEN** Task는 `does not hold the SDN central slot`으로 실패한다

### Requirement: 중앙은 준비된 SDN에 다섯까지 더한다

API는 `POST /sdn/centrals`를 SDN이 준비되지 않았으면 409 `sdn_not_ready`, 노드가 이미 중앙이면 409 `sdn_exists`, 중앙이 다섯이면 409
`sdn_limit`으로 거절하고 아니면 `sdn-central-add` Task를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 세우는 중에 더한다

- **GIVEN** 첫 세우기가 끝나지 않았다
- **WHEN** `POST /sdn/centrals`를 부른다
- **THEN** 409 `sdn_not_ready`다

#### Scenario: 이미 중앙인 노드

- **WHEN** 중앙인 `node2`로 `POST /sdn/centrals`를 부른다
- **THEN** 409 `sdn_exists`다

#### Scenario: 여섯째 중앙

- **GIVEN** 중앙이 다섯이다
- **WHEN** 여섯째 노드로 부른다
- **THEN** 409 `sdn_limit`이다

### Requirement: 중앙 수가 짝수가 되면 경고한다

API는 더하거나 뺀 뒤의 중앙 수가 짝수이면 202 응답에 `orbivisor-warning` 헤더를 붙이고, 목록 밖의 노드를 뺄 때는 이 경고를 붙이지 않아야
한다(SHALL).

#### Scenario: 둘이 되는 더하기

- **GIVEN** 중앙이 하나다
- **WHEN** `POST /sdn/centrals`로 하나를 더한다
- **THEN** 202이고 `orbivisor-warning`에 `2 central nodes`가 있다

#### Scenario: 셋에서 하나를 뺀다

- **WHEN** 중앙 셋 가운데 하나를 `DELETE /sdn/centrals/{node}`로 뺀다
- **THEN** 202이고 `orbivisor-warning`이 있다

#### Scenario: 목록 밖 노드를 뺀다

- **WHEN** `strays`에 있는 노드를 뺀다(SDN 자동 관리는 꺼져 있다)
- **THEN** 202이고 `orbivisor-warning`이 없다

### Requirement: 합류한 것을 확인한 중앙만 목록에 넣는다

노드의 `sdn-central-add` Task는 기존 중앙의 Raft에 합류해 이 SDN의 클러스터 멤버가 된 것을 확인한 뒤에만 중앙 목록에 노드를 넣고, 합류하지
못했으면 클러스터를 떠나고 단위를 멈추고 데이터베이스의 이름을 바꾼 뒤 실패해야 한다(SHALL).

#### Scenario: 합류했다

- **GIVEN** 중앙 `10.0.0.9`가 하나 있다
- **WHEN** 주소가 `127.0.0.1`인 노드에서 `sdn-central-add`가 돈다
- **THEN** NB는 `ssl:127.0.0.1:6643`에서 `ssl:10.0.0.9:6643`으로 합류하고 `centrals`가 `10.0.0.9`, `127.0.0.1`이 된다
- **AND** 이 노드가 chassis로 구성되고 Task는 `now has 2 central nodes` 경고와 함께 성공한다

#### Scenario: 다른 클러스터의 데이터베이스였다

- **GIVEN** 노드의 NB가 알린 클러스터 id가 `Sdn`이 아는 것과 다르다
- **WHEN** `sdn-central-add`가 멤버가 되기를 기다린다
- **THEN** Task는 `left the OVN cluster again`이 든 오류로 실패하고 중앙 목록은 그대로다

#### Scenario: 떠나지도 못했다

- **WHEN** 합류에 실패한 뒤 클러스터를 떠나지도 못한다
- **THEN** 단위와 데이터베이스를 그대로 두고, 오류가 다시 더하거나 `sdn central remove`로 빼라고 알린다

#### Scenario: 합류했는데 chassis 구성이 실패했다

- **WHEN** 멤버가 된 뒤 `configuring-chassis` 단계가 실패한다
- **THEN** Task는 실패하지만 노드는 중앙 목록에 남고, 같은 노드로 `POST /sdn/centrals`를 다시 부르면 409 `sdn_exists`다

### Requirement: 온라인 중앙은 Raft를 떠난 뒤에 멈추고 데이터베이스를 남긴다

목록에 든 온라인 중앙의 `sdn-central-remove` Task는 NB·SB가 클러스터를 떠난 것을 확인한 뒤에만 중앙 단위를 멈추고 끄고, 데이터베이스는 지우지 않고
`{nb,sb}.db.left-<유닉스 초>`로 이름만 바꾼 다음 중앙 목록에서 빼야 한다(SHALL).

#### Scenario: 온라인 중앙을 뺀다

- **GIVEN** 중앙 둘 가운데 `node1`이 온라인이다
- **WHEN** `DELETE /sdn/centrals/node1`을 부른다
- **THEN** 202이고 답은 `node1`에서 도는 `sdn-central-remove` Task다
- **AND** 끝나면 중앙 목록에 하나만 남고 `.left-`가 든 데이터베이스 파일이 둘 있다

#### Scenario: 떠나지 못했다

- **WHEN** 떠나기가 60초 안에 끝나지 않는다
- **THEN** Task는 실패하고 중앙 단위는 멈추지 않으며 목록도 그대로다

#### Scenario: 합류를 마치지 못한 서버

- **GIVEN** 목록 밖 노드의 NB는 합류하는 중이고, SB는 돌지 않으며 클러스터 id를 아직 모른다
- **WHEN** 그 노드를 뺀다
- **THEN** 떠나기를 부르지 않고 단위를 멈추고 데이터베이스의 이름을 바꾼다

#### Scenario: 목록 밖의 멤버를 뺀다

- **GIVEN** 노드가 중앙 목록에 없고 NB·SB는 이 SDN의 멤버다
- **WHEN** 그 노드의 `sdn-central-remove`가 돈다
- **THEN** 클러스터를 떠나고 `half joined`가 든 경고와 함께 성공하며 중앙 목록은 그대로다
- **AND** 목록에도 없고 데이터베이스 파일도 없으면 아무 일 없이 성공한다

#### Scenario: 다시 세운 뒤의 옛 DB

- **WHEN** 목록 밖 노드에서 `sdn-central-remove`가 다른 클러스터 id로 확인된 옛 DB를 찾는다
- **THEN** `ovs-appctl`로 탈퇴를 청하지 않고 단위를 멈춰 DB 이름을 바꾸며 중앙 목록은 그대로다

### Requirement: 꺼진 중앙은 살아 있는 중앙이 내쫓는다

API는 오프라인이거나 클러스터에서 지운 노드를 빼라는 요청에(중앙 목록의 노드든, 목록 밖에서 중앙 데이터베이스를 알린 노드든) 온라인인 다른
중앙이 도는 `sdn-central-kick` Task를 만들고, 그런 중앙이 없으면 409 `node_offline`으로 거절해야 한다(SHALL).

#### Scenario: 꺼진 중앙을 뺀다

- **GIVEN** 중앙 셋 가운데 `node2`가 오프라인이다
- **WHEN** `DELETE /sdn/centrals/node2`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `sdn-central-kick`, `spec.op.node`가 `node2`의 id, `spec.op.address`가 그 중앙 주소인 Task이며
  온라인인 다른 중앙에서 돈다

#### Scenario: 내쫓는다

- **WHEN** 주소가 `127.0.0.2`인 중앙을 내쫓는 Task가 돈다
- **THEN** NB에서 `ssl:127.0.0.2:6643`, SB에서 `ssl:127.0.0.2:6644`를 내쫓고 서버 목록에서 빠질 때까지 60초까지 기다린다
- **AND** 끝나면 중앙 목록과 지운 노드 기록에서 그 노드가 없다

#### Scenario: 멤버가 아니었다

- **WHEN** 내쫓을 주소가 NB와 SB의 서버 목록에 없다
- **THEN** Task는 `nothing to kick out` 경고와 함께 성공하고 기록만 지운다

#### Scenario: 산 중앙이 없다

- **WHEN** 다른 중앙이 모두 오프라인인데 꺼진 중앙을 뺀다
- **THEN** 409 `node_offline`이고 Task를 만들지 않는다

### Requirement: 마지막 중앙과 중앙이 아닌 노드는 빼지 않는다

API는 하나뿐인 중앙을 빼라는 요청을 409 `sdn_last_central`로, 중앙도 아니고 중앙 데이터베이스도 갖지 않은 노드를 빼라는 요청을 400으로,
없는 노드를 404로 거절해야 한다(SHALL).

#### Scenario: 마지막 중앙

- **GIVEN** 중앙이 `node2` 하나다
- **WHEN** `DELETE /sdn/centrals/node2`를 부른다
- **THEN** 409 `sdn_last_central`이다

#### Scenario: 중앙이 아닌 노드

- **WHEN** 중앙 데이터베이스를 알리지 않은 `node1`을 뺀다
- **THEN** 400이다

#### Scenario: 중앙이 하나일 때 남은 데이터베이스를 뺀다

- **GIVEN** 중앙이 하나이고 목록 밖의 `node2`가 중앙 데이터베이스를 알린다
- **WHEN** `node2`를 뺀다
- **THEN** 202이고 `sdn-central-remove` Task다(마지막 중앙 규칙은 목록의 중앙에만 걸린다)

### Requirement: 중앙 데이터베이스를 가진 채 지운 노드는 기록하고 내쫓는다

API는 중앙 목록에는 없지만 이 SDN의 중앙 데이터베이스를 알린 노드를 클러스터에서 지우면, Raft 주소를 아는 한 그 이름과 주소를 지운 노드 기록에
남기고 온라인 중앙이 있으면 `sdn-central-kick` Task로 내쫓으며, 못 하면 사람이 할 일을 `warnings`로 알려야 한다(SHALL).

#### Scenario: 지우면서 내쫓는다

- **GIVEN** 오프라인 `node4`(주소 `10.0.0.9`)가 목록 밖에서 중앙 데이터베이스를 알렸고 온라인 중앙이 있다
- **WHEN** `DELETE /nodes/node4`를 부른다
- **THEN** 200이고 `warnings`에 `kicks it out`이 있으며, `node4`와 `10.0.0.9`를 가진 `sdn-central-kick` Task가 만들어진다

#### Scenario: 다른 중앙 작업이 돈다

- **WHEN** 다른 중앙 Task가 끝나지 않았는데 그런 노드를 지운다
- **THEN** 200이고 `warnings`가 `orbivisorctl sdn central remove <이름>`을 부르라고 알린다

#### Scenario: 온라인 중앙이 없다

- **WHEN** 온라인인 중앙이 하나도 없을 때 그런 노드를 지운다
- **THEN** 200이고 기록만 남으며 `warnings`에 `no OVN central is online`과 나중에 부를 `orbivisorctl sdn central remove <이름>`이 있다

#### Scenario: Raft 주소를 모른다

- **GIVEN** 지울 노드의 주소가 IP가 아니고 underlay 주소도 없다
- **WHEN** 그 노드를 지운다
- **THEN** 기록도 Task도 만들지 않고 `warnings`가 남은 중앙에서 `cluster/kick`으로 직접 내쫓으라고 알린다

#### Scenario: 지운 노드를 이름으로 뺀다

- **GIVEN** 지운 `node4`가 기록에 남아 있다
- **WHEN** `DELETE /sdn/centrals/node4`를 부른다
- **THEN** 202이고 `sdn-central-kick` Task다

### Requirement: 중앙 노드에서는 Orbivisor가 만든 중앙 단위만 돈다

노드는 중앙을 세울 때 배포판의 중앙 단위를 끄고 가리고 끈 단위를 `/etc/orbivisor/ovn/distro-units`에 적으며, 관리 표시가 없는 같은 이름의
단위 파일이 있으면 덮지 않고 실패해야 한다(SHALL).

#### Scenario: Debian 계열의 중앙

- **GIVEN** 배포판 단위 `ovn-central.service`·`ovn-northd.service`·`ovn-ovsdb-server-nb.service`·`ovn-ovsdb-server-sb.service`가 있다
- **WHEN** 첫 중앙을 세운다
- **THEN** 넷을 `systemctl disable --now`로 끄고 `mask`로 가린다
- **AND** 그 뒤 `orbivisor-ovn-nb`·`orbivisor-ovn-sb`·`orbivisor-ovn-northd` 단위를 쓰고 켠다

#### Scenario: RHEL 계열의 중앙

- **GIVEN** RHEL 계열 노드에 배포판 단위 `ovn-northd.service`가 있다
- **WHEN** 중앙을 세운다
- **THEN** 배포판 단위 가운데 `ovn-northd.service`만 끄고 가린다

#### Scenario: 부팅과 비정상 종료

- **WHEN** 중앙이 섰다
- **THEN** 처음 세울 때 단위 셋은 부팅 때 켜지도록 등록되고, 실패로 끝나면 systemd가 2초 뒤 다시 띄운다

#### Scenario: 남이 쓴 단위 파일

- **GIVEN** 관리 표시가 없는 `orbivisor-ovn-sb.service`가 있다
- **WHEN** 노드가 중앙 단위를 쓴다
- **THEN** `was not written by Orbivisor`가 든 오류로 실패하고 그 파일은 그대로다

#### Scenario: 다른 중앙의 신뢰를 기다린다

- **WHEN** 노드가 고정 인증서를 알렸지만 다른 온라인 중앙이 아직 이 인증서를 신뢰한다고 보고하지 않았다
- **THEN** 1초 간격으로 확인하고 120초 기한이 지나도 해당 중앙이 남으면 실패한다. 자기 자신과 오프라인 중앙은 기다리지 않는다

### Requirement: 옛 이름의 중앙 단위는 서버를 멈추지 않고 이어받는다

노드는 이름 바꾸기 전의 관리되는 단위 `opl-ovn-*.service`를 찾으면 그 글을 새 이름 `orbivisor-ovn-*.service`에 쓰고 옛 이름을 새 이름의
링크로 바꾸며, 옛 이름만 다른 단위는 다시 시작하지 않아야 한다(SHALL).

#### Scenario: 옛 단위가 있는 중앙

- **GIVEN** 관리 표시가 있는 옛 이름의 단위가 돌고 있다
- **WHEN** 노드가 중앙 단위를 맞춘다
- **THEN** 옛 이름은 새 이름을 가리키는 링크가 되고 부팅 때 켜는 링크도 새 이름으로 옮겨지며 단위를 멈추지 않는다

#### Scenario: 옛 판으로 되돌렸다가 다시 올렸다

- **GIVEN** 옛 판으로 되돌린 노드에서 새 이름이 옛 이름으로의 링크다
- **WHEN** 새 판의 노드가 단위를 맞춘다
- **THEN** 새 이름이 다시 진짜 파일이 되고 옛 이름이 그 링크가 된다

### Requirement: 중앙 노드의 에이전트는 멈춘 중앙을 다시 켠다

중앙 노드의 SDN 에이전트는 자기 노드에서 중앙 작업이 돌지 않을 때 northd의 중앙 목록을 지금 목록에 맞추고, 멈춘 중앙 단위를 단독 중앙의 과반 확인 조건에 맞춰 켜고, 이 노드가
리더인 데이터베이스의 스키마가 꾸러미보다 낡았으면 변환해야 한다(SHALL).

#### Scenario: SB가 멈췄다

- **GIVEN** 중앙이 여럿이고 이 중앙 노드의 `orbivisor-ovn-sb.service`가 돌지 않는다
- **WHEN** 에이전트가 한 차례 돈다
- **THEN** 그 단위를 켠다

#### Scenario: 에이전트가 도는 때

- **WHEN** 중앙 목록이나 중앙 작업의 자리, 이 노드의 underlay 주소가 바뀐다
- **THEN** 1초 모은 뒤 한 차례 돈다
- **AND** 바뀐 것이 없어도 시작할 때와 `[sdn] refresh_secs`(기본 60초)마다 돌아, 멈춘 단위를 다시 켤 조건을 확인한다

#### Scenario: 중앙 작업이 도는 동안

- **GIVEN** 이 노드를 빼는 `sdn-central-remove` Task가 돈다
- **WHEN** 에이전트가 한 차례 돈다
- **THEN** 단위를 건드리지 않는다

#### Scenario: 꾸러미를 올린 뒤

- **WHEN** 이 노드가 NB의 리더이고 NB의 스키마가 꾸러미의 것보다 낡았다
- **THEN** NB를 새 스키마로 변환한다
- **AND** 리더가 아닌 데이터베이스는 변환하지 않는다

#### Scenario: 노드가 둘이고 중앙은 하나다

- **WHEN** 잠금 전환이 없는 차례에 단독 중앙의 에이전트가 꺼진 SB를 시작하려고 한다
- **THEN** 과반에 확인해 여전히 중앙이면 시작하고 `systemctl disable`로 부팅 자동 시작을 끈다

### Requirement: 정족수를 잃은 것이 확실할 때만 정족수 경보를 낸다

리더는 준비된 SDN에서 NB나 SB에 대해, 오프라인 노드의 중앙을 모두 산 것으로 쳐도 리더·팔로어가 과반이 아니거나 오프라인 중앙이 없는데 리더가
없으면 경보 `sdn_quorum_lost`를 참으로, 오프라인 중앙에 달렸으면 모름으로 보아야 한다(SHALL).

#### Scenario: 셋 가운데 하나

- **GIVEN** 온라인 중앙 셋 가운데 하나의 NB·SB가 `down`이고 나머지에 리더가 있다
- **WHEN** 리더가 조건을 본다
- **THEN** 거짓이다

#### Scenario: 셋 가운데 둘

- **WHEN** 온라인 중앙 셋 가운데 둘의 NB·SB가 `down`이다
- **THEN** 참이고 까닭에 `NB: 1 of 3`이 있다

#### Scenario: 과반이 따르지만 리더가 없다

- **WHEN** 온라인 중앙 셋의 NB가 `candidate`, `follower`, `follower`다
- **THEN** 참이다

#### Scenario: 중앙 노드의 orbivisord를 다시 켠다

- **GIVEN** 중앙이 하나인 클러스터에서 그 노드가 오프라인으로 적혔다
- **WHEN** 리더가 조건을 본다
- **THEN** 모름이라 경보의 상태를 바꾸지 않는다(OVN 중앙은 orbivisord와 따로 돈다)

#### Scenario: 준비되지 않은 SDN

- **WHEN** `phase`가 `bootstrapping`이거나 SDN이 없다
- **THEN** 대상이 없어 경보를 내지 않는다

### Requirement: 꺼지거나 후보인 중앙마다 경보를 낸다

리더는 준비된 SDN의 중앙 가운데 노드 기록이 있는 것마다 노드가 오프라인이거나, 중앙 상태를 알리지 않거나, NB나 SB가 `down`·`candidate`이면 그 노드에 대해 경보
`sdn_central_down`을 참으로 보아야 한다(SHALL).

#### Scenario: 오프라인 중앙

- **WHEN** 중앙 `n2`의 노드가 오프라인이다
- **THEN** `n2`에 대해 참이고 까닭은 `OVN central n2 is down: the node is offline`이다

#### Scenario: 선거 중인 SB

- **WHEN** 온라인 중앙 `n3`이 NB `follower`, SB `candidate`를 알린다
- **THEN** `n3`에 대해 참이고 까닭에 `NB follower, SB candidate`가 있다

#### Scenario: 노드를 고른 규칙

- **WHEN** 규칙의 `nodes`가 `["n3"]`이다
- **THEN** `n3`만 본다

### Requirement: `sdn init`과 `sdn central`은 작업이 끝날 때까지 기다린다

CLI는 `sdn init`·`sdn central add`·`sdn central remove`를 부르면 만든 Task의 단계가 바뀔 때마다 stderr에 `sdn: <단계> on <노드>`를 찍으며 끝날
때까지 두 시간까지 기다리고, `--no-wait`이면 기다리지 않고 Task id를 찍어야 한다(SHALL).

#### Scenario: 첫 중앙을 세운다

- **WHEN** `orbivisorctl sdn init n1 --address 10.1.0.11`을 부른다
- **THEN** `POST /sdn`에 `{"node": "n1", "address": "10.1.0.11"}`을 보내고, 끝나면 `sdn: OVN is ready (central and chassis on n1)`을 찍는다

#### Scenario: 경고가 있다

- **WHEN** 응답에 `orbivisor-warning`이 있거나 성공한 Task의 `status.error`에 글이 있다
- **THEN** stderr에 `warning:`으로 시작하는 줄을 찍는다

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl sdn central add n2 --no-wait`을 부른다
- **THEN** `sdn: task <id> started; follow it with …`를 찍고 끝난다

### Requirement: `sdn status`는 중앙과 노드의 상태를 표로 보인다

CLI는 `sdn status`에서 단계와 OVN 판, 마지막 오류, 동기화, 도는 SDN Task 수와 함께 중앙 표(`CENTRAL`·`ADDRESS`·`NB`·`SB`·`NORTHD`)와 노드
표를 찍고, SDN이 설정되지 않았으면 켜는 명령을 알려야 한다(SHALL).

#### Scenario: 중앙 하나

- **WHEN** 중앙 `n1`이 NB `leader`, SB `follower`이고 northd가 일한다
- **THEN** 중앙 표의 줄은 `n1`, `10.0.0.1`, `leader`, `follower`, `active`다

#### Scenario: 상태를 알리지 않은 노드

- **WHEN** 노드 `n2`의 SDN 상태가 없다
- **THEN** 노드 표의 `n2`는 `missing`이다

#### Scenario: 설정 전

- **WHEN** `phase`가 없다
- **THEN** `sdn: not set up`과 `orbivisorctl sdn enable`을 알리는 줄만 찍는다

### Requirement: 웹은 관리자에게만 SDN 세우기를 내놓는다

웹 `/sdn`은 SDN이 설정되지 않았으면 관리자에게만 세우기 단추를 보이고, 설정된 뒤에는 상태와 중앙 표를 보이되 관리자가 아니면 바꾸는 단추를
빼야 한다(SHALL).

#### Scenario: 설정 전의 `viewer`

- **WHEN** 역할이 `viewer`인 사용자가 설정 전의 `/sdn`을 연다
- **THEN** 관리자가 여기서 세울 수 있다는 안내만 보이고 세우기 단추는 없다

#### Scenario: 설정 뒤의 `viewer`

- **WHEN** 같은 사용자가 준비된 SDN의 `/sdn`을 연다
- **THEN** 중앙 표가 보이고 "중앙 더하기"는 없다

#### Scenario: 마지막 중앙

- **GIVEN** 중앙이 하나다
- **WHEN** 관리자가 중앙 표를 본다
- **THEN** 그 줄의 빼기 단추는 눌리지 않는다

### Requirement: 웹의 직접 고르기는 첫 중앙, 나머지 중앙, chassis 차례로 세운다

웹의 세우기 서랍은 직접 고르기에서 설치를 누르면 `POST /sdn`을 보내고, 첫 세우기가 끝난 뒤 남은 중앙을 앞 작업이 끝날 때마다 하나씩
`POST /sdn/centrals`로 더하고, 모두 중앙이 되면 연결하기로 고른 나머지 노드에 chassis를 설치하며, 하나라도 실패하면 거기서 멈춰야 한다(SHALL).

#### Scenario: 중앙 셋을 고른다

- **GIVEN** 온라인 투표 멤버 `n1`·`n2`·`n3`과 투표 멤버가 아닌 온라인 노드 `n4`가 있고 미리 고른 그대로 둔다
- **WHEN** 설치를 누른다
- **THEN** 요청은 `POST /sdn` `{"node": "n1"}`, `POST /sdn/centrals` `{"node": "n2"}`, `{"node": "n3"}`, `POST /sdn/chassis` `{"all": true}` 차례다

#### Scenario: 연결할 노드를 바꾼다

- **WHEN** 중앙 셋 말고 `n4`·`n5`가 있는데 `n5`를 빼고 설치를 누른다
- **THEN** 마지막 요청은 `POST /sdn/chassis` `{"nodes": ["n4"]}`다
- **AND** 중앙 말고 다른 노드가 없거나 나머지를 모두 빼면 chassis 요청을 보내지 않고 끝난다

#### Scenario: 둘째 중앙이 실패했다

- **WHEN** `n2`를 더하는 Task가 실패한다
- **THEN** 까닭을 보이고 `n3`을 더하지 않는다
- **AND** "다시"를 누르면 끝난 단계를 되풀이하지 않고 `n2`부터 이어 간다

#### Scenario: 고를 수 없는 노드

- **WHEN** 중앙 고르기를 연다
- **THEN** 오프라인 노드와 macOS 노드는 까닭과 함께 막혀 있고 위트니스는 보이지 않으며, 짝수로 고르면 경고가 보인다

### Requirement: 웹은 멈춘 첫 세우기를 이어 갈 길을 하나만 보인다

웹 `/sdn`은 준비되지 않은 SDN에 도는 작업이 없거나 첫 노드가 꺼졌고 남은 작업이 모두 그 노드의 것이면, 첫 노드가 온라인이고 자동 관리가 아닐 때는
그 노드에서 다시 하기를, 꺼졌고 중앙이 없을 때는 자동 관리 중이라도 다른 노드로 옮기기를 관리자에게 보여야 한다(SHALL).

#### Scenario: 첫 노드가 켜져 있다

- **WHEN** 자동 관리가 아닌 SDN이 `node-a`에서 세우다 멈췄고 `node-a`가 온라인이다
- **THEN** 다시 하기 단추만 있고, 누르면 주소 없이 `POST /sdn` `{"node": "n1"}`을 보낸다(`n1`은 `node-a`의 id)

#### Scenario: 첫 노드의 전원이 나갔다

- **GIVEN** 첫 노드가 오프라인이고 그 노드의 `sdn-init` Task가 `running`으로 남아 있다
- **WHEN** 관리자가 `/sdn`을 연다
- **THEN** 옮길 노드를 고르는 목록과 옮기기 단추가 보이고 다시 하기는 없다
- **AND** 목록에 macOS 노드처럼 중앙이 될 수 없는 노드는 없다

#### Scenario: 다른 노드에서 작업이 돈다

- **WHEN** 첫 노드가 꺼졌지만 다른 노드의 SDN Task가 돈다
- **THEN** 옮기기를 보이지 않는다

### Requirement: 웹은 위험한 중앙 구성을 경고하고 더할 수 없을 때 더하기를 막는다

웹 `/sdn`은 중앙의 수가 짝수이거나 클러스터의 투표 멤버가 아닌 중앙, 오프라인이거나 지워진 중앙이 있으면 까닭마다 한 줄로 경고하고, 중앙이 다섯이거나
SDN Task가 끝나지 않은 동안에는 관리자의 "중앙 더하기"를 누를 수 없게 해야 한다(SHALL).

#### Scenario: 세 경고가 함께 뜬다

- **GIVEN** 중앙이 투표 멤버 `node-a`와, 투표 멤버가 아니고 오프라인인 `node-b` 둘이다
- **WHEN** `/sdn`을 연다
- **THEN** 중앙 2개는 하나 적은 수보다 장애를 더 견디지 못한다는 줄, `node-b`가 투표 멤버가 아니라는 줄, `node-b`가 오프라인이라는 줄이 보인다

#### Scenario: 투표 멤버를 읽지 못했다

- **WHEN** `GET /cluster`를 읽지 못했다
- **THEN** 투표 멤버 경고는 내지 않고 나머지 두 경고는 그대로 낸다

#### Scenario: 더할 수 없는 때

- **WHEN** 관리자가 중앙이 다섯이거나 `tasks`가 비지 않은 준비된 SDN을 연다
- **THEN** "중앙 더하기"가 보이지만 눌리지 않는다

### Requirement: 웹은 남은 중앙 데이터베이스를 경고하고 빼게 한다

웹 `/sdn`은 `strays`가 있으면 노드마다 데이터베이스를 가졌는지 클러스터에서 지웠는지를 경고로 보이고 관리자에게 빼기 단추를 주며, 중앙
더하기의 노드 목록에서 그 노드를 빼야 한다(SHALL).

#### Scenario: 두 가지 남은 노드

- **GIVEN** `strays`에 `node-c`와 지운 노드 `node-z`(`gone: true`)가 있다
- **WHEN** 관리자가 `/sdn`을 연다
- **THEN** `node-c`는 중앙이 아닌데 데이터베이스를 가졌다고, `node-z`는 지웠지만 멤버로 남았을 수 있다고 보인다
- **AND** 중앙 더하기에서 `node-c`를 고를 수 없다

#### Scenario: 지운 노드를 뺀다

- **WHEN** `node-z`의 빼기를 누르고 확인한다
- **THEN** 그 노드의 id로 `DELETE /sdn/centrals/{node}`를 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| SDN의 상태는 설정 전에도 읽을 수 있다 | `crates/orbivisor-api/src/sdn.rs::get_sdn` `crates/orbivisor-types/src/sdn.rs::SdnView` | `crates/orbivisor-api/tests/sdn.rs::sdn_fields_are_gated_and_need_a_ready_sdn` `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` `crates/orbivisor-types/src/sdn.rs::view_before_and_after_init` | 시험 |
| 목록 밖에서 중앙 DB를 가진 노드를 따로 보인다 | `crates/orbivisor-types/src/sdn.rs::SdnView` `crates/orbivisor-types/src/sdn.rs::SdnStrayView` `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisor-driver/src/ovn/host.rs::has_cluster_db` | `crates/orbivisor-api/tests/sdn.rs::dead_centrals_are_kicked_out_by_a_live_one` `crates/orbivisor-types/src/sdn.rs::view_lists_stray_central_databases` `crates/orbivisord/src/sdn.rs::a_half_joined_member_reports_its_databases` | 시험 |
| 상태는 `cluster.read`로 읽고 중앙은 `cluster.admin`으로 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/sdn.rs::init_sdn` `crates/orbivisor-api/src/sdn.rs::add_central` `crates/orbivisor-api/src/sdn.rs::remove_central` | — | 코드 |
| 모든 노드가 `sdn`을 알 때만 중앙을 바꾼다 | `crates/orbivisor-api/src/sdn_ops.rs::init` `crates/orbivisor-api/src/sdn_ops.rs::add_central` `crates/orbivisor-api/src/sdn_ops.rs::remove_central` `crates/orbivisor-types/src/node.rs::SDN` | `crates/orbivisor-api/tests/sdn.rs::sdn_fields_are_gated_and_need_a_ready_sdn` | 시험 |
| 중앙은 OVN을 돌릴 수 있는 온라인 노드에만 둔다 | `crates/orbivisor-api/src/sdn.rs::central_node` `crates/orbivisor-api/src/sdn.rs::ovn_node` `crates/orbivisor-api/src/sdn.rs::request_node` `crates/orbivisor-api/src/backups.rs::check_online` | `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` | 시험 |
| 중앙 주소는 다른 노드가 닿는 그 노드의 주소다 | `crates/orbivisor-api/src/sdn.rs::central_ip` `crates/orbivisor-api/src/sdn.rs::node_ips` `crates/orbivisor-types/src/sdn.rs::central_address` | `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` `crates/orbivisor-api/tests/sdn.rs::init_retries_keep_the_address` `crates/orbivisor-types/src/sdn.rs::central_addresses` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 첫 세우기는 한 노드에 중앙과 chassis를 함께 세운다 | `crates/orbivisor-api/src/tasks/sdn.rs::init` `crates/orbivisor-api/src/sdn_ops.rs::init` `crates/orbivisor-api/src/sdn.rs::create_exclusive` `crates/orbivisor-driver/src/ovn/host.rs::create_cluster` `crates/orbivisor-driver/src/ovn/host.rs::wait_leader` `crates/orbivisor-api/src/tasks/sdn.rs::install` `crates/orbivisord/src/config.rs::SdnSection` `crates/orbivisor-api/src/tasks/sdn.rs::write_tls` `crates/orbivisor-api/src/ovn_pins.rs::publish` | `crates/orbivisor-api/tests/sdn_tasks.rs::init_sets_up_the_first_central_and_chassis` `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisord/src/config.rs::sdn_section_defaults_and_overrides` | 시험 |
| 실패한 첫 세우기는 같은 노드로 다시 부르면 이어서 한다 | `crates/orbivisor-api/src/sdn_ops.rs::init` `crates/orbivisor-api/src/tasks/sdn.rs::init` `crates/orbivisor-api/src/tasks/sdn.rs::finished` `crates/orbivisor-driver/src/ovn/host.rs::db_address_differs` `crates/orbivisor-driver/src/ovn/host.rs::retire_db` | `crates/orbivisor-api/tests/sdn_tasks.rs::a_failed_init_records_the_error_and_resumes` `crates/orbivisor-api/tests/sdn.rs::init_retries_keep_the_address` `crates/orbivisor-api/tests/sdn_tasks.rs::an_unfinished_init_with_a_new_address_recreates_the_databases` | 시험 |
| 첫 세우기는 첫 노드가 꺼졌고 중앙이 없을 때만 다른 노드로 옮긴다 | `crates/orbivisor-api/src/sdn_ops.rs::moved_init` `crates/orbivisor-api/src/sdn_ops.rs::abandon_tasks` `crates/orbivisor-api/src/tasks/sdn.rs::owns_init` | `crates/orbivisor-api/tests/sdn.rs::init_moves_off_a_dead_node_before_any_central` `crates/orbivisor-api/tests/sdn_tasks.rs::init_refuses_foreign_ovn_and_moved_setups` | 시험 |
| 이미 선 SDN에 둘째 OVN 클러스터를 만들지 않는다 | `crates/orbivisor-api/src/sdn_ops.rs::init` `crates/orbivisor-api/src/tasks/sdn.rs::init` | `crates/orbivisor-api/tests/sdn.rs::init_moves_off_a_dead_node_before_any_central` `crates/orbivisor-api/tests/sdn_tasks.rs::init_on_a_ready_sdn_never_creates_a_second_cluster` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 중앙을 바꾸는 작업은 클러스터에서 한 번에 하나다 | `crates/orbivisor-api/src/sdn.rs::create_exclusive` `crates/orbivisor-api/src/sdn.rs::check_busy` `crates/orbivisor-api/src/sdn.rs::busy` `crates/orbivisor-api/src/tasks/sdn.rs::require_slot` `crates/orbivisor-api/src/sdn.rs::pending_running` `crates/orbivisor-api/src/ceph.rs::PENDING_GRACE` | `crates/orbivisor-api/tests/sdn.rs::centrals_and_chassis` `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` `crates/orbivisor-api/tests/sdn_tasks.rs::central_add_joins_the_cluster` | 시험 |
| 중앙은 준비된 SDN에 다섯까지 더한다 | `crates/orbivisor-api/src/sdn_ops.rs::add_central` `crates/orbivisor-types/src/sdn.rs::MAX_CENTRALS` | `crates/orbivisor-api/tests/sdn.rs::centrals_and_chassis` `crates/orbivisor-api/tests/sdn.rs::init_checks_the_node_and_holds_the_slot` | 시험 |
| 중앙 수가 짝수가 되면 경고한다 | `crates/orbivisor-api/src/sdn_ops.rs::even_warning` `crates/orbivisor-api/src/sdn_ops.rs::remove_central` `crates/orbivisor-api/src/sdn.rs::warning_header` | `crates/orbivisor-api/tests/sdn.rs::centrals_and_chassis` `crates/orbivisor-api/tests/sdn.rs::dead_centrals_are_kicked_out_by_a_live_one` `crates/orbivisor-api/tests/sdn.rs::half_joined_centrals_can_be_removed` | 시험 |
| 합류한 것을 확인한 중앙만 목록에 넣는다 | `crates/orbivisor-api/src/tasks/sdn.rs::add_central` `crates/orbivisor-api/src/tasks/sdn.rs::join` `crates/orbivisor-api/src/tasks/sdn.rs::leave_and_retire` `crates/orbivisor-driver/src/ovn/host.rs::wait_member` | `crates/orbivisor-api/tests/sdn_tasks.rs::central_add_joins_the_cluster` `crates/orbivisor-api/tests/sdn_tasks.rs::central_add_needs_the_same_cluster` `crates/orbivisor-api/tests/sdn_tasks.rs::a_failed_central_add_leaves_the_cluster_again` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| 온라인 중앙은 Raft를 떠난 뒤에 멈추고 데이터베이스를 남긴다 | `crates/orbivisor-api/src/tasks/sdn.rs::remove_central` `crates/orbivisor-api/src/tasks/sdn.rs::leave_and_retire` `crates/orbivisor-driver/src/ovn/host.rs::leave_cluster` `crates/orbivisor-driver/src/ovn/host.rs::retire_dbs` `crates/orbivisor-driver/src/ovn/host.rs::has_replaced_db` `crates/orbivisor-api/src/tasks/sdn.rs::retire_unlisted` | `crates/orbivisor-api/tests/sdn_tasks.rs::central_remove_leaves_and_keeps_the_files` `crates/orbivisor-api/tests/sdn_tasks.rs::a_joining_member_is_retired_without_leaving` `crates/orbivisor-driver/src/ovn/host/tests.rs::leaving_the_cluster` `crates/orbivisor-api/tests/sdn_tasks.rs::a_half_joined_member_can_be_removed` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisor-api/tests/sdn_tasks.rs::removing_a_replaced_central_only_stops_it` | 시험 |
| 꺼진 중앙은 살아 있는 중앙이 내쫓는다 | `crates/orbivisor-api/src/sdn_ops.rs::remove_central` `crates/orbivisor-api/src/sdn.rs::live_central` `crates/orbivisor-api/src/tasks/sdn.rs::kick` `crates/orbivisor-driver/src/ovn/host.rs::kick` | `crates/orbivisor-api/tests/sdn.rs::dead_centrals_are_kicked_out_by_a_live_one` `crates/orbivisor-api/tests/sdn_tasks.rs::a_live_central_kicks_a_dead_one_out` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| 마지막 중앙과 중앙이 아닌 노드는 빼지 않는다 | `crates/orbivisor-api/src/sdn_ops.rs::remove_central` `crates/orbivisor-api/src/sdn_ops.rs::removal_target` `crates/orbivisor-api/src/tasks/sdn.rs::remove_central` | `crates/orbivisor-api/tests/sdn.rs::centrals_and_chassis` `crates/orbivisor-api/tests/sdn.rs::half_joined_centrals_can_be_removed` `crates/orbivisor-api/tests/sdn_tasks.rs::central_remove_leaves_and_keeps_the_files` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 중앙 데이터베이스를 가진 채 지운 노드는 기록하고 내쫓는다 | `crates/orbivisor-api/src/sdn.rs::check_node_removal` `crates/orbivisor-api/src/sdn.rs::kick_departed` `crates/orbivisor-api/src/sdn_ops.rs::removal_target` | `crates/orbivisor-api/tests/sdn.rs::dead_centrals_are_kicked_out_by_a_live_one` `crates/orbivisor-api/tests/sdn.rs::half_joined_centrals_can_be_removed` | 시험 |
| 중앙 노드에서는 Orbivisor가 만든 중앙 단위만 돈다 | `crates/orbivisor-driver/src/ovn/host.rs::disable_distro_units` `crates/orbivisor-driver/src/ovn/host.rs::write_units` `crates/orbivisor-api/src/tasks/sdn.rs::write_tls` `crates/orbivisor-driver/src/ovn/host.rs::start_central` `crates/orbivisor-driver/src/ovn/units.rs::db_unit` `crates/orbivisor-api/src/tasks/sdn.rs::wait_trusted` `crates/orbivisor-api/src/tasks/sdn.rs::PIN_WAIT` | `crates/orbivisor-driver/src/ovn/host/tests.rs::distro_units_are_disabled_and_masked` `crates/orbivisor-driver/src/ovn/host/tests.rs::units_are_written_and_started` `crates/orbivisor-api/tests/sdn_tasks.rs::init_sets_up_the_first_central_and_chassis` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_units` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 옛 이름의 중앙 단위는 서버를 멈추지 않고 이어받는다 | `crates/orbivisor-driver/src/ovn/host.rs::adopt_legacy_units` `crates/orbivisor-driver/src/ovn/host.rs::write_units` | `crates/orbivisor-driver/src/ovn/host/tests.rs::legacy_units_become_aliases` `crates/orbivisor-driver/src/ovn/host/tests.rs::units_reverted_by_a_downgrade_are_adopted_again` `crates/orbivisor-driver/src/ovn/host/tests.rs::units_that_differ_only_by_old_names_are_not_restarted` | 시험 |
| 중앙 노드의 에이전트는 멈춘 중앙을 다시 켠다 | `crates/orbivisord/src/sdn.rs::keep_central` `crates/orbivisor-driver/src/ovn/host.rs::ensure_central_running` `crates/orbivisor-driver/src/ovn/host.rs::convert_if_needed` `crates/orbivisord/src/sdn.rs::run` `crates/orbivisord/src/sdn.rs::confirmed_sdn` `crates/orbivisor-driver/src/ovn/host.rs::set_central_autostart` | `crates/orbivisord/src/sdn.rs::keeps_a_central_chassis` `crates/orbivisor-driver/src/ovn/host/tests.rs::schema_conversion` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` `crates/orbivisord/src/sdn.rs::a_sole_central_does_not_start_at_boot` | 시험 |
| 정족수를 잃은 것이 확실할 때만 정족수 경보를 낸다 | `crates/orbivisor-types/src/alert/sdn.rs::quorum_lost` `crates/orbivisor-types/src/alert/sdn.rs::roles` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-types/src/alert/sdn/tests.rs::quorum_of_three_centrals` `crates/orbivisor-types/src/alert/sdn/tests.rs::a_restarting_central_node_is_unknown_not_lost` `crates/orbivisor-types/src/alert/sdn/tests.rs::nothing_before_the_sdn_is_ready` | 시험 (실기 미확인) |
| 꺼지거나 후보인 중앙마다 경보를 낸다 | `crates/orbivisor-types/src/alert/sdn.rs::central_down` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-types/src/alert/sdn/tests.rs::central_down_per_node` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| `sdn init`과 `sdn central`은 작업이 끝날 때까지 기다린다 | `crates/orbivisorctl/src/sdn.rs::sdn` `crates/orbivisorctl/src/sdn.rs::wait` `crates/orbivisorctl/src/sdn.rs::started` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | — | 코드 |
| `sdn status`는 중앙과 노드의 상태를 표로 보인다 | `crates/orbivisorctl/src/sdn.rs::print_status` `crates/orbivisorctl/src/sdn.rs::central_rows` `crates/orbivisorctl/src/sdn.rs::chassis_rows` | `crates/orbivisorctl/src/sdn.rs::status_rows` | 시험 |
| 웹은 관리자에게만 SDN 세우기를 내놓는다 | `web/src/sdn/SdnPage.tsx::SdnPage` `web/src/sdn/SdnStatusView.tsx::CentralsTable` | `web/src/sdn/SdnPage.test.tsx` | 시험 |
| 웹의 직접 고르기는 첫 중앙, 나머지 중앙, chassis 차례로 세운다 | `web/src/sdn/create/SdnSetup.tsx::SdnRun` `web/src/sdn/create/SdnSetup.tsx::sdnPlan` `web/src/sdn/sdn.ts::suggestCentrals` `web/src/sdn/sdn.ts::nodeBlocker` | `web/src/sdn/SdnPage.test.tsx` | 시험 |
| 웹은 멈춘 첫 세우기를 이어 갈 길을 하나만 보인다 | `web/src/sdn/SdnStatusView.tsx::SdnStatusView` | `web/src/sdn/SdnPage.test.tsx` | 시험 |
| 웹은 위험한 중앙 구성을 경고하고 더할 수 없을 때 더하기를 막는다 | `web/src/sdn/sdn.ts::sdnWarnings` `web/src/sdn/SdnStatusView.tsx::SdnStatusView` `web/src/sdn/SdnStatusView.tsx::CentralsTable` | `web/src/sdn/sdn.test.ts` `web/src/sdn/SdnPage.test.tsx` | 시험 |
| 웹은 남은 중앙 데이터베이스를 경고하고 빼게 한다 | `web/src/sdn/SdnStatusView.tsx::StraysBand` `web/src/sdn/SdnStatusView.tsx::AddCentralDialog` | `web/src/sdn/SdnPage.test.tsx` | 시험 |

## 확인 메모

- **이번 반영**: 계획 186의 중앙 재구성, 부팅 자동 시작과 옛 DB 처리 예외를 반영했다.
- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-20-sdn-ovn-design.md`와 계획 65가 `sdn` 기능과 중앙 세우기·더하기·빼기·상태를 만들었다. 계획 65의 리뷰 2가
    꺼진 중앙을 산 중앙이 내쫓는 `sdn-central-kick`과 지운 노드 기록을 더했다(처음에는 꺼진 중앙을 뺄 수 없었다).
  - 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md`와 계획 67이 경보 `sdn_quorum_lost`·`sdn_central_down`을 더했다. 오프라인 중앙을
    모름으로 보는 것은 뒤에 실험실에서 고쳤다(`crates/orbivisor-types/src/alert/sdn/tests.rs`의 주석).
  - 계획 74가 단위 이름을 `opl-ovn-*`에서 `orbivisor-ovn-*`로 바꾸며 이어받기를 만들었다. 계획 92가 중앙·chassis 일의 몸을 자동 관리와 함께 쓰게
    나눴다(`crates/orbivisor-api/src/sdn_ops.rs`).
- **실기 확인**: `docs/guide/network.md` "SDN 경보"와 계획 67은 `sdn_quorum_lost`를 순수 시험으로만 보았다고 적었다(중앙 둘을 죽이면 Orbivisor
  Raft도 정족수를 잃어 평가할 리더가 없다). 그래서 그 요구사항에 "(실기 미확인)"을 붙였다. 같은 안내서의 "한계"는 여러 노드 시험이
  컨테이너라고 밝힌다. 그 컨테이너 시험은 첫 세우기·더하기·내쫓기 Task를 실제 OVN으로 돌리고, 한 호스트 시험(`orbivisord_sets_up_ovn`)은 첫
  세우기 Task와 드라이버의 합류·떠나기를 실제 `ovsdb-server`로 돌린다. 온라인 중앙을 빼는 `sdn-central-remove` Task를 실제 OVN으로 돌리는 시험은
  없다(가짜 명령으로만 본다).
- **문서와 코드의 차이**(모두 코드로만 확인):
  - `docs/guide/network.md` "설정하기" — 지원하지 않는 배포판, 꾸러미 저장소가 없는 RHEL, 다른 OVN이 쓰는 노드는 400으로 거절한다 — API는 이것을 보지
    않고 202로 받으며 노드의 Task가 실패한다(`crates/orbivisor-api/src/sdn.rs::ovn_node`, `crates/orbivisor-api/src/tasks/sdn.rs::check`).
    `sdn-chassis`의 설치도 같다(대장 `D-930`).
  - CLI 도움말 `sdn central remove` — 노드가 온라인이어야 한다 — 꺼졌거나 지운 노드는 산 중앙이 내쫓는다(`crates/orbivisorctl/src/sdn.rs::CentralCmd`).
    안내서는 코드와 같다.
  - `docs/guide/network.md` "설정하기" — 떠나지 못한 중앙은 `sdn status`의 "남은 중앙 DB"로도 보인다 — CLI의 글 출력은 `strays`를 찍지 않는다. JSON 출력과
    웹에만 있다(`crates/orbivisorctl/src/sdn.rs::print_status`).
  - `docs/superpowers/specs/2026-12-07-sdn-builtin-design.md` 정족수를 잃은 때의 두 줄 — 안내서의 손 복구를 따른다 — 안내서에 그런 절차가 없고, 정족수
    없이 도는 되돌리기도 없다(`crates/orbivisor-driver/src/ovn/host.rs::kick`).
  - `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` 경보 표 — 오프라인 노드의 보고는 `down`으로 센다 — 모름으로 세어 산 것으로 쳐도 과반이
    아닐 때만 울린다(`crates/orbivisor-types/src/alert/sdn.rs::quorum_lost`). 안내서는 코드와 같다.
  - `POST /sdn`의 API 설명 — 꾸러미를 apt로 깐다 — RHEL 계열에서는 dnf로 깐다(`crates/orbivisor-api/src/sdn.rs::init_sdn`,
    `crates/orbivisor-api/src/tasks/sdn.rs::install`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - SDN의 상태는 설정 전에도 읽을 수 있다: "중앙 노드가 꺼졌다".
  - 모든 노드가 `sdn`을 알 때만 중앙을 바꾼다: 시험은 `POST /sdn`만 본다. "읽기는 막지 않는다"도 직접 단언하지 않는다. 권한 검사가 먼저인 것도 그렇다.
  - 중앙은 OVN을 돌릴 수 있는 온라인 노드에만 둔다: "유지보수 중인 노드"와 위트니스·macOS 거절.
  - 중앙 주소는 다른 노드가 닿는 그 노드의 주소다: "저절로 고른 주소가 루프백이다".
  - 첫 세우기는 한 노드에 중앙과 chassis를 함께 세운다: "리더를 기다리는 한도"의 60초 값(시험은 짧은 한도로 실패만 본다), "중앙은 섰는데 chassis 구성이
    실패했다", "까는 꾸러미"에서 다른 목록을 쓰는 것(설정을 읽는 것만 시험이 있다).
  - 첫 세우기는 첫 노드가 꺼졌고 중앙이 없을 때만 다른 노드로 옮긴다: "첫 노드가 온라인이다", 옛 노드의 끝나지 않은 Task를 실패로 끝내는 것.
  - 이미 선 SDN에 둘째 OVN 클러스터를 만들지 않는다: "다른 주소로 다시 세우기".
  - 중앙을 바꾸는 작업은 클러스터에서 한 번에 하나다: "자리를 잡은 노드가 꺼졌다"의 메시지, "자리만 잡히고 Task가 없다".
  - 중앙은 준비된 SDN에 다섯까지 더한다: "여섯째 중앙".
  - 합류한 것을 확인한 중앙만 목록에 넣는다: "떠나지도 못했다", "합류했는데 chassis 구성이 실패했다".
  - 온라인 중앙은 Raft를 떠난 뒤에 멈추고 데이터베이스를 남긴다: "떠나지 못했다"(드라이버의 시간 초과만 시험이 있다).
  - 꺼진 중앙은 살아 있는 중앙이 내쫓는다: "산 중앙이 없다".
  - 마지막 중앙과 중앙이 아닌 노드는 빼지 않는다: 없는 노드의 404.
  - 중앙 데이터베이스를 가진 채 지운 노드는 기록하고 내쫓는다: "온라인 중앙이 없다", "Raft 주소를 모른다".
  - 중앙 노드의 에이전트는 멈춘 중앙을 다시 켠다: 에이전트가 스키마 변환을 부르는 것(변환 자체는 드라이버 시험이 있다)과 "에이전트가 도는 때"의
    1초와 되풀이.
  - 웹의 직접 고르기는 첫 중앙, 나머지 중앙, chassis 차례로 세운다: "연결할 노드를 바꾼다"의 chassis 요청을 보내지 않는 것.
  - 웹은 위험한 중앙 구성을 경고하고 더할 수 없을 때 더하기를 막는다: "투표 멤버를 읽지 못했다", "더할 수 없는 때".
  - 웹은 관리자에게만 SDN 세우기를 내놓는다: "마지막 중앙".
  - 근거가 `코드`인 요구사항: 권한은 `viewer`의 `GET /sdn` 200과 `POST /sdn/chassis` 403만 시험이 있다. CLI의 기다리기는 `sdn chassis install`의 경고 줄만
    시험이 있다(`crates/orbivisorctl/src/sdn.rs::chassis_install_prints_the_task_warning`).
- **다루지 않는 것**:
  - 유일한 중앙을 다시 세울 조건과 새 중앙을 채우는 절차 — `sdn-two-node`.
  - chassis 설치와 상태, 꾸러미를 까는 공통 규칙(저장소·시간 한도·`[sdn] host_packages`)과 `[sdn]` 값의 검사, OVN 판 맞추기·다른 OVN을 쓰는 노드의 거절, 중앙의 firewalld 경고, SDN NIC가 있는 VM의 배치, OVN에 쓰는 동기화와
    `sync` 칸, `sdn_chassis_down`·`sdn_sync_failed`, `/sdn` 화면의 chassis 구획, 노드 목록과 상세의 SDN 칸 — `sdn-chassis`
  - 자동 관리(`PUT /sdn/auto`, `sdn enable`·`sdn auto`, `DELETE /sdn`), 손으로 뺀 중앙을 다시 넣지 않는 것, 손 요청이 자동 시도 기록을 지우는 것,
    웹 `/sdn`의 자동 관리 띠·구획과 세우기 서랍의 "Orbivisor가 관리" — `sdn-auto`
  - OVN 접근 잠금과 새 SDN의 잠금 처음 값, OVN 전용 CA와 TLS, 웹의 잠금 구획 — `sdn-lockdown`
  - 노드의 physnet과 게이트웨이 노드 — `sdn-gateway-nodes`, 라우터 — `sdn-routers`. SDN 네트워크를 준비된 뒤에만 만드는 것 — `networks`
  - 중앙 목록에 있는 노드의 탈퇴와 제거를 409 `sdn_central_on_node`로 막는 것 — `cluster-membership`(여기서는 지운 뒤의 기록과 내쫓기만 다룬다)
  - SDN Task에 제한 시간이 없는 것과 Task의 공통 규칙 — `tasks`, 처음 설정 도우미의 SDN 줄 — `settings-ui`
  - 권하는 SDN 경보 묶음(`POST /alert-rules/sdn-defaults`) — `alert-defaults`, 경보 규칙의 공통 동작 — `alert-rules`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - Q-1309 일부 변경 — 단일 중앙은 자동 관리가 다시 세울 수 있지만 여러 중앙의 정족수를 잃은 경우는 남는다. 중앙 둘 가운데 하나나 셋 가운데 둘을 영영 잃으면
    떠나기와 내쫓기는 정족수를 기다리다 실패하고 `sdn_last_central`과 `sdn_exists`가 새로 세우기를 막는다. 받아들인 제한인지는 문서에 없다. 앵커 —
    `crates/orbivisor-api/src/sdn_ops.rs::remove_central`, `crates/orbivisor-driver/src/ovn/host.rs::kick`.
  - 결함 의심: 웹의 "남은 중앙 데이터베이스" 빼기가 서버 경고를 버린다. 지금 동작 — 자동 관리 중이면 서버는 뺀 노드를 `no_central`에 넣고
    `orbivisor-warning`으로 되돌리는 명령을 알리는데, 이 구획은 응답 헤더를 읽고도 보이지 않는다. 의심하는 까닭 — 같은 요청을 보내는 중앙 표의
    빼기와 CLI는 경고를 보인다. 앵커 — `web/src/sdn/SdnStatusView.tsx::StraysBand`, `crates/orbivisor-api/src/sdn.rs::exclude_central`.
  - Q-1311 일부 변경 — 첫 세우기를 다른 노드로 옮긴 뒤 `ready`가 되면 목록 밖 옛 노드도 `crates/orbivisord/src/sdn.rs::tick`에서
    현 클러스터 DB가 없고 다른 id가 확인된 경우 `crates/orbivisord/src/sdn.rs::retire_replaced`로 단위를 멈추고 DB를 옮길 수 있다.
    실제 첫 세우기 도중 잃은 노드의 재가입까지 확인하지 않았다. 같은 id의 서버를 내쫓고 되살리는 Q-1313과 구별한다.
  - 결함 의심: 옮긴 첫 세우기가 옛 노드의 OVN 판에 묶인다. 지금 동작 — 옮기기는 첫 노드와 주소만 바꾸고 `release`를 지우지 않아, 옛 노드가 판을 적은 뒤 꺼졌으면
    OVN 주·부 판이 다른 새 노드의 첫 세우기가 실패한다. 의심하는 까닭 — 아직 중앙이 없어 맞출 상대가 없다. 앵커 —
    `crates/orbivisor-api/src/sdn_ops.rs::init`, `crates/orbivisor-api/src/tasks/sdn.rs::install`.
  - 의문: 내쫓은 뒤 되살아난 노드의 옛 서버를 `sdn-central-remove`가 실제로 떠나게 하는지 확인하지 못했다. 안내서는 "남은 중앙 DB"로 보이면
    `sdn central remove`로 치우라고 하지만, 떠나기는 그 서버가 클러스터를 떠난 것을 60초 안에 확인해야 성공한다. 앵커 —
    `crates/orbivisor-driver/src/ovn/host.rs::leave_cluster`.
