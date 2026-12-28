# vmware-migration

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 72, 80, 113, 121 · 안내서 `docs/guide/backup.md#vcenter-일괄-이전과-따뜻한-이전`

## Purpose

이전 계획(종류 `vmware-migration`)은 저장한 vCenter·ESXi 원본의 VM 여러 대를 같은 매핑 규칙으로 Orbivisor에 옮기는 묶음이다. 운영자는 초안을
만들어 시작하고, 시작한 뒤에는 멈추고 잇고 취소하며 보고서로 결과를 본다. API와 `orbivisorctl vmware migration`, 웹의 이전·가져오기 화면이
같은 계획을 다룬다.

## Requirements

### Requirement: 계획은 루트의 권한으로 읽고 쓴다

API는 계획의 목록·조회·보고서에 루트의 `system.read`를, 만들기·바꾸기·지우기·미리 확인과 모든 동작에 루트의 `vm.create`를 요구해야 한다(SHALL).

#### Scenario: viewer

- **GIVEN** operator가 계획 `op1`을 만들었다
- **WHEN** `viewer` 사용자가 `GET /vmware-migrations/{key}`, `POST /vmware-migrations`, `POST /vmware-migrations/{key}/actions/start`를 부른다
- **THEN** 조회는 200이고 만들기와 시작은 403이다

#### Scenario: 나머지 읽기와 쓰기

- **WHEN** 같은 사용자가 `GET /vmware-migrations`와 `GET /vmware-migrations/{key}/report`, 그리고 `PATCH /vmware-migrations/{key}`와
  `DELETE /vmware-migrations/{key}`를 부른다
- **THEN** 앞의 둘은 받고 뒤의 둘은 403이다

### Requirement: 규칙이 가리키는 폴더의 권한도 있어야 한다

API는 계획을 만들거나 바꿀 때 폴더 규칙과 보낸 VM의 덮어쓰기가 가리키는 폴더마다 `vm.create`를 요구하고, 폴더 규칙이 `mirror`이면 그 `under`(없으면
루트)의 `inventory.folder`도 요구해야 한다(SHALL).

#### Scenario: 폴더를 만들 권한이 없다

- **GIVEN** 사용자가 루트의 `vm.create`와 `system.read`는 있고 폴더 `prod`의 `inventory.folder`는 없다
- **WHEN** 규칙 `folders`를 `{"kind": "mirror", "under": <prod의 id>}`로 `POST /vmware-migrations`를 부른다
- **THEN** 403이고 계획은 생기지 않는다

#### Scenario: 폴더를 모르는 노드가 있다

- **GIVEN** 기능 `folders`를 알리지 않은 노드가 있다
- **WHEN** 폴더를 가리키는 규칙이나 덮어쓰기로 만들기를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 볼 수 없는 폴더

- **WHEN** 권한이 모자란 그 폴더를 사용자가 볼 수도 없다
- **THEN** 403이 아니라 404다

#### Scenario: 규칙을 보내지 않은 바꾸기

- **GIVEN** 계획의 규칙이 `mirror`이고 사용자에게 그 `under`의 `inventory.folder`가 없다
- **WHEN** 한도만 담아 `PATCH /vmware-migrations/{key}`를 부른다
- **THEN** 지금 규칙의 폴더도 다시 보므로 거절하고 한도는 바뀌지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 계획을 앞으로 움직인다

API는 `vmware-migrate`를 알리지 않은 노드가 하나라도 있으면 만들기·바꾸기·미리 확인·시작·이어 가기·실패한 VM 다시 하기를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** `vmware-migrate`를 알리지 않은 노드가 있다
- **WHEN** `POST /vmware-migrations`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 멈추고 치우는 동작

- **GIVEN** 같은 클러스터에 도는 계획이 있다
- **WHEN** 멈춤·취소·지우기·조회·보고서를 부른다
- **THEN** 기능을 보지 않고 받는다

### Requirement: 만들기는 초안 계획과 항목을 함께 남긴다

API는 `POST /vmware-migrations`를 받으면 단계가 `draft`인 계획 하나와 VM마다 항목(`vmware-vm`) 하나를 만들고, 항목 하나라도 만들지 못하면 만든 것을
모두 지우고 오류로 답해야 한다(SHALL).

#### Scenario: VM 두 대

- **WHEN** 원본 `vc1`의 `web01`과 `db01`로 `wave1`을 만든다
- **THEN** 201이고 `migration.status.phase`는 `draft`, `migration.status.counts`는 `{"draft": 2}`다
- **AND** `vms`는 `wave1-db01`, `wave1-web01`이고 저마다 `status.source`에 원본의 요약이 있다

#### Scenario: 한 VM이 다른 계획에 있다

- **GIVEN** `web01`이 끝나지 않은 다른 계획에 있다
- **WHEN** 그 VM을 둘째로 넣어 `wave2`를 만든다
- **THEN** 409이고 `wave2`도 그 첫째 VM의 항목도 남지 않는다

#### Scenario: 없는 원본

- **WHEN** `source`에 없는 이름을 적는다
- **THEN** 400 `source_not_found`다

#### Scenario: 같은 이름의 계획

- **GIVEN** 계획 `wave1`이 있다
- **WHEN** 다른 VM으로 `wave1`을 또 만든다
- **THEN** 409 `name_taken`이고 새 항목은 생기지 않는다

#### Scenario: 답의 모양

- **WHEN** 만들기·바꾸기·시작·멈춤·이어 가기·취소와 `GET /vmware-migrations/{key}`를 부른다
- **THEN** 앞의 여섯은 `migration`과 이름순의 `vms`를 함께 답하고, 조회는 계획만 답해 VM은 `/vmware-vms?migration=<계획>`으로 읽는다

### Requirement: 원본 VM은 참조로 인벤토리에서 찾는다

API는 더할 VM의 `ref`를 원본 인벤토리의 managed object id, 인벤토리 경로, `instanceUuid` 차례로 찾고 어느 것도 아니면 400 `vmware_vm_not_found`로
거절해야 한다(SHALL).

#### Scenario: 경로와 id를 섞는다

- **WHEN** 한 VM은 `DC1/vm/Prod/web01`로, 다른 VM은 `vm-…` 꼴의 id로 적는다
- **THEN** 201이고 항목마다 `spec.source_ref`에 찾은 VM의 id가 있다

#### Scenario: 없는 VM

- **WHEN** `ref`가 `vm-nope`이다
- **THEN** 400 `vmware_vm_not_found`다

#### Scenario: 쓸 수 없는 VM

- **WHEN** 같은 VM을 두 번 적거나 `instanceUuid`가 없는 VM을 적는다
- **THEN** 400 `invalid_vmware_migration`이다

### Requirement: 원본 VM 하나는 끝나지 않은 항목 하나에만 든다

API는 원본 VM의 `instanceUuid`를 가진 항목이 다른 계획에 `finalized`·`reverted`·`cancelled`가 아닌 상태로 있으면 그 VM을 넣는 요청을 409
`vm_in_migration`으로 거절해야 한다(SHALL).

#### Scenario: 다른 계획이 잡고 있다

- **GIVEN** `web01`이 `draft` 계획 `wave1`에 있다
- **WHEN** 새 계획에 `web01`을 넣는다
- **THEN** 409 `vm_in_migration`이고 글에 `vmware-migration "wave1"`이 있다

#### Scenario: 취소한 뒤

- **GIVEN** `wave1`을 취소해 항목이 `cancelled`다
- **WHEN** 같은 VM으로 새 계획을 만든다
- **THEN** 201이다

