# backup-store-dr

> 기준 main `834cb920` (2026-12-28) · 도메인 protection · 계보 계획 68, 78, 177 · 안내서 `docs/guide/backup.md#s3로-dr--읽기-전용-붙이기와-넘겨받기`, `docs/guide/backup.md#시점-되돌리기`

## Purpose

다른 클러스터가 쓰던 백업 저장소를 읽기 전용으로 붙여 그 안의 백업을 가져오고, 원래 클러스터를 잃었으면 저장소의 주인을 넘겨받고, S3 저장소가
지워지거나 덮어써졌으면 버킷의 옛 버전으로 저장소를 지난 시점의 상태로 되돌린다. 재해 복구를 맡은 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 읽기 전용으로 붙이면 있는 저장소를 열기만 한다

노드는 `read_only`인 저장소의 초기화 Task에서 그 자리의 `store.json`을 키로 열고 `status.store_id`와 `status.owner`에 저장소에 적힌 id와 주인을 적을 뿐
저장소에 아무것도 쓰지 않아야 한다(SHALL).

#### Scenario: 다른 클러스터의 S3 저장소를 붙인다

- **GIVEN** 클러스터 `prod`가 만든 S3 저장소가 있고 `owner.json`의 주인은 `prod`다
- **WHEN** 다른 클러스터에서 같은 버킷과 접두사를 `read_only: true`로 붙인다
- **THEN** 저장소 리소스는 `ready`가 되고 `status.store_id`는 원래 저장소의 id, `status.owner.cluster`는 `prod`다
- **AND** `status.next_gc`가 없어 가비지 수집 일정이 돌지 않는다

### Requirement: 백업 풀 안의 저장소는 저장소 id로 가리켜 붙인다

API는 `store_id`를 백업 풀 안의 저장소를 읽기 전용으로 붙일 때만 받고, S3 저장소나 쓰기 저장소에 주면 400 `invalid_backup_store`로 거절해야 한다(SHALL).

#### Scenario: 풀 안의 남의 저장소

- **GIVEN** 백업 풀 `bk`의 `store/<id>/`에 다른 클러스터가 만든 저장소가 있다
- **WHEN** `{"backend": {"pool": "bk"}, "read_only": true, "store_id": "<id>"}`로 붙인다
- **THEN** 노드는 새 리소스의 id가 아니라 준 id의 디렉터리를 연다

#### Scenario: S3에 저장소 id를 준다

- **WHEN** S3 저장소를 붙이면서 `store_id`를 준다
- **THEN** 400 `invalid_backup_store`다

### Requirement: 읽기 전용 저장소를 바꾸는 요청은 거절한다

API는 읽기 전용 저장소에 백업 만들기, 그 저장소의 백업 지우기, 그 저장소로 옮기기·복사·받기, 가비지 수집, 시점 되돌리기, 암호화한 저장소의 키 감싸 두기, 그 저장소를
대상으로 하는 백업 작업을 요청받으면 409 `store_read_only`로 거절해야 한다(SHALL).

#### Scenario: 가비지 수집과 되돌리기

- **GIVEN** 읽기 전용으로 붙인 `ready` 저장소 `dr`
- **WHEN** `POST /backup-stores/dr/actions/gc`나 `POST /backup-stores/dr/actions/recover`를 부른다
- **THEN** 409 `store_read_only`다

#### Scenario: 가져온 백업을 지운다

- **WHEN** `dr`에서 가져온 백업에 `DELETE /backups/{key}`를 부른다
- **THEN** 409 `store_read_only`이고 저장소의 스냅샷은 그대로다

#### Scenario: 가져온 백업의 리소스만 지운다

- **GIVEN** 가져온 백업이 잠겨 있지 않고 쓰는 Task도 없다
- **WHEN** `DELETE /backups/{key}?force=true`를 부른다
- **THEN** 200이고 백업 리소스만 없어지며 저장소의 스냅샷은 남는다

#### Scenario: 백업 작업의 대상으로 고른다

- **WHEN** `store`나 `copy_to.store`가 `dr`인 백업 작업을 만든다
- **THEN** 409 `store_read_only`다

### Requirement: 읽기 전용 저장소의 백업은 읽는 일에 쓸 수 있다

API와 노드는 읽기 전용 저장소의 `ready` 백업을 복원, 라이브 복원, 파일 복원, 검증, 다른 저장소로 복사와 원격 클러스터로 복제하는 원본으로 받고, 검증에서
깨진 청크를 찾아도 저장소 안에서 옮기지 않아야 한다(SHALL).

#### Scenario: 가져온 백업으로 복원한다

- **GIVEN** 읽기 전용 저장소 `dr`에서 가져온 백업이 있다
- **WHEN** 그 백업을 새 VM으로 복원하거나 라이브 복원한다
- **THEN** 새 VM의 디스크 내용은 원본과 같다

#### Scenario: 가져온 백업을 원격 클러스터로 보낸다

- **GIVEN** 읽기 전용 저장소를 쓸 수 있는 온라인 노드가 있다
- **WHEN** 가져온 백업에 `POST /backups/{key}/actions/replicate`를 부른다
- **THEN** 저장소가 읽기 전용이라는 까닭으로 거절하지 않고 202로 받는다

#### Scenario: 깨진 청크를 찾는다

- **WHEN** 읽기 전용 저장소의 검증이 깨진 청크를 찾는다
- **THEN** 백업의 검증 결과에만 적고 청크를 `bad/`로 옮기지 않는다

### Requirement: 가져오기는 준비된 읽기 전용 저장소에서만 시작한다

API는 `POST /backup-stores/{key}/actions/scan`을 읽기 전용이고 `ready`인 저장소에서만 받아 Task `backup-store-scan`과 함께 202로 답하고, 이 클러스터의
쓰기 저장소이면 400으로 거절해야 한다(SHALL).

#### Scenario: 읽기 전용 저장소

- **WHEN** 준비된 읽기 전용 저장소에 `backup-store scan`을 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `backup-store-scan`인 Task다

#### Scenario: 이 클러스터의 저장소

- **WHEN** 이 클러스터가 주인인 저장소에 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 준비되지 않았거나 이미 가져오는 중이다

- **WHEN** 저장소가 `ready`가 아니거나 같은 저장소의 `backup-store-scan`이 끝나지 않았다
- **THEN** 앞은 409 `store_not_ready`, 뒤는 409 `store_busy`다

#### Scenario: 가져오기를 모르는 노드가 있다

- **GIVEN** 기능 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** 가져오기를 청한다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다

### Requirement: 가져오기는 저장소의 스냅샷마다 백업을 만든다

노드는 Task `backup-store-scan`에서 이 클러스터에 같은 id의 백업이 없는 완전한 스냅샷마다 저장소의 백업 id를 그대로 쓰는 `ready` 백업을 만들고
`spec.origin`에 저장소 주인의 이름과 CA 지문을 적어야 한다(SHALL).

#### Scenario: 처음 가져온다

- **GIVEN** 클러스터 `prod`의 저장소에 스냅샷이 하나 있고 `dr`로 붙였다
- **WHEN** 가져오기를 돌린다
- **THEN** 같은 id의 백업이 `ready`로 생기고 `spec.store`는 `dr`, `spec.origin.cluster`는 `prod`다
- **AND** 이름은 `{VM 이름}-{YYYYMMDD-HHMMSS}`(만든 때, UTC)이고 이미 있는 이름이면 뒤에 `-2`부터 붙는다

#### Scenario: 주인 표식이 없는 저장소를 가져온다

- **GIVEN** 붙일 때부터 `owner.json`이 없어 `status.owner`도 비어 있다
- **WHEN** 가져오기를 돌린다
- **THEN** Task는 `failed`이고 오류는 `the store has no owner.json`이며 백업을 만들지 않는다

### Requirement: 가져온 백업은 원래 클러스터의 폴더와 복제 대상을 버린다

노드는 다른 클러스터의 저장소에서 완전한 스냅샷을 처음 백업 리소스로 만들 때 `vm_spec`의 `folder`·`replication`·`ft`를 비우고,
같은 id의 백업이 이미 있으면 그 VM 스펙은 그대로 두어야 한다(SHALL).

#### Scenario: 폴더 안에 있고 복제하던 VM의 백업

- **GIVEN** 스냅샷에 담긴 VM 스펙에 `folder`와 `replication`이 있다
- **WHEN** 가져온 뒤 새 VM으로 복원한다
- **THEN** 백업의 `spec.vm_spec.folder`는 없고 `replication`은 비어 있으며 복원이 성공한다

