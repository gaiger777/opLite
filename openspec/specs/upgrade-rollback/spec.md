# upgrade-rollback

> 기준 main `369fe894` (2026-12-30) · 도메인 cluster · 계보 계획 179, 193 · 안내서 `docs/guide/patching.md#되돌리기`

## Purpose

운영자는 업데이트 묶음에 든 앞 판의 데몬으로 현재 클러스터 상태와 노드별 파일을 읽어 보고, 읽지 못할 기록과 다시 쓸 때 잃을 설정을 확인한다.
점검을 통과하면 리더가 노드를 하나씩 그 판으로 되돌린다. 데몬이 뜨지 않는 노드에는 로컬에 남은 묶음으로 되돌리는 명령이 있다.

## Requirements

### Requirement: 롤백 확인과 시작에는 관리자 권한과 모든 노드의 기능 지원이 필요하다

API는 `POST /update-bundles/{key}/actions/check-rollback`과 롤백 시작에 루트 `cluster.admin`을 요구하고 위트니스를 포함한 모든 노드가
`upgrade-rollback`을 알릴 때만 요청을 받아야 한다(SHALL).

#### Scenario: 운영자 역할로 확인

- **WHEN** `operator` 역할만 가진 사용자가 묶음 `0.1.24`의 확인을 요청한다
- **THEN** 403이다

#### Scenario: 앞 판을 확인할 수 없는 노드가 남아 있다

- **GIVEN** 한 노드가 `upgrade-rollback`을 알리지 않는다
- **WHEN** 관리자가 `POST /update-bundles/0.1.24/actions/check-rollback`을 부른다
- **THEN** 묶음을 찾기 전에 409 `cluster_upgrading`으로 거절한다

#### Scenario: 확인 뒤 노드 구성이 바뀌었다

- **GIVEN** 모든 노드가 `cluster-upgrade`와 `update-bundles`를 알리지만 새 위트니스가 `upgrade-rollback`을 알리지 않는다
- **WHEN** 관리자가 `packages: file`, `bundle: 0.1.24`, `rollback: true`로 `POST /cluster-upgrades`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 확인 요청은 더 새 판이 도는 온라인 노드에만 작업을 보낸다

API는 묶음의 id나 판으로 확인을 요청받으면 위트니스를 뺀 온라인 노드 중 더 새 판을 알린 노드에만, 같은 묶음을 확인 중이지 않을 때
`node-rollback-check` Task를 만들어야 한다(SHALL).

#### Scenario: 노드별로 확인을 시작한다

- **GIVEN** 온라인 노드 `n1`은 `0.1.25`, `n2`는 `0.1.24`이고 `0.1.26`인 `n3`는 오프라인이다
- **WHEN** 관리자가 `0.1.24`로 돌아갈 수 있는지 확인을 요청한다
- **THEN** `n1`에만 묶음 id를 담은 Task를 만들고 202로 묶음 정보를 돌려준다
- **AND** `n1`의 Task가 끝나기 전에는 `checking: true`이며 이때 재요청하면 그 Task를 중복해서 만들지 않는다
- **AND** 감사 설명에 `update-bundle check-rollback 0.1.24`를 남긴다

#### Scenario: 확인 대상이 없다

- **WHEN** 온라인 일반 노드가 모두 `0.1.24`일 때 관리자가 그 판의 묶음으로 확인을 요청한다
- **THEN** 409 `rollback_not_older`다
- **AND** 등록하지 않은 판인 `0.1.23`으로 요청하면 404 `not_found`다

#### Scenario: 백업 키가 없다

- **GIVEN** 모든 노드가 `state-backup`을 지원하지만 클러스터에 백업 키가 없다
- **WHEN** 관리자가 `0.1.24`로 되돌릴 노드의 확인을 요청한다
- **THEN** 백업 시작을 시도한 뒤 `state_backup_no_key`의 오류 메시지를 로그에 남기고 확인 요청에는 202로 답한다
- **AND** 백업 Task가 만들어지는 경우에도 완료를 기다리지 않는다

### Requirement: 묶음 준비와 호환성 확인은 결과를 따로 기록한다

노드는 모든 노드가 롤백을 지원하고 앞 판 묶음의 준비가 성공하면 자동으로 확인을 실행해, 확인 시각과 현재 판 및 보고서 또는 오류를
준비 결과와 구분하여 묶음의 `status.nodes` 아래 해당 노드의 `rollback`에 기록해야 한다(SHALL).

#### Scenario: 준비는 성공했지만 앞 판에 확인 명령이 없다

- **WHEN** 설치 시험까지 마친 묶음의 데몬이 `check-state`에서 종료 코드 2를 돌려준다
- **THEN** 준비 상태는 `ready`이고 `rollback`에는 `at`(유닉스 초), `from`(노드 판), `error`가 있으며 `report`는 없다

#### Scenario: 별도 확인 Task가 데몬 재시작으로 끊긴다

- **WHEN** 실행 중이던 `node-rollback-check`를 데몬이 다시 시작한다
- **THEN** 공통 Task 시간 제한 없이 확인을 다시 수행한다
- **AND** 보고서에 `unreadable`이 있어도 결과를 기록하면 확인 Task는 성공하고, 확인 실행 자체가 실패하면 `rollback.error`를 기록하고 Task도 실패한다
- **AND** 해당 노드에 준비 기록이 없으면 `prepare the update bundle on this node first`로 실패한다

### Requirement: 앞 판의 데몬을 꺼내기 전에 묶음과 패키지를 검증한다

노드는 현재 판보다 낮고 `ROLLBACK_FLOOR` 이상인 판의 서명된 목록에서 자기 OS·아키텍처에 맞는 패키지를 골라 크기와 SHA-256을 대조하고,
설치된 RPM 공개 키가 있으면 그 키로 RPM 서명까지 확인한 후에만 데몬을 꺼내야 한다(SHALL).

#### Scenario: 내려갈 수 있는 최저 판보다 낮은 묶음

- **GIVEN** 현재 판은 `0.1.25`이고 묶음 목록 응답의 `rollback_floor`는 `0.1.24`다
- **WHEN** 노드가 `0.1.23` 묶음을 준비한다
- **THEN** 설치 시험 전에 `cannot go back below 0.1.24`라는 까닭으로 준비 상태가 `failed`가 된다

#### Scenario: 확인할 파일이 바뀌었다

- **WHEN** 준비 뒤 `0.1.24` 패키지 하나의 해시가 서명된 목록과 달라졌다
- **THEN** 별도 확인은 그 패키지에서 `orbivisord`를 꺼내지 않고 다시 준비하라는 오류로 끝난다

