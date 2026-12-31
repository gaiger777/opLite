# state-backup

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 143, 171, 172, 174, 194 · 안내서 `docs/guide/backup.md#클러스터-상태-백업`

## Purpose

클러스터 상태 백업은 조인 토큰을 제외한 클러스터 설정(VM 정의, 네트워크, 사용자, CA, 저장소 키 — Raft 상태)를 전용 키로 봉인한 파일로 백업 저장소에
정해진 시각마다 써 둔다. 투표 멤버를 모두 잃은 관리자는 이 파일과 복구 키로 노드 하나에서 클러스터를 되살린다(`cluster-restore`).

## Requirements

### Requirement: 상태 백업 API는 루트의 `cluster.admin`만 부른다

API는 상태 백업의 설정 읽기와 쓰기, 키 만들기, 실행, 파일 목록과 내려받기를 루트의 `cluster.admin`이 없는 사용자에게 모두 403으로 거절해야 한다(SHALL).

#### Scenario: 운영자와 보기 사용자

- **WHEN** 역할이 `operator`나 `viewer`인 사용자가 `GET /cluster/state-backup`, `PUT /cluster/state-backup`, `POST /cluster/state-backup/key`,
  `POST /cluster/state-backup/run`, `GET /cluster/state-backup/files`, `GET /cluster/state-backup/files/{name}`을 부른다
- **THEN** 여섯 모두 403이다(읽기도 막는다)

### Requirement: 설정은 저장소·일정·보관 개수를 검사하고 두지 않은 값은 기본값이다

API는 `PUT /cluster/state-backup`의 저장소가 없는 이름이거나, 시각이 `HH:MM` 꼴이 아니거나, 요일이 겹치거나, 보관 개수가 1–365 밖이면 400으로 거절하고,
설정을 둔 적이 없으면 조회에 매일 `02:30`(UTC)·보관 14개·저장소와 키 없음을 답해야 한다(SHALL).

#### Scenario: 설정을 둔 적이 없다

- **WHEN** 관리자가 `GET /cluster/state-backup`을 부른다
- **THEN** 200이고 `schedule.at`은 `02:30`, `keep`은 14이며 `store`와 `key_fingerprint`는 없다

#### Scenario: 맞지 않는 값

- **WHEN** `store`를 없는 이름 `nope`로, 또는 `keep`을 0이나 366으로, 또는 `schedule.at`을 `25:00`으로 적어 보낸다
- **THEN** 400이고 설정은 바뀌지 않는다

#### Scenario: 키를 설정으로 보낸다

- **WHEN** `PUT` 본문에 `key` 칸을 넣는다
- **THEN** 400이다(키는 `POST /cluster/state-backup/key`로만 만든다)

#### Scenario: CLI에서 일부만 바꾼다

- **GIVEN** 저장된 설정이 저장소 `s3`, `02:30`, 14개다
- **WHEN** `orbivisorctl state-backup set --at 03:00 --day mon`을 실행한다
- **THEN** CLI는 `state-backup get`과 같은 조회로 지금 값을 읽어 `store` `s3`, `at` `03:00`, `days` `["mon"]`, `keep` 14로 `PUT`한다
- **AND** 감사 설명은 `state-backup set store=s3 at=03:00 keep=14`다

### Requirement: 복구 키는 키를 만들 때 한 번만 보인다

API는 `POST /cluster/state-backup/key`를 받으면 새 봉인 키를 만들거나 바꿔 그 복구 키와 지문을 한 번 답하고, 그 뒤 설정 응답과 감사 기록에는 키를
내지 않고 지문(`key_fingerprint`)만 보여야 한다(SHALL).

#### Scenario: 처음 만들기

- **WHEN** 관리자가 키를 만든다
- **THEN** 200이고 답은 `recovery_key`와 `key_fingerprint`다
- **AND** 뒤이은 `GET`과 `PUT`의 답에는 `key` 칸도 복구 키도 없고 `key_fingerprint`는 같은 값이다
- **AND** 감사 설명은 `state-backup key create`와 지문이고 키는 들지 않는다

#### Scenario: 키 바꾸기

- **GIVEN** 키가 이미 있다
- **WHEN** 키를 다시 만든다
- **THEN** 복구 키와 지문이 모두 바뀌고 감사 설명은 `state-backup key rotate`로 시작한다
- **AND** 전에 쓴 파일은 전의 복구 키로만 풀린다

#### Scenario: CLI와 웹

- **WHEN** `orbivisorctl state-backup key`나 웹의 설정 › 클러스터 상태 백업에서 키를 만든다
- **THEN** CLI는 복구 키를 찍고 다시 보이지 않으니 클러스터 밖에 보관하라고 알린다
- **AND** 웹의 창은 복구 키를 복사하고 보관했다고 표시하기 전에는 닫히지 않고, 닫은 뒤에는 화면에 복구 키가 남지 않는다

#### Scenario: 변경 이력과 watch

- **WHEN** 설정이나 키를 바꾼 뒤 리소스의 변경 이력을 찾거나 `GET /watch`에서 종류 `state-backup`을 구독한다
- **THEN** 봉인 키가 든 이 종류는 변경 이력을 남기지 않고, 구독은 400이다

