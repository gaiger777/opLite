# backup-suspicion

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 78 · 안내서 `docs/guide/backup.md#의심-백업-탐지`

## Purpose

의심 백업 탐지는 게스트 안 랜섬웨어가 디스크를 암호화한 흔적을 백업에서 찾는다. 저장소 백업이 끝날 때마다 바뀐 양과 압축률을 같은 VM의
앞선 백업들과 견주어 평소와 크게 다르면 의심으로 표시하고, 마지막 깨끗한 백업을 자동으로 잠그며, 경보를 울린다. 운영자는 표시를 보고
깨끗한 백업으로 복원할지 정하고, 정상 작업이었으면 관리자가 오탐으로 표시한다.

## Requirements

### Requirement: 저장소 백업 Task가 새로 뜬 백업만 판정한다

노드의 `vm-backup` Task는 VM에서 백업 저장소로 새로 뜬 백업의 데이터를 다 쓴 뒤 상태를 `ready`로 쓰기 전에 그 백업 하나를 판정하고, 풀 백업과
다른 백업에서 옮기거나 복사하거나 받은 백업은 판정하지 않아야 한다(SHALL).

#### Scenario: 디스크 대부분이 무작위 데이터로 바뀐 백업

- **GIVEN** 64 MiB 디스크를 백업마다 4 MiB씩 잘 눌리는 데이터로 바꾸며 저장소 `st`에 뜬 백업 `b1`~`b4`
- **WHEN** 디스크의 56 MiB를 무작위 데이터로 덮어쓴 뒤 저장소 백업 `x1`을 뜬다
- **THEN** `x1`은 `ready`이고 `status.suspicion`이 있다
- **AND** `b1`~`b4`에는 `status.suspicion`이 없다

#### Scenario: 꺼진 VM과 증분 백업

- **WHEN** 꺼진 VM을 저장소에 백업하거나 켜진 VM을 증분으로 저장소에 백업한다
- **THEN** 켜진 VM의 전체 백업과 같은 식으로 판정한다

#### Scenario: 백업 풀에 뜬 백업

- **WHEN** VM을 백업 풀에 백업한다
- **THEN** 바뀐 양과 관계없이 `status.suspicion`이 없다

#### Scenario: 새로 뜨지 않은 저장소 백업

- **WHEN** 풀 백업을 저장소로 옮기거나, 다른 저장소로 복사하거나, 다른 클러스터의 사본을 받거나, 저장소 가져오기·시점 되돌리기가 스냅샷에서
  백업을 만든다
- **THEN** 새로 생긴 백업은 판정하지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 탐지를 쓴다

클러스터는 기능 `backup-suspicion`을 알리지 않은 노드(위트니스 포함)가 하나라도 있으면 백업 Task에서 판정과 자동 잠금을 하지 않고, 오탐 표시와
`backup_suspicious` 조건의 경보 규칙을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있는 동안 뜬 백업

- **GIVEN** 노드 하나가 `backup-suspicion`을 알리지 않는다
- **WHEN** 디스크 대부분을 무작위 데이터로 덮어쓰고 저장소 백업을 뜬다
- **THEN** 백업은 `ready`이고 `status.suspicion`이 없다

#### Scenario: 옛 노드가 있는 동안 오탐 표시

- **GIVEN** 의심으로 판정된 백업 `x1`이 있고 그 뒤 노드 하나가 `backup-suspicion`을 알리지 않게 됐다
- **WHEN** 관리자가 `POST /backups/x1/actions/dismiss-suspicion`을 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 있는 동안 경보 규칙

- **GIVEN** 노드 하나가 `backup-suspicion`을 알리지 않는다
- **WHEN** 관리자가 조건 `{"kind": "backup_suspicious"}`로 `POST /alert-rules`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 바뀐 비율과 압축률을 신호로 쓴다

백업 Task는 VM의 모든 디스크를 더한 `store_stats`에서 바뀐 비율을 `new_raw_bytes ÷ logical_bytes`(1을 넘으면 1)로, 압축률을
`new_bytes ÷ new_raw_bytes`로 셈하되 `new_raw_bytes`가 1 MiB보다 적으면 압축률을 재지 않은 것으로 두어야 한다(SHALL).

#### Scenario: 두 신호의 셈

- **WHEN** `logical_bytes`가 10 GiB, `new_raw_bytes`가 500 MiB, `new_bytes`가 205 MiB인 백업의 신호를 셈한다
- **THEN** 바뀐 비율은 500/10240(약 0.049)이고 압축률은 0.41이다

#### Scenario: 새 데이터가 적은 백업

- **WHEN** `new_raw_bytes`가 1 MiB보다 1바이트 적은 백업과 꼭 1 MiB인 백업의 신호를 셈한다
- **THEN** 앞의 것은 압축률이 없고 뒤의 것은 있다

#### Scenario: 이미 저장소에 있던 청크

- **WHEN** 디스크에서 바뀐 청크의 내용이 같은 저장소의 다른 `ready` 백업에 이미 들어 있어 새로 올리지 않는다
- **THEN** 그 청크는 `new_raw_bytes`에 들지 않으므로 바뀐 비율을 올리지 않는다

#### Scenario: 디스크가 여럿인 VM

- **GIVEN** 가상 크기가 100 GiB와 900 GiB인 디스크를 가진 VM이 있다
- **WHEN** 100 GiB 디스크에서만 새 청크 80 GiB를 올린 백업의 신호를 셈한다
- **THEN** `logical_bytes`는 쓴 양과 관계없이 가상 크기의 합 1000 GiB이고 바뀐 비율은 0.08이다

#### Scenario: 0으로 채운 청크와 거듭 나온 청크

- **WHEN** 디스크의 일부를 0으로 덮어썼거나 내용이 같은 새 청크가 한 백업 안에 여러 번 나온다
- **THEN** 0으로 채운 청크는 올리지 않으므로 `new_raw_bytes`에 들지 않고, 내용이 같은 청크는 한 번만 센다

#### Scenario: 암호화 저장소와 암호화 VM

- **WHEN** 디스크 내용이 같은 VM을 암호화 저장소에 백업하거나, 암호화 VM을 저장소에 백업한다
- **THEN** 압축률은 암호화하기 전의 평문을 누른 크기로 셈하므로 평문 저장소의 평문 VM과 같은 식으로 판정한다
- **AND** 암호화 저장소의 `new_bytes`에는 누른 뒤에 붙는 nonce와 인증 태그가 청크마다 28바이트씩 더 든다

#### Scenario: 신호를 셈할 수 없는 통계

- **WHEN** 디스크 크기 합이 0이거나, 새 청크가 있는데 `new_raw_bytes`가 0인(그 값을 세지 않는 옛 노드가 만든) 백업을 본다
- **THEN** 신호가 없다
- **AND** 이번 백업이 그렇다면 판정하지 않고, 앞선 백업이 그렇다면 기준에서 뺀다

### Requirement: 기준은 같은 VM과 저장소의 앞선 깨끗한 백업이다

백업 Task는 같은 VM id의 같은 저장소에 있고 만든 시각이 이번 백업보다 늦지 않은 `ready` 백업 가운데 의심 판정이 없거나 오탐으로 표시했고 이
클러스터에서 새로 뜬 것만 기준으로 삼아야 한다(SHALL).

#### Scenario: 기준에 들지 않는 백업

