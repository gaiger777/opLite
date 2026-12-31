# api-tokens

> 기준 main `439f0bb0` (2026-12-31) · 도메인 access · 계보 계획 62·88·122, 193, 194 · 안내서 `docs/guide/folders.md#api-토큰의-범위`, `docs/guide/folders.md#만료-정책과-자동-교체`

## Purpose

API 토큰은 사람의 세션 없이 API를 부르는 자격이다. CLI, 자동화, 쿠버네티스 구성 요소, 다른 클러스터의 원격 연결이 쓴다. 토큰은 주인의 권한 안에서만 움직이고, 범위와 레이블 울타리로 더 좁힐 수 있다. 클러스터 정책이 기한을 정하며, 자동 교체 토큰은 스스로 새 토큰으로 바꾸고 새어 나간 흔적(재사용)이 보이면 계열 전체가 폐기된다.

## Requirements

### Requirement: 토큰 비밀은 한 번만 보이고 해시만 남는다

API는 토큰을 만들거나 교체하면 비밀을 그 응답의 `secret`에만 싣고 저장소에는 비밀의 SHA-256만 두며, 토큰 종류를 변경 구독에 내지 않고, 비밀이 맞지 않는 토큰 요청은 401로 거절해야 한다(SHALL).

#### Scenario: 만들기 응답

- **WHEN** 로그인한 사용자가 `POST /tokens`에 `{"name": "ci"}`를 보낸다
- **THEN** 201이고 본문은 `token`(id·이름·주인·기한 등)과 `secret`이다
- **AND** `secret`은 `opl_<토큰 id 16진수 32자>_<무작위 16진수 64자>` 꼴이고 `Authorization: Bearer`로 쓴다

#### Scenario: 목록에는 해시도 없다

- **WHEN** 사용자가 `GET /tokens`를 부른다
- **THEN** 항목에 `secret`도 `secret_hash`도 없다

#### Scenario: 비밀이 틀린 토큰

- **GIVEN** 토큰 id는 맞고 비밀 부분만 다른 토큰 문자열
- **WHEN** 그것으로 `GET /nodes`를 부른다
- **THEN** 401 `unauthorized`이다(기한이 지났거나 폐기된 토큰이어도 비밀이 틀리면 까닭을 알리지 않는다)

#### Scenario: 머리글과 쿠키가 함께 있다

- **GIVEN** 유효한 로그인 세션 쿠키
- **WHEN** 그 쿠키와 함께 `Bearer opl_…` 꼴이 아닌 `Authorization` 머리글을 보낸다
- **THEN** 쿠키를 보지 않고 401이다

#### Scenario: 변경 구독

- **WHEN** 사용자가 `GET /watch`의 `kinds`에 `api-token`을 준다
- **THEN** 400이다
- **AND** 토큰의 변경은 설정 이력에도 남지 않는다

### Requirement: 토큰은 주인과 관리자만 다룬다

API는 토큰 목록·지우기를 토큰 주인과 루트 `cluster.admin` 권한이 있는 주체에게만 허용하고, 다른 사용자를 주인으로 하는 만들기는 `cluster.admin`에게만 허용해야 한다(SHALL).

#### Scenario: 자기 토큰만 보인다

- **GIVEN** 역할 `viewer`인 alice와 admin이 토큰을 하나씩 갖고 있다
- **WHEN** alice가 `GET /tokens`를 부른다
- **THEN** alice의 토큰만 보인다
- **AND** admin이 부르면 모든 사용자의 토큰이 보인다

#### Scenario: 남의 토큰 지우기

- **WHEN** alice가 admin 토큰의 id로 `DELETE /tokens/{key}`를 부른다
- **THEN** 404 `not_found`이다(토큰이 있는지 알리지 않는다)
- **AND** 자기 토큰이면 `{key}`에 id나 이름을 줄 수 있고 204이다

#### Scenario: 다른 사용자의 토큰 만들기

- **WHEN** `cluster.admin`이 없는 사용자가 `POST /tokens`의 `user`에 다른 사용자의 이름이나 id를 준다
- **THEN** 403 `forbidden`이다
- **AND** `cluster.admin`이면 201이고 토큰의 주인은 `user`로 준 사용자다

#### Scenario: 범위 토큰으로 토큰 다루기

- **GIVEN** alice의 범위 토큰(울타리 없음)
- **WHEN** 그 토큰으로 `GET /tokens`와 alice의 다른 토큰에 대한 `DELETE /tokens/{key}`를 부른다
- **THEN** 범위와 관계없이 주인의 토큰이 보이고 지워진다

### Requirement: 토큰 이름은 클러스터에서 하나뿐이다

API는 토큰 이름이 리소스 이름 규칙에 맞지 않거나 UUID 꼴이면 400으로, 주인이 누구든 같은 이름의 토큰이 이미 있으면 409 `name_taken`으로 만들기를 거절해야 한다(SHALL).

#### Scenario: 남이 쓰는 이름

- **GIVEN** admin에게 이름 `ci`인 토큰이 있다
- **WHEN** alice가 `POST /tokens`에 `{"name": "ci"}`를 보낸다
- **THEN** 409 `name_taken`이다

### Requirement: 사용자마다 토큰은 100개까지다

API는 토큰 주인이 이미 100개를 갖고 있으면 만들기와 교체를 409 `too_many_tokens`로 거절해야 한다(SHALL).

#### Scenario: 101번째 만들기

- **GIVEN** alice의 토큰이 100개다(로그인에 쓰는 토큰, 교체된 옛 토큰, 폐기된 토큰도 센다)
- **WHEN** alice가 `POST /tokens`를 부른다
- **THEN** 409 `too_many_tokens`이다

#### Scenario: 상한에서 교체

- **GIVEN** 교체 가능 토큰의 주인이 토큰 100개를 갖고 있다
- **WHEN** 그 토큰으로 `POST /auth/tokens/self/rotate`를 부른다
- **THEN** 409 `too_many_tokens`이고 옛 토큰에 교체 표시가 붙지 않는다

### Requirement: 토큰은 주인의 지금 상태를 따른다

API는 토큰 요청마다 요청을 받은 노드에 적용된 상태에서 토큰과 주인을 다시 읽어 주인의 지금 역할로 권한을 정하고, 토큰이나 주인이나 주인의 인증 영역이 없거나 주인이 비활성화됐으면 401로 거절해야 한다(SHALL).

#### Scenario: 역할이 바뀐 주인

- **GIVEN** LDAP 사용자 bob의 토큰과 역할 `viewer`
- **WHEN** 디렉터리 그룹이 바뀐 뒤 다시 로그인해 bob의 역할이 `admin`이 된다
- **THEN** 같은 토큰이 끊기지 않고 `admin` 권한으로 동작한다

#### Scenario: IdP가 계정을 비활성화했다가 다시 활성화한다

- **GIVEN** `admin` 역할의 외부 사용자에게 유효한 API 토큰이 있다
- **WHEN** SCIM으로 `active=false`를 적용한 뒤 같은 토큰으로 `GET /users`를 호출한다
- **THEN** 401이며 `active=true`로 되돌리면 그 토큰으로 다시 200이다
- **AND** 이후 관리자 그룹에서 빠져 역할이 `none`이고 다른 권한도 없으면 같은 요청은 403이다

#### Scenario: 지운 사용자

- **WHEN** admin이 사용자 alice를 지운다
- **THEN** alice의 토큰으로 보낸 요청은 401이고 alice의 토큰도 지워진다

#### Scenario: 지운 영역

- **GIVEN** 영역 `corp`의 사용자 `alice@corp`가 만든 토큰
- **WHEN** 영역 `corp`를 지운다
- **THEN** 그 토큰은 401이다
- **AND** 같은 이름의 영역을 다시 만들면 같은 토큰이 다시 통한다

#### Scenario: 비밀번호를 바꾼 주인

- **WHEN** alice가 자기 비밀번호를 바꾼다
- **THEN** alice의 토큰은 끊기지 않고 전과 같은 권한으로 동작한다

