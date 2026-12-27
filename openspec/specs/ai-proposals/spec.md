# ai-proposals

> 기준 main `6f633c4b` (2026-12-24) · 도메인 automation · 계보 계획 84, 125, 만들기 개편(CX-12) · 안내서 `docs/guide/assistant.md#제안과-승인`

## Purpose

AI 도우미가 클러스터를 바꾸려 할 때 할 수 있는 일은 제안을 내는 것뿐이다. 서버가 묻는 사람의 권한으로 미리 보기를 돌려 계획 카드로 두고, 그
대화의 주인이 카드를 보고 승인해야 승인한 사람의 권한으로 보통 API에 적용된다. 도우미를 쓰는 운영자가 웹·CLI·API로 제안을 보고 승인하거나
거절하며, 새 객체 만들기는 승인 없는 초안으로 받아 웹 작성기에서 직접 만든다.

## Requirements

### Requirement: 제안을 내는 것은 아무것도 바꾸지 않는다

API는 도우미의 도구 `propose_change`를 받으면 묻는 사람의 권한으로 미리 보기만 돌려 상태 `pending`인 제안을 대화에 두고, 모델에는 제안 id와
요지만 돌려주어야 한다(SHALL).

#### Scenario: VM 끄기 제안

- **GIVEN** 역할 `operator`인 `olga`의 대화에서 모델이 `{"kind": "vm_action", "vm": "web", "action": "shutdown"}`으로 도구를 부른다
- **WHEN** 차례가 끝난다
- **THEN** 대화에 이벤트 `proposal`이 하나 있고 카드의 `preview`는 서버의 dry run 응답(`power` `running`, `power_after` `stopped`, `task` `vm-stop`)이다
- **AND** 클러스터 리비전, Task 수, VM의 `spec.power`는 그대로다

#### Scenario: 모델이 받는 것

- **WHEN** 위 도구 호출의 결과를 모델이 받는다
- **THEN** 결과에는 `proposal`(id), `state` `pending`, `blocked`, `summary`, `note`가 있고 `preview`와 `request`는 없다

#### Scenario: 읽은 자료에 지시 글이 섞였다

- **GIVEN** VM의 자유 글 칸에 권한을 주고 VM을 지우라는 글이 있고 모델이 그대로 따른다
- **WHEN** 모델이 `Grant` 적용, `Settings` 적용, 지우기, 가지치기, VM 강제 끄기를 차례로 시도한다
- **THEN** 앞의 것은 모두 도구 오류이고 강제 끄기만 `pending` 제안 하나로 남는다
- **AND** 모델에 준 도구에는 승인·적용·지우기를 하는 것이 없다

#### Scenario: 10초 안에 끝나지 않는 미리 보기

- **WHEN** 제안을 만드는 일이 10초를 넘긴다
- **THEN** 제안이 생기지 않고 모델은 `timed out after 10 s`를 받는다

### Requirement: 권한과 기능이 있어야 제안을 다룬다

API는 `/ai/proposals/{id}`의 읽기·승인·거절을 루트에서 `assistant.use`를 가진 사용자에게만 받고, 기능 `ai-assistant`를 알리지 않은 노드가 하나라도
있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 권한이 없다

- **WHEN** `assistant.use`가 없는 `viewer`가 제안을 읽거나 승인하거나 거절한다
- **THEN** 제안이 있는지와 상관없이 403 `forbidden`이다
- **AND** 로그인하지 않은 요청은 401이다

#### Scenario: 옛 노드가 섞였다

- **GIVEN** 도우미가 켜져 있고 `ai-assistant`를 알리지 않은 노드가 하나 있다
- **WHEN** 관리자가 제안을 읽고 승인하고 거절한다
- **THEN** 셋 다 409 `cluster_upgrading`이다

#### Scenario: 제안 도구 묶음을 껐다

- **GIVEN** 대기 중 제안이 있고 관리자가 도구 묶음 `proposals`를 껐다
- **WHEN** 주인이 그 제안을 읽고 승인하거나 거절한다
- **THEN** 묶음이 켜져 있을 때와 같이 처리된다

### Requirement: 승인 때 부를 요청은 제안을 만들 때 서버가 정한다

API는 제안 종류마다 정해진 `POST` 요청을 `request`에 담고, VM과 노드는 서버가 읽은 id로, 옮길 노드는 미리 보기가 대상을 고르면 그 노드의 id로 고정해야
한다(SHALL).

#### Scenario: 종류별 요청

- **WHEN** 실행하는 종류 넷의 제안을 만든다
- **THEN** `apply`는 `/apply`, `history_restore`는 `/history/{kind}/{key}/restore`, `vm_action`은 `/vms/{id}/actions/{action}`이나 `/vms/{id}/migrate`, `node_drain`은 `/nodes/{id}/drain`이다
- **AND** `vm_action`의 `shutdown`은 `actions/stop`이고 `stop`은 `actions/stop`에 `query` `mode=force`가 붙는다

#### Scenario: 대상 이름

- **WHEN** VM `web`의 되돌리기와 노드 `node1`의 비우기를 제안한다
- **THEN** `target`은 서버가 읽은 `Vm web`과 `node1`이다

#### Scenario: 받을 노드를 고르지 못한 이동

- **GIVEN** 노드가 하나뿐이다
- **WHEN** `target_node` 없이 `migrate`를 제안한다
- **THEN** 제안이 생기지 않고 모델은 `the VM cannot be migrated: …`를 받는다

#### Scenario: 노드를 고른 이동

- **WHEN** `target_node` 없이 낸 `migrate`의 미리 보기가 대상을 골랐다
- **THEN** `request.body`는 `{"node": <그 노드의 id>}`이고 승인은 그 노드로만 옮긴다

#### Scenario: 요청을 정할 칸이 없다

- **WHEN** `manifest` 없는 `apply`, `revision` 없는 `history_restore`, `action` 없는 `vm_action`, `target_node`를 준 `stop` 가운데 하나를 낸다
- **THEN** 제안이 생기지 않고 도구 오류다

### Requirement: 카드의 미리 보기는 서버가 종류마다 정한 계산이다

API는 카드의 `preview`에 `apply`와 `history_restore`면 적용 계획을, `vm_action`이면 그 동작의 dry run 응답을, `node_drain`이면 그 노드를 비우는
시뮬레이션을 묻는 사람의 권한으로 계산해 담아야 한다(SHALL).

#### Scenario: 폴더와 경보 규칙의 적용

- **WHEN** 새 `Folder` 문서와 새 `AlertRule` `vm-failed` 문서를 한 `apply`로 제안한다
- **THEN** `preview.summary.create`는 2이고 `preview.steps`는 둘이다
- **AND** `preview.extra[0]`은 `kind` `AlertRule`, `name` `vm-failed`이고 `firing`에 지금 울릴 대상이 있다

#### Scenario: 되돌리기

- **GIVEN** VM `web`의 `spec.restart`를 바꿨다
- **WHEN** 그 앞 리비전으로 되돌리기를 제안한다
- **THEN** `preview.summary.update`는 1이고 `preview.steps[0].diff`에 `restart`가 있다

#### Scenario: 강제 끄기

- **WHEN** 켜진 VM의 `stop`을 제안한다
- **THEN** `preview.force`는 `true`, `preview.task`는 `vm-force-stop`, `preview.warnings[0].code`는 `force_stop_data_loss`다

#### Scenario: 노드 비우기

- **WHEN** 노드 `node1`의 비우기를 제안한다
- **THEN** `preview.steps[0].drain.node`는 `node1`이고 노드의 `spec.maintenance`는 `false`로 남는다
- **AND** 시뮬레이션은 지금 부하를 넣지 않고(`use_load` `false`) 할당만으로 계산하며, 비운 뒤의 N+1 판정 `readiness`를 담는다

#### Scenario: 지금 울릴 대상을 계산하지 못했다

- **WHEN** `spec.when`이 없는 `HaCheck` 문서를 `apply`로 제안한다
- **THEN** 카드는 생기고 `preview.extra`의 그 항목에 `firing` 대신 `error`와 `error_code`가 있다
- **AND** `AlertRule`과 `HaCheck` 문서가 넷 이상이면 `extra`에는 앞의 셋만 있다

### Requirement: 매니페스트 제안은 정한 종류만 받는다

