# multi-link

> 기준 main `79184548` (2026-12-27) · 도메인 cluster · 계보 계획 49, 117, 171 · 안내서 `docs/guide/cluster.md#클러스터-통신-다중-링크`

## Purpose

다중 링크는 노드 사이 통신(Raft, 리스 갱신, 쓰기 전달, 관찰 노드의 따르기, 콘솔, 마이그레이션 준비)을 망 여럿으로 잇는다. 운영자가
노드 설정에 링크를 우선순위대로 적으면, 쓰던 망이 끊겨도 노드가 다음 링크로 넘어가 클러스터가 리더를 바꾸지 않고 이어지고, 우선 링크가
돌아오면 스스로 되돌아간다. 이미 도는 노드에 링크를 더하면 인증서와 멤버십이 새 링크에 맞춰진다.

## Requirements

### Requirement: 링크 목록은 설정의 차례를 따르고 없으면 `address` 하나다

노드는 설정 `cluster_addresses`의 호스트마다 `cluster_listen`의 포트를 붙인 것을 앞이 우선인 링크 목록으로 쓰고, 이 칸이 없거나 비면 `address`
하나를 링크로 써야 한다(SHALL).

#### Scenario: 링크를 적지 않았다

- **GIVEN** `address = "10.0.0.5"`이고 `cluster_listen`은 기본값이다
- **WHEN** `cluster_addresses`가 없거나 `[]`인 설정을 읽는다
- **THEN** 링크는 `10.0.0.5:8007` 하나다

#### Scenario: 링크 셋

- **GIVEN** `address = "node1.lan"`, `cluster_listen = "0.0.0.0:9007"`이다
- **WHEN** `cluster_addresses = ["10.1.0.5", "fd00::5", "10.0.0.5"]`를 읽는다
- **THEN** 링크는 `10.1.0.5:9007`, `[fd00::5]:9007`, `10.0.0.5:9007` 차례이고 우선 링크는 `10.1.0.5:9007`이다
- **AND** `address`가 목록에 없어도 받으며, API 주소는 `node1.lan:8006` 그대로다

#### Scenario: 상태 백업에서 되살린 노드

- **GIVEN** 되살릴 노드의 설정이 `cluster_addresses = ["10.0.0.9", "10.1.0.9"]`다
- **WHEN** `orbivisord restore-state`로 상태 백업에서 되살린다
- **THEN** 새 저장소의 멤버십은 그 노드 하나이고 링크는 백업에 있던 주소가 아니라 설정의 `10.0.0.9:8007`, `10.1.0.9:8007`이다

### Requirement: 쓸 수 없거나 겹치는 링크 호스트는 설정에서 거절한다

노드는 `cluster_addresses`에 포트가 붙은 값, 지정하지 않은 주소(`0.0.0.0`, `::`)나 멀티캐스트·브로드캐스트 주소, 호스트 이름 규칙에 어긋난 이름,
같은 호스트의 되풀이가 있으면 설정 읽기를 실패로 끝내야 한다(SHALL).

#### Scenario: 쓸 수 없는 값

- **WHEN** `10.0.0.5:8007`, `[::1]`, `0.0.0.0`, `::`, `224.0.0.1`, `node1.lan.`, `-a.lan`, 빈 문자열 가운데 하나를 적는다
- **THEN** 설정 검사가 실패한다

#### Scenario: 루프백 주소

- **WHEN** `["10.0.0.5", "node1-b.lan", "::1"]`을 적는다
- **THEN** 설정 검사를 통과한다(`::1`이나 `127.0.0.1` 같은 루프백 주소도 링크로 받는다)

#### Scenario: 다르게 적은 같은 호스트

- **WHEN** `["10.0.0.5", "::ffff:10.0.0.5"]`, `["fd00::5", "fd00:0::5"]`나 `["node1.lan", "NODE1.lan"]`을 적는다
- **THEN** `cluster_addresses must not repeat a host`로 실패한다(IPv4 매핑 IPv6는 IPv4로 바꾼 뒤 IP는 값으로, 이름은 대소문자 없이 견준다)

### Requirement: 링크가 여럿인데 한 주소만 들으면 경고한다

노드는 링크가 둘 이상인데 `cluster_listen`의 IP가 `0.0.0.0`이나 `::`가 아니면 시작할 때 로그로 경고하고 그대로 떠야 한다(SHALL).

#### Scenario: 한 주소로 듣는다

- **GIVEN** 링크가 셋이다
- **WHEN** `cluster_listen = "10.1.0.5:9007"`로 시작한다
- **THEN** `cluster_addresses has several links but cluster_listen (10.1.0.5:9007) listens on one address`로 시작하는 경고를 남긴다
- **AND** 설정 검사는 통과한다

### Requirement: 다시 시작할 때 CA 잠금에 따라 새 링크의 인증서를 준비한다

CA가 잠기지 않았고 현재 CA가 서명한 인증서를 쓰는 노드는 다시 시작할 때 인증서에 `address`, 링크 호스트, `localhost`, `127.0.0.1`, `::1` 가운데 빠진 이름이 있거나 만료까지 60일 미만이면, 노드 간 서버를 띄우기 전에
저장된 클러스터 CA로 같은 키에 빠진 이름을 더한 인증서를 서명해 저장해야 한다(SHALL).

#### Scenario: 링크를 더한 노드

- **GIVEN** 이름이 `127.0.0.1`, `localhost`, `::1`인 인증서로 돌던 노드다
- **WHEN** `cluster_addresses = ["127.0.0.2", "127.0.0.1"]`을 더해 다시 시작한다
- **THEN** 저장된 인증서의 이름은 `127.0.0.1`, `localhost`, `::1`, `127.0.0.2`이고 노드 id와 개인키는 그대로다
- **AND** 나갔다 다시 합류하지 않아도 된다

#### Scenario: 잠긴 CA에서 링크를 추가한다

- **GIVEN** CA 개인 키가 잠겨 있고 새 링크의 이름이 노드 인증서에 없다
- **WHEN** 노드를 다시 시작한다
- **THEN** 시작할 때 직접 서명하지 않는다. `CertKeeper`가 새 키로 서명을 요청하며 발급 전에는 새 링크를 알리지 않는다

#### Scenario: 교체 중 새 CA가 발급한 인증서

- **WHEN** 새 CA의 노드 인증서를 쓰는 노드에 링크를 추가하고 다시 시작한다
- **THEN** 현재 저장된 옛 CA로 다시 서명하지 않는다

#### Scenario: 이름이 다 있다

- **GIVEN** 만료까지 60일 이상 남았다
- **WHEN** 같은 설정으로 한 번 더 다시 시작한다
- **THEN** 인증서는 바뀌지 않는다

#### Scenario: 링크를 뺐다

- **WHEN** `cluster_addresses`에서 `127.0.0.2`를 빼고 다시 시작한다
- **THEN** 인증서는 바뀌지 않고 `127.0.0.2`가 이름에 남는다(이름은 더하기만 한다)

#### Scenario: 다시 서명하지 못한다

- **GIVEN** 저장소에 클러스터 CA가 아직 없거나 서명·저장이 실패한다
- **WHEN** 노드가 다시 시작한다
- **THEN** 경고를 남기고 옛 인증서로 뜬다

### Requirement: 인증서에 이름이 있는 링크만 클러스터에 알린다

노드는 등록할 때와 60초마다의 갱신에서 설정의 링크 가운데 호스트가 지금 노드 인증서의 이름에 있는 것만 `status.cluster_addresses`에 적어야
한다(SHALL).

