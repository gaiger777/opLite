# sdn-lockdown

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 67, 79, 92, 171, 173, 186, 199 · 안내서 `docs/guide/network.md#ovn-접근-잠금`

## Purpose

OVN 접근 잠금은 SDN의 중앙 데이터베이스(NB·SB)와 Geneve 포트에 붙을 수 있는 쪽을 이 클러스터의 노드로 좁히고, chassis가 SB에서 쓸 수 있는
범위를 역할로 제한한다. 관리자가 API·CLI·웹으로 켜고 끄며, 새 SDN은 처음부터 켜진 채 선다. 이 capability는 OVN이 노드 신원과 따로 쓰는
전용 CA에서 노드마다 보증한 자체 서명 인증서로 옮기는 과정도 다룬다.

## Requirements

### Requirement: 새 SDN은 모든 노드가 `sdn-services`를 알면 잠근 채 세운다

API는 `POST /sdn`이나 `PUT /sdn/auto`로 SDN을 처음 만들 때 모든 노드가 기능 `sdn-services`를 알리면 `spec.lockdown`을 참으로, 알리지 않은 노드가
하나라도 있으면 거짓으로 적고, 노드가 하나뿐인 `cluster init`은 늘 참으로 적어야 한다(SHALL).

#### Scenario: 새 클러스터에 SDN을 세운다

- **GIVEN** 모든 노드가 `sdn-services`를 알리고 SDN이 없다
- **WHEN** 관리자가 `{"node": "node1"}`로 `POST /sdn`을 부른다
- **THEN** 202이고 만들어진 `Sdn`의 `spec.lockdown`이 참이다

#### Scenario: SDN을 켠 채 클러스터를 만든다

- **WHEN** SDN을 켠 `cluster init`이 첫 기록을 쓴다
- **THEN** `Sdn`의 `spec.lockdown`이 참이고 전용 CA는 노드의 인증서 고정 지원 여부에 따라 관리한다

#### Scenario: 옛 노드가 있다

- **GIVEN** `sdn-services`를 알리지 않은 노드 `old`가 있다
- **WHEN** `POST /sdn`을 부른다
- **THEN** 202이고 `spec.lockdown`은 거짓이다. 업그레이드가 끝나도 저절로 켜지지 않는다

### Requirement: 중앙은 잠금 설정을 따라 서고 빠진다

노드는 `spec.lockdown`이 참인 SDN의 중앙으로 서거나 더해질 때 SB를 처음부터 잠근 모양으로 띄우고 자기 id를 `status.lockdown.applied`에
더하며, 중앙에서 빠지면 거기서 빼야 한다(SHALL).

#### Scenario: 첫 중앙

- **GIVEN** `spec.lockdown`이 참이다
- **WHEN** `sdn-init`이 끝난다
- **THEN** SB 단위가 설정 파일 `sb.json`으로 뜨고 `applied`에 그 노드가 있다

#### Scenario: 중앙을 더한다

- **GIVEN** 중앙 `10.0.0.9`가 잠겨 있다
- **WHEN** 주소가 `127.0.0.1`인 노드의 `sdn-central-add`가 끝난다
- **THEN** 그 노드의 northd는 `ssl:10.0.0.9:6645,ssl:127.0.0.1:6645`로 SB에 붙는다
- **AND** `applied`에 두 노드가 모두 있다

#### Scenario: 중앙을 뺀다

- **WHEN** 잠긴 중앙의 `sdn-central-remove`가 끝난다
- **THEN** `applied`에 그 노드가 없다

#### Scenario: 잠긴 중앙 하나를 다시 세운다

- **WHEN** 잠긴 SDN에서 `sdn-central-rebuild`가 옛 중앙 `n1`을 `n2`로 교체한다
- **THEN** 중앙을 기록하면서 `status.lockdown.applied`에서 `n1`을 빼고 `n2`를 넣는다

### Requirement: 잠금은 `cluster.admin`이 준비된 SDN에서만 바꾼다

API는 `POST /sdn/lockdown`에 루트의 `cluster.admin`을 요구하고, 기능 `sdn-services`를 모르는 노드가 있으면 409 `cluster_upgrading`, SDN이
준비되지 않았으면 409 `sdn_not_ready`로 거절해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** `viewer` 역할의 사용자가 `{"enabled": false}`로 부른다
- **THEN** 403이다

#### Scenario: SDN이 없다

- **WHEN** SDN을 세우지 않은 클러스터에서 `{"enabled": true}`로 부른다
- **THEN** 409 `sdn_not_ready`다

#### Scenario: 섞인 판

- **GIVEN** `sdn-services`를 알리지 않은 `node2`가 있다
- **WHEN** `{"enabled": true}`로 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 모르는 칸

- **WHEN** `{"on": true}`로 부른다
- **THEN** 400이다

### Requirement: 잠금 바꾸기는 중앙 작업과 같은 자리를 잡는 Task다

API는 받은 잠금 요청마다 요청을 받은 노드에서 돌 Task `sdn-lockdown` 하나를 만들어 202로 답하고, 중앙을 바꾸는 작업이나 다른 잠금 Task가
끝나지 않았으면 409 `sdn_busy`로 거절해야 한다(SHALL).

#### Scenario: 끄기 요청

- **WHEN** 관리자가 `{"enabled": false}`로 `POST /sdn/lockdown`을 부른다
- **THEN** 202이고 Task의 `spec.op`는 `{"kind": "sdn-lockdown", "enabled": false}`, `spec.node`는 요청을 받은 노드다
- **AND** `Sdn`의 `status.pending.task`가 그 Task다

#### Scenario: 잠금 Task가 도는 동안

- **GIVEN** `sdn-lockdown` Task가 끝나지 않았다
- **WHEN** `{"enabled": true}`로 다시 부르거나 `POST /sdn/centrals`를 부른다
- **THEN** 409다(잠금 요청의 코드는 `sdn_busy`다)

#### Scenario: 감사 기록

- **WHEN** 집합 밖 상대가 있는데 `{"enabled": true, "force": true}`로 켠다
- **THEN** 감사 설명은 `sdn lockdown on --force`다. 밖 상대가 없으면 `force`를 주어도 `sdn lockdown on`이다

### Requirement: 미리 보기는 바꾸지 않고 허용 집합과 밖 상대를 보인다

API는 `POST /sdn/lockdown?dry_run=true`에 Task를 만들지 않고 멤버 집합(`members`), 중앙 집합(`centrals`), 집합 밖에서 붙어 있는
상대(`outside`), 켜기가 막히는지(`blocked`), 막지 않는 경고(`warnings`)를 200으로 답해야 한다(SHALL).

#### Scenario: 밖 상대가 있다

- **GIVEN** 중앙 `node1`이 상대 `127.0.0.1`과 `10.9.9.9`를 알렸고 `10.9.9.9`는 어느 노드의 주소도 아니다
- **WHEN** `{"enabled": true}`로 미리 본다
- **THEN** 200이고 `outside`는 `[{"central": "node1", "peer": "10.9.9.9"}]`, `blocked`는 참이다

#### Scenario: `force`를 함께 준다

- **WHEN** 같은 상태에서 `{"enabled": true, "force": true}`로 미리 본다
- **THEN** `outside`는 그대로이고 `blocked`는 거짓이다

#### Scenario: 중앙이 둘이다

- **GIVEN** 중앙이 정확히 둘이다
- **WHEN** 켜기를 미리 본다
- **THEN** `warnings`에 SB가 중앙마다 몇 초씩 멈춘다는 문장(`the cluster has two OVN centrals`로 시작) 하나가 있다. 중앙이 셋이면 없다

#### Scenario: 끄기를 미리 본다

- **WHEN** `{"enabled": false}`로 미리 본다
- **THEN** `outside`는 비고 `blocked`는 거짓이며 `warnings`가 없다

### Requirement: 밖 상대는 허용 목록이 거를 기준대로 가린다

API는 중앙이 알린 6641·6642의 상대를 멤버 집합과, 6643·6644의 상대를 중앙 집합과 견주고, 루프백은 `127.0.0.1`과 `::1`만 받는 것으로 보아야
한다(SHALL).

#### Scenario: 중앙이 아닌 멤버가 Raft 포트에 붙어 있다

- **GIVEN** 중앙은 `n1`·`n2`이고, `n1`의 6641·6642 상대에 멤버 `10.0.0.3`이, 6643·6644 상대에도 `10.0.0.3`이 있다
- **WHEN** 밖 상대를 가린다
- **THEN** Raft 상대로서의 `10.0.0.3`만 `raft: true`로 밖에 든다

#### Scenario: 다른 루프백 주소

- **GIVEN** 상대에 `127.0.0.1`, `127.0.0.2`, `::1`이 있다
- **WHEN** 밖 상대를 가린다
- **THEN** `127.0.0.2`만 밖에 든다

### Requirement: 밖 상대가 있으면 `force` 없이 켜지 않는다

API는 켜기 요청에서 집합 밖 상대가 하나라도 있고 `force`가 참이 아니면 409 `lockdown_peers_outside`로 거절하고 그 상대와 중앙을 메시지에
적어야 한다(SHALL).

#### Scenario: `force` 없이 켠다

- **GIVEN** `node1`의 Raft 포트에 `172.16.0.9`가 붙어 있고 중앙 집합 밖이다
- **WHEN** `{"enabled": true}`로 켠다
- **THEN** 409 `lockdown_peers_outside`이고 메시지에 `172.16.0.9 on node1 (Raft)`가 있다

#### Scenario: `force`로 켠다

- **WHEN** 밖 상대가 있는데 `{"enabled": true, "force": true}`로 켠다
- **THEN** 202다

#### Scenario: 끄기

- **WHEN** 밖 상대가 있는데 `{"enabled": false}`로 부른다
- **THEN** 밖 상대를 보지 않고 받는다

### Requirement: 잠긴 중앙의 SB는 역할 포트와 northd 포트를 나눈다

