# backup-locks

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 78 · 안내서 `docs/guide/backup.md#잠금-정책저장소백업-풀`

## Purpose

백업 잠금은 정한 때까지 백업을 누구도 지우지 못하게 막는다. 관리자 자격 증명을 빼앗겨도 백업이 남게 하려는 것이라 관리자도 풀거나 앞당기지
못한다. 잠금은 대상(백업 저장소나 백업 풀)에 두는 정책, 관리자가 백업 하나에 거는 손 잠금, 의심 백업을 찾았을 때 저절로 걸리는 자동 잠금에서
온다.

## Requirements

### Requirement: 실제 잠금은 정책과 손·자동 잠금 가운데 늦은 것이다

API는 백업의 잠금 끝을 대상 정책에서 센 시각과 `status.locked_until` 가운데 늦은 쪽으로 정하고, 둘이 같으면 정책으로 보아야 한다(SHALL).

#### Scenario: 손 잠금이 더 늦다

- **GIVEN** 저장소 정책이 30일이고, 백업의 `locked_until`이 만든 때부터 40일 뒤, `lock_reason`이 `manual by admin`이다
- **WHEN** 백업을 읽는다
- **THEN** `status.lock`은 `until`이 만든 때 + 40일, `source`가 `manual`, `reason`이 `manual by admin`이다

#### Scenario: 정책이 더 늦거나 같다

- **GIVEN** 같은 백업에서 정책이 41일이거나 40일이다
- **WHEN** 백업을 읽는다
- **THEN** `source`는 `policy`이고 `reason`은 없다

#### Scenario: 자동 잠금

- **GIVEN** 정책이 없고 `lock_reason`이 `last clean backup before suspicious web-2026-11-30`이다
- **WHEN** 백업을 읽는다
- **THEN** `source`는 `auto`다

### Requirement: 정책은 백업이 든 대상의 것을 따른다

API는 저장소에 든 백업에는 그 저장소의 `immutability.days`를, 백업 풀에 든 백업에는 그 풀의 `backup_lock_days`를 적용해야 한다(SHALL).

#### Scenario: 저장소 백업과 풀 백업

- **GIVEN** 저장소 `st`의 정책이 30일이고 풀 `bk`의 정책이 7일이다
- **WHEN** `st`의 백업과 `bk`의 풀 백업을 읽는다
- **THEN** 앞의 것은 만든 때 + 30일, 뒤의 것은 만든 때 + 7일까지 잠긴다

#### Scenario: 백업 풀 안에 둔 저장소

- **GIVEN** 풀 `bk`의 `backup_lock_days`가 7이고, `bk`를 백엔드로 쓰는 저장소 `st2`에는 `immutability`가 없다
- **WHEN** `st2`에 든 백업을 읽는다
- **THEN** 풀의 정책은 걸리지 않아 `status.lock`이 없다

### Requirement: 정책 잠금은 만든 때부터 세고 받은 사본은 받은 때부터 센다

API는 정책 잠금의 끝을 `created_at` + 날 수 × 86400초로 세되, 다른 클러스터에서 온 백업(`spec.origin`이 있음)은 `received_at`이 더 늦으면 그때부터 세어야 한다(SHALL).

#### Scenario: 이 클러스터에서 만든 백업

- **GIVEN** 정책이 30일이다
- **WHEN** 만든 때 + 30일의 1초 앞과 그 시각에 잠금을 본다
- **THEN** 1초 앞에는 잠겨 있고 그 시각에는 풀려 있다

#### Scenario: 늦게 복제한 옛 백업

- **GIVEN** `origin`이 있는 사본을 만든 때부터 40일 뒤에 받았고 받는 쪽 정책이 30일이다
- **WHEN** 사본을 읽는다
- **THEN** 잠금의 끝은 만든 때 + 70일이다

#### Scenario: 받은 때가 없거나 더 이르다

- **GIVEN** `origin`이 있는 백업에 `received_at`이 없거나 `created_at`보다 이르다
- **WHEN** 백업을 읽는다
- **THEN** 만든 때부터 센다

#### Scenario: 저장소로 옮기거나 복사한 옛 백업

- **GIVEN** 이 클러스터에서 40일 앞에 만들어 5일 뒤까지 손 잠금을 건 백업이 있고, 저장소 `st`의 정책이 30일이다
- **WHEN** 그 백업을 `st`로 옮기거나 복사한 뒤 새 백업을 읽는다
- **THEN** 새 백업은 원본의 `created_at`을 물려받아 `status.lock.until`이 원본을 만든 때 + 30일이고 이미 지나 지울 수 있다
- **AND** 손 잠금은 새 백업에 옮겨지지 않고 원본에 남는다

### Requirement: 준비된 백업만 잠긴다

API는 `phase`가 `ready`가 아닌 백업을 정책이나 `locked_until`이 있어도 잠기지 않은 것으로 보아야 한다(SHALL).

#### Scenario: 만드는 중이거나 받는 중이거나 실패했다

- **GIVEN** 정책이 30일이고 백업의 `phase`가 `pending`, `receiving`, `failed` 가운데 하나이며 `locked_until`이 내일이다
- **WHEN** 잠금을 본다
- **THEN** `status.lock`이 없고 잠기지 않은 것이다

### Requirement: 잠긴 백업은 관리자도 지우지 못한다

API는 잠금의 끝이 지금보다 뒤인 백업의 `DELETE /backups/{key}`를 `force`가 있어도 409 `backup_locked`로 거절하고, `details`에 `until`·`source`와 까닭이 적힌 손·자동 잠금이면 `reason`을 담아야 한다(SHALL).

#### Scenario: 정책으로 잠긴 백업

- **GIVEN** 풀 `bk`의 정책이 30일이고 백업 `web-fresh`를 하루 앞에 만들었다
- **WHEN** 관리자가 `DELETE /backups/web-fresh`나 `DELETE /backups/web-fresh?force=true`를 부른다
- **THEN** 409 `backup_locked`이고 메시지에 `is locked until`과 `storage pool "bk" keeps its backups for 30 days`가 들어 있다
- **AND** `details.until`은 만든 때 + 30일, `details.source`는 `policy`이고, 지우기 Task는 생기지 않는다

#### Scenario: 잠금이 끝난 백업

- **GIVEN** 같은 풀에 31일 앞에 만든 백업 `web-old`가 있다
- **WHEN** `DELETE /backups/web-old`를 부른다
- **THEN** 202이고 지우기 Task가 생긴다

#### Scenario: 파일 복원 세션이 열린 잠긴 백업

- **GIVEN** 잠긴 백업에 파일 복원 세션이 열려 있다
- **WHEN** `force`로 지운다
- **THEN** 409 `backup_locked`이고 세션은 닫히지 않는다