#### Scenario: 원본에 이중화 설정이 있다

- **GIVEN** 다른 클러스터의 읽기 전용 저장소에 `vm_spec.ft`가 있는 완전한 스냅샷이 있고 같은 id의 백업은 없다
- **WHEN** 저장소를 스캔해 `ready` 백업을 만든다
- **THEN** 새 백업의 `spec.vm_spec`에 `ft`가 없다

#### Scenario: 이미 가져온 백업의 스냅샷이 돌아왔다

- **GIVEN** `failed` 백업과 같은 id의 완전한 스냅샷이 저장소에 다시 있다
- **WHEN** 저장소를 다시 스캔한다
- **THEN** 백업을 `ready`로 되돌리되 `spec.vm_spec`은 다시 쓰지 않는다

### Requirement: 가져온 백업은 작업의 보존이 지우지 않고 저장소 정책이 만든 때부터 잠근다

노드는 가져온 백업을 백업 작업(`spec.job`) 없이, 스냅샷의 원래 만든 때를 `status.created_at`으로 적어 만들어, 이 클러스터의 백업 작업의 보존은 그 백업을 지우지
않고 저장소의 잠금 정책은 원래 만든 때부터 세게 해야 한다(SHALL).

#### Scenario: 넘겨받은 저장소로 백업 작업이 돈다

- **GIVEN** 가져온 백업 셋이 있는 저장소를 넘겨받았고 `keep.last`가 1인 백업 작업의 대상으로 삼았다
- **WHEN** 작업이 여러 번 돌아 보존이 자기 백업을 하나만 남긴다
- **THEN** 가져온 백업 셋은 그대로다

#### Scenario: 잠금 정책을 둔 저장소로 가져온다

- **GIVEN** 저장소 리소스의 `immutability.days`가 30이고 스냅샷은 10일 전에 만들어졌다
- **WHEN** 가져온 백업에 `DELETE /backups/{key}?force=true`를 부른다
- **THEN** 409 `backup_locked`이고 잠금은 20일 뒤에 끝난다

### Requirement: 다시 가져오면 저장소와 다른 것만 맞춘다

노드는 이미 가져온 저장소에 `backup-store-scan`이 다시 돌면 백업 리소스가 없는 스냅샷의 백업을 더하고, 스냅샷이 온전히 돌아온 `failed` 백업을 `ready`로 되돌리고,
저장소에서 사라진 `ready` 백업은 지우지 않고 잠기지 않았으면 `failed`로 바꿔야 한다(SHALL).

#### Scenario: 스냅샷이 저장소에서 사라졌다

- **GIVEN** 앞서 가져온 백업의 스냅샷을 원래 클러스터가 지웠다
- **WHEN** 다시 가져온다
- **THEN** 그 백업은 `failed`이고 `status.error`는 `snapshot is gone from the store`다

#### Scenario: 사라진 백업이 잠겨 있다

- **GIVEN** 그 백업이 백업 잠금으로 잠겨 있다
- **WHEN** 다시 가져온다
- **THEN** 백업은 `ready`로 남고 `status.error`에 사라졌다는 글만 적힌다

#### Scenario: 사라졌던 스냅샷이 돌아왔다

- **GIVEN** 스냅샷이 사라져 `failed`가 된 백업의 스냅샷이 저장소에 다시 온전히 있다
- **WHEN** 다시 가져온다
- **THEN** 그 백업은 `ready`이고 `status.error`와 지난 검증 결과(`status.verify`)는 비어 있다

#### Scenario: 리소스만 지운 백업이 있다

- **GIVEN** 가져온 백업을 `force`로 지워 리소스만 없어졌다
- **WHEN** 다시 가져온다
- **THEN** 같은 id의 백업이 `ready`로 다시 생긴다

### Requirement: 읽지 못한 스냅샷은 건너뛰고 알린다

노드는 `backup-store-scan`에서 매니페스트나 VM 설정을 읽을 수 없는 스냅샷을 건너뛰고 Task를 경고와 함께 성공으로 끝내되, 스냅샷을 나열하지 못하거나 S3에 닿지
못하거나 S3가 거절하면 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 스냅샷 하나가 깨졌다

- **GIVEN** 스냅샷 둘 가운데 하나의 매니페스트를 읽을 수 없다
- **WHEN** 가져온다
- **THEN** 나머지 하나는 백업이 되고 Task는 `succeeded`이며 `status.error`에 `snapshot <백업 id>: …`가 적힌다

#### Scenario: 저장소가 답하지 않는다

- **WHEN** 매니페스트를 읽는 중에 S3에 닿지 못한다
- **THEN** Task는 `failed`다

### Requirement: 넘겨받기는 옛 주인의 하트비트가 24시간이 지났을 때만 된다

API는 `POST /backup-stores/{key}/actions/take-over`에서 다른 클러스터가 적은 하트비트가 24시간 안이면 409 `store_owned_elsewhere`로 거절하되, 본문에
`force: true`가 있으면 받아야 한다(SHALL).

#### Scenario: 옛 주인이 살아 있다

- **GIVEN** 주인 `prod`의 하트비트가 방금 쓰였다
- **WHEN** `force` 없이 넘겨받는다
- **THEN** 409 `store_owned_elsewhere`이고 메시지에 하트비트가 몇 분 전인지 적힌다

#### Scenario: 하트비트가 이틀 전이다

- **WHEN** 하트비트가 48시간 전인 저장소를 `force` 없이 넘겨받는다
- **THEN** 200이다

#### Scenario: 강제로 넘겨받는다

- **GIVEN** 옛 주인의 하트비트가 새롭다
- **WHEN** `backup-store take-over`를 `--force`로 부른다
- **THEN** 이 클러스터가 저장소의 주인이 된다

#### Scenario: 이 클러스터가 쓰던 저장소를 다시 붙였다

- **GIVEN** 이 클러스터가 저장소 리소스를 지웠다가 같은 자리를 읽기 전용으로 다시 붙였고 `owner.json`의 CA 지문은 이 클러스터의 것이다
- **WHEN** 하트비트가 방금 쓰였어도 `force` 없이 넘겨받는다
- **THEN** 200이고 `owner.json`의 `store_resource`는 새 리소스의 id가 된다

### Requirement: 넘겨받으면 주인 표식을 바꾸고 쓰기 저장소가 된다

API는 넘겨받기를 Task 없이 처리해 `owner.json`을 이 클러스터의 이름·CA 지문·저장소 리소스 id로 바꾸고 `read_only`를 끄고 다음 가비지 수집 시각을 정한 뒤 200으로
답해야 한다(SHALL).

#### Scenario: 넘겨받은 뒤

- **WHEN** 넘겨받기가 200으로 끝난다
- **THEN** 답의 `spec`에 `read_only`가 없고 `owner.json`의 `store_resource`는 이 리소스의 id다
- **AND** 그 저장소의 가비지 수집이 202로 받아져 성공한다
- **AND** 감사 로그의 설명은 `backup-store take-over dr (from prod)`다

#### Scenario: 앞서 가져온 백업

- **GIVEN** 넘겨받기 전에 가져온 백업이 있다
- **WHEN** 저장소를 넘겨받는다
- **THEN** 백업 리소스는 바뀌지 않아 `spec.origin`에 옛 주인이 남는다

#### Scenario: 옛 주인의 가비지 수집이 뒤늦게 끝난다

- **GIVEN** `prod`의 가비지 수집이 도는 동안 `dr`이 저장소를 넘겨받았다
- **WHEN** `prod`의 가비지 수집이 끝난다
- **THEN** `owner.json`의 주인은 `dr` 그대로이고 `dr`의 저장소는 `ready`다

### Requirement: 준비된 읽기 전용 저장소만 넘겨받는다

API는 넘겨받을 저장소가 이미 쓰기 저장소이면 400으로, `ready`가 아니면 409 `store_not_ready`로, 같은 `store.json` id를 가진 다른 저장소 리소스가 있으면 409
`store_duplicate`로 거절해야 한다(SHALL).

#### Scenario: 이미 이 클러스터의 저장소다

- **WHEN** 넘겨받은 저장소에 `{"force": true}`로 다시 부른다
- **THEN** 400이다

#### Scenario: 요청받은 노드가 저장소를 열 수 없다