### Requirement: 클러스터 확인은 적용된 상태와 남은 로그를 함께 읽는다

노드는 온라인 확인 때 `read_index`로 적용을 기다린 뒤 스냅샷과 로그 정리를 시도하고 합류 토큰을 뺀 상태의 리소스·설정 이력과
남은 Raft 로그를 확인 입력에 포함해야 한다(SHALL).

#### Scenario: 지운 기록의 옛 로그가 정리됐다

- **WHEN** 묶음 등록까지 적용한 노드가 스냅샷을 만들고 해당 위치까지 로그를 치운다
- **THEN** `head` 다음의 `object` 줄에 `update-bundle`이 있고 정리한 등록 명령은 `log` 줄에 없다
- **AND** 입력 머리에는 `format`, `data_format`, `schema_version`이 있다

#### Scenario: 적용 대기와 로그 정리 실패

- **WHEN** `read_index`가 30초 기한 안에 성공했지만 `compact_log`가 실패한다
- **THEN** 경고를 남기고 남아 있는 로그를 그대로 확인한다
- **AND** `read_index` 자체가 실패했다면 확인도 실패한다

### Requirement: 노드 설정과 로컬 기록도 앞 판에 보낸다

데몬은 노드의 설정 파일 원문과 `LocalFile` 14종 중 존재하는 파일의 JSON 본문을 확인 입력에 더해야 한다(SHALL).

#### Scenario: VM·컨테이너·계량 파일이 있다

- **GIVEN** `orbivisord.toml`과 FT `seat.json`, `container.json`, `metering/open.json`이 있고 마지막 파일은 JSON이 아니다
- **WHEN** 노드가 로컬 기록을 모은다
- **THEN** 설정은 `config`에, 세 기록은 각각 `ft-seat`, `container`, `metering-open`으로 보내며 계량 파일의 `body`는 `null`이다
- **AND** 설정 파일 자체를 읽지 못하면 확인이 실패한다

### Requirement: 확인 프로세스가 상태를 읽기 전에 권한을 낮춘다

노드는 두 판의 `orbivisord check-state`에 같은 입력을 파이프로 넘기고 Linux에서 root로 시작한 확인 프로세스는 입력을 읽기 전에
새 네트워크 이름 공간으로 옮겨 보조 그룹을 비우고 uid·gid를 65534로 바꿔야 한다(SHALL).

#### Scenario: Linux에서 처음부터 일반 사용자로 실행한다

- **WHEN** root가 아닌 프로세스로 상태 확인을 시작한다
- **THEN** `oom_score_adj`를 1000으로, `RLIMIT_CORE`의 두 한도를 0으로 설정하고 `PR_SET_NO_NEW_PRIVS`를 적용한다
- **AND** 이 과정이 실패하면 입력을 읽지 않는다

#### Scenario: 권한을 낮추지 못한다

- **WHEN** Linux의 root 프로세스가 네트워크 분리나 `PR_SET_NO_NEW_PRIVS` 설정에 실패한다
- **THEN** 표준 입력을 읽지 않고 확인이 실패한다
- **AND** 실행기는 자식의 환경을 비우고 표준 오류를 버리며 확인 입력을 임시 파일로 쓰지 않는다

#### Scenario: 확인을 위한 실행 파일의 한도

- **WHEN** 패키지의 `./usr/bin/orbivisord`가 512 MiB보다 크거나 한 번의 추출이 300초 안에 끝나지 않는다
- **THEN** 확인을 중단하고 `.check-`로 시작하는 임시 디렉터리를 지우려 한다

### Requirement: 앞 판이 모든 기록에 답해야 결과를 채택한다

노드는 앞 판의 `check-state`가 300초 이내에 성공하고 4 MiB 이하의 읽을 수 있는 답을 내며 묶음 판과 입력 기록 수가 맞고
`more`가 0일 때만 그 답을 비교에 써야 한다(SHALL).

#### Scenario: 일부 기록만 확인하거나 보고서가 잘렸다

- **WHEN** 머리를 뺀 12개 기록에 `checked: 1`을 받거나, 보고할 문제가 10,000개 한도를 하나 넘어 `more: 1`을 받는다
- **THEN** `rollback.error`에 수가 맞지 않거나 문제가 너무 많다는 까닭을 기록하고 `report`는 두지 않는다

#### Scenario: 실행 파일의 판이 다르다

- **WHEN** `9.9.9` 묶음에 든 프로그램이 `version: 9.9.8`로 답한다
- **THEN** `the packages of 9.9.9 hold Orbivisor 9.9.8`로 확인이 실패한다

### Requirement: 앞 판이 해석하지 못하는 형식과 기록은 읽기 불가로 보고한다

확인 데몬은 지원하는 판보다 높은 입력 형식과 자기 자료형으로 풀 수 없는 기록을 `unreadable`로 분류하고 오류 원문 대신
형식 차이나 허용된 이름만 담은 까닭을 보고해야 한다(SHALL).

#### Scenario: SCIM 그룹이 있는 상태를 검사한다

- **WHEN** 검사 대상에 `scim-group` 객체가 있다
- **THEN** 신판은 `ScimGroupSpec`으로 읽는다. 이 종류를 모르는 앞 판은 상태 형식 번호가 같아도 해당 객체를 해석할 수 없다

#### Scenario: 형식이나 설정이 너무 새롭다

- **WHEN** 지원하는 `schema_version`이 1인데 입력은 99이고 설정에는 모르는 절 `[future]`가 있다
- **THEN** `data-format`의 `schema` 문제와 `config`의 `orbivisord.toml` 문제가 보고된다
- **AND** 설정 오류에는 `future`라는 이름만 식별자로 싣고 설정값은 싣지 않는다

#### Scenario: 새 종류와 새 열거형과 새 명령

- **WHEN** 리소스 종류 `future-thing`, Task 종류 `future-op`, 7번 로그의 새 명령을 앞 판이 해석하지 못한다
- **THEN** 각각 해당 리소스 종류, `task`, `raft-log`를 `what`으로 기록하고 로그의 `name`은 `7`이다

### Requirement: 현재 판에 비해 추가로 사라지는 설정만 손실로 남긴다

노드는 기록을 풀어 다시 쓸 때 사라지거나 달라지는 칸을 `lossy`로 보고, 종류·이름·id가 같은 기록에서 현재 판도 잃는 경로와
현재 판도 읽지 못하는 기록을 비교 결과에서 빼야 한다(SHALL).

#### Scenario: 빈 값과 꺼 둔 설정