#### Scenario: 같은 계획에 이미 있다

- **GIVEN** `paused` 계획 `wave1`에 `web01`의 항목이 있다(취소한 항목이어도 같다)
- **WHEN** `add_vms`로 `web01`을 또 더한다
- **THEN** 400 `invalid_vmware_migration`이고 글에 `is in the plan twice`가 있다

### Requirement: 대상 이름은 원본 이름을 다듬어 짓는다

API는 `target_name`이 없는 VM의 대상 이름을 원본 이름의 소문자 영문·숫자만 남기고 나머지를 `-`로 바꾼 63자까지의 이름으로 짓고, 한 계획에서 대상
이름이 겹치면 400 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 이름을 다듬는다

- **WHEN** 원본 이름이 `Web 01 (prod)`이고 `target_name`이 없다
- **THEN** 대상 이름은 `web-01-prod`다

#### Scenario: 준 이름

- **WHEN** `target_name`을 `db`로 준다
- **THEN** `spec.target_name`은 `db`이고, `Bad Name`처럼 이름 규칙에 맞지 않으면 400 `invalid_vmware_migration`이다

#### Scenario: 항목 이름이 겹친다

- **GIVEN** 항목 이름은 `<계획>-<다듬은 원본 이름>`(63자까지)이고 대상 이름이 `web`인 `wave1-web`이 이미 있다
- **WHEN** 이름이 `web`인 다른 원본 VM을 `target_name` `web-b`로 `wave1`에 더한다
- **THEN** 항목 이름은 `wave1-web-2`다
- **AND** `target_name`을 주지 않으면 대상 이름이 먼저 겹쳐 400 `name_taken`이다

### Requirement: 계획의 값은 기본값을 채우고 정한 범위만 받는다

API는 주지 않은 한도·주기·전환 값을 기본값으로 채우고, 범위를 벗어난 값과 겹치는 매핑, VM 1~200대가 아닌 계획을 400 `invalid_vmware_migration`으로 거절해야
한다(SHALL).

#### Scenario: 기본값

- **WHEN** 원본과 `mode`만 준다
- **THEN** `limits`는 `max_parallel` 4, `max_per_host` 2, `max_per_node` 2, `streams_per_disk` 4이고 `sync`는 `interval_min` 60, `stop_after_days`
  14다
- **AND** `cutover`는 `shutdown` `guest`, `shutdown_timeout_s` 600, `protect_source` 참이고 규칙의 `keep_macs`·`reserve_ips`·`start_after`는 참이다

#### Scenario: 범위

- **WHEN** `max_parallel`·`max_per_host`·`max_per_node`가 1~64, `streams_per_disk`가 1~16, `bandwidth_mib_s`가 1~100000, `interval_min`이 5~1440,
  `stop_after_days`가 0~365, `shutdown_timeout_s`가 30~3600, `max_final_delta_gib`가 1~1048576을 벗어난다
- **THEN** 400 `invalid_vmware_migration`이고 글에 칸 이름과 범위가 있다
- **AND** 칸의 정수 타입에도 들지 않는 값(`streams_per_disk` 300, 음수)은 본문을 풀 때 400 `invalid_request`이고 범위 글이 없다

#### Scenario: 겹치는 매핑

- **WHEN** `rules.networks`에 `from`이 같은 줄이 둘 있다
- **THEN** 400 `invalid_vmware_migration`이고 글에 `twice`가 있다

#### Scenario: VM의 수

- **WHEN** `vms`가 비었거나 201대다
- **THEN** 400 `invalid_vmware_migration`이다

#### Scenario: 지난 예약 시각

- **WHEN** `cutover.at`이 이미 지난 시각이다
- **THEN** 거절하지 않고 그대로 저장한다

### Requirement: 시작과 이어 가기는 초안 항목을 다시 확인해 받아들인다

API는 계획을 시작하거나 이을 때 `draft` 항목이 있으면 인벤토리를 새로 읽어 미리 확인하고, 통과한 항목은 `pending`으로, 막힌 항목은 까닭을 적은 `failed`로 두고 계획을
`running`으로 바꿔야 한다(SHALL).

#### Scenario: 한 VM이 막혔다

- **GIVEN** `web01`에 사용자 스냅샷이 있고 `db01`은 문제가 없다
- **WHEN** `POST /vmware-migrations/{key}/actions/start`를 부른다
- **THEN** 200이고 `phase`는 `running`, `counts`는 `{"failed": 1, "pending": 1}`이다
- **AND** `web01`의 `error`에 `vmware_snapshots`가 있고 `db01`의 `spec.node`에 고른 노드가 적힌다

#### Scenario: 멈춘 사이 더한 VM

- **GIVEN** `paused` 계획에 VM을 더해 그 항목이 `draft`다
- **WHEN** `POST /vmware-migrations/{key}/actions/resume`을 부른다
- **THEN** 더한 VM만 확인해 `pending`이나 `failed`로 두고 계획은 `running`이다

#### Scenario: 인벤토리를 읽지 못한다

- **WHEN** 시작할 때 원본에 닿지 않는다
- **THEN** 원본의 오류로 답하고 계획은 `draft`로 남는다

#### Scenario: 모든 VM이 막혔다

- **WHEN** 시작할 때 모든 항목이 막힌다
- **THEN** 그래도 200이고 계획은 `running`, 항목은 모두 `failed`다

### Requirement: 계획의 단계는 정한 차례로만 바뀐다

API는 시작을 `draft`에서, 멈춤을 `running`에서, 이어 가기를 `paused`에서만 받고 다른 단계이면 409로 거절해야 한다(SHALL).

#### Scenario: 두 번 시작한다

- **GIVEN** 계획이 `running`이다
- **WHEN** 시작을 다시 부른다
- **THEN** 409 `migration_not_draft`다

#### Scenario: 멈추고 잇는다

- **WHEN** `running` 계획에 `POST /vmware-migrations/{key}/actions/pause`, 이어서 이어 가기를 부른다
- **THEN** 둘 다 200이고 `phase`는 `paused`였다가 `running`이다

#### Scenario: 맞지 않는 단계

- **WHEN** `draft` 계획을 멈추거나 `running` 계획을 이어 가려 한다
- **THEN** 409 `migration_state`다

#### Scenario: 요청이 겹친다

- **WHEN** 계획을 읽은 뒤 단계를 적기 전에 다른 요청이 계획을 바꿨다
- **THEN** 409 `migration_busy`다

### Requirement: 멈추거나 시작하지 않은 계획만 바꾼다

API는 `PATCH /vmware-migrations/{key}`를 `draft`·`paused`에서만 받아 준 규칙·한도·주기·전환 정책과 더하고 뺄 VM만 바꾸고, 무엇이든 남긴 VM은 빼지 않아야 한다(SHALL).

#### Scenario: 도는 계획

- **WHEN** `running` 계획에 `{"remove_vms": ["web01"]}`을 보낸다
- **THEN** 409 `migration_running`이다

#### Scenario: 막힌 VM을 빼고 한도를 바꾼다

- **GIVEN** `paused` 계획의 `web01`이 미리 확인에서 막혀 `failed`다
- **WHEN** `{"remove_vms": ["web01"], "limits": {"max_parallel": 2}}`를 보낸다
- **THEN** 200이고 `vms`는 하나, `spec.limits.max_parallel`은 2다

#### Scenario: 시작한 VM

