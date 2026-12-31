# alert-rules

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 60, 79, 82, 85, 177, 178, 179, 181, 182, 183, 184, 185, 189, 193, 194, 199, 195 · 안내서 `docs/guide/cluster.md#경보-규칙`

## Purpose

경보 규칙은 무엇이 어떻게 되면 누구에게 알릴지를 적은 클러스터 리소스다. 조건 하나나 여러 조건을 묶은 조건 트리, 지속 시간, 심각도,
알림 대상, 노드·VM 거르기를 담는다. 운영자가 API·CLI·웹 규칙 빌더·Terraform으로 만들고 바꾸고 지운다.

## Requirements

### Requirement: 규칙은 루트 권한으로 읽고 쓴다

API는 `GET /alert-rules`와 `GET /alert-rules/{key}`에 루트의 `alert.read`를, `POST /alert-rules`, `PUT /alert-rules/{key}`,
`DELETE /alert-rules/{key}`에 루트의 `alert.manage`를 요구해야 한다(SHALL).

#### Scenario: 폴더 권한만 가진 사용자

- **GIVEN** 전역 역할이 없고 폴더 하나의 권한만 가진 사용자가 있다
- **WHEN** 그 사용자가 `GET /alert-rules`를 부른다
- **THEN** 403이다

#### Scenario: operator 역할

- **WHEN** 기본 역할 operator가 가진 권한을 본다
- **THEN** `alert.manage`가 없어 규칙을 만들거나 바꾸거나 지우지 못한다

### Requirement: 모든 노드가 규칙을 풀 수 있을 때만 저장한다

API는 규칙을 만들거나 바꿀 때 본문의 JSON 모양·만들기의 이름 꼴·바꿀 규칙이 있는지를 본 뒤, spec의 값 검증에 앞서 `notifications`와 조건별 기능
(트리면 `rule-builder`도, `targets`가 비면 `alert-safety`도)을 모든 노드(위트니스 포함)가 알리지 않거나 진행 중인 롤백의 대상 판이 지원하지 않으면
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 공유 폴더와 OS 보안 공지의 기능 요구

- **WHEN** `share_nearly_full` 또는 `share_failed`를 저장하거나 `os_security_updates`를 저장한다
- **THEN** 앞의 두 조건은 `shared-folders`, 뒤의 조건은 `os-patching`이 공통 기능이어야 한다. 트리 안에서도 필요한 기능이 빠지면 409 `cluster_upgrading`이다

#### Scenario: CephFS 장애 조건이 트리의 잎인 경우도 검사

- **WHEN** `ceph-fs`를 알리지 않은 노드가 있는 동안 `ceph_fs_down` 또는 `ceph_fs_no_standby`를 단독 조건이나 트리의 잎으로 저장한다
- **THEN** 409 `cluster_upgrading`으로 막는다

#### Scenario: 부하 분산 지표를 모르는 노드가 있다

- **GIVEN** 한 노드가 `lb-metrics`만 알리지 않는다
- **WHEN** `sdn_lb_no_members`나 `sdn_lb_autoscale_max`를 단독으로 쓰거나 `any` 안에 둘을 넣어 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이고 바꾸기에도 같은 검사가 적용된다
- **AND** 모든 노드가 지원해도 진행 중인 롤백의 `rollback.features`에 `lb-metrics`가 없으면 409다

#### Scenario: 부하 분산 단독 조건의 SDN 기능 검사

- **GIVEN** `notifications`와 `lb-metrics`를 알리지만 `sdn-services`를 알리지 않는 노드가 있다
- **WHEN** `sdn_lb_no_members` 단독 규칙을 저장한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 공유 풀 경로 조건이 단독 또는 트리 안에 있다

- **GIVEN** 한 노드가 `san-connect`를 알리지 않고 나머지 필요 기능은 모두 지원한다
- **WHEN** `pool_path_down`을 단독 조건 또는 조건 트리의 잎으로 넣어 규칙을 저장한다
- **THEN** 두 요청 모두 409 `cluster_upgrading`이다

#### Scenario: 알림 기능을 모르는 노드가 있다

- **GIVEN** 기능을 아무것도 알리지 않은 노드 `old`가 있다
- **WHEN** 조건 `vm_failed`인 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 조건 트리를 모르는 노드가 있다

- **GIVEN** `rule-builder`만 알리지 않은 노드가 있다
- **WHEN** 맨 위가 `all`인 규칙과 `node_metric` 하나짜리 규칙을 차례로 만든다
- **THEN** 앞의 것은 409 `cluster_upgrading`이고 뒤의 것은 201이다
- **AND** 그 노드가 `rule-builder`를 알리면 같은 트리 규칙이 201로 만들어진다

#### Scenario: 조건 종류의 기능

- **GIVEN** `backup-suspicion`을 알리지 않은 노드가 있다
- **WHEN** 조건 `backup_suspicious`인 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다(`node_link_down`·`bond_degraded`는 `link-alerts`, `dr_*` 조건은 `dr-plans`로 같은 답이다)

#### Scenario: 트리 안의 하드웨어 잎

- **GIVEN** 모든 노드가 `rule-builder`를 알리지만 `hardware-health`를 알리지 않은 노드가 있다
- **WHEN** `node_metric`의 `temp_max`나 `hw_*` 잎이 든 트리 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다(`net_errors`, `node_power_off`, `speed_drop`이 참인 `node_link_down`도 `hardware-health`로, `power_w` 잎은 `power-metrics`로 같고, 하나짜리 규칙도 같다)

#### Scenario: 대상 없는 규칙

- **GIVEN** `alert-safety`를 알리지 않은 노드가 있다
- **WHEN** `targets`가 빈 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 대상이 있는 `node_joined` 규칙도 409이다

#### Scenario: 모두 새 판인 클러스터의 대상 없는 규칙

- **GIVEN** 모든 노드가 `alert-safety`를 비롯해 이 판의 기능을 모두 알린다
- **WHEN** `targets`가 `[]`인 `node_offline` 규칙을 만든다
- **THEN** 201이다

#### Scenario: 실행 감시·CA·저장 비밀·감사 조건

- **WHEN** 아래 대응 기능을 알리지 않는 노드가 있을 때 해당 조건 하나 또는 그 조건이 든 트리를 저장한다
- **THEN** 409 `cluster_upgrading`이다. `node_unknown_executable`·`node_exec_log_tampered`는 `exec-watch`, `ca_request_waiting`은 `ca-lock`, `node_secrets_locked`는 `sealed-secrets`, `audit_write_failed`·`audit_retention_short`는 `audit-hardening`이 필요하다

#### Scenario: 이중화 조건을 담은 규칙

- **GIVEN** 모든 노드가 `notifications`와 `rule-builder`를 알리지만 한 노드가 `vm-ft`를 알리지 않는다
- **WHEN** `ft_failover` 하나인 규칙이나 `ft_unprotected`·`ft_seed_failed`를 잎으로 가진 `any` 규칙을 저장한다
- **THEN** 두 요청 모두 409 `cluster_upgrading`이다
- **AND** 모든 노드가 `vm-ft`를 알려도 진행 중인 롤백의 `rollback.features`에 `vm-ft`가 없으면 같은 응답이다

### Requirement: 규칙의 칸은 정한 꼴과 범위 안이다

API는 규칙에 `condition`·`severity`·`targets` 가운데 하나가 없거나 모르는 칸이 있거나 `for_secs`가 0~86400을, `repeat_secs`가 0 또는 60~604800을 벗어나거나 이벤트 조건에 0이 아닌 `for_secs`가
있거나 지표 문턱이 유한한 수가 아니면 400 `invalid_request`로 거절하고, 그 밖의 빠진 칸은 `enabled` true, `for_secs` 0, `repeat_secs` 14400,
`send_resolved` true, 빈 `nodes`·`vms`로 받아야 한다(SHALL).

#### Scenario: 범위의 끝

- **WHEN** `for_secs`를 86400과 86401로, `repeat_secs`를 0과 59로 준다
- **THEN** 86400과 0은 받고, 86401은 `for_secs 86401 is out of range: use 0-86400`, 59는 `repeat_secs 59 is out of range`로 시작하는 문구로 거절한다

#### Scenario: 이벤트 조건의 지속 시간

- **WHEN** 조건 `task_failed`에 `for_secs` 10을 준 규칙을 만든다
- **THEN** 400이다(이벤트 조건은 `task_failed`, `ha_recovery`, `backup_job_failed`, `sdn_gateway_failover`, `dr_run_failed`, `hw_event`,
  `ha_check_observed`다)

#### Scenario: 모르는 칸

- **WHEN** spec에 `bogus` 칸을 넣어 만든다
- **THEN** 400이다

#### Scenario: 풀 사용률의 범위

- **WHEN** 조건 `pool_usage`의 `percent`를 101로 준다
- **THEN** 400이고 문구는 `percent 101 is out of range: use 0-100`이다

#### Scenario: 꼭 있어야 하는 칸

- **WHEN** `targets` 칸이 아예 없는 `node_offline` 규칙을 만든다
- **THEN** 400이고, `targets`를 `[]`로 적으면 받는다

### Requirement: 알림 대상은 겹치지 않는 있는 이름 열여섯까지다

API는 `targets`가 16개를 넘거나 같은 이름이 두 번 있거나 이름 꼴이 틀리거나 그 이름의 알림 대상이 없으면 규칙을 400 `invalid_request`로
거절하고, `targets`가 비면 화면에만 울리는 규칙으로 받아야 한다(SHALL).

#### Scenario: 대상 열일곱

- **WHEN** `targets`에 이름 17개를 준다
- **THEN** 400이다

#### Scenario: 같은 대상 두 번

- **WHEN** `targets`를 `["a", "a"]`로 준다
- **THEN** `target "a" is given twice`로 거절한다

#### Scenario: 없는 대상

