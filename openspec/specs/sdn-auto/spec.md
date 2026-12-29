# sdn-auto

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 92, 178, 186 · 안내서 `docs/guide/network.md#자동-관리-계획-92`

## Purpose

SDN 자동 관리는 관리자가 명령을 내리지 않아도 리더가 첫 OVN 중앙을 세우고, 들어오는 노드에 chassis를 깔고, 중앙을 목표 수까지 늘리고, 오래 꺼진
중앙을 바꾸게 한다. 새 클러스터는 켠 채로 만들고, 이미 있는 클러스터의 관리자는 할 일을 미리 본 뒤 API·CLI·웹에서 켜고 끈다. 실패하면 물러서며
다시 하거나 멈추고, 그 까닭을 상태와 경보로 알린다.

## Requirements

### Requirement: 자동 관리는 켜져 있고 모든 노드가 `sdn-builtin`을 알 때 리더에서만 일한다

리더는 SDN에 자동 관리의 값(`spec.auto`)이 있고 모든 노드가 `sdn-builtin`을 알릴 때만 SDN 작업을 스스로 만들어야 한다(SHALL).

#### Scenario: 자동 관리가 없는 SDN

- **GIVEN** 손으로 세운 SDN에 `spec.auto`가 없고 chassis가 아닌 노드가 들어왔다
- **WHEN** 리더가 SDN을 본다
- **THEN** Task를 만들지 않고 아무것도 쓰지 않는다(SDN이 없는 클러스터도 같다)

#### Scenario: 옛 노드가 남았다

- **GIVEN** 자동 관리가 켜져 있고 노드 하나가 `sdn-builtin`을 알리지 않는다
- **WHEN** 리더가 SDN을 본다
- **THEN** Task를 만들지 않고 `waiting`에 `waiting for every node to be upgraded (feature sdn-builtin)`을 적는다

#### Scenario: 보는 때

- **GIVEN** 리더가 한 차례를 끝내고 쉬고 있다
- **WHEN** 클러스터의 기록이 바뀐다
- **THEN** 리더는 2초 간격의 다음 차례에 다시 본다
- **AND** 바뀐 것이 없어도 30초마다 한 번 보고, 새 리더는 앞의 기록을 모두 적용한 뒤에 처음 본다

### Requirement: 켜기는 SDN이 없으면 만들고 있으면 자동 관리의 값만 바꾼다

API는 `PUT /sdn/auto`를 받으면 SDN이 없을 때는 자동 관리를 켠 채 첫 중앙을 세우는 중인 SDN을 만들고, 있을 때는 자동 관리의 값만 통째로 바꿔 200으로
답해야 한다(SHALL).

#### Scenario: SDN이 없는 클러스터에서 켠다

- **WHEN** 관리자가 `{"node": "n2", "address": "10.0.0.2", "no_chassis": ["n2"]}`로 부른다
- **THEN** 200이고 `phase`는 `bootstrapping`, `auto.spec.centrals`는 3, `auto.spec.no_chassis`는 `n2`의 id다
- **AND** SDN 기록의 첫 노드는 `n2`, 첫 주소는 `10.0.0.2`이고, 요청은 Task를 만들지 않는다(리더가 만든다)

#### Scenario: 있는 SDN의 값을 바꾼다

- **GIVEN** 자동 관리의 `no_chassis`에 노드 하나가 있다
- **WHEN** `{"centrals": 5}`로 부른다
- **THEN** 200이고 `centrals`는 5, 빠진 칸은 기본값(`replace_after_secs` 1800, 두 목록은 빔)이 된다

#### Scenario: 같은 값을 다시 보낸다

- **WHEN** 지금 값과 같은 본문을 보낸다
- **THEN** 200이고 아무것도 쓰지 않는다

#### Scenario: 있는 SDN에 첫 노드를 준다

- **WHEN** SDN이 있는데 `{"node": "n2"}`로 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 첫 노드가 될 수 없는 노드

- **GIVEN** SDN이 없고 노드 `n3`이 유지보수 중이다
- **WHEN** `{"node": "n3"}`으로 부른다
- **THEN** 첫 중앙을 손으로 세울 때와 같은 검사를 해 400이고, 그 노드가 오프라인이면 409 `node_offline`이다

### Requirement: 자동 관리의 값은 정한 범위 안이어야 한다

API는 `PUT /sdn/auto`의 `centrals`가 1·3·5가 아니거나, `replace_after_secs`가 300~86400 밖이거나, 제외 목록 하나가 64개를 넘으면 400
`invalid_sdn_auto`로 거절해야 한다(SHALL).

#### Scenario: 짝수 목표

- **WHEN** `{"centrals": 2}`로 부른다
- **THEN** 400 `invalid_sdn_auto`이고 아무것도 쓰지 않는다

#### Scenario: 너무 짧은 바꾸기 시간

- **WHEN** `{"replace_after_secs": 10}`으로 부른다
- **THEN** 400 `invalid_sdn_auto`다

#### Scenario: 풀 수 없는 노드와 짝이 없는 주소

- **WHEN** `{"no_chassis": ["nope"]}`이나 `{"node": "nope"}`, 또는 `node` 없이 `{"address": "10.0.0.2"}`로 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 켜기와 SDN 끄기는 관리자가, 모든 노드가 기능을 알 때만 한다

API는 `PUT /sdn/auto`·`DELETE /sdn/auto`·`DELETE /sdn`에 `cluster.admin`을 요구하고, 자동 관리를 끄는 `DELETE /sdn/auto`를 뺀 둘은 `sdn-builtin`을
알리지 않은 노드가 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 권한이 없는 사용자

- **WHEN** `operator`가 `PUT /sdn/auto`를, `viewer`가 `DELETE /sdn/auto`를 부른다
- **THEN** 둘 다 403이다
- **AND** `viewer`의 `GET /sdn`은 200이고 자동 관리의 값(`auto.spec`)이 보인다

#### Scenario: 섞인 판에서 켠다

- **GIVEN** 노드 하나가 `sdn-builtin`을 알리지 않는다
- **WHEN** `PUT /sdn/auto`와 `PUT /sdn/auto?dry_run=true`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 자동 관리를 끈다

- **GIVEN** 자동 관리가 켜져 있고 노드 하나가 `sdn-builtin`을 알리지 않는다
- **WHEN** `DELETE /sdn/auto`를 부른다
- **THEN** 200이다

#### Scenario: 감사에 남는 글

- **WHEN** 관리자가 SDN이 없는 클러스터에서 `{"node": "n2"}`로 켜거나, 자동 관리를 끄거나, 준비 전의 SDN을 끈다
- **THEN** 감사 설명은 저마다 `sdn enable; sdn auto on (centrals 3, replace after 1800s), first central n2`, `sdn auto off`, `sdn disable`이다

### Requirement: 미리 보기는 쓰지 않고 끝까지 갔을 때의 할 일을 보인다

API는 `PUT /sdn/auto?dry_run=true`를 받으면 아무것도 쓰지 않고, 모든 단계가 성공한다고 보고 리더의 판단을 끝까지 돌려 나온 첫 중앙, 더할 중앙,
chassis를 깔 노드, 빠지는 노드를 200으로 답해야 한다(SHALL).

#### Scenario: SDN이 없는 노드 둘

- **GIVEN** SDN이 없고 투표 멤버 `node1`과 노드 `n2`가 있다
- **WHEN** 본문 `{}`로 미리 본다
- **THEN** 200이고 `init_node`는 `node1`, `chassis_to_install`은 `n2`, `centrals_to_add`는 빈 배열이다
- **AND** SDN은 여전히 없다

#### Scenario: 빠지는 노드

- **GIVEN** 노드 다섯 가운데 하나는 `no_chassis`에 있고 하나는 macOS다
- **WHEN** 미리 본다
- **THEN** `skipped`에 두 노드가 이름 순으로 `excluded (no_chassis)`와 `runs macOS`라는 까닭과 함께 있다
- **AND** 나머지 노드로 첫 중앙 하나와 더할 중앙 둘이 나온다

#### Scenario: 영구 오류로 멈춘 노드

- **GIVEN** 노드의 자동 설치가 멈췄고 마지막 오류가 `apt-get failed`다
- **WHEN** 미리 본다
- **THEN** 그 노드는 `chassis_to_install`에 없고 `skipped`의 까닭이 `stopped: apt-get failed`다

#### Scenario: 중앙을 바꾸거나 치우는 일

- **GIVEN** 손으로 세운 SDN에 오래 꺼진 중앙과, 중앙 목록 밖에서 중앙 DB를 알리는 온라인 노드가 있다
- **WHEN** 미리 본다
- **THEN** 200이고, 꺼진 중앙을 바꾸는 일과 남은 중앙 DB를 치우는 일은 응답에 나오지 않는다

#### Scenario: 물러서거나 설치 중인 노드

- **GIVEN** `n2`는 설치가 실패해 다음 시각을 기다리고 `n3`은 설치 Task가 돌고 있다
- **WHEN** 미리 본다
- **THEN** 둘 다 `chassis_to_install`에 있다

### Requirement: 자동 관리를 꺼도 SDN은 그대로다

API는 `DELETE /sdn/auto`를 받으면 자동 관리의 값만 지우고 SDN의 중앙·chassis·잠금은 그대로 둔 채 200으로 답해야 한다(SHALL).

#### Scenario: 끄고 다시 끈다

- **GIVEN** 자동 관리가 켜진, 잠금이 켜진 SDN이 있다
- **WHEN** `DELETE /sdn/auto`를 두 번 부른다
- **THEN** 두 번 다 200이고 응답에 `auto`가 없으며 `phase`와 잠금 값은 그대로다
- **AND** 그 뒤 리더는 SDN 작업을 스스로 만들지 않는다

#### Scenario: SDN이 없다

- **WHEN** SDN이 없는 클러스터에서 부른다
- **THEN** 404다

#### Scenario: 껐다 다시 켠다

