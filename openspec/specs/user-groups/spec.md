# user-groups

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 193, 201 · 안내서 `docs/guide/folders.md#그룹과-외부-그룹`

## Purpose

로컬 그룹은 권한을 한 번에 줄 사용자의 묶음이다. 클러스터 관리자가 로컬·외부 사용자를 구성원으로 넣거나 인증 영역의 디렉터리
그룹(LDAP 그룹 DN, OIDC·SAML 그룹 값, SCIM 그룹 이름이나 외부 id)을 이어 두면, grant는 외부 그룹 이름 대신 늘 이 그룹을 가리킨다. 디렉터리의 그룹 이름이 바뀌어도 고칠 곳은
그룹 하나다.

## Requirements

### Requirement: 그룹은 클러스터 관리자만 보고 바꾼다

API는 `GET /groups`, `POST /groups`, `GET /groups/{key}`, `PUT /groups/{key}`, `DELETE /groups/{key}` 모두에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 그룹의 구성원이 목록을 부른다

- **GIVEN** 전역 역할이 `none`인 사용자 alice가 그룹 `team-a`의 구성원이다
- **WHEN** alice가 `GET /groups`를 부른다
- **THEN** 자기가 든 그룹이 있어도 403이다

#### Scenario: 관리자가 하나를 찾는다

- **WHEN** 관리자가 그룹의 이름이나 id로 `GET /groups/{key}`를 부른다
- **THEN** 200이고 `id`, `name`, `revision`, `spec`이 있다
- **AND** 없는 이름이나 id면 404 `not_found`다

### Requirement: 모든 노드가 `folders`를 알릴 때만 만들고 바꾼다

API는 기능 `folders`를 알리지 않은 노드가 하나라도 있으면 그룹 만들기와 바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만든다

- **GIVEN** `folders`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `{"name": "g", "spec": {}}`로 `POST /groups`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 섞인 판에서 바꾸고 지운다

- **GIVEN** 같은 클러스터에 grant가 가리키지 않는 그룹이 있다
- **WHEN** 관리자가 그 그룹을 바꾸고, 이어서 지운다
- **THEN** 바꾸기는 409 `cluster_upgrading`이다
- **AND** 지우기는 이 기능을 보지 않아 204다

### Requirement: 그룹 이름은 리소스 이름 꼴이고 겹치지 않으며 바뀌지 않는다

API는 그룹 이름이 1~63자의 영문 소문자·숫자·`-`(처음과 끝은 `-`가 아님)가 아니거나 UUID 모양이면 400 `invalid_request`로, 이미 있는 그룹의 이름이면
409 `name_taken`으로 만들기를 거절해야 한다(SHALL).

#### Scenario: 만든다

- **WHEN** 관리자가 `{"name": "team-a", "spec": {"members": []}}`로 `POST /groups`를 부른다
- **THEN** 201이고 답은 새 그룹이며 감사 로그의 설명은 `group create team-a`다

#### Scenario: 받지 않는 이름

- **WHEN** 이름을 `Team-A`나 UUID 문자열로 만든다
- **THEN** 400 `invalid_request`다

#### Scenario: 같은 이름

- **GIVEN** 그룹 `team-a`가 있다
- **WHEN** 이름 `team-a`로 다시 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 이름을 바꾸려 한다

- **WHEN** `PUT /groups/team-a`의 본문에 `name`을 넣는다
- **THEN** 바꾸기 본문에는 `labels`와 `spec`만 있으므로 400 `invalid_request`다

### Requirement: 빠진 칸은 비우고 모르는 칸과 긴 설명은 거절한다

API는 그룹 스펙에서 빠진 `members`, `external`, `description`을 빈 값으로 채우고, 그 밖의 칸이 있거나 `description`이 256자를 넘으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 빈 스펙

- **WHEN** `{"name": "empty", "spec": {}}`로 만든다
- **THEN** 201이고 `members`는 빈 배열이며, 빈 `external`과 `description`은 답에 나오지 않는다

#### Scenario: 받지 않는 스펙

- **WHEN** 스펙에 `owner` 칸을 넣거나 257자의 `description`을 준다
- **THEN** 둘 다 400 `invalid_request`다

### Requirement: 외부 그룹 연결은 영역 이름과 1~1024바이트의 그룹 값이다

API는 `external`의 항목마다 `realm`이 리소스 이름 꼴이 아니거나 `group`이 앞뒤 공백을 뗀 뒤 비었거나 1,024바이트를 넘으면 그 그룹의 만들기와 바꾸기를 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 받는 연결

- **WHEN** `external`에 `{"realm": "corp", "group": "cn=team-a,dc=corp"}`를 준다
- **THEN** 받아들이고, 준 값을 그대로 저장한다

#### Scenario: 받지 않는 연결

- **WHEN** 영역이 `Corp`이거나, 그룹 값이 공백뿐이거나, 그룹 값이 1,025바이트다
- **THEN** 셋 다 `external group needs a realm and a group name of 1-1024 characters`로 거절한다

### Requirement: 구성원은 있는 사용자만 새로 넣는다

API는 `members`에 없는 사용자의 id를 새로 넣는 만들기와 바꾸기를 400 `invalid_request`로 거절하고, 바꾸기 전부터 들어 있던 지운 사용자의 id는 오류 없이 빼고
저장해야 한다(SHALL).

#### Scenario: 없는 사용자를 새로 넣는다

- **GIVEN** 그룹 `team-a`의 구성원은 alice뿐이다
- **WHEN** `members`에 alice의 id와 아무 사용자의 것도 아닌 id를 주어 `PUT /groups/team-a`를 부른다
- **THEN** 400이고 문구는 `user <id> not found`다

