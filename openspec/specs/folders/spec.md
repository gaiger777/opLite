# folders

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 83, 101, 102, 194, 195 · 안내서 `docs/guide/folders.md#폴더`

## Purpose

폴더는 VM·네트워크·스토리지 풀·공유 폴더·S3 버킷·호스트를 묶어 권한과 할당량을 함께 거는 자리다. 클러스터 관리자와 폴더를 맡은 팀 관리자가 API·CLI·웹·선언형 문서·Terraform으로
폴더를 만들고, 이름을 바꾸고, 다른 부모 아래로 옮기고, 지운다. 이 스펙은 폴더 트리의 꼴(종류, 부모, 이름, 깊이)과 그 트리를 읽고 바꾸는 규칙을 적는다.

## Requirements

### Requirement: 폴더 쓰기는 모든 노드가 `folders`를 알 때만 받는다

API는 기능 `folders`를 알리지 않은 노드가 하나라도 있으면 `POST /folders`, `PATCH /folders/{id}`, `DELETE /folders/{id}`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `folders`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `{"name": "x", "kind": "vm"}`으로 `POST /folders`를 부른다
- **THEN** 409 `cluster_upgrading`이고 폴더가 생기지 않는다

#### Scenario: 섞인 판에서 읽는다

- **GIVEN** `folders`를 알리지 않은 노드가 있고 폴더 `/teamA`가 이미 있다
- **WHEN** `GET /folders`와 `GET /folders/{id}`를 부른다
- **THEN** 둘 다 200이다(읽기는 이 기능을 보지 않는다)

### Requirement: 폴더는 id로 가리키고 화면 이름은 스펙에 둔다

API는 폴더를 만들 때 새 id를 리소스의 `name`으로 쓰고 받은 이름은 `spec.name`에만 두어, 부모가 다른 폴더끼리는 같은 화면 이름을 받아야 한다(SHALL).

#### Scenario: 공용 이름과 경로를 구분한다

- **WHEN** 웹이 VM 목록과 상세에서 폴더 이름을 구한다
- **THEN** 경로가 `/`이면 한국어로 공용을 표시한다. id가 없거나 트리에 없는 경우도 같다. 목록의 열과 상세 머리의 이름은 트리에 폴더가 있을 때만 보인다
- **AND** 보이는 하위 폴더는 `/team/app`처럼 경로를 쓰고 서버와 CLI의 루트 경로 `/`는 바꾸지 않는다
- **AND** 네트워크 만들기의 폴더 선택과 라우터·유동 IP·부하 분산기·TLS 인증서의 목록에서도 폴더 값이 없으면 공용으로 보인다

#### Scenario: 만든 폴더의 답

- **WHEN** 관리자가 `{"name": "prod", "kind": "workspace", "parent": "<teamA의 id>"}`로 `POST /folders`를 부른다
- **THEN** 201이고 답의 `name`은 `id`와 같은 문자열이다
- **AND** `spec.name`은 `prod`, `spec.kind`는 `workspace`, `spec.parent`는 `/teamA`의 id다

#### Scenario: 다른 부모 아래의 같은 이름

- **GIVEN** 맨 위에 `teamA`와 `teamB`가 있다
- **WHEN** `teamB` 아래에 `teamA`라는 폴더를 만든다
- **THEN** 만들어진다

#### Scenario: 화면 이름으로 조회한다

- **WHEN** `GET /folders/prod`를 부른다
- **THEN** 404 `not_found`다(경로 칸은 id만 맞는다)

### Requirement: 폴더 이름은 1~64자다

API는 폴더의 이름이 1~64자가 아니거나 `/`나 제어 문자가 들었거나 앞뒤에 공백이 있으면 만들기와 이름 바꾸기를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 받는 이름

- **WHEN** 이름이 `Team A`, `팀-가`, 글자 64개다
- **THEN** 모두 받는다

#### Scenario: 받지 않는 이름

- **WHEN** 이름이 빈 글, ` a`, `a `, `a/b`, 줄바꿈이 든 글, 글자 65개다
- **THEN** 모두 거절한다

### Requirement: 같은 부모 아래의 이름은 대소문자를 무시하고 하나다

클러스터 저장소는 같은 부모 아래(맨 위에서는 같은 종류끼리) 대소문자만 다르거나 같은 이름의 폴더가 있으면 만들기·이름 바꾸기·옮기기를 거절하고, API는 그
거절을 409 `name_taken`으로 답해야 한다(SHALL).

#### Scenario: 대소문자만 다르다

- **GIVEN** `/teamA` 아래에 VM 폴더 `prod`가 있다
- **WHEN** `/teamA` 아래에 `PROD`를 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 옮긴 자리에 같은 이름이 있다

- **GIVEN** 맨 위에 VM 폴더 `teamA`가 있고 `/teamB` 아래에도 VM 폴더 `teamA`가 있다
- **WHEN** 아래의 것을 맨 위로 옮긴다
- **THEN** 409 `name_taken`이다

#### Scenario: 자기 이름의 대소문자를 바꾼다

- **WHEN** `teamA`의 이름을 `TeamA`로 바꾼다
- **THEN** 바뀐다

#### Scenario: 두 노드에서 동시에 만든다

- **WHEN** 두 노드가 같은 부모 아래 같은 이름의 폴더를 거의 동시에 만든다
- **THEN** 먼저 커밋된 하나만 생기고 다른 하나는 409 `name_taken`이다

### Requirement: 맨 위에서 공간과 종류 폴더는 이름을 나눠 쓰지 않는다

API는 맨 위에 공간(`workspace`)과 종류 폴더(`vm`·`network`·`storage`·`host`)가 대소문자를 무시하고 같은 이름을 갖게 되는 만들기·이름 바꾸기·옮기기를
409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 종류 폴더와 같은 이름의 공간

- **GIVEN** 맨 위에 VM 폴더 `team-a`가 있다
- **WHEN** `{"name": "Team-A", "kind": "workspace"}`로 `POST /folders`를 부른다
- **THEN** 409 `name_taken`이다

#### Scenario: 종류 폴더끼리

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있고 맨 위에 VM 폴더 `team-a`가 있다
- **WHEN** 맨 위에 네트워크 폴더 `team-a`를 만든다
- **THEN** 201이다

#### Scenario: 공간 아래

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있고, 맨 위에 VM 폴더 `team-a`와 공간 `team-b`가 있다
- **WHEN** `team-b` 아래에 VM 폴더 `team-a`를 만든다
- **THEN** 201이다(맨 위가 아니면 같은 부모 아래의 규칙만 본다)

### Requirement: 부모는 그 종류를 담을 수 있는 폴더다

API는 종류 폴더의 부모가 같은 종류나 공간이 아니거나 공간의 부모가 공간이 아니면 만들기와 옮기기를 400 `invalid_request`로, 부모 폴더가 없으면 404
`not_found`로 거절해야 한다(SHALL).

#### Scenario: 공간을 종류 폴더 아래에 둔다

- **GIVEN** VM 폴더 `vms`가 있다
- **WHEN** `vms`를 부모로 공간을 만들거나, 있는 공간을 `vms` 아래로 옮긴다
- **THEN** 400이고 만들기의 메시지에 `a workspace folder cannot go in a vm folder`가 들어 있다

#### Scenario: 다른 종류 아래에 둔다

- **WHEN** VM 폴더를 부모로 네트워크 폴더를 만든다
- **THEN** 400이다

#### Scenario: 종류 폴더를 공간 아래로 옮긴다

- **WHEN** VM 폴더 `vms`의 `parent`를 공간 `team-a`로 바꾼다
- **THEN** 200이다

#### Scenario: 없는 부모