- **GIVEN** 목표가 5이고 `no_central`에 `n3`이 있으며 `n2`의 자동 설치가 멈춰 있다
- **WHEN** `DELETE /sdn/auto`를 부른 뒤 본문 `{}`로 `PUT /sdn/auto`를 부른다
- **THEN** `centrals`는 3이고 두 제외 목록이 비어 `n3`이 다시 중앙 후보가 될 수 있다
- **AND** `n2`의 멈춘 기록과 `sdn_rules_installed`는 남아 있어, 멈춤이 이어지고 경보 규칙을 다시 깔지 않는다

### Requirement: SDN은 준비되기 전에만 끌 수 있다

API는 `DELETE /sdn`을 받으면 SDN이 준비되지 않았고 중앙이 없으며 끝나지 않은 SDN Task가 없을 때만 SDN 기록을 지우고 204로 답해야 한다(SHALL).

#### Scenario: 실패한 첫 세우기를 끈다

- **GIVEN** 첫 세우기 Task가 `package_install_failed`로 끝났고 중앙이 없다
- **WHEN** `DELETE /sdn`을 부른다
- **THEN** 204이고 `GET /sdn`에 `phase`가 없으며, 리더는 첫 세우기를 다시 만들지 않는다
- **AND** 노드에 이미 깔린 꾸러미를 지우는 작업은 만들지 않는다

#### Scenario: 세우는 중이다

- **GIVEN** `sdn-init`이 끝나지 않았다
- **WHEN** `DELETE /sdn`을 부른다
- **THEN** 409 `sdn_busy`다

#### Scenario: 준비된 SDN

- **WHEN** 준비된 SDN에 부른다
- **THEN** 409 `sdn_exists`이고 메시지가 `orbivisorctl sdn auto off`를 알린다

#### Scenario: SDN이 없다

- **WHEN** SDN이 없는 클러스터에서 부른다
- **THEN** 404다

### Requirement: SDN을 켠 새 클러스터는 첫 노드에 세울 SDN을 함께 만든다

노드는 SDN을 켠 채 새 클러스터를 만들면 자동 관리가 기본값이고 첫 노드가 자기 자신인 SDN을 함께 만들어야 한다(SHALL).

#### Scenario: 켠 채로 만든다

- **WHEN** 노드가 SDN을 켠 클러스터를 만든다
- **THEN** SDN의 `phase`는 `bootstrapping`, `auto`는 `centrals` 3·`replace_after_secs` 1800, 첫 노드는 그 노드이고 `created_with_cluster`가 참이다
- **AND** 클러스터 기록에 OVN 전용 CA가 없고, 클러스터 만들기는 꾸러미 설치를 기다리지 않는다

#### Scenario: 끈 채로 만든다

- **WHEN** 노드가 SDN을 끈 클러스터를 만든다
- **THEN** SDN 기록과 OVN 전용 CA가 없다

#### Scenario: 이어서 첫 중앙을 세운다

- **GIVEN** 켠 채로 만든 클러스터다
- **WHEN** 리더가 SDN을 처음 본다
- **THEN** 그 노드에 `sdn-init` Task 하나를 만든다

### Requirement: 첫 중앙은 정해진 노드에 세우고 그 노드를 오래 잃었을 때만 옮긴다

리더는 SDN이 준비되기 전에는 정해진 첫 노드에 `sdn-init`을 만들고, 그 노드가 정해지지 않았거나 지워졌거나 `replace_after_secs` 이상 꺼져 있을 때만
다른 노드를 골라야 한다(SHALL).

#### Scenario: 첫 노드가 정해지지 않았다

- **GIVEN** 온라인 Linux 노드 `n1`과 투표 멤버 `n2`가 있다
- **WHEN** 리더가 첫 노드를 고른다
- **THEN** 투표 멤버인 `n2`를 고른다(투표 멤버가 없거나 여럿이면 이름 순이고, `no_central`의 노드는 고르지 않는다)

#### Scenario: 첫 노드가 꺼져 있다

- **GIVEN** 첫 노드 `n1`이 꺼진 지 11분이고 `replace_after_secs`는 1800이다
- **WHEN** 리더가 본다
- **THEN** Task를 만들지 않고 `waiting`에 `n1 is offline (11m)`이 든 까닭을 적는다
- **AND** 1800초가 되면 다른 노드에 `sdn-init`을 만든다

#### Scenario: 첫 노드가 유지보수 중이다

- **WHEN** 첫 노드가 온라인이고 유지보수 중이다
- **THEN** 다른 노드로 옮기지 않고 유지보수를 끝내라는 까닭을 `waiting`에 적는다

#### Scenario: 첫 노드가 OVN을 돌릴 수 없다

- **GIVEN** 첫 노드 `n1`이 온라인이지만 underlay 주소가 없다
- **WHEN** 리더가 본다
- **THEN** 다른 노드로 옮기지 않고 `waiting`이 `n1 cannot run OVN: no underlay address ([network] underlay)`다

#### Scenario: 세울 노드가 없다

- **GIVEN** 온라인 노드가 모두 macOS다
- **WHEN** 리더가 본다
- **THEN** `waiting`이 `no online Linux node can run the first OVN central`이다

### Requirement: 준비된 SDN에서는 chassis가 아닌 노드마다 한 번에 넷까지 깐다

리더는 SDN이 준비되면 아직 chassis가 아닌 온라인 Linux 노드마다 이름 순으로, 도는 것을 합쳐 넷을 넘지 않게 `sdn-chassis-install`을 만들어야
한다(SHALL).

#### Scenario: 노드 셋이 들어온다

- **GIVEN** 첫 중앙이 준비됐다
- **WHEN** 노드 `n2`·`n3`·`n4`가 합류한다
- **THEN** 노드마다 `sdn-chassis-install` 하나씩, 셋을 만든다

#### Scenario: 노드가 많다

- **GIVEN** chassis가 아닌 노드가 일곱이다
- **WHEN** 리더가 본다
- **THEN** 이름 순으로 앞의 넷에만 만들고, 하나가 돌고 있으면 셋만 더 만든다

#### Scenario: 깔지 않는 노드와 까는 노드

- **WHEN** 위트니스·macOS·underlay 주소가 없는 노드·오프라인 노드·`no_chassis`의 노드·이미 `ready`·`configuring`·`down`인 chassis가 있다
- **THEN** 그 노드에는 만들지 않는다
- **AND** 유지보수 중인 노드에는 만든다

#### Scenario: 설치가 끝났지만 노드가 아직 알리지 않았다

- **GIVEN** 노드의 설치 Task가 성공했고 노드의 chassis 상태는 아직 없다
- **WHEN** 120초가 지나지 않았다
- **THEN** 다시 깔지 않는다
- **AND** 노드가 chassis를 알리면 기록을 지우고, 120초가 지나도 알리지 않으면 다시 깐다

#### Scenario: `no_chassis`의 노드에 손으로 깐다

- **GIVEN** chassis가 아닌 온라인 Linux 노드 `n4`가 `no_chassis`에 있다
- **WHEN** 관리자가 `{"nodes": ["n4"]}`나 `{"all": true}`로 `POST /sdn/chassis`를 부른다
- **THEN** 202이고 `n4`에 `sdn-chassis-install`이 생긴다

### Requirement: 중앙은 목표를 넘지 않는 가장 큰 홀수까지만 늘리고 줄이지 않는다

리더는 지금 중앙과 후보를 합친 수와 `centrals` 가운데 작은 쪽을 넘지 않는 가장 큰 홀수까지 `sdn-central-add`를 하나씩 만들고, 중앙이 목표보다
많아도 수를 맞추려고 빼지 않아야 한다(SHALL).

#### Scenario: 노드가 둘이다

- **GIVEN** 중앙 하나와 준비된 chassis 하나가 있고 목표는 3이다
- **WHEN** 리더가 본다
- **THEN** 중앙을 더하지 않고 `waiting`이 `1 central: 1 more ready chassis needed for 3`이다

#### Scenario: 셋까지 늘린다

- **GIVEN** 중앙 하나와 준비된 chassis 둘 이상이 있고 목표는 3이다
- **WHEN** 리더가 본다
- **THEN** `sdn-central-add` 하나를 만들고 `waiting`이 `adding central 2 of 3`이다
- **AND** 그것이 끝나면 셋째를 더하고, 셋이 되면 후보가 남아도 더하지 않는다

#### Scenario: 목표를 낮췄다

- **GIVEN** 온라인 중앙이 다섯이고 목표는 3이다
- **WHEN** 리더가 본다
- **THEN** 중앙을 빼지 않는다

### Requirement: 중앙을 더할 때는 준비된 같은 판의 chassis 중 투표 멤버가 먼저다

리더는 중앙을 더할 때 온라인이고 유지보수 중이 아니며 `no_central`에 없는, OVN 주·부 판이 SDN과 같은 `ready` chassis만 추가 후보로 보고, 투표 멤버, 지금 중앙과 다른
`zone`, 이름의 차례로 골라야 한다(SHALL).

#### Scenario: 차례

- **GIVEN** 중앙 `n1`은 `zone`이 `a`이고, 후보 `n2`(`a`)·`n3`(`b`)·`n5`(투표 멤버, `a`)·`n6`(투표 멤버, `zone` 없음)이 있다
- **WHEN** 리더가 후보를 고른다
- **THEN** 차례는 `n6`, `n5`, `n3`, `n2`다

#### Scenario: 빠지는 노드

- **WHEN** OVN 판이 SDN의 24.03과 다른 24.09인 노드, `no_central`의 노드, 아직 chassis가 아닌 노드, 유지보수 중인 노드, 앞선 실패로 물러서는 노드가 있다
- **THEN** 모두 후보가 아니다

### Requirement: 중앙 더하기와 빼기는 정족수가 있고 다른 중앙 일이 없을 때 하나만 한다