- **GIVEN** 같은 VM과 저장소의 깨끗한 백업이 2개 있다
- **WHEN** 다른 VM의 백업, 다른 저장소의 백업, 이번보다 뒤에 만든 백업, `pending` 백업, 오탐으로 표시하지 않은 의심 백업, 다른 저장소에서
  복사한 백업(`spec.source`), 다른 클러스터에서 받은 백업(`spec.origin`)이 더 있는 채로 판정한다
- **THEN** 기준은 여전히 2개라 기록 부족이다

#### Scenario: 저장소에서 다시 만든 백업

- **GIVEN** 시점 되돌리기가 저장소의 스냅샷에서 새로 만든 백업이 있다(`status.store_stats`가 없다)
- **WHEN** 그 VM의 새 저장소 백업을 판정한다
- **THEN** 다시 만든 백업은 신호가 없으므로 기준에 들지 않는다

#### Scenario: 연달아 의심으로 판정된 백업

- **GIVEN** 깨끗한 `b1`~`b4` 뒤에 `x1`이 의심으로 판정됐다
- **WHEN** 디스크를 다른 무작위 데이터로 다시 덮어쓰고 `x2`를 뜬다
- **THEN** `x1`은 기준에 들지 않으므로 `x2`도 의심이다

### Requirement: 평소 값은 최근 10개의 중앙값이다

백업 Task는 기준 백업 가운데 가장 최근 10개로 바뀐 비율과 압축률의 중앙값을 따로 구하되 압축률은 그 가운데 압축률을 잰 백업만으로 구하고,
개수가 짝수이면 가운데 둘의 평균을 써야 한다(SHALL).

#### Scenario: 11번째보다 오래된 백업

- **GIVEN** 바뀐 비율이 0.9인 오래된 백업 3개 뒤에 0.02인 백업 10개가 있다
- **WHEN** 새 백업을 판정한다
- **THEN** 바뀐 비율의 평소 값은 0.02다

#### Scenario: 튀는 값과 짝수 개

- **GIVEN** 앞선 백업 4개의 바뀐 비율이 0.02, 0.9, 0.04, 0.03이고 압축률이 0.3, 0.5, 0.4, 0.6이다
- **WHEN** 새 백업을 판정한다
- **THEN** 바뀐 비율의 평소 값은 0.035이고 압축률의 평소 값은 0.45다

### Requirement: 기록이 3개보다 적으면 판정하지 않는다

백업 Task는 최근 10개 안에 기준 백업이 3개보다 적거나 그 가운데 압축률을 잰 백업이 3개보다 적으면 이번 백업을 의심으로 표시하지 않아야
한다(SHALL).

#### Scenario: 앞선 백업이 둘뿐이다

- **GIVEN** 깨끗한 저장소 백업이 `b1`, `b2` 둘이다
- **WHEN** 디스크 대부분을 무작위 데이터로 덮어쓰고 `x1`을 뜬다
- **THEN** `x1`에는 `status.suspicion`이 없고 Task의 `status.error`도 없다
- **AND** `b2`는 잠기지 않는다

#### Scenario: 압축률을 잰 백업이 둘뿐이다

- **GIVEN** 앞선 깨끗한 백업이 3개인데 하나는 새 데이터가 1 MiB보다 적어 압축률이 없다
- **WHEN** 바뀐 비율 0.9, 압축률 1.0인 백업을 판정한다
- **THEN** 기록 부족이라 의심으로 표시하지 않는다

### Requirement: 원래 잘 눌리지 않는 VM은 판정하지 않는다

백업 Task는 압축률의 평소 값이 0.80을 넘으면 이번 백업을 의심으로 표시하지 않아야 한다(SHALL).

#### Scenario: 미디어를 담은 VM

- **GIVEN** 앞선 백업 4개가 모두 무작위에 가까운 데이터라 압축률이 0.9 이상이다
- **WHEN** 디스크 대부분을 다른 무작위 데이터로 덮어쓰고 백업을 뜬다
- **THEN** 그 백업에는 `status.suspicion`이 없고 앞선 백업도 잠기지 않는다

#### Scenario: 경계값

- **GIVEN** 바뀐 비율의 평소 값은 0.02이고 압축률의 평소 값은 0.80인 VM과 0.81인 VM이 있다
- **WHEN** 두 VM에서 바뀐 비율 0.9, 압축률 1.0인 백업을 판정한다
- **THEN** 0.80이면 의심이고 0.81이면 의심으로 표시하지 않는다

### Requirement: 바뀐 비율과 압축률이 함께 문턱을 넘어야 의심이다

백업 Task는 바뀐 비율이 평소 값의 3배와 0.10 가운데 큰 값 이상이고 압축률이 0.90 이상일 때만 백업을 의심으로 판정해야 한다(SHALL).

#### Scenario: 평소에 조금 바뀌는 VM

- **GIVEN** 바뀐 비율의 평소 값이 0.03이고(3배인 0.09보다 0.10이 크다) 압축률의 평소 값이 0.41이다
- **WHEN** 바뀐 비율과 압축률이 (0.10, 0.90), (0.099, 0.99), (0.5, 0.899)인 백업을 판정한다
- **THEN** 첫째만 의심이다

#### Scenario: 평소에 많이 바뀌는 VM

- **GIVEN** 바뀐 비율의 평소 값이 0.25이고 압축률의 평소 값이 0.4다
- **WHEN** 압축률이 0.99이고 바뀐 비율이 0.749인 백업과 0.75인 백업을 판정한다
- **THEN** 0.75만 의심이다

#### Scenario: 평소에 3분의 1 넘게 바뀌는 VM

- **GIVEN** 바뀐 비율의 평소 값이 0.34이고 압축률의 평소 값이 0.4다
- **WHEN** 디스크가 모두 바뀌어 바뀐 비율이 1이고 압축률이 0.99인 백업을 판정한다
- **THEN** 문턱이 1.02라 의심이 아니다

#### Scenario: 압축률을 재지 않은 백업

- **WHEN** 바뀐 비율이 0.5인데 새 데이터가 1 MiB보다 적어 압축률이 없는 백업을 판정한다
- **THEN** 의심이 아니다

### Requirement: 의심 판정은 백업 상태에 까닭과 함께 남는다

백업 Task는 의심이면 `ready` 상태와 함께 `status.suspicion`에 판정한 시각 `at`, 이번 값 `change`·`ratio`, 평소 값 `baseline_change`·`baseline_ratio`,
영어 문구 `reason`을 쓰고, 의심이 아니면 그 칸을 쓰지 않아야 한다(SHALL).

#### Scenario: 의심 백업의 까닭

- **GIVEN** 바뀐 비율과 압축률의 평소 값이 0.03과 0.41이다
- **WHEN** 바뀐 비율 0.62, 압축률 0.99인 백업을 의심으로 판정한다
- **THEN** `reason`은 `62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)`이다
- **AND** `dismissed_by`와 `dismissed_at`은 응답에 없다

#### Scenario: 1%보다 작은 비율

- **WHEN** 바뀐 비율의 평소 값이 0.004인 VM에서 바뀐 비율 0.5인 백업을 의심으로 판정한다
- **THEN** `reason`은 `50% of the disk changed (usual 0.4%)`로 시작한다(1%보다 작은 비율만 소수 한 자리로 쓴다)

#### Scenario: 백업 조회

- **WHEN** 의심으로 판정된 `x1`을 `GET /backups/x1`로 읽는다
- **THEN** 응답의 `status.suspicion.reason`에 같은 문구가 있다

#### Scenario: 판정하지 않은 백업

