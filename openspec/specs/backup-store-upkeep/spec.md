# backup-store-upkeep

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 protection · 계보 계획 68 · 안내서 `docs/guide/backup.md#검증`, `docs/guide/backup.md#가비지-수집gc과-보존`

## Purpose

백업 저장소의 청크를 돌보는 두 일이다. 가비지 수집(GC)은 어느 백업도 가리키지 않는 청크를 지워 공간을 거두고, 검증은 백업의
매니페스트·인덱스·청크를 다시 읽어 깨진 것을 찾아 옆으로 옮기고 백업에 결과를 적는다. 리더가 저장소의 일정대로 돌리고, 운영자가
API·CLI·웹으로 지금 돌릴 수도 있다. 둘 다 백업과 나란히 돌므로, 쓰는 중인 백업이 가리킬 청크를 잃지 않게 하는 잠금과 다시 확인하는
규칙을 함께 적는다.

## Requirements

### Requirement: 가비지 수집을 지금 돌린다

API는 `POST /backup-stores/{key}/actions/gc`를 받으면 저장소가 준비되고 쓰기 저장소이며 같은 저장소의 끝나지 않은 가비지 수집이 없을 때만
Task `backup-store-gc`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 쓰기 저장소

- **WHEN** 준비된 쓰기 저장소 `dr`에 `POST /backup-stores/dr/actions/gc`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `backup-store-gc`, `spec.target`이 저장소 id인 Task다

#### Scenario: 읽기 전용 저장소

- **WHEN** 읽기 전용으로 붙인 저장소에 부른다
- **THEN** 409 `store_read_only`다

#### Scenario: 준비되지 않은 저장소

- **WHEN** `status.phase`가 `ready`가 아닌 저장소에 부른다
- **THEN** 409 `store_not_ready`다

#### Scenario: 이미 돌고 있다

- **GIVEN** 그 저장소를 대상으로 한 `backup-store-gc` Task가 끝나지 않았다
- **WHEN** 다시 부른다
- **THEN** 409 `store_busy`다

#### Scenario: 돌릴 노드나 기능이 없다

- **WHEN** 저장소를 쓸 수 있는 온라인 노드가 없거나, 기능 `backup-store`를 알리지 않은 노드가 있을 때 부른다
- **THEN** 앞은 409 `no_node`, 뒤는 409 `cluster_upgrading`이다

### Requirement: 저장소 검증은 고른 백업이나 일정의 규칙으로 돈다

API는 준비된 저장소에 `POST /backup-stores/{key}/actions/verify`를 받으면 본문의 `backups`(이름이나 id)를 담은 Task `backup-store-verify`를
만들어 202로 답하고, 그 저장소에 있지 않은 백업이 섞였으면 Task를 만들지 않고 400으로 거절해야 한다(SHALL).

#### Scenario: 정책 없이 지금 검증한다

- **WHEN** `spec.verify`와 명시한 백업이 모두 없다
- **THEN** 검증할 준비가 된 백업 중 미검증분과 기본 30일 재검증 기준을 충족한 백업을 골라 `full`로 검증한다
- **AND** 이 요청으로 예약 일정이 생기지는 않는다

#### Scenario: 백업을 골라 검증한다

- **WHEN** `{"backups": ["b1", "b2"]}`로 부른다
- **THEN** 202이고, Task가 끝나면 두 백업의 `status.verify.state`가 `ok`다

#### Scenario: 다른 저장소의 백업

- **WHEN** 다른 저장소나 백업 풀에 있는 백업을 `backups`에 적는다
- **THEN** 400이고, 없는 이름이면 404다

#### Scenario: 읽기 전용 저장소와 겹친 요청

- **WHEN** 읽기 전용 저장소에 부르거나, 앞의 검증 Task가 끝나지 않았을 때 다시 부른다
- **THEN** 둘 다 202로 받는다(가비지 수집과 달리 `store_read_only`·`store_busy`로 거절하지 않는다)

#### Scenario: 준비되지 않은 저장소에 검증을 부른다

- **WHEN** `status.phase`가 `ready`가 아닌 저장소에 부르거나, 준비됐지만 쓸 수 있는 온라인 노드가 없을 때 부른다
- **THEN** 앞은 409 `store_not_ready`, 뒤는 409 `no_node`다
- **AND** 기능 `backup-store`를 알리지 않은 노드가 있으면 저장소의 상태를 보기 전에 409 `cluster_upgrading`이다

#### Scenario: 고른 백업이 준비되지 않았다

- **WHEN** `ready`가 아닌 백업의 id를 적어 부른다
- **THEN** 202이고, Task는 그 백업을 건너뛰며 `last_verify.snapshots`에 세지 않는다

### Requirement: 백업 하나를 지금 검증한다

API는 `POST /backups/{key}/actions/verify`를 받으면 `ready`인 저장소 백업에만 그 백업 하나를 담은 Task `backup-store-verify`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 저장소 백업

- **WHEN** 저장소에 있는 `ready` 백업에 부른다
- **THEN** 202이고, Task가 끝나면 그 백업의 `status.verify.state`가 `ok`다

#### Scenario: 백업 풀의 백업

- **WHEN** 백업 풀에 있는 백업에 부른다
- **THEN** 400이고, 저장소의 백업만 검증하니 `convert`로 옮기라는 글이 온다

#### Scenario: 준비되지 않은 백업

- **WHEN** 만드는 중인 저장소 백업에 부르거나, 백업은 `ready`인데 저장소가 `ready`가 아니다
- **THEN** 앞은 409 `backup_not_ready`, 뒤는 409 `store_not_ready`다

#### Scenario: 백업을 검증할 노드나 기능이 없다

- **WHEN** 저장소를 쓸 수 있는 온라인 노드가 없거나, 기능 `backup-store`를 알리지 않은 노드가 있을 때 부른다
- **THEN** 앞은 409 `no_node`, 뒤는 409 `cluster_upgrading`이다

### Requirement: 저장소 일은 저장소 권한, 백업 검증은 백업 권한을 본다

API는 저장소의 가비지 수집과 검증에는 루트의 `storage.config`를, 백업 하나의 검증에는 그 백업의 `backup.create`를 요구해야 한다(SHALL).

#### Scenario: 폴더에서만 백업 권한을 가진 사용자

- **GIVEN** 폴더 `/teamA`의 `backup.create`만 가진 사용자
- **WHEN** 그 폴더 VM의 저장소 백업에 `POST /backups/{key}/actions/verify`를, 저장소에 `POST /backup-stores/{key}/actions/verify`를 부른다
- **THEN** 앞은 202이고 뒤는 403이다

### Requirement: 리더가 저장소의 일정대로 줄 세운다

리더는 `[backup] tick_secs`(기본 60초)마다 준비된 저장소의 `next_gc`와 `next_verify`를 보고, 지난 시각이면 돌릴 노드가 있을 때 해당 Task를 하나 만든 뒤 지금부터 센
다음 시각으로 옮겨야 한다(SHALL).

#### Scenario: 시각이 지났다

- **GIVEN** `next_gc`와 `next_verify`가 이미 지났다
- **WHEN** 리더의 회차가 돈다
- **THEN** `backup-store-gc`와 `backups`가 빈 `backup-store-verify`가 하나씩 생기고 두 시각은 앞으로 옮겨진다(놓친 실행이 여럿이어도 한 번이다)

#### Scenario: 같은 일이 아직 돈다

- **GIVEN** 그 저장소의 같은 종류 Task가 끝나지 않았다(시점 되돌리기 Task는 가비지 수집으로 센다)
- **WHEN** 시각이 지난 회차가 돈다
- **THEN** 새 Task를 만들지 않고 다음 시각으로만 옮긴다

#### Scenario: 일정이 없는 일

- **WHEN** 저장소가 읽기 전용이거나 `spec.verify`가 없다
- **THEN** 앞은 `next_gc`가, 뒤는 `next_verify`가 비고 그 일을 예약하지 않는다

#### Scenario: 돌릴 노드가 없다

- **WHEN** 저장소를 쓸 수 있는 온라인 노드가 없다
- **THEN** 다음 시각을 옮기지 않고 다음 회차에 다시 본다

#### Scenario: 맡은 노드가 시작하기 전에 오프라인이 됐다

- **GIVEN** 예약으로 만든 Task가 아직 `pending`인데 맡은 노드가 오프라인이 되었다
- **WHEN** 리더가 그 노드를 오프라인으로 본 지 60초가 지난다
- **THEN** Task는 `node <id> is offline`으로 실패하고, 다음 시각은 만들 때 이미 옮겼으므로 그 시각까지 새 Task를 만들지 않는다

### Requirement: 새 백업을 곧 검증한다

리더는 `spec.verify.verify_new`가 켜진 저장소에서 검증한 적 없는 `ready` 백업을 찾으면, 끝나지 않은 검증 Task가 이미 담은 것을 빼고 하나의
`backup-store-verify` Task로 묶어 줄 세워야 한다(SHALL).

