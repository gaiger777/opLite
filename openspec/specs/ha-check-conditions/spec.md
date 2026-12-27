# ha-check-conditions

> 기준 main `6f633c4b` (2026-12-24) · 도메인 placement · 계보 계획 82 · 안내서 `docs/guide/ha.md#다중-조건-검사`, `docs/guide/web-ui.md#규칙-빌더ha-검사-편집기하드웨어-화면`

## Purpose

HA 다중 조건 검사는 HA 상태 검사(`ha-checks`)에 대상 하나 대신 여러 조건의 트리를 둔 것이다. 리더는 노드가 잰 링크·핑·공유 풀·클러스터 링크의
결과와 노드의 하드웨어 요약, BMC에서 읽은 전원으로 트리를 평가하고, 전원 끄기와 다른 노드에서 다시 켜기에는 안전 규칙을 더 건다. 관리자는 저장하기
전에 지금 값으로 평가하거나, 관찰 모드로 했을 일만 기록해 볼 수 있다.

## Requirements

### Requirement: 조건 트리는 한도를 지키고 전원 꺼짐과 노드 잎을 한 가지에 두지 않아야 한다

API는 `when` 트리가 잎 8개·깊이 3·묶음마다 항 2~8개(`not`은 1개)를 넘거나, `not` 바로 아래 `not`이나 같은 종류의 묶음이 겹치거나, 모든
잎이 거짓일 때 참이 되거나, 긍정의 `power_off`와 노드가 재는 잎(`link`·`ping`·`pool`·`cluster_link`)이 한 가지에 있거나, 노드별 대상과 함께
쓰이면 400으로 거절해야 한다(SHALL).

#### Scenario: 너무 깊은 트리

- **WHEN** 묶음 안의 묶음 안에 다시 `not` 묶음을 두어 넷째 단의 잎이 생긴다
- **THEN** 400이고 설명은 그 자리의 경로와 `the condition tree is nested too deeply: use at most 3 levels`다

#### Scenario: 아무것도 실패하지 않을 때 참인 트리

- **WHEN** `{"kind": "not", "of": [{"kind": "link", "iface": "bond0"}]}`만 준다
- **THEN** 400 `at least one condition must be a positive 'if ...' condition: this tree is true when nothing fails`다

#### Scenario: 전원 꺼짐과 노드가 재는 잎을 한 가지에 둔다

- **WHEN** `all`에 `power_off`와 `link(bond0)`를 함께 둔다
- **THEN** 대응과 상관없이 400이고 설명은 `the branch 'power_off and link(bond0)' can never be true`로 시작한다
- **AND** 같은 둘을 `any`로 묶으면 받고, `power_off`와 `hardware` 잎은 `all`로 묶어도 받는다

### Requirement: 위험 대응의 트리는 가지마다 직접 증거와 긴 grace가 있어야 한다

API는 대응이 `fence`나 `restart_elsewhere`인 조건 트리를 `any`를 펼친 가지로 나눠, 가지마다 긍정의 `link`·`ping`·`pool`·`cluster_link`·
`power_off` 잎이 하나 이상 없거나 `grace_secs`가 30(모든 가지가 `power_off`뿐이면 10)보다 짧으면 관찰 모드여도 400으로 거절해야 한다(SHALL).

#### Scenario: 하드웨어 경고만으로 끄려 한다

- **WHEN** `hardware`의 `psu_redundancy`와 `fan`을 묶은 트리에 `on_fail: fence`, `grace_secs: 60`을 준다
- **THEN** 400이고 설명은 `the branch 'hardware(psu_redundancy) and hardware(fan)' has no direct evidence`로 시작한다
- **AND** `on_fail: migrate`이면 201이다

#### Scenario: grace가 짧다

- **WHEN** 링크 잎이 있는 `restart_elsewhere` 트리에 `grace_secs: 29`를 준다
- **THEN** 400 `grace_secs 29 is too short for this check: use at least 30`이다

#### Scenario: 전원 꺼짐뿐인 트리

- **WHEN** `power_off` 하나뿐인 `fence` 검사에 `grace_secs: 10`을 준다
- **THEN** 받는다

### Requirement: 저장하지 않은 트리를 지금 값으로 평가한다

API는 `cluster.read`를 가진 사람의 `POST /ha-checks/-preview`(CLI는 `ha-check preview`)에 아무것도 저장하지 않고, HA 가능 노드마다 트리의 참·거짓·모름(`truth`), 잎마다의
값(`leaves`), 참인 가지(`branches`), 리더가 할 일(`outcome` — `nothing`·`warn`·`shared`·`leader`·`respond`)과 조건 식(`expression`)을 답해야
한다(SHALL).

