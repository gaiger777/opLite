# apply-sets

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 77, 194, 195, 200, 201 · 안내서 `docs/guide/declarative.md#화면에서-적용하기` `docs/guide/declarative.md#적용-묶음과-가지치기` `docs/guide/declarative.md#드리프트`

## Purpose

적용 묶음(종류 `apply-set`)은 선언형 적용이 어떤 이름으로 마지막에 선언한 것을 기억한다. 그 기억으로 문서에서 빠진 리소스를 지우고(가지치기),
선언과 실제가 달라졌는지(드리프트)를 누가 바꿨는지와 함께 보인다. 설정을 Git의 YAML로 관리하는 운영자가 API·CLI·웹으로 쓰며, 달라진 것은
파일대로 되돌리거나 지금 값을 선언으로 받아들인다.

## Requirements

### Requirement: 묶음은 처음 적용할 때 만들어진다

API는 `apply_set`에 없는 이름을 적은 `POST /apply`를 받아 막힌 단계가 없으면, Task `apply`를 만들기 전에 그 이름의 `apply-set` 리소스를
만들어야 한다(SHALL).

#### Scenario: 처음 쓰는 이름

- **GIVEN** 묶음 `web`이 없다
- **WHEN** 폴더·보안 그룹·볼륨·VM 문서 넷과 `"apply_set": "web"`으로 `POST /apply`를 부르고 Task가 끝난다
- **THEN** 묶음 `web`이 있고 `status.objects`가 4개이며 `status.last_error`는 없다
- **AND** `GET /apply-sets`의 `items[0].name`이 `web`이다

#### Scenario: 계획만 세운다

- **WHEN** 같은 본문으로 `POST /apply?dry_run=true`를 부른다
- **THEN** 200이고 클러스터 revision은 그대로이며 묶음도 생기지 않는다

#### Scenario: 막힌 단계가 있다

- **WHEN** 막힌 단계가 있는 문서를 없는 이름의 묶음으로 적용한다
- **THEN** 409 `plan_blocked`이고 묶음은 생기지 않는다

#### Scenario: 이름 규칙에 어긋난 묶음

- **WHEN** `apply_set`에 UUID 꼴의 이름을 적어 `POST /apply?dry_run=true`를 부른다
- **THEN** 400 `invalid_request`이고 문구는 `names must not look like an id`로 끝난다

### Requirement: 묶음에 든 리소스에는 묶음 레이블이 붙는다

Task `apply`는 `apply_set`을 적고 `manager`를 적지 않은 적용에서 만들거나 바꾸는 리소스에 레이블 `orbivisor.io/apply-set`을 묶음 이름으로 달아야 한다(SHALL).

#### Scenario: 만든 VM

- **WHEN** 묶음 `web`으로 VM `web01`을 만드는 적용이 끝난다
- **THEN** VM `web01`의 레이블 `orbivisor.io/apply-set`은 `web`이다

#### Scenario: 만들기 길이 레이블을 싣지 않는 종류

- **WHEN** 묶음 `ops`로 인증 영역 `corp`를 만든다(폴더·접근 역할·grant도 같다)
- **THEN** 리소스를 만든 뒤 레이블만 따로 써서 `corp`의 레이블 `orbivisor.io/apply-set`도 `ops`다

### Requirement: 묶음은 리소스마다 마지막 선언을 기억한다

Task `apply`는 성공했거나 그대로인 단계마다 묶음의 `status.objects`에 `kind`, `id`, `name`, 선언한 칸만 담은 `declared`, 적용한 뒤의
`revision`을 남겨야 한다(SHALL).

#### Scenario: 적용이 끝난 묶음

- **WHEN** 사용자 `admin`의 적용이 끝난다
- **THEN** `status.applied_by`는 `admin`, `status.applied_at`은 유닉스 밀리초이고 `status.applied_revision`은 기록한 때의 클러스터 revision이다
- **AND** `declared`는 문서의 `spec`과 이름을 뺀 `metadata`이고, 문서에 `state`가 있으면 그것도 담는다

#### Scenario: 문서에서 뺐지만 지우지 않은 리소스

- **GIVEN** 묶음이 보안 그룹 `a`와 `b`를 기억한다
- **WHEN** `prune` 없이 `a`만 적은 문서를 적용한다
- **THEN** `b`는 앞 선언 그대로 `status.objects`에 남는다

#### Scenario: 가지치기로 지운 리소스

- **WHEN** 문서에서 뺀 인증 영역 `corp`를 `"prune": true`로 지우는 적용이 끝난다
- **THEN** `status.objects`에서 `corp`가 빠진다

#### Scenario: 기록하지 못한 리소스를 다시 적용한다

- **GIVEN** 폴더 둘을 만들었지만 묶음에는 하나만 기록되어 있다
- **WHEN** 같은 문서를 다시 적용한다
- **THEN** `status.objects`는 2개다

### Requirement: 묶음의 선언에는 비밀값을 남기지 않는다

API는 묶음에 남길 `declared`에서 비밀 칸의 평문을 `{"$secret": "set"}`으로 바꾸고, 알림 대상의 webhook URL은 호스트까지만 남기며 헤더 값은 비워야
한다(SHALL).

#### Scenario: cloud-init 비밀번호

- **WHEN** VM 문서의 `cloud_init.password`에 평문을 적어 적용한다
- **THEN** `declared.spec.cloud_init.password`는 `{"$secret": "set"}`이고 `cloud_init.user`는 적은 그대로다

#### Scenario: webhook 알림 대상

- **WHEN** `url`, `headers`, `token`을 적은 webhook 알림 대상을 적용한다
- **THEN** `declared`의 `url`은 `https://<호스트>/…` 꼴이고 헤더는 이름만 남으며 `token`은 `{"$secret": "set"}`이다

### Requirement: 묶음 기록은 몇 단계마다와 끝에 쓴다

Task `apply`는 묶음의 상태를 만들기·바꾸기·지우기 50단계마다 또는 앞 기록에서 5초가 지난 단계 뒤에, 그리고 단계를 돌기 시작한 적용이 끝날 때(실패해도)
써야 한다(SHALL).

#### Scenario: 103단계

- **WHEN** 5초 안에 103단계를 끝낸다
- **THEN** 도중의 기록은 50번째와 100번째 단계 뒤 두 번이고, 끝에 한 번 더 쓴다

#### Scenario: 두 단계

- **WHEN** 폴더 둘을 만드는 적용이 5초 안에 끝난다
- **THEN** 객체가 1개인 중간 기록은 없고 마지막 기록의 객체는 2개다

#### Scenario: 도중의 기록이 실패한다

- **WHEN** 도중의 묶음 기록을 쓰지 못한다
- **THEN** 경고 로그만 남기고 다음 단계를 이어 가며 끝에서 다시 쓴다

#### Scenario: 끝의 기록이 실패한다

- **WHEN** 적용하는 사이 묶음 `web`이 지워졌거나 끝의 기록이 다른 쓰기에 열 번 이어 밀린다
- **THEN** 단계를 다 했어도 Task는 `cannot record apply set "web": `로 시작하는 오류로 실패한다

### Requirement: 실패한 적용은 끝난 단계까지만 기억하고 까닭을 남긴다

Task `apply`는 단계 하나가 실패하면 그 앞까지의 선언과 `status.last_error`를 묶음에 남기고, 하지 못한 단계의 앞 선언은 그대로 두어야 한다(SHALL).

#### Scenario: 두 번째 단계가 실패한다

- **GIVEN** SDN이 준비되지 않은 클러스터다
- **WHEN** 폴더와 라우터를 묶음 `net`으로 적용한다
- **THEN** Task는 `step 2/2`를 적은 오류로 실패하고 묶음의 `status.objects`는 폴더 1개다
- **AND** `status.last_error`가 있다

#### Scenario: 다음 적용이 성공한다

- **WHEN** 라우터를 뺀 문서로 다시 적용해 성공한다
- **THEN** `status.last_error`는 사라진다

#### Scenario: 새 묶음의 첫 단계가 실패한다

- **GIVEN** 묶음 `net`이 없다
- **WHEN** `net`으로 한 적용이 첫 단계에서 실패한다
- **THEN** 묶음 `net`은 남고 `status.objects`는 비었으며 `status.last_error`가 있다

### Requirement: 묶음 하나는 객체 1000개와 선언 4 MiB까지다

API와 Task `apply`는 객체가 1000개를 넘거나 `declared`의 JSON 합이 4 MiB(4194304바이트)를 넘는 묶음을 저장하지 않아야 한다(SHALL).

#### Scenario: 객체가 하나 많다

- **WHEN** 객체 1001개인 묶음의 한도를 본다
- **THEN** `an apply set holds at most 1000 objects, not 1001; split the set`으로 거절된다

#### Scenario: 받아들인 값이 크다

- **WHEN** 지금 값을 받아들이면 `declared`의 합이 4 MiB를 넘는다
- **THEN** `POST /apply-sets/{key}/adopt`는 400 `apply_set_too_large`이고 묶음은 그대로다

### Requirement: 가지치기는 묶음이 기억하고 레이블이 남은 리소스만 지운다

API는 `prune`이 참이면 묶음의 `status.objects`에 있고 묶음 레이블이 그대로이며 요청한 사용자가 볼 수 있는데 문서에 없는 리소스만 지우기 단계로
더해야 한다(SHALL).

#### Scenario: 문서에서 뺀 인증 영역

- **GIVEN** 묶음 `ops`가 인증 영역 `corp`를 기억한다
- **WHEN** `corp`를 뺀 문서를 `"prune": true`로 계획한다
- **THEN** `corp` 단계의 `action`은 `delete`이고 `summary.delete`는 1이다

#### Scenario: 다른 묶음이 넘겨받은 리소스

- **GIVEN** 묶음 `web`이 기억하는 보안 그룹의 레이블이 지금은 `orbivisor.io/apply-set=db`다
- **WHEN** 그 보안 그룹이 없는 문서로 `web`을 가지치기한다
- **THEN** 지우기 단계에 들지 않고 `web`의 기억에는 남는다

#### Scenario: 지울 권한이 없는 리소스

- **WHEN** 볼 수는 있지만 지울 권한이 없는 리소스가 가지치기 대상이다
- **THEN** 그 단계는 `blocked`이고 문제 코드는 `forbidden`이다