#### Scenario: 한 회차에 새 백업이 둘이다

- **GIVEN** 예약 검증 시각은 지나지 않았고, 새 백업 둘이 `ready`이며 `status.verify`가 없다
- **WHEN** 리더의 회차가 돈다
- **THEN** 두 id를 담은 검증 Task가 하나 생긴다

#### Scenario: 예약 검증과 겹친 회차

- **GIVEN** 그 저장소에 끝나지 않은 검증 Task가 없다
- **WHEN** 같은 회차에 예약 검증 시각도 지났다
- **THEN** 새 백업 검증 Task는 따로 만들지 않고 예약 검증 하나만 만든다(예약 검증이 검증한 적 없는 백업을 먼저 고른다)
- **AND** 끝나지 않은 검증 Task가 있었으면 이 회차에는 둘 다 만들지 않고 `next_verify`만 옮긴다

#### Scenario: 이 클러스터가 만들지 않은 백업

- **WHEN** 원격에서 받은 사본이 `ready`가 되거나, 읽기 전용 저장소에서 백업을 가져오거나, 시점 되돌리기가 `failed` 백업을 되살렸다
- **THEN** 셋 다 `status.verify`가 비어 있으므로 다음 회차에 새 백업으로 보고 검증 Task에 담는다

### Requirement: 예약 검증은 오래 검증하지 않은 백업을 고른다

검증 Task는 저장소에 `spec.verify`가 없어도 `backups`가 비었으면 그 저장소의 `ready` 백업 가운데 검증한 적이 없거나 마지막 검증이
`reverify_days`(기본 30)일보다 오래된 것만, 검증한 적 없는 것부터 오래된 차례로 검증해야 한다(SHALL).

#### Scenario: 섞인 백업

- **GIVEN** `reverify_days`가 30이고 마지막 검증이 각각 없음, 40일 전, 31일 전, 1일 전인 백업이 있다
- **WHEN** 예약 검증이 고른다
- **THEN** 없음, 40일 전, 31일 전의 차례로 셋을 고르고 1일 전인 것은 고르지 않는다

#### Scenario: 어제 검증에 실패한 백업

- **GIVEN** `reverify_days`가 30이고 마지막 검증이 1일 전이며 `failed`인 백업이 있다
- **WHEN** 예약 검증이 고른다
- **THEN** 결과가 아니라 시각만 보므로 고르지 않는다
- **AND** 그 백업을 골라 검증하면 기한과 관계없이 다시 본다

### Requirement: 같은 노드의 저장소 Task는 차례로 돈다

노드는 한 저장소를 대상으로 한 초기화·가비지 수집·검증·가져오기·시점 되돌리기 Task를 받은 차례로 하나씩, 시간 제한 없이 실행해야 한다(SHALL).

#### Scenario: 검증이 도는 중의 가비지 수집

- **GIVEN** 노드 `n1`에서 저장소 `st`의 검증이 돌고 있다
- **WHEN** 같은 노드에 `st`의 가비지 수집 Task가 온다
- **THEN** 검증이 끝난 뒤 시작한다
- **AND** 다른 노드로 간 Task는 함께 돌 수 있다

### Requirement: 주인이 아니게 된 저장소에서는 가비지 수집을 멈춘다

가비지 수집 Task는 시작할 때, 쓸기 잠금을 쥔 뒤, 쓸기를 마친 뒤에 `owner.json`을 읽어 주인이 이 클러스터의 이 저장소 리소스가 아니면
저장소를 `failed`로 바꾸고 `store was taken over by cluster "<이름>"`으로 시작하는 오류로 실패해야 한다(SHALL).

#### Scenario: 시작 전에 넘겨받혔다

- **WHEN** 다른 클러스터가 저장소를 넘겨받은 뒤 옛 주인이 가비지 수집을 돌린다
- **THEN** Task는 `taken over`를 담은 오류로 실패하고 청크를 지우지 않는다

#### Scenario: 쓸기 동안 넘겨받혔다

- **GIVEN** `status.sweeping`이 참인 동안 클러스터 `dr`이 주인 표식을 썼다
- **WHEN** 쓸기가 끝난다
- **THEN** Task는 실패하고 저장소의 `phase`는 `failed`이며 `owner.json`의 주인은 `dr` 그대로다
- **AND** 오류는 `store was taken over by cluster "dr" while this GC was sweeping`이다

#### Scenario: 쓸기 잠금을 쥔 뒤에 넘겨받힌 것을 알았다

- **WHEN** 가비지 수집이 쓸기 잠금을 쥔 뒤 다시 읽은 주인이 클러스터 `dr`이다
- **THEN** 청크를 지우지 않고 `store was taken over by cluster "dr"; nothing was removed`로 실패한다

### Requirement: 저장소의 모든 인덱스가 가리키는 청크를 표시한다

가비지 수집 Task는 매니페스트가 있든 없든 저장소의 모든 인덱스(`.fidx`)를 읽어 가리키는 청크를 표시하고, 인덱스를 하나라도 읽지 못하면
아무 청크도 지우지 않고 실패해야 한다(SHALL).

#### Scenario: 깨진 인덱스

- **GIVEN** 백업 하나의 `disk0.fidx`가 깨졌다
- **WHEN** 가비지 수집이 표시한다
- **THEN** 오류로 멈추고 쓸기로 가지 않는다

#### Scenario: 표시하는 동안 지워진 백업

- **WHEN** 나열한 인덱스가 읽기 전에 사라졌다
- **THEN** 오류로 보지 않고 넘어간다

#### Scenario: 표시한 뒤 생긴 백업

- **WHEN** 첫 표시 뒤에 새 인덱스가 생겼다
- **THEN** 기다리는 동안과 쓸기 잠금을 쥔 뒤에 새 인덱스만 다시 읽어 더한다

### Requirement: 시작할 때 쓰는 중이던 백업이 끝나기를 기다린다

가비지 수집 Task는 시작할 때 그 저장소에 `pending`이던 백업이 모두 `pending`에서 벗어날 때까지 쓸지 않고, 24시간을 넘기면 아무것도 지우지 않고
실패해야 한다(SHALL).

#### Scenario: 만드는 중인 백업

- **GIVEN** 가비지 수집이 시작할 때 백업 `p1`이 `pending`이다
- **WHEN** 표시를 마친다
- **THEN** `status.gc.phase`는 `wait`에 머물고, `p1`이 끝난 뒤에야 쓸기로 간다

#### Scenario: 복사하거나 옮기는 중인 백업

- **WHEN** 시작할 때 다른 저장소에서 복사하거나 백업 풀에서 옮기는 중인 백업이 `pending`이다
- **THEN** 만드는 중인 백업과 똑같이 끝나기를 기다린다
- **AND** 그 백업도 매니페스트를 쓰기 전에 `committing`에 들고 `sweep_epoch`를 다시 본다

#### Scenario: 24시간을 넘겼다

- **WHEN** `p1`이 24시간 뒤에도 `pending`이다
- **THEN** `backups p1 did not finish in time; nothing was removed`로 실패한다

#### Scenario: 다른 클러스터에서 받는 사본

- **WHEN** 시작할 때 `receiving`인 사본만 있다
- **THEN** 그 사본을 기다리지 않고 쓸기로 간다

### Requirement: 쓸기와 백업의 커밋은 겹치지 않는다

가비지 수집 Task는 저장소의 `committing`이 비었을 때만 `sweeping`을 켜고 `sweep_epoch`를 1 올려야 하며, 백업과 받는 사본은 `sweeping`이 참인 동안
`committing`에 들지 않아야 한다(SHALL).

#### Scenario: 커밋 중인 백업이 있다

- **GIVEN** 기다리던 백업은 끝났지만 `committing`에 id가 남아 있다
- **WHEN** 가비지 수집이 쓸기로 가려 한다
- **THEN** `sweeping`은 거짓인 채 기다리고, `committing`이 비면 쓸기를 시작해 `sweep_epoch`가 1 오른다
- **AND** 이 기다림에는 `pending` 백업을 기다릴 때의 24시간 한도가 없다

#### Scenario: 쓸기 중에 커밋하려는 백업

- **WHEN** `sweeping`이 참일 때 백업이 매니페스트를 쓰려 한다
- **THEN** 백업 Task는 `sweeping`이 거짓이 될 때까지 기다렸다가 `committing`에 들고 매니페스트를 쓴다

### Requirement: 쓸기 뒤에 커밋하는 백업은 건너뛴 청크를 다시 올린다

백업 Task는 시작할 때 본 `sweep_epoch`가 커밋할 때 달라졌거나 시작할 때 `sweeping`이 참이었으면, 이미 있다고 보고 올리지 않은 청크를 다시
확인해 사라진 것을 원본 디스크에서 다시 올린 뒤에 매니페스트를 써야 한다(SHALL).