### Requirement: 동시에 온 설정과 키 만들기는 서로를 되돌리지 않는다

API는 상태 백업 설정이나 키를 쓸 때 읽은 리비전을 걸어 그사이 바뀌었으면 다시 읽어 고쳐 쓰고, 10번을 해도 부딪히면 409 `state_backup_busy`로
거절해야 한다(SHALL).

#### Scenario: 설정과 키가 함께 온다

- **WHEN** `keep`을 바꾸는 `PUT`과 `POST /cluster/state-backup/key`가 동시에 온다
- **THEN** 둘 다 200이고 뒤이은 조회의 `keep`은 새 값, `key_fingerprint`는 그 키 만들기가 답한 지문이다

#### Scenario: 계속 바뀐다

- **WHEN** 10번 모두 쓰기 전에 설정이 바뀐다
- **THEN** 409 `state_backup_busy`다

### Requirement: 모든 노드가 `state-backup`을 알릴 때만 쓴다

API는 기능 `state-backup`을 알리지 않은 노드가 하나라도 있으면 상태 백업의 설정 쓰기·키 만들기·실행을 409 `cluster_upgrading`으로 거절하고, 리더는 그동안
일정을 돌리지 않아야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 롤링 업그레이드 중이라 `state-backup`을 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `PUT /cluster/state-backup`이나 `POST /cluster/state-backup/key`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판의 일정

- **GIVEN** 같은 클러스터의 다음 실행 시각이 지났다
- **WHEN** 리더의 회차가 돈다
- **THEN** Task를 만들지 않고 다음 실행 시각도 그대로 둔다

### Requirement: 지금 백업은 키·저장소·쓸 수 있는 노드가 있고 도는 것이 없을 때만 받는다

API는 `POST /cluster/state-backup/run`을 받으면 키, 저장소, 끝나지 않은 상태 백업, 저장소를 쓸 수 있는 온라인 노드를 이 차례로 보아 빠진 것이 있으면 409로
거절하고, 모두 갖췄으면 Task `state-backup`을 만들어 202로 답해야 한다(SHALL).

#### Scenario: 키나 저장소가 없다

- **WHEN** 키를 만들지 않고 실행을 부르고, 키를 만든 뒤 저장소 없이 다시 부른다
- **THEN** 차례로 409 `state_backup_no_key`, 409 `state_backup_no_store`다

#### Scenario: 이미 돌고 있거나 쓸 노드가 없다

- **WHEN** 끝나지 않은 상태 백업 Task가 있을 때, 또는 저장소를 쓸 수 있는 온라인 노드가 없을 때 부른다
- **THEN** 앞은 409 `state_backup_running`, 뒤는 409 `store_unavailable`이다

#### Scenario: 갖췄다

- **GIVEN** 저장소 `s3`와 키가 있다
- **WHEN** 실행을 부르거나 `orbivisorctl state-backup run`을 실행한다
- **THEN** 202이고 `spec.op.kind`가 `state-backup`인 Task가 저장소를 쓸 수 있는 노드(요청을 받은 노드가 되면 그 노드)에 생긴다
- **AND** 감사 설명은 `state-backup run to s3`이다
- **AND** CLI는 Task를 15분까지 기다려 성공하면 `state backup: succeeded`를 찍고, 실패하면 Task의 까닭을 담은 오류로, 그 안에 끝나지 않으면 끝나지 않았다는 오류로 끝난다

### Requirement: 백업은 조인 토큰을 제외한 상태를 봉인하고 기존 파일을 덮지 않는다

상태 백업 Task는 조인 토큰을 뺀 클러스터 상태를 상태 백업 키로 봉인해 저장소의 `state/<클러스터 id>/<YYYYMMDDTHHMMSSZ>.osb`에 쓰되, 그 이름이
이미 있으면 `-1`부터 999까지 번호를 붙인 이름에 써야 한다(SHALL).

#### Scenario: 쓴 파일의 내용

- **WHEN** 백업이 끝난 뒤 파일을 받아 그 키의 복구 키로 푼다
- **THEN** 백업 저장소 리소스는 들어 있지만 `join-token`은 빠진다
- **AND** 암호화하지 않은 머리에는 클러스터 정보의 id와 표시 이름, 만든 때, 마지막 로그 위치, 저장소 스키마 판, orbivisord 판, 내용의 SHA-256, 키 지문이 있다

#### Scenario: 같은 초에 이름이 있다

- **GIVEN** 저장소에 그 초의 이름 `20261222T023000Z.osb`가 이미 있다
- **WHEN** 같은 초에 백업한다
- **THEN** 있던 파일은 그대로고 새 파일은 `20261222T023000Z-1.osb`다

#### Scenario: 담지 않는 것

- **WHEN** 사용량 계량을 켠 클러스터에서 백업한다
- **THEN** 노드마다 따로 두는 사용량 장부(`metering.redb`)는 파일에 들지 않는다

### Requirement: 보관 정리는 머리의 로그 위치가 작은 파일부터 지운다

상태 백업 Task는 새 파일을 쓴 뒤 머리를 읽을 수 있는 파일이 `keep`을 넘으면, 방금 쓴 파일을 빼고 머리의 마지막 로그 위치가 작은 것부터 넘는 만큼 지워야 한다(SHALL).