- **WHEN** 기록이 모자라거나 원래 잘 눌리지 않아 판정하지 않은 백업을 읽는다
- **THEN** `status.suspicion`이 없다

### Requirement: 의심이어도 백업은 끝나고 Task가 경고를 남긴다

백업 Task는 판정 결과나 자동 잠금의 성패와 상관없이 백업을 `ready`로, 자신을 `succeeded`로 끝내고, 의심이면 까닭과 자동 잠금의 결과를 Task의
`status.error`에 경고로 적어야 한다(SHALL).

#### Scenario: 의심 백업의 Task

- **WHEN** `x1`이 의심으로 판정되고 `b4`를 잠근다
- **THEN** Task는 `succeeded`다
- **AND** `status.error`는 `suspicious backup: 88% of the disk changed (usual 6%)`로 시작하는 까닭 뒤에
  `; the last clean backup b4 is locked until <RFC 3339 시각>`을 담는다

#### Scenario: 깨끗한 백업의 Task

- **WHEN** 저장소 백업이 의심이 아니다
- **THEN** 다른 경고가 없으면 Task의 `status.error`는 비어 있다

#### Scenario: 다른 경고가 함께 있다

- **GIVEN** 백업할 때 게스트 에이전트가 파일시스템을 얼리지 못했다
- **WHEN** 그 백업이 의심으로 판정된다
- **THEN** `status.error`는 `guest agent did not freeze file systems`로 시작하고 `; ` 뒤에 `suspicious backup: …`이 이어진다

#### Scenario: 자동 잠금 실패

- **WHEN** 마지막 깨끗한 백업에 잠금을 쓰지 못한다(그새 지워짐, 10번 모두 다른 쓰기와 겹침)
- **THEN** 백업은 의심 판정을 담은 채 `ready`로 끝난다
- **AND** `status.error`의 까닭 뒤에 `; cannot lock the last clean backup: <오류>`가 붙는다

#### Scenario: 백업 목록을 읽지 못한다

- **WHEN** 판정할 때 클러스터의 백업 목록을 읽지 못한다
- **THEN** 판정하지 않고 백업을 끝내며 노드 로그에만 경고를 남긴다

### Requirement: 의심이면 마지막 깨끗한 백업을 14일 잠근다

백업 Task는 의심으로 판정하면 같은 VM의 같은 저장소에 있는 의심이 아닌 앞선 `ready` 백업 가운데 가장 늦게 만든 것의 `status.locked_until`을 지금부터
14일 뒤로 쓰되, 이미 그 시각이나 그 뒤까지로 적혀 있으면 끝 시각과 까닭을 그대로 두어야 한다(SHALL).

#### Scenario: 마지막 깨끗한 백업의 잠금

- **GIVEN** 깨끗한 `b1`~`b4`가 있고 잠금 정책은 없다
- **WHEN** `x1`이 의심으로 판정된다
- **THEN** `b4`의 `status.locked_until`은 판정한 때부터 14일 뒤이고 `lock_reason`은 `last clean backup before suspicious x1`이다
- **AND** `GET /backups/b4`의 `status.lock.source`는 `auto`이고 `b3`은 잠기지 않는다

#### Scenario: 자동으로 잠긴 백업 지우기

- **WHEN** 관리자가 `DELETE /backups/b4`를 부른다
- **THEN** 409 `backup_locked`이고 문구에 `last clean backup before suspicious x1`이 있다

#### Scenario: 더 긴 손 잠금이 있다

- **GIVEN** 관리자가 `b4`를 60일 잠갔다
- **WHEN** `x1`이 의심으로 판정된다
- **THEN** `b4`의 `locked_until`과 까닭 `manual by admin`은 그대로다

#### Scenario: 더 짧은 손 잠금이 있다

- **GIVEN** 관리자가 `b4`를 3일 잠갔다
- **WHEN** `x1`이 의심으로 판정된다
- **THEN** `b4`의 `locked_until`은 지금부터 14일 뒤로 늘고 `lock_reason`은 `last clean backup before suspicious x1`로 바뀐다

#### Scenario: 저장소의 잠금 정책이 더 길다

- **GIVEN** 저장소의 잠금 정책이 30일이고 `b4`를 하루 전에 떴다
- **WHEN** `x1`이 의심으로 판정된다
- **THEN** `b4`의 `status.locked_until`은 판정한 때부터 14일 뒤이고 `lock_reason`은 `last clean backup before suspicious x1`이다
- **AND** `GET /backups/b4`의 `status.lock`은 더 늦은 정책의 끝(29일 뒤)이고 `source`는 `policy`다

#### Scenario: 의심이 이어진다

- **GIVEN** `x1` 때문에 `b4`가 자동으로 잠겼다
- **WHEN** 다음 백업 `x2`도 의심으로 판정된다
- **THEN** `b4`의 `locked_until`은 `x2`를 판정한 때부터 14일 뒤로 늘고 앞당겨지지 않는다

### Requirement: 다른 상태 쓰기는 의심 판정을 지우지 않는다

클러스터는 백업 상태의 다른 칸을 고치거나 상태를 새로 쓸 때 이미 있는 `status.suspicion`을 그대로 두어야 한다(SHALL).

#### Scenario: 검증과 부팅 검증

- **GIVEN** 의심으로 판정된 백업 `x1`이 있다
- **WHEN** 저장소 검증이 `status.verify`를, 복구 시험이 `status.boot_check`를 쓴다
- **THEN** `status.suspicion`은 그대로다

#### Scenario: 시점 되돌리기로 되살아난 백업

- **GIVEN** 의심으로 판정된 뒤 저장소에서 사라져 `failed`가 된 백업이 있다
- **WHEN** 저장소를 되돌려 그 백업이 `ready`로 되살아난다
- **THEN** `status.verify`는 비지만 `status.suspicion`은 그대로다

### Requirement: 관리자가 의심 백업을 오탐으로 표시한다

API는 `POST /backups/{key}/actions/dismiss-suspicion`을 받으면 그 백업의 의심 판정에 표시한 사용자 `dismissed_by`와 시각 `dismissed_at`을 적고 백업을 200으로
돌려주며, 이미 표시한 백업이면 바꾸지 않고 200으로 답해야 한다(SHALL).

#### Scenario: 오탐으로 표시

- **WHEN** 관리자 `admin`이 의심 백업 `x1`에 `POST /backups/x1/actions/dismiss-suspicion`을 본문 없이 부른다
- **THEN** 200이고 응답의 `status.suspicion.dismissed_by`는 `admin`, `dismissed_at`은 유닉스 초다
- **AND** 판정의 까닭과 값은 지워지지 않는다

#### Scenario: 감사 기록

- **WHEN** `x1`을 처음 오탐으로 표시한다
- **THEN** 감사 기록의 설명은 `backup dismiss-suspicion x1 (<판정의 까닭>)`이다

#### Scenario: 거듭 표시

- **WHEN** 이미 표시한 `x1`에 같은 요청을 다시 보낸다
- **THEN** 200이고 `dismissed_at`은 처음 값 그대로다

#### Scenario: 표시는 거두지 못한다

- **WHEN** 오탐으로 표시한 `x1`을 다시 의심으로 돌리거나 판정이 없는 백업을 손으로 의심으로 표시하려 한다
- **THEN** 그런 API 경로가 없으므로 `x1`의 `dismissed_by`와 `dismissed_at`은 백업을 지울 때까지 남는다

#### Scenario: 없는 백업

- **WHEN** 없는 이름으로 부른다
- **THEN** 404 `not_found`다