#### Scenario: 이름이 빠진 링크

- **GIVEN** 인증서의 이름이 `10.0.0.1`과 `fd00:0::1`뿐이다
- **WHEN** 링크 `fd00::1`, `10.1.0.1`, `10.0.0.1`로 등록한다
- **THEN** `status.cluster_addresses`는 `[fd00::1]:8007`, `10.0.0.1:8007`이다
- **AND** `the node certificate does not name these cluster links; not announcing them` 경고를 남기고, 빠진 링크가 바뀔 때까지 되풀이하지 않는다

#### Scenario: 갱신이 되살린다

- **GIVEN** 옛 판 리더가 상태를 다시 써 `status.cluster_addresses`가 비었다
- **WHEN** 다음 갱신이 돈다
- **THEN** 인증서에 이름이 있는 링크로 돌아온다

#### Scenario: 인증서를 읽지 못한다

- **WHEN** 노드 인증서가 없거나 읽을 수 없는 채 등록한다
- **THEN** 설정의 링크를 모두 적는다

### Requirement: 모든 노드가 `multi-link`를 알릴 때만 링크를 맞춘다

리더는 위트니스와 관찰 노드를 포함한 클러스터의 모든 노드가 Node 기록에 기능 `multi-link`를 적었을 때만 멤버십과 관찰 노드 목록의 링크를 고쳐야
한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** 노드 3이 `multi-link`를 알리지 않고, 노드 1은 링크 둘을 알린다
- **WHEN** 리더의 관리가 돈다
- **THEN** 멤버십에서 노드 1의 링크는 하나 그대로다

#### Scenario: 업그레이드가 끝났다

- **WHEN** 노드 3도 `multi-link`를 알린다
- **THEN** 리더가 멤버십에서 노드 1의 링크를 둘로 고친다

#### Scenario: Node 기록이 없는 멤버

- **GIVEN** 관찰 노드 4의 Node 기록이 없다
- **WHEN** 리더의 관리가 돈다
- **THEN** 아무 노드의 링크도 고치지 않는다

### Requirement: 리더는 노드가 알린 링크로 한 번에 한 노드씩 고친다

리더는 1초마다, 먼저 할 멤버십 변경(투표 멤버의 승격·강등·교체, learner와 관찰 노드 사이의 이동, 끊긴 변경의 마무리)이 없고 자기를 포함한 투표 멤버의 과반이
최근 3초 안에 리스를 갱신했으면, `status.cluster_addresses`가 지금 링크와 다른 노드 하나를 노드 id 차례로 골라 그 노드의 링크를 알린 목록으로 바꿔야 한다(SHALL).

#### Scenario: 세 노드가 링크를 더했다

- **GIVEN** 세 투표 멤버의 링크가 하나씩이다
- **WHEN** 세 노드가 모두 링크 둘을 알린다
- **THEN** 멤버십의 세 노드가 차례로 링크 둘이 되고, 투표 멤버는 바뀌지 않는다
- **AND** 그 뒤 모든 노드 사이의 우선 링크를 끊어도 팔로워의 쓰기가 된다

#### Scenario: 우선 링크를 바꿨다

- **WHEN** 노드 3이 링크의 차례를 뒤집어 알린다
- **THEN** 멤버십에서 노드 3의 클러스터 주소(첫 링크)도 바뀐다

#### Scenario: 주소를 바꾸고 링크를 줄였다

- **GIVEN** 멤버십에서 노드 1의 링크가 `a1`, `b1`이다
- **WHEN** 노드 1이 다시 시작해 링크 `c1` 하나만 알린다
- **THEN** 멤버십에서 노드 1의 링크는 `c1` 하나가 된다(`address`나 `cluster_listen`의 포트를 바꾼 노드도 이렇게 따라간다)

#### Scenario: 다른 멤버십 변경이 먼저다

- **GIVEN** 건강한 대기 learner가 셋이라 하나를 관찰 노드로 내릴 차례이고, 노드 하나가 링크를 더했다
- **WHEN** 리더의 관리가 한 번 돈다
- **THEN** 그 회차에는 관찰 노드로 내리는 일만 하고, 링크는 먼저 할 멤버십 변경이 없는 뒤의 회차에 고친다

#### Scenario: 옛 리더가 링크를 떨어뜨렸다

- **GIVEN** 노드 2의 멤버십 값이 링크 하나로 다시 쓰였다
- **WHEN** 노드 2가 여전히 링크 둘을 알린다
- **THEN** 리더가 링크 둘로 되돌린다

#### Scenario: 알린 링크가 없다

- **GIVEN** `status.cluster_addresses`가 비었다(등록 전이거나 옛 기록)
- **WHEN** 리더의 관리가 돈다
- **THEN** 그 노드의 링크를 그대로 둔다

### Requirement: 다른 노드의 링크로는 고치지 않는다

리더는 노드가 알린 링크에 다른 노드가 지금 쓰는 링크가 들어 있으면 그 노드의 링크를 고치지 않고 건너뛰어야 한다(SHALL).

#### Scenario: 주소를 잘못 적었다

- **GIVEN** 노드 2의 링크가 `[fd00::2]:8007`이고, 노드 1이 `10.0.0.1:8007`과 `[fd00:0::2]:8007`을 알린다
- **WHEN** 리더의 관리가 돈다
- **THEN** 노드 1은 그대로 두고, 링크를 더한 노드 3은 고친다
- **AND** `not updating the cluster links of a node: they include a link of another node` 경고를 처음 볼 때 한 번 남긴다

### Requirement: 관찰 노드의 링크는 클러스터 정보에 둔다

리더는 링크가 둘 이상인 관찰 노드의 링크 목록을 클러스터 정보의 `observer_links`에 쓰고, 그 노드를 learner로 되돌릴 때 그 목록을 멤버십에 넣어야
한다(SHALL).

#### Scenario: 관찰 노드가 링크를 더했다

- **GIVEN** 관찰 노드 4의 링크가 `n4-a` 하나다
- **WHEN** 노드 4가 `n4-a`, `n4-b`를 알린다
- **THEN** `observer_links`에 두 링크가 있고 `observers`의 주소는 `n4-a`다
- **AND** 모든 노드가 노드 4의 두 링크를 안다

#### Scenario: learner로 돌아온다

- **WHEN** 리더가 노드 4를 learner로 되돌린다
- **THEN** 멤버십의 노드 4는 링크 둘이고, `observers`와 `observer_links`에서 노드 4가 빠진다

#### Scenario: 링크가 둘인 learner를 내린다

- **GIVEN** 멤버십에서 learner 5의 링크가 `n5-a`, `n5-b`다
- **WHEN** 리더가 노드 5를 관찰 노드로 내린다
- **THEN** `observers`의 주소는 `n5-a`이고 `observer_links`에 두 링크가 있다

#### Scenario: 관찰 노드를 클러스터에서 뺀다

- **WHEN** 링크가 둘인 관찰 노드 4를 클러스터에서 뺀다
- **THEN** `observers`와 `observer_links`에서 함께 빠진다

### Requirement: 링크가 하나인 노드는 옛 형식 그대로 저장한다

노드는 멤버십의 노드 값을 링크가 하나면 `addr`만으로, 둘 이상이면 첫 링크를 담은 `addr`와 모든 링크를 담은 `addrs`로 써야 한다(SHALL).

#### Scenario: 링크 하나