잠긴 중앙은 SB를 노드 주소의 6642에서는 `ovn-controller` 역할로, 6645에서는 역할 없이 열고, 모든 중앙의 northd가 잠긴 중앙에는 6645로,
아직 잠기지 않은 중앙에는 6642로 붙게 해야 한다(SHALL).

#### Scenario: 잠긴 SB의 설정 파일

- **WHEN** 주소가 `10.0.0.1`인 중앙이 잠긴다
- **THEN** `sb.json`의 `remotes`는 역할이 `ovn-controller`인 `pssl:6642:10.0.0.1`, 역할이 없는 `pssl:6645:10.0.0.1`, 로컬 소켓 셋이다
- **AND** SB 단위의 명령줄에는 `--config-file`이 있고 `--remote`가 없다

#### Scenario: 일부 중앙만 잠겼다

- **GIVEN** 중앙 셋 가운데 `10.0.0.2`만 잠겼다
- **WHEN** northd 단위를 쓴다
- **THEN** SB 주소는 `ssl:10.0.0.1:6642,ssl:10.0.0.2:6645,ssl:10.0.0.3:6642`다

### Requirement: 중앙은 한 번에 하나씩 자기 차례에만 바꾼다

중앙의 에이전트는 SDN이 `ready`이고, 다른 중앙 작업이 없고, 목록에서 원하는 잠금과 다른 첫 중앙이 자기이며, 다른 중앙이 모두 온라인이고 그 NB·SB가 `leader`나
`follower`일 때만 자기 SB를 바꿔야 한다(SHALL).

#### Scenario: 앞선 중앙이 아직 바뀌지 않았다

- **GIVEN** 중앙 목록이 `a`, `me`, `b`이고 아무도 잠기지 않았다
- **WHEN** `me`가 차례를 본다
- **THEN** 기다린다. `a`가 `applied`에 든 뒤에 `me`의 차례가 된다

#### Scenario: 다른 중앙이 Raft 밖이다

- **GIVEN** `b`의 SB가 `candidate`이거나 `b`가 오프라인이다
- **WHEN** `me`가 차례를 본다
- **THEN** 기다린다

#### Scenario: 중앙 더하기가 도는 동안

- **GIVEN** 자리(`pending`)를 `sdn-central-add`가 잡았다
- **WHEN** `me`가 차례를 본다
- **THEN** 기다린다. 자리를 `sdn-lockdown`이 잡았으면 바꾼다

### Requirement: 중앙은 SB가 다시 붙은 것을 확인한 뒤에만 바꿨다고 적는다

중앙의 에이전트는 SB를 다시 띄운 뒤 SB가 클러스터에 다시 붙고 원하는 모양으로 듣는 것을 확인했을 때만 `status.lockdown.applied`를 고쳐야
한다(SHALL).

#### Scenario: 잠금을 켠다

- **GIVEN** 중앙이 하나이고 `spec.lockdown`이 참으로 바뀌었다
- **WHEN** 에이전트가 한 차례 돈다
- **THEN** `orbivisor-ovn-sb.service`를 다시 시작하고 `applied`에 자기를 적는다
- **AND** 다음 차례에는 SB를 다시 시작하지 않는다

#### Scenario: 파일만 쓰고 멈췄다

- **GIVEN** 앞 차례가 잠근 단위 파일을 쓴 뒤 다시 시작하기 전에 멈췄고, SB는 옛 모양으로 돈다
- **WHEN** 에이전트가 다시 돈다
- **THEN** 파일이 같아도 SB를 다시 시작하고 `applied`에 적는다

#### Scenario: SB가 다시 붙지 못한다

- **WHEN** 다시 시작한 SB가 60초 안에 클러스터의 멤버가 되지 못한다
- **THEN** `applied`를 고치지 않고 노드의 SDN 오류에 `did not rejoin its cluster after the lockdown change`를 남긴다

### Requirement: 허용 목록은 모든 중앙이 잠긴 뒤에 건다

노드의 에이전트는 `spec.lockdown`이 참이고 모든 중앙이 `applied`에 들었을 때만 주소 허용 목록을 걸며, 중앙이면 목록에서 앞선 중앙이 모두 걸었다고
알린 뒤에 걸어야 한다(SHALL).

#### Scenario: 중앙 하나가 남았다

- **GIVEN** 중앙 둘 가운데 하나만 `applied`에 있다
- **WHEN** 에이전트가 돈다
- **THEN** 표를 걸지 않고 노드의 `status.sdn.lockdown.firewall`은 거짓이다

#### Scenario: 모든 중앙이 잠겼다

- **GIVEN** 하나뿐인 중앙이 앞 차례에 `applied`에 들었다
- **WHEN** 다음 차례가 돈다
- **THEN** `nft -f -`로 표를 걸고 `firewall`은 참, `allowed`는 멤버 집합의 주소 수다

#### Scenario: 앞선 중앙이 아직 걸지 않았다

- **GIVEN** 모든 중앙이 잠겼지만 목록의 첫 중앙이 표를 걸었다고 알리지 않았다
- **WHEN** 둘째 중앙이 돈다
- **THEN** 오류 없이 `firewall`을 거짓으로 두고 기다린다. 중앙이 아닌 chassis는 이 차례를 기다리지 않는다

#### Scenario: 표를 걸지 못한다

- **GIVEN** 모든 중앙이 잠겼는데 노드의 `nft`가 실패한다
- **WHEN** 에이전트가 표를 건다
- **THEN** `firewall`은 거짓이고 `error`에 그 까닭이 있으며, 다음 차례(기본 60초)마다 다시 건다

### Requirement: 허용 목록은 노드가 맡은 OVN 포트만 거른다

노드는 표 `inet opl_ovn_<클러스터 태그>`에서 중앙이면 TCP 6641·6642를 멤버 집합에, 6643·6644·6645를 중앙 집합에, chassis면 UDP 6081을 멤버 집합과
알려진 Geneve 주소에만 열고, 다른 출발 주소에서 이 포트로 오는 패킷은 버리며 다른 포트는 거르지 않아야 한다(SHALL).

#### Scenario: 중앙이면서 chassis인 노드

- **GIVEN** 멤버는 `10.0.0.1`·`10.0.0.2`, 중앙은 `10.0.0.1`, Geneve 주소는 `192.168.0.2`다
- **WHEN** 표를 만든다
- **THEN** `tcp dport { 6641, 6642 }`는 두 멤버에서, `tcp dport { 6643, 6644, 6645 }`는 `10.0.0.1`에서, `udp dport 6081`은 세 주소에서 받고 나머지는
  `drop`한다
- **AND** 표의 기본 정책은 `accept`이고 `127.0.0.1`과 `::1`에서 오는 것은 늘 받는다

#### Scenario: chassis만인 노드

- **WHEN** 중앙이 아닌 chassis의 표를 만든다
- **THEN** UDP 6081만 거르고 TCP 규칙은 없다

### Requirement: 허용 집합은 클러스터의 노드 목록에서 셈한다

노드와 API는 멤버 집합을 위트니스와 macOS 노드를 뺀 모든 노드의 IP로 적힌 주소와 underlay 주소로, 중앙 집합을 중앙의 주소와 그 노드의
underlay 주소로 셈하고, `sdn-central-add`가 도는 노드는 합류 전에 중앙 집합에 넣어야 한다(SHALL).

#### Scenario: 이름으로 적힌 노드

- **GIVEN** 노드 주소가 `n3.lab:8006`이고 underlay가 `192.168.0.3`이다
- **WHEN** 집합을 셈한다
- **THEN** 멤버 집합에 `192.168.0.3`만 든다

#### Scenario: 위트니스와 macOS 노드

- **WHEN** 위트니스 `10.0.0.4`와 하이퍼바이저가 `qemu-hvf`인 노드 `10.0.0.5`가 있다
- **THEN** 두 주소 모두 어느 집합에도 없다

#### Scenario: 중앙을 더하는 중

- **GIVEN** 자리를 `sdn-central-add`가 잡았고 그 노드의 underlay가 `192.168.0.3`이다
- **WHEN** 집합을 셈한다
- **THEN** 중앙 집합에 `192.168.0.3`이 있다. 자리를 `sdn-central-remove`가 잡았으면 없다

### Requirement: 지운 노드의 주소는 모으기를 기다리지 않고 뺀다

허용 목록을 건 노드의 에이전트는 쉬는 동안 노드나 SDN의 기록이 바뀌면 1초 모으기를 기다리지 않고, 앞선 모으기나 맞추기가 도는 동안 바뀌면 그것이 끝난
뒤에 집합을 다시 셈해, 달라졌을 때만 표를 바꿔야 한다(SHALL).

#### Scenario: 노드를 지웠다

- **GIVEN** 표의 멤버 집합에 노드 `gone`의 `10.0.0.7`이 있다
- **WHEN** `gone`의 기록이 지워진다
- **THEN** 표를 한 번 다시 넣고 새 표에는 `10.0.0.7`이 없다

#### Scenario: 맞추기가 도는 동안 노드를 지웠다

- **GIVEN** 중앙의 에이전트가 다시 띄운 SB가 붙기를 기다리고 있다(60초까지)
- **WHEN** 다른 노드의 기록이 지워진다
- **THEN** 기다림이 끝난 뒤에 그 노드의 주소를 뺀다

#### Scenario: 집합이 그대로다

- **WHEN** 집합이 같은 채로 노드 기록이 바뀐다
- **THEN** 명령을 부르지 않는다

#### Scenario: 노드 목록을 읽지 못했다

- **WHEN** 에이전트가 노드 목록을 읽지 못한다
- **THEN** 걸어 둔 표를 비우거나 지우지 않는다

### Requirement: 처음 건 표가 Raft를 끊으면 걷는다

