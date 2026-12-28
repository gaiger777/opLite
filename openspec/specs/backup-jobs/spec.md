# backup-jobs

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 28, 38, 68, 120 · 안내서 `docs/guide/backup.md#백업과-복원`, `docs/guide/backup.md#가비지-수집gc과-보존`

## Purpose

백업 작업은 고른 VM들을 정한 시각(UTC)에 백업 풀이나 백업 저장소로 백업하고, 보존 규칙에 맞지 않는 옛 백업을 지운다. 운영자가
API·CLI·웹·선언형 문서로 작업을 두면 리더의 스케줄러가 실행을 시작하고 결과를 적는다. 저장하지 않은 일정과 보존 규칙이 앞으로 무엇을
남기는지 미리 볼 수 있다.

## Requirements

### Requirement: 작업의 값은 만들 때와 바꿀 때 같은 검사를 지난다

API는 `POST /backup-jobs`와 `PATCH /backup-jobs/{key}`에서 VM 고르기가 셋 가운데 꼭 하나가 아니거나 비었거나, `pool`과 `store`가 꼭 하나가 아니거나, 시각·요일·
복사 대상이 틀린 작업을 400으로 거절해야 한다(SHALL).

#### Scenario: VM 고르기

- **WHEN** `vms`를 `{}`, `{"all": false}`, `{"names": []}`, `{"labels": {}}`, `{"all": true, "names": ["web"]}`로 적어 만든다
- **THEN** 모두 400이고 작업은 생기지 않는다

#### Scenario: 시각과 요일

- **WHEN** `schedule`을 `{"at": "24:00"}`, `{"at": "3:00"}`, `{"at": "03:00", "days": ["mon", "mon"]}`, `{"at": "03:00", "days": ["monday"]}`로 적는다
- **THEN** 모두 400이다. `at`은 두 자리씩 `00:00`~`23:59`만 받는다

#### Scenario: 대상과 복사 대상

- **WHEN** `pool`과 `store`를 함께 적거나 둘 다 빼거나, `copy_to`를 풀 작업에 적거나, `copy_to.store`에 작업의 `store`와 같은 이름을 적는다
- **THEN** 400 `invalid_request`다
- **AND** `replicate`의 `remote`나 `pool`이 이름 규칙에 맞지 않거나(`DR`, 빈 값) 하나가 빠져도 400이다

### Requirement: 작업이 가리키는 대상이 있어야 한다

API는 작업을 만들거나 `pool`·`store`·`copy_to`·`replicate`를 바꿀 때 적은 풀이 없거나 `backups`가 꺼져 있거나, 적은 저장소나 원격이 없으면 400 `invalid_request`로, 적은 저장소가 읽기 전용이면 409
`store_read_only`로 거절해야 한다(SHALL).

#### Scenario: 백업 풀이 아닌 풀

- **GIVEN** 풀 `local`은 `backups`가 꺼져 있고 풀 `nope`은 없다
- **WHEN** `pool`에 `local`이나 `nope`을 적어 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 없는 저장소와 원격

- **WHEN** 없는 저장소 `local-st`를 `store`에 적거나, 등록하지 않은 원격 `dr`을 `replicate.remote`에 적는다
- **THEN** 400이고 메시지는 `backup store "local-st" not found`나 `remote "dr" not found`다

#### Scenario: 읽기 전용 저장소

- **WHEN** 읽기 전용으로 붙인 저장소를 `store`나 `copy_to.store`에 적는다
- **THEN** 409 `store_read_only`다

### Requirement: 옛 노드가 모르는 칸은 모든 노드가 알 때만 쓴다

API는 작업을 만들거나 바꾸면서 `store`·`copy_to`를 적으면 모든 노드의 기능 `backup-store`를, 0보다 큰 `full_every`를 적으면 기능 `incremental-backup`을, `replicate`를 적으면 모든 노드가 이 빌드 이상인
판을 요구하고 아니면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 증분을 모르는 노드가 있다

- **GIVEN** 기능 목록이 빈 노드 `old`가 있다
- **WHEN** `full_every`가 6인 작업을 만들거나, 있는 작업을 `{"full_every": 6}`으로 바꾼다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `{"full_every": 0}`으로 되돌리는 것은 200이다

#### Scenario: 판이 낮은 노드가 있다

- **GIVEN** 판이 낮은 노드가 있다
- **WHEN** `replicate`가 있는 작업과 없는 작업을 차례로 만든다
- **THEN** 앞은 409 `cluster_upgrading`이고 뒤는 201이다

#### Scenario: 저장소를 모르는 노드가 있다

- **GIVEN** `backup-store`를 알리지 않은 노드가 있다
- **WHEN** `store`나 `copy_to`를 적어 만든다
- **THEN** 그 저장소가 있는지와 `copy_to`를 풀 작업에 적었는지를 검사하기 전에 409 `cluster_upgrading`이다
- **AND** 작업 이름이 틀렸거나 본문의 꼴이 틀리면(`vms`가 셋 가운데 하나가 아님, 모르는 칸, 틀린 요일 이름) 이보다 먼저 400이다

### Requirement: 새 작업에는 기본값과 다음 실행 시각이 적힌다

API는 작업을 만들면 적지 않은 `enabled`를 `true`로, `keep`의 네 값을 0으로, `schedule.days`를 월요일부터의 차례로 적고 `status.next_run`에 지금 뒤의 첫 실행 시각을 적어
201로 답해야 한다(SHALL).

#### Scenario: 매일 03:00

- **WHEN** `{"at": "03:00"}`과 `{"last": 3}`만 적어 작업 `nightly`를 만든다
- **THEN** 201이고 `schedule`은 `{"at": "03:00", "days": []}`, `keep`은 `{"last": 3, "daily": 0, "weekly": 0, "monthly": 0}`, `enabled`는 `true`다
- **AND** `status.next_run`은 만든 때 뒤의 첫 03:00 UTC(유닉스 초)다

#### Scenario: 요일의 차례

- **WHEN** 요일을 `["sun", "wed", "mon"]`으로 적는다
- **THEN** `["mon", "wed", "sun"]`으로 적힌다

#### Scenario: 이름이 겹친다

- **WHEN** 있는 이름 `nightly`로 다시 만든다
- **THEN** 409 `name_taken`이다
- **AND** 이름이 규칙에 맞지 않거나(`Bad Name`) UUID 꼴이면 400이다

### Requirement: 다음 실행은 정한 요일의 UTC 시각이다

다음 실행 시각의 셈은 기준 시각보다 뒤에 오는 첫 `at`(UTC)을 고르되 `days`가 비었으면 매일, 아니면 그 요일만 보아야 한다(SHALL).

#### Scenario: 기준 시각과 요일

- **GIVEN** 기준 시각이 월요일 04:00 UTC다
- **WHEN** `03:00`의 다음 실행을 센다
- **THEN** `days`가 비었으면 화요일 03:00, `["mon", "wed"]`이면 수요일 03:00이다

#### Scenario: 기준 시각이 정각이다

- **WHEN** 월요일 03:00:00에 매일 `03:00`의 다음 실행을 센다
- **THEN** 화요일 03:00이다

### Requirement: 바꾸기는 준 칸만 바꾼다

`PATCH /backup-jobs/{key}`는 본문에 준 칸만 바꾸되 `schedule`과 `keep`은 통째로 바꾸고, `replicate`와 `copy_to`는 `null`이면 끄고, `pool`을 주면 `store`를, `store`를 주면
`pool`을 비워야 한다(SHALL).

#### Scenario: 보존만 바꾼다

- **GIVEN** `keep`이 `{"last": 3}`인 작업이 있다
- **WHEN** `{"keep": {"daily": 7}}`로 바꾼다
- **THEN** 200이고 `keep`은 `{"last": 0, "daily": 7, "weekly": 0, "monthly": 0}`이며 다른 값과 `status.next_run`은 그대로다

#### Scenario: 원격 복제를 끈다

- **WHEN** `{"replicate": null}`로 바꾼다
- **THEN** 200이고 `spec`에 `replicate`가 없다

#### Scenario: 저장소로 옮긴다

- **GIVEN** 풀 `bk`로 백업하는 작업이 있다
- **WHEN** `{"store": "local-st"}`로 바꾼다
- **THEN** `store`는 `local-st`이고 `pool`은 빈다. 본문에 `pool`과 `store`를 함께 주면 400이다
- **AND** `copy_to`가 있는 저장소 작업을 `{"pool": "bk"}`만으로 되돌리면 400이고, `"copy_to": null`을 함께 줘야 한다

#### Scenario: 받지 않는 바꾸기

- **WHEN** 빈 본문 `{}`이나 모르는 칸 `{"name": "other"}`를 보낸다
- **THEN** 400이다
- **AND** `If-Match`가 지금 리비전과 다르면 412 `revision_mismatch`이고, 결과가 지금 값과 같으면(요일의 차례만 다른 것도) 쓰지 않아 리비전이 그대로다
- **AND** `If-Match` 없이 보냈는데 열 번을 다시 읽어 써도 그사이 작업이 계속 바뀌면 409 `busy`다

