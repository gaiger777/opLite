# audit-policy

> 기준 main `369fe894` (2026-12-30) · 도메인 access · 계보 계획 151, 193 · 안내서 `docs/guide/access.md#감사-로그`

## Purpose

관리자는 클러스터 설정 `audit`으로 노드마다 감사 로그를 얼마나 보관할지, 쓰지 못하는 노드가 어떤 요청을 받을지 정한다.
노드는 쓰기 실패와 보존 공간 부족을 따로 알린다. 감사 읽기 권한 `audit.read`만으로는 정책을 바꿀 수 없다.

## Requirements

### Requirement: 새 클러스터에는 365일 보존을 한 번만 설정한다

API는 새 클러스터의 설정을 처음 만들 때 `audit.retention_days`를 365일로 두고 기존 설정을 덮지 않아야 한다(SHALL).

#### Scenario: 설정이 없는 새 클러스터

- **WHEN** 초기 설정을 설치한다
- **THEN** `spec.audit.retention_days`가 365이고 쓰기 실패 처리는 기본값 `continue`다
- **AND** 다시 설치해도 설정을 바꾸지 않는다

#### Scenario: 기간을 정한 적 없는 기존 노드

- **WHEN** 업그레이드 뒤 보존 일수가 빠진 기존 설정을 읽는다
- **THEN** 노드는 `max_files`로 보관량을 제한한다

### Requirement: 기간은 90일부터 3650일까지이며 없앨 수 없다

API는 `PATCH /settings`에 `audit.retention_days`가 있으면 90~3650 사이의 정수만 받고 생략하면 기존 값을 유지해야 한다(SHALL).

#### Scenario: 기간 변경과 생략

- **WHEN** 관리자가 90일을 설정하고 이어서 `audit.on_failure`만 바꾼다
- **THEN** 두 응답 모두 200이고 두 번째에도 기간은 90일이다

#### Scenario: 범위 밖과 지우기

- **WHEN** 관리자가 89, 3651, 0 또는 `null`을 보낸다
- **THEN** 처음 정할 때나 정한 뒤에나 400이다

### Requirement: 감사 설정은 지원하는 노드가 모여야 바꾼다

API는 위트니스를 포함한 모든 노드가 `audit-hardening`을 알리지 않으면 기존 `block`을 기간 변경 없이 푸는 경우를 제외하고 `audit` 설정 변경을 거절해야 한다(SHALL).

#### Scenario: 구버전 노드가 섞인 경우

- **WHEN** 관리자가 `audit.on_failure=block`을 요청한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 이미 켠 차단 해제

- **WHEN** 기능을 알리지 않는 노드가 생긴 뒤 기존 `block`을 `continue`로만 바꾼다
- **THEN** 200으로 저장한다

### Requirement: 차단을 켜려면 모든 일반 노드의 감사 상태가 필요하다

API는 `block`을 요청받으면 위트니스 이외의 노드 중 `status.audit`가 없거나 `failing`이 있는 노드가 하나라도 있을 때 변경을 거절해야 한다(SHALL).

#### Scenario: 닻이 아직 없는 노드

- **WHEN** 노드 `node1`의 감사 닻이 생기기 전에 차단을 켠다
- **THEN** 409 `audit_not_ready`다

#### Scenario: 쓰기 실패가 보고된 노드

- **WHEN** `node1`의 닻에 `failing.reason=write`가 있을 때 차단을 켠다
- **THEN** 409 `audit_not_ready`이고 메시지에 `node1`이 들어간다

### Requirement: 계속 모드는 쓰기 실패만으로 요청을 거절하지 않는다

API는 요청을 받은 노드에서 감사 쓰기가 실패해도 `continue`이면 원래의 요청 처리를 계속해야 한다(SHALL).

#### Scenario: 잘못된 요청 본문

- **WHEN** 쓰기 실패 중 관리자가 빈 객체로 `POST /vms`를 보낸다
- **THEN** 요청 검사 결과인 400을 돌려준다

### Requirement: 차단 모드는 요청을 받은 노드의 실패를 본다

API는 공개 경로를 제외하고 인증·경로 권한·토큰 울타리 검사를 지난 감사 대상 요청에 대해 해당 노드가 쓰기 실패 중이고 설정이 `block`이면 차단 해제 예외만 남기고 503으로 거절해야 한다(SHALL).