- **WHEN** 알림 대상 `ops`가 없는데 `targets`를 `["ops"]`로 준다
- **THEN** 400 `invalid_request`이고 문구는 `notification target "ops" not found`다

### Requirement: 노드·VM 거르기는 뜻이 있는 조건에만 받는다

API는 VM에 걸리지 않는 조건의 `vms`, 이중화 조건 등 노드 거르기를 받지 않는 조건의 `nodes`, 256개를 넘는 `nodes`나 `vms`, 이름 꼴이 틀린 항목을
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: S3 조건의 평가 대상과 노드 필터

- **WHEN** `s3_down`·`s3_gateway_down`·`bucket_nearly_full`·`bucket_key_expiring`으로 규칙을 만든다
- **THEN** 클러스터 전체·게이트웨이 노드·버킷·버킷 단위로 판단한다. 네 조건 중 `s3_gateway_down`만 `nodes`를 받는다

#### Scenario: 노드 지표 규칙의 vms

- **WHEN** `node_metric` 규칙에 `vms: ["web"]`을 준다
- **THEN** `vms only works with vm conditions, not node_metric`으로 거절한다(`vm_metric`, `vm_failed`, `ha_recovery`, `flow_denied`는 받는다)

#### Scenario: 백업 작업 규칙의 nodes

- **WHEN** `backup_job_failed` 규칙에 `nodes: ["n1"]`을 준다
- **THEN** `nodes does not work with backup_job_failed`로 거절한다

#### Scenario: 트리의 거르기

- **WHEN** 대상이 VM인 트리에 `vms`와 `nodes`를, `bond_degraded`와 `node_offline`을 묶은 트리에 `vms`를 준다
- **THEN** 앞의 것은 받고 뒤의 것은 `vms only works with vm conditions, not any`로 거절한다
- **AND** `dr_rpo_exceeded` 잎이 하나라도 든 트리의 `nodes`는 `nodes does not work with dr_rpo_exceeded`로 거절한다

#### Scenario: 클러스터에 없는 노드 이름

- **GIVEN** 이름이 `ghost`인 노드가 없다
- **WHEN** `nodes`가 `["ghost"]`인 `node_metric` 규칙을 만든다
- **THEN** 201이고 `nodes`는 `["ghost"]`로 저장된다

#### Scenario: 부하 분산기 조건을 노드나 VM으로 거른다

- **WHEN** `sdn_lb_no_members`와 `sdn_lb_autoscale_max` 각각에 `nodes: ["n1"]` 또는 `vms: ["web"]`을 준다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 이중화 경보를 VM으로 거른다

- **WHEN** `ft_unprotected`, `ft_seed_failed`, `ft_failover` 각각에 `vms: ["web"]`을 지정한다
- **THEN** 세 조건 모두 VM 거르기를 허용한다
- **AND** `nodes: ["n1"]`까지 지정하면 각 조건에서 400 `invalid_request`다

### Requirement: 바꾸기는 spec과 레이블을 통째로 바꾼다

API는 `PUT /alert-rules/{key}`를 받으면 만들기와 같은 검사를 지난 본문의 `spec`과 `labels`로 규칙의 것을 통째로 바꾸고, `labels`가 없거나
`null`이면 레이블을 비우며, 이름은 바꾸지 않아야 한다(SHALL).

#### Scenario: 문턱과 심각도 바꾸기

- **GIVEN** `pool_usage` 85, 심각도 `warning`인 규칙 `pool-full`이 있다
- **WHEN** `percent` 90, `severity` `critical`, `enabled` false인 spec으로 `PUT /alert-rules/pool-full`을 부른다
- **THEN** 200이고 답의 `spec.condition.percent`는 90, `spec.enabled`는 false다
- **AND** 목록에는 여전히 규칙 하나가 있다

#### Scenario: 칸을 빼고 바꾸기

- **GIVEN** `nodes: ["n1"]`인 규칙이 있다
- **WHEN** `nodes`를 뺀 spec으로 바꾼다
- **THEN** 규칙은 모든 노드에 걸린다

#### Scenario: 매니페스트로 적용하기

- **GIVEN** 매니페스트에 `AlertRule` `vm-failed`(대상 `hook`)와 `NotificationTarget` `hook`이 함께 있다
- **WHEN** 매니페스트를 적용한다
- **THEN** `hook`을 먼저 만들고, `vm-failed`는 `/alert-rules`의 만들기·바꾸기와 같은 검사를 거쳐 spec과 레이블이 통째로 바뀐다

### Requirement: 규칙은 하나뿐인 이름과 리비전으로 지킨다

