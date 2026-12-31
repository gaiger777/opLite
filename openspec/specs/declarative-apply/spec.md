# declarative-apply

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 77, 102, 178, 184, 185, 188, 192, 193, 194, 195, 200 · 안내서 `docs/guide/declarative.md#화면에서-적용하기` `docs/guide/declarative.md#매니페스트` `docs/guide/declarative.md#적용비교계획내보내기`

## Purpose

선언형 적용은 원하는 모습을 적은 매니페스트 문서 여럿을 받아 지금 클러스터와 견준 계획(만들기·바꾸기·그대로·지우기·막힘)을 세우고, 막힌 것이
없으면 의존 차례대로 적용한다. 설정을 파일로 관리하는 운영자와 자동화가 웹의 YAML 적용·API(`POST /apply`)·CLI(`apply`)·
Terraform 공급자로 쓰며, 쓰기 전에 계획을 보고 그 계획을 그대로 적용할 수 있다.

## Requirements

### Requirement: 모든 노드가 선언형 적용을 알릴 때만 연다

API는 기능 `declarative`를 알리지 않은 노드가 하나라도 있으면 `POST /apply`의 미리 보기와 적용을 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 롤링 업그레이드 중이라 `declarative`를 알리지 않은 노드가 있다
- **WHEN** 빈 `documents`로 `POST /apply?dry_run=true`를 부른다
- **THEN** 409 `cluster_upgrading`이고 문구에 그 노드의 이름이 든다

### Requirement: 어딘가의 system.read가 있으면 계획을 세울 수 있다

API는 루트든 폴더든 어딘가에 `system.read`가 있는 주체의 `POST /apply`만 받고, 아무 곳에도 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 폴더 하나의 권한만 있는 사용자

- **GIVEN** 전역 역할이 `none`이고 폴더 `/mine`의 `operator`만 받은 사용자가 있다
- **WHEN** 그 사용자가 `/mine`에 VM을 만드는 문서로 `POST /apply?dry_run=true`를 부른다
- **THEN** 200이고 `summary.create`가 1이다

#### Scenario: 아무 권한도 없는 사용자

- **GIVEN** 전역 역할이 `none`이고 받은 grant가 없다
- **WHEN** `POST /apply?dry_run=true`를 부른다
- **THEN** 본문을 읽기 전에 403 `forbidden`이다

### Requirement: 한 요청은 8 MiB와 문서 1000개까지다

API는 본문이 8 MiB(8388608바이트)를 넘으면 413 `manifest_too_large`로, 문서가 1000개를 넘으면 400 `manifest_invalid`로 거절해야 한다(SHALL).

#### Scenario: 큰 본문

- **WHEN** 9 MiB인 본문으로 `POST /apply`를 부른다
- **THEN** 413 `manifest_too_large`이고 문구가 문서를 나누라고 알린다

#### Scenario: 문서가 많다

- **WHEN** 문서 1001개를 보낸다
- **THEN** 400 `manifest_invalid`이고 문구에 한도 1000과 보낸 수 1001이 든다

### Requirement: 꼴이 틀린 문서는 요청 전체를 거절한다

API는 문서의 공통 칸이 꼴에 맞지 않거나, 볼 수 없는 리소스나 폴더·참조 때문에 먼저 막히지 않은 문서의 `spec`이 그 종류의 꼴에 맞지 않으면 계획을 세우지
않고 400 `manifest_invalid`로 거절해야 한다(SHALL).

#### Scenario: 모르는 칸

- **WHEN** `spec` 대신 `spek`을 적은 `Vm` 문서 하나로 미리 보기를 부른다
- **THEN** 400 `manifest_invalid`이고 문구가 `documents[0]: `으로 시작한다

#### Scenario: 공통 칸의 규칙

- **WHEN** 문서의 `apiVersion`이 `orbivisor.io/v1`이 아니거나, `Vm`이 아닌 문서에 `state`가 있거나, `Settings` 문서의 이름이 `cluster`가 아니거나,
  `metadata.folder`가 `/`로 시작하지 않거나 17단이다
- **THEN** 저마다 400 `manifest_invalid`이고 문구에 문서 번호가 든다

#### Scenario: 폴더를 따르지 않는 종류의 폴더

- **WHEN** `Realm` 문서에 `metadata.folder: /prod`를 적는다
- **THEN** 400 `manifest_invalid`이고 문구는 `documents[0]: Realm documents have no metadata.folder`다

#### Scenario: 종류의 spec이 틀렸다

- **WHEN** `Vm` 문서 `a`의 `spec`에 모르는 칸 `colour`를 적거나 `BackupJob` 문서의 `spec`을 비운다
- **THEN** 400 `manifest_invalid`이고, 문구는 문서 번호 대신 종류와 이름으로 시작한다(`Vm "a": spec: …`)
- **AND** 열쇠를 `spec`에서 정하는 `Folder`의 `kind`나 `Grant`의 `spec`이 틀리면 문구가 `documents[i]: `로 시작한다

#### Scenario: 참조에서 먼저 막힌 문서

- **WHEN** 없는 네트워크 `nope`을 쓰면서 모르는 칸 `colour`도 적은 `Vm` 문서로 미리 보기를 부른다
- **THEN** 200이고 그 단계는 `missing_reference`로 막히며 `colour`는 알리지 않는다

### Requirement: 한 요청에서 같은 리소스를 두 번 선언할 수 없다

API는 종류와 열쇠(대부분 이름, `Folder`는 트리와 경로, `Grant`는 내용 전체)가 같은 문서가 둘이면 400 `manifest_duplicate`로 거절해야 한다(SHALL).

#### Scenario: 같은 이름의 보안 그룹 둘

- **WHEN** 이름이 `a`인 `SecurityGroup` 문서 둘로 미리 보기를 부른다
- **THEN** 400 `manifest_duplicate`이고 문구는 `documents[1]: SecurityGroup "a" is declared twice`다

#### Scenario: 부모가 다른 같은 이름의 폴더

- **WHEN** `/a` 아래의 `web`과 `/b` 아래의 `web`을 `Folder` 문서로 함께 적는다
- **THEN** 열쇠가 달라 거절하지 않는다

### Requirement: 적용 차례는 서버가 정한다

API는 문서를 적은 차례와 관계없이 다른 문서가 참조한 문서(상위 폴더 포함)를 앞에 두고, 앞뒤가 정해지지 않은 것은 종류의 차례와 문서의 차례로 놓아 단계
번호를 매겨야 한다(SHALL).

#### Scenario: VM과 같은 묶음에서 공유 폴더 선언

- **WHEN** VM의 `shares[].share`가 같은 계획에서 만들 공유 폴더를 가리킨다
- **THEN** 공유 폴더를 참조 관계에 넣고 VM에 앞서 적용한다. 공유 폴더 갱신은 `quota_bytes`와 `snapshots`를 대상으로 한다

#### Scenario: 같은 묶음에서 버킷의 폴더를 만든다

- **WHEN** `S3Bucket` 문서가 `metadata.folder`로 같은 묶음의 `/team`을 가리킨다
- **THEN** 스토리지 폴더나 공간을 먼저 만든다. `SharedFolder`의 폴더도 같은 트리의 경로로 찾는다

#### Scenario: 거꾸로 적은 문서

- **WHEN** VM(폴더 `/prod`, 디스크 볼륨 `web01-root`), 볼륨 `web01-root`, 보안 그룹, 폴더 `prod` 차례로 적어 미리 보기를 부른다
- **THEN** 단계의 종류는 `Folder`, `SecurityGroup`, `Volume`, `Vm` 차례다
- **AND** VM 단계의 `after`는 볼륨과 폴더의 단계 번호 `[3, 1]`이다

#### Scenario: 서로 참조하지 않는 종류

- **WHEN** 참조가 없는 문서를 여럿 적는다
- **THEN** 폴더 → 스토리지 풀 → 네트워크 영역 → 네트워크 → 보안 그룹 → 라우터 → 노드 그룹 → GPU 풀 → HA 그룹 → 볼륨 → 공유 폴더 → S3 버킷 → VM → 유동 IP → 올린 TLS 인증서 → 부하 분산기 →
  배치 규칙 → HA 검사 → 백업 저장소 → 원격 → 백업 작업 → 영역(`Realm`) → 역할 → 그룹 → grant → 알림 받을 곳 → 경보 규칙 → 설정 → ACME 계정 → ACME DNS →
  인증서 → 노드 하드웨어 → 노드 전원의 차례다

#### Scenario: 참조의 고리

- **GIVEN** 문서 `b`와 `c`가 서로를 참조한다(지금 있는 종류로는 만들 수 없고 검사만 있다)
- **WHEN** 차례를 정한다
- **THEN** 400 `manifest_cycle`이고 문구의 끝이 `Vm b -> Vm c -> Vm b`처럼 고리만 보인다

### Requirement: 미리 보기는 계획만 답하고 아무것도 쓰지 않는다

API는 `POST /apply?dry_run=true`를 받으면 계획(`plan`, `base_revision`, `steps`, `summary`)을 200으로 답하고 클러스터에 아무것도 쓰지 않아야
한다(SHALL).

#### Scenario: 넷을 만드는 계획

- **WHEN** 없는 폴더·보안 그룹·볼륨·VM을 적어 미리 보기를 부른다
- **THEN** 200이고 `summary`는 `create` 4, `update`·`delete`·`unchanged`·`blocked` 0이다
- **AND** 단계마다 `n`, `kind`, `name`, `action`이 있고 VM 단계의 `diff`에 `path`가 `memory_mib`, `op`이 `add`인 줄이 있다
- **AND** 클러스터의 revision이 그대로다