#### Scenario: 다른 쓰기와 계속 겹친다

- **WHEN** 표시를 쓰는 동안 백업이 10번 모두 다른 쓰기로 바뀐다
- **THEN** 409 `busy`다

### Requirement: 의심 판정이 없는 백업은 오탐으로 표시할 수 없다

API는 오탐 표시를 받은 백업에 의심 판정이 없으면 409 `backup_not_suspicious`로 거절해야 한다(SHALL).

#### Scenario: 깨끗한 백업

- **WHEN** 관리자가 의심 판정이 없는 `b1`에 `POST /backups/b1/actions/dismiss-suspicion`을 부른다
- **THEN** 409 `backup_not_suspicious`이고 문구는 `backup "b1" is not marked suspicious`다

### Requirement: 오탐 표시에는 루트의 잠금 권한이 든다

API는 오탐 표시를 부른 주체가 루트에서 `backup.lock`을 갖지 않으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: operator

- **WHEN** 전역 역할이 `operator`인 사용자가 의심 백업에 오탐 표시를 부른다
- **THEN** 403이다

#### Scenario: 폴더에서만 받은 권한

- **GIVEN** 백업한 VM의 폴더에서만 `backup.lock`이 든 역할을 받은 사용자
- **WHEN** 그 VM의 의심 백업에 오탐 표시를 부른다
- **THEN** 403이다

### Requirement: 오탐으로 표시한 백업은 다시 깨끗한 백업으로 센다

백업 Task는 오탐으로 표시한 백업을 다음 판정의 기준과 자동 잠금의 대상에 다시 넣고, 표시 전에 건 자동 잠금은 그대로 두어야 한다(SHALL).

#### Scenario: 평소 값이 오른다

- **GIVEN** 깨끗한 `b1`~`b4`와 오탐으로 표시한 `x1`, `x2`가 있다
- **WHEN** 같은 정도로 디스크를 무작위 데이터로 덮어쓰고 `x3`을 뜬다
- **THEN** 바뀐 비율의 평소 값이 올라 `x3`은 의심이 아니고 Task의 `status.error`도 비어 있다

#### Scenario: 자동 잠금은 남는다

- **GIVEN** `x1` 때문에 `b4`가 자동으로 잠겼다
- **WHEN** `x1`을 오탐으로 표시한다
- **THEN** `b4`의 `locked_until`과 `lock_reason`은 바뀌지 않는다

### Requirement: 의심 판정은 복원과 지우기를 막지 않는다

API는 백업에 의심 판정이 있다는 까닭으로 복원이나 지우기 요청을 거절하지 않아야 한다(SHALL).

#### Scenario: 의심 백업 복원

- **WHEN** 권한이 있는 사용자가 의심 백업 `x1`에 `POST /backups/x1/restore`를 부르고 다른 검사를 모두 지난다
- **THEN** 여느 백업처럼 202이고 응답에 의심 경고는 없다

#### Scenario: 의심 백업 지우기

- **GIVEN** `x1`은 의심 백업이고 잠기지 않았다
- **WHEN** `DELETE /backups/x1`을 부르고 다른 검사를 모두 지난다
- **THEN** 202다

### Requirement: 경보 backup_suspicious는 표시하거나 지울 때까지 울린다

리더는 조건 `backup_suspicious`인 켜진 규칙마다 오탐으로 표시하지 않은 의심 백업 하나하나를 대상으로 경보를 울리고, 그 백업을 오탐으로
표시하거나 지우면 경보를 풀어야 한다(SHALL).

#### Scenario: 의심 백업마다 울린다

- **GIVEN** 조건이 `backup_suspicious`이고 심각도가 `critical`인 규칙이 있다
- **WHEN** 깨끗한 `web-1`과 의심 백업 `web-2`가 있다
- **THEN** 대상이 백업 `web-2`인 경보 하나가 `firing`이 된다
- **AND** 보낸 알림의 자세한 글은 `Backup web-2 of VM web looks like ransomware: <판정의 까닭>`이다

#### Scenario: 오탐으로 표시하면 풀린다

- **WHEN** `web-2`를 오탐으로 표시한다
- **THEN** 다음 평가들에서 경보가 없어지고 `resolved` 알림을 보낸다

#### Scenario: 백업을 지우면 풀린다

- **WHEN** 울리고 있는 `web-2`를 지운다
- **THEN** 경보가 없어지고 풀림 알림의 자세한 글은 `The backup was deleted.`다

#### Scenario: 저장소에서 사라진 의심 백업

- **GIVEN** 경보가 울리고 있고 잠기지 않은 `web-2`의 스냅샷이 저장소에서 사라져 시점 되돌리기가 `web-2`를 `failed`로 바꿨다
- **WHEN** 리더가 다시 평가한다
- **THEN** 경보는 계속 울린다
- **AND** 관리자가 `failed`인 `web-2`에 오탐 표시를 부르면 200이고 경보가 풀린다

### Requirement: 의심 백업 조건은 노드와 VM으로 거르지 않는다

API는 조건이 `backup_suspicious`인 경보 규칙에 `nodes`나 `vms`가 비어 있지 않으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 거르기를 넣은 규칙

- **WHEN** 조건이 `{"kind": "backup_suspicious"}`인 규칙에 `nodes: ["n1"]` 또는 `vms: ["web"]`를 넣는다
- **THEN** 규칙 검사가 거절하고 두 칸을 비우면 받아들인다

### Requirement: CLI 백업 목록은 의심을 SUSPECT 열로 보인다

`orbivisorctl backup list`는 SUSPECT 열에 의심 백업이면 `yes`, 오탐으로 표시했으면 `dismissed`, 의심 판정이 없으면 `-`를 보여야 한다(SHALL).

#### Scenario: 세 값

- **WHEN** 의심 백업, 오탐으로 표시한 백업, 판정이 없는 백업을 목록에 보인다
- **THEN** SUSPECT는 차례로 `yes`, `dismissed`, `-`다

### Requirement: CLI로 오탐을 표시한다

`orbivisorctl`의 `backup dismiss-suspicion` 명령은 받은 백업 하나에 확인을 묻지 않고 오탐 표시 요청을 보내고, 서버가 거절하면 그 문구로 실패해야
한다(SHALL).

#### Scenario: 표시 성공

- **WHEN** `orbivisorctl backup dismiss-suspicion b1`을 부른다
- **THEN** `POST /api/v1/backups/b1/actions/dismiss-suspicion`을 보낸다
- **AND** `backup b1 is marked as a false positive; its alert clears and it counts as a usual backup again`을 출력한다

#### Scenario: JSON 출력

- **WHEN** `--output json`을 준다
- **THEN** 문구 대신 응답의 백업을 JSON으로 출력한다

#### Scenario: 서버의 거절

- **WHEN** 서버가 409 `backup_not_suspicious`로 답한다
- **THEN** 명령은 `not marked suspicious`가 든 오류로 끝난다

### Requirement: 웹은 의심 백업을 목록과 상세에 드러낸다

웹 백업 화면은 오탐으로 표시하지 않은 의심 백업의 이름 옆에 의심 표시를 보이고 의심 백업만 거를 수 있게 하며, 상세 서랍에 이번 값과 평소 값,
자동으로 잠근 백업, 다음 할 일을 보여야 한다(SHALL).

#### Scenario: 목록의 표시와 거르기