#### Scenario: 읽은 목록을 그대로 되보낸다

- **GIVEN** 그룹 `team-a`의 `members`에 alice와 이미 지운 사용자의 id가 남아 있다
- **WHEN** `GET /groups/team-a`로 받은 `members`를 그대로 넣어 `PUT`한다
- **THEN** 200이고 답의 `members`에는 alice의 id만 있다

### Requirement: 바꾸기는 레이블과 스펙을 통째로 바꾸고 준 리비전을 지킨다

API는 `PUT /groups/{key}`에서 그룹의 레이블과 스펙 전체를 본문의 값으로 바꾸되, `If-Match`가 있고 그룹의 지금 리비전과 다르면 412 `revision_mismatch`로 거절해야
한다(SHALL).

#### Scenario: 본문에 없는 것

- **GIVEN** 그룹에 레이블 `team=a`와 `external` 항목 하나가 있다
- **WHEN** 본문을 `{"spec": {"members": []}}`로 하여 `PUT`한다
- **THEN** 200이고 레이블과 `external`은 비며, 감사 로그의 설명은 `group set <이름>`이다

#### Scenario: 레이블을 주고 비운다

- **WHEN** `{"name": "ops", "labels": {"team": "a"}, "spec": {}}`로 만들고, 이어서 본문 `{"labels": null, "spec": {}}`로 `PUT`한다
- **THEN** 만든 그룹의 레이블은 `team=a`다
- **AND** `PUT`은 400이 아니라 200이고 레이블이 빈다

#### Scenario: 읽은 뒤 다른 사람이 바꿨다

- **GIVEN** 리비전 7에서 읽은 그룹을 다른 관리자가 먼저 바꿨다
- **WHEN** `If-Match: 7`로 `PUT`한다
- **THEN** 412 `revision_mismatch`이고 그룹은 그대로다
- **AND** 같은 `If-Match`로 `DELETE`를 불러도 412다

#### Scenario: `If-Match`가 없거나 숫자가 아니다

- **WHEN** `If-Match` 없이 `PUT`하고, 이어서 `If-Match: abc`로 `PUT`한다
- **THEN** 앞의 요청은 리비전을 보지 않고 바꾼다
- **AND** 뒤의 요청은 400 `invalid_request`다

### Requirement: grant가 가리키는 그룹은 지울 수 없다

API는 그룹을 주체로 한 grant가 하나라도 있으면 `DELETE /groups/{key}`를 409 `group_in_use`로 거절해야 한다(SHALL).

#### Scenario: grant가 남아 있다

- **GIVEN** 그룹 `team-a`에 준 grant가 3개다
- **WHEN** 관리자가 `DELETE /groups/team-a`를 부른다
- **THEN** 409 `group_in_use`이고 문구는 `group "team-a" has 3 grant(s); remove them first`다

#### Scenario: grant를 모두 뺐다

- **WHEN** 그 grant를 모두 뺀 뒤 다시 지운다
- **THEN** 구성원이 있어도 204이고 감사 로그의 설명은 `group delete team-a`다

### Requirement: 그룹에 남은 지운 사용자는 자원을 지운 직후와 60초마다 뺀다

API는 사용자·폴더·VM·네트워크·스토리지 풀·라우터·유동 IP·부하 분산기·네트워크 옮기기를 지운 직후에, 리더는 60초마다, 모든 그룹의 `members`에 남은 없는 사용자의 id를 읽은
리비전 위에서 빼야 한다(SHALL).

#### Scenario: 사용자를 지울 때 빼지 못했다

- **GIVEN** 사용자 bob을 지운 요청이 그룹 `team-a`를 고치는 사이 다른 관리자가 그 그룹을 바꿔, bob의 id가 `members`에 남았다
- **WHEN** 리더의 다음 정리가 돈다
- **THEN** `members`에서 bob의 id만 빠지고 나머지 구성원·외부 그룹·레이블은 그대로다

#### Scenario: 그룹과 관계없는 VM을 지운다

- **GIVEN** 앞서 지운 사용자의 id가 그룹 `team-a`의 `members`에 남아 있다
- **WHEN** 다른 사용자가 VM 하나를 지워 204를 받는다
- **THEN** 리더의 정리를 기다리지 않고 `team-a`의 `members`에서 그 id가 빠져 있다
- **AND** 그룹의 리비전이 올라, 그 앞에 읽은 리비전을 `If-Match`로 준 `PUT /groups/team-a`는 412다

#### Scenario: 정리하는 사이 그룹이 바뀌었다

- **WHEN** 정리가 그룹을 읽은 뒤 저장하기 전에 다른 관리자가 그 그룹을 바꾼다
- **THEN** 관리자가 바꾼 값을 덮지 않고, 남은 id는 다음 정리에서 뺀다

### Requirement: 외부 사용자는 같은 영역에 이은 디렉터리 그룹으로 든다

API는 활성 사용자의 id가 그룹의 `members`에 있거나, 사용자의 영역과 `realm`이 같은 `external` 항목 가운데 `group`이 사용자의 `external_groups` 값 하나와 앞뒤 공백과 ASCII
대소문자를 무시하고 같으면 그 사용자를 그룹의 구성원으로 보아야 한다(SHALL).

#### Scenario: 대소문자와 공백만 다르다

- **GIVEN** `dave@corp`의 `external_groups`가 `CN=Team-A,DC=x`이고 그룹 `team-a`는 `/teamA`의 `operator` grant를 받았다
- **WHEN** `team-a`의 `external`에 `{"realm": "corp", "group": " cn=team-a,dc=x "}`를 넣는다
- **THEN** `/teamA`의 VM에서 `dave@corp`의 유효 권한에 `vm.power`가 있다
- **AND** 그룹이 grant를 받지 않은 폴더의 VM에서는 유효 권한이 비어 있다

