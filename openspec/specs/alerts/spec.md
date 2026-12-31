# alerts

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 60, 79, 111, 177, 178, 181, 182, 183, 184, 185, 195 · 안내서 `docs/guide/cluster.md#평가와-상태`

## Purpose

경보 엔진은 켜진 경보 규칙을 5초마다 평가해 경보를 울리고 되풀이하고 푼다. 운영자는 지금 울리는 경보와 보낸 알림의 기록을 API·CLI·웹
`/alerts`에서 보고, 계획한 작업 동안에는 경보 무음으로 알림만 막는다. 규칙의 꼴, 조건마다의 뜻, 알림을 실제로 보내는 일은 다른 capability가 다룬다.

## Requirements

### Requirement: 일이 일어난 자리가 5초마다 평가한다

경보 엔진은 켜진 규칙을 기본 5초 간격으로 평가하되, 노드·VM 지표와 로컬 풀·`certificate_expiring` 조건은 해당 노드가, 공유 풀 사용률은 그 풀이 준비된 온라인 노드 가운데
id가 가장 작은 노드가, VM 이중화·노드 꺼짐·링크·하드웨어·백업·SDN처럼 클러스터에 적힌 상태를 보는 조건은 리더가 맡아야 한다(SHALL).

#### Scenario: 서비스 중단과 노드 하나의 장애를 분리한다

- **WHEN** S3가 켜져 있고 일부 게이트웨이가 응답하지 않는다
- **THEN** 유지보수 중인 노드를 개별 장애에서 빼고 서비스 전체는 사용 가능한 게이트웨이가 하나도 없고 활성화·비활성화 작업도 진행 중이지 않을 때 중단으로 본다
- **AND** S3 주소를 쓸 때는 유지보수 중인 노드가 응답해도 서비스 가능 노드에서 뺀다

#### Scenario: 버킷 한도와 키 기한의 경계

- **WHEN** 용량 또는 객체 수의 사용량과 양수 한도를 함께 안다
- **THEN** 둘 중 가장 큰 사용률이 90%를 초과할 때 한도 경보가 참이다. 정확히 90%는 제외한다
- **AND** 버킷별로 활성 상태이며 교체로 물러나지 않은 키 중 만료까지 7일 이하인 키가 있으면 기한 경보가 참이다

#### Scenario: 부하 분산기마다 평가하는 상태 조건

- **WHEN** `sdn_lb_no_members` 또는 `sdn_lb_autoscale_max`를 단독 조건으로 평가한다
- **THEN** 두 조건 모두 리더가 `load_balancer`별로 지속 시간과 해제 대기를 적용한다
- **AND** 두 잎을 `any`로 묶으면 리더가 같은 부하 분산기의 판정끼리 합친다

#### Scenario: 공유 풀의 경로가 일부 끊겼다

- **GIVEN** 같은 공유 LVM 풀에서 노드 둘이 각각 일부 경로를 잃었다
- **WHEN** 리더가 `pool_path_down`을 단독 조건 또는 트리의 잎으로 평가한다
- **THEN** 노드별로 나누지 않고 해당 풀 하나를 참으로 보고 노드별 정상 경로 수와 전체 수를 상세에 넣는다

#### Scenario: 노드가 맡는 조건

- **GIVEN** `node_metric` 규칙이 있고 `node1`과 `node2`가 켜져 있다
- **WHEN** 평가 주기가 온다
- **THEN** `node1`은 자기 지표만, `node2`는 자기 지표만 보고 각자의 경보를 가진다

#### Scenario: 공유 풀

- **GIVEN** 공유 풀 `nas`가 온라인 노드 셋에서 준비되어 있고 `nodes`가 빈 `pool_usage` 규칙이 있다
- **WHEN** 평가 주기가 온다
- **THEN** id가 가장 작은 노드 하나만 `nas`의 사용률을 평가한다

#### Scenario: 리더가 맡는 조건

- **WHEN** 리더가 아닌 노드에 평가 주기가 온다
- **THEN** 그 노드는 `node_offline`, `backup_job_failed` 같은 리더 조건을 평가하지 않는다

#### Scenario: 위트니스

- **WHEN** 위트니스 노드가 돌고 있다
- **THEN** 그 노드는 어떤 경보도 평가하지 않는다

#### Scenario: 다른 노드의 이중화 경보

- **GIVEN** 리더는 `node1`이고 VM `web`의 주 노드는 `node2`다
- **WHEN** `ft_unprotected`·`ft_seed_failed`·`ft_failover` 규칙의 평가 주기가 온다
- **THEN** `node1`이 `web`의 보호 상태·보호 시작 실패 이력·최근 인계 기록을 각각 평가하며 `node2`는 이 조건들을 따로 평가하지 않는다

### Requirement: 지속 시간 동안 참이어야 울린다

경보 엔진은 조건이 참이 된 대상의 경보를 `pending`으로 두고, 그 뒤 거짓이 된 적 없이 `for_secs`가 지났을 때만 `firing`으로 바꾸고 알려야 한다(SHALL).

#### Scenario: 60초를 기다린다

- **GIVEN** `for_secs`가 60인 `node_metric` 규칙(`cpu`가 90 초과)이 있다
- **WHEN** CPU가 95가 되고 30초 뒤에도 96이다
- **THEN** 경보의 `state`는 `pending`이고 알림은 없다
- **AND** 참이 된 때부터 61초에 평가하면 `firing`이 되고 알림 하나가 가며 `since`는 처음 참이 된 때다

#### Scenario: 기다리는 동안 거짓이 된다

- **WHEN** `pending`인 경보의 조건이 거짓이 된다
- **THEN** 알림 없이 활성 경보에서 빠진다

#### Scenario: 지속 시간이 0이다

- **WHEN** `for_secs`가 0인 규칙의 조건이 참이 된다
- **THEN** 그 평가에서 곧바로 `firing`이 되고 알린다

### Requirement: 울리는 동안 정한 간격으로 다시 알린다

경보 엔진은 조건이 참이거나 값을 모르는 `firing` 경보를 마지막으로 알린 때부터 `repeat_secs`가 지날 때마다 다시 알리되, `repeat_secs`가 0이거나 꺼졌거나
유지보수인 노드의 하드웨어·링크 조건 하나짜리 규칙이면 다시 알리지 않아야 한다(SHALL).

#### Scenario: 600초마다

- **GIVEN** `repeat_secs`가 600인 규칙의 경보가 울리고 있다
- **WHEN** 300초 뒤와 601초 뒤에 조건이 여전히 참이다
- **THEN** 300초에는 알림이 없고 601초에 `state`가 `firing`인 알림이 다시 간다

#### Scenario: 되풀이하지 않는 규칙

- **WHEN** `repeat_secs`가 0인 규칙의 경보가 오래 울린다
- **THEN** 처음 한 번만 알린다

#### Scenario: 풀림을 기다리는 동안

- **GIVEN** `repeat_secs`가 60인 규칙의 경보를 75초에 알렸고 110초에 조건이 거짓이 되었다
- **WHEN** 169초에도 조건이 거짓이다
- **THEN** 마지막으로 알린 때부터 60초가 지났어도 다시 알리지 않는다

#### Scenario: 꺼진 노드의 링크 경보

- **GIVEN** `node_link_down` 규칙이 노드 `svc01`의 사라진 포트로 울리고 있다
- **WHEN** `svc01`이 꺼지고 `repeat_secs`가 지난다
- **THEN** 경보는 `GET /alerts`에 남고 다시 알리지 않는다

### Requirement: 거짓인 채 60초가 지나야 풀린다

경보 엔진은 `firing`인 경보의 조건이 거짓이 되면 `clear_since`를 적고 그 뒤 참이 된 적 없이 60초가 지났을 때만 활성 경보에서 빼며, `send_resolved`가
켜진 규칙이면 `resolved`를 알려야 한다(SHALL).

#### Scenario: 풀림을 기다린다

- **GIVEN** 경보가 울리고 있다
- **WHEN** 조건이 거짓이 되고 31초가 지났다
- **THEN** 경보는 `clear_since`와 함께 `firing`으로 남고 알림은 없다
- **AND** 거짓이 된 때부터 60초가 지난 평가에서 목록에서 빠지고 `resolved` 알림이 간다

#### Scenario: 기다리는 동안 다시 참이 된다

- **WHEN** 풀림을 기다리는 경보의 조건이 다시 참이 된다
- **THEN** `clear_since`가 지워지고 60초를 처음부터 다시 센다

#### Scenario: 해제를 알리지 않는 규칙

- **WHEN** `send_resolved`가 `false`인 규칙의 경보가 풀린다
- **THEN** 알림 없이 빠진다

### Requirement: 값을 모르면 경보를 그대로 둔다

경보 엔진은 대상의 값을 읽지 못했거나 평가에 쓸 목록을 읽지 못한 주기에는 경보의 단계를 바꾸지 않아야 한다(SHALL).

#### Scenario: 새 지표가 없다

- **GIVEN** `cpu` 경보가 울리고 있다
- **WHEN** 이번 주기에 새 지표 점이 없거나 그 값이 비어 있다
- **THEN** 경보는 `firing`으로 남고, `repeat_secs`가 지났으면 다시 알리기만 한다

#### Scenario: 값을 모르는 주기도 시간에 든다

- **GIVEN** 울리던 경보의 조건이 110초에 거짓이 되고 130초에는 값을 읽지 못했다
- **WHEN** 170초에 다시 거짓으로 읽힌다
- **THEN** 거짓이 된 때부터 60초가 지난 것으로 보아 경보를 푼다

#### Scenario: 잠깐 볼 수 없는 대상

- **WHEN** 로컬 풀이 잠깐 준비되지 않았거나 VM이 옮기는 중(`migrating`)이다
- **THEN** 그 풀의 `pool_usage` 경보와 그 VM의 `vm_metric` 경보는 단계를 그대로 둔다

#### Scenario: 규칙이나 노드 목록을 읽지 못한다

