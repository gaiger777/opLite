# raft-voters

> 기준 main `369fe894` (2026-12-30) · 도메인 cluster · 계보 계획 22, 47, 48, 111, 142, 197 · 안내서 `docs/guide/cluster.md#대규모-클러스터`, `docs/guide/ha.md#위트니스-노드`

## Purpose

클러스터의 쓰기 확정과 리더 선거는 투표 멤버의 과반만 기다린다. 이 capability는 투표 멤버를 몇으로 둘지 정하는 설정 `voters`, 그 수에 맞춰
노드를 올리고 내리는 리더의 일, 위트니스가 빠진 기록을 넘기는 절차, Raft 밖에서 투표 멤버를 따르는 관찰 노드, 과반을 영영 잃었을 때 남은 노드 하나로
되살리는 명령을 다룬다. 장애를 견디는 수와 쓰기 속도를 고르는 운영자와, 노드 수가 많은 클러스터를 운영하는 사람이 쓴다.

## Requirements

### Requirement: 투표 멤버 상한은 3과 5만 받는다

API는 `PATCH /settings`의 `voters`가 3이나 5면 그 값을 설정에 적고, 그 밖의 값이면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 3을 고른다

- **WHEN** 관리자가 `{"voters": 3}`으로 `PATCH /settings`를 부른다
- **THEN** 200이고 `spec.voters`는 3이다
- **AND** 그 뒤 다른 칸만 바꾸는 요청은 `spec.voters`를 3으로 둔다

#### Scenario: 고를 수 없는 값

- **WHEN** `voters`에 0, 1, 4, 7, 9, -1이나 문자열 `"5"`를 보낸다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 섞인 판에서 1을 고른다

- **GIVEN** 롤링 업그레이드 중이라 `single-voter`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에 `{"voters": 1}`을 보낸다
- **THEN** 409가 아니라 400 `invalid_request`다(모든 노드가 `single-voter`를 알려도 같다)

### Requirement: 낮은 판의 노드가 있으면 상한을 바꾸지 않는다

API는 요청을 받은 노드의 빌드보다 낮은 판이거나 판을 적지 않은 노드(위트니스 포함)가 하나라도 있으면 `voters`를 담은 `PATCH /settings`를
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 업그레이드가 끝나지 않았다