#### Scenario: 건너뛴 청크를 쓸기가 지웠다

- **GIVEN** 백업 `b1`이 이미 있던 청크 하나를 올리지 않고 건너뛰었다
- **WHEN** `b1`이 커밋하기 전에 쓸기가 그 청크를 지우고 끝난다
- **THEN** `b1`은 그 청크를 다시 올리고 성공하며, `store_stats.new_chunks`에 그 청크가 들어가고 복원한 디스크는 원본과 같다

### Requirement: 표시되지 않은 오래된 청크만 지운다

가비지 수집 Task는 저장소 시계로 잰 시작 시각보다 300초 넘게 앞서 올라왔고 표시되지 않은 청크와 하루 넘게 묵은 임시 파일만 지워야 한다(SHALL).

#### Scenario: 오래된 쓰레기와 갓 올라온 쓰레기

- **GIVEN** 아무도 가리키지 않는 청크가 하나는 1시간 전, 하나는 방금 올라왔다
- **WHEN** 가비지 수집이 돈다
- **THEN** 1시간 전 것만 지우고 방금 것은 남기며 `kept_young`은 1이다

#### Scenario: 경계

- **WHEN** 표시되지 않은 청크의 시각이 시작 시각보다 정확히 300초 앞선다
- **THEN** 남기고, 301초 앞서면 지운다

#### Scenario: 지운 백업과 남은 백업

- **GIVEN** 백업 `b1`을 지웠고 `b2`가 청크 일부를 함께 쓴다
- **WHEN** 가비지 수집이 돈다
- **THEN** `b1`만 쓰던 오래된 청크만 지우고 `b2`는 그대로 복원된다

#### Scenario: 청크가 아닌 것

- **WHEN** 저장소에 `bad/`·`keys/`·`snapshots/` 아래 객체가 있다
- **THEN** 쓸기는 `chunks/`만 나열하므로 지우지 않는다(표시는 `snapshots/`를 나열해 인덱스를 읽기만 한다)

#### Scenario: 시각을 읽지 못한 객체

- **WHEN** S3의 목록이 표시되지 않은 청크의 `LastModified`를 주지 않거나 읽을 수 없는 꼴로 준다
- **THEN** 방금 올라온 것으로 보고 남기며 `kept_young`에 센다

### Requirement: 가비지 수집은 결과와 사용량을 남긴다

끝난 가비지 수집 Task는 저장소의 `last_gc`에 시작·끝 시각과 지운 청크 수·바이트·`kept_young`을, `usage`에 스냅샷 수·남은 청크 수·저장 바이트·논리
바이트를 적고, 아직 주인이면 `owner.json`의 하트비트를 새로 써야 한다(SHALL).

#### Scenario: 끝난 뒤의 상태

- **GIVEN** 8 MiB 디스크를 담은 백업 하나가 남고 쓰레기 청크 둘을 지웠으며 갓 올라온 쓰레기 하나를 남겼다
- **WHEN** 가비지 수집이 끝난다
- **THEN** `last_gc.removed_chunks`는 2, `last_gc.kept_young`은 1, `last_gc.error`는 없다
- **AND** `usage.snapshots`는 1, `usage.logical_bytes`는 8 MiB이고 `gc`는 비며 `sweeping`은 거짓이다

### Requirement: 실패한 가비지 수집은 잠금을 놓는다

노드는 저장소의 `gc`를 쥔 가비지 수집 Task가 실패하면 그 `gc`와 `sweeping`을 풀고 `last_gc.error`에 까닭을 적어야 한다(SHALL).

#### Scenario: 쓸기를 마치고 실패했다

- **WHEN** 쓸기 뒤에 넘겨받은 것이 드러나 Task가 실패한다
- **THEN** `sweeping`은 거짓이고 `gc`는 빈다

#### Scenario: 도는 중에 orbivisord가 다시 떴다

- **WHEN** 가비지 수집을 돌리던 노드의 orbivisord가 다시 시작한다
- **THEN** Task를 이어 하지 않고 `interrupted: orbivisord restarted`로 시작하는 오류로 실패시키며 잠금을 푼다

#### Scenario: 다른 Task가 `gc`를 쥐고 있다

- **GIVEN** 다른 노드에서 도는 가비지 수집이나 시점 되돌리기가 저장소의 `gc`를 쥐고 있다
- **WHEN** 이 노드에서 가비지 수집 Task가 시작한다
- **THEN** `another GC (task <id>) is running`으로 실패하고, 남이 쥔 `gc`와 `sweeping`은 그대로다

### Requirement: 주인 없는 저장소 잠금은 리더가 푼다

리더는 `[janitor] tick_secs`(기본 10초)마다 저장소를 보고, 쥔 Task가 끝났거나 없는 `gc`·`sweeping`·`quarantining`과 더는 쓰이지 않는 `committing`의 id만 풀어야 한다(SHALL).

#### Scenario: 끝난 Task의 잠금

- **GIVEN** `gc.task`나 `quarantining`이 가리키는 Task가 `failed`나 `succeeded`다
- **WHEN** 리더의 정리 회차가 돈다
- **THEN** 그 잠금이 풀린다(같은 저장소의 다른 검증이 돌고 있어도 푼다)

#### Scenario: 죽은 백업의 커밋

- **GIVEN** `committing`에 도는 백업, 채우는 Task가 없는 `pending` 백업, 이미 `ready`인 백업의 id가 있다
- **WHEN** 정리 회차가 돈다
- **THEN** 도는 백업의 id만 남는다(받는 사본은 마지막으로 받은 지 600초까지 남긴다)

#### Scenario: 돌리던 노드가 오프라인이다

- **WHEN** 가비지 수집이나 검증을 돌리던 노드가 오프라인이 되었다
- **THEN** 그 노드가 아직 저장소를 고치고 있을 수 있으므로 `running` Task와 `gc`·`sweeping`·`quarantining`을 그대로 둔다
- **AND** 이 저장소의 새 커밋은 `sweeping`이 참이거나 `quarantining`이 찬 동안에만 기다린다
- **AND** 표시하거나 기다리던 중이어서 `gc`만 남았으면 커밋은 되고, 다음 가비지 수집 요청이 409 `store_busy`다

### Requirement: 검증은 백업을 이루는 모든 것을 맞춰 본다

검증 Task는 백업마다 매니페스트(암호화 저장소면 인증까지), 설정과 펌웨어 블롭, 디스크 이름·크기, 인덱스 해시를 확인하고, 방식이 `full`이면
모든 청크를 읽어 풀고 id를 다시 맞춰야 한다(SHALL).

#### Scenario: 성한 백업

- **GIVEN** 백업 둘이 청크 하나를 함께 쓴다
- **WHEN** 한 실행에서 둘을 `full`로 검증한다
- **THEN** 둘 다 `ok`이고 함께 쓰는 청크는 한 번만 읽는다

#### Scenario: 고친 매니페스트

- **WHEN** 암호화 저장소에서 매니페스트의 `created_at`을 바꿔 써 두었다
- **THEN** 그 백업은 `authentication failed`를 담은 오류로 실패다

#### Scenario: 디스크가 다르다

- **WHEN** 매니페스트의 디스크 크기가 백업 리소스와 다르다
- **THEN** `the disks in the store do not match the backup`으로 실패다

#### Scenario: 정책이 없는 저장소

- **WHEN** `spec.verify`가 없는 저장소의 백업을 골라 검증한다
- **THEN** `full`로 검증한다

### Requirement: `metadata` 검증은 청크를 읽지 않는다

검증 Task는 저장소의 `verify.mode`가 `metadata`이면 청크마다 있는지와 머리보다 짧지 않은지만 보아야 한다(SHALL).

#### Scenario: 내용만 바뀐 청크

- **WHEN** 청크의 길이는 그대로이고 내용 한 바이트가 바뀌었다
- **THEN** `metadata` 검증은 통과한다

#### Scenario: 없거나 잘린 청크

- **WHEN** 청크 하나가 없고 다른 하나가 4바이트로 잘렸다
- **THEN** 깨진 청크는 2다

### Requirement: 깨진 청크는 지우지 않고 옆으로 옮긴다

검증 Task는 쓰기 저장소에서 찾은 깨진 청크를 `bad/<id>.<시각>`으로 옮기고, 읽기 전용 저장소에서는 옮기지 않고 결과만 적어야 한다(SHALL).

#### Scenario: 쓰기 저장소

- **WHEN** 청크 하나의 마지막 바이트가 바뀐 백업을 `full`로 검증한다
- **THEN** 청크는 원래 자리에서 사라지고 `bad/` 아래에 하나 생기며 저장소의 `status.bad_chunks`(옮긴 청크의 합)가 1 오른다

#### Scenario: 읽기 전용 저장소