#### Scenario: 노드의 시계가 서로 다르다

- **GIVEN** 백업의 잠금이 시각 T에 끝나고, 지우기 요청을 받는 노드의 시계는 T보다 1분 앞이며 다른 노드의 시계는 T를 지났다
- **WHEN** 그 노드에 지우기를 보낸다
- **THEN** 요청을 받은 노드의 시계로 보아 409 `backup_locked`다

### Requirement: 지우기 Task도 시작할 때 잠금을 다시 본다

지우기 Task를 맡은 노드는 파일을 지우기 전에 그 노드의 시계로 잠금을 다시 보고, 잠겼으면 아무것도 지우지 않고 잠금 메시지로 실패해야 한다(SHALL).

#### Scenario: 지우기를 받은 뒤 정책이 켜졌다

- **GIVEN** 잠기지 않은 백업의 지우기 Task가 줄에서 기다린다
- **WHEN** 그 사이 대상에 정책이 켜져 백업이 잠긴 뒤 Task가 시작한다
- **THEN** Task는 `backup "<이름>" is locked until …; nobody can delete it or shorten the lock before then`으로 실패한다
- **AND** 백업 파일, 원격 사본, Backup 리소스가 모두 남는다

### Requirement: 잠긴 증분 백업은 부모 체인을 지킨다

API는 풀에 든 잠긴 증분 백업의 부모를, 부모가 잠기지 않았어도 `force`와 상관없이 지우지 못하게 해야 한다(SHALL).

#### Scenario: 자식만 잠겼다

- **GIVEN** 전체 백업 `web-full`은 잠기지 않았고, 그 증분 `web-incr`를 5일 손 잠금으로 잠갔다
- **WHEN** `web-incr`를 지우고, 이어 `web-full`을 `force` 없이 지우고 `force`로도 지운다
- **THEN** `web-incr`는 409 `backup_locked`, `web-full`은 두 번 모두 409 `backup_in_use`다

### Requirement: 받는 클러스터의 잠금이 원격 사본을 지킨다

받는 클러스터의 API는 원본 클러스터가 보낸 사본 지우기에도 `force`와 상관없이 자기 대상의 정책과 자기가 건 잠금을 적용해야 한다(SHALL).

#### Scenario: 받는 풀에 정책이 있다

- **GIVEN** 원격 `dr`의 받는 풀 `dr`에 3650일 정책이 있고, 원본 백업 `web-1`의 사본이 거기 있다
- **WHEN** 원본 클러스터에서 `web-1`을 지운다
- **THEN** `dr`은 사본 지우기를 409 `backup_locked`로 거절하고(`force`로 보내도 같다) 사본의 리소스와 파일은 원격에 남는다
- **AND** 원본은 없어진다

### Requirement: 손 잠금은 늘리기만 한다

API는 `POST /backups/{key}/actions/lock`으로 받은 끝이 지금 시각이거나 그 앞이거나, 지금 실제 잠금(정책 포함)의 끝보다 앞이거나, 지금부터 3650일을 넘으면 400 `invalid_request`로 거절하고, 아니면 200으로 그 끝까지 잠가야 한다(SHALL).

#### Scenario: 처음 건다

- **GIVEN** 정책이 없는 풀의 `ready` 백업 `web-1`이 있다
- **WHEN** 관리자가 `{"days": 2}`로 잠근다
- **THEN** 200이고 `status.lock`은 `until`이 지금 + 2일, `source`가 `manual`이다

#### Scenario: 앞당기려 한다

- **GIVEN** `web-1`이 이틀 뒤까지 잠겼다
- **WHEN** `{"days": 1}`, 지금 끝보다 1초 앞인 `until`, 지난 시각의 `until`을 차례로 보낸다
- **THEN** 모두 400 `invalid_request`이고 `locked_until`은 바뀌지 않는다

#### Scenario: 정책보다 짧게 걸려 한다

- **GIVEN** 풀의 정책이 30일이고 백업을 방금 만들었다
- **WHEN** `{"days": 10}`과 `{"days": 40}`을 차례로 보낸다
- **THEN** 앞의 것은 400 `invalid_request`, 뒤의 것은 200이고 `source`는 `manual`이다

#### Scenario: 지금 끝과 같은 시각

- **GIVEN** 백업 `web-1`이 손 잠금으로 시각 T까지 잠겼고 정책은 없다
- **WHEN** `{"until": T}`를 보낸다
- **THEN** 200이고 끝은 T 그대로다
- **AND** T가 정책의 끝과 같은 백업이면 `source`는 `policy`로 남는다

#### Scenario: 자동 잠금을 손으로 늘린다

- **GIVEN** 백업에 자동 잠금이 걸려 `source`가 `auto`다
- **WHEN** 사용자 `admin`이 더 늦은 `until`로 잠근다
- **THEN** 200이고 `source`는 `manual`, `reason`은 `manual by admin`이 된다

#### Scenario: 잠그는 동안 백업 기록이 계속 바뀐다

- **WHEN** 손 잠금을 쓰려는 10번 모두 그 사이 백업 기록이 바뀌었다
- **THEN** 409 `busy`이고 메시지는 `the backup kept changing while being locked; try again`이다

#### Scenario: 푼다

- **WHEN** 관리자가 잠금을 풀려고 한다
- **THEN** 푸는 API와 CLI 명령이 없다

### Requirement: 손 잠금 요청은 날 수와 끝 시각 가운데 하나만 받는다

API는 손 잠금 본문에 `days`(1~3650)와 `until`(유닉스 초) 가운데 정확히 하나가 없으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 둘 다 있거나 둘 다 없다

- **WHEN** `{}`나 `{"days": 3, "until": <뒤의 시각>}`을 보낸다
- **THEN** 400 `invalid_request`이고 메시지는 `give exactly one of days or until`이다

#### Scenario: 날 수가 범위를 벗어난다

- **WHEN** `{"days": 0}`이나 `{"days": 3651}`을 보낸다
- **THEN** 400 `invalid_request`다

### Requirement: 준비되지 않은 백업은 손으로 잠그지 못한다

API는 `ready`가 아닌 백업의 손 잠금을 409 `backup_not_ready`로 거절해야 한다(SHALL).

#### Scenario: 만드는 중인 백업

- **GIVEN** 백업 `web-2`의 `phase`가 `pending`이다
- **WHEN** `{"days": 1}`로 잠근다
- **THEN** 409 `backup_not_ready`다

### Requirement: 손 잠금은 건 사람과 끝을 남긴다

