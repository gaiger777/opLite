# two-node-failover

> 기준 main `6f633c4b` (2026-12-24) · 도메인 cluster · 계보 계획 142 · 안내서 `docs/guide/cluster.md#노드-2대-자동-넘겨받기`

## Purpose

위트니스 없이 노드가 꼭 2대인 클러스터는 투표 멤버가 하나(주 노드)이고 다른 하나는 대기 노드(learner)다. 이 capability는 주 노드가 답하지 않을 때
대기 노드가 주 노드의 전원을 끈 것을 확인하고 단독 투표 멤버가 되는 일, 사람이 손으로 올리는 일, 옛 주 노드가 돌아와 새 주 노드를 따르는 일을 다룬다.
세 번째 노드나 위트니스 없이 작은 클러스터를 운영하는 관리자가 쓰며, 두 노드가 함께 주 노드가 되는 것보다 멈추는 쪽을 고른다.

## Requirements

### Requirement: 멤버가 꼭 둘이고 투표 멤버가 하나일 때만 넘겨받기를 한다

돌아오는 중이 아닌 노드는 Raft 멤버십에 자신과 다른 노드 하나만 있고 투표 멤버가 하나일 때만 상대를 살피고, 그 밖에는 자리를 `off`로 알리고 아무것도
하지 않아야 한다(SHALL).

#### Scenario: 노드 2대

- **GIVEN** 멤버십이 투표 멤버 `n1`과 learner `n2`다
- **WHEN** 두 노드가 자기 자리를 본다
- **THEN** `n1`은 `primary`, `n2`는 `standby`다

#### Scenario: 세 번째 멤버나 위트니스가 있다

- **WHEN** 멤버십의 노드가 셋이거나, 일반 노드와 위트니스가 둘 다 투표 멤버이거나, 노드가 하나뿐이다
- **THEN** 넘겨받기의 짝으로 보지 않고 자리는 `off`다

### Requirement: 넘겨받기 상태는 답한 노드의 것이다

API는 `cluster.read`가 있는 사용자의 `GET /cluster/failover`에 요청을 받은 노드 자신의 자리와 상대, 상대가 답하는지, 넘겨받지 못하는 까닭을 200으로
답해야 한다(SHALL).

#### Scenario: 대기 노드에 묻는다

- **GIVEN** 주 노드 `n1`이 답하지 않은 지 75초이고 `n1`에 강제 차단 방법이 없다
- **WHEN** 대기 노드의 `GET /cluster/failover`를 부른다
- **THEN** 200이고 `role`은 `standby`, `peer`는 `n1`, `peer_reachable`은 `false`, `unreachable_secs`는 75, `problem`은 `no_fencing`, `can_promote`는 `true`다
- **AND** `takeover_after_secs`는 상대가 이만큼 답하지 않으면 넘겨받는다는 초다

#### Scenario: 노드가 둘이 아니다

- **WHEN** 노드 3대인 클러스터에서 부른다
- **THEN** 200이고 `role`은 `off`, `can_promote`는 `false`이며 다른 칸은 없다

#### Scenario: 권한이 없다

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 연결 실패와 시간 초과만 답 없음으로 센다

노드는 상대에게 자리를 묻고(호출마다 2초까지 기다린다) 그 묻기가 끝나면 2초 뒤 다시 물으며, 연결 실패나 시간 초과일 때만 상대가 답하지 않은 것으로
세어야 한다(SHALL).

#### Scenario: 상대가 거절한다

- **GIVEN** 상대가 이 노드를 멤버로 보지 않아 `PermissionDenied`로 답한다
- **WHEN** 넘겨받을 시간이 지난다
- **THEN** `peer_reachable`은 `true`이고 `can_promote`는 `false`이며 상대의 전원을 끄지 않는다

#### Scenario: 상대가 앞 판이다

- **GIVEN** 롤링 업그레이드 중이라 상대가 이 물음을 몰라 `Unimplemented`로 답한다
- **WHEN** 넘겨받을 시간이 지난다
- **THEN** 살아 있는 것으로 보아 전원을 끄지 않고 다시 시작하지도 않는다

#### Scenario: 답 없음으로 세는 것

- **WHEN** 묻기가 `Unavailable`, `DeadlineExceeded`, `Cancelled`, `Unknown`으로 끝난다
- **THEN** 답하지 않은 것으로 세고, 상대가 한 번이라도 다시 답하면 처음부터 다시 센다

### Requirement: 기다리는 시간은 상대의 강제 차단 시간보다 30초 길고 60초 이상이다

노드는 상대의 `status.ha.fence_after_secs`(없으면 30초)에 30초를 더한 값과 60초 가운데 긴 쪽을 넘겨받기 전의 기다림으로 써야 한다(SHALL).

#### Scenario: 두 프로필

- **WHEN** 상대의 `fence_after_secs`가 `fast`의 10이거나 `safe`의 30이다
- **THEN** 둘 다 60초를 기다린다

#### Scenario: 길게 적은 값

- **WHEN** 상대의 `fence_after_secs`가 90이다
- **THEN** 120초를 기다리고 `takeover_after_secs`는 120이다

### Requirement: 대기 노드는 주 노드가 꺼진 것을 확인한 뒤에만 스스로 넘겨받는다

대기 노드는 주 노드가 기다리는 시간 동안 답하지 않으면 주 노드의 강제 차단 방법으로 전원을 끄고, 꺼진 것을 확인한 뒤에만 넘겨받기를 시작해야
한다(SHALL).

#### Scenario: 주 노드가 멈췄다

- **GIVEN** 주 노드 `n1`에 명령 방식의 강제 차단이 있고, 대기 노드가 뜬 뒤 `n1`이 답한 적이 있다
- **WHEN** `n1`이 답하지 않은 채 기다리는 시간이 지난다
- **THEN** 대기 노드가 `n1`의 전원을 끄고, 꺼진 것을 읽은 뒤 스스로 다시 시작해 단독 투표 멤버가 된다
- **AND** 기다리는 시간이 지나기 전에는 전원을 건드리지 않는다

#### Scenario: 그 사이 주 노드가 답한다

- **WHEN** 기다리는 시간이 지나기 전에 주 노드가 다시 답한다
- **THEN** 아무것도 끄지 않고 `standby`로 남는다

### Requirement: 끄지 못하면 넘겨받지 않고 까닭을 알린다

노드는 상대에게 강제 차단 방법이 없으면 `problem`을 `no_fencing`으로, 모든 방법이 끄지 못했거나 꺼진 것을 확인하지 못하면 `fence_failed`로 알리고
넘겨받지 않은 채 60초마다 다시 해 보아야 한다(SHALL).

#### Scenario: 강제 차단 방법이 없다

- **GIVEN** 주 노드에 강제 차단 설정이 없다
- **WHEN** 주 노드가 기다리는 시간 넘게 답하지 않는다
- **THEN** `problem`은 `no_fencing`이고 `can_promote`는 `true`이며 대기 노드는 다시 시작하지 않는다

#### Scenario: 꺼진 것을 확인하지 못한다

- **WHEN** 끄기를 요청한 뒤 방법마다 15초 안에 전원이 꺼진 것을 읽지 못한다
- **THEN** `problem`은 `fence_failed`이고 60초 뒤 다시 끈다
- **AND** 상대가 다시 답하면 `problem`이 없어진다

#### Scenario: 끄기가 거듭 실패한다

- **WHEN** 상대가 답하지 않는 동안 끄기가 몇 번이고 실패한다
- **THEN** 횟수 상한 없이 60초마다 다시 끈다
- **AND** 리더의 강제 차단과 달리 `node-power-off` Task를 만들지 않고, 실패한 시도는 감사 기록 없이 로그와 `problem`에만 남는다

### Requirement: 주 노드의 답을 받은 적이 없는 대기 노드는 스스로 넘겨받지 않는다

대기 노드는 데몬이 뜬 뒤 주 노드에게서 자리를 답받은 적이 없으면, 주 노드가 답하지 않아도 전원을 끄지 않고 `problem`을 `not_seen`으로 알려야
한다(SHALL).