#### Scenario: 켜진 노드 하나의 평가

- **GIVEN** 노드의 `bond0`에 carrier가 없고, 풀 `nas`를 보는 저장된 검사가 실패로 보고됐다
- **WHEN** `power_off or (link(bond0) and pool(nas))` 트리의 `fence` 검사를 평가한다
- **THEN** 200이고 `truth`는 `true`, `branches`는 `["link(bond0) and pool(nas)"]`, 첫 잎의 글은 `power_off: no (the lease is alive)`다
- **AND** 보고한 노드가 하나뿐이라 과반이므로 `outcome`은 `shared`다

#### Scenario: 노드가 아직 재지 않은 잎

- **GIVEN** 저장된 같은 이름·같은 스펙의 검사가 없다
- **WHEN** 링크·핑·풀·클러스터 링크 잎이 있는 트리를 평가한다
- **THEN** `link` 잎은 같은 대상을 재는 다른 검사로, 없으면 노드가 알린 인터페이스로 보고, `ping`·`pool` 잎은 같은 대상을 재는 다른 검사로만,
  `cluster_link` 잎은 자동 클러스터 링크 검사로만 보며, 볼 것이 없으면 모름이다
- **AND** `notes`에 노드는 저장한 검사만 잰다는 말이 있다

#### Scenario: 평가할 수 없는 검사

- **WHEN** 안전 규칙을 어긴 트리나 `when`이 없는 검사를 보낸다
- **THEN** 400이다

#### Scenario: 지금 평가가 보지 않는 것

- **GIVEN** 노드 하나가 오프라인이다
- **WHEN** `power_off`가 있는 트리를 평가한다
- **THEN** 오프라인 노드의 잎은 `power_off`까지 모두 모름이고, `notes`에 `power_off`는 리더만 BMC에서 읽는다는 말이 있다
- **AND** `outcome`은 과반과 리더 자신인지만 보고, 10분에 노드 하나 규칙과 관찰 모드는 보지 않는다

### Requirement: 트리는 리더가 평가하고 모름은 실패가 아니다

노드는 켜진 트리 검사의 `link`·`ping`·`pool`·`cluster_link` 잎마다의 결과를 잰 스펙의 리비전과 함께 보내고, 리더는 그 결과와 노드 상태의
하드웨어 요약과 자기가 읽은 전원으로 트리를 참·거짓·모름으로 평가해 참일 때만 실패로 다뤄야 한다(SHALL).

#### Scenario: 노드의 보고

- **WHEN** 노드가 트리 검사를 잰다
- **THEN** 보고의 `state`는 `unknown`이고 `parts`에 노드 잎의 결과가 트리의 깊이 우선 차례로, `rev`에 스펙의 리비전이 있다

#### Scenario: 믿을 수 없는 보고

- **GIVEN** 리스 갱신을 두 번 넘게 놓쳤거나(갱신 간격의 2.5배), `parts`가 없거나, 다른 리비전을 쟀거나, 잎 수가 다른 보고다
- **WHEN** 리더가 그 노드의 트리를 평가한다
- **THEN** 노드가 재는 잎(`link`·`ping`·`pool`·`cluster_link`)은 모름이고, 맨 위가 모름이면 대응도 대상 거르기도 하지 않는다
- **AND** 리스가 오래된 때에는 `hardware` 잎도 모름이고 `power_off` 잎만 BMC에서 읽은 값으로 정해진다

#### Scenario: 두 조건 가운데 하나만 실패한다

- **GIVEN** `link(bond0) and pool(nas)`에서 링크만 실패한다
- **WHEN** 리더가 트리를 평가한다
- **THEN** 거짓이라 아무것도 하지 않는다

#### Scenario: 저하된 풀 경로

- **WHEN** 노드가 풀 경로를 `degraded`로 보고한다
- **THEN** `pool` 잎은 `degraded: true`일 때만 `degraded`를 참으로 본다

#### Scenario: 경고 트리가 과반에서 참이다

- **GIVEN** 관찰 모드가 아니고 대응이 `warn`인 트리 검사를 세 노드가 보고했다
- **WHEN** 그 가운데 둘에서 grace를 넘게 참이다
- **THEN** 공유 실패로 묶지 않고 두 노드에 `action`이 `warn`인 기록 Task `ha-check`를 하나씩 남기며, 지금 평가의 `outcome`도 `warn`이다

### Requirement: 하드웨어 잎은 노드의 하드웨어 요약이 정한 단계 이상이면 참이다