API는 손 잠금을 걸면 `status.lock_reason`에 `manual by <사용자>`를, 감사 로그의 설명에 `backup lock <백업> until <시각>`을 남겨야 한다(SHALL).

#### Scenario: 관리자가 늘린다

- **GIVEN** 백업 `web-1`이 이미 잠겼다
- **WHEN** 사용자 `admin`이 더 늦은 `until`로 잠근다
- **THEN** `status.lock_reason`은 `manual by admin`이다
- **AND** 감사 설명은 `backup lock web-1 until <새 끝> (was <앞 끝>)`이다

### Requirement: 잠그는 일은 루트의 backup.lock이 있어야 한다

API는 손 잠금과 정책 켜기·늘리기를 루트에서 권한 `backup.lock`이 없는 사용자에게 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 운영자가 손으로 잠근다

- **WHEN** 내장 역할 `operator`인 사용자가 `POST /backups/web-1/actions/lock`을 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 스토리지 설정 권한만 있다

- **GIVEN** 사용자가 루트의 `storage.config`를 가졌고 `backup.lock`은 없다
- **WHEN** 풀의 `backup_lock_days`를 3650으로 늘리거나, `immutability`를 둔 저장소를 만든다
- **THEN** 둘 다 403이다
- **AND** 같은 풀의 `shared`를 이미 있는 값으로 바꾸는 요청은 200이다

#### Scenario: 폴더에서 물려받은 권한

- **GIVEN** 사용자가 백업이 든 폴더에서만 `backup.lock`을 가졌다
- **WHEN** 그 폴더의 백업을 손으로 잠근다
- **THEN** 403 `forbidden`이다

### Requirement: 잠금 정책은 켜고 늘리기만 한다

API는 저장소의 `immutability`를 1일 이상의 더 짧은 날 수로 줄이거나 끄는 바꾸기와 풀의 `backup_lock_days`를 줄이거나 끄는 바꾸기를 409 `lock_policy_decrease`로 거절하고, 정책을 적지 않은 바꾸기에서는 정책을 그대로 두어야 한다(SHALL).

#### Scenario: 풀 정책을 줄이거나 끈다

- **GIVEN** 풀 `bk`의 `backup_lock_days`가 7이다
- **WHEN** `PATCH /storage-pools/bk`에 `{"backup_lock_days": 6}`이나 `{"backup_lock_days": null}`을 보낸다
- **THEN** 409 `lock_policy_decrease`이고 메시지는 `storage pool "bk": the backup lock policy cannot be`로 시작한다

#### Scenario: 저장소 정책을 줄이거나 끈다

- **GIVEN** 저장소 `st`의 정책이 30일이다
- **WHEN** `PATCH /backup-stores/st`에 `{"immutability": {"days": 29}}`나 `{"immutability": null}`을 보낸다
- **THEN** 409 `lock_policy_decrease`다

#### Scenario: 늘리거나 다른 칸을 바꾼다

- **WHEN** 풀의 정책을 9로 늘린 뒤 다른 칸만 바꾼다
- **THEN** 둘 다 200이고 `backup_lock_days`는 9로 남는다

#### Scenario: 범위를 벗어난 날 수

- **WHEN** 저장소 정책을 3651일로 늘리거나 0일로 바꾸거나, 0일로 새 저장소를 만든다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: 풀의 범위를 벗어난 날 수

- **GIVEN** 풀 `bk`의 `backup_lock_days`가 7이다
- **WHEN** 관리자가 3651로 바꾸고, 이어 0으로 바꾼다
- **THEN** 앞의 것은 400 `invalid_request`, 뒤의 것은 줄이기로 보아 409 `lock_policy_decrease`다

#### Scenario: 백업이 없는 대상

- **GIVEN** 정책이 30일이고 백업이 하나도 없는 저장소 `st`와, 정책이 7일이고 백업도 저장소도 볼륨도 없는 풀 `bk`가 있다
- **WHEN** 둘을 지운 뒤 같은 이름으로 정책 없이 다시 만든다
- **THEN** 정책은 지우기를 막지 않고, 새 저장소와 새 풀에는 정책이 없다

### Requirement: 정책을 켜면 이미 있는 백업도 곧바로 잠긴다

API는 정책의 잠금을 저장하지 않고 읽을 때마다 세어, 정책을 켜거나 늘린 때부터 그 대상에 이미 있던 백업에도 적용해야 한다(SHALL).

#### Scenario: 저장소에 정책을 켠다

- **GIVEN** 정책이 없는 저장소 `st`에 방금 만든 `ready` 백업 `web-1`이 있고 `status.lock`이 없다
- **WHEN** `st`의 정책을 30일로 켠다
- **THEN** `web-1`의 `status.lock.source`가 `policy`가 되고 지우기는 409 `backup_locked`이며, 메시지에 `backup store "st" keeps its backups for 30 days`가 들어 있다

### Requirement: 선언형 적용은 정책 줄이기를 계획에서 막는다

선언형 계획은 `StoragePool`의 `backup_lock_days`나 `BackupStore`의 `immutability`를 줄이거나 끄는 단계를 문제 코드 `lock_policy_decrease`로 막아야 한다(SHALL).

#### Scenario: 적용 묶음에서 정책을 줄이거나 뺀다

- **GIVEN** 적용 묶음 `locks`가 풀 정책 7일과 저장소 정책 30일을 적용했다
- **WHEN** 같은 묶음에서 6일과 29일로 적거나 두 칸을 빼고 `POST /apply?dry_run=true`를 부른다
- **THEN** 200이고 두 단계의 `action`은 `blocked`, `problems[0].code`는 `lock_policy_decrease`다

#### Scenario: 늘린다

- **WHEN** 8일과 31일로 적용한다
- **THEN** Task가 성공하고 정책이 8일과 31일이 된다

#### Scenario: 설정 이력에서 더 짧던 때로 되돌린다

- **GIVEN** 저장소 `st`의 정책을 30일에서 60일로 늘렸다
- **WHEN** 설정 이력에서 30일이던 때로 `st`를 되돌린다
- **THEN** 같은 계획을 지나 그 단계가 `lock_policy_decrease`로 막히고 정책은 60일이다

#### Scenario: Terraform 계획

- **WHEN** Terraform에서 `orbivisor_backup_store`의 `immutability`를 줄여 계획한다
- **THEN** 계획이 `immutability` 칸의 오류로 끝나고 요약에 `lock_policy_decrease`가 있다

#### Scenario: 잠금 권한 없이 적용한다

- **GIVEN** 사용자가 루트의 `storage.config`를 가졌고 `backup.lock`은 없다
- **WHEN** 저장소 정책을 30일에서 45일로 늘리는 매니페스트를 적용한다
- **THEN** 그 단계는 API와 같은 403 `forbidden`으로 실패하고 정책은 30일로 남는다