#### Scenario: 오래 꺼져 있던 대기 노드

- **GIVEN** 주 노드가 꺼진 뒤 대기 노드가 켜져 주 노드의 답을 한 번도 받지 못했고, 주 노드에는 강제 차단 방법이 있다
- **WHEN** 기다리는 시간이 지난다
- **THEN** `problem`은 `not_seen`이고 주 노드의 전원을 끄지 않는다
- **AND** `can_promote`는 `true`라 손으로는 올릴 수 있다

### Requirement: 손으로 올리기는 `cluster.admin`만 한다

API는 루트의 `cluster.admin`이 없는 사용자의 `POST /cluster/promote`를 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **WHEN** `cluster.read`만 있는 사용자가 `{"confirm": "n1"}`로 `POST /cluster/promote`를 부른다
- **THEN** 403 `forbidden`이고 노드의 자리는 그대로다

### Requirement: 손으로 올리기는 상대가 10초 이상 답하지 않을 때만 받는다

API는 요청을 받은 노드가 대기 노드나 붙잡힌 노드이고 마지막으로 물었을 때 상대가 답하지 않은 지 10초 이상일 때만(`can_promote`가 `true`)
`POST /cluster/promote`를 202로 받고, 아니면 409 `failover_not_now`로 거절해야 한다(SHALL).

#### Scenario: 상대가 답한다

- **GIVEN** 주 노드가 답하고 있다
- **WHEN** 대기 노드에 `{"confirm": "n1"}`로 `POST /cluster/promote`를 부른다
- **THEN** 409 `failover_not_now`다

#### Scenario: 올릴 자리가 아니다

- **WHEN** 주 노드나 노드 3대인 클러스터의 노드에 부른다
- **THEN** 409 `failover_not_now`이고 메시지는 `this node is not a standby or a held voter of a two-node cluster`다

#### Scenario: 강제 차단 없이 올린다

- **GIVEN** 주 노드 `n1`이 10초 이상 답하지 않고 강제 차단 방법이 없다
- **WHEN** 관리자가 대기 노드에 `{"confirm": "n1"}`로 부른다
- **THEN** 202이고, 대기 노드는 전원을 확인하지 않고 다시 시작해 단독 투표 멤버가 된다

#### Scenario: 복구 보류 중

- **GIVEN** 되살린 클러스터가 복구 보류 중이고 상대가 10초 이상 답하지 않는다
- **WHEN** 관리자가 상대의 이름을 적어 부른다
- **THEN** 202로 받는다

### Requirement: 손으로 올리려면 상대 노드의 이름을 그대로 적는다

API는 올릴 수 있는 때라도 `POST /cluster/promote`의 `confirm`이 상대 노드의 이름과 다르면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 자기 이름을 적었다

- **GIVEN** 대기 노드 `n2`가 상대 `n1`을 넘겨받을 수 있다
- **WHEN** `{"confirm": "n2"}`로 부른다
- **THEN** 400 `invalid_request`이고 메시지는 `confirm must be the name of the other node`다

### Requirement: 넘겨받는 대기 노드는 사본을 남기고 자기만 투표 멤버로 고친다

대기 노드는 넘겨받기로 다시 뜰 때 Raft를 띄우기 전에 클러스터 저장소를 `cluster.redb.before-promote-<unix초>`로 베끼고, 더 높은 임기로 자기만 투표
멤버이고 상대는 learner인 구성을 적어야 한다(SHALL).

#### Scenario: 넘겨받은 뒤 쓴다

- **GIVEN** 주 노드가 대기 노드에 보내지 못한 볼륨 기록 `disk-lost`를 혼자 확정한 뒤 꺼졌다
- **WHEN** 대기 노드가 넘겨받아 다시 뜬다
- **THEN** 상대에게 다시 묻지 않고 혼자 리더가 되어 쓰기를 받는다
- **AND** 받아 둔 기록은 남고 `disk-lost`는 없다

### Requirement: 알아볼 수 없는 올라감 표시로는 넘겨받지 않는다

노드는 저장소 디렉터리의 올라감 표시 `promote.json`이 4096바이트를 넘거나 읽을 수 없는 꼴이거나 멤버십의 상대가 아닌 노드를 적었으면, 저장소를 고치지 않고
그 파일을 `promote.json.bad`로 옮겨야 한다(SHALL).

#### Scenario: 깨진 표시

- **GIVEN** `promote.json`의 내용이 JSON이 아니다
- **WHEN** 노드가 뜬다
- **THEN** 표시를 `promote.json.bad`로 옮기고 오류 로그를 남긴 뒤 표시가 없는 것처럼 이어 간다

#### Scenario: 짝이 아니다

- **WHEN** 표시는 멀쩡하지만 클러스터 저장소가 없거나 노드가 둘인 멤버십이 아니다
- **THEN** 저장소를 만들거나 고치지 않는다

### Requirement: 넘겨받은 노드는 감사 기록 하나를 남긴다

넘겨받은 노드는 어느 노드를 어떻게 넘겨받았는지를 담은 감사 기록 `cluster.takeover`를 자기 노드를 대상으로 하나 남겨야 한다(SHALL).

#### Scenario: 전원을 끄고 넘겨받았다

- **WHEN** 대기 노드 `n2`가 명령 방식의 강제 차단으로 `n1`을 끄고 넘겨받아 다시 뜬다
- **THEN** 사용자 없는 `cluster.takeover` 기록의 대상은 `n2`이고 설명은 `took over from n1 (power:command)`다
- **AND** 그 뒤 다시 떠도 같은 기록을 또 남기지 않는다

#### Scenario: 손으로 올렸다

- **WHEN** 사용자 `admin`이 손으로 올렸다
- **THEN** 설명은 `took over from n1 (manual, by admin)`이다

### Requirement: 넘겨받은 뒤의 스냅샷은 새 멤버십을 담는다

넘겨받은 노드는 리더가 되어 자기만 투표 멤버인 멤버십을 적용하면(300초까지 기다린다) 넘겨받기 전의 스냅샷 대신 보낼 Raft 스냅샷을 새로 만들어야
한다(SHALL).

#### Scenario: 옛 주 노드의 저장소가 비었다

- **GIVEN** 대기 노드가 넘겨받기 전에 만든 스냅샷에는 옛 주 노드가 단독 투표 멤버로 적혀 있고, 새 스냅샷 앞의 로그는 지워졌다
- **WHEN** 넘겨받은 뒤 옛 주 노드가 빈 저장소로 떠서 새 스냅샷으로 따라잡는다
- **THEN** 옛 주 노드는 자신이 투표 멤버인 멤버십을 한 번도 보지 않고 learner가 된다

### Requirement: 단독 투표 노드는 상대를 확인하기 전에는 리더가 되지 않는다

노드가 둘인 멤버십의 단독 투표 노드는 올라감 표시를 적용했거나 돌아오는 중인 때가 아니면 뜰 때 Raft를 띄우기 전에 상대에게 자리를 묻고(3초까지), 답이
없거나 거절하거나 어느 쪽이 이어 갈지 정할 수 없는 답이면 선거를 끈 `held` 상태로 떠야 한다(SHALL).

#### Scenario: 대기 노드가 따르고 있다

- **WHEN** 주 노드를 다시 시작했고 대기 노드가 이 노드를 단독 투표 멤버로 안다고 답한다
- **THEN** 평소처럼 떠서 리더가 된다

#### Scenario: 상대가 답하지 않거나 거절한다

- **GIVEN** 이 노드는 꺼지기 전에 리더였다
- **WHEN** 상대가 답하지 않거나 `PermissionDenied`로 답한다
- **THEN** `role`은 `held`이고 선거 제한 시간이 지나도 리더가 되지 않는다
- **AND** 저장된 투표를 리더가 아닌 것으로 고치지 못하면 데몬은 뜨지 않는다

#### Scenario: 상대가 앞 판이다