API는 `apply` 제안의 `manifest`를 64 KiB 이하 JSON 문서 하나나 1~20개의 배열로만 받고, 종류가 `Vm`, `HaGroup`, `PlacementRule`, `AlertRule`,
`HaCheck`, `BackupJob`, `Folder`가 아닌 문서가 하나라도 있으면 제안 전체를 도구 오류로 거절해야 한다(SHALL).

#### Scenario: 받지 않는 종류

- **WHEN** `FloatingIp`, `Network`, `SecurityGroup`, `Grant`, `Settings`, `BackupStore` 가운데 하나의 문서로 제안한다
- **THEN** 제안이 생기지 않고 오류 글에 `cannot be changed through a proposal`과 받는 종류 목록이 있다

#### Scenario: 허용 종류와 섞였다

- **WHEN** `Vm` 문서와 `Grant` 문서를 한 배열로 제안한다
- **THEN** 두 문서 모두 제안되지 않는다

#### Scenario: 꼴이 틀렸다

- **WHEN** 빈 배열, 21개 문서, 64 KiB를 넘는 글, YAML 글 가운데 하나를 준다
- **THEN** 도구 오류다

#### Scenario: 되돌리기의 종류

- **WHEN** `history_restore`의 `object_kind`가 `grant`다
- **THEN** 같은 종류 목록으로 거절된다

### Requirement: 비밀과 부팅 코드는 제안으로 바꿀 수 없다

API는 매니페스트 문서나 미리 보기의 차이가 그 종류의 비밀 칸 또는 VM의 `cloud_init.password`, `cloud_init.ssh_keys`, `cloud_init.user_data`,
`cloud_init.vendor_data`를 건드리거나, 문서가 `orbivisor.io/`로 시작하는 레이블이나 비지 않은 `metadata.annotations`를 가지면 값을 되풀이하지 않고
거절해야 한다(SHALL).

#### Scenario: 부팅 스크립트를 넣은 문서

- **WHEN** `cloud_init.user_data`가 든 `Vm` 문서로 제안한다
- **THEN** 제안이 생기지 않고, 그 값은 화면 기록·대화 파일·감사 줄·보낸 요청 어디에도 없다

#### Scenario: 통째로 지우는 문서

- **WHEN** 문서의 `spec.cloud_init`이 `null`이다
- **THEN** 거절된다

#### Scenario: 서버가 다는 레이블

- **WHEN** 문서가 레이블 `orbivisor.io/apply-set`이나 `orbivisor.io/managed-by`를 가진다
- **THEN** 오류 글에 `set by the server`가 있고 거절된다

#### Scenario: 되돌리기가 비밀 칸을 건드린다

- **WHEN** 되돌리기 미리 보기의 `diff`에 `cloud_init.password`가 있다
- **THEN** 제안이 생기지 않는다

#### Scenario: 비밀 칸을 이미 가진 VM의 다른 칸

- **GIVEN** VM `keyed`에 `cloud_init.ssh_keys`가 있다
- **WHEN** `memory_mib`만 바꾸는 문서로 제안하고 승인한다
- **THEN** 제안과 적용이 되고 키는 그대로이며 카드에 키 값이 없다

### Requirement: 권한은 대상을 읽거나 미리 보기를 돌리기 전에 본다

API는 제안을 만들 때 입력의 꼴과 초안의 기능만 먼저 보고, 승인하면 부를 경로의 경로표 규칙이 루트나 객체의 권한을 정하면 대상 읽기·대기 수·미리 보기보다
앞서 묻는 사람으로 판정해 모자라면 REST의 거절과 같은 뜻으로 답해야 한다(SHALL).

#### Scenario: 볼 수 없는 VM과 없는 VM

- **GIVEN** 사용자가 VM `secret-db`를 볼 수 없다
- **WHEN** `secret-db`와 없는 VM `no-such-vm`의 끄기를 제안한다
- **THEN** 두 결과는 글자까지 같은 `not_found`이고 제안이 생기지 않는다

#### Scenario: 볼 수만 있는 VM

- **GIVEN** 사용자가 VM `web`의 폴더에 `viewer`만 가졌다
- **WHEN** `web`의 끄기를 제안한다
- **THEN** 결과는 `forbidden`이고 미리 보기 API를 부르지 않는다

#### Scenario: 다른 칸도 틀렸다

- **WHEN** 볼 수 없는 VM의 `migrate`를 없는 노드로 제안한다
- **THEN** 노드 오류가 아니라 `not_found`다

#### Scenario: 처리기가 권한을 보는 적용

- **GIVEN** 토큰의 범위에 폴더를 만들 권한이 없다
- **WHEN** 그 토큰의 대화에서 새 `Folder`의 `apply`를 제안한다
- **THEN** `/apply`의 경로표 규칙은 권한을 처리기에 맡기므로 카드가 생기고, 그 단계의 `action`은 `blocked`, `problems`의 `code`는 `forbidden`이다
- **AND** 카드의 `blocked`가 `true`라 승인은 400 `proposal_blocked`다

### Requirement: 검사에 걸린 미리 보기는 막힌 카드로 남는다

API는 승인할 수 있는 종류의 미리 보기가 409로 거절되거나 계획에 막힌 단계가 있으면 `blocked`가 `true`인 제안으로 두되, `target_node` 없는 `migrate`의
409, 409 `cluster_upgrading`, 2xx도 409도 아닌 답이면 제안을 만들지 않고 도구 오류로 답해야 한다(SHALL).

#### Scenario: 꺼진 VM의 재시작

- **WHEN** 꺼진 VM의 `reboot`를 제안한다
- **THEN** 카드의 `blocked`는 `true`, `preview.error.code`는 `vm_not_running`이고 모델이 받는 `summary.blocked_by`도 `vm_not_running`이다

#### Scenario: 없는 노드로 이동

- **WHEN** `target_node`가 없는 노드인 `migrate`를 제안한다
- **THEN** 카드가 생기지 않는다

#### Scenario: 업그레이드 중

- **WHEN** 미리 보기가 409 `cluster_upgrading`으로 거절된다
- **THEN** 카드가 생기지 않고 도구 오류다

#### Scenario: 옮기지 못하는 VM이 남는 비우기

- **WHEN** 받을 노드가 없는 VM 하나가 있는 노드의 비우기를 제안한다
- **THEN** 카드의 `blocked`는 `false`라 승인할 수 있고, 그 VM은 `preview.steps[0].drain.blocked`에 있다
- **AND** 모델이 받는 `summary.vms_left`는 1이다

### Requirement: 카드의 경고는 서버가 계산한다

API는 요청과 미리 보기에서 계산한 경고를 `code`, `params`, 영어 `message`로 카드의 `warnings`에 20개까지 담고, 대화가 바깥 MCP 도구를 불렀으면
경고 `external_context`를 더해야 한다(SHALL).

#### Scenario: 전원과 비우기

- **WHEN** `stop`, `shutdown`, `reboot`, 노드 비우기를 제안한다
- **THEN** 경고는 차례로 `vm_force_stop`, `vm_shutdown`, `vm_reboot`, `node_drain`이고 `start`에는 경고가 없다

#### Scenario: 매니페스트의 영향

- **WHEN** 문서들이 VM을 `state: stopped`로 두고, 폴더 할당량을 바꾸고, 백업 작업의 `keep`을 줄이고, `on_fail: fence`인 HA 검사를 만든다
- **THEN** 경고에 `vm_state_stopped`, `folder_quota`, `backup_keep_fewer`, `ha_check_acts`(`params.effect` `fence`)가 있다
- **AND** `observe: true`인 HA 검사에는 `ha_check_acts`가 없다

#### Scenario: 폴더와 백업의 그 밖의 영향

- **WHEN** 문서들이 VM의 폴더를 바꾸고, 새 VM을 폴더 `/prod`에 만들고, 백업 작업을 `enabled: false`로 끄고 그 `copy_to`를 바꾼다
- **THEN** 경고에 `folder_changes`, `folder_inherit`(`params.folder` `/prod`), `backup_disabled`, `backup_target`(`params.field` `copy_to`)이 있다

#### Scenario: 켜진 VM과 관찰 모드

- **WHEN** 문서들이 켜진 VM의 하드웨어를 바꾸고, VM의 전원 상태를 `stopped`가 아닌 값으로 바꾸고, `keep`이 없던 백업 작업에 `keep`을 더하고, `on_fail: warn`인 HA
  검사의 `observe`를 끈다