리더는 NB와 SB에서 모두 리더나 팔로워인 온라인 중앙이 과반이고 끝나지 않은 다른 중앙 작업이 없을 때만 중앙을 더하거나 빼는 작업을 하나 만들어야
한다(SHALL).

#### Scenario: 정족수가 없다

- **GIVEN** 중앙 셋 가운데 둘이 꺼졌다
- **WHEN** 꺼진 지 `replace_after_secs`가 넘었다
- **THEN** 중앙 작업을 만들지 않고 `waiting`이 `no quorum: 1 of 3 OVN centrals are in the NB and SB clusters`다

#### Scenario: 다른 중앙 일이 돈다

- **GIVEN** 관리자가 부른 잠금 바꾸기나 중앙 더하기가 끝나지 않았다
- **WHEN** 리더가 본다
- **THEN** 중앙 작업은 만들지 않고 chassis 설치는 만든다

#### Scenario: 하나뿐인 중앙을 잃었다

- **GIVEN** 모든 노드가 `sdn-failover`를 알리고 유일한 중앙이 유지보수 없이 오프라인이 된 지 1800초다
- **WHEN** 터널이 살아 있다는 보고가 없고 교체 후보가 있으며 기본 설정에서 다른 중앙 작업이 없다
- **THEN** 더하기와 빼기 대신 `sdn-central-rebuild`를 계획한다. 이때는 `down`인 chassis도 후보가 된다

### Requirement: 오래 꺼진 중앙은 새 중앙을 더한 뒤 내쫓는다

리더는 정족수가 있는 중앙 여럿 중 유지보수 중이 아닌 중앙이 `replace_after_secs` 이상 꺼져 있으면, 온라인 중앙이 목표보다 적을 때는 후보를 먼저 중앙으로 더하고 목표 이상일
때는 더하지 않고 꺼진 중앙을 빼야 한다(SHALL).

#### Scenario: 후보가 있다

- **GIVEN** 중앙 셋 가운데 `n3`이 꺼진 지 1800초이고 준비된 chassis `n4`가 있다
- **WHEN** 리더가 본다
- **THEN** `n4`에 `sdn-central-add`를 만들고, 그것이 끝나면 산 중앙에 `n3`을 내쫓는 `sdn-central-kick`을 만든다
- **AND** 1799초까지는 아무것도 하지 않는다

#### Scenario: 후보가 없다

- **GIVEN** 목표가 3이고 중앙 셋 가운데 `n3`이 꺼진 지 30분이라 온라인 중앙이 둘이다
- **WHEN** 꺼진 중앙을 대신할 후보가 없다
- **THEN** 빼지 않고 `waiting`이 `central n3 offline for 30m; no node can replace it`이다

#### Scenario: 중앙이 이미 다섯이다

- **GIVEN** 목표가 5이고 중앙 다섯 가운데 하나가 오래 꺼졌으며 후보가 있다
- **WHEN** 리더가 본다
- **THEN** 꺼진 중앙을 먼저 뺀다

#### Scenario: 유지보수 중인 중앙

- **WHEN** 꺼진 중앙이 유지보수 중이다
- **THEN** 바꾸지 않는다

#### Scenario: 리더가 바뀌었다

- **GIVEN** 중앙이 꺼진 지 20분이다
- **WHEN** 다른 노드가 리더가 된다
- **THEN** 새 리더는 꺼진 시간을 처음 본 때부터 다시 센다

### Requirement: 목록 밖에서 중앙 DB를 가진 온라인 노드는 치운다

리더는 중앙이 모두 온라인이면, 중앙 목록 밖에서 이 SDN의 중앙 DB를 알리는 온라인 노드에 `sdn-central-remove`를 만들어야 한다(SHALL).

#### Scenario: 돌아온 옛 중앙

- **GIVEN** 내쫓긴 뒤 다시 켜진 노드 `n2`가 중앙 DB를 알리고, 정족수가 있으며 중앙은 모두 온라인이다
- **WHEN** 리더가 본다
- **THEN** `n2`에 `sdn-central-remove`를 만든다

#### Scenario: 지금 더하는 중인 노드

- **GIVEN** `n4`를 중앙으로 더하는 작업이 자리를 잡고 있다
- **WHEN** `n4`가 중앙 DB를 알린다
- **THEN** 빼지 않는다

### Requirement: 실패한 노드 일은 점점 길게 물러서며 다시 한다

노드는 리더가 자동으로 만든 첫 세우기·chassis 설치·중앙 더하기가 실패로 끝날 때마다 그 노드의 시도 수를 올려 적고, 리더는 이어 실패한 수에 따라
120초·600초·1800초·3600초, 그 뒤로는 21600초가 지난 뒤에 다시 만들어야 한다(SHALL).

#### Scenario: 꾸러미 설치가 실패했다

- **GIVEN** `n2`의 설치가 `package_install_failed`로 처음 실패했다
- **WHEN** Task를 돌린 노드가 그 끝을 적는다
- **THEN** 기록의 `attempts`는 1, `last_code`는 `package_install_failed`, `next_at`은 120초 뒤다
- **AND** 그 시각이 지나면 둘째 시도를 만들고, 또 실패하면 `next_at`은 600초 뒤다

#### Scenario: 리더가 바뀌었다

- **GIVEN** `next_at`이 아직 지나지 않았다
- **WHEN** 새 리더가 본다
- **THEN** 그 시각까지 다시 하지 않는다

#### Scenario: 끝이 적히지 않은 Task

- **GIVEN** `n2`가 기다리는 설치 Task가, 돌리던 노드가 꺼져 다른 곳에서 실패로 끝났거나 기록째 사라졌다
- **WHEN** 리더가 다음 차례에 본다
- **THEN** 리더가 그 끝을 적고, 사라진 Task는 `task <id> is gone`이라는 실패로 센다

#### Scenario: 이어 실패하다 성공했다

- **GIVEN** 첫 세우기나 중앙 더하기가 두 번 이어 실패했다
- **WHEN** 셋째 Task가 성공한다
- **THEN** 그 노드의 기록이 없어져, 다음에 실패하면 시도 수를 1부터 센다

#### Scenario: 작업을 만들지 못했다

- **WHEN** 그사이 상태가 바뀌어 작업 만들기가 409나 400으로 거절됐다
- **THEN** 까닭을 `last_error`에 적고 시도 수는 올리지 않으며, 앞선 실패가 없으면 120초 뒤에 다시 한다

#### Scenario: 노드의 일이 바뀌었다

- **GIVEN** chassis 설치가 세 번 실패한 노드다
- **WHEN** 리더가 그 노드에 중앙 더하기를 만든다
- **THEN** 시도 수를 0부터 다시 센다

### Requirement: 다시 해도 같은 실패는 노드가 바뀔 때까지 멈춘다

리더는 노드 일이 `sdn_unsupported_host`·`sdn_foreign_ovn`·`sdn_release_mismatch`·`sdn_no_ovn_packages`로 실패하면 그 노드의 기록을 `blocked`로 두고,
노드의 판·기능·underlay 주소·하이퍼바이저·chassis 상태·OVN 판 가운데 하나가 바뀔 때까지 다시 만들지 않아야 한다(SHALL).

#### Scenario: 다른 OVN이 쓰는 노드

- **WHEN** `n2`의 설치가 `sdn_foreign_ovn`으로 실패했다
- **THEN** 기록의 `blocked`가 참이고 `next_at`이 없으며, 시간이 지나도 다시 만들지 않는다

#### Scenario: 노드가 바뀌었다

- **GIVEN** `n2`가 멈춰 있다
- **WHEN** `n2`가 새 Orbivisor 판을 알린다
- **THEN** 기록을 지우고 곧바로 다시 만든다

### Requirement: 손으로 다시 하면 그 노드의 자동 기록을 지운다

API는 `POST /sdn`·`POST /sdn/centrals`·`POST /sdn/chassis`가 Task를 만들면 그 노드의 자동 시도 기록(시도 수, 다음 시각, 멈춤)을 지워야 한다(SHALL).

#### Scenario: 멈춘 노드에 손으로 설치한다

- **GIVEN** `n2`의 자동 설치가 `sdn_unsupported_host`로 멈췄다
- **WHEN** `{"nodes": ["n2"]}`로 `POST /sdn/chassis`를 부른다
- **THEN** 202이고 Task가 곧바로 생기며 `n2`의 자동 기록이 없다

### Requirement: 손으로 뺀 중앙은 자동으로 다시 넣지 않는다

API는 자동 관리 중에 `DELETE /sdn/centrals/{node}`가 Task를 만들면 그 노드를 `no_central`에 더하고 되돌리는 명령을 `orbivisor-warning`으로 알려야
한다(SHALL).

#### Scenario: 셋 가운데 하나를 뺀다

- **GIVEN** 자동 관리 중이고 중앙이 `node1`·`n2`·`n3`이다
- **WHEN** `DELETE /sdn/centrals/n3`을 부른다
- **THEN** 202이고 `no_central`에 `n3`이 들어간다
- **AND** `orbivisor-warning`에 중앙이 짝수가 된다는 경고와 `sdn auto set --allow-central n3`이 함께 있다

#### Scenario: 뺀 뒤 후보가 없다

- **GIVEN** `n3`이 빠져 준비된 chassis로 남았다
- **WHEN** 리더가 본다
- **THEN** `n3`을 다시 더하지 않고 `waiting`이 `2 centrals: 1 more ready chassis needed for 3`이다

#### Scenario: 제외한 노드를 손으로 다시 더한다

- **GIVEN** `no_central`에 준비된 chassis `n3`이 있다
- **WHEN** 관리자가 `{"node": "n3"}`으로 `POST /sdn/centrals`를 부른다
- **THEN** 202이고 `n3`에 `sdn-central-add`가 생기며, `no_central`에는 `n3`이 그대로 남는다

#### Scenario: 리더가 뺀 중앙

- **WHEN** 리더가 오래 꺼진 중앙을 바꾸며 뺐다
- **THEN** 그 노드는 `no_central`에 들어가지 않는다