- **WHEN** 다시 쓴 기록에서 `null`, 빈 글자, 빈 목록과 `false`인 `off`, 여러 NIC의 `zone`이 빠진다
- **THEN** 손실 경로는 중복 없이 `nics[].zone`, `off`다
- **AND** 숫자 5가 5.0으로 바뀐 것은 세지 않는다

#### Scenario: 두 판의 결과가 겹친다

- **WHEN** 같은 VM에서 앞 판은 `x`와 `y`를 잃고 현재 판은 `x`만 잃는다
- **THEN** 앞 판의 `paths`에는 `y`만 남는다
- **AND** 현재 판은 일부 칸만 잃지만 앞 판은 읽을 수 없는 다른 기록의 `unreadable`은 남는다

### Requirement: 보고서는 읽을 수 없는 기록을 우선해 보관하고 이름을 가린다

노드는 `unreadable`을 앞세워 문제를 200개까지 보관하고 API는 루트 `cluster.admin`이 없는 조회자에게 문제 기록의 이름을
노출하지 않아야 한다(SHALL).

#### Scenario: 관리자가 아닌 사용자가 결과를 본다

- **GIVEN** `node1`에 앞 판이 읽을 수 없는 VM `web` 하나가 있다
- **WHEN** `cluster.read`만 가진 사용자가 `GET /update-bundles`와 `POST /cluster-upgrades/preview`를 호출한다
- **THEN** 묶음의 `report.problems`는 빈 배열이고 `more`는 1이며 미리보기에는 `node1`만 보인다
- **AND** 관리자 미리보기의 `rollback_unreadable`에는 `node1 (vm "web")`이 보인다

#### Scenario: 문제가 201개다

- **WHEN** `lossy` 200개와 `unreadable` 하나가 있는 보고서를 저장한다
- **THEN** 읽지 못하는 기록이 맨 앞에 남고 보고서에는 문제 200개와 `more: 1`이 있다

#### Scenario: 세션 이름과 지난 판의 보고서

- **WHEN** 관리자가 노드의 확인 결과를 조회한다
- **THEN** 세션 문제의 `name`은 세션 id 또는 빈 글자이고 미리보기의 문제 이름은 노드별·등급별로 5개까지 보인다
- **AND** 노드의 현재 판이 `rollback.from`과 달라지면 묶음 목록에서 그 결과가 빠진다

### Requirement: 롤백은 판을 내릴 노드가 있고 올릴 노드가 없는 묶음으로만 한다

API는 `rollback: true`인 미리보기와 시작에 `packages: file`과 `bundle`을 요구하고 위트니스를 뺀 노드들이 알린 판 중 묶음보다
높은 판이 하나 이상 있고 낮은 판이 없을 때만 롤백 대상으로 인정해야 한다(SHALL).

#### Scenario: 묶음이 없는 롤백

- **WHEN** `packages`가 `apt`나 `skip`이고 묶음 없이 `rollback: true`로 미리보기를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 내릴 노드가 없거나 함께 올려야 할 노드가 있다

- **WHEN** 노드가 모두 `0.1.24`이거나 `0.1.25`와 `0.1.23`이 섞인 상태에서 `0.1.24`로 롤백을 미리 본다
- **THEN** 200이지만 `rollback_not_older`가 시작을 막는다

#### Scenario: 중단한 업그레이드의 원래 판으로 돌아간다

- **GIVEN** `n1`은 `0.1.26`, `n2`는 `0.1.25`, `n3`는 `0.1.24`다
- **WHEN** `0.1.24`로 롤백을 미리 본다
- **THEN** `from_version`은 가장 높은 `0.1.26`, `to_version`은 `0.1.24`이며 `n3`는 `already runs 0.1.24`로 건너뛴다
- **AND** `rollback`을 빼고 같은 묶음을 고르면 `bundle_older`가 막는다

### Requirement: 내려갈 노드마다 준비된 묶음과 한 시간 안의 확인이 필요하다

API는 판을 내릴 노드마다 묶음이 준비됐는지 확인하고 현재 판과 `rollback.from`이 같고 확인한 지 3,600초가 지나지 않은
성공 보고서만 인정해야 한다(SHALL).

#### Scenario: 오래된 결과와 확인 실행 오류

- **WHEN** 확인 뒤 3,601초가 지났거나 그 사이 노드가 다른 판으로 바뀌었다
- **THEN** `rollback_unchecked`가 시작을 막는다
- **AND** 최근 같은 판에서 확인에 실패하고 `error`에 `no space`가 있으면 `rollback_failed`에 `node1 (no space)`가 보인다

#### Scenario: 정확히 한 시간인 경계

- **WHEN** `n1`의 묶음이 `preparing`이고 `rollback.at + 3600`이 현재 유닉스 초와 같다
- **THEN** `bundle_not_ready`와 `rollback_unchecked`가 모두 막는다
- **AND** 시작을 요청하면 409 `upgrade_precheck_failed`의 `details.checks`에 막는 점검이 담긴다

### Requirement: 손실 동의는 읽기 불가를 해제하지 않는다

API는 `rollback_unreadable`과 `rollback_lossy`를 시작을 막는 점검으로 두고 `accept_loss: true`이면 `rollback_lossy`만
`warning`으로 바꿔야 한다(SHALL).

#### Scenario: 모르는 칸을 잃어도 된다

- **GIVEN** 현재 판에서 확인한 결과 VM `db`의 `spec.new` 손실만 시작을 막는다
- **WHEN** 손실 동의를 생략하고 미리 본 뒤 `accept_loss: true`로 다시 미리 본다
- **THEN** 처음에는 `rollback_lossy`로 막히고 두 번째에는 `can_start: true`다

#### Scenario: 손실과 읽기 불가가 함께 있다

- **WHEN** `accept_loss: true`이지만 앞 판이 읽을 수 없는 VM `web`도 있다
- **THEN** `rollback_unreadable`은 `blocking`으로 남아 시작이 거절된다

### Requirement: 백업과 앞 판의 취약점은 주의로 알린다

API는 롤백 사전 점검에서 최근 한 시간 안에 성공한 상태 백업이 없거나 가져온 권고 중 앞 판의 `orbivisord`에 해당하는 것이 있으면
각각 `state_backup`과 `rollback_vulnerable` 주의를 내야 한다(SHALL).

#### Scenario: 두 주의가 함께 있다

- **WHEN** 성공한 상태 백업이 없고 목표 판에 해당하는 심각도 `high`의 권고 하나가 있다
- **THEN** `state_backup`의 `params.hours`는 문자열 `1`이고 `rollback_vulnerable`의 `params.ids`에 권고 id와 `(high)`가 있다
- **AND** 두 주의만으로는 시작이 막히지 않는다