#### Scenario: 웹에서 변경 내용을 확인한다

- **WHEN** 웹에서 세트 `web-prod`와 YAML 문서를 작성하고 변경 내용을 확인한다
- **THEN** `POST /apply?dry_run=true`의 JSON 본문에 `apply_set`과 변환한 `documents`가 들어가고 변경 사유를 입력하는 칸은 없다
- **AND** 웹은 요약에 `unchanged` 개수를 포함하되 단계 목록에서는 제외하고, 나머지는 서버 순서대로 문제·변경 필드와 해당하는 경우 `restart` 안내를 보인다

#### Scenario: 감사에 남는 미리 보기

- **WHEN** 미리 보기와 적용을 차례로 부른다
- **THEN** 미리 보기의 감사 줄은 상태 200에 `outcome`이 `dry_run`이고 `task`가 없다
- **AND** 적용의 감사 줄은 상태 202에 `outcome`이 없고 `task`가 적용 Task의 id다

### Requirement: 함께 쓸 수 없는 인자는 거절한다

API는 `apply_set` 없이 `prune`을 주거나 미리 보기에 저장한 계획(`plan`)을 주면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 묶음 없는 가지치기

- **WHEN** `{"documents": [], "prune": true}`로 `POST /apply`를 부른다
- **THEN** 400 `invalid_request`이고 문구는 `prune needs an apply_set`이다

#### Scenario: 계획의 미리 보기

- **WHEN** `{"plan": "<계획 id>"}`로 `POST /apply?dry_run=true`를 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 같은 계획이 먼저 만들 것은 있는 것으로 친다

API는 계획을 세울 때 같은 요청이 먼저 만들 리소스를 참조하는 문서를 막지 않고, 새로 만들 VM은 그 요청이 만들 볼륨과 배치 규칙을 얹어 미리
확인해야 한다(SHALL).

#### Scenario: 함께 만드는 볼륨과 VM

- **GIVEN** 볼륨 `web01-root`와 폴더 `/prod`가 아직 없다
- **WHEN** 그 폴더와 볼륨, 그 볼륨을 디스크로 쓰는 VM을 한 요청에 적는다
- **THEN** VM 단계는 막히지 않고 `create`다

#### Scenario: 함께 만드는 HA 그룹

- **GIVEN** HA 그룹 `pair`가 아직 없다
- **WHEN** `pair`와 `ha.group`이 `pair`인 VM을 한 요청에 적는다
- **THEN** 두 단계 모두 `create`이고 HA 그룹이 먼저다

#### Scenario: 미리 확인에서 걸린 문제

- **WHEN** 새 VM의 미리 확인이 오류나 경고를 찾는다
- **THEN** 그 단계의 `problems`에 `code`, `message`, `path`, `level`(`error` 또는 `warning`)로 담긴다

### Requirement: 막힌 단계가 하나라도 있으면 아무것도 적용하지 않는다

API는 계획에 막힌 단계(`action`이 `blocked`)가 하나라도 있으면 적용 요청을 409 `plan_blocked`로 거절하고 `details`에 계획을 담으며 Task를
만들지 않아야 한다(SHALL).

#### Scenario: 막힌 단계가 섞인 적용

- **GIVEN** 계획의 VM과 볼륨 단계가 `blocked`이고 폴더 단계는 그대로다
- **WHEN** 미리 보기 없이 `POST /apply`를 부른다
- **THEN** 409 `plan_blocked`이고 `details.steps`에 막힌 단계가 보이며 VM은 그대로 있다

#### Scenario: 있는 VM을 할당량보다 키운다

- **GIVEN** VM `web01`이 든 폴더에 메모리 할당량이 있다
- **WHEN** 그 할당량을 넘게 `memory_mib`를 늘린 문서로 `POST /apply`를 부른다
- **THEN** 409 `plan_blocked`이고 그 단계의 `problems`에 `code`가 `quota_exceeded`, `path`가 `quota`인 줄이 있다

#### Scenario: 경고만 있는 단계

- **GIVEN** 단계의 `problems`가 `level`이 `warning`인 것뿐이다
- **WHEN** 적용한다
- **THEN** 그 단계는 막힌 것이 아니라 202로 시작한다

### Requirement: 볼 수 없는 참조는 없는 참조와 같게 막는다

API는 문서가 가리키는 매니페스트 종류의 리소스나 폴더(`GpuPool`의 `allowed_folders`는 확인 메모의 남은 의문)가 같은 요청에도 없고 주체가 볼 수 있는 것 가운데에도 없으면, 실제로 있는지를 드러내지 않는 같은
문구로 그 단계를 `missing_reference`로 막아야 한다(SHALL).

#### Scenario: 볼 수 없는 네트워크와 없는 네트워크

- **GIVEN** 사용자가 폴더 `/mine`만 볼 수 있고, 네트워크 `hidden`은 다른 폴더에 있으며 `nope`은 없다
- **WHEN** 두 네트워크를 저마다 쓰는 VM 문서로 미리 보기를 부른다
- **THEN** 두 단계 모두 `missing_reference`이고 문구는 `Network "hidden" not found`와 `Network "nope" not found`로 꼴이 같다

#### Scenario: 볼 수 없는 폴더

- **WHEN** 같은 사용자가 볼 수 없는 폴더 `/theirs`와 없는 폴더 `/nowhere`에 VM을 적는다
- **THEN** 두 단계 모두 `missing_reference`이고 문구는 `folder "/theirs" not found`와 `folder "/nowhere" not found`다

### Requirement: 바꿀 것이 있는 단계만 쓰기 권한을 본다

API는 만들거나 바꿀 것이 있는 단계에서 경로표나 그 종류의 어댑터가 정한 쓰기 권한을 보아 없으면 그 단계를 `forbidden`으로 막고 나머지 검사를 하지
않으며, 그대로인 단계에는 쓰기 권한을 요구하지 않아야 한다(SHALL).

#### Scenario: 버킷을 만들 권한을 확인한다

- **WHEN** `S3Bucket` 문서로 `/team`에 새 버킷을 계획한다
- **THEN** 해당 위치에 `storage.allocate`가 필요하다. 버킷의 접근 키를 관리할 권한은 요구하지 않는다

#### Scenario: 읽기만 할 수 있는 VM

- **GIVEN** 사용자가 VM `web01`을 볼 수 있지만 바꿀 수 없다
- **WHEN** 지금 값과 같은 문서와 `memory_mib`만 다른 문서로 저마다 미리 보기를 부른다
- **THEN** 같은 문서의 단계는 `unchanged`다
- **AND** 다른 문서의 단계는 `blocked`이고 `problems`는 `forbidden` 하나이며 문구는 `you may not change Vm "web01"`이고 `diff`는 없다

#### Scenario: 볼 수 없는 리소스를 선언한다

- **GIVEN** 볼 수 없는 폴더에 VM `web01`이 있다
- **WHEN** 이름이 `web01`인 `Vm` 문서로 미리 보기를 부른다
- **THEN** 그 단계는 `forbidden`으로 막히고 지금 값을 보이지 않는다

#### Scenario: 아직 없는 폴더에 만든다

- **GIVEN** 같은 요청이 `/mine/new` 폴더와 그 안의 VM을 만든다
- **WHEN** 계획을 세운다
- **THEN** VM을 만들 권한은 있는 가장 가까운 조상 `/mine`에서 본다

### Requirement: 바꿀 수 없는 칸과 폴더는 막는다

API는 문서가 바꿀 수 없는 칸을 지금과 다르게 적거나, 문서의 `metadata.folder`가 가리키는 이미 있는 폴더(적지 않으면 뿌리)가 리소스가 든 폴더와 다르면
그 단계를 `immutable`로 막고 지웠다가 다시 만들지 않아야 한다(SHALL).

#### Scenario: 기존 버킷의 설정을 바꾼다

- **WHEN** 잠금이 켜진 버킷의 `lock_days`를 7에서 9로 늘리고 `quota_objects`를 5로 선언한다
- **THEN** 폴더와 잠금 여부가 같으면 두 값을 함께 바꿀 수 있다. `quota_bytes`·`versioning`·`lifecycle`도 변경 대상이다
- **AND** 다른 폴더를 지정하면 `immutable`로 막힌다. 기존 잠금을 해제하거나 새로 켜려 하면 `bucket_lock_at_creation`으로 막힌다

#### Scenario: 이동을 마친 볼륨의 이전 풀을 선언한다

- **WHEN** `Volume`의 `pool`이 지금 풀과 다르다
- **THEN** `immutable`로 막고 현재 풀 이름과 함께 현재 값으로 맞추거나 `orbivisorctl volume move`를 먼저 실행하라고 안내한다

#### Scenario: 풀의 경로를 바꾼다

- **GIVEN** 디렉터리 풀 `fast`가 있다
- **WHEN** `backups`만 바꾼 문서와 `backend.path`를 바꾼 문서로 저마다 미리 보기를 부른다
- **THEN** 앞은 `update`이고 뒤는 `blocked`이며 `problems[0].code`가 `immutable`이다

#### Scenario: 다른 폴더를 적는다