- **GIVEN** 노드 셋 가운데 하나가 앞 판이다
- **WHEN** 새 판의 노드에 `{"voters": 5}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 설정은 그대로다

### Requirement: 저장된 상한은 3이나 5로 읽는다

클러스터는 저장된 `voters`가 없거나 고를 수 없는 값이면 3으로, 옛 값 1은 3으로, 옛 값 7은 5로 보아야 한다(SHALL).

#### Scenario: 고른 적이 없다

- **GIVEN** 설정에 `voters`가 없다
- **WHEN** 리더가 상한을 읽는다
- **THEN** 3이다
- **AND** 저장된 설정 JSON에는 `voters` 칸이 없다

#### Scenario: 옛 값이 남아 있다

- **WHEN** 저장된 `voters`가 1, 7, 4다
- **THEN** 상한은 차례로 3, 5, 3이다

### Requirement: 투표 멤버 수는 상한과 노드 수 이하의 가장 큰 홀수에 맞춘다

리더는 투표 멤버 수의 목표를 상한과 노드 수(위트니스·관찰 노드·꺼진 노드 포함) 가운데 작은 것 이하의 가장 큰 홀수로 잡아야 한다(SHALL).

#### Scenario: 노드 2대

- **GIVEN** 위트니스가 없는 노드 2대가 모두 투표 멤버이고 상한은 3이다
- **WHEN** 리더가 투표 멤버를 맞춘다
- **THEN** 리더가 아닌 노드를 learner로 내려 투표 멤버는 하나가 된다

#### Scenario: 노드 4대에 상한 5

- **GIVEN** 투표 멤버 셋과 learner 하나가 있고 상한은 5다
- **WHEN** 리더가 투표 멤버를 맞춘다
- **THEN** 넷째 노드를 올리지 않아 투표 멤버는 셋이다

#### Scenario: 노드 하나와 위트니스 하나

- **GIVEN** 일반 노드 하나와 위트니스 하나가 모두 투표 멤버다
- **WHEN** 리더가 투표 멤버를 맞춘다
- **THEN** 목표는 1이지만 위트니스도 하나뿐인 일반 노드도 내리지 않아 투표 멤버는 둘로 남는다

### Requirement: 한 번에 하나씩, 살아 있는 과반을 지키며 바꾼다

리더는 1초마다 멤버를 살펴 스스로 고른 변경을 한 번에 하나만 하고, 바꾸기 전과 뒤의 구성 모두에서 최근 3초 안에 이 리더에 리스를 갱신한 투표
멤버(리더 자신은 늘 센다)가 과반일 때만 그 변경을 해야 한다(SHALL).

#### Scenario: 과반이 죽었다

- **GIVEN** 투표 멤버 다섯 가운데 셋이 꺼졌고 건강한 learner가 하나 있다
- **WHEN** 꺼진 노드가 오프라인으로 보일 만큼 시간이 지난다
- **THEN** 멤버십을 바꾸지 않고 두 단계 변경도 시작하지 않는다

#### Scenario: 내리면 과반이 깨진다

- **GIVEN** 상한은 3이고, 투표 멤버 다섯 가운데 일반 노드 셋만 살아 있으며 나머지 둘은 응답 없는 위트니스다
- **WHEN** 리더가 투표 멤버를 줄이려 한다
- **THEN** 하나를 내리면 넷 가운데 둘만 살아 있으므로 내리지 않는다
- **AND** 위트니스 하나가 다시 살아나면 일반 노드 하나를 내린다

### Requirement: 모자라면 건강하고 따라잡은 learner를 영역이 겹치지 않게 올린다

리더는 투표 멤버가 목표보다 적으면 10초 안에 리스를 갱신했고 리더의 마지막 로그에서 64개 안까지 받은 learner 가운데, 노드 레이블 `zone`이 같은
투표 멤버가 가장 적은 것(같으면 id가 작은 것)을 투표 멤버로 올려야 한다(SHALL).

#### Scenario: 다른 zone이 먼저다

- **GIVEN** 노드 다섯, 상한 5이고 zone `a`의 노드 둘이 투표 멤버다
- **WHEN** zone `a`의 노드 3, zone `b`의 노드 4, 레이블이 없는 노드 5가 learner로 기다린다
- **THEN** 4, 5, 3 차례로 올린다(레이블이 없는 노드끼리는 같은 zone으로 본다)

#### Scenario: 아직 올릴 수 없는 learner

- **WHEN** 하나뿐인 learner가 10초 넘게 리스를 갱신하지 않았거나 로그를 따라잡지 못했다
- **THEN** 올리지 않고, 건강해지고 따라잡은 뒤에 올린다

### Requirement: 넘치면 정해진 차례로 하나를 내려 learner로 남긴다

리더는 투표 멤버가 목표보다 많으면 리더와 위트니스를 뺀 투표 멤버 가운데 오프라인인 것, 응답이 없는 것, 투표 멤버가 많은 zone의 것, 건강하지 않은
것, id가 큰 것의 차례로 하나를 골라 learner로 내려야 한다(SHALL).

#### Scenario: 붐비는 zone에서 내린다

- **GIVEN** 상한은 5이고 투표 멤버 일곱이 zone `a`에 1·2·3, `b`에 4·5, `c`에 6·7로 있으며 리더는 3이다
- **WHEN** 리더가 투표 멤버를 줄인다
- **THEN** 2를 먼저 learner로 내린다
- **AND** 내린 노드는 멤버십에 learner로 남는다

#### Scenario: 상한을 5에서 3으로 바꾼다

- **GIVEN** zone 셋에 투표 멤버 다섯이 퍼져 있다
- **WHEN** 상한을 3으로 바꾼다
- **THEN** 하나씩 내려 zone마다 하나씩 셋이 남는다

### Requirement: 새 리더는 처음 10초 동안 줄이지 않는다

리더는 새 임기에서 살펴보기 시작한 뒤 10초 동안 개수를 맞추려고 투표 멤버를 내리거나, 관찰 노드로 내릴 learner나 learner로 되돌릴 관찰 노드를
새로 고르지 않아야 한다(SHALL).

#### Scenario: 죽은 투표 멤버가 아직 건강해 보인다

- **GIVEN** 투표 멤버 다섯, 상한 3인 클러스터에서 리더와 투표 멤버 하나가 함께 죽었고 살아 있는 셋은 같은 zone에 있다
- **WHEN** 새 리더가 뽑힌다
- **THEN** 처음에는 아무도 내리지 않고, 그 뒤 응답이 없는 둘을 내려 살아 있는 셋이 투표 멤버로 남는다

### Requirement: 오프라인 투표 멤버는 대신할 learner가 있을 때만 바꾼다

리더는 투표 멤버 수가 목표와 같은데 30초 넘게 리스를 갱신하지 않은 투표 멤버(위트니스 제외)가 있으면, 올릴 수 있는 learner가 있을 때만 변경 한
번으로 그 learner와 맞바꿔야 한다(SHALL).

#### Scenario: 대신할 노드가 있다

- **GIVEN** 노드 여섯, 상한 5이고 노드 5가 30초 넘게 응답하지 않으며 노드 6은 따라잡은 learner다
- **WHEN** 리더가 투표 멤버를 살핀다
- **THEN** 변경 한 번으로 5를 learner로 내리고 6을 올린다

#### Scenario: 대신할 노드가 없다

- **GIVEN** 일반 노드 둘과 위트니스가 투표 멤버이고 일반 노드 하나가 오래 꺼져 있다
- **WHEN** 30초가 지난다
- **THEN** 셋 모두 투표 멤버로 남는다(내리면 다른 하나가 죽었을 때 과반이 없다)

#### Scenario: 오프라인 위트니스

- **WHEN** 위트니스가 30초 넘게 꺼져 있고 올릴 수 있는 learner가 있다
- **THEN** 위트니스를 바꾸지 않는다

### Requirement: 위트니스는 늘 투표 멤버이고 상한에 센다

리더는 건강하고 따라잡은 위트니스 learner를 투표 멤버 수와 상관없이 먼저 투표 멤버로 올리고, 그래서 목표를 넘으면 일반 노드를 내려야 한다(SHALL).

#### Scenario: 투표 멤버가 이미 셋이다

- **GIVEN** 상한 3이고 일반 노드 셋이 투표 멤버다
- **WHEN** 위트니스가 learner로 들어와 따라잡는다
- **THEN** 위트니스를 올린 뒤 리더가 아닌 일반 노드 하나를 learner로 내린다

### Requirement: 위트니스는 뒤처진 투표 멤버의 요청을 거절하고 리더 소식이 끊겼을 때만 선거에 나선다

위트니스는 자동 선거를 끄고, 자기보다 마지막 로그 번호(`last_log_id`)가 뒤진 투표 멤버의 투표 요청을 거절한 뒤 리더나 표를 준 후보의 새 소식이 없을 때만 빠진 기록을 넘기려고 선거에 나서야 한다(SHALL).

#### Scenario: 위트니스만 남았다

- **GIVEN** 투표 멤버가 일반 노드 하나와 위트니스 둘이고 일반 노드가 꺼졌다
- **WHEN** 선거 제한 시간의 두 배가 넘게 지난다
- **THEN** 두 위트니스는 과반이어도 팔로워로 남아 리더가 없다
- **AND** 일반 노드가 돌아오면 그 노드가 다시 리더가 된다

#### Scenario: 일반 노드 둘과 위트니스

- **GIVEN** 투표 멤버가 일반 노드 둘과 위트니스 하나이고 일반 노드 둘의 기록이 같다
- **WHEN** 리더인 일반 노드가 꺼진다
- **THEN** 남은 일반 노드가 위트니스의 표를 받아 리더가 되고 쓰기가 이어진다

#### Scenario: 리더와 뒤처진 노드 사이만 끊겼다

- **GIVEN** 리더 1이 기록을 위트니스 3에만 복제했다
- **WHEN** 2가 표를 거듭 청해도 3이 1의 하트비트를 계속 받는다
- **THEN** 3은 마지막 소식을 받은 때부터 선거 제한 시간의 최댓값인 2초가 지난 뒤 새 소식을 확인하고 선거에 나서지 않는다
- **AND** 1의 임기가 그대로다

#### Scenario: 기록을 가진 리더가 멈췄다

- **GIVEN** 리더 1과 위트니스 3만 새 볼륨을 기록했고 1이 멈췄다
- **WHEN** 3이 기록이 짧은 투표 멤버 2의 요청을 거절하고 마지막 소식부터 2초 동안 새 소식이 없다
- **THEN** 3은 선거를 한 번에 최대 300ms씩 기다리며 최대 5회 시도하고 새 임기의 리더가 정해지면 멈춘다
- **AND** 3이 이기면 Raft 복제로 2에 빠진 볼륨 기록을 넘긴다
- **AND** 마지막 소식의 시각이 없으면 2초를 기다리지 않는다. 그 시각을 조회하다 오류가 나면 선거에 나서지 않는다

#### Scenario: 투표 요청을 보낸 노드가 투표 멤버가 아니다

- **WHEN** 위트니스 3이 뒤처진 learner 4의 투표 요청을 거절한다
- **THEN** 이 요청 때문에 3이 선거에 나서지 않는다

### Requirement: 위트니스 리더는 기록을 더 쓰지 않고 인계를 기다린다

위트니스 리더는 리스 갱신과 읽기 확인만 처리하되 일반 투표 멤버가 따라잡은 뒤에도 리더로 남으면 그 처리와 하트비트를 잠시 멈춰 일반 선거로 이어받을 수 있게 해야 한다(SHALL).

#### Scenario: 기록을 넘기는 중에 멤버 변경을 청한다

- **WHEN** 위트니스 리더 3에 `AddVoter`나 `Write`가 온다
- **THEN** `leader_id`와 `leader_addr`가 모두 없는 `NotLeader`로 돌려보낸다
- **AND** 하트비트를 보내는 동안 `RenewLease`, `RenewVip`, `ReadIndex`는 각각의 확인 절차를 거친다

#### Scenario: 먼저 이어받지 못하는 옛 판의 노드

- **GIVEN** 2의 복제 위치가 위트니스 리더 3의 마지막 로그 인덱스까지 왔고 2는 스스로 인계를 시작할 줄 모른다
- **WHEN** 일반 투표 멤버가 따라잡은 상태로 1.5초 이상 3이 리더로 남는다
- **THEN** 3은 하트비트를 끄고 리스 갱신과 읽기 확인도 `NotLeader`로 거절해 2가 보통 선거로 이어받을 수 있게 한다
- **AND** 3이 리더에서 물러나거나 12초가 지나면 중단을 풀고, 여전히 리더이면 다시 하트비트를 보낸다

#### Scenario: 위트니스 리더가 다시 시작한다

- **WHEN** 3이 리더인 채로 다시 시작하고 옛 판처럼 동작하는 2가 남아 있다
- **THEN** 2가 리더가 되고 1과 3만 받았던 볼륨을 2에서 읽을 수 있다

### Requirement: 일반 투표 멤버는 위트니스의 현 임기 기록을 적용한 뒤 차례로 이어받는다

일반 노드는 선거가 허용된 팔로워이고 위트니스가 리더인 현 임기의 기록을 적용했으면 자기 차례가 된 뒤 새 소식을 확인하고 선거에 나서야 한다(SHALL).

#### Scenario: 일반 노드 한 대가 따라잡았다

- **GIVEN** 2가 `spec.witness = true`인 리더 3의 현 임기 기록을 적용했다
- **WHEN** 200ms 간격으로 확인하다가 3의 새 소식을 받는다
- **THEN** 2가 선거에 나서고 한 번에 최대 300ms씩 최대 10회 안에서 새 임기 리더가 정해지면 시도를 멈춘다
- **AND** 2가 리더가 되면 먼저 확정한 볼륨이 있고 새 볼륨 쓰기가 3까지 복제된다

#### Scenario: 투표 멤버가 다섯이다

- **GIVEN** 투표 멤버 1·2·3·4·5 중 리더 1과 3이 멈췄고 위트니스 5가 2와 4에 기록을 넘긴다
- **WHEN** 2와 4가 이어받을 준비를 한다
- **THEN** 마지막으로 본 일반 리더 1과 위트니스를 빼고 자기보다 id가 작은 투표 멤버마다 500ms씩 늦춘다
- **AND** 2는 추가 대기 없이, 4는 2와 3을 세어 1초 뒤부터 새 소식이 오면 나설 수 있고 일반 노드가 리더가 된다

#### Scenario: 다시 켜진 노드에 예전 리더가 남았다

- **WHEN** 2에 위트니스 3이 리더로 남아 있지만 준비 뒤 새 소식이 없다
- **THEN** 2는 인계 선거를 시작하지 않는다
- **AND** learner이거나 `elect_held`로 선거를 보류한 노드도 인계 선거에 나서지 않는다

### Requirement: 위트니스는 QEMU와 API 없이 돈다

`orbivisord.toml`에 `witness = true`를 적은 노드는 노드 간 서버만 열고, HTTPS API와 VM·Task·스토리지 서비스를 띄우지 않으며 QEMU를 찾지 않아야
한다(SHALL).

#### Scenario: 없는 QEMU 경로로 띄운다

- **GIVEN** 위트니스의 `[hypervisor] qemu_binary`가 없는 파일을 가리킨다
- **WHEN** 클러스터에 합류한다
- **THEN** 합류가 되고 API 포트에는 연결할 수 없다

#### Scenario: Node 기록

- **WHEN** 위트니스가 합류하거나 다시 떠서 자기 Node를 등록한다
- **THEN** `spec.witness`는 `true`이고 `status`에는 `nodes`의 "위트니스는 VM에 쓰는 값을 알리지 않는다"가 정한 칸만 적는다

### Requirement: 모든 멤버가 `voter-limit`를 알릴 때만 리더가 투표 멤버를 고른다

리더는 `voter-limit`를 알리지 않은 멤버가 있으면 투표 멤버를 바꾸지 않되, 투표 멤버가 아니고 기능·판을 적은 적이 없으며 이 임기에 리스도
갱신하지 않은 learner는 세지 않아야 한다(SHALL).

#### Scenario: 옛 노드가 섞여 있다

- **GIVEN** 투표 멤버 일곱, 상한 5이고 그 가운데 하나가 `voter-limit`를 알리지 않는다
- **WHEN** 시간이 지난다
- **THEN** 투표 멤버는 일곱 그대로이고, 리더는 그 노드의 이름을 임기마다 한 번 경고 로그로 남긴다
- **AND** 그 노드가 `voter-limit`를 알리면 다섯으로 줄인다

#### Scenario: 합류하자마자 죽은 노드

- **GIVEN** 합류는 받아들여졌지만 한 번도 뜨지 못해 기능·판이 빈 learner가 있다
- **WHEN** 상한을 3에서 5로 올린다
- **THEN** 그 learner와 상관없이 살아 있는 learner를 올린다

### Requirement: 노드는 리더가 고르지 않을 때만 스스로 승격을 요청한다

일반 노드는 리더와 같은 규칙(리더의 리스 표는 모르므로 이 임기에 리스를 갱신한 멤버가 없다고 본다)으로 보아 리더가 투표 멤버를 고르면 learner로
기다리고, 아니면 투표 멤버가 되거나 클러스터에서 빠진 것을 알 때까지 승격을 요청해야 한다(SHALL).

#### Scenario: 모든 노드가 기능을 안다

- **GIVEN** 다른 멤버가 모두 `voter-limit`를 알린다(등록하지 못한 learner는 빼고 본다)
- **WHEN** learner인 일반 노드가 다시 시작한다
- **THEN** 승격을 요청하지 않고 리더가 올릴 때까지 learner로 남는다

#### Scenario: 처음 합류한 노드

- **GIVEN** 클러스터의 모든 멤버가 `voter-limit`를 알린다
- **WHEN** 일반 노드가 합류한다
- **THEN** 자기를 더한 멤버십이 적용되기를 10초까지 기다린 뒤 판단해, 승격을 요청하지 않고 learner인 채 합류를 끝낸다
- **AND** 10초 안에 적용하지 못하면 스스로 승격을 요청한다

#### Scenario: 옛 노드가 있거나 혼자다

- **WHEN** 기능을 모르는 투표 멤버나 옛 판의 learner가 있거나, 아는 다른 멤버가 없다
- **THEN** 스스로 승격을 요청하고, 요청이 실패하면 5초부터 두 배씩 60초까지 늘려 가며 다시 한다

#### Scenario: 위트니스

- **WHEN** learner로 남은 위트니스가 다시 시작한다
- **THEN** 리더가 투표 멤버를 고르더라도 스스로 승격을 요청한다

### Requirement: 끊긴 멤버십 변경은 리더가 마무리한다

리더는 두 단계 변경의 중간 구성이 2초 넘게 그대로이고, 이 리더의 변경이 끊긴 것이거나 이전 임기의 것이거나 10초 넘게 남아 있으면 그 변경의 새
구성으로 마무리해야 한다(SHALL).

#### Scenario: 올리는 중에 리더가 죽었다

- **GIVEN** 리더가 learner를 올리는 중간 구성을 팔로워에 보낸 뒤 죽었다
- **WHEN** 새 리더가 뽑힌다
- **THEN** 새 리더가 그 learner까지 투표 멤버인 구성으로 마무리한 뒤, 목표를 넘는 옛 리더를 내린다

#### Scenario: 노드를 지우는 변경과 겹쳤다

- **GIVEN** 노드를 멤버십에서 지우는 요청의 둘째 단계가 늦는다
- **WHEN** 리더의 마무리가 먼저 끝나 그 노드가 learner로 남는다
- **THEN** 지우는 요청이 멤버십을 다시 읽어 그 learner도 지운다

### Requirement: 대기 learner 둘을 넘는 노드는 관찰 노드로 내린다

리더는 투표 멤버 수가 목표와 같고 모든 노드가 `observer`를 알리며 위트니스가 아닌 투표 멤버 가운데 오프라인이 없을 때, 위트니스를 뺀 건강한 learner가
둘보다 많으면 그런 learner가 많은 zone의 것, 따라잡지 못한 것, id가 큰 것의 차례로 하나를 골라 관찰 노드로 내려야 한다(SHALL).

#### Scenario: 노드 여덟

- **GIVEN** 노드 여덟이 상한 5로 돌고 모두 `observer`를 알린다
- **WHEN** 투표 멤버와 learner가 자리를 잡는다
- **THEN** 투표 멤버 다섯, learner 둘, 관찰 노드 하나가 된다
- **AND** 내려가는 동안 그 노드에서 보낸 쓰기는 끊기지 않는다

#### Scenario: learner가 몰린 zone

- **GIVEN** 상한 5에 투표 멤버가 다섯이고, 건강한 learner 6과 7은 zone `a`에 있으며 8은 레이블이 없다
- **WHEN** 리더가 관찰 노드로 내릴 learner를 고른다
- **THEN** 7을 내린다
- **AND** 6만 로그를 따라잡지 못했으면 6을 내린다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 노드 여덟 가운데 하나가 `observer`를 알리지 않는다
- **WHEN** 시간이 지난다
- **THEN** 관찰 노드는 없고 learner 셋이 남으며, 그 노드가 `observer`를 알리면 하나가 내려간다

#### Scenario: 투표 멤버를 바꿔야 한다

- **GIVEN** 오프라인 투표 멤버가 있고 learner 셋은 아직 따라잡는 중이다
- **WHEN** 리더가 멤버를 살핀다
- **THEN** 아무도 관찰 노드로 내리지 않는다

### Requirement: 내려갈 노드는 목록에 먼저 적고 멤버십에서 뺀다

리더는 관찰 노드로 내릴 learner를 클러스터 정보의 관찰 노드 목록에 먼저 적고, 2초가 지나고 그 노드가 목록 쓰기까지 받았거나 10초가 지난 뒤에
멤버십에서 빼며, 목록에 있는 learner의 승격 요청은 거절해야 한다(SHALL).

#### Scenario: 따라잡는 중에 목록에 올랐다

- **GIVEN** learner가 승격을 요청하고 따라잡기를 기다린다
- **WHEN** 그 사이 리더가 그 노드를 관찰 노드 목록에 적는다
- **THEN** 승격 요청은 거절되고 노드는 투표 멤버가 되지 않는다

#### Scenario: 내리는 중에 리더가 바뀌었다

- **GIVEN** 앞 리더가 목록에 적은 learner가 아직 멤버십에 있다
- **WHEN** 새 리더가 멤버를 살핀다
- **THEN** 새 임기의 처음 10초를 기다리지 않고, 처음 본 뒤 2초가 지나고 그 노드가 목록 쓰기까지 받았으면 멤버십에서 뺀다

#### Scenario: 투표 멤버가 목록에 있다

- **WHEN** 관찰 노드 목록에 투표 멤버가 들어 있다
- **THEN** 그 투표 멤버를 목록에서 빼고 경고 로그를 남긴다

### Requirement: 대기 learner가 모자라면 관찰 노드를 되돌린다

리더는 건강한 대기 learner가 둘보다 적거나 투표 멤버가 모자란데 올릴 learner가 없으면, 건강한 관찰 노드 가운데 같은 zone의 투표 멤버가 가장 적은
것을 learner로 되돌려야 한다(SHALL).

#### Scenario: 투표 멤버가 죽은 뒤

- **GIVEN** 투표 멤버 다섯, learner 둘, 관찰 노드 하나인 클러스터에서 투표 멤버 하나가 죽는다
- **WHEN** 리더가 learner 하나로 그 투표 멤버를 바꾼다
- **THEN** 관찰 노드가 learner로 돌아온다
- **AND** 그 노드가 따라잡은 뒤 다른 투표 멤버가 죽으면 투표 멤버가 될 수 있다

#### Scenario: 되돌리다 끊겼다

- **GIVEN** 리더가 관찰 노드를 learner로 더한 뒤 관찰 노드 목록에서 빼기 전에 끊겼다
- **WHEN** 리더가 다시 멤버를 살핀다
- **THEN** 목록에 있는 learner로 보아 다시 멤버십에서 빼고 관찰 노드로 둔다(멤버십과 목록 모두에서 빠지지는 않는다)

### Requirement: 관찰 노드는 투표 멤버를 따르며 읽고 쓴다

관찰 노드는 리더가 아닌 투표 멤버 하나(없으면 리더)에 붙어 받은 상태를 자기 저장소에 적용해 읽기에 답하고, 쓰기와 리스 갱신은 리더로 보내야
한다(SHALL).

#### Scenario: 자기가 쓴 것을 읽는다

- **GIVEN** 붙은 투표 멤버가 리더를 따라가고 있다
- **WHEN** 관찰 노드에서 볼륨 기록을 만든다
- **THEN** 쓰기가 성공으로 돌아온 뒤 그 노드에서 곧바로 읽힌다
- **AND** 투표 멤버와 같은 데까지 적용했으면 목록과 그 리비전이 투표 멤버와 같다

#### Scenario: 적용이 늦다

- **WHEN** 리더가 받은 쓰기가 남은 제한 시간의 90% 안에 이 관찰 노드에 적용되지 않는다
- **THEN** 쓰기는 성공으로 돌아오고, 적용될 때까지 이 노드에서는 옛 값이 읽힐 수 있다
- **AND** 리스 갱신은 제한 시간 안에 적용까지 확인되지 않으면 실패한다

#### Scenario: 처음에 리더에 붙었다

- **GIVEN** 관찰 노드가 리더를 모른 채 시작해 리더에 붙었다
- **WHEN** 붙은 노드가 리더라는 것을 듣는다
- **THEN** 다른 투표 멤버로 옮긴다

#### Scenario: 기록보다 뒤처졌다

- **GIVEN** 끊긴 사이 투표 멤버의 변경 기록(1024묶음)이 지나갔다
- **WHEN** 관찰 노드가 다시 붙는다
- **THEN** 스냅샷으로 전체 상태를 받고, 구독자는 `Reset`을 받는다

### Requirement: 따르던 투표 멤버가 쓸모없어지면 다른 투표 멤버로 옮긴다

관찰 노드는 따르던 투표 멤버가 끊기거나, 3초 동안 아무것도 보내지 않거나, 리더가 돌려준 리비전을 3초 넘게 알리지 않거나, 리더로 보낸 요청의 적용을 남은
제한 시간의 90%까지 기다린 때에도 그 리비전을 알리지 않았으면 마지막으로 적용한 리비전부터 이어 받을 노드를 다시 골라야 한다(SHALL).

#### Scenario: 붙은 투표 멤버가 죽었다

- **WHEN** 따르던 투표 멤버가 꺼진다
- **THEN** 다른 투표 멤버에 자기 리비전부터 다시 붙고, 변경 기록 안이면 구독자에게 `Reset`이 가지 않는다

#### Scenario: 살아 있지만 뒤처졌다

- **GIVEN** 따르던 투표 멤버가 Raft에서 끊겨 살아 있다는 신호만 보낸다
- **WHEN** 관찰 노드가 보낸 리스 갱신의 적용이 늦어진다
- **THEN** 다른 투표 멤버로 옮기고 리스 갱신이 다시 성공한다

#### Scenario: 스냅샷이 오래 걸린다

- **WHEN** 스냅샷을 받는 데 3초보다 오래 걸린다
- **THEN** 받는 동안에는 뒤처짐을 재지 않고 끝까지 받는다

### Requirement: 관찰 노드의 상태는 뒤로 가지 않는다

관찰 노드는 자기 리비전보다 높지 않은 스냅샷을 설치하지 않고 이미 적용한 변경을 다시 적용하거나 알리지 않아야 한다(SHALL).

#### Scenario: 뒤처진 투표 멤버의 스냅샷

- **WHEN** 자기보다 낮거나 같은 리비전의 스냅샷이 온다
- **THEN** 설치하지 않고 `Reset`도 내지 않으며, 이어 오는 묶음에서 새 변경만 적용한다

#### Scenario: 관찰 노드가 더 앞섰다

- **WHEN** 관찰 노드가 자기보다 낮은 리비전의 투표 멤버에 붙으려 한다
- **THEN** 그 투표 멤버가 받지 않아 다른 투표 멤버를 고른다

### Requirement: 지운 관찰 노드에는 그 뒤의 변경을 보내지 않는다

투표 멤버는 따르는 노드가 멤버십에 없고 관찰 노드 목록에서도 빠지면, 이미 연 스트림에서도 목록에서 빼는 묶음부터 보내지 않고 스트림을 끝내야
한다(SHALL).

#### Scenario: 따르는 중에 지웠다

- **GIVEN** 관찰 노드가 투표 멤버에 붙어 변경을 받고 있다
- **WHEN** 그 노드가 관찰 노드 목록에서 빠지고 이어서 볼륨 기록이 만들어진다
- **THEN** 목록에서 빼는 변경도 그 뒤의 볼륨도 받지 못하고 스트림이 끝난다

#### Scenario: 멤버십에 있는 노드

- **WHEN** 목록에서 빠진 노드가 Raft 멤버십에 들어 있다(learner로 되돌리는 중)
- **THEN** 스트림을 끝내지 않는다

### Requirement: 노드는 목록에 맞춰 역할을 바꾸고 다시 켜도 그 역할로 뜬다

노드는 1초마다 관찰 노드 목록을 보고, 목록에 오른 learner면 Raft를 끄고 로그를 지워 관찰 노드가 되고, 목록에서 빠졌는데 멤버십에 있으면 Raft를
다시 띄우며, 투표 멤버면 아무것도 바꾸지 않아야 한다(SHALL).

#### Scenario: 다시 시작한 관찰 노드

- **WHEN** 관찰 노드의 orbivisord를 다시 띄운다
- **THEN** 관찰 노드로 뜨고 저장소의 리비전부터 이어 받는다

#### Scenario: 투표 멤버는 내려가지 않는다

- **WHEN** 투표 멤버에서 관찰 노드 전환을 시도한다
- **THEN** 오류로 끝나고 Raft는 그대로 돌며 쓰기를 받는다

#### Scenario: 지운 로그까지 따라잡기 전

- **GIVEN** 관찰 노드가 되며 지운 로그의 마지막 위치까지 아직 적용하지 못했다
- **WHEN** 다시 Raft 구성원이 되려 한다
- **THEN** 관찰 노드로 남고, 그 위치까지 적용한 뒤에 구성원이 된다

### Requirement: 꺼진 사이 내려진 노드는 투표 멤버에게 역할을 묻는다

Raft 구성원으로 도는 투표하지 않는 노드는 적용이 30초 동안 멈추면 투표 멤버에게 자기 역할을 묻고, 관찰 노드라는 답을 받으면 관찰 노드가 되어야
한다(SHALL).

#### Scenario: 목록을 받지 못한 채 꺼졌다

- **GIVEN** 노드 8이 Raft에서 끊긴 채 관찰 노드 목록에 오르고 꺼진 뒤 멤버십에서 빠졌다
- **WHEN** 노드 8이 다시 켜진다
- **THEN** 처음에는 구성원으로 뜨지만 적용이 멈춘 것을 보고 역할을 물어 관찰 노드가 되고, 쓰기도 된다

### Requirement: `recover-quorum`은 멈춘 노드에서 `--yes` 없이는 보이기만 한다

`orbivisord recover-quorum`은 데몬이 돌고 있는 노드에서는 실패하고, `--yes`가 없으면 마지막 로그·투표·투표 멤버·learner를 출력만 하고 아무것도 바꾸지
않아야 한다(SHALL).

#### Scenario: 상태만 본다

- **GIVEN** 데몬을 멈춘 노드의 멤버십이 끊긴 두 단계 변경의 중간 구성이다
- **WHEN** `orbivisord recover-quorum`을 실행한다
- **THEN** `last log`, `vote`, `voters`(두 구성과 `joint: a membership change was cut off`), `learners`를 보이고 `nothing changed`로 끝난다

#### Scenario: 데몬이 돌고 있다

- **WHEN** orbivisord가 도는 노드에서 실행한다
- **THEN** 데몬이 잠근 `cluster.redb`를 열지 못해, 먼저 데몬을 멈추라는 말(`stop orbivisord on this node first`)과 함께 실패한다

### Requirement: `recover-quorum --yes`는 이 노드를 유일한 투표 멤버로 만든다

`orbivisord recover-quorum --yes`는 `cluster.redb`를 `cluster.redb.before-recover-<unix초>`로 베낀 뒤, 이 노드가 저장된 멤버십에 있을 때만 이 노드가
유일한 투표 멤버이고 나머지는 learner인 구성을 마지막 로그 다음에 더 높은 임기로 적어야 한다(SHALL).

#### Scenario: 셋 중 둘을 잃었다

- **GIVEN** 투표 멤버 셋 가운데 둘을 영영 잃어 쓰기가 되지 않는다
- **WHEN** 남은 노드를 멈추고 복구한 뒤 다시 켠다
- **THEN** 이 노드가 혼자 리더가 되어 쓰기를 받고 앞의 자료는 그대로다
- **AND** 옛 노드가 돌아오면 learner로 따라잡는다

#### Scenario: 중간 구성에서 끊겼다

- **GIVEN** 마지막 로그가 임기 3, 번호 10이고 마지막 멤버십이 중간 구성이다
- **WHEN** 노드 2에서 복구한다
- **THEN** 임기 4, 번호 11에 노드 2만 투표 멤버인 구성이 적히고 노드 1과 3은 learner다

#### Scenario: 멤버가 아닌 노드

- **WHEN** 저장된 멤버십에 없는 노드에서 `--yes`로 실행한다
- **THEN** `run this on a node that was a member`를 알리며 실패하고 `cluster.redb`는 그대로다
- **AND** 먼저 만든 사본은 남는다

#### Scenario: 끝난 뒤의 안내

- **WHEN** 구성을 적는 데 성공한다
- **THEN** 적은 항목의 임기와 번호, 사본의 경로를 출력한다
- **AND** 다른 노드는 learner로 남았다가 돌아오면 다시 올라가고, 로그가 맞지 않아 따르지 못하는 노드는 데이터 디렉터리를 치우고 새 토큰으로 합류하라고 알린다

### Requirement: 웹의 정족수 카드는 3과 5만 고르게 하고 상한을 채우지 못하면 알린다

웹의 클러스터 정족수 카드는 상한 3과 5만 고르게 하고, 멤버가 셋 이상인데 상한과 멤버 수 이하의 가장 큰 홀수가 고른 상한보다 적으면 그 수를 알려야
한다(SHALL).

#### Scenario: 상한을 바꾼다

- **GIVEN** 설정에 `voters`가 없다
- **WHEN** 관리자가 5를 고르고 저장한다
- **THEN** 카드는 처음에 3이 골라져 있고, 저장은 `{"voters": 5}` 하나를 보낸다

#### Scenario: 노드가 상한보다 적다

- **GIVEN** 노드 4대에 상한 5다
- **WHEN** 카드를 연다
- **THEN** 투표 멤버가 셋이라는 알림이 보인다

#### Scenario: 멤버가 둘 이하다

- **GIVEN** 노드 2대가 투표 멤버 하나와 learner 하나다
- **WHEN** 카드를 연다
- **THEN** 지금은 저절로 1이고 노드 3대부터 고른 상한까지라고 알리며, 상한을 채우지 못한다는 알림은 없다
- **AND** 3과 5는 그대로 고를 수 있다

#### Scenario: 지금 멤버십

- **GIVEN** 투표 멤버 셋(하나는 위트니스), learner 둘, 관찰 노드 하나가 있다
- **WHEN** 카드를 연다
- **THEN** 역할마다의 수 3·2·1과, 투표 멤버마다 이름·zone·리더 표시·위트니스 표시가 보인다

#### Scenario: 바꿀 권한이 없다

- **WHEN** 설정을 바꿀 권한이 없는 사용자가 카드를 연다
- **THEN** 3과 5의 고르기가 모두 막혀 있다

### Requirement: 웹의 정족수 미리보기는 저장하지 않고 결과를 보인다

웹의 정족수 미리보기는 노드 수·상한·위트니스·강제 차단 방법을 바꾸면 서버와 같은 홀수 규칙으로 멤버 역할과 장애 경우마다의 결과를 다시 보이고
설정을 저장하지 않아야 한다(SHALL).

#### Scenario: 노드 9대에 상한 5

- **WHEN** 노드 9대, 상한 5, 위트니스 없음으로 본다
- **THEN** 투표 멤버 다섯, 예비 멤버 둘, 관찰 노드 둘이고 노드 2대가 함께 꺼져도 계속 돈다

#### Scenario: 노드 4대에 상한 3

- **WHEN** 노드 4대, 상한 3, 위트니스 없음으로 본다
- **THEN** 투표 멤버 셋과 예비 멤버 하나이고, 노드 2대가 함께 꺼지면 관리가 멈추지만 차례로 꺼지면 계속 돈다

#### Scenario: 노드 2대

- **WHEN** 위트니스 없는 노드 2대로 본다
- **THEN** 주 노드가 꺼졌을 때의 결과는 강제 차단 방법이 있으면 대기 노드가 넘겨받음, 없으면 손으로 올려야 함이다

#### Scenario: 노드 2대에 위트니스를 더한다

- **WHEN** 노드 2대의 미리보기에서 위트니스를 켠다
- **THEN** 투표 멤버가 셋이 되고 노드 하나가 꺼져도 계속 돌며, 둘이 함께 꺼지면 관리가 멈춘다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 투표 멤버 상한은 3과 5만 받는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::VOTER_LIMITS` | `crates/orbivisor-api/tests/settings.rs::voters_are_three_or_five` | 시험 |
| 낮은 판의 노드가 있으면 상한을 바꾸지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/cluster.rs::require_current` | — | 코드 |
| 저장된 상한은 3이나 5로 읽는다 | `crates/orbivisor-types/src/settings.rs::voter_limit` `crates/orbivisor-types/src/settings.rs::DEFAULT_VOTERS` | `crates/orbivisor-types/src/settings.rs::voters_are_written_only_when_set` | 시험 |
| 투표 멤버 수는 상한과 노드 수 이하의 가장 큰 홀수에 맞춘다 | `crates/orbivisor-cluster/src/voters.rs::odd_limit` `crates/orbivisor-cluster/src/voters.rs::plan` | `crates/orbivisor-cluster/src/voters.rs::voters_are_kept_odd` | 시험 |
| 한 번에 하나씩, 살아 있는 과반을 지키며 바꾼다 | `crates/orbivisor-cluster/src/voters.rs::plan` `crates/orbivisor-cluster/src/voters.rs::alive_majority` `crates/orbivisor-cluster/src/voters.rs::VoterKeeperConfig` | `crates/orbivisor-cluster/src/voters.rs::nothing_changes_without_a_live_majority` `crates/orbivisor-cluster/tests/voters.rs::nothing_changes_without_a_majority` | 시험 |
| 모자라면 건강하고 따라잡은 learner를 영역이 겹치지 않게 올린다 | `crates/orbivisor-cluster/src/voters.rs::pick` `crates/orbivisor-cluster/src/voters.rs::caught_up` | `crates/orbivisor-cluster/src/voters.rs::learners_are_promoted_up_to_the_limit_preferring_other_zones` `crates/orbivisor-cluster/src/voters.rs::only_healthy_caught_up_learners_are_promoted` | 시험 (실기 미확인) |
| 넘치면 정해진 차례로 하나를 내려 learner로 남긴다 | `crates/orbivisor-cluster/src/voters.rs::pick` `crates/orbivisor-cluster/src/voters.rs::change_members` | `crates/orbivisor-cluster/src/voters.rs::extra_voters_are_demoted_from_crowded_zones_but_never_the_leader_or_a_witness` `crates/orbivisor-cluster/tests/voters.rs::seven_nodes_keep_five_voters_spread_over_zones` | 시험 (실기 미확인) |
| 새 리더는 처음 10초 동안 줄이지 않는다 | `crates/orbivisor-cluster/src/voters.rs::tick` `crates/orbivisor-cluster/src/voters.rs::pick` | `crates/orbivisor-cluster/src/voters.rs::a_new_leader_does_not_demote_a_live_voter_on_stale_health` `crates/orbivisor-cluster/tests/voters.rs::a_new_leader_does_not_demote_live_voters_while_dead_ones_look_healthy` | 시험 |
| 오프라인 투표 멤버는 대신할 learner가 있을 때만 바꾼다 | `crates/orbivisor-cluster/src/voters.rs::pick` | `crates/orbivisor-cluster/src/voters.rs::six_nodes_replace_a_dead_voter_in_one_change` `crates/orbivisor-cluster/src/voters.rs::an_offline_voter_is_replaced_by_a_learner_in_one_change` `crates/orbivisor-cluster/tests/voters.rs::an_offline_voter_without_a_replacement_stays_a_voter` | 시험 |
| 위트니스는 늘 투표 멤버이고 상한에 센다 | `crates/orbivisor-cluster/src/voters.rs::pick` | `crates/orbivisor-cluster/src/voters.rs::witnesses_are_always_voters_and_count_toward_the_limit` | 시험 |
| 위트니스는 뒤처진 투표 멤버의 요청을 거절하고 리더 소식이 끊겼을 때만 선거에 나선다 | `crates/orbivisord/src/member.rs::raft_config` `crates/orbivisor-peer/src/server.rs::vote` `crates/orbivisor-cluster/src/cluster.rs::vote` `crates/orbivisor-cluster/src/bridge.rs::run_witness` `crates/orbivisor-cluster/src/bridge.rs::leader_is_gone` `crates/orbivisor-cluster/src/bridge.rs::stand` | `crates/orbivisor-cluster/tests/witness.rs::a_witness_stays_down_while_the_leader_is_alive` `crates/orbivisor-cluster/tests/witness.rs::a_witness_hands_over_records_only_it_has` `crates/orbivisor-cluster/tests/witness.rs::witnesses_never_become_leader` `crates/orbivisor-cluster/tests/witness.rs::the_other_node_takes_over_when_the_leader_stops` `crates/orbivisord/src/member.rs::a_witness_does_not_stand_for_election` | 시험 |
| 위트니스 리더는 기록을 더 쓰지 않고 인계를 기다린다 | `crates/orbivisor-cluster/src/leader.rs::execute` `crates/orbivisor-cluster/src/bridge.rs::run_witness` | `crates/orbivisor-cluster/tests/witness.rs::a_witness_makes_an_older_node_take_over` `crates/orbivisor-cluster/tests/witness.rs::a_witness_restarted_while_leading_hands_over` | 시험 |
| 일반 투표 멤버는 위트니스의 현 임기 기록을 적용한 뒤 차례로 이어받는다 | `crates/orbivisor-cluster/src/bridge.rs::run_member` `crates/orbivisor-cluster/src/bridge.rs::stand` `crates/orbivisor-cluster/src/cluster.rs::set_elect` | `crates/orbivisor-cluster/tests/witness.rs::a_witness_hands_over_records_only_it_has` `crates/orbivisor-cluster/tests/witness.rs::a_witness_hands_over_to_one_of_several_nodes` | 시험 |
| 위트니스는 QEMU와 API 없이 돈다 | `crates/orbivisord/src/member.rs::start_witness` `crates/orbivisord/src/bootstrap.rs::register_witness` | `crates/orbivisord/tests/cluster.rs::a_witness_votes_but_never_leads_or_runs_vms` `crates/orbivisord/src/bootstrap.rs::witness_registration_records_only_the_role_and_architecture` | 시험 |
| 모든 멤버가 `voter-limit`를 알릴 때만 리더가 투표 멤버를 고른다 | `crates/orbivisor-cluster/src/voters.rs::blocking_members` `crates/orbivisor-cluster/src/voters.rs::tick` | `crates/orbivisor-cluster/tests/voters.rs::seven_nodes_keep_five_voters_spread_over_zones` `crates/orbivisor-cluster/tests/voters.rs::a_learner_that_never_registered_does_not_stop_the_keeper` | 시험 |
| 노드는 리더가 고르지 않을 때만 스스로 승격을 요청한다 | `crates/orbivisord/src/member.rs::picks_voters` `crates/orbivisord/src/member.rs::promote_until_voter` `crates/orbivisord/src/member.rs::leader_picks_voters_after_join` `crates/orbivisor-cluster/src/voters.rs::leader_manages_voters` | `crates/orbivisord/src/member.rs::a_joining_node_follows_the_keepers_rule` | 시험 |
| 끊긴 멤버십 변경은 리더가 마무리한다 | `crates/orbivisor-cluster/src/voters.rs::finish_joint` `crates/orbivisor-cluster/src/leader.rs::remove_member` | `crates/orbivisor-cluster/tests/voters.rs::a_new_leader_finishes_a_joint_change_left_by_the_old_one` `crates/orbivisor-cluster/tests/voters.rs::a_removed_node_does_not_stay_a_learner_when_the_keeper_finishes_first` | 시험 |
| 대기 learner 둘을 넘는 노드는 관찰 노드로 내린다 | `crates/orbivisor-cluster/src/voters.rs::pick` `crates/orbivisor-cluster/src/voters.rs::STANDBY_LEARNERS` `crates/orbivisor-cluster/src/voters.rs::tick` | `crates/orbivisor-cluster/src/voters.rs::extra_standby_learners_become_observers` `crates/orbivisor-cluster/tests/observers.rs::eight_nodes_split_into_voters_standbys_and_an_observer_without_interrupting_writes` `crates/orbivisor-cluster/tests/observers.rs::nobody_becomes_an_observer_until_every_node_knows_the_feature` | 시험 (실기 미확인) |
| 내려갈 노드는 목록에 먼저 적고 멤버십에서 뺀다 | `crates/orbivisor-cluster/src/voters.rs::fix_listed` `crates/orbivisor-cluster/src/voters.rs::write_observers` `crates/orbivisor-cluster/src/leader.rs::execute` | `crates/orbivisor-cluster/tests/three_nodes.rs::a_learner_listed_as_an_observer_while_catching_up_is_not_promoted` `crates/orbivisor-cluster/tests/observers.rs::a_node_demoted_while_cut_off_follows_the_fallback` | 시험 (실기 미확인) |
| 대기 learner가 모자라면 관찰 노드를 되돌린다 | `crates/orbivisor-cluster/src/voters.rs::pick` `crates/orbivisor-cluster/src/voters.rs::return_observer` | `crates/orbivisor-cluster/src/voters.rs::observers_come_back_as_learners_when_standbys_run_short` `crates/orbivisor-cluster/tests/observers.rs::an_observer_returns_through_learner_to_voter_when_voters_die` | 시험 (실기 미확인) |
| 관찰 노드는 투표 멤버를 따르며 읽고 쓴다 | `crates/orbivisor-cluster/src/replica.rs::pick` `crates/orbivisor-cluster/src/replica.rs::consume` `crates/orbivisor-cluster/src/cluster.rs::request_within` `crates/orbivisor-cluster/src/cluster.rs::renew_lease` | `crates/orbivisor-cluster/src/replica.rs::observers_serve_the_same_objects_at_the_same_list_revision` `crates/orbivisor-cluster/src/replica.rs::an_observer_reads_its_own_writes_and_renews_its_lease` `crates/orbivisor-cluster/src/replica.rs::observers_follow_voters_other_than_the_leader` `crates/orbivisor-cluster/src/replica.rs::an_observer_past_the_history_gets_a_snapshot_and_reset` | 시험 (실기 미확인) |
| 따르던 투표 멤버가 쓸모없어지면 다른 투표 멤버로 옮긴다 | `crates/orbivisor-cluster/src/replica.rs::run` `crates/orbivisor-cluster/src/replica.rs::FOLLOW_STALL` `crates/orbivisor-cluster/src/replica.rs::UPSTREAM_LAG_MAX` `crates/orbivisor-cluster/src/cluster.rs::request_within` | `crates/orbivisor-cluster/src/replica.rs::an_observer_moves_to_another_voter_without_reset` `crates/orbivisor-cluster/src/replica.rs::an_observer_leaves_a_lagging_voter_and_renews_its_lease` `crates/orbivisor-cluster/src/replica.rs::a_slow_snapshot_catch_up_is_not_cut_off_by_lag_checks` | 시험 (실기 미확인) |
| 관찰 노드의 상태는 뒤로 가지 않는다 | `crates/orbivisor-cluster/src/replica.rs::install` `crates/orbivisor-cluster/src/replica.rs::apply` | `crates/orbivisor-cluster/src/replica.rs::an_older_snapshot_from_the_upstream_is_not_installed` `crates/orbivisor-cluster/src/replica.rs::a_snapshot_at_the_same_revision_is_not_installed_again` `crates/orbivisor-cluster/src/replica.rs::events_already_applied_are_not_replayed_after_moving` `crates/orbivisor-cluster/src/replica.rs::a_voter_turns_away_an_observer_ahead_of_it` | 시험 (실기 미확인) |
| 지운 관찰 노드에는 그 뒤의 변경을 보내지 않는다 | `crates/orbivisor-cluster/src/follow.rs::FollowGate` `crates/orbivisor-peer/src/server.rs::follow` `crates/orbivisor-cluster/src/leader.rs::unlist_observer` | `crates/orbivisor-peer/tests/grpc.rs::a_removed_observer_stops_receiving_the_feed` `crates/orbivisor-cluster/src/follow.rs::the_gate_closes_at_the_frame_that_unlists_the_caller` | 시험 (실기 미확인) |
| 노드는 목록에 맞춰 역할을 바꾸고 다시 켜도 그 역할로 뜬다 | `crates/orbivisor-cluster/src/roles.rs::decide` `crates/orbivisor-cluster/src/cluster.rs::become_observer` `crates/orbivisor-cluster/src/cluster.rs::become_member` | `crates/orbivisor-cluster/src/cluster.rs::a_learner_becomes_an_observer_and_back_but_a_voter_does_not` `crates/orbivisor-cluster/src/cluster.rs::an_observer_rejoins_raft_only_after_applying_the_log_it_dropped` `crates/orbivisor-cluster/tests/observers.rs::a_restarted_observer_resumes_from_its_revision` | 시험 (실기 미확인) |
| 꺼진 사이 내려진 노드는 투표 멤버에게 역할을 묻는다 | `crates/orbivisor-cluster/src/roles.rs::decide` `crates/orbivisor-cluster/src/cluster.rs::role_from_voters` | `crates/orbivisor-cluster/tests/observers.rs::a_node_demoted_while_cut_off_follows_the_fallback` | 시험 (실기 미확인) |
| `recover-quorum`은 멈춘 노드에서 `--yes` 없이는 보이기만 한다 | `crates/orbivisord/src/main.rs::recover_quorum` `crates/orbivisor-cluster/src/recover.rs::inspect` `crates/orbivisor-cluster/src/recover.rs::describe` | — | 코드 |
| `recover-quorum --yes`는 이 노드를 유일한 투표 멤버로 만든다 | `crates/orbivisord/src/main.rs::recover_quorum` `crates/orbivisor-cluster/src/recover.rs::force_single_voter` | `crates/orbivisor-cluster/tests/recover.rs::a_lone_survivor_takes_over_after_losing_the_majority` `crates/orbivisor-cluster/src/recover.rs::a_cut_off_joint_change_becomes_a_single_voter` | 시험 (실기 미확인) |
| 웹의 정족수 카드는 3과 5만 고르게 하고 상한을 채우지 못하면 알린다 | `web/src/settings/VotersSection.tsx::VotersSection` `web/src/settings/VotersSection.tsx::LiveMembers` | `web/src/settings/VotersSection.test.tsx` | 시험 |
| 웹의 정족수 미리보기는 저장하지 않고 결과를 보인다 | `web/src/settings/quorumModel.ts::quorumPreview` `web/src/settings/quorumModel.ts::oddVoters` `web/src/settings/QuorumPreview.tsx::QuorumPreview` | `web/src/settings/quorumModel.test.ts` `web/src/settings/VotersSection.test.tsx` | 시험 |

## 확인 메모

- **투표 경로** — `crates/orbivisor-peer/src/server.rs`와 시험용 `crates/orbivisor-cluster/src/memnet.rs` 모두 수신 노드의 투표 처리를 거친다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-02-ha-fencing-witness-design.md` 2절과 계획 22가 위트니스를 만들었다.
  - 계획 197의 설계 `docs/superpowers/specs/2026-12-30-plan197-witness-handover-design.md`가 위트니스에만 남은 기록을 넘길 때의 예외를 더했다. `docs/guide/ha.md`의 소요 시간은 예시이며, 옛 판 시험은 일반 노드에서 `LeaderBridge`를 멈춰 대신했다.
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 5절과 계획 47이 상한 `voters`와 리더의 승격·강등을, 6절과 계획 48이 관찰
    노드를 만들었다. 구현하며 달라진 것은 같은 문서 14절(계획 47)과 15절(계획 48)에 있다. 두 계획의 본문은 통독하지 않았다.
  - 계획 111-4가 `orbivisord recover-quorum`을, 2026-12-21의 변경이 홀수 규칙과 기능 `single-voter`를, 계획 142가 상한 1을 빼고 정족수 미리보기를
    더했다(코드 주석과 안내서로 짝을 맞췄다).