- **GIVEN** 백업 `web-0`, `web-1`과 의심 백업 `web-2`가 있다
- **WHEN** 백업 화면을 열고 "잠금·의심" 거르기에서 의심을 고른다
- **THEN** `web-2`의 이름 옆에 의심 표시가 있고 거른 뒤에는 `web-2`만 남는다
- **AND** 표시의 설명은 서버의 영어 `reason`이 아니라 같은 값을 화면 언어의 백분율로 쓴 문장이다(압축률 0.99는 `99%`)

#### Scenario: 상세 서랍

- **GIVEN** `web-2` 때문에 `web-1`이 자동으로 잠겼다
- **WHEN** 관리자가 `web-2`의 상세 서랍을 연다
- **THEN** 바뀐 비율과 압축 뒤 남은 크기가 평소 값과 함께 막대로 보인다
- **AND** `web-1`이 언제까지 자동으로 잠겼는지와 다음 할 일 목록, `web-1`에서 복원하는 단추가 보인다
- **AND** 복원하는 단추는 `backup.restore`와 `vm.create`를 어디서든 가진 사용자에게만 보인다

#### Scenario: 자동 잠금이 아닌 잠금

- **GIVEN** 마지막 깨끗한 백업 `web-1`의 지금 잠금이 저장소 정책에서 온 것이다
- **WHEN** `web-2`의 상세 서랍을 연다
- **THEN** `web-1`을 자동으로 잠갔다고 쓰지 않는다

#### Scenario: VM 상세의 백업 탭

- **WHEN** 의심 백업이 있는 VM의 상세에서 백업 탭을 연다
- **THEN** 의심 표시와 상세 서랍은 백업 화면과 같고 "잠금·의심" 거르기는 없다

### Requirement: 웹은 의심 백업을 복원할 때 경고한다

웹 복원 대화상자는 오탐으로 표시하지 않은 의심 백업을 고르면 랜섬웨어 의심 경고와 까닭을 보이고, 같은 VM과 대상의 앞선 깨끗한 백업이 있으면 그
백업으로 바꾸는 단추를 내되 복원을 막지는 않아야 한다(SHALL).

#### Scenario: 깨끗한 백업으로 바꾸기

- **GIVEN** 의심 백업 `web-2`보다 먼저 만든 깨끗한 백업 `web-1`이 있다
- **WHEN** `web-2`의 복원 대화상자를 열고 "마지막 깨끗한 백업(web-1)으로 바꾸기"를 누른다
- **THEN** 처음에는 경고가 보이고, 누른 뒤에는 `web-1`의 복원 대화상자가 경고 없이 보인다

#### Scenario: 앞선 깨끗한 백업이 없다

- **WHEN** 앞선 깨끗한 백업이 없는 의심 백업의 복원 대화상자를 연다
- **THEN** 바꾸는 단추 대신 앞선 깨끗한 백업이 없다는 글을 보이고 복원 단추는 그대로 쓸 수 있다

### Requirement: 웹의 오탐 표시는 권한이 있는 사람에게 확인을 받아 보낸다

웹 백업 상세 서랍은 오탐으로 표시하지 않은 의심 백업에서 루트 `backup.lock`이 있는 사용자에게만 오탐 표시 단추를 보이고, 확인 대화상자를 거친
뒤에만 요청을 보내야 한다(SHALL).

#### Scenario: 관리자가 표시한다

- **WHEN** 관리자가 `web-2`의 서랍에서 오탐 표시를 누르고 확인한다
- **THEN** 확인 글은 자동 잠금이 남는다고 알리고, 확인한 뒤 서랍에 누가 언제 표시했는지가 보이며 단추는 없어진다

#### Scenario: 권한이 없는 사용자