- **GIVEN** VM `web01`이 `/prod`에 있고, 폴더 `/dev`도 있으며, 사용자가 두 폴더를 볼 수 있고 `web01`을 바꿀 수 있다
- **WHEN** `metadata.folder: /dev`인 문서로 미리 보기를 부른다
- **THEN** 그 단계는 `immutable`로 막히고 `path`는 `metadata.folder`다

#### Scenario: 폴더를 적지 않은 문서

- **GIVEN** 같은 상태다
- **WHEN** `metadata.folder`가 없는 `web01` 문서로 미리 보기를 부른다
- **THEN** 폴더를 그대로 두라는 뜻이 아니라 뿌리로 읽어 `immutable`로 막고, `path`는 `metadata.folder`다

#### Scenario: Folder 문서의 부모를 바꾼다

- **GIVEN** 폴더 `/a/web`과 `/b`가 있다
- **WHEN** 이름이 `web`인 `Folder` 문서에 `metadata.folder: /b`를 적는다
- **THEN** 경로가 열쇠라 막지 않고 `/b/web`을 새로 만드는 `create` 단계다

#### Scenario: 매니페스트로 바꿀 수 없는 설정

- **WHEN** 있는 `Settings`에 목록에 없는 칸을 지금과 다르게 적는다
- **THEN** 그 단계는 `immutable`로 막히고 `path`는 그 칸의 이름이다

#### Scenario: 처음 만드는 설정에 제 API의 칸을 적는다

- **GIVEN** 클러스터에 저장한 설정이 아직 없다
- **WHEN** `Settings` 문서에 `subscription`, `licenses`, `image_catalog` 가운데 하나를 적는다
- **THEN** 그 단계는 `immutable`로 막히고 `path`는 그 칸의 이름이다

### Requirement: 폴더 경로가 둘을 가리키면 막는다

API는 `metadata.folder`의 경로가 같은 이름의 종류 폴더와 공간을 함께 가리키면 하나를 고르지 않고 그 단계를 `ambiguous_folder`로 막아야
한다(SHALL).

#### Scenario: 이름이 같은 VM 폴더와 공간

- **GIVEN** 루트에 VM 폴더 `old`와 공간 `old`가 함께 있다
- **WHEN** `metadata.folder: /old`인 `Vm` 문서로 미리 보기를 부른다
- **THEN** 그 단계는 `ambiguous_folder`로 막힌다

#### Scenario: 그 트리에는 하나뿐이다

- **GIVEN** 같은 상태이고 네트워크 폴더 `old`는 없다
- **WHEN** `metadata.folder: /old`인 `Network` 문서로 미리 보기를 부른다
- **THEN** 공간 `old`로 읽어 막지 않는다

### Requirement: 공간만 쓰는 클러스터는 옛 폴더 종류를 공간으로 읽는다

API는 모든 노드가 `spaces-only`를 알리면 `Folder` 문서의 `kind`(`vm`·`network`·`storage`·`host`)와 `Grant` 문서의 `target` 앞부분을
`workspace`로 바꾸어 읽어야 한다(SHALL).

#### Scenario: 옛 열쇠로 쓴 파일

- **GIVEN** 모든 노드가 `spaces-only`를 알린다
- **WHEN** `kind: vm`인 폴더 `tf`와 `target: vm:/tf`인 grant를 적용한다
- **THEN** 만들어진 폴더의 `spec.kind`는 `workspace`다
- **AND** 같은 파일로 다시 미리 보기를 부르면 `summary.unchanged`가 2다

### Requirement: 저장한 계획은 세운 노드에서 세운 자격만 쓴다

API는 세운 계획을 받은 노드의 메모리에 30분 동안(노드마다 256개, 넘으면 오래된 것부터 버림) 두고, 그 계획의 적용은 같은 사용자의 같은 자격(세션
또는 같은 API 토큰)만 받으며 아니면 404 `plan_not_found`로 거절해야 한다(SHALL).

#### Scenario: 본 계획을 적용한다

- **WHEN** 미리 보기가 답한 `plan`을 같은 사용자가 `{"plan": "<계획 id>"}`로 `POST /apply`에 보낸다
- **THEN** 202다(같은 문서를 함께 보내도 된다)

#### Scenario: 웹에서 확인한 계획을 적용한다

- **GIVEN** 웹에서 세트 `web-prod`의 변경 내용을 확인했고 차단된 단계가 없다
- **WHEN** 적용을 누른다
- **THEN** 웹은 `POST /apply`에 `{"plan":"<계획 id>"}`만 보내고, 응답의 Task를 추적하며 묶음과 변경 기록을 새로 읽은 뒤 `/apply-sets/web-prod`로 이동한다
- **AND** 202는 작업 시작이다. 이후 단계의 실패는 작업 기록에서 확인한다

#### Scenario: 다른 사용자와 다른 자격

- **GIVEN** 관리자가 세션으로 계획을 세웠다
- **WHEN** 다른 관리자가, 그리고 같은 관리자가 API 토큰으로 그 계획을 적용한다
- **THEN** 둘 다 404 `plan_not_found`다
- **AND** 토큰으로 세운 계획을 세션으로 적용해도 404다

#### Scenario: 시간이 지났거나 다른 노드다

- **WHEN** 세운 지 30분이 지났거나, 다른 노드로 보냈거나, 노드가 다시 떴다
- **THEN** 404 `plan_not_found`다

### Requirement: 본 설정이 바뀐 계획은 낡은 계획이다

API는 저장한 계획의 적용에 문서를 함께 보냈는데 그 문서나 적용 인자가 계획을 세울 때와 다르거나, 계획이 본 리소스가 지워졌거나 그
이름·레이블·`spec`(서버가 쓰는 칸은 뺌)이 바뀌었거나, 만들 리소스가 그새 생겼으면 412 `plan_stale`로 거절해야 한다(SHALL).

#### Scenario: 그새 레이블이 바뀌었다

- **GIVEN** 보안 그룹 `web-sg`를 바꾸는 계획을 세웠고 그 뒤 누가 그 그룹에 레이블을 달았다
- **WHEN** 그 계획을 적용한다
- **THEN** 412 `plan_stale`이다

#### Scenario: 다른 문서를 함께 보낸다

- **WHEN** 저장한 계획의 id와 계획 때와 다른 `documents`를 함께 보낸다
- **THEN** 412 `plan_stale`이다

#### Scenario: 같은 문서에 다른 인자를 함께 보낸다

- **GIVEN** `"apply_set": "web"`으로 계획을 세웠다
- **WHEN** 그 계획의 id와 같은 `documents`를 `apply_set` 없이 보낸다
- **THEN** 412 `plan_stale`이다(`prune`, `prune_data`, `manager`, `force_conflicts`가 다를 때도 같다)

#### Scenario: 문서 없이 다른 인자를 보낸다

- **WHEN** 저장한 계획의 id에 계획 때와 다른 `force_conflicts`만 더해 `documents` 없이 보낸다
- **THEN** 그 인자를 견주지 않고 저장한 계획대로 202로 시작한다

#### Scenario: 본 리소스가 지워졌다

- **GIVEN** 보안 그룹 `web-sg`를 바꾸는 계획을 세운 뒤 누가 그 그룹을 지웠다
- **WHEN** 그 계획을 적용한다
- **THEN** 412 `plan_stale`이다

#### Scenario: 상태만 바뀌었다

- **GIVEN** 계획을 세운 뒤 그 그룹의 status만 다시 쓰여 revision이 올랐다
- **WHEN** 그 계획을 적용한다
- **THEN** 202이고 적용이 성공한다

#### Scenario: VM이 다른 노드로 옮겨졌다

- **GIVEN** VM `web01`의 메모리를 512로 바꾸는 계획을 세웠고 그 뒤 VM의 `node`가 바뀌었다
- **WHEN** 그 계획을 적용한다
- **THEN** 202이고 `memory_mib`는 512가 되며 VM은 새 노드에 그대로 있다

### Requirement: 적용은 Task apply로 돌고 202로 답한다

API는 막힌 단계가 없는 적용 요청을 받으면 Task `apply`를 만들어 `plan`과 `task`를 202로 답하고, 그 Task는 할 단계마다 `done/total 동작 종류 이름`
꼴의 진행을 남겨야 한다(SHALL).

#### Scenario: 묶음으로 적용한다

- **WHEN** 문서 넷과 `"apply_set": "web"`으로 `POST /apply`를 부른다
- **THEN** 202이고 답의 `task.spec.op`은 `kind`가 `apply`, `plan`이 계획 id, `set`이 묶음의 id다
- **AND** Task가 끝나면 리소스 넷이 있고 상태는 `succeeded`다

#### Scenario: 적용한 파일을 다시 적용한다

- **GIVEN** 위의 적용이 끝났다
- **WHEN** 같은 본문으로 미리 보기를 부른다
- **THEN** `summary.unchanged`가 4이고 나머지는 0이다

#### Scenario: 모두 그대로인 계획을 적용한다

- **GIVEN** 묶음 `web`으로 적용이 끝난 문서가 있다
- **WHEN** 같은 본문으로 `POST /apply`를 부른다
- **THEN** 막지 않고 202이며 Task는 할 단계 없이 `succeeded`가 되고, 묶음 `web`의 기록을 다시 쓴다

#### Scenario: 진행

- **GIVEN** 만들 단계 셋과 그대로인 단계 하나인 계획을 적용한다
- **WHEN** 둘째로 VM `web01`을 만드는 중이다
- **THEN** Task의 진행은 `2/3 create Vm web01`이다(그대로인 단계는 세지 않는다)