#### Scenario: 아직 따라오지 못한 노드

- **GIVEN** 토큰을 지웠지만 노드 하나가 그 변경을 아직 적용하지 않았다
- **WHEN** 그 노드에 지운 토큰으로 `GET /volumes`를 부른다
- **THEN** 변경이 적용될 때까지는 200이다
- **AND** 지운 뒤의 판 번호를 `Orbivisor-Min-Revision` 머리글로 주면 적용을 기다렸다가 401로 답한다

### Requirement: 범위 토큰의 권한은 주인 권한과 범위의 교집합이다

API는 `scope`가 있는 토큰의 유효 권한을 주인의 유효 권한과 `scope.targets`마다 `scope.privileges`를 아래로 내려가게 건 천장의 교집합으로 정해야 한다(SHALL).

#### Scenario: 폴더 하나의 전원 권한

- **GIVEN** 폴더 teamA에 권한이 있는 alice가 `scope` `{"privileges": ["vm.power"], "targets": [{"type": "folder", "id": <teamA>}]}`로 만든 토큰
- **WHEN** 그 토큰으로 `GET /vms`를 부른다
- **THEN** teamA의 VM만 보인다(`vm.power`가 `system.read`를 품는다)
- **AND** 그 VM의 `DELETE /vms/{key}`는 403이다

#### Scenario: 범위가 주인보다 넓다

- **GIVEN** 역할 `viewer`인 주인의 토큰에 `vm.power` 범위가 있다
- **WHEN** 범위 안 VM의 권한을 셈한다
- **THEN** `system.read`만 남고 `vm.power`는 없다

### Requirement: 범위와 울타리는 만들 때 검증한다

API는 모르는 권한 이름, 비어 있는 권한 목록이나 대상 목록, 폴더에 들지 않는 종류의 `object` 대상, 레이블이 1~4개가 아니거나 키가 1~253바이트·값이 0~253바이트를 벗어난 울타리가 든 `scope`를 400으로 거절해야 한다(SHALL).

#### Scenario: 모르는 권한

- **WHEN** `POST /tokens`의 `scope.privileges`에 `vm.fly`를 준다
- **THEN** 400이다

#### Scenario: 빈 대상

- **WHEN** `scope.targets`가 빈 목록이다
- **THEN** 400이다

#### Scenario: 울타리 레이블 다섯 개

- **WHEN** `scope.fence`에 레이블 다섯 개를 준다
- **THEN** 400이다

#### Scenario: 대상이 될 수 없는 종류

- **WHEN** `scope.targets`에 종류가 `task`인 `object` 대상을 준다
- **THEN** 400이다
- **AND** 종류가 `vm`이면 그 id의 VM이 실제로 있는지는 보지 않는다

### Requirement: 범위 토큰은 토큰을 만들지 못한다

API는 `scope`가 있는 토큰으로 온 `POST /tokens`를 403으로 거절해야 한다(SHALL).

#### Scenario: 더 넓은 토큰 만들기 시도

- **GIVEN** `vm.power` 범위의 토큰
- **WHEN** 그 토큰으로 `POST /tokens`에 `{"name": "more"}`를 보낸다
- **THEN** 403 `forbidden`이다

### Requirement: 울타리 토큰은 울타리 안에서만 쓴다

API는 `scope.fence`가 있는 토큰이 VM·볼륨·볼륨 스냅샷·부하 분산기를 만들면 울타리 레이블을 붙이고, 울타리 레이블이 모두 같은 값으로 있지 않은 그 종류의 객체를 바꾸거나 새로 붙이거나 볼륨의 출처·스냅샷의 대상으로 쓰는 요청, 울타리 레이블을 다른 값으로 주거나 지우는 요청, 울타리 안으로 한정되지 않은 흐름 관측·제안 요청을 403 `fence_violation`으로 거절해야 한다(SHALL).

#### Scenario: 만들면 레이블이 붙는다

- **GIVEN** 울타리 `k8s.orbivisor.io/cluster=a`인 토큰
- **WHEN** 레이블 없이 `POST /vms`를 부른다
- **THEN** 201이고 새 VM의 레이블 `k8s.orbivisor.io/cluster`가 `a`다
- **AND** 요청이 그 레이블을 `b`로 주면 403 `fence_violation`이다

#### Scenario: 울타리 밖 객체

- **GIVEN** 같은 토큰과 레이블이 `b`인 볼륨, 레이블이 없는 볼륨
- **WHEN** 두 볼륨의 `DELETE /volumes/{key}`를 부른다
- **THEN** 둘 다 403 `fence_violation`이다

#### Scenario: 볼륨 붙이기는 양쪽을 본다

- **WHEN** 레이블 `a`인 VM에 레이블 `b`인 볼륨을, 또는 레이블 `b`인 VM에 레이블 `a`인 볼륨을 `POST /vms/{key}/disks`로 붙인다
- **THEN** 403 `fence_violation`이다
- **AND** VM과 볼륨이 모두 `a`면 받아들인다

#### Scenario: 울타리 레이블 지우기

- **WHEN** `PUT /vms/{key}`의 `labels`에서 울타리 레이블을 빼거나 `b`로 바꾼다
- **THEN** 403 `fence_violation`이다
- **AND** 울타리 레이블을 그대로 두고 다른 레이블을 더하면 받아들인다

#### Scenario: 볼륨의 출처와 스냅샷의 대상

- **GIVEN** 울타리 레이블이 `a`인 토큰과 레이블이 `b`인 볼륨
- **WHEN** 그 볼륨을 출처로 새 볼륨을 만들거나 그 볼륨의 스냅샷을 만든다
- **THEN** 403 `fence_violation`이다

#### Scenario: 공유 폴더를 새로 붙인다

- **GIVEN** 토큰에 `system.read`, `vm.create`, `vm.config`, `share.use`와 레이블 울타리가 있다
- **WHEN** `POST /vms`에서 울타리 레이블이 빠진 공유 폴더를 지정한다
- **THEN** 403 `fence_violation`이다. 레이블이 일치하는 폴더를 지정하면 201이다
- **AND** VM을 수정할 때는 새 연결과 바뀐 연결에만 공유 폴더의 레이블을 검사한다. 그대로 두거나 제거한 연결은 다시 검사하지 않는다. 울타리 토큰으로 공유 폴더 자체에 직접 쓰면 403이다

#### Scenario: 울타리 밖 원본의 복제

- **GIVEN** 울타리 레이블이 없는 VM과, 범위로는 그 VM을 복제할 수 있는 울타리 토큰
- **WHEN** `POST /vms/{key}/clone`을 부른다
- **THEN** 원본은 울타리 밖이어도 받아들이고, 새 VM과 그 디스크 볼륨에 울타리 레이블이 붙는다

#### Scenario: 흐름 관측의 범위

- **WHEN** 울타리 토큰으로 폴더·네트워크·보안 그룹 범위의 흐름 관측을 만든다
- **THEN** 403 `fence_violation`이다
- **AND** 울타리 안 VM만 든 범위나 울타리 레이블을 담은 레이블 범위면 받아들인다

### Requirement: 울타리 토큰의 쓰기 경로는 정해져 있다

API는 인증이 필요한 경로에서 권한 확인을 지난 울타리 토큰의 `GET`·`HEAD`가 아닌 요청을 VM·디스크·볼륨·볼륨 스냅샷·부하 분산기·흐름 관측·흐름 제안의 정해진 경로에서만 받고, 그 밖의 경로는 403 `fence_violation`으로 거절해야 한다(SHALL).

#### Scenario: 울타리가 모르는 쓰기

- **WHEN** 울타리 토큰으로 `POST /folders`를 부른다
- **THEN** 403 `fence_violation`이다

#### Scenario: 권한이 먼저 막는 쓰기

- **GIVEN** 범위에 `cluster.admin`이 없는 울타리 토큰
- **WHEN** 그 토큰으로 `PATCH /settings`를 부른다
- **THEN** 울타리를 보기 전에 403 `forbidden`이다