- **WHEN** 상대가 이 물음을 모르는 앞 판이다
- **THEN** 평소처럼 떠서 리더가 된다

#### Scenario: 상대의 첫 링크만 끊겼다

- **GIVEN** 상대의 클러스터 링크가 둘인데 첫 링크만 끊겼고, 상대는 이 노드를 따르는 대기 노드다
- **WHEN** 주 노드를 다시 시작한다
- **THEN** 뜰 때의 물음은 상대의 첫 링크로만 가므로 답을 받지 못해 `held`로 뜬다
- **AND** 뜬 뒤의 물음은 남은 링크로도 가므로, 대기 노드의 답을 받으면 선거를 켜 `primary`가 된다

#### Scenario: 묻지 않고 뜬다

- **WHEN** 올라감 표시를 적용했거나, 저장소의 멤버십을 읽지 못한다
- **THEN** 상대에게 묻지 않고 선거를 켠 채 뜨며, 멤버십을 읽지 못했으면 경고 로그를 남긴다

### Requirement: 붙잡힌 노드는 상대의 자리를 보고 이어 갈지 물러날지 정한다

`held`인 노드와 뜰 때 상대에게 물은 단독 투표 노드는 상대가 자신을 따르거나 돌아오는 중이거나 넘겨받기를 모르는 앞 판이면 선거를 켜고, 상대가 이미 주
노드면 물러나며, 상대도 `held`인 단독 투표 노드면 임기가 높은 쪽(같으면 node id가 작은 쪽)만 선거를 켜야 한다(SHALL).

#### Scenario: 대기 노드가 나중에 답한다

- **GIVEN** 주 노드가 상대를 확인하지 못해 `held`로 떴다
- **WHEN** 상대가 이 노드를 단독 투표 멤버로 아는 learner라고 답한다
- **THEN** 선거를 켜 다시 리더가 되고 `role`은 `primary`다

#### Scenario: 둘 다 붙잡혔다

- **WHEN** 임기 5인 노드 1과 임기 6인 노드 2가 모두 `held`인 단독 투표 노드로 만난다
- **THEN** 노드 2가 선거를 켜고 노드 1은 물러난다
- **AND** 임기가 같으면 노드 1이 켜고 노드 2가 물러난다

#### Scenario: 답하지 않던 상대가 앞 판으로 답한다

- **GIVEN** 상대가 답하지 않아 `held`로 떴다
- **WHEN** 상대가 이 물음을 모르는 앞 판으로 뜬다
- **THEN** 선거를 켜 리더가 된다

#### Scenario: 상대가 다른 멤버십을 안다

- **WHEN** 상대가 두 노드 모두 투표 멤버인 멤버십을 알린다
- **THEN** 아무것도 하지 않고 2초 뒤 다시 묻는다

#### Scenario: 돌아오는 상대가 단독 투표 멤버로 보인다

- **GIVEN** 상대는 돌아오는 중인데 넘겨받기 전의 스냅샷을 받아 잠깐 자신을 단독 투표 멤버로 알린다
- **WHEN** 임기가 같고 상대의 node id가 더 작다
- **THEN** 물러나지 않고 선거를 켠다

#### Scenario: 상대가 거절한다

- **WHEN** `held`인 노드의 물음에 상대가 `PermissionDenied`로 답한다
- **THEN** 선거를 켜지도 물러나지도 않고 `held`로 남는다
- **AND** `peer_reachable`은 `true`, `can_promote`는 `false`이고 `problem`은 없으며, 거절한 까닭은 경고 로그에 남는다

### Requirement: 답하지 않는 상대 앞에서 붙잡힌 노드는 스스로 풀리지 않는다

`held`인 노드는 상대가 답하지 않는 동안 상대의 전원이 꺼진 것을 확인했거나 관리자가 손으로 올린 때에만 선거를 켜야 한다(SHALL).

#### Scenario: 상대를 끌 방법이 없다

- **GIVEN** 상대에 강제 차단 방법이 없다
- **WHEN** 상대가 기다리는 시간 넘게 답하지 않는다
- **THEN** `role`은 `held`, `problem`은 `no_fencing`이고 클러스터에는 리더가 없다

#### Scenario: 상대를 끈 것을 확인했다

- **GIVEN** 상대 `n2`에 명령 방식의 강제 차단이 있다
- **WHEN** `n2`가 기다리는 시간 넘게 답하지 않아 전원을 끄고 꺼진 것을 읽는다
- **THEN** 데몬을 다시 시작하지 않고 선거를 켜 리더가 되고, 감사 기록 `cluster.takeover`에 `took over from n2 (power:command)`를 남긴다

#### Scenario: 손으로 올린다

- **WHEN** 관리자가 `held`인 노드에 상대의 이름으로 `POST /cluster/promote`를 부른다
- **THEN** 202이고, 데몬을 다시 시작하지 않고 선거를 켜 리더가 된다

### Requirement: 상대가 넘겨받았으면 옛 주 노드는 저장소를 옮겨 두고 빈 저장소로 따른다

옛 주 노드는 상대가 `held`가 아닌 단독 투표 노드라고 답하면 자기 클러스터 저장소를 `cluster.redb.before-rejoin-<unix초>`로 옮기고 빈 저장소로 떠서 새 주
노드의 learner가 되어야 한다(SHALL).

#### Scenario: 꺼졌던 주 노드를 켠다

- **GIVEN** `n2`가 넘겨받아 풀 `after`를 만들었다
- **WHEN** 옛 주 노드 `n1`을 켠다
- **THEN** 옛 저장소를 옮겨 둔 채 `n2`를 따르고 `after`를 읽으며, 투표 멤버는 `n2` 하나다
- **AND** `n1`에만 확정되어 있던 기록은 새 저장소에 없다

#### Scenario: 도는 중에 안다

- **GIVEN** 옛 주 노드의 데몬이 돌고 있다
- **WHEN** 상대가 넘겨받은 단독 투표 노드라고 답한다
- **THEN** 데몬을 다시 시작해 뜰 때의 확인으로 물러난다

#### Scenario: 저장소를 옮기지 못한다

- **WHEN** 뜰 때 상대가 넘겨받은 것을 알았지만 저장소의 이름을 바꾸지 못한다
- **THEN** 옛 저장소로 선거를 끈 채 `held`로 뜨고, 뜬 뒤 상대가 다시 단독 투표 노드라고 답하면 데몬을 다시 시작해 다시 옮겨 본다

### Requirement: 돌아오는 중인 노드는 자리를 `off`로 알리고 손으로 올릴 수 없다

저장소 디렉터리에 `rejoin` 표시가 있는 노드는 따라잡아 표시를 지울 때까지 `role`을 `off`, `can_promote`를 `false`로 알리고(앞 판의 리더를 따를 때만 `role`이
`standby`다) `POST /cluster/promote`를 409 `failover_not_now`로 거절해야 한다(SHALL).

#### Scenario: 따라잡는 중에 본다

- **GIVEN** 옛 주 노드 `n1`이 저장소를 옮기고 `n2`를 따라잡는 중이다
- **WHEN** `n1`의 `GET /cluster/failover`를 부른다
- **THEN** 노드가 둘인 클러스터인데도 `role`은 `off`이고 다른 칸은 `can_promote: false`뿐이며, CLI는 `role: off (not a two-node cluster)`를 찍는다

#### Scenario: 따라잡기 전에 새 주 노드가 꺼진다

- **GIVEN** `n1`이 `n2`를 따라잡기 전에 `n2`가 꺼졌다
- **WHEN** 관리자가 `n1`에 `{"confirm": "n2"}`로 `POST /cluster/promote`를 부른다
- **THEN** 409 `failover_not_now`이고, `n1`은 기다리는 시간이 지나도 스스로 넘겨받지 않는다

### Requirement: 돌아오는 노드는 상대의 노드 간 호출만 받는다

저장소를 옮기고 돌아오는 노드는 멤버십을 받기 전까지 넘겨받은 상대 노드의 노드 간 호출만 받아야 한다(SHALL).