#### Scenario: 볼 수 없는 리소스

- **GIVEN** 묶음이 기억하는 VM을 요청한 사용자가 볼 수 없다
- **WHEN** 그 VM이 없는 문서로 가지치기한다
- **THEN** 계획에 그 VM의 단계도 문제도 없고, 적용한 뒤에도 VM과 묶음의 기억이 남는다

### Requirement: 데이터를 든 리소스는 따로 허락해야 가지친다

API는 묶음의 `spec.protect_data`가 참(기본)이고 요청의 `prune_data`가 참이 아니면 VM·볼륨·공유 폴더·S3 버킷·백업 저장소의 가지치기 단계를 `protected`로 막아야
한다(SHALL).

#### Scenario: 허락하지 않은 가지치기

- **GIVEN** 묶음 `web`이 폴더·보안 그룹·볼륨 `web01-root`·VM `web01`을 기억한다
- **WHEN** 폴더만 적고 `"prune": true`로 적용한다
- **THEN** 409 `plan_blocked`이고 VM과 볼륨 단계는 `blocked`이며 아무것도 지우지 않는다

#### Scenario: 백업 저장소

- **WHEN** 백업 저장소를 기억하는 묶음을 빈 문서와 `"prune": true`로 계획한다
- **THEN** 저장소 단계의 `problems[0].code`는 `protected`다

#### Scenario: 공유 폴더를 뺀다

- **GIVEN** `protect_data`가 참이고 다른 가지치기 조건을 충족하는 `SharedFolder`가 있다
- **WHEN** 그 문서를 빼고 `prune: true`로 미리 본다
- **THEN** `prune_data`를 따로 켜지 않으면 이 단계는 `protected`다. 함께 켜면 데이터 보호로 인한 차단이 풀린다

#### Scenario: 객체가 남은 버킷을 뺀다

- **GIVEN** `protect_data`가 참이고 다른 가지치기 조건과 삭제 권한을 충족하는 `S3Bucket`이 있다
- **WHEN** 버킷 문서를 빼고 `prune: true`로 계획한다
- **THEN** `prune_data`가 없으면 `protected`로 막힌다. 함께 켜도 버킷 삭제는 `purge=false`다. 준비된 버킷에 객체가 남아 있으면 삭제 Task가 실패한다

#### Scenario: 허락한 가지치기

- **WHEN** 같은 요청에 `"prune_data": true`를 더해 적용한다
- **THEN** Task가 성공하고 VM `web01`과 볼륨 `web01-root`가 없다

### Requirement: 지우지 말라고 적은 리소스와 설정은 가지치지 않는다

API는 묶음이 기억하는 선언의 주석 `orbivisor.io/prune`이 `"false"`인 리소스와 `Settings`를 가지치기에서 건너뛰어야 한다(SHALL).

#### Scenario: 주석을 단 보안 그룹

- **GIVEN** 보안 그룹 `web-sg`를 주석 `orbivisor.io/prune: "false"`와 함께 묶음으로 적용했다
- **WHEN** `web-sg`가 없는 문서를 `prune`과 `prune_data`로 적용한다
- **THEN** 단계에 `web-sg`가 없고 적용 뒤에도 있다

#### Scenario: 설정 문서를 뺐다

- **GIVEN** 묶음이 `Settings` 문서를 기억한다
- **WHEN** 그 문서를 빼고 가지치기를 계획한다
- **THEN** 설정을 지우는 단계는 없다

### Requirement: 가지치기는 문서의 단계 뒤에 거꾸로 지운다

API는 가지치기 단계를 문서의 단계 뒤에 두고, 종류는 적용 차례의 반대로, 폴더는 깊은 것부터 놓아야 한다(SHALL).

#### Scenario: VM과 그 볼륨

- **WHEN** 폴더만 남기고 `prune_data`로 계획한다
- **THEN** 단계는 폴더 `unchanged`, VM `delete`, 볼륨 `delete` 차례다

#### Scenario: 겹친 폴더

- **WHEN** 폴더 `/a`와 `/a/b`가 함께 가지치기 대상이다
- **THEN** `/a/b`를 먼저 지운다

### Requirement: 묶음 보기는 볼 수 없는 객체를 뺀다

API는 루트의 `system.read`를 가진 사용자의 `GET /apply-sets`와 `GET /apply-sets/{key}`에 답하되, 그 사용자가 볼 수 없는 객체를
`status.objects`와 `status.drift.items` 모두에서 빼야 한다(SHALL).

#### Scenario: 볼 수 없는 폴더의 VM

- **GIVEN** 묶음이 폴더 `/mine`의 VM `a`·`c`와 `/theirs`의 VM `b`를 기억하고, `alice`는 `/mine`의 권한만 가졌다
- **WHEN** 묶음을 `alice`에게 보인다(받아들이기의 답도 같은 보기다)
- **THEN** `status.objects`의 VM은 `a`와 `c`뿐이고 `b`의 드리프트도 없다

#### Scenario: 루트 권한이 없다

- **WHEN** 폴더 권한만 가진 사용자가 `GET /apply-sets`를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 없는 묶음

- **WHEN** 루트의 `system.read`를 가진 사용자가 없는 이름이나 id로 `GET /apply-sets/{key}`를 부른다
- **THEN** 404 `not_found`다

### Requirement: 모든 노드가 선언형 적용을 알릴 때만 묶음을 다룬다

API는 기능 `declarative`를 알리지 않은 노드가 하나라도 있으면 묶음의 보기·받아들이기·지우기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남은 목록

- **GIVEN** 노드 하나가 `declarative`를 알리지 않는다
- **WHEN** `GET /apply-sets`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 남은 드리프트 검사

- **GIVEN** 같은 상태다
- **WHEN** 리더의 드리프트 검사 때가 온다
- **THEN** 견주지 않고 `status.drift`도 쓰지 않는다

### Requirement: 리더는 클러스터가 바뀐 뒤와 5분마다 드리프트를 견준다

리더 노드는 10초마다 클러스터 revision이 바뀌었는지 보고, 바뀌었거나 마지막 검사에서 5분이 지났으면 모든 묶음을 견주되 결과가 앞 보고와 다르거나
앞 보고가 없을 때만 `status.drift`를 써야 한다(SHALL).

#### Scenario: 처음 견준다

- **GIVEN** 막 적용해 `status.drift`가 없는 묶음이고 실제와 선언이 같다
- **WHEN** 다음 검사가 돈다
- **THEN** `status.drift`에 `checked_at`과 `revision`이 있고 `items`는 없다

#### Scenario: 결과가 같다

- **GIVEN** `status.drift`가 있는 묶음이다
- **WHEN** 다시 견준 `items`가 앞과 같다
- **THEN** 묶음을 쓰지 않으므로 `checked_at`은 앞 값 그대로다

#### Scenario: 적용한 바로 뒤

- **GIVEN** `modified` 드리프트가 있던 묶음을 다시 적용해 그 칸이 선언대로 돌아왔다
- **WHEN** 다음 검사가 돌기 전에 묶음을 본다
- **THEN** 앞 드리프트 보고가 그대로 있고, 다음 검사가 지운다

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드에서 검사 때가 온다
- **THEN** 아무 묶음도 견주지 않는다

### Requirement: 드리프트의 상태는 다름·없음·관리 밖 셋이다

리더의 드리프트 검사는 묶음이 기억하는 객체마다 선언한 칸이 다르면 `modified`와 다른 칸의 `paths`를, 객체가 없으면 `missing`을, 묶음 레이블만
떨어졌으면 `unmanaged`를 보고해야 한다(SHALL).

#### Scenario: 웹에서 설명을 바꿨다

- **GIVEN** 묶음 `web`이 보안 그룹 `web-sg`를 설명 `a`로 선언했다
- **WHEN** 누가 설명을 `b`로 바꾸고 검사가 돈다
- **THEN** `items`는 하나이고 `name`은 `web-sg`, `state`는 `modified`, `paths`는 `["description"]`이다

#### Scenario: 밖에서 지웠다

- **WHEN** 묶음의 보안 그룹 `db-sg`를 `DELETE /security-groups/db-sg`로 지우고 검사가 돈다
- **THEN** `state`가 `missing`인 항목이 있다

#### Scenario: 묶음 레이블만 떨어졌다

- **WHEN** 선언한 칸은 그대로인데 레이블 `orbivisor.io/apply-set`이 없거나 다른 묶음의 이름이다
- **THEN** `state`는 `unmanaged`이고 `paths`는 `["labels.orbivisor.io/apply-set"]`이다

#### Scenario: 칸이 아닌 것의 경로

- **WHEN** 선언한 레이블 `tier`의 값이 다르거나, 선언한 폴더 경로가 없어졌거나, 선언이 가리키는 참조를 풀 수 없다
- **THEN** `state`는 `modified`이고 `paths`에 차례로 `labels.tier`, `metadata.folder`, `spec`이 든다

### Requirement: 드리프트는 선언한 칸만 견준다

리더의 드리프트 검사는 계획과 같은 비교로 선언한 칸·레이블·폴더·전원 상태만 견주되 선언한 목록은 통째로 견주고, 선언하지 않은 칸과 값만 바뀐 비밀 칸은
다름으로 보지 않아야 한다(SHALL).

#### Scenario: 선언하지 않은 칸

- **GIVEN** VM 문서에 `state`를 적지 않았다
- **WHEN** 사용자가 VM을 끈다
- **THEN** 드리프트가 아니다

#### Scenario: 선언한 전원 상태

- **GIVEN** VM 문서에 `"state": "running"`을 적었다
- **WHEN** 사용자가 VM을 끈다
- **THEN** `modified`이고 `paths`에 `power`가 있다

#### Scenario: 비밀 칸

- **GIVEN** 문서에 비밀번호를 적어 `declared`에 `{"$secret": "set"}`만 남았다
- **WHEN** 누가 비밀번호만 바꾼다
- **THEN** 드리프트가 아니다

#### Scenario: 비밀을 지웠다

- **GIVEN** 같은 선언이다
- **WHEN** 누가 VM에서 비밀번호 칸만 지운다
- **THEN** `modified`이고 `paths`에 `cloud_init.password`가 있다

