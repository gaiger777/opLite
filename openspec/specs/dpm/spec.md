# dpm

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 placement · 계보 계획 93, 94, 143, 177, 194, 195 · 안내서 `docs/guide/energy.md#dpm-모드와-설정`

## Purpose

DPM(분산 전원 관리)은 한가한 클러스터에서 안전한 노드 하나를 비워 대기로 끄고, 부하·HA 대비·노드 장애·자리 모자람이 생기면 다시 깨운다.
이 스펙은 언제 어느 노드를 끄고 깨울지 정하는 판단, 그 판단을 보이고 미리 보고 적용하는 API·CLI·화면을 다룬다. 전기를 아끼려는 관리자가
모드를 `off`·`recommend`·`auto` 가운데 골라 쓰고, 기본은 `off`다.

## Requirements

### Requirement: 판단은 리더의 전원 관리자만 한다

리더 노드의 전원 관리자는 클러스터 기록이 바뀌면 2초 간격 안에, 바뀌지 않아도 30초마다 한 번 판단하고, 리더가 아닌 노드의 전원 관리자는
아무 일도 하지 않아야 한다(SHALL).

#### Scenario: 리더 자리를 잃는다

- **GIVEN** 리더가 노드 `node2`를 비우기 시작했다
- **WHEN** 다른 구성원이 리더가 된다
- **THEN** 옛 리더는 노드의 단계를 더 바꾸지 않고 마지막 판단·추천·최근 행동을 메모리에서 지운다
- **AND** 새 리더는 다음 판단에서 `node2`를 다시 보고, 문제가 없으면 같은 비우기 Task를 그대로 이어 간다

#### Scenario: 복구 보류 중이다

- **GIVEN** 상태 백업에서 되살린 클러스터가 복구 보류 중이다
- **WHEN** 판단할 때가 된다
- **THEN** 리더는 노드를 끄지도 깨우지도 않고 진행 중이던 단계도 옮기지 않는다

### Requirement: 모든 노드가 `dpm`을 알릴 때만 요청을 받는다

API는 기능 `dpm`을 알리지 않은 노드가 하나라도 있으면 DPM 설정 쓰기, `POST /dpm/preview`, `POST /dpm/recommendations/{id}/apply`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 켠다

- **GIVEN** 롤링 업그레이드 중이라 `dpm`을 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `orbivisorctl dpm set mode=recommend`를 실행한다
- **THEN** 409 `cluster_upgrading`으로 실패하고 설정은 그대로다

#### Scenario: 섞인 판에서 상태를 본다

- **WHEN** 같은 클러스터에서 `GET /dpm`을 부른다
- **THEN** 기능을 보지 않고 200으로 답한다

### Requirement: DPM 설정은 준 칸만 바꾸고 범위 밖의 값을 거절한다

API는 `PATCH /settings`의 `energy.dpm`에서 준 칸만 지금 설정에 합친 뒤 검사하여, 모르는 칸이나 범위를 벗어난 값이 있으면 400으로 거절하고
기본값과 같은 칸은 저장하지 않아야 한다(SHALL).

#### Scenario: 칸마다의 기본값과 범위

- **WHEN** 아무 칸도 주지 않은 설정을 읽는다
- **THEN** `mode` `off`, `target_low_pct` 45(20~95), `target_high_pct` 81(20~95), `off_window_mins` 40(20~240), `on_window_mins` 5(2~30),
  `lookahead_hours` 2(1~12), `min_on_hosts` 3(2~64), `off_cooldown_mins` 30(5~1440), `min_on_mins` 60(10~1440), `max_cycles_per_day` 2(1~10)이다
- **AND** `require_history`와 `auto_wake_for_ha`는 `true`이고 `windows`는 비어 있다

#### Scenario: 범위 밖의 값과 모르는 칸

- **WHEN** 관리자가 `{"energy": {"dpm": {"target_low_pct": 5}}}`나 `{"energy": {"dpm": {"nope": 1}}}`를 보낸다
- **THEN** 400이고 설정은 바뀌지 않는다. 앞의 문구는 `energy.dpm: target_low_pct must be between 20 and 95`다
- **AND** 칸에 `null`을 주어도 400이고, `windows`는 줄을 합치지 않고 준 목록으로 통째로 바꾼다

#### Scenario: 문턱 사이가 좁다

- **GIVEN** `target_high_pct`가 81이다
- **WHEN** `target_low_pct`를 75로 바꾼다
- **THEN** 400이고 문구는 `target_high_pct must be at least target_low_pct + 10`을 담는다

#### Scenario: 끄기 허용 창

- **WHEN** `windows`가 16줄을 넘거나, 요일이 비었거나 겹치거나, `from`과 `until`이 같거나, `HH:MM` 꼴이 아니다(`until`만 `24:00`을 받는다)
- **THEN** 400이다

#### Scenario: 기본값으로 돌아간다

- **GIVEN** `energy`에 `{"dpm": {"mode": "auto"}}`만 있다
- **WHEN** `mode`를 `off`로 바꾼다
- **THEN** 저장된 설정에서 `energy`가 빠지고, 감사 설명은 `settings dpm mode=off`다

### Requirement: 끄기를 풀면 DPM이 재운 노드를 깨운다

리더는 모드가 `off`이면 노드를 끄지 않고 대기 노드 가운데 손으로 재우지 않은 것을 모두 깨우며, 모드가 `off`가 아니면 대기 노드 가운데
`dpm`이 `exclude`이고 손으로 재우지 않은 것을 깨워야 한다(SHALL).

#### Scenario: 모드를 끈다

- **GIVEN** 모드가 `auto`이고 DPM이 `node2`와 `node3`을 재웠다
- **WHEN** 모드를 `off`로 바꾼다
- **THEN** 다음 판단에서 두 노드가 함께 깨우기를 시작하고 까닭은 `mode_off`다

#### Scenario: 손으로 재운 노드

- **GIVEN** 모드가 `off`이고 관리자가 `node standby`로 재운 노드가 있다
- **WHEN** 리더가 판단한다
- **THEN** 그 노드는 대기에 그대로 둔다

#### Scenario: 노드를 DPM에서 뺀다

- **GIVEN** 모드가 `recommend`이고 DPM이 재운 노드 `l6`이 있다
- **WHEN** 관리자가 `l6`의 `dpm`을 `exclude`로 바꾼다
- **THEN** 추천으로 올리지 않고 스스로 `l6`을 깨우며 까닭은 `excluded`다

### Requirement: `recommend` 모드는 끄기와 깨우기를 추천으로만 올린다

리더는 모드가 `recommend`이면 끌 노드와 스스로 깨우지 않을 노드를 게시판의 `recommendations`에 올리기만 하고, 같은 노드의 같은 일이 계속
추천되는 동안 추천의 `id`와 `since`를 바꾸지 않아야 한다(SHALL).

#### Scenario: 한가한 클러스터

- **WHEN** 모드가 `recommend`인 한가한 클러스터에서 리더가 판단한다
- **THEN** `action`이 `standby`인 추천 하나가 올라가고 그 노드의 단계는 `active` 그대로다
- **AND** 추천의 `off`에 옮길 VM 수(`moves`), 끈 뒤 N+1(`readiness_after`), 까닭(`reasons`), 유휴 W를 알면 `saved_w`가 있다

#### Scenario: 다음 판단에서도 같은 추천이다

- **WHEN** 10초 뒤 다시 판단해 같은 노드를 추천한다
- **THEN** 추천의 `id`가 그대로다

#### Scenario: 자리 모자람으로 깨울 일이 생긴다

- **GIVEN** 대기 노드가 있고 자리 모자람 신호가 왔다
- **WHEN** 모드 `recommend`에서 판단한다
- **THEN** 깨우지 않고 `action`이 `wake`, `reason`이 `shortfall`인 추천을 올린다

### Requirement: 안전을 위한 깨우기는 추천 모드에서도 스스로 한다

리더는 모드가 `recommend`여도 `auto_wake_for_ha`가 `true`이면 까닭이 `ha_readiness`, `node_failure`, `insufficient_gpu`인 깨우기를 사람의
적용을 기다리지 않고 시작해야 한다(SHALL).

#### Scenario: 추천 모드에서 노드가 죽는다

- **GIVEN** 모드가 `recommend`이고 `node2`가 대기 중이다
- **WHEN** 켜져 있던 `node4`가 오프라인이 된다
- **THEN** 다음 판단에서 `node2`의 단계가 `waking`이 되고 최근 행동의 까닭은 `node_failure`다

#### Scenario: 스스로 깨우기를 껐다

- **GIVEN** `auto_wake_for_ha`가 `false`다
- **WHEN** N+1 판정이 `degraded`가 된다
- **THEN** 깨우기를 추천으로만 올린다

### Requirement: 사용률은 CPU와 할당 메모리 가운데 큰 쪽이다

리더는 노드의 분마다의 사용률을 그 분의 CPU 사용률(%)과 지금 할당 메모리 ÷ 노드 메모리(%) 가운데 큰 값으로 세고, 클러스터 사용률을 켜진
노드의 사용률을 노드 메모리로 가중한 평균으로 세야 한다(SHALL).

#### Scenario: 메모리가 더 찼다

- **GIVEN** 지난 40분 내내 CPU가 10%이고, 메모리 100 GiB인 노드에서 돌 VM의 할당 메모리가 60 GiB다
- **WHEN** 리더가 판단한다
- **THEN** 그 노드의 사용률은 40분 모두 60%다(메모리는 지금 값을 창 전체에 쓴다)

#### Scenario: 부하를 다시 읽는 간격