- **WHEN** 읽기 전용 저장소에서 잘린 청크를 찾는다
- **THEN** 백업은 실패로 적히고 청크는 그 자리에 있다

#### Scenario: 없는 청크

- **WHEN** 가리키는 청크가 저장소에 없다
- **THEN** 백업의 `status.verify.bad_chunks`와 저장소의 `last_verify.bad`에는 깨진 것으로 센다
- **AND** 옮길 것이 없으므로 저장소의 `status.bad_chunks`는 오르지 않는다

### Requirement: 청크를 옮기는 동안 커밋을 막는다

검증 Task는 `committing`이 비었을 때만 자기 id를 `quarantining`에 적고 청크를 옮긴 뒤 지워야 하며, 그동안 백업과 받는 사본은 커밋을 기다려야 한다(SHALL).

#### Scenario: 받는 사본의 완료

- **GIVEN** 받는 저장소의 `quarantining`이 차 있다
- **WHEN** 원격 복제가 청크를 다 보내고 완료를 청한다
- **THEN** 사본은 `receiving`에 머물고, 잠금이 풀리면 `ready`가 된다

#### Scenario: 앞서 놓지 못한 자기 잠금

- **GIVEN** `quarantining`에 이 검증 Task의 id가 이미 있다
- **WHEN** 이 Task가 깨진 청크를 옮긴다
- **THEN** 자기 잠금을 기다리지 않고 옮기며 끝나면 푼다

### Requirement: 옮긴 청크는 다음 백업이 다시 올린다

백업 Task는 커밋할 때 `bad/`에 있는 id 가운데 자기가 건너뛰었거나 base 인덱스에서 물려받은 청크가 저장소에 없으면 원본 디스크에서 다시 올려야 한다(SHALL).

#### Scenario: base에서 물려받은 청크

- **GIVEN** 백업 `f1`의 검증이 `f2`와 함께 쓰는 청크를 `bad/`로 옮겼고 `f2`는 검증하지 않았다
- **WHEN** `f2`를 base로 증분 백업을 한다
- **THEN** 바뀌지 않은 그 청크도 다시 올라가고, 증분을 복원하면 원본과 같다

#### Scenario: 검증에 실패한 백업 다음의 증분

- **GIVEN** base가 될 백업의 `status.verify.state`가 `failed`다
- **WHEN** 증분 백업을 한다
- **THEN** 디스크 전체를 읽고 `full_reason`은 `a chunk of the base backup failed verification`이며 깨졌던 청크가 다시 올라간다

#### Scenario: 나은 뒤의 옛 백업

- **WHEN** 청크가 다시 올라간 뒤 실패했던 백업을 다시 검증한다
- **THEN** `ok`다

### Requirement: 검증 결과를 백업과 저장소에 적는다

검증 Task는 검증한 백업마다 `status.verify`에 시각·상태(`ok`나 `failed`)·깨진 청크 수·오류를, 저장소의 `last_verify`에 백업 수·확인한 청크 수·깨진 청크
수를 적고, 실패한 백업이 있어도 경고를 남기며 성공으로 끝나야 한다(SHALL).

#### Scenario: 깨진 백업이 있다

- **WHEN** 청크 하나가 깨진 백업 `b1`을 검증한다
- **THEN** `b1`의 `status.verify`는 `state` `failed`, `bad_chunks` 1이고 저장소의 `last_verify.bad`는 1이다
- **AND** Task의 상태는 `succeeded`이고 `status.error`는 `1 backup(s) failed verification: b1`이다

#### Scenario: 검증하는 중에 orbivisord가 다시 떴다

- **GIVEN** 고른 백업 셋 가운데 하나의 검증을 마쳤다
- **WHEN** 검증을 돌리던 노드의 orbivisord가 다시 시작한다
- **THEN** Task를 이어 하지 않고 `interrupted: orbivisord restarted`로 시작하는 오류로 실패시키며 그 글을 저장소의 `last_verify.error`에 적는다
- **AND** 마친 백업의 `status.verify`는 새 결과로 남고 나머지 둘은 앞의 결과 그대로다

### Requirement: 저장소에 닿지 못한 검증은 백업을 탓하지 않는다

검증 Task는 저장소에 닿지 못하면 실패로 끝나 저장소의 `last_verify.error`에 까닭을 적고, 확인하지 못한 백업의 `status.verify`는 바꾸지 않아야 한다(SHALL).

#### Scenario: S3가 503을 낸다

- **WHEN** 검증하는 동안 S3가 다시 하기 한도를 넘겨 503을 낸다
- **THEN** Task는 `failed`이고 `last_verify.error`가 차며, 그 백업은 앞의 검증 결과를 그대로 가진다

### Requirement: 검증에 실패한 백업마다 경보가 참이다

리더는 조건 `backup_verify_failed`인 경보 규칙을 백업마다 평가해, 마지막 검증이 `failed`인 동안 참으로 두고 다시 검증해 `ok`이거나 백업을 지우면 풀어야 한다(SHALL).

#### Scenario: 실패와 해제

- **GIVEN** 백업 `web-1`의 `status.verify`가 `failed`이고 깨진 청크가 2다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상이 백업 `web-1`인 알림이 가고 본문에 `2 bad chunks`가 있다
- **AND** 다시 검증해 `ok`가 되면 경보가 풀린다

#### Scenario: 기본 규칙과 섞인 판

- **WHEN** 기본 규칙 `default-backup-verify-failed`를 보거나, 기능 `backup-store`를 모르는 노드가 있을 때 이 조건의 규칙을 만든다
- **THEN** 앞은 심각도 `warning`에 지속 시간 0이고, 뒤는 409 `cluster_upgrading`이다

### Requirement: CLI로 돌리고 끝을 기다린다

CLI는 `backup-store gc`, `backup-store verify`, `backup verify`에 `--wait`가 있으면 Task가 끝날 때까지 24시간까지 기다려 결과를 보이고, 없으면 Task id만 보이고
끝나야 한다(SHALL).

#### Scenario: 가비지 수집을 기다린다

- **WHEN** `orbivisorctl backup-store gc st --wait`를 돌린다
- **THEN** 끝나면 `GC of backup store st done`을 찍는다

#### Scenario: 백업 하나의 검증을 기다린다

- **WHEN** `orbivisorctl backup verify incr --wait`를 돌리고 백업이 성하다
- **THEN** `backup incr verified: ok`를 찍는다
- **AND** 깨졌으면 `verified: failed (N bad chunks…)`를 찍고 Task가 성공했으므로 명령도 성공으로 끝난다

#### Scenario: 백업을 골라 검증한다

- **WHEN** `orbivisorctl backup-store verify offsite --backup a --backup b`를 돌린다
- **THEN** 본문 `{"backups": ["a", "b"]}`로 요청하고 Task id를 찍는다

### Requirement: 웹은 할 수 있는 일만 단추로 연다

웹은 루트 `storage.config`가 있는 사용자의 저장소 서랍에 가비지 수집·검증 단추를, `backup.create`가 있는 사용자의 백업 목록에 검증 메뉴를 두되, 읽기 전용
저장소의 가비지 수집과 백업 풀에 있는 백업의 검증은 보이지 않아야 한다(SHALL).

#### Scenario: 쓰기 저장소

- **WHEN** 준비된 쓰기 저장소의 서랍에서 두 단추를 누른다
- **THEN** `actions/gc`와 `actions/verify`를 차례로 부른다(검증은 백업을 고르지 않은 빈 본문이다)

#### Scenario: 이미 도는 가비지 수집

- **WHEN** 저장소의 `status.gc`가 차 있거나 저장소가 `ready`가 아니다
- **THEN** 가비지 수집 단추는 눌리지 않는다(검증 단추는 뒤의 경우에만 눌리지 않는다)

#### Scenario: 백업 목록의 검증 메뉴

- **GIVEN** 저장소에 있는 `ready` 백업 `web-s1`과 백업 풀에 있는 백업 `web-1`
- **WHEN** 백업마다 메뉴를 연다
- **THEN** `web-s1`의 메뉴에서 검증을 고르면 `POST /backups/{key}/actions/verify`를 부르고, `web-1`의 메뉴에는 검증이 없다

### Requirement: 웹은 마지막 가비지 수집·검증과 백업마다의 검증 결과를 보인다

웹은 저장소 목록과 서랍에 도는 가비지 수집의 단계나 마지막 가비지 수집의 결과와 마지막 검증의 결과를, 백업 목록에 백업마다 마지막 검증의 결과를
보여야 한다(SHALL).

#### Scenario: 마지막 가비지 수집

- **WHEN** 저장소의 `last_gc`가 `removed_chunks` 3, `removed_bytes` 12 MiB이고 오류가 없다
- **THEN** 끝난 시각과 "조각 3개 지움(12 MiB)"을 보인다
- **AND** `last_gc.error`가 있으면 그 글을, 한 번도 돌지 않았으면 "안 함"을 보인다