### Requirement: 일정을 바꾸거나 다시 켜면 다음 실행을 지금부터 다시 센다

API는 바꾸기가 일정을 고치거나 꺼 둔 작업을 켜면 `status.next_run`을 지금 뒤의 첫 실행으로 다시 적되, 켜 둔 작업의 `next_run`이 이미 지났으면 그대로 두어야 한다(SHALL).

#### Scenario: 꺼 둔 사이 시각이 지났다

- **GIVEN** 꺼 둔 작업의 `next_run`이 지난 시각이다
- **WHEN** `{"enabled": true}`로 바꾼다
- **THEN** `next_run`은 앞으로 올 첫 실행이고 지난 실행은 하지 않는다

#### Scenario: 지금 실행 요청이 기다린다

- **GIVEN** `POST /backup-jobs/nightly/run` 뒤 스케줄러가 아직 보지 않았다
- **WHEN** 일정을 `12:30`으로 바꾼다
- **THEN** 일정은 바뀌고 `next_run`은 요청한 시각 그대로다

### Requirement: 지금 실행은 다음 실행 시각을 지금으로 당긴다

`POST /backup-jobs/{key}/run`은 `status.next_run`을 지금으로 적어 200으로 답하되, 실행이 진행 중이면 409 `job_running`으로, 꺼 둔 작업이면 409 `job_disabled`로 거절해야 한다(SHALL).

#### Scenario: 쉬는 작업

- **WHEN** 켜 둔 `nightly`에 지금 실행을 요청한다
- **THEN** 200이고 `next_run`은 요청한 때다. 실행은 리더의 스케줄러가 다음 확인 때 시작한다

#### Scenario: 거절

- **WHEN** `status.run`이 있는 작업, `enabled`가 `false`인 작업, 없는 작업에 요청한다
- **THEN** 차례로 409 `job_running`, 409 `job_disabled`, 404 `not_found`다

### Requirement: 작업을 지워도 백업은 남는다

`DELETE /backup-jobs/{key}`는 작업만 지우고 204로 답하며 그 작업이 만든 백업과 백업의 `spec.job`을 그대로 두어야 한다(SHALL).

#### Scenario: 백업이 있는 작업

- **GIVEN** 작업 `nightly`가 만든 백업이 있다
- **WHEN** 작업을 지운다
- **THEN** 204이고 백업은 조회되며 `spec.job`은 지운 작업의 id다
- **AND** 그 백업은 보존 규칙으로 더는 지워지지 않는다

#### Scenario: 실행 도중 지운다

- **GIVEN** 실행이 진행 중이라 `db`의 백업 Task가 돌고 `web`은 `run.queue`에 남았다
- **WHEN** 작업을 지운다
- **THEN** 204이고 `db`의 백업은 끝까지 만들며, `web`은 백업하지 않는다
- **AND** `last_run`을 적을 작업이 없으므로 `db`의 백업이 실패해도 `backup_job_failed`는 울리지 않는다

#### Scenario: If-Match가 다르다