#### Scenario: SCIM 전용 오류 형식

- **GIVEN** 감사 쓰기에 실패한 노드에서 차단 모드를 쓰고 있다
- **WHEN** 유효한 영역 토큰으로 감사 대상 SCIM 쓰기를 요청한다
- **THEN** 인증 뒤에 감사 차단을 검사하고 503 `application/scim+json`으로 답한다. 오류 본문은 `schemas`·문자열 `status` 값 `"503"`·`detail`을 담는다
- **AND** 이 변환에서 일반 오류의 `audit_unavailable` 코드와 `Retry-After` 헤더는 전달하지 않는다. 공개 SAML 경로는 이 차단 검사 대상에서 제외한다

#### Scenario: 관리자의 변경과 감사에 남기는 읽기

- **WHEN** 쓰기 실패 노드에서 `POST /vms`, `GET /principals`, `GET /nodes/node1/logs` 또는 `GET /usage/export`를 요청한다
- **THEN** 503 `audit_unavailable`이고 `Retry-After` 값은 5다
- **AND** 그 요청은 한 줄씩 적지 않고 거절 수만 올린다

#### Scenario: 먼저 거절되는 요청

- **WHEN** 익명으로 `POST /vms`를 보내거나 `viewer`로 `PATCH /settings`를 보낸다
- **THEN** 각각 401과 403이다

#### Scenario: 로그인과 일반 조회

- **WHEN** 올바른 `POST /auth/login` 또는 권한이 있는 `GET /vms`를 보낸다
- **THEN** 200을 돌려준다

#### Scenario: 변경 메서드를 쓰는 예외

- **WHEN** `POST /vm-checks`, `POST /vm-batch-checks`, `PUT /uploads/{id}` 또는 `PATCH /auth/preferences`를 보낸다
- **THEN** 감사 실패만으로 503이 되지 않는다

### Requirement: 막힌 노드에서는 차단 해제만 단독으로 받는다

API는 차단 중 관리자의 `PATCH /settings` 본문이 1024바이트 이내이고 JSON 값이 정확히 `{"audit":{"on_failure":"continue"}}`이면 차단을 풀도록 요청을 통과시켜야 한다(SHALL).

#### Scenario: 다른 설정을 곁들임

- **WHEN** `continue`와 함께 `web_origins: []`도 보낸다
- **THEN** 503 `audit_unavailable`이다

#### Scenario: 해제 요청 하나

- **WHEN** `audit.on_failure`만 `continue`로 바꾼다
- **THEN** 200이고 쓰기가 복구된 뒤 해제 요청의 감사 줄이 남는다

#### Scenario: 공백을 포함한 본문 길이

- **WHEN** 해제 JSON의 크기가 1025바이트다
- **THEN** 차단 상태에서 503으로 거절한다

### Requirement: 동기화되지 않은 줄은 같은 바이트로 다시 쓴다

노드는 감사 파일 쓰기나 동기화에 실패하면 마지막으로 디스크에 내린 위치 이후의 줄을 메모리에 두고 다시 쓰기를 시도해야 한다(SHALL).

#### Scenario: 동기화 도중 실패

- **WHEN** 순번 2까지 내린 뒤 3과 4의 `sync_data`에 실패하고 파일 끝에 찌꺼기가 남는다
- **THEN** 머리는 2에 머문다
- **AND** 복구할 때 끝을 잘라 3과 4를 바이트 그대로 다시 쓰고 동기화되면 머리는 4다

#### Scenario: 재시도 간격과 종료

- **WHEN** 쓰기 실패 상태가 이어진다
- **THEN** 1초마다 복구를 시도하고 정상 종료 요청에도 한 번 시도한다
- **AND** 끝내 실패하면 메모리에서 기다리던 줄의 보존은 보장되지 않는다

### Requirement: 쓰기 실패 중 밀린 항목과 거절 횟수를 따로 남긴다

노드는 쓰지 못한 동안 새 항목을 한도까지 순서대로 보관하고 복구할 때 실패 정보와 버린 수를 밀린 항목보다 먼저 기록해야 한다(SHALL).

#### Scenario: 재시도 중 여섯 줄이 더 들어옴