- **WHEN** 한 주기에 규칙이나 노드의 목록을 읽지 못한다
- **THEN** 그 주기를 건너뛰고 활성 경보를 빼지 않는다

#### Scenario: VM이나 풀 목록을 읽지 못한다

- **WHEN** 노드가 VM이나 풀의 목록을 읽지 못해 대상을 다 보지 못했다
- **THEN** 보지 못한 대상의 경보를 알림 없이 빼지 않고 그대로 둔다

### Requirement: 노드 경보는 볼 대상이 없어지면 알림 없이 빠진다

노드의 경보 엔진은 자기가 맡은 경보의 대상이 더는 평가 대상이 아니면 해제를 알리지 않고 활성 경보에서 빼야 한다(SHALL).

#### Scenario: 멈추거나 떠난 VM

- **GIVEN** `node1`의 VM `web`에 조건이 `vm_metric` 하나인 규칙의 경보가 울리고 있다
- **WHEN** `web`이 멈추거나 지워지거나 `node2`로 옮겨 갔다
- **THEN** `node1`의 경보는 `resolved` 알림 없이 빠진다
- **AND** `node2`로 옮겨 간 VM의 조건이 거기서도 참이면 `node2`가 새 경보로 처음부터 센다

#### Scenario: 유지보수에 든 노드

- **GIVEN** 조건 하나짜리 규칙 둘로 노드의 `node_metric` 경보와 그 노드의 로컬 풀 `pool_usage` 경보가 울리고 있다
- **WHEN** 노드를 유지보수로 둔다
- **THEN** `node_metric` 경보만 알림 없이 빠지고 `pool_usage` 경보는 남는다

#### Scenario: 공유 풀을 보는 노드가 바뀐다

- **GIVEN** `node1`이 공유 풀 `nas`를 맡아 `pool_usage` 경보를 울리고 있다
- **WHEN** `node1`에서 `nas`가 준비되지 않게 되어 `node2`가 맡는다
- **THEN** `node1`의 경보는 해제 알림 없이 빠지고, `node2`가 새 경보로 처음부터 세어 다시 알린다

### Requirement: 리더 경보는 사라진 대상을 해제로 알린다

리더는 울리던 리더 경보의 대상이 지워지면 60초를 기다리지 않고 그 경보를 빼고, `send_resolved`가 켜진 규칙이면 해제를 알려야 한다(SHALL).

#### Scenario: VM USB 연결 해제와 경보 정리

- **WHEN** 기존 미연결 경보가 있고 해당 USB 참조가 제거되었다
- **THEN** 목록을 정상적으로 읽은 평가에서 더 이상 대상이 아니다. 목록을 읽지 못한 회차는 평가를 건너뛴다

#### Scenario: 지운 대상

- **GIVEN** 복구 시험 `web-bad`에 `recovery_check_failed` 경보가 울리고 있다
- **WHEN** `web-bad`를 지운다
- **THEN** 60초를 기다리지 않고 다음 평가에서 `resolved` 알림이 가고 규칙의 `status.active`가 빈다

#### Scenario: 자동 확장을 일시정지한다

- **GIVEN** `front`의 `sdn_lb_autoscale_max` 단독 규칙이 `firing`이고 `send_resolved`가 참이다
- **WHEN** 자동 확장을 꺼서 `front`가 평가 대상에서 빠진다
- **THEN** 다음 평가에서 60초를 기다리지 않고 `resolved` 알림을 내며 `The subject no longer applies to this condition.`을 붙인다

#### Scenario: 클러스터에서 뺀 노드

- **WHEN** `node_offline` 경보가 울리던 노드를 클러스터에서 뺀다
- **THEN** `The node was removed from the cluster.`라는 설명과 함께 해제를 알린다

### Requirement: 규칙을 바꾸거나 끄면 다음 평가부터 따른다

경보 엔진은 바뀐 규칙의 활성 경보를 새 설정으로 이어서 평가하고, 끄거나 지운 규칙의 활성 경보는 알림 없이 없애야 한다(SHALL).

#### Scenario: 문턱을 올린다

- **GIVEN** `cpu`가 -1을 넘으면 울리는 규칙 `cpu-any`의 경보가 울리고 있다
- **WHEN** 문턱을 1000으로 바꾼다
- **THEN** 조건이 거짓이 된 것으로 보아 풀림을 기다린 뒤 `resolved`를 알린다

#### Scenario: 규칙의 노드를 좁힌다

- **GIVEN** `nodes`가 `["node1", "node2"]`인 `node_metric` 규칙의 경보가 `node1`에서 울리고 있다
- **WHEN** `nodes`를 `["node2"]`로 바꾼다
- **THEN** `node1`의 경보는 60초를 기다리지 않고 해제 알림 없이 빠진다

#### Scenario: 규칙을 끈다

- **WHEN** 울리는 경보가 있는 규칙의 `enabled`를 `false`로 바꾼다
- **THEN** 경보는 알림 없이 목록에서 빠진다

#### Scenario: 규칙을 지운다

- **WHEN** 울리는 경보가 있는 규칙을 지운다
- **THEN** `GET /alerts`는 그 규칙의 경보를 보이지 않고 해제 알림도 없다

### Requirement: 이벤트 조건은 일마다 한 번만 알린다

경보 엔진은 이벤트 조건의 일마다 `state`가 `event`인 알림을 한 번 보내고 활성 경보로 남기지 않아야 한다(SHALL).

#### Scenario: 실패한 Task

- **GIVEN** 조건이 `task_failed`인 규칙이 있다
- **WHEN** 이 노드가 맡은 Task가 실패로 끝난다
- **THEN** 대상의 `kind`가 `task`이고 Task의 오류가 `detail`에 든 알림이 한 번 간다
- **AND** `GET /alerts`에는 그 일이 보이지 않는다

#### Scenario: 같은 Task를 다시 본다

- **GIVEN** 노드가 실패한 Task를 알린 뒤 데몬이 다시 시작해 그 Task의 변경을 다시 받았다
- **WHEN** 알린 때부터 7일이 지나지 않았다
- **THEN** 다시 알리지 않는다

#### Scenario: 멈춘 동안 끝난 Task

- **GIVEN** 노드의 데몬이 멈춘 동안 그 노드의 Task가 실패로 끝났다
- **WHEN** 데몬이 다시 시작하고 마지막으로 처리한 리비전 뒤의 변경 기록이 남아 있다
- **THEN** 그 리비전부터 이어 보며 그 Task를 알린다
- **AND** 변경 기록이 이미 지워졌으면 경고를 로그에 남기고 지금부터 본다

#### Scenario: 되풀이되는 같은 일

- **GIVEN** 리더가 평가하는 상태 비교 이벤트(예: `sdn_gateway_failover`) 규칙의 `repeat_secs`가 60이다
- **WHEN** 같은 대상에서 같은 설명의 일이 10초 뒤와 61초 뒤에 다시 보인다
- **THEN** 10초 뒤의 것은 알리지 않고 61초 뒤의 것은 알린다

### Requirement: 노드 경보의 상태는 다시 시작해도 남는다

노드의 경보 엔진은 자기 경보의 상태를 데이터 디렉터리의 `alerts/state.json`에 쓴 뒤 알려, 데몬이 다시 시작해도 이미 알린 경보를 다시 알리지
않아야 한다(SHALL).

#### Scenario: 울리는 중에 다시 시작한다

- **GIVEN** `cpu-hot` 경보를 알린 뒤 데몬이 다시 시작했다
- **WHEN** 조건이 여전히 참이고 `repeat_secs`가 지나지 않았다
- **THEN** 다시 알리지 않는다

#### Scenario: 상태 파일이 깨졌다

- **WHEN** 시작할 때 `state.json`을 풀지 못한다
- **THEN** 그 파일을 `state.json.corrupt`로 옮기고 경고를 남긴 뒤 빈 상태로 시작한다

#### Scenario: 장부 디렉터리를 열지 못한다

- **WHEN** `alerts` 디렉터리를 만들거나 열지 못한다
- **THEN** 데몬은 경고를 남기고 메모리에만 상태를 두고 시작한다

#### Scenario: 상태 파일을 쓰지 못한다

- **WHEN** 돌고 있는 엔진이 `state.json`을 쓰지 못한다
- **THEN** 경고를 남기고 메모리의 상태로 이어 가며 알림은 보낸다

#### Scenario: 값만 바뀐다

- **WHEN** 한 주기에 경보의 `value`만 바뀐다
- **THEN** 값이 바뀌었다는 것만으로는 상태 파일을 다시 쓰지 않는다

### Requirement: 리더 경보는 상태를 저장한 뒤에만 알린다

리더는 리더 경보의 바뀐 상태를 규칙의 `status.active`에 저장한 뒤에만 알려, 리더가 바뀌어도 새 리더가 같은 경보를 다시 알리지 않게 해야 한다(SHALL).

#### Scenario: 리더가 바뀐다

- **GIVEN** 리더가 `node2`의 `node_offline` 경보를 알렸다
- **WHEN** 다른 노드가 리더가 되고 `node2`는 여전히 꺼져 있다
- **THEN** 새 리더는 `status.active`를 이어받아 다시 알리지 않는다
- **AND** `node2`가 돌아온 뒤 60초가 지나면 새 리더가 `resolved`를 알린다

#### Scenario: 그사이 규칙이 바뀌었다

- **WHEN** 리더가 평가한 뒤 상태를 쓰기 전에 규칙이 바뀌어 쓰기가 거절된다
- **THEN** 알리지 않고 다음 주기에 다시 평가한다

#### Scenario: 막 리더가 되었다

- **WHEN** 노드가 리더가 된 뒤 첫 주기다
- **THEN** 앞 리더가 쓴 것이 적용되기를 기다리고 다음 주기부터 평가한다

#### Scenario: 조건 묶음의 값만 바뀐다