- **WHEN** 지금과 다른 리비전을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`이고 작업은 남는다

### Requirement: 읽기는 클러스터 읽기, 쓰기는 백업 작업 권한이다

API는 `GET /backup-jobs`와 `GET /backup-jobs/{key}`에 루트의 `cluster.read`를, `POST /backup-jobs`·`PATCH /backup-jobs/{key}`·`DELETE /backup-jobs/{key}`·`POST /backup-jobs/{key}/run`·
`POST /backup-jobs/-preview`에 루트의 `backup.job`을 요구해야 한다(SHALL).

#### Scenario: 보기 역할

- **WHEN** 내장 역할 `viewer`인 사용자가 목록과 하나를 읽고, 만들기·바꾸기·지금 실행·지우기·미리보기를 부른다
- **THEN** 읽기는 200이고 나머지는 403이다

#### Scenario: 운영 역할

- **WHEN** 내장 역할 `operator`인 사용자가 만들기·바꾸기·지금 실행·지우기를 부른다
- **THEN** 차례로 201, 200, 200, 204다

#### Scenario: 폴더 권한만 있는 사용자

- **GIVEN** 전역 역할이 없고 VM 폴더 하나의 권한만 받은 사용자가 있다
- **WHEN** `GET /backup-jobs`를 부른다
- **THEN** 빈 목록이 아니라 403이다

### Requirement: 리더의 스케줄러만 정한 간격으로 작업을 본다

스케줄러는 모든 노드에서 뜨되 리더인 노드에서만, 앞선 커밋이 적용된 뒤에, `orbivisord.toml`의 `[backup] tick_secs`(기본 60초)마다 모든 작업을 이름 차례로 보아야 한다(SHALL).

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드의 간격이 된다
- **THEN** 그 노드는 작업을 읽지도 쓰지도 않는다

#### Scenario: 작업 하나가 실패한다

- **WHEN** 한 작업을 다루다 저장소 오류나 리비전 어긋남이 난다
- **THEN** 경고를 로그에 남기고 다음 작업으로 가며, 실패한 작업은 다음 간격에 다시 본다

#### Scenario: 0인 설정

- **WHEN** `[backup]`의 `tick_secs`나 `max_concurrent`를 0으로 적는다
- **THEN** 설정 검증이 `backup.tick_secs and backup.max_concurrent must be at least 1`로 실패한다

### Requirement: 놓친 실행은 여럿이어도 한 번만 한다

리더는 켜 둔 작업에 진행 중인 실행이 없고 `next_run`이 지났으면 실행 하나를 시작하면서 `next_run`을 지금 뒤의 첫 실행으로 옮겨야 한다(SHALL).

#### Scenario: 사흘 동안 리더가 없었다

- **GIVEN** 매일 도는 작업의 `next_run`이 사흘 전이다
- **WHEN** 스케줄러가 다시 돈다
- **THEN** 실행은 한 번이고 VM마다 백업도 하나다

#### Scenario: 앞 실행이 다음 시각을 넘긴다

- **GIVEN** 03:00의 실행이 다음 날 03:00을 넘겨 계속된다
- **WHEN** 그 실행이 끝난 뒤 스케줄러가 다시 본다
- **THEN** 두 실행을 겹쳐 돌리지 않고, 지난 `next_run`에 따라 새 실행 하나를 시작한다

#### Scenario: 꺼 둔 작업

- **GIVEN** 꺼 둔 작업의 `next_run`이 지났다
- **WHEN** 스케줄러가 본다
- **THEN** 실행을 시작하지 않는다

### Requirement: 대상 VM은 실행을 시작할 때마다 다시 고른다

리더는 실행을 시작할 때 `all`이면 모든 VM, `names`면 그 이름의 VM, `labels`면 적은 라벨을 모두 가진 VM을(다른 클러스터와 주고받는 중인 VM은 빼고) 이름 차례로 `status.run.queue`에 넣고, `names`에 있는데 없는 VM은
`status.errors`에 적어야 한다(SHALL).

#### Scenario: 라벨로 고른다

- **GIVEN** `web`에는 라벨 `tier=prod`가 있고 `db`에는 없다
- **WHEN** `{"labels": {"tier": "prod"}}`인 작업이 돈다
- **THEN** `web`의 백업만 생긴다

#### Scenario: 없는 이름

- **GIVEN** VM `web`은 있고 `ghost`는 없다
- **WHEN** `{"names": ["web", "ghost"]}`인 작업이 돈다
- **THEN** `last_run`은 `ok` 1, `failed` 1이고 `errors`는 `{"vm": "ghost", "error": "no VM named \"ghost\""}` 하나다

#### Scenario: 템플릿과 옮기는 중인 VM

- **GIVEN** 템플릿 VM `golden`과 다른 클러스터로 옮기는 중인 VM `moving`이 있다
- **WHEN** `{"all": true}`인 작업이 돈다
- **THEN** `golden`은 꺼진 VM처럼 백업하고 `moving`은 큐에 넣지 않는다
- **AND** `moving`을 `names`로 골랐어도 VM은 있으므로 `errors`에 적지 않는다

#### Scenario: 실행 도중 작업을 바꾼다

- **GIVEN** 풀 `bk`로 백업하는 실행에서 `db`의 백업은 이미 요청했고 `web`은 큐에 남았다
- **WHEN** `{"store": "st"}`로 바꾼다
- **THEN** `db`의 백업은 `bk`에 그대로 만들고 `web`은 `st`로 백업한다. `full_every`도 남은 VM부터 새 값을 쓴다
- **AND** `vms`를 바꾸면 이번 실행의 큐는 그대로이고 다음 실행부터 새로 고른다

### Requirement: 작업이 만드는 백업에는 작업과 증분 한도가 적힌다

리더는 큐의 VM마다 이름이 `{VM 이름}-{yyyymmdd-HHMMSS}`(UTC)이고 `spec.job`이 작업의 id인 백업을 요청하며, `full_every`가 0보다 크면 `incremental`을 `true`로, `max_chain`을 그 값으로
적어야 한다(SHALL).

#### Scenario: 증분 작업

- **GIVEN** `full_every`가 2인 작업이 있다
- **WHEN** 꺼진 VM `web`을 백업한다
- **THEN** 백업의 `spec.incremental`은 `true`, `spec.max_chain`은 2이고, 꺼진 VM이라 전체로 하며 `status.full_reason`은 `VM is stopped`다
- **AND** `full_every`가 0이면 `incremental`은 `false`이고 `max_chain`은 없다

#### Scenario: 저장소 작업

- **GIVEN** `store`가 `st`인 작업 `nightly`가 있다
- **WHEN** VM `web`을 백업한다
- **THEN** 백업의 `spec.store`는 `st`, `spec.job`은 `nightly`의 id이고 `spec.pool`은 빈다

#### Scenario: 이름이 겹친다

- **GIVEN** `web-20261027-050700`과 `web-20261027-050700-2`가 있다
- **WHEN** 같은 초에 `web`의 백업 이름을 정한다
- **THEN** `web-20261027-050700-3`이고, VM 이름이 길면 앞부분을 줄여 63자를 넘지 않는다

### Requirement: 노드마다 동시에 도는 백업 수를 지킨다

리더는 백업을 돌릴 노드에 끝나지 않은 백업·원격 복제·저장소 복사 Task가 `[backup] max_concurrent`(기본 2)개 이상이면 그 VM을 큐에 남기고 다음 간격에 다시 보아야 한다(SHALL).

#### Scenario: 한도 1

- **GIVEN** `max_concurrent`가 1이고 같은 노드에 `db`와 `web`이 있다
- **WHEN** 모든 VM을 백업하는 작업이 돌고 `db`의 Task가 끝나지 않았다
- **THEN** `web`은 `run.queue`에 남고 끝나지 않은 백업 Task는 하나다
- **AND** `db`가 끝나면 `web`도 백업하고 `last_run.ok`는 2다

#### Scenario: 다른 노드의 VM

- **GIVEN** 노드 `n1`은 한도를 채웠고 `n2`는 비었다
- **WHEN** 큐에 `n1`의 VM과 `n2`의 VM이 차례로 있다
- **THEN** `n1`의 VM은 기다리고 `n2`의 VM은 이번 간격에 백업한다. 손으로 요청한 백업도 노드의 수에 든다

### Requirement: 백업하지 못한 VM은 오류로 적고 실행을 이어 간다

리더는 큐의 VM에 끝나지 않은 백업 Task가 이미 있거나 백업 요청이 4xx로 거절되면 그 VM과 까닭을 `status.errors`에 적고 큐에서 빼며, 실행 도중 지워진 VM은 오류 없이 빼야 한다(SHALL).

#### Scenario: 이미 백업 중인 VM

- **GIVEN** `web`은 손으로 요청한 백업이 끝나지 않았다
- **WHEN** 작업이 `web`의 차례를 본다
- **THEN** 새 백업을 만들지 않고 `errors`에 `a backup of this VM is already running`을 적는다

#### Scenario: 거절된 VM

- **GIVEN** 켜진 `db`의 디스크가 스냅샷을 찍지 못하는 raw 볼륨이고 작업의 대상은 풀이다
- **WHEN** 작업이 돈다
- **THEN** `errors`에 `db`와 백업 API의 거절 문구(`cannot be snapshotted`가 든다)가 적히고 `last_run.failed`에 든다

#### Scenario: 대상이 없어졌다

- **GIVEN** 작업을 만든 뒤 풀 `bk`를 지웠다
- **WHEN** 작업이 돈다
- **THEN** 고른 VM마다 `storage pool "bk" not found`가 적힌다

#### Scenario: 실행 도중 지워진 VM

- **GIVEN** `web`이 큐에 남은 동안 지워졌다
- **WHEN** 실행이 끝난다
- **THEN** `errors`는 비고 `last_run`은 백업한 VM만 센다

### Requirement: 진행 중인 실행은 리더가 바뀌어도 이어 간다

리더는 진행 상태를 작업의 `status.run`(`started_at`·`queue`·`backups`)에 두고, 이번 실행이 이미 만들었지만 `status.run.backups`에 적히지 않은 VM의 백업은 다시 만들지 않고 받아들여야 한다(SHALL).

#### Scenario: 앞 리더가 적기 전에 멈췄다

- **GIVEN** 앞 리더가 이번 실행에서 `web`의 백업을 만들고 상태에 적기 전에 멈춰 `web`이 큐에 남았다
- **WHEN** 새 리더의 스케줄러가 본다
- **THEN** 새 백업을 만들지 않고 그 백업을 이번 실행의 것으로 세어 `last_run`은 `ok` 1, `failed` 0이다

#### Scenario: 이번 실행의 백업인지 가리기

- **WHEN** `spec.job`이 다르거나, 실행을 시작하기 전에 만들었거나, 앞 실행이 끝난 초까지 만든 백업이 있다
- **THEN** 이번 실행의 백업으로 보지 않는다

### Requirement: 실행 도중 끄면 남은 VM을 꺼내지 않는다

리더는 실행이 진행 중인 작업이 꺼지면 큐를 비우고 이미 요청한 백업이 끝나기만 기다려야 한다(SHALL).

#### Scenario: VM 둘 가운데 하나를 백업하는 중

- **GIVEN** `db`를 백업하는 중이고 `web`이 큐에 있다
- **WHEN** `{"enabled": false}`로 바꾼다
- **THEN** 큐가 비고, `db`가 끝나면 실행이 끝나 `last_run`은 `ok` 1, `failed` 0이며 `web`의 백업은 없다

### Requirement: 실행이 끝나면 성공과 실패를 센다

리더는 큐가 비고 이번 실행의 `pending` 백업을 채우는 끝나지 않은 Task가 없으면 `status.run`을 비우고 `last_run`에 시작·끝 시각과 `ok`(`ready` 백업 수), `failed`(`errors`의 수)를 적어야 한다(SHALL).

#### Scenario: 백업 하나가 실패했다

- **GIVEN** 이번 실행의 백업 하나가 `ready`, 하나가 `failed`이고 VM 하나는 거절됐다
- **WHEN** 실행이 끝난다
- **THEN** `ok`는 1, `failed`는 2이고 실패한 백업의 `status.error`가 `errors`에 더해진다

#### Scenario: 백업하던 노드가 죽었다

- **GIVEN** 노드를 잃어 백업 Task가 `failed`로 끝났고 백업은 `pending`에 머물렀다
- **WHEN** 스케줄러가 본다
- **THEN** 실행이 끝나고 `errors`에 `backup task ended without finishing the backup`이 적힌다
- **AND** 그 `pending` 백업은 남는다

#### Scenario: 실행 도중 지워진 백업

- **WHEN** 이번 실행의 백업이 실행이 끝나기 전에 지워졌다
- **THEN** 성공으로도 실패로도 세지 않는다

### Requirement: 보존 정리는 실행이 끝난 동안 간격마다 다시 한다

리더는 `last_run`이 있고 진행 중인 실행이 없는 작업마다 확인할 때마다 보존 규칙이 고른 백업의 지우기 Task를 만들되, 그 실행이 끝난 뒤 지우기 Task를 이미 만든 백업은 건너뛰어야 한다(SHALL).

#### Scenario: 지울 백업을 다른 Task가 쓰고 있다

- **GIVEN** 보존 규칙이 고른 백업의 사본을 확인하는 원격 복제 Task가 돈다
- **WHEN** 실행이 끝난다
- **THEN** 그 백업은 409 `backup_busy`로 남고, Task가 끝난 뒤의 간격에 지워진다

#### Scenario: 실행 뒤에 보존 값을 줄인다

- **GIVEN** `keep.last`가 7이고 마지막 실행이 끝났다
- **WHEN** `{"keep": {"last": 2}}`로 바꾼다
- **THEN** 다음 실행을 기다리지 않고 다음 간격에 지우기 Task를 만든다

#### Scenario: 지우기 Task가 실패했다

- **GIVEN** 보존이 만든 지우기 Task가 `failed`로 끝났고 그 Task가 남아 있다
- **WHEN** 다음 간격이 된다
- **THEN** 다시 만들지 않고, 다음 실행이 끝난 뒤에 다시 만든다

#### Scenario: 꺼 둔 작업의 보존

- **GIVEN** `keep.last`가 7인 작업의 마지막 실행이 끝난 뒤 작업을 껐다
- **WHEN** `{"keep": {"last": 2}}`로 바꾼다
- **THEN** 꺼 둔 채로도 다음 간격에 지우기 Task를 만든다

#### Scenario: 파일 복원 세션이 열린 백업

- **GIVEN** 보존 규칙이 지울 백업에 파일 복원 세션이 열려 있다
- **WHEN** 보존 정리가 돈다
- **THEN** 그 백업의 지우기 Task를 만들지 않고 나머지 백업의 정리를 이어 간다
- **AND** 세션이 닫힌 뒤의 간격에 다시 지우기를 청한다

### Requirement: 보존은 최신, 날, 주, 달의 차례로 남길 백업을 고른다

보존 규칙은 작업의 `ready` 백업을 VM과 대상(풀·저장소)마다 나눠 최신 `last`개를 먼저 남기고, 이어 `daily`(UTC 날짜)·`weekly`(ISO 주)·`monthly`(달)마다 아직 쓰지 않은 기간의 가장 새 백업을
그 수만큼 남기고 나머지를 지울 것으로 골라야 한다(SHALL).

#### Scenario: 40일 동안 매일 백업했다

- **GIVEN** 2026-11-02(월)부터 2026-12-11까지 매일 백업이 하나씩 있다
- **WHEN** `{"last": 1, "daily": 2, "weekly": 2, "monthly": 2}`로 고른다
- **THEN** 12-11, 12-10, 12-09, 12-06, 11-29, 11-30의 백업이 남는다

#### Scenario: 기간은 백업이 있는 날만 센다

- **GIVEN** 하루에 두 번씩 사흘의 백업이 있다
- **WHEN** `{"daily": 2}`로 고른다
- **THEN** 최근 이틀의 마지막 백업 하나씩이 남는다. 백업이 없는 날은 수에 들지 않는다
- **AND** `{"last": 1, "daily": 2}`이면 사흘 모두의 마지막 백업 셋이 남는다. `last`가 남긴 날은 `daily`의 수에 들지 않는다

#### Scenario: 모두 0이다

- **WHEN** `keep`의 네 값이 모두 0이다
- **THEN** `ready` 백업을 지우지 않는다

#### Scenario: 새 것의 차례와 기간

- **GIVEN** 시계가 거꾸로 가서 나중에 만든 백업의 만든 시각이 더 이르다
- **WHEN** `{"last": 1}`로 고른다
- **THEN** 나중에 만든(id가 큰) 백업이 남는다. 기간은 만든 시각으로 나눈다

#### Scenario: 사본 저장소

- **GIVEN** `keep.last`가 5이고 `copy_to`의 `keep.last`가 1이다
- **WHEN** 보존을 고른다
- **THEN** 작업의 저장소에는 다섯을, 사본 저장소에는 하나를 남긴다. `copy_to.keep`이 없으면 사본에도 작업의 `keep`을 쓴다

#### Scenario: 건드리지 않는 백업

- **WHEN** 같은 VM에 손으로 만든 백업, 다른 작업의 백업, 만드는 중인 백업이 있다
- **THEN** 지울 것으로 고르지 않는다

#### Scenario: 의심 백업도 똑같이 센다

- **GIVEN** `keep.last`가 2이고 전체로 만든 `ready` 백업 셋 가운데 새 것 둘에 의심 표시(`status.suspicion`)가 있다
- **WHEN** 보존을 고른다
- **THEN** 의심 백업 둘을 남기고 의심 없는 가장 오래된 백업을 지울 것으로 고른다. 깨끗한 백업이라는 까닭으로 남기지는 않는다(지키는 것은 자동 잠금이다)

#### Scenario: 대상을 바꾼 뒤의 옛 백업

- **GIVEN** `keep.last`가 3인 작업이 풀 `bk`에 백업 셋을 만든 뒤 저장소 `st`로 바뀌었다
- **WHEN** `st`에 백업 넷이 생긴다
- **THEN** `st`에서는 가장 오래된 하나를 지우고 `bk`의 셋은 그대로 남는다. `bk`에는 새 백업이 생기지 않으므로 `keep`을 줄이기 전에는 더 줄지 않는다
- **AND** VM이 지워진 뒤에 남은 백업에도 같은 `keep`을 쓴다

### Requirement: 실패한 백업은 더 새 성공이 생기면 지운다

보존 규칙은 작업의 `failed` 백업 가운데 같은 VM과 대상에 더 새 `ready` 백업이 있는 것을 `keep`이 모두 0이어도 지울 것으로 골라야 한다(SHALL).

#### Scenario: 실패 뒤의 성공

- **GIVEN** `web`의 백업이 두 번 실패했고 `keep`은 모두 0이다
- **WHEN** 셋째 실행이 성공한다
- **THEN** 실패한 둘을 지우고 성공한 하나만 남는다

#### Scenario: 성공이 없다

- **WHEN** 실패한 백업만 있다
- **THEN** 모두 남는다

### Requirement: 남는 증분 백업의 조상은 지우지 않는다

보존 규칙은 남는 백업(`failed`가 아닌 모든 백업 — 다른 작업과 손으로 만든 것도)의 부모와 그 위 조상을 지울 것에서 빼고, 지울 것은 자식을 부모보다 앞에 두어야 한다(SHALL).

#### Scenario: 체인이 둘이다

- **GIVEN** 체인 1←2←3과 4←5가 있고 `keep.last`가 1이다
- **WHEN** 보존을 고른다
- **THEN** 5와 그 부모 4는 남고 3, 2, 1의 차례로 지운다

#### Scenario: 사슬의 가운데에 붙은 증분

- **GIVEN** 같은 체인에서 손으로 만든 증분 6의 부모가 2다
- **WHEN** 보존을 고른다
- **THEN** 2와 1은 남고 3만 지운다

#### Scenario: 만드는 중이거나 실패한 증분

- **GIVEN** 3을 부모로 둔 증분 하나가 있다
- **WHEN** 그 증분이 `pending`이다
- **THEN** 3과 그 조상이 남는다. 그 증분이 `failed`면 조상을 지키지 않는다

### Requirement: 잠긴 백업은 지우지 않고 센다

리더의 보존 정리는 보존 규칙이 고른 백업이 잠겨 있으면 오류 없이 건너뛰고 그 수를 `status.last_run.kept_locked`에 적으며 간격마다 다시 세야 한다(SHALL).

#### Scenario: 넷 가운데 하나만 남기는 규칙

- **GIVEN** `keep.last`가 1이고 백업 `web-a`·`web-b`·`web-c`·`web-d` 가운데 `web-a`와 `web-c`가 잠겼다
- **WHEN** 보존 정리가 돈다
- **THEN** 지우기 Task는 `web-b` 하나이고 `kept_locked`는 2다. `failed`는 늘지 않는다

#### Scenario: 잠금이 끝났다

- **WHEN** `web-a`의 잠금이 끝난 뒤 다음 간격이 된다
- **THEN** `web-a`의 지우기 Task를 만들고 `kept_locked`를 1로 다시 적는다

### Requirement: 미리보기는 리더와 같은 보존 판단으로 모의한다

`POST /backup-jobs/-preview`는 준 `schedule`·`keep`·`full_every`·`copy_to`로 지금부터 `days`일(7~366, 기본 90) 동안 VM 하나의 백업을 모의로 만들고 지워 실행마다 `at`·`full`·`deleted_at`과 끝에 남는 수
`kept`를 200으로 답하고 아무것도 저장하지 않아야 한다(SHALL).

#### Scenario: 매일, 최신 셋

- **WHEN** 매일 03:00과 `{"last": 3}`으로 열흘을 모의한다
- **THEN** 실행은 열이고 셋이 남으며, 첫 백업의 `deleted_at`은 넷째 실행의 `at`이다

#### Scenario: 풀 작업의 증분

- **WHEN** `full_every` 3과 `{"last": 2}`로 열두 날을 모의한다
- **THEN** 첫째·다섯째·아홉째가 전체이고, 남는 둘의 조상까지 끝에 넷이 남는다

#### Scenario: 사본의 보존

- **GIVEN** `keep`이 `{"last": 2}`이고 `copy_to.keep`이 `{"last": 5}`다
- **WHEN** 매일 03:00으로 열흘을 모의한다
- **THEN** `runs`에는 둘이, `copies`에는 다섯이 끝까지 남는다. `copies`의 실행은 늘 전체(`full: true`)이고 `kept`는 `runs`만 센다
- **AND** `copy_to`가 없으면 답에 `copies`가 없다

#### Scenario: 범위 밖의 날 수

- **WHEN** `days`에 3이나 400을 적거나 `at`에 `25:00`을 적는다
- **THEN** 400이다

### Requirement: 미리보기는 고른 VM 수와 저장 공간을 어림한다

`POST /backup-jobs/-preview`는 `vms`를 받으면 지금 맞는 VM의 수를 `vms`로, `runs`에서 끝에 남는 백업의 바이트(`copies`의 사본은 세지 않는다)를 VM마다 `ready` 백업의 전체·증분 평균 크기로 어림해 `estimate`(`bytes`·`sized_vms`)로
답하고, 전체 백업의 크기를 아는 VM이 없으면 `estimate`를 빼야 한다(SHALL).

#### Scenario: 백업이 아직 없다

- **GIVEN** `tier=prod`인 VM이 하나이고 백업이 없다
- **WHEN** `{"labels": {"tier": "prod"}}`를 넣어 미리 본다
- **THEN** `vms`는 1이고 `estimate`는 없다

#### Scenario: 전체 백업의 크기만 안다

- **GIVEN** 고른 VM에 전체 백업만 있다
- **WHEN** `full_every`가 0보다 큰 풀 작업을 미리 본다
- **THEN** 증분도 전체의 평균 크기로 셈한다

### Requirement: 실패가 있는 실행은 경보로 한 번 알린다

리더는 조건이 `backup_job_failed`인 경보 규칙마다, 규칙을 만든 뒤 끝난 실행의 `last_run.failed`가 0보다 크면 그 실행을 이벤트로 한 번만 알려야 한다(SHALL).

#### Scenario: 같은 실행을 다시 본다

- **GIVEN** 작업의 실패한 실행을 이미 알렸다
- **WHEN** 다음에 다시 평가한다
- **THEN** 알리지 않는다. 알린 실행의 끝 시각은 규칙의 `status.notified`에 있어 리더가 바뀌어도 같다

#### Scenario: 규칙을 꺼 둔 동안의 실패

- **GIVEN** 규칙이 꺼진 동안 실행이 실패했다
- **WHEN** 규칙을 다시 켠다
- **THEN** 그 실행은 알리지 않고 뒤의 새 실패만 알린다

#### Scenario: 알림 본문

- **GIVEN** 작업 `nightly`의 백업 넷 가운데 하나가 실패했다
- **WHEN** 알린다
- **THEN** 본문은 `Backup job nightly finished with 1 of 4 backups failed`로 시작하고 `errors`를 다섯 줄까지 붙인다

### Requirement: 선언형 문서와 Terraform도 같은 처리기로 작업을 쓴다

선언형 적용은 종류 `BackupJob`(리소스 종류 `backup-job`, Terraform 리소스 `orbivisor_backup_job`)을 작업 API와 같은 처리기로 만들고 바꾸고 지우며, 바꿀 때는 바뀐 칸만 보내고 앞서 선언했다가 뺀 칸은 기본값으로
되돌려야 한다(SHALL).

#### Scenario: 없는 VM을 이름으로 고른다

- **WHEN** `vms`가 `{"names": ["web"]}`인데 `web`이 없는 문서를 시험 적용한다
- **THEN** 그 단계는 `blocked`이고 문제 코드는 `missing_reference`다

#### Scenario: 풀에서 저장소로 바꾼다

- **GIVEN** 풀을 쓰고 `full_every`와 `replicate`가 있던 작업이 있다
- **WHEN** 앞 문서에 있던 `pool`과 두 칸을 빼고 `store`를 적어 적용한다
- **THEN** 보내는 본문은 `store`, `full_every` 0, `replicate` `null`이고 `pool`은 보내지 않는다

### Requirement: CLI의 바꾸기는 준 값만 바꾸고 나머지를 채운다

CLI의 `backup-job set`은 작업을 먼저 읽어 `--at`과 `--days` 가운데 하나만, 또는 작업의 보존 단위(`--keep-*`)의 일부만 주면 나머지를 지금 값으로 채운 `PATCH`를 `If-Match` 없이 보내야 한다(SHALL).

#### Scenario: 시각만 바꾼다

- **GIVEN** 토요일 03:00에 돌고 `last` 2, `daily` 7인 작업이 있다
- **WHEN** `orbivisorctl backup-job set nightly --at 04:30`을 부른다
- **THEN** 본문은 `{"schedule": {"at": "04:30", "days": ["sat"]}}`다
- **AND** `--keep-monthly 6 --keep-last 1`이면 `keep`은 `last` 1, `daily` 7, `weekly` 0, `monthly` 6이다

#### Scenario: 인자 검사

- **WHEN** `backup-job create`에 VM 고르기(`--all`·`--vm`·`--label`)를 빼거나 둘을 섞거나, `--pool`과 `--store`를 모두 빼거나, `backup-job set`에 바꿀 것을 주지 않는다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 나머지 명령

- **WHEN** `backup-job list`, `backup-job get`, `backup-job run`, `backup-job delete`를 부른다
- **THEN** 목록은 일정을 `mon,wed 03:00 UTC`처럼 UTC로, 끈 작업의 다음 실행을 `-`로, 진행 중인 실행을 `running`으로, 저장소 작업의 `POOL`을 `-`로 보인다
- **AND** `run`은 끝을 기다리지 않고 `will run at the scheduler's next check`를, `delete`는 `its backups are kept`를 출력한다