- **WHEN** 저장소가 있는 백업 풀을 쓸 수 없는 노드가 요청을 받거나, 저장소를 열거나 주인 표식을 읽을 때 S3가 30초 안에 답하지 않는다
- **THEN** 앞은 409 `store_not_on_node`, 뒤는 503 `store_unavailable`이고 주인 표식은 그대로다

#### Scenario: S3 키로 쓸 수 없다

- **GIVEN** 저장소를 붙인 S3 키에 읽기 권한만 있다
- **WHEN** 넘겨받는다
- **THEN** 400 `invalid_request`이고 저장소는 읽기 전용 그대로이며 주인도 바뀌지 않는다

#### Scenario: 넘겨받기를 모르는 노드가 있다

- **GIVEN** 기능 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** 넘겨받기를 청한다
- **THEN** 409 `cluster_upgrading`이고 주인 표식을 읽거나 쓰지 않는다

### Requirement: 넘겨받힌 것이 드러난 저장소는 옛 주인에서 쓸 수 없다

API는 다른 클러스터가 넘겨받은 것이 드러나 `failed`가 된 저장소에 백업, 그 저장소의 백업의 복원·검증·복사·원격 복제·지우기, 넘겨받기를 요청받으면 409
`store_not_ready`로 거절해야 한다(SHALL).

#### Scenario: 옛 주인의 백업으로 복원한다

- **GIVEN** `prod`의 저장소가 `store was taken over by cluster "dr"`로 `failed`가 됐고 그 백업 `b1`은 `ready`로 남아 있다
- **WHEN** `prod`에서 `b1`을 복원하거나 검증한다
- **THEN** 409 `store_not_ready`다

#### Scenario: 옛 주인이 되찾으려 한다

- **WHEN** `prod`에서 그 저장소에 `{"force": true}`로 넘겨받기를 부른다
- **THEN** 409 `store_not_ready`이고 `owner.json`의 주인은 `dr` 그대로다

### Requirement: 가져오기·넘겨받기·되돌리기는 루트의 서로 다른 권한을 요구한다

API는 가져오기에 루트의 `storage.config`, 넘겨받기에 루트의 `cluster.admin`, 되돌리기와 그 미리 보기에 루트의 `backup.lock`을 요구해야 한다(SHALL).

#### Scenario: 저장소 설정 권한만 있다

- **GIVEN** 사용자가 루트에서 `system.read`, `storage.config`, `backup.delete`를 가졌다
- **WHEN** `dry_run: true`로 되돌리기를 부른다
- **THEN** 403이다

#### Scenario: 내장 운영자

- **WHEN** 내장 역할 `operator`인 사용자가 되돌리기를 부른다
- **THEN** 403이다

### Requirement: 되돌리기는 버전 관리를 켠 쓰기 S3 저장소에서만 된다

API는 `POST /backup-stores/{key}/actions/recover`에서 S3 저장소가 아니면 409 `store_not_s3`로, 버킷 버전 관리가 켜져 있지 않거나 S3가 그 설정을
읽는 것을 거절하면 409 `store_not_versioned`로, `before`가 0이거나 미래이면 400으로, 기능 `store-recover`를 알리지 않은 노드가 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 버전 관리가 꺼진 버킷

- **WHEN** 버전 관리를 켜지 않은 버킷의 저장소를 되돌린다
- **THEN** 409 `store_not_versioned`다

#### Scenario: 버전 관리 설정을 읽을 권한이 없다

- **WHEN** 저장소의 S3 키로 버킷의 버전 관리 설정을 읽을 수 없다
- **THEN** 409 `store_not_versioned`이고 메시지에 `s3:GetBucketVersioning`이 적힌다

#### Scenario: 버전 관리를 방금 켰다

- **GIVEN** 저장소에 적힌 보호 상태는 꺼짐인데 버킷에서 버전 관리를 켰다
- **WHEN** 되돌리기를 부른다
- **THEN** API가 버킷을 다시 읽어 받는다

#### Scenario: 백업 풀 안의 저장소

- **WHEN** 백업 풀 안의 저장소를 되돌린다
- **THEN** 409 `store_not_s3`다

#### Scenario: 저장소가 준비되지 않았거나 S3에 닿지 못한다

- **WHEN** 저장소가 `ready`가 아니거나, 버전 관리 설정을 읽을 때 S3에 닿지 못하거나 30초 안에 답이 없다
- **THEN** 앞은 409 `store_not_ready`, 뒤는 503 `store_unavailable`이다

#### Scenario: 받은 요청의 감사 설명

- **WHEN** 저장소 `st`의 되돌리기를 `before` 1795910400으로 202에 받는다
- **THEN** 감사 설명은 `backup-store recover st to 1795910400`이고, 미리 보기이면 뒤에 ` (dry run)`이 붙는다

### Requirement: 저장소를 쓰는 일이 있으면 되돌리지 않는다

API는 그 저장소의 끝나지 않은 저장소 Task, 그 저장소의 백업을 만들거나 지우거나 복사하는 Task, 다른 곳의 백업을 그 저장소로 복사하거나 옮기는 Task, 만드는
중이거나 받는 중인 백업이 있으면 되돌리기를 409 `store_busy`로 거절하되 미리 보기는 받아야 한다(SHALL).

#### Scenario: 가비지 수집이 남아 있다

- **GIVEN** 그 저장소의 `backup-store-gc` Task가 끝나지 않았다
- **WHEN** 되돌리기를 부른다
- **THEN** 409 `store_busy`다

#### Scenario: 만드는 중인 백업이 있다

- **WHEN** 그 저장소에 `pending`인 백업 `pending`이 있을 때 되돌리기를 부른다
- **THEN** 409 `store_busy`이고 메시지에 그 백업의 이름이 적힌다

#### Scenario: 바쁠 때 미리 본다

- **WHEN** 같은 상태에서 `dry_run: true`로 부른다
- **THEN** 202다

### Requirement: 키마다 그 시점의 버전을 현재로 되살린다

노드는 Task `backup-store-recover`에서 저장소의 키마다 `before`(그 시각 포함) 이하의 가장 새 버전을 고르고, 그것이 지우기 표식이 아니며 지금 버전과 버전 id도
ETag도 같지 않으면 현재 버전으로 복사하되 청크를 매니페스트보다 먼저 되살려야 한다(SHALL).

#### Scenario: 지우고 덮어쓴 저장소

- **GIVEN** 버전 관리 버킷에서 `before` 뒤에 백업 `b1`의 객체와 모든 청크가 지워지고 `b2`의 매니페스트와 `store.json`이 덮어써졌다
- **WHEN** 되돌린다
- **THEN** `b1`과 `b2`의 디스크를 원본과 같게 읽을 수 있다

#### Scenario: 같은 자리에 덮어쓴 청크

- **GIVEN** `before` 뒤에 청크마다 같은 키에 다른 내용이 덮어써졌다
- **WHEN** 되돌린다
- **THEN** 그 청크들이 모두 되살아난다

#### Scenario: 그 시점에 이미 지운 키

- **GIVEN** 매니페스트가 `before`보다 앞서 지워졌다
- **WHEN** 되돌린다
- **THEN** 되살리지 않는다

#### Scenario: 같은 시점으로 다시 되돌린다

- **GIVEN** 버킷의 ETag가 내용으로 정해진다
- **WHEN** 끝난 되돌리기를 같은 `before`로 다시 한다
- **THEN** `restore`와 `hide`가 0이고 복사 요청을 보내지 않는다

### Requirement: 그 뒤에 생긴 스냅샷은 이 클러스터의 백업이 아닐 때만 가린다

노드는 되돌릴 때 `before` 때 없던 `snapshots/` 아래의 키만 지우기 표식으로 가리고, 이 클러스터에 같은 id의 백업 리소스가 있는 스냅샷과 청크, `keys/`는
가리지 않아야 한다(SHALL).

#### Scenario: 정상 백업과 쓰레기 스냅샷

- **GIVEN** `before` 뒤에 백업 `b3`을 만들었고 어떤 백업에도 속하지 않는 스냅샷 키도 하나 생겼다
- **WHEN** 되돌린다
- **THEN** 쓰레기 키만 가려져 `hide`는 1이고 `b3`은 `ready` 그대로다
- **AND** 가리지 않은 `b3`의 키 수가 `skipped_owned`에 적힌다

#### Scenario: 백업보다 이른 시점으로 되돌린다