### Requirement: 적용은 받은 노드에서 대상마다 하나씩 돈다

Task 실행기는 `apply`를 요청을 받은 노드에서 전체 시간 제한 없이 돌리고, 대상(적용 묶음, 없으면 계획)이 같은 적용은 그 노드 안에서 앞의 것이 끝난
뒤에 시작해야 한다(SHALL).

#### Scenario: 같은 묶음의 적용 둘

- **GIVEN** 노드 `node1`에서 묶음 `web`의 적용이 돌고 있다
- **WHEN** `node1`로 묶음 `web`의 적용을 하나 더 보낸다
- **THEN** 202로 받지만 앞의 Task가 끝난 뒤에 시작한다

#### Scenario: 오래 걸리는 적용

- **WHEN** 적용이 다른 Task의 기본 시간 제한보다 오래 돈다
- **THEN** 시간 초과로 끝나지 않는다

### Requirement: 단계마다 권한과 설정을 다시 보고 쓴다

적용 Task는 단계를 할 때마다 계획을 세운 자격의 지금 권한과 대상의 지금 설정을 다시 보고, 권한이 빠졌거나 계획이 본 설정이 바뀌었거나 만들 이름이 이미
쓰이면 그 리소스를 쓰지 않고 단계를 실패로 끝내야 한다(SHALL).

#### Scenario: 토큰이 있는 SAML 영역의 표시 이름 변경

- **GIVEN** SCIM 토큰을 발급한 SAML 영역이 있다
- **WHEN** `Realm` 문서의 표시 이름을 바꾸어 적용한다
- **THEN** 영역 쓰기 요청에서 `scim`을 제외한다. 이름 표시는 바뀌고 서버가 관리하는 기존 토큰은 그대로 남는다

#### Scenario: 도는 중에 설정이 바뀌었다

- **GIVEN** 적용이 도는 동안 아직 하지 않은 단계의 VM을 누가 바꾸었다
- **WHEN** 그 단계의 차례가 된다
- **THEN** 그 VM을 쓰지 않고 Task는 원인 코드 `apply_conflict`, `cause`가 `revision_mismatch`로 실패한다

#### Scenario: 도는 중에 리소스가 지워졌다

- **GIVEN** 적용이 도는 동안 아직 하지 않은 단계의 VM을 누가 지웠다
- **WHEN** 그 단계의 차례가 된다
- **THEN** Task는 원인 코드 `apply_step_failed`, `cause`가 `not_found`로 실패한다

#### Scenario: 도는 중에 같은 이름이 생겼다

- **GIVEN** 만들 단계의 이름으로 누가 리소스를 먼저 만들었다
- **WHEN** 그 단계의 차례가 된다
- **THEN** Task는 원인 코드 `apply_step_failed`, `cause`가 `name_taken`으로 실패한다

#### Scenario: 도는 중에 권한이 빠졌다

- **GIVEN** 계획을 세운 사용자가 VM을 바꿀 권한을 잃었고 볼 수는 있다
- **WHEN** 그 VM을 바꾸는 단계의 차례가 된다
- **THEN** 그 VM을 쓰지 않고 `cause`가 `forbidden`으로 실패한다

### Requirement: 쓰기가 만든 Task가 끝난 뒤 다음 단계로 간다

적용 Task는 한 단계의 쓰기가 다른 Task를 만들었으면 그 Task가 끝날 때까지 기다린 뒤 다음 단계로 가고, 그 Task가 실패하면 그 단계를 실패로 쳐야
한다(SHALL).

#### Scenario: 볼륨을 만든 뒤 VM을 만든다

- **GIVEN** 볼륨을 만드는 단계 뒤에 그 볼륨을 쓰는 VM 단계가 있다
- **WHEN** 볼륨 단계가 볼륨 만들기 Task를 만든다
- **THEN** 그 Task가 `succeeded`가 된 뒤에 VM을 만든다

#### Scenario: 기다린 Task가 실패했다

- **WHEN** 볼륨 만들기 Task가 `failed`로 끝난다
- **THEN** 적용은 그 단계에서 원인 코드 `apply_step_failed`, `cause`가 `task_failed`로 실패한다

#### Scenario: 켜진 채로 선언한 VM

- **WHEN** `state: running`인 VM을 만든다
- **THEN** 켜질 때까지 기다리지 않고 다음 단계로 간다

### Requirement: 첫 실패에서 멈추고 끝난 단계는 되돌리지 않는다

적용 Task는 단계 하나가 실패하면 남은 단계를 하지 않고 실패로 끝내며, 이미 끝난 단계는 그대로 두고 몇 번째 단계의 무엇이 왜 실패했는지 남겨야
한다(SHALL).

#### Scenario: 둘째 단계가 실패한다

- **GIVEN** SDN이 준비되지 않은 클러스터에 폴더 `a`와 라우터 `r1`을 적용한다
- **WHEN** 폴더를 만든 뒤 라우터 만들기가 거절된다
- **THEN** Task는 `failed`이고 `status.failure.code`는 `apply_step_failed`, `params.step`은 `2/2`, `params.kind`는 `Router`다
- **AND** 폴더 `a`는 남아 있다

#### Scenario: 다시 적용한다

- **GIVEN** 위의 적용이 실패했다
- **WHEN** 라우터를 뺀 문서로 미리 보기를 부른다
- **THEN** 폴더 `a`의 단계는 `unchanged`다

### Requirement: 계획은 한 번만 적용하고 끊긴 적용은 잇지 않는다

적용 Task는 시작할 때 저장한 계획을 꺼내 쓰고, 이미 꺼냈거나 30분이 지났거나 노드가 다시 떠서 계획이 없으면 아무 단계도 하지 않고 원인 코드
`apply_plan_expired`로 실패해야 한다(SHALL).

#### Scenario: 같은 계획을 두 번 보냈다

- **GIVEN** 같은 계획 id로 `POST /apply`를 잇달아 두 번 불러 Task 둘이 생겼다
- **WHEN** 앞의 Task가 계획을 꺼내 끝난 뒤 뒤의 Task가 시작한다
- **THEN** 뒤의 Task는 `apply_plan_expired`로 실패한다

#### Scenario: 도는 중에 노드가 다시 떴다

- **GIVEN** 적용이 몇 단계를 한 뒤 orbivisord가 다시 시작했다
- **WHEN** 노드가 Task를 다시 본다
- **THEN** 이어서 하지 않고 원인 코드 `task_interrupted`로 실패하며 끝난 단계는 남는다

### Requirement: 지우는 켜진 VM은 먼저 끈다

적용 Task는 지울 VM이 꺼져 있지 않으면 원하는 전원을 꺼짐으로 바꾸고 멈춘 뒤에 지우며, 600초가 지나도 멈추지 않으면 그 단계를 `vm_running`으로
실패시켜야 한다(SHALL).

#### Scenario: 켜진 VM을 가지친다

- **GIVEN** 지울 단계의 VM `web01`이 켜져 있다
- **WHEN** 그 단계의 차례가 된다
- **THEN** `power`를 `stopped`로 쓰고, 멈춘 것을 본 뒤 VM을 지운다

#### Scenario: 게스트가 꺼지지 않는다

- **GIVEN** VM이 600초 안에 멈추지 않는다
- **WHEN** 기다리는 시간이 지난다
- **THEN** VM을 지우지 않고 Task는 원인 코드 `apply_step_failed`, `cause`가 `vm_running`으로 실패한다

### Requirement: 적용이 쓴 이력에는 출처와 사유가 남는다

적용 Task는 `POST /apply`가 세운 계획으로 쓴 설정 이력의 줄에 출처 `apply`(요청의 `manager`가 `terraform`이면 `terraform`)와 계획을 세운 요청의 사용자와
사유, 적용 묶음의 id를 담아야 한다(SHALL).

#### Scenario: 묶음으로 만든 VM

- **WHEN** `admin`이 `"apply_set": "web"`으로 VM을 만든다
- **THEN** 그 VM의 첫 이력 줄은 `source`가 `apply`, `actor.user`가 `admin`, `apply_set`이 묶음 `web`의 id다

#### Scenario: Terraform이 만든 풀

- **WHEN** `"manager": "terraform"`으로 스토리지 풀을 만든다
- **THEN** 이력 줄의 `source`는 `terraform`이고 풀에 레이블 `orbivisor.io/managed-by=terraform`이 붙는다

#### Scenario: 사유를 준 적용

- **WHEN** 머리 `orbivisor-change-reason: more memory`를 담아 계획을 세우고 적용한다
- **THEN** 그 적용이 쓴 이력 줄의 `reason`은 `more memory`다
- **AND** 저장한 계획만 적용할 때 새로 준 사유는 쓰지 않는다

### Requirement: 단계마다 감사 줄을 남긴다

적용 Task는 한 단계마다 성공이든 실패든 동작 `apply.create`·`apply.update`·`apply.delete`의 감사 줄을 계획을 세운 사용자의 이름으로, 설명에 계획
id를 담아 남겨야 한다(SHALL).

#### Scenario: 만든 단계

- **WHEN** VM `web01`을 만드는 단계가 끝난다
- **THEN** 동작이 `apply.create`, 대상이 `vm`의 `web01`, 설명이 `apply create Vm web01 (plan <계획 id>)`인 줄이 남는다

#### Scenario: 실패한 단계