- **GIVEN** 시험의 밀린 항목 한도는 4개이고 기본값은 10,000개다
- **WHEN** 실패한 첫 줄 뒤로 6줄이 들어오고 요청 1건은 거절된 뒤 쓰기가 복구된다
- **THEN** 첫 줄 다음에 `audit.recovered`가 `reason=write`, `since`, `refused_requests=1`을 담는다
- **AND** `audit.dropped`에 `2 entries dropped`를 적고 밀린 4줄을 적는다

### Requirement: 전송 대기열 넘침은 절반 미만이 되면 풀린다

노드는 쓰기 스레드로 보내는 대기열이 가득 차면 `overflow`로 표시하고 대기 중인 수가 한도의 절반 미만으로 줄어야 해제해야 한다(SHALL).

#### Scenario: 한도 10개인 대기열

- **WHEN** 넘친 뒤 대기 수가 5개에서 4개로 줄어든다
- **THEN** 5개까지는 실패가 유지되고 4개에서 `audit.recovered`가 남는다

### Requirement: 보존 일수는 로그가 속한 클러스터가 바뀌어도 유지한다

노드는 보존 설정을 알기 전에는 파일을 지우지 않고 로컬 로그에 기간 표시가 있으면 일수가 없는 설정을 받아도 그 표시의 일수를 지켜야 한다(SHALL).

#### Scenario: 다른 클러스터로 옮긴 로그

- **WHEN** 90일 보존 표시가 있는 로그를 `max_files=2`로 열고 기간 없는 설정을 읽는다
- **THEN** 회전 파일 7개가 남아 있어도 바로 2개로 줄이지 않는다
- **AND** 91일 뒤 기한이 지난 파일을 지우고 `audit.expired`를 남긴다

### Requirement: 기간 표시에는 처음 보존한 순번을 유지한다

노드는 보존 일수를 처음 설정하거나 변경할 때와 기간 보존 중 새 회전 파일을 시작할 때 `audit.retention`으로 일수와 보존 시작 순번을 남겨야 한다(SHALL).

#### Scenario: 기간을 늘릴 때

- **WHEN** 최초 `since_seq=17`인 로그의 일수를 90에서 365로 바꾼다
- **THEN** `audit.retention`의 설명은 `days=365 since_seq=17`이다
- **AND** 새 파일에도 같은 시작 순번을 남긴다

### Requirement: 기한이 지난 회전 파일부터 지운다

노드는 기간 보존 중 회전할 때와 하루마다 마지막 유효 줄의 시각과 파일 수정 시각 중 늦은 쪽이 기한을 넘긴 회전 파일을 가장 오래된 것부터 연속해서 골라야 한다(SHALL).

#### Scenario: 100일 보존

- **WHEN** 회전 뒤 99일과 101일에 정리한다
- **THEN** 99일에는 지우지 않고 101일에는 기한을 넘긴 파일을 지운다

#### Scenario: 시각이 엇갈림

- **WHEN** 90일 보존 중 마지막 줄은 100일 전이고 파일 수정은 오늘이다
- **THEN** 이 파일에서 선정을 멈춘다

#### Scenario: 시각이 하루 넘게 미래인 파일

- **WHEN** 가장 오래된 파일의 시각이 현재보다 하루 넘게 앞선다
- **THEN** 그 뒤 파일이 기한을 넘겨 함께 고를 수 있을 때까지 남긴다

### Requirement: 조용한 노드의 현재 파일도 회전한다

노드는 기간 보존 중 정리할 때 현재 파일의 첫 줄이 30일보다 오래되었으면 크기 한도에 닿지 않아도 회전해야 한다(SHALL).

#### Scenario: 365일 보존 중 쓰기가 드문 노드

- **WHEN** 첫 줄을 쓰고 29일과 31일에 정리한다
- **THEN** 29일에는 그대로이고 31일에는 `audit.log.1`이 생긴다

### Requirement: 삭제 범위를 먼저 디스크에 남긴다

노드는 기간 보존 중 파일을 지울 때 `audit.expired`를 디스크에 내린 뒤 회전하고 해당 파일을 지워야 한다(SHALL).

#### Scenario: 기한에 따른 삭제

- **WHEN** 순번 1부터 기한을 넘긴 파일을 지운다
- **THEN** `from_seq=1`, `to_seq`, `from`, `to`, `reason=age`가 기록된다
- **AND** 삭제 전에 중단해 파일이 그대로 있어도 다시 확인할 때 사슬은 온전하다

#### Scenario: 삭제 실패