- **WHEN** 링크가 `a:8007` 하나인 노드 값을 쓴다
- **THEN** `{"addr":"a:8007"}`이고, 다중 링크 전에 쓴 로그·저장된 멤버십도 그대로 읽는다

#### Scenario: 링크 둘을 옛 노드가 읽는다

- **GIVEN** 노드 값이 `{"addr":"a","addrs":["a","b"]}`다
- **WHEN** 다중 링크를 모르는 노드가 읽는다
- **THEN** 첫 링크 `a` 하나로 읽는다

### Requirement: 노드 사이 호출은 적용된 멤버십의 링크 목록을 함께 쓴다

노드는 클러스터 저장소를 연 뒤 다른 노드로 보내는 모든 호출의 링크 목록을 자기에게 적용된 멤버십과 관찰 노드 목록에서 찾고, 그 둘이 바뀌면 따라 바꿔야
한다(SHALL).

#### Scenario: 멤버십이 바뀐다

- **WHEN** 리더가 노드 2의 링크를 둘로 고친 멤버십이 적용된다
- **THEN** 모든 노드가 노드 2의 첫 링크로 두 링크를 찾는다

#### Scenario: 다시 켠 노드

- **GIVEN** 클러스터 정보에 관찰 노드 `node-9`의 링크 `node-9`, `node-9b`가 있다
- **WHEN** 노드를 껐다 켠다
- **THEN** 저장소에서 읽어 `node-9`의 두 링크를 바로 안다

#### Scenario: 링크 목록이 바뀐 노드

- **GIVEN** 노드의 우선 링크가 끊겨 둘째 링크를 쓰고 있다
- **WHEN** 그 노드의 링크 목록이 바뀐다
- **THEN** 새 목록의 첫 링크부터 다시 고른다

#### Scenario: 저장소를 여는 동안의 Raft

- **GIVEN** 켜지는 노드가 아직 이 목록을 붙이지 않았고, 멤버십에서 상대의 링크는 닫힌 포트와 살아 있는 주소 둘이다
- **WHEN** 상대에게 Raft 투표 요청을 보낸다
- **THEN** 멤버십에 적힌 두 링크로 시도해 둘째 링크로 답을 받는다

### Requirement: 연결하지 못하면 곧바로 다음 링크로 넘어간다

노드는 지금 링크로 보낸 호출이 연결 실패로 끝나면 바로 그 상대 노드의 다음 링크를 쓰고, 마지막 링크 다음에는 첫 링크로 돌아가며 시도해야
한다(SHALL).

#### Scenario: 듣는 곳이 없는 우선 링크

- **GIVEN** 노드의 첫 링크는 닫힌 포트이고 둘째 링크는 살아 있다
- **WHEN** 그 노드에 ping을 보낸다
- **THEN** 둘째 링크로 답을 받고, 뒤의 리더 요청·따르기·Raft 호출도 둘째 링크로 간다

#### Scenario: 답이 없는 주소

- **GIVEN** 첫 링크의 주소가 연결 요청에 답하지 않는다
- **WHEN** 쓰기를 리더에 전달한다
- **THEN** 2초 안에 연결 실패로 보고, 3초인 전달 시도 하나 안에서 둘째 링크로 성공한다

#### Scenario: 세 링크가 모두 끊겼다

- **GIVEN** 링크가 `a`, `b`, `c`다
- **WHEN** 차례로 연결에 실패한다
- **THEN** `b`, `c`, `a` 차례로 옮겨 간다

#### Scenario: 주소로 쓸 수 없는 링크

- **WHEN** 첫 링크가 주소 꼴이 아니다
- **THEN** 연결 실패로 세어 둘째 링크로 보낸다

#### Scenario: 넘어간 노드를 다시 켰다

- **GIVEN** 노드가 상대의 둘째 링크를 쓰고 있다
- **WHEN** 그 노드를 껐다 켠다
- **THEN** 상대의 우선 링크부터 다시 시도한다(지금 쓰는 링크는 저장하지 않는다)

### Requirement: 답이 늦은 링크는 연속 두 번이나 400 ms 뒤에 버린다

노드는 짧은 호출이 제한 시간을 넘기면, 지금 링크에서 연속 두 번째이거나 그 링크의 마지막 성공(없으면 그 링크로 넘어온 때)에서 400 ms가 지났을 때만
다음 링크로 넘어가야 한다(SHALL).

#### Scenario: 하트비트 하나가 늦었다

- **GIVEN** 300 ms 전에 성공한 링크다
- **WHEN** 호출 하나가 제한 시간을 넘긴다
- **THEN** 그 링크에 머물고, 다음 호출이 성공하면 처음부터 다시 센다

#### Scenario: 조용히 죽은 링크

- **GIVEN** 200 ms마다 보내는 하트비트가 200 ms에 끊긴다
- **WHEN** 링크가 답 없이 죽는다
- **THEN** 마지막 성공에서 800 ms가 되기 전에 다음 링크로 보내, 선거 제한 시간의 최솟값 1초에 걸리지 않는다

#### Scenario: 연속 두 번

- **WHEN** 200 ms 제한의 ping이 답 없는 링크에서 거듭 제한 시간을 넘긴다
- **THEN** 1초 안에 둘째 링크를 쓴다

### Requirement: 제어 채널은 응답 없는 연결을 약 5초 안에 버린다

노드는 다른 노드와의 제어 채널(Raft, 리스 갱신, 쓰기 전달, ping, 따르기) 연결에 2초마다 HTTP/2 keepalive ping을 보내고, 3초 안에 답이 없으면 그 연결을 끊어야
한다(SHALL).

#### Scenario: 패킷을 버리는 짧은 끊김

- **GIVEN** 링크가 하나인 두 노드 사이의 망이 연결을 끊지 않은 채 패킷만 버린다
- **WHEN** 끊김이 5초를 넘긴다
- **THEN** 끊긴 동안 옛 연결을 버리고, 망이 돌아오면 TCP의 재전송을 기다리지 않고 새 연결로 잇는다

#### Scenario: 대량 채널

- **WHEN** 콘솔, 마이그레이션·복제 준비, 자료 읽기가 쓰는 대량 채널의 연결이 답하지 않는다
- **THEN** 10초마다 보내는 ping에 20초 동안 답이 없을 때 끊는다

### Requirement: 제한 시간 초과를 링크 실패로 세는 것은 짧은 호출뿐이다

노드는 Raft 호출, ping, 넘겨받기 자리 묻기, 리스·VIP 리스 갱신, 따르기 열기의 제한 시간 초과만 링크 실패로 세고, 쓰기 전달과 승격 요청, 대량
채널의 호출은 연결 실패만 세어야 한다(SHALL).

#### Scenario: 리스 갱신

- **GIVEN** 링크가 둘이고 HA 프로필을 적지 않아 `fast`(강제 차단 10초)인 노드가 1초마다 HA 리스를 갱신하고, 우선 링크는 연결은 받고 답하지 않는다
- **WHEN** 리스를 갱신한다
- **THEN** 갱신 하나의 제한인 2초(간격의 두 배)에 실패해 링크 실패로 세고, 다음 갱신은 둘째 링크로 간다
- **AND** 부르는 쪽이 더 오래 기다리면(`safe`는 4초) 3초에 링크 실패로 센다

#### Scenario: 부른 쪽이 먼저 버린 호출

- **WHEN** 200 ms 안에 답이 없어 Raft가 하트비트를 버린다
- **THEN** 제한 시간 초과로 센다
- **AND** 쓰기 전달이나 대량 채널의 호출을 부른 쪽이 버린 것은 세지 않는다