#### Scenario: 다른 영역의 같은 값

- **GIVEN** 영역 `other`의 사용자가 같은 그룹 값을 가졌다
- **WHEN** 그룹은 영역 `corp`의 그 값만 이었다
- **THEN** 그 사용자는 구성원이 아니다

#### Scenario: DN을 띄어 쓴 방식이 다르다

- **WHEN** 사용자의 값은 `cn=ops, dc=x`이고 이은 값은 `cn=ops,dc=x`다
- **THEN** DN을 정규화하지 않으므로 구성원이 아니다

#### Scenario: 로컬 사용자

- **WHEN** 영역이 없는 로컬 사용자의 권한을 본다
- **THEN** `external`은 보지 않고 `members`에 있을 때만 구성원이다

#### Scenario: SCIM 그룹 외부 id를 연결한다

- **GIVEN** 로컬 그룹의 `external`이 영역 `corp`와 그룹 값 `id-ops`를 가리킨다
- **WHEN** 이 영역의 활성 사용자를 `displayName=Ops`, `externalId=ID-OPS`인 SCIM 그룹에 넣고 변경을 적용한다
- **THEN** `external_groups`에 두 값이 함께 들어가 다시 로그인하지 않아도 로컬 그룹의 grant가 적용된다
- **AND** IdP에서 사용자를 비활성화하면 권한 색인에서 빠져 이 grant를 쓸 수 없다

#### Scenario: 디렉터리에서만 바뀌었다

- **GIVEN** LDAP 사용자 `dave@corp`가 이은 디렉터리 그룹으로 `team-a`에 들어 있다
- **WHEN** 디렉터리에서 dave를 그 그룹에서 뺐지만 dave가 다시 로그인하지 않았다
- **THEN** 저장된 `external_groups`로 판단하므로 여전히 `team-a`의 구성원이다

#### Scenario: 영역을 지우고 같은 이름으로 다시 만든다

- **GIVEN** `dave@corp`가 이은 디렉터리 그룹으로 `team-a`에 들어 있고 API 토큰이 있다
- **WHEN** 관리자가 영역 `corp`를 지우고, 나중에 같은 이름의 영역을 만든다
- **THEN** 영역이 없는 동안 dave의 토큰은 401이지만 `team-a`의 `external`은 그대로 남는다
- **AND** 다시 만든 뒤에는 dave가 로그인하지 않아도 저장된 값으로 `team-a`의 구성원이다

### Requirement: 구성원이 바뀌면 다시 로그인하지 않아도 반영된다

API는 그룹이나 사용자의 변경이 자기 노드에 적용되면 그 뒤의 권한 확인부터 새 구성원으로 판단해야 한다(SHALL).

#### Scenario: 이미 로그인한 적이 있는 사용자의 그룹을 잇는다

- **GIVEN** `dave@corp`가 앞서 로그인해 `external_groups`가 저장되어 있고 아직 어느 그룹에도 들지 않았다
- **WHEN** 관리자가 그 값을 그룹 `team-a`에 이은 뒤 `dave@corp`의 유효 권한을 본다
- **THEN** dave가 다시 로그인하지 않았어도 `team-a`의 grant가 주는 권한이 있다

#### Scenario: 구성원에서 뺀다

- **GIVEN** alice가 그룹 `team-a`로만 권한을 받아 로그인해 있다
- **WHEN** 관리자가 `team-a`의 `members`에서 alice를 뺀다
- **THEN** alice의 세션은 남지만 다음 요청부터 `team-a`의 grant가 주는 권한이 없다

### Requirement: CLI는 준 것만 바꿔 보낸다

CLI는 `orbivisorctl group set`에서 그룹을 읽어 준 구성원·외부 그룹·설명만 더하고 빼거나 바꾼 뒤 읽은 레이블과 함께 읽은 리비전의 `If-Match`로 `PUT`해야 한다(SHALL).

#### Scenario: 만든다

- **WHEN** `orbivisorctl group create team-a --member alice --external corp:cn=team-a,dc=x --description "A team"`을 부른다
- **THEN** alice의 이름을 id로 바꾸고 첫 `:` 앞을 영역, 뒤를 그룹 값으로 나누어 `POST /groups`를 보낸 뒤 `group team-a created`를 찍는다

#### Scenario: 구성원을 더하고 외부 그룹을 뺀다

- **GIVEN** 그룹의 `external`에 `corp`의 `cn=Old,dc=x`가 있다
- **WHEN** `group set team-a --add-member bob --remove-external corp:cn=old,dc=x`를 부른다
- **THEN** bob을 더하고, 서버와 같은 비교로 그 외부 그룹을 빼며, 나머지 구성원과 설명과 레이블은 그대로 보낸다
- **AND** 이미 있는 구성원이나 외부 그룹을 더하면 두 번 넣지 않는다

#### Scenario: 잘못 적었다

- **WHEN** `--external corp`처럼 `:`이 없거나 `:`의 앞이나 뒤가 비었다
- **THEN** 요청을 보내지 않고 `expected REALM:GROUP` 오류로 끝난다
- **AND** `--member`에 없는 사용자 이름을 주면 `user <이름> not found`로 끝난다

### Requirement: CLI 목록은 구성원의 이름과 이은 외부 그룹을 보인다

CLI는 `orbivisorctl group list`에서 열 `NAME`, `MEMBERS`, `EXTERNAL`에 그룹 이름, 쉼표로 이은 구성원 이름, `;`로 이은 `<영역>:<그룹 값>`을 보여야 한다(SHALL).