- **GIVEN** 조건 묶음 규칙의 리더 경보가 울리고 있다
- **WHEN** 맞은 조건의 값만 95에서 97.5로 바뀐다
- **THEN** 저장된 상태를 바꾸지 않고, 다시 알릴 때 새 값을 싣는다

### Requirement: 노드마다 활성 경보는 500개까지 따라간다

노드의 경보 엔진은 활성 노드 경보가 500개이면 새 경보를 따라가지 않고, 이미 있는 경보는 그대로 이어 가야 한다(SHALL).

#### Scenario: 상한을 넘는다

- **GIVEN** 노드에 울리는 경보가 500개 있다
- **WHEN** 새 대상 하나의 조건도 참이 된다
- **THEN** 활성 경보는 500개로 남고 새 대상은 알리지 않는다
- **AND** 관리자가 부른 `GET /alerts`의 `overflowing`에 그 노드의 이름이 든다

### Requirement: 활성 경보 목록은 리더 경보와 모든 노드의 경보를 합친다

API는 `GET /alerts`에 규칙마다의 리더 경보와 위트니스를 뺀 모든 노드에 물은 노드 경보를 합쳐 200으로 답하고, 답하지 못한 노드가 있어도 실패하지
않아야 한다(SHALL).

#### Scenario: 경보 하나의 칸

- **WHEN** `node1`의 CPU 경보가 `pending`일 때 `GET /alerts`를 부른다
- **THEN** `alerts[0]`에 `rule_name`, `severity`, `condition`, `subject`, `state`, `since`, `value`, `threshold`가 들어 있다

#### Scenario: 차례

- **WHEN** 여러 경보가 있다
- **THEN** `firing`이 먼저, 그 안에서 심각도가 높은 것이 먼저, 그다음 `since`가 이른 것이 먼저다

#### Scenario: 답하지 않는 노드

- **GIVEN** `node2`가 꺼져 있다
- **WHEN** 관리자가 `GET /alerts`를 부른다
- **THEN** 200이고 `unreachable`이 `["node2"]`이며 `node2`가 맡은 노드 경보는 목록에 없다

#### Scenario: 느린 노드와 옛 노드

- **WHEN** 관리자가 `GET /alerts`를 불렀는데 한 노드가 5초 안에 답하지 않고, 다른 노드는 경보를 모르는 옛 판이다
- **THEN** 앞의 노드는 `unreachable`에, 뒤의 노드는 `unsupported`에 이름이 든다
- **AND** 옛 판 노드는 꺼져 있어도 `unsupported`에 든다

### Requirement: 볼 수 있는 대상의 경보만 목록에 든다

API는 `GET /alerts`의 경보를 그 대상의 `alert.read` 권한으로 걸러, 볼 수 없는 경보를 403이 아니라 목록에서 빼는 것으로 가려야 한다(SHALL).

#### Scenario: VM 폴더에만 권한이 있다

- **GIVEN** 사용자가 VM 폴더 `a`의 `alert.read`만 가졌고, 폴더 `a`의 `web`과 폴더 `b`의 `db`와 노드 `node1`에 경보가 있다
- **WHEN** 그 사용자가 `GET /alerts`를 부른다
- **THEN** 200이고 `web`의 경보만 들어 있다

#### Scenario: 대상 종류마다의 주인

- **WHEN** 대상이 VM, 스토리지 풀, 라우터, 부하 분산기다
- **THEN** 그 객체의 `alert.read`를 본다
- **AND** 백업은 백업한 VM의, 노드·백업 작업·저장소·인증서·클러스터처럼 그 밖의 종류와 이미 없는 풀은 루트의 `alert.read`를 본다

#### Scenario: 아무 권한도 없다

- **WHEN** `alert.read`가 하나도 없는 로그인한 사용자가 `GET /alerts`를 부른다
- **THEN** 200이고 `alerts`는 빈 배열이다

### Requirement: 보낸 알림의 기록은 모든 노드에서 모아 새 것부터 준다

API는 `GET /alerts/history`에 모든 노드가 보낸 기록을 합쳐 `at`이 늦은 것부터 `limit`개까지 답해야 한다(SHALL).

#### Scenario: 기본 범위

- **WHEN** 인자 없이 부른다
- **THEN** 지금까지 24시간의 기록을 200개까지 준다

#### Scenario: 더 많은 기록이 있다

- **GIVEN** 범위 안에 기록이 셋 있다
- **WHEN** `limit=1`로 부른다
- **THEN** 가장 새 기록 하나와 `truncated: true`다

#### Scenario: 잘못된 인자

- **WHEN** `limit`이 0이거나 5000을 넘거나, `since`가 유닉스 밀리초도 RFC 3339도 아니다
- **THEN** 400 `invalid_request`다

#### Scenario: 답하지 않는 노드

- **WHEN** 관리자가 기록을 물었는데 한 노드가 답하지 않는다
- **THEN** 200이고 그 노드의 이름이 `unreachable`에 든다

### Requirement: 기록에서 볼 수 없는 것을 가린다

API는 `GET /alerts/history`에 요청자가 대상의 `alert.read`를 가진 기록만 싣고, 루트 `cluster.admin`이 없는 사용자에게는 `target`과 `error`를 빼고 답해야
한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 사용자가 VM 폴더 `a`의 `alert.read`만 가졌다
- **WHEN** 기록을 읽는다
- **THEN** 폴더 `a`에 있는 VM의 VM 조건 기록만 보이고 `target`과 `error`는 없다

#### Scenario: 주인을 알 수 없는 기록

- **WHEN** 시험 알림이거나, 규칙이 지워졌거나, 대상 이름의 VM이나 스토리지 풀이 이제 없거나, 대상이 노드나 Task인 기록이다
- **THEN** 루트의 `alert.read`가 있는 사용자에게만 보인다

### Requirement: 보낸 기록은 보낸 노드의 파일에 남는다

노드는 자기가 보낸 알림의 기록을 자기 데이터 디렉터리의 `alerts/history.log`에 덧붙이고, 파일이 4 MiB에 이르면 `history.log.1` 하나로만 밀어
두어야 한다(SHALL).

#### Scenario: 파일을 민다

- **GIVEN** `history.log`가 4 MiB다
- **WHEN** 기록 하나를 더 쓴다
- **THEN** 앞 파일은 `history.log.1`이 되고(전에 있던 것은 덮는다) 새 파일에 쓴다
- **AND** 읽을 때는 두 파일을 함께 읽는다

#### Scenario: 쓰지 못한다

- **WHEN** 기록 파일에 쓰지 못한다
- **THEN** 경고만 남기고 알림을 보내는 일은 이어 간다

### Requirement: 무음은 기간과 까닭이 있어야 만든다

API는 `POST /alert-silences`의 `ends_at`이 `starts_at`보다 늦지 않거나, 길이가 30일을 넘거나, `comment`가 1~512자가 아니거나, `rules`·`subjects`·`nodes`
가운데 하나가 64개를 넘거나, `rules`나 `nodes`에 이름 꼴이 틀린 것이 있거나, `subjects`에 빈 이름이 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 만든다

- **WHEN** 관리자가 `rules`가 `["cpu-hot"]`, `subject_kind`가 `node`이고 한 시간짜리인 무음 `kernel-update`를 만든다
- **THEN** 201이고 `status.created_by`는 만든 사용자의 이름이며 감사 로그의 설명은 `alert-silence create kernel-update`다

#### Scenario: 까닭이 비었다

- **WHEN** `comment`가 공백뿐인 무음을 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 없는 대상 이름

- **WHEN** `subjects`에 지금 없는 VM의 이름을 적는다
- **THEN** 대상이 있는지는 보지 않고 만든다

### Requirement: 무음은 루트 권한으로 다루고 모든 노드가 알 때만 만든다

API는 무음의 읽기(`GET /alert-silences`, `GET /alert-silences/{key}`)에 루트의 `alert.read`를, 만들기와 끝내기(`DELETE /alert-silences/{key}`)에 루트의
`alert.manage`를 요구하고, 기능 `alert-silence`를 알리지 않은 노드가 있으면 만들기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 업그레이드 중이다

- **GIVEN** `alert-silence`를 알리지 않은 앞 판 노드가 남아 있다
- **WHEN** 새 판 노드에 `POST /alert-silences`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 읽기만 할 수 있다

- **WHEN** 루트의 `alert.read`만 있는 사용자가 무음 목록을 읽고 하나를 만들려 한다
- **THEN** 목록은 200이고 만들기는 403 `forbidden`이다

### Requirement: 무음의 빈 칸은 모두에 맞는다

경보 엔진은 `starts_at` 이상 `ends_at` 미만인 무음 가운데 적힌 `rules`·`subject_kind`·`subjects`·`nodes`가 모두 맞는 것만 경보에 맞는 무음으로 보고, 비운 칸은
모든 값에 맞는 것으로 보아야 한다(SHALL).

#### Scenario: 모두 비운 무음

- **WHEN** 네 칸을 모두 비운 무음이 켜져 있다
- **THEN** 모든 규칙의 모든 경보에 맞는다

#### Scenario: 노드를 고른 무음

- **GIVEN** `nodes`가 `["svc01"]`인 무음이 켜져 있다
- **WHEN** `svc01`에서 난 VM 경보와 노드가 없는 클러스터 경보가 있다
- **THEN** 앞의 것에는 맞고 뒤의 것에는 맞지 않는다

#### Scenario: 포트나 부품을 고른 무음

- **WHEN** `subjects`가 `["svc01/eth0"]`이다
- **THEN** 노드 `svc01`의 포트 `eth0` 경보에만 맞고, `["svc01"]`이면 그 노드의 모든 포트 경보에 맞는다

### Requirement: 켜진 무음은 알림만 막는다

경보 엔진은 켜진 무음에 맞는 첫 울림·되풀이·해제·이벤트 알림을 보내지 않되 평가는 그대로 하고, API는 그 경보에 `silenced_by`로 무음의 이름을 붙여야
한다(SHALL).