#### Scenario: 선언한 목록 안의 선언하지 않은 칸

- **GIVEN** VM 문서의 `nics[0]`에 `network`만 적었다
- **WHEN** 누가 그 NIC에 보안 그룹을 붙인다
- **THEN** `modified`이고 `paths`에 `nics`가 있다(서버가 채운 `mac`과 `ips`만 다르면 드리프트가 아니다)

### Requirement: 드리프트에는 누가 처음 바꿨는지 단다

리더의 드리프트 검사는 항목마다 묶음이 그 객체를 적용한 revision 뒤에 다른 칸(그 위·아래 칸 포함) 가운데 하나를 처음 바꾼 이력 줄을, 지운 객체면
지운 줄을 `by`에 담아야 한다(SHALL).

#### Scenario: 사유를 적고 웹에서 바꿨다

- **WHEN** `admin`이 웹에서 사유 `hotfix`로 설명을 바꾼다
- **THEN** `by.actor.user`는 `admin`, `by.source`는 `web`, `by.reason`은 `hotfix`다

#### Scenario: 여러 번 바뀌었다

- **GIVEN** 적용한 revision이 10이고 20에서 `memory_mib`, 30에서 `cpu.cores`가 바뀌었다
- **WHEN** 두 칸이 모두 다르다
- **THEN** `by.revision`은 20이다

#### Scenario: 이력에 줄이 없다

- **WHEN** 그 칸을 바꾼 이력 줄이 보존 한도를 넘어 없다
- **THEN** `by` 없이 항목만 보고한다

### Requirement: 받아들이기는 묶음의 선언만 지금 값으로 바꾼다

API는 `POST /apply-sets/{key}/adopt`를 받으면 고른 객체의 `declared`에서 선언했던 칸만 지금 값으로 바꾸고(지금 매니페스트에 없는 칸은 선언에서 빼고) 그
객체의 드리프트를 지운 묶음을 200으로 답하며, 리소스는 바꾸지 않아야 한다(SHALL).

#### Scenario: 하나를 받아들인다

- **GIVEN** `web-sg`의 설명이 선언 `a`와 다른 `b`다
- **WHEN** `{"objects": ["SecurityGroup/web-sg"]}`로 받아들인다
- **THEN** 200이고 `declared.spec.description`은 `b`, `status.drift.items`는 없다
- **AND** 감사의 설명은 `apply-set adopt web (1 objects)`다

#### Scenario: 선언의 모양을 지킨다

- **GIVEN** 선언은 `cpu.cores`, `memory_mib`, 폴더, 레이블 둘, `state`, 비밀 칸을 적었고, 지금 값에는 `cpu.sockets`와 `machine`이 더 있으며 레이블 하나가 없다
- **WHEN** 받아들인다
- **THEN** 선언했던 칸의 값만 바뀌고 `cpu.sockets`와 `machine`은 선언에 들지 않는다
- **AND** 없는 레이블은 선언에서 빠지고 비밀 칸은 `{"$secret": "set"}` 그대로다

#### Scenario: 드리프트가 없는 객체를 고른다

- **GIVEN** 묶음의 VM `a`는 밖에서 지웠고 `c`는 선언과 같다
- **WHEN** `{"objects": ["Vm/c"]}`로 받아들인다
- **THEN** 200이고 `a`는 `status.objects`와 드리프트에 그대로 있다

#### Scenario: 묶음이 계속 바뀐다

- **WHEN** 쓰는 사이에 묶음이 다섯 번 이어서 바뀐다
- **THEN** 409 `busy`이고 문구는 `the apply set kept changing; try again`이다

### Requirement: 받아들이기는 바꿀 수 없는 VM의 선언을 바꾸지 않는다

API는 받아들이기에서 요청한 사용자에게 `vm.config`가 없는 VM을, `objects`를 뺐으면 건너뛰고 `objects`에 적었으면 요청 전체를 403 `forbidden`으로 거절해 어느
선언도 바꾸지 않아야 한다(SHALL).

#### Scenario: 폴더 하나만 맡은 운영자

- **GIVEN** `/mine`의 VM `a`와 `/theirs`의 VM `b`가 모두 다르고, `alice`는 `/mine`의 operator다
- **WHEN** `alice`가 `{}`로 받아들인다
- **THEN** 200이고 `a`의 선언만 바뀌며 `b`는 선언도 드리프트도 그대로다
- **AND** 답에는 `alice`가 볼 수 있는 객체만 든다(루트의 `system.read`가 없어도 받아들이기는 된다)

#### Scenario: 바꿀 수 없는 객체를 골랐다

- **WHEN** `alice`가 `{"objects": ["Vm/b"]}`로 받아들인다
- **THEN** 403 `forbidden`이고 묶음은 그대로다

#### Scenario: 빈 목록

- **WHEN** `{"objects": []}`로 받아들인다
- **THEN** 400 `invalid_request`다(모두가 아니다)

#### Scenario: 묶음에 없는 객체

- **WHEN** 묶음이 기억하지 않는 `Vm/nope`을 고른다
- **THEN** 404 `not_found`다

#### Scenario: 읽기 권한이 어디에도 없는 사용자의 받아들이기

- **WHEN** 어느 폴더에도 `system.read`가 없는 사용자가 받아들인다
- **THEN** 403 `forbidden`이다

### Requirement: 밖에서 지운 객체는 마지막 폴더의 권한으로 받아들인다

API는 밖에서 지운 객체의 바꾸기 권한을 폴더에 드는 종류면 마지막 이력 줄의 폴더(줄이 없으면 선언의 폴더, 그것도 없으면 루트)에서, 루트에서만 다루는 종류면
루트에서 보고, 받아들이면 그 객체를 묶음에서 빼야 한다(SHALL).

#### Scenario: 자기 폴더에서 지운 VM

- **GIVEN** `/mine`의 `a`와 `/theirs`의 `b`를 지웠고, `alice`는 `/mine`의 operator다
- **WHEN** `alice`가 `{}`로 받아들인다
- **THEN** 묶음의 VM에서 `a`만 빠지고 `b`는 드리프트와 함께 남는다

#### Scenario: 지운 객체의 보기

- **WHEN** `alice`가 받은 묶음 보기를 본다
- **THEN** 받아들이기 전의 `a`는 `status.objects`와 드리프트에 있고 `b`는 어느 쪽에도 없다

#### Scenario: 처리기가 바꾸기 권한을 보는 종류

- **WHEN** 밖에서 지운 유동 IP, grant, 네트워크 영역을 받아들인다
- **THEN** 유동 IP에는 지우기 권한인 `network.config`가, grant와 네트워크 영역에는 루트의 `cluster.admin`이 든다

### Requirement: 묶음을 지워도 리소스는 남는다

API는 `DELETE /apply-sets/{key}`를 받으면 묶음이 기억하고 그 묶음의 레이블이 남은 리소스에서 레이블 `orbivisor.io/apply-set`만 떼고 묶음을 지운 뒤
204로 답해야 한다(SHALL).

#### Scenario: 묶음을 지운다

- **GIVEN** 묶음 `web`이 보안 그룹 `web-sg`를 기억한다
- **WHEN** 관리자가 `DELETE /apply-sets/web`을 부른다
- **THEN** 204이고 `web-sg`는 레이블 없이 남으며 묶음은 없다
- **AND** 감사의 설명은 `apply-set delete web (1 labels removed)`다

#### Scenario: 바꿀 수 없는 VM이 들어 있다

- **GIVEN** 묶음의 VM 하나에 요청한 사용자의 `vm.config`가 없다
- **WHEN** 그 사용자가 묶음을 지운다
- **THEN** 403 `forbidden`이고 어느 레이블도 떼지 않는다

#### Scenario: 읽기 권한이 어디에도 없는 사용자의 지우기

- **WHEN** 어느 폴더에도 `system.read`가 없는 사용자가 묶음을 지운다
- **THEN** 403 `forbidden`이다

### Requirement: 경보 조건 apply_set_drift는 드리프트가 하나라도 있는 묶음마다 선다

리더의 경보 평가는 조건 `apply_set_drift`를 묶음의 `status.drift.items`가 하나 이상일 때 참으로, 비었거나 보고가 없을 때 거짓으로 보고, 묶음을 경보의
대상으로 삼아야 한다(SHALL).

#### Scenario: 하나가 다르다

- **GIVEN** 조건이 `{"kind": "apply_set_drift"}`인 규칙이 있다
- **WHEN** 묶음 `web`의 드리프트 항목이 하나다
- **THEN** 알림의 글은 `Apply set web drifted: 1 object(s) differ from the declaration`이다

#### Scenario: 풀린다

- **GIVEN** `modified` 드리프트 하나로 그 경보가 서 있다
- **WHEN** 그 칸이 선언대로 돌아와 다음 검사가 빈 보고를 쓰거나, 그 객체를 받아들인다
- **THEN** 다음 평가에서 조건이 거짓이 되어 경보가 풀리는 길에 든다(풀리는 때는 `alerts`)

#### Scenario: 묶음을 지웠다

- **GIVEN** 규칙의 `send_resolved`가 참(기본)이고 그 경보가 `firing`이다
- **WHEN** 묶음을 지운다
- **THEN** 해제 알림의 설명은 `The apply set was deleted.`다

#### Scenario: 묶음 목록을 읽지 못한다

- **WHEN** 평가할 때 묶음 목록을 읽지 못한다
- **THEN** 서 있던 경보를 그대로 둔다

### Requirement: CLI drift는 드리프트가 있으면 끝 코드 1로 끝난다

CLI `drift`는 고른 묶음(없으면 모든 묶음)의 드리프트를 표로 보이고, 하나라도 있으면 끝 코드 1, 없으면 `No drift.`와 끝 코드 0으로 끝나야 한다(SHALL).

#### Scenario: 다른 칸이 있다

- **WHEN** VM `web01`의 `cpu.cores`를 `admin`이 웹에서 사유 `load`로 바꾼 묶음에 `drift web`을 돌린다
- **THEN** `SET KIND NAME STATE PATHS CHANGED BY` 표에 `cpu.cores`와 `admin via web at <시각> (load)`가 보인다
- **AND** 끝 코드는 1이다

#### Scenario: 드리프트가 없다