#### Scenario: 다른 노드가 부른다

- **GIVEN** 옛 주 노드가 저장소를 옮기고 빈 저장소로 떴다
- **WHEN** 같은 클러스터 CA의 인증서를 가진, 상대가 아닌 노드가 부른다
- **THEN** `PermissionDenied`로 거절한다

### Requirement: 돌아오는 노드는 리더의 멤버십까지 따라잡아야 선거를 켠다

돌아오는 노드는 다른 노드를 리더로 따르는 learner이고, 멤버십이 그 리더의 것과 같고, 멤버십의 로그 위치도 그 리더의 것 이상임을 확인할 때까지 선거를
끄고 상대의 전원을 건드리지 않아야 한다(SHALL).

#### Scenario: 옛 멤버십이 든 스냅샷을 받았다

- **GIVEN** 새 주 노드가 보낸 스냅샷에 돌아오는 노드가 단독 투표 멤버로 적혀 있다
- **WHEN** 그 스냅샷을 받은 직후 새 주 노드와 3초 동안 끊긴다
- **THEN** 돌아오는 노드는 리더가 되지 않고, 새 주 노드가 리더로 남는다
- **AND** 이어진 뒤 learner로 따라잡으면 선거를 켠다

#### Scenario: 상대가 답하지 않는다

- **GIVEN** 돌아오는 노드의 멤버십이 잠깐 자신을 단독 투표 멤버로 적고 있다
- **WHEN** 상대가 기다리는 시간 넘게 답하지 않는다
- **THEN** 상대를 끄지도, 다시 시작하지도 않는다

#### Scenario: 돌아오는 중 표시를 지우지 못한다

- **WHEN** 따라잡았지만 저장소 디렉터리의 `rejoin` 표시를 지우지 못한다
- **THEN** 선거를 켜지 않고 표시를 남긴 채 다시 해 본다

### Requirement: 옮기다 끊긴 옛 저장소는 다시 뜰 때 마저 옮긴다

노드는 돌아오는 중 표시가 있는데 저장소가 여전히 자신을 단독 투표 멤버로 적고 있으면 다시 뜰 때 그 저장소를 마저 옮기고, 옮기지 못하면 저장된 투표를
리더가 아닌 것으로 고친 뒤 선거를 끈 채 떠야 한다(SHALL).

#### Scenario: 표시를 쓴 뒤 전원이 나갔다

- **GIVEN** 옛 주 노드가 `rejoin` 표시를 쓰고 저장소를 옮기기 전에 꺼졌다
- **WHEN** 다시 뜬다
- **THEN** 저장소를 `cluster.redb.before-rejoin-<unix초>`로 옮기고 빈 저장소로 뜬다

#### Scenario: 이미 따라잡던 저장소

- **GIVEN** 돌아오던 노드의 저장소가 자신을 learner로 적고 있다
- **WHEN** 다시 뜬다
- **THEN** 저장소를 그대로 두고 이어서 따라잡는다

#### Scenario: 마저 옮기지 못한다

- **WHEN** 다시 뜰 때도 저장소의 이름을 바꾸지 못한다
- **THEN** 옛 저장소로 선거를 끈 채 뜨고 `rejoin` 표시를 남기며, 오류 로그를 남긴다

### Requirement: 앞 판의 리더를 따라 돌아오는 노드는 까닭을 알리고 기다린다

돌아오는 노드는 따르는 리더가 따라잡았는지 알려 주지 못하는 앞 판이면 선거를 끈 채 기다리고 `problem`을 `rejoin_old_leader`로 알려야 한다(SHALL).

#### Scenario: 새 주 노드가 앞 판이다

- **WHEN** 돌아오는 노드가 앞 판의 리더 `n1`을 따른다
- **THEN** `role`은 `standby`, `problem`은 `rejoin_old_leader`, `can_promote`는 `false`다
- **AND** 리더가 답하지 않게 되면 `problem`을 거둔다

### Requirement: `cluster failover`는 자리와 다음에 할 일을 보인다

CLI의 `cluster failover`는 `--server`로 고른 노드의 자리, 상대가 답하는지, 넘겨받지 못하는 까닭과 손으로 올리는 명령을 보여야 한다(SHALL).

#### Scenario: 강제 차단이 없는 대기 노드

- **GIVEN** 상대 `n1`이 75초째 답하지 않고 강제 차단 방법이 없다
- **WHEN** 대기 노드를 `--server`로 주고 `orbivisorctl cluster failover`를 실행한다
- **THEN** `peer: n1 (does not answer for 75s)`, `takes over after: 60s without an answer`와 `node fence set n1 -f FILE`을 알리는 `problem:` 줄이 나온다
- **AND** 마지막 줄은 `once n1 is off: orbivisorctl cluster promote --confirm n1`이다

#### Scenario: 노드가 둘이 아니다

- **WHEN** 노드 3대인 클러스터에서 실행한다
- **THEN** `role: off (not a two-node cluster)` 한 줄만 나온다

#### Scenario: 주 노드

- **GIVEN** 대기 노드 `n2`가 답하고 `takeover_after_secs`가 60이다
- **WHEN** 주 노드를 `--server`로 주고 실행한다
- **THEN** `role: primary (the only voter)`와 `peer: n2 (answers)` 두 줄만 나오고 기다리는 시간은 보이지 않는다

### Requirement: `cluster promote`는 상대의 이름을 `--confirm`으로 받는다

CLI의 `cluster promote`는 `--confirm`이 없으면 요청을 보내지 않고, 있으면 그 값을 그대로 `--server`의 노드에 보내야 한다(SHALL).

#### Scenario: 올린다

- **WHEN** 대기 노드를 `--server`로 주고 `orbivisorctl cluster promote --confirm n1`을 실행한다
- **THEN** 본문 `{"confirm": "n1"}`로 `POST /cluster/promote`를 부르고, 받아들여지면 `taking over from n1: …`을 찍는다

### Requirement: 웹의 정족수 카드는 넘겨받기 자리를 보이고 이름을 적어야 올린다

웹의 클러스터 정족수 카드는 화면이 붙은 노드의 `role`이 `off`가 아니면 자리와 상대의 상태와 까닭을 보이고, `can_promote`가 참일 때만 `cluster.admin`이 있는
사용자에게 상대의 이름을 적어야 눌리는 넘겨받기 단추를 주어야 한다(SHALL).

#### Scenario: 대기 노드에서 올린다

- **GIVEN** 화면이 대기 노드에 붙어 있고 주 노드 `node-a`가 75초째 답하지 않는다
- **WHEN** 관리자가 단추를 누르고 확인 대화상자에 `node-a`를 적는다
- **THEN** 적기 전에는 확인 단추가 막혀 있고, 적은 뒤 누르면 `{"confirm": "node-a"}`를 보낸다

#### Scenario: 노드가 둘이 아니다