켜기 Task가 도는 동안 표를 처음 거는 중앙은 건 뒤 선거 시간의 두 배에 1초를 더한 만큼(적어도 3초) 기다려 자기 NB·SB의 Raft를 1초 간격으로 다섯 번까지
보고, 다섯 번 모두 걸기 전에 리더를 알던 DB 가운데 끊긴 것이 있으면 표를 걷고 오류를 알려야 한다(SHALL).

#### Scenario: 다른 중앙의 소식이 끊겼다

- **GIVEN** 이 중앙은 NB의 리더이고 표를 걸기 전에 중앙 `127.0.0.2`에게서 5 ms 전에 들었다
- **WHEN** 표를 건 뒤 `127.0.0.2`에게서 듣지 못한다
- **THEN** 표를 지우고 노드의 `status.sdn.lockdown`에 `firewall: false`와 `the address allow-list cut the OVN Raft connections`로 시작하는 오류를 남긴다

#### Scenario: 이 중앙이 팔로어다

- **GIVEN** 이 중앙은 걸기 전에 NB의 팔로어였다
- **WHEN** 표를 건 뒤에 리더에게서 받은 소식이 없다
- **THEN** 표를 걷는다. 다른 팔로어의 소식은 견주지 않는다

#### Scenario: 자기 DB가 클러스터에서 벗어났다

- **WHEN** 표를 건 뒤 NB나 SB가 멤버가 아니거나, 역할이 `leader`나 `follower`가 아니거나, 리더를 모르거나, `cluster/status`를 읽을 수 없는 상태가 다섯 번 이어진다
- **THEN** 표를 걷는다

#### Scenario: 걸기 전에도 리더를 몰랐다

- **GIVEN** 표를 걸기 전에 DB가 리더를 몰랐다
- **WHEN** 표를 처음 건다
- **THEN** 그 DB 때문에는 표를 걷지 않는다

#### Scenario: 걷은 표를 되풀이하지 않는다

- **GIVEN** 앞의 까닭으로 표를 걷었다
- **WHEN** orbivisord가 다시 뜨지 않았고 허용 집합도 그대로인데, 같은 Task가 도는 동안이나 자리가 빈 뒤에 에이전트가 다시 돈다
- **THEN** 같은 표를 다시 걸지 않고, 표가 남아 있으면 다시 지운다

#### Scenario: 걸기 전부터 끊겨 있던 중앙

- **GIVEN** 선거 시간은 1초이고 이 중앙은 리더이며, 표를 걸기 전의 마지막 소식이 9초 전(선거 시간의 두 배 밖)인 중앙이 있다
- **WHEN** 표를 처음 건다
- **THEN** 그 중앙 때문에는 표를 걷지 않는다

### Requirement: 켜기 Task가 아닐 때 다시 거는 표는 Raft를 보지 않는다

중앙은 걸어 두고 걷지 않은 표를 잠금 켜기 Task 없이 다시 걸 때 Raft를 확인하지 않고, 다른 중앙이 꺼져 있다고 그 표를 걷지 않아야 한다(SHALL).

#### Scenario: 데몬을 다시 띄웠다

- **GIVEN** 표를 걸어 두고 걷지 않은 중앙이고, 잠금이 켜져 있고 도는 잠금 Task가 없으며 다른 중앙이 꺼져 있다
- **WHEN** orbivisord를 다시 띄워 에이전트가 처음 돈다
- **THEN** 표를 걸고 걷지 않으며 `firewall`은 참이다

#### Scenario: 누군가 표를 지웠다

- **WHEN** 걸어 둔 표가 노드에서 사라진 것을 에이전트가 본다
- **THEN** 같은 표를 다시 건다

#### Scenario: 이미 걸었다고 알린 중앙

- **GIVEN** 노드 상태의 `firewall`이 참인 중앙이 있고 잠금 켜기 Task가 돈다
- **WHEN** 그 중앙이 표를 다시 건다
- **THEN** Raft를 보지 않고 걸며 걷지 않는다

### Requirement: 잠금 Task는 중앙과 허용 목록이 맞을 때까지 기다린다

Task `sdn-lockdown`은 `spec.lockdown`을 쓴 뒤 OVN 명령을 부르지 않고, 모든 중앙이 바뀌고 중앙과 chassis인 노드의 표가 맞을 때까지 기다려야 한다(SHALL).

#### Scenario: 끝까지 맞았다

- **WHEN** 중앙이 `applied`에 들고 노드가 `firewall: true`를 알린다
- **THEN** Task는 `succeeded`이고 `status.lockdown`은 `pending`이 거짓, `error`가 없으며 자리가 빈다
- **AND** 단계는 `writing-spec`, `switching-centrals`, `applying-firewall` 차례다

#### Scenario: 기다리지 않는 노드

- **WHEN** 위트니스이거나, SDN 상태를 알리지 않았거나, 중앙이 아니면서 chassis 상태가 `missing`인 노드가 있다
- **THEN** Task는 그 노드의 표를 기다리지 않는다

#### Scenario: 같은 값을 다시 보낸다

- **GIVEN** 켜기 Task가 데몬이 다시 떠 실패해 `spec.lockdown`은 참이고 `status.lockdown.error`가 있다
- **WHEN** `{"enabled": true}`로 다시 부른다
- **THEN** 이미 그 값이라고 거절하지 않고, 새 Task가 `error`를 지운 뒤 남은 중앙과 표를 마저 기다린다. 남은 일이 없으면 곧바로 성공한다

#### Scenario: Task가 도는 노드의 데몬이 다시 떴다

- **WHEN** 잠금 Task가 도는 중에 그 노드의 orbivisord가 다시 뜬다
- **THEN** Task는 `interrupted: orbivisord restarted while the task was running`으로 실패하고 자리가 비며 같은 까닭이 `status.lockdown.error`에 남는다
- **AND** `spec.lockdown`은 요청한 값 그대로이고 에이전트들이 남은 중앙과 표를 이어서 맞춘다

### Requirement: 잠금 Task는 정한 시간까지만 기다린다

Task `sdn-lockdown`은 바뀐 중앙이 300초 동안 늘거나 줄지 않으면 실패하고, 모든 중앙이 바뀐 뒤 표가 120초 안에 맞지 않으면 경고를 남기고 성공해야
한다(SHALL).

#### Scenario: 중앙이 바뀌지 않는다

- **WHEN** 300초 동안 `applied`가 그대로다
- **THEN** Task는 기다리던 중앙의 이름과 그 노드의 SDN 오류를 담은 `did not switch its lockdown in 300s`로 실패한다

#### Scenario: 꺼진 노드가 있다

- **GIVEN** 모든 중앙이 바뀐 뒤 chassis 하나가 오프라인이라 표를 맞추지 못한다
- **WHEN** 120초가 지난다
- **THEN** Task는 성공하고 `is not applied on <노드> (offline) yet`이 든 경고를 남긴다. 끄기면 `applied` 대신 `removed`다

### Requirement: 실패한 켜기는 잠금을 다시 끈다

켜기 Task는 `spec.lockdown`을 쓴 뒤의 기다림이 실패하면 그 값이 아직 참일 때 거짓으로 되돌리고 까닭을 `status.lockdown.error`에 남겨야 한다(SHALL).

#### Scenario: 중앙이 표를 걷었다

- **GIVEN** 중앙이 `the address allow-list cut the OVN Raft connections`로 시작하는 오류를 알린다
- **WHEN** Task가 그것을 본다
- **THEN** Task는 `could not keep its address allow-list`와 `turned the OVN lockdown off again`이 든 오류로 실패한다
- **AND** `spec.lockdown`은 거짓이고 `status.lockdown.error`에 같은 까닭이 있다

#### Scenario: 다른 요청이 그새 껐다

- **WHEN** 켜기 Task가 기다리는 동안 `spec.lockdown`이 거짓으로 바뀐다
- **THEN** Task는 `another request changed the OVN lockdown`으로 실패한다

#### Scenario: 끄기가 실패했다

- **WHEN** 끄기 Task가 중앙을 기다리다 300초를 넘겨 실패한다
- **THEN** 켜짐으로 되돌리지 않는다. `spec.lockdown`은 거짓으로 남고 에이전트가 차례가 오면 이어서 되돌린다

### Requirement: 끄면 역할 없는 모양으로 되돌리고 표를 지운다

노드의 에이전트는 `spec.lockdown`이 거짓이면 중앙의 SB를 역할과 6645가 없는 명령줄로 하나씩 되돌리고 이 클러스터의 허용 목록 표를 지우며, 잠금을 켠
적이 없으면 `nft`를 부르지 않아야 한다(SHALL).

#### Scenario: 중앙 하나를 끈다

- **GIVEN** 잠긴 중앙이 하나이고 표가 걸려 있다
- **WHEN** `spec.lockdown`을 거짓으로 바꾸고 에이전트가 돈다
- **THEN** `sb.json`이 없어지고 `applied`가 비며 표를 지운다
- **AND** 노드의 `status.sdn.lockdown`이 없어진다

#### Scenario: 켠 적이 없다

- **GIVEN** `spec.lockdown`이 거짓이고 `status.lockdown`이 없다
- **WHEN** 중앙의 에이전트가 돈다
- **THEN** `nft`를 한 번도 부르지 않는다. 6641·6642는 출발 주소를 가리지 않고 듣고, 믿는 CA가 낸 인증서를 가진 쪽을 역할 없이 받는다

### Requirement: SDN 상태는 잠금을 켠 적이 있을 때만 잠금을 보인다

API는 `spec.lockdown`이 참이거나 `status.lockdown`이 있을 때만 `GET /sdn`의 `lockdown`에 `enabled`, `applied`, `pending`, `error`, 두 허용 집합, 표를 거는
노드마다의 `firewall`·`allowed`·`error`를 담고, 노드는 모든 노드가 기능 `sdn-services`를 알릴 때만 자기 표의 상태와 중앙의 상대 주소를 노드 상태에 써야 한다(SHALL).

#### Scenario: 켠 적이 없다

- **WHEN** 잠금을 켠 적이 없는 SDN의 `GET /sdn`을 부른다
- **THEN** 답에 `lockdown`이 없다