리더는 `hardware` 잎을, 노드 상태의 하드웨어 요약에서 그 부품(`psu_redundancy`·`psu`·`fan`·`temperature`·`disk`·`memory`·`raid`)이
`level`(`warning`이나 `critical`, 기본 `critical`) 이상 나쁘면 참, 아니면 거짓으로 보고, 요약이 없거나 리스가 오래됐으면 모름으로 봐야 한다(SHALL).

#### Scenario: PSU 이중화가 깨졌다

- **GIVEN** 하드웨어 요약에서 `PSU2`가 `critical`(까닭 `no input`)이고 PSU 이중화가 깨졌다
- **WHEN** 리더가 `psu_redundancy` 잎을 평가한다
- **THEN** 참이고 글은 `hardware(psu_redundancy): PSU redundancy lost`로 시작한다(`psu_redundancy`는 `level`을 보지 않는다)

#### Scenario: 요약이 없거나 나쁜 부품이 없다

- **WHEN** 하드웨어 요약이 없는 노드와, 요약에 나쁜 부품이 없는 노드에서 `hardware` 잎을 평가한다
- **THEN** 앞은 모름, 뒤는 거짓이다

#### Scenario: 리스가 오래된 노드

- **WHEN** 이중화가 깨졌다고 적힌 노드의 리스가 오래됐다
- **THEN** 그 잎은 모름이다

### Requirement: 트리 검사의 위험 대응은 10분에 노드 하나다

리더는 트리 검사의 `fence`·`restart_elsewhere`를, 마지막 위험 대응(기록 Task로 새 리더도 잇는다)이 다른 노드의 것이면 그때부터 10분이 지나기 전에는
하지 않고, 얼린 노드와 유지보수 노드에는 트리 검사의 어떤 대응도 하지 않아야 한다(SHALL).

#### Scenario: 두 노드가 함께 참이 된다

- **GIVEN** 다섯 노드 가운데 둘에서 트리가 참이다
- **WHEN** 두 노드의 grace가 함께 지난다
- **THEN** 한 노드만 끄고, 다른 노드에는 `…; another node was handled by a multi-condition HA check in the last 10 minutes; waiting`인
  기록 Task를 한 번 남기며 기다린다

#### Scenario: 새 리더

- **GIVEN** 새 리더가 마지막 위험 대응의 기록을 아직 읽지 못했다
- **WHEN** `fence` 트리 검사가 grace를 넘겨 참이다
- **THEN** 위험 대응을 하지 않고 기다린다는 기록 Task를 한 번 남긴다

#### Scenario: 막지 않는 경우

- **WHEN** 마지막 위험 대응에서 10분이 지나지 않았다
- **THEN** 같은 노드에 대한 앞의 대응과, `migrate` 대응은 이 규칙에 걸리지 않는다

#### Scenario: 간격에 드는 대응

- **WHEN** 대상 하나짜리 검사가 한 노드에 `fence`나 `restart_elsewhere`로 대응했거나, 거두지 않은 끄기 요청을 전원 끄기로 넘겼다
- **THEN** 그것도 마지막 위험 대응이 되어 다른 노드의 트리 검사는 그때부터 10분을 기다린다
- **AND** 대상 하나짜리 검사는 이 간격을 보지 않고 대응한다

### Requirement: BMC가 알린 꺼짐은 노드가 스스로 꺼질 때가 지나야 믿는다

리더는 리스가 오래된 노드의 `power_off` 잎이 참인 트리 검사의 위험 대응에서, 그 노드의 리스가 끝난 지 `fence_after`(알리지 않는 노드는
`recover_after`) 이상이고 grace가 시작한 뒤에 시작해 끝난 지 15초가 지나지 않은 전원 읽기가 꺼짐일 때만, 이 임기에 끄려 한 적이 없는 그 노드의 HA VM을
끄기 명령 없이 복구하고, 그런 읽기가 없으면 다음 읽기를 기다려야 한다(SHALL).

#### Scenario: 살아 있는 노드

- **WHEN** 리더가 `power_off` 잎을 평가한다
- **THEN** 리스가 살아 있으면 BMC의 답과 상관없이 `power_off`는 거짓이고, 전원 끄기 설정이 없거나 읽지 못하면 모름이다

#### Scenario: 믿을 수 있는 꺼짐

- **GIVEN** 노드의 리스가 끝난 지 `fence_after`가 지났고 grace 뒤의 새 읽기가 꺼짐이다
- **AND** 이 임기의 끄기 상한에 막혀 리스 경로가 그 노드를 끄려 한 적이 없다
- **WHEN** `power_off` 트리 검사의 grace가 지난다
- **THEN** 끄기 명령을 보내지 않고 HA VM을 복구하며 기록 Task의 `detail`은 `…; recovering its HA VMs without a power-off`로 끝난다