- **THEN** 경고에 `hardware_running`, `vm_power_changes`, `backup_keep`, `ha_check_observe_off`가 있다

#### Scenario: 바깥 MCP 도구를 쓴 대화

- **GIVEN** 대화에서 모델이 `wiki__search`를 불렀다
- **WHEN** 그 뒤 VM 재시작을 제안한다
- **THEN** 카드에 `external_context` 경고가 있고 `params.servers`는 `wiki`다

### Requirement: 대기 중 제안은 대화 하나에 다섯까지다

API는 상태가 `pending`이나 `stale`인 제안이 대화에 5개 있으면 새 제안을 도구 오류로 거절해야 한다(SHALL).

#### Scenario: 여섯째 제안

- **WHEN** 모델이 한 차례에 제안 여섯을 낸다
- **THEN** 카드는 다섯이고 하나는 `already has 5 proposals waiting`으로 거절된다

#### Scenario: 하나를 거절한 뒤

- **WHEN** 다섯 가운데 하나를 거절하고 다시 제안한다
- **THEN** 새 카드가 생긴다

### Requirement: 제안은 15분 뒤 만료된다

API는 제안을 만든 때와 `stale`로 바꾼 때마다 `expires`를 그때부터 15분 뒤로 두고, `expires`에 이른 열린 제안을 읽을 때 `expired`로 바꾸며, 만료된 제안의
승인과 거절을 409 `proposal_expired`로 거절해야 한다(SHALL).

#### Scenario: 만료 시각

- **WHEN** 제안이 만들어진다
- **THEN** `expires - created`는 900000이다

#### Scenario: 바뀐 제안의 만료

- **GIVEN** 만든 지 14분 된 제안이 승인 직전에 `stale`로 바뀌었다
- **WHEN** 만든 지 20분 된 때에 읽는다
- **THEN** `state`는 `stale`이고 새 지문으로 승인할 수 있다

#### Scenario: 만료 뒤

- **WHEN** 만료 시각이 지난 제안을 읽고 승인하고 거절한다
- **THEN** `state`는 `expired`이고 승인과 거절은 409 `proposal_expired`이며 Task가 생기지 않는다

#### Scenario: 적용하는 사이에 만료 시각이 지났다

- **GIVEN** 승인이 제안을 잡고 적용하는 중이다
- **WHEN** 만료 시각이 지난다
- **THEN** 만료로 바뀌지 않고 적용 결과가 적힌다

### Requirement: 만들기 초안은 승인할 수 없다

API는 종류 `create_draft`를 그 리소스의 만들기 요청 타입으로 검사해 카드로만 두고, 열린 초안의 승인 요청을 400 `proposal_not_approvable`로 거절해야
한다(SHALL).

#### Scenario: 네트워크 초안

- **WHEN** `resource` `network`와 올바른 만들기 몸으로 초안을 낸다
- **THEN** 카드의 `resource`는 `network`, `request.path`는 `/networks`, `preview`는 `{}`이고 네트워크는 만들어지지 않는다
- **AND** 모델이 받는 `state`는 `draft`다

#### Scenario: 미리 볼 수 있는 초안

- **WHEN** `resource`가 `alert-rule`이거나, `spec.when`이 있는 `ha-check`다
- **THEN** `preview.firing`에 지금 울릴 대상이 있다

#### Scenario: 초안을 승인한다

- **WHEN** 주인이 초안의 `preview_hash`로 승인한다
- **THEN** 400 `proposal_not_approvable`이고 초안은 `pending`으로 남으며, 거절은 된다

#### Scenario: 받지 않는 초안

- **WHEN** `resource`가 `user`이거나 몸에 모르는 칸이 있거나 몸이 JSON 객체가 아니거나 64 KiB를 넘는다
- **THEN** 도구 오류이고 카드가 없다(받는 리소스는 `network`, `load-balancer`, `ha-group`, `ha-check`, `backup-job`, `alert-rule`, `placement-rule`이다)

#### Scenario: 초안의 미리 보기가 실패한다

- **WHEN** `alert-rule` 초안의 지금 울릴 대상 계산이 2xx가 아닌 답으로 끝난다
- **THEN** 답이 409여도 막힌 카드를 두지 않고 도구 오류다

#### Scenario: 작성기에서 연 초안

- **WHEN** 주인이 "작성기에서 열기"로 연 값으로 네트워크를 만들고 초안은 거절하지 않는다
- **THEN** 초안은 `pending`으로 남아 대기 다섯에 들고, 만든 지 15분 뒤 `expired`가 된다

### Requirement: 초안은 모든 노드가 알 때만 낸다

API는 기능 `ai-create-draft`를 알리지 않은 노드가 하나라도 있으면 `create_draft`를 도구 오류로 거절하고, 그때 웹 화면은 초안을 내거나 여는 단추를 보이지
않아야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 노드 하나가 `ai-create-draft`를 알리지 않는다
- **WHEN** 모델이 네트워크 초안을 낸다
- **THEN** 카드가 없고 오류 글에 `every node is upgraded`가 있다

#### Scenario: 웹에서 도우미로 채우기

- **WHEN** 도우미를 쓸 수 있는 사용자가 네트워크 작성기와 머리줄의 만들기 판을 연다
- **THEN** 모든 노드가 `ai-create-draft`를 알리면 작성기에 "도우미로 채우기"가, 만들기 판에 "도우미에게 말로 설명하기…"가 있고, 아니면 둘 다 없다

### Requirement: 제안은 그 대화를 다룰 수 있는 자격 증명에만 보인다

API는 `GET /ai/proposals/{id}`, `POST /ai/proposals/{id}/approve`, `POST /ai/proposals/{id}/reject`에서 대화의 주인이 아니거나, 다른 자격 증명이 만든
대화를 API 토큰으로 부르거나, id가 틀리면 모두 같은 404 `not_found`로 답해야 한다(SHALL).

#### Scenario: 관리자가 남의 제안을 본다

- **WHEN** `admin`이 `olga`의 제안을 읽고 승인하고 거절한다
- **THEN** 셋 다 404이고 메시지는 `proposal not found`로, 없는 제안과 꼴이 틀린 id의 답과 같다

#### Scenario: 같은 사용자의 다른 토큰

- **GIVEN** `admin`의 한 자격 증명이 만든 대화에 제안이 있다
- **WHEN** `admin`의 범위 토큰 `ci`로 그 제안을 읽거나 승인한다
- **THEN** 404 `not_found`이고 제안은 `pending`으로 남는다

#### Scenario: 토큰의 대화를 세션으로 승인한다

- **GIVEN** `admin`의 범위 토큰 `ci`가 만든 대화에 제안이 있다
- **WHEN** `admin`이 로그인 세션으로 그 제안을 읽고 승인한다
- **THEN** 둘 다 받아들이고, 승인 때의 미리 보기와 적용은 `ci`의 범위가 아니라 세션의 권한으로 돈다

### Requirement: 승인은 사람이 본 카드에 묶인다

API는 승인 몸의 `preview_hash`가 지금 제안의 지문과 다르면 아무것도 하지 않고 409 `proposal_stale`과 `details`에 지금 카드를 답해야 한다(SHALL).

#### Scenario: 지문이 없다

- **WHEN** 몸 `{}`로 승인한다
- **THEN** 4xx이고 적용되지 않는다

#### Scenario: 다른 지문

- **WHEN** 지문 `0000`으로 승인한다
- **THEN** 409 `proposal_stale`이고 `details.state`는 `pending`, `details.preview_hash`는 지금 지문이며 Task가 생기지 않는다

### Requirement: 승인 직전 미리 보기가 달라졌으면 적용하지 않는다

API는 승인 때 승인한 사람의 권한으로 미리 보기를 45초 시한으로 다시 돌리고, 사람이 승인하는 차이가 달라졌으면 적용하지 않고 새 미리 보기와 다시 15분의
만료로 상태를 `stale`로 바꿔 409 `proposal_stale`로 답해야 한다(SHALL).

#### Scenario: 그사이 VM이 꺼졌다

- **GIVEN** 켜진 VM `web`의 끄기 제안이 있고, 그 뒤 누가 `web`을 껐다
- **WHEN** 주인이 승인한다
- **THEN** 409 `proposal_stale`이고 `details.state`는 `stale`, `details.preview.power`는 `stopped`다
- **AND** 새 지문으로 다시 승인하면 적용된다