### Requirement: 모든 노드가 기능을 알릴 때만 새 잠금을 받는다

API는 `backup-locks`를 알리지 않은 노드가 하나라도 있으면 손 잠금과 정책 켜기·늘리기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 한 노드가 `backup-locks`를 알리지 않는다
- **WHEN** 관리자가 백업을 손으로 잠그거나, 풀의 정책을 켜거나, 정책을 둔 풀을 만든다
- **THEN** 모두 409 `cluster_upgrading`이다

#### Scenario: 이미 걸린 잠금

- **GIVEN** 정책으로 잠긴 백업이 있고, 그 뒤 `backup-locks`를 알리지 않는 노드가 생겼다
- **WHEN** 기능을 아는 노드에 그 백업의 지우기를 보낸다
- **THEN** 409 `backup_locked`다

### Requirement: 응답은 셈한 잠금을 보인다

API는 백업의 조회·목록·손 잠금 응답과 백업이 생기거나 바뀐 watch 이벤트에 셈한 잠금을 `status.lock`(`until`·`source`와 까닭이 적힌 손·자동 잠금이면 `reason`)으로 넣고, 잠금이 끝났어도 보이며, Raft에는 쓰지 않아야 한다(SHALL).

#### Scenario: 조회와 목록

- **GIVEN** 정책 30일의 풀에 하루 앞에 만든 백업과 31일 앞에 만든 백업이 있다
- **WHEN** `GET /backups/{key}`와 `GET /backups`를 부른다
- **THEN** 첫 백업의 `status.lock`은 `{"until": <만든 때 + 30일>, "source": "policy"}`다
- **AND** 둘째 백업에도 이미 지난 `until`이 담긴 `status.lock`이 있다

#### Scenario: watch 이벤트

- **GIVEN** 정책 7일의 풀이 있고 구독자가 `GET /watch?kinds=backup`을 열었다
- **WHEN** 그 풀에 `ready` 백업이 생긴다
- **THEN** 이벤트의 `resource.status.lock`은 `{"until": <만든 때 + 7일>, "source": "policy"}`다

### Requirement: 백업 Task는 걸린 잠금을 지우지 않는다

백업을 만드는 Task는 상태를 새로 쓸 때 지금 저장된 `locked_until`이 더 늦으면 그것과 `lock_reason`을 이어 써야 한다(SHALL).

#### Scenario: 만드는 동안 잠금이 걸려 있다

- **GIVEN** 만드는 중인 백업의 상태에 `locked_until`과 `lock_reason`이 있다
- **WHEN** Task가 백업을 `ready`로 쓴다
- **THEN** 두 값이 그대로 남는다(풀 백업과 저장소 백업 모두)

### Requirement: CLI는 되돌릴 수 없는 잠금에 이름 확인을 받는다

CLI는 `backup lock`과, `pool set`·`backup-store create`·`backup-store set`의 정책 켜기·늘리기에서 `--confirm`이 명령에 적은 대상(이름이나 id)과 글자 그대로 같지 않으면 바꾸는 요청을 보내지 않아야 한다(SHALL).

#### Scenario: 손 잠금

- **WHEN** `orbivisorctl backup lock b1 --days 30 --confirm b1`을 실행한다
- **THEN** `POST /backups/b1/actions/lock`에 `{"days": 30}`을 보내고 `backup b1 is locked until … (manual by admin); nobody can delete it or shorten the lock before then`을 출력한다

#### Scenario: 확인이 없거나 다르다

- **WHEN** `--confirm` 없이 실행하거나, `--confirm b2`로 실행하거나, `--days`와 `--until`을 함께 준다
- **THEN** 요청을 보내지 않고 오류로 끝난다

#### Scenario: 풀 정책을 늘린다

- **GIVEN** 풀 `bk`의 정책이 7일이다
- **WHEN** `orbivisorctl pool set bk --backup-lock-days 30`을 `--confirm` 없이 실행한다
- **THEN** 줄이거나 끌 수 없다는 말과 `pass --confirm bk`로 끝나는 오류를 내고 바꾸지 않는다

#### Scenario: 대상을 id로 적는다

- **WHEN** `backup lock <백업 id> --days 30`에 `--confirm`으로 백업의 이름을 준다
- **THEN** 요청을 보내지 않고 오류로 끝난다. `--confirm`에 같은 id를 주면 보낸다

### Requirement: CLI 목록과 웹은 지금 걸린 잠금만 잠긴 것으로 보인다

CLI의 `backup list`와 웹 화면은 `status.lock.until`이 지금보다 뒤인 백업만 잠긴 것으로 보이고, 끝난 잠금은 잠기지 않은 것으로 보여야 한다(SHALL).

#### Scenario: LOCKED 열

- **GIVEN** 백업의 `status.lock.until`이 1796353200(2026-12-04 UTC)이다
- **WHEN** 그 앞과 그 시각에 `orbivisorctl backup list`를 실행한다
- **THEN** `LOCKED` 열은 앞에서는 끝나는 날의 UTC 날짜 `2026-12-04`, 그 시각에는 `-`다
- **AND** `status.lock`이 없는 백업도 `-`다

#### Scenario: 웹의 자물쇠와 거르기

- **GIVEN** 저장소 정책 30일로 잠긴 `web-1`과 잠금이 하루 앞에 끝난 `web-0`이 있다
- **WHEN** 백업 화면을 열고 "잠금·의심" 거르기에서 "잠긴 것"을 고른다
- **THEN** `web-1`의 이름 옆에만 끝과 까닭이 담긴 자물쇠가 있고, 거른 표에는 `web-1`만 남는다

#### Scenario: 웹 상세 서랍의 끝난 잠금과 준비되지 않은 백업

- **WHEN** `backup.lock`이 있는 사용자가 잠금이 끝난 백업과 `ready`가 아닌 백업의 상세 서랍을 연다
- **THEN** 앞의 것은 잠금이 끝난 때와 함께 잠기지 않음으로 보이고 잠그는 단추가 있다
- **AND** 뒤의 것은 다 만든 백업만 잠글 수 있다고 알리고 잠그는 단추가 없다

### Requirement: 웹은 잠긴 백업의 지우기를 끄고 더 긴 잠금만 보낸다

웹 화면은 잠긴 백업의 지우기를 끄고 언제까지 왜 잠겼는지 보이며, 손 잠금은 지금 잠금보다 뒤이고 백업 이름을 그대로 친 때만 보내야 한다(SHALL).

#### Scenario: 잠긴 백업의 메뉴