#### Scenario: 무음 중에 울린다

- **GIVEN** `cpu-hot`에 맞는 무음 `wall-clock`이 켜져 있다
- **WHEN** 조건이 참이 된다
- **THEN** `GET /alerts`에 `firing` 경보가 `silenced_by: "wall-clock"`과 함께 보이고 알림은 없다

#### Scenario: 여러 무음이 맞는다

- **WHEN** 켜진 무음 `a-now`와 `b-maint`가 모두 맞는다
- **THEN** `silenced_by`는 이름이 앞서는 `a-now`다

#### Scenario: 무음 중의 이벤트

- **WHEN** 무음이 켜진 동안 `task_failed`에 맞는 실패가 났다
- **THEN** 그 알림은 버려지고 무음이 끝난 뒤에도 보내지 않는다

#### Scenario: 이미 알린 경보가 무음 중에 풀린다

- **GIVEN** `firing`을 알린 뒤 그 경보에 맞는 무음이 켜졌다
- **WHEN** 무음이 켜져 있는 동안 경보가 풀린다
- **THEN** `resolved`는 가지 않고 무음이 끝난 뒤에도 가지 않는다

### Requirement: 무음이 끝났을 때 아직 울리면 곧바로 알린다

경보 엔진은 무음이 울림의 알림을 막은 경보가 무음이 끝난 뒤에도 울리고 있으면 `repeat_secs`를 기다리지 않고 다음 평가에서 한 번 알려야 한다(SHALL).

#### Scenario: 무음이 끝난다

- **GIVEN** `repeat_secs`가 600인 규칙의 경보가 무음 중에 울리기 시작했다
- **WHEN** 무음이 끝나고 조건이 여전히 참이다
- **THEN** 다음 평가에서 `firing` 알림이 한 번 간다

#### Scenario: 무음 중에 풀린다

- **WHEN** 무음 중에 울리기 시작한 경보가 무음이 끝나기 전에 풀린다
- **THEN** 울림도 해제도 알리지 않는다

#### Scenario: 되풀이만 막았다

- **GIVEN** 무음이 켜지기 전에 알린 경보가 있고, 무음이 그 경보의 되풀이 알림을 막았다
- **WHEN** 무음이 끝나고 조건이 여전히 참이다
- **THEN** 다음 평가에서 `firing` 알림이 간다
- **AND** 무음 동안 되풀이 때가 오지 않아 막은 알림이 없으면 곧바로 알리지 않고, 다른 켜진 무음이 아직 맞으면 그것이 끝날 때까지 막는다

#### Scenario: 그사이 데몬을 다시 켠다

- **GIVEN** 무음이 `repeat_secs`가 600인 규칙의 울림을 막은 뒤 그 노드의 데몬이 다시 시작했다
- **WHEN** 무음이 끝나고 경보가 여전히 울린다
- **THEN** 곧바로 알리지 않고 다음 되풀이 때 알린다

### Requirement: 무음을 끝내면 켜진 것은 남고 그 밖의 것은 지워진다

API는 `DELETE /alert-silences/{key}`를 받으면 켜진 무음은 `ends_at`을 지금으로 바꾸어 남기고, 아직 시작하지 않았거나 이미 끝난 무음은 지우며, 두 경우 모두
204로 답해야 한다(SHALL).

#### Scenario: 켜진 무음

- **WHEN** 켜진 무음 `now`를 끝낸다
- **THEN** 204이고 `GET /alert-silences/now`는 200이며 `spec.ends_at`이 끝낸 때다
- **AND** 감사 로그의 설명은 `alert-silence end now`다

#### Scenario: 예정된 무음

- **WHEN** 한 시간 뒤 시작할 무음 `later`를 끝낸다
- **THEN** 204이고 `GET /alert-silences/later`는 404다

### Requirement: 끝난 무음은 7일 뒤 지운다

리더는 `ends_at`에서 7일이 지난 무음을 정기 정리에서 지워야 한다(SHALL).

#### Scenario: 끝난 지 하루와 7일

- **GIVEN** 켜진 무음, 하루 전에 끝난 무음, 7일 전에 끝난 무음이 있다
- **WHEN** 리더의 정리가 돈다
- **THEN** 7일 전에 끝난 무음만 지워진다

### Requirement: CLI는 활성 경보와 기록을 표로 보인다

CLI `alert`는 `alert list`로 활성 경보를, `alert history`로 보낸 기록을 표로 보이고, 빠진 노드와 잘린 결과는 표준 오류로 알려야 한다(SHALL).

#### Scenario: 활성 경보

- **WHEN** 노드 `n2`에 풀림을 기다리는 VM `web`의 경보가 있고 `n3`이 답하지 않을 때 `alert list`를 부른다
- **THEN** 그 줄의 `STATE`는 `clearing`, `SUBJECT`는 `vm/web@n2`다
- **AND** 표준 오류에 `warning: no alerts from: n3`이 나온다

#### Scenario: 무음인 경보

- **WHEN** `silenced_by`가 `maint`인 울리는 경보가 있다
- **THEN** `STATE`는 `firing (silenced: maint)`다

#### Scenario: 지난 한 시간의 기록

- **WHEN** `alert history --since 1h --limit 2`를 부르고 답이 잘렸다
- **THEN** `since`를 지금에서 한 시간 뺀 밀리초로 보낸다
- **AND** 표준 오류에 `note: more records match; narrow the range or raise --limit`가 나온다

### Requirement: CLI로 무음을 만들고 끝낸다

CLI `alert silence`는 `alert silence add`의 `--for`와 `--start-in`을 시작과 끝 시각으로 바꾸어 만들고, `alert silence list`로 상태를 보이며, `alert silence end`로
끝내야 한다(SHALL).

#### Scenario: 두 시간 무음

- **WHEN** `alert silence add maint --for 2h --comment kernel --rule cpu-hot --node svc01 --kind node`를 부른다
- **THEN** `starts_at`은 지금, `ends_at`은 7200000ms 뒤, `rules`는 `["cpu-hot"]`, `nodes`는 `["svc01"]`, `subject_kind`는 `node`로 보낸다

#### Scenario: 나중에 시작한다

- **WHEN** `--for 1d --start-in 1h`를 준다
- **THEN** `starts_at`은 지금에서 한 시간 뒤다

#### Scenario: 읽을 수 없는 길이

- **WHEN** `--for soon`을 준다
- **THEN** 서버에 보내지 않고 오류로 끝난다

#### Scenario: 목록의 상태

- **WHEN** `alert silence list`를 부른다
- **THEN** `STATE`는 시작 전이면 `pending`, 켜져 있으면 `active`, 끝났으면 `ended`이고 거르는 칸이 모두 비면 `MATCH`는 `all`이다

### Requirement: 웹 경보 화면은 권한에 맞는 탭과 빠진 노드를 보인다

웹 `/alerts`는 활성·규칙·무음·보낸 알림 탭을 두되 규칙과 무음 탭은 루트의 `alert.read`가 있을 때만 보이고, 그 권한이 있는 사용자에게 활성 경보가 없으면
켜진 규칙의 수를 함께 보여야 한다(SHALL).

#### Scenario: 폴더에만 권한이 있다

- **WHEN** 폴더의 `alert.read`만 있는 사용자가 `/alerts`를 연다
- **THEN** 규칙 탭과 무음 탭이 없고, 활성 경보가 없어도 켜진 규칙의 수를 적지 않는다

#### Scenario: 답하지 않은 노드

- **WHEN** `unreachable`에 `node-b`, `unsupported`에 `node-c`가 있다
- **THEN** 활성 탭이 `node-b`의 경보가 빠졌고 `node-c`는 경보를 모르는 옛 판이라고 적는다

#### Scenario: 지켜보는 것이 없다

- **WHEN** 활성 경보가 없고 규칙 둘이 모두 꺼져 있다
- **THEN** 규칙 둘 가운데 켜진 것이 없어 지켜보는 것이 없다고 적고, 규칙 보기 단추는 꺼진 규칙만 보이는 목록(`/alerts?tab=rules&enabled=off`)을 연다

#### Scenario: 보낸 알림

- **WHEN** 보낸 알림 탭을 연다
- **THEN** 지난 24시간의 기록을 500개까지 읽고, 7일로 바꾸면 다시 읽는다

#### Scenario: 보낸 알림을 거른다

- **GIVEN** 읽은 기록이 셋이고 실패가 둘이며 `truncated`가 `true`다
- **WHEN** 실패와 노드 `node-b`를 고른다
- **THEN** 읽어 온 기록 안에서만 거르고 고른 것을 주소에 `status=failed&node=node-b`로 남긴다
- **AND** 결과 칩에 수(모두 3, 보냄 1, 실패 2)를 보이고, 가장 새 것만 보인다고 적는다

### Requirement: 웹의 활성 경보 줄은 값과 원인·해결을 보인다

웹 `/alerts`의 활성 탭은 30초마다 경보를 다시 읽어 줄마다 심각도·규칙·대상·단계·값을 보이고, 설명이 있는 조건이면 원인과 고치는 법을 펼쳐 볼 수 있게
해야 한다(SHALL).

#### Scenario: 지표 경보

- **WHEN** 값이 93.5이고 문턱이 90인 `pending` 경보가 있다
- **THEN** 줄에 대기 단계와 값 93.5, 문턱 90이 보인다
- **AND** 접혀 있던 원인과 해결을 펼치면 규칙의 문턱을 넘었다는 설명이 나온다

#### Scenario: 풀림을 기다리는 경보

- **WHEN** 경보에 `clear_since`가 있다
- **THEN** 단계는 울림이 아니라 해제 중으로 보인다

#### Scenario: 용량 예측 경보

- **WHEN** `capacity_runway` 경보의 `value`가 20이다
- **THEN** 값 대신 약 20일 남았다고 적고, 원인과 해결 안에 용량 예측 화면으로 가는 링크가 있다