#### Scenario: 세 번 백업한다

- **GIVEN** `keep`이 2다
- **WHEN** 백업을 세 번 한다
- **THEN** 저장소에는 새 파일 둘만 남는다

#### Scenario: 시계가 앞선 노드가 쓴 이름

- **GIVEN** 로그 위치가 1인데 이름은 `29991231T235959Z.osb`인 옛 파일이 있고 `keep`은 2다
- **WHEN** 두 번 더 백업한다
- **THEN** 이름이 가장 늦은 그 옛 파일이 지워지고 방금 쓴 파일이 남는다

#### Scenario: 머리를 읽지 못하는 파일

- **GIVEN** 상태 백업이 아닌 내용이 상태 백업 이름으로 들어 있다
- **WHEN** 보관 정리가 돈다
- **THEN** 그 파일은 세지도 지우지도 않는다

### Requirement: 실패한 백업은 까닭을 남기고 있던 파일을 지우지 않는다

상태 백업 Task는 파일을 쓰지 못하면 실패로 끝나며 설정의 `status.last_error`에 까닭을 적고 파일을 하나도 지우지 않고, 성공하면 `last_ok`와 `last_file`을 적고
`last_error`를 지워야 한다(SHALL).

#### Scenario: 저장소가 요청을 거절한다

- **GIVEN** `keep`이 1이고 앞선 백업 파일이 하나 있다
- **WHEN** 다음 백업에서 S3가 Task의 요청에 403을 낸다
- **THEN** Task는 `failed`이고 `last_error`에 저장소 이름이 든 까닭이 있으며 앞선 파일은 그대로다

#### Scenario: 다음 백업이 성공한다

- **WHEN** 다음 백업이 성공한다
- **THEN** `last_error`가 사라지고 새 파일 하나만 남는다

#### Scenario: 옛 파일을 지우지 못한다

- **WHEN** 새 파일은 썼지만 보관을 넘는 파일을 지우지 못한다
- **THEN** Task는 성공으로 끝나고 `cannot remove old state backups`로 시작하는 경고를 남긴다

### Requirement: 리더는 정한 시각에 백업 하나를 만든다

리더는 저장소와 키가 있으면 다음 실행 시각을 `status.next_run`에 적고, 그 시각이 지나면 끝나지 않은 상태 백업이 없을 때 Task `state-backup` 하나를 만든 뒤 다음
시각으로 옮겨야 한다(SHALL).

#### Scenario: 매일 02:30

- **GIVEN** 일정은 `02:30`이고 저장소와 키가 있다
- **WHEN** 리더의 회차가 돈다
- **THEN** `next_run`은 다음 02:30 UTC다
- **AND** 그 시각의 회차에 Task가 하나 생기고 `next_run`은 하루 뒤가 된다

#### Scenario: 앞 백업이 끝나지 않았다

- **WHEN** 다음 시각이 되었는데 앞 상태 백업 Task가 끝나지 않았다
- **THEN** 새 Task를 만들지 않고 다음 시각으로 넘어간다

#### Scenario: 키가 없다

- **GIVEN** 저장소는 골랐지만 키를 만들지 않았다
- **WHEN** 리더의 회차가 돈다
- **THEN** `next_run`을 적지 않고 Task도 만들지 않는다

#### Scenario: 일정을 바꾼다

- **WHEN** 관리자가 `schedule`을 바꾼다
- **THEN** `next_run`이 비워지고 리더의 다음 회차가 새 일정으로 다시 셈한다

#### Scenario: 저장소를 뺀다

- **GIVEN** 저장소와 키가 있고 `next_run`이 적혀 있다
- **WHEN** 관리자가 `store` 칸 없이 `PUT`한다
- **THEN** 저장소가 비워지고, 리더의 다음 회차가 `next_run`을 지우며 예약 백업을 만들지 않는다

#### Scenario: 여러 날을 놓쳤다

- **GIVEN** 일정은 매일 `02:30`이고 `next_run`이 2026-12-22 02:30 UTC인데 그 뒤로 리더의 회차가 돌지 못했다
- **WHEN** 2026-12-25 09:00 UTC에 회차가 다시 돈다
- **THEN** Task는 하나만 생기고 `next_run`은 2026-12-26 02:30 UTC다

#### Scenario: 돌릴 노드가 없다

- **WHEN** 다음 실행 시각이 지났는데 저장소를 쓸 수 있는 온라인 노드가 없다
- **THEN** Task를 만들지 않고 `next_run`을 그대로 두어 다음 회차에 다시 본다

### Requirement: 파일 목록은 키 없이 머리만 읽어 새것부터 보인다

API는 `GET /cluster/state-backup/files`에 이 클러스터의 상태 백업 파일을 머리의 마지막 로그 위치가 큰 것부터 이름·크기·만든 때·로그 위치·orbivisord 판과 함께 답하고,
머리를 읽지 못하는 파일은 빼야 한다(SHALL).

#### Scenario: 여러 파일