- **WHEN** 실패 직후 다시 정리한다
- **THEN** 1시간이 지나기 전에는 삭제 대상을 다시 고르지 않는다

### Requirement: 시계가 하루 넘게 뛰면 사흘간 삭제를 유예한다

노드는 기간 보존 중 예상 시각과 실제 시각의 차이가 하루를 넘으면 `audit.clock-jumped`에 예상·실제 시각과 유예 끝을 남기고 3일간 기한 및 공간 부족에 따른 삭제를 멈춰야 한다(SHALL).

#### Scenario: 정지 중 시계가 달라짐

- **WHEN** 90일 기한이 지난 로그를 예상보다 하루 넘게 앞선 시각에 연다
- **THEN** 바로 `audit.expired`를 남기지 않고 `hold_until`까지 삭제를 유예한다
- **AND** 유예 중 회전하거나 다시 켜도 남은 유예를 반영한다

### Requirement: 계속 모드는 공간이 부족할 때 90일을 넘긴 파일부터 줄인다

노드는 기간 보존과 `continue`를 함께 쓸 때 디스크 여유가 2 GiB와 전체 용량의 5% 중 큰 값보다 적으면 90일을 넘긴 회전 파일에서 부족분을 확보하되 여유가 여전히 512 MiB 미만이면 쓰기를 멈춰야 한다(SHALL).

#### Scenario: 일찍 지울 수 있는 범위

- **WHEN** 365일 보존 중 빈 공간이 1 GiB다
- **THEN** 89일 된 파일은 남기고 91일 된 파일은 `reason=disk`로 지울 수 있다

#### Scenario: 쓰기를 멈추는 여유

- **WHEN** 정리 뒤 빈 공간이 511 MiB다
- **THEN** 실패 사유는 `disk`가 된다

### Requirement: 차단 모드는 공간 부족으로 일찍 지우지 않는다

노드는 기간 보존과 `block`을 함께 쓸 때 디스크 여유가 2 GiB와 전체 용량의 5% 중 큰 값보다 적어지면 기한 전 삭제 없이 쓰기를 멈춰야 한다(SHALL).

#### Scenario: 디스크가 1000 GiB인 노드

- **WHEN** 365일 보존 중 여유가 51 GiB에서 49 GiB로 줄어든다
- **THEN** 200일 된 파일은 남고 `disk`가 된다
- **AND** 여유가 51 GiB로 돌아오면 복구할 수 있다

#### Scenario: 다시 쓸 수 있는 경계

- **WHEN** 여유가 차단 기준보다 63 MiB 더 많아진다
- **THEN** 아직 복구하지 않고 64 MiB 이상 더 확보되면 재시도한다

### Requirement: 기간 보존 중 노드마다 남은 공간을 추산한다

노드는 기간 보존 중 1시간마다 보관량과 남은 일수를 추산하고 목표 기간을 채우지 못할 전망이거나 현재 기록기가 공간 부족으로 파일을 일찍 지운 지 7일이 지나지 않았으면 `short`를 참으로 두어야 한다(SHALL).

#### Scenario: 목표에 필요한 일수보다 부족함

- **WHEN** 365일 중 100일을 보관했고 디스크 기준을 뺀 여유가 최근 속도로 200일분이다
- **THEN** `retention.days_left=200`이고 265일보다 작으므로 `short=true`다
- **AND** `bytes`는 전체 파일 크기이고 속도는 7일 안에 수정한 파일 크기의 합을 보관 일수를 1~7일로 제한한 값으로 나눈 값이다

#### Scenario: 남은 일수를 계산할 수 없음

- **WHEN** 하루당 크기가 0이거나 계산한 일수가 3650보다 크다
- **THEN** `days_left` 값이 없으며 추산만으로 `short`가 되지 않는다

#### Scenario: 조기 삭제 후 기록기 재시작

- **WHEN** 조기 삭제한 지 7일 안에 기록기를 다시 열고 보관량을 추산한다
- **THEN** 기존 조기 삭제 시각은 복원되지 않는다
- **AND** 새 추산으로 목표 기간을 채울 수 있다면 이전 삭제만으로는 `short`가 되지 않는다

### Requirement: 쓰기 실패와 보존 부족을 노드별로 따로 경보한다

리더는 위트니스를 제외하고 규칙의 대상인 노드별로 `audit.failing`의 존재와 `audit.retention.short`의 참 여부를 각각 경보 조건으로 평가해야 한다(SHALL).