#### Scenario: 기본 안전 규칙의 경보

- **WHEN** 이름이 `default-node-offline`인 기본 안전 규칙의 경보가 있다
- **THEN** 줄에는 규칙의 이름 대신 조건 종류의 말이 보인다

#### Scenario: SDN 묶음의 경보

- **WHEN** SDN 묶음의 `sdn-lb-no-members`와 `sdn-lb-autoscale-max`가 `front`에 울리고 화면 언어가 한국어다
- **THEN** 제목은 각각 "로드 밸런서에 정상 대상 없음"과 "자동 확장 최대치에서 부하 높음"이고 활성 탭의 대상은 `load_balancer/front`다
- **AND** 원인·해결 문구를 받아 펼치면 앞 조건은 대상 VM 전원과 서비스 포트를 확인하라고, 뒤 조건은 최대 수를 올리거나 원본 VM의 CPU·메모리를 늘리라고 안내한다
- **AND** 이름만 추천 규칙과 일치하고 전달받은 조건이 다르면 원래 규칙 이름을 보인다

### Requirement: 웹에서 경보 줄이나 무음 탭으로 무음을 다룬다

웹은 `alert.manage`가 있는 사용자에게 무음이 아닌 활성 경보마다 "무음…"을, 무음 탭에는 새 무음과 끝나지 않은 무음의 끝내기를 보이고, 까닭이 비면 만들 수
없게 해야 한다(SHALL).

#### Scenario: 경보 줄에서 만든다

- **WHEN** 노드 `node-a`의 `cpu-hot` 경보 줄에서 "무음…"을 누르고 4시간과 까닭을 넣어 만든다
- **THEN** 이름 `cpu-hot-node-a`, `rules` `["cpu-hot"]`, `subject_kind` `node`, `subjects` `["node-a"]`, 길이 4시간으로 `POST /alert-silences`를 보낸다

#### Scenario: 이미 무음인 경보

- **WHEN** 경보에 `silenced_by`가 있다
- **THEN** 무음의 이름이 든 칩이 무음 탭의 그 줄로 이어지고 "무음…"은 없다

#### Scenario: 끝난 무음

- **WHEN** 무음 탭에 끝난 무음이 있다
- **THEN** 켜진 것, 예정된 것 다음에 보이고 끝내기 단추가 없다

#### Scenario: 새 무음

- **WHEN** 무음 탭에서 "새 무음"으로 이름과 까닭만 넣어 만든다
- **THEN** 규칙과 대상을 고르지 않은, 모든 경보에 맞는 1시간짜리 무음을 만든다
- **AND** 길이는 1시간·4시간·1일이나 직접 적은 시간이고, 0 이하이거나 720시간을 넘으면 만들 수 없다

### Requirement: 부하 분산 프록시의 관측 결과는 유효한 동안만 쓴다

리더는 프록시 관측이 필요한 규칙을 평가할 때 읽기 작업을 분리하고 마지막으로 성공한 요청의 시작 시점에서 60초 미만인 답만 사용해야 한다(SHALL).

#### Scenario: 응답을 기다리는 동안 평가한다