### Requirement: 웹은 일정을 브라우저 시간대로 받고 UTC로 저장한다

웹의 `/backup-jobs` 화면은 시각과 요일을 이 브라우저의 지금 시간대로 보이고 받으며(새 작업의 칸은 권장값으로 채워 둔다), 저장할 때 UTC로 옮기고 날이 바뀌면 요일도 옮겨야 한다(SHALL).

#### Scenario: 서울의 월요일 새벽

- **GIVEN** 브라우저의 시간대가 UTC+9다
- **WHEN** 월요일 03:00으로 일정을 만든다
- **THEN** 요청의 `schedule`은 `{"at": "18:00", "days": ["sun"]}`이다

#### Scenario: 고치기와 켬/끔

- **WHEN** 일정 하나를 고쳐 저장하거나 줄의 스위치로 끈다
- **THEN** 바뀐 칸만 `PATCH`로 보내고(스위치는 `{"enabled": false}`), 바뀐 것이 없으면 요청을 보내지 않는다

#### Scenario: 진행 중이거나 꺼 둔 작업

- **WHEN** 실행이 진행 중인 작업과 꺼 둔 작업의 줄을 본다
- **THEN** 둘 다 "지금 실행"이 막히고 까닭을 말하며, 진행 중인 작업은 켬/끔 스위치도 막힌다