### Requirement: 롤백을 만들 때부터 앞 판의 기능으로 제한한다

API는 내릴 노드들의 확인 보고서에 공통으로 있는 기능을 `spec.rollback.features`에 저장하고 롤백이 끝날 때까지 공통 기능 조회와
`require_feature` 판정에 이 목록을 추가로 적용해야 한다(SHALL).

#### Scenario: 아직 한 노드도 내리지 않았다

- **GIVEN** 모든 현재 노드가 `update-bundles`를 알리지만 앞 판의 확인 보고서에는 그 기능이 없다
- **WHEN** `POST /cluster-upgrades`가 롤백을 202로 만들었다
- **THEN** `GET /cluster/features`에서 `update-bundles`가 빠지고 새 묶음을 올리면 409 `cluster_upgrading`이다
- **AND** 노드들의 기능이 그대로인 채 `aborted`로 끝나면 다시 목록에 나오고 업로드가 201로 성공한다

#### Scenario: 노드마다 앞 판이 알리는 기능이 다르다

- **WHEN** 두 보고서의 기능이 각각 `[a,b]`, `[a,c]`이고 롤백이 `blocked` 상태다
- **THEN** 저장한 목록은 `[a]`이며 `paused`나 `aborting`에서도 이 제한은 유지된다
- **AND** `succeeded`나 `aborted`가 되면 이 제한을 풀고 각 노드의 실제 기능을 기준으로 한다

### Requirement: 설치 직전에 현재 상태를 다시 확인한다

노드는 더 낮은 판의 패키지를 설치할 때 `node-package-install`에 `rollback: true`가 지정되어 있고 설치 직전에 다시 확인해 읽기 불가와
동의하지 않은 손실이 없을 때만 설치 명령을 실행해야 한다(SHALL).

#### Scenario: 일반 업그레이드가 도중에 판을 내리는 경우

- **WHEN** 현재 판보다 낮은 묶음의 설치 Task에 `rollback: false`와 `accept_loss: true`가 있다
- **THEN** `start a rollback to go back`으로 실패하고 설치 유닛을 띄우지 않는다

#### Scenario: 재확인에서 읽기 불가나 미동의 손실이 나왔다

- **WHEN** `rollback: true`인 설치 직전 확인에서 `unreadable` 하나 또는 동의하지 않은 `lossy` 하나를 찾았다
- **THEN** 해당 노드의 확인 결과를 갱신하고 Task는 `failed`가 되며 설치 유닛을 띄우지 않는다

#### Scenario: 확인 뒤 새 손실이 생겼다

- **WHEN** `accept_loss: true`로 시작한 뒤 설치 직전 다시 확인하니 앞서 없던 손실 경로가 있고 읽기 불가는 없다
- **THEN** 새 경로에도 기존 동의를 적용한다
- **AND** 시작 감사 설명에는 `rollback, loss accepted, to`와 목표 묶음 판 및 id가 남는다

### Requirement: 앞 판이 읽지 못하는 끝난 작업은 동의한 뒤 설치 전에 지운다

노드는 온라인 확인에서 앞 판이 읽지 못하는 완료 Task를 `lossy`로 분류하고, 손실에 동의한 경우 설치 직전에도 Task가 끝난 상태이고
손실 경로가 비었으면 그 Task를 지운 뒤 로그를 정리해야 한다(SHALL).

#### Scenario: 같은 종류라도 작업 상태가 다르다

- **GIVEN** 앞 판이 모르는 작업 종류 때문에 Task `past`를 읽을 수 없다
- **WHEN** 작업이 `succeeded`일 때 확인한다
- **THEN** `lossy`로 보이고 손실에 동의하지 않으면 설치가 실패하며 Task가 남는다
- **AND** `running` 상태라면 동의해도 `unreadable`로 막히고 삭제되지 않는다
- **AND** 끝난 상태에서 손실에 동의하면 설치 유닛이 뜨기 전에 그 기록이 사라진다

#### Scenario: 삭제 뒤 로그를 치우지 못했다

- **WHEN** 읽을 수 없는 완료 Task 하나를 지운 뒤 `compact_log`가 실패한다
- **THEN** `cannot compact the log` 오류로 설치를 중단한다

### Requirement: 낮은 판의 설치에는 패키지 형식에 맞는 인자를 쓴다

노드는 현재 판보다 낮은 묶음을 시험하고 설치할 때 RPM에는 `--oldpackage`, deb에는 `--allow-downgrades`를 붙이고 데몬이 다시 뜨면
이미 실행한 설치 유닛의 결과를 이어서 확인해야 한다(SHALL).

#### Scenario: RPM으로 내리는 중 데몬이 다시 떴다

- **WHEN** `rpm -U --test --replacepkgs --oldpackage`를 통과해 `rpm -U --replacepkgs --oldpackage` 유닛을 실행한 뒤 데몬이 다시 뜬다
- **THEN** 기존 유닛의 성공을 확인하면 `check-state`를 다시 실행하지 않고 설치 Task를 `succeeded`로 마친다

#### Scenario: deb 묶음으로 내린다

- **WHEN** 더 낮은 판의 deb 묶음을 준비한다
- **THEN** `apt-get` 설치 시험의 `install` 뒤에 `--allow-downgrades`가 있다
- **AND** 실제 설치 명령에도 같은 인자가 붙는다

### Requirement: 건강 확인은 앞 판도 지원하는 기능이 사라졌을 때 막는다

리더는 한 노드씩 내릴 때 목표 판이 돌고 온라인·과반수 조건을 만족하며 설치 전 기능 중 앞 판도 지원하는 기능이 남은 상태가
5초 이상 이어진 뒤에만 유지보수 풀기로 넘어가야 한다(SHALL).

#### Scenario: 새 판에만 있는 기능이 빠진다

- **GIVEN** 목표 판의 기능은 `a`, `b`, `c`이고 돌아온 노드는 `a`, `b`를 알린다
- **WHEN** 설치 전 노드의 기능이 `a`, `b`, `new`였다
- **THEN** `new`가 사라진 것은 건강 문제에 포함하지 않는다
- **AND** 설치 전에 `c`도 알렸다면 `features went missing: c`로 본다

#### Scenario: 다른 판이 떴다

- **WHEN** 목표는 `0.1.24`인데 건강 확인 단계에서 `0.1.25`가 계속 돌며 5분을 넘긴다
- **THEN** 판이 다르다는 까닭으로 해당 노드에서 멈추고 롤백은 `blocked`가 된다