- **실기 확인**:
  - 계획 47의 실행 후 기록이 "`[node] zone`은 테스트 VM에서 하지 않았다"고 적어, zone을 보고 올리고 내리는 두 요구사항에 `(실기 미확인)`을 붙였다. 같은 기록은
    두 노드의 `voter-limit` 알림과 경고 로그, 상한 바꾸기는 테스트 VM에서 보았다고 한다.
  - 계획 48이 테스트 VM은 "노드 둘이라 관찰 노드가 생기지 않는다"고 적고 실행 후 기록도 "노드 둘이라 관찰 노드 없음"이라고 해, 관찰 노드가 있어야 하는 요구사항 9개에
    붙였다. 관찰 노드를 실제로 띄운 기록은 한 프로세스 안의 규모 시험과 한 기계에 데몬 32~64개를 띄운 `docs/scale.md`의 측정뿐이다.
  - `docs/guide/cluster.md`의 "정족수를 잃었을 때 되살리기"가 `recover-quorum`을 "실험실 노드에서는 돌리지 않았다"고 적어 `--yes` 요구사항에 붙였다. 보기만 하는 쪽은
    그 뒤의 계획 143 기록이 실험실 노드(svc02)의 옆 데이터 디렉터리에서 "`recover-quorum`(보기만)으로" 마지막 로그와 투표 멤버를 확인했다고 적어 붙이지 않았다.
    안내서의 문장은 이 기록보다 앞선 것이다.