- **GIVEN** 잠긴 백업 `b1`이 `before` 뒤에 만들어졌다
- **WHEN** 되돌린다
- **THEN** `b1`의 키는 모두 남고 `DELETE /backups/b1`은 여전히 409 `backup_locked`다

### Requirement: 되돌려도 지금의 주인은 바뀌지 않는다

노드는 되돌릴 때 지금 있는 `owner.json`을 옛 버전으로 바꾸거나 가리지 않아야 한다(SHALL).

#### Scenario: 넘겨받은 뒤 그 전 시점으로 되돌린다

- **GIVEN** `before` 때의 `owner.json`은 옛 클러스터의 것이고 지금은 이 클러스터의 것이다
- **WHEN** 되돌린 다음 가비지 수집을 돌린다
- **THEN** `owner.json`은 그대로이고 가비지 수집이 성공하며 저장소는 `ready`다

### Requirement: 저장소가 없던 시점으로는 되돌리지 않는다

노드는 `store.json`이 지금 있고 `before`에는 아직 없었으면 아무것도 바꾸지 않고 `backup-store-recover`를 실패로 끝내야 한다(SHALL).

#### Scenario: 저장소를 만들기 전의 시각

- **WHEN** 저장소를 만든 때보다 10초 앞을 `before`로 준다
- **THEN** Task는 `failed`이고 오류에 `did not exist at`이 들어가며 `store.json`은 남아 있다

### Requirement: 미리 보기는 저장소를 바꾸지 않고 셈만 남긴다

노드는 `dry_run`인 `backup-store-recover`에서 객체를 바꾸지 않고 되살릴 키 수, 가릴 키 수, 처음 20개의 키, 저장소에서 없어질 `ready` 백업의 이름을 저장소의
`status.last_recover`에 적어야 한다(SHALL).

#### Scenario: 공격 뒤에 미리 본다

- **WHEN** `{"before": <공격 앞 시각>, "dry_run": true}`로 부른다
- **THEN** `last_recover.dry_run`은 `true`이고 `summary.restore`와 `summary.hide`는 이어서 실제로 되돌린 때의 수와 같다
- **AND** 저장소의 객체와 백업 리소스는 그대로이고 Task는 `succeeded`이며 `status.error`의 글은 `dry run:`으로 시작한다

#### Scenario: 매니페스트가 없는 백업

- **GIVEN** `ready` 백업 `b2`, `b3`의 매니페스트가 지워졌고 되살릴 옛 버전이 없다
- **WHEN** 미리 본다
- **THEN** `summary.backups_missing`은 `b2`와 `b3`이다

### Requirement: 되돌리는 동안 저장소의 쓰기를 막고 낡은 셈은 적용하지 않는다

노드는 키를 고른 뒤 저장소의 쓰기 잠금을 쥐고 나서만 객체를 바꾸고, 나열하는 사이 가비지 수집이 청크를 지웠거나 검증이 청크를 `bad/`로 옮겼으면 바꾸지 않고 Task를
실패로 끝내야 한다(SHALL).

#### Scenario: 적용하는 동안의 백업

- **GIVEN** 되돌리기가 적용 중이라 `status.gc.purpose`가 `recover`다
- **WHEN** 그 저장소로 가는 백업이 매니페스트를 쓰려 한다
- **THEN** 백업은 되돌리기가 잠금을 놓을 때까지 기다린다

#### Scenario: 나열하는 사이 가비지 수집이 끝났다

- **WHEN** 나열을 시작한 뒤 저장소의 `sweep_epoch`가 올랐다
- **THEN** Task는 `failed`이고 오류에 `while recover was listing it; recover again`이 들어간다
- **AND** 잠금은 남지 않는다

#### Scenario: 202로 받은 뒤 조건이 바뀌었다

- **GIVEN** 되돌리기를 202로 받았다
- **WHEN** Task가 시작하기 전에 버킷의 버전 관리가 꺼졌거나, Task가 객체를 바꾸기 전에 그 저장소로 가는 백업이 시작됐다
- **THEN** 아무것도 바꾸지 않고 `failed`이며, 오류는 앞이 `bucket versioning is not enabled`, 뒤가 `recover when it has finished`를 담는다

### Requirement: 되돌린 뒤 백업 리소스를 저장소에 맞춘다

노드는 되돌린 뒤 되살아난 스냅샷에 백업 리소스가 없으면 `ready`로 만들고, 스냅샷이 돌아온 `failed` 백업은 검증 결과를 비워 `ready`로 되돌리고, 매니페스트가 없는
`ready` 백업은 잠기지 않았으면 `failed`로 바꾸고 잠겼으면 `ready`로 두어야 한다(SHALL).

#### Scenario: 리소스까지 지운 백업

- **GIVEN** 백업 `b1`의 리소스와 객체가 모두 지워졌다
- **WHEN** 되돌린다
- **THEN** 같은 id의 `ready` 백업이 `spec.origin`과 `spec.job` 없이 다시 생기고 `last_recover.backups_created`는 1이다
- **AND** Task의 `status.error`에 메타데이터 검증을 권하는 글(`run a metadata verification`)이 남는다

#### Scenario: 되살린 백업의 폴더

- **GIVEN** 다시 만들 백업 둘의 VM 스펙에 복제 대상이 있고, 하나의 폴더는 이 클러스터에 있고 다른 하나의 폴더는 지워졌다
- **WHEN** 되돌린다
- **THEN** 앞은 폴더를 지니고 뒤는 `folder` 없이 만들어지며 `replication`은 둘 다 그대로다

#### Scenario: 매니페스트가 없는 잠긴 백업

- **GIVEN** 잠긴 `b2`와 잠기지 않은 `b3`의 매니페스트를 되살릴 수 없다
- **WHEN** 되돌린다
- **THEN** `b2`는 `ready`이고 `status.error`가 `missing from the store after recover to`로 시작하며 지우기는 409다
- **AND** `b3`은 `failed`다

#### Scenario: 실패로 두었던 백업의 스냅샷이 있다

- **WHEN** `failed`인 `b4`의 스냅샷이 저장소에 온전히 있다
- **THEN** `b4`는 `ready`가 되고 `summary.backups_revived`에 이름이 적힌다

### Requirement: 실패한 되돌리기도 까닭을 남기고 잠금을 놓는다

노드는 `backup-store-recover`가 실패하면 자기가 쥔 저장소 쓰기 잠금을 놓고 `status.last_recover.error`에 까닭을 적어야 한다(SHALL).

#### Scenario: 되돌릴 수 없는 시점

- **WHEN** 저장소가 없던 시점의 미리 보기가 실패한다
- **THEN** `last_recover.error`가 있고 `last_recover.dry_run`은 `true`다

#### Scenario: 적용하다가 실패했다

- **GIVEN** 일부 키를 되살린 뒤 S3가 답하지 않아 Task가 실패했다
- **WHEN** 같은 `before`로 다시 되돌린다
- **THEN** ETag가 내용으로 정해지는 버킷이면 이미 되살린 키는 그대로 두고 남은 키만 바꾼다

#### Scenario: 되돌리는 중에 데몬이 다시 뜬다

- **WHEN** Task가 도는 노드의 orbivisord가 다시 시작된다
- **THEN** 이어서 하지 않고 Task는 `failed`가 되며 저장소 쓰기 잠금이 풀리고 `last_recover.error`가 적힌다

### Requirement: CLI의 되돌리기는 저장소 이름을 다시 적어야 보낸다

CLI는 `backup-store recover`에 `--dry-run`이 없으면 `--confirm <저장소 이름>`을 요구하고, 이름이 다르면 요청을 보내지 않으며, 보낸 뒤에는 Task가 끝나기를
기다려 `status.last_recover`를 보여야 한다(SHALL).

#### Scenario: 확인 없이 부른다

- **WHEN** `--before`만 주고 부른다
- **THEN** 명령줄 오류로 끝난다

#### Scenario: 다른 이름을 적었다

- **WHEN** 저장소 `st`에 `--confirm other`를 준다
- **THEN** 오류에 `does not match`가 들어가고 API를 부르지 않는다

#### Scenario: 미리 본다

- **WHEN** `backup-store recover st --before 2026-11-29T00:00:00Z --dry-run`을 돌린다
- **THEN** 되살리고 가릴 키 수, 없어질 백업, 표본 키, 이어서 칠 `--confirm st` 명령을 보인다

### Requirement: 웹은 저장소 이름을 다시 친 뒤에만 넘겨받기와 되돌리기를 보낸다