#### Scenario: 켠 직후

- **WHEN** 켜기 Task가 `spec.lockdown`을 쓴 뒤 읽는다
- **THEN** `enabled`는 참이고, 표를 알리지 않은 중앙은 `nodes`에 `firewall: false`로 나온다
- **AND** `members`에 그 노드의 주소가 있다

#### Scenario: `sdn-services`를 모르는 노드가 있다

- **GIVEN** 에이전트가 읽은 상태에 `lockdown`과 `peers`가 있다
- **WHEN** `sdn-services`를 알리지 않은 노드가 하나 있다
- **THEN** 노드의 `status.sdn`에 `lockdown`·`peers`·`raft_peers`를 쓰지 않는다. 그 노드가 알리면 쓴다

### Requirement: 표가 맞지 않는 온라인 노드가 있으면 `sdn_sync_failed`가 참이다

리더는 잠금이 켜졌고 바꾸는 중이 아니며 모든 중앙이 잠겼는데 온라인 노드의 표가 맞지 않으면 경보 조건 `sdn_sync_failed`를 참으로 하고 그 노드와
오류를 까닭에 적어야 한다(SHALL).

#### Scenario: 한 노드가 표를 걸지 못했다

- **GIVEN** 중앙 둘이 잠겼고 온라인인 `n2`가 `firewall: false`와 오류 `nft failed`를 알렸다
- **WHEN** 리더가 조건을 본다
- **THEN** 참이고 문구는 `OVN sync is failing: the OVN allow-list is not applied on n2 (nft failed)`다

#### Scenario: 아직 판단하지 않는 때

- **WHEN** `pending`이 참이거나, 중앙 하나가 `applied`에 없거나, 그 노드가 오프라인이거나, 잠금이 꺼져 있다
- **THEN** 허용 목록 때문에는 참이 되지 않는다

### Requirement: OVN 전용 CA는 인증서 고정으로 옮길 때까지만 유지한다

리더는 모든 노드가 `ovn-ca`를 지원하고 `ovn-pins`를 모르는 노드가 남은 경우에만 없는 OVN 전용 CA를 만들며 인증서 고정이 활성화되고 이를 쓰는 노드가 없으면 전용 CA를 지워야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** `ovn-ca`를 알리지 않은 노드가 하나 있다
- **WHEN** 리더의 정리 차례가 돈다
- **THEN** CA를 만들지 않고 `GET /cluster`에 `ovn_ca_fingerprint`가 없다

#### Scenario: 모든 노드가 안다

- **WHEN** 인증서 고정으로 전환하기 전 마지막 노드가 `ovn-ca`를 알린 뒤 정리 차례가 두 번 돈다
- **THEN** CA는 한 번만 만들어지고 클러스터 CA는 그대로다
- **AND** `ovn_ca_fingerprint`는 `ca_fingerprint`와 다르다. CA의 키는 답에 없다

#### Scenario: 마지막 사용 노드가 전용 CA 사용을 중단

- **GIVEN** 인증서 고정으로 전환하고 있다
- **WHEN** 모든 OVN 노드가 `cert`를 보고하고 `trusts_ovn_ca=false`, `trusts_cluster_ca=false`로 알린다
- **THEN** 정리 차례에 전용 CA를 지우고 `GET /cluster`에서 `ovn_ca_fingerprint`가 사라진다
- **AND** OVN을 쓰는 노드가 0대여도 활성화된 고정 방식에서는 전용 CA를 남기지 않는다

### Requirement: OVN 인증서는 상대가 믿는다고 알린 뒤에만 다음 단계로 옮긴다

노드는 OVN이 쓰는 인증서를 바꿀 때 기존 인증서를 계속 쓸 수 있으면 다른 OVN 노드 모두가 새 인증서를 믿는다고 알린 뒤에만 새것을 제시해야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 이 예약만으로는 OVN 인증서 고정 시작을 막지 않는다. 첫 시작에는 구성원의 기능 지원을 확인한다. 이미 시작했다면 일부 노드가 기능을 알리지 않아도 유지한다

#### Scenario: 인증서 고정 시작과 유지

- **WHEN** 모든 노드가 `ovn-pins`를 지원하고 `scheduled`가 아닌 미완료 클러스터 업그레이드가 없다
- **THEN** 인증서 고정이 켜지고 OVN 노드 하나라도 `cert`나 비어 있지 않은 `trusts`를 보고한 뒤에는 판을 올리는 중에도 유지된다

#### Scenario: 새 인증서를 신뢰할 때까지 대기

- **GIVEN** 자체 서명한 새 인증서를 준비했고 지금 인증서는 만료까지 7일 넘게 남았다
- **WHEN** 다른 OVN 노드 중 한 대가 새 지문을 `trusts`에 넣지 않았거나 판을 읽지 못해 `error`만 보고했다
- **THEN** 기존 인증서를 유지한다. 꾸러미만 있고 오류와 chassis·중앙·TLS 상태가 없는 노드는 기다리지 않는다
- **AND** 모든 상대가 새 지문을 보고하면 그 인증서를 내밀고, 모두 `cert`를 보고한 뒤에는 옛 CA를 신뢰 목록에서 뺀다

#### Scenario: 잃어버린 인증서와 임박한 만료

- **WHEN** 지금 인증서를 잃었거나 다른 노드의 인증서이거나 만료까지 7일 미만이다
- **THEN** 다른 노드의 신뢰 보고를 기다리지 않고 사용할 수 있는 다음 인증서가 있으면 그 인증서를 제시한다

#### Scenario: 단계마다의 상태

- **GIVEN** 인증서 고정을 켜기 전이고 OVN이 깔린 노드가 둘이며 전용 CA가 막 생겼다
- **WHEN** 상대가 차례로 `trusts_ovn_ca: false`, `trusts_ovn_ca: true`, `cert_from_ovn_ca: true`를 알린다
- **THEN** 이 노드의 `status.sdn.ovn_tls`는 차례로 두 CA를 믿고 옛 인증서, 두 CA를 믿고 새 인증서, 전용 CA만 믿고 새 인증서다

#### Scenario: 알리지 않는 노드

- **GIVEN** 인증서 고정을 켜기 전이고 OVN이 깔렸다고 알렸지만 `ovn_tls`를 알리지 않은 노드가 있다
- **WHEN** 이 노드가 인증서를 맞춘다
- **THEN** 다음 단계로 가지 않고 두 CA를 함께 믿는다

#### Scenario: 다 옮긴 뒤 새 노드에 OVN을 깔았다

- **GIVEN** 인증서 고정을 켜기 전이고 모든 노드가 전용 CA만 믿는다
- **WHEN** 아직 `ovn_tls`를 알리지 않은 OVN 노드가 나타난다
- **THEN** 다른 노드는 자기 인증서를 그대로 두고 클러스터 CA를 다시 믿는다

#### Scenario: Orbivisor가 중앙에 붙는다

- **WHEN** 인증서 고정을 켜기 전 리더가 NB·SB에 붙는다
- **THEN** OVN이 깔린 모든 노드가 전용 CA를 믿는다고 알렸으면 전용 CA로 그 자리에서 낸 인증서를, 아니면 노드 인증서를 내민다

### Requirement: OVN 인증서로는 노드 간 통신에 끼지 못한다

노드는 자체 서명한 인증서를 OVN에서 신뢰할 때 해당 클러스터와 노드 id에 묶인 노드 키의 보증을 확인하고, OVN 인증서를 노드 간 통신의 신원으로 허용하지 않아야 한다(SHALL).

#### Scenario: 다른 노드가 올린 인증서를 검증한다

- **WHEN** 일반 노드가 `status.ovn_pins`에 현재 인증서와 다음 인증서를 올린다
- **THEN** 상대는 노드당 앞의 2건까지만 보고 자신의 클러스터 CA로 노드 인증서를 검증한 뒤 서명과 OVN 용도·노드 id까지 맞는 인증서만 신뢰한다
- **AND** 위트니스·제거된 노드·보증이 잘못된 노드의 인증서는 상대의 신뢰 묶음에서 빠진다

#### Scenario: CA 교체 중 보증 갱신

- **WHEN** 노드의 인증서가 새 CA의 것으로 바뀌고 호스트 이름은 그대로다
- **THEN** 기존 OVN 인증서를 새 노드 인증서로 다시 보증한다. 두 CA를 믿는 동안에는 어느 쪽이 낸 노드 인증서로도 보증을 확인할 수 있다

#### Scenario: 전용 CA의 인증서

- **WHEN** 전용 CA가 낸 OVN 인증서로 다른 노드의 gRPC를 부른다
- **THEN** 연결에 실패한다

#### Scenario: 클러스터 CA가 낸 OVN 인증서

- **WHEN** CN이 멤버 노드의 id이고 OU가 `orbivisor-ovn`인, 클러스터 CA가 낸 인증서로 부른다
- **THEN** `Unauthenticated`다

### Requirement: 맞지 않거나 곧 끝나는 OVN 인증서는 새 키로 다시 받는다

노드는 인증서를 고정한 뒤에는 노드 인증서와 이름 목록이 다르거나 유효 기간이 30일 미만 남으면 다음 자체 서명 OVN 인증서를 준비해야 한다(SHALL).

#### Scenario: 다음 인증서로 승격

- **WHEN** OVN 노드가 다음 인증서를 내밀고 그 지문을 `status.sdn.ovn_tls.cert`로 보고했다
- **THEN** 그 인증서를 현재 것으로 바꾸고 `ovn_pins`에서 옛 인증서를 뺀다

#### Scenario: 노드 인증서의 이름이 바뀌었다

- **GIVEN** 노드 인증서에 주소 `10.0.0.6`이 더해졌다
- **WHEN** 옛 이름의 OVN 인증서를 본다
- **THEN** 쓸 수 없는 것으로 보고 새로 받는다

#### Scenario: 이름만 같은 다른 CA