- **WHEN** 관리자가 없는 폴더의 id를 `parent`로 적어 만든다
- **THEN** 404 `not_found`다

### Requirement: 폴더는 자기 하위 트리 안으로 옮기지 못한다

클러스터 저장소는 폴더의 새 부모가 그 폴더의 자손이면 옮기기를 거절하고, API는 그 거절을 409 `folder_cycle`로 답해야 한다(SHALL).

#### Scenario: 자식 아래로 옮긴다

- **GIVEN** `/teamA` 아래에 `prod`가 있고 두 폴더에 할당량이 없다
- **WHEN** `teamA`의 `parent`를 `prod`의 id로 바꾼다
- **THEN** 409 `folder_cycle`이다

#### Scenario: 서로의 아래로 동시에 옮긴다

- **GIVEN** 맨 위에 할당량 없는 `a`와 `b`가 있다
- **WHEN** `a`를 `b` 아래로, `b`를 `a` 아래로 옮기는 요청이 차례로 커밋된다
- **THEN** 앞의 것만 되고 뒤의 것은 409 `folder_cycle`이다

#### Scenario: 자기를 부모로 적는다

- **WHEN** 관리자가 폴더의 `parent`를 그 폴더 자신의 id로 바꾼다
- **THEN** 400 `invalid_request`이고 메시지는 `a folder cannot be its own parent`다

### Requirement: 폴더 트리는 16단계까지다

클러스터 저장소는 쓰기 뒤 맨 위(1단계)부터 가장 깊은 폴더까지가 16단계를 넘으면 만들기와 옮기기를 거절하고, API는 그 거절을 409 `folder_too_deep`으로
답해야 한다(SHALL).

#### Scenario: 17단계를 만든다

- **GIVEN** 폴더가 16단계로 이어져 있다
- **WHEN** 가장 깊은 폴더 아래에 하나를 더 만든다
- **THEN** 409 `folder_too_deep`이다

#### Scenario: 자식이 있는 폴더를 옮긴다

- **GIVEN** 맨 위의 `x` 아래에 `y`가 있고 어느 폴더에도 할당량이 없다
- **WHEN** `x`를 15단계 폴더 아래로 옮긴다
- **THEN** `y`가 17단계가 되므로 409 `folder_too_deep`이다
- **AND** 14단계 폴더 아래로는 옮겨진다

### Requirement: 폴더는 클러스터에 10,000개까지 만든다

API는 종류를 가리지 않고 센 폴더가 이미 10,000개이면 `POST /folders`를 409 `too_many_folders`로 거절해야 한다(SHALL).

#### Scenario: 상한에 닿았다

- **GIVEN** 클러스터에 폴더가 10,000개 있다
- **WHEN** 관리자가 폴더를 하나 더 만든다
- **THEN** 409 `too_many_folders`다

### Requirement: 만들기는 부모의 `inventory.folder`가 있어야 한다

API는 `POST /folders`에서 `parent` 폴더의 `inventory.folder`를, `parent`가 없으면 루트의 `inventory.folder`를 요구해야 한다(SHALL).

#### Scenario: 부모를 볼 수만 있다

- **GIVEN** `alice`는 `/teamA`의 역할이 `operator`다
- **WHEN** `/teamA` 아래에 폴더를 만든다
- **THEN** 403 `forbidden`이다

#### Scenario: 부모에서 권한을 받았다

- **GIVEN** `alice`가 `/teamA`에서 `inventory.folder`가 든 역할을 받았다
- **WHEN** `/teamA` 아래에 `dev`를 만든다
- **THEN** 201이다

#### Scenario: 맨 위에 만든다

- **GIVEN** `alice`는 `/teamA`의 `inventory.folder`만 있다
- **WHEN** `parent` 없이 만든다
- **THEN** 403 `forbidden`이다

#### Scenario: 볼 수 없는 부모

- **GIVEN** `alice`는 `/teamB`를 볼 수 없다
- **WHEN** `/teamB`를 부모로 만든다
- **THEN** 없는 폴더와 같은 404다

### Requirement: 이름 바꾸기와 지우기는 그 폴더의 `inventory.folder`로 한다

API는 이름을 바꾸는 `PATCH /folders/{id}`와 `DELETE /folders/{id}`에 부모가 아니라 그 폴더 자체의 `inventory.folder`를 요구해야 한다(SHALL).

#### Scenario: 폴더 자체에만 닿는 권한

- **GIVEN** `alice`가 `/teamB`에 아래로 내려가지 않는 grant로 `inventory.folder`를 받았고 루트에는 권한이 없다
- **WHEN** `/teamB`의 이름을 `teamB2`로 바꾼다
- **THEN** 200이다

#### Scenario: 볼 수 있지만 권한이 없다

- **GIVEN** `alice`는 `/teamA`의 역할이 `operator`다
- **WHEN** `/teamA`를 지운다
- **THEN** 403 `forbidden`이다

### Requirement: 폴더 옮기기는 옛 부모와 새 부모 안 모두의 `inventory.move`가 있어야 한다

API는 `parent`를 바꾸는 `PATCH /folders/{id}`에 그 폴더와 새 부모의 `inventory.move`, 그리고 옛 부모 안 전체와 새 부모 안 전체에 닿는
`inventory.move`를 요구하고 하나라도 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 옛 부모 안의 권한이 없다

- **GIVEN** `alice`는 `/teamB`에만 닿는(내려가지 않는) `inventory.move`와 `/sandbox`의 `admin`이 있고 루트에는 권한이 없다
- **WHEN** `/teamB`를 `/sandbox` 아래로 옮긴다
- **THEN** 403이고 메시지는 `moving a folder needs inventory.move everywhere inside /`로 시작한다

#### Scenario: 맡은 폴더 안에서 옮긴다

- **GIVEN** `alice`가 `/sandbox`에서 아래로 내려가는 `admin`을 받았다
- **WHEN** `/sandbox/x`를 `/sandbox/y` 아래로 옮긴다
- **THEN** 200이다

#### Scenario: 맡은 폴더 밖으로 꺼낸다

- **GIVEN** 위와 같다
- **WHEN** `{"parent": null}`로 `/sandbox` 안의 폴더를 맨 위로 옮긴다
- **THEN** 403이다

#### Scenario: 볼 수 없는 새 부모

- **GIVEN** `alice`는 `/sandbox/x`의 `inventory.move`가 있고 `/teamB`를 볼 수 없다
- **WHEN** `/teamB`를 `/sandbox/x`의 새 부모로 적는다
- **THEN** 없는 폴더와 같은 404다

### Requirement: 보낸 칸만 바꾼다

API는 `PATCH /folders/{id}`에서 없는 칸은 그대로 두고 `parent`의 `null`은 맨 위로 옮기는 것으로 읽으며, 바뀌는 칸이 하나도 없으면 아무것도 쓰지 않고 지금
폴더를 200으로 돌려주어야 한다(SHALL).

#### Scenario: 이름만 보낸다

- **GIVEN** `/teamA/dev`에 할당량 `{"vms": 3}`이 있다
- **WHEN** `{"name": "devel"}`로 `PATCH`를 부른다
- **THEN** 200이고 `spec.name`은 `devel`, `spec.parent`와 `spec.quota`는 그대로다

#### Scenario: 이름과 부모를 함께 보낸다

- **WHEN** `{"name": "y", "parent": "<sandbox의 id>"}`로 `PATCH`를 부르고 두 권한이 모두 있다
- **THEN** 한 번의 쓰기로 둘 다 바뀐다
- **AND** 한쪽이라도 거절되면 둘 다 바뀌지 않는다

#### Scenario: 지금과 같은 값을 보낸다

- **GIVEN** 폴더를 볼 수만 있는 사용자다
- **WHEN** 지금 이름을 그대로 담아 `PATCH`를 부른다
- **THEN** 200이고 `revision`이 오르지 않는다