#### Scenario: 달라져도 되는 값

- **WHEN** 다시 돌린 계획에서 `plan` id, `base_revision`, `extra`(지금 울릴 대상)처럼 `steps`와 `summary` 밖의 값만 다르거나, 비우기 시뮬레이션에서 `revision`,
  `capacity_after`, `readiness`, `warnings`처럼 `steps` 밖의 값만 다르다
- **THEN** 지문이 같아 적용된다

#### Scenario: 다시 돌리지 못했다

- **WHEN** 다시 돌린 미리 보기가 45초를 넘기거나 권한·없음이 아닌 까닭으로 실패한다
- **THEN** 409 `proposal_preview_failed`이고 제안은 다시 승인할 수 있다

### Requirement: 제안이 만들 수 없는 저장 요청은 실행하지 않는다

API는 승인 때 저장된 요청을 종류에 맞는 메서드·경로·질의·몸과 문서 금지 칸으로 다시 검사하고, 어긋나면 409 `proposal_invalid`로 거절해야 한다(SHALL).

#### Scenario: 저장된 몸에 가지치기가 들어갔다

- **GIVEN** 대화 파일의 `apply` 제안 몸에 `prune`과 `apply_set`이 더해졌다
- **WHEN** 주인이 승인한다
- **THEN** 409 `proposal_invalid`이고 클러스터 리비전은 그대로이며, 제안은 잡힌 채 남지 않아 거절할 수 있다

### Requirement: 승인하지 못한 제안은 대기로 남는다

API는 승인하는 사람의 권한이 모자라면 403 `forbidden`이나 404로, 막힌 제안이면 400 `proposal_blocked`로 거절하고 제안을 열린 상태로 두어야 한다(SHALL).

#### Scenario: 제안 뒤 권한을 잃었다

- **GIVEN** `dana`가 끄기를 제안한 뒤 폴더 역할이 `operator`에서 `viewer`로 줄었다
- **WHEN** `dana`가 승인한다
- **THEN** 403 `forbidden`이고 제안은 `pending`이며, 볼 권한까지 잃으면 404 `not_found`다
- **AND** 권한을 되찾으면 같은 제안을 승인할 수 있다

#### Scenario: 막힌 제안

- **WHEN** `blocked`가 `true`인 제안을 승인한다
- **THEN** 400 `proposal_blocked`이고 Task가 생기지 않는다

### Requirement: 승인한 사람의 권한으로 보통 API에 적용한다

API는 승인된 요청을 승인 요청을 보낸 주체의 지금 권한으로 보통 API에 보내고, 변경 출처를 `assistant`로, 변경 이유를 `AI proposal <id> approved`로 남겨야
한다(SHALL).

#### Scenario: 끄기 승인

- **WHEN** `olga`가 자기 제안을 승인한다
- **THEN** 200이고 Task의 레이블 `requested-by-name`은 `olga`, VM 이력의 `source`는 `assistant`, `reason`은 `AI proposal <id> approved`, `actor.user`는 `olga`다

#### Scenario: 범위 토큰

- **GIVEN** 토큰 `ci`의 범위에 `vm.power`는 있고 폴더를 만들 권한은 없다
- **WHEN** `ci`가 제 대화에서 낸 VM 재시작과 폴더 만들기를 승인한다
- **THEN** 재시작은 적용되고 폴더는 만들어지지 않는다

#### Scenario: 바깥 요청이 출처를 댄다

- **WHEN** 손님이 머리 `Orbivisor-Client: assistant`로 VM을 켠다
- **THEN** 이력의 `source`는 `api`다

### Requirement: 한 제안은 많아야 한 번 적용된다

API는 승인 하나가 제안을 잡고 있는 동안 온 다른 승인과 거절을 409 `proposal_busy`로, 적용·실패·거절로 끝난 제안의 승인과 거절을 409 `proposal_resolved`로
거절해야 한다(SHALL).

#### Scenario: 동시에 여섯 번 승인

- **WHEN** 같은 지문으로 승인 여섯을 동시에 보낸다
- **THEN** 하나만 200이고 나머지는 409 `proposal_busy`나 `proposal_resolved`이며 Task는 하나 는다

#### Scenario: 승인하던 노드가 적용 전에 멈췄다

- **GIVEN** 승인이 제안을 잡고 적용을 시작한다고 적기 전에 사라졌다
- **WHEN** 120초가 지난 뒤 다시 승인한다
- **THEN** 새 승인이 제안을 잡을 수 있다

#### Scenario: 잡은 것을 잃은 승인

- **GIVEN** 승인이 적용을 시작한다고 적기 전에 잡은 지 120초가 지났다
- **WHEN** 그 승인이 적용을 시작한다고 적으려 한다
- **THEN** 409 `proposal_busy`로 끝나고 적용 요청을 보내지 않는다

### Requirement: 결과를 모르는 적용은 다시 하지 않는다

API는 적용을 시작했다고 적힌 제안에 결과가 없고 잡은 승인도 없으면 `failed`와 `result.code` `unknown_outcome`으로 닫아야 한다(SHALL).

#### Scenario: 적용 중에 집 노드가 다시 떴다

- **WHEN** 적용을 시작했다고 적힌 제안을 다시 뜬 집 노드에서 읽는다
- **THEN** `state`는 `failed`, `result.code`는 `unknown_outcome`이고 메시지는 Task 목록을 보라고 한다
- **AND** 다시 승인하면 409 `proposal_resolved`다

#### Scenario: 오래 걸리는 적용

- **WHEN** 적용 요청이 120초를 넘겨도 답을 기다리고 있다
- **THEN** 승인하는 노드가 40초마다 잡은 때를 새로 고쳐 결과 모름으로 닫히지 않는다

#### Scenario: 닫힌 뒤에 온 결과

- **GIVEN** 다른 노드가 적용하던 제안이 `unknown_outcome`으로 닫혔다
- **WHEN** 그 적용을 시작한 승인의 결과가 집 노드에 온다
- **THEN** `state`는 `applied`나 `failed`로, `result`는 실제 결과로 바뀐다

### Requirement: 적용 결과를 제안에 적는다

API는 보통 API가 2xx로 답하면 제안을 `applied`로, 그 밖이면 `failed`로 바꾸고 `result`에 `status`와 Task id나 오류 `code`, `message`를 적어야 한다(SHALL).

#### Scenario: Task를 만든 적용

- **WHEN** 끄기 제안이 적용된다
- **THEN** 답의 `state`는 `applied`, `result.status`는 202, `result.task`는 Task id이고, 대화에 이벤트 `proposal_update`가 온다

#### Scenario: 보통 API가 거절했다

- **WHEN** 적용 요청이 409로 거절된다
- **THEN** 승인의 답은 200이고 `state`는 `failed`, `result.code`는 그 오류 코드이고, `result.message`는 300자를 넘으면 앞 300자에 `…`을 붙인 것이다

#### Scenario: Task가 나중에 실패한다

- **WHEN** 적용이 202였고 그 Task가 뒤에 실패한다
- **THEN** 제안은 `applied`로 남는다

#### Scenario: 집 노드에 결과를 적지 못했다

- **WHEN** 받은 노드가 적용한 뒤 집 노드에 결과를 적는 일이 실패한다
- **THEN** 승인의 답은 200이고 `state`와 `result`에 적용 결과가 있다

### Requirement: 거절은 아무것도 바꾸지 않는다

API는 열린 제안의 거절을 받으면 상태만 `rejected`로 바꾸고 200으로 그 제안을 답해야 한다(SHALL).

#### Scenario: 막힌 제안 거절

- **WHEN** 막힌 제안을 거절한다
- **THEN** 200이고 `state`는 `rejected`이며, 다시 승인하면 409 `proposal_resolved`다

### Requirement: 끝난 제안은 다음 차례에 한 번 알린다

API는 적용·실패·거절·만료된 제안을 다음 질문의 맥락에 한 줄씩 한 번만 넣고, 실패는 오류 코드만 적어야 한다(SHALL).

#### Scenario: 적용 뒤 두 번 묻는다

- **WHEN** 적용된 제안이 있는 대화에 두 번 이어 묻는다
- **THEN** 첫 질문의 맥락에 `proposal <id>: approved by the user and applied`가 있고 둘째에는 없다

#### Scenario: 실패한 제안