- **GIVEN** 리더가 부하 기록을 막 읽었다
- **WHEN** 60초 뒤 노드의 CPU가 95%로 오른다
- **THEN** 300초가 지나 기록을 다시 읽을 때까지 판단은 앞서 읽은 CPU 값을 쓴다(할당 메모리는 판단마다 지금 값으로 센다)
- **AND** `off_window_mins`와 `on_window_mins` 가운데 큰 값이나 `lookahead_hours`가 바뀌면 300초 전에도 다시 읽는다

#### Scenario: 기록을 읽지 못한다

- **WHEN** 켜진 노드 하나의 기록을 읽지 못했거나 창 안에 모르는 분이 있다
- **THEN** 그 노드는 한가하다고도 바쁘다고도 보지 않는다

### Requirement: 켜진 노드가 모두 창 내내 한가할 때만 끈다

리더는 켜져 일하는 모든 노드의 사용률이 지난 `off_window_mins`분의 모든 분에서 `target_low_pct` 아래일 때만 노드를 꺼야 한다(SHALL).

#### Scenario: 40분 안에 바쁜 분이 있다

- **GIVEN** 기본 설정이고, 다른 노드 하나의 40분 전 사용률이 50%였다
- **WHEN** 판단한다
- **THEN** 끄지 않고 `hold`는 `not_idle`이다

#### Scenario: 바쁜 분이 창 밖으로 나갔다

- **WHEN** 50%였던 분이 41분 전이다
- **THEN** 끌 노드를 고른다

### Requirement: 어제와 지난주의 같은 시간대를 내다본다

리더는 어제와 지난주 같은 시각부터 `lookahead_hours`시간의 클러스터 사용률 최댓값이 `target_low_pct` 이상이면 끄지 않고, `target_high_pct`를
넘으면 대기 노드 하나를 깨워야 한다(SHALL).

#### Scenario: 곧 바빠질 시간이다

- **GIVEN** 지난주 같은 시간대의 최댓값이 55%다
- **WHEN** 한가한 클러스터에서 판단한다
- **THEN** 끄지 않고 `hold`는 `lookahead`다

#### Scenario: 내다볼 기록이 없다

- **GIVEN** 지난주 기록이 없다
- **WHEN** 판단한다
- **THEN** `require_history`가 `true`이면 끄지 않고 `hold`는 `no_history`이며, `false`이면 있는 기록만 보고 끌 수 있다

#### Scenario: 미리 깨운다

- **GIVEN** 대기 노드가 있고 어제 같은 시간대의 최댓값이 85%다
- **WHEN** 지금 부하는 낮은데 판단한다
- **THEN** 대기 노드 하나를 깨우고 까닭은 `lookahead`다

### Requirement: 한 번에 노드 하나만 끄고 멈춘 까닭은 하나만 알린다

리더는 한 판단에서 많아야 노드 하나를 끄기 시작하고, 끄기를 멈출 클러스터 까닭이 있으면 끄지 않고 `mode_off`, `mixed_versions`, `upgrading`,
`waking`, `in_transition`, `not_idle`, `no_history`, `lookahead` 차례에서 처음 맞는 것을 `hold`로 알려야 한다(SHALL).

#### Scenario: 다른 노드가 바뀌는 중이다

- **GIVEN** 한 노드의 단계가 `evacuating`, `powering_off`, `waking` 가운데 하나다
- **WHEN** 나머지 노드가 모두 한가한 때 판단한다
- **THEN** 더 끄지 않고 `hold`는 깨울 일이 없으면 `in_transition`이다

#### Scenario: 업그레이드나 섞인 판

- **GIVEN** 끝나지 않은 `node-upgrade` Task가 있거나 `dpm`을 알리지 않은 노드가 있다
- **WHEN** 판단한다
- **THEN** 끄지 않고 `hold`는 각각 `upgrading`, `mixed_versions`다
- **AND** 깨울 까닭이 있으면 대기 노드는 깨운다

#### Scenario: 노드마다의 까닭

- **GIVEN** 끄기를 멈춘 까닭(`hold`)이 있다
- **WHEN** 게시판의 `skipped`를 본다
- **THEN** 단계가 `active`인 노드마다 많아야 한 줄이고, 걸린 규칙이 여럿이면 처음 걸린 것의 `code`와 `detail`만 있다
- **AND** 비우기를 셈해야 아는 `unmovable_vm`, `ha_readiness`, `ha_reserve`, `load`는 `hold`가 없을 때만 나온다

### Requirement: 클러스터 구성원의 여유를 지키는 노드만 끈다

리더는 위트니스, Raft 리더, 투표 멤버를 끄지 않고, 클러스터에 빠진 구성원이 있거나 그 노드를 끄면 켜진 비투표 노드가 남지 않을 때에도 끄지 않아야
한다(SHALL).

#### Scenario: 투표 멤버뿐인 클러스터

- **GIVEN** 노드 셋이 모두 투표 멤버다
- **WHEN** 모드 `auto`로 판단한다
- **THEN** 끌 노드가 없고 `skipped`의 코드는 리더가 `leader`, 나머지가 `voter`다(위트니스면 `witness`)

#### Scenario: 이미 빠진 노드가 있다

- **WHEN** 투표 멤버가 오프라인이거나, 위트니스가 아니고 단계가 `active`나 `evacuating`인 노드가 오프라인이거나, Raft 구성원을 바꾸는 중이다
- **THEN** 후보마다 코드 `cluster_degraded`로 끄지 않는다

#### Scenario: 마지막 비투표 노드다

- **GIVEN** 투표 멤버 셋과 켜진 learner 하나가 있다
- **WHEN** learner를 끌지 본다
- **THEN** 투표 멤버를 대신할 노드가 남지 않으므로 코드 `standby_learner`로 끄지 않는다

### Requirement: 다른 일을 맡은 노드는 끄지 않는다

리더는 SDN 중앙이나 Ceph 데몬을 맡았거나, DPM에서 빠졌거나, 관리자가 유지보수로 두었거나, 끝나지 않은 Task가 있거나, 옮길 수 없는 데이터·장치를
쓰는 VM이 있거나, 로컬 디스크 복제 대상이거나 현재 또는 지정된 이중화 보조 자리를 맡은 노드를 끄지 않아야 한다(SHALL).

#### Scenario: 노드마다의 거절 코드

- **WHEN** 후보에서 빠진 노드의 `skipped`를 본다
- **THEN** OVN 중앙은 `sdn_central`, Ceph mon·mgr·OSD·MDS·S3 게이트웨이는 `ceph`, `dpm: exclude`는 `excluded`, 관리자 유지보수는 `maintenance`, 끝나지 않은 Task는
  `busy`, 로컬 디스크 복제의 대상은 `replica_target`이다

#### Scenario: 파일 또는 객체 서비스만 맡은 노드

- **GIVEN** 앞선 거절 사유가 없고 Ceph가 `node2`를 `mds`에, `node3`를 `rgw`에 기록하고 있다
- **WHEN** 리더가 끌 노드를 고른다
- **THEN** `node2`와 `node3`를 모두 `ceph`로 제외한다. 남은 서버 수나 게이트웨이 응답 여부를 조건으로 두지 않는다

#### Scenario: 꺼진 VM의 로컬 디스크

- **GIVEN** 노드 로컬 풀에 디스크를 둔 VM이 꺼져 있다
- **WHEN** 그 디스크가 있는 노드를 본다
- **THEN** 코드 `local_disks`로 끄지 않는다(디스크를 옮겨 비우지 않는다)

#### Scenario: GPU VM이 돈다

- **WHEN** GPU를 쓰는 VM이 도는 노드를 본다
- **THEN** 코드 `gpu_vms`로 끄지 않고, GPU가 있어도 도는 GPU VM이 없는 노드는 끌 수 있다

#### Scenario: 번들 설치

- **WHEN** 패키지 설치 작업 `node-package-install`이 끝나지 않은 노드를 자동 전원 관리가 평가한다
- **THEN** 업그레이드 작업이 진행 중인 노드로 보아 끄지 않는다

#### Scenario: 보조 노드를 바꿔 지정했다

- **GIVEN** VM에 `spec.ft`가 있고 `status.ft.secondary`는 `n2`, `spec.ft.secondary_node`는 `n3`이며 앞선 거절 사유가 없다
- **WHEN** 리더가 대기 후보를 고른다
- **THEN** 현재 보조인 `n2`를 `replica_target`으로 제외하고, `status.ft.secondary`가 없으면 지정한 `n3`를 같은 사유로 제외한다
- **AND** `spec.power`가 `stopped`여도 같은 순서로 보조 노드를 판정한다

### Requirement: 깨울 수 있다고 확인된 노드만 끈다

리더는 깨우기 방법이 없거나, 첫 방법의 BMC에 닿지 않거나, 하드웨어 단계가 `critical`이거나, 지난 24시간 안에 깨우기에 실패한 노드를 끄지 않고,
모드 `auto`에서는 깨우기 시험을 지난 기록(`wake_verified`)이 없는 노드도 끄지 않아야 한다(SHALL).

#### Scenario: 노드마다의 거절 코드

- **WHEN** 후보에서 빠진 노드의 `skipped`를 본다
- **THEN** 방법이 없으면 `no_wake`, BMC에 닿지 않으면 `bmc_unreachable`, 하드웨어는 `hardware`, 깨우기 실패는 `wake_failed`, 시험이 없으면
  `wake_unverified`다

#### Scenario: 추천 모드에서 시험하지 않은 노드

- **GIVEN** 모드가 `recommend`이고 노드에 깨우기 방법만 있고 시험 기록이 없다
- **WHEN** 판단한다
- **THEN** 추천에서 빼지 않고 `reasons`에 `wake has not been tested yet (node power-test)`를 더한다

#### Scenario: BMC에 닿는지 모른다