- **문서와 코드의 차이**:
  - `crates/orbivisor-types/src/node.rs`의 `SINGLE_VOTER` 주석(계약 목록 `feature:single-voter`의 설명도 같다) — 모든 노드가 알리면 `voters` 1을 받고 아니면
    409 `cluster_upgrading`이라고 한다 — 1은 늘 400 `invalid_request`다. 이 기능 이름은 노드가 알리기만 하고 보는 곳이 없다(시험과 목록뿐). 같은 주석은 옛
    기본값을 5로 적었다. 앵커 — `crates/orbivisor-api/src/settings.rs::patch_settings`, `crates/orbivisor-types/src/settings.rs::VOTER_LIMITS`.
  - `docs/architecture.md` 노드 수 비교 표와 낱말 표 — 투표 멤버가 3/5/7이라고 한다 — 고를 수 있는 것은 3·5뿐이고 7은 5로 본다(같은 문서 3.5는 맞다). 앵커 —
    `crates/orbivisor-types/src/settings.rs::voter_limit`.
  - `docs/guide/cluster.md` "대규모 클러스터" — 투표 멤버는 늘 홀수이고 노드 2대 이하는 1이라고 한다 — 일반 노드 하나와 위트니스 하나면 둘 다 투표 멤버로 남는다(같은
    절의 권장 "노드 1~2대 저절로 1(위트니스를 더하면 3)"도 노드 1대에서는 둘이다). 등록하지 못한 learner처럼 올릴 수 없는 노드가 섞여도 넷 같은 짝수가 된다. 앵커 —
    `crates/orbivisor-cluster/src/voters.rs::pick`.
  - 같은 절 — 진행이 3초 넘게 없으면 다른 투표 멤버로 다시 붙는다고 한다 — 진행을 받다가 멈춘 노드는 건너뛸 목록에 넣지 않아 먼저 같은 노드를 다시 고르고,
    거기서 붙지 못하거나 아무 진행도 받지 못한 뒤에 다른 노드로 간다. 앵커 — `crates/orbivisor-cluster/src/replica.rs::run`.
  - 가용성·규모 설계 5절 — 상한은 `3|5|7`이고 기본은 5, 노드가 적으면 모두 투표 멤버이며, 오프라인 투표 멤버는 내린 뒤 다른 노드를 올린다고 한다 — 상한은 3·5, 기본
    3, 홀수로 맞추고, 대신할 learner가 있을 때만 변경 한 번으로 바꾼다. 같은 문서 14절은 오프라인 교체를 고쳐 적었지만 상한 3·5·7과 기본 5는 그대로다. 앵커 —
    `crates/orbivisor-cluster/src/voters.rs::pick`, `crates/orbivisor-types/src/settings.rs::DEFAULT_VOTERS`.
  - `docs/guide/cluster.md` "대규모 클러스터"와 가용성·규모 설계 15절 — 새 노드는 learner로 들어와 따라잡은 뒤 관찰 노드로 내려간다고 한다 — 따라잡았는지를 조건으로 보지
    않고, 같은 zone이면 따라잡지 못한 learner를 먼저 내린다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::pick`.
  - `docs/guide/ha.md` 경우 표 12·13번 — 위트니스 없는 노드 둘이 서로 끊기거나 넷이 2:2로 갈리면 어느 쪽도 과반수가 아니라고 한다 — 홀수 규칙으로 맞춘 뒤에는 노드 둘의 투표
    멤버가 하나라 그 노드 쪽이 과반이고, 넷이면 투표 멤버가 셋이라 둘을 가진 쪽이 과반이다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::odd_limit`.
  - `docs/superpowers/specs/2026-11-02-ha-fencing-witness-design.md` 2절 — 위트니스의 Node 등록은 온라인과 아키텍처만 적고 승격은 일반 노드와 같다고 한다 — 판·시작
    시각·데이터 형식·기능·클러스터 링크도 적고, 모든 멤버가 `voter-limit`를 알면 스스로 승격을 요청하는 것은 위트니스뿐이다. 앵커 —
    `crates/orbivisord/src/bootstrap.rs::register_witness`, `crates/orbivisord/src/member.rs::promote_until_voter`.
  - `recover-quorum --yes`의 출력, `docs/guide/cluster.md` "정족수를 잃었을 때 되살리기", `crates/orbivisor-cluster/src/recover.rs`의 머리 주석 — 더 긴 커밋된 로그를 가진 노드는 충돌해
    따르지 못한다고 한다 — openraft 0.9.25에서 커밋 위치 안의 로그가 어긋났는지 보는 확인은 `debug_assert!`라, `--release` 빌드는 견주지 않고 같은 것으로 본다(대장 `D-557`, `D-556`과
    까닭이 같다). 앵커 — `crates/orbivisord/src/main.rs::recover_quorum`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 투표 멤버 상한은 3과 5만 받는다: "섞인 판에서 1을 고른다"는 기능 `upgrade-it`의 `rolling_upgrade_from_the_previous_build`가 앞 판이 `single-voter`를 모를 때만 단언한다.
  - 한 번에 하나씩…: 실제 간격 1초와 3초(통합 시험은 더 짧은 설정값을 쓴다). 10초·30초·2초 문턱도 다른 요구사항에서 같다.
  - 모자라면…: 로그 64개 문턱.
  - 새 리더는…: 관찰 노드 쪽을 옮기지 않는 것은 순수 셈의 시험만 있다.
  - 위트니스 인계 시험은 당선 결과와 기록 보존을 확인한다. 투표 멤버가 아닌 요청, 2초·200ms·300ms와 시도 횟수, 500ms씩 순서를 늦추는 셈, 새 소식과 선거 보류 조건은 코드로만 확인했다.
  - 위트니스 리더가 거절하는 요청은 `AddVoter`만 직접 시험한다. `Write`, 리더 주소·id 생략, 리스·VIP·읽기 확인을 받거나 거절하는 시점, 1.5초·12초 경계는 직접 단언하지 않는다.
  - 위트니스는 QEMU와 API 없이 돈다: Task·스토리지 서비스를 띄우지 않는 것.
  - 모든 멤버가…: 임기마다 한 번인 경고 로그.
  - 노드는 리더가 고르지 않을 때만…: 다시 시도하는 간격, "처음 합류한 노드"의 10초 기다림, "위트니스"(시험은 판단 함수만 본다).
  - 대기 learner 둘을…: "learner가 몰린 zone"의 따라잡지 못한 6을 먼저 내리는 것.
  - 내려갈 노드는…: 2초와 10초의 기다림, "내리는 중에 리더가 바뀌었다", "투표 멤버가 목록에 있다".
  - 대기 learner가 모자라면…: "되돌리다 끊겼다".
  - 관찰 노드는 투표 멤버를 따르며…: "적용이 늦다"에서 쓰기가 성공으로 돌아오는 것.
  - 따르던 투표 멤버가…: 아무것도 오지 않는 3초(`crates/orbivisor-cluster/src/replica.rs::split_batches_are_applied_at_once`가 멈춘 연결을 버리고 다시 붙는 길을 지나지만 3초를
    재지 않는다), 90%라는 값.
  - `recover-quorum --yes`는…: 사본 파일과 "멤버가 아닌 노드"의 남는 사본, "끝난 뒤의 안내"(시험은 저장소 함수만 본다).