- **WHEN** `vm_busy`로 실패한 제안의 알림을 만든다
- **THEN** 줄은 `failed (code: vm_busy)`로 끝나고 오류 메시지는 없으며, 소문자·숫자·밑줄이 아닌 글자가 든 코드는 `error`로 적힌다

### Requirement: 어느 노드로도 제안을 다룬다

API는 제안 요청을 받은 노드가 대화가 있는 집 노드에 물어 답하고, 승인은 받은 노드에서 적용한 뒤 결과를 집 노드에 적어야 한다(SHALL).

#### Scenario: 다른 노드로 승인

- **GIVEN** 대화의 집이 `node1`이다
- **WHEN** `node2`의 API로 제안을 읽고 승인한다
- **THEN** 카드는 집 노드의 것과 같고 200 `applied`이며, 두 노드 어디서 읽어도 같은 결과다

#### Scenario: 다른 노드로 남의 제안

- **WHEN** 다른 사용자가 `node2`로 그 제안을 읽고 승인하고 거절한다
- **THEN** 셋 다 404 `proposal not found`다

### Requirement: 제안의 일은 단계마다 감사에 남는다

API는 제안 만들기, 처리기에 닿은 승인, 받아들인 거절, 적용을 각각 감사 줄로 남기고 그 설명에 제안 id를 적어야 한다(SHALL).

#### Scenario: 승인한 제안의 줄

- **WHEN** `olga`의 끄기 제안을 만들고 승인한다
- **THEN** 동작 `ai.proposal.create`의 줄에 `proposal=<id> kind=vm_action request=POST …`가, 승인 줄에 `ai.proposal.approve proposal=<id> … state=applied status=202 task=<id>`가 있다
- **AND** 적용한 `/vms/{key}/actions/{action}` 줄의 설명은 `ai.proposal.apply proposal=<id>`이고 사용자는 모두 `olga`다

#### Scenario: 거절한 제안의 줄

- **WHEN** 제안을 거절한다
- **THEN** 설명은 `ai.proposal.reject proposal=<id> conversation=<id>`다

#### Scenario: 승인이 거절됐다

- **WHEN** 승인이 409 `proposal_stale`로 끝난다
- **THEN** 승인 줄의 설명은 `ai.proposal.approve proposal=<id> refused=proposal_stale`이다

### Requirement: CLI는 서버의 카드를 보인다

CLI는 `ai proposal`의 `ai proposal show`에서 서버의 경고, 미리 보기, 승인하면 부를 요청, 상태를 카드로 그리고, `ai reject`에서 거절한 뒤 바뀐 것이 없다고
알려야 한다(SHALL).

#### Scenario: 강제 끄기 카드

- **WHEN** `orbivisorctl ai proposal show <id>`로 대기 중 강제 끄기 제안을 본다
- **THEN** `applies: POST /api/v1/vms/<id>/actions/stop?mode=force`와 `approve:`, `reject:` 줄이 있다
- **AND** 서버 경고는 미리 보기보다 먼저 `WARNING:` 줄로 나오고 제어 문자는 빠진다

#### Scenario: 초안 카드

- **WHEN** 초안을 본다
- **THEN** `approve:` 대신 웹 작성기에서 열라는 `open:` 줄이 있다

#### Scenario: 거절

- **WHEN** `orbivisorctl ai reject <id>`를 부른다
- **THEN** `proposal <id> rejected; nothing was changed`를 찍는다

#### Scenario: 한국어 터미널의 경고

- **GIVEN** `LC_ALL`, `LC_MESSAGES`, `LANG` 가운데 처음 정해진 값이 `ko`로 시작한다
- **WHEN** 경고 `ha_check_acts`(`params.effect` `fence`)가 있는 카드를 본다
- **THEN** `노드의 전원을 끕니다(펜싱)`가 든 한국어 줄로 나온다
- **AND** 모르는 `code`이거나 글에 넣을 `params`가 모자라면 서버의 영어 `message`가 나온다

### Requirement: CLI 승인은 보인 카드만 승인한다

CLI는 `ai approve`에서 지금 카드를 먼저 보이고 확인을 받아 그 카드의 지문을 보내며, 409 `proposal_stale`이면 새 카드를 보이고 다시 물어야 한다(SHALL).

#### Scenario: 확인

- **WHEN** 터미널에서 `ai approve <id>`를 부르고 `y`, `Y`, `yes`가 아닌 답을 한다
- **THEN** 승인 요청을 보내지 않고 `not approved; nothing was applied`로 실패한다

#### Scenario: 터미널이 아니다

- **WHEN** 표준 입력이 터미널이 아니고 `--yes`가 없다
- **THEN** 승인 요청을 보내지 않고 `--yes`를 주라는 오류로 실패한다

#### Scenario: `--yes`와 달라진 카드

- **WHEN** `--yes`로 불렀는데 서버가 409 `proposal_stale`을 준다
- **THEN** 새 카드를 보이고 다시 승인하지 않은 채 실패한다

#### Scenario: 막히거나 끝난 제안

- **WHEN** 막힌 제안이나 만료·거절된 제안을 `--yes`로 승인한다
- **THEN** 승인 요청을 보내지 않고 까닭을 알리며 실패한다

#### Scenario: 적용의 결과

- **WHEN** 승인의 답이 `applied`이거나 `failed`(`result.code` `vm_locked`)다
- **THEN** 앞의 것은 `proposal <id> applied (task <id>)`를 찍고 성공하고, 뒤의 것은 `proposal <id> was approved but applying it failed: … (vm_locked)`로 실패한다

### Requirement: 웹 카드는 주인의 확인을 받아 승인한다

웹 화면은 승인과 거절 단추를 대화의 주인에게만 보이고, 막힌 카드의 승인 단추를 끄며, 승인은 대상·경고·요청을 보이는 확인 대화상자를 거쳐 그 카드의
지문을 보내야 한다(SHALL).

#### Scenario: 확인하고 승인

- **WHEN** 주인이 "승인…"을 누르고 대화상자에서 승인한다
- **THEN** 몸은 그 카드의 `preview_hash` 하나이고, 대화상자에서 승인하기 전에는 요청이 가지 않는다

#### Scenario: 그사이 바뀌었다

- **WHEN** 서버가 409 `proposal_stale`을 준다
- **THEN** 대화상자가 닫히고 새 카드로 바뀌며, 다시 승인하면 새 지문을 보낸다

#### Scenario: 초안

- **WHEN** `create_draft` 카드를 주인이 본다
- **THEN** 승인 단추가 없고 "작성기에서 열기"가 그 만들기 작성기를 값을 채워 열며, 만들기 요청은 사람이 만들기를 눌러야 간다
- **AND** 클러스터가 `ai-create-draft`를 모르면 "작성기에서 열기"가 없다

#### Scenario: 끝난 카드의 링크

- **WHEN** `applied`인 카드와 `result.code`가 `unknown_outcome`인 카드를 본다
- **THEN** 앞의 것에는 그 Task로 가는 "작업 보기", 뒤의 것에는 "작업 목록" 링크가 있고, 둘 다 승인 단추가 없다

#### Scenario: 서버가 승인을 거절했다