### Requirement: 자동 관리 중인 SDN이 준비되면 SDN 경보 규칙을 한 번 깐다

리더는 자동 관리 중인 SDN이 `ready`이고 중앙이 하나 이상이면 권하는 SDN 경보 규칙 중 지원하는 규칙을 대상 없이 한 번만 만들되 같은 이름의 규칙이나 같은 조건을 맡는 기본 안전 규칙이 있으면 건너뛰어야 한다(SHALL).

#### Scenario: 정족수의 기본 규칙이 이미 있다

- **GIVEN** 모든 노드가 `lb-metrics`·`lb-tls`·`lb-proxy`를 알리고 규칙 `default-sdn-quorum-lost`만 있다
- **WHEN** 자동으로 세운 SDN이 준비된다
- **THEN** 열두 개 가운데 `sdn-quorum-lost`를 뺀 열한 개를 만들고 `status.auto.sdn_rules_installed`가 참이 된다

#### Scenario: 앞 판 노드가 있을 때 처음 깐다

- **GIVEN** 모든 노드가 `sdn-builtin`을 알리지만 하나는 `lb-metrics`·`lb-tls`·`lb-proxy`를 모두 알리지 않고 `default-sdn-quorum-lost`만 있다
- **WHEN** SDN이 준비되어 자동 설치를 마친다
- **THEN** `lb-metrics`가 필요한 `sdn-lb-no-members`·`sdn-lb-autoscale-max`, `lb-tls`가 필요한 `sdn-lb-certificate-expiring`, `lb-proxy`가 필요한 `sdn-lb-server-errors`도 빼고 일곱 개를 만든 뒤 `sdn_rules_installed`를 참으로 적는다
- **AND** 나중에 모든 노드가 세 기능을 알려도 이 표지가 남아 있으면 네 규칙을 자동으로 추가하지 않는다

#### Scenario: 관리자가 지운 규칙

- **GIVEN** 한 번 깐 뒤 관리자가 `sdn-chassis-down`을 지웠다
- **WHEN** 리더가 다시 본다
- **THEN** 다시 만들지 않는다

### Requirement: 자동 관리가 한 일은 시스템의 일로 남는다

리더는 자동 관리로 SDN 작업을 만들면 요청자 레이블이 없는 Task를 만들고 감사 로그에 동작이 `sdn.auto`인 시스템 항목을 남겨야 한다(SHALL).

#### Scenario: 첫 세우기부터 중앙 셋까지

- **WHEN** 리더가 첫 중앙을 세우고 chassis를 깔고 중앙을 더한다
- **THEN** 감사 항목의 설명은 `sdn auto: sdn init node1`, `sdn auto: sdn chassis install …`, `sdn auto: sdn central add …`로 시작한다
- **AND** Task에 `requested-by` 레이블이 없다

#### Scenario: 할 일이 없다

- **GIVEN** 중앙 셋이 모두 준비됐고 chassis가 아닌 노드가 없다
- **WHEN** 리더가 다시 본다
- **THEN** Task도 기록도 쓰지 않는다

### Requirement: 자동 일이 두 번 이어 실패하거나 멈추면 `sdn_auto_failed`가 참이다

리더는 자동 관리 중인 SDN의 노드 기록에서 `attempts`가 2 이상이거나 `blocked`인 온라인 노드마다 `sdn_auto_failed`를 참으로 평가해야 한다(SHALL).

#### Scenario: 세우는 중의 실패

- **GIVEN** SDN이 아직 `bootstrapping`이고 `n1`의 첫 세우기가 두 번 실패했다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상 `n1`이 참이고 문구가 `SDN (OVN) automatic setup on n1 keeps failing (attempt 2, next try in 10m): …`이다

#### Scenario: 멈춘 노드

- **WHEN** `n3`의 chassis 설치가 한 번 만에 멈췄다
- **THEN** 대상 `n3`이 참이고 문구가 `orbivisorctl sdn chassis install n3`을 알린다

#### Scenario: 참이 아닌 노드

- **WHEN** 한 번만 실패한 노드와, 여러 번 실패했지만 오프라인인 노드가 있다
- **THEN** 앞은 거짓이고 뒤는 모름이다
- **AND** 자동 관리가 꺼져 있으면 기록이 남아 있어도 대상이 없다

#### Scenario: 다시 하는 동안과 풀리는 때

- **GIVEN** `n2`의 설치가 두 번 이어 실패했다
- **WHEN** 셋째 설치 Task가 돈다
- **THEN** 시도 수가 남아 있어 대상 `n2`는 계속 참이다
- **AND** 그 Task가 성공하거나, 손으로 다시 해 기록이 지워지면 더는 참이 아니다

#### Scenario: 섞인 판에서 규칙을 만든다

- **GIVEN** `sdn-builtin`을 알리지 않은 노드가 있다
- **WHEN** 조건이 `sdn_auto_failed`인 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 상태는 자동 관리의 값과 기다리는 까닭, 노드마다의 기록을 보인다

API와 CLI는 자동 관리 중일 때만 `GET /sdn`의 `auto`와 `sdn status`에 자동 관리의 값, 기다리는 까닭, 마지막으로 한 일, 노드마다의 기록을 보여야 한다(SHALL).

#### Scenario: `GET /sdn`

- **GIVEN** `n2`의 자동 설치가 한 번 실패했다
- **WHEN** `GET /sdn`을 부른다
- **THEN** `auto.nodes`에 이름이 `n2`이고 `state.attempts`가 1인 항목이 있다(이름 순이고, 지운 노드는 이름 대신 id다)

#### Scenario: 첫 세우기가 실패했다

- **GIVEN** `n1`의 첫 세우기가 한 번 실패했고 다음 시각이 60초 뒤다
- **WHEN** 리더가 본다
- **THEN** `waiting`이 `setting up OVN on n1 failed (attempt 1); next try in 1m: <오류>`이고, 멈췄으면 `setting up OVN on n1 stopped: <오류>`다
- **AND** 준비된 SDN에서 chassis 설치나 중앙 더하기가 실패한 까닭은 `waiting`에 없고 그 노드의 기록에만 있다

#### Scenario: 클러스터에서 사라진 노드

- **GIVEN** 자동 기록이 있던 노드가 클러스터에서 빠졌다
- **WHEN** 리더가 다음 차례에 본다
- **THEN** 그 노드의 기록을 지운다

#### Scenario: `sdn status`

- **GIVEN** 클러스터를 만들 때 켠 SDN이고 `n1`은 두 번 실패, `n2`는 멈춤, `n3`은 도는 중이다
- **WHEN** `sdn status`를 부른다
- **THEN** `auto: on (centrals 3, replace an offline central after 1800s, turned on with the cluster)`와 `waiting:`·`last action:` 줄이 있다
- **AND** 표의 `NEXT`는 `n1`이 다음 시각, `n2`가 `stopped`, `n3`이 `running`이다

#### Scenario: 손으로 관리하는 SDN

- **WHEN** 자동 관리가 없는 SDN에서 `sdn status`를 부른다
- **THEN** `auto:` 줄이 없다

### Requirement: CLI는 자동 관리를 켜고 끄고 바꾸는 명령을 나눠 준다

CLI는 `sdn enable`로 SDN을, `sdn auto on`으로 이미 있는 SDN의 자동 관리를 켜고, `sdn auto off`로 자동 관리를, `sdn disable`로 준비되지 않은 SDN을 꺼야
한다(SHALL).

#### Scenario: SDN을 켠다

- **WHEN** `sdn enable --dry-run`과 `sdn enable`을 차례로 부른다
- **THEN** 앞은 `PUT /sdn/auto?dry_run=true`를 보내 첫 중앙, 더할 중앙, chassis를 깔 노드, 빠지는 노드와 까닭을 노드 이름으로 찍는다
- **AND** 뒤는 `PUT /sdn/auto`를 보내고 세우기가 끝나기를 기다리지 않고 `sdn: on`으로 시작하는 줄을 찍는다

#### Scenario: 이미 있는 SDN에 `sdn enable`을 부른다

- **GIVEN** 자동 관리의 바꾸기 시간이 3600초이고 `no_central`에 `n3`이 있다
- **WHEN** `sdn enable --centrals 5`를 부른다
- **THEN** 본문은 `{"centrals": 5}`뿐이라 바꾸기 시간은 1800초가 되고 두 제외 목록은 비며, `sdn: on`으로 시작하는 줄을 찍는다

#### Scenario: 자동 관리 켜기를 미리 본다

- **WHEN** `sdn auto on --dry-run`을 부른다
- **THEN** 자동 관리가 켜져 있으면 지금 값을, 꺼져 있으면 `{}`를 `PUT /sdn/auto?dry_run=true`로 보낸다

#### Scenario: 이미 켠 자동 관리

- **WHEN** 자동 관리 중에 `sdn auto on`을 부른다
- **THEN** 바꾸는 요청을 보내지 않고 `sdn: automatic management is already on`을 찍는다

#### Scenario: SDN이 없는데 자동 관리를 켠다

- **WHEN** SDN이 없는 클러스터에서 `sdn auto on`을 부른다
- **THEN** `orbivisorctl sdn enable`을 알리며 실패한다

#### Scenario: 끈다

- **WHEN** `sdn auto off`와 `sdn disable`을 부른다
- **THEN** 앞은 `DELETE /sdn/auto`, 뒤는 `DELETE /sdn`을 보낸다

### Requirement: `sdn auto set`은 준 값만 고친다

CLI는 `sdn auto set`을 받으면 지금 값을 읽어 준 옵션만 바꾼 전체 값을 `PUT /sdn/auto`로 보내야 한다(SHALL).

#### Scenario: 목표와 목록을 바꾼다