### Requirement: CLI는 요청한 묶음의 확인 결과를 기다릴 수 있다

CLI는 `cluster upgrade check-rollback`에 `--wait`를 주면 해당 묶음에서 `checking` 중인 노드가 없을 때까지 기다려 결과를 출력하고
확인 오류나 `unreadable`이 있으면 실패로 끝내야 한다(SHALL).

#### Scenario: 확인 결과에 손실만 있다

- **WHEN** `check-rollback --wait`로 기다린 모든 노드에서 오류와 읽기 불가 없이 `lossy`만 나온다
- **THEN** 이름과 손실 경로를 보여 주고 성공으로 끝낸다. 롤백을 시작할 때에는 별도 손실 동의가 필요하다
- **AND** JSON 출력에서는 선택한 묶음 전체를 출력한 뒤 오류와 읽기 불가 여부로 성공을 판정한다

#### Scenario: 이름과 경로를 보인다

- **WHEN** `orbivisorctl cluster upgrade check-rollback 0.1.24 --wait`의 응답에 읽지 못하는 VM `web`과 `spec.zone`을 잃는 네트워크 `lan`이 있다
- **THEN** 두 이름과 손실 경로를 출력하고 `cannot go back` 오류를 낸다
- **AND** 문제가 없는 노드 `n1` 하나라면 `n1: ok`를 출력하고 성공한다

#### Scenario: 기다리는 동안 묶음이 지워졌다

- **WHEN** `checking: true`라서 3초 뒤 `GET /update-bundles`를 다시 읽었는데 같은 id가 없다
- **THEN** `the update bundle was deleted`로 끝난다
- **AND** `--wait`를 생략하면 첫 요청 후 `cluster upgrade bundles`로 확인하라는 안내만 출력한다

### Requirement: CLI에서 손실 동의는 묶음을 지정한 롤백에만 붙인다

CLI는 `cluster upgrade preview`와 `cluster upgrade start`에 `--rollback`을 쓰려면 `--bundle`을, `--accept-loss`를 쓰려면
`--rollback`을 요구해야 한다(SHALL).

#### Scenario: 롤백 시작 인자

- **WHEN** `orbivisorctl cluster upgrade start --bundle 0.1.24 --rollback --accept-loss`를 실행한다
- **THEN** 요청 본문은 `packages: file`, `bundle: 0.1.24`, `restart: auto`, `rollback: true`, `accept_loss: true`다
- **AND** `--bundle`을 빼거나 `--rollback`을 빼면 인자를 해석할 때 거절한다

### Requirement: 웹은 확인과 미리보기를 거쳐야 롤백을 시작한다

설정의 업데이트 화면은 롤백 창을 열 때마다 확인을 요청하고 확인과 미리보기가 끝나 `can_start: true`인 경우에만 시작을 허용해야 한다(SHALL).

#### Scenario: 두 노드에서 같은 문제가 보고된다

- **WHEN** 등급·종류·이름·id·경로·사유가 같고 노드별 `more`는 2와 3이다
- **THEN** 한 줄에 노드 이름을 모으고 추가 문제 수로 3을 보이며 읽기 불가 항목을 손실보다 먼저 표시한다

#### Scenario: 시작 직전에 사전 검사 결과가 바뀐다

- **WHEN** 시작 요청에 `upgrade_precheck_failed`가 돌아온다
- **THEN** 창에 오류를 표시하고 계획을 다시 읽으며 설치를 자동으로 재시도하지 않는다

#### Scenario: 손실만 남은 계획을 승인한다

- **WHEN** `0.1.24`의 롤백 창을 열고 읽지 못하는 VM `web`과 `spec.zone`을 잃는 네트워크 `lan`을 본다
- **THEN** 시작 단추가 비활성화된다
- **AND** 읽기 불가 원인을 해소하고 창을 다시 열면 새로 확인하고, 남은 손실에 동의해 미리보기가 통과하면 시작할 수 있다
- **AND** 시작 요청은 해당 묶음 id와 `packages: file`, `rollback: true`, `accept_loss: true`를 보낸다

#### Scenario: 중단하고 되돌리기

- **GIVEN** 일반 업그레이드가 `blocked`이고 `from_version`인 `0.1.24`의 묶음이 있다
- **WHEN** 쓰기 권한이 있는 운영자가 중단하고 되돌리기를 확인한다
- **THEN** 업그레이드 중단을 요청하고 진행 중인 업그레이드가 없어지면 `0.1.24` 확인 창을 연다

### Requirement: 멈춘 노드에서는 온전히 남은 앞 판 중 가장 높은 판을 고른다

`orbivisord rollback-local`은 로컬 저장소를 열 수 있고 데몬 유닛 상태가 `inactive` 또는 `failed`일 때 이 노드에 남은 앞 판 중
서명된 목록과 노드용 파일의 크기·해시 확인을 통과하는 가장 높은 판을 골라야 한다(SHALL).

#### Scenario: 로컬에서 후보를 고른 뒤 실패한다

- **WHEN** 파일 검사를 통과한 가장 높은 판을 고른 뒤 상태를 읽지 못하거나 설치 시험에 실패한다
- **THEN** 오류로 끝내고 다음으로 낮은 판을 시도하지 않는다

#### Scenario: 데몬이 재시작을 기다린다

- **WHEN** 저장소가 이미 열려 있거나 `ActiveState`가 `activating`이다
- **THEN** 먼저 `systemctl stop orbivisord`를 하라는 오류로 멈춘다

#### Scenario: 가장 높은 후보가 손상됐다

- **GIVEN** 현재 판은 `9.9.10`이고 `9.9.9.1`과 `9.9.9` 묶음이 로컬에 있다
- **WHEN** `9.9.9.1`의 패키지 해시가 맞지 않는다
- **THEN** 다음 후보인 `9.9.9`를 골라 확인한다

### Requirement: 로컬 롤백은 이 노드에서 확인한 뒤 명시적으로 설치한다

`orbivisord rollback-local`은 멈춘 노드의 상태·남은 로그·로컬 파일을 확인하고 읽기 불가와 미동의 손실이 없으며 설치 시험을 통과하면
`--yes`가 있을 때에만 유닛의 정지를 다시 확인하고 설치해야 한다(SHALL).

#### Scenario: 멈춘 노드에서 확인만 한다

- **WHEN** `--yes` 없이 호환되는 묶음으로 확인한다
- **THEN** 설치 명령을 보여 주고 실제 설치는 하지 않는다
- **AND** `--yes`가 있어도 읽을 수 없는 VM이 하나 있으면 `cannot read the current state: 1 vm`으로 멈춘다