- **WHEN** 전역 역할이 `operator`인 사용자가 `web-2`의 서랍을 연다
- **THEN** 의심 칸은 보이지만 오탐 표시 단추는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 저장소 백업 Task가 새로 뜬 백업만 판정한다 | `crates/orbivisor-api/src/tasks/backup_store.rs::backup` `crates/orbivisor-api/src/backup_suspicion.rs::check` `crates/orbivisor-api/src/tasks/backup.rs::backup` `crates/orbivisor-api/src/tasks/backup_store.rs::convert` `crates/orbivisor-api/src/tasks/backup_store.rs::copy` `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 모든 노드가 기능을 알릴 때만 탐지를 쓴다 | `crates/orbivisor-api/src/backup_suspicion.rs::check` `crates/orbivisor-api/src/backup_suspicion.rs::dismiss_suspicion` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/node.rs::BACKUP_SUSPICION` | `crates/orbivisor-api/tests/backup_suspicion.rs::auto_locks_never_shorten_and_wait_for_every_node` `crates/orbivisor-api/tests/alerts.rs::suspicion_rules_wait_for_backup_suspicion` | 시험 |
| 바뀐 비율과 압축률을 신호로 쓴다 | `crates/orbivisor-types/src/backup_suspicion.rs::from_stats` `crates/orbivisor-types/src/backup_suspicion.rs::MIN_RATIO_BYTES` `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk` `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup` `crates/orbivisor-store/src/format/chunk.rs::seal` `crates/orbivisor-driver/src/storage.rs::nbd_source_args` | `crates/orbivisor-types/src/backup_suspicion.rs::samples_from_stats` | 시험 |
| 기준은 같은 VM과 저장소의 앞선 깨끗한 백업이다 | `crates/orbivisor-api/src/backup_suspicion.rs::judge` `crates/orbivisor-api/src/backup_suspicion.rs::earlier_clean` `crates/orbivisor-api/src/backup_suspicion.rs::is_clean` `crates/orbivisor-types/src/backup_suspicion.rs::from_stats` `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` | `crates/orbivisor-api/src/backup_suspicion.rs::the_baseline_is_earlier_clean_task_backups_of_the_vm_in_the_store` `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 평소 값은 최근 10개의 중앙값이다 | `crates/orbivisor-types/src/backup_suspicion.rs::assess` `crates/orbivisor-types/src/backup_suspicion.rs::median` `crates/orbivisor-types/src/backup_suspicion.rs::HISTORY` | `crates/orbivisor-types/src/backup_suspicion.rs::baseline_is_the_median_of_the_last_ten` | 시험 |
| 기록이 3개보다 적으면 판정하지 않는다 | `crates/orbivisor-types/src/backup_suspicion.rs::assess` `crates/orbivisor-types/src/backup_suspicion.rs::MIN_HISTORY` | `crates/orbivisor-types/src/backup_suspicion.rs::too_little_history_is_not_judged` `crates/orbivisor-api/tests/backup_suspicion.rs::too_little_history_is_not_assessed` | 시험 |
| 원래 잘 눌리지 않는 VM은 판정하지 않는다 | `crates/orbivisor-types/src/backup_suspicion.rs::assess` `crates/orbivisor-types/src/backup_suspicion.rs::MAX_BASELINE_RATIO` | `crates/orbivisor-types/src/backup_suspicion.rs::incompressible_vms_are_not_judged` `crates/orbivisor-api/tests/backup_suspicion.rs::incompressible_vms_are_not_assessed` | 시험 |
| 바뀐 비율과 압축률이 함께 문턱을 넘어야 의심이다 | `crates/orbivisor-types/src/backup_suspicion.rs::assess` `crates/orbivisor-types/src/backup_suspicion.rs::CHANGE_FACTOR` `crates/orbivisor-types/src/backup_suspicion.rs::MIN_CHANGE` `crates/orbivisor-types/src/backup_suspicion.rs::INCOMPRESSIBLE_RATIO` | `crates/orbivisor-types/src/backup_suspicion.rs::thresholds_are_inclusive` `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 의심 판정은 백업 상태에 까닭과 함께 남는다 | `crates/orbivisor-types/src/backup_suspicion.rs::Suspicion` `crates/orbivisor-types/src/backup_suspicion.rs::reason` `crates/orbivisor-types/src/backup_suspicion.rs::percent` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-types/src/backup_suspicion.rs::ransomware_is_suspicious_with_a_reason` `crates/orbivisor-types/src/backup_suspicion.rs::suspicion_json_round_trips_and_omits_dismissal` `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 의심이어도 백업은 끝나고 Task가 경고를 남긴다 | `crates/orbivisor-api/src/backup_suspicion.rs::check` `crates/orbivisor-api/src/backup_suspicion.rs::auto_lock` `crates/orbivisor-api/src/tasks/backup_store.rs::backup` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 의심이면 마지막 깨끗한 백업을 14일 잠근다 | `crates/orbivisor-api/src/backup_suspicion.rs::auto_lock` `crates/orbivisor-api/src/backup_suspicion.rs::AUTO_LOCK_DAYS` `crates/orbivisor-types/src/backup_lock.rs::auto_reason` `crates/orbivisor-types/src/backup_lock.rs::effective_lock` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` `crates/orbivisor-api/tests/backup_suspicion.rs::auto_locks_never_shorten_and_wait_for_every_node` | 시험 |
| 다른 상태 쓰기는 의심 판정을 지우지 않는다 | `crates/orbivisor-api/src/backup_locks.rs::keep_lock` `crates/orbivisor-api/src/tasks/store_tasks.rs::record_verify` `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups` `crates/orbivisor-api/src/recovery_checks/scheduler.rs::record_boot` | — | 코드 |
| 관리자가 의심 백업을 오탐으로 표시한다 | `crates/orbivisor-api/src/backup_suspicion.rs::dismiss_suspicion` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 의심 판정이 없는 백업은 오탐으로 표시할 수 없다 | `crates/orbivisor-api/src/backup_suspicion.rs::dismiss_suspicion` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 오탐 표시에는 루트의 잠금 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz/mod.rs::require_root` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` | 시험 |
| 오탐으로 표시한 백업은 다시 깨끗한 백업으로 센다 | `crates/orbivisor-api/src/backup_suspicion.rs::is_clean` `crates/orbivisor-api/src/backup_suspicion.rs::earlier_clean` `crates/orbivisor-api/src/backup_suspicion.rs::dismiss_suspicion` | `crates/orbivisor-api/tests/backup_suspicion.rs::an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup` `crates/orbivisor-api/src/backup_suspicion.rs::clean_means_no_suspicion_or_dismissed` | 시험 |
| 의심 판정은 복원과 지우기를 막지 않는다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/backups.rs::delete_backup` | — | 코드 |
| 경보 backup_suspicious는 표시하거나 지울 때까지 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::suspicion_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-types/src/alert.rs::BackupSuspicious` | `crates/orbivisor-api/tests/alerts.rs::suspicious_backups_fire_until_dismissed` `crates/orbivisor-types/src/alert.rs::backup_suspicious_condition` | 시험 |
| 의심 백업 조건은 노드와 VM으로 거르지 않는다 | `crates/orbivisor-types/src/alert.rs::forbids_nodes` `crates/orbivisor-types/src/alert.rs::about_vms` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-types/src/alert.rs::backup_suspicious_condition` | 시험 |
| CLI 백업 목록은 의심을 SUSPECT 열로 보인다 | `crates/orbivisorctl/src/backup_store.rs::suspect_cell` `crates/orbivisorctl/src/cli.rs::backup_row_at` | `crates/orbivisorctl/src/cli.rs::backup_rows_show_locks_and_suspicion` | 시험 |
| CLI로 오탐을 표시한다 | `crates/orbivisorctl/src/backup_store.rs::backup_dismiss_suspicion` | `crates/orbivisorctl/src/cli.rs::backup_dismiss_suspicion_posts_the_action` | 시험 |
| 웹은 의심 백업을 목록과 상세에 드러낸다 | `web/src/backups/BackupGuard.tsx::SuspectBadge` `web/src/backups/BackupGuard.tsx::SuspicionSignals` `web/src/backups/BackupTable.tsx::BackupTable` `web/src/backups/BackupSheet.tsx::BackupSheet` `web/src/backups/locks.ts::isSuspicious` `web/src/backups/VmBackups.tsx::VmBackups` | `web/src/backups/guard.test.tsx` | 시험 |
| 웹은 의심 백업을 복원할 때 경고한다 | `web/src/backups/BackupTable.tsx::RestoreDialog` `web/src/backups/locks.ts::lastCleanBackup` | `web/src/backups/guard.test.tsx` `web/src/backups/locks.test.ts` | 시험 |
| 웹의 오탐 표시는 권한이 있는 사람에게 확인을 받아 보낸다 | `web/src/backups/BackupSheet.tsx::BackupSheet` `web/src/backups/BackupGuard.tsx::DismissDialog` | `web/src/backups/guard.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-30-ransomware-resilient-backup-design.md` 5절과 계획 78(78-4 탐지, 78-5 CLI, 78-6 웹)이 신호·문턱·자동 잠금·경보·
    오탐 표시와 기능 `backup-suspicion`을 만들었다. 문턱은 상수이고 설정은 없다.
  - 계획 79가 기본 안전 규칙 `default-backup-suspicious`를 깔았고(`alert-defaults`), 계획 108이 의심 판정으로 복구 지점을 자르는 찾기를
    더했다(`recovery-checks`).