- **GIVEN** 첫 방법이 `bmc`이고 하드웨어 감시가 BMC에 닿는지 알리지 않는다
- **WHEN** 판단한다
- **THEN** 이 까닭으로는 거절하지 않는다

### Requirement: 비운 뒤의 클러스터가 건강할 때만 끈다

리더는 지금 N+1 판정이 `ok`이고, 후보를 비우고 끈 상태를 미리 셈했을 때 옮기지 못하는 VM과 이중화 인계 대상이 모두 없고 N+1이 `ok`이며 HA 예약이 지켜지고 남은 노드의
메모리 사용률이 한도 아래일 때만 그 노드를 꺼야 한다(SHALL).

#### Scenario: 보호 중인 이중화 VM이 있는 노드

- **GIVEN** `a`의 VM `vm0000`은 보호 중이고 `b`에서 이어 갈 수 있다
- **WHEN** 리더가 `a`를 비운 뒤 계속 꺼 둘 수 있는지 계산한다
- **THEN** 인계가 가능해도 `vm0000`을 `blocked`에 넣고 `a`를 끄지 않는다

#### Scenario: 옮길 수 없는 VM이 있다

- **WHEN** 미리 셈한 비우기에서 VM `db`가 갈 곳이 없다
- **THEN** 코드 `unmovable_vm`, 문구 `cannot move db`로 그 노드를 빼고 다음 후보를 셈한다

#### Scenario: 남은 노드가 보통 한도에 들지 않는다

- **GIVEN** 오버커밋 한도가 있고, 남은 노드 어디도 VM `db`를 보통 한도 안에서 받지 못한다
- **WHEN** 후보의 비우기를 미리 셈한다
- **THEN** HA 복구의 비상 천장에는 들어도 코드 `unmovable_vm`으로 끄지 않는다

#### Scenario: 기밀 VM이 도는 노드

- **GIVEN** 후보 노드에 GPU가 없는 기밀 VM `cc`가 돌고 앞선 까닭에 걸리지 않는다
- **WHEN** 후보의 비우기를 미리 셈한다
- **THEN** `gpu_vms`가 아니라 코드 `unmovable_vm`, 문구 `cannot move cc`로 끄지 않는다

#### Scenario: N+1과 HA 예약

- **WHEN** 지금 N+1이 `degraded`이거나, 끈 뒤 N+1이 `ok`가 아니거나, 끈 뒤 HA 예약이 깨진다
- **THEN** 앞의 둘은 `ha_readiness`, 마지막은 `ha_reserve`로 끄지 않는다
- **AND** 지금 N+1이 이미 `ok`가 아니면 비우기를 셈하지 않는다

#### Scenario: 남은 노드가 바빠진다

- **GIVEN** 문턱이 기본값(45·81)이다
- **WHEN** 끈 뒤 남은 노드 하나가 71% 이상이 되거나, 남은 노드의 가중 평균이 63% 이상이 된다
- **THEN** 코드 `load`로 끄지 않는다

### Requirement: 켜 둘 노드 수와 끄기 간격과 허용 창을 지킨다

리더는 끄고 난 뒤 켜진 노드가 `min_on_hosts`와 위트니스를 뺀 투표 멤버 수 + 1 가운데 큰 수보다 적어지거나, 끄기 사이 쉼·깨운 뒤 쉼·하루 횟수에
걸리거나, 끄기 허용 창 밖이면 끄지 않아야 한다(SHALL).

#### Scenario: 켜 둘 노드 수

- **GIVEN** `min_on_hosts`가 3이고 켜진 노드가 셋이다
- **WHEN** 판단한다
- **THEN** 코드 `min_hosts`로 끄지 않는다

#### Scenario: 위트니스가 투표 멤버다

- **GIVEN** `min_on_hosts`가 3이고, 투표 멤버는 호스트 둘과 위트니스 하나이며, 켜진 호스트는 그 둘과 learner 둘로 넷이다
- **WHEN** 판단한다
- **THEN** 켜 둘 수는 큰 쪽인 3(투표 멤버 2 + 1도 3)이므로 learner 하나를 끌 수 있다

#### Scenario: 쉬는 시간과 횟수

- **WHEN** 어느 노드든 대기에 들어간 지 30분(`off_cooldown_mins`)이 안 됐거나, 후보가 깨어난 지 60분(`min_on_mins`)이 안 됐거나, 후보가 24시간 안에
  두 번(`max_cycles_per_day`) 대기에 들어갔다
- **THEN** 코드 `cooldown`으로 끄지 않는다

#### Scenario: 자정을 넘는 창

- **GIVEN** 창이 월요일 `20:00`~`07:00`이고 탄소 설정의 시간대가 `Asia/Seoul`이다
- **WHEN** 서울 시각으로 화요일 06:53과 화요일 07:53에 판단한다
- **THEN** 앞은 창 안이고 뒤는 코드 `window`로 끄지 않는다(탄소 시간대가 없거나 모르는 이름이면 UTC로 본다)

### Requirement: 옮길 것이 적은 노드부터 끈다

리더는 규칙을 지난 후보를 옮길 할당 메모리가 적은 순, 같으면 유휴 전력이 큰 순, 같으면 이름 순으로 하나씩 셈해 처음 통과한 노드를 꺼야
한다(SHALL).

#### Scenario: 옮길 메모리가 같다

- **GIVEN** `l5`와 `l6`의 옮길 메모리가 8 GiB로 같고 유휴 전력이 100 W와 150 W다
- **WHEN** 판단한다
- **THEN** `l6`을 고른다

#### Scenario: 앞 후보가 셈에서 떨어진다

- **WHEN** 첫 후보 `l4`에 옮길 수 없는 VM이 있다
- **THEN** `l4`를 `skipped`에 적고 다음 후보 `l5`를 끈다

### Requirement: 비우는 동안 다시 보고 어긋나면 되돌린다

리더는 끄거나 깨우는 중인 다른 노드가 없으면 단계가 `evacuating`인 노드를 판단 때마다 다시 보아 안전 규칙이 깨졌을 때 비우기를 멈추고 `active`로
되돌리고, DPM이 시작한 비우기는 모드가 `off`가 되거나 깨울 노드가 생겼을 때에도 되돌려야 한다(SHALL).

#### Scenario: 비우는 중에 DPM을 끈다

- **GIVEN** DPM이 `node4`를 비우는 중이다
- **WHEN** 모드를 `off`로 바꾼다
- **THEN** `node4`는 `active`가 되고 `last_error`는 `standby cancelled: DPM was turned off`이며, DPM이 켠 유지보수를 푼다
- **AND** 최근 행동에 `revert`, 감사 로그의 시스템 줄 `power.standby`에 `dpm: standby cancelled (DPM was turned off)`가 남는다

#### Scenario: 비우는 중에 투표 멤버가 죽는다

- **GIVEN** 끄거나 깨우는 중인 다른 노드가 없다
- **WHEN** 노드를 비우는 동안 투표 멤버 `v2`가 오프라인이 된다
- **THEN** 까닭 `cluster_degraded: voter v2 is offline`으로 되돌린다. 손으로 시작한 대기도 같다

#### Scenario: 다시 보지 않는 것

- **WHEN** 비우는 동안 켜 둘 노드 수·끄기 간격·허용 창·깨우기 시험 기록만 어긋나거나, 그 노드에 끝나지 않은 Task가 있거나, 깨울 대기 노드가 없는데
  지금 N+1이 `ok`가 아니게 된다
- **THEN** 그 까닭으로는 되돌리지 않는다(비우고 끈 상태의 N+1은 다시 셈한다)
- **AND** 단계가 `powering_off`가 된 뒤에는 안전 규칙이 깨지거나 모드가 바뀌거나 깨울 일이 생겨도 되돌리지 않는다. 노드가 꺼지지 않아 `active`로
  돌아가는 것은 `node-standby`가 다룬다

### Requirement: 부하가 높으면 대기 노드 하나를 깨운다

리더는 켜진 노드 하나의 사용률이 지난 `on_window_mins`분 내내 `target_high_pct`를 넘거나, 클러스터 사용률이 그동안 두 문턱의 가운데를 넘으면 대기
노드 하나를 깨워야 한다(SHALL).

#### Scenario: 5분 동안 뜨겁다

- **GIVEN** 문턱이 기본값이고 대기 노드가 있다
- **WHEN** 켜진 노드 하나의 사용률이 지난 5분 모두 90%다
- **THEN** 대기 노드 하나의 단계가 `waking`이 되고 까닭은 `load`다. 4분만 높으면 깨우지 않는다

#### Scenario: 모두 조금씩 높다

- **WHEN** 켜진 노드가 모두 70%로 5분을 지난다
- **THEN** 가운데인 63%를 넘으므로 까닭 `load`로 깨운다

#### Scenario: 이미 깨우는 중이다

- **WHEN** 다른 노드가 `waking`인 동안 부하가 높다
- **THEN** 부하·내다보기·자리 모자람·GPU 까닭으로 노드를 더 깨우지 않는다

#### Scenario: 깨울 까닭이 겹친다

- **WHEN** 부하가 높고 자리 모자람 신호와 GPU 자리를 기다리는 VM이 함께 있다
- **THEN** GPU, 부하, 내다보기, 자리 모자람 차례로 처음 맞는 까닭 하나로 노드 하나만 깨운다
- **AND** 같은 판단에서 `excluded`, `ha_readiness`, `node_failure`로 고른 노드가 있으면 이 넷은 보지 않는다

### Requirement: HA 대비가 모자라면 채워질 때까지 깨운다

리더는 N+1 판정이 `ok`가 아니거나 HA 예약이 지켜지지 않으면, 깨우는 중인 노드와 고른 노드가 켜졌다고 셈해 둘 다 채워질 때까지 대기 노드를 차례로
골라 모두 깨워야 한다(SHALL).