### Requirement: 빈 폴더만 지운다

클러스터 저장소는 자식 폴더나 그 폴더에 바로 든 리소스가 있으면 지우기를 거절하고, API는 그 거절을 409 `folder_not_empty`로 답해야 한다(SHALL).

#### Scenario: 자식 폴더가 있다

- **GIVEN** `/a` 아래에 빈 폴더 `b`가 있다
- **WHEN** `/a`를 지운다
- **THEN** 409 `folder_not_empty`다

#### Scenario: 리소스가 있다

- **GIVEN** VM `a1`이 `/teamA`에 들어 있다
- **WHEN** 관리자가 `/teamA`를 지운다
- **THEN** 409 `folder_not_empty`다

#### Scenario: 스토리지 폴더에 버킷 하나만 남았다

- **WHEN** `s3-bucket` 객체 하나가 든 스토리지 폴더를 지운다
- **THEN** 상태 머신이 `FolderNotEmpty`로 거절한다. 버킷의 크기 제한이나 저장된 객체 수와 관계없이 버킷 자체가 폴더의 구성원이다

#### Scenario: VM에 붙이지 않은 공유 폴더만 있다

- **WHEN** `shared-folder` 객체 하나가 든 스토리지 폴더를 지운다
- **THEN** 상태 머신은 `FolderNotEmpty`로 거절한다. 공유 폴더 안에 파일이 있는지는 묻지 않는다

#### Scenario: 빈 폴더

- **WHEN** 자식 폴더도 리소스도 없는 폴더에 `DELETE /folders/{id}`를 부른다
- **THEN** 204다

#### Scenario: 지우기와 넣기가 엇갈린다

- **GIVEN** 빈 폴더 `b`가 있다
- **WHEN** `b` 지우기가 먼저 커밋되고 VM을 `b`에 넣는 쓰기가 뒤에 커밋된다
- **THEN** 지우기만 되고 넣기는 없는 폴더라 거절된다

#### Scenario: 지우는 사람에게 보이지 않는 것이 들었다

- **GIVEN** `alice`는 `/teamA` 자체에만 닿는(내려가지 않는) `inventory.folder`가 있고, 볼 수 없는 VM 하나가 `/teamA`에 들어 있다
- **WHEN** `alice`가 `/teamA`를 지운다
- **THEN** 409 `folder_not_empty`다
- **AND** 네트워크 옮기기 기록 하나만 든 폴더를 지울 때도 같다

#### Scenario: 폴더를 가리키기만 하는 것

- **GIVEN** 할당량이 걸린 빈 폴더 `/old`의 id가 GPU 풀의 `allowed_folders`, API 토큰 범위의 대상, 흐름 관측의 범위, 지운 VM의 백업에 적혀 있다
- **WHEN** 관리자가 `/old`를 지운다
- **THEN** 204이고 할당량은 폴더와 함께 없어진다
- **AND** 네 곳에 적힌 id는 그대로 남고, 그 백업을 폴더를 주지 않고 복원하면 새 VM은 맨 위에 놓인다

#### Scenario: grant가 걸린 빈 폴더

- **GIVEN** 빈 폴더에 `alice`의 `viewer` grant가 걸려 있다
- **WHEN** 관리자가 그 폴더를 지운다
- **THEN** 204이고 그 grant도 없어진다(정리하는 규칙은 `permissions`)

### Requirement: `If-Match`를 주면 그 판일 때만 바꾸고 지운다