웹 화면은 넘겨받기와 되돌리기에서 저장소 이름을 똑같이 쳐야 실행 단추를 열고, 되돌리기는 고른 시각의 미리 보기가 오류 없이 끝난 뒤에만 실행하게 해야
한다(SHALL).

#### Scenario: 되돌리기

- **GIVEN** 관리자가 버전 관리 버킷의 저장소에서 되돌리기를 열었다
- **WHEN** 미리 보기가 끝난 뒤 저장소 이름을 치고 실행한다
- **THEN** `dry_run` 없는 요청을 보내고 Task 서랍을 연다

#### Scenario: 살아 있을 수 있는 주인에게서 넘겨받는다

- **WHEN** 강제 확인란을 켜고 저장소 이름을 친 뒤 넘겨받는다
- **THEN** 요청 본문은 `{"force": true}`다

#### Scenario: 준비되지 않은 저장소

- **WHEN** 읽기 전용 저장소의 상태가 `ready`가 아니다
- **THEN** 넘겨받기 단추가 꺼져 있다

#### Scenario: 되돌릴 수 없는 저장소

- **WHEN** `backup.lock`을 가진 관리자가 S3 저장소를 여는데 읽기 전용이거나 저장된 보호 상태(`status.protection.versioning`)가 `enabled`가 아니다
- **THEN** 되돌리기 단추 대신 까닭을 보이며, 방금 버전 관리를 켠 버킷이면 연결 확인으로 보호 상태를 다시 읽은 뒤에 단추가 나온다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 읽기 전용으로 붙이면 있는 저장소를 열기만 한다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::init`, `crates/orbivisor-api/src/backup_stores.rs::create_store` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_read_only_s3_store_is_scanned_into_backups` | 시험 |
| 백업 풀 안의 저장소는 저장소 id로 가리켜 붙인다 | `crates/orbivisor-api/src/backup_stores.rs::create_store`, `crates/orbivisor-api/src/stores.rs::store_dir` | — | 코드 |
| 읽기 전용 저장소를 바꾸는 요청은 거절한다 | `crates/orbivisor-api/src/backups.rs::check_store`, `crates/orbivisor-api/src/backups.rs::delete_node`, `crates/orbivisor-api/src/backup_jobs.rs::check_spec` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_read_only_s3_store_is_scanned_into_backups`, `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded`, `crates/orbivisor-api/tests/backup_store_recover.rs::recover_needs_a_versioned_s3_store_of_this_cluster_with_nothing_running` | 시험 |
| 읽기 전용 저장소의 백업은 읽는 일에 쓸 수 있다 | `crates/orbivisor-api/src/backups.rs::check_store`, `crates/orbivisor-api/src/backups.rs::replicate_node`, `crates/orbivisor-api/src/tasks/store_tasks.rs::verify` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_scanned_backup_of_a_vm_in_a_folder_restores`, `crates/orbivisord/tests/backup_s3.rs::s3_two_cluster_disaster_recovery`, `crates/orbivisor-store/src/engine_tests.rs::verify_metadata_and_read_only` | 시험 |
| 가져오기는 준비된 읽기 전용 저장소에서만 시작한다 | `crates/orbivisor-api/src/backup_stores.rs::scan_store`, `crates/orbivisor-api/src/backup_stores.rs::check_not_running` | — | 코드 |
| 가져오기는 저장소의 스냅샷마다 백업을 만든다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::scan`, `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`, `crates/orbivisor-types/src/backup.rs::default_backup_name` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_read_only_s3_store_is_scanned_into_backups` | 시험 |
| 가져온 백업은 원래 클러스터의 폴더와 복제 대상을 버린다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::scan`, `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_scanned_backup_of_a_vm_in_a_folder_restores` | 시험 |
| 가져온 백업은 작업의 보존이 지우지 않고 저장소 정책이 만든 때부터 잠근다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`, `crates/orbivisor-api/src/backup_jobs.rs::retention_of`, `crates/orbivisor-types/src/backup_lock.rs::effective_lock` | — | 코드 |
| 다시 가져오면 저장소와 다른 것만 맞춘다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` | `crates/orbivisor-api/tests/backup_store_tasks.rs::a_read_only_s3_store_is_scanned_into_backups` | 시험 |
| 읽지 못한 스냅샷은 건너뛰고 알린다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`, `crates/orbivisor-api/src/tasks/store_tasks.rs::scan` | — | 코드 |
| 넘겨받기는 옛 주인의 하트비트가 24시간이 지났을 때만 된다 | `crates/orbivisor-api/src/backup_stores.rs::take_over`, `crates/orbivisor-api/src/backup_stores.rs::TAKE_OVER_AFTER` | `crates/orbivisor-api/tests/backup_stores.rs::take_over_follows_the_heartbeat_rule`, `crates/orbivisord/tests/backup_s3.rs::s3_two_cluster_disaster_recovery` | 시험 |
| 넘겨받으면 주인 표식을 바꾸고 쓰기 저장소가 된다 | `crates/orbivisor-api/src/backup_stores.rs::take_over`, `crates/orbivisor-store/src/store.rs::write_owner` | `crates/orbivisor-api/tests/backup_stores.rs::take_over_follows_the_heartbeat_rule`, `crates/orbivisor-api/tests/backup_store_tasks.rs::a_take_over_during_the_sweep_is_not_undone` | 시험 |
| 준비된 읽기 전용 저장소만 넘겨받는다 | `crates/orbivisor-api/src/backup_stores.rs::take_over`, `crates/orbivisor-api/src/backup_stores.rs::check_duplicate`, `crates/orbivisor-api/src/backup_stores.rs::open_here` | `crates/orbivisor-api/tests/backup_stores.rs::take_over_follows_the_heartbeat_rule` | 시험 |
| 넘겨받힌 것이 드러난 저장소는 옛 주인에서 쓸 수 없다 | `crates/orbivisor-api/src/backups.rs::check_store`, `crates/orbivisor-api/src/backup_stores.rs::take_over`, `crates/orbivisor-api/src/tasks/store_tasks.rs::taken_over` | — | 코드 |
| 가져오기·넘겨받기·되돌리기는 루트의 서로 다른 권한을 요구한다 | `crates/orbivisor-api/src/authz_routes.rs` | — | 코드 |
| 되돌리기는 버전 관리를 켠 쓰기 S3 저장소에서만 된다 | `crates/orbivisor-api/src/backup_stores.rs::recover_store`, `crates/orbivisor-api/src/stores.rs::refresh_protection` | `crates/orbivisor-api/tests/backup_store_recover.rs::recover_needs_a_versioned_s3_store_of_this_cluster_with_nothing_running` | 시험 |
| 저장소를 쓰는 일이 있으면 되돌리지 않는다 | `crates/orbivisor-api/src/stores.rs::store_busy`, `crates/orbivisor-api/src/backup_stores.rs::recover_store` | `crates/orbivisor-api/tests/backup_store_recover.rs::recover_needs_a_versioned_s3_store_of_this_cluster_with_nothing_running` | 시험 |
| 키마다 그 시점의 버전을 현재로 되살린다 | `crates/orbivisor-types/src/store_recover.rs::plan`, `crates/orbivisor-api/src/tasks/store_recover.rs::apply` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_versioned_store_recovers_from_deletes_and_overwrites`, `crates/orbivisor-api/tests/backup_store_recover.rs::chunks_encrypted_in_place_are_restored`, `crates/orbivisor-types/src/store_recover.rs::keys_deleted_before_the_point_stay_deleted`, `crates/orbivisord/tests/backup_s3.rs::s3_recover_after_the_key_deletes_the_store` | 시험 (실기 미확인) |
| 그 뒤에 생긴 스냅샷은 이 클러스터의 백업이 아닐 때만 가린다 | `crates/orbivisor-types/src/store_recover.rs::hideable`, `crates/orbivisor-api/src/tasks/store_recover.rs::spare` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_versioned_store_recovers_from_deletes_and_overwrites`, `crates/orbivisor-api/tests/backup_store_recover.rs::locked_backups_survive_an_early_recover`, `crates/orbivisor-types/src/store_recover.rs::keys_born_after_are_hidden_only_for_metadata` | 시험 (실기 미확인) |
| 되돌려도 지금의 주인은 바뀌지 않는다 | `crates/orbivisor-api/src/tasks/store_recover.rs::ignored` | `crates/orbivisor-api/tests/backup_store_recover.rs::locked_backups_survive_an_early_recover` | 시험 (실기 미확인) |
| 저장소가 없던 시점으로는 되돌리지 않는다 | `crates/orbivisor-api/src/tasks/store_recover.rs::recover` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_point_before_the_store_existed_is_refused` | 시험 (실기 미확인) |
| 미리 보기는 저장소를 바꾸지 않고 셈만 남긴다 | `crates/orbivisor-api/src/tasks/store_recover.rs::recover`, `crates/orbivisor-types/src/store_recover.rs::RecoverSummary` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_versioned_store_recovers_from_deletes_and_overwrites`, `crates/orbivisor-api/tests/backup_store_recover.rs::locked_backups_survive_an_early_recover` | 시험 (실기 미확인) |
| 되돌리는 동안 저장소의 쓰기를 막고 낡은 셈은 적용하지 않는다 | `crates/orbivisor-api/src/tasks/store_recover.rs::lock`, `crates/orbivisor-api/src/tasks/store_recover.rs::quarantined`, `crates/orbivisor-api/src/tasks/backup_store.rs::begin_commit`, `crates/orbivisor-api/src/stores.rs::store_busy` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_gc_or_verification_while_listing_fails_the_recover` | 시험 (실기 미확인) |
| 되돌린 뒤 백업 리소스를 저장소에 맞춘다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` | `crates/orbivisor-api/tests/backup_store_recover.rs::locked_backups_survive_an_early_recover`, `crates/orbivisor-api/tests/backup_store_recover.rs::a_versioned_store_recovers_from_deletes_and_overwrites` | 시험 (실기 미확인) |
| 실패한 되돌리기도 까닭을 남기고 잠금을 놓는다 | `crates/orbivisor-api/src/tasks/store_recover.rs::failed`, `crates/orbivisor-api/src/tasks/store_recover.rs::release`, `crates/orbivisor-api/src/tasks.rs::start` | `crates/orbivisor-api/tests/backup_store_recover.rs::a_point_before_the_store_existed_is_refused`, `crates/orbivisor-api/tests/backup_store_recover.rs::a_gc_or_verification_while_listing_fails_the_recover` | 시험 (실기 미확인) |
| CLI의 되돌리기는 저장소 이름을 다시 적어야 보낸다 | `crates/orbivisorctl/src/backup_store.rs::backup_store`, `crates/orbivisorctl/src/backup_store.rs::recover_lines` | `crates/orbivisorctl/src/backup_store.rs::recover_waits_and_shows_the_result`, `crates/orbivisord/tests/backup_s3.rs::s3_recover_after_the_key_deletes_the_store` | 시험 |
| 웹은 저장소 이름을 다시 친 뒤에만 넘겨받기와 되돌리기를 보낸다 | `web/src/backupStores/StoreSheet.tsx::StoreSheet`, `web/src/backupStores/StoreProtection.tsx::RecoverDialog`, `web/src/backupStores/stores.ts::canRecover` | `web/src/backupStores/BackupStoresPage.test.tsx`, `web/src/backupStores/protection.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-23-backup-store2-design.md`와 계획 68이 읽기 전용 붙이기, 가져오기, 주인 표식, 넘겨받기를 만들었다. 리뷰에서 리더의
    하트비트, 가비지 수집이 주인을 세 번 확인하는 것, 표식을 쓴 뒤 다시 읽는 것이 더해졌다.
  - 설계 `docs/superpowers/specs/2026-11-30-ransomware-resilient-backup-design.md` §4.2와 계획 78이 시점 되돌리기와 기능 `store-recover`를 만들었다. 리뷰에서 이 클러스터의
    백업을 가리지 않는 것, `owner.json`을 건드리지 않는 것, 잠긴 백업을 `ready`로 두는 것, 나열하는 사이의 가비지 수집·검증을 알아채는 것이 더해졌다.