#### Scenario: 둘을 깨워야 채워진다

- **GIVEN** 대기 노드가 셋이고 N+1이 `insufficient`이며 둘을 켜면 `ok`가 된다
- **WHEN** 모드 `auto`로 판단한다
- **THEN** 한 판단에서 노드 둘을 깨우고 까닭은 둘 다 `ha_readiness`다

#### Scenario: 모두 깨워도 모자란다

- **WHEN** 셋을 모두 켜도 HA 예약이 모자란다
- **THEN** 셋을 모두 깨운다

### Requirement: 켜 둔 노드가 죽으면 적어도 하나를 깨운다

리더는 위트니스가 아니고 단계가 `active`인 노드가 오프라인이면 깨우는 중인 노드가 없을 때 N+1과 상관없이 대기 노드를 적어도 하나 깨우고, 까닭은
HA 대비도 모자라면 `ha_readiness`, 아니면 `node_failure`로 적어야 한다(SHALL).

#### Scenario: N+1은 아직 괜찮다

- **GIVEN** 대기 노드가 셋이고 N+1 판정은 `ok`다
- **WHEN** 투표 멤버 `v3`이 오프라인이 된다
- **THEN** 대기 노드 하나를 깨우고 까닭은 `node_failure`이며, 노드를 새로 끄지 않는다

### Requirement: 배치가 자리 없음으로 거절되면 대기 노드를 깨운다

API는 DPM이 `off`가 아닐 때 켜는 VM의 노드 고르기가 409 `no_node`로, 또는 HA 용량 확인이 409 `ha_capacity`로 거절되면 리더에 알리고, 리더는
300초 안에 받은 신호가 있으면 대기 노드 하나를 깨워야 한다(SHALL).

#### Scenario: 켤 곳이 없다

- **GIVEN** 모드가 `auto`이고 `node2`가 대기 중이다
- **WHEN** 노드가 정해지지 않은 VM `big`의 켜기가 409 `no_node`로 거절된다
- **THEN** 다음 판단에서 `node2`를 깨우고 까닭은 `shortfall`이다
- **AND** 거절된 켜기는 이어서 하지 않으므로 다시 요청해야 한다

#### Scenario: 자리가 아닌 까닭의 `no_node`

- **WHEN** 켜진 노드 어디에도 VM이 쓰는 네트워크의 브리지가 없어 `no_node`가 난다
- **THEN** 메모리 부족이 아니어도 같은 신호로 보고 대기 노드를 깨운다

#### Scenario: 리더가 아닌 노드에서 거절된다

- **WHEN** 리더가 아닌 노드가 켜기를 거절한다
- **THEN** 노드 사이 호출로 리더에 알리고, 알리기를 기다리지 않고 요청에 답한다. 알리지 못해도 요청의 답은 같다

### Requirement: GPU 자리를 기다리는 VM이 있으면 그 풀의 노드를 깨운다

리더는 HA가 GPU 자리를 기다리는 VM(`status.ha.waiting`이 `insufficient_gpu`)이 있으면 그 VM이 쓰는 GPU 풀의 장치를 가진 대기 노드 하나를 깨워야
한다(SHALL).

#### Scenario: 장치를 가진 노드만 고른다

- **GIVEN** 대기 노드 `node2`에는 GPU가 없고 `node4`에는 풀 `a100`의 장치가 있다
- **WHEN** 풀 `a100`을 쓰는 HA VM이 `insufficient_gpu`로 기다린다
- **THEN** `node4`만 깨우고 까닭은 `insufficient_gpu`다

### Requirement: 깨운 적 있고 큰 노드부터 깨운다

리더는 깨울 노드를 단계가 `standby`이고 깨우기 방법이 있는 노드에서 깨우기 시험을 지난 것, 용량이 큰 것, 유휴 전력이 작은 것, 이름 순으로 골라야
한다(SHALL).

#### Scenario: 시험을 지난 노드가 먼저다

- **GIVEN** 시험을 지나지 않은 256 GiB 노드와 시험을 지난 128 GiB 노드가 대기 중이다
- **WHEN** 하나를 깨워야 한다
- **THEN** 128 GiB 노드를 깨운다

#### Scenario: 깨우기에 실패했다

- **GIVEN** 부하로 `node2`를 깨웠지만 깨우기가 실패해 `wake_failed`가 됐고(걸리는 시간은 `node-standby`) 부하는 그대로다
- **WHEN** 다음 판단을 한다
- **THEN** 다음 대기 노드 `node3`을 깨운다. `node2`는 누가 손으로 깨우거나 스스로 돌아올 때까지 다시 고르지 않는다

#### Scenario: 손으로 재운 노드도 고른다

- **GIVEN** 모드가 `auto`이고 관리자가 `node standby`로 재운 `node2`만 대기 중이다
- **WHEN** 부하·내다보기·HA 대비·노드 장애·자리 모자람·GPU 가운데 하나로 깨울 일이 생긴다
- **THEN** `node2`를 깨우고 그 노드의 `by`는 `dpm`이 된다

### Requirement: 추천은 리더가 다시 확인한 뒤 적용한다

API는 `POST /dpm/recommendations/{id}/apply`를 관리자(`cluster.admin`)에게서만 받고, 리더 노드에서 모드가 아직 `recommend`이고 끄기 추천이면 지금
상태로 다시 판단해 끌 수 있을 때, 깨우기 추천이면 그 노드가 아직 `standby`일 때만 비우기나 깨우기를 시작하고 202와 그 Task로 답해야 한다(SHALL).

#### Scenario: 끄기 추천을 적용한다

- **WHEN** 관리자가 리더에서 `node2`의 끄기 추천을 적용한다
- **THEN** 202이고 답은 `spec.op.kind`가 `node-drain`인 Task이며 `node2`의 단계는 `evacuating`, `by`는 `dpm`이다
- **AND** 그 추천은 게시판에서 빠지고, 최근 행동에 `recommendation applied by <사용자>`, 감사 설명에 `dpm recommendation <id>`가 남는다
- **AND** 깨우기 추천이면 `spec.op.kind`가 `node-wake`이고, 깨울 까닭이 아직 남았는지는 다시 보지 않는다

#### Scenario: 권한과 없는 추천

- **WHEN** `operator`가 적용하거나, 관리자가 게시판에 없는 id나 UUID가 아닌 글을 적용한다
- **THEN** 앞은 403이고 뒤는 404 `recommendation_not_found`다

#### Scenario: 추천이 낡았다

- **WHEN** 모드가 `recommend`가 아니게 됐거나 깨울 노드가 대기를 벗어난 뒤 리더가 아직 다시 판단하지 않았거나, 리더가 아닌 노드에 요청했다
- **THEN** 409 `recommendation_stale`이다. 리더가 아니면 문구가 요청을 보낼 노드의 이름을 적고 대신 보내지 않는다
- **AND** 리더의 다음 판단이 그 추천을 게시판에서 뺀 뒤에는 404 `recommendation_not_found`다

#### Scenario: 다시 보니 끌 수 없다

- **WHEN** 끄기 추천을 적용할 때 노드가 규칙 하나에 걸리거나 클러스터가 끄기를 멈춘 상태다
- **THEN** 409 `dpm_refused`이고 `details.code`가 그 거절 코드나 `hold`의 값이다

### Requirement: 미리 보기는 바꿀 설정으로 같은 판단을 하고 아무것도 바꾸지 않는다

API는 `POST /dpm/preview`를 받으면 `settings`에 준 칸을 지금 설정에 얹어 전원 관리자와 같은 함수로 판단한 `plan`과 본 설정을 200으로 답하고,
클러스터를 바꾸지 않아야 한다(SHALL).

#### Scenario: `auto`로 바꾸면 무엇을 끄나

- **GIVEN** 모드가 `off`인 한가한 클러스터다
- **WHEN** 관리자가 `{"settings": {"mode": "auto"}}`를 보낸다
- **THEN** 200이고 `settings.mode`는 `auto`, `plan.off.node`는 끌 노드의 id이며 그 노드의 단계는 `active` 그대로다

#### Scenario: 몸을 비운다

- **WHEN** `{}`를 보낸다
- **THEN** 지금 설정으로 판단하므로 모드가 `off`이면 `plan.hold`는 `mode_off`다

#### Scenario: 읽기 권한만 있다

- **WHEN** 루트의 `cluster.read`만 있는 `viewer`가 미리 보기를 부른다
- **THEN** 200이다

#### Scenario: 틀린 설정

- **WHEN** `{"settings": {"target_low_pct": 5}}`를 보낸다
- **THEN** 400이다

### Requirement: 상태는 리더의 마지막 판단과 노드마다의 단계를 보인다

API는 `cluster.read`가 있는 사용자의 `GET /dpm`에 지금 설정, 리더의 마지막 판단(`board`), 전원 관리 설정이 있는 노드의 단계와 대기 횟수, 대기 노드
수, 아낀 전력량을 답해야 한다(SHALL).

#### Scenario: 대기 노드 둘

- **GIVEN** DPM이 `node2`와 `node3`을 차례로 재웠다
- **WHEN** `viewer`가 `GET /dpm`을 부른다
- **THEN** 200이고 `standby`는 2(단계 `standby`와 `wake_failed`를 센다), `nodes`의 `node2`는 `phase`가 `standby`, `cycles`가 1이다
- **AND** `board.actions`에 끄기 두 줄이 있다(새것이 끝이고 최근 20개까지 남는다)

#### Scenario: 아낀 전력량

- **GIVEN** 유휴 전력 150 W, `standby_w` 10인 노드가 두 시간 대기했다
- **WHEN** 상태를 본다
- **THEN** 그 노드의 `saved_wh`는 280이다. 아직 대기면 지금까지 세고, 유휴 전력을 모르면 더하지 않는다