#### Scenario: 오래 걸리는 승격 요청

- **WHEN** 새 투표 멤버의 따라잡기를 기다리는 요청이 제한 시간을 넘긴다
- **THEN** 링크를 바꾸지 않는다

#### Scenario: 처리 중의 오류

- **WHEN** 호출이 gRPC `Unknown`이나 `Internal`로 끝난다
- **THEN** 링크의 성공으로도 실패로도 세지 않는다

#### Scenario: 상대가 요청을 거절했다

- **WHEN** 상대가 멤버가 아니라는 `PermissionDenied`나 모르는 호출이라는 `Unimplemented`로 답한다
- **THEN** 상대가 답했으므로 링크의 성공으로 센다

### Requirement: 보내지 않은 것이 확실한 호출만 다른 링크로 다시 보낸다

노드는 gRPC 호출 하나 안에서, 연결하지 못했거나 다른 노드가 처리하지 않고 거절한 것만 새로 고른 링크로 한 번 더 보내고, 상대가 받았을 수 있는 것은 다시
보내지 않아야 한다(SHALL).

#### Scenario: 연결하지 못한 대량 호출

- **GIVEN** 우선 링크가 닫힌 포트다
- **WHEN** 다른 노드의 지표를 읽는다
- **THEN** 같은 호출이 둘째 링크로 성공한다

#### Scenario: 보낸 뒤 연결이 끊긴 쓰기

- **GIVEN** 상대가 쓰기를 받았지만 답이 오지 않는다
- **WHEN** 연결이 keepalive 만료로 끊긴다
- **THEN** 그 gRPC 호출은 실패하고 둘째 링크로 다시 보내지 않는다
- **AND** 다음 호출은 둘째 링크로 간다

#### Scenario: 답이 없는 쓰기 전달의 새 시도

- **GIVEN** 리더가 아닌 노드가 쓰기를 리더에 전달했다
- **WHEN** 시도 하나가 3초 안에 답을 받지 못하거나 연결 실패로 끝난다
- **THEN** 50 ms 뒤 새 호출로 다시 전달하고(그때 지금 쓰는 링크로 간다), 쓰기 제한 시간 10초가 지나면 그만둔다

#### Scenario: 상대가 내려가는 중이다

- **WHEN** 상대가 `Unavailable`과 `this node is shutting down`으로 답한다
- **THEN** 그 호출은 다시 보내지 않고 실패하며, 연결 실패로 세어 다음 호출은 다음 링크로 간다

#### Scenario: 콘솔과 옮기기 통로

- **WHEN** 연결하지 못한 링크로 콘솔이나 클러스터 사이 옮기기 통로를 연다
- **THEN** 그 열기는 실패하고(요청 스트림은 한 번만 보낼 수 있다), 다음 열기가 다음 링크로 간다

### Requirement: 우선 링크는 30초마다 짧은 호출 하나로 시험한다

노드는 우선 링크가 아닌 링크를 쓰는 동안, 넘어온 때나 마지막 시험에서 30초가 지날 때마다 짧은 호출 하나만 우선 링크로 보내고, 성공하면 우선 링크로
돌아가야 한다(SHALL).

#### Scenario: 우선 링크가 돌아왔다

- **GIVEN** 둘째 링크를 쓴 지 30초가 지났고 우선 링크가 살아났다
- **WHEN** 다음 짧은 호출을 보낸다
- **THEN** 우선 링크로 가고, 성공하면 뒤의 호출도 우선 링크를 쓴다

#### Scenario: 아직 끊겨 있다

- **WHEN** 시험 호출이 실패한다
- **THEN** 둘째 링크에 머물고 30초를 다시 잰다
- **AND** 시험하는 동안 다른 호출은 둘째 링크로 간다

#### Scenario: 시험의 결과를 알 수 없다

- **GIVEN** 시험 호출이 링크의 성공으로도 실패로도 세지 않는 `Unknown`이나 `Internal`로 끝났다
- **WHEN** 시험을 보낸 때에서 30초가 지난다
- **THEN** 다음 짧은 호출로 다시 시험한다

### Requirement: 크거나 긴 호출은 늘 지금 쓰는 링크로 간다

노드는 콘솔, 마이그레이션·복제 준비, 다른 노드의 자료 읽기, 쓰기 전달을 우선 링크의 시험에 쓰지 않고 지금 쓰는 링크로 보내야 한다(SHALL).

#### Scenario: 답 없는 우선 링크

- **GIVEN** 둘째 링크를 쓰고 있고, 재시도 간격이 지났으며, 우선 링크는 연결을 받고 답하지 않는다
- **WHEN** 다른 노드의 지표를 읽는다
- **THEN** 둘째 링크로 곧바로 답을 받는다

### Requirement: 넘어가기 전에 보낸 호출의 늦은 결과는 링크를 바꾸지 않는다

노드는 지금 링크로 넘어오거나 마지막 시험을 보내기 전에 우선 링크로 보낸 호출의 늦은 성공으로 우선 링크에 돌아가지 않고, 이미 떠난 링크의 늦은
실패로 지금 링크를 버리지 않아야 한다(SHALL).

#### Scenario: 늦은 성공

- **GIVEN** 우선 링크 `a`가 끊겨 `b`로 넘어갔다
- **WHEN** 넘어가기 전에 `a`로 보낸 호출이 뒤늦게 성공한다
- **THEN** `b`에 머물고, 30초 뒤 시험 호출이 성공해야 `a`로 돌아간다

#### Scenario: 늦은 실패

- **WHEN** 넘어가기 전에 `a`로 보낸 다른 호출이 연결 실패로 끝난다
- **THEN** `b`를 버리지 않는다

### Requirement: 다른 노드에 잘못 닿은 호출은 처리하지 않는다

노드는 호출의 메타데이터 `orbivisor-target`에 적힌 노드 id가 자기 id가 아니면 처리하지 않고 gRPC `PermissionDenied`로 거절하며 자기 id를 실어
답해야 한다(SHALL).

#### Scenario: 노드 A의 첫 링크가 B의 주소다

- **GIVEN** A의 링크가 `[B의 주소, A의 주소]`다
- **WHEN** A로 가는 리스 갱신, ping, 지표 읽기, Raft 투표 요청을 보낸다
- **THEN** B는 거절하고, 보내는 노드는 그것을 연결 실패로 세어 A의 둘째 링크로 다시 보내 성공한다

#### Scenario: 링크가 그것 하나다

- **WHEN** A의 링크가 B의 주소 하나뿐이다
- **THEN** 호출은 `wrong node`가 든 오류로 실패한다

#### Scenario: 대상을 싣지 않은 호출

- **WHEN** 옛 판의 노드가 `orbivisor-target` 없이 부른다
- **THEN** 대상을 견주지 않고 멤버인지만 본다

### Requirement: 우선 링크가 모두 끊겨도 리더와 쓰기가 이어진다

클러스터는 모든 노드 사이의 우선 링크가 끊겨도 둘째 링크가 살아 있으면 리더와 임기를 그대로 두고 쓰기 전달, 리스 갱신, 관찰 노드의 따르기를 이어야
한다(SHALL).

#### Scenario: 도는 중에 끊긴다