- **실기 확인**: 계획 78의 배포 기록(`docs/superpowers/plans/2026-11-30-plan78-ransomware-backup.md`의 실험실 항목)은 "실험실 S3 되돌리기는 하지 않음(CI SeaweedFS가 맡음)"이라고
  적었고, `docs/guide/backup.md`의 "랜섬웨어 대비의 한계"는 AWS·Wasabi·Ceph RGW의 되돌리기를 손으로 확인하라고 한다. 그래서 되돌리기 Task의 요구사항에만
  `(실기 미확인)`을 붙였다. 두 클러스터의 붙이기·가져오기·넘겨받기는 계획 68이 GitHub `backup-s3` 작업에 맡겼고, 같은 계획은 배포 서버에 S3 서버가 없다고 적었다. 확인하지 못했다고 밝힌 글은 찾지 못해 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 권한·할당량·경보 표 — 시점 되돌리기에는 루트 `storage.config`가 든다 — 코드는 루트 `backup.lock`을 요구한다. 같은 안내서의 "시점 되돌리기" 절은
    `backup.lock`이라고 바르게 적었다.
  - 설계 2026-11-30 §4.2 — 그 뒤에 생긴 `keys/`의 키도 가린다 — 코드는 `keys/`를 되살리기만 한다(안내서는 코드와 같다).
  - 설계 2026-11-30 §4.2 — 미리 보기의 셈은 Task 결과에 둔다 — 코드는 저장소의 `status.last_recover`에 둔다(안내서는 코드와 같다).
  - `docs/guide/backup.md` "S3로 DR" — 옛 주인의 하트비트는 리더가 한 시간마다 쓴다 — 리더인 노드가 그 저장소를 쓸 수 있고 닿을 때만 쓴다.
  - `docs/guide/backup.md` "S3로 DR" — 읽기 전용 저장소에서 지우기는 409다 — `force`로는 백업 리소스만 지울 수 있다.
  - `docs/guide/backup.md` "시점 되돌리기"와 `crates/orbivisor-types/src/store_recover.rs`의 `hideable` 주석 — 그 뒤에 생긴 `store.json`도 가린다 — 실행기는 `store.json`을 가리게 되면
    저장소가 없던 시점으로 보고 실패하므로 실제로 가리는 일은 없다.
  - 설계 2026-11-23 §12.6 — 옛 주인은 다음 GC·백업 때 바뀐 표식을 보고 저장소를 멈춘다 — 표식을 읽어 멈추는 것은 가비지 수집뿐이고 백업 Task는 읽지 않는다.
  - 설계 2026-11-23 §12.6 — 넘겨받기에 확인 문구를 둔다 — 웹만 저장소 이름을 치게 한다. CLI의 `backup-store take-over`는 확인을 받지 않고 바로 보내며 API도 `force`만 받는다.
  - `docs/guide/backup.md` "시점 되돌리기"의 "클러스터를 통째로 잃었을 때" — 넘겨받은 뒤 되돌리면 되고 scan을 먼저 하지 않아도 된다 — 가져오지 않으면 `before` 뒤의 정상 스냅샷이 모두 가려지고
    (아래 결함 의심), 되돌리기가 만든 백업에는 `spec.origin`이 없어 DR 계획의 복구 지점이 되지 않는다(`dr-plans`).
  - 같은 곳 — 저장소를 붙이는 데는 키가 필요하다 — `store.json`도 있어야 한다. 지워졌으면 붙이기가 400 `invalid_backup_store`이고 덮어써져 읽을 수 없으면 초기화가 실패해, 새 클러스터는 넘겨받기도
    되돌리기도 할 수 없다.
  - `docs/guide/backup.md` "S3로 DR"의 명령 설명 — scan을 다시 하면 새것만 가져온다 — 스냅샷이 돌아온 `failed` 백업도 `ready`로 되돌리고 검증 결과를 비운다.
  - `web/src/i18n/ko.json`의 `backupStores.recover.warning` — 고른 시각 뒤에 만든 백업은 저장소에서 없어진다 — 이 클러스터에 백업 리소스가 있는 스냅샷은 가리지 않아 남는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 읽기 전용으로 붙이면 있는 저장소를 열기만 한다: 저장소에 쓰지 않는 것은 시험이 직접 보지 않는다.
  - 읽기 전용 저장소를 바꾸는 요청은 거절한다: "가져온 백업의 리소스만 지운다", "백업 작업의 대상으로 고른다", 옮기기·복사·받기·키 감싸 두기의 409. 백업 만들기는
    `s3_two_cluster_disaster_recovery`(기능 `s3-it`)가 문구 `read-only`만 본다.
  - 읽기 전용 저장소의 백업은 읽는 일에 쓸 수 있다: 파일 복원과 복사의 원본, "가져온 백업을 원격 클러스터로 보낸다". 라이브 복원은 기능 `s3-it`의 시험만 본다.
  - 가져오기는 저장소의 스냅샷마다 백업을 만든다: 백업의 이름과 겹칠 때의 번호, "주인 표식이 없는 저장소를 가져온다".
  - 다시 가져오면 저장소와 다른 것만 맞춘다: 새 스냅샷만 더하는 것, `status.error`의 글, "사라진 백업이 잠겨 있다", "사라졌던 스냅샷이 돌아왔다"(같은 함수를 되돌리기 시험이 지나간다).
    "리소스만 지운 백업이 있다"는 `stores_are_created_redacted_and_their_keys_guarded`가 저장소를 다시 붙인 뒤의 첫 가져오기로만 본다.
  - 다른 클러스터에서 새로 가져올 때 `ft`를 지우는 것과 이미 가져온 백업의 상태를 복구할 때 VM 스펙을 유지하는 것은 코드로 확인했다.
  - 넘겨받기는 옛 주인의 하트비트가 24시간이 지났을 때만 된다: "이 클러스터가 쓰던 저장소를 다시 붙였다".
  - 넘겨받으면 주인 표식을 바꾸고 쓰기 저장소가 된다: 감사 설명, "앞서 가져온 백업", 다음 가비지 수집 시각.
  - 준비된 읽기 전용 저장소만 넘겨받는다: "넘겨받기를 모르는 노드가 있다", 409 `store_not_ready`·`store_duplicate`, "요청받은 노드가 저장소를 열 수 없다", "S3 키로 쓸 수 없다".
  - 되돌리기는 버전 관리를 켠 쓰기 S3 저장소에서만 된다: 409 `cluster_upgrading`, `before`가 0일 때, "저장소가 준비되지 않았거나 S3에 닿지 못한다", 감사 설명.
  - 저장소를 쓰는 일이 있으면 되돌리지 않는다: "바쁠 때 미리 본다", 받는 중인 백업, 지우기·복사·옮기기 Task(만드는 Task는 시험이 있다).
  - 키마다 그 시점의 버전을 현재로 되살린다: 청크를 먼저 되살리는 차례.
  - 되돌리는 동안 저장소의 쓰기를 막고 낡은 셈은 적용하지 않는다: "적용하는 동안의 백업", "202로 받은 뒤 조건이 바뀌었다".
  - 되돌린 뒤 백업 리소스를 저장소에 맞춘다: 되살린 백업의 검증 결과를 비우는 것, "되살린 백업의 폴더".
  - 실패한 되돌리기도 까닭을 남기고 잠금을 놓는다: "적용하다가 실패했다"(같은 시점으로 다시 할 때 복사하지 않는 것은 시험이 있다), "되돌리는 중에 데몬이 다시 뜬다".
  - 웹은 저장소 이름을 다시 친 뒤에만 넘겨받기와 되돌리기를 보낸다: "되돌릴 수 없는 저장소"(권한이 없을 때 단추가 없는 것은 시험이 있다).
  - 근거가 `코드`인 권한 요구사항에서 되돌리기의 403 둘은 `recover_needs_a_versioned_s3_store_of_this_cluster_with_nothing_running`이 단언한다. 가져오기와 넘겨받기의 권한은 시험을 찾지 못했다.