#### Scenario: 아직 이르다

- **GIVEN** BMC는 꺼짐이라 답했지만 `fence_after`가 지나지 않았거나, 읽기가 grace보다 먼저 시작했다
- **WHEN** `power_off` 트리 검사의 grace가 지난다
- **THEN** 검사는 끄기를 요청하지도 꺼짐 확인으로 복구하지도 않는다(리스 경로는 `fence_after`가 지나면 따로 끈다)

#### Scenario: 리스 경로가 먼저 맡는다

- **GIVEN** 전원 끄기 설정과 켜기로 된 HA VM이 있는 노드의 리스가 끝난 지 `fence_after`가 됐고 끄기 상한이 남았다
- **WHEN** 같은 틱에 `power_off` 트리 검사의 grace도 지나 있다
- **THEN** 검사보다 먼저 도는 리스 경로가 까닭 `lease expired`로 그 노드를 끄기 시작하고, HA VM은 그 끄기의 결과를 따라 복구한다

#### Scenario: 전원 끄기 방법이 여럿이다

- **WHEN** 리더가 방법이 둘인 노드의 전원을 읽는다
- **THEN** 두 방법이 모두 오류 없이 꺼짐이라 답해야 꺼짐이고, 꺼짐과 켜짐이 엇갈리거나 하나가 오류면 꺼짐으로 보지 않는다
- **AND** 읽기는 5초마다 하고, 리더 자신과 얼린 노드·유지보수 노드는 읽지 않는다

### Requirement: 관찰 모드 검사는 했을 일만 기록한다

리더는 `observe`인 트리 검사가 grace를 넘게 참이면 어떤 대응도 하지 않고, 실패마다 한 번 했을 대응(`would`)·참인 가지·잎의 값을 담은 끝난 기록 Task
`ha-check-observe`를 남겨야 한다(SHALL).

#### Scenario: 끄려던 검사

- **GIVEN** `on_fail`이 `fence`인 관찰 모드 검사가 한 노드에서 grace를 넘게 참이다
- **WHEN** 리더가 그 참을 본다
- **THEN** `would`가 `fence`이고 `detail`이 `condition met: link(bond0) and pool(nas); would power off the node`인 Task가 하나 생긴다
- **AND** 노드를 끄지 않고 VM은 그대로이며 `ha-check` Task는 없다

#### Scenario: 과반이 참이다

- **GIVEN** `on_fail`이 `fence`인 관찰 모드 검사다
- **WHEN** 보고한 세 노드 가운데 둘에서 참이다
- **THEN** 두 노드에 기록이 하나씩 생기고 `would`는 `warn`, `detail`은 `would only warn: true on 2 of 3 nodes (shared failure)`로 끝난다
- **AND** `on_fail`이 `warn`이면 `detail`은 `would only warn`으로 끝난다

#### Scenario: 대상 하나짜리 검사

- **WHEN** `target`만 있는 검사에 `observe: true`를 준다
- **THEN** 400 `observe only applies to checks with a when condition`이다

### Requirement: 관찰 기록은 지난 7일의 요약과 경보로 보인다

API는 `cluster.read`를 가진 사람의 `GET /ha-checks/-observed`에 지난 7일에 끝난 `ha-check-observe` 기록이 있는 검사마다 수와 마지막 기록을 답하고,
리더는 경보 조건 `ha_check_observed`인 규칙에 새 기록마다 그 노드를 대상으로 이벤트 알림을 내야 한다(SHALL).

#### Scenario: 두 번 기록된 검사

- **GIVEN** 검사 `rack`의 관찰 기록이 둘 있다
- **WHEN** `GET /ha-checks/-observed`를 부른다
- **THEN** 답의 `checks[0]`은 `check` `rack`, `count` 2, `last_would`와 `last_detail`이 마지막 기록의 것이고, 기록이 없는 검사는 목록에 없다

#### Scenario: 관찰 기록의 알림

- **GIVEN** 조건이 `ha_check_observed`인 경보 규칙이 있다
- **WHEN** 새 관찰 기록이 생긴다
- **THEN** 상태 `event`, 설명 `HA check rack (observe mode) would fence: would power off the node`인 알림이 한 번 간다
- **AND** 엔진이 처음 볼 때 끝난 지 1분이 넘은 기록은 알리지 않는다

#### Scenario: 조건 트리에 넣기

- **WHEN** 경보 규칙의 조건 트리에 `ha_check_observed`를 넣는다
- **THEN** 400이다

#### Scenario: 옛 노드가 있는 클러스터의 규칙