- **GIVEN** 투표 멤버 셋과 관찰 노드 하나가 링크 둘씩으로 돈다
- **WHEN** 모든 노드 사이의 우선 링크를 끊는다
- **THEN** 2초 뒤에도 리더와 임기가 같고, 팔로워와 관찰 노드의 쓰기와 리스 갱신이 된다
- **AND** 관찰 노드는 둘째 링크로 다시 붙어 새 쓰기를 받는다

#### Scenario: 끊긴 채 리더가 죽는다

- **WHEN** 우선 링크가 끊긴 채 리더가 죽는다
- **THEN** 남은 둘이 둘째 링크로 새 리더를 뽑고 쓰기를 받는다

#### Scenario: 처음부터 우선 링크가 죽어 있다

- **GIVEN** 세 노드의 `cluster_addresses`가 `["127.0.0.2", "127.0.0.1"]`이고 `127.0.0.2`에서는 아무도 듣지 않는다
- **WHEN** 클러스터를 만들고 두 노드가 합류한다
- **THEN** 셋 다 투표 멤버로 온라인이 되고 `GET /cluster`의 멤버마다 두 링크가 있다

### Requirement: 복제는 준비 요청이 닿은 링크로 디스크를 보낸다

원본 노드는 노드 사이 복제에서 대상 노드가 받을 준비를 마친 뒤 그 노드에 지금 쓰는 링크의 호스트로 디스크를 보내야 한다(SHALL).

#### Scenario: 대상의 우선 링크가 끊겼다

- **GIVEN** 대상 노드의 링크가 `10.0.0.12`, `10.1.0.12`이고 우선 링크가 끊겼다
- **WHEN** 준비 요청이 둘째 링크로 닿는다
- **THEN** 디스크를 `10.1.0.12`로 보낸다

### Requirement: 넘어가기와 돌아오기는 로그로 남긴다

노드는 지금 링크가 실패해 다음 링크로 넘어갈 때 경고 로그 `cluster link failed; switching to the next link`를, 우선 링크로 보낸 호출이 성공해 돌아갈 때
정보 로그 `back to the preferred cluster link`를 남겨야 한다(SHALL).

#### Scenario: 우선 링크가 끊겼다 돌아온다

- **WHEN** 링크가 `10.0.0.12:8007`에서 `10.1.0.12:8007`로 넘어갔다가 돌아온다
- **THEN** 경고에 `from`, `to`와 실패한 까닭(`Connect`나 `Timeout`)이 있고, 돌아올 때 정보 로그가 하나 있다

#### Scenario: 마지막 링크가 실패해 첫 링크로 간다

- **GIVEN** 링크가 둘이고 둘째 링크를 쓰고 있다
- **WHEN** 둘째 링크가 실패해 첫 링크로 넘어간다
- **THEN** 정보 로그가 아니라 경고 로그를 남긴다

### Requirement: 클러스터 보기와 웹은 링크를 우선 차례로 보인다

API는 `GET /cluster`의 멤버마다 모든 링크를 우선 차례로 `cluster_addresses`에 담고 그 첫 것을 `cluster_address`로 답하며, 웹 노드 목록은 우선 링크
아래에 나머지 링크를 보여야 한다(SHALL).

#### Scenario: 링크가 둘인 멤버

- **GIVEN** 멤버의 링크가 `10.0.0.7:8007`, `10.1.0.7:8007`이다
- **WHEN** `GET /cluster`를 부른다
- **THEN** `cluster_address`는 `10.0.0.7:8007`이고 `cluster_addresses`는 두 링크다

#### Scenario: 웹 노드 목록