- **WHEN** 드리프트가 있는 묶음이 하나도 없을 때 `drift`를 돌린다
- **THEN** `No drift.`를 쓰고 끝 코드는 0이다

#### Scenario: JSON 출력

- **WHEN** 드리프트가 있는 묶음에 `-o json drift web`을 돌린다
- **THEN** 묶음마다 `{"set": "web", "drift": …}`인 배열을 쓰고, 끝 코드는 표와 같이 1이다

### Requirement: CLI set은 묶음을 보고 받아들이고 지운다

CLI `set`은 `set list`·`set get`·`set adopt`·`set delete`로 묶음 API를 부르고, `set adopt`에 `--object`가 없으면 본문을 `{}`로 보내야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `set list`를 돌린다
- **THEN** 열은 `NAME`, `OBJECTS`, `APPLIED BY`, `ERROR`이고 `ERROR`는 `status.last_error`다

#### Scenario: 하나를 받아들인다

- **WHEN** `set adopt web --object Vm/web01`을 돌린다
- **THEN** 본문은 `{"objects": ["Vm/web01"]}`이다
- **AND** 끝에 `orbivisorctl export --set web`으로 파일을 맞추라고 알린다

#### Scenario: 묶음을 지운다

- **WHEN** `set delete web`을 돌린다
- **THEN** 묻지 않고 지우며 `apply-set web deleted (its resources keep running; the label was removed)`를 쓴다

### Requirement: 웹 목록은 묶음마다 마지막 적용과 비교 결과를 보인다

웹 화면 `/apply-sets`는 루트의 `system.read`가 있는 사용자에게 묶음마다 관리하는 종류별 수, 마지막 적용의 사람·시각·결과, 파일과의 비교를 보여야 한다(SHALL).

#### Scenario: 다른 것이 있는 묶음

- **WHEN** 드리프트가 하나인 묶음 `web-prod`가 있다
- **THEN** 줄에 `1개가 파일과 다름`이 보이고, 상세의 비교(`/apply-sets/web-prod#compare`)로 가는 링크가 있다

#### Scenario: 비교 칩의 우선순위

- **WHEN** 묶음에 `status.last_error`가 있다
- **THEN** 드리프트가 있어도 칩은 `마지막 적용 실패`다

#### Scenario: 묶음이 없거나 볼 권한이 없다

- **WHEN** 묶음이 하나도 없거나, 루트의 `system.read`가 없는 사용자가 화면을 연다
- **THEN** 앞은 `아직 YAML로 관리하는 설정이 없습니다.`와 시작하는 법을, 뒤는 `이 화면을 볼 권한이 없습니다.`를 보인다

#### Scenario: 묶음 관리 방법을 안내한다

- **WHEN** 관리자가 묶음 목록을 연다
- **THEN** 제목 옆에 도움말 단추가 있고 본문에 안내 그림은 없다. 머리의 “YAML 적용”과 “YAML로 내보내기” 두 버튼을 쓸 수 있다. CLI 사용 예는 보이지 않는다

#### Scenario: 목록의 동작과 권한

- **WHEN** 읽기만 할 수 있는 사용자가 목록을 연다
- **THEN** “YAML로 내보내기”는 열 수 있고 “YAML 적용”은 비활성 상태로 이유를 알린다
- **AND** 화면은 `MANIFEST_KINDS` 26종 가운데 하나라도 어딘가에 쓰기 권한이 있으면 적용을 열어 준다. 각 단계의 권한은 서버가 다시 확인한다

#### Scenario: 적용 중인 작업이 있다

- **WHEN** 목록이나 상세에서 조회되는 Task 중 `apply`가 하나라도 `pending` 또는 `running` 상태다
- **THEN** 3초마다 묶음 질의를 새로 읽고, 활성 적용 작업이 없어지면 한 번 더 갱신하고 멈춘다. 특정 묶음의 작업으로 한정하지 않는다

#### Scenario: 초로 적힌 마지막 적용

- **GIVEN** 옛 서버가 `applied_at`을 초로 적었다(1조보다 작은 값)
- **WHEN** 목록을 연다
- **THEN** 초로 읽은 바른 날짜를 보인다(1970년이 아니다)

### Requirement: 웹 상세는 서버의 판단으로만 같음과 다름을 말한다

웹 화면 `/apply-sets/:name`은 서버가 견준 적 없는 묶음의 리소스를 같음이 아니라 아직 비교 전으로 보이고, 서버가 다른 칸을 알렸으면 그 칸만 다름으로
강조해야 한다(SHALL).

#### Scenario: 아직 견주지 않았다

- **GIVEN** `status.drift`가 없다
- **WHEN** 상세를 연다
- **THEN** 모든 줄이 `아직 비교 안 함(다음 검사 시)`이고, 화면이 견준 차이는 참고라고 적는다

#### Scenario: 서버가 칸 하나를 알렸다

- **GIVEN** 드리프트의 `paths`가 `["vcpus"]`이고 화면이 견주면 메모리도 달라 보인다
- **WHEN** 상세를 연다
- **THEN** vCPU만 다름으로 강조하고 메모리는 강조하지 않는다

#### Scenario: 서버가 다르다고 한 칸의 두 값이 같게 보인다

- **WHEN** 서버가 알린 칸의 파일 값과 실제 값이 가려져 화면에서 같다
- **THEN** 그 칸을 다름으로 강조하고 `마스킹된 값이므로 차이점이 표시되지 않습니다(서버는 다르다는 사실만 알립니다).`를 붙인다

#### Scenario: 밖에서 이름을 바꿨다

- **GIVEN** VM `a`와 `b`가 밖에서 이름을 맞바꿨다
- **WHEN** 상세를 연다
- **THEN** 묶음이 기록한 id로 짝지어 같은 리소스의 값과 견주고, `이름 변경됨(파일: a → 현재: b)`을 보인다

#### Scenario: 리소스가 50개를 넘는다

- **WHEN** 묶음의 리소스가 51개다
- **THEN** 드리프트가 있는 것부터 50개만 칸을 견주어 보이고, 나머지는 위 리소스 표에서 상태를 확인하라고 알린다

### Requirement: 웹 상세는 파일과 다를 때의 두 길과 적용 기록을 보인다

웹 화면 `/apply-sets/:name`은 드리프트가 있으면 파일 값으로 복원하는 방법과 현재 값을 채택하는 방법을 함께 안내하고, 이 묶음을 적용한 Task를 새것부터 20개까지 보여야
한다(SHALL).

#### Scenario: 드리프트가 있다

- **WHEN** 드리프트가 있는 묶음 `web-prod`의 상세를 연다
- **THEN** “파일 값으로 복원”은 쓰기 권한이 있고 기억한 객체가 있을 때, “현재 값을 모두 파일 값으로 채택”은 쓰기 권한과 채택할 대상이 있을 때 사용할 수 있다
- **AND** 복원은 묶음에 저장한 선언을 다시 적용한다. 채택은 리소스를 그대로 두고 묶음이 기억하는 값을 고친다

#### Scenario: 적용한 작업

- **GIVEN** 이 묶음을 적용한 Task가 둘, 다른 묶음을 적용한 Task가 하나 있다
- **WHEN** 상세를 연다
- **THEN** 적용 기록에 둘만 새것부터 보이고, 줄을 누르면 그 Task의 서랍이 열린다

#### Scenario: 기록과 파일로 가는 길

- **WHEN** 상세의 머리를 본다
- **THEN** 이 묶음으로 거른 변경 기록(`/history?apply_set=web-prod&period=all`)으로 가는 링크와 YAML 내보내기 단추가 있다

#### Scenario: 상세에서 세트만 삭제한다

- **WHEN** “세트 삭제”를 선택하고 리소스가 남는다는 안내를 확인한다
- **THEN** `DELETE /apply-sets/{key}`에 세트 id를 보낸다. 성공하면 목록 `/apply-sets`로 돌아가 묶음을 다시 읽는다
- **AND** 화면에서 쓰기 권한이 없으면 세트 삭제와 YAML 수정에 비활성 이유를 표시한다

### Requirement: 웹의 받아들이기는 확인한 객체만 보낸다

웹 화면 `/apply-sets/:name`은 받아들이기 전에 대상을 확인 대화상자로 보이고, 고르지 않고 모두를 받아들일 때도 대화상자에 보인 객체의 id만 `objects`로
보내야 한다(SHALL).

#### Scenario: 모두 받아들인다

- **GIVEN** VM `web`은 다르고 네트워크 `lan`은 밖에서 지웠으며 `stray`는 관리 밖이다
- **WHEN** 모두 받아들이기를 누르고 확인한다
- **THEN** 확인 전에는 요청이 없고, 확인하면 본문은 `web`과 `lan`의 id 둘이며 `stray`는 없다

#### Scenario: 고른 객체의 드리프트가 그새 사라졌다

- **WHEN** 대화상자를 연 뒤 고른 객체가 드리프트에서 빠진다
- **THEN** 확인 단추가 꺼지고 요청을 보내지 않는다

#### Scenario: 바꿀 권한이 없는 사용자

- **WHEN** 매니페스트 종류의 쓰기 권한이 어디에도 없는 사용자가 상세를 연다
- **THEN** 고르는 칸과 받아들이기 단추가 없다

### Requirement: 웹의 YAML 적용은 지정한 세트에 문서를 연결한다

웹 화면은 목록에서 세트 이름을 지정하도록 하고, 상세의 수정과 복원에는 선택한 세트의 이름과 창을 열 때의 저장된 선언을 사용해야 한다(SHALL).

#### Scenario: 목록에서 새 적용을 시작한다

- **WHEN** `/apply-sets`의 “YAML 적용”에서 빈 이름, 양 끝에 `-`가 있는 이름, UUID 형식의 이름 또는 64자 이름으로 다음을 누른다
- **THEN** 계획을 요청하지 않는다. 이름은 소문자·숫자·`-`로 이룬 1~63자이고, 작성 경로에서는 유효한 문서가 하나 이상 있어야 한다
- **AND** 이름이 조회된 묶음과 같으면 그 세트에 적용한다고 알린다. 계획 본문은 `apply_set`에 그 이름을 담는다

#### Scenario: 저장했던 선언을 고친다