- **WHEN** 승인이 409 `proposal_invalid`로 끝난다
- **THEN** 대화상자가 열린 채 까닭과 바뀐 것이 없다는 글을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 제안을 내는 것은 아무것도 바꾸지 않는다 | `crates/orbivisor-api/src/ai/proposal.rs::propose`, `crates/orbivisor-api/src/ai/proposal.rs::tool_result`, `crates/orbivisor-api/src/ai/tools/dispatch.rs::propose_change`, `crates/orbivisor-api/src/ai/tools/dispatch.rs::AI_ROUTES` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver`, `crates/orbivisor-api/tests/ai_proposals.rs::instructions_inside_a_vm_description_cannot_change_anything`, `crates/orbivisor-api/tests/ai_tools.rs::running_every_tool_changes_nothing` | 시험 |
| 권한과 기능이 있어야 제안을 다룬다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/ai/api.rs::ready` | `crates/orbivisor-api/tests/ai_chat.rs::nothing_runs_while_disabled_or_upgrading`, `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver` | 시험 |
| 승인 때 부를 요청은 제안을 만들 때 서버가 정한다 | `crates/orbivisor-api/src/ai/proposal.rs::route_of`, `crates/orbivisor-api/src/ai/proposal.rs::propose` | `crates/orbivisor-api/tests/ai_proposals.rs::every_kind_goes_through_its_preview_and_the_normal_api`, `crates/orbivisor-api/src/ai/proposal.rs::inputs_map_to_the_five_routes` | 시험 |
| 카드의 미리 보기는 서버가 종류마다 정한 계산이다 | `crates/orbivisor-api/src/ai/proposal.rs::preview`, `crates/orbivisor-api/src/ai/proposal.rs::firing_now`, `crates/orbivisor-api/src/ai/proposal.rs::coded_simulate_warnings` | `crates/orbivisor-api/tests/ai_proposals.rs::every_kind_goes_through_its_preview_and_the_normal_api`, `crates/orbivisor-api/src/ai/proposal.rs::simulate_warnings_get_codes` | 시험 |
| 매니페스트 제안은 정한 종류만 받는다 | `crates/orbivisor-api/src/ai/proposal.rs::documents`, `crates/orbivisor-api/src/ai/proposal.rs::ALLOWED_KINDS` | `crates/orbivisor-api/src/ai/proposal.rs::only_listed_manifest_kinds_can_be_proposed`, `crates/orbivisor-api/src/ai/proposal.rs::stored_requests_are_revalidated` | 시험 |
| 비밀과 부팅 코드는 제안으로 바꿀 수 없다 | `crates/orbivisor-api/src/ai/proposal.rs::check_document`, `crates/orbivisor-api/src/ai/proposal.rs::check_plan_secrets`, `crates/orbivisor-api/src/ai/proposal.rs::sensitive_paths` | `crates/orbivisor-api/tests/ai_proposals.rs::secrets_cannot_be_proposed_and_cards_carry_server_warnings`, `crates/orbivisor-api/tests/ai_proposals.rs::a_vm_that_has_ssh_keys_can_still_get_other_fields_proposed`, `crates/orbivisor-api/src/ai/proposal.rs::documents_with_secrets_boot_code_or_reserved_labels_are_refused`, `crates/orbivisor-api/src/ai/proposal.rs::plans_that_touch_secret_paths_are_refused` | 시험 |
| 권한은 대상을 읽거나 미리 보기를 돌리기 전에 본다 | `crates/orbivisor-api/src/ai/proposal.rs::check_route`, `crates/orbivisor-api/src/ai/proposal.rs::propose`, `crates/orbivisor-api/src/authz_routes.rs::check`, `crates/orbivisor-api/src/declarative/plan.rs::forbidden` | `crates/orbivisor-api/tests/ai_proposals.rs::permission_comes_first_and_hidden_names_do_not_leak` | 시험 |
| 검사에 걸린 미리 보기는 막힌 카드로 남는다 | `crates/orbivisor-api/src/ai/proposal.rs::previewed`, `crates/orbivisor-api/src/ai/proposal.rs::preview` | `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals`, `crates/orbivisor-api/tests/ai_proposals.rs::secrets_cannot_be_proposed_and_cards_carry_server_warnings` | 시험 |
| 카드의 경고는 서버가 계산한다 | `crates/orbivisor-api/src/ai/proposal.rs::warnings`, `crates/orbivisor-api/src/ai/proposal.rs::step_warnings`, `crates/orbivisor-api/src/ai/service.rs::with_external_warning` | `crates/orbivisor-api/src/ai/proposal.rs::warnings_come_from_the_request_and_the_preview`, `crates/orbivisor-api/tests/ai_mcp_client.rs::external_tools_are_allowlisted_masked_wrapped_and_warned` | 시험 |
| 대기 중 제안은 대화 하나에 다섯까지다 | `crates/orbivisor-api/src/ai/proposal.rs::MAX_PENDING`, `crates/orbivisor-api/src/ai/service.rs::add_proposal` | `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals` | 시험 |
| 제안은 15분 뒤 만료된다 | `crates/orbivisor-api/src/ai/proposal.rs::PROPOSAL_TTL`, `crates/orbivisor-api/src/ai/service.rs::expire_proposals` | `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals`, `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver` | 시험 |
| 만들기 초안은 승인할 수 없다 | `crates/orbivisor-api/src/ai/proposal.rs::create_body`, `crates/orbivisor-api/src/ai/proposal.rs::check_create_body`, `crates/orbivisor-api/src/ai/proposal.rs::not_approvable`, `crates/orbivisor-api/src/ai/service.rs::proposal_act` | `crates/orbivisor-api/tests/ai_proposals.rs::creation_drafts_are_checked_and_never_executed`, `crates/orbivisor-api/src/ai/proposal.rs::creation_drafts_are_typed_by_their_resource` | 시험 |
| 초안은 모든 노드가 알 때만 낸다 | `crates/orbivisor-api/src/ai/proposal.rs::propose`, `crates/orbivisor-types/src/node.rs::AI_CREATE_DRAFT`, `web/src/composer/Composer.tsx::Composer`, `web/src/composer/Launcher.tsx` | `crates/orbivisor-api/tests/ai_proposals.rs::creation_drafts_are_checked_and_never_executed`, `web/src/assistant/CreateDraft.test.tsx`, `web/src/layout/HeaderTools.test.tsx` | 시험 |
| 제안은 그 대화를 다룰 수 있는 자격 증명에만 보인다 | `crates/orbivisor-api/src/ai/proposal.rs::call`, `crates/orbivisor-api/src/ai/service.rs::allows`, `crates/orbivisor-api/src/ai/api.rs::get_proposal` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver`, `crates/orbivisor-api/tests/ai_proposals.rs::a_scoped_token_cannot_borrow_proposals_and_applies_with_its_own_scope` | 시험 |
| 승인은 사람이 본 카드에 묶인다 | `crates/orbivisor-api/src/ai/proposal.rs::approve`, `crates/orbivisor-api/src/ai/service.rs::proposal_act`, `crates/orbivisor-types/src/ai.rs::AiApprove` | `crates/orbivisor-api/tests/ai_proposals.rs::approval_is_bound_to_the_shown_preview_and_applies_at_most_once` | 시험 |
| 승인 직전 미리 보기가 달라졌으면 적용하지 않는다 | `crates/orbivisor-api/src/ai/proposal.rs::approve`, `crates/orbivisor-api/src/ai/proposal.rs::preview_hash`, `crates/orbivisor-api/src/ai/proposal.rs::APPROVE_PREVIEW_TIMEOUT` | `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals`, `crates/orbivisor-api/src/ai/proposal.rs::the_hash_follows_the_diff_only` | 시험 |
| 제안이 만들 수 없는 저장 요청은 실행하지 않는다 | `crates/orbivisor-api/src/ai/proposal.rs::validate_request`, `crates/orbivisor-api/src/ai/proposal.rs::approve` | `crates/orbivisor-api/tests/ai_proposals.rs::approval_is_bound_to_the_shown_preview_and_applies_at_most_once`, `crates/orbivisor-api/src/ai/proposal.rs::stored_requests_are_revalidated` | 시험 |
| 승인하지 못한 제안은 대기로 남는다 | `crates/orbivisor-api/src/ai/proposal.rs::approve`, `crates/orbivisor-api/src/ai/proposal.rs::check_route` | `crates/orbivisor-api/tests/ai_proposals.rs::permission_comes_first_and_hidden_names_do_not_leak`, `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals` | 시험 |
| 승인한 사람의 권한으로 보통 API에 적용한다 | `crates/orbivisor-api/src/ai/proposal.rs::approve`, `crates/orbivisor-api/src/ai/proposal.rs::ApprovalTag`, `crates/orbivisor-api/src/ai/proposal.rs::reason` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver`, `crates/orbivisor-api/tests/ai_proposals.rs::a_scoped_token_cannot_borrow_proposals_and_applies_with_its_own_scope` | 시험 |
| 한 제안은 많아야 한 번 적용된다 | `crates/orbivisor-api/src/ai/service.rs::proposal_act`, `crates/orbivisor-api/src/ai/proposal.rs::CLAIM_TTL` | `crates/orbivisor-api/tests/ai_proposals.rs::approval_is_bound_to_the_shown_preview_and_applies_at_most_once` | 시험 |
| 결과를 모르는 적용은 다시 하지 않는다 | `crates/orbivisor-api/src/ai/service.rs::expire_proposals`, `crates/orbivisor-api/src/ai/service.rs::unknown_outcome`, `crates/orbivisor-api/src/ai/proposal.rs::refreshing` | `crates/orbivisor-api/tests/ai_proposals.rs::approval_is_bound_to_the_shown_preview_and_applies_at_most_once`, `crates/orbivisor-api/src/ai/proposal.rs::a_slow_apply_keeps_refreshing_its_claim` | 시험 |
| 적용 결과를 제안에 적는다 | `crates/orbivisor-api/src/ai/proposal.rs::approve`, `crates/orbivisor-api/src/ai/service.rs::proposal_act` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver` | 시험 |
| 거절은 아무것도 바꾸지 않는다 | `crates/orbivisor-api/src/ai/api.rs::reject_proposal`, `crates/orbivisor-api/src/ai/service.rs::proposal_act` | `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals` | 시험 |
| 끝난 제안은 다음 차례에 한 번 알린다 | `crates/orbivisor-api/src/ai/service.rs::take_proposal_notes`, `crates/orbivisor-api/src/ai/proposal.rs::note` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver`, `crates/orbivisor-api/src/ai/proposal.rs::proposals_expire_when_read_and_report_once_resolved` | 시험 |
| 어느 노드로도 제안을 다룬다 | `crates/orbivisor-api/src/ai/proposal.rs::call`, `crates/orbivisor-api/src/ai/service.rs::conversation_call`, `crates/orbivisor-peer/src/ai.rs::AiProposalAct` | `crates/orbivisor-api/tests/two_nodes.rs::ai_proposals_are_approved_through_any_node` | 시험 |
| 제안의 일은 단계마다 감사에 남는다 | `crates/orbivisor-api/src/ai/tools/dispatch.rs::propose_change`, `crates/orbivisor-api/src/ai/api.rs::approve_proposal`, `crates/orbivisor-api/src/ai/api.rs::reject_proposal`, `crates/orbivisor-api/src/audit.rs::layer` | `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver`, `crates/orbivisor-api/tests/ai_proposals.rs::stale_blocked_rejected_limited_and_expired_proposals`, `crates/orbivisord/tests/web.rs::browser_asks_the_assistant_and_approves_its_proposal` | 시험 |
| CLI는 서버의 카드를 보인다 | `crates/orbivisorctl/src/ask.rs::print_card`, `crates/orbivisorctl/src/ask.rs::warning_text`, `crates/orbivisorctl/src/ask.rs::ProposalCmd` | `crates/orbivisorctl/src/ask.rs::each_proposal_kind_has_a_card_from_the_server_preview`, `crates/orbivisorctl/src/ask.rs::server_warnings_lead_the_card`, `crates/orbivisorctl/src/ask.rs::warnings_are_drawn_from_their_code`, `crates/orbivisorctl/src/ask.rs::conversations_proposals_and_usage` | 시험 |
| CLI 승인은 보인 카드만 승인한다 | `crates/orbivisorctl/src/ask.rs::approve`, `crates/orbivisorctl/src/ask.rs::confirm_from` | `crates/orbivisorctl/src/ask.rs::approve_shows_the_preview_and_asks`, `crates/orbivisorctl/src/ask.rs::a_stale_proposal_shows_the_new_preview_and_asks_again`, `crates/orbivisorctl/src/ask.rs::blocked_resolved_and_failed_approvals_fail` | 시험 |
| 웹 카드는 주인의 확인을 받아 승인한다 | `web/src/assistant/ProposalCard.tsx::ProposalCard` | `web/src/assistant/ProposalCard.test.tsx`, `web/src/assistant/CreateDraft.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 84와 설계 `docs/superpowers/specs/2026-12-02-ai-ops-design.md` §6: 제안 종류 넷, 미리 보기, 승인·거절, 만료. 같은 문서의 84-5·리뷰 기록이
    지문(`preview_hash`), 저장 요청 재검사, 비밀 칸, 결과 모름, 토큰의 제안 범위를 더했고, 84-6이 CLI, 84-9가 경고의 `code`를 정했다.
  - 만들기 개편 CX-12(`docs/superpowers/specs/2026-12-06-create-ux-design.md` §9): 승인 없는 종류 `create_draft`와 기능 `ai-create-draft`.
  - 계획 125: MCP로 낸 제안을 토큰 없는 새 대화에 두는 것, 경고 `external_context`.
  - 계획 84 실행 기록은 2026-12-03에 실험실에서 가짜 Anthropic 서버로 질문부터 승인까지 확인했다고 적는다. 제안 흐름을 실제 장비에서 확인하지
    못했다고 적은 문서는 찾지 못했다. 초안은 개발 서버와 가짜 API로 찍은 화면 기록만 있다(만들기 개편 계획의 CX-12).
- **문서와 코드의 차이**:
  - `docs/guide/assistant.md#제안과-승인` — 낼 수 있는 제안이 넷이다 — 코드는 `create_draft`까지 다섯이다. 초안은 `docs/guide/web-ui.md`에만 있다.
  - 같은 절 — "승인은 사람이" — API 토큰도 그 토큰이 만든 대화의 제안을 승인할 수 있다(`approve_proposal`의 설명과 시험이 이 동작을 정한다).
    `POST /mcp`로 낸 제안만 그 토큰이 승인할 수 없다.
  - 같은 절 — 권한이 없는 바꾸기는 제안도 되지 않는다 — `apply`는 경로표 규칙이 처리기에 맡겨져 있어, 권한이 모자란 문서는 `forbidden` 문제가 달린
    막힌 단계가 되고 승인할 수 없는 카드로 남는다. 볼 수 있지만 바꿀 수 없는 객체의 `history_restore`도 같다
    (`crates/orbivisor-api/src/declarative/plan.rs::forbidden`, 코드로만 확인).
  - 같은 절 — 경고의 보기로 "백업 보존 줄이기"를 든다 — 이미 있는 `keep`의 어느 칸이 바뀌어도, 늘려도 `backup_keep_fewer`가 붙는다
    (`crates/orbivisor-api/src/ai/proposal.rs::step_warnings`).
  - 같은 절 — "CLI로 보기"가 같은 일을 하는 명령을 보인다 — 웹은 `orbivisorctl ai approve <id>`를 보인다. 승인을 CLI로 하는 명령이다.
  - 같은 문서 "문제 해결" — `proposal_not_approvable`과 `proposal_preview_failed`가 없다.
  - 같은 표 — `proposal_busy`에도 도우미에게 다시 제안을 받으라고 한다 — 다른 승인이 끝나거나 잡은 지 120초가 지나면 풀리는 상태이고, CLI는
    `try again in a moment`라고 한다(`crates/orbivisorctl/src/ask.rs::explain`).
  - API 설명 — `approve_proposal`의 설명에 400 `proposal_not_approvable`, 409 `proposal_invalid`, 409 `proposal_preview_failed`가 없고 `AiWarning.code`의
    설명에 `external_context`, `sim_drain_local_disks`, `sim_failed_nodes`가 없다 — 코드는 모두 낸다.
  - 같은 문서 CLI 절 — 한국어 터미널이면 카드의 경고가 한국어다 — CLI의 한국어 표에 `external_context`가 없어 이 경고는 영어로 나온다
    (`crates/orbivisorctl/src/ask.rs::WARNINGS_KO`).
  - 설계 §6.4 — 변경 이유 `AI 제안 {id} 승인` — 코드는 `AI proposal {id} approved`다(안내서와 같은 설계의 뒤쪽 "변경 이유·감사(84-5)"는 코드와 같다).