- **WHEN** 단계가 실패한다
- **THEN** 같은 꼴의 설명 뒤에 `: <오류 문구>`가 붙는다

#### Scenario: 적용 요청의 줄

- **WHEN** 묶음 `web`으로 넷을 만드는 적용이 202로 시작한다
- **THEN** `POST /apply`의 감사 설명은 `apply (set web: 4 create, 0 update, 0 delete, plan <계획 id>)`다

### Requirement: CLI apply는 보인 계획을 그대로 적용한다

CLI `apply`는 먼저 미리 보기를 불러 계획을 보이고, 확인을 받은 뒤 그 계획의 id로 적용을 불러 Task가 끝나기를 기다려야 한다(SHALL).

#### Scenario: 묻지 않고 적용한다

- **WHEN** `orbivisorctl apply -f a.yaml --set web --reason INC-1 --yes`를 부른다
- **THEN** `POST /apply?dry_run=true`를 부르고, 그 답의 계획 id를 담아 `POST /apply`를 부른다
- **AND** 출력에 `+ Folder a`와 `Applied: 1 created, 0 updated, 0 deleted.`가 보인다

#### Scenario: 확인

- **GIVEN** 바꿀 것이 있는 계획이다
- **WHEN** `--yes` 없이 부른다
- **THEN** 단말이면 `Apply these changes? [y/N]`을 묻고 `y`·`Y`·`yes`가 아니면 `not applied`로 끝낸다
- **AND** 표준 입력이 단말이 아니면 묻지 않고 `not a terminal: give --yes to apply`로 끝낸다

#### Scenario: 막힌 단계가 있다

- **WHEN** 계획에 막힌 단계가 둘 있다
- **THEN** 적용을 부르지 않고 `2 step(s) are blocked; nothing was applied`로 실패한다

#### Scenario: 묶음 없이 할 것이 없다

- **WHEN** `--set` 없이 불렀고 계획이 모두 그대로다
- **THEN** 묻지 않고 `No changes.`를 쓰고 성공으로 끝낸다

#### Scenario: JSON으로 받는다

- **GIVEN** 바꿀 것이 있는 계획이다
- **WHEN** `-o json`과 `--yes`를 준다
- **THEN** 계획의 JSON을 쓰고, Task가 끝난 뒤 그 Task의 JSON을 따로 써서 문서가 둘이다
- **AND** `--no-wait`도 주면 둘째 문서는 202의 답(`plan`, `task`)이다

#### Scenario: 기다리지 않는다

- **WHEN** `--no-wait`을 준다
- **THEN** `apply started (task <id>)`를 보이고 끝낸다(주지 않으면 24시간까지 기다린다)

### Requirement: CLI apply --plan은 계획을 세운 서버에만 id를 보낸다

CLI `apply --plan`은 파일에 적힌 서버가 지금 `--server`와 같을 때만 저장한 계획의 id를 보내고, 다르면 요청을 보내지 않고 오류로 끝내야 한다(SHALL).

#### Scenario: 저장한 계획을 적용한다

- **GIVEN** `orbivisorctl plan --out plan.json`으로 계획을 저장했다
- **WHEN** 같은 서버로 `orbivisorctl apply --plan plan.json --no-wait`을 부른다
- **THEN** `POST /apply`의 본문은 `{"plan": "<계획 id>"}`뿐이고, 다시 묻지 않는다

#### Scenario: 다른 서버

- **GIVEN** 계획을 `node1`에서 세웠다
- **WHEN** `--server`를 `node2`로 주고 `apply --plan plan.json`을 부른다
- **THEN** 계획은 세운 노드에만 있다는 오류로 끝난다

### Requirement: 프록시가 참조하는 폴더와 올린 인증서를 먼저 해석한다

선언 적용은 프록시가 쓸 VM 폴더와 부하 분산기의 인증서 참조를 의존 관계로 처리하고 올린 인증서를 부하 분산기보다 앞에 두어야 한다(SHALL).

#### Scenario: 인증서와 부하 분산기를 같은 묶음으로 만든다

- **WHEN** `TlsCertificate`와 이를 `uploaded` 이름으로 참조하는 `LoadBalancer`를 적용한다
- **THEN** 저장할 때 인증서를 ID로 연결한다. 올린 인증서는 네트워크 폴더에 속하고 갱신 가능한 사양은 `chain_pem`과 `key_pem`이다
- **AND** 프록시 VM의 폴더를 같은 계획에서 만들면 적용 시점에 확인한다. 관리 VM은 일반 VM 가지치기 대상에서 빠진다

### Requirement: 설정을 쓸 때 선택된 필드를 설정 패치로 옮긴다

API는 `Settings`의 `cluster` 문서에서 바뀐 최상위 설정만 골라 `PATCH /settings` 처리기에 넘기고, 제거한 필드는 해당 패치의 초기화 값으로 보내야 한다(SHALL).

#### Scenario: 메모리 회수 설정을 지운다

- **WHEN** `memory_reclaim`이 쓰기 대상이나 원하는 저장 형태에 설정이 없다
- **THEN** `enabled: false`가 된다. 대상에 없는 칸은 패치하지 않는다

#### Scenario: 역할별 메뉴를 설정하거나 초기화한다

- **GIVEN** 모든 노드가 `declarative`와 `role-menus`를 알리고 루트의 `cluster.admin`이 있는 사용자가 적용한다
- **WHEN** 기존 설정의 `hidden_menus.viewer`를 바꾸어 계획의 변경 필드에 `hidden_menus`가 든다
- **THEN** 설정 패치에는 비교를 거친 `hidden_menus` 전체가 실리고, 기존 설정을 바꿀 때는 해당 설정의 revision으로 `If-Match`를 보낸다
- **AND** `hidden_menus: null`로 모든 역할의 숨김을 해제하면 패치에는 `hidden_menus: {}`가 실리고 저장 결과에서는 이 필드가 빠진다

#### Scenario: 메뉴 설정의 형식 오류와 쓰기 권한 거절