- **WHEN** `role`이 `off`다
- **THEN** 넘겨받기 판을 그리지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 멤버가 꼭 둘이고 투표 멤버가 하나일 때만 넘겨받기를 한다 | `crates/orbivisor-api/src/failover.rs::role` `crates/orbivisor-cluster/src/twonode.rs::pair_of` | `crates/orbivisor-cluster/src/twonode.rs::only_a_two_node_membership_is_a_pair` | 시험 |
| 넘겨받기 상태는 답한 노드의 것이다 | `crates/orbivisor-api/src/failover.rs::get_failover` `crates/orbivisor-api/src/failover.rs::status` `crates/orbivisor-types/src/failover.rs::FailoverStatus` | — | 코드 |
| 연결 실패와 시간 초과만 답 없음으로 센다 | `crates/orbivisor-api/src/failover.rs::from_status` `crates/orbivisor-api/src/failover.rs::tick` `crates/orbivisor-api/src/failover.rs::spawn` | `crates/orbivisor-api/tests/failover.rs::only_transport_failures_count_as_down` `crates/orbivisor-api/tests/failover.rs::a_refusing_peer_is_alive` `crates/orbivisor-api/tests/failover.rs::an_older_peer_is_alive_and_never_powered_off` | 시험 |
| 기다리는 시간은 상대의 강제 차단 시간보다 30초 길고 60초 이상이다 | `crates/orbivisor-api/src/failover.rs::takeover_after` `crates/orbivisor-api/src/failover.rs::TAKEOVER_MARGIN` `crates/orbivisor-api/src/failover.rs::MIN_TAKEOVER` | — | 코드 |
| 대기 노드는 주 노드가 꺼진 것을 확인한 뒤에만 스스로 넘겨받는다 | `crates/orbivisor-api/src/failover.rs::tick` `crates/orbivisor-api/src/failover.rs::fence_and_take_over` `crates/orbivisor-api/src/power_fence.rs::power_off_within` | `crates/orbivisor-api/tests/failover.rs::the_standby_powers_off_a_silent_primary_then_takes_over` `crates/orbivisord/tests/failover.rs::the_standby_powers_off_a_hung_primary_and_the_old_primary_rejoins_as_a_learner` | 시험 (실기 미확인) |
| 끄지 못하면 넘겨받지 않고 까닭을 알린다 | `crates/orbivisor-api/src/failover.rs::fence_and_take_over` `crates/orbivisor-api/src/failover.rs::FENCE_RETRY` | `crates/orbivisor-api/tests/failover.rs::without_fencing_the_standby_waits_for_a_manual_promote` | 시험 (실기 미확인) |
| 주 노드의 답을 받은 적이 없는 대기 노드는 스스로 넘겨받지 않는다 | `crates/orbivisor-api/src/failover.rs::tick` | `crates/orbivisor-api/tests/failover.rs::a_standby_that_never_heard_the_primary_waits_for_a_manual_promote` | 시험 |
| 손으로 올리기는 `cluster.admin`만 한다 | `crates/orbivisor-api/src/failover.rs::promote` `crates/orbivisor-types/src/authz.rs::kind_privilege` | — | 코드 |
| 손으로 올리기는 상대가 10초 이상 답하지 않을 때만 받는다 | `crates/orbivisor-api/src/failover.rs::promote` `crates/orbivisor-api/src/failover.rs::tick` `crates/orbivisor-api/src/failover.rs::PROMOTE_AFTER` | `crates/orbivisor-api/tests/failover.rs::the_standby_powers_off_a_silent_primary_then_takes_over` `crates/orbivisor-api/tests/failover.rs::without_fencing_the_standby_waits_for_a_manual_promote` | 시험 |
| 손으로 올리려면 상대 노드의 이름을 그대로 적는다 | `crates/orbivisor-api/src/failover.rs::promote` | `crates/orbivisor-api/tests/failover.rs::without_fencing_the_standby_waits_for_a_manual_promote` | 시험 |
| 넘겨받는 대기 노드는 사본을 남기고 자기만 투표 멤버로 고친다 | `crates/orbivisor-cluster/src/twonode.rs::apply_promote` `crates/orbivisor-cluster/src/recover.rs::force_single_voter` `crates/orbivisord/src/failover_boot.rs::guard` | `crates/orbivisor-cluster/tests/two_node.rs::the_standby_takes_over_and_the_old_primary_comes_back_as_a_learner` `crates/orbivisord/tests/failover.rs::the_standby_powers_off_a_hung_primary_and_the_old_primary_rejoins_as_a_learner` | 시험 |
| 알아볼 수 없는 올라감 표시로는 넘겨받지 않는다 | `crates/orbivisor-cluster/src/twonode.rs::apply_promote` `crates/orbivisor-cluster/src/twonode.rs::read_mark` | `crates/orbivisor-cluster/src/twonode.rs::a_bad_or_foreign_mark_is_set_aside_without_changes` `crates/orbivisor-cluster/src/twonode.rs::an_oversized_mark_is_not_read` | 시험 |
| 넘겨받은 노드는 감사 기록 하나를 남긴다 | `crates/orbivisor-api/src/failover.rs::record_promoted` `crates/orbivisor-cluster/src/twonode.rs::take_promoted` | — | 코드 |
| 넘겨받은 뒤의 스냅샷은 새 멤버십을 담는다 | `crates/orbivisor-cluster/src/cluster.rs::snapshot_after_takeover` `crates/orbivisor-api/src/failover.rs::record_promoted` | `crates/orbivisor-cluster/tests/two_node.rs::after_a_takeover_snapshot_an_empty_old_primary_never_sees_itself_a_voter` | 시험 |
| 단독 투표 노드는 상대를 확인하기 전에는 리더가 되지 않는다 | `crates/orbivisord/src/failover_boot.rs::guard` `crates/orbivisor-cluster/src/twonode.rs::hold_leadership` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-peer/src/client.rs::node_links` | — | 코드 |
| 붙잡힌 노드는 상대의 자리를 보고 이어 갈지 물러날지 정한다 | `crates/orbivisor-cluster/src/twonode.rs::held_step` `crates/orbivisor-api/src/failover.rs::tick` `crates/orbivisord/src/failover_boot.rs::guard` `crates/orbivisor-cluster/src/cluster.rs::set_elect` | `crates/orbivisor-cluster/src/twonode.rs::a_held_primary_releases_only_when_the_peer_follows_or_loses` `crates/orbivisor-api/tests/failover.rs::a_held_primary_elects_once_the_standby_follows_it` | 시험 |
| 답하지 않는 상대 앞에서 붙잡힌 노드는 스스로 풀리지 않는다 | `crates/orbivisor-api/src/failover.rs::fence_and_take_over` `crates/orbivisor-api/src/failover.rs::take_over` | — | 코드 (실기 미확인) |
| 상대가 넘겨받았으면 옛 주 노드는 저장소를 옮겨 두고 빈 저장소로 따른다 | `crates/orbivisord/src/failover_boot.rs::guard` `crates/orbivisor-cluster/src/twonode.rs::set_aside` `crates/orbivisor-api/src/failover.rs::tick` | `crates/orbivisor-cluster/tests/two_node.rs::the_standby_takes_over_and_the_old_primary_comes_back_as_a_learner` `crates/orbivisord/tests/failover.rs::the_standby_powers_off_a_hung_primary_and_the_old_primary_rejoins_as_a_learner` `crates/orbivisor-api/tests/failover.rs::a_primary_restarts_when_the_peer_took_over` | 시험 |
| 돌아오는 중인 노드는 자리를 `off`로 알리고 손으로 올릴 수 없다 | `crates/orbivisor-api/src/failover.rs::tick_rejoin` `crates/orbivisor-api/src/failover.rs::tick` `crates/orbivisor-api/src/failover.rs::promote` `crates/orbivisor-cluster/src/twonode.rs::rejoining` | — | 코드 |
| 돌아오는 노드는 상대의 노드 간 호출만 받는다 | `crates/orbivisor-cluster/src/twonode.rs::set_aside` `crates/orbivisor-cluster/src/join_peers.rs::write` `crates/orbivisor-peer/src/server.rs::authorize` | `crates/orbivisor-peer/tests/grpc.rs::a_node_without_membership_admits_only_the_voters_it_joined` | 시험 |
| 돌아오는 노드는 리더의 멤버십까지 따라잡아야 선거를 켠다 | `crates/orbivisor-api/src/failover.rs::tick_rejoin` `crates/orbivisor-cluster/src/twonode.rs::rejoin_done` | `crates/orbivisor-cluster/tests/two_node.rs::a_rejoining_old_primary_never_elects_from_a_stale_snapshot` `crates/orbivisor-cluster/src/twonode.rs::a_rejoining_node_is_done_only_at_the_leaders_membership` `crates/orbivisor-api/tests/failover.rs::a_rejoining_node_does_nothing_until_it_follows` `crates/orbivisor-api/tests/failover.rs::a_rejoining_node_explains_an_old_leader_and_keeps_a_mark_it_cannot_remove` | 시험 |
| 옮기다 끊긴 옛 저장소는 다시 뜰 때 마저 옮긴다 | `crates/orbivisor-cluster/src/twonode.rs::finish_set_aside` `crates/orbivisord/src/failover_boot.rs::guard` `crates/orbivisord/src/failover_boot.rs::hold` | `crates/orbivisor-cluster/tests/two_node.rs::an_interrupted_set_aside_moves_only_a_sole_voter_store` | 시험 |
| 앞 판의 리더를 따라 돌아오는 노드는 까닭을 알리고 기다린다 | `crates/orbivisor-api/src/failover.rs::tick_rejoin` | `crates/orbivisor-api/tests/failover.rs::a_rejoining_node_explains_an_old_leader_and_keeps_a_mark_it_cannot_remove` | 시험 |
| `cluster failover`는 자리와 다음에 할 일을 보인다 | `crates/orbivisorctl/src/cli.rs::failover_lines` | `crates/orbivisorctl/src/cli.rs::failover_lines_say_why_a_standby_does_not_take_over` | 시험 |
| `cluster promote`는 상대의 이름을 `--confirm`으로 받는다 | `crates/orbivisorctl/src/cli.rs::ClusterCmd` `crates/orbivisorctl/src/cli.rs::cluster` | — | 코드 |
| 웹의 정족수 카드는 넘겨받기 자리를 보이고 이름을 적어야 올린다 | `web/src/settings/FailoverPanel.tsx::FailoverPanel` | `web/src/settings/VotersSection.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 142(`docs/superpowers/plans/2026-12-22-plan142-two-node-failover.md`, 설계 문서 없이 계획에 설계 결정을 적었다)가 모두 만들었다. 같은 계획의
  "보안 검토 뒤 고친 것"이 거절과 앞 판을 살아 있는 것으로 보기, `not_seen`, 10초를, "실험실에서 찾아 고친 것"이 `rejoin` 표시와 멤버십 위치 비교를,
  "남은 것 고침"이 `join-peers`와 `rejoin_old_leader`를 더했다. 계획 111-4의 저장소 고치기(`force_single_voter`)를 다시 쓴다.