- **GIVEN** `no_central`에 `n3`이 있다
- **WHEN** `--centrals`, `--no-chassis <노드>`, `--allow-central n3`을 줘 부른다
- **THEN** 본문의 `centrals`는 새 값, `no_chassis`는 더한 노드의 id를 담고, `no_central`에서 `n3`이 빠지며, `replace_after_secs`는 지금 값이다

#### Scenario: 자동 관리가 꺼져 있다

- **WHEN** 자동 관리가 없을 때 부른다
- **THEN** 보내지 않고 `sdn auto on`을 알리며 실패한다

### Requirement: 웹은 SDN 켜기에서 자동 관리를 기본으로 내놓는다

웹 화면은 모든 노드가 `sdn-builtin`을 알리면 `/sdn`의 세우기 서랍에서 "Orbivisor가 관리"를 처음 값으로 고르고 값이 바뀔 때마다 서버의 미리 보기를
보여야 한다(SHALL).

#### Scenario: 기본값으로 연다

- **GIVEN** 관리자이고 SDN이 없다
- **WHEN** "SDN 켜기"를 누르거나 처음 설정 도우미의 SDN 줄이 가리키는 `/sdn?create=1`을 연다
- **THEN** 목표 3으로 `PUT /sdn/auto?dry_run=true`를 보내고 첫 중앙, 연결할 노드, 빠지는 노드와 까닭을 보인다

#### Scenario: 값을 바꿔 켠다

- **WHEN** 목표 5, 첫 노드 `n2`, 중앙에서 뺄 노드 `n3`을 고르고 켠다
- **THEN** 새 값으로 다시 미리 보고, `{"centrals": 5, "node": "n2", "no_central": ["n3"]}`으로 `PUT /sdn/auto`를 보낸 뒤 서랍을 닫는다

#### Scenario: 미리 보기가 오지 않았다

- **GIVEN** 미리 보기를 기다리는 중이거나 미리 보기가 실패했다
- **WHEN** "켜기"를 누른다
- **THEN** 막지 않고 고른 값으로 `PUT /sdn/auto`를 보낸다

#### Scenario: 직접 고른다

- **WHEN** 관리 방식을 "직접 고르기"로 바꾼다
- **THEN** 미리 보기가 사라지고 `PUT /sdn/auto`로 켜지 않는다

### Requirement: 웹은 자동으로 세우는 동안 진행과 SDN 끄기를 보인다

웹 화면은 자동 관리 중인 SDN이 준비되기 전이면 맨 위에 도는 단계나 기다리는 까닭을 보이고, 중앙이 없을 때 관리자에게 SDN 끄기를 내놓아야 한다(SHALL).

#### Scenario: 두 번 실패한 첫 세우기

- **GIVEN** `waiting`이 `setting up OVN on node-a failed (attempt 2); …`이고 도는 SDN Task가 없다
- **WHEN** 관리자가 `/sdn`을 본다
- **THEN** 그 까닭과 "SDN 끄기"가 보이고, 확인하면 `DELETE /sdn`을 보낸다

#### Scenario: 세우기가 돈다

- **WHEN** 끝나지 않은 SDN Task가 있다
- **THEN** "SDN 끄기"는 눌리지 않는다

### Requirement: 웹의 자동 관리 구획에서 바꾸고 끄고 지금 다시 한다

웹 화면은 모든 노드가 `sdn-builtin`을 알리면 `/sdn`에 자동 관리의 값과 기록을 보이고, 관리자가 바꾸기, 끄기, 실패한 노드의 "지금 다시"를 하게 해야
한다(SHALL).

#### Scenario: 실패한 노드를 지금 다시 한다

- **GIVEN** `node-c`의 자동 설치가 두 번 실패했다
- **WHEN** 관리자가 chassis 표의 그 줄에서 "지금 다시"를 누른다
- **THEN** 시도 수와 다음 시각, 오류가 줄에 보이고 `POST /sdn/chassis`를 그 노드로 보낸다

#### Scenario: 첫 세우기와 중앙 더하기를 지금 다시 한다

- **GIVEN** 자동 관리 구획에 `node-a`의 첫 세우기나 중앙 더하기가 실패한 기록이 있다
- **WHEN** 관리자가 그 줄의 "지금 다시"를 누른다
- **THEN** 첫 세우기면 `POST /sdn`, 중앙 더하기면 `POST /sdn/centrals`를 그 노드로 보낸다

#### Scenario: 값을 바꾼다

- **WHEN** 목표 5, 바꾸기 1시간, `node-c`의 자동 연결 끄기를 골라 저장한다
- **THEN** `centrals`·`replace_after_secs`·`no_chassis`·`no_central`을 모두 담아 `PUT /sdn/auto`를 보낸다

#### Scenario: 손으로 세운 SDN

- **GIVEN** 준비된 SDN에 자동 관리가 없다
- **WHEN** 관리자가 자동 관리 켜기를 누른다
- **THEN** 미리 보기를 먼저 보이고, 미리 보기에 성공해야 "켜기"가 눌리며, 켜면 본문 `{}`로 `PUT /sdn/auto`를 보낸다

#### Scenario: 옛 노드가 남았다

- **WHEN** `sdn-builtin`을 알리지 않은 노드가 있다
- **THEN** 자동 관리 구획이 없다

### Requirement: 웹의 노드 목록은 자동 설치의 상태를 보인다

웹 화면은 노드 목록의 SDN 칸에 chassis가 준비되지 않은 노드의 자동 설치가 도는 중인지, 몇 번 실패했는지, 멈췄는지를 보여야 한다(SHALL).

#### Scenario: 도는 노드와 실패한 노드

- **GIVEN** `node-b`는 세 번 실패했고 `node-c`는 설치 Task가 돌며 `node-a`는 준비됐다
- **WHEN** 노드 목록을 본다
- **THEN** `node-b`에 실패 3번째, `node-c`에 자동으로 설치 중이라는 칩이 있고 `node-a`에는 없다

### Requirement: 웹은 중앙인 노드의 역할을 넘기고 이어서 지운다

웹 화면은 노드 지우기가 409 `sdn_central_on_node`로 거절되면, 모든 노드가 `sdn-builtin`을 알릴 때 중앙에서 빼는 Task가 끝나기를 기다린 뒤 다시 지우는
단추 하나를 내놓아야 한다(SHALL).

#### Scenario: 꺼진 중앙 노드를 지운다

- **GIVEN** 중앙인 `node-b`가 꺼졌고 관리자가 이름을 쳐 지우기를 확인했다
- **WHEN** 거절된 뒤 "중앙 역할 넘기고 지우기"를 누른다
- **THEN** `DELETE /sdn/centrals/{node}`를 보내고 그 Task가 성공하면 `DELETE /nodes/{key}`를 다시 보낸다

#### Scenario: 옛 노드가 남았다