#### Scenario: 설치를 마치고 데몬을 켠다

- **WHEN** `orbivisord rollback-local --yes --accept-loss`로 동의한 손실만 있고 설치가 성공한다
- **THEN** `logger`로 `orbivisord` 태그에 이전 판과 설치 판, 동의 여부를 남기려 한 뒤 `systemctl start orbivisord`를 실행한다
- **AND** 저널 기록에 실패하면 경고만 내고, 데몬 시작이 실패하면 설치는 됐지만 데몬이 뜨지 않았다는 오류를 낸다

#### Scenario: 멈춘 뒤 다른 노드에서 쓴 기록

- **WHEN** 다른 노드에서 변경한 기록이 이 노드의 저장소에 없다
- **THEN** 그 기록은 확인 대상에 들어가지 않는다고 알린다
- **AND** 온라인 확인처럼 로그를 정리하거나 읽지 못하는 완료 Task를 손실로 바꿔 지우지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 롤백 확인과 시작에는 관리자 권한과 모든 노드의 기능 지원이 필요하다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/update_bundles.rs::check_bundle_rollback` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/node.rs::UPGRADE_ROLLBACK` | `crates/orbivisor-api/tests/update_bundles.rs::only_newer_nodes_that_know_rollback_are_checked_and_only_by_administrators` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 확인 요청은 더 새 판이 도는 온라인 노드에만 작업을 보낸다 | `crates/orbivisor-api/src/update_bundles.rs::check_bundle_rollback` `crates/orbivisor-api/src/update_bundles.rs::view` `crates/orbivisor-api/src/resources.rs::lookup` `crates/orbivisor-types/src/version.rs::compare` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/state_backup.rs::start` | `crates/orbivisor-api/tests/update_bundles.rs::only_newer_nodes_that_know_rollback_are_checked_and_only_by_administrators` `crates/orbivisor-api/tests/update_bundles.rs::an_older_bundle_is_prepared_and_checked_with_its_own_binary` | 시험 |
| 묶음 준비와 호환성 확인은 결과를 따로 기록한다 | `crates/orbivisor-api/src/update_bundles.rs::prepare` `crates/orbivisor-api/src/rollback_check.rs::rollback_check` `crates/orbivisor-api/src/rollback_check.rs::rollback_seen` `crates/orbivisor-api/src/update_bundles.rs::record` `crates/orbivisor-types/src/update_bundle.rs::RollbackSeen` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/update_bundles.rs::an_older_bundle_is_prepared_and_checked_with_its_own_binary` `crates/orbivisor-api/tests/update_bundles.rs::a_version_that_cannot_answer_says_so` | 시험 |
| 앞 판의 데몬을 꺼내기 전에 묶음과 패키지를 검증한다 | `crates/orbivisor-types/src/update_bundle.rs::ROLLBACK_FLOOR` `crates/orbivisor-api/src/update_bundles.rs::list_bundles` `crates/orbivisor-api/src/update_bundles.rs::plan` `crates/orbivisor-api/src/update_bundles.rs::intact` `crates/orbivisor-api/src/update_bundles.rs::check_signatures` `crates/orbivisor-api/src/rollback_check.rs::check_state` | `crates/orbivisor-api/tests/update_bundles.rs::a_bundle_below_the_floor_is_refused` | 시험 |
| 클러스터 확인은 적용된 상태와 남은 로그를 함께 읽는다 | `crates/orbivisor-api/src/rollback_check.rs::check_rollback` `crates/orbivisor-api/src/rollback_check.rs::state_input` `crates/orbivisor-cluster/src/cluster.rs::compact_log` `crates/orbivisor-cluster/src/state_machine.rs::export_state` | `crates/orbivisor-api/tests/update_bundles.rs::an_older_bundle_is_prepared_and_checked_with_its_own_binary` | 시험 |
| 노드 설정과 로컬 기록도 앞 판에 보낸다 | `crates/orbivisord/src/member.rs::bundle_tools` `crates/orbivisord/src/local_state.rs::items` `crates/orbivisor-types/src/state_check.rs::LocalFile` `crates/orbivisord/src/check_state.rs::local` | `crates/orbivisord/src/local_state.rs::local_items_cover_every_known_file` `crates/orbivisord/src/check_state.rs::a_future_file_body_is_unreadable` | 시험 |
| 확인 프로세스가 상태를 읽기 전에 권한을 낮춘다 | `crates/orbivisor-api/src/rollback_check.rs::check_state` `crates/orbivisor-api/src/rollback_check.rs::extract` `crates/orbivisor-api/src/rollback_check.rs::ask` `crates/orbivisor-api/src/rollback_check.rs::drop` `crates/orbivisord/src/check_state.rs::run` `crates/orbivisord/src/check_state.rs::drop_privileges` | — | 코드 |
| 앞 판이 모든 기록에 답해야 결과를 채택한다 | `crates/orbivisor-api/src/rollback_check.rs::check_state` `crates/orbivisor-api/src/rollback_check.rs::ask` `crates/orbivisord/src/check_state.rs::check` `crates/orbivisor-types/src/state_check.rs::MAX_REPORTED` | `crates/orbivisor-api/tests/update_bundles.rs::a_version_that_cannot_answer_says_so` | 시험 |
| 앞 판이 해석하지 못하는 형식과 기록은 읽기 불가로 보고한다 | `crates/orbivisord/src/check_state.rs::check` `crates/orbivisord/src/check_state.rs::head` `crates/orbivisord/src/check_state.rs::one_item` `crates/orbivisord/src/check_state.rs::object` `crates/orbivisor-types/src/state_check.rs::safe_reason` `crates/orbivisor-cluster/src/recheck.rs::log_entry` | `crates/orbivisord/src/check_state.rs::a_newer_data_format_is_unreadable` `crates/orbivisord/src/check_state.rs::an_unknown_config_section_names_the_section_only` `crates/orbivisord/src/check_state.rs::an_unknown_kind_is_unreadable` `crates/orbivisord/src/check_state.rs::an_unknown_variant_is_unreadable` `crates/orbivisord/src/check_state.rs::an_unknown_log_command_is_unreadable` `crates/orbivisor-types/src/state_check.rs::reasons_never_carry_values` | 시험 (실기 미확인) |
| 현재 판에 비해 추가로 사라지는 설정만 손실로 남긴다 | `crates/orbivisord/src/check_state.rs::one_item` `crates/orbivisor-types/src/state_check.rs::lost_paths` `crates/orbivisor-types/src/state_check.rs::walk` `crates/orbivisor-types/src/state_check.rs::without` `crates/orbivisor-api/src/rollback_check.rs::check_state` | `crates/orbivisor-types/src/state_check.rs::lost_paths_names_the_missing_fields_only` `crates/orbivisor-types/src/state_check.rs::a_changed_value_is_lost_but_the_same_number_is_not` `crates/orbivisor-types/src/state_check.rs::the_baseline_removes_what_the_running_version_loses_too` `crates/orbivisord/src/check_state.rs::an_unknown_field_is_lossy` | 시험 (실기 미확인) |
| 보고서는 읽을 수 없는 기록을 우선해 보관하고 이름을 가린다 | `crates/orbivisor-api/src/rollback_check.rs::rollback_seen` `crates/orbivisor-types/src/state_check.rs::cap` `crates/orbivisor-api/src/rollback_check.rs::check_state` `crates/orbivisor-api/src/rollback_check.rs::sees_names` `crates/orbivisor-api/src/rollback_check.rs::named` `crates/orbivisor-api/src/update_bundles.rs::view` `crates/orbivisor-api/src/update_bundles.rs::list_bundles` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::preview_upgrade` | `crates/orbivisor-types/src/state_check.rs::the_worst_problems_are_kept_when_there_are_too_many` `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` | 시험 |
| 롤백은 판을 내릴 노드가 있고 올릴 노드가 없는 묶음으로만 한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::chosen_bundle` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::rollback_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::bundle_checks` `crates/orbivisor-api/src/error.rs::bad_request` | `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` | 시험 |
| 내려갈 노드마다 준비된 묶음과 한 시간 안의 확인이 필요하다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::rollback_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::not_ready` `crates/orbivisor-api/src/update_bundles.rs::choose` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::ROLLBACK_FRESH_SECS` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` | `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` | 시험 |
| 손실 동의는 읽기 불가를 해제하지 않는다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::rollback_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-types/src/upgrade.rs::UpgradeOptions` | `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` | 시험 (실기 미확인) |
| 백업과 앞 판의 취약점은 주의로 알린다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::vulnerable` `crates/orbivisor-api/src/state_backup.rs::no_recent_backup` | `crates/orbivisor-api/tests/update_bundles.rs::each_rollback_check_blocks_and_names_the_record` | 시험 |
| 롤백을 만들 때부터 앞 판의 기능으로 제한한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::rollback_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-api/src/cluster.rs::rollback_features` `crates/orbivisor-api/src/cluster.rs::shared_features` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/upgrade.rs::is_finished` | `crates/orbivisor-api/tests/update_bundles.rs::new_feature_writes_are_refused_from_the_start_of_a_rollback` | 시험 |
| 설치 직전에 현재 상태를 다시 확인한다 | `crates/orbivisor-api/src/cluster_upgrades/manager.rs::package_op` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade` `crates/orbivisor-api/src/update_bundles.rs::install_script` `crates/orbivisor-api/src/rollback_check.rs::check_rollback` `crates/orbivisor-api/src/rollback_check.rs::may_go_back` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/src/cluster_upgrades/manager.rs::the_install_task_says_whether_it_goes_back` `crates/orbivisor-api/tests/update_bundles.rs::a_plain_upgrade_never_downgrades` `crates/orbivisor-api/tests/update_bundles.rs::going_back_is_checked_again_right_before_the_install` | 시험 (실기 미확인) |
| 앞 판이 읽지 못하는 끝난 작업은 동의한 뒤 설치 전에 지운다 | `crates/orbivisor-api/src/rollback_check.rs::check_rollback` `crates/orbivisor-api/src/rollback_check.rs::finished_task` `crates/orbivisor-api/src/rollback_check.rs::drop_unreadable_tasks` `crates/orbivisor-api/src/update_bundles.rs::install_script` | `crates/orbivisor-api/tests/update_bundles.rs::finished_tasks_that_the_older_version_cannot_read_are_dropped` | 시험 (실기 미확인) |
| 낮은 판의 설치에는 패키지 형식에 맞는 인자를 쓴다 | `crates/orbivisor-api/src/update_bundles.rs::test_install` `crates/orbivisor-api/src/update_bundles.rs::downgrade_flag` `crates/orbivisor-api/src/update_bundles.rs::command` `crates/orbivisor-api/src/update_bundles.rs::install` `crates/orbivisor-api/src/updates.rs::run_unit` | `crates/orbivisor-api/tests/update_bundles.rs::an_older_bundle_is_prepared_and_checked_with_its_own_binary` `crates/orbivisor-api/tests/update_bundles.rs::an_older_deb_is_tested_as_a_downgrade` `crates/orbivisor-api/tests/update_bundles.rs::going_back_is_checked_again_right_before_the_install` | 시험 |
| 건강 확인은 앞 판도 지원하는 기능이 사라졌을 때 막는다 | `crates/orbivisor-types/src/upgrade.rs::health_problems` `crates/orbivisor-types/src/upgrade.rs::next` `crates/orbivisor-types/src/upgrade.rs::HEALTHY_FOR_MS` `crates/orbivisor-types/src/upgrade.rs::HEALTH_TIMEOUT_MS` | `crates/orbivisor-types/src/upgrade.rs::rolling_back_may_lose_only_the_newer_features` `crates/orbivisor-types/src/upgrade.rs::a_bundle_upgrade_is_healthy_only_on_the_bundles_version` `crates/orbivisor-types/src/upgrade.rs::a_rollback_goes_down_node_by_node` | 시험 |
| CLI는 요청한 묶음의 확인 결과를 기다릴 수 있다 | `crates/orbivisorctl/src/upgrade.rs::upgrade` `crates/orbivisorctl/src/upgrade.rs::POLL_EVERY` `crates/orbivisorctl/src/upgrade.rs::show_rollback` `crates/orbivisorctl/src/upgrade.rs::count` | `crates/orbivisorctl/src/upgrade.rs::the_rollback_check_names_the_records` | 시험 |
| CLI에서 손실 동의는 묶음을 지정한 롤백에만 붙인다 | `crates/orbivisorctl/src/upgrade.rs::UpgradeArgs` `crates/orbivisorctl/src/upgrade.rs::body` `crates/orbivisorctl/src/upgrade.rs::upgrade` | `crates/orbivisorctl/src/upgrade.rs::rollback_is_asked_for_by_name` | 시험 |
| 웹은 확인과 미리보기를 거쳐야 롤백을 시작한다 | `web/src/settings/RollbackDialog.tsx::RollbackDialog` `web/src/settings/RollbackDialog.tsx::problemRows` `web/src/settings/ClusterUpgradeSection.tsx::ClusterUpgradeSection` `web/src/settings/ClusterUpgradeSection.tsx::Progress` | `web/src/settings/ClusterUpgradeSection.test.tsx` | 시험 |
| 멈춘 노드에서는 온전히 남은 앞 판 중 가장 높은 판을 고른다 | `crates/orbivisord/src/rollback_local.rs::run` `crates/orbivisord/src/rollback_local.rs::unit_stopped` `crates/orbivisor-cluster/src/recover.rs::stopped_state` `crates/orbivisor-api/src/rollback_check.rs::rollback_target` `crates/orbivisor-api/src/update_bundles.rs::plan` `crates/orbivisor-api/src/update_bundles.rs::intact` `crates/orbivisor-api/src/rollback_check.rs::go_back` | `crates/orbivisord/src/rollback_local.rs::the_unit_must_be_stopped` `crates/orbivisord/src/rollback_local.rs::refuses_while_the_daemon_runs` `crates/orbivisor-api/tests/update_bundles.rs::a_stopped_node_goes_back_with_the_highest_intact_bundle` | 시험 |
| 로컬 롤백은 이 노드에서 확인한 뒤 명시적으로 설치한다 | `crates/orbivisord/src/rollback_local.rs::run` `crates/orbivisor-cluster/src/recover.rs::stopped_state` `crates/orbivisor-api/src/rollback_check.rs::go_back` `crates/orbivisor-api/src/rollback_check.rs::check_state` `crates/orbivisor-api/src/rollback_check.rs::may_go_back` | `crates/orbivisor-api/tests/update_bundles.rs::a_stopped_node_goes_back_with_the_highest_intact_bundle` | 시험 |