- **GIVEN** `rule-builder`를 모르는 노드가 있다
- **WHEN** 조건이 `ha_check_observed`인 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 웹은 새 위험 대응 트리 검사를 관찰 모드로 시작한다

웹의 편집기 `/ha-checks/:name`은 새로 만드는 트리 검사의 대응이 `fence`나 `restart_elsewhere`이고 사람이 관찰 모드를 정하지 않았으면 관찰 모드를 켜
두어야 한다(SHALL).

#### Scenario: 여러 조건으로 새로 만든다

- **WHEN** 편집기에서 대응을 `fence`로 고르고 관찰 모드를 건드리지 않은 채 저장한다
- **THEN** 보낸 스펙에 `observe: true`가 있다(대응이 경고이면 켜지 않는다)

#### Scenario: 관찰을 끝낸다

- **GIVEN** 관찰 모드 검사의 지난 7일 기록이 3번이다
- **WHEN** 목록에서 관찰을 끝내고 켜기를 고른다
- **THEN** 확인 창에 3번 대응했을 것이라 보이고, 확인하면 `observe`를 뺀 스펙을 `If-Match`로 `PUT`한다

#### Scenario: 편집기를 쓸 수 없다

- **WHEN** 바꿀 권한이 없는 사람이 편집기를 열거나, `rule-builder`를 모르는 노드 `node-b`가 있는 클러스터에서 연다
- **THEN** 편집 칸 대신 까닭을 보이고, 뒤의 경우 먼저 올릴 노드로 `node-b`를 적는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 조건 트리는 한도를 지키고 전원 꺼짐과 노드 잎을 한 가지에 두지 않아야 한다 | `crates/orbivisor-types/src/ha_check/tree.rs::validate` `crates/orbivisor-types/src/ha_check/tree.rs::MAX_HA_LEAVES` `crates/orbivisor-types/src/ha_check/tree.rs::MAX_HA_DEPTH` | `crates/orbivisor-types/src/ha_check/tree.rs::validation` `crates/orbivisor-types/src/ha_check/tree.rs::power_off_with_a_node_leaf_in_one_branch_is_rejected` `crates/orbivisor-api/tests/ha_checks.rs::when_checks_are_validated_with_the_fencing_safety_rules` | 시험 |
| 위험 대응의 트리는 가지마다 직접 증거와 긴 grace가 있어야 한다 | `crates/orbivisor-types/src/ha_check/tree.rs::check_safety` `crates/orbivisor-types/src/ha_check/tree.rs::branches` | `crates/orbivisor-types/src/ha_check/tree.rs::branches_need_direct_evidence` `crates/orbivisor-types/src/ha_check/tree.rs::grace_floor` `crates/orbivisor-types/src/ha_check.rs::when_checks` | 시험 |
| 저장하지 않은 트리를 지금 값으로 평가한다 | `crates/orbivisor-api/src/ha_checks.rs::preview_ha_check` `crates/orbivisor-api/src/ha_checks.rs::measured` `crates/orbivisorctl/src/cli.rs::ha_check_preview_body` | `crates/orbivisor-api/tests/ha_checks.rs::previews_a_when_check_and_counts_observations` | 시험 |
| 트리는 리더가 평가하고 모름은 실패가 아니다 | `crates/orbivisor-api/src/ha_tree.rs::evaluate` `crates/orbivisor-api/src/ha_tree.rs::stale_after` `crates/orbivisor-types/src/ha_check/tree.rs::eval` `crates/orbivisor-types/src/ha_check/tree.rs::decide` | `crates/orbivisord/src/checks.rs::a_when_check_reports_its_node_leaves_as_parts` `crates/orbivisor-api/src/ha_tree.rs::stale_old_or_mismatched_reports_are_unknown` `crates/orbivisor-api/src/ha_tree.rs::link_and_pool_needs_both` `crates/orbivisor-api/tests/ha.rs::a_stale_lease_never_makes_a_tree_check_fail` | 시험 |
| 하드웨어 잎은 노드의 하드웨어 요약이 정한 단계 이상이면 참이다 | `crates/orbivisor-api/src/ha_tree.rs::hardware_condition` `crates/orbivisor-api/src/ha_tree.rs::evaluate` | `crates/orbivisor-api/src/ha_tree.rs::hardware_leaves_read_the_node_record` | 시험 |
| 트리 검사의 위험 대응은 10분에 노드 하나다 | `crates/orbivisor-api/src/ha_health.rs::decide_tree` `crates/orbivisor-api/src/ha_health.rs::seed` `crates/orbivisor-api/src/ha_health.rs::last_dangerous` `crates/orbivisor-types/src/ha_check/tree.rs::DANGEROUS_SPACING_MS` `crates/orbivisor-api/src/ha_health.rs::react` `crates/orbivisor-api/src/ha_health.rs::escalate` | `crates/orbivisor-api/src/ha_health.rs::dangerous_responses_are_one_node_at_a_time` `crates/orbivisor-api/src/ha_health.rs::an_unseeded_leader_holds_dangerous_tree_responses` `crates/orbivisor-api/src/ha_health.rs::frozen_and_maintenance_nodes_are_left_alone` `crates/orbivisor-api/tests/ha.rs::two_nodes_failing_a_tree_check_together_are_handled_one_at_a_time` `crates/orbivisor-api/src/ha_health.rs::a_new_leader_reads_the_last_dangerous_tree_response` | 시험 (실기 미확인) |
| BMC가 알린 꺼짐은 노드가 스스로 꺼질 때가 지나야 믿는다 | `crates/orbivisor-api/src/ha_health.rs::decide_tree` `crates/orbivisor-api/src/ha_health.rs::power_targets` `crates/orbivisor-api/src/alerts/power.rs::fresh_off` `crates/orbivisor-api/src/ha.rs::self_fenced` `crates/orbivisor-api/src/ha.rs::confirm_off` `crates/orbivisor-api/src/ha.rs::fence_power` `crates/orbivisor-api/src/ha.rs::power_off_due` `crates/orbivisor-api/src/alerts/power.rs::summarize` `crates/orbivisor-api/src/ha.rs::POWER_READ_EVERY_MS` | — | 코드 (실기 미확인) |
| 관찰 모드 검사는 했을 일만 기록한다 | `crates/orbivisor-api/src/ha_health.rs::decide_tree` `crates/orbivisor-api/src/ha_health.rs::record_observe` `crates/orbivisor-api/src/ha_health.rs::would_text` | `crates/orbivisor-api/src/ha_health.rs::observe_mode_only_records` `crates/orbivisor-api/tests/ha.rs::an_observe_mode_tree_check_only_records` `crates/orbivisor-api/tests/ha_checks.rs::when_checks_are_validated_with_the_fencing_safety_rules` | 시험 |
| 관찰 기록은 지난 7일의 요약과 경보로 보인다 | `crates/orbivisor-api/src/ha_checks.rs::observed_ha_checks` `crates/orbivisor-api/src/alerts/engine.rs::observed_findings` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/ha_checks.rs::previews_a_when_check_and_counts_observations` `crates/orbivisor-api/tests/alerts.rs::ha_check_observations_are_sent_once` | 시험 |
| 웹은 새 위험 대응 트리 검사를 관찰 모드로 시작한다 | `web/src/ha-checks/HaCheckEditor.tsx::HaCheckEditorPage` `web/src/ha-checks/HaChecksPage.tsx::HaChecksPage` | `web/src/ha-checks/HaCheckEditor.test.tsx` `web/src/ha-checks/HaChecksPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` §8과 계획 82가 조건 트리(`when`), 역할 `node`, 관찰 모드, 펜싱 안전 규칙,
    지금 평가를 더했다(기능 `rule-builder`).
- **실기 확인**: `docs/guide/ha.md` 다중 조건 검사의 한계가 실제 전원 끄기(IPMI·Redfish)와 함께 끝까지 돈 것은 시험 틀뿐이고 실험실 확인이 남았다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` 다중 조건 검사 — BMC가 꺼짐을 알린 노드는 끄기 명령 없이 꺼짐 확인으로 복구한다 — 전원 끄기 설정과 켜기로 된 HA VM이 있는 노드는 리스
    경로가 같은 때에 먼저 끄기 명령을 보내므로, 꺼짐 확인은 끄기 상한에 막힌 때 등에만 일한다(같은 문서의 "리스 경로와의 경계"는 맞게 적었다).
  - 같은 문서 지금 평가 — `outcome`은 리더가 할 일이고 10분에 노드 하나 규칙만 보지 않는다 — 얼린 노드와 유지보수 노드에도 `respond`를 답하지만 리더는
    그 노드에 트리 검사의 대응을 하지 않는다. 관찰 모드 검사도 `respond`로 답한다.
  - 같은 문서 관찰 모드와 설계 §8.4 — 참이 이어지는 동안 한 번 — 리더의 임기가 바뀌면 이어지는 참에도 grace 뒤에 한 번 더 기록한다.
  - 같은 문서 `-observed` — 지난 7일의 기록 수 — 끝난 Task는 1000개까지만 남으므로(`tasks`) 작업이 많은 클러스터에서는 7일보다 적게 센다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 저장하지 않은 트리를 지금 값으로 평가한다: 자동 클러스터 링크 검사로 보는 것과 모두 없을 때의 모름, "지금 평가가 보지 않는 것".
  - 트리는 리더가 평가하고 모름은 실패가 아니다: "경고 트리가 과반에서 참이다".
  - 트리 검사의 위험 대응은 10분에 노드 하나다: "간격에 드는 대응"(새 리더가 기록에서 읽는 것만 시험이 있다).
  - 관찰 모드 검사는 했을 일만 기록한다: `on_fail`이 `warn`일 때의 `detail`.
  - 관찰 기록은 지난 7일의 요약과 경보로 보인다: "옛 노드가 있는 클러스터의 규칙"(조건 트리의 같은 거절만 시험이 있다).
  - 웹은 새 위험 대응 트리 검사를 관찰 모드로 시작한다: "편집기를 쓸 수 없다"의 권한이 없는 사람.