- **WHEN** 정상적으로 참조를 푼 `Settings` 문서에서 `hidden_menus.admin`에 `users`를 넣어 미리 본다
- **THEN** `Settings "cluster": spec:`으로 시작하는 400 `manifest_invalid`다
- **AND** 설정을 읽을 수 있으나 루트 `cluster.admin`이 없는 사용자가 유효한 메뉴 변경을 미리 보면 그 단계는 `forbidden`으로 차단된다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 선언형 적용을 알릴 때만 연다 | `crates/orbivisor-api/src/declarative/mod.rs::apply` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/declarative.rs::old_nodes_make_apply_wait_for_the_upgrade` | 시험 |
| 어딘가의 system.read가 있으면 계획을 세울 수 있다 | `crates/orbivisor-api/src/declarative/mod.rs::apply` `crates/orbivisor-api/src/authz/mod.rs::require_anywhere` | `crates/orbivisor-api/tests/declarative.rs::hidden_folders_and_networks_read_as_missing` | 시험 |
| 한 요청은 8 MiB와 문서 1000개까지다 | `crates/orbivisor-api/src/declarative/mod.rs::read_request` `crates/orbivisor-api/src/declarative/plan.rs::check_documents` | — | 코드 |
| 꼴이 틀린 문서는 요청 전체를 거절한다 | `crates/orbivisor-api/src/declarative/mod.rs::read_request` `crates/orbivisor-api/src/declarative/plan.rs::check_documents` `crates/orbivisor-api/src/declarative/plan.rs::invalid_doc` `crates/orbivisor-types/src/manifest.rs::validate` | `crates/orbivisor-api/tests/declarative.rs::bad_documents_are_refused_with_their_index` `crates/orbivisor-types/src/manifest.rs::validates_common_fields` | 시험 |
| 한 요청에서 같은 리소스를 두 번 선언할 수 없다 | `crates/orbivisor-api/src/declarative/plan.rs::check_documents` `crates/orbivisor-api/src/declarative/kinds/mod.rs::key_of_doc` | `crates/orbivisor-api/tests/declarative.rs::bad_documents_are_refused_with_their_index` | 시험 |
| 적용 차례는 서버가 정한다 | `crates/orbivisor-api/src/declarative/plan.rs::order` `crates/orbivisor-api/src/declarative/plan.rs::cycle` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::updatable` `crates/orbivisor-api/src/declarative/kinds/vm.rs::refs` `crates/orbivisor-api/src/declarative/kinds/vm.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::tree` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::tree` | `crates/orbivisor-api/src/declarative/plan.rs::documents_are_ordered_by_reference_then_kind` `crates/orbivisor-api/src/declarative/plan.rs::a_cycle_names_its_members` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/shares.rs::shared_folders_are_declared` | 시험 |
| 미리 보기는 계획만 답하고 아무것도 쓰지 않는다 | `crates/orbivisor-api/src/declarative/mod.rs::apply` `crates/orbivisor-api/src/declarative/plan.rs::make_plan` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/api.ts::planApply` `web/src/declarative/PlanTable.tsx::PlanTable` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/audit.rs::a_dry_run_and_a_started_task_are_told_apart` `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 함께 쓸 수 없는 인자는 거절한다 | `crates/orbivisor-api/src/declarative/mod.rs::read_request` `crates/orbivisor-api/src/declarative/mod.rs::apply` | — | 코드 |
| 같은 계획이 먼저 만들 것은 있는 것으로 친다 | `crates/orbivisor-api/src/declarative/plan.rs::make_plan` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |
| 막힌 단계가 하나라도 있으면 아무것도 적용하지 않는다 | `crates/orbivisor-api/src/declarative/mod.rs::start` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/quota.rs::precheck_vm` | `crates/orbivisor-api/tests/declarative.rs::pruning_keeps_data_and_annotated_objects_unless_asked` | 시험 |
| 볼 수 없는 참조는 없는 참조와 같게 막는다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/kinds/mod.rs::readable` | `crates/orbivisor-api/tests/declarative.rs::hidden_folders_and_networks_read_as_missing` | 시험 |
| 바꿀 것이 있는 단계만 쓰기 권한을 본다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/kinds/mod.rs::check_route` `crates/orbivisor-api/src/declarative/kinds/mod.rs::nearest_folder` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::may_create` | — | 코드 |
| 바꿀 수 없는 칸과 폴더는 막는다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/kinds/mod.rs::Update` `crates/orbivisor-api/src/declarative/kinds/settings.rs::PATCHABLE` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::updatable` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::update` `crates/orbivisor-api/src/buckets.rs::lock_is_fixed` | `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` `crates/orbivisor-api/tests/declarative.rs::a_moved_volume_tells_its_pool` `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` | 시험 |
| 폴더 경로가 둘을 가리키면 막는다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ambiguous` | `crates/orbivisor-api/tests/workspaces.rs::top_level_workspaces_and_folders_do_not_share_names` | 시험 |
| 공간만 쓰는 클러스터는 옛 폴더 종류를 공간으로 읽는다 | `crates/orbivisor-api/src/declarative/mod.rs::apply` `crates/orbivisor-api/src/folders.rs::spaces_only` | `crates/orbivisor-api/tests/spaces_only.rs::old_folder_keys_in_manifests_find_the_workspace` | 시험 |
| 저장한 계획은 세운 노드에서 세운 자격만 쓴다 | `crates/orbivisor-api/src/declarative/mod.rs::Plans` `crates/orbivisor-api/src/declarative/mod.rs::apply` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/api.ts::applyPlan` | `crates/orbivisor-api/tests/declarative.rs::saved_plans_go_stale_and_belong_to_their_user` `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 본 설정이 바뀐 계획은 낡은 계획이다 | `crates/orbivisor-api/src/declarative/mod.rs::apply` `crates/orbivisor-api/src/declarative/plan.rs::hash` `crates/orbivisor-api/src/declarative/plan.rs::still_valid` `crates/orbivisor-api/src/declarative/kinds/mod.rs::config_fingerprint` | `crates/orbivisor-api/tests/declarative.rs::saved_plans_go_stale_and_belong_to_their_user` `crates/orbivisor-api/tests/declarative.rs::a_vm_moved_after_the_plan_stays_on_its_new_node` `crates/orbivisor-api/src/declarative/kinds/mod.rs::the_fingerprint_skips_server_written_fields` | 시험 |
| 적용은 Task apply로 돌고 202로 답한다 | `crates/orbivisor-api/src/declarative/mod.rs::start` `crates/orbivisor-api/src/declarative/apply.rs::execute` `crates/orbivisor-api/src/declarative/apply.rs::progress` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::the_apply_set_is_recorded_in_batches` `crates/orbivisor-api/tests/audit.rs::a_dry_run_and_a_started_task_are_told_apart` `crates/orbivisor-types/src/task.rs::declarative_and_acme_ops_are_tagged` | 시험 |
| 적용은 받은 노드에서 대상마다 하나씩 돈다 | `crates/orbivisor-api/src/declarative/mod.rs::start` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::execute` | — | 코드 |
| 단계마다 권한과 설정을 다시 보고 쓴다 | `crates/orbivisor-api/src/declarative/apply.rs::run_step` `crates/orbivisor-api/src/declarative/apply.rs::seen_live` `crates/orbivisor-api/src/declarative/apply.rs::execute` `crates/orbivisor-api/src/declarative/kinds/realm.rs::request` `crates/orbivisor-api/src/declarative/kinds/realm.rs::update` `crates/orbivisor-api/src/declarative/kinds/realm.rs::without_scim` | — | 코드 |
| 쓰기가 만든 Task가 끝난 뒤 다음 단계로 간다 | `crates/orbivisor-api/src/declarative/apply.rs::run_step` `crates/orbivisor-api/src/declarative/apply.rs::wait_task` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::create` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::update` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::delete` | — | 코드 |
| 첫 실패에서 멈추고 끝난 단계는 되돌리지 않는다 | `crates/orbivisor-api/src/declarative/apply.rs::execute` | `crates/orbivisor-api/tests/declarative.rs::a_failed_step_stops_and_reapplying_does_the_rest` | 시험 |
| 계획은 한 번만 적용하고 끊긴 적용은 잇지 않는다 | `crates/orbivisor-api/src/declarative/mod.rs::Plans` `crates/orbivisor-api/src/declarative/apply.rs::run` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| 지우는 켜진 VM은 먼저 끈다 | `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` `crates/orbivisor-api/src/declarative/kinds/vm.rs::STOP_WAIT` | — | 코드 |
| 적용이 쓴 이력에는 출처와 사유가 남는다 | `crates/orbivisor-api/src/declarative/apply.rs::run` `crates/orbivisor-api/src/declarative/mod.rs::apply` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 단계마다 감사 줄을 남긴다 | `crates/orbivisor-api/src/declarative/apply.rs::record` `crates/orbivisor-api/src/declarative/apply.rs::execute` `crates/orbivisor-api/src/declarative/mod.rs::apply` | `crates/orbivisor-api/tests/overcommit.rs::declarative_apply_and_history_restore_need_an_explicit_memory_acknowledgement` | 시험 |
| CLI apply는 보인 계획을 그대로 적용한다 | `crates/orbivisorctl/src/declarative.rs::apply` `crates/orbivisorctl/src/declarative.rs::print_plan` | `crates/orbivisorctl/src/declarative.rs::apply_plans_then_applies_the_shown_plan_and_diff_sets_the_exit_code` | 시험 |
| CLI apply --plan은 계획을 세운 서버에만 id를 보낸다 | `crates/orbivisorctl/src/declarative.rs::apply` | — | 코드 |
| 프록시가 참조하는 폴더와 올린 인증서를 먼저 해석한다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs` `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::updatable` `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/vm.rs::lives` `crates/orbivisor-api/src/declarative/plan.rs` | `crates/orbivisor-api/tests/lb_tls.rs::manifests_name_the_certificates_and_keep_the_key` `crates/orbivisor-api/tests/lb_proxy.rs::manifests_name_the_proxy_folder` | 시험 |
| 설정을 쓸 때 선택된 필드를 설정 패치로 옮긴다 | `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` `crates/orbivisor-api/src/declarative/kinds/settings.rs::patch_body` `crates/orbivisor-api/src/declarative/kinds/settings.rs::write` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/apply.rs::run_step` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 계획 195의 `S3Bucket`과 `SharedFolder`의 폴더 참조, 적용 차례와 실제 쓰기 경로를 확인했다.

- `Q-2048`을 격리 API에서 재현했다. `role-menus`를 제외한 뒤 계획은 변경 1건과 차단 0건을 반환했다. 적용 작업은 `apply_step_failed`이고 원인은 `cluster_upgrading`이다. 같은 설정을 직접 쓰면 409다. [재현 기록](../../reviews/1100a375/reproduction.md)

- **1100a375 대조** — 계획 200의 설계 `docs/superpowers/specs/2026-12-31-plan200-console-help-yaml-menus-notes-design.md`와 웹의 두 요청, 설정 어댑터에서 실제 패치까지를 확인했다.
  `crates/orbivisor-api/tests/settings.rs::hidden_menus_are_checked_admin_only_and_wait_for_the_feature`는 직접 패치의 시험이다. 선언형 적용을 통한 메뉴 변경 시험으로 세지 않았다.
  직접 패치는 역할별 감사 설명을 쓰고, 선언형 경로는 `AuditNote::detached()`를 넘긴 뒤 `crates/orbivisor-api/src/declarative/apply.rs::record`가 계획 id를 포함한 단계별 감사를 남긴다.

- **439f0bb0 대조** — VM과 같은 묶음에서 공유 폴더 선언 조건을 반영했다. 선언 API와 자료형을 대조했다. 실제 마운트 단계를 포함한 통합 시험은 미확인이다.

- **369fe894 대조** — `crates/orbivisor-api/tests/declarative_kinds_a.rs::saml_realms_keep_their_scim_tokens`은 새 SCIM 사례에 한정된 시험이다. 표시 이름 변경 전후의 저장된 SCIM 필드 전체를 비교한 시험이다. 토큰 발급과 삭제는 `scim-tokens`가 다룬다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §8·§13과 계획 73이 계획·적용 Task·저장한 계획을 만들었다. §18의 스테이지 2 보고가 어딘가의
    `system.read`, 바꿀 것이 있는 단계만 보는 쓰기 권한, 막히는 폴더 옮기기를 정했고, 리뷰 1·2가 같은 자격만 쓰는 계획과 상태 쓰기로 낡지 않는 계획을 더했다.
  - 계획 77이 실패의 원인 코드(`apply_step_failed`·`apply_conflict`·`apply_plan_expired`)를, 계획 102가 옛 폴더 종류를 공간으로 읽는 것을 더했다.