#### Scenario: 최근 행동에 남는 것

- **WHEN** 리더가 DPM으로 끄기나 깨우기를 시작하거나, 비우기를 되돌리거나, 추천을 적용한다
- **THEN** `board.actions`에 `standby`, `wake`, `revert` 가운데 하나로 남고, 스스로 시작한 끄기의 `detail`은
  `cluster use below 45% for 40m; saves about 150 W`처럼 까닭을 `; `로 이은 글이다
- **AND** 손 대기와 손 깨우기, 시작하지 못한 끄기와 깨우기는 남지 않는다

#### Scenario: 모드가 `off`다

- **WHEN** 모드가 `off`인 클러스터에서 리더가 판단한 뒤 상태를 본다
- **THEN** `board`에 `computed_at`과 `skipped`가 있고 `hold`는 `mode_off`다

#### Scenario: 게시판이 없다

- **WHEN** 리더가 막 바뀌거나 다시 떠 아직 판단하지 않았거나, 리더가 아닌 노드가 리더의 게시판을 읽지 못한다
- **THEN** `board` 없이 200으로 답한다

### Requirement: CLI는 같은 API로 상태를 보이고 준 칸만 바꾼다

CLI는 `dpm status`로 `GET /dpm`을, `dpm set`으로 준 칸만 담은 `PATCH /settings`를, `dpm preview`로 `POST /dpm/preview`를, `dpm apply`로 추천 적용을
불러야 한다(SHALL).

#### Scenario: 칸을 바꾼다

- **WHEN** `orbivisorctl dpm set mode=auto target_low_pct=40 require_history=false`를 실행한다
- **THEN** `energy.dpm`에 `{"mode": "auto", "target_low_pct": 40, "require_history": false}`만 담아 보낸다(값은 JSON으로 읽고 안 되면 문자열로 본다)
- **AND** 끝나면 `dpm settings updated (mode auto)`를 출력한다

#### Scenario: 상태와 미리 보기의 출력

- **WHEN** 대기 노드가 하나이고 아낀 전력량이 280 Wh인 클러스터에서 `dpm status`를, 이어 `dpm preview mode=auto`를 실행한다
- **THEN** 상태의 첫 줄은 `mode: recommend  standby: 1  saved: 280 Wh`이고, 판단과 추천 다음에 노드 표(`NODE`, `PHASE`, `DPM`, `VERIFIED`, `CYCLES`,
  `SAVED_WH`)가 나온다. 게시판이 없으면 판단 대신 `leader: no decision yet`가 나온다
- **AND** 미리 보기는 끌 노드를 `standby: svc03 (<까닭>)`, 추천으로만 올릴 깨우기를 `wake: svc03 (load, recommended)`로 보인다

#### Scenario: `=`가 없다

- **WHEN** `orbivisorctl dpm set mode`를 실행한다
- **THEN** 요청을 보내지 않고 `"mode" is not KEY=VALUE`로 실패한다

#### Scenario: 상태의 노드 이름

- **WHEN** 전원 관리 설정이 없는 노드가 `skipped`에 있는 채로 `dpm status`를 실행한다
- **THEN** 노드 목록에서 이름을 찾아 `svc01: leader — the Raft leader runs the power manager`처럼 보인다

#### Scenario: 추천을 적용한다

- **WHEN** `orbivisorctl dpm apply <ID>`가 받아들여진다
- **THEN** 끝나기를 기다리지 않고 `recommendation applied (node-wake task <id>)`처럼 Task를 알린다

### Requirement: 웹은 모든 노드가 `dpm`을 알릴 때만 전원 관리 화면을 보인다

웹 화면은 모든 노드가 `dpm`을 알릴 때만 설정의 전원 관리(DPM) 카드와 용량 계획의 전원 탭을 보이고, 카드는 서버와 같은 범위 검사를 지난 바뀐 칸만
미리 보기와 저장으로 보내야 한다(SHALL).

#### Scenario: 저장하지 않은 설정을 미리 본다

- **WHEN** 카드에서 모드를 추천으로 고르고 미리 보기를 누른다
- **THEN** `{"settings": {"mode": "recommend"}}`를 보내 끌 노드와 노드마다 후보가 아닌 까닭을 보이고, 저장하면 `{"energy": {"dpm": {"mode": "recommend"}}}`만
  보낸다

#### Scenario: 문턱이 가깝다

- **WHEN** 높은 문턱을 50으로 고쳐 저장한다
- **THEN** 낮은 문턱보다 10 이상 커야 한다고 알리고 요청을 보내지 않는다

#### Scenario: 마지막 판단을 본다

- **WHEN** 용량 계획의 전원 탭을 열어 둔다
- **THEN** `GET /dpm`을 15초마다 다시 읽어 모드, 클러스터 사용률, 판단 시각, 끄기를 멈춘 까닭, 노드마다의 단계와 깨우기 시험, 최근 행동(새것 먼저)을
  보인다

#### Scenario: 추천을 적용한다