API는 이미 있는 이름의 규칙 만들기를 409 `name_taken`으로, id처럼 생긴 이름을 400으로, `If-Match`로 준 리비전이 지금과 다른 바꾸기와
지우기를 412 `revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 같은 이름

- **GIVEN** 규칙 `cpu-hot`이 있다
- **WHEN** 이름 `cpu-hot`으로 다시 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 낡은 리비전으로 지우기

- **WHEN** 지금 리비전이 9인 규칙에 `If-Match: 7`로 `DELETE /alert-rules/{key}`를 부른다
- **THEN** 412 `revision_mismatch`이고 규칙은 남는다

#### Scenario: 리비전 없이 지우기

- **WHEN** `If-Match` 없이 있는 규칙을 지운다
- **THEN** 204다

### Requirement: 쓰기는 규칙 이름을 감사 설명에 남긴다

API는 규칙을 만들고 바꾸고 지울 때 감사 설명에 `alert-rule create <이름>`, `alert-rule update <이름>`, `alert-rule delete <이름>`을 적어야
한다(SHALL).

#### Scenario: 만들기의 감사 설명

- **WHEN** 규칙 `cpu-hot`을 만든다
- **THEN** 감사 설명은 `alert-rule create cpu-hot`이다

### Requirement: 읽기는 평가 자리와 식 한 줄을 덧붙인다

API는 규칙 목록과 조회의 `status.evaluator`에 평가하는 자리(`node` 또는 `leader`)를, `status.expression`에 조건과 규칙의 지속 시간을 식
언어 한 줄로 채우고 이 두 칸을 저장하지 않아야 한다(SHALL).

#### Scenario: 트리와 단일 조건의 목록

- **GIVEN** CPU 90 초과 300초와 메모리 95 초과를 `all`로 묶은 규칙 `tree`와, CPU 90 초과인 규칙 `cpu`가 있다
- **WHEN** `GET /alert-rules`를 부른다
- **THEN** `tree`의 `status.evaluator`는 `node`, `status.expression`은 `node.cpu > 90 for 5m and node.mem_percent > 95`다
- **AND** `cpu`의 `status.expression`은 `node.cpu > 90`이다

#### Scenario: 저장된 레코드

- **WHEN** 저장소에서 같은 규칙을 읽는다
- **THEN** `status.expression`이 없다

#### Scenario: 만들기의 답

- **WHEN** `POST /alert-rules`가 201로 답한다
- **THEN** 답의 `status`에는 두 칸이 없다(목록과 조회에만 채운다)

#### Scenario: 규칙 하나 찾기

- **GIVEN** 레이블이 `{"team": "ops"}`인 규칙 `cpu-hot`이 있다
- **WHEN** `GET /alert-rules/cpu-hot`과 그 규칙의 id로 조회한다
- **THEN** 둘 다 같은 규칙이고, 없는 이름은 404다
- **AND** `GET /alert-rules?label=team=ops`는 그 레이블이 있는 규칙만 준다

#### Scenario: 대상 없는 규칙의 목록

- **WHEN** `targets`가 빈 규칙이 있을 때 `alert rule list`를 부른다
- **THEN** 대상 열은 `(screen only)`다(`alert rule get`은 규칙 하나를 JSON으로, `alert rule delete`는 규칙을 지우고 한 줄을 보인다)

### Requirement: node_metric은 노드가 자기 최신 표본으로 문턱을 견준다

노드는 조건 `node_metric`을 지난 평가 뒤에 새로 쌓인 자기 노드의 표본 가운데 마지막 것에서 읽은 지표(`cpu`, `mem_percent`, `fs_percent`, `disk_read`, `disk_write`, `net_rx`,
`net_tx`, `temp_max`, `net_errors`, `power_w`)가 `gt`이면 `value`보다 클 때, `lt`이면 작을 때 참으로 보고, 새 표본이나 값이 없거나 전체 용량이 0이면
모름으로 보아야 한다(SHALL).

#### Scenario: 사용률 계산

- **GIVEN** 표본의 CPU는 95, 메모리는 전체의 75 %를 쓰고 파일 시스템 값은 없다
- **WHEN** CPU 90 초과, 메모리 90 초과, 파일 시스템 조건을 본다
- **THEN** 차례로 참(값 95), 거짓(값 75), 모름이다

#### Scenario: 문턱과 같은 값

- **WHEN** 값이 90이고 조건이 `gt` 90이다
- **THEN** 거짓이다

### Requirement: vm_metric은 VM이 도는 노드가 켜진 VM의 표본으로 견준다

VM이 도는 노드는 조건 `vm_metric`을 `running`인 VM의 새 표본 가운데 마지막 것에서 읽은 지표(`cpu` vCPU 대비 %, `mem_rss` MiB, `disk_read`·`disk_write`·
`net_rx`·`net_tx` 바이트/초, `disk_read_iops`, `disk_write_iops`)로 `node_metric`과 같이 견주고, 새 표본이 없으면 모름으로 보아야 한다(SHALL).

#### Scenario: 메모리 RSS

- **GIVEN** VM 표본의 RSS가 2048 MiB이고 CPU 값은 없다
- **WHEN** `mem_rss` 조건과 `cpu` 조건을 본다
- **THEN** `mem_rss`는 값 2048로 견주고 `cpu`는 모름이다

#### Scenario: 마이그레이션 중인 VM

- **GIVEN** 하나짜리 `vm_metric` 규칙이 있고 VM의 단계가 `migrating`이다
- **WHEN** 노드가 규칙을 평가한다
- **THEN** 그 VM은 모름으로 보아 경보의 단계를 바꾸지 않는다

### Requirement: 조건 트리의 모양은 한도 안이다

API는 조건 트리(`all`, `any`, `not`)가 잎 16개, 깊이 4, JSON 16384바이트를 넘거나 `all`·`any`의 항이 2~16개가 아니거나 `not`의 항이 하나가
아니거나 `not` 바로 아래에 `not`이 있거나 지속 시간 없는 같은 종류 묶음이 겹치면 400으로 거절해야 한다(SHALL).

#### Scenario: 잎이 너무 많다

- **WHEN** `any`로 묶은 잎 16개와 잎 하나를 `all`로 묶는다
- **THEN** `a condition tree has at most 16 conditions, not 17`로 거절한다

#### Scenario: 항이 모자란 묶음

- **WHEN** 항이 하나인 `all`을 준다
- **THEN** `condition: all needs 2-16 conditions, not 1`로 거절한다

#### Scenario: 너무 깊은 트리

- **WHEN** `all` → `any` → `all` → `not` → 잎으로 다섯 단을 만든다
- **THEN** `condition.of[1].of[1].of[1].of[0]: the condition tree is nested too deeply: use at most 4 levels`로 거절한다

#### Scenario: 겹친 같은 종류 묶음

- **WHEN** `all` 안에 `all`을 넣는다
- **THEN** `condition.of[1]: all inside all: flatten it into the outer all`로 거절한다
- **AND** 안쪽 `all`에 `for_secs` 60이 있으면 받는다

### Requirement: 트리의 잎은 모두 같은 대상을 본다

API는 트리의 잎이 서로 다른 종류의 대상(노드, VM, 풀 등)을 보면 400으로 거절하고, `task_failed`와 `ha_recovery` 잎은 노드나 VM 대상에, 노드
잎은 `on: "host"`를 붙여 VM 대상에 맞는 것으로 보아야 한다(SHALL).

#### Scenario: 노드 지표와 VM 지표

- **WHEN** `node_metric`과 `vm_metric`을 묶는다
- **THEN** `condition.of[0] is about a node and condition.of[1] about a vm: one rule watches one kind of subject, split it into two rules`로 거절한다

#### Scenario: VM과 그 호스트

- **WHEN** `vm_metric`, `on: "host"`인 `node_metric`, `task_failed`를 묶는다
- **THEN** 받고, 대상은 VM이며 `status.evaluator`는 `node`다

#### Scenario: 노드 잎이 아닌 것의 host

- **WHEN** `vm_failed` 잎에 `on: "host"`를 준다
- **THEN** `condition.of[1]: on: host only works with node conditions, not vm_failed`로 거절한다

### Requirement: 한 트리는 한 자리에서 평가한다

API는 노드에서만 평가하는 잎(지표, 풀 사용률, `vm_failed`, `certificate_expiring`, `task_failed`, `ha_recovery`)과 리더에서만 평가하는 잎을
섞은 트리를 400으로 거절하고, 노드 잎이 있는 트리는 노드가, 그 밖의 트리는 리더가 평가하게 해야 한다(SHALL).

#### Scenario: 노드의 보안 업데이트 또는 재부팅

- **WHEN** 리더가 `os_security_updates`를 평가한다
- **THEN** 위트니스를 빼고 노드 조건이 맞는 노드별로 심각·중요·등급 미상 보안 업데이트가 있거나 재부팅이 필요하면 참이다
- **AND** 둘 다 있으면 설치 안내가 앞선다. 보고서가 없으면 거짓이다

#### Scenario: 공유 폴더별 사용량과 VM별 서비스 실패

- **WHEN** 리더가 `share_nearly_full`을 평가한다
- **THEN** 크기 제한과 사용량이 모두 보고된 공유 폴더마다 90%를 넘을 때만 참이다. 정확히 90%이면 거짓이다
- **AND** `share_failed`는 공유 폴더를 쓰는 VM 중 VM 이름 조건을 만족하는 대상에서 실행 상태가 `Running`이고 `failed_shares`가 비지 않았을 때 참이다. 세부 설명에는 실패한 연결의 공유 태그를 넣는다

#### Scenario: 내장 파일 시스템의 MDS 장애를 풀별로 판정

- **GIVEN** Ceph 기록의 `fs`와 이름이 같은 CephFS 풀에서 마운트 사용자가 `orbivisor-fs` 또는 뒤에 `-`와 u32로 읽히는 세대 번호가 붙은 이름이다
- **WHEN** 리더가 단독 조건이나 트리 잎을 평가한다
- **THEN** `fs_trouble`이 `NoActive`이면 `ceph_fs_down`만, `NoStandby`이면 `ceph_fs_no_standby`만 참이고 다른 상태는 둘 다 거짓이다
- **AND** 장애 설명에는 기록된 MDS 노드 이름을 넣는다. 일치하지 않는 풀은 대상에서 빼며 Ceph 기록이 없으면 대상이 없고 기록이나 풀 목록 읽기에 실패하면 판정을 건너뛴다

#### Scenario: 섞은 자리

- **WHEN** CPU `node_metric`과 `node_offline`을 묶는다
- **THEN** `condition.of[0] (cpu) is evaluated on each node and condition.of[1] (node_offline) on the leader; split them into two rules`로 거절한다

#### Scenario: 어느 자리에나 맞는 잎

- **WHEN** `bond_degraded`를 `node_metric`과, 또 `node_offline`과, 또 `node_link_down`과 묶는다
- **THEN** 차례로 노드, 리더, 리더가 평가한다(`hw_*` 잎도 어느 자리에나 맞는다)

### Requirement: 아무 일이 없을 때 참인 트리는 받지 않는다

API는 모든 잎이 거짓일 때 참이 되는 트리를 400으로 거절해야 한다(SHALL).

#### Scenario: 아님만 있는 트리

- **WHEN** 조건을 `not` 하나에 `node_offline`을 넣어 준다
- **THEN** `at least one condition must be a positive 'if ...' condition: this tree is true when nothing happens`로 거절한다

#### Scenario: 긍정 잎과 섞은 아님

- **WHEN** `node_metric`과 `not` 안의 `bond_degraded`를 `all`로 묶는다
- **THEN** 받는다

### Requirement: 따로 평가하는 조건은 트리에 넣지 않는다

API는 리더가 한 번 보내는 이벤트(`backup_job_failed`, `dr_run_failed`, `sdn_gateway_failover`, `ha_check_observed`), 용량 조건
(`ha_capacity_insufficient`, `capacity_runway`, `overcommit_exceeded`), `flow_denied`, GPU 조건(`gpu_*`)이 든 트리를 400으로 거절해야
한다(SHALL).

#### Scenario: 리더 이벤트

- **WHEN** `backup_verify_failed`와 `backup_job_failed`를 `any`로 묶는다
- **THEN** `condition.of[1]: backup_job_failed is an event the leader sends once; it cannot go in a condition tree, keep it as its own rule`로 거절한다

#### Scenario: 용량 조건

- **WHEN** 트리에 `capacity_runway`를 넣는다
- **THEN** `it cannot go in a condition tree, keep it as its own rule`로 끝나는 문구로 거절한다

### Requirement: 항의 시간 칸은 맞는 조건에만 받고 오류에 경로를 붙인다

API는 트리 항의 `for_secs`는 상태 잎과 묶음에 0~86400으로, `within_secs`는 이벤트 잎에 1~3600으로만 받고, 항의 검증에서 난 오류의
문구를 `condition.of[1].of[0]` 꼴의 경로로 시작해야 한다(SHALL).

#### Scenario: 이벤트 잎의 지속 시간

- **WHEN** 두 번째 항 `task_failed`에 `for_secs` 60을 준다
- **THEN** `condition.of[1]: task_failed is an event condition: for_secs must be 0`으로 거절한다

#### Scenario: 상태 잎의 창

- **WHEN** 두 번째 항 `vm_failed`에 `within_secs` 60을 준다
- **THEN** `condition.of[1]: within_secs only works with event conditions, not vm_failed`로 거절한다

#### Scenario: 안쪽 잎의 형식

- **WHEN** 두 번째 묶음의 두 번째 잎이 `percent` 101인 `pool_usage`다
- **THEN** `condition.of[1].of[1]: percent 101 is out of range: use 0-100`으로 거절한다

#### Scenario: JSON을 풀다 난 오류

- **WHEN** 두 번째 항 `node_offline`에 `for_secs` -1을 준다
- **THEN** 400이고 문구에 `for_secs`는 있지만 `condition.of[1]` 경로는 없다

### Requirement: 묶음은 모름을 거짓으로 새게 하지 않는다

평가하는 노드나 리더는 묶음을 참·거짓·모름의 3값 논리로 셈해 `all`은 거짓이 하나라도 있으면 거짓, `any`는 참이 하나라도 있으면 참, `not`은
모름을 모름으로 두고, 맨 위가 모름이면 경보의 단계를 바꾸지 않아야 한다(SHALL).

#### Scenario: 3값의 표

- **WHEN** 두 잎이 참과 모름이다
- **THEN** `all`은 모름, `any`는 참이다
- **AND** 거짓과 모름이면 `all`은 거짓, `any`는 모름이다

#### Scenario: 아님 아래의 모름

- **GIVEN** CPU 잎은 참이고 `not` 안의 메모리 잎은 값을 모른다
- **WHEN** 둘을 `all`로 묶어 평가한다
- **THEN** 모름이라 경보가 울리거나 풀리지 않는다

#### Scenario: 단일 조건은 그대로다

- **WHEN** 기본값인 칸을 적지 않은 `node_metric` 하나짜리 규칙을 읽어 다시 쓰고 평가한다
- **THEN** JSON이 바이트까지 같고(기본값을 적었으면 다시 쓸 때 그 칸이 빠진다), 결과의 값은 그 잎의 값이며 맞은 조건 목록은 비어 있다

#### Scenario: 오프라인·유지보수 노드의 링크 잎

- **GIVEN** 노드 `node-b`가 오프라인이거나 유지보수 중이다
- **WHEN** 리더가 `node_link_down`이나 `bond_degraded`가 든 트리를 평가한다
- **THEN** `node-b`의 그 잎은 거짓이 아니라 모름이다

### Requirement: 항의 지속 시간은 이어서 참인 시간만 잰다

평가하는 노드나 리더는 `for_secs`가 있는 항을 안쪽이 이어서 참인 시간이 그만큼 될 때만 참으로 보고, 안쪽이 거짓이면 타이머를 지우고
모름이면 타이머를 둔 채 모름으로 보며, 규칙의 조건이 바뀌면 타이머를 비워야 한다(SHALL).

#### Scenario: 모름을 지나는 타이머

- **GIVEN** `for_secs` 300인 CPU 잎이 0초에 참, 100초에 모름, 299초에 참이다
- **WHEN** 370초에 다시 참이다
- **THEN** 299초까지는 참이 아니고 370초에 참이며, 맞은 조건의 글은 `cpu 93.4 > 90 (for 6m 10s)`다

#### Scenario: 한 번의 거짓

- **WHEN** 이어 371초에 거짓, 372초에 참이 된다
- **THEN** 672초가 되어야 참이다

#### Scenario: 다시 시작

- **GIVEN** 타이머는 메모리에만 있다
- **WHEN** 노드가 다시 시작하거나 리더가 바뀐다
- **THEN** 지속 시간을 처음부터 다시 잰다

### Requirement: 이벤트 잎은 지난 창 안에 일어났으면 참이다

평가하는 노드는 트리의 `task_failed` 잎은 실패로 끝난 Task(`ops`가 있으면 그 종류만), `ha_recovery` 잎은 결과와 상관없이 끝난
`vm-ha-recover` Task를, 그 노드가 맡아 끝낸 대상의 것(대상이 VM이면 그 VM의 것)으로 찾아 `within_secs`(기본 300) 안에 있으면 참, 없으면 거짓으로 보아야 한다(SHALL).

#### Scenario: 창의 끝

- **GIVEN** `within_secs`가 600이다
- **WHEN** 실패한 Task가 꼭 600초 전에 끝났다
- **THEN** 참이고 맞은 조건의 글은 `task_failed: 10m ago`다
- **AND** 600.001초 전이면 거짓이다

#### Scenario: Task 종류 거르기

- **GIVEN** `task_failed`의 `ops`가 `["vm-start"]`다
- **WHEN** 실패한 Task가 `vm-stop`뿐이다
- **THEN** 거짓이다

### Requirement: 트리의 결과에는 맞은 조건을 붙인다

평가하는 노드나 리더는 트리가 참일 때 참인 가지의 잎과 `not`마다 경로, 한 줄 글, 값을 맞은 조건으로 모아 8개까지, 글은 120바이트까지
남겨야 한다(SHALL).

#### Scenario: 참인 가지만

- **GIVEN** CPU 96이 90을 넘고 `any` 안의 메모리 91이 80을 넘지만 같은 `any`의 링크는 정상이다
- **WHEN** 60초 지속 시간이 지나 트리가 참이 된다
- **THEN** 맞은 조건은 `cpu 96 > 90 (for 1m 1s)`와 `mem_percent 91 > 80` 둘이고 첫째의 경로는 `condition.of[0]`이다

#### Scenario: 아님의 글

- **WHEN** `not` 안의 메모리 조건이 거짓이라 `not`이 참이다
- **THEN** 맞은 조건의 글은 `not node.mem_percent > 1`이다

#### Scenario: 너무 많거나 긴 것

- **WHEN** 잎 16개가 모두 참이거나 글이 120바이트를 넘는다
- **THEN** 앞의 8개만 남고, 긴 글은 `…`로 끝나게 자른다

#### Scenario: 노드 하나로 접는 링크 잎

- **GIVEN** 온라인 노드 `node-a`의 업링크 `eno1`과 `eno2`가 끊겼다
- **WHEN** `node_link_down`이 든 트리를 평가한다
- **THEN** `node-a` 하나가 대상이고 그 잎은 참이며, 맞은 조건의 글에 `eno1 down, eno2 down`이 있다

### Requirement: CLI는 조건 하나나 식이나 파일로 규칙을 만들고 고친다

CLI는 `alert rule create`에서 조건 인자 하나, `--when` 식, `-f` 파일 가운데 하나로 spec을 만들고(대상이 없으면 빈 `targets`, 심각도의 기본
`warning`은 조건 인자와 `--when`에만), `alert rule set`에서 읽은 spec에 준 것만 바꿔 읽은 리비전으로 쓰되 `revision_mismatch`면 세 번까지 다시 읽어 써야 한다(SHALL).

#### Scenario: 메타데이터 서버 조건의 인자

- **WHEN** CLI에서 `ceph_fs_down`이나 `ceph_fs_no_standby`를 조건으로 준다
- **THEN** 문턱값 없이 해당 종류의 조건을 만든다. CLI는 `--node`를 주면 `nodes`를 요청에 넣고 서버는 풀 조건의 노드 지정을 거절한다

#### Scenario: 조건 인자

- **WHEN** `alert rule create cpu-hot --node-metric cpu --gt 90 --for 5m --target ops --severity critical`을 부른다
- **THEN** 본문은 `node_metric` `cpu` `gt` 90, `for_secs` 300, `severity` `critical`, `targets` `["ops"]`다

#### Scenario: 부하 분산기 조건을 이름으로 지정한다

- **WHEN** `alert rule create empty --condition sdn_lb_no_members --for 30s`를 부른다
- **THEN** `condition`은 `{"kind":"sdn_lb_no_members"}`이고 `for_secs`는 30, `severity`는 `warning`, `targets`는 `[]`다
- **AND** `alert rule set empty --condition sdn_lb_autoscale_max --for 0`은 `kind`를 `sdn_lb_autoscale_max`로 바꾸고 지속 시간을 0으로 보낸다

#### Scenario: 지속 시간을 두 곳에

- **WHEN** `--when 'node.cpu > 90 for 2m' --for 1m`을 준다
- **THEN** `give the duration once`로 시작하는 오류로 끝나고 아무것도 보내지 않는다

#### Scenario: 문턱만 바꾸기

- **WHEN** 지표 규칙에 `alert rule set cpu-hot --gt 1000 --disable --all-nodes`를 부른다
- **THEN** 문턱과 `enabled`만 바뀌고 `nodes`가 빠지며 레이블은 그대로다
- **AND** `node_offline` 규칙에 `--lt 3`만 주면 오류다

#### Scenario: 식으로 바꾸기

- **GIVEN** 지속 시간 60초인 `node_offline` 규칙이 있다
- **WHEN** `alert rule set x --when 'node.cpu > 90'`을 부른다
- **THEN** 조건이 통째로 바뀌고 `for_secs`는 0이다

#### Scenario: 심각도 없는 파일

- **GIVEN** `severity`가 없는 spec 파일 `rule.yaml`이 있다
- **WHEN** `alert rule create x -f rule.yaml`을 `--severity` 없이 부른다
- **THEN** CLI는 `severity`를 채우지 않고 보내고 서버가 400으로 거절한다

#### Scenario: 조건에 맞지 않는 인자

- **WHEN** `alert rule create x --vm-failed --gt 5`나 `alert rule create x --node-offline --days 7`을 부른다
- **THEN** `--gt and --lt go with --node-metric or --vm-metric`, `--days goes with --condition capacity_runway or sdn_lb_certificate_expiring` 오류로 끝나고 보내지 않는다

#### Scenario: 조건 인자로 바꾸면 지속 시간이 남는다

- **GIVEN** `for_secs`가 300인 규칙 `x`가 있다
- **WHEN** `alert rule set x --task-failed`를 `--for` 없이 부른다
- **THEN** 본문의 `for_secs`는 300 그대로라 서버가 400으로 거절하고, `--for 0`을 함께 주면 받는다

### Requirement: 웹 규칙 표는 규칙을 묶어 보이고 권한이 있을 때만 고치게 한다

웹 규칙 탭은 규칙마다 조건의 글(트리는 이름과 식), 평가 자리, 상태, 심각도, 알림 대상을 보는 것마다 묶은 표로 보이고 이름·조건·대상으로 찾고
상태·심각도로 거르게 하며, 만들기·고치기·비슷하게 만들기·지우기와 켬/끔 스위치는 `alert.manage`가 있을 때만 내놓아야 한다(SHALL).

#### Scenario: 묶음과 표시

- **GIVEN** 노드 규칙 여덟(켜진 것 다섯)과 꺼져 있고 `targets`가 빈 풀 규칙 `pool-full`이 있다
- **WHEN** `/alerts?tab=rules`를 연다
- **THEN** 노드 묶음은 펼쳐지고, 켜진 규칙이 없는 스토리지·백업 묶음은 접혀 있다
- **AND** 펼친 `pool-full` 줄의 대상 칸에는 화면에만 울린다는 표시가 있다

#### Scenario: 읽기 권한만 있는 사용자

- **GIVEN** 루트에 `alert.read`는 있고 `alert.manage`는 없는 사용자다
- **WHEN** 규칙 탭을 연다
- **THEN** 규칙의 조건·지속 시간·심각도·대상은 보이고 만들기·고치기 단추와 스위치는 없다

#### Scenario: 고치기와 지우기

- **GIVEN** 리비전 7인 규칙 `cpu-hot`이 있다
- **WHEN** 문턱을 95로 고쳐 저장하고, 이어서 지우기를 확인 창에서 누른다
- **THEN** `PUT`과 `DELETE`가 `If-Match: 7`로 가고, `PUT`의 본문은 읽은 레이블과 문턱만 바뀐 spec이며, 이름은 고칠 수 없다

#### Scenario: 비슷하게 만들기

- **WHEN** `cpu-hot`의 "비슷하게 만들기"로 저장한다
- **THEN** 이름 `cpu-hot-2`와 같은 spec을 레이블 없이 `POST /alert-rules`로 보낸다

### Requirement: 웹의 켬/끔 스위치는 읽은 리비전으로 켬만 바꾼다

웹 규칙 표의 스위치는 읽은 리비전을 `If-Match`로 붙여 `enabled`만 바꾼 규칙 전체를 `PUT`으로 보내고 되돌리기를 내놓으며, 실패하면 목록을 다시
읽고 까닭을 보여야 한다(SHALL).

#### Scenario: 끄고 되돌리기

- **GIVEN** 리비전 7인 켜진 규칙 `cpu-hot`이 있다
- **WHEN** 스위치를 끄고, 서버가 리비전 8로 답한 뒤 되돌리기를 누른다
- **THEN** 첫 `PUT`은 `If-Match: 7`에 `enabled` false, 둘째는 `If-Match: 8`에 `enabled` true이고 나머지 spec과 레이블은 그대로다

#### Scenario: 다른 곳에서 먼저 바뀜

- **WHEN** 스위치의 `PUT`이 412 `revision_mismatch`로 끝난다
- **THEN** 목록을 다시 읽고 다른 곳에서 바뀌었으니 다시 누르라고 알리며, 다시 누르면 새로 읽은 리비전으로 보낸다

#### Scenario: 지워진 알림 대상

- **WHEN** 스위치의 `PUT`이 400 `notification target "ops-mail" not found`로 끝난다
- **THEN** 없어진 대상 `ops-mail`을 적은 알림과 그 규칙을 고치는 단추가 보인다

### Requirement: Terraform은 조건을 서버의 JSON 모양 그대로 싣는다

Terraform 공급자의 `orbivisor_alert_rule`은 `condition`, `severity`, `targets`를 꼭 받고 `for_secs`, `repeat_secs`, `send_resolved`, `nodes`, `vms`,
`enabled`를 골라 받아 매니페스트 종류 `AlertRule`의 spec으로 보내며, `condition`은 하나짜리와 트리를 서버의 JSON 모양 그대로 받아야
한다(SHALL).

#### Scenario: 트리 규칙

- **WHEN** `condition`에 `kind = "all"`과 `of` 목록을 적는다
- **THEN** 그 모양 그대로 `AlertRule` 매니페스트의 `condition`이 된다

### Requirement: 새 네트워크 조건은 트리 안에서도 공통 기능을 요구한다

API는 규칙 생성·변경에서 인증서 만료, 서버 오류, 노드 간 암호화 실패, 포트 미러링 실패, BGP·EVPN 단절 조건에 필요한 기능을 하위 조건까지 검사해야 한다(SHALL).

#### Scenario: 혼합 판에서 한 조건의 기능이 빠진다

- **WHEN** `sdn_lb_certificate_expiring`·`sdn_lb_server_errors`·`wire_encryption_failed`·`port_mirror_failed`·`router_bgp_down`·`evpn_down` 가운데 하나를 단독 또는 트리 안에 넣는다
- **THEN** 각각 `lb-tls`·`lb-proxy`·`wire-encryption`·`port-mirror`·`router-bgp`·`evpn-zone`을 확인하고 빠지면 409 `cluster_upgrading`으로 막는다
- **AND** 인증서 만료 일수는 1~365, 서버 오류 비율은 1~100 범위만 허용한다. CLI에서 `--days`는 용량 소진·부하 분산 인증서 조건에, `--percent`는 `sdn_lb_server_errors`에 쓴다. 부하 분산기 두 조건과 나머지 노드 조건은 대상 종류가 다르다

### Requirement: USB와 되읽기 조건의 공통 지원 확인

규칙을 쓸 때 USB 미연결에는 `usb-redirect`를, VM 되읽기에는 `memory-reclaim`을 요구하고 조합의 잎까지 검사해야 한다(SHALL).

#### Scenario: 한 노드에서만 빠진 기능

- **WHEN** 노드 하나가 조건에 필요한 기능을 알리지 않고 조건을 다른 잎과 `any`로 묶는다
- **THEN** 단독과 마찬가지로 409 `cluster_upgrading`이다

### Requirement: FC 포트 조건을 노드 단위로 판정한다

API는 FC 포트 조건을 쓸 때 구성원의 `fc-san` 지원을 확인하고, 평가 시 노드 이름 필터에 맞는 FC 장치 보유 노드의 끊긴 포트를 하나로 묶어야 한다(SHALL).

#### Scenario: 연결됐던 포트와 처음부터 연결되지 않은 포트

- **WHEN** 유지보수 중이 아닌 노드에서 `seen_online`인 포트가 더는 `Online`이 아니다
- **THEN** `node_fc_port_down`은 그 노드에 참이며 끊긴 포트의 WWPN을 알린다. 한 번도 연결하지 않은 포트는 세지 않는다
- **AND** 유지보수 중이면 해당 노드의 결과는 거짓이고, FC 목록이 없거나 비면 대상에서 빠진다. 트리 안에서도 같은 판정 함수를 사용한다

### Requirement: 웹에서 이중화 경보의 VM 선택을 유지한다

웹은 단일 FT 경보를 편집할 때 VM 필터를 다시 전송하고 노드 선택을 제공하지 않아야 한다(SHALL).

#### Scenario: VM 이름 패턴을 저장한다

- **WHEN** `ft_unprotected`, `ft_failover`, `ft_seed_failed` 각각에 저장된 `vms: ["db*"]`를 폼으로 바꿔 다시 저장할 사양을 만든다
- **THEN** 세 사양의 VM 목록은 모두 `["db*"]`이고 노드 필터는 쓰지 않는다

### Requirement: 영역별로 인증서와 토큰의 마지막 만료를 따로 본다

리더는 `realm_credential_expiring` 조건을 각 영역(`realm`)의 SAML 서명 인증서와 SCIM 토큰에 따로 적용하고 적어도 한 종류의 마지막 자격이 기준 시각 안에 만료되면 그 영역을 경보 대상으로 판정해야 한다(SHALL).

#### Scenario: 조건 저장

- **WHEN** 단일 조건이나 조건 트리의 잎에 영역 만료를 쓴다
- **THEN** `days`는 1~365일이다. 0과 366은 거절하고 모든 노드가 `saml-scim`을 알리기 전에는 유효한 조건도 409 `cluster_upgrading`으로 거절한다

#### Scenario: 인증서와 토큰이 함께 있는 영역

- **WHEN** 각 종류에서 읽을 수 있는 마지막 만료 시각을 현재 시각에 `days × 86400`초를 더한 값과 비교한다
- **THEN** 경계와 같은 시각도 포함한다. 현재 시각 이하면 이미 만료됐다고 표시하고 두 종류가 모두 걸리면 설명을 한데 모은다
- **AND** 둘 다 만료 시각을 얻을 수 없는 영역은 건너뛴다. 정상 평가 결과에서 빠진 영역의 기존 활성 경보는 정리한다. 영역 목록을 읽지 못하면 이번 평가 결과를 만들지 않는다

#### Scenario: 교체 중인 토큰

- **GIVEN** 한 영역의 토큰 두 개가 각각 5일과 300일 뒤에 만료되고 임박한 인증서 만료가 없다
- **WHEN** `days`를 생략해 30일로 평가한다
- **THEN** 가장 늦은 만료가 300일 뒤이므로 울리지 않는다. 토큰 하나만 남고 5일 1시간 뒤 만료하면 남은 일수는 5일로 표시한다
- **AND** 웹에서 `realm` 대상 경보의 링크는 `/settings/realms`로 간다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 규칙은 루트 권한으로 읽고 쓴다 | `crates/orbivisor-api/src/authz_routes.rs`, `crates/orbivisor-types/src/authz.rs::kind_privilege`, `crates/orbivisor-api/src/alerts/mod.rs::create_alert_rule` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user`, `crates/orbivisor-types/src/authz.rs::builtin_roles_nest` | 시험 |
| 모든 노드가 규칙을 풀 수 있을 때만 저장한다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule`, `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/alert.rs::is_exec_watch` `crates/orbivisor-types/src/alert.rs::is_ca_lock` `crates/orbivisor-types/src/alert.rs::is_sealed_secrets` `crates/orbivisor-types/src/alert.rs::is_audit_hardening` `crates/orbivisor-types/src/alert.rs::is_ft` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::rollback_features` `crates/orbivisor-types/src/alert.rs::is_san_connect` `crates/orbivisor-types/src/alert.rs::is_sdn` `crates/orbivisor-types/src/alert.rs::is_lb_metrics` `crates/orbivisor-types/src/alert.rs::is_ceph_fs` `crates/orbivisor-types/src/alert.rs::is_share` `crates/orbivisor-types/src/alert.rs::is_os_patching` | `crates/orbivisor-api/tests/alerts.rs::writes_wait_for_every_node_to_know_notifications`, `crates/orbivisor-api/tests/alerts.rs::condition_trees_wait_for_rule_builder`, `crates/orbivisor-api/tests/alerts.rs::suspicion_rules_wait_for_backup_suspicion`, `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety`, `crates/orbivisor-api/tests/alerts.rs::screen_only_rules_fire_on_screen_and_send_nothing` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisor-types/src/alert.rs::ceph_fs_conditions` `crates/orbivisor-types/src/alert.rs::share_conditions` `crates/orbivisor-types/src/alert.rs::os_security_updates_condition` | 시험 |
| 규칙의 칸은 정한 꼴과 범위 안이다 | `crates/orbivisor-types/src/alert.rs::validate`, `crates/orbivisor-types/src/alert.rs::AlertRuleSpec` | `crates/orbivisor-types/src/alert.rs::validates_rules`, `crates/orbivisor-api/tests/alerts.rs::rules_are_validated` | 시험 |
| 알림 대상은 겹치지 않는 있는 이름 열여섯까지다 | `crates/orbivisor-types/src/alert.rs::validate`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-types/src/alert.rs::validates_rules`, `crates/orbivisor-api/tests/alerts.rs::rules_are_validated`, `crates/orbivisor-api/tests/alerts.rs::targets_are_admin_only_and_never_show_secrets` | 시험 |
| 노드·VM 거르기는 뜻이 있는 조건에만 받는다 | `crates/orbivisor-types/src/alert.rs::validate`, `crates/orbivisor-types/src/alert.rs::forbids_nodes` `crates/orbivisor-types/src/alert.rs::about_vms` `crates/orbivisor-types/src/alert.rs::is_ft` `crates/orbivisor-types/src/alert.rs` `web/src/alerts/rules.ts::takesNodes` | `crates/orbivisor-types/src/alert.rs::validates_rules`, `crates/orbivisor-types/src/alert/tree.rs::filters_on_trees` `crates/orbivisor-types/src/alert.rs::ft_conditions` `crates/orbivisor-types/src/alert.rs::sdn_conditions` `crates/orbivisor-types/src/alert.rs::s3_conditions` `crates/orbivisor-types/src/alert.rs::bucket_conditions` | 시험 |
| 바꾸기는 spec과 레이블을 통째로 바꾼다 | `crates/orbivisor-api/src/alerts/mod.rs::update_alert_rule`, `crates/orbivisor-api/src/resources.rs::UpdateRequest`, `crates/orbivisor-api/src/declarative/kinds/alert_rule.rs::AlertRuleAdapter` | — | 코드 |
| 규칙은 하나뿐인 이름과 리비전으로 지킨다 | `crates/orbivisor-api/src/alerts/mod.rs::create_alert_rule`, `crates/orbivisor-api/src/alerts/mod.rs::delete_alert_rule`, `crates/orbivisor-api/src/resources.rs::check_name`, `crates/orbivisor-api/src/resources.rs::if_match`, `crates/orbivisor-cluster/src/types.rs::Rejection`, `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 쓰기는 규칙 이름을 감사 설명에 남긴다 | `crates/orbivisor-api/src/alerts/mod.rs::create_alert_rule`, `crates/orbivisor-api/src/alerts/mod.rs::update_alert_rule`, `crates/orbivisor-api/src/alerts/mod.rs::delete_alert_rule` | — | 코드 |
| 읽기는 평가 자리와 식 한 줄을 덧붙인다 | `crates/orbivisor-api/src/resources.rs::list_alert_rules`, `crates/orbivisor-types/src/alert.rs::describe`, `crates/orbivisor-api/src/resources.rs::LabelFilter`, `crates/orbivisorctl/src/alerts.rs::rule_row`, `crates/orbivisorctl/src/alerts.rs::alert` | `crates/orbivisor-api/tests/alerts.rs::condition_trees_wait_for_rule_builder` | 시험 |
| node_metric은 노드가 자기 최신 표본으로 문턱을 견준다 | `crates/orbivisor-types/src/alert.rs::observe_node`, `crates/orbivisor-api/src/alerts/engine.rs::observe`, `crates/orbivisor-api/src/alerts/engine.rs::latest_node` | `crates/orbivisor-types/src/alert.rs::reads_metrics_from_samples` | 시험 |
| vm_metric은 VM이 도는 노드가 켜진 VM의 표본으로 견준다 | `crates/orbivisor-types/src/alert.rs::observe_vm`, `crates/orbivisor-api/src/alerts/engine.rs::observe`, `crates/orbivisor-api/src/alerts/trees.rs::vm_leaf`, `crates/orbivisor-api/src/alerts/engine.rs::latest_vm` | `crates/orbivisor-types/src/alert.rs::reads_metrics_from_samples` | 시험 |
| 조건 트리의 모양은 한도 안이다 | `crates/orbivisor-types/src/alert/tree.rs::shape`, `crates/orbivisor-types/src/alert/tree.rs::validate` | `crates/orbivisor-types/src/alert/tree.rs::limits` | 시험 |
| 트리의 잎은 모두 같은 대상을 본다 | `crates/orbivisor-types/src/alert/tree.rs::leaf_subjects`, `crates/orbivisor-types/src/alert/tree.rs::validate` | `crates/orbivisor-types/src/alert/tree.rs::subjects_evaluators_and_positive_leaves` | 시험 |
| 한 트리는 한 자리에서 평가한다 | `crates/orbivisor-types/src/alert/tree.rs::locality`, `crates/orbivisor-types/src/alert/tree.rs::evaluator` `crates/orbivisor-api/src/alerts/engine.rs::ceph_fs_findings` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-types/src/ceph.rs::is_fs_client_id` `crates/orbivisor-api/src/alerts/engine.rs::share_full_findings` `crates/orbivisor-api/src/alerts/engine.rs::share_failed_findings` `crates/orbivisor-api/src/alerts/engine.rs::os_patch_findings` `crates/orbivisor-api/src/alerts/mod.rs::subject_owner` | `crates/orbivisor-types/src/alert/tree.rs::subjects_evaluators_and_positive_leaves` `crates/orbivisor-api/tests/alerts.rs::a_file_system_without_metadata_servers_raises_alerts` `crates/orbivisor-api/tests/alerts.rs::shared_folders_raise_alerts` `crates/orbivisor-api/tests/alerts.rs::security_updates_to_install_raise_an_alert` | 시험 |
| 아무 일이 없을 때 참인 트리는 받지 않는다 | `crates/orbivisor-types/src/alert/tree.rs::true_when_nothing` | `crates/orbivisor-types/src/alert/tree.rs::subjects_evaluators_and_positive_leaves` | 시험 |
| 따로 평가하는 조건은 트리에 넣지 않는다 | `crates/orbivisor-types/src/alert/tree.rs::shape` | `crates/orbivisor-types/src/alert/tree.rs::leader_events_stay_out_of_trees`, `crates/orbivisor-types/src/alert.rs::capacity_conditions` | 시험 |
| 항의 시간 칸은 맞는 조건에만 받고 오류에 경로를 붙인다 | `crates/orbivisor-types/src/alert/tree.rs::shape`, `crates/orbivisor-types/src/alert.rs::AlertRuleError` | `crates/orbivisor-types/src/alert/tree.rs::leaf_errors_carry_paths` | 시험 |
| 묶음은 모름을 거짓으로 새게 하지 않는다 | `crates/orbivisor-types/src/alert/tree.rs::evaluate`, `crates/orbivisor-types/src/alert/tree.rs::observation`, `crates/orbivisor-api/src/alerts/trees.rs::link_leaf` | `crates/orbivisor-types/src/alert/tree.rs::kleene_tables`, `crates/orbivisor-types/src/alert/tree.rs::single_condition_rules_are_byte_identical` | 시험 |
| 항의 지속 시간은 이어서 참인 시간만 잰다 | `crates/orbivisor-types/src/alert/tree.rs::hold`, `crates/orbivisor-api/src/alerts/trees.rs::timers_for` | `crates/orbivisor-types/src/alert/tree.rs::leaf_timers_survive_unknown_and_reset_on_false`, `crates/orbivisor-api/src/alerts/trees.rs::timers_reset_when_the_condition_changes` | 시험 |
| 이벤트 잎은 지난 창 안에 일어났으면 참이다 | `crates/orbivisor-api/src/alerts/trees.rs::last_event`, `crates/orbivisor-types/src/alert/tree.rs::within_ms` | `crates/orbivisor-types/src/alert/tree.rs::event_leaves_use_within`, `crates/orbivisor-api/src/alerts/trees.rs::node_trees_skip_maintenance_and_read_recent_tasks` | 시험 |
| 트리의 결과에는 맞은 조건을 붙인다 | `crates/orbivisor-types/src/alert/tree.rs::evaluate`, `crates/orbivisor-types/src/alert/tree.rs::leaf_text`, `crates/orbivisor-api/src/alerts/trees.rs::link_leaf` | `crates/orbivisor-types/src/alert/tree.rs::matched_is_bounded`, `crates/orbivisor-api/tests/alerts.rs::a_node_tree_rule_fires_with_condition_and_matched` | 시험 |
| CLI는 조건 하나나 식이나 파일로 규칙을 만들고 고친다 | `crates/orbivisorctl/src/alerts.rs::rule_create_body`, `crates/orbivisorctl/src/alerts.rs::rule_set_spec`, `crates/orbivisorctl/src/alerts.rs::put_rule` `crates/orbivisorctl/src/alerts.rs::parse_sdn_condition` `crates/orbivisorctl/src/alerts.rs::single` `crates/orbivisorctl/src/alerts.rs` `crates/orbivisorctl/src/alerts.rs::apply` `crates/orbivisor-types/src/alert.rs::forbids_nodes` `crates/orbivisor-types/src/alert.rs::validate` | `crates/orbivisorctl/src/alerts.rs::rule_arguments_become_the_spec`, `crates/orbivisorctl/src/alerts.rs::rule_set_edits_the_spec_and_retries_a_stale_revision`, `crates/orbivisorctl/src/alerts.rs::when_expressions_become_condition_trees`, `crates/orbivisorctl/src/alerts.rs::rule_files_are_whole_specs` | 시험 |
| 웹 규칙 표는 규칙을 묶어 보이고 권한이 있을 때만 고치게 한다 | `web/src/alerts/AlertRulesTab.tsx`, `web/src/alerts/RuleForm.tsx` | `web/src/alerts/AlertsPage.test.tsx`, `web/src/alerts/create/RuleComposer.test.tsx` | 시험 |
| 웹의 켬/끔 스위치는 읽은 리비전으로 켬만 바꾼다 | `web/src/alerts/AlertRulesTab.tsx` | `web/src/alerts/AlertsPage.test.tsx` | 시험 |
| Terraform은 조건을 서버의 JSON 모양 그대로 싣는다 | `terraform/internal/resources/kinds.go`, `crates/orbivisor-api/src/declarative/kinds/alert_rule.rs::AlertRuleAdapter` | — | 코드 |
| 새 네트워크 조건은 트리 안에서도 공통 기능을 요구한다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_lb_proxy` `crates/orbivisor-types/src/alert.rs::is_lb_tls` `crates/orbivisor-types/src/alert.rs::is_wire_encryption` `crates/orbivisor-types/src/alert.rs::is_port_mirror` `crates/orbivisor-types/src/alert.rs::is_router_bgp` `crates/orbivisor-types/src/alert.rs::is_evpn` `crates/orbivisorctl/src/alerts.rs::single` | `crates/orbivisor-types/src/alert.rs::sdn_conditions` `crates/orbivisorctl/src/alerts.rs::rule_arguments_become_the_spec` | 시험 |
| USB와 되읽기 조건의 공통 지원 확인 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_memory_reclaim` | — | 코드 |
| FC 포트 조건을 노드 단위로 판정한다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::AlertCondition::is_fc` `crates/orbivisor-types/src/node.rs::is_lost` `crates/orbivisor-api/src/alerts/engine.rs::fc_port_findings` `crates/orbivisor-api/src/alerts/trees.rs::from_bools` | `crates/orbivisor-api/tests/alerts.rs::a_lost_fc_link_raises_node_fc_port_down` | 시험 |
| 웹에서 이중화 경보의 VM 선택을 유지한다 | `web/src/alerts/rules.ts::isFt` `web/src/alerts/rules.ts::takesNodes` `web/src/alerts/rules.ts::filtersOf` `web/src/alerts/rules.ts::ruleSpecOf` | `web/src/alerts/rules.test.ts` | 시험 |
| 영역별로 인증서와 토큰의 마지막 만료를 따로 본다 | `crates/orbivisor-types/src/alert.rs::validate_leaf` `crates/orbivisor-types/src/alert.rs::is_realm_credential` `web/src/tasks/target.ts::alertHref` `crates/orbivisor-api/src/alerts/engine.rs::realm_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` | `crates/orbivisor-api/tests/alerts.rs::expiring_realm_credentials_raise_alerts` `crates/orbivisor-types/src/alert.rs::realm_credential_condition` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — S3 네 조건의 노드 필터와 대상 종류를 대조했다. 조건을 조합한 실서버 저장은 제외했다.

- **439f0bb0 대조** — 세 조건은 리더가 평가한다. 공유 폴더 사용량은 해당 폴더, 서비스 종료는 VM, OS 보안 업데이트는 노드가 대상이다. 장애가 있는 실제 서비스와 각 배포판의 패키지 상태는 모의 입력으로만 대조했다.

- **419a61f6 대조** — 경보 시험은 활성 MDS 없음과 대기 MDS 없음의 전환 및 외부 풀 제외를 본다. 이름과 사용자 두 조건의 개별 경계와 트리에서의 기능 거절은 코드에서 확인했다.

- **369fe894 대조** — 시험에서 토큰이 없을 때, 단독일 때와 교체할 때를 구분한다. 인증서와 토큰을 함께 평가하는 경우, 초 단위 경계와 목록 조회 실패, 웹 링크는 코드로 대조했다. [추가 API 시험](../../reviews/369fe894/reproduction.md#q-2025)에서 단일 조건과 OR 조건 모두 1·365일은 201, 0·366일은 400이었다.

- **계보**: `docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md`(계획 60)가 규칙의 칸·조건·권한과 리더·노드 평가를
  정했다. `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` 3~5절(계획 82)이 조건 트리, 3값 논리와 기능 `rule-builder`를
  더했다. 계획 79가 대상 없는 규칙을, 계획 85가 규칙 표의 틀을 더했다. 조건 종류와 그 기능 검사를 더한
  계획의 번호는 `crates/orbivisor-types/src/alert.rs`와 `crates/orbivisor-api/src/alerts/mod.rs`의 주석에 있다. 2026-12-26에 식 언어·미리
  보기·웹 작성기를 `alert-rule-builder`로 나눴다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "JSON 모양" — 규칙의 `for_secs`와 맨 위 항의 것을 둘 다 주면 400이라고 한다 — 맨 위 조건은 항이 아니라, 칸이 있는
    조건과 묶음의 맨 위 `for_secs`는 규칙의 것이 없어도 400이고, 칸이 없는 조건은 남은 의문의 첫 줄처럼 버린다
    (`crates/orbivisor-types/src/alert.rs::AlertCondition`).
  - `docs/guide/cluster.md` "칸" — `--node`는 `backup-job-failed`과 대상이 노드가 아닌 SDN 조건에 쓰지 못한다고 적는다 — 백업 저장소·의심
    백업·적용 묶음·DR·복구 시험·인증서 갱신·`pool_lock_host_conflict`·`pool_path_down`도 거절한다(`crates/orbivisor-types/src/alert.rs::forbids_nodes`).
  - `docs/guide/declarative.md` — `apply_set_drift`와 인증서 조건이 CLI 경보 규칙 명령과 웹 폼에 없다고 한다 — CLI는 `--when 'apply_set_drift'`와
    `-f`로, 웹은 조건 카드와 식으로 만들 수 있다(`crates/orbivisor-types/src/alert/expr.rs::generic`, `web/src/rules/tree.ts::TREE_KINDS`).
  - `docs/guide/cluster.md` "평가 자리 하나" — 트리에 넣지 못하는 조건으로 리더 이벤트 넷과 용량 둘만 든다 — `overcommit_exceeded`와 `flow_denied`도
    거절한다(`crates/orbivisor-types/src/alert/tree.rs::shape`).
  - `docs/guide/cluster.md` "한도" — 오류의 예로 `value must be finite`를 든다 — 문구는 `the threshold must be a finite number`다
    (`crates/orbivisor-types/src/alert.rs::AlertRuleError`).
  - `crates/orbivisor-types/src/alert.rs::validate`의 주석 — 대상·노드·VM이 있는지는 API가 본다고 한다 — API는 알림 대상만 보고 `nodes`·`vms`에 없는
    이름이 있어도 받는다(`crates/orbivisor-api/src/alerts/mod.rs::check_rule`).
  - `docs/guide/cluster.md` "알림"의 첫 단락 — 옛 노드가 섞이면 규칙의 지우기도 409라고 한다 — 지우기는 기능을 보지 않는다
    (`crates/orbivisor-api/src/alerts/mod.rs::delete_alert_rule`). 대장 `D-1060`.
  - 대장에 이미 있는 것: `D-9`(오버커밋 조건의 기능 검사), `D-558`(트리 규칙 알림의 `detail`).
- **시험이 없는 시나리오**:
  - `pool_path_down`의 단독·트리 저장 거절은 코드로 확인했다.
  - 부하 분산기 조건의 바꾸기·롤백과 CLI 요청 본문은 코드로 확인했다. 임시 API 시험에서 `lb-metrics`만 뺀 노드를 추가하면 `sdn_lb_no_members` 단독과 두 조건의 `any` 등록은 모두 409였다. `rolling_upgrade_from_the_previous_build`는 앞 판에 `lb-metrics`가 없고 업그레이드가 끝나지 않은 경우에만 단독 조건 두 개의 생성 거절을 확인한다. `sdn_conditions`는 두 조건의 대상과 거르기 오류를 확인하고 HTTP 응답은 직접 보지 않는다.
  - 규칙은 루트 권한으로 읽고 쓴다 — 쓰기의 403(역할에 권한이 없음만 시험한다).
  - 모든 노드가 규칙을 풀 수 있을 때만 저장한다 — "트리 안의 하드웨어 잎", 바꾸기(`PUT`)의 거절.
  - 알림 대상은 겹치지 않는 있는 이름 열여섯까지다 — "없는 대상"의 문구.
  - 규칙의 칸은 정한 꼴과 범위 안이다 — "꼭 있어야 하는 칸".
  - 노드·VM 거르기는 뜻이 있는 조건에만 받는다 — "클러스터에 없는 노드 이름".
  - 읽기는 평가 자리와 식 한 줄을 덧붙인다 — "만들기의 답", "규칙 하나 찾기", "대상 없는 규칙의 목록".
  - node_metric은 노드가 자기 최신 표본으로 문턱을 견준다 — "문턱과 같은 값".
  - vm_metric은 VM이 도는 노드가 켜진 VM의 표본으로 견준다 — "마이그레이션 중인 VM".
  - 따로 평가하는 조건은 트리에 넣지 않는다 — `flow_denied`와 GPU 조건의 거절(용량 조건은 `capacity_conditions`가 본다).
  - 항의 시간 칸은 맞는 조건에만 받고 오류에 경로를 붙인다 — "JSON을 풀다 난 오류"(거절되는 것만 시험한다).
  - 묶음은 모름을 거짓으로 새게 하지 않는다 — "오프라인·유지보수 노드의 링크 잎".
  - 트리의 결과에는 맞은 조건을 붙인다 — "노드 하나로 접는 링크 잎".
  - 항의 지속 시간은 이어서 참인 시간만 잰다 — "다시 시작".
  - CLI는 조건 하나나 식이나 파일로 규칙을 만들고 고친다 — "심각도 없는 파일", "조건에 맞지 않는 인자"의 문구 전체(시험은 오류에 그 인자의 이름이 있는 것까지 본다), "조건 인자로 바꾸면 지속 시간이 남는다".
  - 웹 규칙 표는 규칙을 묶어 보이고 권한이 있을 때만 고치게 한다 — "읽기 권한만 있는 사용자"의 스위치가 없는 것(시험은 만들기·고치기 단추가 없는 것만 본다), "고치기와 지우기"의 이름을 고칠 수 없는 것.
  - “이중화 조건을 담은 규칙”의 단일 조건·트리 검사와 롤백 중 저장 거절은 코드로 확인했다.
- **다루지 않는 것**:
  - 식 언어의 문법, 저장하지 않는 미리 보기(API·CLI), 웹 규칙 작성기와 그 안의 webhook 대상 카드 — `alert-rule-builder`. 여기 CLI의 `--when`과
    `status.expression`이 그 문법을 쓰고, 여기서 정한 트리의 셈·잎의 모름·맞은 조건의 글을 미리 보기가 쓴다. `alert rule list`의 조건 열에 식을 보이는
    규칙도 그쪽 CLI 요구사항에 있다.
  - 평가 주기, `pending`·`firing`·`resolved`, 해제 60초, 되풀이, 유지보수 노드의 조용함, 규칙을 끄거나 지울 때 활성 경보가 사라지는 것, 무음, 경보
    목록 — `alerts`. 알림 본문의 `Condition:`·`Matched:` 줄과 보내기 — `notification-targets`, `alerts`.
  - 기본 안전 규칙과 권하는 묶음(`/alert-rules/sdn-defaults`, `link-defaults`, `dr-defaults`, `attach-defaults`) — `alert-defaults`. 대상 없는 규칙과 `node_joined`를
    `/alert-rules`로 만들고 바꿀 때의 409는 여기 것이다.
  - 조건 종류마다의 뜻: `hw_*` — `hardware-health`, 링크 — `physical-network`, SDN — `sdn-setup`·`sdn-chassis`·`sdn-auto`·`sdn-gateway-nodes`·
    `load-balancers`·`lb-autoscale`, DR — `dr-plans`·`dr-runs`·`dr-failover`, 백업 — `backup-stores`·`backup-store-upkeep`·`backup-suspicion`·`backup-jobs`·
    `recovery-checks`, HA — `ha-recovery`·`ha-simulation`·`ha-flap`·`ha-check-conditions`, 노드 — `node-liveness`·`cluster-membership`·
    `node-fencing`·`node-standby`, 자원 — `overcommit`·`capacity`, 저장소 — `storage-pools`·`shared-lvm`, GPU — `gpu-pools`·`gpu-monitoring`,
    인증서 — `acme-certificates`, 토큰 — `api-tokens`·`remotes`, 보안 — `key-providers`·`lockdown`·`host-trust`·`audit-chain`·
    `security-advisories`, 그 밖 — `task_failed`는 `tasks`, `vm_failed`는 `vm-power`, `flow_denied`는 `flow-observe`, `dhcp_failing`은
    `ipam-dhcp`, `apply_set_drift`는 `apply-sets`.
  - HA 검사의 조건 트리(`when`)와 웹 편집기 — `ha-checks`, `ha-check-conditions`.
  - 규칙의 사건 흐름 — `watch-stream`, 권한 계산 — `permissions`·`effective-permissions`, 감사 기록 — `audit-recording`.
- **남은 의문**:
  - 의문(대장 `Q-1498`): 칸이 없는 조건에 준 모르는 칸을 조용히 버린다(시험의 주석이 알려진 한계로 적어 결함 의심에서 낮췄다). 지금 동작 — `{"kind": "node_offline", "for_secs": 30}`처럼 맨 위에 적은 지속 시간이
    오류 없이 사라져 규칙은 지속 시간 0으로 저장된다. 묻는 까닭 — 칸이 있는 조건은 같은 칸을 400으로 거절하고, 안내서는 모양이 틀린 지속
    시간을 400이라고 한다. 시험의 주석은 serde의 한계로 알고 있다고 적었다. 앵커 — `crates/orbivisor-types/src/alert.rs::AlertCondition`,
    `crates/orbivisor-types/src/alert/tree.rs::unknown_fields_are_rejected_inside_trees`. 코드로만 확인, 재현하지 않음.
  - 의문(대장 `Q-1967`) — `sdn_lb_no_members`·`sdn_lb_autoscale_max`를 넣은 트리는 `lb-metrics`를 잎까지 확인하지만 `sdn-services`는 단독 조건에서만 확인한다. 안내서의 공통 조건과 달라 보인다. 현행 `FEATURES`에는 둘 다 들어 있어 `lb-metrics`와 `rule-builder`만 알고 `sdn-services`를 모르는 실제 배포판은 확인하지 못했다. `crates/orbivisor-api/src/alerts/mod.rs::check_rule`, `crates/orbivisor-types/src/alert.rs::is_sdn`·`is_lb_metrics`, `crates/orbivisor-types/src/node.rs::FEATURES`를 대조했다. 임시 API 시험에서 `sdn-services`만 뺀 노드를 추가하자 `sdn_lb_no_members` 단독 등록은 409 `cluster_upgrading`, 두 조건을 묶은 `any` 등록은 201이었다.
  - 결함 의심(대장 `Q-1499`): 트리 안의 `sdn_auto_failed`는 `sdn-builtin` 확인을 지나친다. 지금 동작 — `rule-builder`는 알지만 `sdn-builtin`을 모르는 노드가 있어도
    저장된다. 의심하는 까닭 — 하나짜리 규칙은 409이고, 뒤에 더한 다른 조건의 검사는 트리의 잎까지 본다. 대장 `Q-22`(`token_expiring`)와 같은 꼴이다.
    앵커 — `crates/orbivisor-types/src/alert.rs::is_sdn_auto`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-1501`): 꺼진 VM의 트리 경보가 풀리지 않는다. 지금 동작 — 트리에서는 꺼진 VM도 대상으로 남고 `vm_metric` 잎이 모름이라, 다른 잎이 결과를
    정하지 않으면 울리던 경보가 VM이 켜질 때까지 그대로다. 의심하는 까닭 — 하나짜리 `vm_metric` 규칙은 멈춘 VM의 경보를 알림 없이 뺀다. 앵커 —
    `crates/orbivisor-api/src/alerts/trees.rs::verdicts`, `crates/orbivisor-api/src/alerts/trees.rs::vm_leaf`, `crates/orbivisor-api/src/alerts/engine.rs::observe`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-1502`): `token_expiring`, `remote_token_expiring`, `token_reuse_detected`, `gpu_pool_exhausted`, `realm_credential_expiring` 단일 규칙의 `nodes`를 받지만 평가에 쓰지 않는다. 지금
    동작 — 200이나 201로 저장되고 모든 대상에 울린다. 의심하는 까닭 — 대상이 노드가 아닌 일부 다른 조건은 400이고 웹은 영역 조건의 노드 거르기를 숨긴다. 앵커 — `crates/orbivisor-types/src/alert.rs::forbids_nodes`, `crates/orbivisor-api/src/alerts/engine.rs::token_findings`,
    `web/src/alerts/rules.ts::takesNodes`. [영역 조건 모의 시험](../../reviews/369fe894/reproduction.md#q-1502)은 `absent-node`로 제한해도 201로 저장되고 해당 영역의 알림이 왔다. 다른 네 조건은 이번에 재현하지 않았다.
  - 결함 의심(대장 `Q-1504`): 트리 안의 `node_untrusted`, `node_trust_unapproved`, `node_unstable` 잎이 늘 모름이다. 지금 동작 — 저장은 되지만 리더의 잎 평가에 이
    셋의 갈래가 없어, `all`은 참이 되지 못하고 `any`로 울린 경보는 풀리지 않으며 이 잎만 있는 트리는 대상이 없다. 의심하는 까닭 — 하나짜리 규칙은
    제대로 평가하고, 웹은 `node_unstable`을 트리 조건으로 권한다. 앵커 — `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf`,
    `crates/orbivisor-api/src/alerts/engine.rs::trust_findings`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-1505`): CLI가 쓰지 않는 조건 인자를 말없이 버린다. 지금 동작 — `alert rule preview <이름>`과 `create`·`preview`의 `-f`에 함께 준 `--gt`·`--lt`·
    `--op`·`--level`·`--days`·`--resource`·`--percent`, `--when`과 함께 준 `--level`·`--days`·`--resource`·`--percent`가 오류 없이 사라진다. 의심하는 까닭 — `--when`과
    `--gt`·`--lt`·`--op`, 하나짜리 조건에 맞지 않는 인자는 오류로 막는다. 앵커 — `crates/orbivisorctl/src/alerts.rs::condition`,
    `crates/orbivisorctl/src/alerts.rs::rule_create_body`, `crates/orbivisorctl/src/alerts.rs::preview_body`. 코드로만 확인, 재현하지 않음.
  - 대장에 이미 있는 것: `Q-22`(트리 안의 `token_expiring`), `Q-1066`(DR 경고가 트리를 보지 않음), `Q-186`(리더가 끝낸 Task와 `task_failed`), `Q-654`(유지보수와
    트리 규칙의 해제 알림).
- **검증 범위** — 신규 네트워크 조건 6종에 필요한 기능을 각각 하나씩 뺀 모의 노드를 등록했다. 각 조건을 단독으로 넣거나 `any`로 묶어 규칙을 만드는 요청 12건 모두 409 `cluster_upgrading`을 반환했다. 변경 요청과 CLI 조합은 코드로 대조했다. [격리 시험](../../reviews/93aabc94/reproduction.md).

- **추가 확인** — 트리 경로와 유지보수 예외는 코드에서도 대조했다. 포트 경보와 풀의 잔여 경로 수는 서로 다른 관측이다.