#### Scenario: 읽기

- **WHEN** 울타리 토큰으로 `GET` 요청을 보낸다
- **THEN** 울타리를 보지 않고 범위만 따른다

### Requirement: 기한을 주지 않은 새 토큰은 90일이다

API는 `expires_at`도 `no_expiry`도 없는 `POST /tokens`에 지금부터 90일과 정책 `max_days` 가운데 짧은 기한을 적용하고, 기능 `k8s-integration`을 모르는 노드가 있으면 기한을 생략해야 한다(SHALL).

#### Scenario: 기본 정책

- **GIVEN** 설정 `api_tokens`가 없다
- **WHEN** `POST /tokens`에 이름만 준다
- **THEN** 201이고 `token.expires_at`은 지금부터 90일 뒤다

#### Scenario: 정책 최대가 더 짧다

- **GIVEN** 정책 `max_days`가 30이다
- **WHEN** `POST /tokens`에 이름만 준다
- **THEN** `token.expires_at`은 지금부터 30일 뒤다

### Requirement: 새 토큰의 기한은 정책을 지켜야 한다

API는 지금이거나 지난 시각인 `expires_at`, 정책 `max_days`에 하루를 더한 것보다 먼 `expires_at`, 정책이 허락하지 않은 `no_expiry`, 둘을 함께 준 요청, 기한 없는 교체 가능 토큰, 교체 가능이 아니거나 소문자 16진수 64자가 아닌 `bound_cluster`를 400으로 거절해야 한다(SHALL).

#### Scenario: 최대 기한을 넘는다

- **GIVEN** 기본 정책(`max_days` 365)
- **WHEN** `expires_at`을 지금부터 400일 뒤로 준다
- **THEN** 400 `token_expiry_too_long`이고 메시지에 `365 days`가 있다
- **AND** 365일에 한 시간을 더한 시각은 201이다(날짜로 고른 그날 끝까지 하루를 봐 준다)

#### Scenario: 허락되지 않은 기한 없음

- **GIVEN** 정책 `allow_no_expiry`가 거짓이다
- **WHEN** `{"no_expiry": true}`로 만든다
- **THEN** 400 `token_expiry_required`이다
- **AND** 정책이 참이면 201이고 `token.expires_at`이 없다

#### Scenario: 함께 줄 수 없는 칸

- **WHEN** `expires_at`과 `no_expiry: true`를 함께 주거나, `rotatable: true`와 `no_expiry: true`를 함께 주거나, `rotatable` 없이 `bound_cluster`를 준다
- **THEN** 400이다

#### Scenario: 지난 시각

- **WHEN** `expires_at`을 10초 전으로 준다
- **THEN** 400이다

#### Scenario: 클러스터 ID의 꼴

- **WHEN** `rotatable: true`와 함께 `bound_cluster`로 대문자가 섞였거나 63자인 값을 준다
- **THEN** 400이다

### Requirement: 토큰 정책은 클러스터 설정이다

API는 `PATCH /settings`의 `api_tokens`를 `cluster.admin`에게서만 받아 정책 전체를 바꾸고, `max_days`가 1~3650이 아니거나 `rotation_max_days`가 0~3650이 아니면 400으로 거절하며, 세 값이 모두 기본값(365, 거짓, 365)이면 설정에서 그 칸을 제거해야 한다(SHALL).

#### Scenario: 권한 없는 사용자

- **WHEN** 역할 `viewer`인 사용자가 `{"api_tokens": {"allow_no_expiry": true}}`를 보낸다
- **THEN** 403이다

#### Scenario: 범위 밖 값

- **WHEN** admin이 `{"api_tokens": {"max_days": 0}}`을 보낸다
- **THEN** 400이다

#### Scenario: 빠진 칸

- **GIVEN** 정책 `allow_no_expiry`가 참이다
- **WHEN** admin이 `{"api_tokens": {"max_days": 7}}`만 보낸다
- **THEN** `allow_no_expiry`는 거짓, `rotation_max_days`는 365로 돌아간다

#### Scenario: 기본값으로 되돌리기

- **WHEN** admin이 `max_days` 365, `allow_no_expiry` 거짓, `rotation_max_days` 365를 보낸다
- **THEN** 200이고 저장된 설정에 `api_tokens`가 없다

#### Scenario: 이미 있는 토큰

- **GIVEN** 기한이 없는 토큰과 300일 뒤 끝나는 토큰
- **WHEN** admin이 `allow_no_expiry`를 거짓, `max_days`를 30으로 바꾼다
- **THEN** 두 토큰은 기한이 바뀌지 않고 그대로 통한다

### Requirement: 기한이 지난 토큰은 거절한다

API는 비밀이 맞고 폐기되지 않았으며 교체 유예도 지나지 않은 토큰의 `expires_at`이 지금이거나 지났으면 요청을 401 `token_expired`로 거절해야 한다(SHALL).

#### Scenario: 만료된 토큰 사용

- **GIVEN** `expires_at`이 1초 전인 토큰
- **WHEN** 그 토큰으로 `GET /volumes`를 부른다
- **THEN** 401 `token_expired`이다

#### Scenario: 폐기되고 기한도 지난 토큰

- **GIVEN** `revoked_at`이 있고 `expires_at`도 지난 토큰의 기록이 남아 있다
- **WHEN** 그 토큰으로 `GET /nodes`를 부른다
- **THEN** `token_expired`가 아니라 401 `token_revoked`이다

### Requirement: 리더가 만료된 토큰을 지운다

리더는 정리 작업(기본 10초마다, 한 번에 200개까지)에서 기한이 지난 토큰을 지우되 재사용 표시 `reused_at`이 있는 토큰은 그 시각부터 30일이 지날 때까지 보존해야 한다(SHALL).

#### Scenario: 기한이 지난 토큰

- **GIVEN** 기한이 없는 토큰, 1초 뒤 끝나는 토큰, 지금 끝난 토큰
- **WHEN** 정리 작업이 돈다
- **THEN** 지금 끝난 토큰만 지운다

#### Scenario: 재사용 표시가 있는 토큰

- **GIVEN** 기한이 지났고 `reused_at`이 10일 전인 토큰
- **WHEN** 정리 작업이 돈다
- **THEN** 지우지 않는다
- **AND** 같은 계열에서 폐기만 되고 `reused_at`이 없는 토큰은 기한이 지나면 지운다

### Requirement: 마지막 사용 시각을 적는다

API는 토큰으로 인증에 성공하면 그 토큰의 `last_used_at`을 노드마다 60초에 한 번을 넘지 않게 기록해야 한다(SHALL).

#### Scenario: 처음 쓴 토큰

- **GIVEN** 쓴 적이 없어 `last_used_at`이 없는 토큰
- **WHEN** 그 토큰으로 `GET /volumes`를 부른다
- **THEN** 잠시 뒤 `GET /tokens`의 그 항목에 `last_used_at`이 있다

### Requirement: 교체는 같은 범위의 새 토큰을 준다

API는 교체 가능 토큰으로 온 `POST /auth/tokens/self/rotate`에 같은 주인·범위·레이블·계열의 새 토큰을 201로 주고, 그 기한은 옛 토큰의 수명(짧아도 60초)을 정책 `max_days`와 계열 끝(`rotation_max_days`, 0이면 없음)으로 자른 것으로 정해야 한다(SHALL).

#### Scenario: 30일 토큰의 교체

- **GIVEN** `rotatable: true`, 기한 30일, 범위 `vm.power`인 토큰 `remote-dr`
- **WHEN** 묶인 클러스터의 `cluster_id`로 교체한다
- **THEN** 201이고 응답은 만들기와 같은 `token`과 `secret`이다
- **AND** 새 토큰의 이름은 `remote-dr-r<YYMMDDHHMM(UTC)>`, `scope`와 `rotation.family`는 옛 토큰과 같고, 기한은 지금부터 30일이다

#### Scenario: 짧은 토큰은 짧게 남는다