- **WHEN** 인증서를 고정하기 전에 같은 클러스터 이름으로 만든 다른 전용 CA의 인증서와 견준다
- **THEN** 서명이 맞지 않아 쓸 수 없는 것으로 본다

#### Scenario: 바뀐 것이 없다

- **WHEN** 60초마다의 차례에 인증서와 믿는 CA가 그대로다
- **THEN** 파일을 다시 쓰지 않는다

### Requirement: OVN 키는 root나 OVS 전용 그룹만 읽는다

노드는 OVN의 CA 묶음·인증서·키를 0600(디렉터리 0700)으로 두되 RHEL 계열에서는 OVS 전용 그룹에 0640(디렉터리 0750)으로 열고, OVS가 다른 그룹으로 돌면
키를 쓰지 않고 오류를 알려야 한다(SHALL).

#### Scenario: Debian 계열

- **WHEN** OVN 인증서를 쓴다
- **THEN** `ca.crt`·`node.crt`·`node.key`의 모드는 0600이고 디렉터리는 0700이다

#### Scenario: RHEL 계열

- **WHEN** OVS가 `openvswitch` 그룹으로 도는 노드에 쓴다
- **THEN** 세 파일은 그 그룹의 0640이고 디렉터리는 0750이다

#### Scenario: 다른 서비스와 함께 쓰는 그룹

- **GIVEN** OVS 설정의 `OVS_USER_ID`가 `openvswitch:hugetlbfs`다
- **WHEN** OVN 인증서를 맞춘다
- **THEN** 그룹 이름 `hugetlbfs`를 담은 오류로 끝나고 키 파일이 생기지 않는다

### Requirement: 옛 판이 둔 노드 신원 키 사본을 지운다

SDN이 있고 OVN이 깔린 노드(위트니스 제외)의 에이전트는 OVN 인증서 자리에 노드 신원 키와 같은 키가 있으면 chassis나 중앙이 아니어도, OVS 그룹을
거절하는 노드여도 그 파일들을 지워야 한다(SHALL).

#### Scenario: chassis도 중앙도 아닌 노드

- **GIVEN** SDN이 있고 이 노드에 OVN이 깔려 있으며 `node.key`가 노드 신원 키와 같다
- **WHEN** 에이전트가 돈다
- **THEN** `node.key`를 지운다. 다시 돌면 지울 것이 없다

#### Scenario: 그룹을 거절하는 노드

- **GIVEN** RHEL 노드의 OVS가 `hugetlbfs` 그룹으로 돌고 키 사본이 있다
- **WHEN** OVN 인증서를 맞춘다
- **THEN** 사본을 먼저 지운 뒤 그룹 오류로 끝난다

### Requirement: `sdn lockdown`은 끝날 때까지 기다리고 미리 보기를 글로 보인다

CLI의 `sdn lockdown on|off`는 `--no-wait`가 없으면 Task가 끝날 때까지 기다리고, `--dry-run`이면 바꾸지 않고 허용 집합과 밖 상대와 경고를 출력하며,
`sdn status`는 잠긴 중앙과 표를 건 노드의 수를 한 줄로 보여야 한다(SHALL).

#### Scenario: 미리 보기의 출력

- **GIVEN** `n1`에 밖 상대 `10.9.9.9`와 Raft 상대 `172.16.0.2`가 붙어 있다
- **WHEN** `sdn lockdown on --dry-run`을 부른다
- **THEN** `10.9.9.9 on central n1`과 `172.16.0.2 on central n1 (Raft)`를 보이고, 막힌다는 줄이 `--force`를 알린다

#### Scenario: 상태의 한 줄

- **GIVEN** 중앙 셋이 모두 잠겼고 노드 둘 가운데 `n2`가 오류 `nft`로 표를 걸지 못했다
- **WHEN** `sdn status`를 부른다
- **THEN** `lockdown: on (3/3 centrals, firewall on 1/2 nodes)`와 그 아래 `n2: nft`를 보인다

#### Scenario: 끄는 중이거나 실패했다

- **GIVEN** `enabled`는 거짓인데 중앙 셋 가운데 하나가 `applied`에 있고 노드 둘 가운데 하나의 `firewall`이 참이다
- **WHEN** `sdn status`를 부른다
- **THEN** `lockdown: off (still locked: 1/3 centrals, firewall on 1/2 nodes)`를 보인다. `pending`이 참이면 뒤에 `, switching`, `error`가 있으면 ` — error: <까닭>`이 붙는다

#### Scenario: 끝난 뒤

- **WHEN** `sdn lockdown on`의 Task가 성공한다
- **THEN** `sdn: OVN access lockdown is on`을 출력한다

### Requirement: 웹은 미리 확인한 뒤에만 잠금을 켜게 한다

웹의 잠금 구획은 준비된 SDN에서 관리자에게만 단추를 보이고, 켜기는 미리 확인의 결과를 보인 뒤에 열되 밖 상대가 있으면 그래도 켠다는 표시를 골라야
열어야 한다(SHALL).

#### Scenario: 밖 상대가 있다

- **GIVEN** 미리 확인이 `192.0.2.7 → node-a`를 보였다
- **WHEN** 표시를 고르지 않았다
- **THEN** "켜기" 단추가 닫혀 있다. 고르고 누르면 `{"enabled": true, "force": true}`를 보낸다

#### Scenario: 켜기가 중간에 멈췄다

- **GIVEN** `enabled`가 참이고 `pending`이 참이거나 `error`가 있으며 도는 SDN Task가 없다
- **WHEN** 구획을 연다
- **THEN** 중간에 멈췄다는 칩과, 미리 확인을 거치는 "마저 켜기"가 있다

#### Scenario: 끄기가 중간에 멈췄다

- **GIVEN** `enabled`가 거짓이고 `pending`이 참이거나 `error`가 있으며 도는 SDN Task가 없다
- **WHEN** "마저 끄기"를 누른다
- **THEN** `{"enabled": false}`를 보낸다

#### Scenario: 켜진 잠금을 끈다

- **GIVEN** `enabled`가 참이다
- **WHEN** "끄기"를 누른다
- **THEN** 확인 대화상자를 연다. 확인해야 `{"enabled": false}`를 보낸다

#### Scenario: 서버의 문장