- **WHEN** `sdn-builtin`을 알리지 않은 노드가 있다
- **THEN** SDN에서 빼는 단추만 있고 이어서 지우지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 자동 관리는 켜져 있고 모든 노드가 `sdn-builtin`을 알 때 리더에서만 일한다 | `crates/orbivisor-api/src/sdn_auto.rs::run` `crates/orbivisor-api/src/sdn_auto.rs::tick_once` `crates/orbivisor-types/src/sdn/auto.rs::plan` | `crates/orbivisor-api/tests/sdn_auto.rs::nothing_without_auto_and_waits_for_upgrades` `crates/orbivisor-types/src/sdn/auto/tests.rs::nothing_without_auto_or_with_old_nodes` | 시험 |
| 켜기는 SDN이 없으면 만들고 있으면 자동 관리의 값만 바꾼다 | `crates/orbivisor-api/src/sdn.rs::set_auto` `crates/orbivisor-api/src/sdn_ops.rs::auto_sdn` | `crates/orbivisor-api/tests/sdn_auto.rs::enable_api_previews_creates_and_changes` | 시험 |
| 자동 관리의 값은 정한 범위 안이어야 한다 | `crates/orbivisor-types/src/sdn/auto.rs::validate` `crates/orbivisor-api/src/sdn.rs::set_auto` | `crates/orbivisor-types/src/sdn/auto/tests.rs::auto_is_validated` `crates/orbivisor-api/tests/sdn_auto.rs::enable_api_previews_creates_and_changes` | 시험 |
| 켜기와 SDN 끄기는 관리자가, 모든 노드가 기능을 알 때만 한다 | `crates/orbivisor-api/src/sdn.rs::set_auto` `crates/orbivisor-api/src/sdn.rs::delete_auto` `crates/orbivisor-api/src/sdn.rs::delete_sdn` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/sdn_auto.rs::enable_api_previews_creates_and_changes` | 시험 |
| 미리 보기는 쓰지 않고 끝까지 갔을 때의 할 일을 보인다 | `crates/orbivisor-types/src/sdn/auto.rs::preview` `crates/orbivisor-api/src/sdn.rs::set_auto` | `crates/orbivisor-types/src/sdn/auto/tests.rs::preview_runs_the_plan_to_the_end` `crates/orbivisor-api/tests/sdn_auto.rs::enable_api_previews_creates_and_changes` | 시험 |
| 자동 관리를 꺼도 SDN은 그대로다 | `crates/orbivisor-api/src/sdn.rs::delete_auto` `crates/orbivisor-api/src/sdn.rs::set_auto` | `crates/orbivisor-api/tests/sdn_auto.rs::enable_api_previews_creates_and_changes` | 시험 |
| SDN은 준비되기 전에만 끌 수 있다 | `crates/orbivisor-api/src/sdn.rs::delete_sdn` | `crates/orbivisor-api/tests/sdn_auto.rs::disable_only_before_ready` | 시험 |
| SDN을 켠 새 클러스터는 첫 노드에 세울 SDN을 함께 만든다 | `crates/orbivisord/src/bootstrap.rs::write_new_cluster` `crates/orbivisor-api/src/sdn_ops.rs::install_new_cluster_sdn` | `crates/orbivisord/src/bootstrap.rs::new_cluster_with_and_without_sdn` `crates/orbivisor-api/tests/sdn_auto.rs::new_cluster_sdn_is_set_up_by_the_keeper` `crates/orbivisord/tests/sdn.rs::cluster_init_sets_up_sdn_automatically` | 시험 (실기 미확인) |
| 첫 중앙은 정해진 노드에 세우고 그 노드를 오래 잃었을 때만 옮긴다 | `crates/orbivisor-types/src/sdn/auto.rs::init_node` `crates/orbivisor-types/src/sdn/auto.rs::plan` | `crates/orbivisor-types/src/sdn/auto/tests.rs::first_central` | 시험 |
| 준비된 SDN에서는 chassis가 아닌 노드마다 한 번에 넷까지 깐다 | `crates/orbivisor-types/src/sdn/auto.rs::plan` `crates/orbivisor-types/src/sdn/auto.rs::chassis_skip` `crates/orbivisor-types/src/sdn/auto.rs::record_outcome` `crates/orbivisor-api/src/sdn_ops.rs::install_chassis` | `crates/orbivisor-types/src/sdn/auto/tests.rs::chassis_targets` `crates/orbivisor-types/src/sdn/auto/tests.rs::chassis_installs_at_most_four_at_once` `crates/orbivisor-types/src/sdn/auto/tests.rs::a_succeeded_chassis_waits_for_the_node_to_report` `crates/orbivisor-api/tests/sdn_auto.rs::bootstrap_chassis_and_centrals_without_commands` `crates/orbivisord/tests/sdn_multinode.rs::joining_nodes_get_sdn_automatically` | 시험 |
| 중앙은 목표를 넘지 않는 가장 큰 홀수까지만 늘리고 줄이지 않는다 | `crates/orbivisor-types/src/sdn/auto.rs::target_centrals` `crates/orbivisor-types/src/sdn/auto.rs::central_action` | `crates/orbivisor-types/src/sdn/auto/tests.rs::target_centrals_is_the_largest_odd_count` `crates/orbivisor-types/src/sdn/auto/tests.rs::centrals_grow_by_odd_counts` `crates/orbivisor-api/tests/sdn_auto.rs::two_nodes_keep_one_central` `crates/orbivisord/tests/sdn_multinode.rs::joining_nodes_get_sdn_automatically` | 시험 (실기 미확인) |
| 중앙을 더할 때는 준비된 같은 판의 chassis 중 투표 멤버가 먼저다 | `crates/orbivisor-types/src/sdn/auto.rs::central_candidates` `crates/orbivisor-types/src/sdn/auto.rs::candidates` | `crates/orbivisor-types/src/sdn/auto/tests.rs::central_candidates_order_and_filters` | 시험 |
| 중앙 더하기와 빼기는 정족수가 있고 다른 중앙 일이 없을 때 하나만 한다 | `crates/orbivisor-types/src/sdn/auto.rs::quorum` `crates/orbivisor-types/src/sdn/auto.rs::central_busy` `crates/orbivisor-types/src/sdn/auto.rs::plan` `crates/orbivisor-types/src/sdn/auto.rs::rebuild` `crates/orbivisor-api/src/sdn_auto.rs::tick_once` | `crates/orbivisor-types/src/sdn/auto/tests.rs::central_work_waits_for_the_running_central_task` `crates/orbivisor-api/tests/sdn_auto.rs::offline_central_is_replaced` `crates/orbivisor-types/src/sdn/auto/tests.rs::a_dead_sole_central_is_rebuilt` | 시험 |
| 오래 꺼진 중앙은 새 중앙을 더한 뒤 내쫓는다 | `crates/orbivisor-types/src/sdn/auto.rs::central_action` `crates/orbivisor-api/src/sdn_auto.rs::tick_once` | `crates/orbivisor-types/src/sdn/auto/tests.rs::offline_centrals_are_replaced_after_a_new_one_is_added` `crates/orbivisor-types/src/sdn/auto/tests.rs::a_full_set_removes_before_adding` `crates/orbivisor-api/tests/sdn_auto.rs::offline_central_is_replaced` `crates/orbivisord/tests/sdn_multinode.rs::joining_nodes_get_sdn_automatically` | 시험 (실기 미확인) |
| 목록 밖에서 중앙 DB를 가진 온라인 노드는 치운다 | `crates/orbivisor-types/src/sdn/auto.rs::central_action` | `crates/orbivisor-types/src/sdn/auto/tests.rs::online_strays_are_removed` `crates/orbivisor-api/tests/sdn_auto.rs::online_strays_are_removed` | 시험 |
| 실패한 노드 일은 점점 길게 물러서며 다시 한다 | `crates/orbivisor-types/src/sdn/auto.rs::backoff` `crates/orbivisor-types/src/sdn/auto.rs::record_outcome` `crates/orbivisor-api/src/tasks/sdn.rs::finished` `crates/orbivisor-api/src/sdn_auto.rs::record_finished` `crates/orbivisor-api/src/sdn_auto.rs::started` | `crates/orbivisor-types/src/sdn/auto/tests.rs::backoff_table` `crates/orbivisor-types/src/sdn/auto/tests.rs::outcomes_back_off_or_block` `crates/orbivisor-api/tests/sdn_auto.rs::failures_back_off_block_and_retry_by_hand` `crates/orbivisord/tests/sdn.rs::cluster_init_sets_up_sdn_automatically` | 시험 (실기 미확인) |
| 다시 해도 같은 실패는 노드가 바뀔 때까지 멈춘다 | `crates/orbivisor-types/src/sdn/auto.rs::is_permanent` `crates/orbivisor-types/src/sdn/auto.rs::node_shape` `crates/orbivisor-types/src/sdn/auto.rs::plan` | `crates/orbivisor-types/src/sdn/auto/tests.rs::outcomes_back_off_or_block` `crates/orbivisor-types/src/sdn/auto/tests.rs::records_of_gone_or_changed_nodes_are_cleared` `crates/orbivisor-api/tests/sdn_auto.rs::failures_back_off_block_and_retry_by_hand` `crates/orbivisor-api/tests/sdn_tasks.rs::auto_records_get_the_failure_codes` | 시험 |
| 손으로 다시 하면 그 노드의 자동 기록을 지운다 | `crates/orbivisor-api/src/sdn.rs::forget_auto_records` `crates/orbivisor-api/src/sdn.rs::install_chassis` `crates/orbivisor-api/src/sdn.rs::init_sdn` `crates/orbivisor-api/src/sdn.rs::add_central` | `crates/orbivisor-api/tests/sdn_auto.rs::failures_back_off_block_and_retry_by_hand` | 시험 |
| 손으로 뺀 중앙은 자동으로 다시 넣지 않는다 | `crates/orbivisor-api/src/sdn.rs::exclude_central` `crates/orbivisor-api/src/sdn.rs::remove_central` `crates/orbivisor-api/src/sdn_ops.rs::add_central` | `crates/orbivisor-api/tests/sdn_auto.rs::manual_central_removal_is_respected` | 시험 |
| 자동 관리 중인 SDN이 준비되면 SDN 경보 규칙을 한 번 깐다 | `crates/orbivisor-api/src/sdn_auto.rs::install_sdn_rules` `crates/orbivisor-types/src/alert/sdn.rs::COVERED_BY_DEFAULT` `crates/orbivisor-types/src/alert/sdn.rs::default_rules` `crates/orbivisor-types/src/alert.rs::is_lb_metrics` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/alert.rs::is_lb_tls` `crates/orbivisor-types/src/alert.rs::is_lb_proxy` | `crates/orbivisor-api/tests/sdn_auto.rs::bootstrap_chassis_and_centrals_without_commands` | 시험 |
| 자동 관리가 한 일은 시스템의 일로 남는다 | `crates/orbivisor-api/src/sdn_auto.rs::audit` `crates/orbivisor-api/src/sdn_auto.rs::started` | `crates/orbivisor-api/tests/sdn_auto.rs::bootstrap_chassis_and_centrals_without_commands` | 시험 |
| 자동 일이 두 번 이어 실패하거나 멈추면 `sdn_auto_failed`가 참이다 | `crates/orbivisor-types/src/alert/sdn.rs::auto_failed` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` `crates/orbivisor-types/src/sdn/auto.rs::AutoNodeState` `crates/orbivisor-api/src/alerts/mod.rs` | `crates/orbivisor-types/src/alert/sdn/tests.rs::auto_failed_per_node` `crates/orbivisord/tests/sdn.rs::cluster_init_sets_up_sdn_automatically` | 시험 |
| 상태는 자동 관리의 값과 기다리는 까닭, 노드마다의 기록을 보인다 | `crates/orbivisor-types/src/sdn/auto.rs::SdnAutoView` `crates/orbivisor-types/src/sdn/auto.rs::plan` `crates/orbivisorctl/src/sdn.rs::print_auto` `crates/orbivisorctl/src/sdn.rs::auto_rows` | `crates/orbivisor-types/src/sdn/auto/tests.rs::view_names_the_nodes` `crates/orbivisor-types/src/sdn/auto/tests.rs::first_central` `crates/orbivisor-types/src/sdn/auto/tests.rs::records_of_gone_or_changed_nodes_are_cleared` `crates/orbivisorctl/src/sdn.rs::status_auto_section` `crates/orbivisor-api/tests/sdn_auto.rs::failures_back_off_block_and_retry_by_hand` | 시험 |
| CLI는 자동 관리를 켜고 끄고 바꾸는 명령을 나눠 준다 | `crates/orbivisorctl/src/sdn.rs::sdn` `crates/orbivisorctl/src/sdn.rs::print_preview` | `crates/orbivisorctl/src/sdn.rs::enable_disable_and_auto_requests` | 시험 |
| `sdn auto set`은 준 값만 고친다 | `crates/orbivisorctl/src/sdn.rs::auto_set_body` | `crates/orbivisorctl/src/sdn.rs::enable_disable_and_auto_requests` | 시험 |
| 웹은 SDN 켜기에서 자동 관리를 기본으로 내놓는다 | `web/src/sdn/create/SdnSetup.tsx::SdnCompose` `web/src/sdn/create/SdnSetup.tsx::autoRequest` `web/src/sdn/create/SdnSetup.tsx::sdnProblems` `web/src/sdn/sdn.ts::sdnBuiltin` | `web/src/sdn/SdnAuto.test.tsx` | 시험 (실기 미확인) |
| 웹은 자동으로 세우는 동안 진행과 SDN 끄기를 보인다 | `web/src/sdn/AutoCard.tsx::AutoBand` | `web/src/sdn/SdnAuto.test.tsx` | 시험 |
| 웹의 자동 관리 구획에서 바꾸고 끄고 지금 다시 한다 | `web/src/sdn/AutoCard.tsx::AutoSection` `web/src/sdn/AutoCard.tsx::useRetry` `web/src/sdn/AutoCard.tsx::EnableAutoDialog` `web/src/sdn/SdnStatusView.tsx::ChassisTable` | `web/src/sdn/SdnAuto.test.tsx` | 시험 (실기 미확인) |
| 웹의 노드 목록은 자동 설치의 상태를 보인다 | `web/src/sdn/chips.tsx::AutoChip` | `web/src/sdn/SdnAuto.test.tsx` | 시험 |
| 웹은 중앙인 노드의 역할을 넘기고 이어서 지운다 | `web/src/nodes/NodeActions.tsx` | `web/src/sdn/SdnAuto.test.tsx` | 시험 |

## 확인 메모

- **이번 반영**: 계획 178의 인증서·프록시 경보와 계획 186의 단일 중앙 재구성을 반영했다.
- **계보**: 설계 `docs/superpowers/specs/2026-12-07-sdn-builtin-design.md`와 계획 92(`docs/superpowers/plans/2026-12-07-plan92-sdn-builtin.md`)가 자동 관리를 정했고 계획 178-1이 경보 두 개를 더했다. 실험실에서
  설치가 끝난 chassis를 2초마다 다시 깔던 것을 고쳐, 노드가 알릴 때까지 120초를 기다리는 기록이 생겼다(계획 92-6 실행 기록).
- **실기 확인**: 노드 둘인 실험실에서 손으로 세운 SDN에 자동 관리를 켜기, 다시 합류한 노드의 자동 설치, `sdn_no_ovn_packages`로 멈춤과 경보, 손으로 다시 하기, 끄기를
  CLI로 보았다(계획 92 "92-6 실험실"). "(실기 미확인)"을 붙인 까닭은 다음 다섯 기록이다.
  - 계획 92 "알고 받아들인 제한" — 노드가 둘이라 중앙 셋과 중앙 바꾸기는 CI의 컨테이너 시험으로만 본다. 중앙 늘리기와 꺼진 중앙 바꾸기에 붙였다.
  - 설계 §14.1 — 새 클러스터를 켠 채 만드는 것은 CI가 본다. 새 클러스터의 SDN에 붙였다.
  - 계획 92 "92-6 실험실" 4번 — `package_install_failed`의 물러서기는 실험실에서 나오지 않아 시험이 맡는다. 물러서기에 붙였다.
  - 계획 92 "92-4"의 "확인하지 못한 것" — 실제 서버가 준 미리 보기와 자동 기록의 문장을 웹에서 보지 못했고 실험실로 미뤘다. 웹의 SDN 켜기와 자동 관리 구획에 붙였다.
  - 계획 92 "92-6 실험실" 6번 — 실험실에 브라우저가 없어 웹 카드를 보지 않았다. 자동 관리 구획에 붙였다.
- **문서와 코드의 차이**(모두 코드로만 확인):
  - `docs/guide/network.md#자동-관리-계획-92` — `sdn status`의 `--json`은 `GET /sdn` 그대로다 — CLI에는 `--json`이 없고 `--output json`(`-o json`)이다
    (`crates/orbivisorctl/src/cli.rs`). 계획 92의 실험실 기록도 `--json`이 없다고 적었다.
  - 같은 절의 표에는 SDN 경보가 여덟 개로 남아 있다(`D-1006`). 세 기능을 모두 지원하면 최대 열두 개, 모두 지원하지 않으면 최대 여덟 개이고, `default-sdn-quorum-lost`가 있으면 각각 열한 개와 일곱 개가 된다(`crates/orbivisor-api/src/sdn_auto.rs::install_sdn_rules`).
  - `install_sdn_rules`의 주석과 설계 §6.4 — 손으로 세운 SDN에 자동 관리를 켜면 경보 규칙을 깔지 않는다(켜는 쪽이 표지를 미리 세운다) — 켜는 요청은 표지를 세우지 않아 규칙을
    깐다. 안내서와 실험실 기록은 코드와 같다(`crates/orbivisor-api/src/sdn.rs::set_auto`).
  - 같은 절의 "꺼진 중앙 바꾸기"와 설계 §7.2 — 후보가 있으면 더하고 다음 차례에 내쫓으며, 후보가 없으면 바꾸지 않는다 — 온라인 중앙이 이미 목표 이상이면 후보와 상관없이
    더하지 않고 빼고, 더한 뒤에도 온라인 중앙이 목표보다 적으면 빼지 않는다(`crates/orbivisor-types/src/sdn/auto.rs::central_action`).
  - 같은 절의 "실패와 다시 하기" — 자동 관리자가 만든 Task가 실패하면 노드마다 시도 수와 다음 시각을 적는다 — 중앙 빼기와 내쫓기의 실패는 적지 않는다
    (`crates/orbivisor-api/src/sdn_auto.rs::tick_once`).
  - 같은 절의 `sdn disable`과 권한 줄 — 거절은 `sdn_exists`와 `sdn_busy`이고, 모든 노드의 기능이 필요한 것은 켜기와 바꾸기다 — `DELETE /sdn`도 옛 노드가 있으면 409
    `cluster_upgrading`이다(`crates/orbivisor-api/src/sdn.rs::delete_sdn`).
  - 설계 §9 — 중앙 더하기는 세 번 실패한 뒤 경보가 난다 — 다른 일과 같이 두 번째 실패부터 난다(`crates/orbivisor-types/src/alert/sdn.rs::auto_failed`). 설계 §6.4와 안내서는
    코드와 같다.
  - 미리 보기를 감사에 표시하는 요청의 목록이 안내서에서 빠진 것은 차이 대장 `D-703`이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 자동 관리 중인 SDN이 준비되면… — 앞 판 노드가 있을 때의 두 규칙 제외와 업그레이드 뒤의 표지 유지.
  - 자동 관리는 켜져 있고…: "보는 때"의 2초·30초와 새 리더의 차례, 리더가 아닌 노드가 쉬는 것.
  - 켜기는 SDN이 없으면…: "첫 노드가 될 수 없는 노드".
  - 켜기와 SDN 끄기는…: `DELETE /sdn`의 403과 409 `cluster_upgrading`, "감사에 남는 글".
  - 미리 보기는…: "중앙을 바꾸거나 치우는 일", "물러서거나 설치 중인 노드".
  - 자동 관리를 꺼도…: "SDN이 없다"의 404, "껐다 다시 켠다".
  - SDN을 켠 새 클러스터는…: 꾸러미 설치를 기다리지 않는 것.
  - 첫 중앙은…: `no_central`의 노드를 고르지 않는 것, 지워진 첫 노드에서 옮기는 것, "첫 노드가 OVN을 돌릴 수 없다".
  - 준비된 SDN에서는…: "`no_chassis`의 노드에 손으로 깐다".
  - 오래 꺼진 중앙은…: "리더가 바뀌었다".
  - 실패한 노드 일은…: "끝이 적히지 않은 Task", "작업을 만들지 못했다".
  - 다시 해도 같은 실패는…: 판 말고 다른 값(기능, underlay, 하이퍼바이저, chassis 상태, OVN 판)이 바뀐 때.
  - 손으로 다시 하면…: `POST /sdn`과 `POST /sdn/centrals`(시험은 `POST /sdn/chassis`만 본다).
  - 손으로 뺀 중앙은…: "제외한 노드를 손으로 다시 더한다", "리더가 뺀 중앙", 경고의 `--allow-central n3` 글.
  - 자동 일이 두 번…: "다시 하는 동안과 풀리는 때", "섞인 판에서 규칙을 만든다".
  - 상태는…: chassis 설치와 중앙 더하기의 실패가 `waiting`에 없는 것.
  - CLI는 자동 관리를…: "이미 있는 SDN에 `sdn enable`을 부른다", "자동 관리 켜기를 미리 본다", "SDN이 없는데 자동 관리를 켠다". `sdn auto set`은…: "자동 관리가 꺼져 있다".
  - 웹은 SDN 켜기에서…: "미리 보기가 오지 않았다". 웹은 자동으로 세우는 동안…: "세우기가 돈다".
  - 웹의 자동 관리 구획에서…: "첫 세우기와 중앙 더하기를 지금 다시 한다"의 요청(시험은 단추만 본다), 미리 보기에 실패하면 "켜기"가 눌리지 않는 것.
  - 웹의 노드 목록은…: 멈춘 노드의 칩. 웹은 중앙인 노드의…: "옛 노드가 남았다".