- **WHEN** `/apply-sets/web-prod`에서 “YAML 수정”을 누른다
- **THEN** 이름 입력 없이 `status.objects` 순서로 `orbivisor.io/v1` 문서를 복원한다. 저장된 종류를 매니페스트 표기로 바꾸고 객체 이름·선언한 메타데이터·설정·상태를 넣는다
- **AND** 저장한 비밀 표시 `$secret`는 `secretRef: Vm/web/cloud_init/password` 같은 참조로 변환한다. 창이 열린 동안 세트를 다시 읽어도 작성 중인 YAML은 바뀌지 않는다

#### Scenario: 드리프트를 파일 값으로 복원한다

- **WHEN** 일부 리소스에만 드리프트가 있는 세트에서 “파일 값으로 복원”을 누른다
- **THEN** 작성 단계를 건너뛰고 조회된 `status.objects` 전체의 선언으로 바로 미리 본다. 채택할 때 고른 체크 상자는 복원 범위를 좁히지 않는다
- **AND** 아직 적용하지 않는다. 이전 단계로 돌아가 내용을 바꿀 수 있다

#### Scenario: 작성하던 내용을 닫는다

- **WHEN** 처음과 다른 YAML이 있는 상태에서 Escape로 창을 닫으려 한다
- **THEN** 내용을 버릴지 묻는다. 작성 단계의 “취소” 단추는 바로 닫는다

### Requirement: 웹은 확인한 계획과 선택한 옵션을 함께 관리한다

웹 화면은 문서나 적용 옵션에 맞는 미리 보기만 표시하고, 계획이 없거나 가져오는 중이거나 차단된 단계가 있으면 적용 단추를 비활성화해야 한다(SHALL).

#### Scenario: 파일에서 뺀 리소스를 선택적으로 지운다

- **GIVEN** 묶음이 기억하는 네트워크 하나를 문서에서 빼고 다른 리소스 하나를 남겼다
- **WHEN** 작성 단계에서 변경 내용 확인으로 넘어간다
- **THEN** 첫 미리 보기에는 `prune`·`prune_data`·`force_conflicts`가 없다. 빠진 리소스 수와 최대 다섯 개의 종류·이름을 안내한다
- **AND** 삭제를 선택하면 `prune: true`, 데이터 삭제까지 선택하면 추가로 `prune_data: true`를 적용한다. 일반 삭제를 해제하면 데이터 삭제도 해제한다
- **AND** 서버의 `summary.delete`가 1 이상이면 “삭제 포함 적용”으로 표시한다. 작성 단계로 돌아갔다가 다시 확인하면 세 옵션이 모두 초기화된다

#### Scenario: 다른 관리자가 있는 리소스

- **WHEN** 차단된 단계의 오류가 하나 이상이고 모두 `managed_elsewhere`다
- **THEN** 다른 세트나 Terraform에서 관리를 넘겨받는 선택지를 보인다. 선택하면 `force_conflicts: true`로 다시 비교하고 선택을 해제할 수 있다

#### Scenario: 차단됐거나 변경할 것이 없다

- **WHEN** 미리 보기의 `summary.blocked`가 1 이상이다
- **THEN** 차단 사유를 보이고 적용을 막는다. 경고만으로는 막지 않는다
- **AND** 생성·변경·삭제·차단이 모두 0이면 세트에 YAML을 저장할 수 있다고 안내하고 적용을 허용한다. 파일로 직접 실행하는 CLI `apply`는 이 경우 적용 요청을 생략한다

#### Scenario: 계획을 다시 확인한다

- **WHEN** 적용이 412 `plan_stale` 또는 404 `plan_not_found`로 거절된다
- **THEN** 같은 입력으로 미리 보기를 다시 요청하고 사용자의 재확인을 기다린다. 다른 적용 오류는 그대로 알리고 자동으로 다시 적용하지 않는다
- **AND** 다른 창에서 미리 보기를 시작하면 이전 창의 늦은 응답을 쓰지 않는다. 계획 질의는 창·작성 회차·세 옵션으로 구분한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 묶음은 처음 적용할 때 만들어진다 | `crates/orbivisor-api/src/declarative/mod.rs::start` `crates/orbivisor-api/src/declarative/mod.rs::ensure_set` `crates/orbivisor-types/src/resource.rs::Kind::ApplySet` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` | 시험 |
| 묶음에 든 리소스에는 묶음 레이블이 붙는다 | `crates/orbivisor-api/src/declarative/plan.rs::labels_of` `crates/orbivisor-api/src/declarative/apply.rs::run_step` `crates/orbivisor-types/src/manifest.rs::APPLY_SET_LABEL` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |
| 묶음은 리소스마다 마지막 선언을 기억한다 | `crates/orbivisor-api/src/declarative/apply.rs::record_set` `crates/orbivisor-api/src/declarative/apply.rs::execute` `crates/orbivisor-api/src/declarative/plan.rs::declared_of` `crates/orbivisor-types/src/apply_set.rs::ApplySetStatus` | `crates/orbivisor-api/tests/declarative.rs::the_apply_set_is_recorded_in_batches` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::undeclared_fields_stay_and_dropped_fields_go_back_to_defaults` `crates/orbivisor-api/tests/history_api.rs::adopting_all_takes_only_what_the_caller_may_change` | 시험 |
| 묶음의 선언에는 비밀값을 남기지 않는다 | `crates/orbivisor-api/src/declarative/plan.rs::declared_of` `crates/orbivisor-api/src/declarative/kinds/mod.rs::Adapter::redact_declared` | `crates/orbivisor-api/src/declarative/plan.rs::declared_secrets_are_marked_not_kept` `crates/orbivisor-api/src/declarative/plan.rs::declared_webhook_url_and_headers_are_redacted` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative_kinds_a.rs::backup_stores_and_jobs_apply_round_trip_without_secrets` `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` | 시험 |
| 묶음 기록은 몇 단계마다와 끝에 쓴다 | `crates/orbivisor-api/src/declarative/apply.rs::Pace` `crates/orbivisor-api/src/declarative/apply.rs::record_progress` `crates/orbivisor-api/src/declarative/apply.rs::execute` | `crates/orbivisor-api/src/declarative/apply.rs::progress_is_recorded_every_few_steps` `crates/orbivisor-api/tests/declarative.rs::the_apply_set_is_recorded_in_batches` | 시험 |
| 실패한 적용은 끝난 단계까지만 기억하고 까닭을 남긴다 | `crates/orbivisor-api/src/declarative/apply.rs::execute` `crates/orbivisor-api/src/declarative/apply.rs::record_set` | `crates/orbivisor-api/tests/declarative.rs::a_failed_step_stops_and_reapplying_does_the_rest` | 시험 |
| 묶음 하나는 객체 1000개와 선언 4 MiB까지다 | `crates/orbivisor-types/src/apply_set.rs::ApplySetStatus::check_limits` `crates/orbivisor-api/src/drift.rs::adopt` `crates/orbivisor-api/src/declarative/apply.rs::record_set` | — | 코드 |
| 가지치기는 묶음이 기억하고 레이블이 남은 리소스만 지운다 | `crates/orbivisor-api/src/declarative/plan.rs::make_plan` `crates/orbivisor-api/src/declarative/plan.rs::delete_step` `crates/orbivisor-api/src/declarative/kinds/mod.rs::readable` | — | 코드 |
| 데이터를 든 리소스는 따로 허락해야 가지친다 | `crates/orbivisor-api/src/declarative/plan.rs::delete_step` `crates/orbivisor-types/src/manifest.rs::ManifestKind::holds_data` `crates/orbivisor-types/src/apply_set.rs::ApplySetSpec` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::delete` `crates/orbivisor-api/src/tasks/bucket.rs::check_delete` | `crates/orbivisor-api/tests/declarative.rs::pruning_keeps_data_and_annotated_objects_unless_asked` `crates/orbivisor-api/tests/declarative_kinds_a.rs::backup_stores_and_jobs_apply_round_trip_without_secrets` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 지우지 말라고 적은 리소스와 설정은 가지치지 않는다 | `crates/orbivisor-api/src/declarative/plan.rs::make_plan` `crates/orbivisor-types/src/manifest.rs::PRUNE_ANNOTATION` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` | `crates/orbivisor-api/tests/declarative.rs::pruning_keeps_data_and_annotated_objects_unless_asked` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` | 시험 |
| 가지치기는 문서의 단계 뒤에 거꾸로 지운다 | `crates/orbivisor-api/src/declarative/plan.rs::make_plan` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` | `crates/orbivisor-api/tests/declarative.rs::pruning_keeps_data_and_annotated_objects_unless_asked` | 시험 |
| 묶음 보기는 볼 수 없는 객체를 뺀다 | `crates/orbivisor-api/src/declarative/mod.rs::visible_set` `crates/orbivisor-api/src/declarative/mod.rs::list_apply_sets` `crates/orbivisor-api/src/declarative/mod.rs::get_apply_set` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/history_api.rs::deleted_objects_are_adopted_only_from_folders_the_caller_may_change` | 시험 |
| 모든 노드가 선언형 적용을 알릴 때만 묶음을 다룬다 | `crates/orbivisor-api/src/declarative/mod.rs::list_apply_sets` `crates/orbivisor-api/src/declarative/mod.rs::delete_apply_set` `crates/orbivisor-api/src/drift.rs::adopt` `crates/orbivisor-api/src/drift.rs::tick` | `crates/orbivisor-api/tests/declarative.rs::old_nodes_make_apply_wait_for_the_upgrade` | 시험 |
| 리더는 클러스터가 바뀐 뒤와 5분마다 드리프트를 견준다 | `crates/orbivisor-api/src/drift.rs::DriftCheckerConfig` `crates/orbivisor-api/src/drift.rs::run` `crates/orbivisor-api/src/drift.rs::tick` | — | 코드 |
| 드리프트의 상태는 다름·없음·관리 밖 셋이다 | `crates/orbivisor-api/src/drift.rs::drift_items` `crates/orbivisor-api/src/drift.rs::object_drift` `crates/orbivisor-types/src/apply_set.rs::DriftState` | `crates/orbivisor-api/tests/history_api.rs::drift_names_who_changed_it_and_adopt_accepts_it` | 시험 |
| 드리프트는 선언한 칸만 견준다 | `crates/orbivisor-api/src/drift.rs::object_drift` `crates/orbivisor-api/src/drift.rs::declared_doc` `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` `crates/orbivisor-api/src/declarative/diff.rs::overlay` | — | 코드 |
| 드리프트에는 누가 처음 바꿨는지 단다 | `crates/orbivisor-api/src/drift.rs::first_change` `crates/orbivisor-api/src/drift.rs::touches` | `crates/orbivisor-api/src/drift.rs::the_first_row_that_touched_a_path_is_blamed` `crates/orbivisor-api/tests/history_api.rs::drift_names_who_changed_it_and_adopt_accepts_it` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 받아들이기는 묶음의 선언만 지금 값으로 바꾼다 | `crates/orbivisor-api/src/drift.rs::adopt` `crates/orbivisor-api/src/drift.rs::adopted` `crates/orbivisor-api/src/drift.rs::project` | `crates/orbivisor-api/tests/history_api.rs::drift_names_who_changed_it_and_adopt_accepts_it` `crates/orbivisor-api/src/drift.rs::adopting_keeps_the_declared_shape` `crates/orbivisor-api/tests/history_api.rs::deleted_objects_are_adopted_only_from_folders_the_caller_may_change` | 시험 |
| 받아들이기는 바꿀 수 없는 VM의 선언을 바꾸지 않는다 | `crates/orbivisor-api/src/drift.rs::adopt` `crates/orbivisor-api/src/declarative/kinds/mod.rs::readable` `crates/orbivisor-api/src/declarative/kinds/mod.rs::check_route` | `crates/orbivisor-api/tests/history_api.rs::adopting_all_takes_only_what_the_caller_may_change` `crates/orbivisor-api/tests/history_api.rs::deleted_objects_are_adopted_only_from_folders_the_caller_may_change` | 시험 |
| 밖에서 지운 객체는 마지막 폴더의 권한으로 받아들인다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::gone_target` `crates/orbivisor-api/src/declarative/kinds/mod.rs::gone_updatable` `crates/orbivisor-api/src/declarative/kinds/mod.rs::gone_readable` `crates/orbivisor-api/src/drift.rs::adopt` | `crates/orbivisor-api/tests/history_api.rs::deleted_objects_are_adopted_only_from_folders_the_caller_may_change` | 시험 |
| 묶음을 지워도 리소스는 남는다 | `crates/orbivisor-api/src/declarative/mod.rs::delete_apply_set` | `crates/orbivisor-api/tests/declarative.rs::pruning_keeps_data_and_annotated_objects_unless_asked` | 시험 |
| 경보 조건 apply_set_drift는 드리프트가 하나라도 있는 묶음마다 선다 | `crates/orbivisor-api/src/alerts/engine.rs::drift_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-types/src/alert.rs::AlertCondition::ApplySetDrift` | `crates/orbivisor-api/tests/alerts.rs::apply_set_drift_alerts_name_the_set` | 시험 |
| CLI drift는 드리프트가 있으면 끝 코드 1로 끝난다 | `crates/orbivisorctl/src/history.rs::drift` `crates/orbivisorctl/src/history.rs::drift_rows` | `crates/orbivisorctl/src/history.rs::drift_exits_one_and_names_who_changed_it` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| CLI set은 묶음을 보고 받아들이고 지운다 | `crates/orbivisorctl/src/declarative.rs::set` `crates/orbivisorctl/src/declarative.rs::adopt_body` `crates/orbivisorctl/src/declarative.rs::SetCmd` | — | 코드 |
| 웹 목록은 묶음마다 마지막 적용과 비교 결과를 보인다 | `web/src/declarative/ApplySetsPage.tsx::ApplySetsPage` `web/src/declarative/ApplySetsPage.tsx::DriftChip` `web/src/declarative/ApplySetsPage.tsx::LastApplied` `web/src/declarative/api.ts::appliedAtMs` `web/src/declarative/api.ts::useRefreshWhileApplying` `web/src/tasks/center.ts::isActive` `web/src/history/api.ts::canRestoreAnything` `web/src/history/api.ts::MANIFEST_KINDS` | `web/src/declarative/ApplySetPage.test.tsx` `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 웹 상세는 서버의 판단으로만 같음과 다름을 말한다 | `web/src/declarative/ApplySetPage.tsx::ApplySetPage` `web/src/declarative/ApplySetPage.tsx::ObjectCompare` `web/src/declarative/ApplySetPage.tsx::rowState` `web/src/declarative/ApplySetPage.tsx::renamedTo` `web/src/declarative/compare.ts::liveOf` | `web/src/declarative/ApplySetPage.test.tsx` | 시험 |
| 웹 상세는 파일과 다를 때의 두 길과 적용 기록을 보인다 | `web/src/declarative/ApplySetPage.tsx::ApplySetPage` `web/src/declarative/ApplySetPage.tsx::Applies` `web/src/history/api.ts::canRestoreAnything` | `web/src/declarative/ApplySetPage.test.tsx` `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 웹의 받아들이기는 확인한 객체만 보낸다 | `web/src/declarative/ApplySetPage.tsx::ApplySetPage` `web/src/declarative/ApplySetPage.tsx::isAdoptable` `web/src/history/api.ts::canRestoreAnything` | `web/src/declarative/ApplySetPage.test.tsx` | 시험 |
| 웹의 YAML 적용은 지정한 세트에 문서를 연결한다 | `web/src/declarative/ApplySetsPage.tsx::ApplySetsPage` `web/src/declarative/ApplySetPage.tsx::ApplySetPage` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/documents.ts::declaredDocuments` `web/src/declarative/documents.ts::keepSecrets` `web/src/lib/validName.ts::validName` `web/src/components/FormDialog.tsx::useFormSubmit` | `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 웹은 확인한 계획과 선택한 옵션을 함께 관리한다 | `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/api.ts::planApply` `web/src/declarative/api.ts::applyPlan` `web/src/declarative/api.ts::replanNeeded` `web/src/declarative/api.ts::blocked` `web/src/declarative/api.ts::noop` `web/src/history/RestoreDialog.tsx::onlyManagedElsewhere` `crates/orbivisorctl/src/declarative.rs::apply` | `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 적용 묶음에서 버킷을 가지칠 때의 보호 조건과 목록의 도움말 변경을 확인했다.