- **GIVEN** 로그 위치 9인 `20261223T023000Z.osb`와 5인 `20261222T023000Z.osb`가 있다
- **WHEN** 목록을 부르거나 `orbivisorctl state-backup list`를 실행한다
- **THEN** `20261223T023000Z.osb`, `20261222T023000Z.osb` 차례다

#### Scenario: 상태 백업이 아닌 내용

- **GIVEN** 상태 백업 이름을 가졌지만 머리가 없는 파일이 있다
- **WHEN** 목록을 부른다
- **THEN** 200이고 그 파일은 목록에 없다

#### Scenario: 저장소를 읽지 못한다

- **WHEN** 저장소가 목록 요청에 오류를 낸다
- **THEN** 503 `store_unavailable`이다

#### Scenario: 저장소가 없거나 이 노드가 열 수 없다

- **WHEN** 저장소를 고르지 않았거나 고른 저장소가 지워졌을 때, 또는 저장소의 공유 풀이 이 노드에서 준비되지 않았을 때 목록이나 내려받기를 부른다
- **THEN** 앞의 둘은 409 `state_backup_no_store`, 뒤는 409 `store_not_on_node`다

### Requirement: 내려받기는 암호화된 파일을 그대로 주고 감사에 남긴다

API는 감사 실패 정책으로 차단되지 않은 `GET /cluster/state-backup/files/{name}`에 저장소의 바이트를 그대로 `application/octet-stream`으로 답하고 감사 기록을 남기되, 이름이 상태 백업 파일 꼴이 아니면
저장소를 읽지 않고 400으로 거절해야 한다(SHALL).

#### Scenario: 내려받을 파일 지정

- **WHEN** CLI에서 암호화된 상태 백업을 내려받는다
- **THEN** `-O` 또는 `--out-file`로 파일 경로를 받는다. 생략하면 백업 이름 그대로 쓴다. 파일 권한은 0600이다. 소문자 `-o`는 전역 출력 형식을 고른다

#### Scenario: 있는 파일

- **WHEN** 관리자가 `20261222T023000Z.osb`나 `20261222T023000Z-1.osb`를 받는다
- **THEN** 200이고 본문은 저장소의 파일과 바이트까지 같다
- **AND** 읽기 요청이지만 감사 기록이 남고 설명은 `state-backup download <이름>`으로 시작한다

#### Scenario: 꼴이 다른 이름과 없는 파일

- **WHEN** `x.osb`나 `..%2F..%2Fstore.json`을, 그리고 없는 `20200101T000000Z.osb`를 받는다
- **THEN** 앞은 400, 뒤는 404다

#### Scenario: CLI로 받는다

- **WHEN** `orbivisorctl state-backup download 20261222T023000Z.osb`를 실행한다
- **THEN** 같은 이름의 파일을 주인만 읽고 쓰게(0600) 쓴다

#### Scenario: 감사 기록 실패로 차단한다

- **WHEN** 권한 검사를 통과했지만 이 노드의 감사 기록이 실패 중이고 실패 정책이 `block`이다
- **THEN** 처리 전에 503 `audit_unavailable`과 `Retry-After: 5`를 돌려준다
- **AND** 거절 횟수만 세고 이 거절을 별도의 감사 항목으로 쌓지 않는다

### Requirement: 저장소가 다른 노드의 로컬 풀에 있으면 그 노드에 묻는다

API는 상태 백업 저장소가 공유가 아닌 풀에 있고 그 저장소를 만든 노드가 자기가 아니면 파일 목록과 내려받기를 그 노드에 노드 사이 연결로 물어 답하고, 그 노드에 닿지
못하면 503 `node_unreachable`과 그 노드의 이름으로 거절해야 한다(SHALL).

#### Scenario: 다른 노드의 로컬 풀

- **GIVEN** 저장소 `lab-store`가 노드 `node2`의 로컬 백업 풀에 있다
- **WHEN** 노드 `node1`의 API로 목록과 내려받기를 부른다
- **THEN** 둘 다 200이고 `node2`에 있는 파일이 온다
- **AND** 내려받기의 감사 설명은 `state-backup download <이름> via node2`다

#### Scenario: 그 노드에 닿지 못한다

- **GIVEN** 같은 저장소에서 `node2`가 꺼졌거나 노드 사이 연결에 답하지 않는다
- **WHEN** 같은 요청을 부른다
- **THEN** 503 `node_unreachable`이고 `details.node`는 `node2`다

#### Scenario: 그 노드가 옛 판이다

- **GIVEN** `node2`가 상태 백업 파일을 넘기는 노드 사이 요청을 모르는 옛 판이다
- **WHEN** 같은 요청을 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 받는 양과 시간의 한도

- **WHEN** 다른 노드가 알린 크기가 1 GiB를 넘거나, 보낸 바이트가 알린 크기와 다르거나, 300초 안에 다 보내지 못한다
- **THEN** 잘린 파일을 주지 않고 503 `node_unreachable`로 답한다

#### Scenario: 노드 사이 요청이 고르는 것

- **WHEN** 노드 사이 내려받기 요청의 이름이 `store.json`이나 `../20261223T023000Z.osb`다
- **THEN** 받는 노드가 거절한다
- **AND** 맞는 이름이면 받는 노드는 자기 설정의 저장소와 자기 클러스터 id의 접두사에서만 읽고, 자기가 열 수 없는 저장소면 다시 넘기지 않고 409 `store_not_on_node`로 답한다