## 확인 메모

- **369fe894 대조** — `07e2fcaf`와 `369fe894`의 객체 종류와 상태 검사 분기를 대조했다. 실제 SCIM 그룹을 저장한 뒤 앞 판에서 읽는 시험은 하지 않았다.

- **계보**
  - `docs/superpowers/specs/2026-12-28-plan179-upgrade-rollback-design.md` §§2–4·8–10과 `docs/superpowers/plans/2026-12-28-plan179-upgrade-rollback.md`의 초안 변경·제약·검토 항목을 확인했다. 앞 판의 실행 파일로 상태를 대조하고, 로그 정리와 완료 Task 처리, 설치 직전 재확인, 멈춘 노드의 수동 설치를 더했다.
  - `docs/guide/patching.md#되돌리기`와 `docs/support-policy.md#업그레이드-경로`의 운영 절차를 대조했다. 설계 §10은 두 노드의 롤백과 새 리소스 종류·설정 절에 의한 차단을 실험실에서 확인했으며, 모르는 열거형 값과 `lossy`는 단위 시험으로만 확인했다고 명시한다(`U-164`).
- **문서와 코드의 차이**
  - `D-1398` — 설계 §8에는 보낼 계량 묶음과 `metering.redb`의 줄도 있으나 `crates/orbivisord/src/local_state.rs::items`에서 계량 파일은 `metering/open.json`만 수집한다.
  - `D-1399` — 설계 §3은 상태 백업 미설정 시 확인을 받는다고 한다. `crates/orbivisor-api/src/update_bundles.rs::check_bundle_rollback`은 확인 요청 때 백업을 시도하고 `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`과 `web/src/settings/RollbackDialog.tsx::RollbackDialog`는 최근 성공 기록이 없으면 경고만 표시한다.