- **1100a375 대조** — 계획 200의 `docs/superpowers/specs/2026-12-31-plan200-console-help-yaml-menus-notes-design.md`와 목록·상세·적용 창을 대조했다.
  `8c7a58b3`의 `web/src/history/describe.test.ts`는 33종 모두의 한국어 표시를 확인한다. 목록의 쓰기 권한 검사는 별개다.
  `web/src/history/api.ts::MANIFEST_KINDS`는 서버의 33종 중 `NodeHardware`·`NodePower`·`GpuPool`·`NodeGroup`·`NetworkZone`·`SharedFolder`·`S3Bucket`을 제외한 26종이다. 쓰기 권한을 공유하는 종류도 있어 이 차이가 곧 적용할 수 없는 종류를 뜻하지는 않는다.
  세트가 기억한 파일 값은 선언한 필드의 자료다. 원본 파일이나 주석·서식은 보존하지 않는다. “YAML로 내보내기”의 현재 설정과 “YAML 수정”의 마지막 선언은 다를 수 있다.
  `web/src/declarative/ApplyYamlDialog.test.tsx`는 모의 응답으로 요청 순서·본문·선택지를 확인한다. 실제 서버의 가지치기나 작업 완료를 검증하는 시험은 별도다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §6·§8.2·§12.5·§13과 계획 73이 묶음·가지치기·드리프트·받아들이기·경보 조건을 만들었다. §18의
    스테이지 2·3 보고가 묶음의 권한과 `unmanaged`를, 리뷰 1·2가 몇 단계마다 기록, 고르지 않은 받아들이기, 빈 목록 400, 지운 객체의 마지막 폴더를 정했다.
  - 계획 77의 77-7이 화면의 파일 값과 실제 값 비교, 아직 비교 전, 밀리초 `applied_at`, `GET /manifests`의 `ids`를 더했다.