### Requirement: 웹은 클러스터 밖 저장소를 권하고 맞지 않는 값을 저장하지 않는다

웹의 상태 백업 카드는 고른 저장소의 풀 정보를 읽었고 종류가 디렉터리나 관리형 CephFS이면 클러스터 밖 저장소를 권하고, 보관 개수가 1–365의 정수가 아니거나 시각이 `HH:MM`이 아니면 저장
요청을 보내지 않아야 한다(SHALL).

#### Scenario: 외부 CephFS 판정과 조회 실패

- **WHEN** CephFS 풀을 고르고 Ceph 등록 정보를 조회한다
- **THEN** 외부 풀이면 권장 문구가 사라지고 관리형이면 보인다
- **AND** 조회 실패로 쓸 수 있는 정보가 없으면 문구를 보이되 이전 데이터가 남아 있으면 그 데이터로 판단한다

#### Scenario: 저장소를 고른다

- **WHEN** 관리자가 설정 › 클러스터 상태 백업에서 로컬 디렉터리 풀의 저장소를 고르고, 이어서 NFS 풀의 저장소로 바꾼다
- **THEN** 앞에서는 클러스터 밖 저장소(NFS·S3)를 권하는 안내가 보이고 뒤에서는 사라진다(S3 저장소에도 보이지 않는다)

#### Scenario: CephFS 저장소를 고른다

- **GIVEN** 목록에 `backups`가 켜진 관리형 CephFS 풀과 그 풀 안의 저장소가 있다
- **WHEN** 상태 백업 카드에서 이 저장소를 고른다
- **THEN** 클러스터 밖 저장소를 권하는 안내가 보인다

#### Scenario: 보관 개수가 범위 밖이다

- **WHEN** 보관 개수에 400을 넣어 저장하고, 7로 고쳐 다시 저장한다
- **THEN** 앞은 1부터 365까지라는 안내를 보이고 요청을 보내지 않으며, 뒤는 `keep` 7로 `PUT`한다

#### Scenario: 키를 바꾼다

- **GIVEN** 키가 이미 있다
- **WHEN** 키 바꾸기를 누른다
- **THEN** 옛 파일은 옛 복구 키로만 풀린다고 알리며 먼저 묻고, 확인한 뒤에만 새 키를 만든다

#### Scenario: 지난 결과와 파일

- **GIVEN** 마지막 백업이 실패했고 저장소에 파일이 있다
- **WHEN** 카드를 연다
- **THEN** `last_error`의 글과 파일마다 내려받기 링크가 보이고, 설정을 읽지 못하면 카드에 그 까닭이 보인다

### Requirement: 저장된 비밀의 키는 봉인한 본문에 넣는다

상태 백업 Task는 현재 키와 이 노드가 가진 배포 중인 키·물러난 키를 모아 하나라도 있으면 형식 2의 봉인된 본문에 넣고 없으면 형식 1로 써야 한다(SHALL).

#### Scenario: 현재 키 한 개

- **WHEN** 저장된 비밀을 잠근 뒤 백업하고 복구 키로 파일을 연다
- **THEN** `format=2`이고 키 한 개가 본문에 들어 있으며 S3의 `secret_access_key`는 잠긴 채 남아 있다
- **AND** 성공한 백업의 `status.secret_keys`에는 해당 키의 id를 적는다

#### Scenario: 이전 형식

- **WHEN** 저장된 비밀의 키가 없는 클러스터를 백업한다
- **THEN** `format=1`이며 복구할 비밀 키 목록은 빈 배열이다

#### Scenario: 현재 키를 잃은 노드