- **WHEN** 전원 탭을 연다
- **THEN** 추천과 마지막 판단은 보이고, 적용 단추는 루트 `cluster.admin`이 있는 사용자에게만 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 판단은 리더의 전원 관리자만 한다 | `crates/orbivisor-api/src/power_manager.rs::run` `crates/orbivisor-api/src/power_manager.rs::tick_once` `crates/orbivisor-api/src/power_manager.rs::forget` `crates/orbivisor-api/src/restore_hold.rs::active` | `crates/orbivisor-api/tests/dpm.rs::a_new_leader_continues_or_reverts_an_evacuation` | 시험 |
| 모든 노드가 `dpm`을 알릴 때만 요청을 받는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/dpm_api.rs::preview_dpm` `crates/orbivisor-api/src/dpm_api.rs::apply_dpm_recommendation` `crates/orbivisor-types/src/node.rs::DPM` | — | 코드 |
| DPM 설정은 준 칸만 바꾸고 범위 밖의 값을 거절한다 | `crates/orbivisor-api/src/dpm_api.rs::merge_settings` `crates/orbivisor-types/src/dpm.rs::DpmSettings` | `crates/orbivisor-types/src/dpm/tests.rs::settings_write_only_changed_fields_and_validate_ranges` `crates/orbivisor-api/tests/dpm.rs::preview_uses_the_given_settings` `crates/orbivisor-api/tests/dpm.rs::turning_dpm_off_wakes_every_node` | 시험 |
| 끄기를 풀면 DPM이 재운 노드를 깨운다 | `crates/orbivisor-types/src/dpm.rs::plan` | `crates/orbivisor-types/src/dpm/tests.rs::mode_off_wakes_every_standby_node` `crates/orbivisor-types/src/dpm/tests.rs::recommend_wakes_on_its_own_only_for_safety` `crates/orbivisor-api/tests/dpm.rs::turning_dpm_off_wakes_every_node` | 시험 |
| `recommend` 모드는 끄기와 깨우기를 추천으로만 올린다 | `crates/orbivisor-api/src/power_manager.rs::tick_once` `crates/orbivisor-api/src/power_manager.rs::recommend` | `crates/orbivisor-api/tests/dpm.rs::recommendations_are_published_and_applied_after_a_recheck` | 시험 |
| 안전을 위한 깨우기는 추천 모드에서도 스스로 한다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-types/src/dpm.rs::safety` | `crates/orbivisor-types/src/dpm/tests.rs::recommend_wakes_on_its_own_only_for_safety` `crates/orbivisor-api/tests/dpm.rs::a_node_failure_wakes_even_in_recommend_mode` | 시험 |
| 사용률은 CPU와 할당 메모리 가운데 큰 쪽이다 | `crates/orbivisor-api/src/power_manager.rs::prepare` `crates/orbivisor-api/src/power_manager.rs::mem_pct` `crates/orbivisor-api/src/power_manager.rs::loads` `crates/orbivisor-types/src/dpm.rs::cluster_minutes` | — | 코드 |
| 켜진 노드가 모두 창 내내 한가할 때만 끈다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-types/src/dpm.rs::window_all` | `crates/orbivisor-types/src/dpm/tests.rs::powering_off_needs_the_whole_off_window_below_low` | 시험 |
| 어제와 지난주의 같은 시간대를 내다본다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-api/src/power_manager.rs::loads` | `crates/orbivisor-types/src/dpm/tests.rs::lookahead_blocks_power_off_and_wakes_ahead_of_load` | 시험 |
| 한 번에 노드 하나만 끄고 멈춘 까닭은 하나만 알린다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-types/src/dpm.rs::OffHold` | `crates/orbivisor-types/src/dpm/tests.rs::only_one_node_changes_at_a_time` `crates/orbivisor-types/src/dpm/tests.rs::mixed_versions_and_upgrades_stop_power_off_but_not_waking` `crates/orbivisor-api/tests/dpm.rs::upgrades_and_mixed_versions_pause_standby` | 시험 |
| 클러스터 구성원의 여유를 지키는 노드만 끈다 | `crates/orbivisor-types/src/dpm.rs::cheap_rules` `crates/orbivisor-types/src/dpm.rs::MIN_SPARE_MEMBERS` | `crates/orbivisor-types/src/dpm/tests.rs::every_rule_refuses_with_its_code_and_passes_otherwise` `crates/orbivisor-types/src/dpm/tests.rs::a_cluster_of_voters_only_has_no_candidate` `crates/orbivisor-api/tests/dpm.rs::voters_only_stay_on` | 시험 |
| 다른 일을 맡은 노드는 끄지 않는다 | `crates/orbivisor-types/src/dpm.rs::cheap_rules` `crates/orbivisor-api/src/node_power.rs::collect` `crates/orbivisor-types/src/task.rs::is_node_upgrade` `crates/orbivisor-api/src/placement.rs::ft_secondary` | `crates/orbivisor-types/src/dpm/tests.rs::every_rule_refuses_with_its_code_and_passes_otherwise` `crates/orbivisor-api/tests/dpm.rs::a_node_running_gpu_vms_is_not_put_in_standby` `crates/orbivisor-api/tests/node_power.rs::a_node_with_a_secondary_does_not_sleep` | 시험 |
| 깨울 수 있다고 확인된 노드만 끈다 | `crates/orbivisor-types/src/dpm.rs::cheap_rules` | `crates/orbivisor-types/src/dpm/tests.rs::every_rule_refuses_with_its_code_and_passes_otherwise` `crates/orbivisor-types/src/dpm/tests.rs::recommend_shows_an_untested_wake_as_a_note_not_a_refusal` `crates/orbivisor-types/src/dpm/tests.rs::rules_pass_at_their_edges` | 시험 |
| 비운 뒤의 클러스터가 건강할 때만 끈다 | `crates/orbivisor-types/src/dpm.rs::simulated_rules` `crates/orbivisor-api/src/simulate_api.rs::simulate_off` `crates/orbivisor-api/src/tasks/drain.rs::target` | `crates/orbivisor-types/src/dpm/tests.rs::every_rule_refuses_with_its_code_and_passes_otherwise` `crates/orbivisor-types/src/dpm/tests.rs::a_not_ok_readiness_now_refuses_before_simulating` `crates/orbivisor-api/src/simulate_api.rs::a_protected_vm_is_handed_to_its_second_copy` | 시험 |
| 켜 둘 노드 수와 끄기 간격과 허용 창을 지킨다 | `crates/orbivisor-types/src/dpm.rs::cheap_rules` `crates/orbivisor-types/src/dpm.rs::in_windows` `crates/orbivisor-api/src/power_manager.rs::timezone` | `crates/orbivisor-types/src/dpm/tests.rs::every_rule_refuses_with_its_code_and_passes_otherwise` `crates/orbivisor-types/src/dpm/tests.rs::the_window_follows_the_time_zone_and_crosses_midnight` `crates/orbivisor-api/tests/dpm.rs::an_idle_cluster_puts_one_learner_in_standby_at_a_time` | 시험 |
| 옮길 것이 적은 노드부터 끈다 | `crates/orbivisor-types/src/dpm.rs::plan` | `crates/orbivisor-types/src/dpm/tests.rs::candidates_go_by_memory_to_move_then_idle_watts_then_name` `crates/orbivisor-types/src/dpm/tests.rs::a_failed_simulation_moves_on_to_the_next_candidate` | 시험 |
| 비우는 동안 다시 보고 어긋나면 되돌린다 | `crates/orbivisor-api/src/power_manager.rs::recheck` `crates/orbivisor-types/src/dpm.rs::judge_off` `crates/orbivisor-api/src/power_manager.rs::revert` `crates/orbivisor-api/src/power_manager.rs::tick_once` | `crates/orbivisor-api/tests/dpm.rs::turning_dpm_off_wakes_every_node` `crates/orbivisor-api/tests/dpm.rs::a_new_leader_continues_or_reverts_an_evacuation` | 시험 |
| 부하가 높으면 대기 노드 하나를 깨운다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-types/src/dpm.rs::cluster_minutes` | `crates/orbivisor-types/src/dpm/tests.rs::waking_for_load_needs_only_the_short_on_window` `crates/orbivisor-types/src/dpm/tests.rs::the_cluster_average_above_the_middle_also_wakes` `crates/orbivisor-api/tests/dpm.rs::high_load_wakes_a_standby_node` | 시험 |
| HA 대비가 모자라면 채워질 때까지 깨운다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-api/src/simulate_api.rs::simulate_on` | `crates/orbivisor-types/src/dpm/tests.rs::an_ha_signal_wakes_nodes_until_readiness_is_ok` | 시험 |
| 켜 둔 노드가 죽으면 적어도 하나를 깨운다 | `crates/orbivisor-types/src/dpm.rs::plan` | `crates/orbivisor-types/src/dpm/tests.rs::a_node_failure_wakes_at_least_one` `crates/orbivisor-api/tests/dpm.rs::a_node_failure_wakes_even_in_recommend_mode` | 시험 |
| 배치가 자리 없음으로 거절되면 대기 노드를 깨운다 | `crates/orbivisor-api/src/power_manager.rs::record_shortfall` `crates/orbivisor-api/src/vms.rs::no_node_error` `crates/orbivisor-api/src/vms.rs::check_ha_capacity` `crates/orbivisor-api/src/placement_board.rs::shortfall` | `crates/orbivisor-api/tests/dpm.rs::a_placement_shortfall_wakes_a_standby_node` | 시험 |
| GPU 자리를 기다리는 VM이 있으면 그 풀의 노드를 깨운다 | `crates/orbivisor-types/src/dpm.rs::plan` `crates/orbivisor-api/src/node_power.rs::gpu_pools_of` | `crates/orbivisor-types/src/dpm/tests.rs::a_vm_waiting_for_gpus_wakes_the_standby_node_with_that_pool` `crates/orbivisor-api/tests/dpm.rs::a_vm_waiting_for_gpus_wakes_a_standby_gpu_node` | 시험 |
| 깨운 적 있고 큰 노드부터 깨운다 | `crates/orbivisor-types/src/dpm.rs::wake_order` `crates/orbivisor-api/src/node_power.rs::begin_wake` | `crates/orbivisor-types/src/dpm/tests.rs::wake_order_is_verified_then_capacity_then_idle_watts_then_name` `crates/orbivisor-api/tests/dpm.rs::a_failed_wake_moves_on_to_the_next_node` | 시험 |
| 추천은 리더가 다시 확인한 뒤 적용한다 | `crates/orbivisor-api/src/dpm_api.rs::apply_dpm_recommendation` | `crates/orbivisor-api/tests/dpm.rs::recommendations_are_published_and_applied_after_a_recheck` | 시험 |
| 미리 보기는 바꿀 설정으로 같은 판단을 하고 아무것도 바꾸지 않는다 | `crates/orbivisor-api/src/dpm_api.rs::preview_dpm` `crates/orbivisor-api/src/power_manager.rs::prepare` | `crates/orbivisor-api/tests/dpm.rs::preview_uses_the_given_settings` | 시험 |
| 상태는 리더의 마지막 판단과 노드마다의 단계를 보인다 | `crates/orbivisor-api/src/dpm_api.rs::get_dpm` `crates/orbivisor-api/src/power_manager.rs::act` `crates/orbivisor-api/src/score.rs::status` `crates/orbivisor-types/src/dpm.rs::saved_wh` | `crates/orbivisor-api/tests/dpm.rs::an_idle_cluster_puts_one_learner_in_standby_at_a_time` `crates/orbivisor-types/src/dpm/tests.rs::saved_wh_counts_idle_minus_standby_watts` `crates/orbivisor-types/src/dpm/tests.rs::the_board_keeps_the_latest_actions` | 시험 |
| CLI는 같은 API로 상태를 보이고 준 칸만 바꾼다 | `crates/orbivisorctl/src/dpm.rs::dpm` `crates/orbivisorctl/src/dpm.rs::settings_patch` `crates/orbivisorctl/src/dpm.rs::plan_lines` `crates/orbivisorctl/src/dpm.rs::names` | `crates/orbivisorctl/src/dpm.rs::values_are_json_or_strings` `crates/orbivisorctl/src/dpm.rs::status_set_preview_and_apply` `crates/orbivisorctl/src/dpm.rs::status_names_nodes_without_power_settings` | 시험 |
| 웹은 모든 노드가 `dpm`을 알릴 때만 전원 관리 화면을 보인다 | `web/src/settings/EnergySection.tsx::DpmCard` `web/src/settings/SettingsPage.tsx::EnergySlot` `web/src/capacity/PowerTab.tsx::PowerTab` `web/src/energy/api.ts::useDpm` `web/src/energy/settings.ts::dpmErrors` | `web/src/settings/EnergySection.test.tsx` `web/src/capacity/PowerTab.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 194·195에서 늘어난 Ceph 데몬 역할도 처음부터 끄기 후보에서 뺀다. `crates/orbivisor-api/tests/node_power.rs::power_management_keeps_gateway_and_mds_nodes_on`은 같은 입력을 쓰는 손 대기 미리보기를 확인한다. 자동 후보에서의 두 역할은 코드 대조다.
- **이번 증분** — 계획 177의 이중화 VM은 노드가 돌아오는 업그레이드 비우기와 노드를 계속 끄는 DPM에서 다르게 취급한다. 전자는 `ha-simulation`에서 다룬다.

- **계보**: 설계 `docs/superpowers/specs/2026-12-07-energy-design.md` §8~§10·§13·§16이 모드·판단·안전 규칙·기능을 정했고, 계획 93
  (`docs/superpowers/plans/2026-12-07-plan93-energy.md`)이 만들었다. 계획 94가 거절 `gpu_vms`와 깨우기 까닭 `insufficient_gpu`를, 계획 143이 복구 보류
  중 쉬기를 더했다.