API는 바뀌는 칸이 있는 `PATCH /folders/{id}`나 `DELETE /folders/{id}`에 `If-Match`가 있고 폴더의 `revision`이 그 값과 다르면 412 `revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 그사이 바뀌었다

- **GIVEN** 폴더를 `revision` 7에서 읽은 뒤 다른 사람이 이름을 바꿨다
- **WHEN** `If-Match: 7`로 이름을 바꾸거나 지운다
- **THEN** 412 `revision_mismatch`이고 폴더는 그대로다

#### Scenario: 숫자가 아니다

- **WHEN** `If-Match: abc`로 지운다
- **THEN** 400 `invalid_request`다

### Requirement: 볼 수 있는 폴더만 보인다

API는 `GET /folders`에서 요청한 사람이 읽을 수 있는 폴더만 돌려주고, 읽을 수 없는 폴더의 `GET /folders/{id}`는 없는 폴더와 같은 404로 답해야 한다(SHALL).

#### Scenario: 폴더 사용자의 목록

- **GIVEN** 전역 역할이 `none`인 `alice`가 `/teamA`, 네트워크 폴더 `netA`, 스토리지 폴더 `stA`에서만 역할을 받았고 다른 폴더가 셋 더 있다
- **WHEN** `alice`가 `GET /folders`를 부른다
- **THEN** 그 셋만 있다

#### Scenario: 볼 수 없는 폴더

- **WHEN** `alice`가 `/teamB`의 id로 `GET /folders/{id}`를 부른다
- **THEN** 404다

#### Scenario: 부모를 볼 수 없다

- **GIVEN** `alice`가 `/teamA/prod`만 볼 수 있다
- **WHEN** `GET /folders`를 부른다
- **THEN** `prod` 하나가 있고 `spec.parent`에는 볼 수 없는 부모의 id가 그대로 있다

### Requirement: 종류로 거른 목록에는 공간도 든다

API는 `GET /folders?kind=<종류>`에 그 종류의 폴더와 공간을 함께 돌려주고, `kind=workspace`에는 공간만 돌려주어야 한다(SHALL).

#### Scenario: VM을 담을 수 있는 폴더

- **GIVEN** 클러스터의 폴더가 모두 공간이고 여덟 개다
- **WHEN** 관리자가 `GET /folders?kind=vm`을 부른다
- **THEN** 여덟 개가 다 있다

#### Scenario: 공간만

- **GIVEN** 공간 `team-a`와 VM 폴더 `teamB`가 있다
- **WHEN** `GET /folders?kind=workspace`를 부른다
- **THEN** `team-a`만 있다

#### Scenario: 모르는 종류

- **WHEN** `GET /folders?kind=volume`을 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 폴더 쓰기는 경로를 담은 감사 설명을 남긴다

API는 `/folders` 요청으로 폴더를 만들고 바꾸고 지울 때마다 감사 로그의 설명에 동작과 폴더의 경로를 적고, 그 폴더와 옛 부모·새 부모의 id를 함께 남겨야 한다(SHALL).

#### Scenario: 만들기

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있다
- **WHEN** 맨 위에 공간 `team-a`를, 이어 VM 폴더 `vms`를 만든다
- **THEN** 설명은 차례로 `folder create workspace /team-a`, `folder create /vms`다(공간만 종류를 적는다)

#### Scenario: 이름 바꾸기

- **WHEN** `/team-a`의 이름을 `team-x`로 바꾼다
- **THEN** 설명은 `folder rename "team-x" /team-x`다(경로는 바뀐 뒤의 것이다)

#### Scenario: 옮기기

- **WHEN** `/x`를 `/sandbox` 아래로 옮긴다
- **THEN** 설명은 `folder move -> /sandbox /sandbox/x`다

#### Scenario: 지우기

- **WHEN** `/teamA/prod`를 지운다
- **THEN** 설명은 `folder delete /teamA/prod`다

### Requirement: CLI는 폴더를 경로나 id로 받는다

CLI의 `folder` 명령은 폴더 인자로 `[종류:]경로`나 폴더 id를 받아, 볼 수 있는 폴더 목록에서 이름의 대소문자를 무시하고 찾은 id로 API를 불러야 한다(SHALL).

#### Scenario: 대소문자가 다른 경로

- **GIVEN** VM 폴더 `teamA` 아래에 `prod`가 있다
- **WHEN** VM 트리에서 `/teama/PROD`를 찾는다
- **THEN** `prod`의 id를 얻는다

#### Scenario: 공간을 지나는 경로

- **GIVEN** 공간 `team-b` 아래에 VM 폴더 `legacy`가 있다
- **WHEN** `--kind`를 주지 않고(기본 `vm`) `/team-b`와 `/team-b/legacy`를 찾는다
- **THEN** 공간 `team-b`와 VM 폴더 `legacy`를 차례로 찾는다

#### Scenario: 부모를 볼 수 없는 폴더

- **GIVEN** `orphan`의 부모가 목록에 없다
- **WHEN** `/orphan`을 찾는다
- **THEN** 맨 위 폴더로 보고 찾는다

#### Scenario: 찾지 못하거나 트리가 다르다

- **WHEN** VM 트리에서 `/teamB`(없음), `network:/teamA`, `teamA`(`/` 없음)를 찾는다
- **THEN** 차례로 `folder /teamB not found`, `is a network folder`가 든 글, `must be a path`가 든 글로 실패한다
- **AND** 바꾸는 요청을 보내지 않는다

#### Scenario: 트리는 `--kind`가 정한다

- **GIVEN** 네트워크 폴더 `/lan`이 있다
- **WHEN** `--kind` 없이 `folder get network:/lan`이나 `folder get <lan의 id>`를 부른다
- **THEN** 둘 다 `is a network folder; give a vm folder`가 든 글로 실패한다
- **AND** `--kind network`를 함께 주면 둘 다 찾는다

### Requirement: CLI `folder create`는 경로의 끝을 이름으로 만든다

CLI `folder create`는 경로의 마지막 조각을 이름으로, 앞의 경로를 부모로 삼아 만들고, 종류는 경로의 접두사, `--kind`, 기본값 `workspace`의 차례로 정해야 한다(SHALL).

#### Scenario: 기본 종류

- **WHEN** `folder create /lab2`를 부른다
- **THEN** `{"name": "lab2", "kind": "workspace"}`를 `POST /folders`로 보낸다

#### Scenario: 부모와 할당량

- **WHEN** `folder create /teamA/dev --kind vm --vms 5`를 부른다
- **THEN** 본문은 `name`이 `dev`, `kind`가 `vm`, `parent`가 `/teamA`의 id, `quota`가 `{"vms": 5}`다
- **AND** `folder vm:/teamA/dev created (<id>)`를 낸다

#### Scenario: 서버가 다른 종류로 만들었다

- **GIVEN** 서버가 `--kind vm`으로 부른 요청을 공간으로 만들었다
- **WHEN** 결과를 낸다
- **THEN** `folder workspace:<경로> created (<id>)`처럼 만들어진 종류를 적는다

#### Scenario: 이름이 없다

- **WHEN** `folder create /`를 부른다
- **THEN** `give the path of the new folder, like /teamA`로 실패한다

### Requirement: CLI는 폴더를 표와 트리와 JSON으로 보인다

CLI는 `folder list`를 경로·종류·id·할당량의 표로, `folder tree`를 종류마다 들여 쓴 트리로, `folder get`을 폴더 하나의 JSON으로 내야 한다(SHALL).

#### Scenario: 트리

- **GIVEN** VM 폴더 `teamA`(할당량 vCPU 32, VM 2)와 그 아래 `prod`, 부모를 볼 수 없는 VM 폴더 `orphan`, 네트워크 폴더 `TeamA`가 있다
- **WHEN** `folder tree`를 부른다
- **THEN** `vm:/`, `network:/`, `storage:/`, `workspace:/`, `host:/`의 다섯 묶음이 차례로 나온다
- **AND** `vm:/` 아래는 `orphan`, `teamA (quota: 32 vCPUs, 2 VMs)`, 한 단계 더 들여 쓴 `prod`다

#### Scenario: 공간 안의 종류 폴더

- **GIVEN** 공간 `team-b` 아래에 VM 폴더 `legacy`가 있다
- **WHEN** `folder tree`를 부른다
- **THEN** `workspace:/`의 `team-b` 아래에 `legacy [vm]`으로 나온다

#### Scenario: 표

- **WHEN** `folder list`를 부른다
- **THEN** 머리는 `PATH`, `KIND`, `ID`, `QUOTA`이고, 할당량이 없는 폴더의 `QUOTA`는 `-`다

### Requirement: CLI로 이름을 바꾸고 옮기고 지운다

CLI는 `folder rename`은 `name`만, `folder move`는 `parent`만 담은 `PATCH /folders/{id}`로, `folder delete`는 `DELETE /folders/{id}`로 보내고 트리의 루트를 대상으로
받지 않아야 한다(SHALL).

#### Scenario: 맨 위로 옮긴다

- **WHEN** `folder move /teamA/prod --to /`를 부른다
- **THEN** `prod`의 id에 `{"parent": null}`을 `PATCH`로 보내고 `folder /teamA/prod moved to /`를 낸다

#### Scenario: 이름을 바꾼다

- **WHEN** `folder rename /teamA/prod production`을 부른다
- **THEN** `{"name": "production"}`을 보내고 `folder /teamA/prod renamed to production`을 낸다

#### Scenario: 루트를 적는다

- **WHEN** `folder delete /`나 `folder move / --to /teamA`를 부른다
- **THEN** 차례로 `/ is the root of the tree, not a folder`, `the root cannot be moved`로 실패하고 바꾸는 요청을 보내지 않는다

### Requirement: 웹은 지금 보는 자리에 폴더를 만든다

웹의 폴더 만들기 카드는 지금 고른 폴더를 부모로 삼고, 종류를 묻지 않고 공간 안에서는 `workspace`로, 종류 폴더 안에서는 그 종류로 `POST /folders`를 보내야 한다(SHALL).

#### Scenario: 공간 안에 만든다

- **GIVEN** `/inventory`에서 공간 `team-a`를 골랐다
- **WHEN** 새 폴더 카드에 `dev`를 적고 Enter를 누른다
- **THEN** 본문은 `{"name": "dev", "kind": "workspace", "parent": "<team-a의 id>"}`다
- **AND** 카드는 열린 채 이름 칸이 비워진다

#### Scenario: 새 공간

- **WHEN** 새 공간 카드에 `team-b`를 적고 Enter를 누른다
- **THEN** 본문은 `parent` 없이 `{"name": "team-b", "kind": "workspace"}`다

#### Scenario: 아직 바뀌지 않은 종류 폴더

- **GIVEN** 공간으로 바뀌지 않은 VM 폴더 `vms`를 골랐다
- **WHEN** 새 폴더 카드에 `dev`를 적고 Enter를 누른다
- **THEN** 본문의 `kind`는 `vm`이고 `parent`는 `vms`의 id다

#### Scenario: 받지 못할 이름

- **WHEN** 이름이 비었거나 글자 65개이거나 `a/b`이거나 ` a`인 채 Enter를 누른다
- **THEN** 요청을 보내지 않고 카드에 `“/” 없이, 앞뒤 공백 없이 1~64자로 쓰세요.`를 보인다

### Requirement: 웹에서 폴더 이름을 바꾸고 빈 폴더를 지운다

웹은 폴더 메뉴의 이름 바꾸기를 읽은 `revision`을 `If-Match`에 담은 `PATCH /folders/{id}`로 보내고, 지우기는 경로를 보인 확인 창에서 확인한 뒤에만
`DELETE /folders/{id}`로 보내야 한다(SHALL).

#### Scenario: 이름을 바꾼다

- **GIVEN** `revision` 7인 공간 `team-a`의 이름 바꾸기 창을 열었다
- **WHEN** `team-x`를 적고 저장한다
- **THEN** `If-Match: 7`과 본문 `{"name": "team-x"}`를 보낸다

#### Scenario: 보내지 않는 이름

- **WHEN** 이름 바꾸기 창의 이름이 지금 이름과 같다
- **THEN** 저장 단추를 누를 수 없다
- **AND** `a/b`처럼 받지 못할 이름으로 저장하면 요청을 보내지 않고 칸에 까닭을 보인다

#### Scenario: 지운다

- **GIVEN** `team-a` 아래의 빈 공간 `dev`를 골랐다
- **WHEN** 지우기를 고르고 `/team-a/dev`가 적힌 확인 창에서 확인한다
- **THEN** 지운 뒤 부모 `team-a`를 연다(맨 위 폴더를 지웠으면 공용을 연다)

#### Scenario: 비지 않은 폴더

- **WHEN** 서버가 409 `folder_not_empty`로 답한다
- **THEN** 확인 창이 닫히지 않고 오류를 보인다

#### Scenario: 그 폴더의 권한이 없다

- **GIVEN** 고른 폴더의 `inventory.folder`가 없는 사용자다
- **WHEN** 폴더의 메뉴를 본다
- **THEN** 이름 바꾸기와 지우기가 없다

### Requirement: 옮기기 대화상자는 담을 수 있고 `inventory.move`가 있는 부모만 보인다

웹의 폴더 옮기기 대화상자는 그 폴더 자신과 그 아래, 지금 부모, 그 종류를 담지 못하는 폴더, `inventory.move`가 없는 폴더를 뺀 나머지만 새 부모로 보여야 한다(SHALL).

#### Scenario: 폴더 자체를 부모에서 분리한다

- **WHEN** 맨 위로 옮길 수 있는 폴더에서 다른 공간에 속하지 않는 선택지를 고른다
- **THEN** `If-Match`에 해당 폴더의 리비전을 넣고 `parent: null`을 보낸다. 성공 안내는 이동 경로 대신 분리한 폴더 이름을 쓴다

#### Scenario: 고를 수 있는 부모

- **GIVEN** 관리자가 공간 `team-a`를 옮기려 하고 `team-a/prod`, 공간 `team-b`, VM 폴더 `vms`가 있다
- **WHEN** 대화상자를 연다
- **THEN** 새 부모로 `/team-b`만 고를 수 있다(`team-a`가 이미 맨 위라 맨 위도 없다)

#### Scenario: 고를 곳이 없다

- **WHEN** 조건에 맞는 부모가 하나도 없다
- **THEN** 옮기기 단추를 누를 수 없다

#### Scenario: 여는 사이 바뀌었다

- **GIVEN** 대화상자가 받은 폴더의 `revision`보다 서버의 것이 새것이다
- **WHEN** 옮기기를 누른다
- **THEN** 그 `revision`을 `If-Match`로 보내므로 412로 끝난다

### Requirement: 선언형 `Folder` 문서의 열쇠는 종류와 경로다

API는 선언형 `Folder` 문서를 `<spec.kind>:<경로>`가 같은 폴더와 짝지어, 짝이 있으면 스펙에서는 `quota`만 바꾸고 없으면 새 폴더로 만들어야 한다(SHALL).

#### Scenario: 문서의 열쇠

- **GIVEN** `spaces-only`를 알리지 않은 노드가 있다
- **WHEN** 문서의 `metadata.name`이 `web`, `metadata.folder`가 `/prod`, `spec.kind`가 `vm`이다
- **THEN** 열쇠는 `vm:/prod/web`이고, `metadata.folder`가 없으면 `vm:/web`이다
- **AND** 모든 노드가 `spaces-only`를 알리면 종류를 `workspace`로 읽어 열쇠는 `workspace:/prod/web`이다(`declarative-apply`)

#### Scenario: 같은 문서를 다시 적용한다

- **GIVEN** 공간 `team-a`를 할당량 `{"vms": 4, "networks": 2}`로 선언해 `POST /apply`로 만들었다
- **WHEN** 같은 문서로 `POST /apply?dry_run=true`를 부른다
- **THEN** 그 단계는 `unchanged`다

#### Scenario: 할당량을 바꾼 문서

- **WHEN** 위 문서의 `quota.vms`를 6으로 바꿔 적용한다
- **THEN** 단계는 `update`이고 같은 폴더의 할당량만 바뀐다

#### Scenario: 이름이나 부모를 바꾼 문서

- **WHEN** 위 문서의 `metadata.name`을 `team-b`로 바꿔 가지치기 없이 적용한다
- **THEN** 단계는 `create`이고 새 공간 `team-b`가 생기며 `team-a`는 그대로 남는다

#### Scenario: 종류가 없다

- **WHEN** `spec.kind`가 없는 `Folder` 문서를 보낸다
- **THEN** 400 `manifest_invalid`이고 메시지에 `is required for a Folder`가 들어 있다

#### Scenario: 부모의 권한이 없다

- **GIVEN** 루트의 `inventory.folder`가 없는 사용자다
- **WHEN** 맨 위에 새 폴더를 두는 문서로 `POST /apply?dry_run=true`를 부른다
- **THEN** 그 단계는 `blocked`이고 문제의 코드는 `forbidden`이다

### Requirement: Terraform 폴더의 열쇠는 종류와 경로다

Terraform 공급자는 `orbivisor_folder`의 `id`를 `<kind>:<경로>`로 두고, `kind`·`name`·`folder`(부모 경로)가 바뀌면 폴더를 지우고 다시 만들어야 한다(SHALL).

#### Scenario: 부모가 있는 폴더

- **WHEN** `name`이 `web`, `folder`가 `/prod`, `kind`가 `vm`이다
- **THEN** 열쇠는 `vm:/prod/web`이다

#### Scenario: 부모가 없는 폴더

- **WHEN** `name`이 `prod`, `kind`가 `network`이고 `folder`가 없다
- **THEN** 열쇠는 `network:/prod`다

#### Scenario: 할당량만 바꾼다

- **WHEN** `quota`만 바꾼다
- **THEN** 다시 만들지 않고 그 자리에서 바꾼다

### Requirement: Terraform 데이터 소스는 경로로 폴더를 읽는다

Terraform 데이터 소스 `data.orbivisor_folder`는 `path`와 `kind`(기본 `vm`)로 폴더 하나를 찾아 `id`, `key`, `quota`를 내고, 없으면 오류로 끝나야 한다(SHALL).

#### Scenario: 기본 종류로 읽는다

- **GIVEN** `kind`가 `vm`인 `orbivisor_folder` 자원으로 만든 `/acc-ds`가 있다
- **WHEN** `path = "/acc-ds"`로 읽는다
- **THEN** `key`는 `vm:/acc-ds`이고 `id`가 채워진다

#### Scenario: 없는 경로

- **WHEN** 없는 경로를 읽는다
- **THEN** `Cannot read folder vm:<경로>` 오류다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 폴더 쓰기는 모든 노드가 `folders`를 알 때만 받는다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::delete_folder` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/permissions.rs::folder_writes_wait_for_every_node` | 시험 |
| 폴더는 id로 가리키고 화면 이름은 스펙에 둔다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::get_folder` `crates/orbivisor-api/src/resources.rs::lookup` `web/src/folders/folders.ts::folderLabel` `web/src/folders/folders.ts::folderPath` `web/src/vms/VmListPage.tsx` `web/src/vms/detail/VmHeader.tsx` `web/src/networks/create/common.tsx::folderPanel` `web/src/networks/create/NetworkCreate.tsx` `web/src/lb/LoadBalancersPage.tsx` `web/src/lb/create/LbCreate.tsx` `web/src/lb/tls/TlsCertificatesPage.tsx` `web/src/routing/FloatingIpsPage.tsx` `web/src/routing/RoutersPage.tsx` `web/src/routing/create/RouterCreate.tsx` | `web/src/folders/folders.test.ts` | 시험 |
| 폴더 이름은 1~64자다 | `crates/orbivisor-types/src/folder.rs::validate_folder_name` `crates/orbivisor-types/src/folder.rs::FolderSpec` | `crates/orbivisor-types/src/folder.rs::validates_folder_specs` | 시험 |
| 같은 부모 아래의 이름은 대소문자를 무시하고 하나다 | `crates/orbivisor-types/src/folder.rs::sibling_key` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/error.rs::from` | `crates/orbivisor-cluster/src/folders.rs::sibling_names_are_unique_ignoring_case` `crates/orbivisor-api/tests/permissions.rs::folder_api_checks_names_cycles_and_parent_privileges` | 시험 |
| 맨 위에서 공간과 종류 폴더는 이름을 나눠 쓰지 않는다 | `crates/orbivisor-api/src/folders.rs::check_root_name` | `crates/orbivisor-api/tests/workspaces.rs::top_level_workspaces_and_folders_do_not_share_names` | 시험 |
| 부모는 그 종류를 담을 수 있는 폴더다 | `crates/orbivisor-api/src/folders.rs::check_parent_kind` `crates/orbivisor-types/src/folder.rs::accepts` `crates/orbivisor-cluster/src/folders.rs::check_folder_write` | `crates/orbivisor-api/tests/workspaces.rs::workspace_parent_rules` `crates/orbivisor-cluster/src/folders.rs::the_parent_must_exist_in_the_same_tree` | 시험 |
| 폴더는 자기 하위 트리 안으로 옮기지 못한다 | `crates/orbivisor-cluster/src/folders.rs::check_folder_write` `crates/orbivisor-types/src/folder.rs::FolderSpec` | `crates/orbivisor-api/tests/permissions.rs::folder_api_checks_names_cycles_and_parent_privileges` `crates/orbivisor-cluster/src/folders.rs::a_folder_cannot_move_under_its_descendant` | 시험 |
| 폴더 트리는 16단계까지다 | `crates/orbivisor-cluster/src/folders.rs::check_folder_write` `crates/orbivisor-types/src/folder.rs::MAX_FOLDER_DEPTH` | `crates/orbivisor-cluster/src/folders.rs::the_tree_is_at_most_16_deep` | 시험 |
| 폴더는 클러스터에 10,000개까지 만든다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-types/src/folder.rs::MAX_FOLDERS` | — | 코드 |
| 만들기는 부모의 `inventory.folder`가 있어야 한다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::require_at` | `crates/orbivisor-api/tests/permissions.rs::folder_api_checks_names_cycles_and_parent_privileges` | 시험 |
| 이름 바꾸기와 지우기는 그 폴더의 `inventory.folder`로 한다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::moving_a_folder_needs_move_inside_both_parents` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 폴더 옮기기는 옛 부모와 새 부모 안 모두의 `inventory.move`가 있어야 한다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::require_move_inside` | `crates/orbivisor-api/tests/permissions.rs::moving_a_folder_needs_move_inside_both_parents` | 시험 |
| 보낸 칸만 바꾼다 | `crates/orbivisor-api/src/folders.rs::FolderPatch` `crates/orbivisor-api/src/folders.rs::patch_folder` | — | 코드 |
| 빈 폴더만 지운다 | `crates/orbivisor-cluster/src/folders.rs::check_delete` `crates/orbivisor-cluster/src/folders.rs::has_contents` `crates/orbivisor-api/src/folders.rs::delete_folder` `crates/orbivisor-types/src/folder.rs::member_kinds` | `crates/orbivisor-cluster/src/folders.rs::only_empty_folders_are_deleted` `crates/orbivisor-api/tests/permissions.rs::moving_members_needs_both_sides_and_changes_the_view` `crates/orbivisor-api/tests/permissions.rs::deleting_users_folders_and_objects_drops_their_grants` `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_shared_folder_limits_with_vm_disks` `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_bucket_limits_with_vm_disks` | 시험 |
| `If-Match`를 주면 그 판일 때만 바꾸고 지운다 | `crates/orbivisor-api/src/resources.rs::if_match` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::delete_folder` | — | 코드 |
| 볼 수 있는 폴더만 보인다 | `crates/orbivisor-api/src/folders.rs::list_folders` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` | 시험 |
| 종류로 거른 목록에는 공간도 든다 | `crates/orbivisor-api/src/folders.rs::list_folders` `crates/orbivisor-types/src/folder.rs::accepts` | `crates/orbivisor-api/tests/spaces_only.rs::kind_folders_become_workspaces_without_widening_access` `crates/orbivisor-api/tests/workspaces.rs::one_workspace_one_grant_covers_every_kind` | 시험 |
| 폴더 쓰기는 경로를 담은 감사 설명을 남긴다 | `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::delete_folder` `crates/orbivisor-api/src/folders.rs::folder_path` | `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` `crates/orbivisor-api/tests/workspaces.rs::one_workspace_one_grant_covers_every_kind` | 시험 |
| CLI는 폴더를 경로나 id로 받는다 | `crates/orbivisorctl/src/access.rs::resolve` `crates/orbivisorctl/src/access.rs::resolve_folder` | `crates/orbivisorctl/src/access.rs::resolves_paths_ids_and_trees` `crates/orbivisorctl/src/access.rs::resolves_paths_through_workspaces` | 시험 |
| CLI `folder create`는 경로의 끝을 이름으로 만든다 | `crates/orbivisorctl/src/access.rs::folder` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` | 시험 |
| CLI는 폴더를 표와 트리와 JSON으로 보인다 | `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::tree_lines` `crates/orbivisorctl/src/access.rs::folder_row` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` | 시험 |
| CLI로 이름을 바꾸고 옮기고 지운다 | `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::folder_id` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 웹은 지금 보는 자리에 폴더를 만든다 | `web/src/folders/create/folder.tsx::QuickFolder` `web/src/inventory/InventoryPage.tsx::InventoryPage` | `web/src/inventory/InventoryPage.test.tsx` `web/e2e/inventory.spec.ts` | 시험 (실기 미확인) |
| 웹에서 폴더 이름을 바꾸고 빈 폴더를 지운다 | `web/src/folders/FolderDialogs.tsx::RenameFolderDialog` `web/src/folders/FolderDialogs.tsx::DeleteFolderDialog` `web/src/inventory/InventoryPage.tsx::InventoryPage` | — | 코드 |
| 옮기기 대화상자는 담을 수 있고 `inventory.move`가 있는 부모만 보인다 | `web/src/inventory/FolderActions.tsx::parentChoices` `web/src/inventory/FolderActions.tsx::MoveFolderDialog` | — | 코드 |
| 선언형 `Folder` 문서의 열쇠는 종류와 경로다 | `crates/orbivisor-api/src/declarative/kinds/folder.rs::FolderAdapter` `crates/orbivisor-api/src/declarative/kinds/folder.rs::tree_of` `crates/orbivisor-api/src/declarative/kinds/mod.rs::key_of_doc` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` | `crates/orbivisor-api/tests/workspaces.rs::manifests_declare_workspaces` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` | 시험 |
| Terraform 폴더의 열쇠는 종류와 경로다 | `terraform/internal/resources/kinds.go::Key` `terraform/internal/resources/resource.go::fieldAttribute` | `terraform/internal/resources/convert_test.go::TestKeys` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 |
| Terraform 데이터 소스는 경로로 폴더를 읽는다 | `terraform/internal/datasources/datasources.go::folderID` `terraform/internal/datasources/datasources.go::folderModel` | `terraform/internal/provider/acc_test.go::TestAccDataSources` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 빈 폴더 삭제 조건에 S3 버킷을 추가하고 상태 머신의 거절 시험을 확인했다.

- **1100a375 대조** — 공용의 표시 이름과 실제 경로, 폴더의 부모를 없애는 요청을 확인했다. 경로 변환은 함수 시험으로, 화면별 표시 위치는 코드로 확인했다.

- **계보**(계획 62·83은 폴더와 남은 것이 나오는 곳만 읽었고, 계획 101·102는 설계와 코드의 주석을 따랐다):
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md`와 계획 62가 VM·네트워크·스토리지의 트리와 폴더 API를 만들었다.
  - 계획 83이 공간과 맨 위 이름 하나 규칙을, 계획 101이 호스트 폴더를 더했다. 계획 102가 종류 폴더를 공간 하나로 합쳤다.
  - 10,000개 상한은 경합하면 조금 넘을 수 있다고 설계 §18(N6)이, 맨 위 이름 하나 규칙은 두 노드에서 거의 동시에 만들면 어긋날 수 있다고 안내서의 "한계"가 받아들였다.