- **WHEN** `current`가 지정됐지만 이 노드에 그 키가 없다
- **THEN** 키 수집이 `SecretsLocked`로 실패하고 새 파일을 쓰지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 상태 백업 API는 루트의 `cluster.admin`만 부른다 | `crates/orbivisor-api/src/state_backup.rs::get_state_backup` `crates/orbivisor-types/src/authz.rs::is_account_kind` | `crates/orbivisor-api/tests/state_backup.rs::non_admin_403` | 시험 |
| 설정은 저장소·일정·보관 개수를 검사하고 두지 않은 값은 기본값이다 | `crates/orbivisor-api/src/state_backup.rs::put_state_backup` `crates/orbivisor-types/src/state_backup.rs::StateBackupSpec` `crates/orbivisor-types/src/backup_job.rs::JobSchedule` `crates/orbivisorctl/src/state_backup.rs::set_body` | `crates/orbivisor-api/tests/state_backup.rs::no_key_no_store_and_file_names` `crates/orbivisor-api/tests/state_backup.rs::key_never_in_get_and_rotation_changes_the_fingerprint` `crates/orbivisor-types/src/state_backup.rs::keep_range` `crates/orbivisorctl/src/state_backup.rs::set_keeps_what_is_not_given` | 시험 |
| 복구 키는 키를 만들 때 한 번만 보인다 | `crates/orbivisor-api/src/state_backup.rs::create_state_backup_key` `crates/orbivisor-types/src/state_backup.rs::StateBackupView` `web/src/settings/StateBackupSection.tsx::RecoveryDialog` `crates/orbivisor-types/src/resource.rs::Kind` `crates/orbivisor-api/src/watch.rs::WATCHABLE` | `crates/orbivisor-api/tests/state_backup.rs::key_never_in_get_and_rotation_changes_the_fingerprint` `web/src/settings/StateBackupSection.test.tsx` | 시험 |
| 동시에 온 설정과 키 만들기는 서로를 되돌리지 않는다 | `crates/orbivisor-api/src/state_backup.rs::change_spec` | `crates/orbivisor-api/tests/state_backup.rs::concurrent_settings_and_key_keep_both` | 시험 |
| 모든 노드가 `state-backup`을 알릴 때만 쓴다 | `crates/orbivisor-types/src/node.rs::STATE_BACKUP` `crates/orbivisor-api/src/state_backup.rs::put_state_backup` `crates/orbivisor-api/src/state_backup.rs::schedule` | `crates/orbivisor-api/tests/state_backup.rs::mixed_versions_are_refused` | 시험 |
| 지금 백업은 키·저장소·쓸 수 있는 노드가 있고 도는 것이 없을 때만 받는다 | `crates/orbivisor-api/src/state_backup.rs::run_state_backup` `crates/orbivisor-api/src/stores.rs::task_node` `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisor-api/tests/state_backup.rs::no_key_no_store_and_file_names` `crates/orbivisor-api/tests/state_backup.rs::audit_on_set_run_download` `crates/orbivisorctl/src/state_backup.rs::run_waits_for_the_task_and_list_prints_files` | 시험 |
| 백업은 조인 토큰을 제외한 상태를 봉인하고 기존 파일을 덮지 않는다 | `crates/orbivisor-api/src/state_backup.rs::write_backup` `crates/orbivisor-api/src/state_backup.rs::this_cluster` `crates/orbivisor-cluster/src/state_machine.rs::export_state` `crates/orbivisor-api/src/state_backup.rs::free_name` `crates/orbivisor-store/src/state_file.rs::encode` `crates/orbivisor-cluster/src/cluster.rs::export_state` | `crates/orbivisor-api/tests/state_backup.rs::run_writes_encrypted_file_and_prunes` `crates/orbivisor-api/tests/state_backup.rs::same_second_name_gets_a_suffix` `crates/orbivisor-store/src/state_file.rs::round_trip` `crates/orbivisor-cluster/tests/restore.rs::restored_store_opens_as_single_member_leader` | 시험 |
| 보관 정리는 머리의 로그 위치가 작은 파일부터 지운다 | `crates/orbivisor-api/src/state_backup.rs::prune` | `crates/orbivisor-api/tests/state_backup.rs::prune_orders_by_log_index_not_name` `crates/orbivisor-api/tests/state_backup.rs::run_writes_encrypted_file_and_prunes` `crates/orbivisor-api/tests/state_backup.rs::same_second_name_gets_a_suffix` | 시험 |
| 실패한 백업은 까닭을 남기고 있던 파일을 지우지 않는다 | `crates/orbivisor-api/src/state_backup.rs::run_task` `crates/orbivisor-api/src/state_backup.rs::write_backup` | `crates/orbivisor-api/tests/state_backup.rs::backend_failure_sets_last_error_and_keeps_files` | 시험 |
| 리더는 정한 시각에 백업 하나를 만든다 | `crates/orbivisor-api/src/state_backup.rs::schedule` `crates/orbivisor-api/src/state_backup.rs::put_state_backup` `crates/orbivisor-api/src/backup_jobs.rs::tick` | `crates/orbivisor-api/tests/state_backup.rs::scheduler_only_on_leader` | 시험 |
| 파일 목록은 키 없이 머리만 읽어 새것부터 보인다 | `crates/orbivisor-api/src/state_backup.rs::files_in` `crates/orbivisor-api/src/state_backup.rs::read_head` `crates/orbivisor-api/src/state_backup.rs::configured_store` `crates/orbivisor-api/src/state_backup.rs::open_here` | `crates/orbivisor-api/tests/state_backup.rs::prune_orders_by_log_index_not_name` `crates/orbivisor-api/tests/state_backup.rs::same_second_name_gets_a_suffix` | 시험 |
| 내려받기는 암호화된 파일을 그대로 주고 감사에 남긴다 | `crates/orbivisor-api/src/state_backup.rs::download_state_backup_file` `crates/orbivisor-types/src/state_backup.rs::valid_file_name` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisorctl/src/state_backup.rs::write_private` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` `crates/orbivisor-api/src/authz_routes.rs::AUDITED_READS` `crates/orbivisorctl/src/state_backup.rs::state_backup` | `crates/orbivisor-api/tests/state_backup.rs::run_writes_encrypted_file_and_prunes` `crates/orbivisor-api/tests/state_backup.rs::no_key_no_store_and_file_names` `crates/orbivisor-api/tests/state_backup.rs::audit_on_set_run_download` `crates/orbivisorctl/src/state_backup.rs::download_writes_the_file_owner_only` | 시험 |
| 저장소가 다른 노드의 로컬 풀에 있으면 그 노드에 묻는다 | `crates/orbivisor-api/src/state_backup.rs::locate` `crates/orbivisor-api/src/state_backup.rs::owner_link` `crates/orbivisor-api/src/state_backup.rs::relay_bytes` `crates/orbivisor-peer/src/state_backup.rs::state_backup_unsupported` `crates/orbivisor-peer/src/state_backup.rs::decode` `crates/orbivisor-api/src/state_backup.rs::StateBackupFiles` | `crates/orbivisor-api/tests/two_nodes.rs::state_backup_files_on_another_node_are_relayed` `crates/orbivisor-api/src/state_backup.rs::the_relay_keeps_to_the_announced_size` `crates/orbivisor-peer/src/state_backup.rs::other_names_are_refused` | 시험 |
| 웹은 클러스터 밖 저장소를 권하고 맞지 않는 값을 저장하지 않는다 | `web/src/settings/StateBackupSection.tsx::StateBackupSection` | `web/src/settings/StateBackupSection.test.tsx` | 시험 |
| 저장된 비밀의 키는 봉인한 본문에 넣는다 | `crates/orbivisor-api/src/state_backup.rs::write_backup` `crates/orbivisor-api/src/state_backup.rs::run_task` `crates/orbivisor-cluster/src/secrets.rs::secret_keys_in_use` `crates/orbivisor-store/src/state_file.rs::encode_with_keys` | `crates/orbivisor-api/tests/state_backup.rs::a_sealed_cluster_puts_its_keys_inside_the_file` `crates/orbivisor-store/src/state_file.rs::keys_travel_inside_the_sealed_body` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — Q-2029의 외부 풀 판정과 재조회 실패를 분리했다. 원격 저장소의 실제 배치는 확인하지 않았다.