- **실기 확인**: 계획 142의 142-6이 실험실 노드 둘(VM)에서 명령 방식의 강제 차단으로 넘겨받기·감사·쓰기·돌아오기와 `no_fencing`을 확인했다. 그러나 `docs/hcl.md`
  "BMC·펜싱·전원"은 IPMI 펜싱을 "실제 BMC 미시험", Redfish 펜싱을 가짜 서버로만 시험했다고 적었고, `docs/guide/hardware.md`의 한계와 계획 51도 같다. 그래서 상대의 전원을
  끄고 꺼진 것을 읽는 데 기대는 요구사항 셋에만 `(실기 미확인)`을 붙였다(끄는 방법 자체는 `node-fencing`의 `U-21`). 붙잡힌 노드가 상대를 끄는 것과 손으로 올리기를
  실험실에서 보았다는 기록은 찾지 못했지만, 확인하지 못했다고 적은 문서도 없다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "노드 2대 자동 넘겨받기"의 "넘겨받기"와 `crates/orbivisor-cluster/src/twonode.rs`의 `PROMOTED_FILE` 주석 — 리더가 된 뒤 감사 기록을 남긴다고
    한다 — 대기 노드는 다시 떠서 넘겨받기 감시를 시작할 때, `held`인 노드는 선거를 켜기 직전에 남기며 리더인지 보지 않는다. 앵커 — `crates/orbivisor-api/src/failover.rs::spawn`,
    `crates/orbivisor-api/src/failover.rs::take_over`.
  - 계획 142의 설계 결정 2·3 — 대기 노드가 `ping`으로 살피고, 데몬이 끝 코드 75로 나가고, 감사 `cluster promote <node>`와 사건을 남기며, `orbivisorctl cluster status`에 경고를
    보이고, 손으로 올리기는 `cluster.write`라고 한다 — `failover_view`로 묻고, 보통의 오류로 끝나고, 감사 이름은 `cluster.takeover`이며 사건이나 경보는 없고, 까닭은 `cluster failover`와
    웹에만 나오며, 권한은 `cluster.admin`이다(같은 계획의 "보안"과 "실험실" 절은 권한과 감사 이름이 맞다). 앵커 — `crates/orbivisor-api/src/failover.rs::tick`,
    `crates/orbivisord/src/main.rs::run`, `crates/orbivisor-api/src/failover.rs::record_promoted`, `crates/orbivisorctl/src/cli.rs::print_cluster_status`.
  - `crates/orbivisor-api/src/failover.rs::promote`의 API 설명 — 상대가 답하거나 자리가 아니면 409라고 한다 — 답이 끊긴 지 10초가 안 되어도 409이고, 그때의 메시지도
    `the other node answers; nothing to take over`다. 안내서는 10초를 적었다.
  - `GET /cluster/failover`의 API 설명과 `crates/orbivisor-types/src/failover.rs`의 `FailoverRole::Off` 설명 — `off`는 노드가 둘이 아닌 것이라고 한다 — 노드가 둘이어도 돌아오는 중이면
    `off`이고, 안내서도 이 동안 무엇이 보이는지 적지 않았다. 앵커 — `crates/orbivisor-api/src/failover.rs::tick_rejoin`.
  - 웹 도움말(`web/src/help/i18n/ko.json`·`en.json`의 정족수 그림과 투표 멤버 항목) — 노드 2대면 1대가 죽을 때 과반이 깨져 멈추고, 투표 멤버인 노드가 죽으면 클러스터가 멈춘다고
    한다 — 대기 노드가 죽어도 멈추지 않고, 주 노드가 죽으면 강제 차단 뒤 대기 노드가 넘겨받는다. 앵커 — `crates/orbivisor-api/src/failover.rs::fence_and_take_over`,
    `crates/orbivisor-cluster/src/voters.rs::odd_limit`.
  - `crates/orbivisor-cluster/src/twonode.rs` 첫머리와 `finish_set_aside`의 주석, 계획 142의 설계 결정 4 — 커밋된 갈라진 기록을 자르려 하면 openraft가 멈춘다고 한다 — 그 멈춤은 openraft
    0.9.25의 `debug_assert!`라, `packaging/deb/build-deb.sh`가 적은 `--release` 빌드에서는 멈추지 않고 커밋 위치까지의 로그를 견주지 않은 채 같은 것으로 본다(의존성 원본과 `Cargo.toml`의 프로필을
    읽었다). 앵커 — `crates/orbivisor-cluster/src/twonode.rs::set_aside`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 멤버가 꼭 둘이고…: "세 번째 멤버나 위트니스가 있다"의 `role`이 `off`인 것(시험은 저장소에서 짝을 읽는 함수만 본다).
  - 연결 실패와 시간 초과만…: 2초 간격과 2초 제한.
  - 대기 노드는 주 노드가…: "그 사이 주 노드가 답한다".
  - 끄지 못하면…: "꺼진 것을 확인하지 못한다"와 "끄기가 거듭 실패한다" 전부.
  - 손으로 올리기는 상대가…: HTTP 상태와 오류 코드(시험은 `Failover::promote`의 결과를 본다), 10초, "올릴 자리가 아니다", "복구 보류 중". 이름을 적는 요구사항의 HTTP 상태도 같다.
  - 넘겨받는 대기 노드는…: `before-promote` 사본이 생기는 것.
  - 알아볼 수 없는…: "짝이 아니다" 가운데 노드가 셋인 멤버십(시험은 저장소가 없는 경우), 이어서 뜨는 것.
  - 넘겨받은 뒤의 스냅샷은…: 데몬이 넘겨받은 뒤 스냅샷을 부르는 것과 300초(시험은 저장소 함수를 직접 부르고, 데몬에는 없는 호출로 로그를 지운 뒤에 본다).
  - 붙잡힌 노드는…: "답하지 않던 상대가 앞 판으로 답한다", "상대가 거절한다"(거절은 대기 노드의 시험만 있다). 돌아오는 상대와 둘 다 붙잡힌 때는 판단 함수만 본다.
  - 상대가 넘겨받았으면…: "저장소를 옮기지 못한다".
  - 돌아오는 노드는 상대의…: 옮길 때 상대만 목록에 적는 것(시험은 목록을 직접 쓰고 다른 노드의 거절을 본다).
  - 옮기다 끊긴…: 데몬이 뜰 때 이 함수를 부르는 것과 "마저 옮기지 못한다".
  - 웹의 정족수 카드는…: `cluster.admin`이 없으면 단추가 없는 것, `off`면 판이 없는 것.