- **WHEN** 노드의 `error`가 `the address allow-list cut the OVN Raft connections`로 시작한다
- **THEN** 화면 언어의 문장으로 보인다. `nft: permission denied`처럼 모르는 글은 그대로 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 새 SDN은 모든 노드가 `sdn-services`를 알면 잠근 채 세운다 | `crates/orbivisor-api/src/sdn.rs::create_exclusive` `crates/orbivisor-api/src/sdn.rs::set_auto` `crates/orbivisor-api/src/sdn_ops.rs::install_new_cluster_sdn` `crates/orbivisord/src/bootstrap.rs::write_new_cluster` | `crates/orbivisor-api/tests/sdn.rs::lockdown_defaults_on_for_new_clusters_and_takes_the_slot` `crates/orbivisord/src/bootstrap.rs::new_cluster_with_and_without_sdn` | 시험 |
| 중앙은 잠금 설정을 따라 서고 빠진다 | `crates/orbivisor-api/src/tasks/sdn.rs::start` `crates/orbivisor-api/src/tasks/sdn.rs::mark_locked` `crates/orbivisor-api/src/tasks/sdn.rs::unmark_locked` `crates/orbivisor-api/src/tasks/sdn.rs::replace_central` | `crates/orbivisor-api/tests/sdn_tasks.rs::locked_centrals_start_with_the_sb_config_file` | 시험 |
| 잠금은 `cluster.admin`이 준비된 SDN에서만 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/sdn.rs::set_lockdown` `crates/orbivisor-api/src/sdn.rs::require_ready` | `crates/orbivisor-api/tests/sdn.rs::lockdown_defaults_on_for_new_clusters_and_takes_the_slot` | 시험 |
| 잠금 바꾸기는 중앙 작업과 같은 자리를 잡는 Task다 | `crates/orbivisor-api/src/sdn.rs::set_lockdown` `crates/orbivisor-api/src/sdn.rs::create_exclusive` `crates/orbivisor-api/src/sdn.rs::check_busy` | `crates/orbivisor-api/tests/sdn.rs::lockdown_defaults_on_for_new_clusters_and_takes_the_slot` | 시험 |
| 미리 보기는 바꾸지 않고 허용 집합과 밖 상대를 보인다 | `crates/orbivisor-api/src/sdn.rs::set_lockdown` `crates/orbivisor-types/src/sdn.rs::lockdown_warnings` | `crates/orbivisor-api/tests/sdn_services.rs::lockdown_dry_run_and_view` `crates/orbivisor-types/src/sdn.rs::lockdown_outside_checks_raft_peers_and_loopback` | 시험 |
| 밖 상대는 허용 목록이 거를 기준대로 가린다 | `crates/orbivisor-types/src/sdn.rs::lockdown_outside` `crates/orbivisor-types/src/sdn.rs::is_lockdown_loopback` | `crates/orbivisor-types/src/sdn.rs::lockdown_outside_checks_raft_peers_and_loopback` | 시험 |
| 밖 상대가 있으면 `force` 없이 켜지 않는다 | `crates/orbivisor-api/src/sdn.rs::set_lockdown` | `crates/orbivisor-api/tests/sdn_services.rs::lockdown_dry_run_and_view` `crates/orbivisor-api/tests/sdn_services.rs::review1_topology_redaction_and_raft_peers` | 시험 |
| 잠긴 중앙의 SB는 역할 포트와 northd 포트를 나눈다 | `crates/orbivisor-driver/src/ovn/units.rs::sb_config` `crates/orbivisor-driver/src/ovn/units.rs::northd_args` `crates/orbivisor-driver/src/ovn/host.rs::write_units` | `crates/orbivisor-driver/src/ovn/units.rs::locked_units` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 중앙은 한 번에 하나씩 자기 차례에만 바꾼다 | `crates/orbivisord/src/sdn.rs::lockdown_turn` | `crates/orbivisord/src/sdn.rs::the_lockdown_turn_goes_one_central_at_a_time` | 시험 |
| 중앙은 SB가 다시 붙은 것을 확인한 뒤에만 바꿨다고 적는다 | `crates/orbivisord/src/sdn.rs::switch_lockdown` `crates/orbivisor-driver/src/ovn/host.rs::sb_running_locked` | `crates/orbivisord/src/sdn.rs::a_single_central_locks_down_and_back` `crates/orbivisord/src/sdn.rs::a_lockdown_switch_resumes_after_a_crash` | 시험 |
| 허용 목록은 모든 중앙이 잠긴 뒤에 건다 | `crates/orbivisord/src/sdn.rs::firewall` `crates/orbivisord/src/sdn.rs::all_locked` `crates/orbivisord/src/sdn.rs::earlier_central_without_firewall` | — | 코드 |
| 허용 목록은 노드가 맡은 OVN 포트만 거른다 | `crates/orbivisor-driver/src/ovn/lockdown.rs::ruleset` | `crates/orbivisor-driver/src/ovn/lockdown.rs::central_and_chassis_ruleset` `crates/orbivisor-driver/src/ovn/lockdown.rs::chassis_only_ruleset` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 허용 집합은 클러스터의 노드 목록에서 셈한다 | `crates/orbivisor-types/src/sdn.rs::allow_sets` | `crates/orbivisor-types/src/sdn.rs::allow_sets_follow_members_and_centrals` | 시험 |
| 지운 노드의 주소는 모으기를 기다리지 않고 뺀다 | `crates/orbivisord/src/sdn.rs::quick_firewall` `crates/orbivisord/src/sdn.rs::run` | `crates/orbivisord/src/sdn.rs::a_removed_node_leaves_the_allow_list_at_once` `crates/orbivisord/tests/sdn_multinode.rs::three_container_nodes_run_ovn` | 시험 |
| 처음 건 표가 Raft를 끊으면 걷는다 | `crates/orbivisord/src/sdn.rs::firewall` `crates/orbivisor-driver/src/ovn/host.rs::raft_still_intact` `crates/orbivisor-driver/src/ovn/status.rs::raft_kept` | `crates/orbivisord/src/sdn.rs::a_firewall_that_cuts_raft_is_removed` `crates/orbivisord/src/sdn.rs::a_reapplied_firewall_is_never_removed_for_a_down_peer` `crates/orbivisor-driver/src/ovn/status.rs::raft_is_intact_only_with_fresh_messages` `crates/orbivisor-driver/src/ovn/status.rs::raft_kept_judges_only_peers_that_were_fresh_before` | 시험 |
| 켜기 Task가 아닐 때 다시 거는 표는 Raft를 보지 않는다 | `crates/orbivisord/src/sdn.rs::firewall` | `crates/orbivisord/src/sdn.rs::a_reapplied_firewall_is_never_removed_for_a_down_peer` | 시험 |
| 잠금 Task는 중앙과 허용 목록이 맞을 때까지 기다린다 | `crates/orbivisor-api/src/tasks/sdn.rs::lockdown` `crates/orbivisor-api/src/tasks/sdn.rs::lockdown_steps` | `crates/orbivisor-api/tests/sdn_tasks.rs::the_lockdown_task_waits_for_the_agents` | 시험 |
| 잠금 Task는 정한 시간까지만 기다린다 | `crates/orbivisor-api/src/tasks/sdn.rs::LockdownLimits` `crates/orbivisor-api/src/tasks/sdn.rs::lockdown_steps` | — | 코드 |
| 실패한 켜기는 잠금을 다시 끈다 | `crates/orbivisor-api/src/tasks/sdn.rs::lockdown` `crates/orbivisor-api/src/tasks/sdn.rs::turn_off_again` `crates/orbivisor-api/src/tasks/sdn.rs::finished` | `crates/orbivisor-api/tests/sdn_tasks.rs::a_failed_lockdown_turns_itself_off_again` `crates/orbivisor-api/tests/sdn_tasks.rs::the_lockdown_task_waits_for_the_agents` | 시험 |
| 끄면 역할 없는 모양으로 되돌리고 표를 지운다 | `crates/orbivisord/src/sdn.rs::switch_lockdown` `crates/orbivisord/src/sdn.rs::firewall` `crates/orbivisor-driver/src/ovn/units.rs::ovsdb_server_args` | `crates/orbivisord/src/sdn.rs::a_single_central_locks_down_and_back` `crates/orbivisord/src/sdn.rs::the_central_agent_cleans_chassis_when_its_sb_leads` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| SDN 상태는 잠금을 켠 적이 있을 때만 잠금을 보인다 | `crates/orbivisor-types/src/sdn.rs::LockdownView` `crates/orbivisord/src/checks.rs::write_status` | `crates/orbivisor-api/tests/sdn_services.rs::lockdown_dry_run_and_view` `crates/orbivisord/src/checks.rs::the_sdn_report_waits_for_the_feature` | 시험 |
| 표가 맞지 않는 온라인 노드가 있으면 `sdn_sync_failed`가 참이다 | `crates/orbivisor-types/src/alert/sdn.rs::sync_failed` | `crates/orbivisor-types/src/alert/sdn/tests.rs::sync_failed_when_the_allow_list_is_not_applied` | 시험 |
| OVN 전용 CA는 인증서 고정으로 옮길 때까지만 유지한다 | `crates/orbivisor-api/src/tasks/sdn.rs::keep_ovn_ca` `crates/orbivisor-api/src/janitor.rs::tick` `crates/orbivisor-api/src/cluster.rs::get_cluster` `crates/orbivisor-types/src/sdn.rs::ovn_ca_unused` | `crates/orbivisor-api/tests/cluster.rs::the_ovn_ca_is_made_once_and_dropped_when_nodes_pin_each_other` `crates/orbivisor-api/tests/cluster.rs::a_cluster_without_ovn_drops_the_ovn_ca_too` | 시험 |
| OVN 인증서는 상대가 믿는다고 알린 뒤에만 다음 단계로 옮긴다 | `crates/orbivisor-types/src/sdn.rs::ovn_tls_plan` `crates/orbivisor-types/src/sdn.rs::ovn_pins_on` `crates/orbivisor-types/src/sdn.rs::ovn_pin_plan` `crates/orbivisor-api/src/tasks/sdn.rs::pinned_tls` `crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls` `crates/orbivisor-api/src/ovn_sync/mod.rs::client_tls` `crates/orbivisor-api/src/ovn_pins.rs::enabled` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-types/src/sdn.rs::ovn_tls_moves_to_the_ovn_ca_without_a_gap` `crates/orbivisord/src/sdn.rs::the_ovn_tls_moves_to_the_ovn_ca` `crates/orbivisord/src/sdn.rs::the_ovn_tls_moves_to_pinned_certs_without_a_gap` `crates/orbivisor-types/src/sdn.rs::a_node_that_cannot_read_its_ovn_is_waited_for` `crates/orbivisor-types/src/sdn.rs::pins_start_only_when_every_node_knows_them_and_then_stay_on` `crates/orbivisor-types/src/sdn.rs::a_cert_about_to_end_is_replaced_without_waiting` `crates/orbivisord/src/sdn.rs::a_lost_or_foreign_certificate_is_replaced_without_waiting` | 시험 |
| OVN 인증서로는 노드 간 통신에 끼지 못한다 | `crates/orbivisor-api/src/ovn_pins.rs::trusted_pins` `crates/orbivisor-pki/src/ovn_pin.rs::check_pin` `crates/orbivisor-pki/src/lib.rs::node_id_of` `crates/orbivisor-peer/src/server.rs::authorize` | `crates/orbivisor-peer/tests/grpc.rs::strangers_and_non_members_are_refused` `crates/orbivisor-pki/src/ovn_pin.rs::a_pin_binds_the_node_the_cluster_and_the_purpose` `crates/orbivisord/src/sdn.rs::an_unproven_or_removed_node_leaves_the_bundle` `crates/orbivisord/src/sdn.rs::a_ca_rotation_never_shrinks_the_bundle` | 시험 |
| 맞지 않거나 곧 끝나는 OVN 인증서는 새 키로 다시 받는다 | `crates/orbivisor-api/src/ovn_pins.rs::prepare` `crates/orbivisor-types/src/sdn.rs::ovn_pin_promotes` `crates/orbivisor-pki/src/ovn_pin.rs::needs_new` `crates/orbivisor-pki/src/lib.rs::ovn_cert_fits` `crates/orbivisor-pki/src/lib.rs::ovn_cert` `crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls` | `crates/orbivisor-pki/src/lib.rs::ovn_cert_is_issued_by_the_ovn_ca` `crates/orbivisor-pki/src/ovn_pin.rs::a_new_cert_is_due_when_the_names_change_or_the_end_is_near` `crates/orbivisord/src/sdn.rs::a_new_node_cert_reendorses_and_new_names_replace_the_pin` | 시험 |
| OVN 키는 root나 OVS 전용 그룹만 읽는다 | `crates/orbivisor-driver/src/ovn/host.rs::write_tls` `crates/orbivisor-driver/src/ovn/host.rs::tls_group` | `crates/orbivisor-driver/src/ovn/host/tests.rs::tls_copy` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_tls_copy_is_readable_by_the_ovs_group` | 시험 |
| 옛 판이 둔 노드 신원 키 사본을 지운다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisor-api/src/tasks/sdn.rs::remove_node_key_copy` `crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls` | `crates/orbivisord/src/sdn.rs::the_old_node_key_copy_is_removed_even_when_refused` | 시험 |
| `sdn lockdown`은 끝날 때까지 기다리고 미리 보기를 글로 보인다 | `crates/orbivisorctl/src/sdn.rs::print_lockdown_check` `crates/orbivisorctl/src/sdn.rs::lockdown_line` | `crates/orbivisorctl/src/sdn.rs::lockdown_line_counts_centrals_and_nodes` `crates/orbivisord/tests/sdn.rs::orbivisord_sets_up_ovn` | 시험 |
| 웹은 미리 확인한 뒤에만 잠금을 켜게 한다 | `web/src/sdn/LockdownCard.tsx::LockdownCard` `web/src/sdn/sdn.ts::lockdownText` | `web/src/sdn/LockdownCard.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **이번 반영**: 계획 186으로 중앙을 교체할 때 잠금 적용 대상도 바뀐다.
- **증분 계보**: `docs/superpowers/specs/2026-12-26-plan173-ovn-pins-design.md`는 전용 CA를 노드별 인증서 고정으로 대체한다. 클러스터 CA 교체의 완료 조건은 `cluster-ca`가 다룬다.
- **계보**: 설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md` §10이 역할 포트, 허용 목록, 켜고 끄기, 새 클러스터의 처음 값을 정했다.
  계획 67의 리뷰가 Raft 상대의 미리 확인, 중앙마다 하나씩 거는 허용 목록, 끊기면 걷기, 실패한 켜기의 되돌리기를 더했다. 계획 79의 리뷰가 노드 신원
  키 사본을 OVN 전용 인증서로 바꾸고 전용 CA와 세 단계의 옮기기를 더했다. 계획 92가 `cluster init`과 자동 관리로 만드는 SDN에도 같은 처음 값을
  쓰게 했다.