- **WHEN** 저장소 정책 30일로 잠긴 백업의 ⋯ 메뉴를 연다
- **THEN** 지우기가 꺼져 있고 잠금의 끝과 까닭이 보인다

#### Scenario: 잠금을 늘린다

- **GIVEN** 29일 넘게 남은 잠금이 있고 사용자에게 `backup.lock`이 있다
- **WHEN** 상세 서랍의 "잠금 늘리기"에서 20일을 넣은 뒤 60일로 바꾸고 백업 이름을 친다
- **THEN** 20일에서는 단추가 꺼져 있고, 60일에서는 `{"days": 60}`을 보낸다

#### Scenario: 권한이 없다

- **WHEN** `operator`가 백업의 상세 서랍을 연다
- **THEN** 잠그는 단추가 없다

### Requirement: 웹은 정책을 켜거나 늘리기 전에 잠길 백업을 보이고 이름을 받는다

웹 화면은 저장소나 풀의 정책을 켜거나 늘릴 때 곧바로 잠길 `ready` 백업의 수와 가장 늦은 끝을 보이고, 대상 이름을 그대로 친 때만 요청을 보내야 한다(SHALL).

#### Scenario: 풀 정책을 늘린다

- **GIVEN** 풀 `bk`의 정책이 30일이고, 이 풀에 10일 앞과 90일 앞에 만든 풀 백업이 하나씩 있다
- **WHEN** 정책에 60을 넣고 저장한다
- **THEN** 백업 1개가 곧바로 잠긴다는 말과 그 끝을 보이고, `bk`를 치기 전에는 단추가 꺼져 있다
- **AND** `bk`를 치고 확인하면 `{"backup_lock_days": 60}`을 보낸다

#### Scenario: 정책을 둔 새 저장소

- **WHEN** 저장소 `st`를 정책 30일로 만든다
- **THEN** 곧바로 잠길 백업이 없다고 보이고, `st`를 치고 확인한 뒤에만 만들기 요청을 보낸다

#### Scenario: 줄이거나 비우거나 범위를 벗어난다

- **GIVEN** 정책이 30일인 저장소나 풀이 있다
- **WHEN** 정책에 20을 넣거나, 칸을 비우거나, 3651을 넣는다
- **THEN** 까닭을 보이고 요청을 보내지 않는다

#### Scenario: 1년 이상

- **WHEN** 정책을 3650일로 켠다
- **THEN** 확인 창이 약 10년이라는 햇수를 함께 보인다(365일부터 보인다)

#### Scenario: 정책을 바꿀 수 없다