- **다루지 않는 것**:
  - 게이트웨이 끊김 판정과 유일한 중앙을 다시 세우는 절차 — `sdn-two-node`.
  - SDN의 상태 보기(`GET /sdn`의 나머지 칸)와 `/sdn` 화면의 나머지, 첫 세우기·중앙 더하기·빼기·내쫓기 Task가 하는 일과 그 검사, 중앙 상태의 표, 웹의 직접 고르기와 남은 중앙
    DB, 경보 `sdn_quorum_lost`·`sdn_central_down` — `sdn-setup`
  - 설치 Task가 하는 일과 원인 코드를 정하는 검사, chassis의 상태, `sdn_chassis_down` — `sdn-chassis`
  - 새 SDN의 잠금 처음 값, OVN 전용 CA와 TLS, 잠금 — `sdn-lockdown`
  - `cluster init`이 SDN을 켤지 정하는 검사와 `--no-sdn`, 그 끝 줄과 `cluster status`의 제안 줄, 합류한 노드에 자동 설치를 알리는 CLI와 웹의 줄, 중앙인 노드의 탈퇴와 제거를
    막는 409와 그 글, 노드를 지울 때 자동 관리의 목록과 기록에서 빼는 것 — `cluster-membership`
  - 처음 설정 도우미의 SDN 줄 자체 — `settings-ui`. 노드 목록의 나머지 칸 — `nodes`. 유지보수의 뜻 — `node-maintenance`
  - 기본 안전 규칙 `default-sdn-auto-failed`를 까는 것과 권하는 묶음을 손으로 부르는 것 — `alert-defaults`. 새 두 경보의 판정은 `load-balancers`·`lb-autoscale`, 경보 규칙의 공통 동작은 `alert-rules`·`alerts`가 다룬다.
  - Task의 공통 규칙 — `tasks`. 감사 항목의 꼴 — `audit-recording`. 기능 표시의 틀 — `version-compat`