- **GIVEN** 항목에 대상 볼륨이나 우리 스냅샷, 우리가 켠 변경 추적이 남아 있거나, 상태가 `draft`·`pending`·`failed`가 아니다
- **WHEN** 그 VM을 뺀다
- **THEN** 409 `vm_started`다

#### Scenario: 낡은 revision이나 빈 계획

- **WHEN** `If-Match`가 지금 revision과 다르거나, 남는 VM이 없게 뺀다
- **THEN** 앞은 412 `revision_mismatch`, 뒤는 400 `invalid_vmware_migration`이다

#### Scenario: 묶음째 바꾼다

- **GIVEN** 규칙에 네트워크 줄이 둘 있고 `keep_macs`가 거짓이다
- **WHEN** `{"rules": {"default_pool": "bulk"}}`만 보낸다
- **THEN** 규칙 전체가 바뀌어 네트워크 줄은 없고 `keep_macs`는 기본값 참이다(`limits`·`sync`·`cutover`도 같다)
- **AND** 보내지 않은 묶음은 그대로다

#### Scenario: 바꿀 수 없는 값

- **WHEN** 본문에 `name`·`source`·`mode`·`labels`가 있다
- **THEN** 모르는 칸이라 400으로 거절한다

### Requirement: 멈춘 사이 바꾼 규칙은 이미 받아들인 VM에도 쓰인다

이전 Task는 회차와 전환을 할 때마다 계획의 지금 규칙을 읽어, 아직 만들지 않은 볼륨은 바뀐 풀 규칙으로, 전환 때 만드는 VM은 바뀐 네트워크·폴더·장치
규칙으로 정해야 한다(SHALL).

#### Scenario: 아직 복사하지 않은 VM

- **GIVEN** `web01`이 `pending`이고 계획을 멈춘 뒤 `default_pool`을 `fast`에서 `bulk`로 바꿨다
- **WHEN** 계획을 이어 첫 동기화가 돈다
- **THEN** 대상 볼륨은 `bulk`에 생긴다

#### Scenario: 복사를 시작한 VM

- **GIVEN** `web01`의 볼륨이 `fast`에 있고 계획을 멈춘 뒤 `default_pool`과 네트워크 규칙을 바꿨다
- **WHEN** 계획을 이어 다음 회차와 전환이 돈다
- **THEN** 볼륨은 `fast`에 그대로 있고 만든 VM의 NIC는 바뀐 네트워크에 붙는다

#### Scenario: 풀 규칙이 빠졌다

- **GIVEN** 복사를 시작한 VM의 데이터스토어에 맞는 규칙과 `default_pool`을 모두 뺐다
- **WHEN** 다음 회차가 돈다
- **THEN** 항목은 `failed`이고 `error`에 `pool_unmapped`가 있다

### Requirement: 취소는 시작하지 않은 VM만 바로 끝낸다

API는 `POST /vmware-migrations/{key}/actions/cancel`을 받으면 계획을 `cancelled`로 바꾸고, 남긴 것이 없는 `draft`·`pending`·`failed` 항목만 곧 `cancelled`로
두며, 전환한 VM은 그대로 두어야 한다(SHALL).

#### Scenario: 아직 복사하지 않은 VM

- **GIVEN** 항목이 `pending`이다
- **WHEN** 계획을 취소한다
- **THEN** 200이고 `phase`는 `cancelled`, `counts`는 `{"cancelled": 1}`이다

#### Scenario: 전환한 VM

- **GIVEN** 항목이 `done`이다
- **WHEN** 계획을 취소한다
- **THEN** 200이고 항목은 `done`, 만든 VM은 켜진 채, 원본은 꺼진 채다

#### Scenario: 원본 전원을 건드릴 VM

- **GIVEN** 되돌림이 실패해 `failed`인 항목이 있다
- **WHEN** 루트의 `system.read`와 `vm.create`만 가진 사용자가 계획을 취소한다
- **THEN** 대상 폴더의 `vm.power`가 없으므로 403이고 계획은 바뀌지 않는다

#### Scenario: 끝난 계획

- **WHEN** `finished`나 `cancelled` 계획을 취소한다
- **THEN** 409 `migration_state`다

### Requirement: 지우기는 끝났거나 시작하지 않은 계획만 받는다

API는 `DELETE /vmware-migrations/{key}`를 단계가 `draft`·`finished`·`cancelled`이고 모든 항목이 끝났거나 시작하지 않았을 때만 받아 계획과 항목만 지워야 한다(SHALL).

#### Scenario: 도는 계획

- **WHEN** `running` 계획을 지운다
- **THEN** 409 `migration_active`다

#### Scenario: 취소한 계획

- **GIVEN** 계획이 `cancelled`이고 항목도 모두 `cancelled`다
- **WHEN** 지운다
- **THEN** 204이고 계획과 항목이 없어진다

#### Scenario: 전환한 VM이 남았다

- **GIVEN** `cancelled` 계획에 `done` 항목이 있다
- **WHEN** 지운다
- **THEN** 409 `migration_active`이고 글에 그 항목의 이름과 상태가 있다

#### Scenario: 만든 VM은 남는다

- **GIVEN** `finished` 계획의 항목이 모두 `finalized`다
- **WHEN** 지운다
- **THEN** 204이고 만든 VM과 볼륨, 원본 VM은 그대로다
- **AND** 계획의 보고서는 404이고 그 원본 VM은 새 계획에 넣을 수 있다

### Requirement: 실패한 VM은 하나가 거절돼도 나머지를 다시 한다

API는 `POST /vmware-migrations/{key}/actions/retry-failed`를 `running`·`paused`에서만 받아 `failed` 항목마다 항목 다시 하기와 같은 검사와 일을 하고, 받은 것은
`retried`에, 거절된 것은 까닭과 함께 `skipped`에 담아 200으로 답해야 한다(SHALL).

#### Scenario: 하나만 된다

- **GIVEN** `db01`은 한 회차를 마친 뒤 실패했고 `app01`은 시작 전에 막혔는데 계획의 원본 연결이 없다
- **WHEN** 실패한 VM을 한꺼번에 다시 한다
- **THEN** 200이고 `retried`는 `["db01"]`, `skipped`는 `app01` 하나이며 `code`는 `source_missing`이고 `message`가 있다
- **AND** `db01`은 `syncing`이고 `error`가 없다

#### Scenario: 시작하지 않은 계획

- **WHEN** `draft` 계획에 부른다
- **THEN** 409 `migration_state`다

#### Scenario: 다시 확인해도 막힌다

- **GIVEN** `app01`은 미리 확인에서 막혀 `failed`이고 막은 까닭이 그대로다
- **WHEN** 실패한 VM을 한꺼번에 다시 한다
- **THEN** 다시 확인까지는 했으므로 `app01`은 `retried`에 있고 상태는 새 까닭을 적은 `failed`다

#### Scenario: 원본 전원을 다룰 VM

- **GIVEN** 되돌림이 실패한 `web01`이 있고 사용자는 루트의 `system.read`와 `vm.create`만 있다
- **WHEN** 실패한 VM을 한꺼번에 다시 한다
- **THEN** `web01`은 `code`가 `forbidden`인 `skipped`이고 나머지는 이어서 한다

#### Scenario: 감사

- **WHEN** 실패한 VM이 셋인 `wave1`에 부른다
- **THEN** 감사에는 `vmware-migration retry-failed wave1 (3 VMs)` 한 줄이고 VM마다의 줄은 없다

### Requirement: 보고서는 서버가 셈해 JSON과 CSV로 준다