#### Scenario: 기록을 끈 노드

- **WHEN** 노드가 감사 닻에 `failing.reason=disabled`를 알린다
- **THEN** `audit_write_failed`가 참이고 기본 규칙 `default-audit-write-failed`의 심각도는 `critical`이다

#### Scenario: 공간 부족 예상

- **WHEN** 쓰기 실패는 없고 `retention.short=true`다
- **THEN** `audit_retention_short`만 참이고 기본 규칙 `default-audit-retention-short`의 심각도는 `warning`이다

### Requirement: 새 감사 경보 조건도 기능을 확인한다

API와 리더는 위트니스를 포함한 모든 노드가 `audit-hardening`을 알릴 때만 두 감사 경보 조건을 포함한 규칙의 저장과 기본 규칙 설치를 허용해야 한다(SHALL).

#### Scenario: 트리의 잎에만 든 조건

- **WHEN** 기능을 모르는 일반 노드가 있을 때 `audit_write_failed`가 들어간 새 규칙을 저장한다
- **THEN** 409 `cluster_upgrading`이고 두 기본 규칙도 새로 설치하지 않는다

### Requirement: CLI는 지정한 감사 설정만 보낸다

CLI는 `settings set`에서 주어진 감사 설정을 `audit` 아래에 넣고 기간을 숫자로 보내야 한다(SHALL).

#### Scenario: 차단 해제와 일수 지정

- **WHEN** `settings set audit.on_failure=continue`를 실행한다
- **THEN** 본문은 `{"audit":{"on_failure":"continue"}}`다
- **AND** `settings set audit.retention_days=180`은 숫자 180만 해당 칸에 넣고 빈 일수는 거절한다

### Requirement: 웹은 노드별 상태를 보이고 바꾼 칸만 저장한다

웹은 조회한 모든 노드가 기능을 알릴 때 `/settings/hardening`에 감사 설정을 보이고 쓰기 권한이 있으면 유효한 변경분만 저장해야 한다(SHALL).

#### Scenario: 허용 범위와 상태

- **WHEN** 관리자가 30일을 입력한 뒤 180일로 고치고 `block`을 고른다
- **THEN** 30일에는 저장하지 않고 180일에는 변경한 두 칸만 전송한다

#### Scenario: 감사자 계정

- **WHEN** 기능이 있는 클러스터에서 `auditor`가 연다
- **THEN** 기록 실패와 보관량·예상 일수를 볼 수 있으나 설정은 바꿀 수 없다

#### Scenario: 기존 차단 해제