- **이미 대장에 있어 번호로만 가리키는 것**: 첫 세우기를 옮긴 뒤 옛 DB의 id가 달라졌으면 에이전트가 치울 수 있다(`Q-1311` 일부 변경). 옛 판에 묶이는 `Q-1312`는 남는다. 내쫓긴 뒤 돌아온 노드를
  `sdn-central-remove`가 실제로 떠나게 하는지는 `Q-1313`이다. 로컬 OVS를 읽지 못해 `missing`으로 보이는 chassis에 설치를 되풀이하는 것은 `Q-1299`다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 자동으로 만든 중앙 빼기·내쫓기가 실패하면 물러서지 않는다. 지금 동작 — 이 두 일은 노드 기록을 남기지 않아 시도 수도 다음 시각도 없고, 앞 Task가 실패로
    끝나면 다음 차례에 같은 Task와 감사 항목을 다시 만든다. 까닭은 `waiting`에 없고 `sdn_auto_failed`도 참이 되지 않으며, 작업을 만들지 못한 때는 로그만 남는다. 의심하는 까닭 —
    나머지 세 일은 물러서고, 같은 꼴의 되풀이(chassis를 2초마다 다시 깔기)를 실험실에서 결함으로 고쳤다. 앵커 — `crates/orbivisor-api/src/sdn_auto.rs::tick_once`,
    `crates/orbivisor-types/src/sdn/auto.rs::central_action`.
  - 결함 의심: 없는 노드의 id가 `no_central`에 남으면 자동 관리의 값을 바꿀 수 없다. 지금 동작 — `PUT /sdn/auto`는 목록의 노드를 모두 찾으므로, 없는 노드의 id가 든 지금 값을
    되돌려 보내는 웹의 바꾸기와 `sdn auto set`이 400으로 실패한다. id가 남는 길은 둘이다: 중앙에서 손으로 뺀 노드가 `cluster leave`로 떠난다(떠나기의 409 글이 시키는 차례이고,
    목록이 남는 것 자체는 `Q-188`이다), 이미 지운 노드의 중앙 DB를 손으로 뺀다. 웹의 바꾸기 창에는 없는 노드가 나오지 않아 풀 수 없고, 자동 관리를 껐다 켜면 풀리지만
    목표·바꾸기 시간과 두 목록이 모두 처음 값이 된다. CLI는 `--allow-central <id>`나 `sdn enable`로 푼다. 의심하는 까닭 — 노드 제거는 두 목록에서 그 노드를 뺀다. 앵커 —
    `crates/orbivisor-api/src/sdn.rs::exclude_central`, `crates/orbivisor-api/src/sdn.rs::set_auto`, `web/src/sdn/AutoCard.tsx::AutoSettingsDialog`.
  - 결함 의심: 작업을 만들지 못한 까닭이 웹과 경보에 보이지 않는다. 지금 동작 — 이때 기록은 `attempts`가 0이고 `last_error`만 있는데, 웹은 시도 수가 0이면 아무것도 그리지 않고
    `sdn_auto_failed`는 2 이상만 본다. 거절이 계속되면 120초마다 되풀이하면서 `waiting`은 준비된 chassis가 모자란다고만 한다. 첫 세우기는 `waiting`에 까닭이 든다. 의심하는
    까닭 — 순수 시험의 주석은 이 기록을 까닭을 보이려고 남긴다고 하고, CLI의 표는 보인다. 앵커 — `web/src/sdn/AutoCard.tsx::recordText`,
    `crates/orbivisor-api/src/sdn_auto.rs::started`.
  - 결함 의심: 노드 수로 목표를 채울 수 없으면 꺼진 중앙을 끝내 빼지 않는다. 지금 동작 — 내쫓기는 온라인 중앙이 `centrals` 이상일 때만 한다. 목표 5에 노드가 넷이면 중앙은 셋이고,
    하나가 오래 꺼지면 넷째를 더해 온라인 셋이 되지만 5보다 적고 후보도 없어 `no node can replace it`만 적는다. 의심하는 까닭 — 넷 가운데 셋만 산 채라 하나를 더 잃으면 정족수가
    깨져 바꾼 보람이 없고, 설계 §7.2는 더한 다음 차례에 뺀다고 한다. 늘릴 때는 이룰 수 있는 수(`target_centrals`)와 견준다. 기본 목표 3에서는 생기지 않는다. 앵커 —
    `crates/orbivisor-types/src/sdn/auto.rs::central_action`.
  - 결함 의심(대장 `Q-1394`): 돌아온 옛 중앙이 유일한 후보면 치우기와 바꾸기가 서로 막는다. 지금 동작 — 오래 꺼진 중앙이 있고 후보가 없으면 까닭만 적고 끝나 남은 중앙 DB를 치우지 않는데, 중앙
    DB를 가진 노드는 후보가 아니다. 다른 후보가 생기거나 꺼진 중앙이 돌아오거나 손으로 뺄 때까지 그대로다. 의심하는 까닭 — 설계 §7.2와 안내서는 돌아온 중앙의 남은 DB를 저절로
    치운다고 하고, 치우면 그 노드가 후보가 될 수 있다. 앵커 — `crates/orbivisor-types/src/sdn/auto.rs::central_action`,
    `crates/orbivisor-types/src/sdn/auto.rs::central_candidates`.
  - 결함 의심: SDN을 껐다 다시 켜면 앞 세우기가 남긴 DB에 막힌다. 지금 동작 — 준비 전의 첫 세우기가 한 번이라도 NB나 SB DB 파일을 제자리에 두었으면(`creating-cluster` 단계의
    중간부터) `DELETE /sdn` 뒤에도 파일이 남고, 클러스터 id는 SDN 기록과 함께 사라진다. 같은 노드에서 다시 켜면 `sdn_foreign_ovn`으로 실패해 곧바로 멈추고, 다른 노드에서 켜면 이
    노드의 chassis 설치가 같은 까닭으로 멈춘다. 꾸러미 설치에서만 실패했으면 DB가 없어 막히지 않는다. 의심하는 까닭 — Orbivisor가 만든 DB이고, 설계 §4.3은 남은 꾸러미를 다음에 이어
    쓴다고만 하고 DB는 말하지 않는다. 옮긴 첫 세우기의 `Q-1311`과 뿌리가 같다. 앵커 — `crates/orbivisor-api/src/sdn.rs::delete_sdn`,
    `crates/orbivisor-driver/src/ovn/host.rs::check_foreign`.
  - 결함 의심: 첫 세우기의 마지막 단계가 실패하면 자동으로 다시 하지 않는다. 지금 동작 — `sdn-init`은 SDN을 `ready`로 바꾼 뒤 그 노드를 chassis로 구성한다. 이 구성이 실패하면
    기록에 시도 1과 다음 시각이 남지만, 준비된 SDN에서는 첫 세우기를 다시 고르지 않고 중앙 목록의 노드에는 chassis도 깔지 않는다. 노드의 에이전트도 이미 구성된 chassis만
    맞춘다. 손으로 다시 해야 풀린다. 의심하는 까닭 — `sdn status`의 `NEXT`는 다시 할 시각을 보이고, 설계 §6.1은 첫 세우기가 chassis까지 한다고 본다. 앵커 —
    `crates/orbivisor-api/src/tasks/sdn.rs::init`, `crates/orbivisor-types/src/sdn/auto.rs::plan`.
  - 결함 의심: 일이 끝난 노드에 실패 기록이 남아 경보가 풀리지 않을 수 있다. 지금 동작 — 멈추지 않은 실패 기록은 노드가 chassis를 알리거나 중앙이 된 뒤에도 지우지 않고, 그 일을
    다시 만들지도 않는다. 두 번 실패한 뒤 이렇게 되면 `sdn_auto_failed`가 계속 참이고, 웹은 준비된 chassis의 기록을 감춘다. 의심하는 까닭 — 성공한 설치의 기록은 노드가 chassis를
    알리면 지운다. 실패로 끝난 Task 뒤에 chassis가 붙는 일이 얼마나 잦은지는 모른다. 앵커 — `crates/orbivisor-types/src/sdn/auto.rs::plan`,
    `crates/orbivisor-types/src/alert/sdn.rs::auto_failed`.
  - 의문: 중앙이 짝수로 남을 수 있다. 목표보다 많은 중앙 가운데 하나가 오래 꺼지면 대신할 중앙 없이 빼고(목표 3, 중앙 다섯이면 넷), 새 중앙을 더한 뒤 내쫓기 전에 꺼졌던 중앙이
    돌아오면 넷인 채 더하지도 빼지도 않는다. 문서에 적힌 것은 찾지 못했다. 앵커 — `crates/orbivisor-types/src/sdn/auto.rs::central_action`.