API는 `GET /vmware-migrations/{key}/report`에 상태별 수, 용량·복사·마지막 델타 바이트의 합, 내린 시간의 수·평균·최대와 대상 이름순의 VM 줄을 답하고, `format=csv`이면 같은 줄을
내려받을 CSV로 주어야 한다(SHALL).

#### Scenario: JSON

- **GIVEN** `done` 둘의 `downtime_s`가 40과 80이고 `failed`가 둘이다
- **WHEN** `format` 없이 부른다
- **THEN** `summary.by_state`는 `{"done": 2, "failed": 2}`, `summary.downtime_s`는 `{"count": 2, "avg": 60, "max": 80}`다

#### Scenario: 전환한 VM이 없다

- **WHEN** 내린 시간이 적힌 항목이 없다
- **THEN** `downtime_s`는 `{"count": 0}`이고 `avg`와 `max`는 없다

#### Scenario: CSV

- **WHEN** `format=csv`로 부른다
- **THEN** `Content-Type`은 `text/csv`로 시작하고 내려받는 파일 이름은 `<계획>-report.csv`이며 첫 줄은 `name,source,state,`로 시작하는 머리줄이다
- **AND** `=`로 시작하는 오류 글은 앞에 `'`를 붙여 표 프로그램이 수식으로 읽지 않게 한다

#### Scenario: 모르는 형식

- **WHEN** `format=pdf`로 부른다
- **THEN** 400이다

#### Scenario: VM의 줄

- **WHEN** 경로로 넣은 원본 VM의 줄을 읽는다
- **THEN** `name`은 대상 이름, `source`는 원본의 managed object id이고 `state`·`rounds`·바이트 셋·경고 수 `warnings`가 있으며, `started_at`·`downtime_s`·
  `target_vm`·`error`는 있을 때만 있다
- **AND** 복사를 시작하지 않은 VM의 `capacity_bytes`는 0이다

### Requirement: CLI의 만들기는 준 값만 보낸다

CLI는 `vmware migration create`에서 사용자가 준 옵션만 요청 본문에 넣고 나머지는 서버의 기본값에 맡겨야 한다(SHALL).

#### Scenario: 일부만 준다

- **WHEN** `--warm`, `--vm` 둘, `--net "VM Network=lan"`, `--pool local`, `--parallel 2`, `--sync-every 30m`, `--cutover-at`(RFC 3339),
  `--shutdown power-off`로 만든다
- **THEN** 본문의 `limits`는 `max_parallel` 하나, `sync`는 `interval_min` 30 하나, `cutover.at`은 유닉스 초다
- **AND** 첫 줄은 `vmware-migration wave1 created (2 VMs)`로 시작한다

#### Scenario: 이름에 등호가 있다

- **WHEN** `--net a=b=c`를 준다
- **THEN** 마지막 `=`에서 나눠 `from`은 `a=b`, `to`는 `c`다

#### Scenario: 방식을 주지 않는다

- **WHEN** `--warm`도 `--cold`도 없거나 둘 다 있다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 폴더와 노드

- **WHEN** `--folder Prod/Web --folders mirror --node node2 --new-macs --no-start`를 준다
- **THEN** 폴더와 노드를 찾아 `folders`는 `{"kind": "mirror", "under": <폴더의 id>}`, `node`는 노드의 id로 보내고 `keep_macs`와 `start_after`는 거짓이다
- **AND** `--folders` 없이 `--folder`만 주면 `kind`는 `flat`이고 그 id는 `into`다

### Requirement: CLI의 계획 명령은 같은 API를 쓰고 막힌 확인을 실패로 끝낸다

CLI의 `vmware migration` 명령은 계획 API를 그대로 부르고, `vmware migration preflight`는 막힌 VM이 하나라도 있으면 표를 보인 뒤 0이 아닌 코드로 끝나야 한다(SHALL).

#### Scenario: 막힌 VM

- **WHEN** 미리 확인의 답에 `blocked`가 하나 있다
- **THEN** `VM LEVEL PROBLEMS` 표를 찍고 `1 VM(s) are blocked`로 실패한다

#### Scenario: 다시 하기와 보고서

- **WHEN** `vmware migration retry-failed`와 `vmware migration report`를 부른다
- **THEN** 앞은 `1 VM(s) retried`와 건너뛴 VM의 까닭을, 뒤는 상태별 수와 내린 시간의 평균·최대, VM 표를 찍는다
- **AND** `--csv`이면 서버의 CSV를 그대로 찍는다

#### Scenario: 시작에서 빠진 VM

- **WHEN** `vmware migration start`의 답에 `failed` 항목이 있다
- **THEN** 시작했다는 줄 뒤에 VM마다 `<대상 이름> skipped: <까닭>`을 찍는다

#### Scenario: 나머지 명령

- **WHEN** `vmware migration list`, `vmware migration get`, `vmware migration pause`, `vmware migration resume`, `vmware migration cancel`,
  `vmware migration delete`를 부른다
- **THEN** 앞의 둘은 계획의 표와 VM의 표를, 나머지는 한 줄의 결과를 찍는다

#### Scenario: 원본 연결을 읽을 수 없는 사용자

- **GIVEN** 사용자에게 루트의 `system.read`는 있고 `cluster.read`는 없다
- **WHEN** `vmware migration list`를 표와 `-o json`으로 부른다
- **THEN** 표는 원본 이름을 보이려고 `GET /vmware-sources`도 읽으므로 실패하고 `-o json`은 계획을 찍는다

### Requirement: 이전·가져오기 목록은 모든 원본의 이전을 한 표로 보인다

웹의 `/migrations`는 VMware 이전 계획, OVA·ESXi 가져오기, 디스크 이미지로 만든 VM, 다른 클러스터에서 옮기는 복구 계획을 새것부터 한 표로 보이고 저마다의 상세
화면으로 이어야 한다(SHALL).

#### Scenario: 섞인 목록

- **GIVEN** 계획 `wave1`과 가져오기 둘이 있다
- **WHEN** `/migrations`를 연다
- **THEN** 한 표에 셋이 있고 `wave1`은 `/vmware-migrations/wave1`로 이어지며 상태별 수를 보인다

#### Scenario: 거르기

- **WHEN** `/migrations?source=vmware`로 연다
- **THEN** VMware 계획만 보이고, 다른 거르기를 누르면 주소의 `source`가 바뀐다

#### Scenario: 계획을 읽을 수 없는 사용자

- **GIVEN** 사용자에게 루트의 `system.read`와 `vm.create`가 없다
- **WHEN** 목록을 연다
- **THEN** 계획 목록을 묻지 않고 읽을 수 있는 가져오기만 보이며 새 이전 단추가 없다

#### Scenario: 비었거나 만들기로 열었다

- **WHEN** 보일 것이 하나도 없거나 `/migrations?create=1`로 연다
- **THEN** 앞은 표 대신 옮긴 VM이 없다는 안내와 새 이전 링크를 보이고, 뒤는 `/migrations/-new`로 간다

### Requirement: 새 이전은 쓸 수 있는 원본의 작성기만 연다

웹의 `/migrations/-new`는 원본 카드를 묶음마다 보이고, 준비 중이거나 권한이 없는 원본은 까닭과 함께 고를 수 없게 해야 한다(SHALL).

#### Scenario: 원본을 바꾼다

- **WHEN** 관리자가 화면을 열고 다른 원본 카드를 고른다
- **THEN** 처음 원본은 VMware이고, 고르면 주소가 `?source=<원본>`으로 바뀌며 그 원본의 작성기가 열린다

#### Scenario: 준비 중인 원본