- **실기 확인**: 계획 83의 "남은 것"에 화면으로 공간 만들기부터 다른 사용자로 확인까지가 남아 있고 닫혔다는 기록을 찾지 못해, 웹에서 폴더를 만드는 요구사항에만
  `(실기 미확인)`을 붙였다. API와 CLI로 만들고 지우는 것은 같은 계획이 실험실에서 확인했다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` 폴더 절 끝 — `folder` 명령은 `--kind`(기본 `vm`)로 트리를 정한다 — `folder create`의 기본은 `workspace`이고, `folder list`와
    `folder tree`는 기본값 없이 모든 종류를 보인다. 앵커 `crates/orbivisorctl/src/access.rs::FolderCmd`.
  - 같은 절의 명령 예 — `folder tree`가 VM 트리만 보인다 — `--kind`가 없으면 다섯 종류의 묶음을 모두 낸다. 앵커 `crates/orbivisorctl/src/access.rs::folder`.
  - 같은 절의 "중첩" — 상한 10,000개는 세 트리의 합이다 — 공간과 호스트 폴더까지 모든 폴더를 센다. 앵커 `crates/orbivisor-api/src/folders.rs::create_folder`.
  - `PATCH /folders/{id}`의 API 설명 — 부모를 바꾸려면 그 폴더와 새 부모의 `inventory.move`가 있어야 한다 — 옛 부모 안의 권한도 본다(안내서의 "위임과 상승
    막기"는 맞다). 앵커 `crates/orbivisor-api/src/folders.rs::require_move_inside`.
  - `docs/guide/folders.md` API 표 — `GET /folders`의 `kind`는 `vm`·`network`·`storage`이고 `PATCH`의 칸은 이름·부모·할당량이다 — `workspace`와 `host`도 받고
    `PATCH`에 `kind`도 있다. 앵커 `crates/orbivisor-api/src/folders.rs::FolderQuery`.
  - Terraform `orbivisor_folder`와 데이터 소스의 `kind` 설명 — `vm`·`network`·`storage`·`workspace` 넷이다 — 서버는 선언형 문서에서 `host`도 읽는다. 앵커
    `crates/orbivisor-api/src/declarative/kinds/folder.rs::tree_of`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 폴더 쓰기는 모든 노드가 `folders`를 알 때만 받는다: `PATCH`와 `DELETE`의 409, "섞인 판에서 읽는다".
  - 폴더 이름은 1~64자다: 시험은 검증 함수만 보고 HTTP 상태는 보지 않는다.
  - 같은 부모 아래의 이름은 대소문자를 무시하고 하나다: 이름 바꾸기·옮기기는 상태 머신의 거절만 시험한다. "두 노드에서 동시에 만든다".
  - 맨 위에서 공간과 종류 폴더는 이름을 나눠 쓰지 않는다: 옮기기로 맨 위에 올라올 때.
  - 부모는 그 종류를 담을 수 있는 폴더다: "없는 부모"는 상태 머신의 거절만 시험한다.
  - 폴더는 자기 하위 트리 안으로 옮기지 못한다: "자기를 부모로 적는다"의 HTTP 상태와 메시지(시험은 검증 함수만 본다).
  - 폴더 트리는 16단계까지다: 409로 답하는 것은 오류 변환만 시험한다.
  - 만들기는 부모의 `inventory.folder`가 있어야 한다: "맨 위에 만든다", "볼 수 없는 부모".
  - 폴더 옮기기는 옛 부모와 새 부모 안 모두의 `inventory.move`가 있어야 한다: "볼 수 없는 새 부모".
  - 빈 폴더만 지운다: "자식 폴더가 있다"와 "지우기와 넣기가 엇갈린다"는 상태 머신의 거절만 시험한다. "지우는 사람에게 보이지 않는
    것이 들었다", "폴더를 가리키기만 하는 것".
  - 볼 수 있는 폴더만 보인다: "부모를 볼 수 없다".
  - 종류로 거른 목록에는 공간도 든다: "모르는 종류". "공간만"의 시험에는 종류 폴더가 없다.
  - 폴더 쓰기는 경로를 담은 감사 설명을 남긴다: "옮기기", "지우기".
  - CLI는 폴더를 경로나 id로 받는다: "트리는 `--kind`가 정한다"의 id와 `--kind network`.
  - CLI `folder create`는 경로의 끝을 이름으로 만든다: "서버가 다른 종류로 만들었다", "이름이 없다".
  - CLI는 폴더를 표와 트리와 JSON으로 보인다: "공간 안의 종류 폴더", `folder get`.
  - CLI로 이름을 바꾸고 옮기고 지운다: 옮기기의 요청과 지우기의 성공·409만 시험한다. "이름을 바꾼다", "루트를 적는다", 내는 글.
  - 웹은 지금 보는 자리에 폴더를 만든다: "아직 바뀌지 않은 종류 폴더", "받지 못할 이름".
  - 선언형 `Folder` 문서의 열쇠는 종류와 경로다: 시험은 만들기와 다시 적용의 `unchanged`만 단언한다. 나머지 네 시나리오와 열쇠의 글자.
  - Terraform 폴더의 열쇠는 종류와 경로다: 다시 만들기와 "할당량만 바꾼다".
  - Terraform 데이터 소스는 경로로 폴더를 읽는다: "없는 경로".
- **다루지 않는 것**:
  - 공간 만들기의 기능 게이트 `folder-workspaces`, 종류 폴더 만들기를 공간으로 받는 것, `PATCH /folders/{id}`의 `kind`, `folder convert`, 리더의 바꾸기 —
    `folder-spaces`
  - 리소스를 폴더에 넣고 옮기기, 권한 `inventory.move`의 주인, 목록의 `--folder`·`--recursive` — `folder-members`
  - 개수·내용·찾기와 `/inventory` 화면의 트리·옆 칸 — `inventory-view`
  - `quota` 칸, 만들기·옮기기 때의 할당량 확인, 사용량 — `folder-quotas`
  - 역할·grant 주기와 내장 역할이 가진 권한 — `permissions`. 폴더로 내려가는 권한의 셈, 404와 403을 거르는 곳 — `effective-permissions`
  - 감사 줄에 폴더 id를 남기는 것 — `audit-recording`, 감사 줄의 저장과 폴더로 거르기 — `audit-log`. 선언형 적용이 단계마다 따로 적는 감사 — `declarative-apply`. 구독에서 폴더 이벤트를 거르기 — `watch-stream`
  - 지운 폴더를 가리키는 grant의 정리(한 번에 200개, 리더의 60초 간격) — `permissions`
  - 새 자원을 만들 때 웹에서 폴더 고르기 — `folder-members`. 권한이 없는 단추를 감추는 공통 규칙 — `inventory-view`
  - 선언형 적용의 차례, 옛 열쇠(`vm:/teamA`)를 공간으로 읽기, 겹친 경로의 `ambiguous_folder` — `declarative-apply`, 선언하지 않은 칸 — `declarative-compare`, 가지치기 — `apply-sets`
  - 할당량 확인이 순환·깊이 확인보다 먼저라, 할당량이 걸린 자리로 옮기면 409 `quota_exceeded`가 먼저 나올 수 있다 — `folder-quotas`
  - 남은 참조의 뜻: GPU 풀은 `gpu-pools`(그 풀로 VM을 막는 것은 `vm-gpus`), 토큰 범위는 `api-tokens`, 흐름 관측은 `flow-watches`, 백업은 `backups`, 복원은 `backup-restore`
  - 기능 `folders`를 함께 보는 다른 쓰기: 그룹은 `user-groups`, 전역 역할 `none`은 `users`, 토큰 범위는 `api-tokens`, 역할과 grant는 `permissions`
  - 409 `cluster_upgrading`의 공통 판정 — `version-compat`. 기능 `folder-hosts`를 알리지 않은 노드가 있을 때 호스트 폴더 만들기의 409 — `node-groups`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: `If-Match` 없는 `PATCH /folders/{id}` 둘이 겹치면 나중 것이 앞의 변경을 되돌린다. 지금 동작 — 폴더를 읽어 스펙 전체와 라벨을 복사해 고친 뒤,
    읽은 판을 조건으로 걸지 않고 전체를 쓴다. 할당량만이 아니라 이름·부모·종류·라벨도 옛 값으로 돌아가고 두 요청 모두 200이다. 되돌리는 요청에는 그 칸을 바꿀
    권한이 없어도 된다. 의심하는 까닭 — 없는 칸은 그대로 둔다는 약속과 어긋나고, `PATCH /settings`와 폴더에 리소스 넣기는 읽은 판을 조건으로 쓰고 다시 한다.
    웹의 바꾸기는 `If-Match`를 보내지만 CLI의 `rename`·`move`는 보내지 않는다(대장 `Q-718`과 뿌리가 같다). 앵커 —
    `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/settings.rs::write`.
  - 결함 의심: 공간만 있는 클러스터에서 CLI `folder list --kind vm`과 `folder tree --kind vm`이 폴더를 하나도 보이지 않는다. 지금 동작 — CLI가 전체
    목록을 받아 종류가 똑같은 폴더만 남긴다. 의심하는 까닭 — API의 `?kind=vm`은 종류 폴더를 공간으로 바꾼 뒤에도 같은 것을 주려고 공간을 함께 준다. 앵커 —
    `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::tree_lines` `crates/orbivisor-api/src/folders.rs::list_folders`.
  - 결함 의심: 조상을 볼 수 없는 사용자는 Terraform 데이터 소스로 자기 폴더를 읽지 못한다. 지금 동작 — 매니페스트는 전체 경로로 찾지만, 이어 id를 찾을 때 볼 수
    있는 목록을 맨 위부터 걸어 첫 조각에서 `not found`가 된다. 의심하는 까닭 — CLI와 웹은 그런 폴더를 맨 위 폴더로 다룬다. 앵커 —
    `terraform/internal/datasources/datasources.go::folderID`.
  - 결함 의심: GPU 풀이 허락한 폴더를 지우면 그 풀을 고쳐 저장할 수 없다. 지금 동작 — 지운 id가 `allowed_folders`에 남아, 그 id를 담은 저장은 다른 칸만 바꿔도 400
    `VM folder <id> not found`다. 웹은 있는 폴더만 목록에 보여 남은 id를 뺄 수 없고, CLI로 허락한 폴더를 다시 적으면 풀린다. 의심하는 까닭 — 폴더 지우기가 이를
    알리지도 막지도 않는다. 합치기 쪽의 같은 문제는 `folder-spaces`의 메모에 있다. 앵커 — `crates/orbivisor-api/src/gpu_api.rs::check`
    `crates/orbivisor-api/src/folders.rs::delete_folder` `web/src/gpu/PoolDialog.tsx::specOf`.
  - 결함 의심: 이름의 대소문자만 다른 선언형 `Folder` 문서는 계획을 지나고 적용에서 실패한다. 지금 동작 — 열쇠를 글자 그대로 견주어 계획은 `create`로 나오고, 적용은
    형제 이름 규칙의 409 `name_taken`에 걸린다. 의심하는 까닭 — 같은 파일의 경로 풀기는 대소문자를 가리지 않고, 폴더의 미리 확인에는 이름 겹침을 보는 곳이 없다.
    앵커 — `crates/orbivisor-api/src/declarative/kinds/mod.rs::key_of_live` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`.
  - 의문: 폴더를 옮길 때 공간 전용 노드 그룹의 겹침을 확인하지 않는다. 조상과 자손의 전용 그룹은 노드를 함께 가질 수 있는데, 자손을 밖으로 옮겨 서로 남이 되어도
    받는다. 그룹 쓰기와 그룹 옮기기는 같은 상태를 409 `node_group_overlap`으로 막지만, 이 경우는 리더가 지금 트리로 겹침을 셈해 노드 그룹의 `status.overlaps`에
    적는다. 설계는 나중에 생긴 겹침을 그렇게 알린다고 적었으나 폴더 옮기기를 말하지는 않는다. 앵커 — `crates/orbivisor-api/src/folders.rs::patch_folder`
    `crates/orbivisor-api/src/gpu_status.rs::tick_once`.
  - 의문: 재해 복구와 VMware 이전이 만드는 폴더는 API 처리기를 거치지 않아 10,000개 상한을 보지 않고, 모두 공간인 클러스터에서도 `vm` 폴더로 생긴다. 앵커 —
    `crates/orbivisor-api/src/dr/scheduler.rs::resolve_folder` `crates/orbivisor-api/src/tasks/vmware/cutover.rs::mirror_folder`.
  - 의문: 웹의 지우기는 `If-Match`를 보내지 않는다. 이름 바꾸기와 옮기기는 보낸다. 빈 폴더만 지워지므로 잃는 것은 작다. 앵커 —
    `web/src/folders/FolderDialogs.tsx::DeleteFolderDialog`.
  - 의문: 웹의 "폴더 옮기기" 메뉴는 그 폴더의 `inventory.folder`가 있을 때만 보이는데 서버가 보는 권한은 `inventory.move`다. `inventory.move`만 있는 사용자는
    CLI로만 옮길 수 있다. 대화상자도 새 부모 자체의 권한만 보므로, 고를 수 있는 부모라도 서버가 403을 낼 수 있다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `web/src/inventory/InventoryPage.tsx::InventoryPage`.
  - 의문: CLI `folder rename`·`folder move`·`folder delete`·`folder tree`는 `--output json`이어도 글을 낸다. `folder create`와 `folder list`는 JSON을 낸다. 앵커 —
    `crates/orbivisorctl/src/access.rs::folder`.
  - 의문: 바뀌는 칸이 없는 `PATCH`는 `If-Match`가 낡았어도 200이다. 차이 대장의 `Q-349`·`Q-479`와 같은 꼴이다. 앵커 —
    `crates/orbivisor-api/src/folders.rs::patch_folder`.
  - 대장 `Q-645`는 리소스를 옮길 때 드러나는 구독의 일이라 `folder-members`의 메모에 있다. 지운 VM의 백업이 드는 폴더를 지우면 그 바이트가 세지지 않는 것은 대장
    `Q-717`이다.