- **GIVEN** 기한이 2분인 교체 가능 토큰
- **WHEN** 교체한다
- **THEN** 새 토큰의 기한도 지금부터 2분쯤이다

#### Scenario: 정책이 수명을 자른다

- **GIVEN** 정책 `max_days`가 7이고 `rotation_max_days`가 0이다
- **WHEN** 30일 토큰을 교체한다
- **THEN** 새 토큰의 기한은 지금부터 7일을 넘지 않는다

#### Scenario: 처음 교체 때 클러스터에 묶인다

- **GIVEN** `bound_cluster` 없이 만든 교체 가능 토큰
- **WHEN** `cluster_id`를 주어 교체한다
- **THEN** 새 토큰의 `rotation.bound_cluster`가 그 값이다

#### Scenario: 거듭 교체한 이름

- **GIVEN** 이름이 `-r<숫자 10자>`로 끝나는 교체 가능 토큰
- **WHEN** 교체한다
- **THEN** 새 이름은 옛 꼬리를 떼고 새 꼬리 하나만 붙인 것이다
- **AND** 63자를 넘으면 꼬리 앞의 이름을 줄인다

### Requirement: 교체할 수 없는 요청은 거절한다

API는 토큰이 아닌 세션으로 온 교체는 400 `token_required`, `rotation`이 없는 토큰은 403 `token_not_rotatable`, 묶인 클러스터와 다른 `cluster_id`는 403 `token_cluster_mismatch`, 묶이지 않은 토큰에 소문자 16진수 64자가 아닌 `cluster_id`는 400, 계열 최대 기간이 지난 토큰은 403 `token_rotation_ended`, 교체하는 사이 옛 토큰의 내용이나 레이블이 바뀌었으면 409 `busy`로 거절해야 한다(SHALL).

#### Scenario: 보통 토큰

- **WHEN** `rotatable` 없이 만든 토큰으로 `POST /auth/tokens/self/rotate`를 부른다
- **THEN** 403 `token_not_rotatable`이다

#### Scenario: 세션

- **WHEN** 웹 로그인 세션으로 `POST /auth/tokens/self/rotate`를 부른다
- **THEN** 400 `token_required`이다

#### Scenario: 다른 클러스터

- **GIVEN** `bound_cluster`가 있는 교체 가능 토큰
- **WHEN** 다른 클러스터의 ID로 교체한다
- **THEN** 403 `token_cluster_mismatch`이고 계열은 폐기되지 않는다

#### Scenario: 계열 최대 기간

- **GIVEN** 정책 `rotation_max_days`가 365이고 계열의 첫 발급이 366일 전이며 토큰의 기한은 아직 남아 있다
- **WHEN** 교체한다
- **THEN** 403 `token_rotation_ended`이다
- **AND** `rotation_max_days`를 0으로 바꾸면 다시 교체된다

#### Scenario: 동시 교체

- **GIVEN** 한 토큰의 교체 요청 둘이 옛 토큰을 교체 표시 전에 함께 읽었다
- **WHEN** 하나가 먼저 옛 토큰에 교체 표시를 쓴다
- **THEN** 다른 하나는 만든 새 토큰을 지우고 409 `busy`로 답한다

#### Scenario: 교체하는 사이 마지막 사용만 바뀐다

- **GIVEN** 교체가 옛 토큰을 읽은 뒤 `last_used_at`만 새로 적혔다
- **WHEN** 교체가 옛 토큰에 교체 표시를 쓴다
- **THEN** `busy`가 아니라 201이다

#### Scenario: 교체하는 사이 계열이 폐기된다

- **GIVEN** 교체가 새 토큰을 만드는 사이 같은 계열이 재사용으로 폐기되었다
- **WHEN** 교체가 끝나기 전에 계열을 다시 읽는다
- **THEN** 만든 새 토큰을 지우고 401 `token_revoked`로 답한다

### Requirement: 교체된 토큰의 재사용은 계열을 폐기한다

API는 교체된 옛 토큰을 원래 기한 안에서 교체 뒤 600초까지는 그대로 받고, 옛 토큰의 기록이 남아 있는 동안 그 뒤에 쓰이거나 유예 안이라도 그것으로 다시 교체하면 계열의 모든 토큰을 폐기하고 401 `token_revoked`로 답해야 한다(SHALL).

#### Scenario: 유예 안의 사용

- **GIVEN** 방금 교체된 옛 토큰
- **WHEN** 그 토큰으로 `GET /auth/whoami`를 부른다
- **THEN** 200이고 `token.rotated`가 참이다

#### Scenario: 유예 뒤의 사용

- **GIVEN** 605초 전에 교체된 옛 토큰
- **WHEN** 그 토큰으로 `GET /vms`를 부른다
- **THEN** 401 `token_revoked`이다
- **AND** 같은 계열의 새 토큰도 401 `token_revoked`가 되고, 옛 토큰의 `rotation`에 `revoked_at`과 `reused_at`이 남는다
- **AND** 계열이 다른 보통 토큰은 그대로 통한다

#### Scenario: 두 번째 교체

- **GIVEN** 유예 안에 있는 이미 교체된 토큰
- **WHEN** 그 토큰으로 다시 `POST /auth/tokens/self/rotate`를 부른다
- **THEN** 401 `token_revoked`이고 첫 교체로 받은 새 토큰도 401이 된다

#### Scenario: 기록이 지워진 옛 토큰

- **GIVEN** 교체된 뒤 다시 쓰이지 않은 채 원래 기한이 지나 정리된 옛 토큰
- **WHEN** 누가 그 토큰으로 요청한다
- **THEN** 401 `unauthorized`이고 계열은 폐기되지 않는다

#### Scenario: 감사 로그

- **WHEN** 재사용으로 계열이 폐기된다
- **THEN** 감사 로그에 `api_token.reuse_detected`가 남고 토큰 비밀은 적히지 않는다

### Requirement: 교체와 정책 변경을 감사 로그에 남긴다

API는 토큰 교체의 성공과 다른 클러스터라서 거절한 교체, 토큰 정책의 변경을 감사 줄의 `detail`에 비밀 없이 기록해야 한다(SHALL).

#### Scenario: 교체의 감사 줄

- **WHEN** 토큰 `remote-dr`를 교체한다
- **THEN** 감사 줄의 `detail`은 `token remote-dr rotated to <새 이름> (family <계열 id>)`이다
- **AND** 묶인 클러스터가 달라 거절했으면 `token remote-dr refused rotation for another cluster`다

#### Scenario: 정책의 감사 줄

- **WHEN** admin이 `api_tokens`를 `max_days` 30, `allow_no_expiry` 거짓, `rotation_max_days` 90으로 바꾼다
- **THEN** 감사 줄의 `detail`은 `settings api-tokens max_days=30 allow_no_expiry=false rotation_max_days=90`이다

### Requirement: 토큰은 자기 기한과 정책을 읽을 수 있다

API는 `GET /auth/whoami`에 토큰 정책 `token_policy`를 싣고, 토큰으로 온 요청이면 그 토큰의 기한과 교체 상태를 `token`으로 응답해야 한다(SHALL).

#### Scenario: 교체 가능 토큰으로 읽기

- **GIVEN** 기본 정책과 방금 만든 교체 가능 토큰
- **WHEN** 그 토큰으로 `GET /auth/whoami`를 부른다
- **THEN** `token.rotatable`이 참이고 `token.rotation_ends_at`이 계열 첫 발급에서 365일 뒤다

#### Scenario: 보통 토큰으로 읽기

- **GIVEN** 정책 `max_days` 30, `allow_no_expiry` 참
- **WHEN** 보통 토큰으로 부른다
- **THEN** `token.expires_at`이 있고 `token.rotatable`은 거짓이며 `token_policy.max_days`는 30이다

### Requirement: 섞인 판에서는 새 토큰 칸을 받지 않는다