- **뜰 때의 판단(`guard`)을 지나는 시험**: 데몬 시험 `crates/orbivisord/tests/failover.rs` 하나가 두 갈래(올라감 표시 적용, 상대가 주 노드라 물러나기)만 지난다. 답 없음·거절·앞 판·따르는 상대,
  투표를 고치지 못하는 때, 돌아오는 중의 갈래를 부르는 시험은 없어 "단독 투표 노드는…"의 근거를 `코드`로 두었다. 이 시험은 기능 `chaos-it`에서만 빌드되고, `.github/workflows/ci.yml`은 그 기능으로
  `--test chaos`와 `--test soak`만 돌려 CI에서 돌지 않는다.
- **다루지 않는 것**:
  - 투표 멤버를 하나로 맞추는 규칙과 상한 `voters`, 위트니스, `orbivisord recover-quorum`(멤버가 둘일 때 뜰 때의 확인에 걸리는 것은 `Q-562`), 정족수 미리보기의 넘겨받기 결과 — `raft-voters`
  - 주 노드가 스스로 떠날 때 대기 노드에 투표 자리를 넘기는 것, 합류할 때의 `join-peers`, 두 투표 멤버(노드 하나와 위트니스)에 대한 `cluster status` 경고 — `cluster-membership`
  - 온라인·오프라인 판정과 리스 — `node-liveness`, 링크 목록과 여러 링크로 상대에게 묻는 차례 — `multi-link`
  - 정족수 카드가 놓인 웹 설정 화면의 틀 — `settings-ui`
  - 강제 차단 방법의 설정·형식·끄기와 확인, 리더가 HA 노드를 끄는 것, 이웃에게 강제 차단이 닿는지 확인시키는 것(`crates/orbivisord/src/fence_watch.rs`) — `node-fencing`
  - 넘겨받은 뒤 옛 주 노드의 HA VM을 옮겨 켜는 것과 `fence_after_secs`의 값 — `ha-recovery`, 종료 정책과 종료 표시 — `host-shutdown`, 유지보수 — `node-maintenance`
  - 복구 보류 중에는 넘겨받기도 상대의 전원을 끄지 않는 것과 보류의 시작·풀기, `restore-state` — `cluster-restore`
  - 투표 노드가 하나일 때의 업그레이드 점검 — `cluster-upgrade`, 판과 기능의 협상 — `version-compat`, 감사 기록의 보관과 조회 — `audit-log`
  - 넘겨받기를 거듭한 뒤 계량 장부의 잃은 구간 — `usage-metering`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음. 앞의 넷은 기록을 잃거나 두 노드의 상태가 갈라질 수 있고, 그다음 셋은 리더가 없거나 다시 시작을 되풀이할 수 있다):
  - 결함 의심(높음): 남은 올라감 표시가 나중에 확인 없이 쓰일 수 있다. 지금 동작 — 표시 `promote.json`은 저장소를 고친 뒤에야 옮겨지므로, 사본을 만들지 못하면(디스크 부족) 표시가 남은
    채 대기 노드로 뜬다. 넘겨받기를 시작한 뒤 데몬이 뜨기 전에 호스트가 꺼져도 남는다. 그 뒤 옛 주 노드가 정상으로 돌고 있어도 이 노드가 다음에 뜰 때 상대에게 묻지 않고 단독
    투표 멤버가 된다. 두 노드가 모두 단독 투표 노드로 만나므로 한쪽이 저장소를 옮기며, 이 노드가 멈춘 동안 받지 못한 기록이나 그 뒤의 기록을 잃을 수 있다. 의심하는 까닭 — 표시를 쓴 때(`at`)가
    적혀 있지만 사본의 이름에만 쓰고, 묻지 않는 근거(상대를 끄고 확인했거나 운영자가 보증했다)는 표시를 쓴 그때의 것이다. 앵커 —
    `crates/orbivisor-cluster/src/twonode.rs::apply_promote`, `crates/orbivisord/src/failover_boot.rs::guard`.
  - 결함 의심(높음): 갈라짐에서 돌아온 옛 주 노드가 넘겨받은 노드를 끄고 옛 기록으로 이어 갈 수 있다. 지금 동작 — `held`인 노드는 상대의 답을 받은 적이 없어도 기다리는 시간 뒤 상대의
    전원을 끄고 선거를 켠다. 옛 주 노드가 켜졌는데 두 노드 사이만 끊겨 있으면, 이미 넘겨받아 쓰기를 받던 노드를 끄고 넘겨받기 전의 기록으로 주 노드가 된다. 꺼진 노드가 돌아오면
    물러나며 넘겨받은 뒤의 저장소를 옮겨 두므로 그 기록은 클러스터에서 사라진다. 의심하는 까닭 — 대기 노드에는 기록이 낡았을 수 있다는 까닭으로 같은 일을 막는 `not_seen`이 있지만 `held`에는
    없고, 안내서와 계획의 한계는 대기 노드가 살아 있는 주 노드를 끄는 쪽만 적었다. 붙잡힌 노드가 상대를 끄는 것 자체는 안내서와 계획이 적은 동작이다. 앵커 —
    `crates/orbivisor-api/src/failover.rs::tick`, `crates/orbivisor-api/src/failover.rs::take_over`.
  - 결함 의심(중간): 두 노드가 모두 돌고 있는 단독 투표 노드로 만나면 새 주 노드도 물러날 수 있다. 지금 동작 — 붙잡히지 않은 주 노드는 상대가 `held`가 아닌 단독 투표 노드라고 답하면
    임기를 견주지 않고 다시 시작한다. 두 노드가 함께 다시 시작할 수 있고, 먼저 뜬 쪽이 아직 도는 상대를 보면 물러난다. 어느 쪽의 기록이 남는지는 뜬 차례에 달리며, 다른 쪽의 기록은
    옮겨 둔 저장소에만 남는다. 주 노드가 살아 있는데 손으로 올렸다가 끊긴 링크가 이어질 때 생긴다. 의심하는 까닭 — 이 갈래의 주석은 상대가 넘겨받은 경우만 말하고, 둘 다 `held`일 때는
    임기로 고른다. 앵커 — `crates/orbivisor-api/src/failover.rs::tick`, `crates/orbivisor-cluster/src/twonode.rs::held_step`.
  - 결함 의심(중간): 넘겨받은 뒤 투표 멤버가 둘이 되면 돌아온 옛 주 노드가 물러나지 못하고 갈라진 기록을 가진 채 남을 수 있다. 지금 동작 — `n2`가 넘겨받은 뒤 셋째 노드나 위트니스가 투표
    멤버가 되면 꺼진 `n1`은 올릴 수 없어 투표 멤버는 둘이다. 그때 켜진 `n1`은 옛 멤버십으로 자신을 단독 투표 노드로 알고 묻지만, `n2` 하나만 투표 멤버일 때에만 물러나므로 `held`로 뜨고
    저장소를 옮기지 않는다. 그 저장소로 새 리더의 로그를 받으면, `n1`만 확정했던 기록이 있을 때 배포 빌드는 견주지 않고 그대로 두어 두 노드의 상태가 갈라질 수 있다. 새 멤버십을 받으면 자리가
    `off`가 되고 선거는 꺼진 채다. 의심하는 까닭 — 저장소를 옮기는 길은 갈라진 기록 때문에 있고, 주석은 이 기다림을 따라잡는 중의 잠깐으로 보며, 안내서는 3대가 되면 이 모드가 저절로
    꺼진다고만 한다. 앵커 — `crates/orbivisor-cluster/src/twonode.rs::held_step`, `crates/orbivisord/src/failover_boot.rs::guard`, `crates/orbivisor-cluster/src/voters.rs::pick`.
  - 결함 의심(중간): 첫 링크만 끊긴 옛 주 노드가 물러나지 못하고 다시 시작을 되풀이할 수 있다. 지금 동작 — 뜰 때의 물음은 상대의 첫 링크로만 가므로 `held`로 뜨고, 뜬 뒤의 물음은 남은 링크로
    넘겨받은 상대에게 닿아 데몬을 다시 시작한다. 저장소는 뜰 때의 물음이 닿아야만 옮기므로 첫 링크가 돌아올 때까지 되풀이된다. 그 사이 새 주 노드의 로그를 먼저 받고 갈라진 기록이
    없으면 learner가 되어 아래 의심으로 이어진다. 의심하는 까닭 — 다중 링크는 한 링크가 끊겨도 이어지게 하려는 것인데 한 노드의 두 물음이 쓰는 링크가 다르다. 상대가 따르고 있으면
    뜬 뒤에 풀려 해가 없다. 앵커 — `crates/orbivisord/src/failover_boot.rs::guard`, `crates/orbivisor-peer/src/client.rs::node_links`, `crates/orbivisor-api/src/failover.rs::tick`.
  - 결함 의심(중간): `held`로 뜬 노드가 감시의 답보다 먼저 learner가 되면 선거가 꺼진 채 남는다. 지금 동작 — 선거를 다시 켜는 곳은 자리가 `held`일 때와 `rejoin` 표시로 돌아올 때뿐이다. 새 주
    노드의 로그를 먼저 받아 자리가 `standby`로 바뀌면 데몬을 다시 시작할 때까지 꺼져 있다. 그동안 주 노드가 `cluster leave`로 투표 자리를 넘기면 이 노드가 하나뿐인 투표 멤버인데 후보로
    나서지 않아 리더가 없다. 넘겨받기는 다시 시작을 거치므로 영향이 없다. 의심하는 까닭 — 선거를 끄는 것은 상대를 확인할 때까지라고 적혀 있다. 앵커 —
    `crates/orbivisor-api/src/failover.rs::tick`, `crates/orbivisor-cluster/src/cluster.rs::set_elect`, `crates/orbivisor-cluster/src/cluster.rs::hand_over_voter`.
  - 결함 의심(중간): `rejoin` 표시가 남은 노드에서는 손으로 되살린 저장소가 쓰이지 않거나 리더가 생기지 않는다. 지금 동작 — 돌아오는 중에 새 주 노드를 영영 잃으면 손으로 올리기는 409다.
    `orbivisord recover-quorum --yes`는 저장소를 단독 투표로 고치지만, 다음에 뜰 때 표시 때문에 그 저장소를 `before-rejoin`으로 옮기고 빈 저장소로 뜬다. `orbivisord restore-state`로 되살린
    저장소는 멤버가 하나라 옮기지 않지만, 표시 때문에 선거를 끈 채 떠 리더가 생기지 않는다. 의심하는 까닭 — 두 명령은 켜면 클러스터가 선다고 알리는데 이 표시를 보거나 지우지 않는다.
    `Q-562`와는 다른 갈래다. 앵커 — `crates/orbivisord/src/failover_boot.rs::guard`, `crates/orbivisor-cluster/src/twonode.rs::finish_set_aside`,
    `crates/orbivisord/src/main.rs::recover_quorum`, `crates/orbivisord/src/restore_state.rs::commit`.
  - 결함 의심(중간): 계획된 재부팅과 유지보수 중인 주 노드도 전원을 끄고 넘겨받는다. 지금 동작 — 강제 차단 방법이 있으면 종료 표시(`status.shutdown`)와 유지보수를 보지 않고, 기다리는 시간이
    지나면 재부팅 중인 주 노드를 끈다. 꺼진 노드를 다시 켜는 일은 없다. 의심하는 까닭 — `host-shutdown`은 재부팅하는 노드의 HA VM을 돌아올 때까지 그 노드에 두고, 안내서에는 재부팅 전에
    할 일이 없다. 데몬만 멈춘 주 노드를 끄는 것은 계획 142가 실험실에서 확인한 의도다. 대장 `Q-344`·`Q-352`·`Q-367`과 같은 묶음이지만 `Q-344`와는 원인과 고칠 자리가 다르다: 그쪽은 리더의
    HA가 얼린 노드는 빼면서 종료 정책이 `failover`·`migrate`인 노드를 빼지 못하는 것이고, 이쪽은 대기 노드가 얼린 노드인지도 HA VM이 남았는지도 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/failover.rs::fence_and_take_over`.
  - 결함 의심(낮음): 넘겨받은 뒤 새로 만든 스냅샷이 있어도 옛 멤버십이 갈 수 있다. 지금 동작 — 로그를 지우라고 하지 않고, openraft의 기본값은 스냅샷 앞의 로그를 1,000개 남겨 한 번에 300개씩
    보낸다. 로그가 그보다 적으면 빈 노드는 스냅샷 대신 첫 로그부터 받아 자신이 단독 투표 멤버인 옛 멤버십을 잠깐 볼 수 있다. `rejoin` 표시가 있으면 선거가 꺼져 있어 안전하고, 표시 없이
    저장소만 비운 노드에 남는 틈이다. 의심하는 까닭 — 주석은 표시가 없을 때도 옛 멤버십을 받지 않게 한다고 한다. 앵커 — `crates/orbivisor-api/src/failover.rs::record_promoted`,
    `crates/orbivisor-cluster/src/cluster.rs::snapshot_after_takeover`, `crates/orbivisord/src/member.rs::raft_config`.
  - 결함 의심(낮음): 올라감 표시를 쓰지 못해도 손으로 올리기가 202로 답한다. 지금 동작 — 대기 노드는 표시를 쓰지 못하면 오류 로그만 남기고, CLI는 넘겨받는 중이라고 찍지만 아무 일도 일어나지
    않는다. 스스로 넘겨받을 때는 상대의 전원을 끈 뒤인데도 `problem`이 비고 60초마다 다시 끈다. 의심하는 까닭 — API 설명의 202는 `Taking over`다. 앵커 —
    `crates/orbivisor-api/src/failover.rs::take_over`, `crates/orbivisor-api/src/failover.rs::promote`.
  - 결함 의심(낮음): `rejoin` 표시를 지우지 못한 것이 화면과 CLI에 보이지 않는다. 지금 동작 — 따라잡은 뒤에도 선거를 끈 채 남아 넘겨받지 못하지만, 오류 로그 한 번뿐이고 `role`은 `off`,
    `problem`은 없다. 의심하는 까닭 — 넘겨받지 못하는 다른 까닭은 `problem`으로 알린다(선거를 켜지 않는 것은 안내서가 적은 의도다). 앵커 —
    `crates/orbivisor-api/src/failover.rs::tick_rejoin`.
  - 결함 의심(낮음): `POST /cluster/promote`의 본문이 틀리면 API 오류 형식이 아닌 답이 나간다. 지금 동작 — `confirm`이 없거나 모르는 칸이 있으면 `code`가 없는 글로 422를 답한다. 의심하는 까닭 —
    다른 핸들러는 본문 오류를 400 `invalid_request`로 바꾸는 추출기를 쓰고, 이 파일만 axum의 것을 쓴다. 앵커 — `crates/orbivisor-api/src/failover.rs::promote`,
    `crates/orbivisor-api/src/error.rs::Json`.
  - 의문(낮음): 복구 보류 때문에 상대를 끄지 않을 때는 로그만 남고 `problem`이 비어, `cluster failover`와 웹에서 넘겨받지 않는 까닭을 알 수 없다. 끄지 않는 것은 의도지만 알리지 않는 것이 의도인지
    정하지 못했다. 앵커 — `crates/orbivisor-api/src/failover.rs::fence_and_take_over`.