- **실기 확인**: 계획 73의 배포 기록은 네트워크 하나로 묶음 만들기·가지치기·묶음 지우기를 실험실에서 확인했다. 드리프트와 받아들이기를
  실험실에서 보았다는 기록은 찾지 못했다(문서가 미확인이라고 밝히지는 않아 `(실기 미확인)`은 붙이지 않았다). `crates/orbivisord/tests/declarative.rs`가 노드 둘에서 드리프트와 가지치기를 본다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md`의 “화면에서 적용하기”와 “적용 묶음과 가지치기”, `web/src/declarative/i18n/ko.json`·`web/src/declarative/i18n/en.json`의 `pruneData` 안내에는
    VM·볼륨·백업 저장소만 나온다. `crates/orbivisor-types/src/manifest.rs::ManifestKind::holds_data`에는 공유 폴더와 버킷도 든다. 데이터 삭제 허용은 다섯 종류에 함께 적용된다.
  - `docs/guide/web-ui.md`의 한계에 적힌 편집기 부재는 계획 200 이전 설명이다. 목록에서 바로 적용할 수 있고 상세에서 저장한 파일 값을 고쳐 적용할 수 있다.
  - `docs/guide/declarative.md` 적용·비교·계획·내보내기 — 묶음 status는 단계마다 쓴다 — 50단계마다 또는 5초가 지난 단계 뒤와 끝에 쓴다.
  - 같은 문서 적용 묶음과 가지치기 — 한도를 넘으면 400 `apply_set_too_large` — 400은 받아들이기뿐이다. 적용은 202로 받고 단계를 다 한 뒤 Task가
    `cannot record apply set`으로 실패한다(아래 결함 의심).
  - 같은 문서 드리프트 — 경보의 값은 다른 객체 수 — 값은 비어 있고 수는 설명 글에만 있다.
  - 같은 절의 표 예 — KIND가 `Vm` — 드리프트 항목의 `kind`를 그대로 써서 `vm`이다.
  - 같은 문서 권한, `docs/guide/access.md`의 권한 표 아래 글, `delete_apply_set`의 주석 — 묶음 지우기는 묶음 객체 모두의 바꾸기 권한(주석은 루트 `system.read`도) — 레이블이 남은
    객체의 바꾸기 경로만 보고, 읽기 권한은 어딘가에만 있으면 된다. 기억하는 객체가 없거나 모두 없어졌거나 레이블이 떨어진 묶음은 어딘가의 `system.read`만으로 지워진다.
  - 설계 §12.5와 `ApplySetStatus`의 주석 — 누가 바꿨나는 `applied_revision` 뒤에서 찾는다 — 객체마다 `objects[].revision` 뒤에서 찾는다.
  - 설계 §18 리뷰 2 — 웹의 모두 받아들이기는 빈 본문 `{}`을 보낸다 — id를 적어 보낸다(아래 결함 의심).
  - `docs/guide/declarative.md` 드리프트와 `docs/architecture.md`의 `DriftChecker` 줄 — 칸마다 `by`가 있다 — `by`는 드리프트 항목(객체)마다 하나이고, 다른 칸 가운데 아무것이나
    처음 바꾼 이력 줄이다.
  - `docs/guide/web-ui.md`의 되돌리기·adopt 단추 — 그 종류의 쓰기 권한이 있을 때만 보인다 — 매니페스트 종류 가운데 하나라도 어딘가에 쓰기 권한이 있으면 받아들이기가 보인다.
  - 설계 §18 스테이지 7 — 드리프트가 없으면 보고를 쓰지 않아 `status.drift`가 `null`이다 — 견준 적이 없는 묶음에는 다른 것이 없어도 빈 보고를 한 번 쓴다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 묶음은 처음 적용할 때 만들어진다: "막힌 단계가 있다", "이름 규칙에 어긋난 묶음". "계획만 세운다"는 revision이 그대로인 것만 단언한다.
  - 묶음에 든 리소스에는 묶음 레이블이 붙는다: 시험은 인증 영역·접근 역할·grant의 레이블을 단언하고 폴더의 레이블은 직접 단언하지 않는다.
  - 묶음은 리소스마다 마지막 선언을 기억한다: "적용이 끝난 묶음", "문서에서 뺐지만 지우지 않은 리소스", "가지치기로 지운 리소스".
  - 묶음 기록은 몇 단계마다와 끝에 쓴다: "도중의 기록이 실패한다", "끝의 기록이 실패한다". "103단계"는 때를 세는 단위 시험이고 실제 적용에서 두 번 쓰는 것은 보지 않는다.
  - 실패한 적용은 끝난 단계까지만 기억하고 까닭을 남긴다: "다음 적용이 성공한다"(시험은 미리 보기만 한다), "새 묶음의 첫 단계가 실패한다", 하지 못한 단계의 앞 선언이 그대로 남는 것(시험은 새 묶음이라 앞 선언이 없다).
  - 데이터를 든 리소스는 따로 허락해야 가지친다: `spec.protect_data`가 거짓일 때.
  - 가지치기는 문서의 단계 뒤에 거꾸로 지운다: "겹친 폴더".
  - 묶음 보기는 볼 수 없는 객체를 뺀다: "루트 권한이 없다", "없는 묶음". 가림은 `GET`이 아니라 받아들이기의 답으로 단언한다(같은 `visible_set`).
  - 모든 노드가 선언형 적용을 알릴 때만 묶음을 다룬다: "옛 노드가 남은 드리프트 검사". 받아들이기와 지우기의 409도 코드로만 보았다.
  - 드리프트의 상태는 다름·없음·관리 밖 셋이다: "묶음 레이블만 떨어졌다", "칸이 아닌 것의 경로".
  - 드리프트에는 누가 처음 바꿨는지 단다: "이력에 줄이 없다".
  - 받아들이기는 묶음의 선언만 지금 값으로 바꾼다: "묶음이 계속 바뀐다"와 감사 설명. 리소스가 그대로인 것도 직접 단언하지 않는다.
  - 받아들이기는 바꿀 수 없는 VM의 선언을 바꾸지 않는다: "묶음에 없는 객체", "읽기 권한이 어디에도 없는 사용자의 받아들이기". 403은 지운 VM을 골랐을 때로 단언한다.
  - 밖에서 지운 객체는 마지막 폴더의 권한으로 받아들인다: "처리기가 바꾸기 권한을 보는 종류".
  - 묶음을 지워도 리소스는 남는다: "바꿀 수 없는 VM이 들어 있다", "읽기 권한이 어디에도 없는 사용자의 지우기"와 감사 설명.
  - 경보 조건 apply_set_drift는 드리프트가 하나라도 있는 묶음마다 선다: "풀린다", "묶음을 지웠다", "묶음 목록을 읽지 못한다".
  - CLI drift는 드리프트가 있으면 끝 코드 1로 끝난다: "JSON 출력"의 끝 코드(출력 꼴은 `crates/orbivisord/tests/declarative.rs`가 읽는다).
  - 데이터를 든 리소스는 따로 허락해야 가지친다 — 공유 폴더와 버킷의 보호 여부, 버킷의 삭제 인자와 Task 실패는 코드로 확인했다.
  - 웹의 YAML 적용 — 빈 이름 외 이름 규칙, 기존 이름 안내, 선언이 바뀌지 않는 시점, 채택 선택과 복원 범위의 독립성, 취소 단추는 코드로 확인했다.
  - 웹의 계획 확인 — 다섯 개 표시 한도와 옵션 초기화, 강제 이전, 차단·경고·변경 없음의 처리, 404·412 재요청, 그 외 오류 처리는 코드로 확인했다.
    창 구분 시험은 다른 창에서 별도 요청이 생기는 것을 본다.
  - 웹 목록은 묶음마다 마지막 적용과 비교 결과를 보인다: "비교 칩의 우선순위", "묶음이 없거나 볼 권한이 없다"의 권한 쪽, 3초 간격 갱신과 종료 직후의 갱신.
  - 웹 상세는 서버의 판단으로만 같음과 다름을 말한다: "서버가 다르다고 한 칸의 두 값이 같게 보인다", "리소스가 50개를 넘는다".
  - 웹 상세는 파일과 다를 때의 두 길과 적용 기록을 보인다: 20개까지만 보이는 것, 세트 삭제 뒤 이동·재조회, 삭제와 수정의 권한 안내.
  - 근거가 `코드`인 요구사항에도 일부만 보는 시험이 있다: `crates/orbivisor-types/src/apply_set.rs::limits`(한도 오류의 종류와 수),
    `crates/orbivisorctl/src/declarative.rs::adopting_everything_leaves_objects_out`(받아들이기의 본문),
    `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip`(묶음이 기억하는 영역을 가지치기로 지우는 것).
- **다루지 않는 것**:
  - `POST /apply`의 문서 검사·계획·권한·낡은 계획, 묶음을 적지 않은 가지치기의 거절, CLI `apply` — `declarative-apply`
  - 웹의 파일 읽기와 비밀 입력, 앞 선언에서 빠진 칸을 기본값으로 돌리는 비교, `managed_elsewhere`와 `force_conflicts`, 비밀 참조, CLI `plan`·`diff` — `declarative-compare`
  - `GET /manifests?apply_set=`, CLI `export`, 웹의 YAML 내보내기 창 — `manifest-export`
  - 묶음으로 거른 설정 이력과 되돌리기, 지운 것 살리기 — `config-history`. 종류 `NetworkZone`의 적용 차례와 검사 — `network-zones`
  - `apply_set_drift`의 평가 주기·지속 시간·규칙 만들기 — `alert-rules`, 경보의 수명과 확인 — `alerts`, 알림 — `notification-targets`,
    웹 규칙 폼 — `alert-rule-builder`
  - `apply-set`의 변경 구독 — `watch-stream`, 409 `cluster_upgrading`의 공통 판정 — `version-compat`, 권한 계산 — `permissions`·`effective-permissions`,
    감사의 공통 규칙 — `audit-recording`, Task `apply`의 조회와 진행 — `tasks`
- **남은 의문**(웹 모의 확인을 따로 적은 경우 외에는 코드로만 확인):
  - 결함 의심 — `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog`는 빠진 문서를 종류와 이름으로만 찾는다. 격리한 웹 모의 시험에서 `/a/web`을 남기고
    `/b/web`을 빼면 삭제 선택지가 없었고, 대조군으로 `/b/api`를 빼면 선택지가 나타났다. 두 경우 모두 첫 미리 보기에 문서 한 개만 들어갔고 실제 적용은 보내지 않았다.
    `crates/orbivisor-api/src/declarative/kinds/mod.rs::key_of_doc`가 폴더를 트리·경로로 구분하고 `crates/orbivisor-api/src/declarative/plan.rs::make_plan`이
    객체 id로 가지치기 후보를 정하는 것과 어긋난다.
  - 차이 대장에 이미 있는 것: `Q-640`(변경 구독이 볼 수 없는 객체를 가리지 않는다), `Q-720`(웹에서 그룹을 고칠 때 기존 레이블을 함께 보내도록 수정됨), `Q-899`(실패한 적용의 오류 글이 `status.last_error`에도 남는다), `Q-1218`(영역의 레이블만 바꾸는 적용에는 `cluster.admin`이 들지 않는다),
    `Q-1695`(매니페스트 파일이 없는 디렉터리를 `--set`·`--prune`과 함께 주면 묶음의 모든 것이 빠진 것으로 계획된다 — `declarative-compare`).
  - 결함 의심: 밖에서 지운 리소스를 다시 적용해 만들면 `missing` 드리프트가 풀리지 않는다. 지금 동작 — 새 리소스는 새 id로 묶음에 들고, 옛 id의 기억은 이번에 지운 것도
    적용한 것도 아니라서 남는다. 검사는 옛 id를 계속 `missing`으로 보고하고 `apply_set_drift`도 서 있으며, 가지치기도 없는 객체를 건너뛴다. 손으로 같은 이름을
    다시 만들어도 id가 달라 같다. 받아들이기로 옛 기억을 빼야 풀린다(`종류/이름`으로 고르면 앞에 있는 옛 기억이 골라진다). 의심하는 까닭 — 안내서와 CLI `drift`의 안내는 파일을 다시 적용하면 선언대로 돌아온다고 한다. 앵커 —
    `crates/orbivisor-api/src/declarative/apply.rs::record_set`, `crates/orbivisor-api/src/drift.rs::drift_items`, `crates/orbivisorctl/src/history.rs::drift`.
  - 결함 의심: 묶음의 기억은 리소스를 바꿀 권한이 없어도 바뀐다. 지금 동작 — 그대로인 단계에는 쓰기 권한을 보지 않는데, 그 단계의 선언도 묶음에 덮어쓴다. 그래서 어딘가의
    `system.read`와 그 리소스를 볼 권한만 있어도 지금 값과 같은 문서로 드리프트를 받아들인 것과 같은 결과가 나고, 가지치기를 막는 주석도 기억에서 빠질 수 있으며,
    `applied_by`·`applied_at`·`last_error`도 바뀐다. 문서가 비어 있어도 그 셋은 바뀌고, 없는 이름이면 빈 묶음이 생긴다. 리소스 자체는 바뀌지 않는다. 파일을 직접 읽는 CLI는 모두 그대로이면 적용 요청을 생략한다.
    웹의 확인 창과 `apply --plan`은 계획 id로 적용할 수 있다. 의심하는 까닭 — 그대로인 단계에 읽기만 드는 것은 설계 §18 스테이지 2의 결정이지만 묶음 기록의 권한은 정하지 않았고, 받아들이기는
    같은 변화에 객체마다 바꾸기 권한을 요구한다. 앵커 — `crates/orbivisor-api/src/declarative/mod.rs::ensure_set`, `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/apply.rs::execute`, `crates/orbivisor-api/src/drift.rs::adopt`.
  - 결함 의심: 묶음 지우기와 받아들이기가 폴더·유동 IP·grant·네트워크 영역의 바꾸기 권한을 보지 않는다. 지금 동작 — 두 길은 경로표의 규칙만 보는데 폴더의 바꾸기 경로는
    읽기 규칙이라 볼 수 있으면 지나가고, 나머지 셋은 처리기 규칙이라 읽기 권한도 보지 않고 지나간다. 밖에서 지운 폴더도 부모를 읽을 수만 있으면 받아들인다(지운 나머지 셋은
    `network.config`나 루트 `cluster.admin`이 들어 살아 있을 때가 더 느슨하다). 이런 객체만 든 묶음은 바꿀 권한이 없는 사용자도 지워 레이블을 뗄 수 있고 선언을 받아들일 수 있다. 의심하는 까닭 —
    설계 §13은 묶음 객체 모두의 쓰기 권한이라고 정했고, 적용은 `may_update_extra`로 폴더·유동 IP·grant의 권한을 따로 본다(영역은 `Q-1218`). 앵커 —
    `crates/orbivisor-api/src/declarative/mod.rs::delete_apply_set`, `crates/orbivisor-api/src/drift.rs::adopt`,
    `crates/orbivisor-api/src/declarative/kinds/mod.rs::check_route`, `crates/orbivisor-api/src/declarative/kinds/mod.rs::Adapter::may_update_extra`.
  - 결함 의심: 웹의 모두 받아들이기는 볼 수만 있는 드리프트가 하나라도 있으면 전부 403이다. 지금 동작 — 화면이 보이는 드리프트의 id를 모두 적어 보내고, 서버는 적은
    객체 가운데 하나라도 바꿀 수 없으면 거절한다. 의심하는 것은 id를 보내는 방식이 아니라 그 결과다. 의심하는 까닭 — 화면의 주석은 서버가 바꿀 수 있는 것만 받아들인다고 하고, 설계 §18 리뷰 2는 이 403을 피하려고 빈 본문을
    보내기로 했다. 앵커 — `web/src/declarative/ApplySetPage.tsx::ApplySetPage`, `crates/orbivisor-api/src/drift.rs::adopt`.
  - 결함 의심: 관리 밖(`unmanaged`) 객체를 받아들이면 레이블은 없는 채 드리프트에서만 사라진다. 지금 동작 — API와 CLI의 고르지 않은 받아들이기는 관리 밖도 고르고, 객체의
    `revision`을 지금 값으로 적어 다음 변경까지 견주지 않는다. 그동안 묶음은 같다고 보이지만 가지치기는 그 객체를 건너뛴다. 의심하는 까닭 — 웹은 관리 밖을 받아들일 것이 없다고
    보고 고르지 못하게 한다. 앵커 — `crates/orbivisor-api/src/drift.rs::adopt`, `crates/orbivisor-api/src/drift.rs::drift_items`,
    `web/src/declarative/ApplySetPage.tsx::isAdoptable`.
  - 결함 의심: 적용은 묶음의 한도를 단계를 다 한 뒤에야 본다. 지금 동작 — 앞 기억과 합쳐 한도를 넘으면 리소스는 이미 만들어지고 바뀌었는데 Task는 실패하고 묶음에는 `last_error`가 남지 않는다. 도중 기록이 없었으면 이번 선언도 남지 않아 앞 적용이 성공한 모습 그대로이고, 있었으면 그때까지의 선언만 남는다. 의심하는 까닭 — 설계 §6과
    안내서는 400으로 거절한다고 적었고 계획은 한도를 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/declarative/apply.rs::record_set`, `crates/orbivisor-api/src/declarative/plan.rs::make_plan`.
  - 결함 의심: CLI `apply`는 바꿀 것이 없으면 묶음의 기억을 고치지 않는다. 지금 동작 — 파일로 바로 적용할 때 만들기·바꾸기·지우기가 없으면 `No changes.`를 쓰고 적용을 보내지 않는다(`plan --out`으로 저장한
    계획을 `apply --plan`으로 적용하면 바꿀 것이 없어도 보내 기억이 고쳐진다). 계획은 칸과
    레이블만 견주므로, 파일을 지금 값에 맞게 고쳐 적용해도 드리프트와 경보가 남고, 주석 `orbivisor.io/prune: "false"`만 더한 파일이나 지금 값과 같은 칸을 새로 선언한 파일은
    기억되지 않는다. 의심하는 까닭 — 안내서는 묶음이 마지막에 선언한 것을 기억한다고 하고, `record_progress`의 주석은 같은 파일을 다시 적용하면 다시 기록된다고 한다. 앵커 —
    `crates/orbivisorctl/src/declarative.rs::apply`, `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/apply.rs::record_progress`.
  - 결함 의심: CLI `drift`는 묶음을 읽지 못해도 끝 코드 1이다. 지금 동작 — 없는 묶음, 권한 없음, 연결 실패가 드리프트가 있다는 1과 같은 끝 코드로 끝난다. 의심하는 까닭 —
    끝 코드로 드리프트를 가르는 자동화가 오류를 드리프트로 읽는다. `diff`는 오류를 2로 가른다. 앵커 — `crates/orbivisorctl/src/history.rs::drift`,
    `crates/orbivisorctl/src/main.rs::run`.
  - 결함 의심: 받아들이기에서 `Folder/<이름>`으로 고르면 이름이 같은 폴더 가운데 앞의 것만 골라진다. 지금 동작 — 기억하는 이름에 경로가 없어 처음 맞는 것을 쓰고 여럿이라고
    알리지 않는다. id로 고르면 된다. 의심하는 까닭 — 이름이 같은 폴더를 다른 경로에 둘 수 있고, 적용은 경로가 둘을 가리키면 막는다. 앵커 — `crates/orbivisor-api/src/drift.rs::adopt`.
  - 의문: 사람이 만들어 묶음 레이블이 없는 리소스를 문서에 적어 묶음으로 적용하면 충돌로 막지 않고 묶음에 든다. 바뀌는 칸이 레이블뿐이면 계획의 단계는 `update`인데 `diff`가
    비어 묶음에 든다는 것이 보이지 않는다. 그 뒤 문서에서 빼고 가지치기하면 지우기 대상이 된다(데이터를 든 종류는 `prune_data`가 있어야 한다). 의도인지 적은 곳은 찾지 못했다.
    앵커 — `crates/orbivisor-api/src/declarative/plan.rs::conflict`, `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`.
  - 의문: `spec.description`과 `spec.protect_data`를 바꾸는 API·CLI·매니페스트를 찾지 못했다. 적용이 만드는 묶음은 늘 기본값이라 `protect_data`는 참이다. 앵커 —
    `crates/orbivisor-api/src/declarative/mod.rs::ensure_set`.
  - 의문: 묶음에 든 객체의 이름만 밖에서 바꾸면 드리프트로 보고하지 않는다(견줄 때 지금 이름을 쓴다). 화면은 이름이 바뀌었다고 따로 보인다. 앵커 — `crates/orbivisor-api/src/drift.rs::object_drift`.
  - 의문: 받아들이기에 볼 수 없는 객체를 이름으로 적으면 403이고 묶음에 없는 이름은 404라, 묶음 안에 그 이름이 있는지가 드러난다. 앵커 — `crates/orbivisor-api/src/drift.rs::adopt`.
  - 의문: CLI `drift`의 표 출력과 끝 코드는 아직 견주지 않은 묶음과 드리프트가 없는 묶음을 구별하지 않고 견준 시각도 보이지 않는다. 적용 바로 뒤에 돌리는 자동화는 옛 결과나 빈 결과를 본다. 웹은
    `아직 비교 전`으로 구별하고, `-o json`은 `drift`가 null이라 구별된다. 앵커 — `crates/orbivisorctl/src/history.rs::drift`.
  - 의문: 묶음 지우기가 도중에 멈추면 일부 레이블만 떨어진 채 묶음이 남는다. 레이블을 객체마다 따로 쓰고, 그사이 객체가 바뀌면 다시 시도하지 않고 오류로 끝난다. 받아들이기는
    다섯 번까지 다시 한다. 앵커 — `crates/orbivisor-api/src/declarative/mod.rs::delete_apply_set`.
  - 의문: 내장이 아닌 권한 검사를 끼우면 묶음 목록·조회에 루트 확인이 없다. 경로표는 그때 루트 확인을 처리기에 맡기는데 두 처리기에는 확인이 없다. 저장소에서 찾은 다른 구현은
    시험용뿐이라 지금 제품의 동작은 아니다. 앵커 — `crates/orbivisor-api/src/authz_routes.rs::check`, `crates/orbivisor-api/src/declarative/mod.rs::list_apply_sets`.