API는 `expires_at`·`scope.fence`·경보 조건 `token_expiring`은 기능 `k8s-integration`을, `rotatable`·설정 `api_tokens`·`POST /auth/tokens/self/rotate`·경보 조건 `token_reuse_detected`는 기능 `api-token-policy`를, `scope`는 기능 `folders`와 담은 권한마다 그 권한이 생긴 기능(`share.use`는 `shared-folders`)을 모르는 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: `api-token-policy`를 모르는 노드

- **GIVEN** 노드 하나가 기능 `api-token-policy`를 알리지 않는다
- **WHEN** admin이 `PATCH /settings`로 `api_tokens`를 바꾸거나 `rotatable: true`로 토큰을 만든다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: `k8s-integration`을 모르는 노드

- **GIVEN** 노드 하나가 기능 `k8s-integration`을 알리지 않는다
- **WHEN** `expires_at`이나 `scope.fence`를 주어 토큰을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 이름만 주면 201이다

#### Scenario: 나중에 생긴 권한을 담은 범위

- **GIVEN** 노드 하나가 기능 `vm-export`를 알리지 않는다
- **WHEN** `scope.privileges`에 `vm.export`를 담아 토큰을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 만료가 다가온 토큰에 경보를 울린다

리더는 조건 `token_expiring` 규칙이 있으면 기한이 있는 토큰 가운데 `days`일(1~365, 기본 30) 안에 끝나는 토큰마다 경보가 울리게 해야 한다(SHALL).

#### Scenario: 열흘 남은 토큰

- **GIVEN** `{"kind": "token_expiring"}` 규칙과 10일 뒤 끝나는 토큰
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 그 토큰(대상 종류 `api_token`)에 경보가 울린다
- **AND** 기한이 없는 토큰은 대상이 아니다

#### Scenario: 울리던 토큰을 지운다

- **GIVEN** `token_expiring` 경보가 울리는 토큰
- **WHEN** 사람이 그 토큰을 지우거나 만료 뒤 정리로 지워진다
- **THEN** 경보가 풀린다

#### Scenario: 기본 규칙이 없다

- **WHEN** 클러스터를 새로 만들고 경보 규칙을 더하지 않는다
- **THEN** `token_expiring` 규칙이 없어 만료가 다가와도 울리지 않는다

### Requirement: 재사용이 드러난 토큰에 경보를 울린다

리더는 조건 `token_reuse_detected` 규칙이 있으면 `rotation.reused_at`이 있는 토큰마다 경보를 울리고, 모든 노드가 기능 `alert-safety`·`rule-builder`·`api-token-policy`를 알면 이 조건의 기본 규칙 `default-token-reuse-detected`(심각도 `critical`)를 한 번만 설치해야 한다(SHALL).

#### Scenario: 재사용 표시가 있는 토큰

- **GIVEN** `reused_at`과 `revoked_at`이 있는 토큰 `leaked`
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 토큰 `leaked`에 경보가 울린다

#### Scenario: 토큰을 지운다

- **WHEN** 사람이 그 토큰을 `DELETE /tokens/{key}`로 지운다
- **THEN** 경보가 풀린다

#### Scenario: 기본 규칙

- **GIVEN** 모든 노드가 세 기능을 안다
- **WHEN** 리더가 기본 규칙을 깐다
- **THEN** `default-token-reuse-detected`가 알림 대상 없이 생긴다
- **AND** 관리자가 지운 기본 규칙은 다시 깔지 않는다

### Requirement: CLI가 만료 꼴을 기한으로 바꾼다

CLI는 `token create`의 `--expires`에 준 `<n>d`·`<n>y`·RFC 3339 시각을 `expires_at`으로, `never`를 `no_expiry`로 바꾸어 보내고, 그 밖의 꼴은 보내지 않고 오류로 끝내야 한다(SHALL).

#### Scenario: `--expires`의 꼴

- **WHEN** `orbivisorctl token create ci --expires 30d`를 돌린다
- **THEN** 지금부터 30일 뒤의 `expires_at`을 보낸다
- **AND** `1y`는 365일, RFC 3339 시각은 그 시각, `never`는 `no_expiry: true`이고, `0d`나 `soon`은 서버에 보내지 않고 오류로 끝난다

### Requirement: CLI가 토큰을 만들고 보이고 지운다

CLI는 `token create`에서 `--scope`의 대상 이름을 id로 풀고 `--rotatable`을 `rotatable: true`로 보내 비밀만 한 줄로 출력하며, `token list`는 범위와 기한을 보이고 `token delete`는 이름이나 id로 받은 토큰을 삭제해야 한다(SHALL).

#### Scenario: 만들기의 출력

- **WHEN** `orbivisorctl token create ci --scope vm.power@/teamA`를 돌린다
- **THEN** 폴더 `/teamA`의 id를 대상으로 한 `scope`를 보내고 표준 출력에는 비밀 한 줄만 있다

#### Scenario: 잘못된 범위

- **WHEN** `--scope`에 `@`가 없거나, `--scope`를 여러 번 주는데 권한 목록이 서로 다르다
- **THEN** 서버에 만들기를 보내지 않고 오류로 끝난다

#### Scenario: 목록

- **WHEN** `orbivisorctl token list`를 돌린다
- **THEN** 열은 NAME, ID, USER, SCOPE, EXPIRES이고 기한 없는 토큰의 EXPIRES는 `never`다

### Requirement: 웹 화면은 정책 안에서 만들고 비밀을 한 번만 보인다

웹 화면 `/settings/tokens`는 만료 고르기를 정책이 허락하는 것만 보이고, 만든 토큰의 비밀은 "완료"를 눌러야만 닫히는 대화상자에서 한 번만 표시해야 한다(SHALL).

#### Scenario: 만료 고르기

- **GIVEN** 기본 정책
- **WHEN** 만들기 카드를 연다
- **THEN** 30일·90일·1년·날짜 직접 고르기가 있고 90일이 골라져 있다
- **AND** `max_days`가 60이면 30일과 날짜만 있고 30일이 골라져 있으며, "없음"은 `allow_no_expiry`가 참일 때만 있다

#### Scenario: 비밀 대화상자

- **WHEN** 토큰을 만든 뒤 Esc를 누르거나 바깥을 누른다
- **THEN** 대화상자가 닫히지 않는다
- **AND** "완료"를 누르면 닫히고 비밀은 화면 어디에도 남지 않는다

#### Scenario: 날짜 직접 고르기

- **WHEN** 만료를 날짜로 고른다
- **THEN** 브라우저 시각으로 그날 23:59:59를 `expires_at`으로 보낸다
- **AND** 날짜가 비었거나 지났거나 `max_days`에 하루를 더한 것보다 멀면 보내지 않고 까닭을 보인다

### Requirement: 웹 목록이 토큰의 상태를 보인다

웹 화면 `/settings/tokens`는 토큰마다 이름·만든 시각·만료·마지막 사용·울타리를 보이고, 주인 열은 `cluster.admin` 권한이 있는 사람에게만 표시해야 한다(SHALL).

#### Scenario: 기한 없는 토큰과 울타리 토큰

- **GIVEN** 기한이 없고 쓴 적이 없는 토큰과, 울타리 `k8s.orbivisor.io/cluster=prod`인 토큰
- **WHEN** 목록을 연다
- **THEN** 앞의 토큰에는 "기한 없음" 칩과 "아직 안 씀"이, 뒤의 토큰에는 `k8s.orbivisor.io/cluster=prod`가 보인다

#### Scenario: 자동 교체 토큰의 칩

- **WHEN** 목록에 `rotation`이 있는 토큰이 있다
- **THEN** 만료 열에 폐기되었으면 "폐기됨(재사용 감지)", 교체되었으면 "교체됨", 둘 다 아니면 "자동 교체" 칩이 붙는다

#### Scenario: 주인 열

- **WHEN** `viewer`가 목록을 연다
- **THEN** 주인 열이 없고 사용자 목록도 읽지 않는다

#### Scenario: 지우기

- **WHEN** 토큰의 메뉴에서 삭제를 고른다
- **THEN** 확인 대화상자에서 다시 누른 뒤에만 `DELETE /tokens/{key}`를 보낸다