- **실기 확인**: 실기 기록은 둘이고 모두 꺼진 VM이다.
  - 계획 78의 실행 후 기록(`docs/superpowers/plans/2026-11-30-plan78-ransomware-backup.md`, 2026-11-30 실험실)은 꺼진 VM `sus78`의 다섯째 저장소 백업이 의심으로
    판정되고, 앞 백업이 14일 잠겨 지우기가 409로 막히고, 경보가 울렸다가 오탐 표시 뒤 풀린 것과 웹의 의심 표시·상세 서랍을 적었다.
  - 계획 108의 실험실 기록(`docs/superpowers/plans/2026-12-15-plan108-recovery-check.md`)도 의심 판정과 자동 잠금을 한 번 더 적었다. 켠 VM의 저장소 백업이 그때의
    빌드에서 실패해 VM을 끄고 백업했다고 밝혔다. 켜진 VM과 증분 백업의 판정을 실기로 본 기록은 찾지 못했다(통합 시험의 켜진 VM은 가짜 하이퍼바이저다). 두 문서는 이
    판정을 확인하지 못했다고 적지는 않아 `(실기 미확인)`을 붙이지 않았다.
  - 계획 78의 같은 기록은 "실험실 S3 되돌리기는 하지 않음(CI SeaweedFS가 맡음)"이라고 밝혔다. 되돌리기를 거치는 시나리오 "시점 되돌리기로 되살아난 백업", "저장소에서 다시
    만든 백업", "저장소에서 사라진 의심 백업"은 실기로 확인되지 않았다. 세 요구사항의 주된 흐름은 되돌리기가 아니어서 근거 칸에는 `(실기 미확인)`을 붙이지 않았다. 되돌리기 자체는
    `backup-store-dr`이 다룬다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md#의심-백업-탐지` 기준 — 앞선 백업이 "3개가 안 되면 판정하지 않는다" — 코드는 최근 10개 안에 압축률을 잰 백업도 3개 있어야
    판정한다. 새로 올린 데이터가 1 MiB보다 적은 백업은 압축률이 없으므로, 최근 10개 가운데 8개가 그런 VM은 백업이 많아도 판정하지 않는다.
    앵커 — `crates/orbivisor-types/src/backup_suspicion.rs::assess`.
  - 같은 절 기준 — "같은 VM·같은 저장소의 앞선 `ready` 백업 가운데 의심이 아닌 최근 10개" — 코드는 옮기거나 복사하거나 받은 백업과
    `new_raw_bytes`가 없는 백업도 뺀 뒤의 10개를 본다. 계획 78의 실행 후 기록이 "설계와 다르게 한 것"으로 적었으므로 의도이고 안내서만 뒤처졌다. 앵커 — `crates/orbivisor-api/src/backup_suspicion.rs::judge`.
  - 같은 절 경보 — 조건 `backup_suspicious`는 "규칙을 만들어야 알린다" — 리더가 기본 안전 규칙 `default-backup-suspicious`(critical, 대상 없음)를 깔므로
    규칙을 만들지 않아도 화면에는 울리고, 밖으로 알리는 것도 새 규칙 없이 그 기본 규칙에 대상을 붙이면 된다. `docs/guide/cluster.md#기본-안전-규칙`은 맞다.
    앵커 — `crates/orbivisor-types/src/alert.rs::default_safety_rules`.
  - 설계 5.1절과 `Assessment::kind`의 주석 — 기록이 모자라면 `assessment: insufficient_history`를 남기고 이름을 "결과 문구·Task 결과"에 쓴다 — 코드는
    노드의 debug 로그에만 쓰고 API·Task·CLI·웹에는 내지 않는다. 앵커 — `crates/orbivisor-api/src/backup_suspicion.rs::check`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 저장소 백업 Task가 새로 뜬 백업만 판정한다: "꺼진 VM과 증분 백업", "백업 풀에 뜬 백업", "새로 뜨지 않은 저장소 백업".
  - 기준은 같은 VM과 저장소의 앞선 깨끗한 백업이다: "저장소에서 다시 만든 백업".
  - 바뀐 비율과 압축률을 신호로 쓴다: "이미 저장소에 있던 청크"(시험은 바뀐 청크 하나만 `new_raw_bytes`에 드는 것을 본다), "디스크가 여럿인 VM",
    "0으로 채운 청크와 거듭 나온 청크", "암호화 저장소와 암호화 VM"(켜진 VM의 읽기는 `docs/guide/encryption.md`의 "QEMU가 푼 평문을 읽는다"에 기댔고 드라이버를 끝까지 따라가지 않았다), 바뀐 비율을 1로 자르는 것.
  - 의심이어도 백업은 끝나고 Task가 경고를 남긴다: "다른 경고가 함께 있다", "자동 잠금 실패", "백업 목록을 읽지 못한다".
  - 바뀐 비율과 압축률이 함께 문턱을 넘어야 의심이다: "평소에 3분의 1 넘게 바뀌는 VM"의 값(통합 시험의 `x3`은 평소 값 0.469에서 같은 까닭으로 깨끗한 것을 본다).
  - 의심이면 마지막 깨끗한 백업을 14일 잠근다: "더 짧은 손 잠금이 있다", "저장소의 잠금 정책이 더 길다", "의심이 이어진다"에서 끝 시각이 늘어나는 것(시험은 앞당겨지지 않는 것만 본다).
  - 관리자가 의심 백업을 오탐으로 표시한다: "없는 백업", "다른 쓰기와 계속 겹친다", "표시는 거두지 못한다", 판정의 까닭과 값이 지워지지 않는 것. 감사 설명은 시험이 앞부분 `backup dismiss-suspicion x1`만 본다.
  - 의심 판정이 없는 백업은 오탐으로 표시할 수 없다: 오류 문구(시험은 상태와 코드만 본다).
  - 오탐 표시에는 루트의 잠금 권한이 든다: "폴더에서만 받은 권한". operator의 시험은 상태 403만 본다.
  - 오탐으로 표시한 백업은 다시 깨끗한 백업으로 센다: "자동 잠금은 남는다"(웹 시험은 확인 글에 그 말이 있는지만 본다), 자동 잠금의 대상이 되는 것.
  - 경보 backup_suspicious는 표시하거나 지울 때까지 울린다: "백업을 지우면 풀린다", "저장소에서 사라진 의심 백업", 알림 글의 앞부분(시험은 백업 이름과 까닭이 든 것만 본다).
  - 의심 백업 조건은 노드와 VM으로 거르지 않는다: HTTP 400(시험은 규칙 검사 함수의 오류만 본다).
  - CLI로 오탐을 표시한다: "JSON 출력".
  - 웹은 의심 백업을 목록과 상세에 드러낸다: "VM 상세의 백업 탭", 복원 권한이 없으면 복원하는 단추가 없는 것.
  - 웹은 의심 백업을 복원할 때 경고한다: "앞선 깨끗한 백업이 없다".