- **439f0bb0 대조** — 상태 백업 저장 옵션의 대소문자와 안내서 예시를 확인했다. 소유자 전용 파일 쓰기 시험과 명령 도움말을 대조했다.

- 감사 실패 중 차단 조건과 거절 횟수 집계는 `audit-policy`의 공통 처리 코드에서 확인했다.
- **계보**: 계획 194 1부에서 CephFS 풀 안의 저장소도 상태 백업 대상이 될 수 있다.
  설계 `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md`(143-2 상태 백업)와 계획
  `docs/superpowers/plans/2026-12-22-plan143-state-backup-patching.md`(Task 2·3·4, 실행 후 기록, 보안 검토 뒤 고친 것)가 만들었다. 보안 검토 뒤 로그 위치 차례의 보관 정리가
  더해졌다. 계획 171은 토큰을 제외하고 172는 비밀 키를 봉인된 본문에 넣으며 174는 새 백업에 표시 이름을 쓴다. 같은 계획의 업그레이드 전 사본, QEMU 판 사이 이동, 취약점 권고는 이 스펙이 아니다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md#클러스터-상태-백업`의 "언제" — Task 이름을 `state.backup`이라고 한다(설계도 같다) — 코드의 Task 종류는 `state-backup`이다. `crates/orbivisor-types/src/task.rs::StateBackup`
  - D-490 해소. 안내서 명령 예와 CLI 모두 `-O` 뒤에 파일 경로를 쓴다.
    `crates/orbivisorctl/src/state_backup.rs::write_private`
  - 같은 절의 "웹·API" — 복구 키 창은 "보관했습니다"를 고르기 전에 닫히지 않는다고 한다 — 복사까지 해야 닫힌다. `web/src/settings/StateBackupSection.tsx::RecoveryDialog`
  - CLI 도움말 `state-backup set`의 `--day` — "없으면 매일"이라고 한다 — 요일을 주지 않으면 저장된 요일을 그대로 보낸다. `crates/orbivisorctl/src/state_backup.rs::set_body`
  - 내려받기의 API 설명과 CLI 도움말 — 파일 이름은 `YYYYMMDDTHHMMSSZ.osb`만이라고 한다 — `YYYYMMDDTHHMMSSZ-N.osb`(N은 1–999)도 받는다. `crates/orbivisor-types/src/state_backup.rs::valid_file_name`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인):
  - 관리형·외부 CephFS, 첫 조회 실패와 재조회 실패의 권장 문구는 `web/src/settings/StateBackupSection.test.tsx`로 확인했다.
  - 표시 이름 변경 뒤의 머리, `status.secret_keys`, 배포 중·물러난 키의 선별과 현재 키 누락 시 Task 실패는 코드로 확인했다.
  - 설정: `at` `25:00`과 겹친 요일의 400은 형식 시험으로만(API로는 보지 않음). 감사 설명의 `at`·`keep`.
  - 복구 키: 감사의 `rotate`, CLI의 안내 문장, 옛 파일이 옛 복구 키로만 풀리는 것(다른 키로는 풀리지 않는다는 시험만 있다).
  - 동시에 온 설정: 409 `state_backup_busy`. 기능 `state-backup`: 실행 거절과 섞인 판의 일정.
  - 변경 이력과 watch에서 빠지는 것, 사용량 장부가 들지 않는 것.
  - 지금 백업: CLI의 실패와 15분 한도, 409 `state_backup_running`과 `store_unavailable`, 요청을 받은 노드를 먼저 고르는 것.
  - 봉인: 999까지의 번호. 실패한 백업: 쓰기(PUT) 자체의 거절(시험의 403은 빈 이름을 찾는 요청에 난다), 옛 파일을 지우지 못할 때의 경고. 일정: 일정을 바꾸거나 저장소를 뺄 때, 여러 날을 놓쳤을 때, 돌릴 노드가 없을 때.
  - 목록: 503 `store_unavailable`, 409 `state_backup_no_store`·`store_not_on_node`. 다른 노드의 저장소: 감사의 `via`, 받는 노드의 409, 옛 판 노드의 409(오류 함수의 단위 시험만), 300초 한도.
  - 웹 카드: S3 저장소에 권하지 않는 것, 시각 검사.