### Requirement: 웹에서 토큰 정책을 바꾼다

웹 화면 `/settings/security`의 API 토큰 카드는 최대 기한이 1~3650일이고 자동 교체 최대 기간이 0~3650일일 때만 세 값을 함께 `PATCH /settings`의 `api_tokens`로 저장해야 한다(SHALL).

#### Scenario: 한 값만 고친다

- **GIVEN** 기본 정책
- **WHEN** 최대 기한만 30으로 고쳐 저장한다
- **THEN** `max_days` 30, `allow_no_expiry` 거짓, `rotation_max_days` 365를 함께 보낸다

#### Scenario: 범위 밖 값

- **WHEN** 최대 기한에 0을 넣는다
- **THEN** 칸에 오류가 보이고 저장되지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 토큰 비밀은 한 번만 보이고 해시만 남는다 | `crates/orbivisor-api/src/auth.rs::new_token`, `crates/orbivisor-api/src/auth.rs::authenticate`, `crates/orbivisor-api/src/users.rs::TokenView`, `crates/orbivisor-api/src/watch.rs::WATCHABLE`, `crates/orbivisor-types/src/resource.rs::history_tracked` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access`, `crates/orbivisor-api/tests/auth.rs::token_with_wrong_secret_is_rejected` | 시험 |
| 토큰은 주인과 관리자만 다룬다 | `crates/orbivisor-api/src/users.rs::may_manage`, `crates/orbivisor-api/src/users.rs::list_tokens`, `crates/orbivisor-api/src/users.rs::delete_token`, `crates/orbivisor-api/src/users.rs::create_token` | `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access` | 시험 |
| 토큰 이름은 클러스터에서 하나뿐이다 | `crates/orbivisor-api/src/resources.rs::check_name`, `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping` | — | 코드 |
| 사용자마다 토큰은 100개까지다 | `crates/orbivisor-types/src/authz.rs::MAX_USER_TOKENS`, `crates/orbivisor-api/src/users.rs::create_token`, `crates/orbivisor-api/src/token_rotation.rs::rotate_token` | `crates/orbivisor-api/tests/permissions.rs::token_cap_task_requester_and_console_revocation` | 시험 |
| 토큰은 주인의 지금 상태를 따른다 | `crates/orbivisor-api/src/auth.rs::principal_for`, `crates/orbivisor-api/src/auth.rs::realm_exists`, `crates/orbivisor-api/src/users.rs::delete_user`, `crates/orbivisor-api/src/users.rs::update_user` `crates/orbivisor-types/src/auth.rs::active` `crates/orbivisor-api/src/users.rs::remove_user` | `crates/orbivisor-api/tests/ldap_login.rs::a_changed_role_ends_other_sessions_and_tokens_follow_it`, `crates/orbivisor-api/tests/ldap_login.rs::external_users_use_api_tokens_until_their_realm_is_deleted`, `crates/orbivisor-api/tests/auth.rs::users_manage_their_own_tokens_and_deleted_users_lose_access`, `crates/orbivisor-api/tests/health.rs::min_revision_covers_credentials_made_on_another_node` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` | 시험 |
| 범위 토큰의 권한은 주인 권한과 범위의 교집합이다 | `crates/orbivisor-api/src/authz/index.rs::build`, `crates/orbivisor-api/src/authz/index.rs::get`, `crates/orbivisor-api/src/authz/mod.rs::index` | `crates/orbivisor-api/tests/permissions.rs::my_permissions_and_scoped_tokens`, `crates/orbivisor-api/src/authz/tests.rs::scoped_index_matches_reference` | 시험 |
| 범위와 울타리는 만들 때 검증한다 | `crates/orbivisor-types/src/authz.rs::TokenScope::validate`, `crates/orbivisor-types/src/authz.rs::GrantTarget::validate`, `crates/orbivisor-types/src/authz.rs::MAX_FENCE_LABELS`, `crates/orbivisor-types/src/folder.rs::FolderKind::of` | `crates/orbivisor-types/src/authz.rs::token_scope_validation`, `crates/orbivisor-api/tests/permissions.rs::my_permissions_and_scoped_tokens` | 시험 |
| 범위 토큰은 토큰을 만들지 못한다 | `crates/orbivisor-api/src/users.rs::create_token` | `crates/orbivisor-api/tests/permissions.rs::my_permissions_and_scoped_tokens` | 시험 |
| 울타리 토큰은 울타리 안에서만 쓴다 | `crates/orbivisor-api/src/fence.rs::label_new`, `crates/orbivisor-api/src/fence.rs::require_inside`, `crates/orbivisor-api/src/fence.rs::require_kept`, `crates/orbivisor-api/src/fence.rs::require_volumes`, `crates/orbivisor-api/src/fence.rs::SOURCE_ROUTES`, `crates/orbivisor-api/src/volumes.rs::create_volume`, `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot`, `crates/orbivisor-api/src/snapshots.rs::with_k8s_fields`, `crates/orbivisor-api/src/flow_watches.rs::require_fenced_scope` `crates/orbivisor-api/src/shares.rs::check_vm` | `crates/orbivisor-api/tests/k8s_fence.rs::a_fenced_token_writes_only_inside_its_fence`, `crates/orbivisor-api/src/fence.rs::fence_decisions` `crates/orbivisor-api/tests/shares.rs::a_fenced_token_attaches_only_folders_inside_its_fence` | 시험 |
| 울타리 토큰의 쓰기 경로는 정해져 있다 | `crates/orbivisor-api/src/fence.rs::FENCED_WRITES`, `crates/orbivisor-api/src/fence.rs::check_route`, `crates/orbivisor-api/src/authz_routes.rs::layer` | `crates/orbivisor-api/tests/k8s_fence.rs::a_fenced_token_writes_only_inside_its_fence`, `crates/orbivisor-api/src/fence.rs::fenced_writes_are_routes` | 시험 |
| 기한을 주지 않은 새 토큰은 90일이다 | `crates/orbivisor-api/src/users.rs::token_expiry`, `crates/orbivisor-types/src/settings.rs::default_days`, `crates/orbivisor-types/src/settings.rs::DEFAULT_TOKEN_DAYS` | `crates/orbivisor-api/tests/token_policy.rs::the_policy_shapes_new_tokens` | 시험 |
| 새 토큰의 기한은 정책을 지켜야 한다 | `crates/orbivisor-api/src/users.rs::token_expiry` | `crates/orbivisor-api/tests/token_policy.rs::the_policy_shapes_new_tokens`, `crates/orbivisor-api/tests/k8s_fence.rs::expired_tokens_are_refused_and_use_is_recorded` | 시험 |
| 토큰 정책은 클러스터 설정이다 | `crates/orbivisor-types/src/settings.rs::ApiTokenPolicy`, `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/token_policy.rs::the_policy_shapes_new_tokens` | 시험 |
| 기한이 지난 토큰은 거절한다 | `crates/orbivisor-api/src/auth.rs::authenticate`, `crates/orbivisor-types/src/auth.rs::expired`, `crates/orbivisor-types/src/auth.rs::past_grace` | `crates/orbivisor-api/tests/k8s_fence.rs::expired_tokens_are_refused_and_use_is_recorded` | 시험 |
| 리더가 만료된 토큰을 지운다 | `crates/orbivisor-api/src/janitor.rs::expired_tokens`, `crates/orbivisor-types/src/auth.rs::REUSE_KEEP_SECS` | `crates/orbivisor-api/src/janitor.rs::expired_tokens_go` | 시험 |
| 마지막 사용 시각을 적는다 | `crates/orbivisor-api/src/auth.rs::touch_token`, `crates/orbivisor-api/src/auth.rs::touch_due` | `crates/orbivisor-api/tests/k8s_fence.rs::expired_tokens_are_refused_and_use_is_recorded` | 시험 |
| 교체는 같은 범위의 새 토큰을 준다 | `crates/orbivisor-api/src/token_rotation.rs::rotate_token`, `crates/orbivisor-types/src/auth.rs::rotation_name`, `crates/orbivisor-types/src/auth.rs::ends_at` | `crates/orbivisor-api/tests/token_policy.rs::rotation_keeps_the_scope_and_refuses_what_it_must`, `crates/orbivisor-api/tests/token_policy.rs::rotation_does_not_lengthen_a_short_token`, `crates/orbivisor-types/src/auth.rs::token_rotation_rules`, `crates/orbivisor-api/src/token_rotation.rs::stamps_are_utc_minutes` | 시험 |
| 교체할 수 없는 요청은 거절한다 | `crates/orbivisor-api/src/token_rotation.rs::rotate_token`, `crates/orbivisor-api/src/token_rotation.rs::mark_rotated`, `crates/orbivisor-api/src/token_rotation.rs::family_revoked` | `crates/orbivisor-api/tests/token_policy.rs::rotation_keeps_the_scope_and_refuses_what_it_must` | 시험 |
| 교체된 토큰의 재사용은 계열을 폐기한다 | `crates/orbivisor-api/src/auth.rs::authenticate`, `crates/orbivisor-api/src/token_rotation.rs::revoke_family`, `crates/orbivisor-api/src/janitor.rs::expired_tokens`, `crates/orbivisor-types/src/auth.rs::past_grace`, `crates/orbivisor-types/src/auth.rs::ROTATION_GRACE_SECS` | `crates/orbivisor-api/tests/token_policy.rs::reuse_after_the_grace_revokes_the_family`, `crates/orbivisor-types/src/auth.rs::token_rotation_rules` | 시험 |
| 교체와 정책 변경을 감사 로그에 남긴다 | `crates/orbivisor-api/src/token_rotation.rs::rotate_token`, `crates/orbivisor-api/src/settings.rs::patch_settings` | — | 코드 |
| 토큰은 자기 기한과 정책을 읽을 수 있다 | `crates/orbivisor-api/src/users.rs::whoami`, `crates/orbivisor-api/src/users.rs::WhoAmIToken` | `crates/orbivisor-api/tests/token_policy.rs::the_policy_shapes_new_tokens`, `crates/orbivisor-api/tests/token_policy.rs::rotation_keeps_the_scope_and_refuses_what_it_must` | 시험 |
| 섞인 판에서는 새 토큰 칸을 받지 않는다 | `crates/orbivisor-api/src/cluster.rs::require_feature`, `crates/orbivisor-types/src/node.rs::API_TOKEN_POLICY`, `crates/orbivisor-types/src/node.rs::K8S_INTEGRATION`, `crates/orbivisor-types/src/node.rs::FOLDERS`, `crates/orbivisor-api/src/users.rs::create_token`, `crates/orbivisor-api/src/permissions.rs::check_privilege_features`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/token_policy.rs::the_policy_shapes_new_tokens`, `crates/orbivisor-api/tests/k8s_fence.rs::mixed_version_clusters_refuse_k8s_fields` | 시험 |
| 만료가 다가온 토큰에 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::token_findings`, `crates/orbivisor-types/src/alert.rs::TokenExpiring`, `crates/orbivisor-types/src/alert.rs::default_safety_rules` | — | 코드 |
| 재사용이 드러난 토큰에 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::reuse_findings`, `crates/orbivisor-api/src/alerts/engine.rs::install_defaults`, `crates/orbivisor-types/src/alert.rs::default_safety_rules` | `crates/orbivisor-api/tests/alerts.rs::remote_tokens_and_reuse_raise_alerts`, `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety`, `crates/orbivisor-types/src/alert.rs::token_policy_conditions` | 시험 |
| CLI가 만료 꼴을 기한으로 바꾼다 | `crates/orbivisorctl/src/cli.rs::token_expiry` | `crates/orbivisorctl/src/cli.rs::token_expiry_forms` | 시험 |
| CLI가 토큰을 만들고 보이고 지운다 | `crates/orbivisorctl/src/cli.rs::TokenCmd`, `crates/orbivisorctl/src/access.rs::token_scope`, `crates/orbivisorctl/src/access.rs::scope_cell` | — | 코드 |
| 웹 화면은 정책 안에서 만들고 비밀을 한 번만 보인다 | `web/src/accounts/TokensPage.tsx::SecretDialog`, `web/src/accounts/expiry.tsx::expiryChoices`, `web/src/accounts/expiry.tsx::expiryProblem`, `web/src/accounts/create/token.tsx::QuickToken` | `web/src/accounts/TokensPage.test.tsx`, `web/src/accounts/expiry.test.ts` | 시험 |
| 웹 목록이 토큰의 상태를 보인다 | `web/src/accounts/TokensPage.tsx::TokensPage`, `web/src/accounts/TokensPage.tsx::fenceText` | `web/src/accounts/TokensPage.test.tsx` | 시험 |
| 웹에서 토큰 정책을 바꾼다 | `web/src/accounts/TokenPolicyCard.tsx::TokenPolicyCard`, `web/src/accounts/TokenPolicyCard.tsx::validDays` | — | 코드 |

## 확인 메모

- **계보**:
  - 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`에서 비활성화와 재활성화 뒤 토큰의 사용 여부를 다룬다.
  - 계획 62(`docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` §6.6): 범위 토큰, 범위 토큰의 토큰 만들기 금지, 사용자마다 100개 상한.
  - 계획 88(`docs/superpowers/specs/2026-12-05-kubernetes-design.md` §7.5, 계획 문서의 88-4 기록): `expires_at`, `last_used_at`, 울타리, `user`로 남의 토큰 만들기, `token_expiring`, 기능 `k8s-integration`.
  - 계획 122(`docs/superpowers/specs/2026-12-17-plan122-remote-token-design.md`, `docs/superpowers/plans/2026-12-17-plan122-remote-token.md`): 정책과 기본 90일, 자동 교체, 재사용 감지, `token_reuse_detected`, 기능 `api-token-policy`. 계획의 보안 검토(M1~M4)가 설계를 고쳤다: 교체도 토큰 수 상한을 보고, `whoami`가 `rotated`를 알린다.