#### Scenario: 보관 미리보기

- **WHEN** 만들기 서랍에서 이름과 풀을 비운 채 시각과 보존 칸을 바르게 채운다
- **THEN** 미리보기를 물을 수 있고, 시각이 비었거나 보존 칸이 0 이상의 정수가 아니면 묻지 않는다

#### Scenario: 새 작업의 권장값

- **GIVEN** 백업 풀 `small`과 `big` 가운데 `big`의 여유가 더 크고, 다른 작업 하나가 이 브라우저의 시간대로 01:00에 돈다
- **WHEN** 만들기 서랍을 연다
- **THEN** 모든 VM, 풀 `big`, 매일 01:30, `daily` 7·`weekly` 4, 이름 `daily-all`로 채워져 있다(백업 풀이 없으면 첫 백업 저장소). API와 CLI는 `keep`을 적지 않으면 모두 0이다
- **AND** 꺼 둔 작업 `nightly`를 "비슷하게 만들기"로 베끼면 이름은 `nightly-2`이고 켠 작업으로 만든다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 작업의 값은 만들 때와 바꿀 때 같은 검사를 지난다 | `crates/orbivisor-types/src/backup_job.rs::BackupJobSpec` `crates/orbivisor-types/src/backup_job.rs::VmSelector` `crates/orbivisor-types/src/backup_job.rs::parse_at` `crates/orbivisor-api/src/backup_jobs.rs::check_spec` | `crates/orbivisor-api/tests/backup_jobs.rs::create_checks_the_pool_and_the_spec` `crates/orbivisor-types/src/backup_job.rs::validates_the_pool_or_store_target_and_copy_to` `crates/orbivisor-types/src/backup_job.rs::validates_selector_time_and_days` | 시험 |
| 작업이 가리키는 대상이 있어야 한다 | `crates/orbivisor-api/src/backup_jobs.rs::check_spec` | `crates/orbivisor-api/tests/backup_jobs.rs::create_checks_the_pool_and_the_spec` `crates/orbivisor-api/tests/backup_jobs.rs::patch_turns_replication_on_and_off` `crates/orbivisor-api/tests/backup_store_types.rs::backup_store_fields_need_the_feature` | 시험 |
| 옛 노드가 모르는 칸은 모든 노드가 알 때만 쓴다 | `crates/orbivisor-api/src/backup_jobs.rs::check_spec` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-types/src/node.rs::BACKUP_STORE` | `crates/orbivisor-api/tests/backup_jobs.rs::full_every_is_checked_and_needs_every_node_to_know_incremental_backups` `crates/orbivisor-api/tests/backup_jobs.rs::replicate_is_checked_and_waits_for_every_node_to_run_this_build` `crates/orbivisor-api/tests/backup_store_types.rs::backup_store_fields_need_the_feature` | 시험 |
| 새 작업에는 기본값과 다음 실행 시각이 적힌다 | `crates/orbivisor-api/src/backup_jobs.rs::create_backup_job` `crates/orbivisor-api/src/backup_jobs.rs::check_spec` `crates/orbivisor-types/src/backup_job.rs::Keep` | `crates/orbivisor-api/tests/backup_jobs.rs::create_records_the_job_with_its_next_run` `crates/orbivisor-api/tests/backup_jobs.rs::days_are_stored_in_week_order` | 시험 |
| 다음 실행은 정한 요일의 UTC 시각이다 | `crates/orbivisor-types/src/backup_job.rs::next_run` | `crates/orbivisor-types/src/backup_job.rs::next_run_table` | 시험 |
| 바꾸기는 준 칸만 바꾼다 | `crates/orbivisor-api/src/backup_jobs.rs::patch_backup_job` `crates/orbivisor-api/src/backup_jobs.rs::BackupJobPatch` `crates/orbivisor-api/src/backup_jobs.rs::present` | `crates/orbivisor-api/tests/backup_jobs.rs::patch_changes_given_fields_and_recomputes_the_next_run` `crates/orbivisor-api/tests/backup_jobs.rs::patch_turns_replication_on_and_off` `crates/orbivisor-api/tests/backup_jobs.rs::days_are_stored_in_week_order` | 시험 |
| 일정을 바꾸거나 다시 켜면 다음 실행을 지금부터 다시 센다 | `crates/orbivisor-api/src/backup_jobs.rs::patch_backup_job` | `crates/orbivisor-api/tests/backup_jobs.rs::enabling_a_job_skips_runs_missed_while_disabled` `crates/orbivisor-api/tests/backup_jobs.rs::changing_the_schedule_keeps_a_requested_run` | 시험 |
| 지금 실행은 다음 실행 시각을 지금으로 당긴다 | `crates/orbivisor-api/src/backup_jobs.rs::run_backup_job` | `crates/orbivisor-api/tests/backup_jobs.rs::run_asks_for_a_run_now_unless_one_is_going` | 시험 |
| 작업을 지워도 백업은 남는다 | `crates/orbivisor-api/src/backup_jobs.rs::delete_backup_job` | `crates/orbivisor-api/tests/backup_jobs.rs::deleting_a_job_keeps_its_backups` | 시험 |
| 읽기는 클러스터 읽기, 쓰기는 백업 작업 권한이다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::builtin_privileges` | `crates/orbivisor-api/tests/backup_jobs.rs::viewers_read_jobs_and_operators_manage_them` `crates/orbivisor-api/tests/backup_jobs.rs::preview_simulates_ninety_days_of_runs_and_pruning` `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| 리더의 스케줄러만 정한 간격으로 작업을 본다 | `crates/orbivisor-api/src/backup_jobs.rs::run` `crates/orbivisor-api/src/backup_jobs.rs::tick` `crates/orbivisord/src/config.rs::BackupSection` | — | 코드 |
| 놓친 실행은 여럿이어도 한 번만 한다 | `crates/orbivisor-api/src/backup_jobs.rs::advance` | `crates/orbivisor-api/tests/backup_job_runs.rs::missed_runs_run_once` `crates/orbivisor-api/tests/backup_job_runs.rs::disabled_jobs_do_not_start_and_stop_taking_vms` | 시험 |
| 대상 VM은 실행을 시작할 때마다 다시 고른다 | `crates/orbivisor-api/src/backup_jobs.rs::advance` `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-types/src/backup_job.rs::VmSelector` `crates/orbivisor-types/src/vm.rs::fleet_held` | `crates/orbivisor-api/tests/backup_job_runs.rs::a_run_backs_up_the_selected_vms_and_records_the_result` `crates/orbivisor-api/tests/backup_job_runs.rs::names_without_a_vm_are_errors` `crates/orbivisor-types/src/backup_job.rs::selector_matches_vms` | 시험 |
| 작업이 만드는 백업에는 작업과 증분 한도가 적힌다 | `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-api/src/backup_jobs.rs::backup_name` `crates/orbivisor-api/src/backups.rs::start_backup` | `crates/orbivisor-api/tests/backup_job_runs.rs::jobs_with_full_every_ask_for_incremental_backups` `crates/orbivisor-api/tests/backup_store_tasks.rs::the_scheduler_queues_gc_verify_and_store_jobs` `crates/orbivisor-api/src/backup_jobs.rs::names_follow_the_default_with_a_number_when_taken` | 시험 |
| 노드마다 동시에 도는 백업 수를 지킨다 | `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-api/src/backup_jobs.rs::occupies` `crates/orbivisor-api/src/backup_jobs.rs::BackupJobSchedulerConfig` | `crates/orbivisor-api/tests/backup_job_runs.rs::limits_backup_tasks_per_node` | 시험 |
| 백업하지 못한 VM은 오류로 적고 실행을 이어 간다 | `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-api/src/backup_jobs.rs::take` `crates/orbivisor-api/src/backups.rs::check_backup` | `crates/orbivisor-api/tests/backup_job_runs.rs::skips_vms_being_backed_up_and_records_refusals` `crates/orbivisor-api/tests/backup_job_runs.rs::vms_deleted_during_a_run_are_skipped` | 시험 |
| 진행 중인 실행은 리더가 바뀌어도 이어 간다 | `crates/orbivisor-api/src/backup_jobs.rs::dispatch` `crates/orbivisor-api/src/backup_jobs.rs::of_this_run` `crates/orbivisor-types/src/backup_job.rs::JobRun` | `crates/orbivisor-api/tests/backup_job_runs.rs::takes_in_a_backup_of_this_run_left_out_of_the_status` `crates/orbivisor-api/src/backup_jobs.rs::a_backup_belongs_to_the_run_made_after_it_started` | 시험 |
| 실행 도중 끄면 남은 VM을 꺼내지 않는다 | `crates/orbivisor-api/src/backup_jobs.rs::advance` | `crates/orbivisor-api/tests/backup_job_runs.rs::disabled_jobs_do_not_start_and_stop_taking_vms` | 시험 |
| 실행이 끝나면 성공과 실패를 센다 | `crates/orbivisor-api/src/backup_jobs.rs::finish` | `crates/orbivisor-api/src/backup_jobs.rs::a_run_finishes_when_its_queue_is_empty_and_its_backups_are_done` `crates/orbivisor-api/tests/backup_job_runs.rs::a_backup_whose_task_ended_unfinished_fails_the_run` | 시험 |
| 보존 정리는 실행이 끝난 동안 간격마다 다시 한다 | `crates/orbivisor-api/src/backup_jobs.rs::prune_after_run` `crates/orbivisor-api/src/backups.rs::start_backup_delete` | `crates/orbivisor-api/tests/backup_replicate.rs::pruning_waits_for_a_running_check` | 시험 |
| 보존은 최신, 날, 주, 달의 차례로 남길 백업을 고른다 | `crates/orbivisor-types/src/backup_job.rs::prune` `crates/orbivisor-api/src/backup_jobs.rs::retention_of` | `crates/orbivisor-types/src/backup_job.rs::prune_combines_daily_weekly_monthly` `crates/orbivisor-types/src/backup_job.rs::prune_daily_keeps_newest_of_each_day` `crates/orbivisor-types/src/backup_job.rs::prune_orders_by_id_and_classifies_by_created_at` `crates/orbivisor-api/src/backup_jobs.rs::copies_pick_backups_without_a_copy_and_keep_their_own_retention` `crates/orbivisor-api/tests/backup_job_runs.rs::retention_deletes_backups_beyond_keep` | 시험 |
| 실패한 백업은 더 새 성공이 생기면 지운다 | `crates/orbivisor-api/src/backup_jobs.rs::retention_of` | `crates/orbivisor-api/tests/backup_job_runs.rs::failed_backups_count_and_go_after_a_newer_success` `crates/orbivisor-api/src/backup_jobs.rs::retention_prunes_ready_backups_per_vm_and_failed_ones_before_a_success` | 시험 |
| 남는 증분 백업의 조상은 지우지 않는다 | `crates/orbivisor-api/src/backup_jobs.rs::retention_of` | `crates/orbivisor-api/src/backup_jobs.rs::retention_keeps_ancestors_of_what_stays_and_deletes_children_first` | 시험 |
| 잠긴 백업은 지우지 않고 센다 | `crates/orbivisor-api/src/backup_jobs.rs::prune_after_run` `crates/orbivisor-api/src/backup_locks.rs::locked` | `crates/orbivisor-api/tests/backup_locks.rs::retention_skips_locked_backups` | 시험 |
| 미리보기는 리더와 같은 보존 판단으로 모의한다 | `crates/orbivisor-api/src/backup_preview.rs::preview_backup_job` `crates/orbivisor-api/src/backup_preview.rs::simulate` `crates/orbivisor-api/src/backup_jobs.rs::retention_of` | `crates/orbivisor-api/tests/backup_jobs.rs::preview_simulates_ninety_days_of_runs_and_pruning` `crates/orbivisor-api/src/backup_preview.rs::keep_last_keeps_the_newest_and_deletes_each_older_one_after_the_next_run` `crates/orbivisor-api/src/backup_preview.rs::incremental_chains_restart_with_a_full_and_keep_parents_of_what_stays` `crates/orbivisor-api/src/backup_preview.rs::copies_follow_their_own_keep` | 시험 |
| 미리보기는 고른 VM 수와 저장 공간을 어림한다 | `crates/orbivisor-api/src/backup_preview.rs::preview_backup_job` `crates/orbivisor-api/src/backup_preview.rs::PreviewEstimate` | — | 코드 |
| 실패가 있는 실행은 경보로 한 번 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::backup_failed` `crates/orbivisor-api/src/alerts/engine.rs::new_failures` `crates/orbivisor-types/src/alert.rs::BackupJobFailed` | `crates/orbivisor-api/src/alerts/engine.rs::failures_while_a_rule_was_off_are_not_sent_later` | 시험 |
| 선언형 문서와 Terraform도 같은 처리기로 작업을 쓴다 | `crates/orbivisor-api/src/declarative/kinds/backup_job.rs::JobAdapter` `crates/orbivisor-api/src/declarative/kinds/backup_job.rs::patch_body` `terraform/internal/resources/kinds.go::TypeName` | `crates/orbivisor-api/src/declarative/kinds/backup_job.rs::patch_bodies_reset_dropped_fields_and_send_one_of_pool_or_store` `crates/orbivisor-api/tests/declarative_kinds_a.rs::backup_stores_and_jobs_apply_round_trip_without_secrets` | 시험 |
| CLI의 바꾸기는 준 값만 바꾸고 나머지를 채운다 | `crates/orbivisorctl/src/cli.rs::backup_job_set_body` `crates/orbivisorctl/src/cli.rs::backup_job` `crates/orbivisorctl/src/cli.rs::BackupJobCreate` `crates/orbivisorctl/src/cli.rs::backup_job_row` `crates/orbivisorctl/src/output.rs::cell` | `crates/orbivisorctl/src/cli.rs::backup_job_set_changes_only_what_is_given` `crates/orbivisorctl/src/cli.rs::backup_job_set_reads_then_patches_and_run_posts` `crates/orbivisorctl/src/cli.rs::backup_job_create_builds_the_spec` `crates/orbivisorctl/src/cli.rs::backup_job_list_shows_the_schedule_and_runs` `crates/orbivisord/tests/backup.rs::backup_job_keeps_last_backups_of_labeled_vms` | 시험 |
| 웹은 일정을 브라우저 시간대로 받고 UTC로 저장한다 | `web/src/backups/jobs.ts::shiftSchedule` `web/src/backups/jobs.ts::patchOf` `web/src/backups/BackupJobsPage.tsx::BackupJobsPage` `web/src/backups/create/job.ts::initialJob` `web/src/backups/create/job.ts::jobFrom` `web/src/backups/create/RetentionPreview.tsx::previewBody` | `web/src/backups/BackupJobsPage.test.tsx` `web/src/backups/jobs.test.ts` `web/src/backups/create/job.test.ts` `web/src/backups/create/RetentionPreview.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-04-backup-design.md` §3과 계획 28이 작업·스케줄러·보존을 만들었다. 계획 38이 `replicate`를, 계획 68이 `store`·`copy_to`와 대상마다의
  보존을, 계획 120이 미리보기를 더했다. `full_every`와 `kept_locked`(코드 주석은 계획 78)도 뒤에 더해졌다.