#### Scenario: 목록을 본다

- **GIVEN** 그룹 `team-a`의 구성원은 alice와 bob이고 `corp`의 `cn=team-a,dc=x`를 이었다
- **WHEN** `group list`를 부른다
- **THEN** 줄은 `team-a`, `alice,bob`, `corp:cn=team-a,dc=x`다
- **AND** 이름을 찾지 못한 구성원은 id로 보인다

#### Scenario: JSON으로 본다

- **WHEN** `group list --output json`을 부른다
- **THEN** `GET /groups` 응답의 `items`에 든 그룹의 배열만 찍고, 구성원은 이름이 아니라 id다

#### Scenario: 하나를 보고 지운다

- **WHEN** `group get team-a`와 `group delete team-a`를 부른다
- **THEN** 앞의 것은 그룹을 JSON으로 찍는다
- **AND** 뒤의 것은 확인을 묻지 않고 지운 뒤 `group team-a deleted`를 찍는다

### Requirement: 선언형 문서는 구성원을 사용자 이름으로 적는다

API는 선언형의 종류 `Group` 문서에서 `members`의 사용자 이름을 id로 바꿔 저장하고 내보낼 때는 이름으로 되돌리며, 없는 사용자나 받지 않는 꼴의 `external`을 적은 문서는 적용하기
전에 막아야 한다(SHALL).

#### Scenario: 적용하고 내보낸다

- **GIVEN** 사용자 alice가 있다
- **WHEN** 그룹 `ops`(`members: ["alice"]`)를 적용한 뒤 내보낸다
- **THEN** 저장된 그룹의 구성원은 1명이고 내보낸 문서의 `members`는 `["alice"]`다
- **AND** 같은 문서를 다시 적용하면 바뀌는 것이 없다

#### Scenario: 없는 사용자

- **WHEN** `members: ["nobody"]`인 `Group` 문서를 미리보기한다
- **THEN** 그 문서는 막힘으로 나오고 문제는 `missing_reference`이며 문구에 `nobody`가 있다

#### Scenario: 받지 않는 연결

- **WHEN** `external`의 영역이 `Corp`인 새 `Group` 문서를 미리보기한다
- **THEN** 그 문서는 막힘으로 나오고 문제는 칸 `external`의 `invalid_request`다

### Requirement: 선언형은 그룹을 grant보다 먼저 만들고 나중에 지운다

API는 선언형 적용에서 종류 `Group`을 `Grant`보다 먼저 만들고, 지울 때는 `Grant`를 모두 지운 뒤에 `Group`을 지워야 한다(SHALL).

#### Scenario: 그룹과 grant를 함께 만든다

- **GIVEN** 문서 묶음에 그룹 `ops`가 그 그룹에 주는 grant보다 뒤에 있다
- **WHEN** 미리보기와 적용을 한다
- **THEN** 계획의 차례는 `Group`이 `Grant`보다 앞이고, 둘 다 만들어진다

#### Scenario: 그룹과 grant를 함께 뺀다

- **GIVEN** 그룹 `ops`와 그 grant를 적용 묶음 `acl`로 적용했다
- **WHEN** 두 문서를 빼고 `prune`을 켜서 `acl`을 다시 적용한다
- **THEN** grant를 먼저 지우므로 그룹도 `group_in_use` 없이 지워진다

#### Scenario: 묶음 밖에서 준 grant가 남았다

- **GIVEN** 같은 그룹에 묶음 밖에서 준 grant가 하나 더 있다
- **WHEN** 두 문서를 빼고 `prune`을 켜서 `acl`을 다시 적용한다
- **THEN** 미리보기는 grant를 세지 않아 그룹의 단계가 `delete`로 나온다
- **AND** 적용은 그 단계에서 원인이 `group_in_use`인 `apply_step_failed`로 실패해 멈추고 그룹은 남는다

### Requirement: 웹 그룹 화면은 관리자에게만 목록과 동작을 보인다

웹은 관리 › 사용자·권한의 그룹 탭(`/settings/groups`)을 루트에서 `cluster.admin`이 있는 사용자에게 열고 그룹의 이름·설명·구성원·디렉터리 그룹과
만들기·고치기·지우기를 보여야 한다(SHALL).

#### Scenario: 관리자가 아니다

- **WHEN** `cluster.admin`이 없는 사용자가 주소로 바로 연다
- **THEN** 접근할 수 없다는 안내와 관리자에게 변경을 요청하라는 글을 보이고 그룹 목록과 사용자 목록을 요청하지 않는다

#### Scenario: grant가 쓰는 그룹을 지운다

- **WHEN** 관리자가 확인 창에서 지우기를 눌러 서버가 409 `group_in_use`로 답한다
- **THEN** "권한이 쓰는 그룹입니다. 먼저 그 권한을 빼세요"와 서버의 문구를 보인다

#### Scenario: 이름을 모르는 구성원과 찾기

- **GIVEN** 그룹 `ops`의 `members`에 지운 사용자의 id가 남아 있다
- **WHEN** 관리자가 목록을 보고 찾기 칸에 구성원의 이름을 넣는다
- **THEN** 지운 사용자는 id의 끝 8자로 보인다
- **AND** 찾기는 그룹의 이름과 설명만 보므로 구성원이나 디렉터리 그룹으로는 찾지 못한다

### Requirement: 웹은 이름·구성원으로 빠르게 만들고 디렉터리 그룹은 대화상자에서 잇는다

웹 화면은 그룹 만들기에서 이름·설명·구성원만 받는 빠른 카드를 먼저 열고, "자세히…"를 누르면 넣은 값을 그대로 옮겨 디렉터리 그룹도 이을 수 있는 대화상자를 열어야 한다(SHALL).