- **WHEN** `/nodes`의 클러스터 주소 열을 본다
- **THEN** 링크가 둘인 노드는 `node-a:8007` 아래에 `10.1.0.11:8007`이 보이고, 하나인 노드는 하나만 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 링크 목록은 설정의 차례를 따르고 없으면 `address` 하나다 | `crates/orbivisord/src/config.rs::cluster_links` `crates/orbivisord/src/config.rs::cluster_hosts` `crates/orbivisord/src/restore_state.rs::prepare` `crates/orbivisor-cluster/src/restore.rs::restore_fresh` | `crates/orbivisord/src/config.rs::cluster_links_default_to_the_address_and_keep_their_order` | 시험 |
| 쓸 수 없거나 겹치는 링크 호스트는 설정에서 거절한다 | `crates/orbivisord/src/config.rs::validate` `crates/orbivisor-types/src/host.rs::valid_host` `crates/orbivisor-types/src/host.rs::same_host` | `crates/orbivisord/src/config.rs::validates_cluster_addresses` | 시험 |
| 링크가 여럿인데 한 주소만 들으면 경고한다 | `crates/orbivisord/src/config.rs::links_warning` `crates/orbivisord/src/main.rs::run` | `crates/orbivisord/src/config.rs::cluster_links_default_to_the_address_and_keep_their_order` | 시험 |
| 다시 시작할 때 CA 잠금에 따라 새 링크의 인증서를 준비한다 | `crates/orbivisord/src/member.rs::resign_node_cert` `crates/orbivisord/src/config.rs::cert_names` `crates/orbivisor-pki/src/lib.rs::csr_for_key` `crates/orbivisor-api/src/cert_keeper.rs::wants` `crates/orbivisor-api/src/cert_keeper.rs::reason` `crates/orbivisor-pki/src/lib.rs::needs_renewal` | `crates/orbivisord/src/member.rs::a_restart_with_new_links_signs_the_node_cert_again` `crates/orbivisord/tests/cluster.rs::adding_links_and_restarting_updates_the_certificate_and_the_membership` | 시험 |
| 인증서에 이름이 있는 링크만 클러스터에 알린다 | `crates/orbivisord/src/bootstrap.rs::announced_links` `crates/orbivisord/src/bootstrap.rs::newly_missing` `crates/orbivisord/src/bootstrap.rs::refresh_features` | `crates/orbivisord/src/bootstrap.rs::registration_announces_only_links_named_in_the_certificate` `crates/orbivisord/src/bootstrap.rs::refresh_restores_only_links_named_in_the_certificate` `crates/orbivisord/src/bootstrap.rs::refresh_restores_features_erased_by_an_old_leader` `crates/orbivisord/src/bootstrap.rs::registration_records_the_cluster_links` | 시험 |
| 모든 노드가 `multi-link`를 알릴 때만 링크를 맞춘다 | `crates/orbivisor-cluster/src/voters.rs::link_fix` `crates/orbivisor-cluster/src/voters.rs::MULTI_LINK` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-cluster/tests/links.rs::links_wait_until_every_node_knows_the_feature` `crates/orbivisor-cluster/src/voters.rs::link_fix_picks_one_node_at_a_time` | 시험 |
| 리더는 노드가 알린 링크로 한 번에 한 노드씩 고친다 | `crates/orbivisor-cluster/src/voters.rs::tick` `crates/orbivisor-cluster/src/voters.rs::plan` `crates/orbivisor-cluster/src/voters.rs::fix_listed` `crates/orbivisor-cluster/src/voters.rs::alive_majority` `crates/orbivisor-cluster/src/voters.rs::link_fix` `crates/orbivisor-cluster/src/voters.rs::sync_links` | `crates/orbivisor-cluster/tests/links.rs::the_leader_adopts_the_links_the_nodes_report` `crates/orbivisor-cluster/src/voters.rs::link_fix_picks_one_node_at_a_time` | 시험 |
| 다른 노드의 링크로는 고치지 않는다 | `crates/orbivisor-cluster/src/voters.rs::link_clashes` `crates/orbivisor-cluster/src/voters.rs::clash` `crates/orbivisor-types/src/host.rs::same_link` | `crates/orbivisor-cluster/src/voters.rs::link_fix_skips_links_of_other_nodes` | 시험 |
| 관찰 노드의 링크는 클러스터 정보에 둔다 | `crates/orbivisor-cluster/src/voters.rs::write_observers` `crates/orbivisor-cluster/src/voters.rs::return_observer` `crates/orbivisor-cluster/src/leader.rs::unlist_observer` `crates/orbivisor-cluster/src/cluster.rs::observer_nodes` | `crates/orbivisor-cluster/tests/links.rs::observer_links_live_in_the_cluster_info` | 시험 |
| 링크가 하나인 노드는 옛 형식 그대로 저장한다 | `crates/orbivisor-cluster/src/types.rs::OrbNode` | `crates/orbivisor-cluster/src/types.rs::orb_node_storage_format` `crates/orbivisor-cluster/src/types.rs::basic_node_membership_formats_still_read` | 시험 |
| 노드 사이 호출은 적용된 멤버십의 링크 목록을 함께 쓴다 | `crates/orbivisor-cluster/src/links.rs::LinkBook` `crates/orbivisor-cluster/src/cluster.rs::track_observers` `crates/orbivisor-cluster/src/cluster.rs::fill_book` `crates/orbivisor-peer/src/client.rs::node_links` `crates/orbivisor-peer/src/client.rs::GrpcConnection` | `crates/orbivisor-cluster/tests/links.rs::the_leader_adopts_the_links_the_nodes_report` `crates/orbivisor-cluster/tests/single_node.rs::members_include_the_observers_in_the_cluster_info` `crates/orbivisor-cluster/src/links.rs::new_links_start_over` `crates/orbivisor-peer/tests/grpc.rs::calls_fail_over_to_the_second_link` | 시험 |
| 연결하지 못하면 곧바로 다음 링크로 넘어간다 | `crates/orbivisor-cluster/src/links.rs::failed` `crates/orbivisor-cluster/src/links.rs::LinkState` `crates/orbivisor-peer/src/client.rs::finish` `crates/orbivisor-peer/src/client.rs::CONNECT_TIMEOUT` | `crates/orbivisor-cluster/src/links.rs::a_connect_failure_switches_at_once_and_all_failing_rotates` `crates/orbivisor-peer/tests/grpc.rs::calls_fail_over_to_the_second_link` `crates/orbivisor-peer/tests/grpc.rs::a_forwarded_write_fails_over_from_a_link_that_never_connects` `crates/orbivisor-peer/tests/grpc.rs::a_link_that_is_not_an_address_is_skipped` | 시험 (실기 미확인) |
| 답이 늦은 링크는 연속 두 번이나 400 ms 뒤에 버린다 | `crates/orbivisor-cluster/src/links.rs::failed` `crates/orbivisor-cluster/src/links.rs::LINK_DEAD_AFTER` `crates/orbivisor-cluster/src/links.rs::TIMEOUTS_TO_SWITCH` | `crates/orbivisor-cluster/src/links.rs::a_timeout_switches_after_two_in_a_row_or_400_ms_after_the_last_success` `crates/orbivisor-cluster/src/links.rs::a_silent_link_is_left_before_an_election` `crates/orbivisor-peer/tests/grpc.rs::short_calls_leave_a_silent_link_within_a_second` | 시험 (실기 미확인) |
| 제어 채널은 응답 없는 연결을 약 5초 안에 버린다 | `crates/orbivisor-peer/src/client.rs::keepalive` `crates/orbivisor-peer/src/client.rs::channel` `crates/orbivisor-peer/src/lib.rs::CONTROL_KEEPALIVE_INTERVAL` `crates/orbivisor-peer/src/lib.rs::CONTROL_KEEPALIVE_TIMEOUT` | — | 코드 |
| 제한 시간 초과를 링크 실패로 세는 것은 짧은 호출뿐이다 | `crates/orbivisor-peer/src/client.rs::Counts` `crates/orbivisor-peer/src/client.rs::Attempt` `crates/orbivisor-peer/src/client.rs::finish` `crates/orbivisor-peer/src/client.rs::leader_request_to` `crates/orbivisor-peer/src/client.rs::LEASE_RPC_TIMEOUT` `crates/orbivisor-reconciler/src/ha.rs::renew_loop` `crates/orbivisord/src/config.rs::renew_interval` | — | 코드 (실기 미확인) |
| 보내지 않은 것이 확실한 호출만 다른 링크로 다시 보낸다 | `crates/orbivisor-peer/src/client.rs::not_sent` `crates/orbivisor-peer/src/client.rs::send` `crates/orbivisor-peer/src/client.rs::console` `crates/orbivisor-peer/src/client.rs::fleet_tunnel` `crates/orbivisor-cluster/src/cluster.rs::request_within` | `crates/orbivisor-peer/tests/grpc.rs::a_sent_write_that_loses_its_connection_is_not_sent_again` `crates/orbivisor-peer/tests/grpc.rs::bulk_calls_retry_on_the_next_link_and_never_try_the_preferred_one` `crates/orbivisor-cluster/tests/three_nodes.rs::hung_forward_is_retried_before_the_write_timeout` | 시험 (실기 미확인) |
| 우선 링크는 30초마다 짧은 호출 하나로 시험한다 | `crates/orbivisor-cluster/src/links.rs::choose` `crates/orbivisor-cluster/src/links.rs::ok` `crates/orbivisor-cluster/src/links.rs::LINK_RETRY` `crates/orbivisor-peer/src/client.rs::pick` | `crates/orbivisor-cluster/src/links.rs::one_call_tries_the_preferred_link_after_the_retry_interval` `crates/orbivisor-peer/tests/grpc.rs::a_silent_link_times_out_and_the_preferred_link_comes_back` | 시험 (실기 미확인) |
| 크거나 긴 호출은 늘 지금 쓰는 링크로 간다 | `crates/orbivisor-peer/src/client.rs::pick` `crates/orbivisor-peer/src/client.rs::send_bulk` `crates/orbivisor-cluster/src/links.rs::current` | `crates/orbivisor-peer/tests/grpc.rs::bulk_calls_retry_on_the_next_link_and_never_try_the_preferred_one` `crates/orbivisor-cluster/src/links.rs::current_never_tries_the_preferred_link` | 시험 (실기 미확인) |
| 넘어가기 전에 보낸 호출의 늦은 결과는 링크를 바꾸지 않는다 | `crates/orbivisor-cluster/src/links.rs::ok` `crates/orbivisor-cluster/src/links.rs::failed` | `crates/orbivisor-cluster/src/links.rs::a_late_success_from_before_the_switch_does_not_switch_back` `crates/orbivisor-cluster/src/links.rs::a_connect_failure_switches_at_once_and_all_failing_rotates` | 시험 (실기 미확인) |
| 다른 노드에 잘못 닿은 호출은 처리하지 않는다 | `crates/orbivisor-peer/src/server.rs::authorize` `crates/orbivisor-peer/src/client.rs::addressed` `crates/orbivisor-peer/src/lib.rs::TARGET_METADATA` | `crates/orbivisor-peer/tests/grpc.rs::a_link_to_another_node_is_refused_and_skipped` | 시험 |
| 우선 링크가 모두 끊겨도 리더와 쓰기가 이어진다 | `crates/orbivisor-cluster/src/links.rs::LinkSelector` `crates/orbivisor-peer/src/client.rs::follow` `crates/orbivisor-peer/src/client.rs::GrpcConnection` | `crates/orbivisor-cluster/tests/links.rs::the_cluster_runs_on_the_second_link_and_returns_to_the_first` `crates/orbivisord/tests/cluster.rs::nodes_whose_first_link_is_dead_form_a_cluster_over_the_second` | 시험 (실기 미확인) |
| 복제는 준비 요청이 닿은 링크로 디스크를 보낸다 | `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate` `crates/orbivisor-peer/src/client.rs::active_link` | — | 코드 |
| 넘어가기와 돌아오기는 로그로 남긴다 | `crates/orbivisor-cluster/src/links.rs::failed` `crates/orbivisor-cluster/src/links.rs::ok` | — | 코드 (실기 미확인) |
| 클러스터 보기와 웹은 링크를 우선 차례로 보인다 | `crates/orbivisor-api/src/cluster.rs::get_cluster` `web/src/nodes/NodesPage.tsx::NodesPage` | `crates/orbivisor-api/tests/cluster.rs::a_node_joins_with_several_links` `web/src/nodes/JoinDialogs.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §7과 구현 기록 §16, 계획 49(끝의 완료 기준·알고 받아들인 제한·실행 기록·넘길 사항과 검색한
  줄만 읽음)가 이 capability를 만들었다. §7의 "시간 초과되면 다음 링크로"는 §16에서 연속 두 번이나 400 ms로 바뀌었다. 계획 117이 제어 채널의 keepalive를 10초·20초에서
  2초·3초로 줄이고, 링크가 둘 이상인 노드의 기본 HA 프로필을 `fast`로 정했다.