- **WHEN** 프록시 건강이나 5xx 응답을 평가하는데 마지막으로 성공한 요청 시작에서 15초가 지났다
- **THEN** 새로 물을 차례가 된다. 진행 중인 읽기가 있으면 같은 일을 겹쳐 시작하지 않는다. 첫 요청 실패로 이전 응답이 없으면 15초를 기다리지 않고 다음 평가에서 다시 물을 수 있다
- **AND** 쓸 수 있는 마지막 응답이 없거나 60초가 경과하면 관측을 모름으로 넘긴다. 응답에 대상 행만 빠진 경우는 `lb-proxy-metrics`에서 별도로 다룬다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 일이 일어난 자리가 5초마다 평가한다 | `crates/orbivisor-api/src/alerts/engine.rs::AlertEngineConfig` `crates/orbivisor-api/src/alerts/engine.rs::observe` `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-types/src/alert.rs::evaluator` `crates/orbivisord/src/member.rs::start_witness` `crates/orbivisor-api/src/alerts/engine.rs::ft_findings` `crates/orbivisor-api/src/alerts/engine.rs::path_down_findings` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-api/src/alerts/engine.rs::run` `crates/orbivisor-api/src/alerts/engine.rs::sdn_rule` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` `crates/orbivisor-api/src/alerts/engine.rs::bucket_full_findings` `crates/orbivisor-api/src/alerts/engine.rs::bucket_key_findings` `crates/orbivisor-api/src/alerts/engine.rs::s3_findings` | `crates/orbivisor-api/tests/alerts.rs::buckets_raise_alerts` `crates/orbivisor-api/tests/alerts.rs::silent_s3_gateways_raise_alerts` | 시험 |
| 지속 시간 동안 참이어야 울린다 | `crates/orbivisor-types/src/alert.rs::advance` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-types/src/alert.rs::pending_that_clears_is_dropped_silently` `crates/orbivisor-types/src/alert.rs::for_zero_fires_at_once_and_repeat_works_while_unknown` | 시험 |
| 울리는 동안 정한 간격으로 다시 알린다 | `crates/orbivisor-types/src/alert.rs::advance` `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-api/src/alerts/engine.rs::hw_rule_findings` `crates/orbivisor-api/src/alerts/engine.rs::link_findings` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-api/tests/alerts.rs::link_alerts_hold_vanished_ports_and_stay_quiet_offline` `crates/orbivisor-types/src/alert.rs::pending_firing_repeat_resolved` `crates/orbivisor-types/src/alert.rs::for_zero_fires_at_once_and_repeat_works_while_unknown` | 시험 |
| 거짓인 채 60초가 지나야 풀린다 | `crates/orbivisor-types/src/alert.rs::advance` `crates/orbivisor-types/src/alert.rs::RESOLVE_AFTER_MS` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-types/src/alert.rs::pending_firing_repeat_resolved` | 시험 |
| 값을 모르면 경보를 그대로 둔다 | `crates/orbivisor-types/src/alert.rs::advance` `crates/orbivisor-api/src/alerts/engine.rs::tick` `crates/orbivisor-api/src/alerts/engine.rs::observe` `crates/orbivisor-api/src/alerts/engine.rs::step_node_alerts` | `crates/orbivisor-types/src/alert.rs::for_zero_fires_at_once_and_repeat_works_while_unknown` `crates/orbivisor-types/src/alert.rs::pending_firing_repeat_resolved` `crates/orbivisor-api/src/alerts/engine.rs::unseen_alerts_stay_when_the_lists_could_not_be_read` | 시험 |
| 노드 경보는 볼 대상이 없어지면 알림 없이 빠진다 | `crates/orbivisor-api/src/alerts/engine.rs::step_node_alerts` `crates/orbivisor-api/src/alerts/engine.rs::observe` | `crates/orbivisor-api/src/alerts/engine.rs::unseen_alerts_stay_when_the_lists_could_not_be_read` `crates/orbivisor-api/tests/alerts.rs::pool_usage_and_maintenance` | 시험 |
| 리더 경보는 사라진 대상을 해제로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::usb_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-api/src/alerts/engine.rs::sdn_rule` `crates/orbivisor-api/src/alerts/engine.rs::tree_rule` `crates/orbivisor-api/src/alerts/engine.rs::node_offline` `crates/orbivisor-types/src/alert/sdn.rs::lb_autoscale_max` | `crates/orbivisor-api/tests/alerts.rs::failed_recovery_checks_fire_until_deleted` | 시험 |
| 규칙을 바꾸거나 끄면 다음 평가부터 따른다 | `crates/orbivisor-api/src/alerts/engine.rs::rules` `crates/orbivisor-api/src/alerts/engine.rs::step_node_alerts` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-api/src/alerts/mod.rs::list_alerts` | `crates/orbivisor-api/tests/alerts.rs::pool_usage_and_maintenance` `crates/orbivisord/tests/alerts.rs::an_alert_fires_and_resolves_to_a_webhook` | 시험 |
| 이벤트 조건은 일마다 한 번만 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::on_task` `crates/orbivisor-api/src/alerts/engine.rs::subscribe` `crates/orbivisor-api/src/alerts/engine.rs::damp_events` `crates/orbivisor-api/src/alerts/book.rs::EVENT_KEEP_MS` | `crates/orbivisor-api/tests/alerts.rs::a_restart_does_not_resend` `crates/orbivisor-api/src/alerts/engine.rs::events_are_damped_per_subject` | 시험 |
| 노드 경보의 상태는 다시 시작해도 남는다 | `crates/orbivisor-api/src/alerts/book.rs::open` `crates/orbivisor-api/src/alerts/book.rs::durable_eq` `crates/orbivisor-api/src/alerts/engine.rs::node_rules` `crates/orbivisor-api/src/alerts/engine.rs::save` `crates/orbivisord/src/member.rs::open_alert_book` | `crates/orbivisor-api/tests/alerts.rs::a_restart_does_not_resend` `crates/orbivisor-api/src/alerts/book.rs::state_survives_reopening_and_only_durable_changes_count` `crates/orbivisor-api/src/alerts/book.rs::a_broken_state_file_is_moved_aside` `crates/orbivisord/src/member.rs::an_unusable_alert_dir_falls_back_to_memory` | 시험 |
| 리더 경보는 상태를 저장한 뒤에만 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-api/src/alerts/engine.rs::tree_rule` | `crates/orbivisor-api/tests/alerts.rs::a_leader_change_does_not_resend_leader_alerts` `crates/orbivisor-api/src/alerts/engine.rs::a_firing_tree_alert_is_not_rewritten_for_new_values` | 시험 |
| 노드마다 활성 경보는 500개까지 따라간다 | `crates/orbivisor-api/src/alerts/book.rs::MAX_ACTIVE` `crates/orbivisor-api/src/alerts/engine.rs::step_node_alerts` | `crates/orbivisor-api/src/alerts/engine.rs::the_active_alert_cap_counts_alerts_not_yet_seen` | 시험 |
| 활성 경보 목록은 리더 경보와 모든 노드의 경보를 합친다 | `crates/orbivisor-api/src/alerts/mod.rs::list_alerts` `crates/orbivisor-api/src/alerts/mod.rs::gather` `crates/orbivisor-api/src/alerts/mod.rs::read_node` `crates/orbivisor-peer/src/alerts.rs::AlertsSource` | `crates/orbivisor-api/tests/alerts.rs::a_leader_change_does_not_resend_leader_alerts` `crates/orbivisor-api/tests/alerts.rs::pool_usage_and_maintenance` `crates/orbivisor-peer/tests/grpc.rs::alerts_are_read_from_a_member` | 시험 |
| 볼 수 있는 대상의 경보만 목록에 든다 | `crates/orbivisor-api/src/alerts/mod.rs::list_alerts` `crates/orbivisor-api/src/alerts/mod.rs::subject_owner` `crates/orbivisor-api/src/authz/mod.rs::filter_by` | — | 코드 |
| 보낸 알림의 기록은 모든 노드에서 모아 새 것부터 준다 | `crates/orbivisor-api/src/alerts/mod.rs::list_alert_history` `crates/orbivisor-api/src/audit.rs::parse_time` | `crates/orbivisor-api/tests/alerts.rs::a_metric_alert_goes_pending_firing_repeats_and_resolves` `crates/orbivisor-api/tests/alerts.rs::writes_wait_for_every_node_to_know_notifications` | 시험 |
| 기록에서 볼 수 없는 것을 가린다 | `crates/orbivisor-api/src/alerts/mod.rs::list_alert_history` `crates/orbivisor-api/src/alerts/mod.rs::subject_owner` | — | 코드 |
| 보낸 기록은 보낸 노드의 파일에 남는다 | `crates/orbivisor-api/src/alerts/book.rs::append` `crates/orbivisor-api/src/alerts/book.rs::read_history` `crates/orbivisor-api/src/alerts/book.rs::HISTORY_ROTATE_BYTES` | `crates/orbivisor-api/src/alerts/book.rs::history_is_read_newest_first_within_the_window_and_rotates_once` | 시험 |
| 무음은 기간과 까닭이 있어야 만든다 | `crates/orbivisor-api/src/alerts/silences.rs::create_alert_silence` `crates/orbivisor-types/src/alert/silence.rs::validate` | `crates/orbivisor-types/src/alert/silence.rs::validation` `crates/orbivisor-api/tests/alerts.rs::silences_hold_notifications_and_release_them_when_they_end` | 시험 |
| 무음은 루트 권한으로 다루고 모든 노드가 알 때만 만든다 | `crates/orbivisor-api/src/alerts/silences.rs::create_alert_silence` `crates/orbivisor-api/src/authz_routes.rs` `crates/orbivisor-types/src/authz.rs::AlertRead` `crates/orbivisor-types/src/node.rs::ALERT_SILENCE` | — | 코드 |
| 무음의 빈 칸은 모두에 맞는다 | `crates/orbivisor-types/src/alert/silence.rs::matches` `crates/orbivisor-types/src/alert/silence.rs::active_at` | `crates/orbivisor-types/src/alert/silence.rs::empty_fields_match_everything_and_filled_ones_narrow` `crates/orbivisor-types/src/alert/silence.rs::only_active_silences_apply_and_the_first_name_wins` | 시험 |
| 켜진 무음은 알림만 막는다 | `crates/orbivisor-api/src/alerts/engine.rs::send` `crates/orbivisor-api/src/alerts/mod.rs::list_alerts` `crates/orbivisor-types/src/alert/silence.rs::silenced_by` | `crates/orbivisor-api/tests/alerts.rs::silences_hold_notifications_and_release_them_when_they_end` `crates/orbivisor-types/src/alert/silence.rs::only_active_silences_apply_and_the_first_name_wins` | 시험 |
| 무음이 끝났을 때 아직 울리면 곧바로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::release_silenced` `crates/orbivisor-api/src/alerts/engine.rs::send` | `crates/orbivisor-api/tests/alerts.rs::silences_hold_notifications_and_release_them_when_they_end` | 시험 |
| 무음을 끝내면 켜진 것은 남고 그 밖의 것은 지워진다 | `crates/orbivisor-api/src/alerts/silences.rs::end_alert_silence` | `crates/orbivisor-api/tests/alerts.rs::silences_hold_notifications_and_release_them_when_they_end` | 시험 |
| 끝난 무음은 7일 뒤 지운다 | `crates/orbivisor-api/src/janitor.rs::ended_silences` `crates/orbivisor-types/src/alert/silence.rs::SILENCE_KEEP_MS` | `crates/orbivisor-api/src/janitor.rs::ended_silences_are_deleted_after_a_week` | 시험 |
| CLI는 활성 경보와 기록을 표로 보인다 | `crates/orbivisorctl/src/alerts.rs::alert` `crates/orbivisorctl/src/alerts.rs::alert_row` `crates/orbivisorctl/src/alerts.rs::history_query` | `crates/orbivisorctl/src/alerts.rs::alerts_and_their_history_are_tables` | 시험 |
| CLI로 무음을 만들고 끝낸다 | `crates/orbivisorctl/src/alerts.rs::silence_body` `crates/orbivisorctl/src/alerts.rs::silence_row` `crates/orbivisorctl/src/alerts.rs::alert` | `crates/orbivisorctl/src/alerts.rs::silence_body_and_row` | 시험 |
| 웹 경보 화면은 권한에 맞는 탭과 빠진 노드를 보인다 | `web/src/alerts/AlertsPage.tsx::AlertsPage` `web/src/alerts/AlertsPage.tsx::ActiveAlerts` `web/src/alerts/AlertsPage.tsx::NotificationHistory` `web/src/alerts/alerts.ts::useAlertHistory` | `web/src/alerts/AlertsPage.test.tsx` | 시험 |
| 웹의 활성 경보 줄은 값과 원인·해결을 보인다 | `web/src/alerts/AlertList.tsx::AlertList` `web/src/alerts/alerts.ts::alertPhase` `web/src/alerts/alerts.ts::useAlerts` `web/src/dashboard/attentionItems.ts::alertRuleTitle` `web/src/alerts/alerts.ts::subjectText` `web/src/alerts/rules.ts::SDN_DEFAULTS` `web/src/i18n/ko.json` `web/src/tasks/failures/i18n/ko.json` `web/src/tasks/failures/strings.ts::useFailureStrings` | `web/src/alerts/AlertsPage.test.tsx` `web/src/dashboard/widgets.test.tsx` `web/src/dashboard/attentionItems.test.ts` | 시험 |
| 웹에서 경보 줄이나 무음 탭으로 무음을 다룬다 | `web/src/alerts/AlertList.tsx::AlertList` `web/src/alerts/SilencesTab.tsx::SilencesTab` `web/src/alerts/SilenceDialog.tsx::SilenceDialog` `web/src/alerts/silences.ts::draftFor` | `web/src/alerts/Silences.test.tsx` | 시험 |
| 부하 분산 프록시의 관측 결과는 유효한 동안만 쓴다 | `crates/orbivisor-api/src/alerts/engine.rs::lb_proxies` `crates/orbivisor-api/src/alerts/engine.rs::on_proxies` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — S3 서비스·노드와 버킷 한도·키 만료를 분리했다. 실제 외부 알림 발송은 제외했다.