#### Scenario: 도는 가비지 수집의 단계

- **WHEN** 저장소의 `status.gc.phase`가 `sweep`이다
- **THEN** 마지막 결과 대신 "공간 정리: 안 쓰는 조각 지우는 중"을 보인다
- **AND** 시점 되돌리기가 `gc`를 쥐고 있으면 단계 대신 "시점으로 되돌리는 중"을 보인다

#### Scenario: 저장소의 마지막 검증

- **WHEN** 한 저장소의 마지막 검증은 백업이 모두 성했고, 다른 저장소의 `last_verify.bad`는 2다
- **THEN** 앞은 "확인됨", 뒤는 "깨진 조각 2개"와 끝난 시각을 보인다

#### Scenario: 서랍에만 있는 것

- **WHEN** 저장소의 서랍을 연다
- **THEN** `next_gc`와 `next_verify`의 시각, 저장소의 `status.bad_chunks`, 마지막 검증의 백업 수·청크 수와 `last_verify.error`도 보인다

#### Scenario: 백업 목록의 검증 칸

- **GIVEN** 검증이 `ok`인 백업, 깨진 청크 2로 `failed`인 백업, 검증한 적 없는 저장소 백업, 백업 풀의 백업이 있다
- **WHEN** 백업 목록을 연다
- **THEN** 검증 칸은 차례로 "확인됨", "깨진 조각 2개", "안 함", "—"다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 가비지 수집을 지금 돌린다 | `crates/orbivisor-api/src/backup_stores.rs::gc_store` `crates/orbivisor-api/src/backup_stores.rs::check_not_running` `crates/orbivisor-api/src/backups.rs::check_store` | `crates/orbivisor-api/tests/backup_stores.rs::take_over_follows_the_heartbeat_rule` `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| 저장소 검증은 고른 백업이나 일정의 규칙으로 돈다 | `crates/orbivisor-api/src/backup_stores.rs::verify_store` `crates/orbivisor-api/src/backup_stores.rs::start_verify` `crates/orbivisor-api/src/tasks/store_tasks.rs::verify` `crates/orbivisor-types/src/backup_store.rs::default_reverify_days` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_versioned_store_recovers_from_deletes_and_overwrites` | 시험 |
| 백업 하나를 지금 검증한다 | `crates/orbivisor-api/src/backups.rs::verify_backup` `crates/orbivisor-api/src/backups.rs::check_ready` `crates/orbivisor-api/src/backups.rs::check_store` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel` | 시험 |
| 저장소 일은 저장소 권한, 백업 검증은 백업 권한을 본다 | `crates/orbivisor-api/src/authz_routes.rs` | — | 코드 |
| 리더가 저장소의 일정대로 줄 세운다 | `crates/orbivisor-api/src/backup_jobs.rs::store_tick` `crates/orbivisor-api/src/backup_jobs.rs::schedule_store` `crates/orbivisor-api/src/stores.rs::task_node` `crates/orbivisor-api/src/janitor.rs::decide` | `crates/orbivisor-api/tests/backup_store_tasks.rs::the_scheduler_queues_gc_verify_and_store_jobs` | 시험 |
| 새 백업을 곧 검증한다 | `crates/orbivisor-api/src/backup_jobs.rs::schedule_store` | — | 코드 |
| 예약 검증은 오래 검증하지 않은 백업을 고른다 | `crates/orbivisor-types/src/backup_store.rs::due` `crates/orbivisor-api/src/tasks/store_tasks.rs::verify` | `crates/orbivisor-types/src/backup_store.rs::verify_due_picks_unverified_and_stale_ready_backups` | 시험 |
| 같은 노드의 저장소 Task는 차례로 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` | — | 코드 |
| 주인이 아니게 된 저장소에서는 가비지 수집을 멈춘다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::gc` `crates/orbivisor-api/src/tasks/store_tasks.rs::taken_over` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_take_over_during_the_sweep_is_not_undone` `crates/orbivisord/tests/backup_s3.rs::s3_two_cluster_disaster_recovery` | 시험 |
| 저장소의 모든 인덱스가 가리키는 청크를 표시한다 | `crates/orbivisor-store/src/gc.rs::mark` `crates/orbivisor-store/src/store.rs::list_snapshots` | `crates/orbivisor-store/src/engine_tests.rs::gc_stops_on_unreadable_index` | 시험 |
| 시작할 때 쓰는 중이던 백업이 끝나기를 기다린다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::gc` `crates/orbivisor-api/src/tasks/store_tasks.rs::writing` `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig` | `crates/orbivisor-api/tests/backup_store_tasks.rs::gc_waits_for_backups_that_were_running_and_for_commits` | 시험 |
| 쓸기와 백업의 커밋은 겹치지 않는다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::gc` `crates/orbivisor-api/src/tasks/backup_store.rs::begin_commit` `crates/orbivisor-api/src/backup_receive.rs::complete_store` | `crates/orbivisor-api/tests/backup_store_tasks.rs::gc_waits_for_backups_that_were_running_and_for_commits` `crates/orbivisor-api/tests/backup_store_tasks.rs::a_commit_after_a_sweep_reuploads_chunks_that_were_removed` | 시험 |
| 쓸기 뒤에 커밋하는 백업은 건너뛴 청크를 다시 올린다 | `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_commit_after_a_sweep_reuploads_chunks_that_were_removed` `crates/orbivisor-store/src/engine_tests.rs::gc_never_loses_committed_chunks` | 시험 |
| 표시되지 않은 오래된 청크만 지운다 | `crates/orbivisor-store/src/gc.rs::sweep_decision` `crates/orbivisor-store/src/gc.rs::sweep` `crates/orbivisor-store/src/backend/s3.rs::parse_list` | `crates/orbivisor-store/src/gc.rs::decisions` `crates/orbivisor-store/src/engine_tests.rs::gc_local_and_tmp_files` `crates/orbivisor-api/tests/backup_store_tasks.rs::gc_removes_only_old_unreferenced_chunks_and_records_usage` | 시험 |
| 가비지 수집은 결과와 사용량을 남긴다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::gc` `crates/orbivisor-store/src/store.rs::refresh_heartbeat` | `crates/orbivisor-api/tests/backup_store_tasks.rs::gc_removes_only_old_unreferenced_chunks_and_records_usage` | 시험 |
| 실패한 가비지 수집은 잠금을 놓는다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::gc_failed` `crates/orbivisor-api/src/tasks.rs::cleanup` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_take_over_during_the_sweep_is_not_undone` | 시험 |
| 주인 없는 저장소 잠금은 리더가 푼다 | `crates/orbivisor-api/src/tasks/backup_store.rs::stale_locks` `crates/orbivisor-api/src/janitor.rs::release_store_locks` `crates/orbivisor-api/src/janitor.rs::decide` | `crates/orbivisor-api/src/tasks/backup_store.rs::stale_locks_drop_dead_commits_and_gc_runs` `crates/orbivisor-api/src/janitor.rs::pending_tasks_of_an_offline_node_fail_after_the_grace` | 시험 |
| 검증은 백업을 이루는 모든 것을 맞춰 본다 | `crates/orbivisor-store/src/verify.rs::verify_snapshot` `crates/orbivisor-store/src/verify.rs::check_chunk` | `crates/orbivisor-store/src/engine_tests.rs::verify_full_quarantines_and_heals` `crates/orbivisor-store/src/engine_tests.rs::verify_metadata_and_read_only` | 시험 |
| `metadata` 검증은 청크를 읽지 않는다 | `crates/orbivisor-store/src/verify.rs::check_chunk` `crates/orbivisor-store/src/format/chunk.rs::min_object_bytes` | `crates/orbivisor-store/src/engine_tests.rs::verify_metadata_and_read_only` | 시험 |
| 깨진 청크는 지우지 않고 옆으로 옮긴다 | `crates/orbivisor-store/src/verify.rs::quarantine` `crates/orbivisor-api/src/tasks/store_tasks.rs::verify` | `crates/orbivisor-api/tests/backup_store_tasks.rs::verify_quarantines_bad_chunks_and_the_next_backup_heals_them` `crates/orbivisor-store/src/engine_tests.rs::verify_metadata_and_read_only` | 시험 |
| 청크를 옮기는 동안 커밋을 막는다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::quarantine` `crates/orbivisor-api/src/tasks/backup_store.rs::begin_commit` `crates/orbivisor-api/src/backup_receive.rs::complete_store` | `crates/orbivisor-api/tests/backup_stores.rs::a_received_copy_waits_while_verify_moves_bad_chunks` `crates/orbivisor-api/tests/backup_store_tasks.rs::verify_takes_back_its_own_quarantine_lock` | 시험 |
| 옮긴 청크는 다음 백업이 다시 올린다 | `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup` `crates/orbivisor-api/src/tasks/backup_store.rs::choose_base` `crates/orbivisor-store/src/store.rs::quarantined_chunks` | `crates/orbivisor-api/tests/backup_store_tasks.rs::an_incremental_reuploads_base_chunks_that_verify_moved_aside` `crates/orbivisor-api/tests/backup_store_tasks.rs::verify_quarantines_bad_chunks_and_the_next_backup_heals_them` `crates/orbivisor-store/src/engine_tests.rs::verify_full_quarantines_and_heals` | 시험 |
| 검증 결과를 백업과 저장소에 적는다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::verify` `crates/orbivisor-api/src/tasks/store_tasks.rs::record_verify` `crates/orbivisor-api/src/tasks/store_tasks.rs::verify_failed` | `crates/orbivisor-api/tests/backup_store_tasks.rs::verify_quarantines_bad_chunks_and_the_next_backup_heals_them` | 시험 |
| 저장소에 닿지 못한 검증은 백업을 탓하지 않는다 | `crates/orbivisor-store/src/verify.rs::verify_snapshot` `crates/orbivisor-api/src/tasks/store_tasks.rs::verify_failed` | — | 코드 |
| 검증에 실패한 백업마다 경보가 참이다 | `crates/orbivisor-api/src/alerts/engine.rs::verify_findings` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/alerts.rs::backup_verify_and_store_alerts_follow_backup_and_node_state` | 시험 |
| CLI로 돌리고 끝을 기다린다 | `crates/orbivisorctl/src/backup_store.rs::started` `crates/orbivisorctl/src/backup_store.rs::backup_verify` `crates/orbivisorctl/src/client.rs::BACKUP_WAIT` | `crates/orbivisord/tests/backup_store.rs::running_vm_store_backups_restore_and_survive_gc` | 시험 |
| 웹은 할 수 있는 일만 단추로 연다 | `web/src/backupStores/StoreSheet.tsx` `web/src/backups/BackupTable.tsx` | `web/src/backupStores/BackupStoresPage.test.tsx` `web/src/backups/storeBackups.test.tsx` | 시험 |
| 웹은 마지막 가비지 수집·검증과 백업마다의 검증 결과를 보인다 | `web/src/backupStores/chips.tsx::LastGc` `web/src/backupStores/chips.tsx::LastVerify` `web/src/backupStores/StoreSheet.tsx` `web/src/backupStores/stores.ts::verifyBadge` `web/src/backups/BackupTable.tsx::VerifyBadge` | `web/src/backupStores/BackupStoresPage.test.tsx` `web/src/backups/storeBackups.test.tsx` `web/src/backupStores/stores.test.ts` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 수동 검증의 기본 30일과 예약 유무를 구분했다. 빈 목록의 정책 대체 분기는 코드 대조다.