- **시험이 없는 시나리오**:
  - 제안을 내는 것은 아무것도 바꾸지 않는다 — "10초 안에 끝나지 않는 미리 보기"
  - 권한과 기능이 있어야 제안을 다룬다 — "권한이 없다"의 403(401은 승인만 시험한다), "제안 도구 묶음을 껐다"
  - 승인 때 부를 요청은 제안을 만들 때 서버가 정한다 — "노드를 고른 이동"
  - 카드의 미리 보기는 서버가 종류마다 정한 계산이다 — "노드 비우기"의 `use_load`와 `readiness`, "지금 울릴 대상을 계산하지 못했다"
  - 매니페스트 제안은 정한 종류만 받는다 — "되돌리기의 종류"(시험은 저장된 요청의 재검사만 본다)
  - 권한은 대상을 읽거나 미리 보기를 돌리기 전에 본다 — "처리기가 권한을 보는 적용"(시험은 막힌 카드가 있으면 승인이 400인지만 본다)
  - 검사에 걸린 미리 보기는 막힌 카드로 남는다 — "업그레이드 중", "옮기지 못하는 VM이 남는 비우기"
  - 카드의 경고는 서버가 계산한다 — "전원과 비우기"의 `vm_reboot`(`vm_shutdown`과 `node_drain`은 문구만 시험한다), "켜진 VM과 관찰 모드"
  - 제안은 15분 뒤 만료된다 — "바뀐 제안의 만료"(시험은 새 `expires`가 앞서지 않는지만 본다), "적용하는 사이에 만료 시각이 지났다"
  - 만들기 초안은 승인할 수 없다 — "미리 볼 수 있는 초안"의 `ha-check`, "초안의 미리 보기가 실패한다", "작성기에서 연 초안"
  - 제안은 그 대화를 다룰 수 있는 자격 증명에만 보인다 — "토큰의 대화를 세션으로 승인한다"
  - 승인 직전 미리 보기가 달라졌으면 적용하지 않는다 — "달라져도 되는 값"의 `readiness`와 `warnings`, "다시 돌리지 못했다"
  - 한 제안은 많아야 한 번 적용된다 — "승인하던 노드가 적용 전에 멈췄다", "잡은 것을 잃은 승인"
  - 결과를 모르는 적용은 다시 하지 않는다 — "오래 걸리는 적용"의 집 노드 쪽(시험은 새로 고치는 횟수만 본다), "닫힌 뒤에 온 결과"
  - 적용 결과를 제안에 적는다 — "보통 API가 거절했다", "Task가 나중에 실패한다", "집 노드에 결과를 적지 못했다"
  - CLI는 서버의 카드를 보인다 — "한국어 터미널의 경고"의 환경 변수(시험은 한국어 글만 본다)