- **WHEN** Proxmox VE 카드를 본다
- **THEN** 고를 수 없고 뒤의 판에 나온다는 글이 있다

#### Scenario: 고를 원본이 없다

- **WHEN** `viewer` 사용자가 연다
- **THEN** 작성기 대신 원본마다 없는 권한이 있다는 알림이 나온다

### Requirement: 새 이전 화면은 고친 값을 원본마다 지키고 비밀은 남기지 않는다

웹의 `/migrations/-new`는 원본마다 고친 값을 브라우저의 탭 저장소에 두어 새로 고치거나 원본을 바꿔도 되살리고, 비밀번호와 고른 파일, 읽은 ESXi 목록은 그
저장소에 남기지 않아야 한다(SHALL).

#### Scenario: 새로 고친다

- **GIVEN** 디스크 이미지 원본에서 디스크를 골라 이름이 `web-disk`로 채워졌다
- **WHEN** 화면을 다시 연다
- **THEN** 고른 디스크와 이름 `web-disk`가 그대로 있다

#### Scenario: 비밀번호

- **GIVEN** ESXi 원본에 호스트와 비밀번호를 넣었다
- **WHEN** 탭 저장소의 초안을 본다
- **THEN** 호스트는 있고 비밀번호는 없다

#### Scenario: 만든 뒤

- **WHEN** 한 원본의 작성기가 만들기를 마친다
- **THEN** 그 원본의 고친 값만 지우고 다른 원본의 것은 둔다

#### Scenario: 옛 단계 주소

- **WHEN** 옛 마법사 주소 `?source=<원본>&step=<단계>`로 연다
- **THEN** 그 단계에 맞는 칸을 열고 주소에서 `step`을 지운다

### Requirement: 웹 작성기는 초안 하나를 고치며 막힌 VM을 빼고 시작한다

웹의 VMware 작성기는 필수 칸이 다 차면 초안 계획을 한 번만 만들어 미리 확인하고, 값이 바뀌면 그 초안을 고치며, 시작할 때 막힌 VM을 먼저 계획에서 빼야 한다(SHALL).

#### Scenario: 막힌 VM이 있는 시작

- **GIVEN** 확인에서 `web01`은 `ok`, `db01`은 `blocked`다
- **WHEN** 이전 시작을 누른다
- **THEN** 요청은 만들기, 미리 확인, `{"remove_vms": ["wave1-db01"]}` 바꾸기, 시작 차례이고 `/vmware-migrations/wave1`로 간다

#### Scenario: 필수 칸이 비었다

- **GIVEN** 고른 VM의 데이터스토어에 풀이 없다
- **WHEN** 그대로 기다린 뒤 시작을 누른다
- **THEN** 기다리는 동안에는 초안을 만들지 않고, 시작을 누르면 요청 없이 데이터스토어 칸을 연다

#### Scenario: VM을 바꾼다

- **GIVEN** 초안이 생겼다
- **WHEN** VM 하나를 푼다
- **THEN** 만들기를 다시 부르지 않고 `remove_vms`가 든 바꾸기와 미리 확인을 부른다

#### Scenario: 시작이 실패했다

- **GIVEN** 막힌 VM을 뺀 뒤 시작이 502로 실패했다
- **WHEN** 다시 누른다
- **THEN** 시작만 다시 부르고 이미 뺀 VM을 또 빼지 않는다

#### Scenario: 모든 VM이 막혔다

- **WHEN** 고른 VM이 모두 `blocked`인데 시작을 누른다
- **THEN** 오류를 보이고 바꾸기와 시작을 부르지 않는다

#### Scenario: 초안이 생긴 뒤의 잠긴 칸

- **GIVEN** 초안이 생겼다
- **WHEN** 연결·이름·이전 방식 칸을 연다
- **THEN** 바꿀 수 없고 초안의 이름을 들어 까닭을 보인다

#### Scenario: 미리 채우는 값

- **WHEN** 이름을 비워 둔 채 연결 `vc1`과 `VM Network`에 붙은 VM을 고르고, 같은 이름의 네트워크가 있다
- **THEN** 이름은 `vc1-<월일>`(이미 있으면 뒤에 `-2`)이고 그 네트워크가 미리 골라져 있다

#### Scenario: 고를 수 없는 VM과 사라진 VM

- **GIVEN** `app03`은 다른 계획에, `db01`은 이 초안에 들어 있다
- **WHEN** 인벤토리를 다시 읽는다
- **THEN** `app03`은 고를 수 없고 `db01`은 풀 수 있으며, 새 인벤토리에 없는 VM은 고름에서 빠진다

### Requirement: 계획 화면은 단계와 권한에 맞는 동작만 보인다

웹의 `/vmware-migrations/:name`은 VM마다 상태·회차·복사 진행·마지막 델타·예상하거나 잰 내린 시간을 보이고, 계획의 단계와 사용자의 권한에 맞는 계획 동작만 보여야
한다(SHALL).

#### Scenario: 도는 계획

- **GIVEN** `syncing`, `copying`, `done`인 VM이 하나씩 있다
- **WHEN** 관리자가 화면을 연다
- **THEN** 복사 중인 VM은 진행 막대를, 전환한 VM은 만든 VM의 링크를 보인다

#### Scenario: 보기만 하는 사용자

- **WHEN** `viewer` 사용자가 연다
- **THEN** 표와 보고서 링크만 있고 고르는 칸과 멈춤 단추가 없다

#### Scenario: 전원을 다루는 VM이 있다

- **GIVEN** 사용자에게 대상 폴더의 `vm.power`가 없다
- **WHEN** 되돌림이 실패한 VM이 계획에 있다
- **THEN** 계획 취소 단추가 없고, 그런 VM이 없으면 있다

#### Scenario: 실패한 VM

- **WHEN** `running` 계획에 `failed` VM이 하나 있다
- **THEN** 한꺼번에 다시 하는 단추가 있고, 실패한 VM이 없으면 없다

#### Scenario: 취소했지만 전환한 VM이 남았다

- **GIVEN** `cancelled` 계획에 `done` 항목이 있다
- **WHEN** 화면을 연다
- **THEN** 지우기 전에 마무리하거나 되돌리라고 알린다

#### Scenario: 화면을 열어 둔 사이

- **WHEN** 계획의 VM이 바뀌었다는 watch 사건이 온다
- **THEN** VM 목록을 다시 읽어 표를 고친다

#### Scenario: 지우기