- **문서와 코드의 차이**:
  - `docs/guide/network.md` "OVN 접근 잠금"의 켜고 끄기, 설계 §10.4와 §18 스테이지 3, `POST /sdn/lockdown`의 API 설명, 웹의 끄기 대화상자
    (`sdn.lockdown.offDescription`) — 끄기는 켜기의 거꾸로라 표를 먼저 걷고 중앙을 되돌린다 — 에이전트의 한 차례는 켜기와 끄기 모두 SB를 먼저 바꾸고 표를 그
    뒤에 맞추며, Task도 두 방향 모두 중앙을 먼저, 표를 나중에 기다린다. 실제로 차례가 뒤집히는 것은 첫 차례에 SB를 되돌리는 중앙뿐이고, 자기 차례가 아닌
    노드는 중앙을 기다리지 않고 표부터 걷는다. `crates/orbivisord/src/sdn.rs::tick`, `crates/orbivisor-api/src/tasks/sdn.rs::lockdown_steps`.
  - 같은 절의 보기, 설계 §10.5 — `GET /sdn`의 `lockdown`에 `allowed`가 있다(설계는 그 안에 두 집합) — `allowed`는 `nodes`의 줄마다 있는 주소 수이고, 집합은 `members`와 `centrals`다.
    `crates/orbivisor-types/src/sdn.rs::LockdownView`.
  - CLI 도움말 `sdn lockdown --force`("집합 밖에 멤버 노드가 붙어 있어도")와 `--dry-run`의 막힘 문구("a member node is connected") — 멤버 노드만이 아니라
    집합 밖의 어떤 상대든 막는다. 안내서는 코드와 같다. `crates/orbivisorctl/src/sdn.rs::print_lockdown_check`, `crates/orbivisor-types/src/sdn.rs::lockdown_outside`.
  - 같은 절의 주소 허용 목록, 설계 §10.3 — 노드를 지우면 1초 안에 모든 에이전트가 그 주소를 뺀다 — 쉬고 있던 에이전트만 그렇고, 모으기나 맞추기가 도는
    에이전트는 그것이 끝난 뒤(SB를 바꾸는 차례면 60초를 넘길 수 있음)에 뺀다. `crates/orbivisord/src/sdn.rs::run`.
  - `docs/guide/network.md` "설정하기"의 포트 표와 "보안" 절, `docs/architecture.md` §11.4와 보안 표의 OVN 줄 — NB·SB·Raft는 클러스터 CA mTLS이고 노드 인증서의
    사본을 쓴다 — 계획 173의 전환 뒤에는 보증을 확인한 자체 서명 인증서를 서로 고정한다(`D-1016`, 같은 안내서의 "OVN 인증서는 노드끼리 서로 고정한다" 문단은 맞다). 사본이라는 말은 대장
    `D-938`과 뿌리가 같다. `crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls`, `crates/orbivisor-api/src/tasks/sdn.rs::pinned_tls`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 잠긴 중앙 하나를 다시 세운다. 재구성 시험은 새 중앙과 DB id를 보고 잠금 표시는 확인하지 않는다.
  - 노드당 `ovn_pins` 검사 한도 2건과 위트니스 제외는 `trusted_pins`에서 확인했다.
  - 새 SDN은 모든 노드가 `sdn-services`를 알면 잠근 채 세운다: 업그레이드 뒤 저절로 켜지지 않는 것.
  - 잠금 바꾸기는 중앙 작업과 같은 자리를 잡는 Task다: "감사 기록"에서 밖 상대가 없을 때의 글. 끄기의 감사 설명도 시험이 없다.
  - 미리 보기는 바꾸지 않고 허용 집합과 밖 상대를 보인다: "끄기를 미리 본다", Task를 만들지 않는 것.
  - 밖 상대가 있으면 `force` 없이 켜지 않는다: "끄기".
  - 중앙은 SB가 다시 붙은 것을 확인한 뒤에만 바꿨다고 적는다: "SB가 다시 붙지 못한다".
  - 지운 노드의 주소는 모으기를 기다리지 않고 뺀다: "맞추기가 도는 동안 노드를 지웠다", "노드 목록을 읽지 못했다", 모으기보다 먼저 다시 셈하는 차례(단위
    시험은 다시 셈하는 함수를 바로 부르고, 실제 OVN 시험은 지운 노드가 5초 안에 끊기는 것을 본다).
  - 처음 건 표가 Raft를 끊으면 걷는다: 기다리는 시간의 처음 값(선거 시간 두 배와 1초, 적어도 3초)과 다섯 번, `cluster/status`를 읽을 수 없는 것. 시험은 줄인 시간으로
    돌고, 팔로어와 벗어난 DB는 판정 함수의 시험만 있다.
  - 켜기 Task가 아닐 때 다시 거는 표는 Raft를 보지 않는다: "누군가 표를 지웠다", "이미 걸었다고 알린 중앙"(시험의 주석은 본다고 하지만 노드 상태에 `firewall`을
    쓰지 않는다).
  - 잠금 Task는 중앙과 허용 목록이 맞을 때까지 기다린다: 단계의 이름, "기다리지 않는 노드", "같은 값을 다시 보낸다", "Task가 도는 노드의 데몬이 다시 떴다".
  - 실패한 켜기는 잠금을 다시 끈다: "끄기가 실패했다".
  - SDN 상태는 잠금을 켠 적이 있을 때만 잠금을 보인다: 노드 상태에 `raft_peers`를 쓰지 않는 것(시험은 `lockdown`과 `peers`만 본다).
  - OVN 인증서는 상대가 믿는다고 알린 뒤에만 다음 단계로 옮긴다: "Orbivisor가 중앙에 붙는다"(시험은 접속 설정이 만들어지는 것만 본다).
  - 맞지 않거나 곧 끝나는 OVN 인증서는 새 키로 다시 받는다: 30일의 문턱.
  - 옛 판이 둔 노드 신원 키 사본을 지운다: SDN과 OVN이 있는 노드의 에이전트만 지우는 것(시험은 지우는 함수를 바로 부른다).
  - `sdn lockdown`은 끝날 때까지 기다리고 미리 보기를 글로 보인다: "끄는 중이거나 실패했다", "끝난 뒤"의 글. 기다리는 것은 실제 OVN 시험이 명령이 돌아온
    바로 뒤의 잠긴 모양으로 본다.
  - 웹은 미리 확인한 뒤에만 잠금을 켜게 한다: 관리자가 아니거나 준비되지 않은 SDN에서 단추가 없는 것, "켜진 잠금을 끈다".
- **실기**: 잠금의 역할 거절, 허용 목록 밖 주소의 거절(6641·6642·6645), 중앙 셋의 켜고 끄기, 지운 노드의 끊김은 실제 OVN을 쓰는 시험(`crates/orbivisord/tests/sdn.rs`,
  `crates/orbivisord/tests/sdn_multinode.rs`)이 보며, 문서가 확인하지 못했다고 적은 잠금 흐름은 찾지 못해 `(실기 미확인)`을 붙이지 않았다.
- **받아들인 한계**(안내서의 "남는 것"과 "한계"가 적은 것): 잠근 뒤에도 NB는 모든 멤버 노드가 쓸 수 있고, SB의 `Port_Binding`·`MAC_Binding`·`FDB` 쓰기는 OVN이
  어느 chassis인지 보지 않는다. 인증서 폐기와 CA 바꾸기는 없다.