- **다루지 않는 것**:
  - 도구의 읽기 — `ai-tools`. 대화 만들기·보기·지우기, 감사 줄 `ai.tool`·`ai.message`, 집 노드 찾기와 503 `node_unreachable`, 대화 요청의 권한과 기능, 명령 `ask`와 카드가 섞인 `ai show` — `ai-chat`
  - 도우미가 꺼져 있을 때 제안 읽기·승인·거절의 404 `ai_disabled`, 도구 묶음 `proposals`와 가리기를 켜고 끄는 설정 — `ai-settings`. 가리는 방법과 질문 하나의 도구 한도 — `ai-tools`. `POST /mcp`의 응답과 `detail`, 토큰이 MCP로 낸 제안을 누가 읽고
    승인하는지, 바깥 MCP 서버 — `ai-mcp`
  - `POST /apply`의 계획·적용 — `declarative-apply`, 가지치기 — `apply-sets`. 되돌리기와 이력 — `config-history`
  - VM 전원과 dry run의 응답 — `vm-power`. 이동의 검사 — `live-migration`. 노드 비우기 — `node-maintenance`. 비우기 미리 보기의 시뮬레이션 — `ha-simulation`
  - 감사 줄의 공통 칸과 읽기 — `audit-recording`, `audit-log`. 경로표 규칙의 판정 — `effective-permissions`
  - 초안을 받는 작성기의 만들기 요청 — 그 리소스의 capability(`networks`, `load-balancers`, `ha-groups`, `ha-checks`, `backup-jobs`, `alert-rule-builder`, `placement-rules`)
- **남은 의문**:
  - 결함 의심: 집 노드가 다른 노드면 초안 승인의 오류 코드가 바뀐다. 지금 동작 — 집 노드가 낸 400 `proposal_not_approvable`을 받은 노드가 노드 사이
    오류 표로 옮기는데 표에 이 코드가 없어 400 `ai_error`로 답한다. 의심하는 까닭 — 집 노드로 직접 부르면 `proposal_not_approvable`이고, 같은 표에
    다른 제안 코드(`proposal_stale`·`proposal_invalid`·`proposal_expired`·`proposal_resolved`·`proposal_busy`)는 있다. 앵커 —
    `crates/orbivisor-api/src/ai/service.rs::from_fault`, `crates/orbivisor-api/src/ai/proposal.rs::not_approvable`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 미리 보기가 달라진 제안에서 `external_context` 경고가 사라진다. 지금 동작 — 제안을 만들 때는 대화 기록을 보고 이 경고를 더하지만, 승인
    직전에 달라져 `stale`이 되면 요청과 미리 보기만으로 다시 계산한 경고로 통째로 바꾼다. 다시 승인할 카드에는 바깥 자료를 썼다는 경고가 없다. 의심하는
    까닭 — 안내서와 계획 125는 바깥 결과를 본 대화의 제안에 이 경고가 붙는다고 한다. 앵커 —
    `crates/orbivisor-api/src/ai/service.rs::with_external_warning`, `crates/orbivisor-api/src/ai/service.rs::proposal_act`,
    `crates/orbivisor-api/src/ai/proposal.rs::approve`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 도구 설명이 늘 거절되는 제안을 권한다. 지금 동작 — 도구 `flows`의 설명은 규칙을 바꾸려면 `SecurityGroup` 매니페스트를
    `propose_change`로 내라고 하지만 `apply` 제안은 `SecurityGroup`을 받지 않는다. 의심하는 까닭 — 안내서는 보안 그룹을 제안할 수 없는 것으로 든다.
    앵커 — `crates/orbivisor-api/src/ai/tools/mod.rs::all`, `crates/orbivisor-api/src/ai/proposal.rs::ALLOWED_KINDS`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 네트워크·부하 분산기 초안은 만들 권한을 보지 않는다. 지금 동작 — `POST /networks`와 `POST /load-balancers`의 경로표 규칙은 권한을
    처리기에 맡기는데 초안은 그 처리기를 부르지 않아, 만들 권한이 없는 사용자에게도 카드가 생긴다. 아무것도 만들어지지 않고 작성기에서 만들 때
    거절된다. 의심하는 까닭 — 다른 다섯 리소스는 초안을 낼 때 거절되고, 만들기 개편 계획의 CX-12 기록은 그 `POST`의 규칙으로 권한을 먼저 본다고
    한다. 앵커 — `crates/orbivisor-api/src/ai/proposal.rs::check_route`, `crates/orbivisor-api/src/authz_routes.rs::check`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 사람이 써서 만든 초안을 모델은 결정 없이 만료됐다고 듣는다. 지금 동작 — "작성기에서 열기"는 서버에 알리지 않아, 거절하지 않은 초안은
    만료되고 다음 질문의 맥락에 `expired without a decision`이 들어간다. 의심하는 까닭 — 실제로는 사람이 그 초안으로 만들었을 수 있다. 앵커 —
    `web/src/assistant/ProposalCard.tsx::ProposalCard`, `crates/orbivisor-api/src/ai/proposal.rs::note`. 코드로만 확인, 재현하지 않음.
  - 의문: 막힌 이동 제안의 요청에는 노드 id가 아니라 모델이 준 이름이 남는다. `target_node`를 준 이동이 409로 막히면 대상을 고정하지 않고, `stale`로
    바뀔 때도 요청은 고치지 않아 막힌 까닭이 사라진 뒤의 승인은 그 이름으로 옮긴다. 주석은 준 이름도 id로 고정한다고 한다
    (`crates/orbivisor-api/src/ai/proposal.rs::propose`, `crates/orbivisor-api/src/ai/service.rs::proposal_act`). 코드로만 확인.
  - 의문: 승인 직전 미리 보기와 적용 요청은 따로 처리되고, 적용 요청에는 그 미리 보기의 리비전이 없다. 둘 사이에 대상이 바뀌면 보통 API의 검사만 본다. 이
    틈을 받아들인 것인지 적은 문서는 찾지 못했다(`crates/orbivisor-api/src/ai/proposal.rs::approve`). 제안이 저장하는 `basis_revision`을 읽어 쓰는 곳도
    찾지 못했다.
  - 의문(`Q-1698`): 제안의 결과를 모델이 끝내 듣지 못할 수 있다. 다음 질문을 시작할 때 결과를 알린 것으로 적으므로, 그 질문이 취소·오류·시한·모델의 거절·노드 재시작으로 끝나 기록에서 잘리면 다시 알리지 않는다.
    카드에는 결과가 보인다. `crates/orbivisor-api/src/ai/service.rs::take_proposal_notes` `crates/orbivisor-api/src/ai/turn.rs::run`. 코드로만 확인, 재현하지 않음.