- **문서와 코드의 차이**:
  - `docs/guide/energy.md` 언제 끄고 언제 깨우나 — 메모리 사용률은 할당 ÷ 오버커밋의 할당 가능 — 코드는 배율과 호스트 예약을 보지 않고 노드
    메모리(`status.memory_mib`)로 나눈다. 끈 뒤 남은 노드의 사용률도 같다.
  - 같은 절 — "수동 대기는 건드리지 않는다" — 모드 `off`와 `exclude`의 깨우기만 그렇다. 부하·내다보기·HA 대비·노드 장애·자리 모자람·GPU로 깨울 때는
    손으로 재운 노드도 고르고, 깨우면서 `by`를 `dpm`으로 바꾼다.
  - 같은 절 — 내다보기는 같은 시각의 클러스터 사용률 — 코드는 노드마다의 최댓값을 가중 평균해, 노드의 봉우리가 서로 다른 때면 실제보다 높게 본다.
  - 같은 문서의 안전 규칙 표와 깨우기 표 — `gpu_vms`와 `insufficient_gpu`가 없다(`docs/guide/gpu.md`에는 있다).
  - 같은 문서의 안전 규칙 4·10 — SDN 게이트웨이와 노드 로컬 백업 저장소가 있는 노드는 끄지 않는다 — 입력을 늘 비워 두어 두 거절이 나오지 않는다(남은
    의문의 첫 줄).
  - 같은 문서의 안전 규칙 2와 `node_failure` 줄 — "대기가 아닌 노드"가 오프라인이면 — `cluster_degraded`는 투표 멤버가 아니면 단계가 `active`나
    `evacuating`인 노드만, `node_failure`는 `active`인 노드만 센다. 깨우기에 실패한 노드가 꺼진 채여도 다른 노드를 끌 수 있다.
  - 같은 문서의 안전 규칙 12 — 켜 둘 수는 투표 멤버 수 + 1 이상 — 투표 멤버에서 위트니스를 빼고 센다.
  - 같은 문서의 CLI·API 요약 — 추천 적용은 모드·`hold`·노드 판정·단계를 다시 보고, 클러스터가 바뀌었으면 409 `recommendation_stale` — 끄기 추천이
    `hold`나 규칙에 걸리면 409 `dpm_refused`이고, 깨우기 추천은 모드와 단계만 다시 본다.
  - 같은 문서의 모드 표·설정 표와 `docs/guide/capacity.md` 전원(DPM) — 추천 모드에서 스스로 깨우는 까닭은 HA 대비와 노드 장애 — 코드는
    `insufficient_gpu`도 스스로 깨운다(`docs/guide/gpu.md`는 코드와 같다).
  - `docs/guide/capacity.md` 전원(DPM) — 추천 카드에 "되돌리기"가 있다 — 추천은 끄기와 깨우기뿐이고 되돌리기는 최근 행동에만 나온다.
  - 설계 §9.3과 `record_shortfall`의 주석 — `no_capacity` 거절도 신호를 보낸다 — `no_node`와 `ha_capacity`만 보낸다(남은 의문).
  - 설계 §10 — 끄면 살아 있는 비투표 구성원이 둘 아래면 끄지 않고, `powering_off`에서도, 업그레이드 중인지도 다시 본다 — 코드는 하나만 남으면 되고
    `evacuating`만 다시 보며, 비우는 중에 업그레이드가 시작되거나 섞인 판이 되어도 그 비우기를 이어 간다. 안내서는 앞의 둘이 코드와 같다.
  - `D-1`(남은 노드가 보통 한도에 들지 않을 때의 까닭은 `overcommit`이 아니라 `unmovable_vm`), `D-117`(Ceph 노드는 묻지 않고 거절).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 판단은 리더의…: 2초·30초 간격, "복구 보류 중이다".
  - DPM 설정은…: 오류 문구의 앞머리 `energy.dpm: `과 `null`, "기본값으로 돌아간다"의 감사 설명.
  - `recommend` 모드는…: "자리 모자람으로 깨울 일이 생긴다"(판단 함수의 `auto: false`만 시험이 본다), 추천의 `off` 칸들.
  - 안전을 위한 깨우기는…: "스스로 깨우기를 껐다"가 게시판에 올라가는 것.
  - 한 번에 노드 하나만…: 까닭이 여럿일 때의 차례, "노드마다의 까닭"의 `hold`가 있을 때 셈하지 않는 것.
  - 클러스터 구성원의…: 위트니스의 게시판 표시, 오프라인 노드를 단계로 가르는 것.
  - 다른 일을 맡은…: "보조 노드를 바꿔 지정했다"의 우선순위·지정값 대체와 꺼진 VM 판정. 대기 요청 시험은 보호된 보조의 `replica_target` 거절을 확인한다.
    자동 전원 관리 시험은 `gpu_vms`만 끝까지 확인한다. "꺼진 VM의 로컬 디스크"는 `dpm-it` 기능을 켰을 때만 여러 데몬 시험이 확인한다.
  - 비운 뒤의…: "남은 노드가 보통 한도에 들지 않는다", "기밀 VM이 도는 노드".
  - 켜 둘 노드 수와…: "위트니스가 투표 멤버다", 탄소 설정의 시간대를 쓰는 것(함수에 시간대를 바로 준 시험만 있다).
  - 비우는 동안…: "비우는 중에 투표 멤버가 죽는다"와 "다시 보지 않는 것". 여러 데몬 시험
    `crates/orbivisord/tests/dpm.rs::dpm_puts_a_learner_to_standby_and_wakes_it_for_need`은 이어짐과 되돌림을 모두 통과시킨다. `last_error`의 전체 문구와
    감사 줄도 시험이 보지 않는다.
  - 부하가 높으면…: 깨우는 중일 때의 부하·내다보기·GPU(시험은 자리 모자람만 본다), "깨울 까닭이 겹친다"의 차례.
  - 배치가 자리 없음으로…: "리더가 아닌 노드에서 거절된다"의 전체 흐름(`crates/orbivisor-peer/tests/grpc.rs`가 호출만 본다), `ha_capacity`의 신호.
  - 깨운 적 있고…: "손으로 재운 노드도 고른다".
  - 추천은 리더가…: 깨우기 추천의 적용, 다음 판단 뒤의 404, "다시 보니 끌 수 없다", 리더가 아닌 노드, 감사 설명.
  - 미리 보기는…: "읽기 권한만 있다".
  - 상태는…: "최근 행동에 남는 것"의 `detail`과 남지 않는 것, "게시판이 없다".
  - CLI는…: 게시판이 없을 때의 줄, 노드 표의 머리, 추천으로만 올릴 깨우기의 줄.
  - 웹은…: 15초 간격, `cluster.admin`이 없는 사용자에게 적용 단추가 없는 것.
  - 모든 노드가 `dpm`을 알릴 때만…(근거 `코드`): `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build`이 `dpm set`의 409를 보지만 앞
    판이 `dpm`을 모를 때만 돈다.
  - 사용률은…(근거 `코드`): 메모리와 견주어 큰 쪽을 쓰는 것을 보는 시험이 없다. 가중 평균은
    `crates/orbivisor-api/src/power_manager.rs::weighted_use_follows_capacity`, 60초 뒤와 301초 뒤의 다시 읽기는
    `crates/orbivisor-api/tests/dpm.rs::high_load_wakes_a_standby_node`가 본다.