- **실기 확인**: `docs/superpowers/plans/2026-11-13-plan49-multi-link.md`의 "다음 계획으로 넘길 사항"은 테스트 VM의 링크가 하나라 두 번째 망으로 실제 링크 넘어가기를 보는 것을
  다음 기회로 미뤘다. 계획 117의 실험실 측정도 링크 하나인 노드에서 쟀고(`docs/reliability.md` "HA 경우 표 실측"), 뒤에 확인했다는 기록을 찾지 못했다. 그래서 계획 49가 만든 동작
  가운데 링크가 실제로 끊겨야 나타나는 것에만 `(실기 미확인)`을 붙였다.
  - 실제 장비에서 링크가 끊겨 다음 링크로 넘어가고 리더·쓰기·리스 갱신·따르기가 이어지는 것: "연결하지 못하면…", "답이 늦은 링크는…", "제한 시간 초과를…", "보내지 않은 것이
    확실한…", "우선 링크가 모두 끊겨도…", "넘어가기와 돌아오기는…".
  - 실제 장비에서 우선 링크가 살아난 뒤 시험 호출로 돌아오는 것: "우선 링크는 30초마다…", "크거나 긴 호출은…", "넘어가기 전에 보낸…".
  - 붙이지 않은 것: 링크 더하기와 인증서·멤버십(계획 49의 그 문장이 말하는 넘어가기가 아니다), 복제가 고르는 링크(계획 49 뒤의 기능이라 그 문장이 가리키지 않는다), 제어 채널의
    keepalive(`docs/reliability.md`가 16초 끊김 뒤 리스가 20초에 이어진 것을 실험실에서 쟀다).
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 클러스터 통신 다중 링크의 "보기" — `cluster status`의 표에는 우선 링크만 보인다 — 표의 `ADDRESS`는 API 주소(`address`)이고
    클러스터 링크는 표에 없다(`-o json`에만 있다). 앵커 — `crates/orbivisorctl/src/cli.rs::print_cluster_status`.
  - 같은 절의 "넘어가기"(설계 §16도 같다) — 죽은 연결에서 기다리던 투표 멤버 승격 요청은 keepalive 30초까지 걸릴 수 있다 — 승격 요청이 가는 제어 채널은 2초 간격에 3초를 기다려
    약 5초다. 30초(10초 + 20초)는 대량 채널의 값이다. 앵커 — `crates/orbivisor-peer/src/client.rs::keepalive`,
    `crates/orbivisor-peer/src/lib.rs::CONTROL_KEEPALIVE_TIMEOUT`.
  - 같은 절의 "넘어가기" — 리스 갱신은 3초 제한 시간 한 번으로 넘어간다 — 링크가 둘 이상인 노드의 기본 프로필 `fast`에서는 갱신 하나를 2초에 버려 2초에 넘어간다. 3초는 `safe`처럼
    갱신의 제한이 더 길 때다. 앵커 — `crates/orbivisor-reconciler/src/ha.rs::renew_loop`, `crates/orbivisord/src/config.rs::renew_interval`.
  - 같은 절의 "넘어가기" — 연결하지 못한 호출은 같은 호출 안에서 다음 링크로 한 번 더 보낸다 — 콘솔과 클러스터 사이 옮기기 통로는 다시 보내지 않는다(콘솔은 설계 §16에 적혀 있다).
    앵커 — `crates/orbivisor-peer/src/client.rs::console`, `crates/orbivisor-peer/src/client.rs::fleet_tunnel`.
  - 같은 절의 "잘못된 링크" — 노드 간 호출은 가려는 노드의 id를 실어 보낸다 — 콘솔, 클러스터 사이 옮기기 통로, 마이그레이션 받기(준비·기다리기·취소), 복제
    받기(준비·끝내기·버리기), 노드가 스스로 보내는 승격 요청은 싣지 않는다. 앵커 — `crates/orbivisor-peer/src/client.rs::addressed`,
    `crates/orbivisor-peer/src/client.rs::migrate_incoming`, `crates/orbivisor-peer/src/client.rs::replica_prepare`.
  - 같은 절의 "마이그레이션" — VM 메모리·디스크 스트림은 대상 노드에 지금 쓰는 링크의 호스트로 간다 — 이동망(`migration.network`)이 있고 그 안에 대상의 링크가 있으면 그 링크로
    보낸다. 앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::migration_network_host`.
  - `docs/guide/ha.md` 경우 표 14번 — 0.4초 연속 실패면 다른 링크로 넘어간다 — 연결 실패면 곧바로 넘어가고, 제한 시간 초과는 연속 두 번이거나 마지막 성공에서 400 ms가 지난 한 번이면
    넘어간다. 앵커 — `crates/orbivisor-cluster/src/links.rs::failed`.
  - `crates/orbivisord/src/config.rs`의 `Config::address` 주석 — 나중에 바꿀 수 없다 — 바꾸고 다시 시작하면 인증서에 새 이름을 더하고, 링크를 따로 적지 않은 노드는 리더가 멤버십의 주소도
    고친다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::link_fix`, `crates/orbivisord/src/member.rs::resign_node_cert`.
  - `docs/guide/ha.md`의 "시작 경고"와 "자동 관리 검사" — 아래의 "클러스터 통신 다중 링크"를 보라고 한다 — 그 절은 `docs/guide/cluster.md`에 있다(문서끼리의
    차이라 코드 앵커가 없어 대장에는 올리지 않았다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 링크 목록은 설정의…: "상태 백업에서 되살린 노드"(되살리기 시험은 링크 하나를 넣고 멤버십의 링크를 단언하지 않는다).
  - 쓸 수 없거나 겹치는…: 실패 메시지의 글(시험은 거절만 본다).
  - 링크가 여럿인데…: 시작할 때 로그로 남기는 것(시험은 경고 글을 만드는 함수만 본다).
  - 계획 171의 CA 잠금과 교체 중 링크 추가, 갱신 기한, "링크를 뺐다", "다시 서명하지 못한다"는 코드에서 확인했다.
  - 인증서에 이름이 있는…: 인증서 파일이 있는데 읽거나 풀지 못하는 경우(인증서가 없는 채 등록하는 것은 시험이 지나간다), 실제 간격 60초. 경고를 되풀이하지 않는 것은 단위 시험
    `missing_links_are_warned_only_when_they_change`가 본다.
  - 리더는 노드가 알린 링크로…: "다른 멤버십 변경이 먼저다", 실제 간격 1초(시험은 100 ms), 과반이 리스를 갱신하지 않을 때 고치지 않는 것.
  - 다른 노드의 링크로는…: 경고를 한 번만 남기는 것(시험은 겹치는 짝을 고르는 셈만 본다).
  - 관찰 노드의 링크는…: "링크가 둘인 learner를 내린다", "관찰 노드를 클러스터에서 뺀다".
  - 연결하지 못하면…: "넘어간 노드를 다시 켰다".
  - 보내지 않은 것이 확실한…: "답이 없는 쓰기 전달의 새 시도"의 50 ms와 10초, 새 시도가 지금 쓰는 링크로 가는 것(시험은 멈춘 시도를 버리고 다시 전달하는 것만
    본다), "상대가 내려가는 중이다", "콘솔과 옮기기 통로".
  - 우선 링크는 30초마다…: `Unknown`·`Internal`로 끝난 시험 호출을 세지 않는 것(시험은 결과를 알리지 않은 뒤 다시 시험하는 것만 본다), 실제 노드 사이 호출에서의 30초(gRPC 시험은
    2초, 단위 시험은 멈춘 시계의 30초다).
  - 다른 노드에 잘못 닿은…: 옛 판의 노드가 대상을 싣지 않은 호출(다른 시험들이 대상 없이 부르지만 이 규칙을 따로 단언하지 않는다).
- **다루지 않는 것**:
  - 합류 요청의 링크 검사, 다른 노드의 링크로 합류하기, 링크가 둘 이상인 합류의 409 `cluster_upgrading`, 합류 때 받는 인증서의 이름, `GET /cluster`의 권한과 다른 칸 —
    `cluster-membership`
  - 투표 멤버의 승격·강등, 관찰 노드를 내리고 되돌리는 때, 관찰 노드의 따르기 — `raft-voters`
  - 노드 2대의 넘겨받기, 켜질 때 상대에게 묻는 호출이 상대의 첫 링크로만 가는 것 — `two-node-failover`
  - 리스 표와 온라인·오프라인 판정, 리스를 모르는 옛 노드가 있을 때의 ping 감시 — `node-liveness`
  - 등록과 60초 갱신의 나머지 칸 — `nodes`, 기능 목록과 섞인 판의 공통 규칙 — `version-compat`
  - 마이그레이션이 보내는 링크와 이동망 — `migration-admission`·`live-migration`, 복제의 나머지 — `local-replication`, 콘솔 — `vm-console`
  - 링크 수로 정하는 HA 프로필과 짧은 강제 차단의 경고 — `ha-recovery`, 클러스터 링크마다의 자동 검사 `cluster-link-1` … — `ha-checks`, 링크가 끊긴 장애 시뮬레이션 —
    `ha-simulation`
  - 상태 백업에서 되살리기의 나머지와 복구 보류 — `cluster-restore`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(낮음): 상대가 일 때문에 답한 `Unavailable`도 링크 실패로 센다. 지금 동작 — 클러스터 사이 옮기기 통로에서 대상 노드가 받는 소켓이 없다고 거절하거나, 펌웨어 파일을 주고받을 때
    상대가 저장소를 읽지 못하면 gRPC `Unavailable`로 답한다. 보내는 노드는 이것을 연결 실패로 세어 멀쩡한 우선 링크를 버리고, 그 상대로 가는 Raft와 리스 갱신도 다음 시험이 성공할 때까지
    30초 넘게 둘째 링크로 간다. 의심하는 까닭 — 상대가 답했으므로 링크는 살아 있고, 같은 함수는 다른 거절을 성공으로 센다. 설계 §16은 모든 `Unavailable`을 연결 실패로 센다고 했지만 그 까닭은
    내려가는 노드와 끊긴 연결이고, 옮기기 통로는 그 뒤에 생겼다. 앵커 — `crates/orbivisor-peer/src/client.rs::finish`, `crates/orbivisor-peer/src/fleet.rs::into_status`,
    `crates/orbivisor-peer/src/server.rs::push_firmware`.
  - 의문(낮음): 등록하지 못한 learner 하나가 모든 노드의 링크 맞추기를 막는다. 합류하자마자 죽어 기능을 알리지 못한 learner가 멤버십에 남으면 등록하거나 빠질 때까지 어느 노드의 링크도 고치지
    않고, 까닭을 로그로 남기지도 않는다. 모든 노드가 알릴 때만 고치는 것은 설계 §16과 시험이 정한 동작이지만, 같은 파일의 투표 멤버 관리는 그런 learner를 일부러 빼고 센다. 앵커 —
    `crates/orbivisor-cluster/src/voters.rs::link_fix`, `crates/orbivisor-cluster/src/voters.rs::blocking_members`.
  - 의문(낮음): 시험 호출이 나가 있는 동안, 넘어가기 전에 우선 링크로 보낸 호출이 늦게 실패하면 시험의 실패로 처리한다. 뒤이어 시험 호출이 성공해도 버려져 돌아가기가 30초 늦어진다. 지금
    링크는 바뀌지 않고, 두 호출이 겹치는 일은 드물어 보인다. 앵커 — `crates/orbivisor-cluster/src/links.rs::failed`, `crates/orbivisor-cluster/src/links.rs::ok`.
  - 의문(낮음): 대상 id를 싣지 않는 호출(위 "문서와 코드의 차이")은 링크가 다른 노드를 가리키면 그 노드가 처리하고 링크는 성공으로 센다. 합류와 링크 맞추기가 겹치는 링크를 막으므로 다시
    쓴 IP 같은 좁은 경우만 남는다. 계획 49는 마이그레이션 준비·기다리기·취소와 콘솔만 알고 받아들인 제한으로 적었고, 그 뒤에 생긴 복제 받기와 옮기기 통로는 적은 곳을 찾지 못했다. 앵커 —
    `crates/orbivisor-peer/src/server.rs::authorize`.
  - 의문(중간): 링크 맞추기와 노드 빼기가 겹치면 막 뺀 노드가 learner로 되살아날 수 있고 리더는 경고만 남긴다. 설계 §16과 계획 49가 알고 남긴 틈이다. 앵커 —
    `crates/orbivisor-cluster/src/voters.rs::sync_links`.
  - 의문(중간): 두 노드가 주소를 맞바꾸면 서로의 지금 링크와 겹쳐 둘 다 계속 건너뛴다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::clash`.
  - 의문(중간): 연결은 받지만 TLS에서 멈추는 링크로 보낸 쓰기 전달은 링크 실패로 세지 않아, 같은 노드로 가는 짧은 호출이 링크를 바꿀 때까지 실패한다. 설계 §16의 "남은 것"이다. 앵커 —
    `crates/orbivisor-peer/src/client.rs::leader_request_to`.
  - 대장에 이미 있는 것: 관찰 노드의 링크를 고칠 때도 클러스터 CPU 기준의 기록이 지워진다 — `Q-560`(`raft-voters`).