- **다루지 않는 것**:
  - 노드의 합류·탈퇴·빼기와 뺀 노드의 새 호출을 거절하는 것, 역할을 합류할 때 정하고 위트니스에서 만들기를 막는 것, 떠난 뒤 남는 투표 멤버의 조건, `GET /cluster`의 `role`과 `cluster status`의 투표 멤버 경고 —
    `cluster-membership`
  - 노드 2대의 자동 넘겨받기와 손으로 올리기(정족수 카드 안의 넘겨받기 판 포함), 켜질 때 상대에게 묻고 선거를 끄는 것 — `two-node-failover`
  - 리스 표와 `online`·오프라인 판정, 리더 확인 묶기 — `node-liveness`
  - 멤버십과 관찰 노드 목록의 링크를 노드 설정에 맞추기 — `multi-link`
  - 헬스 체크에서 관찰 노드의 `quorum`, 위트니스에 `api` 역할을 주지 못하는 것 — `api-availability`
  - 레이블 `zone`을 적는 노드 설정과 레이블 바꾸기 — `nodes`
  - `PATCH /settings`의 권한·`If-Match`·감사와 `settings set`의 값 읽기 — `cluster-settings`, 설정 화면의 저장 막대 — `settings-ui`
  - 위트니스를 배치에서 빼기 — `placement-rules`, VM의 노드로 위트니스를 준 요청 — `vm-config`, 위트니스를 더한 장애 시뮬레이션 — `ha-simulation`
  - 상태 백업에서 노드 하나로 되살리기 — `cluster-restore`, 판과 기능을 알리는 공통 규칙과, 상한 쓰기를 막는 판의 조건("기능 이름이 없는 새 칸은 이 빌드보다 낮은 노드가 없을 때만 쓴다") — `version-compat`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 위트니스가 둘이고 상한이 3이면 일반 노드가 셋 이상이어도 투표하는 일반 노드가 하나만 남는다. 지금 동작 — 위트니스를 모두 올린 뒤 목표를 넘는 만큼 일반 노드를
    내리며, 일반 투표 멤버가 하나가 될 때까지 내린다. 그 하나(리더)가 죽으면 위트니스 둘은 후보로 나서지 않고 learner는 투표하지 않아 리더가 생기지 않는다. 의심하는 까닭 —
    같은 함수의 주석은 위트니스만 투표 멤버로 남기지 않으려 하고, 위트니스를 더하는 목적은 노드 하나의 장애를 견디는 것이다. 설계 5절은 "위트니스는 늘 투표 멤버이고 상한에 센다"고만 적고 이 결과를 다루지 않는다. 합류가 위트니스 수를 막지 않으며, CLI의
    `cluster status`가 이 모양을 경고할 뿐이다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::pick`.
  - 결함 의심: 정족수 미리보기가 노드 1대와 위트니스에서 서버와 다른 역할을 보인다. 지금 동작 — 투표 멤버를 위트니스 하나로 세고 일반 노드를 예비 멤버로 보인다. 의심하는
    까닭 — 서버는 두 노드를 모두 투표 멤버로 두고, 미리보기의 주석은 서버 규칙을 옮겼다고 한다. 같은 구성에서 정족수 카드도 지금 투표 멤버가 저절로 1이라고 알린다. 앵커 —
    `web/src/settings/quorumModel.ts::quorumPreview`, `web/src/settings/VotersSection.tsx::VotersSection`.
  - 결함 의심: 리더가 관찰 노드 목록을 쓸 때마다 클러스터 CPU 기준(`cpu_baselines`)이 지워진다. 지금 동작 — 관찰 노드로 내리거나 되돌릴 때, 투표 멤버를 목록에서 뺄 때, 관찰
    노드의 링크를 고칠 때 클러스터 상태를 새로 만들며 그 칸을 빈 값으로 넣고, 저장소는 상태를 통째로 바꾼다. 리더의 정리 작업(기본 10초)이 다시 셈할 때까지 켜는 `cluster`
    모델 VM은 기준이 없는 것으로 풀리고, 다시 셈한 기준은 앞 기록(`since`·`previous`)을 잃고 바뀐 것으로 기록된다. 의심하는 까닭 — 같은 상태를 고치는 `unlist_observer`와
    기준을 쓰는 `try_record`는 읽은 상태에서 자기 칸만 바꾼다. 앵커 — `crates/orbivisor-cluster/src/voters.rs::write_observers`.
  - 결함 의심: 위트니스에서도 `recover-quorum --yes`가 된다. 지금 동작 — 위트니스를 유일한 투표 멤버로 적고 다시 켜면 스스로 리더가 된다고 알리지만, 위트니스는 후보로 나서지 않아
    리더가 생기지 않는다. 의심하는 까닭 — 출력과 실제가 다르고, 떠나기는 위트니스만 남는 것을 거절한다. 앵커 — `crates/orbivisord/src/main.rs::recover_quorum`,
    `crates/orbivisord/src/member.rs::raft_config`.
  - 결함 의심: 멤버가 둘인 클러스터에서는 되살린 노드가 스스로 리더가 되지 않을 수 있다. 지금 동작 — 되살리면 단독 투표 멤버와 learner 하나가 되어 켜질 때 노드 2대 넘겨받기의
    확인에 걸리고, 상대가 답하지 않으면 선거를 끈 채 떠서 손으로 올리거나 상대를 강제 차단해야 풀린다. 일반 노드 하나와 위트니스 하나였어도 같다. 의심하는 까닭 — 명령의 출력과
    안내서는 켜면 혼자 리더가 된다고만 한다. 앵커 — `crates/orbivisord/src/failover_boot.rs::guard`, `crates/orbivisor-cluster/src/twonode.rs::pair_of`.
  - 결함 의심: 미리보기의 처음 값이 지금 클러스터와 다를 수 있다. 지금 동작 — 노드 수 선택지가 9까지라 일반 노드가 10대 이상이면 맞는 선택지가 없고, 위트니스는 있음과 없음뿐이라
    둘 이상도 하나로 센다. 의심하는 까닭 — 화면의 주석은 처음 값이 지금 클러스터라고 한다. 앵커 — `web/src/settings/QuorumPreview.tsx::NODE_COUNTS`,
    `web/src/settings/VotersSection.tsx::VotersSection`.
  - 의문: 되살릴 노드를 고르는 안내가 로그의 임기를 말하지 않는다. 안내서는 번호가 가장 큰 노드를, 명령은 로그가 가장 긴 노드를 고르라고 하지만, 로그의 앞뒤는 임기를 먼저 보고
    번호를 본다. 설계 `docs/superpowers/specs/2026-12-16-plan111-tech-debt.md`도 "로그가 가장 긴 노드"라고만 적어, 임기를 일부러 뺀 것인지 정하지 못했다. 앵커 —
    `crates/orbivisord/src/main.rs::recover_quorum`.
  - 의문: 등록하지 못한 learner가 있으면 투표 멤버는 고르지만 `observer`를 알리지 않은 것으로 세어 관찰 노드로는 아무도 내리지 않는다. 설계 15절은
    모든 Raft 구성원이 알릴 때만 내린다고 적지만, 14절이 `voter-limit`에 둔 예외를 `observer`에도 둘지는 말하지 않는다. 앵커 —
    `crates/orbivisor-cluster/src/voters.rs::tick`.
  - 결함 의심(대장 `Q-675`, 확신 중간): 되살린 뒤 어긋난 커밋 로그를 가진 노드가 거절되지 않고 갈라진 채 따를 수 있다. 지금 동작 — 고친 노드보다 더 긴 커밋된 로그를 가진 노드가
    돌아오면, 배포 빌드는 커밋 위치 안의 어긋난 로그를 같은 것으로 보아 오류가 없다. 의심하는 까닭 — 명령과 안내서는 따르기를 거절하는 노드를 치우라고 하는데 그 신호가 나타나지
    않는다. `two-node-failover`의 대장 `Q-665`와 뿌리가 같다. 코드와 openraft 0.9.25 원본을 읽은 것이고 돌려 보지 않았다. 앵커 — `crates/orbivisord/src/main.rs::recover_quorum`,
    `crates/orbivisor-cluster/src/recover.rs::force_single_voter`.
  - 대장 `Q-668`(`two-node-failover`): `rejoin` 표시가 남은 노드에서 `recover-quorum --yes`로 고친 저장소는 다음에 뜰 때 옮겨지고 빈 저장소로 뜬다.