- **실기 확인**: 이 스펙은 판단만 다루어 `(실기 미확인)`을 붙인 요구사항이 없다. 실제로 끄고 켜는 동작의 실기 확인 여부는 `node-standby`가 적는다.
- **다루지 않는 것**:
  - 단계를 옮기는 차례와 시간 제한(비우기 → OS 종료 → 대기, 깨우기는 방법마다 5분이고 많아야 15분), 꺼지지 않은 노드를 되돌리는 것, 깨우기 시도와 시험,
    손 대기·깨우기 API, 경보 `node_wake_failed`, 켜졌는데 들어오지 않는 대기 노드 — `node-standby`
  - 노드마다의 전원 관리 설정(깨우기 방법, `dpm: auto|exclude`, `standby_w`를 쓰는 자리) — `node-power-settings`
  - BMC 전원 명령과 강제 차단 방법 — `node-fencing`, PDU 콘센트 — `pdu`, 비우기 Task와 유지보수 — `node-maintenance`
  - N+1 판정과 비우기 시뮬레이션 — `ha-simulation`, HA 용량 예약과 GPU 자리를 기다리는 HA — `ha-recovery`, 배율과 한도 — `overcommit`
  - 최적 배치의 회차와 그 결과 칸 — `optimal-placement`, `GET /placement`와 그 노드 부하 칸 — `placement-scoring`(그 답의 `dpm` 칸은 `GET /dpm`의 `board`와
    같은 게시판이다)
  - 노드 전력·유휴 W·탄소 시간대와 `energy` 설정의 다른 칸 — `energy`, `PATCH /settings`의 권한과 리비전 — `cluster-settings`, 용량 계획의 다른 탭 — `capacity`
  - 복구 보류 — `cluster-restore`, 감사 로그의 조회 — `audit-log`, 롤링 업그레이드 — `cluster-upgrade`, 로컬 디스크 복제 — `local-replication`, GPU 풀 — `gpu-pools`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-855`(`host-trust`): 호스트 신뢰가 강제 모드면 대기 노드를 필요보다 많이 깨울 수 있다.
  - 결함 의심: SDN 게이트웨이와 노드 로컬 백업의 안전 규칙이 걸리지 않는다. 지금 동작 — 판단 함수에는 거절 `sdn_gateway`·`backup`이 있지만 입력을
    모으는 코드가 늘 "게이트웨이 아님"·"백업 없음"으로 채운다. 끄는 노드는 유지보수가 되어 게이트웨이 후보에서 빠지므로, 게이트웨이가 그 노드뿐인
    라우터는 외부 연결과 NAT가 닫힌다. 노드 로컬 백업 저장소가 있는 노드도 끌 수 있다(파일 복원 세션과 도는 백업·복제는 그 노드의 Task라 `busy`로
    막힌다). 의심하는 까닭 — 안내서의 규칙 4·10과 설계 §10이 이 노드를 끄지 않는다고 하고, 단위 시험은 입력을 직접 넣어 통과한다. 계획 93-5는 손 대기
    판정의 입력이 "VIP·SDN 게이트웨이 예비·백업은 근사/없음"이라고 적었지만, 미룬 것이나 받아들인 제한에는 없고 같은 입력을 쓰는 93-6과 그 뒤의
    안내서는 이 틈을 말하지 않는다. 앵커 — `crates/orbivisor-api/src/node_power.rs::collect`, `crates/orbivisor-types/src/dpm.rs::cheap_rules`,
    `crates/orbivisor-types/src/sdn.rs::gateway_candidates`.
  - 결함 의심: 노드 하나가 오프라인이면 대기 노드가 하나씩 모두 깨어난다. 지금 동작 — 노드 장애는 깨우는 중인 노드가 없을 때마다 N+1을 보지 않고
    하나를 고르므로, 깨운 노드가 `active`가 되면 다음 판단에서 또 하나를 깨운다. 관리자가 유지보수로 두고 끈 노드도 장애로 센다. 의심하는 까닭 — 설계
    §9.3은 노드 장애를 HA 대비와 함께 세어 "하나 이상"이라 하고, 시험은 판단 한 번만 본다. 앵커 — `crates/orbivisor-types/src/dpm.rs::plan`.
  - 결함 의심: 자리 모자람·내다보기·부하의 같은 신호가 노드를 둘 이상 깨울 수 있다. 지금 동작 — 노드를 깨웠다는 것을 기억하지 않아, 깨운 노드가
    `active`가 된 뒤에도 자리 모자람 신호가 300초 안이거나, 어제·지난주 최댓값이 아직 높거나, 5분 캐시의 부하가 깨우기 전 값이거나 바쁜 노드가 그대로면
    다음 대기 노드를 또 깨운다(다른 대기 노드가 남으면 최적 배치도 쉬어 부하가 옮겨 가지 않는다 — `Q-395`). 의심하는 까닭 — 안내서와 설계 §9.3은 셋 다
    하나를 깨운다고 하고, 설계는 부하로 깨운 뒤 5분 다시 본다고 한다. 앵커 — `crates/orbivisor-types/src/dpm.rs::plan`,
    `crates/orbivisor-api/src/power_manager.rs::prepare`, `crates/orbivisor-api/src/power_manager.rs::loads`.
  - 결함 의심: 노드가 적힌 꺼진 VM의 켜기가 자리가 없어 거절되면 신호를 보내지 않는다. 지금 동작 — 전에 돌던 VM은 끈 뒤에도 노드가 남는다. 그 노드가
    대기 중(유지보수)이고 다른 노드도 받지 못하면 409 `node_unavailable`이고, 그 노드가 켜져 있으면 한도에는 `overcommit_cpu`·`overcommit_memory`, GPU에는
    `insufficient_gpu` 같은 GPU 코드, CPU·NUMA·hugepages에는 `no_capacity`로 거절된다. 이 길들은 리더에 알리지 않는다. 의심하는 까닭 — 안내서는
    만들기·켜기가 자리 없음으로 거절되면 깨운다고 하고, `record_shortfall`의 주석은 `no_capacity`도 든다. DPM이 재운 바로 그 노드에 적힌 VM이 여기에 든다.
    앵커 — `crates/orbivisor-api/src/vms.rs::start_spec`, `crates/orbivisor-api/src/power_manager.rs::record_shortfall`.
  - 결함 의심: 끄기가 대기까지 가지 못하면 쉬지 않고 같은 노드를 다시 고른다. 지금 동작 — 끄기 사이 쉼과 하루 횟수는 대기에 들어간 기록만 세므로,
    비우기나 `node-standby`가 실패하거나, 노드가 10분 안에 꺼지지 않거나, 사람이 유지보수를 꺼서 취소한 뒤에는 쉼이 없다. 모드 `auto`이고 조건이 그대로면
    실패로 `active`가 된 노드는 바로 그 판단에서, 사람이 취소한 노드는 비우기 Task가 멈춘 다음 판단에서 다시 비우기 시작한다. 의심하는 까닭 — 깨우기 실패에는 24시간 쉼이 있고 설계 §10 규칙 12의 까닭은 흔들림
    막기인데, 끄기 실패 뒤의 쉼은 설계·계획·안내서 어디에도 의도로 적혀 있지 않다(계획 93은 되돌린 뒤 곧 다시 비우는 것을 시험의 경합으로만 적었다).
    앵커 — `crates/orbivisor-types/src/dpm.rs::cheap_rules`, `crates/orbivisor-types/src/dpm.rs::advance`,
    `crates/orbivisor-api/src/power_manager.rs::tick_once`.
  - 결함 의심: 비우는 동안 다른 노드가 끄거나 깨우는 중이면 안전 규칙을 다시 보지 않는다. 지금 동작 — 다시 보기는 "한 번에 하나"를 먼저 보아 `busy`를
    얻고, `busy`는 되돌릴 까닭이 아니라며 통과시킨다. 그래서 손으로 다른 노드를 깨우는 동안 투표 멤버가 죽어도 비우기를 되돌리지 않는다. 의심하는 까닭 —
    주석은 다른 노드의 깨우기가 되돌릴 까닭이 아니라는 것뿐이고, 설계 §10과 안내서는 비우는 동안 판단마다 규칙을 다시 본다고 한다. 앵커 —
    `crates/orbivisor-api/src/power_manager.rs::recheck`, `crates/orbivisor-types/src/dpm.rs::judge_off`.
  - 결함 의심(낮음): 웹에 거절 `gpu_vms`와 까닭 `insufficient_gpu`의 문구가 없다. 지금 동작 — 한국어·영어 문구 묶음에 두 키가 없어 미리 보기의 표와 전원
    탭, 409 `dpm_refused`의 문구에 번역 키가 그대로 보일 것이다(화면을 띄워 보지 않았다). 의심하는 까닭 — 서버는 거절 28개·까닭 8개를 보내는데 문구
    시험은 27개·7개로 고정돼 통과한다. 앵커 — `web/src/energy/PlanView.tsx::PlanView`, `web/src/energy/strings.test.ts`.
  - 의문(낮음): VIP를 든 노드를 뒤로 미루지 않는다. 후보 차례는 VIP를 먼저 보지만 입력을 모으는 코드가 VIP 칸을 늘 거짓으로 채운다. 설계 §10 규칙 4는 다른
    후보를 먼저 고른다고 하고, 계획 93-5는 이 입력을 "근사/없음"으로 적었으며 안내서에는 VIP가 없다. 거절이 아니라 차례만 달라진다. 앵커 —
    `crates/orbivisor-api/src/node_power.rs::collect`, `crates/orbivisor-types/src/dpm.rs::plan`.
  - 의문(낮음): 리더가 아닌 노드의 미리 보기는 리더의 판단과 입력이 다를 수 있다. 자리 모자람 신호는 리더 메모리에만 있고, N+1과 부하 캐시도 노드마다 따로
    얻는다. 앵커 — `crates/orbivisor-api/src/power_manager.rs::prepare`.
  - 의문(낮음): CLI `dpm status`는 끄기 추천이 있어도 `standby: none (-)`을 먼저 출력한다. 게시판에는 끌 노드 칸이 없고 추천은 아래 줄에 따로 나온다. 앵커 —
    `crates/orbivisorctl/src/dpm.rs::plan_lines`.
  - 의문(낮음): 손 대기와 DPM의 끄기가 겹치면 두 노드가 함께 비워질 수 있다. 판정과 시작 사이에 잠금이 없고 시작은 자기 노드의 단계만 본다(추천 적용끼리만
    잠근다). 앵커 — `crates/orbivisor-api/src/node_power.rs::begin_standby`, `crates/orbivisor-api/src/dpm_api.rs::apply_dpm_recommendation`.
  - 의문(낮음): CLI `dpm set`은 JSON 출력을 골라도 글 한 줄을 낸다. 나머지 세 명령은 JSON을 낸다. 앵커 — `crates/orbivisorctl/src/dpm.rs::dpm`.
  - 결함 의심(대장 `Q-614`, `cluster-upgrade`와 함께): 전원 관리가 클러스터 업그레이드 도중 다른 노드를 재울 수 있다. 지금 동작 — 끄기를 멈추는 `upgrading`은 끝나지 않은
    `node-upgrade` Task가 있는지만 보아, 업그레이드가 비우기·다시 켜기·건강 확인을 하는 동안과 `packages`가 `skip`인 업그레이드 내내 멈추지 않는다. 다시 켜는 노드가 오프라인으로 보이는 동안만 다른 규칙(`cluster_degraded`)이 모든 후보를 거절한다. 의심하는 까닭 — 재운 노드의
    차례가 오면 오프라인이라 업그레이드가 멈추고, 안내서는 업그레이드 전에 대기 노드를 모두 깨우라고 한다. 앵커 — `crates/orbivisor-api/src/node_power.rs::collect`,
    `crates/orbivisor-types/src/dpm.rs::plan`.
  - 대장에 이미 있는 것: 자리 모자람 신호를 미리 보기도 보내는 것은 `Q-199`, 강제 차단 `command` 방법의 `on`을 깨우기에 쓰지 않는 것은 `Q-347`, 대기 노드가
    하나라도 있으면 최적 배치가 쉬는 것은 `Q-395`, 끄기 전 셈과 비우는 동안의 다시 보기가 쓰는 비우기 시뮬레이션의 차례가 비우기 Task와 다른 것은 `Q-420`이다. 주인이
    `node-standby`인 것으로, `exclude`인 노드의 손 대기도 거절하는 것은 `D-395`, 손 대기의 허용 창을 UTC로 보는 것은 `Q-466`, 손 대기를 되돌린 감사가 `dpm:`으로 남는 것은
    `Q-474`, 깨우기에 실패해도 `wake_verified`가 남는 것은 `Q-481`이다.