- **다루지 않는 것**:
  - 키의 배포와 폐기는 `stored-secrets`, 서명한 조인 토큰은 `cluster-ca`가 다룬다.
  - 상태 백업에서 되살리기(`orbivisord restore-state`), 복구 보류와 그동안 예약 백업이 쉬는 것 — `cluster-restore`
  - 백업 저장소 만들기·지우기와 쓸 수 있는 노드의 규칙 — `backup-stores`, VM 백업 작업 — `backup-jobs`, 저장소의 정리·검증 — `backup-store-upkeep`
  - 24시간 안의 상태 백업이 없을 때의 `state_backup` 주의 — `cluster-upgrade`, 업그레이드 전 저장소 사본 — `cluster-upgrade`(계약 항목은 없다)
  - 감사 기록의 조회 — `audit-log`, 노드 사이 연결의 인증 — 가진 capability가 없다(대장 `Q-28`)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - [Q-2029 이전 재현](../../reviews/419a61f6/reproduction.md#q-2029) 이후 관리형과 외부 CephFS를 구별한다.
  - 결함 의심: 리더가 아닌 노드에 생긴 상태 백업 Task가 실패한다. 지금 동작 — Task는 상태를 뜨기 전에 `read_barrier`를 부르는데 이것은 Raft 리더에서만 성공해, 다른 노드에서는
    `NotLeader`로 끝나고 파일을 쓰지 않는다. 예약과 지금 백업 모두 노드를 고를 때 리더인지 보지 않고, 예약은 그 회차를 다시 하지 않는다. 의심하는 까닭 — 계획은 저장소를 열 수 있는 노드가 Task를 돈다고 하고,
    예약은 저장소가 된다고 알린 노드, 덜 바쁜 노드, 이름 차례로 고르므로 모든 노드가 쓰는 저장소여도 고른 노드가 리더가 아니면 실패하고, 공유가 아닌 풀의 저장소면 그 노드가 리더가 아닌 동안 늘
    실패한다. 시험은 노드가 하나라 보지 못한다. `crates/orbivisor-api/src/state_backup.rs::write_backup`
    `crates/orbivisor-api/src/stores.rs::task_node` `crates/orbivisor-cluster/src/cluster.rs::read_barrier`
  - 결함 의심: 되살린 뒤 쓴 새 백업이 옛 파일보다 먼저 지워진다. 지금 동작 — 가장 새것이 아닌 파일로 되살리면 로그 위치가 그 파일부터 이어져, 저장소에 남은 더 새 옛 파일보다 작다. 보관 개수를 넘으면 방금 쓴 것만
    빼고 로그 위치가 작은 새 백업부터 지우고, 목록도 옛 파일을 새것으로 앞에 보인다. 의심하는 까닭 — 로그 위치 차례는 가장 새 백업을 지우지 않으려는 규칙이고, 머리에 임기가 있지만 쓰지 않는다.
    `crates/orbivisor-api/src/state_backup.rs::prune` `crates/orbivisor-api/src/state_backup.rs::files_in`
  - 의문: 예약 상태 백업을 시작하지 못한 것을 알리지 않는다. 지금 동작 — 저장소가 지워졌으면 경고 로그만 남고, 쓸 수 있는 온라인 노드가 없으면 로그도 없다. 두 경우 모두 `last_error`는 그대로고 `next_run`은 지난 시각에
    머문다. 저장소 지우기는 상태 백업이 쓰는지 보지 않는다. 의심하는 까닭 — Task가 실패하면 `last_error`에 남지만 시작하지 못한 것은 남지 않는다. `crates/orbivisor-api/src/state_backup.rs::schedule`
    `crates/orbivisor-api/src/backup_stores.rs::delete_store`
  - 의문: CLI로는 요일을 매일로 되돌리거나 저장소를 비울 수 없다(주지 않으면 지금 값을 보낸다). 웹은 저장소는 비울 수 있지만 요일은 바꾸지 못한다. `crates/orbivisorctl/src/state_backup.rs::set_body`
  - 의문: 보류 중에 손으로 돌린 지금 백업도 보관 정리를 한다. 예약 백업을 쉬는 까닭은 되살린 옛 상태로 보관 파일을 밀어내지 않으려는 것이다. `crates/orbivisor-api/src/state_backup.rs::run_state_backup`
    `crates/orbivisor-api/src/state_backup.rs::prune`