- **실기 확인**: 계획 73의 배포 기록은 실험실에서 네트워크 하나를 적용하고 레이블을 바꾸고 `vlan`이 `immutable`로 막히는 것을 확인했다. 적용의 흐름을 확인하지 못했다고
  적은 곳은 Terraform VM뿐이라(이 스펙은 공급자를 다루지 않는다) `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md` 매니페스트와 `POST /apply`의 API 설명 — 칸 이름이 틀리면 `manifest_invalid`에 문서 번호와 칸이 있다 — 종류의 `spec` 안이 틀리면 번호 없이
    종류와 이름으로 알린다(열쇠를 `spec`에서 정하는 `Folder`의 `kind`와 `Grant`는 번호가 있다, `crates/orbivisor-api/src/declarative/plan.rs::invalid_doc`).
  - 같은 절의 종류 표에는 `NodePower`·`TlsCertificate`·`SharedFolder`·`S3Bucket`이 빠졌다. 코드의 33종 중 `SharedFolder`와 `S3Bucket`은 차례로 볼륨 다음, `TlsCertificate`는 부하 분산기 앞, `NodePower`는 마지막이다
    (`crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER`).
  - 같은 문서 적용·비교·계획·내보내기 — 기능이 없으면 단계가 `cluster_upgrading`으로 막힌다(설계 §8.2도 같다) — 새 VM, 새 볼륨, 새 EVPN 네트워크, 노드 그룹, GPU 풀, 새 훅 디렉터리를 쓰는 ACME DNS 공급자의 미리 확인은 그렇게 막을 수 있지만, 종류의
    기능을 미리 보는 공통 검사는 없다. 적어도 `Q-1047`·`Q-1219`의 종류는 계획을 지나고 적용하는 도중에 실패한다(`crates/orbivisor-api/src/declarative/plan.rs::plan_doc`).
  - `docs/guide/access.md` 선언형 적용과 설정 기록의 권한 — 볼 수 없는 리소스는 계획에서도 없는 것과 같은 문구다 — 참조와 폴더만 그렇고, 볼 수 없는 리소스와 같은 이름의 문서는
    `forbidden`이다(설계 §18은 코드와 같다).
  - 같은 절 — VM의 단계는 `vm.create`·`vm.config`·`vm.power`로 쓴다 — `state`를 바꾸는 단계도 `PUT /vms/{key}`의 `vm.config`만 본다(뿌리는 `Q-237`,
    `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`).
  - 설계 §8.2 — 권한을 먼저 보고 나머지 검사를 하지 않는다 — 폴더와 참조를 먼저 풀고, 바꿀 것이 있을 때만 권한을 본다.
  - 설계 §8.3 — 본 객체의 revision이 바뀌면 `plan_stale`이고 같은 사용자면 된다 — 설정의 지문을 견주고 같은 자격까지 본다(안내서는 코드와 같다).
  - 설계 §13의 표와 `crates/orbivisor-api/src/authz_routes.rs`의 주석 — 루트 `system.read` — 어딘가의 `system.read`다(안내서는 코드와 같다).
  - 설계 §13 감사 — 단계의 감사 줄이 요청 id로 묶인다 — 계획 id로만 묶인다(`D-711`).
  - `crates/orbivisor-api/src/declarative/kinds/mod.rs::adapter`의 주석 — 스물다섯 종류로 적었고 실제로는 33종이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `S3Bucket`의 폴더 동시 생성, 33종의 상대 순서, 생성 권한, 폴더 이동과 잠금 여부 변경 거절은 코드 대조다. `buckets_are_declared_without_their_keys`는 잠금 일수 변경과 키 보존을 단언한다. 해제 계획의 `blocked <= 1`만으로는 차단을 입증하지 못한다.
  - 모든 노드가 선언형 적용을 알릴 때만 연다: 문구에 든 노드 이름.
  - 어딘가의 system.read가 있으면 계획을 세울 수 있다: "아무 권한도 없는 사용자".
  - 꼴이 틀린 문서는 요청 전체를 거절한다: "폴더를 따르지 않는 종류의 폴더", "참조에서 먼저 막힌 문서". 다른 시나리오도 시험은 오류 코드만 보고 문구는 보지 않으며, "공통 칸의 규칙"은 타입의 단위 시험이다.
  - 한 요청에서 같은 리소스를 두 번 선언할 수 없다: "부모가 다른 같은 이름의 폴더"와 문구.
  - 적용 차례는 서버가 정한다: "서로 참조하지 않는 종류"의 전체 차례(시험은 몇 종류의 앞뒤만 본다).
  - 같은 계획이 먼저 만들 것은 있는 것으로 친다: "미리 확인에서 걸린 문제", 얹은 배치 규칙.
  - 막힌 단계가 하나라도 있으면 아무것도 적용하지 않는다: "경고만 있는 단계", "있는 VM을 할당량보다 키운다".
  - 바꿀 수 없는 칸과 폴더는 막는다: "다른 폴더를 적는다", "폴더를 적지 않은 문서", "Folder 문서의 부모를 바꾼다", "매니페스트로 바꿀 수 없는 설정", "처음 만드는 설정에 제 API의
    칸을 적는다".
  - 저장한 계획은 세운 노드에서 세운 자격만 쓴다: "시간이 지났거나 다른 노드다", 256개 한도. 웹 시험은 id만 보낸 것과 창 닫힘을 보고, 작업 추적·새로 읽기·이동 결과까지 직접 단언하지 않는다.
  - 미리 보기는 계획만 답하고 아무것도 쓰지 않는다 — 웹 시험은 세트명·문서와 변경 필드 표시를 확인한다. 그대로인 단계 생략, 사유 입력 제외, 재시작 표시는 코드로 확인했다.
  - 본 설정이 바뀐 계획은 낡은 계획이다: "같은 문서에 다른 인자를 함께 보낸다", "문서 없이 다른 인자를 보낸다", "본 리소스가 지워졌다", 만들 리소스가 그새 생긴 것. "다른 문서를 함께
    보낸다"는 상태 412만 단언한다.
  - 적용은 Task apply로 돌고 202로 답한다: "진행".
  - 단계마다 감사 줄을 남긴다: "실패한 단계", 동작 이름·대상·사용자, 요청 줄의 `set web: `. 시험은 `Settings`의 만들기·바꾸기 설명과 묶음 없는 요청의 설명을 본다.
  - 적용이 쓴 이력에는 출처와 사유가 남는다: 저장한 계획만 적용할 때 새 사유를 쓰지 않는 것. "사유를 준 적용"은 기능 `qemu-it`의 시험이다.
  - CLI apply는 보인 계획을 그대로 적용한다: "확인", "막힌 단계가 있다", "묶음 없이 할 것이 없다", "JSON으로 받는다", 24시간.
  - 근거가 `코드`인 요구사항에도 일부만 보는 시험이 있다: "CLI apply --plan은 계획을 세운 서버에만 id를 보낸다"는 `crates/orbivisorctl/src/declarative.rs::apply_plans_then_applies_the_shown_plan_and_diff_sets_the_exit_code`가 일부만 본다(같은 서버일 때
    본문이 계획 id뿐인 것. "다른 서버"의 거절은 보지 않는다). "지우는 켜진 VM은 먼저 끈다"는 `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes`가 일부만 본다(기능 `qemu-it`의 시험이고, 켜진 VM 둘이 지워진
    것만 본다. `power`를 `stopped`로 쓰는 것과 차례와 "게스트가 꺼지지 않는다"는 보지 않는다).