- **다루지 않는 것**:
  - 의심 판정과 공격 시각으로 백업 목록을 잘라 복구 지점을 권하기, 복구 시험, 격리 복원 — `recovery-checks`
  - 실제 잠금의 셈(`status.lock`), 잠긴 백업의 지우기 거절, 손 잠금, 저장소·풀의 잠금 정책, 권한 `backup.lock` — `backup-locks`
  - 백업 만들기·지우기의 나머지 검사, `/backups` 화면, `status.store_stats` — `backups`, 복원의 나머지 검사 — `backup-restore`, 증분의 base — `incremental-backups`,
    저장소의 청크·압축·암호화 — `backup-stores`
  - 보존 규칙(의심 백업도 여느 `ready` 백업처럼 센다) — `backup-jobs`, 검증 — `backup-store-upkeep`, 저장소 가져오기와 시점 되돌리기 — `backup-store-dr`
  - 저장소 사이 복사·옮기기·받은 사본 — `backup-copies`, DR 계획의 복구 지점(검증에 실패한 백업만 빼고 의심 판정은 보지 않는다) — `dr-plans`, 파일 단위 복원 — `file-restore`
  - 경보 규칙의 공통 칸과 조건 트리 — `alert-rules`, 평가 주기·풀림 기다림·무음 — `alerts`, 기본 규칙 `default-backup-suspicious` — `alert-defaults`
  - 감사 한 줄의 꼴 — `audit-recording`, 루트 권한의 계산 — `effective-permissions`(권한 플러그인을 쓸 때 루트 규칙 경로가 열리는 것은 대장 `Q-777`이고 오탐
    표시도 그 꼴의 경로다)
  - 홈 보호 타일의 지난 24시간 의심 백업 수 — `home-attention`, AI 도구의 백업 목록에 붙는 의심 표시 — `ai-tools`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 의심 백업의 사본에 의심 판정이 실리지 않는다(`backup-copies`와 함께 걸림). 지금 동작 — 다른 저장소로 복사한 백업과 다른 클러스터가 받은 사본은 `status.suspicion` 없이
    만들어지고, 받는 요청(`ReceiveRequest`)에도 그 칸이 없다. 저장소 가져오기와 시점 되돌리기가 스냅샷에서 새로 만든 백업도 같다. 그래서 사본은 목록·복원 대화상자·경보에서
    깨끗한 백업으로 보이고, 원본이 지워진 뒤에는 `recovery-checks`의 복구 지점 찾기도 그 사본을 자르지 못하며, 받은 쪽 클러스터에는 처음부터 표시가 없다. 의심하는 까닭 —
    `judge`의 주석은 사본의 통계가 바뀐 양이 아니라서 판정에서 뺀다고만 하고, 원본의 판정을 버리는 까닭은 설계·안내서에 없다. 앵커 —
    `crates/orbivisor-api/src/tasks/backup_store.rs::copy`, `crates/orbivisor-api/src/backup_receive.rs::receive_store`,
    `crates/orbivisor-api/src/backup_receive.rs::receive_backup`, `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`.
  - 결함 의심: 실패한 백업이 올린 청크 때문에 다음 백업이 깨끗하다고 판정된다. 지금 동작 — 저장소 백업이 청크를 올린 뒤 실패하면 판정 없이 스냅샷만 지우고 청크는 다음 가비지 수집(기본 매일
    05:00 UTC)까지 남는다. 그 전에 다시 뜬 백업은 그 청크를 이미 있던 것으로 세어 바뀐 비율이 작게 나오고, 디스크가 크게 바뀌었어도 의심 표시·자동 잠금·경보가 없으며 다음 판정의
    기준과 "마지막 깨끗한 백업"에 든다. 의심하는 까닭 — 설계·안내서는 이미 있던 청크를 "바뀌지 않은 것"으로 보는데 이 청크는 앞선 `ready` 백업의 것이 아니다. 이 경우를 적은 문서와
    시험을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk`, `crates/orbivisor-api/src/tasks/backup_store.rs::discard`,
    `crates/orbivisor-store/src/store.rs::delete_snapshot`.
  - 결함 의심: 의심 백업이 없어지면 그 뒤의 백업이 깨끗한 복구 지점이 된다(`recovery-checks`와 함께 걸림). 지금 동작 — 복구 지점 찾기는 지금 있는 `ready` 백업의 판정으로만 자를 시각을
    정한다. 오탐으로 표시하지 않은 의심 백업을 손으로나 보존 규칙이 지웠거나 그 백업이 `failed`가 되면 자를 시각이 없어져, 그 뒤에 뜬 판정 없는 백업이 `clean`이 되고 가장 새것을
    권한다. 의심하는 까닭 — 안내서는 의심 뒤의 백업은 암호문을 담으므로 믿지 않는다고 하는데 그 근거가 의심 백업의 상태에만 있다. 보존은 의심 백업을 붙잡지 않고 자동 잠금은 앞의 백업에만
    걸린다. 앵커 — `crates/orbivisor-types/src/recovery_check.rs::recovery_points`, `crates/orbivisor-api/src/backup_jobs.rs::retention_of`.
  - 결함 의심: 검증이나 부팅 검증에 실패한 백업도 "마지막 깨끗한 백업"이 된다. 지금 동작 — 의심 백업 바로 앞의 백업이 `status.verify`나 `status.boot_check`에서 실패했어도 자동 잠금은 그것을
    14일 잠그고 그보다 앞의 온전한 백업은 잠그지 않는다. 웹의 복원 단추와 바꾸기 단추도 그 백업을 권한다. 의심하는 까닭 — 설계는 "같은 저장소, 의심 아님"만 적고 검증 실패를 어떻게 할지는
    적지 않았는데, 복구 지점 찾기는 둘 다 빼고 증분의 base 고르기와 DR의 복구 지점은 검증 실패를 뺀다. 앵커 — `crates/orbivisor-api/src/backup_suspicion.rs::earlier_clean`,
    `web/src/backups/locks.ts::lastCleanBackup`.
  - 결함 의심(표시만): 깨끗한 백업이 잠겨 있는데 의심 백업의 상세 서랍이 자동으로 잠근 백업이 없다고 쓴다(대장 `Q-959`). 지금 동작 — 서랍은 실제 잠금이 `auto`이고 까닭의 이름이 자기와 같은 백업만 찾는다.
    의심이 이어져 둘째 의심이 `lock_reason`의 이름을 바꿨거나, 정책 잠금이 더 길거나, 14일보다 긴 손 잠금이 있으면 찾지 못하고 "앞선 깨끗한 백업이 없었거나 잠그지 못함"이라고
    까닭까지 적으며 직접 잠그라고 한다. 의심하는 까닭 — 자동으로 잠갔다고 말하지 않는 것은 주석과 시험이 정한 의도지만, 괄호 안의 까닭은 세 경우 모두 사실이 아니다. 앵커 —
    `crates/orbivisor-api/src/backup_suspicion.rs::auto_lock`, `web/src/backups/BackupSheet.tsx::BackupSheet`.
  - 의문: 자동 잠금과 웹의 "마지막 깨끗한 백업"이 앞서 의심으로 판정된 백업보다 뒤의 백업을 고를 수 있다. 둘 다 자기에게 의심 판정이 없는 가장 늦은 앞선 백업을 고르고, 그보다 앞에
    오탐으로 표시하지 않은 의심 백업이 있는지는 보지 않는다. 판정한 적 없는 사본도 고른다. 설계 `docs/superpowers/specs/2026-11-30-ransomware-resilient-backup-design.md` 5.2절과
    `docs/guide/backup.md#의심-백업-탐지`의 "의심이면"이 "같은 저장소, 의심 아님"으로 정한 고르기라 결함 의심으로 두지 않았다. 다만
    `docs/superpowers/specs/2026-12-15-recovery-check-design.md` 1.1절은 이 고르기가 더 위험한 백업을 고를 수 있다고 적었고, 계획 108은 고르기를 그대로 둔 채 가장 이른 의심에서 자르는
    찾기를 따로 만들었다. 앵커 — `crates/orbivisor-api/src/backup_suspicion.rs::earlier_clean`, `web/src/backups/locks.ts::lastCleanBackup`.
  - 의문: 판정하지 않은 저장소 백업(기록 부족, 원래 잘 눌리지 않음, 옛 노드가 있음)과 깨끗하다고 판정한 백업을 사용자가 가를 길이 없다. 둘 다 `status.suspicion`이 없다. 설계는 까닭의
    이름을 남기려 했으므로 빠뜨린 것인지 뺀 것인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/backup_suspicion.rs::check`.
  - 의문: 자동 잠금은 감사 기록을 남기지 않고 Task의 경고와 노드 로그에만 남는다(손 잠금은 감사에 남는다). 의도인지 적은 곳을 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/backup_suspicion.rs::auto_lock`.
  - 의문(낮음): 자동 잠금을 쓴 뒤 백업을 `ready`로 쓰기 전에 노드가 멈추면, 다시 뜬 노드가 그 백업을 `failed`로 끝내고 스냅샷을 지운다. 깨끗한 백업은 14일
    잠긴 채 남지만 까닭이 가리키는 의심 백업에는 판정이 없고 경보도 울리지 않는다. 코드로만 확인. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::backup`,
    `crates/orbivisor-api/src/tasks/backup_store.rs::discard`.
  - 의문(낮음): 쓴 데이터가 가상 크기 합의 10%보다 적은 VM은 데이터가 제자리에서 모두 바뀌어도 바뀐 비율이 0.10에 닿지 않아 의심이 나올 수 없다. 식과 문턱은 설계·안내서대로지만
    안내서에 이 한계가 없어 탐지가 되는 줄 알기 쉽다. 코드로만 확인. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::write_backup`,
    `crates/orbivisor-types/src/backup_suspicion.rs::MIN_CHANGE`.