- **WHEN** 기존 365일은 그대로 두고 `continue`를 고른다
- **THEN** `audit.on_failure`만 전송한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 새 클러스터에는 365일 보존을 한 번만 설정한다 | `crates/orbivisor-api/src/overcommit_api.rs::install_new_cluster_overcommit` `crates/orbivisor-types/src/settings.rs::AuditSettings` `crates/orbivisor-api/src/audit.rs::set_policy` | `crates/orbivisor-api/tests/overcommit.rs::new_clusters_start_with_the_recommended_limits` | 시험 |
| 기간은 90일부터 3650일까지이며 없앨 수 없다 | `crates/orbivisor-api/src/settings.rs::check_audit_retention` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/audit.rs::retention_days_are_bounded_and_cannot_be_removed` | 시험 |
| 감사 설정은 지원하는 노드가 모여야 바꾼다 | `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/audit.rs::block_is_refused_while_a_node_is_failing` `crates/orbivisor-api/tests/audit.rs::block_refuses_audited_requests_until_the_log_is_written_again` | 시험 |
| 차단을 켜려면 모든 일반 노드의 감사 상태가 필요하다 | `crates/orbivisor-api/src/settings.rs::check_audit_ready` | `crates/orbivisor-api/tests/audit.rs::block_is_refused_while_a_node_is_failing` | 시험 |
| 계속 모드는 쓰기 실패만으로 요청을 거절하지 않는다 | `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` | `crates/orbivisor-api/tests/audit.rs::block_is_refused_while_a_node_is_failing` | 시험 |
| 차단 모드는 요청을 받은 노드의 실패를 본다 | `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` `crates/orbivisor-api/src/authz_routes.rs::audited` `crates/orbivisor-api/src/audit.rs::quiet_route` `crates/orbivisor-api/src/authz_routes.rs::scim_caller` `crates/orbivisor-api/src/scim.rs::ScimError` | `crates/orbivisor-api/tests/audit.rs::block_refuses_audited_requests_until_the_log_is_written_again` | 시험 |
| 막힌 노드에서는 차단 해제만 단독으로 받는다 | `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` `crates/orbivisor-api/src/settings.rs::is_audit_unblock` | `crates/orbivisor-api/tests/audit.rs::block_refuses_audited_requests_until_the_log_is_written_again` | 시험 |
| 동기화되지 않은 줄은 같은 바이트로 다시 쓴다 | `crates/orbivisor-api/src/audit.rs::write_sealed` `crates/orbivisor-api/src/audit.rs::sync` `crates/orbivisor-api/src/audit.rs::recover` `crates/orbivisor-api/src/audit.rs::run` | `crates/orbivisor-api/src/audit.rs::lines_since_the_last_sync_are_rewritten_byte_for_byte` | 시험 |
| 쓰기 실패 중 밀린 항목과 거절 횟수를 따로 남긴다 | `crates/orbivisor-api/src/audit.rs::run` `crates/orbivisor-api/src/audit.rs::settle` `crates/orbivisor-api/src/audit.rs::write_dropped` | `crates/orbivisor-api/src/audit.rs::recovery_is_recorded_with_reason_and_counts` | 시험 |
| 전송 대기열 넘침은 절반 미만이 되면 풀린다 | `crates/orbivisor-api/src/audit.rs::send` `crates/orbivisor-api/src/audit.rs::settle` `crates/orbivisor-api/src/audit.rs::fail` | `crates/orbivisor-api/src/audit.rs::an_overflow_clears_below_half` | 시험 |
| 보존 일수는 로그가 속한 클러스터가 바뀌어도 유지한다 | `crates/orbivisor-api/src/audit_anchor.rs::sync` `crates/orbivisor-api/src/audit.rs::follow` `crates/orbivisor-api/src/audit.rs::rotate_out` | `crates/orbivisor-api/src/audit.rs::opening_removes_nothing_before_the_policy_is_known` | 시험 |
| 기간 표시에는 처음 보존한 순번을 유지한다 | `crates/orbivisor-api/src/audit.rs::follow` `crates/orbivisor-api/src/audit.rs::mark` `crates/orbivisor-api/src/audit.rs::start_file` | — | 코드 |
| 기한이 지난 회전 파일부터 지운다 | `crates/orbivisor-api/src/audit.rs::older_than` `crates/orbivisor-api/src/audit.rs::housekeep` `crates/orbivisor-api/src/audit.rs::rotate_out` | `crates/orbivisor-api/src/audit.rs::expires_only_files_older_than_the_days` `crates/orbivisor-api/src/audit.rs::a_clock_that_went_back_does_not_expire_files_early` `crates/orbivisor-api/src/audit.rs::a_file_from_the_future_does_not_stop_expiry` | 시험 |
| 조용한 노드의 현재 파일도 회전한다 | `crates/orbivisor-api/src/audit.rs::housekeep` | `crates/orbivisor-api/src/audit.rs::an_idle_file_rotates_after_30_days` | 시험 |
| 삭제 범위를 먼저 디스크에 남긴다 | `crates/orbivisor-api/src/audit.rs::expire` `crates/orbivisor-api/src/audit.rs::rotate` `crates/orbivisor-api/src/audit.rs::older_than` | `crates/orbivisor-api/src/audit.rs::expires_only_files_older_than_the_days` `crates/orbivisor-api/src/audit.rs::a_crash_between_expired_and_removal_verifies_clean` `crates/orbivisor-api/src/audit.rs::a_failed_removal_is_not_repeated_every_second` | 시험 |
| 시계가 하루 넘게 뛰면 사흘간 삭제를 유예한다 | `crates/orbivisor-api/src/audit.rs::check_clock` `crates/orbivisor-api/src/audit.rs::note_clock` `crates/orbivisor-api/src/audit.rs::older_than` `crates/orbivisor-api/src/audit.rs::open` | `crates/orbivisor-api/src/audit.rs::a_clock_jump_holds_expiry` `crates/orbivisor-api/src/audit.rs::a_clock_jump_while_stopped_holds_expiry` `crates/orbivisor-api/src/audit.rs::a_hold_from_the_future_is_shortened_and_early_jumps_are_noted` | 시험 |
| 계속 모드는 공간이 부족할 때 90일을 넘긴 파일부터 줄인다 | `crates/orbivisor-api/src/audit.rs::floor` `crates/orbivisor-api/src/audit.rs::check_disk` `crates/orbivisor-api/src/audit.rs::stop_below` | `crates/orbivisor-api/src/audit.rs::nothing_under_90_days_goes_even_below_the_floor` `crates/orbivisor-api/src/audit.rs::continue_stops_writing_at_512_mib_and_block_fails_at_the_floor` | 시험 |
| 차단 모드는 공간 부족으로 일찍 지우지 않는다 | `crates/orbivisor-api/src/audit.rs::check_disk` `crates/orbivisor-api/src/audit.rs::floor` `crates/orbivisor-api/src/audit.rs::recover` | `crates/orbivisor-api/src/audit.rs::continue_stops_writing_at_512_mib_and_block_fails_at_the_floor` | 시험 |
| 기간 보존 중 노드마다 남은 공간을 추산한다 | `crates/orbivisor-api/src/audit.rs::count` `crates/orbivisor-api/src/audit.rs::open` `crates/orbivisor-api/src/audit.rs::check_disk` | — | 코드 |
| 쓰기 실패와 보존 부족을 노드별로 따로 경보한다 | `crates/orbivisor-api/src/alerts/engine.rs::audit_write_findings` `crates/orbivisor-api/src/alerts/engine.rs::audit_retention_findings` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/audit_anchor.rs::sync` | — | 코드 |
| 새 감사 경보 조건도 기능을 확인한다 | `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::is_audit_hardening` | — | 코드 |
| CLI는 지정한 감사 설정만 보낸다 | `crates/orbivisorctl/src/cli.rs::settings_set_body` | `crates/orbivisorctl/src/cli.rs::settings_set_two_factor_policy` | 시험 |
| 웹은 노드별 상태를 보이고 바꾼 칸만 저장한다 | `web/src/settings/AuditSection.tsx::AuditSection` `web/src/settings/AuditSection.tsx::parseDays` `web/src/settings/SettingsPage.tsx::AuditSlot` | `web/src/settings/AuditSection.test.tsx` | 시험 |