#### Scenario: 빠른 카드로 만든다

- **WHEN** 구성원을 찾아 고르고 이름에 `ops`를 넣어 Enter를 누른다
- **THEN** `POST /groups`에 고른 구성원의 id, 빈 `external`, 빈 `description`을 보내고 카드는 빈 값으로 돌아간다

#### Scenario: 디렉터리 그룹을 잇는다

- **GIVEN** 빠른 카드에 이름 `devs`와 구성원 하나를 넣었다
- **WHEN** 대화상자로 옮겨 영역 `corp`와 그룹 값 `cn=devs`를 더하고 만든다
- **THEN** 요청의 `external`은 `[{"realm": "corp", "group": "cn=devs"}]`이고 이름과 구성원은 넣은 그대로다

#### Scenario: 사용자를 만든 뒤 그룹에 넣는다

- **WHEN** 사용자 만들기 뒤의 "그룹에 넣기"로 이 화면에 온다
- **THEN** 그 사용자가 구성원으로 골라진 빠른 카드가 열린다

### Requirement: 웹은 읽은 리비전으로 그룹을 통째로 고친다

웹 대화상자는 그룹을 고칠 때 이름 칸 없이 그 그룹의 설명·구성원·디렉터리 그룹을 채워 보이고, 저장하면 대화상자를 연 때의 리비전을 `If-Match`에 넣어 그 셋을 담은 `spec`과 읽은 `labels`를 함께 `PUT /groups/{key}`로
보내야 한다(SHALL).

#### Scenario: 레이블을 그대로 두고 설명만 고친다

- **GIVEN** 그룹의 레이블이 `team=infra`다
- **WHEN** 설명만 `on call`로 바꾸고 저장한다
- **THEN** 요청 본문에서 `labels.team`은 `infra`이고 `spec.description`은 `on call`이다

#### Scenario: 구성원만 바꾼다

- **GIVEN** 리비전 2인 그룹 `ops`의 설명은 `A team`이고 영역 `corp`의 `cn=ops`를 이었다
- **WHEN** 관리자가 그 그룹을 열어 구성원 하나를 더하고 저장한다
- **THEN** `If-Match: 2`로 보내고, 본문의 `spec`에는 바뀐 `members`와 함께 그대로인 `description`과 `external`도 있다
- **AND** 저장되면 대화상자를 닫고 목록을 다시 읽는다

#### Scenario: 그사이 다른 사람이 바꿨다

- **GIVEN** 대화상자를 연 뒤 다른 관리자가 그 그룹을 바꿨다
- **WHEN** 저장한다
- **THEN** 412 `revision_mismatch`이고, 대화상자는 열린 채 "다른 사람이 먼저 바꿨습니다. 다시 불러온 뒤 시도하세요."와 서버의 문구를 보인다
- **AND** 다른 관리자가 바꾼 값은 그대로다

### Requirement: 웹은 틀린 이름과 연결을 보내지 않는다

웹 화면은 새 그룹의 이름이 리소스 이름 꼴이 아니거나, 이은 영역이 읽어 온 영역 목록에 없거나, 영역이나 그룹 값이 비었거나, 그룹 값이 1,024자를 넘으면 까닭을 보이고 요청을 보내지 않아야
한다(SHALL).

#### Scenario: 틀린 이름

- **WHEN** 빠른 카드나 만들기 대화상자에서 이름에 `Team-A`를 넣고 만든다
- **THEN** 이름 규칙을 알리고 `POST /groups`를 보내지 않는다

#### Scenario: 지운 영역을 이은 그룹을 고친다

- **GIVEN** 그룹이 이은 영역 `old`가 지워졌다
- **WHEN** 관리자가 그 그룹을 열어 그대로 저장한다
- **THEN** 영역 칸은 `old`를 지워진 것으로 표시하고, 지운 영역을 쓰는 연결이 있다고 알리며 저장하지 않는다

#### Scenario: 긴 그룹 값

- **WHEN** 그룹 값에 1,025자를 넣어 저장한다
- **THEN** 1024자까지라고 알리고 저장하지 않는다

#### Scenario: 영역 목록을 읽지 못했다