- **GIVEN** 계획이 `draft`·`finished`·`cancelled` 가운데 하나다
- **WHEN** 지우기 단추를 누른다
- **THEN** 계획 이름을 그대로 적어야 지우고, `running`과 `paused`에서는 단추가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 계획은 루트의 권한으로 읽고 쓴다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vmware_api.rs::permissions_and_hidden_objects` | 시험 |
| 규칙이 가리키는 폴더의 권한도 있어야 한다 | `crates/orbivisor-api/src/vmware_migrations.rs::check_folders` | — | 코드 |
| 모든 노드가 기능을 알릴 때만 계획을 앞으로 움직인다 | `crates/orbivisor-api/src/vmware_migrations.rs::create_migration` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::VMWARE_MIGRATE` | `crates/orbivisor-api/tests/vmware_api.rs::old_nodes_make_vmware_routes_wait` | 시험 |
| 만들기는 초안 계획과 항목을 함께 남긴다 | `crates/orbivisor-api/src/vmware_migrations.rs::create_migration` `crates/orbivisor-api/src/vmware_migrations.rs::create_items` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 원본 VM은 참조로 인벤토리에서 찾는다 | `crates/orbivisor-api/src/vmware_migrations.rs::find_vm` `crates/orbivisor-api/src/vmware_migrations.rs::build_items` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 원본 VM 하나는 끝나지 않은 항목 하나에만 든다 | `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/vmware_migrations.rs::in_migration` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` `crates/orbivisor-cluster/src/exclusive.rs::extracts_vmware_source_vms` | 시험 |
| 대상 이름은 원본 이름을 다듬어 짓는다 | `crates/orbivisor-api/src/vmware_migrations/plan.rs::target_name` `crates/orbivisor-types/src/vmware.rs::name_part` `crates/orbivisor-api/src/vmware_migrations.rs::build_items` | `crates/orbivisor-api/src/vmware_migrations/plan.rs::target_names_default_to_the_trimmed_source_name` `crates/orbivisor-types/src/vmware.rs::names` | 시험 |
| 계획의 값은 기본값을 채우고 정한 범위만 받는다 | `crates/orbivisor-types/src/vmware.rs::validate` `crates/orbivisor-types/src/vmware.rs::MAX_MIGRATION_VMS` | `crates/orbivisor-types/src/vmware.rs::migration_defaults_and_round_trip` `crates/orbivisor-types/src/vmware.rs::migration_validates_ranges_and_rules` | 시험 |
| 시작과 이어 가기는 초안 항목을 다시 확인해 받아들인다 | `crates/orbivisor-api/src/vmware_migrations.rs::admit_drafts` `crates/orbivisor-api/src/vmware_migrations.rs::admit` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 계획의 단계는 정한 차례로만 바뀐다 | `crates/orbivisor-api/src/vmware_migrations.rs::start_migration` `crates/orbivisor-api/src/vmware_migrations.rs::set_phase` `crates/orbivisor-api/src/vmware_migrations.rs::write_status` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 멈추거나 시작하지 않은 계획만 바꾼다 | `crates/orbivisor-api/src/vmware_migrations.rs::patch_migration` `crates/orbivisor-api/src/vmware_migrations.rs::not_started` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` `crates/orbivisor-api/src/vmware_migrations.rs::only_items_that_hold_nothing_count_as_not_started` | 시험 |
| 멈춘 사이 바꾼 규칙은 이미 받아들인 VM에도 쓰인다 | `crates/orbivisor-api/src/tasks/vmware.rs::ensure_disks` `crates/orbivisor-api/src/vmware_migrations/plan.rs::disk_volumes` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target` | — | 코드 |
| 취소는 시작하지 않은 VM만 바로 끝낸다 | `crates/orbivisor-api/src/vmware_migrations.rs::cancel_migration` `crates/orbivisor-api/src/vmware_migrations.rs::touches_power` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` `crates/orbivisor-api/tests/vmware_cutover.rs::cancelling_a_migration_keeps_cut_over_vms` `crates/orbivisor-api/tests/vmware_cutover.rs::a_failed_rollback_reports_manual_steps_and_retry_finishes_it` | 시험 |
| 지우기는 끝났거나 시작하지 않은 계획만 받는다 | `crates/orbivisor-api/src/vmware_migrations.rs::delete_migration` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 실패한 VM은 하나가 거절돼도 나머지를 다시 한다 | `crates/orbivisor-api/src/vmware_migrations.rs::retry_failed` | `crates/orbivisor-api/tests/vmware_report.rs::retry_failed_retries_what_it_can` `crates/orbivisor-api/tests/vmware_report.rs::retry_failed_needs_a_running_or_paused_plan` | 시험 |
| 보고서는 서버가 셈해 JSON과 CSV로 준다 | `crates/orbivisor-api/src/vmware_migrations/report.rs::build` `crates/orbivisor-api/src/vmware_migrations/report.rs::csv` `crates/orbivisor-api/src/vmware_migrations.rs::migration_report` | `crates/orbivisor-api/tests/vmware_report.rs::report_counts_and_exports_csv` `crates/orbivisor-api/src/vmware_migrations/report.rs::counts_states_bytes_and_downtime` `crates/orbivisor-api/src/vmware_migrations/report.rs::empty_plan_has_no_downtime_numbers` | 시험 |
| CLI의 만들기는 준 값만 보낸다 | `crates/orbivisorctl/src/vmware.rs::create_body` `crates/orbivisorctl/src/vmware.rs::CreateArgs` `crates/orbivisorctl/src/vmware.rs::parse_pair` | `crates/orbivisorctl/src/vmware.rs::create_sends_only_what_was_given` `crates/orbivisorctl/src/vmware.rs::parses_pairs_intervals_and_times` | 시험 |
| CLI의 계획 명령은 같은 API를 쓰고 막힌 확인을 실패로 끝낸다 | `crates/orbivisorctl/src/vmware.rs::migration` | `crates/orbivisorctl/src/vmware.rs::add_reports_the_fingerprint_and_preflight_fails_when_blocked` `crates/orbivisorctl/src/vmware.rs::report_and_retry_failed` | 시험 |
| 이전·가져오기 목록은 모든 원본의 이전을 한 표로 보인다 | `web/src/migrate/MigrationsPage.tsx::MigrationsPage` | `web/src/migrate/MigrationsPage.test.tsx` | 시험 |
| 새 이전은 쓸 수 있는 원본의 작성기만 연다 | `web/src/migrate/NewMigrationPage.tsx::NewMigrationPage` `web/src/migrate/sources.ts::missingPrivilege` | `web/src/migrate/NewMigrationPage.test.tsx` | 시험 |
| 새 이전 화면은 고친 값을 원본마다 지키고 비밀은 남기지 않는다 | `web/src/migrate/NewMigrationPage.tsx::Drafts` `web/src/migrate/NewMigrationPage.tsx::forStorage` `web/src/migrate/NewMigrationPage.tsx::STEP_PANEL` | `web/src/migrate/NewMigrationPage.test.tsx` | 시험 |
| 웹 작성기는 초안 하나를 고치며 막힌 VM을 빼고 시작한다 | `web/src/migrate/create/MigrationCreate.tsx::VmwareCreate` `web/src/migrate/create/vmware.tsx::vmwareSpec` `web/src/migrate/create/vmware.tsx::planNameOf` `web/src/migrate/create/vmware.tsx::VmsPicker` | `web/src/migrate/create/vmware.test.tsx` | 시험 |
| 계획 화면은 단계와 권한에 맞는 동작만 보인다 | `web/src/vmware/MigrationPage.tsx::MigrationPage` `web/src/vmware/inventory.ts::touchesPower` | `web/src/vmware/MigrationPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 72(설계 `docs/superpowers/specs/2026-11-25-vmware2-design.md` §8.3~§8.5·§13)가 계획·매핑·미리 확인·CLI·화면을 만들었다. 같은 문서의 §18 스테이지 3이 한 원본 VM의
    겹침을 저장소의 독점 키로 옮겼다.
  - 계획 80이 화면을 `/migrations`로 합치고 새 이전을 원본 고르기로 바꾸었다. 뒤의 만들기 개편(코드 주석의 CX-10)이 단계 마법사를 작성기로 바꾸었다.
  - 계획 113(설계 `docs/superpowers/specs/2026-12-16-plan113-migrate-backup-api-design.md` §3)이 보고서와 `retry-failed`를 더했고, 계획 121이 multi-writer 디스크의 막음을 조건부로 바꾸었다(그 규칙은 `vmware-preflight`에 있다).
  - 매핑과 미리 확인의 요구사항 9개는 `vmware-preflight`로 나눴다.
- **실기 미확인의 까닭**: 이 스펙에는 붙인 요구사항이 없다. 우리 쪽 상태·권한·보고서·CLI·화면에는 붙이지 않았고, 원본의 사정을 읽어 판정하는 세 요구사항은 `vmware-preflight`에 있다.
- **문서와 코드의 차이**:
  - CLI 도움말 `vmware migration report` — "옮긴 바이트" — `copied_bytes`는 지금 회차의 체크포인트 합이고 회차가 끝나면 0으로 돌아가므로 모두 옮긴 계획도 0에 가깝다.
    `crates/orbivisor-api/src/vmware_migrations/report.rs::build`, `crates/orbivisor-api/src/tasks/vmware.rs`
  - 설계 §8.5 — NIC 16개 초과와 다른 계획에 든 VM을 미리 확인의 원본 쪽 막음으로 든다 — 원본 쪽 막음에 둘 다 없다. NIC 수는 만들 VM의 값 검사가 보고, 다른 계획의 VM은 만들거나 더할 때
    409로 거절한다. `crates/orbivisor-api/src/vmware_migrations/plan.rs::source_problems`, `crates/orbivisor-api/src/vmware_migrations.rs::in_migration`
  - 설계 §8.3 — 지우기는 끝났거나 취소된 계획만 — `draft`도 지운다. `crates/orbivisor-api/src/vmware_migrations.rs::delete_migration`
  - 설계 §8.4 — `mirror`의 폴더는 시작할 때 만든다 — 전환이 VM을 만들 때 만든다. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 설계 §13 권한 표 — 시작·멈춤·취소는 항목마다 대상 폴더의 `vm.create`도 본다 — 멈춤은 루트만 보고, 취소는 원본 전원을 다룰 VM이 있을 때만 대상 폴더를 본다. `crates/orbivisor-api/src/vmware_migrations.rs::pause_migration`,
    `crates/orbivisor-api/src/vmware_migrations.rs::cancel_migration`
  - 안내서 "권한" — 만들기·시작·멈춤·취소·다시 하기는 루트의 `vm.create`이고 기능이 없는 노드가 있으면 409 — 만들기와 바꾸기는 규칙이 가리키는 폴더의 권한도 보고, 멈춤·취소·지우기는 기능이 없는
    노드가 있어도 받는다. `crates/orbivisor-api/src/vmware_migrations.rs::check_folders`, `crates/orbivisor-api/src/vmware_migrations.rs::cancel_migration`
  - `docs/guide/web-ui.md` "이전·가져오기 화면" — 목록의 거르기는 `vmware`·`import` 둘 — 코드는 `disk`·`orbivisor`도 있다. `web/src/migrate/MigrationsPage.tsx::MigrationsPage`
  - API 설명의 보고서 칸 `source` — 계획에 넣은 참조(managed object id·경로·`instanceUuid`) — 만들 때 찾은 managed object id만 남아 늘 그것이다.
    `crates/orbivisor-api/src/vmware_migrations/report.rs::ReportRow`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 계획은 루트의 권한으로 읽고 쓴다: "나머지 읽기와 쓰기"(경로표로 확인).
  - 모든 노드가 기능을 알릴 때만 계획을 앞으로 움직인다: 만들기 밖의 동작, "멈추고 치우는 동작".
  - 만들기는 초안 계획과 항목을 함께 남긴다: "없는 원본", "같은 이름의 계획", "답의 모양"의 조회. 거절될 때 먼저 만든 항목을 지우는 것도 없다(시험의 두 VM은 모두 다른 계획에 있어 첫 항목에서 실패한다).
  - 원본 VM은 참조로 인벤토리에서 찾는다: `instanceUuid`로 찾기, "쓸 수 없는 VM". 어느 참조로 찾아도 managed object id로 남기는 것은 단언하지 않는다.
  - 원본 VM 하나는 끝나지 않은 항목 하나에만 든다: "같은 계획에 이미 있다".
  - 대상 이름은 원본 이름을 다듬어 짓는다: 400 `name_taken`, "항목 이름이 겹친다".
  - 계획의 값은 기본값을 채우고 정한 범위만 받는다: 타입의 단위 시험이 값을 보고, 요청의 400은 상태만 `max_parallel` 0과 빈 `vms`로 본다. `max_per_host`와 `max_final_delta_gib`의
    범위, 201대, 정수 타입을 벗어난 값, "지난 예약 시각"은 시험이 없다.
  - 시작과 이어 가기는 초안 항목을 다시 확인해 받아들인다: "멈춘 사이 더한 VM", "인벤토리를 읽지 못한다", "모든 VM이 막혔다".
  - 계획의 단계는 정한 차례로만 바뀐다: "맞지 않는 단계", "요청이 겹친다".
  - 멈추거나 시작하지 않은 계획만 바꾼다: 409 `vm_started` 요청(남긴 것을 가르는 함수만 시험한다), "낡은 revision이나 빈 계획", "묶음째 바꾼다", "바꿀 수 없는 값".
  - 취소는 시작하지 않은 VM만 바로 끝낸다: "끝난 계획". 전원을 다룰 VM의 403 시험은 사용자에게 `system.read`가 없어 그 앞에서 거절되므로
    `vm.power` 때문임을 보이지 않고, 403 뒤 계획이 그대로인 것과 전환한 VM이 남은 계획의 `phase`도 단언하지 않는다.
  - 지우기는 끝났거나 시작하지 않은 계획만 받는다: "전환한 VM이 남았다"(웹 시험은 가짜 응답으로 안내만 본다), "만든 VM은 남는다".
  - 실패한 VM은 하나가 거절돼도 나머지를 다시 한다: 건너뛴 VM의 `code`와 `message`(시험은 이름만 본다), "다시 확인해도 막힌다", "원본 전원을 다룰 VM", "감사".
  - 보고서는 서버가 셈해 JSON과 CSV로 준다: "VM의 줄"의 `source`와 복사하지 않은 VM의 용량.
  - CLI의 만들기는 준 값만 보낸다: "방식을 주지 않는다", "폴더와 노드". CLI의 계획 명령은 같은 API를 쓰고 막힌 확인을 실패로 끝낸다: `--csv`, "시작에서 빠진 VM", "나머지 명령", "원본 연결을
    읽을 수 없는 사용자".
  - 웹 작성기는 초안 하나를 고치며 막힌 VM을 빼고 시작한다: "모든 VM이 막혔다", "초안이 생긴 뒤의 잠긴 칸", 겹친 이름의 `-2`.
  - 새 이전 화면은 고친 값을 원본마다 지키고 비밀은 남기지 않는다: "만든 뒤".
  - 계획 화면은 단계와 권한에 맞는 동작만 보인다: "지우기"에서 `running`·`paused`에 단추가 없는 것.
- **다루지 않는 것**:
  - 원본 VM을 대상의 네트워크·풀·하드웨어·폴더에 잇는 규칙, multi-writer 디스크의 조건, 미리 확인(`POST /vmware-migrations/{key}/preflight`)의 판정과 답, 원본 쪽 막음과 게스트 경고 — `vmware-preflight`
  - 스케줄러의 차례·한도·노드 고르기, 동기화 회차와 원본 스냅샷·CBT, 취소한 계획의 정리 Task를 만드는 때와 모두 끝난 계획을 `finished`로 바꾸기, 멈춘 계획에서 이미 도는 Task — `vmware-sync`
  - 항목의 조회·다시 하기·취소·전환·되돌리기·마무리, 전환 때 VM 만들기와 IP 예약(`reserve_ips`)·폴더 만들기, 계획 화면의 서랍과 전환·되돌리기 창 — `vmware-cutover`
  - 원본 연결·지문·인벤토리 캐시와 원본 오류의 코드, 화면 `/migrations/sources` — `vmware-sources`. 한 대 가져오기 — `vm-import`
  - watch의 권한 — `watch-stream`. 복구 보류 — `cluster-restore`
  - 디스크 이미지로 만드는 작성기 — `volume-import`·`vm-create-wizard`, 다른 클러스터에서 옮기는 작성기 — `dr-plans`·`fleet-move`
  - 대장에 있어 적지 않은 것 — `D-6`·`Q-4`(전환의 켜기와 overcommit), `Q-856`(전환 뒤 켜기와 호스트 신뢰), `Q-899`(감사에 섞이는 오류 글), `Q-1115`(지우기와 겹쳐 원본 연결이 없는 계획 — 시작·미리 확인·VM 더하기가 409 `source_missing`이 되는 까닭), `Q-1176`(되돌림의 다시 하기가 409인 항목은 `retry-failed`가 건너뛴다), `Q-1177`(갇힌 `cutting-over` 항목이 있으면 계획을 지울 수 없다).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 계획 취소가 막 시작한 동기화를 보지 않는다. 조건 — 항목이 아직 `pending`이고 남긴 것이 적히지 않았는데 그 항목의 동기화 Task가 돈다. 결과 — 항목을 곧 `cancelled`로 적고 Task는 상태를 다시
    보지 않은 채 스냅샷·변경 추적·볼륨을 만든다. 회차가 실패하거나 다른 스냅샷 때문에 건너뛰면 원본의 스냅샷과 변경 추적이 남고, 끝난 항목이라 스케줄러도 항목 취소(409)도 치우지 않는다. 성공하면
    `syncing`으로 되살아나 다음 틱에 정리된다. 까닭 — 항목 하나의 취소는 도는 Task를 본다. `vmware-sync`의 확인 메모와 같은 것이다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::cancel_migration`, `crates/orbivisor-api/src/tasks/vmware.rs::run_sync`
  - 결함 의심: 바꾸기가 거절돼도 반은 저장된다. 조건 — 규칙·한도·주기·전환과 함께 더한 VM이 다른 계획에 있거나, 같은 VM을 한 요청에서 빼고 다시 더한다. 결과 — 409 `vm_in_migration`인데 규칙 쪽은
    이미 바뀌었고 함께 청한 빼기는 하지 않는다. 빼기가 412로 실패하면 더한 VM도 남는다. 까닭 — 만들기는 같은 거절에서 모두 되돌린다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::patch_migration`
  - 결함 의심: 멈춘 계획의 규칙을 바꾸면 새 풀·네트워크·ISO의 권한을 보지 않는다. 조건 — 이미 받아들인 VM이 있는 계획을 멈추고, 폴더의 권한만 있는 사용자가 규칙을 바꾼 뒤 잇는다. 결과 — 이어 가기는
    `draft`만 다시 확인하고 Task는 권한을 보지 않으므로, 그 사용자가 쓸 수 없는 풀에 볼륨이 생기거나 볼 수 없는 네트워크에 NIC가 붙는다. 까닭 — 시작할 때는 풀의 `storage.allocate`와 네트워크·ISO의
    읽기를 본다. `Q-1026`과 같은 뿌리다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::patch_migration`, `crates/orbivisor-api/src/vmware_migrations.rs::admit_drafts`, `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 결함 의심: 멈춘 사이 규칙의 노드를 바꾸면 볼륨이 없는 노드에 VM을 만들 수 있다. 조건 — 볼륨이 노드의 로컬 풀에 있고 규칙 `node`를 다른 노드로 바꿨다. 결과 — 전환이 항목의 노드보다 규칙의 노드를
    앞세우고 그 노드가 볼륨에 닿는지 보지 않는다. 까닭 — 미리 확인은 거꾸로 항목의 노드를 앞세운다. 그 뒤의 실패 모양은 확인하지 못했다. 확신 중간. `crates/orbivisor-api/src/tasks/vmware/cutover.rs::create_target`
  - 결함 의심: 웹 작성기는 새로 고치면 초안을 잊는다. 조건 — 작성기가 초안을 만든 뒤 화면을 새로 고치거나 다른 원본에 갔다 온다. 결과 — 고친 값은 되살아나지만 초안의 id는 없어 새로 만들려 하고, 고른 VM이
    옛 초안에 있어 거절된다. 옛 초안을 지워야 풀린다. 까닭 — 초안은 화면의 메모리에만 있다. 확신 높음. `web/src/migrate/create/MigrationCreate.tsx::DraftRun`
  - 의문: 시작은 계획을 `running`으로 적은 뒤 항목을 하나씩 받아들인다. 조건 — 그 사이 쓰기가 실패하거나 노드가 죽는다. 결과 — 남은 항목은 `draft`로 있고 스케줄러는 `draft`를 보지 않으므로, 계획을 멈췄다가
    이어야 다시 확인한다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::admit_drafts`
  - 의문: 만들기와 바꾸기는 규칙의 풀·네트워크·노드·ISO가 있는지 보지 않는다. 결과 — 새 VM은 미리 확인에서, 이미 받아들인 VM은 다음 회차나 전환에서 드러난다. 미리 확인은 VM마다 따로 보아 한 계획의 VM이
    함께 쓸 풀의 여유와 할당량은 더하지 않는다. 확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::preflight_items`
  - 의문: 덮어쓰기(`overrides`)를 바꾸는 길이 없다. 결과 — 시작하지 않은 VM을 뺐다가 다른 요청으로 다시 더해야 하고 그 사이 다른 VM이 하나는 남아 있어야 한다. CLI와 웹 작성기에는 덮어쓰기 칸이 없다.
    확신 높음. `crates/orbivisor-api/src/vmware_migrations.rs::MigrationPatch`
  - 의문: 웹은 `draft` 계획에 취소 단추를 보이지 않지만 API는 `draft`의 취소를 받는다. 확신 높음. `web/src/vmware/MigrationPage.tsx::MigrationPage`
  - 의문: 원본의 정보와 오류 글이 보기 권한만으로 나간다. 조건 — 루트의 `system.read`만 있는 사용자가 계획의 VM이나 보고서를 읽는다. 결과 — 원본 VM의 이름·호스트·디스크 경로·게스트 IP와 원본이 준 오류
    글이 보인다. 같은 정보를 주는 인벤토리는 `vm.create`를 요구한다. 가까운 줄은 `Q-1126`·`Q-1127`·`Q-899`다. 확신 중간. `crates/orbivisor-api/src/vmware_migrations/report.rs::ReportRow`
  - 의문: 지우기와 시작이 겹치면 VM 없는 `running` 계획이 남을 수 있다. 조건 — 지우기가 `draft`를 읽은 뒤 시작이 단계를 적는다. 결과 — 항목만 지워지고 계획 지우기는 revision이 달라 거절된다. 취소한 뒤
    지우면 풀린다. 확신 중간. `crates/orbivisor-api/src/vmware_migrations.rs::delete_migration`
  - 의문: 계획의 규칙이 가리키는 폴더를 지울 수 있다. 조건 — 폴더에 하위 폴더와 객체가 없다. 결과 — 받아들인 VM은 전환 때에야 드러난다. 그 뒤의 실패 모양은 확인하지 못했다. 확신 중간.
    `crates/orbivisor-cluster/src/folders.rs::has_contents`