- **실기 확인**: 실기 미확인이라고 밝힌 곳을 계획 28·38·68·120의 검색에서 찾지 못했다. 실제 데몬 시험 `crates/orbivisord/tests/backup.rs::backup_job_keeps_last_backups_of_labeled_vms`가 지금 실행 세 번과
  `last` 2의 보존을 본다.
- **문서와 코드의 차이**:
  - 설계 §3의 "알려진 틈" — 보존과 실패한 백업 정리는 실행이 끝날 때만 하고, 보존 값을 줄여도 다음 실행이 끝나야 지운다 — 코드는 실행이 끝난 동안 간격마다 다시 한다(안내서는 코드와 같다).
  - 설계 §3.2 — 동시 수의 설정 이름 `max_concurrent_backups`, CLI `run-now` — 코드는 `[backup] max_concurrent`, `backup-job run`이다(같은 절의 구현 메모는 코드와 같다).
  - 안내서 백업 작업의 보존 예 — `--keep-last 2 --keep-daily 7`이면 가장 새 둘과 지난 7일 각각의 마지막이 남는다 — 코드는 `last`가 남긴 날을 `daily`의 수에 넣지 않아 그 앞의 7일을 더 남긴다(매일 하나씩이면
    일곱이 아니라 아홉). 시험 `crates/orbivisor-types/src/backup_job.rs::prune_daily_keeps_newest_of_each_day`가 코드 쪽을 단언한다(`last` 1과 `daily` 2로 사흘이 남는다).
  - 안내서 백업 작업 — 지우기 Task가 실패한 백업은 다음 실행이 끝날 때 다시 지운다 — 코드는 남은 Task 기록으로 가리므로, 끝난 Task가 정리되면(기본 7일이 지나거나 1000개를 넘으면) 다음 실행 전에도 다시 만든다.
  - 안내서 백업 작업 — 작업의 읽기는 모든 사용자다(설계 §3.1의 구현 메모도 "읽기는 모두") — 코드는 루트의 `cluster.read`를 요구해 폴더 권한만 있는 사용자는 403이다. 시험
    `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user`가 코드 쪽을 단언한다.
  - 안내서 "보관 미리보기" — 고른 VM들의 최근 `ready` 백업 크기로 저장 공간을 어림한다 — 코드는 그 VM의 `ready` 백업을 모두 평균한다. 오래된 것, 손으로 만든 것, 다른 작업·풀·저장소의 것도 든다
    (`crates/orbivisor-api/src/backup_preview.rs::preview_backup_job`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 작업이 가리키는 대상이 있어야 한다: "읽기 전용 저장소".
  - 옛 노드가 모르는 칸은 모든 노드가 알 때만 쓴다: "저장소를 모르는 노드가 있다"에서 이름과 본문의 꼴을 먼저 보는 것.
  - 바꾸기는 준 칸만 바꾼다: "저장소로 옮긴다", 409 `busy`. 작업을 지워도 백업은 남는다: 뒤에 보존이 지우지 않는 것, "실행 도중 지운다".
  - 대상 VM은 실행을 시작할 때마다 다시 고른다: "템플릿과 옮기는 중인 VM", "실행 도중 작업을 바꾼다".
  - 놓친 실행은 여럿이어도 한 번만 한다: "앞 실행이 다음 시각을 넘긴다". 노드마다 동시에 도는 백업 수를 지킨다: "다른 노드의 VM", 원격 복제·저장소 복사·손 백업의
    Task를 함께 세는 것.
  - 백업하지 못한 VM은 오류로 적고 실행을 이어 간다: "대상이 없어졌다".
  - 보존 정리는 실행이 끝난 동안 간격마다 다시 한다: "실행 뒤에 보존 값을 줄인다", "지우기 Task가 실패했다", "꺼 둔 작업의 보존", "파일 복원 세션이 열린 백업"(`crates/orbivisor-api/src/backups.rs::check_no_file_restore`).
  - 보존은 최신, 날, 주, 달의 차례로 남길 백업을 고른다: `copy_to.keep`이 없을 때, "의심 백업도 똑같이 센다", "대상을 바꾼 뒤의 옛 백업". 잠긴 백업은 지우지 않고
    센다: "잠금이 끝났다", `failed`가 늘지 않는 것.
  - 실패가 있는 실행은 경보로 한 번 알린다: "알림 본문", 리더가 바뀐 뒤. CLI의 바꾸기는 준 값만 바꾸고 나머지를 채운다: `get`, 저장소 작업의 `POOL`이 `-`인 것
    (안내서 `docs/guide/backup.md#저장소로-백업과-복원`이 적은 동작이다. 저장소 작업의 JSON에는 `pool`이 없고 `cell`이 없는 값을 `-`로 보인다).
- **설계가 밝힌 틈**: 백업 Task에는 시간 제한이 없어, 끝나지 않는 Task 하나가 실행 전체를 붙잡고 그동안 다음 실행도 시작하지 않는다. 끄면 남은 VM만 비우고, 작업을 지우거나 Task가 끝나야 풀린다(설계 §3 "알려진 틈").
- **다루지 않는 것**:
  - 백업 한 번을 만들고 채우기, 요청의 검사와 노드 고르기, 지우기 — `backups`, 증분으로 할 수 없는 까닭과 체인 — `incremental-backups`, 복원 — `backup-restore`, 라이브 복원 — `live-restore`,
    파일 복원 세션을 여닫는 규칙 — `file-restore`(보존이 그 백업을 건너뛰는 것은 여기에, 사용자의 지우기가 409인 것은 `backups`에 적었다)
  - 저장소의 상태와 쓸 수 있는 노드 — `backup-stores`, 같은 스케줄러가 줄 세우는 저장소 GC·검증 — `backup-store-upkeep`
  - `replicate`와 `copy_to`가 사본을 언제 만들고 다시 하는지, 사본이 쓰는 동시 수 — `backup-copies`(두 칸의 검사와 바꾸기, 사본 저장소의 보존 규칙은 여기에 적었다)
  - 백업이 잠겼는지의 셈, 잠금을 걸고 늘리는 규칙, 409 `backup_locked` — `backup-locks`(보존이 잠긴 백업을 건너뛰고 세는 것은 보존의 셈이라 여기에 적었다)
  - 공유 디스크가 있는 VM을 까닭 없이 건너뛰기(`D-53`) — `shared-disks`, 클러스터 사이에서 주고받는 중인 VM을 건드리지 않는 규칙 전체 — `fleet-incoming`·`fleet-move`
  - 의심 백업의 판정과 깨끗한 백업의 자동 잠금 — `backup-suspicion`
  - 상태 복구 뒤 보류 중에는 작업이 돌지 않는 것 — `cluster-restore`, 클러스터 상태의 예약 백업 — `state-backup`
  - 폴더의 `backup_bytes` 상한 — `folder-quotas`, 실패한 백업 Task의 다시 시도 단추와 끝난 Task의 정리 — `tasks`
  - 판과 기능을 보는 공통 방식 — `version-compat`, 원격의 등록과 지우기(`Q-593`) — `remotes`, 풀 지우기 — `storage-pools`
  - 복구 계획의 다시 보호가 만드는 백업 작업 — `dr-failover`, 권한 계산 — `permissions`, 요청의 감사 기록 — `audit-recording`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 가리키는 대상이 없어지거나 섞인 판이면 작업을 끄지 못한다. 지금 동작 — `PATCH`는 바꾸는 칸과 상관없이 합친 작업 전체를 다시 검사한다. 그래서 `{"enabled": false}`나 `keep`만 바꾸는 요청도 풀·저장소·원격이
    지워졌으면 400이고, 저장소가 읽기 전용이면 409 `store_read_only`다. 롤링 업그레이드처럼 판이 낮은 노드가 하나라도 있는 동안에는 `replicate`가 있는 작업이, 기능을 모르는 노드가 있으면 `store`·`copy_to`·`full_every`가 있는 작업이
    409 `cluster_upgrading`이다. 걸린 칸을 같은 요청에서 함께 고치거나 비우면 받는다. 의심하는 까닭 — 끄기는 새 칸이나 대상을 쓰지 않고, 풀·저장소·원격의 지우기는 작업을 보지 않는다(원격은 `Q-593`). 앵커 —
    `crates/orbivisor-api/src/backup_jobs.rs::patch_backup_job`, `crates/orbivisor-api/src/backup_jobs.rs::check_spec`.
  - 결함 의심: 공간이 모자란 VM 하나가 작업의 실행 전체를 붙잡는다. 지금 동작 — 풀 작업이 켜진 VM의 공유 LVM qcow2 디스크에 스냅샷 자리를 잡지 못하면 백업 요청의 검사가 507 `insufficient_storage`이고,
    스케줄러는 4xx만 `errors`에 적으므로 그 작업의 이번 차례를 로그 경고만 남기고 끝낸다. 그 VM은 큐에 남아 간격마다 되풀이되고, 이름이 뒤인 VM은 백업되지 않으며, 실행이 끝나지 않아 보존 정리와 다음 예약 실행이 멈추고 지금 실행은
    409 `job_running`이다. 자리가 나거나, 작업을 꺼서 다음 간격에 큐를 비우면 풀린다(끄기는 앞 항목에 걸릴 수 있다). 의심하는 까닭 — 같은 VM의 다른 거절(409)은 `errors`에 적고 다음 VM으로 가며, 5xx를 뺀 것은 저장소
    오류를 다음 간격에 다시 보려는 것이다. 예약 스냅샷의 `Q-207`과 꼴이 같지만 코드 자리와 영향이 다르다. 앵커 — `crates/orbivisor-api/src/backup_jobs.rs::dispatch`,
    `crates/orbivisor-api/src/backup_jobs.rs::advance`, `crates/orbivisor-api/src/snapshot_reserve.rs::check_room`.
  - 결함 의심: 사본 보내기를 끄거나 사본 저장소를 바꾸면 이미 만든 사본이 작업의 `keep`으로 지워진다(`backup-copies`에도 걸린다). 지금 동작 — 사본은 원본의 `spec.job`을 물려받고, 보존은 지금 `copy_to`가 가리키는 저장소에만
    `copy_to.keep`을 쓴다. 그래서 `copy_to`를 비우거나(`--no-copy`) 다른 저장소로 바꾸면 옛 사본 저장소에는 다음 간격부터 작업의 `keep`을 쓴다. `keep.daily`가 7이고 `copy_to.keep`이 `daily` 30·`monthly` 12였으면 사본도 7일치만
    남는다. 다음 실행을 기다리지 않는다. 작업의 `keep`이 모두 0이면 지우지 않고, 잠긴 사본은 남는다. 의심하는 까닭 — 안내서 `docs/guide/backup.md#옛-백업-옮기기와-저장소-사이-복사`의 `--no-copy` 예와 CLI 도움말
    (`crates/orbivisorctl/src/cli.rs::BackupJobSet`의 `no_copy`)은 만든 사본이 남는다고 하고, 복사를 적은 설계(2026-11-23 backup-store2 §12.5)는 끈 뒤의 보존을 적지 않았다. 앵커 —
    `crates/orbivisor-api/src/backup_jobs.rs::retention_of`, `crates/orbivisor-api/src/backup_jobs.rs::prune_after_run`, `crates/orbivisor-api/src/tasks/backup_store.rs::copy`.
  - 결함 의심: 작업의 저장소 사본은 동시 수를 클러스터 전체로 센다(`backup-copies`에도 걸린다). 지금 동작 — 끝나지 않은 백업·원격 복제·저장소 복사 Task가 모든 노드를 합쳐 `max_concurrent`(기본 2)개 이상이면 어느 노드에도 복사
    Task를 만들지 않는다. 의심하는 까닭 — 같은 함수의 주석과 설정의 뜻은 노드마다이고, 백업과 원격 복제는 노드마다 세며, 설계 §12.5는 복사가 복제와 같은 제한을 쓴다고 한다. 노드가 많으면 다른 노드의 백업이
    끝날 때까지 사본이 밀린다. 앵커 — `crates/orbivisor-api/src/backup_jobs.rs::copy`.
  - 결함 의심: 저장소로 백업하는 작업의 미리보기가 실제와 다르다. 지금 동작 — 요청에 `store`가 없어 `full_every`가 있으면 늘 체인으로 모의하고 조상을 남긴다. 저장소 백업은 `status.parent`를 비우므로 실제
    보존은 조상을 남기지 않아 `kept`가 실제보다 많다. 크기 추정도 `parent`가 없는 저장소의 증분을 전체로 세고, 저장소 백업의 `stored_bytes`는 새로 쓴 바이트라 전체 백업의 크기가 아니다(대장 `Q-969`). 의심하는 까닭 — 안내서는 미리보기가 실제와 같은 보존 정리를 쓴다고 하고, 저장소 백업은 체인이 없어 조상 보호 없이 지운다고 한다. 앵커 —
    `crates/orbivisor-api/src/backup_preview.rs::simulate`, `crates/orbivisor-api/src/tasks/backup_store.rs::bitmap_runs`, `web/src/backups/create/RetentionPreview.tsx::previewBody`.
  - 결함 의심: CLI의 `backup-job set`이 사본의 보존을 지금 값으로 채우지 않는다. 지금 동작 — `--copy-to S --copy-keep-last 5`는 나머지 세 단위를 0으로 보내고, `--copy-to S`만 주면 `keep` 없이 보내 저장돼 있던
    `copy_to.keep`이 없어진다(그 뒤 사본에는 작업의 `keep`을 쓴다). `--copy-to` 없이 다른 값과 함께 준 `--copy-keep-*`는 말없이 버리고 `updated`를 출력한다(만들기도 버린다). 의심하는 까닭 — 안내서의 `set` 예는 보존은 준 단위만
    바꾸고 나머지는 그대로라고 하고 `--keep-*`는 그렇게 한다. 앵커 — `crates/orbivisorctl/src/cli.rs::copy_to_value`, `crates/orbivisorctl/src/cli.rs::backup_job_set_body`.
  - 의문: 꺼 둔 작업도 보존 정리는 계속한다(원격 복제와 저장소 복사는 멈춘다). 시나리오 "꺼 둔 작업의 보존"은 지금 동작이고, 안내서와 설계는 끈 작업의 보존을 말하지 않아 의도인지 정하지 못했다. 앵커 —
    `crates/orbivisor-api/src/backup_jobs.rs::prune_after_run`.