- **계보**: 설계 `docs/superpowers/specs/2026-11-23-backup-store2-design.md` §10.2~§10.5(표시·쓸기, 동시 백업과의 안전, 표시 집합, 검증)와
  계획 68(`docs/superpowers/plans/2026-11-23-plan68-backup2.md`)이 만들었다. 같은 설계의 §18(스테이지 보고와 리뷰)이 §10을 고쳐 적었으므로 §10만 읽으면 코드와 다르게 보인다:
  받는 사본을 기다림에서 뺀 것(스테이지 6), 가비지 수집과 검증이 한 노드 안에서만 차례로 도는 것(리뷰 1 M5), `verify_new`가 새 백업을 한 Task로 묶는 것(스테이지 4 "리더 예약"),
  풀 백업을 검증하지 않는 것(스테이지 4 "검증"·스테이지 6 "백업 API"), 실패한 가비지 수집의 표식 `gc/<Task id>.start`를 치우지 않는 것(스테이지 2·4),
  청크를 옮기는 동안의 잠금 `quarantining`(리뷰 1 I5, 리뷰 2 N2·N3), 쓸기 잠금 뒤와 쓸기 뒤의 주인 확인(리뷰 1 I4, 리뷰 2 N1).
  표시 집합은 Bloom 필터라 표시되지 않은 오래된 청크도 1% 안팎은 다음 가비지 수집까지 남을 수 있다(안내서도 그렇게 적는다). 지우면 안 되는 청크를 지우는 쪽으로는 틀리지 않는다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` "검증"의 깨진 청크 — 그 청크를 가리키는 모든 백업이 `failed`가 된다고 적음 — 그 실행이 검증한 백업만 바뀌고, 고르지 않은 백업은
    앞의 결과(`ok`나 없음)를 그대로 가진다(`crates/orbivisor-api/src/tasks/store_tasks.rs::verify`)
  - `docs/guide/backup.md` "검증"의 무엇을 보나 — `metadata`는 청크의 크기가 맞는지 본다고 적음 — 머리(암호화면 nonce·태그까지)보다 짧은지만 본다
    (`crates/orbivisor-store/src/verify.rs::check_chunk`)
  - `docs/guide/backup.md` "검증"의 일정 — `verify_new`면 `ready`가 되자마자 검증한다고 적음 — 리더의 회차(기본 60초)가 그때까지 모인 새 백업을 묶어 줄 세운다
    (`crates/orbivisor-api/src/backup_jobs.rs::schedule_store`)
  - `docs/guide/backup.md` "가비지 수집(GC)과 보존"의 기다림 한도 — 다른 노드에서 함께 도는 가비지 수집과 검증은 서로 엇갈리지 않는다고 적음 — 예약 검증이 읽는 동안 그 백업이 지워지면 그 백업만 쓰던
    청크를 다른 노드의 가비지 수집이 지울 수 있고, 검증은 그것을 깨진 청크로 센다(`crates/orbivisor-api/src/tasks/store_tasks.rs::verify`, `crates/orbivisor-store/src/verify.rs::check_chunk`)
  - `crates/orbivisor-types/src/backup_store.rs`의 `StoreUsage.chunks` 주석 — 참조되는 청크 수 — 갓 올라와 남긴 쓰레기(`kept_young`)도 센다
    (`crates/orbivisor-store/src/gc.rs::sweep`)
- **시험이 없는 시나리오**:
  - 가비지 수집을 지금 돌린다: 준비되지 않은 저장소, 이미 돌고 있다, 돌릴 노드나 기능이 없다
  - 저장소 검증은 고른 백업이나 일정의 규칙으로 돈다: 다른 저장소의 백업, 읽기 전용 저장소와 겹친 요청, 준비되지 않은 저장소에 검증을 부른다, 고른 백업이 준비되지 않았다
  - 백업 하나를 지금 검증한다: 백업 풀의 백업, 준비되지 않은 백업, 백업을 검증할 노드나 기능이 없다
  - 리더가 저장소의 일정대로 줄 세운다: 같은 일이 아직 돈다, 일정이 없는 일, 돌릴 노드가 없다, 맡은 노드가 시작하기 전에 오프라인이 됐다(60초 뒤의 실패만
    `crates/orbivisor-api/src/janitor.rs::pending_tasks_of_an_offline_node_fail_after_the_grace`가 단언한다)
  - 예약 검증은 오래 검증하지 않은 백업을 고른다: 어제 검증에 실패한 백업(시험의 백업은 모두 `ok`다)
  - 저장소의 모든 인덱스가 가리키는 청크를 표시한다: 표시하는 동안 지워진 백업
  - 시작할 때 쓰는 중이던 백업이 끝나기를 기다린다: 복사하거나 옮기는 중인 백업, 24시간을 넘겼다, 다른 클러스터에서 받는 사본
  - 쓸기와 백업의 커밋은 겹치지 않는다: `committing`을 기다리는 데 한도가 없는 것
  - 주인이 아니게 된 저장소에서는 가비지 수집을 멈춘다: 시작 전에 넘겨받힌 때 청크를 지우지 않는 것(실제 S3로 도는 시험은 오류 글만 본다), 쓸기 잠금을 쥔 뒤에 넘겨받힌 것을 알았다, 쓸기 동안 넘겨받힌 때의 오류 끝 글
  - 표시되지 않은 오래된 청크만 지운다: 청크가 아닌 것(표의 시험은 `chunks/` 아래의 다른 이름만 본다)
  - 실패한 가비지 수집은 잠금을 놓는다: `last_gc.error`, 도는 중에 orbivisord가 다시 떴다, 다른 Task가 `gc`를 쥐고 있다
  - 주인 없는 저장소 잠금은 리더가 푼다: 받는 사본의 600초, 오프라인 노드의 잠금을 이어서 본 시험(Task를 두는 것과 잠금을 두는 것을 따로 단언한다), `gc`만 남았을 때 커밋이 되는 것
  - 검증은 백업을 이루는 모든 것을 맞춰 본다: 정책이 없는 저장소, 설정·펌웨어 블롭과 인덱스 해시가 어긋난 것
  - 깨진 청크는 지우지 않고 옆으로 옮긴다: 없는 청크의 `status.bad_chunks`
  - 청크를 옮기는 동안 커밋을 막는다: `committing`이 비었을 때만 `quarantining`을 쥐는 것, 이 클러스터의 백업 Task가 `quarantining` 동안 기다리는 것(시험은 받는 사본의 기다림과 자기 잠금만 단언한다)
  - 검증 결과를 백업과 저장소에 적는다: 검증하는 중에 orbivisord가 다시 떴다
  - 검증에 실패한 백업마다 경보가 참이다: 백업을 지워 풀리는 것, 섞인 판의 409
  - CLI로 돌리고 끝을 기다린다: 깨진 백업의 출력, 백업을 골라 검증한다
  - 웹은 할 수 있는 일만 단추로 연다: 이미 도는 가비지 수집, 저장소 검증의 본문이 빈 것
  - 웹은 마지막 가비지 수집·검증과 백업마다의 검증 결과를 보인다: `last_gc.error`와 "안 함", 시점 되돌리기가 쥔 때의 글, 서랍에만 있는 것
  - (근거가 `코드`인 "저장소에 닿지 못한 검증은 백업을 탓하지 않는다") `crates/orbivisor-store/src/engine_tests.rs::verify_stops_when_store_unreachable`은 엔진이 실패한 보고서 대신 오류를
    돌려주는 것까지만 단언한다. Task의 실패, `last_verify.error`, 앞 결과를 지키는 것은 코드로만 확인했다
- **다루지 않는 것**:
  - 저장소 만들기·바꾸기(일정과 `verify` 칸의 검사 포함)·지우기, 키, S3, 닿음 보고와 경보 `backup_store_unavailable`, 저장소를 쓸 수 있는 노드 — `backup-stores`
  - 백업 만들기와 지우기(고른 검증이 도는 백업을 지우지 못하는 것 포함) — `backups`, 증분의 base 고르기(검증 실패는 여러 조건의 하나다) — `incremental-backups`, 복원(검증에 실패한 백업의 복원 포함) — `backup-restore`,
    보존 — `backup-jobs`
  - 받는 사본의 완료 요청이 잠금을 기다리는 한도(60초 뒤 409 `store_busy`)와 빠진 청크 다시 보내기(409 `backup_incomplete`) — `backup-copies`, 읽기 전용 붙이기·넘겨받기·시점 되돌리기(가비지 수집과 같은 잠금을 쥔다) — `backup-store-dr`
  - 지우기 막기 — `backup-locks`, 의심 백업 — `backup-suspicion`, 검증 결과로 깨끗한 지점 고르기와 부팅 시험 — `recovery-checks`, 검증에 실패한 사본을 복구 지점에서 빼기 — `dr-plans`
  - 도는 가비지 수집·검증을 멈추는 길은 없다(취소 요청은 409 `not_cancellable`) — `volume-move`, 저장소 목록의 나머지 열과 CLI 목록 — `backup-stores`
  - 백업의 폴더 권한 셈 — `effective-permissions`, Task의 공통 규칙 — `tasks`, 복구 보류 동안 예약을 멈추는 것 — `cluster-restore`, 상태 백업 파일 — `state-backup`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(대장 `Q-1018`): 백업 하나의 검증을 시작한 폴더 사용자가 그 Task를 읽지 못한다 — 지금 동작: `POST /backups/{key}/actions/verify`는 백업의 `backup.create`만으로 받지만
    `backup-store-verify` Task가 Task 주인 표에 없어 루트 `cluster.read`로 본다. 까닭: 같은 백업의 지우기와 원격 복제 Task는 백업의 주인을 따른다. 앵커: `crates/orbivisor-api/src/authz/owners.rs::task`
  - 결함 의심(대장 `Q-981`): 제거한 노드의 쓸기 — 지금 동작: 가비지 수집이 쓸던 노드를 클러스터에서 제거하면 리더가 Task를 바로 실패시키고 `sweeping`을 푼다. 쓸기 자체는 Raft 상태를 다시 보지 않는다. 조건: API는
    온라인 노드의 제거를 409 `node_online`으로 거절하므로, 클러스터와 끊겨 오프라인으로 보이지만 orbivisord가 살아 있고 저장소에는 닿는 노드를 제거했을 때다(제거된 뒤 프로세스가 얼마나 더 도는지는
    따라가지 않았다). 결과: 그 노드가 계속 지우므로, 잠금이 풀린 뒤 시작한 백업은 같은 `sweep_epoch`를 보아 건너뛴 청크를 다시 확인하지 않고, 쓸기 동안 시작한 백업도 커밋의 확인 뒤에 지워지는 것은
    막지 못해, 청크가 빠진 `ready` 백업이 생길 수 있다. 까닭: 오프라인 노드의 Task는 바로 이 위험 때문에 두는데 제거한 노드는 다르게 다룬다. 앵커: `crates/orbivisor-api/src/janitor.rs::decide`,
    `crates/orbivisor-api/src/cluster.rs::delete_node`, `crates/orbivisor-store/src/gc.rs::sweep`, `crates/orbivisor-api/src/tasks/backup_store.rs::stale_locks`
  - 결함 의심(대장 `Q-982`): 인덱스가 사라진 백업의 청크 — 지금 동작: 가비지 수집은 저장소에 있는 인덱스만 보고 `ready` 백업 리소스와 견주지 않는다. 조건: 저장소에서 인덱스 객체만 사라졌고 청크는 남았다.
    결과: 백업이 `ready`(잠긴 것 포함)인데도 그 청크를 지우고 경고 없이 성공한다. 까닭: 안내서는 백업이 남아 있으면 가비지 수집도 청크를 남긴다고 적는다(`docs/guide/backup.md` "랜섬웨어 대비").
    앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`, `crates/orbivisor-store/src/gc.rs::mark`
  - 결함 의심(대장 `Q-983`): 깨진 청크를 옮기지 못한 검증 — 조건: 검증이 깨진 청크를 찾았는데 `bad/`로 옮기기가 실패한다(저장소 디렉터리가 읽기 전용으로 바뀜, 공간 없음, S3 키에 복사나 지우기 권한이 없음). 지금 동작: Task가
    `cannot move bad chunks aside: …`로 실패하고, 이미 깨진 것을 확인한 그 백업의 `status.verify`는 적지 않는다. 결과: 백업은 없음이나 앞의 `ok`로 보이고 경보 `backup_verify_failed`도 나지 않으며, 뒤 차례의
    백업은 검증되지 않는다. 다음 회차도 같은 자리에서 멈춘다. 까닭: 옮기기는 뒤처리인데 결과 적기보다 먼저 하고 오류면 끝낸다. 읽기 전용 저장소에서는 옮기지 않고도 `failed`로 적는다.
    앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::verify`
  - 결함 의심(대장 `Q-984`): 읽기 오류 하나에 멈추는 예약 검증 — 조건: 디렉터리 저장소에서 청크나 인덱스 하나를 읽다 입출력 오류가 나거나, S3에서 객체 하나만 접근이 거절된다. 지금 동작: 그 백업을 `failed`로 적지 않고 Task 전체가 실패한다.
    결과: 결과가 적히지 않은 백업은 다음 회차에도 같은 자리에 서므로 그 뒤 차례의 백업은 예약 검증이 몇 번 돌아도 검증되지 않는다(골라서 검증하면 된다). 알림은 저장소의 `last_verify.error`뿐이다. 까닭: 설계 §18은
    저장소에 닿지 못한 때에 멈춘다고 적었는데, 저장소에 닿지만 객체 하나를 못 읽는 경우도 같은 갈래로 간다. 앵커: `crates/orbivisor-store/src/verify.rs::verify_snapshot`, `crates/orbivisor-store/src/backend/local.rs::io_err`,
    `crates/orbivisor-types/src/backup_store.rs::due`
  - 결함 의심: 검증하는 동안 지운 백업 — 조건: 예약 검증(`backups`가 빔)이 도는 동안 보존 규칙이나 사용자가 아직 차례가 오지 않은 백업을 지운다. 지우기는 id가 적힌 검증만 보고 막는다. 지금 동작: 검증은 시작할 때 읽은 목록으로
    돌아 매니페스트가 없다고 실패로 센다. 결과: Task에 `N backup(s) failed verification: <지운 백업>`이 남고, 원격 사본을 지우느라 리소스가 아직 남아 있으면 `failed`가 적혀 경보가 잠깐 켜질 수 있다. 까닭: 표시하는 동안 지워진
    인덱스는 가비지 수집이 오류로 보지 않는다(대장 `Q-985`). 앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::verify`, `crates/orbivisor-api/src/backups.rs::backup_tasks`
  - 결함 의심(대장 `Q-986`): 저장소에 보이는 마지막 검증 — 조건 하나: 매니페스트·블롭·인덱스가 없거나 깨져 실패한 백업이 있고 깨진 청크는 없다. 결과: 백업은 `failed`이고 경보도 나지만 `last_verify`에는 실패한 백업 수가 없어 웹은 "확인됨",
    CLI 목록은 시각만 보인다. 조건 둘: 저장소에 닿지 못해 Task가 실패했다. 결과: 웹 목록은 "깨진 조각 0개", CLI 목록은 `(0 bad)`로 보인다(까닭은 웹 서랍에만 있다). 까닭: 마지막 가비지 수집은 오류를 목록에 보인다.
    앵커: `crates/orbivisor-types/src/backup_store.rs::VerifyResult`, `web/src/backupStores/chips.tsx::LastVerify`, `crates/orbivisorctl/src/backup_store.rs::store_row`
  - 결함 의심(대장 `Q-987`): 넘겨받힌 저장소를 옛 주인의 검증이 건드린다(`backup-store-dr`과 함께 볼 것) — 조건: 다른 클러스터가 넘겨받은 뒤 옛 주인의 다음 가비지 수집이 저장소를 멈추기 전에, 옛 주인의 검증이 깨진 청크를 찾는다. 결과: 남의
    저장소의 청크를 `bad/`로 옮긴다. 옮기기 잠금은 옛 주인의 Raft에만 있어 새 주인의 커밋은 기다리지 않는다. 까닭: 가비지 수집은 `owner.json`을 세 번 보는데 검증은 보지 않는다.
    앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::verify`
  - Q-988의 빈 목록 분기는 정책이 없어도 기본 재검증 기간으로 대상을 고르도록 바뀌었다.
  - 결함 의심: 되풀이되는 새 백업 검증 — 지금 동작: `verify_new`의 검증이 결과를 적기 전에 실패하면(저장소에 닿지 않음 등) `status.verify`가 비어 있어 리더가 회차(기본 60초)마다 새 Task를 만든다. 예약 검증(`backups`가 빔)이
    도는 동안에도 아직 결과가 없는 백업을 새 백업으로 보아 같은 백업의 Task를 하나 더 만든다(대장 `Q-989`). 까닭: 예약 검증은 실패해도 다음 시각으로 옮긴다. 앵커: `crates/orbivisor-api/src/backup_jobs.rs::schedule_store`
  - 결함 의심: 부정확한 `last_gc` — 지금 동작: 쓸다가 실패하면 이미 지운 청크가 있어도 `removed_chunks`를 0으로 적고, `gc`를 쥐기 전에 실패하면(저장소를 열지 못함, 다른 가비지 수집이 도는 중) `last_gc`를
    바꾸지 않아 목록에 앞의 성공이 남는다. 검증도 청크를 `bad/`로 옮긴 뒤 다른 백업에서 실패하면 옮긴 수를 `status.bad_chunks`에 더하지 않고, 몇을 마쳤든 `last_verify`의 수를 0으로 적는다. 맡은 노드가
    오프라인이어서 리더가 실패시킨 Task는 둘 다 아무것도 적지 않는다(대장 `Q-990`). 까닭: 노드가 실패시킨 검증은 어디서 실패해도 `last_verify.error`를 적는데 가비지 수집은 그렇지 않다.
    앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::gc_failed`, `crates/orbivisor-api/src/tasks/store_tasks.rs::verify`
  - 결함 의심(대장 `Q-991`): 나은 청크를 다시 옮기는 검증 — 지금 동작: 검증은 깨졌다고 본 청크를 옮기기 직전에 다시 읽지 않는다. 조건: 두 노드의 검증이 같은 깨진 청크를 찾았고, 하나가 옮긴 뒤 백업이 그 청크를 다시 올려
    커밋했고, 그다음 다른 하나가 옮긴다. 결과: 다시 올린 성한 청크가 `bad/`로 가서 그 청크를 쓰는 새 백업이 `ready`인데 복원되지 않는다. 까닭: 옮기기 잠금은 커밋과 겹치는 것만 막고, 찾은 때와 옮기는 때 사이에
    바뀐 것은 보지 않는다. 앵커: `crates/orbivisor-store/src/verify.rs::Verifier::quarantine`, `crates/orbivisor-api/src/tasks/store_tasks.rs::quarantine`
  - 의문(대장 `Q-992`): 번지지 않는 검증 실패 — 깨진 청크를 `bad/`로 옮겨도 이번에 고르지 않은 백업의 `status.verify`는 그대로다. 설계 §10.5는 "이 실행의 결과에서"라고 범위를 적었으므로 코드는 설계와 같다. 다만 함께 쓰던 백업은
    다음 검증(기본 30일)까지 `ok`로 보이고 경보도 없지만 복원하면 그 청크에서 실패한다. 안내서는 모두 `failed`가 된다고 적는다(위 차이). 앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::verify`
  - 의문(대장 `Q-993`): 사라진 청크를 물려받은 증분 — 커밋은 base에서 물려받은 청크 가운데 `bad/`에 있는 id만 다시 본다. 설계 §18 리뷰 1 I5는 물려받은 id를 모두 확인하면 큰 디스크에서 비싸다고 까닭을 적었다. 깨진 것이 아니라 사라진
    청크는 흔적이 없어, base의 검증이 실패로 적히기 전이면 새 증분도 그 청크 없이 `ready`가 된다. 이 결과까지 받아들였는지는 적혀 있지 않다. 앵커: `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup`
  - 의문(대장 `Q-994`): 한 실행 안에서 나은 청크 — 설계 §18 스테이지 2는 한 실행이 찾은 깨진 청크를 뒤에 검증하는 백업에도 실패로 붙인다고 적었다. 긴 검증이 청크를 옮긴 뒤 다른 백업이 다시 올렸어도 다시 보지 않으므로 성한 백업이
    `failed`가 되고, 다음 증분은 전체를 읽으며, 골라 검증하지 않으면 `reverify_days`까지 남는다. 데이터는 잃지 않는다. 앵커: `crates/orbivisor-store/src/verify.rs::verify_snapshot`
  - 의문(대장 `Q-995`): 커밋이 끊이지 않는 저장소의 쓸기 — 가비지 수집은 `committing`이 빈 순간을 5초마다 살피고 그동안 새 백업은 계속 커밋에 들 수 있다. 쓸기가 얼마나 밀릴 수 있는지 적은 곳을 찾지 못했다.
    앵커: `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`, `crates/orbivisor-api/src/tasks/backup_store.rs::update_store`
  - 의문(대장 `Q-996`): 읽기 전용으로 붙인 다른 클러스터의 복원 — 조건: 다른 클러스터가 백업을 읽어 복원(라이브 복원 포함)하는 동안 주인 클러스터가 그 백업을 지우고 가비지 수집을 돌린다. 결과: 그 백업만 쓰던 청크가 없어져 복원이
    실패할 수 있다. 지우기는 자기 클러스터의 복원 Task만 보고 막는다(`crates/orbivisor-api/src/backups.rs::backup_tasks`). 의도인지 적은 곳을 찾지 못했다
  - 의문(대장 `Q-997`): 한 번 읽어 옮기는 청크 — 청크를 한 번 읽어 풀지 못하면 다시 읽지 않고 `bad/`로 옮긴다. 읽는 길의 일시적인 오류였으면 성한 청크가 빠져 다음 백업이 다시 올릴 때까지 그 청크를 쓰는 백업은 복원되지 않는다.
    `bad/`를 비우는 코드는 없고, 되돌리는 길은 버전 관리를 켠 S3 저장소의 시점 되돌리기(`backup-store-dr`)뿐이다. 디렉터리 저장소와 버전 관리가 없는 S3에는 길이 없다(`crates/orbivisor-store/src/verify.rs::check_chunk`)
  - 의문(대장 `Q-998`): 주인 표식이 없는 저장소 — `owner.json`이 아예 없으면 주인 확인을 지나 그대로 쓸고 하트비트도 쓰지 않는다. 의도인지 적은 곳을 찾지 못했다. 표식을 다시 쓰지 않는 쪽은 `backup-store-dr`의 결함 의심에 있다
    (`crates/orbivisor-api/src/tasks/store_tasks.rs::gc`)
- **실기 미확인**(근거 칸에는 붙이지 않았다 — 앞의 것은 S3 전체의 말이고 뒤의 것은 시간의 말이라 특정 요구사항의 동작이 아니다):
  - AWS·Wasabi·Ceph RGW에서의 동작 — CI는 SeaweedFS로만 시험하고 나머지는 쓰기 전에 손으로 확인하라고 적는다(`docs/guide/backup.md` "S3 호환 저장소"의 확인한 구현, `backup-stores`와 같은 줄)
  - 아주 큰 저장소(청크 수억 개)의 가비지 수집 시간과 메모리 — 재지 않았다(`docs/guide/backup.md` "한계와 계획 68이 아직 하지 않는 것"의 용량, `docs/architecture.md`의 계획 68에서 확인하지 못한 것)