- **GIVEN** `GET /realms`가 실패했거나 아직 답하지 않았다
- **WHEN** 관리자가 지운 영역 `old`를 이은 그룹을 그대로 저장한다
- **THEN** 지운 영역인지 알 수 없으므로 막지 않고 `PUT /groups/{key}`를 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 그룹은 클러스터 관리자만 보고 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/permissions.rs::list_groups` `crates/orbivisor-api/src/permissions.rs::get_group` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| 모든 노드가 `folders`를 알릴 때만 만들고 바꾼다 | `crates/orbivisor-api/src/permissions.rs::create_group` `crates/orbivisor-api/src/permissions.rs::update_group` `crates/orbivisor-api/src/permissions.rs::delete_group` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FOLDERS` | `crates/orbivisor-api/tests/permissions.rs::folder_writes_wait_for_every_node` | 시험 |
| 그룹 이름은 리소스 이름 꼴이고 겹치지 않으며 바뀌지 않는다 | `crates/orbivisor-api/src/permissions.rs::create_group` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-api/src/resources.rs::UpdateRequest` `crates/orbivisor-types/src/resource.rs::validate_name` `crates/orbivisor-cluster/src/types.rs::NameTaken` | — | 코드 |
| 빠진 칸은 비우고 모르는 칸과 긴 설명은 거절한다 | `crates/orbivisor-types/src/authz.rs::GroupSpec` `crates/orbivisor-types/src/authz.rs::check_description` `crates/orbivisor-types/src/authz.rs::MAX_DESCRIPTION` | `crates/orbivisor-types/src/authz.rs::group_storage_and_validation` | 시험 |
| 외부 그룹 연결은 영역 이름과 1~1024바이트의 그룹 값이다 | `crates/orbivisor-types/src/authz.rs::GroupSpec::validate` `crates/orbivisor-types/src/authz.rs::MAX_EXTERNAL_GROUP` `crates/orbivisor-api/src/permissions.rs::check_group` | `crates/orbivisor-types/src/authz.rs::group_storage_and_validation` | 시험 |
| 구성원은 있는 사용자만 새로 넣는다 | `crates/orbivisor-api/src/permissions.rs::check_group` | `crates/orbivisor-api/tests/permissions.rs::deleting_users_folders_and_objects_drops_their_grants` | 시험 |
| 바꾸기는 레이블과 스펙을 통째로 바꾸고 준 리비전을 지킨다 | `crates/orbivisor-api/src/permissions.rs::update_group` `crates/orbivisor-api/src/permissions.rs::delete_group` `crates/orbivisor-api/src/resources.rs::CreateRequest` `crates/orbivisor-api/src/resources.rs::UpdateRequest` `crates/orbivisor-api/src/resources.rs::null_as_empty` `crates/orbivisor-api/src/resources.rs::if_match` | — | 코드 |
| grant가 가리키는 그룹은 지울 수 없다 | `crates/orbivisor-api/src/permissions.rs::delete_group` | — | 코드 |
| 그룹에 남은 지운 사용자는 자원을 지운 직후와 60초마다 뺀다 | `crates/orbivisor-api/src/permissions.rs::drop_orphans` `crates/orbivisor-api/src/janitor.rs::GRANT_SWEEP_EVERY` `crates/orbivisor-api/src/users.rs::delete_user` `crates/orbivisor-api/src/vms.rs::delete_vm` `crates/orbivisor-api/src/folders.rs::delete_folder` `crates/orbivisor-api/src/resources.rs::delete_network` `crates/orbivisor-api/src/resources.rs::delete_pool` `crates/orbivisor-api/src/routing.rs::delete_router` `crates/orbivisor-api/src/routing.rs::delete_floating_ip` `crates/orbivisor-api/src/load_balancers.rs::delete_load_balancer` `crates/orbivisor-api/src/network_migrations.rs::delete_network_migration` | — | 코드 |
| 외부 사용자는 같은 영역에 이은 디렉터리 그룹으로 든다 | `crates/orbivisor-types/src/authz_eval.rs::groups_of` `crates/orbivisor-types/src/realm.rs::same_group` `crates/orbivisor-api/src/realms.rs::delete_realm` `crates/orbivisor-api/src/auth.rs::realm_exists` `crates/orbivisor-api/src/scim_sync.rs::settle` `crates/orbivisor-api/src/scim_sync.rs::derive` `crates/orbivisor-api/src/authz/mod.rs::load` | `crates/orbivisor-types/src/authz_eval.rs::group_grants_reach_members_and_external_users` `crates/orbivisor-api/tests/permissions.rs::external_groups_join_local_groups` `crates/orbivisor-api/src/scim_sync.rs::role_and_groups_follow_the_membership` | 시험 |
| 구성원이 바뀌면 다시 로그인하지 않아도 반영된다 | `crates/orbivisor-api/src/authz/mod.rs::bumps` `crates/orbivisor-api/src/authz/mod.rs::generation` `crates/orbivisor-api/src/authz/mod.rs::load` | `crates/orbivisor-api/tests/permissions.rs::external_groups_join_local_groups` | 시험 |
| CLI는 준 것만 바꿔 보낸다 | `crates/orbivisorctl/src/access.rs::group` `crates/orbivisorctl/src/access.rs::GroupCmd` `crates/orbivisorctl/src/access.rs::parse_external` `crates/orbivisorctl/src/access.rs::same_external` `crates/orbivisorctl/src/access.rs::user_id` | `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` `crates/orbivisorctl/src/access.rs::parses_items_targets_and_externals` | 시험 |
| CLI 목록은 구성원의 이름과 이은 외부 그룹을 보인다 | `crates/orbivisorctl/src/access.rs::group` `crates/orbivisorctl/src/access.rs::find` | — | 코드 |
| 선언형 문서는 구성원을 사용자 이름으로 적는다 | `crates/orbivisor-api/src/declarative/kinds/group.rs::GroupAdapter` `crates/orbivisor-api/src/declarative/kinds/group.rs::map_members` `crates/orbivisor-api/src/declarative/kinds/group.rs::precheck` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |
| 선언형은 그룹을 grant보다 먼저 만들고 나중에 지운다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/plan.rs::delete_step` `crates/orbivisor-api/src/declarative/apply.rs::execute` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |
| 웹 그룹 화면은 관리자에게만 목록과 동작을 보인다 | `web/src/permissions/GroupsPage.tsx::GroupsPage` `web/src/layout/nav.ts::GROUPS` `web/src/layout/AppLayout.tsx::AppLayout` `web/src/permissions/grants.ts::useGroups` | `web/src/layout/nav.test.ts` `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹은 이름·구성원으로 빠르게 만들고 디렉터리 그룹은 대화상자에서 잇는다 | `web/src/permissions/create/group.tsx::QuickGroup` `web/src/permissions/GroupsPage.tsx::GroupDialog` `web/src/permissions/groupForm.ts::groupSpec` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹은 읽은 리비전으로 그룹을 통째로 고친다 | `web/src/permissions/GroupsPage.tsx::GroupDialog` `web/src/permissions/groupForm.ts::groupSpec` `web/src/components/FormDialog.tsx::useFormSubmit` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹은 틀린 이름과 연결을 보내지 않는다 | `web/src/permissions/groupForm.ts::checkGroup` `web/src/lib/validName.ts::validName` `web/src/permissions/GroupsPage.tsx::GroupDialog` `web/src/permissions/create/group.tsx::QuickGroup` | `web/src/permissions/permissions.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 193 설계 `docs/superpowers/specs/2026-12-30-plan193-saml-scim-design.md`에서 SCIM 그룹의 표시 이름과 외부 id를 로컬 그룹에 연결하는 방법을 다룬다.
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` §6.4와 계획 62(`docs/superpowers/plans/2026-11-18-plan62-folders.md`)가 로컬
    그룹, 외부 그룹 연결, 사용자의 `external_groups`를 만들었다. 설계에 없던 409 `group_in_use`와 `description`은 구현하며 더했다.
  - 같은 계획의 리뷰 2가 지운 사용자의 구성원 자리 정리, 이미 들어 있던 지운 사용자를 오류 없이 빼는 것, 웹이 지운 영역의 연결과 1024자를 막는 것을 더했다.
  - 선언형 `Group`은 계획 73(코드 주석과 선언형 설계로 확인), 웹의 빠른 카드는 만들기 개편(`docs/superpowers/plans/2026-12-06-create-ux.md`의 CX-5)이 더했다.
  - 계획 201의 관리자 메뉴 개편으로 그룹 탭은 사용자·권한 아래에 남고, 역할·권한과 별도 화면으로 구현된다.
- **실기 확인**: 이 흐름을 실제 장비에서 확인하지 못했다고 적은 문서는 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` "버전이 섞인 클러스터" — 모든 노드가 `folders`를 알릴 때만 쓰기를 받는다 — 그룹 지우기는 이 기능을 보지 않는다.
  - `orbivisorctl group create`의 도움말과 웹 그룹 화면의 소개 글 — 외부 그룹의 사용자는 로그인할 때 이 그룹에 든다 — 앞선 로그인에서 그 그룹 값이 저장된 사용자는 잇자마자 든다.
  - 외부 그룹 길이의 오류 문구와 웹의 안내 — 1024자까지 — 서버는 바이트로 센다. 한글이 든 그룹 값은 웹의 확인을 지나고도 서버에서 400이 될 수 있다
    (`crates/orbivisor-types/src/authz.rs::GroupSpec::validate`, `web/src/permissions/groupForm.ts::checkGroup`).