- **계보**:
  - 계획 60(`docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md` §8·§9): 평가하는 자리, 단계, 상태 파일, 상한, 목록과 기록
  - 계획 79: 대상이 없어 화면에만 울리는 규칙(보내지 않는 것은 `notification-targets`). 엔진은 이 규칙도 똑같이 평가한다
  - 계획 111(`docs/superpowers/specs/2026-12-16-plan111-tech-debt.md` 111-2): 경보 무음
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` 경보 무음 "보내기", `Engine.silenced`의 주석 — 무음이 삼킨 뒤 리더가 바뀌면 다음 되풀이까지 기다린다 — 앞 리더의 데몬이 살아 있으면 자기
    메모리의 기억과 규칙의 `status.active`로 무음이 끝날 때 곧바로 알린다. 리더인지 보지 않는다(`crates/orbivisor-api/src/alerts/engine.rs::release_silenced`)
  - 설계 111-2 — 울림을 삼켰는지는 `last_sent`가 없는 것으로 안다 — `last_sent`는 삼킨 때에도 적히고, 삼킨 것은 메모리의 목록으로만 안다
    (`crates/orbivisor-api/src/alerts/engine.rs::send`, `crates/orbivisor-types/src/alert.rs::advance`)
  - 설계 2026-11-18 §8 "상한" — 500개를 넘으면 경보 하나(`too many alerts on node X`)로 묶는다 — 경보를 만들지 않고 `overflowing`과 로그 경고 한 번으로만 알린다(안내서는
    맞다. `crates/orbivisor-api/src/alerts/engine.rs::node_rules`)
  - `docs/guide/cluster.md` "경보 무음", 설계 111-2 — 유지보수 모드는 그 노드의 평가를 끈다 — 노드가 맡는 평가 가운데 꺼지는 것은 노드·GPU 지표와 조건 묶음이고 VM·풀·인증서 만료를 보는
    하나짜리 규칙은 이어 평가한다(`crates/orbivisor-api/src/alerts/engine.rs::observe`)
  - `docs/guide/cluster.md` "경보 무음"의 "보내기" — 무음이 삼킨 뒤 데몬을 다시 켜면 다음 반복 알림까지 기다린다 — `repeat_secs`가 0이면 다음 반복이 없어 그 울림을 끝내
    알리지 않는다(`crates/orbivisor-types/src/alert.rs::advance`, `crates/orbivisor-api/src/alerts/engine.rs::release_silenced`)
  - `PUT /alert-rules/{key}`의 API 설명 — 대상이 빠지면 알림 없이 뺀다 — 노드 경보와 하나짜리 `node_offline`만 그렇고 다른 리더 경보는 해제를 알린다
    (`crates/orbivisor-api/src/alerts/engine.rs::subject_rule`)
  - `D-1071` — `docs/guide/cluster.md` "평가와 상태"와 `docs/guide/network.md` "SDN 경보" 첫 문단은 SDN 조건을 여덟 개로 적었다. 리더는 권하는 묶음 열두 개와 `sdn_auto_failed`까지 열세 개를 맡고 링크·하드웨어·백업 저장소·DR·용량·토큰·신뢰 조건도 평가한다(`crates/orbivisor-types/src/alert.rs::is_sdn`, `crates/orbivisor-types/src/alert.rs::evaluator`).
  - `docs/guide/cluster.md` "보내기와 보낸 기록" — 노드 대상은 노드 이름으로 보인다 — CLI `alert list`는 `node/<이름>`이고(같은 절의 예도 그렇다) 안내서의 말대로 보이는 것은 웹의 활성 경보다. CLI `alert history`와 웹의 보낸 알림은 종류와 상관없이 이름만 보인다
    (`crates/orbivisorctl/src/alerts.rs::subject_text`)
  - `docs/guide/cluster.md` "한계" — 잠시 끄기(silence)는 없고 규칙을 끄거나 유지보수로 둔다 — 경보 무음이 있다(같은 안내서의 "경보 무음" 절은 맞다.
    `crates/orbivisor-api/src/alerts/silences.rs::create_alert_silence`)
  - 안내서 "상태 기계"의 "대상이 사라지면 알림 없이 끝난다"는 노드 경보에만 맞다. 대장 `D-541`이다
- **시험이 없는 시나리오**:
  - 평가 주기 5초와 담당 노드 선택은 코드로 확인했다. `pool_path_down_condition`과 `sdn_conditions`는 조건별 평가 자리와 대상 분류를 확인한다. 복수 노드 상세와 부하 분산기 트리의 실제 평가 경로는 직접 단언하지 않는다.
  - 자동 확장 일시정지 뒤 바로 해제를 알리는 경우, 활성 탭의 `load_balancer/front` 표시와 두 경보의 원인·해결 문구는 코드로 확인했다. 이전 증분의 별도 임시 Vitest에서 SDN 권장 규칙 열 개의 한국어 제목을 확인했다. `attentionItems.test.ts`는 `sdn-lb-no-members`의 한국어 제목을 확인한다.
  - 값을 모르면 경보를 그대로 둔다: 준비되지 않은 로컬 풀과 옮기는 중인 VM, 규칙이나 노드 목록을 읽지 못한 주기
  - 노드 경보는 볼 대상이 없어지면 알림 없이 빠진다: 멈추거나 떠난 VM, 공유 풀을 보는 노드가 바뀐다
  - 리더 경보는 사라진 대상을 해제로 알린다: 클러스터에서 뺀 노드, 60초를 기다리지 않는 것(시험은 시계를 60초 넘게 옮긴다)
  - 규칙을 바꾸거나 끄면 다음 평가부터 따른다: 규칙의 노드를 좁힌다, 규칙을 지운다
  - 이벤트 조건은 일마다 한 번만 알린다: 멈춘 동안 끝난 Task, `GET /alerts`에 보이지 않는 것
  - 리더 경보는 상태를 저장한 뒤에만 알린다: 그사이 규칙이 바뀐 것, 막 리더가 된 첫 주기
  - 노드 경보의 상태는 다시 시작해도 남는다: 상태 파일을 쓰지 못한다
  - 노드마다 활성 경보는 500개까지 따라간다: `GET /alerts`의 `overflowing`에 이름이 드는 것(노드가 `overflow`로 답하는 것은 시험이 있다)
  - 활성 경보 목록: 차례 가운데 `since`, 5초 안에 답하지 않는 노드, 꺼진 옛 노드가 `unsupported`인 것
  - 보낸 알림의 기록: 여러 노드의 기록을 실제로 합치는 것(시험은 노드 하나의 장부만 읽는다), 기본 범위의 24시간과 200개 경계, 5000을 넘는 `limit`, 답하지 않는 노드
  - 보낸 기록은 보낸 노드의 파일에 남는다: 쓰지 못한다
  - 무음은 기간과 까닭이 있어야 만든다: 감사 로그의 설명, 없는 대상 이름
  - 켜진 무음은 알림만 막는다: 무음 중의 이벤트, 이미 알린 경보가 무음 중에 풀린다
  - 무음이 끝났을 때 아직 울리면 곧바로 알린다: 되풀이만 막았다, 그사이 데몬을 다시 켠다
  - 무음을 끝내면 켜진 것은 남고 그 밖의 것은 지워진다: 이미 끝난 무음을 지우는 것, 감사 로그의 설명
  - 무음의 빈 칸은 모두에 맞는다: `["svc01"]`이 그 노드의 모든 포트에 맞는 것
  - CLI는 활성 경보와 기록을 표로 보인다: 무음인 경보
  - CLI로 무음을 만들고 끝낸다: `alert silence end`가 부르는 요청(시험은 만드는 본문과 목록 줄만 본다)
  - 웹 경보 화면: 무음 탭이 없는 것과 규칙 수를 적지 않는 것(규칙 탭이 없는 것은 시험이 있다), "보낸 알림"에서 500개까지 읽는 것
  - 웹의 활성 경보 줄은 값과 원인·해결을 보인다: 30초마다 다시 읽는 것(풀림을 기다리는 경보와 기본 안전 규칙은 같은 목록을 쓰는 홈 위젯의 시험이 있다)
  - 웹에서 경보 줄이나 무음 탭으로 무음을 다룬다: 새 무음
  - 근거가 `코드`인 요구사항의 일부만 보는 시험: 조건 넷의 평가 자리(`condition_classes`), 폴더 사용자의 200, 관리자가 아니면 `target`·`error`가 없는 것
    (`targets_are_admin_only_and_never_show_secrets`), 섞인 판의 409(`rolling_upgrade_from_the_previous_build` — 앞 판이 `alert-silence`를 모를 때만 돈다)
- **다루지 않는 것**:
  - 규칙의 만들기·검증, 조건 묶음의 참·거짓 셈과 잎의 지속 시간, 규칙 탭, 권한 `alert.manage` — `alert-rules`, 규칙의 미리 보기와 규칙 편집기 — `alert-rule-builder`
  - 기본 안전 규칙과 권하는 묶음을 까는 것, 대상 없는 규칙을 받는 기능 `alert-safety` — `alert-defaults`
  - 알림을 보내는 줄·다시 하기·분당 상한·시험 보내기와 알림 본문, 보내기의 결과가 기록에 어떤 줄로 남는지(`dropped` 포함), 대상 없는 규칙은 화면에만 울리고 보내지 않는
    것 — `notification-targets`
  - `sdn_lb_no_members` 판정은 `load-balancers`, `sdn_lb_autoscale_max` 판정은 `lb-autoscale`이 다룬다.
  - 조건 종류마다의 참·거짓과 문구는 그 경보를 가진 capability다. 끝난 실행을 한 번만 알리는 규칙도 그렇다: `backup_job_failed` — `backup-jobs`, `dr_run_failed`와 멈춘 실행 —
    `dr-runs`, `dr_source_returned` — `dr-failover`
  - 용량 예측의 셈과 예측 링크가 여는 화면 — `capacity`(로컬 풀의 링크가 노드를 빼는 것은 `Q-436`). 켜진 `flow_denied`의 값이 `network.flows` 없이 보이는 것은 `Q-1389`다
  - 울리는 경보 수 지표 `orbivisor_alerts_firing` — `prometheus`, 여러 클러스터 화면의 경보 수 — `fleet-view`, 홈의 활성 경보 카드 — `home-dashboard`, 상태 띠·머리 배지와 두 목록 — `home-attention`, 알림 종의 수 — `tasks`, 메뉴의 점 — `web-shell`, 경보에서 여는 원인 찾기 — `diagnose`
  - 규칙과 무음의 실시간 변경 — `watch-stream`, 감사 한 줄의 꼴 — `audit-recording`, 폴더에서 내려오는 `alert.read`의 계산 — `effective-permissions`, 원격 클러스터의 경보 읽기 — `remote-proxy`
  - 노드의 유지보수 자체 — `node-maintenance`. 유지보수·꺼진 노드의 하드웨어 경보 — `hardware-health`, 링크 경보 — `physical-network`, `node_offline` — `node-liveness`. 단일 `node_offline`은 유지보수에 든 노드의 경보를 알림 없이 빼고 조건 묶음은 해제를 알리는 것은 `Q-654`다
- **남은 의문**:
  - `Q-1969` — `web/src/dashboard/attentionItems.ts::alertRuleTitle`의 조건 비교가 활성 경보와 홈 양쪽에 적용된다. 조건 정보가 없을 때는 추천 이름을 기준으로 한다.
  - 결함 의심: 리더 조건이던 규칙을 노드 조건으로 바꾸면 앞의 리더 경보가 목록에 남는다. 지금 동작 — 리더는 리더 조건 규칙의 `status.active`만 고치고 규칙 바꾸기는 상태를
    지우지 않아, 바꾸기 전 경보가 규칙을 지우거나 리더 조건으로 되돌릴 때까지 `GET /alerts`에 `firing`으로 보이고 규칙을 꺼도 빠지지 않는다. 까닭 — 규칙 바꾸기의 설명은 활성 경보를 새
    설정으로 다시 판단한다고 하고, 반대 방향(노드 조건에서 리더 조건)은 다음 평가에서 빠진다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::leader_rules`,
    `crates/orbivisor-api/src/alerts/mod.rs::list_alerts`, `crates/orbivisor-api/src/alerts/mod.rs::update_alert_rule`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 권한이 좁은 사용자의 기록이 잘려도 `truncated`가 거짓일 수 있다. 지금 동작 — 노드마다 새 것부터 `limit + 1`개만 읽은 뒤에 권한으로 거르므로, 볼 수 없는 기록이 많으면 볼 수
    있는 더 오래된 기록이 빠지고 `truncated`는 거른 뒤의 수로만 정한다. 까닭 — `truncated`는 더 있는지를 알리는 칸이고 CLI와 웹이 그것으로만 범위를 좁히라고 알린다. 앵커 —
    `crates/orbivisor-api/src/alerts/mod.rs::list_alert_history`, `crates/orbivisor-api/src/alerts/book.rs::read_history`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 포트나 부품 경보의 줄에서 만든 웹 무음이 그 노드의 모든 포트·부품을 막는다. 지금 동작 — `subjects`에 `노드/포트`가 아니라 노드 이름만 넣는다. 까닭 — 안내서는 줄의 "무음…"이 그
    규칙·대상을 막는다고 하고 서버는 `노드/포트` 이름을 받는다. 로컬 풀 경보도 `nodes`를 채우지 않아 모든 노드의 같은 이름 풀을 막는다. 앵커 — `web/src/alerts/silences.ts::draftFor`, `crates/orbivisor-types/src/alert/silence.rs::matches`. 코드로만 확인, 재현하지 않음
  - 결함 의심: CLI `alert list`가 하드웨어·GPU 부품 경보의 부품을 보이지 않는다. 지금 동작 — `SUBJECT`에 포트만 붙어 한 노드의 여러 부품 경보가 같은 `node/<노드>`로 보인다. 까닭 — 웹은
    `노드/부품`으로 보인다. 앵커 — `crates/orbivisorctl/src/alerts.rs::subject_text`, `web/src/alerts/alerts.ts::subjectText`. 코드로만 확인, 재현하지 않음
  - 꺼진 VM의 조건 묶음 경보가 풀리지 않는 결함 의심은 `alert-rules`의 메모에 있다(대장 `Q-1501`). 여기 "멈추거나 떠난 VM"은 단일 `vm_metric` 규칙의 동작이다
  - 결함 의심: 유지보수 노드에서 VM이나 풀을 보는 조건 묶음이 평가되지 않는다. 지금 동작 — 단일 `vm_metric`·`pool_usage` 규칙은 유지보수 중에도 이어 보지만 노드가 맡는 묶음은 대상이 VM이나
    풀이어도 경보를 알림 없이 뺀다. 까닭 — 설계 2026-11-18 §8은 유지보수 노드의 VM 규칙은 그대로 본다고 한다. 공유 풀 묶음은
    맡은 노드가 유지보수면 다른 노드도 평가하지 않는다. 대장 `Q-1474`. 앵커 — `crates/orbivisor-api/src/alerts/trees.rs::verdicts`,
    `crates/orbivisor-api/src/alerts/engine.rs::observe`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 무음이 끝날 때 풀림을 기다리던 경보도 새로 울린 것처럼 알린다. 지금 동작 — 조건이 이미 거짓이어도 60초 대기 중이면 `firing` 알림이 가고 곧 `resolved`가 간다. 까닭 — 안내서는 아직
    울리면 알린다고 한다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::release_silenced`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 무음의 길이 검사가 아주 큰 시각에서 넘칠 수 있다. 지금 동작 — 두 시각의 차를 넘침 확인 없이 빼므로 릴리스 빌드에서 30일 제한을 지나칠 수 있다. 까닭 — 제한의 뜻과 어긋난다. 앵커 —
    `crates/orbivisor-types/src/alert/silence.rs::validate`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 무음이 끝난 주기에 되풀이 때가 겹치면 같은 경보를 두 번 알린다. 지금 동작 — 그 주기의 되풀이가 먼저 가고, 삼킨 기억이 남아 있어 곧바로 한 번 더 간다. 같은 기억
    때문에 무음 전에 알린 경보가 그 주기에 풀리면 해제도 가지 않는다. 까닭 — 안내서는 한 번 알린다고 한다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::tick`, `crates/orbivisor-api/src/alerts/engine.rs::send`,
    `crates/orbivisor-api/src/alerts/engine.rs::release_silenced`. 코드로만 확인, 재현하지 않음
  - 결함 의심: `nodes`를 둔 `pool_usage` 규칙은 공유 풀을 아무도 평가하지 않을 수 있다. 지금 동작 — 맡을 노드는 `nodes`를 보지 않고 id로 고르는데 그 노드가 `nodes`에 없으면
    건너뛰고, `nodes`에 든 노드는 맡은 노드가 아니다. 조건 묶음도 같다. 대장 `Q-1478`.
    까닭 — 검증이 이 조합을 받고 안내서에 말이 없어 경보가 조용히 울리지 않는다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::observe`, `crates/orbivisor-api/src/alerts/trees.rs::verdicts`,
    `crates/orbivisor-types/src/alert.rs::forbids_nodes`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 노드를 빼지 않았는데 뺐다는 글로 해제를 알린다. 지금 동작 — `node_unstable` 같은 리더 규칙의 `nodes`에서 울리던 노드를 빼면 해제의 설명이 `The node was removed from the
    cluster.`다. `gpu_missing`은 노드가 꺼지거나 유지보수에 들기만 해도 `The node or GPU pool was removed.`로 해제를 알린다. 까닭 — 글이 사실과 다르고 문제가 풀린 것으로 읽힌다. 앵커 —
    `crates/orbivisor-api/src/alerts/engine.rs::subject_rule`, `crates/orbivisor-api/src/alerts/engine.rs::unstable_findings`, `crates/orbivisor-api/src/alerts/engine.rs::gpu_missing_findings`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 노드를 볼 수 없는 사용자에게 노드 이름이 나간다. 지금 동작 — `GET /alerts`와 `GET /alerts/history`의 `unreachable`·`unsupported`와 앞의 것의 `overflowing`은 권한으로
    거르지 않아 `alert.read`가 없는 로그인한 사용자도 받는다. 까닭 — `GET /nodes`는 그런 사용자에게 빈 목록이다. 대장 `Q-1480`이고, 같은 드러남이 `Q-1428`(`metrics`)과 `Q-542`에 있다. 앵커 —
    `crates/orbivisor-api/src/alerts/mod.rs::list_alerts`, `crates/orbivisor-api/src/alerts/mod.rs::list_alert_history`, `crates/orbivisor-api/src/cpu.rs::sees_node_names`. 코드로만 확인, 재현하지 않음
  - 의문: 무음이 삼킨 뒤 리더가 바뀌고 새 리더도 되풀이를 삼키면 무음이 끝날 때 두 노드가 저마다 알릴 수 있다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::release_silenced`
  - 의문: 웹의 활성 탭은 `overflowing`을 보이지 않아, 상한을 넘은 노드가 있다는 것을 CLI의 `warning: too many active alerts on`으로만 안다. 앵커 — `web/src/alerts/AlertsPage.tsx::ActiveAlerts`
  - 의문: `last_sent`는 무음이 막았거나 대상이 없는 규칙에서도 적혀, 보내지 않은 때가 마지막으로 알린 때로 읽힌다. 앵커 — `crates/orbivisor-types/src/alert.rs::advance`
  - 의문: 끝난 무음의 이름은 지워질 때까지 7일 동안 쓰이고 있어, 같은 경보 줄에서 웹이 채운 이름으로 다시 만들면 409 `name_taken`이다(이름은 고칠 수 있지만
    웹에는 끝난 무음을 지우는 단추가 없다). 앵커 — `web/src/alerts/silences.ts::draftFor`,
    `crates/orbivisor-api/src/alerts/silences.rs::create_alert_silence`
  - 의문: 기록의 권한은 지금 그 이름을 쓰는 VM이나 풀로 본다. 지운 VM의 이름을 다른 폴더의 새 VM이 쓰면 앞 VM의 기록이 새 VM을 볼 수 있는 사용자에게 보인다. 이름으로 찾는
    것은 폴더 권한 설계(2026-11-18)가 정한 방식이지만 이름을 다시 쓰는 때는 적지 않았다. 앵커 — `crates/orbivisor-api/src/alerts/mod.rs::list_alert_history`, `crates/orbivisor-api/src/alerts/mod.rs::subject_owner`
  - 의문: 라우터·부하 분산기·백업의 경보는 그 객체의 권한으로 `GET /alerts`에 보이지만, 기록에는 대상 id가 없어 루트 권한이 없으면 같은 경보의 기록을 볼 수 없다(대장 `Q-1486`). 앵커 —
    `crates/orbivisor-api/src/alerts/mod.rs::subject_owner`
  - 의문: 무음을 읽을 권한이 없는 폴더 사용자에게도 `silenced_by`로 무음의 이름이 보이고, 웹의 칩은 그 사용자에게 없는 무음 탭을 가리켜 활성 탭이 열린다. 앵커 —
    `crates/orbivisor-api/src/alerts/mod.rs::list_alerts`, `web/src/alerts/AlertList.tsx::AlertList`
  - 의문: 리더가 알린 `hw_event`·`ha_check_observed`의 기억은 메모리에만 있다. 알린 뒤 1분 안에 리더가 바뀌면 새 리더가 이미 알린 일을 처음 보는 것으로 여겨 한 번 더 알릴 수 있다.
    주석은 지난 일을 다시 보내지 않게 1분으로 잘랐다고 한다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::hw_event_findings`, `crates/orbivisor-api/src/alerts/engine.rs::observed_findings`, `crates/orbivisor-api/src/alerts/engine.rs::damp_events`
- **EVPN 평가** — `crates/orbivisor-api/src/alerts/engine.rs::evpn_findings`는 영역 목록을 못 읽으면 결과를 모름으로 둔다. EVPN 영역이 없거나 노드가 오프라인이면 거짓이다. 영역이 있고 온라인이면 상태 누락, 오류 또는 연결된 이웃이 하나도 없는 경우에 참이다. `evpn-zones`에서 상세 조건을 다룬다.