- **기본값 정리**: 90일은 기한을 주지 않은 새 토큰의 기한(`DEFAULT_TOKEN_DAYS`)이고, 365일·거짓·365일은 정책 `max_days`·`allow_no_expiry`·`rotation_max_days`의 기본값이다. 계약 목록과 `docs/index.md`는 서로 다른 값을 말한 것이라 어긋나지 않는다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` "만료 정책과 자동 교체" — 세션으로 교체하면 403 `token_not_rotatable` — 코드는 400 `token_required`(403은 보통 토큰만).
  - `docs/guide/folders.md` 같은 절(과 `rotate_token`의 주석) — 교체는 울타리까지 복사한다 — 교체 경로가 `FENCED_WRITES`에 없어 울타리 토큰은 교체 전에 403 `fence_violation`이다(남은 의문).
  - `docs/guide/folders.md` 같은 절 — 폐기·재사용 표시는 30일 남는다 — 30일 보존은 `reused_at`이 있는 토큰에만 걸린다. 폐기만 된 토큰은 기한이 지나면 지운다. 재사용 표시가 있어도 기한이 30일보다 멀면 기한까지 남는다.
  - `docs/guide/folders.md` 같은 절 — 자동 교체 토큰은 admin이 원격 연결용으로 만들 때 고른다. 설계 122 §6 — 웹 만들기 카드에 "원격 연결용(자동 교체)" 칩 — 웹 카드에는 그 칸이 없고(CLI `--rotatable`과 API만), 서버는 admin인지 보지 않아 누구나 `rotatable` 토큰을 만든다.
  - `docs/guide/folders.md` "API 토큰의 범위" — 울타리 토큰의 쓰기 경로 목록 — 코드는 여기에 더해 `/vm-checks`, `/flow-watches`, `/flow-suggestions`(돌려 보기까지)도 연다.
  - `docs/guide/folders.md`와 `docs/guide/access.md` — `token_expiring`이 만료가 다가오는 토큰을 알린다 — 기본 규칙이 없어 규칙을 만들어야 울린다.
  - `docs/guide/folders.md` "만료 정책과 자동 교체" — 클러스터는 처음 발급 때 묶는다 — 발급 때 `bound_cluster`를 주지 않았으면 첫 교체 때 묶는다. CLI에는 `bound_cluster`를 주는 인자가 없다.
  - `docs/guide/folders.md` "API" 표 — `POST /tokens {name, scope?}` — 코드는 `expires_at`, `no_expiry`, `rotatable`, `bound_cluster`, `user`도 받고, 표에 없는 `POST /auth/tokens/self/rotate`가 있다.
  - `docs/guide/kubernetes.md` 자격 꾸러미 — 만료 30일 앞에 `token_expiring`이 울린다 — 기본 규칙이 없어 규칙을 만들어야 울린다.
  - `docs/guide/web-ui.md` 내 API 토큰 — 누구나 자기 것을 다룬다 — 화면은 그렇지만 만들기 메뉴의 "API 토큰"은 `api-token` 쓰기 권한(`cluster.admin`)이 있어야 보인다(`web/src/composer/catalog.ts::CATALOG`).
  - 쿠버네티스 설계 §7.5 — 토큰 이름은 사용자 안에서 하나 — 코드는 클러스터에서 하나다.
  - 쿠버네티스 설계 §7.5·§13 — 감사 줄에 토큰 이름을 적는다 — 감사 줄(`AuditEntry`)에는 토큰으로 왔다는 것만 남고, 이름은 설정 이력의 주체에만 적힌다(`crates/orbivisor-api/src/audit.rs::note_token_name`).
  - 설계 122 §1 — 정책 설정의 섞인 판 오류는 409 `feature_unavailable` — 코드는 409 `cluster_upgrading`.
  - 설계 122 §3.1 — 교체에는 토큰 수 상한을 걸지 않는다 — 코드는 건다(409 `too_many_tokens`, 계획의 보안 검토 M3이 바꿈).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 토큰 범위에 `share.use`를 넣을 때의 기능 검사는 `crates/orbivisor-api/src/permissions.rs::check_privilege_features`로 확인했다.
  - 자격과 주인: 머리글과 쿠키가 함께 있다, 변경 구독, 다른 사용자의 토큰 만들기, 범위 토큰으로 토큰 다루기. 관리자가 모든 토큰을 보는 것, 이름으로 지우는 것, 사용자를 지울 때 토큰 기록도 지워지는 것도 시험이 단언하지 않는다.
  - 범위와 울타리: 울타리 레이블 다섯 개(울타리의 개수·길이 검증 전체), 대상이 될 수 없는 종류, 볼륨의 출처와 스냅샷의 대상, 울타리 밖 원본의 복제, 흐름 관측의 범위, 권한이 먼저 막는 쓰기.
  - 기한과 정책: 클러스터 ID의 꼴, 정책의 빠진 칸, 이미 있는 토큰, 폐기되고 기한도 지난 토큰, 재사용 표시가 있는 토큰의 30일 보존.
  - 교체: 상한에서 교체, 처음 교체 때 묶임, 세션의 교체, `cluster_id`의 꼴, 동시 교체, 교체하는 사이 마지막 사용만 바뀐다, 교체하는 사이 계열이 폐기된다, 기록이 지워진 옛 토큰.
  - 섞인 판: `scope`의 기능 `folders`, 나중에 생긴 권한을 담은 범위, 교체 경로의 409, 경보 조건 둘의 409.
  - 경보와 웹: 토큰을 지우면 재사용 경보가 풀림, 자동 교체 토큰의 칩.
- **다루지 않는 것**(맡은 capability):
  - IdP 전용 SCIM 토큰 관리는 `scim-tokens`, 계정 동기화는 `scim-provisioning`에서 다룬다.
  - 원격 클러스터 쪽(`POST /remotes/token`, 리더의 원격 토큰 자동 교체, 경보 `remote_token_expiring`) — `remotes`.
  - 보안 점검 `api-token-expiry` — `security-baseline`.
  - `orbivisorctl login`이 만드는 `oplctl-` 토큰, `login --token-file` — `login-sessions`, 비밀번호를 바꿀 때 끝나는 세션 — `users`.
  - 범위 토큰은 2단계 인증을 바꾸지 못함, 둘째 단계를 마치지 않은 세션은 토큰을 만들지 못함 — `two-factor`.
  - 울타리를 쓰는 `k8s credentials` — `kubernetes`. AI 도우미가 토큰의 쓸모를 다시 보는 것 — `ai-chat`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음~중간): 토큰을 지우거나 토큰이 만료·폐기돼도 그 토큰으로 이미 연 콘솔과 `/watch`가 곧바로 닫히지 않는다. 권한 색인의 캐시는 세대로만 버려지는데 토큰 변경은 세대를 올리지 않고, 콘솔의 살아 있음 확인은 쿠키 세션만 본다. 권한을 잃은 콘솔은 2초 안에 닫힌다는 안내서의 뜻과 어긋난다(`crates/orbivisor-api/src/authz/mod.rs::bumps`, `crates/orbivisor-api/src/console.rs::revoked`, `crates/orbivisor-api/src/watch.rs::still_valid`).
  - 결함 의심(중간): 울타리가 있는 `rotatable` 토큰은 만들 수 있지만 교체 경로가 `FENCED_WRITES`에 없어 교체하면 403 `fence_violation`이다. 설계 122와 안내서는 교체가 울타리까지 복사한다고 한다(`crates/orbivisor-api/src/fence.rs::FENCED_WRITES`).
  - 결함 의심(중간): 경보 조건 트리 안에 넣은 `token_expiring`은 `k8s-integration` 확인을 지나친다. `is_k8s`만 트리의 잎을 보지 않고 `is_token_policy`는 본다(`crates/orbivisor-types/src/alert.rs::is_k8s`, `crates/orbivisor-api/src/alerts/mod.rs::check_rule`).
  - 결함 의심(중간): `POST /tokens`의 `user`는 사용자를 찾은 뒤 권한을 본다. 권한 없는 사용자에게 없는 사용자는 404, 있는 사용자는 403으로 갈려 사용자가 있는지 드러난다. 사용자 고치기는 이것을 막는다(`crates/orbivisor-api/src/users.rs::create_token`, `crates/orbivisor-api/src/users.rs::update_user`).
  - 결함 의심(낮음~중간): 이미 교체되었거나 폐기된 토큰에도 `token_expiring`이 울린다. 교체가 잘 된 뒤에도 옛 토큰을 갈라는 경보가 남는다(`crates/orbivisor-api/src/alerts/engine.rs::token_findings`).
  - 결함 의심(높음, 대장 `Q-776`): 범위가 공용 자원에 닿지 않는 토큰도 주인이 공간 구성원이면 공용 자원의 일부를 쓴다. 위의 "범위 토큰의 권한은 주인 권한과 범위의 교집합이다"와 어긋난다. 자세한 것은 `effective-permissions`에 있다(`crates/orbivisor-api/src/authz/index.rs::is_member`).
  - 결함 의심(높음, 대장 `Q-803`): 리더가 종류 폴더를 공간으로 합쳐 지워도 토큰의 범위는 따라가지 않는다. 자세한 것은 `folder-spaces`에 있다(`crates/orbivisor-api/src/spaces.rs::next_step`).
  - 의문: 웹 만들기 메뉴의 "API 토큰"이 `cluster.admin`에게만 보이는 것이 의도인지 알 수 없다(토큰 화면의 만들기 단추는 누구에게나 있다).
  - 의문: 울타리 토큰도 `GET /vms/{key}/console`은 울타리를 보지 않고 범위만 따른다. 콘솔은 `GET`이지만 VM에 입력을 보낸다.
  - 의문: 교체 응답을 받지 못한 클라이언트가 같은 토큰으로 다시 교체하면 계열이 폐기된다(설계 122 §3.2는 저장에 실패한 경우의 폐기를 의도한 동작이라고 적는다).