- **시험 범위** `web/src/permissions/permissions.test.tsx`는 그룹의 설명만 바꿀 때 요청의 레이블이 그대로인 것을 본다. `If-Match`와 충돌 응답은 확인하지 않는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 그룹 탭의 비관리자 접근 제한은 공통 메뉴 판정으로, 빈 그룹 목록의 만들기 단추는 화면 시험으로 확인했다. 직접 접근 시 미요청, 사용 중인 그룹의 삭제 거절, 구성원 이름·검색 범위와 구성원만 바꾸는 요청은 코드로 대조했다.
  - SCIM 그룹의 외부 id를 통한 로컬 그룹 권한까지 한 번에 단언하는 시험은 찾지 못했다.
  - 그룹은 클러스터 관리자만 보고 바꾼다: 시험은 목록의 403만 본다. 조회·만들기·바꾸기·지우기의 403과 404 `not_found`는 코드로 확인했다.
  - 모든 노드가 `folders`를 알릴 때만 만들고 바꾼다: "섞인 판에서 바꾸고 지운다".
  - 외부 그룹 연결은 영역 이름과 1~1024바이트의 그룹 값이다: 시험은 검증 함수의 결과만 보고 API의 400은 보지 않는다.
  - 빠진 칸은 비우고 모르는 칸과 긴 설명은 거절한다: 시험은 빈 스펙을 읽은 값과 빈 `description`이 빠지는 것만 본다. "받지 않는 스펙", API의 201, 빈 `external`이 빠지는 것은 코드로 확인했다.
  - 구성원은 있는 사용자만 새로 넣는다: 만들기에서 없는 사용자를 넣는 것, 오류 코드와 문구.
  - 외부 사용자는 같은 영역에 이은 디렉터리 그룹으로 든다: "DN을 띄어 쓴 방식이 다르다", "로컬 사용자", "디렉터리에서만 바뀌었다", "영역을
    지우고 같은 이름으로 다시 만든다".
  - 구성원이 바뀌면 다시 로그인하지 않아도 반영된다: "구성원에서 뺀다". "이미 로그인한 적이 있는 사용자의 그룹을 잇는다"의 시험은 로그인을 거치지 않고 사용자 기록에 그룹 값을 넣어 둔다.
  - CLI는 준 것만 바꿔 보낸다: 데몬 시험은 `group set --description` 뒤에도 alice가 그 그룹의 grant로만 VM을 보는 것(구성원이 남은 것)을, 단위 시험은 `REALM:GROUP` 나누기와 외부 그룹의
    비교를 본다. 레이블과 `If-Match`를 함께 보내는 것, 구성원·외부 그룹을 더하고 빼는 것, 두 번 넣지 않는 것, `user <이름> not found`는 코드로 확인했다.
  - 선언형 문서는 구성원을 사용자 이름으로 적는다: "받지 않는 연결", 막힌 까닭의 코드 `missing_reference`(시험은 막힌 수와 이름만 본다).
  - 선언형은 그룹을 grant보다 먼저 만들고 나중에 지운다: "그룹과 grant를 함께 뺀다", "묶음 밖에서 준 grant가 남았다".
  - 웹은 틀린 이름과 연결을 보내지 않는다: "틀린 이름", "영역 목록을 읽지 못했다".