- **다루지 않는 것**:
  - 저장소 만들기·바꾸기·지우기, 연결 확인, 복구 키와 감싼 키, S3 자격 증명, 버킷 보호 상태의 표시, 같은 자리의 저장소 하나 규칙 — `backup-stores`
  - 붙일 때의 키 확인(`store_key_required`, `store_key_mismatch`), 다른 클러스터가 주인인 자리의 쓰기 저장소 거절(`store_owned_elsewhere`), 주인 표식을 없을 때만 쓰고 다시 읽기, 한 시간마다의
    하트비트 — `backup-stores`
  - 옛 주인의 가비지 수집(`backup-store-gc`)이 주인을 세 번 확인하고 넘겨받힌 저장소를 `failed`로 멈추는 것, 가비지 수집의 표시·지우기 차례와 일정, 검증과 깨진 청크, 끝난 Task가 남긴 저장소 잠금의 청소 — `backup-store-upkeep`
  - 백업 만들기·지우기(`force` 포함) — `backups`, 복원 — `backup-restore`, 라이브 복원 — `live-restore`, 파일 복원 — `file-restore`
  - 저장소 사이 복사·옮기기, 원격 복제와 받기 — `backup-copies`
  - 백업 작업 — `backup-jobs`, 백업 잠금의 셈과 옛 주인의 잠금이 가져온 백업에 오지 않는 의문, 권한 `backup.lock`의 다른 쓰임 — `backup-locks`, 의심 표시 — `backup-suspicion`
  - DR 계획과 실행 — `dr-plans`, `dr-runs`, `dr-failover`
  - 클러스터 상태의 백업과 그것으로 클러스터를 되살리기 — `state-backup`, `cluster-restore`
  - Task의 줄·시간 제한·재시작 뒤 처리 — `tasks`, 권한의 계산 — `effective-permissions`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 넘겨받힌 저장소를 옛 주인의 백업·지우기 Task가 알아채지 못한다. 지금 동작 — 두 Task는 `owner.json`을 읽지 않아 옛 주인의 다음 가비지 수집까지 새 스냅샷을 쓰고, 옛 주인의 보존 규칙과
    지우기는 새 주인이 가져온 백업의 스냅샷도 지운다. 의심하는 까닭 — 설계 §12.6은 백업 때도 멈춘다고 적었다. 하트비트를 맡은 리더는 60초마다 바뀐 표식을 읽고도 결과를 버린다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup_store.rs::check_writable`, `crates/orbivisor-api/src/tasks/backup_store.rs::delete`, `crates/orbivisor-store/src/store.rs::refresh_heartbeat`.
  - 결함 의심: 되돌리기가 저장소의 주인을 확인하지 않는다. 지금 동작 — 넘겨받힌 옛 주인의 저장소는 다음 가비지 수집까지 `ready`이고, 그 사이 되돌리면 새 주인이 `before` 뒤에 만든 스냅샷을
    모르는 스냅샷으로 보고 가린다(버킷의 옛 버전은 남는다). 의심하는 까닭 — 설계와 안내서의 조건은 "이 클러스터가 주인"인데 코드는 `read_only`만 본다. 가비지 수집은 주인을 세 번 확인한다. 앵커 —
    `crates/orbivisor-api/src/tasks/store_recover.rs::run`, `crates/orbivisor-api/src/backup_stores.rs::recover_store`.
  - 결함 의심: 가져오지 않고 넘겨받은 저장소를 되돌리면 정상 백업이 가려진다. 지금 동작 — 옛 주인이 `before` 뒤에 만든 스냅샷은 이 클러스터에 백업 리소스가 없어 모두 가려지고, 그다음 가비지 수집이 그
    스냅샷만 쓰던 청크를 지운다. 버킷의 옛 버전이 남은 동안은 더 뒤의 시점으로 다시 되돌릴 수 있다. 미리 보기는 `hide`의 수와 표본만 보이고 정상 백업인지 알리지 않는다. 의심하는 까닭 — 안내서는
    클러스터를 잃었을 때 scan을 건너뛰어도 된다고 하면서, 이른 시점으로 되돌려도 그 뒤의 정상 백업을 잃지 않는다고 적었다. 앵커 —
    `crates/orbivisor-api/src/tasks/store_recover.rs::owned_backups`, `crates/orbivisor-api/src/tasks/store_recover.rs::spare`.
  - 결함 의심: 깨진 `owner.json`을 고치는 길이 없다. 지금 동작 — 표식이 풀리지 않는 내용으로 덮어써지면 넘겨받기는 `force`여도 400, 가져오기와 가비지 수집은 실패, 하트비트는 로그만 남긴다. 되돌리기도 이
    키를 건너뛰므로 되돌린 뒤에도 가비지 수집이 계속 실패한다. 의심하는 까닭 — 되돌리기는 키를 가진 공격자가 객체를 덮어쓴 경우를 위한 것이고, 표식이 아예 없으면 넘겨받기가 된다. 앵커 —
    `crates/orbivisor-store/src/store.rs::read_owner`, `crates/orbivisor-api/src/tasks/store_recover.rs::ignored`, `crates/orbivisor-api/src/backup_stores.rs::take_over`.
  - 결함 의심: `owner.json`이 없어지면 다시 쓰지 않는다. 지금 동작 — 하트비트와 가비지 수집은 표식이 없으면 아무것도 쓰지 않고, 되돌리기도 지워진 표식을 되살리지 않는다(대장 `Q-1003`). 읽기 전용으로 붙인 다른
    클러스터는 언제 붙였든 주인이 살아 있어도 `force` 없이 넘겨받는다. 가져오기는 표식이 없어진 뒤에 붙였으면 `the store has no owner.json`으로 실패하고, 없어지기 전에 붙였으면 `status.owner`에 적힌 주인으로 가져온다. 의심하는 까닭 — 24시간 규칙은 살아 있는 주인을 하트비트로 가리려는 것이다.
    안내서는 되돌리기가 표식을 건드리지 않는다고만 하고 없어진 경우는 말하지 않는다. 앵커 — `crates/orbivisor-store/src/store.rs::refresh_heartbeat`,
    `crates/orbivisor-api/src/tasks/store_recover.rs::ignored`, `crates/orbivisor-api/src/backup_stores.rs::take_over`.
  - 결함 의심: `store.json`이 지워진 뒤 너무 이른 시점으로 되돌리면 키를 가린 뒤에 실패한다. 지금 동작 — 지금 지워져 있고 `before`에도 없던 `store.json`은 할 일이 없는 키라 "저장소가 없던 시점" 거절을
    지나간다. 미리 보기는 성공하고, 실제로는 이 클러스터의 백업이 아닌 스냅샷 키를 가린 뒤 저장소를 열다가 실패한다. 의심하는 까닭 — 그 거절은 저장소를 통째로 지우지 않으려는 것이고 `store.json`이 살아
    있으면 아무것도 바꾸지 않는다. 앵커 — `crates/orbivisor-types/src/store_recover.rs::plan`, `crates/orbivisor-api/src/tasks/store_recover.rs::recover`.
  - 결함 의심: 두 클러스터가 같은 때에 넘겨받으면 둘 다 성공할 수 있다. 지금 동작 — 넘겨받기는 표식을 조건 없이 덮어쓰고 다시 읽지 않은 채 `read_only`를 끈다. 진 쪽은 다음 가비지 수집에서야
    멈춘다. 의심하는 까닭 — 저장소 만들기는 표식을 없을 때만 쓰고 잠시 뒤 다시 읽어 이 경우를 가린다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::take_over`,
    `crates/orbivisor-store/src/store.rs::claim_owner`.
  - 결함 의심: 버전 관리가 없는 저장소는 넘겨받기 전에 가져오지 않은 백업을 가져올 길이 없다. 지금 동작 — 넘겨받은 저장소의 가져오기는 400이고, 리소스를 맞추는 다른 길인 되돌리기는 버전 관리 S3에서만
    된다. 백업 풀 안의 저장소나 버전 관리가 없는 버킷이면 마지막 가져오기 뒤의 스냅샷은 저장소에 남지만 복원하거나 지울 리소스가 없다. API·CLI·웹은 넘겨받기 전에 가져오라고 알리지 않는다. 의심하는
    까닭 — 넘겨받는 때는 옛 주인을 잃은 뒤라 마지막 백업이 가장 필요하다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::scan_store`, `crates/orbivisor-api/src/backup_stores.rs::take_over`.
  - 결함 의심: 넘겨받혀 `failed`가 된 저장소를 옛 주인에서 치우기 어렵다. 지금 동작 — `failed` 저장소의 백업은 보통 지우기가 409 `store_not_ready`이고 `force`로 리소스만 지울 수 있으며,
    잠긴 백업은 그것도 안 된다. 백업이 남으면 저장소 리소스를 지울 수 없고 같은 자리를 읽기 전용으로 다시 붙이면 409 `store_target_in_use`다. 의심하는 까닭 — 잠금은 스냅샷을 지키려는 것인데
    남의 것이 된 스냅샷의 리소스를 최대 3650일 붙잡는다. 앵커 — `crates/orbivisor-api/src/tasks/store_tasks.rs::taken_over`, `crates/orbivisor-api/src/backups.rs::delete_backup`,
    `crates/orbivisor-api/src/backup_stores.rs::delete_store`.
  - 결함 의심: 넘겨받기의 감사 설명에 `force`를 썼는지 남지 않는다. 지금 동작 — 하트비트가 새로운 주인에게서 강제로 넘겨받아도 설명은 `backup-store take-over <이름> (from <옛 주인>)`으로 같다. 의심하는
    까닭 — 키 감싸 두기와 Ceph·노드 비우기·클러스터 설정의 강제는 설명에 ` (force)`를 남긴다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::take_over`,
    `crates/orbivisor-api/src/backup_stores.rs::escrow_key_handler`.
  - 의문(설계가 받아들인 한계): 옛 주인이 살아 있는데 넘겨받으면 옛 주인의 다음 가비지 수집까지 두 클러스터가 함께 쓰고, 서로의 가비지 수집이 상대가 만드는 중인 백업을 보지 못한다. 설계 §12.6은 그래서 하트비트 규칙을
    둔다고 적었다. 앵커 — `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`.
  - 의문(설계가 받아들인 한계): 옛 주인의 쓸기는 도는 중에 넘겨받혀도 끝까지 지운다. 새 주인의 백업이 이미 있다고 보고 올리지 않은 청크가 옛 주인의 표시에 없으면 지워져, 새 주인의 `ready` 백업이 복원되지
    않을 수 있다. 설계 §18의 리뷰 2 N1은 이미 지운 것은 그대로 두고 운영자가 새 주인 쪽 검증을 돌리게 한다고 적었다. 그 알림은 옛 주인의 Task와 저장소 상태에만 남는다. 앵커 —
    `crates/orbivisor-store/src/gc.rs::sweep`, `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`(가비지 수집은 `backup-store-upkeep`의 몫이다).
  - 의문(설계가 받아들인 한계): 하트비트는 표식을 읽고 다시 쓰는 사이의 넘겨받기를 알아채지 못한다. 덮이면 새 주인의 다음 가비지 수집이 저장소를 `failed`로 멈춘다. 설계 §18의 리뷰 1 I4와 리뷰 2 N1이 이 틈을
    알고 미뤘다. 앵커 — `crates/orbivisor-store/src/store.rs::refresh_heartbeat`.
  - 의문: 되돌리기는 저장소의 키가 아닌 객체도 되살린다. 접두사 없이 만든 저장소를 다른 데이터와 같은 버킷에 두었거나 다른 저장소의 접두사가 이 저장소의 접두사 아래에 있으면, `before` 뒤에
    바뀌거나 지워진 그 객체들도 옛 버전이 현재가 된다. 그 안쪽 저장소의 `owner.json`도 이름이 정확히 같지 않아 거르지 않는다. 설계는 접두사 전체를 나열한다고만 적었다. 앵커 —
    `crates/orbivisor-api/src/tasks/store_recover.rs::ignored`, `crates/orbivisor-types/src/store_recover.rs::plan`.
  - 의문: 넘겨받기가 오류로 끝나도 주인 표식은 이미 바뀌었을 수 있다. 표식을 먼저 쓰고 리소스를 나중에 고치므로, 그 사이 리소스가 바뀌어 412 `revision_mismatch`이거나 표식 쓰기가 30초를 넘겨 503
    `store_unavailable`이면 그렇다. 다시 부르면 끝나지만 오류만 보고는 알 수 없다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::take_over`.
  - 의문: 상태 백업으로 되살린 클러스터와 옛 클러스터를 주인 표식으로 가를 수 없다. 되살리기는 백업의 리소스와 클러스터 CA를 그대로 두므로(`cluster-restore`) CA 지문과 저장소 리소스 id가 같고, 옛
    클러스터가 아직 돌면 두 쪽 모두 자기를 주인으로 본다. 복구 보류 중에는 예약 가비지 수집이 돌지 않지만 보류를 푼 뒤를 막는 검사는 찾지 못했다. 앵커 —
    `crates/orbivisor-cluster/src/restore.rs::restore_fresh`, `crates/orbivisor-api/src/stores.rs::this_cluster`, `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`.
  - 살아 있는 주인의 하트비트가 24시간을 넘길 수 있어 `force` 없는 넘겨받기가 열리는 경우는 차이 대장 Q-926(`backup-stores`)이다.