- **WHEN** 루트의 `backup.lock`이 없는 사용자가 저장소의 설정이나 풀의 설정을 연다
- **THEN** 저장소에는 정책 칸이, 풀에는 정책을 바꾸는 단추가 없다
- **AND** 읽기 전용으로 붙인 저장소의 설정에는 `backup.lock`이 있어도 정책 칸이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 실제 잠금은 정책과 손·자동 잠금 가운데 늦은 것이다 | `crates/orbivisor-types/src/backup_lock.rs::effective_lock` | `crates/orbivisor-types/src/backup_lock.rs::the_later_source_wins` | 시험 |
| 정책은 백업이 든 대상의 것을 따른다 | `crates/orbivisor-api/src/backup_locks.rs::Policies` | `crates/orbivisor-api/src/backup_locks.rs::policies_follow_the_target_and_explain_themselves` | 시험 |
| 정책 잠금은 만든 때부터 세고 받은 사본은 받은 때부터 센다 | `crates/orbivisor-types/src/backup_lock.rs::effective_lock`, `crates/orbivisor-api/src/tasks/backup_store.rs::convert`, `crates/orbivisor-api/src/tasks/backup_store.rs::copy` | `crates/orbivisor-types/src/backup_lock.rs::policy_locks_ready_backups_from_created_at`, `crates/orbivisor-types/src/backup_lock.rs::received_copies_are_locked_from_when_they_arrived` | 시험 |
| 준비된 백업만 잠긴다 | `crates/orbivisor-types/src/backup_lock.rs::effective_lock` | `crates/orbivisor-types/src/backup_lock.rs::only_ready_backups_lock` | 시험 |
| 잠긴 백업은 관리자도 지우지 못한다 | `crates/orbivisor-api/src/backups.rs::delete_backup`, `crates/orbivisor-api/src/backup_locks.rs::check_not_locked` | `crates/orbivisor-api/tests/backup_locks.rs::policy_locks_refuse_deletes_until_they_expire` | 시험 |
| 지우기 Task도 시작할 때 잠금을 다시 본다 | `crates/orbivisor-api/src/tasks/backup.rs::delete` | — | 코드 |
| 잠긴 증분 백업은 부모 체인을 지킨다 | `crates/orbivisor-api/src/backups.rs::check_not_parent`, `crates/orbivisor-api/src/backups.rs::parent_in_use` | `crates/orbivisor-api/tests/backup_locks.rs::a_locked_child_keeps_its_chain` | 시험 |
| 받는 클러스터의 잠금이 원격 사본을 지킨다 | `crates/orbivisor-api/src/backups.rs::delete_backup`, `crates/orbivisor-api/src/tasks/replicate.rs::delete_copy` | `crates/orbivisor-api/tests/backup_replicate.rs::a_locked_copy_on_the_remote_outlives_its_source` | 시험 |
| 손 잠금은 늘리기만 한다 | `crates/orbivisor-api/src/backup_locks.rs::lock_backup`, `crates/orbivisor-types/src/backup_lock.rs::extend` | `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_only_extend_and_need_an_admin`, `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_cannot_undercut_the_policy`, `crates/orbivisor-types/src/backup_lock.rs::extend_only_moves_forward_within_the_limit` | 시험 |
| 손 잠금 요청은 날 수와 끝 시각 가운데 하나만 받는다 | `crates/orbivisor-types/src/backup_lock.rs::LockRequest` | `crates/orbivisor-types/src/backup_lock.rs::lock_requests_take_exactly_one`, `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_only_extend_and_need_an_admin` | 시험 |
| 준비되지 않은 백업은 손으로 잠그지 못한다 | `crates/orbivisor-api/src/backup_locks.rs::lock_backup` | `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_only_extend_and_need_an_admin` | 시험 |
| 손 잠금은 건 사람과 끝을 남긴다 | `crates/orbivisor-api/src/backup_locks.rs::lock_backup`, `crates/orbivisor-types/src/backup_lock.rs::manual_reason` | `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_only_extend_and_need_an_admin` | 시험 |
| 잠그는 일은 루트의 backup.lock이 있어야 한다 | `crates/orbivisor-api/src/backup_locks.rs::check_policy`, `crates/orbivisor-api/src/authz_routes.rs` | `crates/orbivisor-api/tests/backup_locks.rs::manual_locks_only_extend_and_need_an_admin`, `crates/orbivisor-api/tests/backup_locks.rs::pool_policies_only_grow` | 시험 |
| 잠금 정책은 켜고 늘리기만 한다 | `crates/orbivisor-types/src/backup_lock.rs::check_policy_change`, `crates/orbivisor-api/src/resources.rs::patch_pool`, `crates/orbivisor-api/src/backup_stores.rs::patch_store`, `crates/orbivisor-api/src/backup_stores.rs::delete_store`, `crates/orbivisor-api/src/resources.rs::delete_pool` | `crates/orbivisor-api/tests/backup_locks.rs::pool_policies_only_grow`, `crates/orbivisor-api/tests/backup_locks.rs::store_policies_only_grow_and_lock_existing_backups` | 시험 |
| 정책을 켜면 이미 있는 백업도 곧바로 잠긴다 | `crates/orbivisor-api/src/backup_locks.rs::Policies` | `crates/orbivisor-api/tests/backup_locks.rs::store_policies_only_grow_and_lock_existing_backups` | 시험 |
| 선언형 적용은 정책 줄이기를 계획에서 막는다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::lock_policy_problem`, `crates/orbivisor-api/src/history.rs::restore_one` | `crates/orbivisor-api/tests/backup_locks.rs::declarative_policies_only_grow`, `terraform/internal/resources/plan_test.go::TestLockPolicyDecreaseIsAPlanErrorOnTheAttribute` | 시험 |
| 모든 노드가 기능을 알릴 때만 새 잠금을 받는다 | `crates/orbivisor-api/src/backup_locks.rs::check_policy`, `crates/orbivisor-api/src/backup_locks.rs::lock_backup` | `crates/orbivisor-api/tests/backup_locks.rs::locks_wait_for_every_node` | 시험 |
| 응답은 셈한 잠금을 보인다 | `crates/orbivisor-api/src/backup_locks.rs::BackupStatusView`, `crates/orbivisor-api/src/backup_locks.rs::lock_json` | `crates/orbivisor-api/tests/backup_locks.rs::policy_locks_refuse_deletes_until_they_expire`, `crates/orbivisor-api/tests/backup_locks.rs::watch_events_carry_the_lock` | 시험 |
| 백업 Task는 걸린 잠금을 지우지 않는다 | `crates/orbivisor-api/src/backup_locks.rs::kept`, `crates/orbivisor-api/src/backup_locks.rs::keep_lock` | `crates/orbivisor-api/tests/backup_tasks.rs::a_lock_set_while_backing_up_is_kept`, `crates/orbivisor-api/tests/backup_store_tasks.rs::a_lock_set_while_backing_up_is_kept` | 시험 |
| CLI는 되돌릴 수 없는 잠금에 이름 확인을 받는다 | `crates/orbivisorctl/src/backup_store.rs::backup_lock`, `crates/orbivisorctl/src/backup_store.rs::confirm_policy` | `crates/orbivisorctl/src/cli.rs::backup_lock_needs_the_name_and_sends_days_or_until`, `crates/orbivisorctl/src/backup_store.rs::raising_a_lock_policy_needs_the_name` | 시험 |
| CLI 목록과 웹은 지금 걸린 잠금만 잠긴 것으로 보인다 | `crates/orbivisorctl/src/backup_store.rs::lock_cell`, `web/src/backups/locks.ts::activeLock`, `web/src/backups/BackupGuard.tsx::LockBadge`, `web/src/backups/BackupSheet.tsx` | `crates/orbivisorctl/src/cli.rs::backup_rows_show_locks_and_suspicion`, `web/src/backups/guard.test.tsx` | 시험 |
| 웹은 잠긴 백업의 지우기를 끄고 더 긴 잠금만 보낸다 | `web/src/backups/BackupTable.tsx`, `web/src/backups/BackupGuard.tsx::LockDialog`, `web/src/backups/locks.ts::lockUntil` | `web/src/backups/guard.test.tsx` | 시험 |
| 웹은 정책을 켜거나 늘리기 전에 잠길 백업을 보이고 이름을 받는다 | `web/src/backups/BackupGuard.tsx::PolicyConfirmDialog`, `web/src/backups/locks.ts::policyImpact`, `web/src/backups/locks.ts::policyDaysError`, `web/src/storage/PoolSheet.tsx::PoolLockDialog`, `web/src/backupStores/StoreSheet.tsx::SettingsDialog`, `web/src/storage/create/StoreCreate.tsx` | `web/src/storage/PoolsPage.test.tsx`, `web/src/backupStores/protection.test.tsx`, `web/src/backups/locks.test.ts` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-30-ransomware-resilient-backup-design.md` 3절과 계획 78이 정책·손 잠금·자동 잠금, 기능 `backup-locks`, 권한 `backup.lock`을 만들었다.
  계획 78의 리뷰 1이 정책 켜기·늘리기에 루트 `backup.lock`과 이름 확인을, 잠긴 백업을 `failed`로 바꾸지 않는 규칙을, 받은 사본을 받은 때부터 세는 것을 더했다.