- **다루지 않는 것**:
  - 웹의 세트 작성·복원·가지치기·계획 재확인 — `apply-sets`. 메뉴 비교 — `declarative-compare`. 메뉴의 노출과 역할별 편집 — `web-shell`
  - 선언한 칸만 견주는 법, 뺀 칸의 기본값, 레이블, `managed_elsewhere`와 `force_conflicts`, `secretRef`·`secretFrom`, 계획의 비밀 가리기, `restart` 표시, 파일 읽기, CLI
    `plan`·`diff` — `declarative-compare`
  - `GET /manifests`, `/manifests/{kind}/{key}`의 읽기와 지우기, CLI `export` — `manifest-export`
  - 묶음의 만들기·기록·한도, 가지치기와 `protected`, 드리프트 — `apply-sets`. 이력의 저장, 되돌리기가 세우는 계획과 그 줄의
    출처(요청한 쪽 그대로) — `config-history`. AI 제안의 적용과 그 줄의 출처(`assistant`) — `ai-proposals`
  - 종류마다의 칸 검증·권한·바꿀 수 있는 칸의 뜻 — 그 종류의 주인: `folders`·`folder-quotas`·`storage-pools`·`networks`·`network-zones`·`security-groups`·`sdn-routers`·
    `floating-ips`·`load-balancers`·`ha-groups`·`ha-checks`·`placement-rules`·`node-groups`·`gpu-pools`·`volumes`·`vm-config`·`backup-stores`·`backup-jobs`·`remotes`·`auth-realms`·`user-groups`·`permissions`·
    `notification-targets`·`alert-rules`·`cluster-settings`·`usage-metering`·`hardware-health`·`node-power-settings`·`acme-certificates`
  - 새 VM의 미리 확인이 보는 것 — `vm-create-check`, 할당량의 셈 — `folder-quotas`, 메모리 위험 확인 주석과 감사 설명 뒤에 붙는 확인 글 — `overcommit`, 잠금 정책 줄이기 — `backup-locks`, 폴더를 옮기기 — `folder-members`
  - 레이블 울타리가 있는 토큰의 쓰기 제한 — `api-tokens`. Terraform 공급자의 공통 동작(리소스마다 미리 보기와 적용을 부르는 법, Task 기다리기)은 지도에 맡은 스펙이 없다
  - Task의 조회·실패 기록의 공통 규칙 — `tasks`, 감사 줄의 저장과 요청의 줄 — `audit-recording`, 409 `cluster_upgrading`의 공통 판정 — `version-compat`, 권한 계산 —
    `effective-permissions`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심 — `declarative`는 지원하지만 `role-menus`를 알리지 않는 노드가 있을 때, 그 밖에는 유효한 `hidden_menus` 변경이 미리 보기를 통과할 수 있다.
    `SettingsAdapter::precheck`에서는 이 기능을 확인하지 않고 실제 패치가 `cluster_upgrading`으로 거절한다. 이때 202로 시작한 Task는 `apply_step_failed`로 끝나며
    `cause`는 `cluster_upgrading`이다. 안내서의 단계별 차단 설명(`D-1205`)과 달라 앞 단계가 이미 끝난 채로 남을 수 있다.
    근거는 `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter`, `crates/orbivisor-api/src/settings.rs::patch_settings`, `crates/orbivisor-api/src/declarative/apply.rs::execute`다.
  - 차이 대장에 이미 있는 것: `Q-1218`(영역의 레이블만 바꾸는 단계는 `cluster.admin`을 보지 않는다), `Q-1219`·`Q-1047`(계획이 권한과 기능의 부족을 미리 알리지 않는 종류 —
    네트워크 영역은 경로표와 어댑터 어디에도 쓰기 권한이 정해져 있지 않다), `Q-391`·`Q-392`(배치 규칙의 미리 확인과 차례), `Q-769`(대소문자만 다른 폴더), `Q-801`(갈린 폴더의 옛
    경로), `Q-286`·`Q-842`(바꿀 수 있는 설정 칸의 목록), `Q-899`(실패한 단계의 오류 글이 감사와 Task에 남는다), `Q-1238`(인터페이스에 기대는 것이 있는 라우터의 지우기 단계가
    실패한다), `Q-1627`(CLI `apply --set`은 파일로 바로 적용할 때 바꿀 것이 없으면 적용을 부르지 않아 묶음이 새 선언을 기억하지 않는다. 저장한 계획을 `--plan`으로 적용하면
    기억이 고쳐진다 — 그래서 이 스펙은 `--set`이 없는 경우만 적었다), `Q-1622`(모두 그대로인 적용도 묶음의 기억을 바꾼다 — `apply-sets`), `Q-1687`(그대로인 단계는 읽기만 보아 비밀이 맞는지 드러난다 — `declarative-compare`).
  - 대장 `Q-17`과 같은 뿌리: 폴더 권한만 있는 사용자가 자기가 시작한 적용 Task를 읽지 못한다. Task 주인 표에 `Apply`가 없어 루트의 `cluster.read`로 본다. 어딘가의 `system.read`만
    있는 사용자의 `orbivisorctl apply`는 적용을 시작한 뒤 Task를 읽다가 실패로 끝난다. `POST /apply`는 폴더 사용자가 자기 폴더에 적용하도록 열려 있다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::task`.
  - `Q-1657`·`Q-1658`(`manifest-export`의 같은 의심 둘): 켜진 VM을 지울 때 끄는 권한을 따로 보지 않는 것과, 스냅샷이 남아 지울 수 없는 VM도 먼저 끄는 것. 적용의 지우기 단계도 같은 어댑터를 쓴다
    (`crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`).
  - 결함 의심: 레이블만 바꾸는 단계는 그 종류의 처리기를 지나지 않는다. 지금 동작 — 경로표와 어댑터의 권한, 설정 지문, revision은 보지만 레이블은 저장소에 바로 쓴다. 처리기 안에만 있는
    검사는 빠진다: 예를 들어 옮기는 중인 VM은 `PUT /vms/{key}`가 409 `vm_busy`로 거절하지만 레이블만 다른 단계는 쓴다. 의심하는 까닭 — 설계 §5와 어댑터 모듈의 주석은 매니페스트가 지금
    처리기로만 쓰고 저장소에 직접 쓰지 않아 검증을 비껴가지 않는다고 한다. `Q-1218`이 같은 뿌리의 네트워크 영역 쪽이다. 앵커 — `crates/orbivisor-api/src/declarative/apply.rs::run_step`,
    `crates/orbivisor-api/src/declarative/kinds/mod.rs::write_labels_as`.
  - 결함 의심: 계획의 답으로 볼 수 없는 사용자·노드·폴더의 이름이 있는지 드러난다. 지금 동작 — 그룹의 멤버와 grant의 사용자, VM·스토리지 풀·인증서의 노드, GPU 풀의 `allowed_folders`에 적은 이름은 볼 수 있는지와 쓰기 권한을 보기 전에 풀어, 없는 이름만 `missing_reference`가 된다. HA 그룹과 HA 검사의
    노드는 쓰기 권한을 본 뒤에 풀어 해당하지 않는다. 의심하는 까닭 — 다른 참조는 볼 수 없는 것과 없는 것을 같은 문구로 답한다. 증상이 가까운 줄은 `Q-779`다. 앵커 —
    `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/kinds/mod.rs::user_id`, `crates/orbivisor-api/src/declarative/kinds/mod.rs::node_id`,
    `crates/orbivisor-api/src/declarative/kinds/gpu_pool.rs::GpuPoolAdapter`.
  - 결함 의심: 폴더를 바꾼 문서의 안내가 다른 명령을 가리킨다. 지금 동작 — 폴더 아닌 리소스에도 `orbivisorctl folder move`로 옮기라고 한다. 그 명령은 폴더 자신을 옮긴다. 의심하는
    까닭 — 안내서는 `orbivisorctl folder members move`를 적었고 문구의 API도 `POST /folders/{id}/members`다. 앵커 — `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`.
  - 결함 의심: 폴더 API가 받는 이름을 매니페스트는 받지 않는다. 지금 동작 — 이름에 대문자·한글·공백이 있는 폴더를 `Folder` 문서의 이름이나 `metadata.folder`에 적으면 그 단계가 아니라
    요청 전체가 400 `manifest_invalid`다. 그런 폴더와 그 안의 리소스는 내보낸 문서도 다시 적용할 수 없다. 의심하는 까닭 — 폴더 이름은 넓은 규칙으로 보는 가지가 따로 있는데
    앞의 공통 검사가 먼저 거절해 닿지 않고, 안내서는 내보낸 것을 그대로 적용할 수 있다고 한다. 경로의 좁은 규칙은 타입의 단위 시험이 단언한다. 앵커 —
    `crates/orbivisor-types/src/manifest.rs::validate`, `crates/orbivisor-types/src/manifest.rs::folder_path`, `crates/orbivisor-api/src/declarative/plan.rs::check_documents`.
  - 결함 의심: 뿌리에 있는 리소스를 같은 요청이 만들 폴더에 적으면 계획이 막지 않는다. 지금 동작 — 아직 없는 폴더는 뿌리로 견주어, 다른 칸이 같으면 `unchanged`로 나오고 리소스는
    뿌리에 남는다. 다른 칸도 다르면 VM은 `update`로 나온 뒤 폴더를 만들고 나서 처리기의 400으로 그 단계가 실패한다. 네트워크는 `subnets`만, 보안 그룹·라우터·유동 IP·부하 분산기는 바뀐 칸만 보내므로 실패하지 않고 뿌리에 남은 채 성공한다. 의심하는 까닭 — 있는 폴더로 바꿔 적으면 `immutable`로 막고, 같은
    파일을 다시 적용할 때에야 막힌다. 앵커 — `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/apply.rs::folder_now`.
  - 의문: 볼륨과 백업 저장소의 바꾸기·지우기, grant의 지우기는 지금 설정을 다시 본 뒤 revision을 조건으로 넘기지 않는다. 그 사이에 바뀐 것은 걸러지지 않는다. 안내서와 설계 §8.3은
    `If-Match`로 쓴다고 하지만 이 종류의 API에도 그 조건이 없어 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter`,
    `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::StoreAdapter`, `crates/orbivisor-api/src/declarative/kinds/grant.rs::GrantAdapter`.
  - 의문: 시작한 적용의 계획이 돌기 전에 사라질 수 있다. 지금 동작 — 202로 받은 뒤에도 계획은 Task가 꺼낼 때까지 같은 저장소에 있어, 같은 묶음의 앞 적용을 기다리다 30분이 지나거나
    그 노드에 새 계획이 256개 쌓이면 `apply_plan_expired`로 실패한다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/declarative/mod.rs::Plans`.
  - 의문: 같은 묶음의 적용이 다른 노드에서는 함께 돌 수 있다. 줄은 노드 안에만 있다. 주석은 묶음 하나에 적용 하나라고 적었다. 앵커 — `crates/orbivisor-api/src/tasks.rs::queue`.
- **증분 근거** — 폴더 참조 누락과 같은 계획에서 폴더를 만들 때는 시험으로, 관리 VM 가지치기 제외는 코드로 확인했다. `crates/orbivisor-api/src/declarative/kinds/network.rs::precheck`의 새 EVPN 네트워크 사전 검사는 같은 적용에서 영역을 만들 수 있어 `zone_not_found`만 유예한다. 다른 오류는 `vxlan` 문제로 보고하고 실제 처리 때 다시 확인한다.