- **BMC 꺼짐의 시험**: 기다리는 쪽(`fence_after` 전, 오래된 읽기)과 판단이 꺼짐 확인을 내는 것은 `ha_health.rs`·`alerts/power.rs`의 단위 시험과
  `a_power_off_condition_waits_for_the_node_to_fence_itself`가 단언한다. VM이 실제로 옮겨지고 끄기 호출이 없음을 끝까지 단언하는 시험은 없어 근거를 `코드`로 두었다.
- **닿지 않는 한도**: 위험 대응의 트리는 펼친 가지가 64개를 넘어도 거절하지만, 잎 8개·깊이 3을 먼저 지켜야 해서 가지는 많아야 18개다. API로는 닿을 수 없다.
- **다루지 않는 것**:
  - 종류 `ha-check`의 목록·조회·만들기·바꾸기·지우기와 권한, `target`과 `when` 가운데 하나만 두는 것과 `grace_secs`·검사 64개의 한도, 역할의 기본
    대응과 허용하는 대응, 검사가 가리키는 노드와 공유 풀 — `ha-checks`
  - `rule-builder`를 모르는 노드가 있을 때 조건 트리·관찰 모드를 거절하고 트리 검사에 경고만 하는 것 — `ha-checks`(모든 검사의 기능 게이트와 한 요구사항이다)
  - 노드가 링크·핑·풀·클러스터 링크를 재고 리스 갱신에 싣는 것 — `ha-checks`
  - 리더의 grace와 기록 Task `ha-check`, 과반의 실패, 영향받는 HA VM, `migrate`·`restart_elsewhere`·`fence`의 동작, 검사가 실패한 노드를 대상에서 빼는
    것 — `ha-checks`(트리 검사의 예외도 그 요구사항 안에 있다)
  - CLI의 `--when` 식과 `--observe`·`--act`, 웹의 목록 `/ha-checks`(관찰을 끝내는 것은 여기서 다룬다)와 대상 하나짜리 검사의 작성기 — `ha-checks`
  - HA VM의 복구 차례·동시 시작 수·재시작 옮기기와 `max_relocate`, 리스와 자기 강제 차단 — `ha-recovery`
  - 전원 끄기 설정·방법·끄는 명령과 확인·임기마다의 상한과 Task `node-power-off`, 경보 `node_power_off`의 전원 읽기 — `node-fencing`, 끊겼다 돌아오는 노드 — `ha-flap`
  - 유지보수·노드 비우기 — `node-maintenance`, 호스트 종료 정책의 얼림 — `host-shutdown`
  - 하드웨어 잎이 읽는 노드의 하드웨어 요약과 부품의 단계 — `hardware-health`, 경보 규칙과 기능 `rule-builder` — `alert-rules`, 알림의 되풀이 억제 — `alerts`
  - 복구 보류 중에 리더의 HA 틱이 모두 쉬는 것 — `cluster-restore`, Task의 보관과 조회 — `tasks`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 꺼짐 확인을 버리고도 끄기 명령 없이 복구했다고 기록한다. 지금 동작 — 이 임기에 그 노드를 끄려 한 시도가 있으면(진행 중이든, 끝났든,
    실패했든) `confirm_off`가 아무것도 하지 않고 돌아오지만, 리더는 `recovering its HA VMs without a power-off`인 성공 기록 Task를 쓴다. 보통 설정에서는 리스 경로가
    먼저 끄므로 끄기 명령을 보내고도 이 글이 남고, 앞 시도가 실패했으면 HA VM은 `recover_after`까지 기다린다. 의심하는 까닭 — 함수의 주석은 끄는 중이거나 끈
    노드만 그대로 둔다고 했고, 기록의 글이 한 일과 다르다. 앵커 — `crates/orbivisor-api/src/ha.rs::confirm_off`, `crates/orbivisor-api/src/ha.rs::fence_power`, `crates/orbivisor-api/src/ha_health.rs::react`.
  - 결함 의심: 관찰 모드가 실제와 다른 일을 적을 수 있다. 지금 동작 — `power_off`가 참이지만 노드가 스스로 꺼질 때가 지나지 않은 때나 새 리더가 마지막 위험
    대응을 아직 읽지 못한 때에도 관찰 모드는 `would power off the node`를 한 번 적고 끝낸다. 대응 모드는 같은 때 끄지 않고 기다린다. 의심하는 까닭 — 관찰
    기록은 했을 일을 보이려는 것이다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::decide_tree`, `crates/orbivisor-api/src/ha_health.rs::would_text`.
  - 결함 의심: 실패가 이어지는 동안 대응을 `fence`로 바꾸면 따르지 않는다. 지금 동작 — 대상 하나짜리 검사가 `warn`으로 이미 대응했으면 `on_fail`을 `fence`로
    바꿔도 그 실패가 끝날 때까지 끄지 않는다. `migrate`·`restart_elsewhere`로 바꾸면 따른다. 노드 잎으로 참인 트리 검사는 바꾸면 리비전이 달라져 잠시 모름이 되므로
    grace부터 다시 재어 새 대응을 하고, `hardware`·`power_off` 잎만으로 참인 트리는 대상 하나짜리와 같다. 의심하는 까닭 — 바꾸기 API의 설명은 진행 중인 실패를 새
    설정으로 다시 판단한다고 했다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::decide`, `crates/orbivisor-api/src/ha_checks.rs::update_ha_check`.
  - 결함 의심: 앞 노드의 위험 대응 검사가 계속 참이면 뒤 노드는 10분이 지나도 기다린다. 지금 동작 — 이미 대응한 노드도 트리가 참인 동안 틱마다 그 틱의 위험
    대응 자리를 잡고, 노드 id가 뒤인 노드는 마지막 대응을 지금으로 본다. 앞 노드의 전원을 끌 수 없거나 풀 경로가 오래 끊긴 때 생긴다. 의심하는 까닭 — 안내서와
    설계는 간격을 10분이라 했고, id 순서에 따라 결과가 달라진다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::decide_tree`.
  - 결함 의심: 아무것도 끄지 못한 `fence`도 다른 노드의 트리 검사를 10분 막는다. 지금 동작 — 대상 하나짜리든 트리든 전원 끄기 설정이 없어 `failed`로 끝난 대응도
    마지막 위험 대응이 되고, 새 리더도 기록의 성공·실패를 보지 않고 읽는다. 의심하는 까닭 — 간격은 여러 노드를 잇달아 끄지 않으려는 것이다. 앵커 —
    `crates/orbivisor-api/src/ha_health.rs::react`, `crates/orbivisor-api/src/ha_health.rs::last_dangerous`.
  - 의문: CLI의 `ha-check preview`에는 관찰 모드 옵션이 없어, 관찰 모드로 저장한 검사는 `--name`을 줘도 저장된 스펙과 같지 않다. 노드의 잎은 같은 대상을 재는 그
    검사의 결과로 보지만 `notes`에 저장해야 잰다는 말이 붙는다. 앵커 — `crates/orbivisorctl/src/cli.rs::ha_check_preview_body`.
  - 의문: `power_off`와 `hardware` 잎을 한 가지에 둔 트리는 받지만, 하드웨어 잎은 리스가 오래되면 모름이고 `power_off`는 그때만 참이라 그 가지는 참이 될 수 없다. 노드
    잎과의 조합은 같은 까닭으로 거절한다. 시험이 받는 것을 단언하므로 결함으로 두지 않았다. 앵커 — `crates/orbivisor-types/src/ha_check/tree.rs::validate`, `crates/orbivisor-api/src/ha_tree.rs::evaluate`.
  - 의문: 대응이 `warn`인 트리 검사는 과반이 참이어도 노드마다 기록하지만, 대상 하나짜리 `warn` 검사는 공유 실패 하나로 묶는다. 안내서의 과반 규칙은 위험 대응에만
    건 것이라 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-types/src/ha_check/tree.rs::decide`.
  - 의문: 지금 평가는 인터페이스 상태가 `up`이 아니면 링크 실패로 보지만, 노드의 검사는 `unknown`이어도 carrier가 있으면 통과로 본다. 본딩과 브리지의 판정도 지금
    평가에는 없다. 앵커 — `crates/orbivisor-api/src/ha_checks.rs::measured`, `crates/orbivisor-driver/src/hostcheck.rs::link_state`.