- **실기 확인**: 계획 78의 완료 기준은 실험실에서 정책으로 지우기를 거절한 것을, 실험실 기록은 자동으로 14일 잠긴 백업의 지우기와 `force` 지우기가 409인 것과 정책 끄기가
  409 `lock_policy_decrease`인 것을 적었다. 정책만으로 잠긴 백업의 `force` 지우기를 해 보았는지는 기록에서 가려지지 않는다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 잠금 정책 — CLI는 정책을 켜거나 늘릴 때 `--confirm <대상 이름>`이 있어야 한다 — `pool create --backup-lock-days`는 확인을 받지 않고 `--confirm` 칸도 없다
    (`crates/orbivisorctl/src/cli.rs::pool_create_body`). 같은 절의 명령 예도 확인 없이 만든다.
  - `docs/guide/backup.md` 손 잠금과 저장소 권한 표 — 권한 `backup.lock`은 내장 admin만 가진다 — `backup.lock`을 담은 사용자 역할을 루트에 준 사용자도 잠글 수 있다
    (`crates/orbivisor-api/src/authz/mod.rs::require_root`는 역할이 아니라 루트의 권한을 본다).
  - `docs/guide/backup.md` DR 사본 지키기 — 받는 쪽 정책은 받기를 마친 시각부터 센다 — 저장소 사본은 그렇지만, 풀 사본은 마지막 파일을 받은 시각이다
    (`crates/orbivisor-api/src/backup_receive.rs::record_file`, `crates/orbivisor-api/src/backup_receive.rs::complete_backup`).
  - 설계 3.1절 — 잠금은 늘 `created_at + 날 수`다 — 받은 사본은 받은 때가 더 늦으면 그때부터 센다(계획 78이 바뀐 것을 적었다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 정책 잠금은 만든 때부터 세고 받은 사본은 받은 때부터 센다: "저장소로 옮기거나 복사한 옛 백업".
  - 정책은 백업이 든 대상의 것을 따른다: "백업 풀 안에 둔 저장소"(시험은 저장소에 정책이 있을 때 풀의 정책을 쓰지 않는 것만 본다).
  - 잠긴 백업은 관리자도 지우지 못한다: "파일 복원 세션이 열린 잠긴 백업", "노드의 시계가 서로 다르다".
  - 손 잠금은 늘리기만 한다: "푼다"(경로 표와 CLI 명령 목록에서 찾지 못했다), "자동 잠금을 손으로 늘린다", "잠그는 동안 백업 기록이 계속 바뀐다". "지금 끝과 같은 시각"은 셈 함수의 시험만 있다.
  - 잠금 정책은 켜고 늘리기만 한다: 저장소 정책을 0일로 바꾸는 것, "풀의 범위를 벗어난 날 수", "백업이 없는 대상".
  - 선언형 적용은 정책 줄이기를 계획에서 막는다: "설정 이력에서 더 짧던 때로 되돌린다", "잠금 권한 없이 적용한다". "Terraform 계획"의 시험은 서버의 문제를 칸의 오류로 옮기는 것만 본다.
  - CLI 목록과 웹은 지금 걸린 잠금만 잠긴 것으로 보인다: "웹 상세 서랍의 끝난 잠금과 준비되지 않은 백업".
  - 웹은 정책을 켜거나 늘리기 전에 잠길 백업을 보이고 이름을 받는다: "1년 이상"의 확인 창(햇수 함수만 시험이 있다), 읽기 전용 저장소의 설정, 3651일.
  - 손 잠금은 건 사람과 끝을 남긴다: 감사 설명의 `(was …)`.
  - CLI는 되돌릴 수 없는 잠금에 이름 확인을 받는다: "대상을 id로 적는다"(이름이 다른 `--confirm`을 거절하는 것만 시험이 있다).
- **확인하지 못한 것**(동작은 코드에서 확인했고, 시험이 정말 없는지를 시험 전체에서 확인하지 못했다):
  - 잠그는 일은 루트의 backup.lock이 있어야 한다: "폴더에서 물려받은 권한". API 시험에서 `"backup.lock"`을 적은 곳은 기능 시험의 역할 만들기 하나만 찾았다.
  - 모든 노드가 기능을 알릴 때만 새 잠금을 받는다: "이미 걸린 잠금". `crates/orbivisor-api/tests/backup_locks.rs`에는 없다.
  - CLI는 되돌릴 수 없는 잠금에 이름 확인을 받는다: "풀 정책을 늘린다". 확인 함수와 요청 본문의 시험은 있고, 명령 전체를 도는 시험은 찾지 못했다.
- **시계**: 정책 잠금의 시작 `created_at`은 백업을 만든 노드의 시계이고 받은 사본은 보낸 쪽의 값이라, 시작이 이르게 적히면 그만큼 일찍 끝난다. 잠금이 끝났는지는 요청을 받은 노드(API), 지우기 Task를 맡은 노드, 보존을 도는 리더가 저마다 자기 시계로 본다. 끝난 적이 있다는 것을 적어 두지 않으므로 시계를 뒤로 돌리면 같은 백업이
  다시 잠긴 것으로 보인다. 시계가 앞선 노드에서 일찍 풀리는 것과 시계 조작을 막지 않는 것은 안내서("위협 모형", "랜섬웨어 대비의 한계")와 설계 0절이 한계로 밝힌 것이다.
- **다루지 않는 것**:
  - 백업의 만들기·지우기 Task — `backups`, 증분 체인의 규칙 — `incremental-backups`, 증분의 부모를 지우지 못하는 규칙(409 `backup_in_use`) — `backups`(여기에는 잠긴 증분일 때만 적었다), 보존이 잠긴 백업을 건너뛰고 `last_run.kept_locked`에 세는 것 — `backup-jobs`
  - 저장소 만들기·바꾸기·지우기와 `immutability` 밖의 칸, 백업이 남은 저장소를 지우지 못하는 규칙 — `backup-stores`
  - 풀의 다른 칸, 백업 풀이 아니면 `backup_lock_days`를 받지 않는 것, 백업이 남은 풀을 지우지 못하는 규칙 — `storage-pools`
  - 가비지 수집·검증·격리 — `backup-store-upkeep`, 시점 되돌리기(루트 `backup.lock`을 요구한다)와 넘겨받기·훑기, 저장소에서 사라진 잠긴 백업을 `ready`로 두고 `status.error`만 적는 것 — `backup-store-dr`
  - 자동 잠금을 거는 조건과 기간, 오탐 표시(루트 `backup.lock`) — `backup-suspicion`
  - 백업의 복제·옮기기·복사와 사본 받기, 잠겨서 지우지 못한 원격 사본을 원본의 지우기 Task가 경고로 남기는 것 — `backup-copies`, 원격 등록과 토큰 — `remotes`·`remote-proxy`
  - `backup.lock`을 담은 역할을 기능을 모르는 노드가 있을 때 409로 거절하는 것과 역할·권한의 계산 — `permissions`·`effective-permissions`, watch의 구독과 거르기 — `watch-stream`, 선언형 적용의 차례 — `declarative-apply`
- **대장에 이미 있는 것**(여기에 다시 적지 않는다): 자동 잠금이 고르는 백업·감사·멈춘 노드 `Q-958`·`Q-959`·`Q-960`·`Q-962`·`Q-963`, 지우기 Task의 다시 확인이 보지 않는 것 `Q-978`, 잠긴 백업의 청크도 지우거나
  옮길 수 있는 가비지 수집과 검증 `Q-981`·`Q-982`·`Q-987`·`Q-991`·`Q-997`, 넘겨받힌 저장소를 옛 주인이 지우는 것 `Q-999`와 그 저장소의 잠긴 기록을 치우지 못하는 것 `Q-1007`, KMIP 공급자를 지워 백업을 열 수 없게 되는 것 `Q-150`.
- **남은 의문**:
  - 결함 의심: 지우는 중인 백업을 손으로 잠글 수 있다. 지금 동작 — 지우기 Task는 시작할 때만 잠금을 보고, 손 잠금은 도는 지우기 Task를 보지 않는다. Task가 시작한 뒤 기록을 지울 때까지(원격 사본이 체인에 쓰이면
    사본마다 60초까지 기다린다) 온 손 잠금은 200을 받지만 백업은 지워진다. 그 사이의 자동 잠금과 정책 켜기도 같다. 의심하는 까닭 — 복원·복제·파일 복원은 지우는 중인 백업을 409 `backup_busy`로 거절하고, CLI의 출력은 끝까지 누구도 지우지 못한다고 말한다. 앵커 —
    `crates/orbivisor-api/src/backup_locks.rs::lock_backup`, `crates/orbivisor-api/src/tasks/backup.rs::delete`, `crates/orbivisorctl/src/backup_store.rs::backup_lock`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 받은 풀 사본을 저장소로 옮기면 받은 때를 잃는다. 지금 동작 — 옮긴 백업은 `spec.origin`과 `created_at`을 물려받고 `received_at`은 비어, 저장소 정책을 받은 때가 아니라 원래 만든 때부터 센다. 정책 날 수보다
    오래된 사본이면 옮긴 백업은 처음부터 잠기지 않는다. 받은 저장소 사본을 다른 저장소로 복사해도 `spec.origin`과 `received_at`이 비어 같다(`crates/orbivisor-api/src/tasks/backup_store.rs::copy`, 대장 `Q-1040`). 의심하는 까닭 — `docs/guide/backup.md` 잠금 정책은 원격에서 받은 사본을 받은 때부터 세어 늦게 복제한 옛 백업도 잠근다고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup_store.rs::convert`, `crates/orbivisor-types/src/backup_lock.rs::effective_lock`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(표시만): 웹이 받은 사본의 정책 날 수를 틀리게 보인다. 지금 동작 — 까닭의 날 수를 잠금 끝 − `created_at`으로 셈해, 정책이 30일이고 만든 때부터 40일 뒤에 받은 사본은 정책 70일로 보인다. 끝 시각은 맞다.
    의심하는 까닭 — 같은 파일의 `policyImpact`는 받은 때부터 센다. 앵커 — `web/src/backups/locks.ts::policyDays`, `web/src/backups/BackupGuard.tsx::useLockWhy`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 읽기 전용으로 붙인 저장소의 백업에 건 잠금은 주인 클러스터의 지우기를 막지 못한다. 지금 동작 — 손 잠금과 정책은 저장소가 읽기 전용인지 보지 않고 받는데, 주인은 자기 기록의 잠금만 본다. 주인이 지우면
    스냅샷은 없어지고 이쪽 기록만 잠긴 `ready`로 남는다. 의심하는 까닭 — 잠금의 문구는 누구도 지우지 못한다고 하고, 안내서의 읽기 전용 붙이기는 이 한계를 적지 않았다. 웹은 읽기 전용 저장소의 정책을 주인이 정한다며
    정책 칸을 숨기지만 손 잠금은 받는다. 주인이 다른 클러스터의 쓰임을 모르는 것은 `Q-996`과 같은 뿌리다. 앵커 — `crates/orbivisor-api/src/backup_locks.rs::lock_backup`,
    `crates/orbivisor-api/src/backup_stores.rs::patch_store`. 코드로만 확인, 재현하지 않음.
  - 의문: 상태 백업에서 되살린 클러스터는 잠금과 정책이 상태 백업 때의 값으로 돌아간다. 그 뒤에 걸거나 늘린 손·자동 잠금과 정책은 없어지고, 복구 보류를 푼 뒤의 지우기와 보존은 옛 값으로 본다. `docs/guide/patching.md`와
    계획 143의 설계는 되살린 상태가 최대 하루 옛것이라고 받아들이지만 VM의 자리만 말하고 잠금은 말하지 않는다. 잠금이 노드 루트를 막지 못한다는 것은 안내서의 위협 모형이 밝혔다(같은 되살리기의 의문 `Q-1014`). 앵커 —
    `crates/orbivisor-cluster/src/restore.rs::restore_fresh`. 코드로만 확인.
  - 의문: 읽기 전용으로 붙여 훑거나 넘겨받은 저장소의 백업에는 옛 주인 클러스터의 정책과 손·자동 잠금이 오지 않는다. 잠금은 Raft에만 있고 저장소에는 쓰지 않는다. 설계 3.2절은 "넘겨받은 클러스터는
    정책을 그대로 받는다(스펙에 있음)"고 하는데, 넘겨받는 쪽 저장소 리소스의 정책을 말한 것인지 옛 주인의 정책을 말한 것인지 문서로 가리지 못했다
    (`crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`, `crates/orbivisor-api/src/backup_stores.rs::take_over`). 코드로만 확인.
  - 의문: 노드를 클러스터에서 지우거나 노드가 스스로 떠날 때(`cluster leave`) 그 노드의 로컬 백업 풀에 잠긴 백업이 있는지 보지 않고 알리지도 않는다. 기록은 잠긴 채 남지만 파일은 떠난 노드에만 있다. 떠나기는 투표 자리·OVN·
    그 노드의 VM만 본다. 안내서는 공유가 아닌 풀의 백업이 그 노드에 묶인다는 것을 한계로 적었고, 떠날 때 어떻게 되는지는 적지 않았다
    (`crates/orbivisor-api/src/cluster.rs::delete_node`, `crates/orbivisord/src/member.rs::leave`). 노드 제거의 주인은 `cluster-membership`이다(대장 `Q-1045`). 코드로만 확인.
  - 의문: 정책을 켜거나 늘려도 백업의 watch 이벤트는 나가지 않아, 구독자가 가진 `status.lock`은 그 백업이 바뀌거나 다시 읽을 때까지 옛 값이다. 지우기는 서버가 막는다
    (`crates/orbivisor-api/src/watch.rs`). 코드로만 확인.
  - 의문(낮음): 선언형 계획은 정책 켜기·늘리기에 드는 루트 `backup.lock`과 기능 `backup-locks`의 부족을 미리 알리지 않아, 적용하는 도중에 그 단계가 403이나 409로 실패한다. 의도인지 적은 곳을 찾지 못했다
    (`crates/orbivisor-api/src/declarative/kinds/storage_pool.rs`, `crates/orbivisor-api/src/declarative/kinds/backup_store.rs`). 코드로만 확인.
  - 의문(낮음): 되돌릴 수 없는 정책 켜기·늘리기의 날 수가 감사 설명에 남지 않는다. 손 잠금은 앞뒤의 끝을 남긴다. 저장소와 풀의 스펙은 설정 이력의 대상이라 날 수를 거기서 볼 수 있을 것으로 보이나 따라가지 않았다
    (`crates/orbivisor-api/src/backup_stores.rs::patch_store`, `crates/orbivisor-api/src/resources.rs::patch_pool`). 코드로만 확인.