- **Terraform**: 공급자에 그룹 자원이 없다(grant와 역할 자원은 있다). 그룹은 API·CLI·웹·선언형으로만 만든다.
- **다루지 않는 것**:
  - SAML 로그인은 `saml-sso`, SCIM 그룹과 사용자별 소속은 `scim-provisioning`에서 다룬다.
  - 그룹에 grant를 주고 빼기, 그룹 찾기 `GET /principals`, 주체나 대상이 없어진 grant의 정리(구성원 정리와 같은 때에 돈다) — `permissions`
  - 유효 권한의 계산과 근거, 권한을 바꾼 뒤 다음 요청부터 반영되는 공통 규칙 — `effective-permissions`
  - 영역, LDAP 로그인, 로그인 때 본 그룹 값을 다듬어 사용자의 `external_groups`에 적는 것, 그룹 값에서 전역 역할을 정하는 매핑 — `auth-realms`
  - OIDC의 그룹 클레임을 읽는 법과 그 형식 오류, OIDC 로그인 때의 `external_groups` — `oidc-sso`
  - 사용자 만들기와, 지운 그 사용자의 grant·구성원 자리를 곧바로 함께 지우는 것 — `users`. 외부 사용자의 토큰 — `api-tokens`
  - 기능 `folders` — `folders`. 409 `cluster_upgrading`의 공통 판정 — `version-compat`
  - `group` 종류의 구독에 드는 권한 — `watch-stream`. 선언형의 계획·적용의 공통 규칙 — `declarative-apply`, 내보내기 — `manifest-export`, 적용 묶음과 드리프트 —
    `apply-sets`, 지운 그룹을 이력에서 같은 id로 되살리기 — `config-history`
  - AI 도우미에 보내는 글에서 그룹 이름을 가리는 것 — `ai-tools`
  - 이름이 비슷한 다른 그룹: `ha-groups`(같은 오류 코드 `group_in_use`를 쓴다), `security-groups`, 노드 그룹
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(낮음): 선언형 계획이 긴 설명의 문제를 `external` 칸에 붙인다. 지금 동작 — `Group` 문서의 `description`이 256자를 넘으면 막히고 문구도 설명이 길다고 말하지만, 문제의 칸은
    `external`이다. 의심하는 까닭 — 그룹 스펙의 검증 오류를 가리지 않고 모두 `external`로 적는다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/group.rs::precheck`.
  - 의문: 매핑되는 역할이 없어 403 `no_role`로 거절된 로그인은 앞선 로그인이 적은 것을 고치지 않는다. LDAP도 OIDC도 역할을 정하는 곳에서 먼저 끝나 `external_groups`뿐 아니라 전역 역할과
    세션 세대도 그대로다. 디렉터리에서 모든 그룹을 잃고 기본 역할도 없는 사용자는 남은 세션과 API 토큰으로 마지막에 성공한 로그인의 그룹 grant와 전역 역할을 계속 쓴다. 안내서는 그룹을 빼면
    다음 로그인부터 반영된다고 하고, 바로 막으려면 사용자를 지우거나 grant를 빼라고 한다. 거절된 로그인도 포함한 말인지는 정하지 못했다. 앵커 —
    `crates/orbivisor-api/src/users.rs::login_realm`, `crates/orbivisor-api/src/oidc_login.rs::complete`.
  - 의문(낮음): 서버는 그룹을 저장할 때 `external`의 영역이 있는지 보지 않는다. 구성원은 있는 사용자인지 보고 웹은 지운 영역의 연결을 막는데, API와 CLI는 없는 영역도 받고 선언형 계획도 참조로
    보지 않아 막지 않는다. 영역을 지울 때 연결이 남는 것은 대장의 Q-694에 있다. 앵커 — `crates/orbivisor-api/src/permissions.rs::check_group`.
  - 의문(낮음): `members`에 같은 id를 두 번 주면 그대로 저장한다. `group create`에 같은 `--member`를 두 번 주어도 그렇다. 구성원 판단에는 영향이 없지만 `GET /principals`의 `members` 수가 실제보다
    크게 나오고 목록에 이름이 두 번 보인다. 단위 시험은 저장 꼴이 겹친 id를 지키는 것까지 단언한다. 앵커 — `crates/orbivisor-api/src/permissions.rs::check_group`,
    `crates/orbivisor-api/src/principals.rs::list_principals`.
  - 의문(낮음): 지운 사용자의 id가 아직 남은 그룹은 선언형으로 내보내고 다시 적용할 수 없다. 이름을 찾지 못해 id를 그대로 내보내고, 그 문서나 `members`를 적지 않은 문서를 적용하면 id를 이름으로 찾다가
    `missing_reference`로 막힌다. `PUT /groups/{key}`는 같은 id를 조용히 뺀다. 다음 정리가 id를 빼면 풀린다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/mod.rs::user_name`,
    `crates/orbivisor-api/src/declarative/plan.rs::compare`.
  - 의문(낮음): 웹은 자기가 드는 그룹에서 자기를 빼거나 자기가 드는 디렉터리 연결을 뺄 때 알리지 않는다. 그 그룹으로만 `cluster.admin`을 받은 관리자는 저장하면 이 화면을 잃는다. 역할·권한 화면은 자기에게
    닿는 grant를 뺄 때 대상 이름을 넣게 한다. 앵커 — `web/src/permissions/GroupsPage.tsx::GroupDialog`, `web/src/permissions/grants.ts::revokesSelf`.