- **다루지 않는 것**:
  - 단일 중앙 재구성 중의 가용성 판정과 DB 교체 — `sdn-two-node`.
  - 중앙의 세우기·더하기·빼기·내쫓기, 자리(`pending`)와 `sdn_busy`의 공통 규칙, `sdn status`의 나머지 — `sdn-setup`
  - chassis 설치, 지운 노드의 SB chassis 행, NB에 쓰는 방식, `sdn_sync_failed`의 동기화 조건 — `sdn-chassis`
  - 자동 관리(`PUT /sdn/auto`)와 SDN 지우기 — `sdn-auto`
  - 이름만 비슷한 호스트 잠금 모드(`settings lockdown`)와 그 경보 — `lockdown`, 커널 lockdown과 호스트 방화벽 — `security-baseline`
  - VM의 필터 규칙 — `security-groups`, 그 집행 — `security-group-enforcement`, Task의 공통 규칙 — `tasks`, 클러스터 CA와 노드 인증서 — `cluster-membership`, 기능 표시 — `version-compat`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(대장 `Q-1399`): 켜기 Task가 끝까지 지켜보지 못한 표는 Raft 확인 없이 걸린다. 지금 동작 — Task가 도는 노드의 orbivisord가 다시 뜨면 Task는 실패로 끝나고 자리가 빈다.
    켜진 채 에이전트가 끝까지 가는 것은 설계 §18 스테이지 3이 적은 의도지만, 그 뒤 처음 표를 거는 중앙은 켜기 Task가 없어 Raft를 보지 않는다. 표를 걷었다는 기억도
    메모리에만 있어 다시 뜬 중앙은 걷었던 표를 다시 건다. 표 기다리기가 120초를 넘겨 Task가 경고와 함께 성공한 뒤에 처음 거는 중앙도 같다. `sdn-central-add`로
    막 선 중앙이 처음 거는 표와, 걷은 뒤 노드가 늘거나 줄어 글이 달라진 표도 Raft를 보지 않고 건다. 표가 Raft를 끊는 구성이면 정족수를 잃은 채 표가 남을 수 있다. 의심하는 까닭 — 안내서와 설계의 리뷰 2 I2는 orbivisord를 다시 띄워도 걷은 표를 다시 넣지 않는다고 하며
    실패한 Task가 잠금을 끄는 것을 근거로 드는데, 그 되돌리기는 Task 안에만 있다. 앵커 — `crates/orbivisor-api/src/tasks.rs::start`,
    `crates/orbivisor-api/src/tasks/sdn.rs::lockdown`, `crates/orbivisord/src/sdn.rs::firewall`.
  - 결함 의심: 클러스터를 떠난 노드에 허용 목록 표가 남는다. 지금 동작 — 떠날 때 에이전트는 chassis 구성만 지우고 표는 지우지 않는다. 표의 이름에 클러스터
    태그가 들어 다른 클러스터의 에이전트도 지우지 않으므로, 호스트를 다시 켜거나 손으로 지울 때까지 옛 집합 밖에서 오는 Geneve를 버린다.
    중앙은 먼저 빼야 떠날 수 있고(409 `sdn_central_on_node`) 뺀 뒤의 차례에 표가 chassis 몫만 남으므로, 6641~6645도 막히는 것은 그 차례가 돌기 전에 떠난
    때뿐이다. 다시 켜지 않은 채 다른 클러스터의 chassis가 되면 터널이 막힐 수 있다. 의심하는 까닭 — `SdnAgent::shutdown`의 주석은 남기는 것으로 꾸러미와 DB만
    든다. 앵커 — `crates/orbivisord/src/sdn.rs::shutdown`, `crates/orbivisor-driver/src/ovn/host.rs::unconfigure_chassis`,
    `crates/orbivisor-driver/src/ovn/lockdown.rs::remove_lockdown`.
  - 결함 의심: 인증서 고정을 켜기 전에 OVN 판을 읽지 못한 노드는 옛 CA 옮기기에서 OVN이 없는 노드로 센다. 지금 동작 — 판을 읽는 명령이 실패한 차례에는 `ovn_version`과 `ovn_tls`가 모두 빈 상태를
    알리고, 다른 노드는 `ovn_version`이 없는 노드를 빼고 단계를 정한다. 그래서 그 노드가 아직 옮기지 않았는데도 다른 노드가 다음 단계로 가고, 다른 OVN 노드가 그
    노드뿐이면 두 단계를 건너뛰어 곧바로 전용 CA만 믿는다. 그 노드가 판을 다시 읽고 서로의 상태가 알려질 때까지 서로 믿지 못할 수 있다(바꾼 인증서는 되돌리지
    않지만 그때 두 CA를 다시 함께 믿는다). 의심하는 까닭 — `ovn_tls_plan`의 주석은 알리지 않은 노드가 옮기기를 멈춰 세운다고 한다. 앵커 — `crates/orbivisord/src/sdn.rs::tick`,
    `crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls`, `crates/orbivisor-api/src/ovn_sync/mod.rs::ca_tls`. 고정을 켠 뒤에는 `crates/orbivisor-types/src/sdn.rs::ovn_tls_of`가 오류를 알린 노드도 기다린다.
  - 결함 의심: 로컬 OVS 설정을 읽지 못한 차례에 허용 목록이 걷힌다. 지금 동작 — 로컬 OVS에서 chassis 표시를 읽지 못하면 chassis가 아닌 것으로 보아, 중앙이 아닌
    노드는 표를 지우고 중앙은 UDP 6081 규칙이 없는 표로 바꾼다. 다시 읽을 때까지 그 노드의 Geneve는 출발 주소로 걸러지지 않는다. 중앙은 `firewall`이 계속 참이고,
    중앙이 아닌 노드는 다음 차례부터 표를 걸 노드에서 빠져 `sdn_sync_failed`도 참으로 남지 않는다. 의심하는 까닭 — 노드 목록을 읽지 못하면 표를 그대로 두고, 설계
    §10.3도 읽지 못하면 마지막 표를 둔다고 한다. 대장 `Q-1299`와 뿌리가 같다(같은 읽기 실패를 구성하지 않은 것으로 다룸. 읽는 자리는 상태와 표가 따로다). 앵커 —
    `crates/orbivisord/src/sdn.rs::tick`, `crates/orbivisord/src/sdn.rs::firewall`, `crates/orbivisor-driver/src/ovn/host.rs::external_ids`.
  - 결함 의심: 끄기에서 표를 지우지 못해도 아무 데도 보이지 않는다. 지금 동작 — 잠금이 꺼진 채 표 지우기가 실패하면 노드는 오류 대신 잠금 상태가 없다고 알리고, 끄기
    Task는 그것을 걷힌 것으로 세어 경고 없이 성공한다. 데몬 로그에만 남고, 남은 옛 표는 그 뒤 더한 노드의 주소를 막는다. 중앙과 chassis는 차례마다 다시 지우려 한다.
    의심하는 까닭 — Task에는 걷지 못한 노드와 오류를 적는 경고(`is not removed on`)가 있고 웹도 그 글을 옮기는데, 노드가 오류를 알리지 않아 그 까닭이 나올 수 없다.
    앵커 — `crates/orbivisord/src/sdn.rs::firewall`, `crates/orbivisor-api/src/tasks/sdn.rs::lockdown_steps`.
  - 결함 의심: 앞선 중앙이 표를 걸지 못한 동안 다시 뜬 뒤쪽 중앙은 남은 표를 고치지 않는다. 지금 동작 — orbivisord가 다시 뜨면 건 표의 기억이 비고, 목록에서 앞선
    중앙이 `firewall`을 참으로 알리지 않으면 기다리기만 하며 빠른 다시 셈하기도 돌지 않는다. 커널에 남은 표는 그대로라 그 사이 지운 노드의 주소를 계속 받고 새 노드의
    주소는 막는다. 두 중앙 모두 `firewall`이 거짓이라 `sdn_sync_failed`는 참이 된다. 의심하는 까닭 — 지운 노드를 곧바로 끊는 것이 이 표의 목적이고, 차례를 기다리는
    것은 표를 처음 걸 때 Raft를 지키려는 것이다. 앵커 — `crates/orbivisord/src/sdn.rs::firewall`, `crates/orbivisord/src/sdn.rs::quick_firewall`,
    `crates/orbivisord/src/sdn.rs::earlier_central_without_firewall`.
  - 결함 의심: 중앙이 붙은 상대를 읽지 못해도 미리 보기는 밖 상대가 없다고 답한다. 지금 동작 — 상대를 읽는 명령이 실패하면 빈 목록을 알리고 디버그 로그만 남긴다.
    아직 알리지 않은 중앙도 상대가 없는 것으로 센다. 그래서 `blocked`가 거짓이고 경고도 없이 켜지며, 6641·6642의 밖 상대는 알림 없이 끊긴다. Raft 쪽은 켜기 Task
    동안의 확인이 한 번 더 거른다. 의심하는 까닭 — 미리 확인은 끊길 상대를 먼저 찾으려는 것인데 모르는 것과 없는 것을 가르지 않는다. 앵커 —
    `crates/orbivisord/src/sdn.rs::tick`, `crates/orbivisor-types/src/sdn.rs::lockdown_outside`, `crates/orbivisor-api/src/sdn.rs::set_lockdown`.
  - 의문: macOS 노드가 리더면 잠긴 중앙에 붙지 못할 수 있다. NB 동기화는 노드의 종류를 보지 않고 리더에서 돌지만 멤버 집합은 macOS 노드를 뺀다. 이미 붙어 있으면 미리
    확인이 밖 상대로 잡고, 처음부터 잠근 채 세운 SDN에는 그 확인이 없다. 리눅스 노드와 섞인 클러스터에서 macOS 노드가 리더가 되는 조건은 확인하지 못했다.
    `crates/orbivisor-types/src/sdn.rs::allow_sets`, `crates/orbivisor-api/src/ovn_sync/mod.rs::run`.
  - 의문: SDN이 없거나 OVN을 지운 노드에는 옛 노드 신원 키 사본이 남는다. 에이전트가 사본을 보기 전에 돌아간다. 안내서는 SDN을 뗀 노드에서도 지운다고 하는데, chassis가
    아닌 노드만 뜻하는지 SDN이나 OVN이 없는 노드도 뜻하는지 정하지 못했다. `crates/orbivisord/src/sdn.rs::tick`.
- **전용 CA의 수명** — `Q-1408`은 고정으로 옮기기 전의 문제다. 옛 판과 함께 쓰는 20년짜리 전용 CA를 기한에 맞춰 교체하는 경로는 확인하지 못했다. 고정을 켜고 그 CA를 쓰는 OVN 노드가 없으면 클러스터에서 지운다. 근거는 `crates/orbivisor-pki/src/lib.rs::generate_ovn`, `crates/orbivisor-api/src/tasks/sdn.rs::keep_ovn_ca`, `crates/orbivisor-types/src/sdn.rs::ovn_ca_unused`다.