## 확인 메모

- **369fe894 대조** — SCIM 오류 변환과 공개 경로 예외는 코드로 대조했다. 실제 감사 디스크의 쓰기 장애를 일으키는 시험은 수행하지 않았다.

- **계보**: `docs/superpowers/plans/2026-12-24-plan151-audit-hardening.md`의 151-2는 쓰기 재시도와 실패 시 차단, 151-3은 기간 보존과 공간 부족, 151-4·5는 감사자 권한과 웹·CLI 설정을 다룬다.
- **문서와 코드의 차이**: `D-1339` `docs/guide/access.md`는 설정한 기간과 디스크 기준이 최대 1분 뒤에 적용된다고 설명한다. `crates/orbivisor-api/src/audit_anchor.rs::sync`가 기본 60초마다 설정을 읽고 `crates/orbivisor-api/src/audit.rs::run`이 1초마다 반영하므로 설정을 읽지 못하거나 쓰기 스레드가 지연되면 더 늦을 수 있다. 요청 거절 여부는 그때의 클러스터 설정으로 판단한다.
- **시험이 없는 시나리오**: 기간을 정한 적 없는 기존 노드, 변경 메서드를 쓰는 예외, 공백을 포함한 본문 길이, 재시도 간격과 종료, 다시 쓸 수 있는 경계의 63·64 MiB 차이. 1시간 재시도 제한은 즉시 반복하지 않는 것까지만 시험한다.
- **다루지 않는 것**: 경로별 기록과 잘리는 칸은 `audit-recording`, 파일 수에 따른 회전과 조회는 `audit-log`, 닻·서명·삭제 범위 검증은 `audit-chain`, 감사자 권한 부여는 `permissions`와 `effective-permissions`, 공통 설정 변경 절차는 `cluster-settings`가 다룬다.
- **기본 규칙** `audit-hardening`도 설치 완료 판정에 반영한다(`alert-defaults`, `Q-890`).
- **남은 의문** 쓰기를 복구하기 전 프로세스가 중단되면 메모리에 있던 줄의 수는 사후에 확정할 수 없다. 이번 대조에서는 디스크 고갈을 실기에서 재현하지 않았다.