- **시험이 없는 시나리오**
  - 요청과 준비 — “확인 뒤 노드 구성이 바뀌었다”, “노드별로 확인을 시작한다” 중 여러 노드의 선택과 중복 생략, “확인 대상이 없다” 중 미등록 판, “백업 키가 없다”, “별도 확인 Task가 데몬 재시작으로 끊긴다”, “확인할 파일이 바뀌었다”의 별도 확인 실패.
  - 일반 사용자의 Linux 설정, CLI의 손실만 있는 결과와 JSON 판정 순서, 웹의 문제 합산·계획 재조회, 로컬 후보 선택 뒤 중단은 코드로 확인했다.
  - 상태와 보고서 — “적용 대기와 로그 정리 실패”, “세션 이름과 지난 판의 보고서”. “일부 기록만 확인하거나 보고서가 잘렸다”의 기록 수 불일치와 `more`는 시험했지만 4 MiB·300초 경계는 코드로 확인했다.
  - 계획 — “내릴 노드가 없거나 함께 올려야 할 노드가 있다” 중 혼합 판, “중단한 업그레이드의 원래 판으로 돌아간다”의 여러 판 비교와 건너뛰기 계획, “정확히 한 시간인 경계”, “손실과 읽기 불가가 함께 있다”, “노드마다 앞 판이 알리는 기능이 다르다”.
  - 설치 — “확인 뒤 새 손실이 생겼다”, “삭제 뒤 로그를 치우지 못했다”, “deb 묶음으로 내린다”의 실제 설치 인자. “재확인에서 읽기 불가나 미동의 손실이 나왔다”에서 설치 실패는 시험했고 묶음의 결과 갱신은 코드로 확인했다.
  - CLI·로컬 — “기다리는 동안 묶음이 지워졌다”, “설치를 마치고 데몬을 켠다”, “멈춘 뒤 다른 노드에서 쓴 기록”. CLI 시험은 모의 응답을 쓰며 미리보기 인자 제약은 시작 명령과 같은 자료형을 쓴다.
- **다루지 않는 것** — 묶음의 업로드·준비·보관·삭제 및 롤백용 표시 `update-bundles`, 노드 순서·비우기·VM을 원래 노드로 되돌리는 `move_back`·일시정지와 재시도 `cluster-upgrade`, 공통 작업 처리 `tasks`, 백업의 저장과 복구 `state-backup`, 권고 가져오기 `security-advisories`.
- **남은 의문**
  - 결함 의심(`Q-1952`) — `crates/orbivisord/src/check_state.rs::check`는 두 판의 답을 비교하기 전에 `crates/orbivisor-types/src/state_check.rs::cap`으로 문제 하나의 경로를 20개까지 남긴다. 한 기록에서 양쪽이 잃는 첫 20개가 같고 앞 판만 21번째를 잃으면 `crates/orbivisor-types/src/state_check.rs::without`에서 그 기록까지 빠질 수 있다. `crates/orbivisor-api/src/rollback_check.rs::check_state`가 이 결과를 사용한다. 모의 `StateReport`에서 21번째 손실이 사라지고 `more=0`이 됐다. 실제 롤백 설치와 동의 여부는 확인하지 않았다.
