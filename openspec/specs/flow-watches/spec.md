# flow-watches

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 89 · 안내서 `docs/guide/flows.md#관측-켜기`

## Purpose

흐름 관측(`flow-watch`)은 어느 VM NIC의 새 연결을 언제까지 기록할지를 정하는 클러스터 리소스다. 기록은 기본으로 꺼져 있고, 운영자가 VM·폴더·
네트워크·보안 그룹·레이블 가운데 하나로 범위를 정하고 기간을 두어 켠다. 범위는 켤 때 굳지 않고 늘 지금의 클러스터 상태로 다시 셈하며, 기간이
지나면 저절로 멈추고 7일 뒤 지워진다.

## Requirements

### Requirement: 관측을 바꾸는 요청은 모든 노드가 기능을 알릴 때만 받는다

API는 `flow-observe`를 알리지 않은 노드가 하나라도 있으면 관측의 만들기·바꾸기·지우기를 409 `cluster_upgrading`으로 거절하고 읽기는 받아야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 관측 `w`를 만든 뒤 한 노드가 `flow-observe`를 알리지 않는다
- **WHEN** `POST /flow-watches`, `PATCH /flow-watches/w`, `DELETE /flow-watches/w`를 차례로 부른다
- **THEN** 셋 다 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 있을 때의 읽기

- **GIVEN** 같은 클러스터다
- **WHEN** `GET /flow-watches/w`와 `GET /flow-watches`를 부른다
- **THEN** 둘 다 200이다

### Requirement: 범위는 다섯 칸 가운데 하나다

API는 `POST /flow-watches`의 `scope`에 `vms`·`folder`·`network`·`security_group`·`labels` 가운데 꼭 한 칸이 있지 않거나, `vms`가 1,000개를 넘거나 겹치거나, `labels`가 8쌍을 넘거나 빈 열쇠를 가지면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 칸이 둘이거나 없다

- **WHEN** `{"scope": {"folder": "<id>", "vms": ["<id>"]}}`나 `{"scope": {}}`로 만든다
- **THEN** 둘 다 400이다

#### Scenario: 같은 VM을 두 번 적었다

- **WHEN** `scope.vms`에 같은 id가 두 번 있다
- **THEN** 400이고 글은 `scope.vms lists VM <id> twice`다

#### Scenario: 레이블의 열쇠가 비었다

- **WHEN** `scope.labels`가 `{"": "x"}`다
- **THEN** 400이고 글은 `scope.labels has an empty key`다

#### Scenario: 한도를 넘었다

- **WHEN** `scope.vms`에 VM 1,001개나 `scope.labels`에 아홉 쌍을 적는다
- **THEN** 400이다

#### Scenario: 모르는 칸

- **WHEN** 본문이나 `scope`에 모르는 칸이 있다
- **THEN** 400이다

### Requirement: 범위가 가리키는 대상은 있어야 한다

API는 관측을 만들 때 `scope`가 가리키는 VM·폴더·네트워크·보안 그룹이 없거나 폴더가 VM을 담는 종류(`vm`·`workspace`)가 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 없는 VM이나 폴더

- **WHEN** 관리자가 없는 id로 `{"scope": {"folder": "<id>"}}`나 `{"scope": {"vms": ["<id>"]}}`를 보낸다
- **THEN** 둘 다 400이다

#### Scenario: 없는 네트워크나 보안 그룹

- **WHEN** 관리자가 없는 id를 `scope.network`나 `scope.security_group`에 적는다
- **THEN** 400이다

#### Scenario: VM을 담지 못하는 폴더

- **WHEN** 관리자가 네트워크 폴더의 id를 `scope.folder`에 적는다
- **THEN** 400이다

#### Scenario: 이름으로 적었다

- **WHEN** `scope.folder`에 id가 아닌 `/prod`를 적는다
- **THEN** 400이다(이름을 id로 바꾸는 것은 CLI와 웹이 한다)

### Requirement: 관측은 30일 안에 끝난다

API는 `until`(유닉스 초)을 지금보다 뒤이고 지금부터 30일 안인 값만 받아 아니면 400 `invalid_request`로 거절하고, 만들 때 `until`이 없으면 7일 뒤로 두어야 한다(SHALL).

#### Scenario: 기간을 주지 않았다

- **WHEN** `{"scope": {"folder": "<id>"}, "note": "prod"}`로 만든다
- **THEN** 201이고 `spec.until`은 지금부터 7일 뒤다

#### Scenario: 31일

- **WHEN** 지금부터 31일 뒤의 `until`로 만들거나 바꾼다
- **THEN** 400이고 글은 `until is more than 30 days away`다

#### Scenario: 지난 시각

- **WHEN** `PATCH /flow-watches/web`에 `{"until": 5}`를 보낸다
- **THEN** 400이고 글은 `until must be in the future`다

### Requirement: 관측은 허용과 막힘 가운데 하나는 기록한다

API는 `log`가 없으면 `allowed`와 `denied`를 모두 참으로 두고, 둘 다 거짓이거나 `note`가 256자를 넘으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 기록할 것을 주지 않았다

- **WHEN** `log` 없이 만든다
- **THEN** `spec.log`는 `{"allowed": true, "denied": true}`다

#### Scenario: 둘 다 껐다

- **WHEN** `{"log": {"allowed": false, "denied": false}}`로 만든다
- **THEN** 400이다

#### Scenario: 긴 메모

- **WHEN** `note`가 한글 257자다
- **THEN** 만들기든 `PATCH`든 400이다(바이트가 아니라 글자로 센다)

#### Scenario: 빈 메모

- **WHEN** `note`를 빈 글로 만든다
- **THEN** 201이고 `spec.note`는 없다

### Requirement: 이름이 없으면 서버가 짓는다

API는 만들 때 `name`이 없으면 `watch-`에 관측 id의 끝 8자를 붙여 이름으로 쓰고, 준 이름이 리소스 이름 규칙에 어긋나거나 id 모양이면 400 `invalid_request`로, 이미 있는 관측의 이름이면 409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 이름을 주지 않았다

- **WHEN** `name` 없이 만든다
- **THEN** 이름은 `watch-`로 시작하는 14자다

#### Scenario: 같은 이름

- **GIVEN** 관측 `web`이 있다
- **WHEN** `name`을 `web`으로 하나 더 만든다
- **THEN** 409 `name_taken`이다

#### Scenario: 받지 않는 이름

- **WHEN** `name`이 `Web_1`이거나 UUID 모양이다
- **THEN** 400이다

### Requirement: 만들려면 범위의 VM마다 흐름 권한이 있어야 한다

API는 만드는 사람이 어디에도 `network.flows`가 없으면 403으로, 지금 범위에 드는 VM(폴더 범위면 그 폴더 안에 새로 둘 VM도) 가운데 그 권한이 없는 것이 있으면 그것을 읽을 수 있을 때 403, 읽을 수 없을 때 404로 거절해야 한다(SHALL).

#### Scenario: 권한이 없는 역할

- **WHEN** 내장 `viewer`나 `network.flows`를 담지 않은 토큰이 폴더 범위의 관측을 만든다
- **THEN** 403 `forbidden`이다

#### Scenario: 폴더 하나의 operator

- **GIVEN** alice는 폴더 a에만 `operator` grant가 있고, VM `a2`는 폴더 a에, `b1`은 폴더 b에 있다
- **WHEN** alice가 폴더 a 범위, `a2`의 `vms` 범위, `b1`의 `vms` 범위, 폴더 b 범위를 차례로 만든다
- **THEN** 앞의 둘은 201, 뒤의 둘은 404다

#### Scenario: 레이블이 폴더 밖 VM까지 덮는다

- **GIVEN** 폴더 밖의 VM `r1`에 레이블 `k8s.orbivisor.io/cluster=y`가 있다
- **WHEN** alice가 그 레이블 범위의 관측을 만든다
- **THEN** 404다

#### Scenario: 읽을 수만 있는 VM

- **GIVEN** 사용자가 폴더 a에서는 `operator`이고 폴더 b에서는 `viewer`다
- **WHEN** 폴더 b의 VM을 `vms`에 적어 만든다
- **THEN** 403 `forbidden`이다

#### Scenario: 템플릿과 NIC 없는 VM

- **WHEN** `vms`·`folder`·`labels` 범위에 템플릿이나 NIC가 없는 VM이 든다
- **THEN** 덮는 NIC가 없어도 그 VM의 `network.flows`를 본다
- **AND** `network`·`security_group` 범위에서는 그 네트워크에 붙었거나 그 그룹을 건 NIC가 있는 VM을 본다(템플릿도)

#### Scenario: 범위에 드는 VM이 아직 없다

- **GIVEN** 폴더 a에만 `operator`인 alice가 있고, 레이블 `tier=new`를 가진 VM이 없다
- **WHEN** alice가 `{"scope": {"labels": {"tier": "new"}}}`로 만든다
- **THEN** 201이다(볼 VM이 없으므로 어디엔가 `network.flows`가 있으면 된다)

### Requirement: 범위의 VM을 모두 볼 수 있는 관측만 보인다

API는 지금 범위에 드는 VM마다(폴더 범위면 그 폴더 안에도) 부르는 사람의 `network.flows`가 있는 관측만 `GET /flow-watches`에 담고, 그렇지 않은 관측의 `GET /flow-watches/{key}`·`PATCH /flow-watches/{key}`·`DELETE /flow-watches/{key}`는 없는 관측과 같은 404 `not_found`로 답해야 한다(SHALL).

#### Scenario: 권한이 아예 없는 사람의 목록

- **GIVEN** 관리자가 만든 관측 `all-lan`이 있다
- **WHEN** 내장 `viewer`가 `GET /flow-watches`와 `GET /flow-watches/all-lan`을 부른다
- **THEN** 목록은 200에 빈 `items`이고, 하나 읽기는 404다

#### Scenario: 폴더 하나의 operator가 보는 것

- **GIVEN** 폴더 a에만 `operator`인 alice가 `mine`과 `one`을 만들었고, 폴더 b 범위의 `op`와 폴더 밖 VM을 덮는 `all-lan`이 있다
- **WHEN** alice가 목록을 읽고, `op`를 읽고, `all-lan`을 지운다
- **THEN** 목록은 `mine`과 `one`뿐이고 나머지 둘은 404다
- **AND** alice가 `one`을 지우면 204다

#### Scenario: 남이 만든 관측

- **GIVEN** 관측이 덮는 VM마다 `network.flows`가 있는 사용자가 그 관측을 만들지 않았다
- **WHEN** 그 관측을 바꾸거나 지운다
- **THEN** 받아들인다(만든 사람은 보지 않는다)

#### Scenario: 범위가 나중에 권한 밖 VM을 덮었다

- **GIVEN** 폴더 a에만 `operator`인 alice가 폴더 a의 VM만 덮는 `tier=web` 레이블 범위의 관측을 만들었다
- **WHEN** 관리자가 폴더 b의 VM에 `tier=web`을 붙인다
- **THEN** 그 관측은 alice의 목록에서 사라지고, alice의 읽기·바꾸기·지우기는 404다
- **AND** 관측은 `until`까지 그대로 켜져 있다

### Requirement: 울타리 토큰은 울타리 레이블이 붙은 관측만 바꾼다

API는 레이블 울타리가 있는 토큰이 만든 관측에 울타리 레이블을 붙이고, 그 토큰이 울타리 레이블이 모두 같은 값으로 붙어 있지 않은 관측을 바꾸거나 지우면 403 `fence_violation`으로 거절해야 한다(SHALL).

#### Scenario: 울타리 토큰이 만든 관측

- **GIVEN** 토큰의 울타리가 `k8s.orbivisor.io/cluster=x`이고 VM `a1`에 그 레이블이 있다
- **WHEN** 그 토큰으로 `a1`을 덮는 관측 `in`을 만든다
- **THEN** 201이고 관측의 `labels`에 `k8s.orbivisor.io/cluster: x`가 있다
- **AND** 그 토큰은 `in`의 메모를 바꾸고(200) 지울 수 있다(204)

#### Scenario: 울타리 밖 관측

- **GIVEN** 관리자가 레이블 없이 만든 관측 `free`가 있다
- **WHEN** 같은 토큰으로 `DELETE /flow-watches/free`를 부른다
- **THEN** 403 `fence_violation`이다

#### Scenario: 다른 값의 울타리 레이블

- **WHEN** 같은 토큰으로 `labels`에 `k8s.orbivisor.io/cluster: y`를 주어 만든다
- **THEN** 403 `fence_violation`이다

#### Scenario: 관리자가 울타리 레이블을 붙여 준 관측

- **GIVEN** 관리자가 `labels`에 `k8s.orbivisor.io/cluster: x`를 주어 `a1`을 덮는 관측을 만들었다
- **WHEN** 같은 토큰으로 그 관측의 메모를 바꾸거나 지운다
- **THEN** 받아들인다(범위가 아니라 관측의 `labels`로 정한다)

### Requirement: 관측의 수와 덮는 NIC에는 상한이 있다

API는 새 관측을 더하면 끝나지 않은 관측이 64개를 넘거나, 끝나지 않은 관측이 덮는 NIC의 합(겹치면 하나)이 5,000을 넘거나, 남겨 둔 끝난 관측까지 256개를 넘으면 409 `flow_watch_limit`으로 거절해야 한다(SHALL).

#### Scenario: 65번째 관측

- **GIVEN** 끝나지 않은 관측이 64개다
- **WHEN** 하나 더 만든다
- **THEN** 409 `flow_watch_limit`이다
- **AND** 그 가운데 하나가 끝나면 새로 만들 수 있다

#### Scenario: 덮는 NIC가 겹친다

- **GIVEN** 관측 하나가 NIC 5,000개를 덮는다
- **WHEN** 같은 NIC를 덮는 관측을 하나 더 만든다
- **THEN** 겹치는 NIC는 하나로 세므로 받아들인다
- **AND** 다른 NIC 하나를 덮는 관측은 409 `flow_watch_limit`이다

#### Scenario: 끝난 관측이 쌓였다

- **GIVEN** 끝나고 아직 지워지지 않은 관측이 256개다
- **WHEN** 새 관측을 만든다
- **THEN** 409 `flow_watch_limit`이다

### Requirement: 바꿀 수 있는 것은 끝 시각과 메모다

API는 `PATCH /flow-watches/{key}`에서 `until`과 `note`만 받아 준 칸만 바꾸고, 끝난 관측을 다시 켜는 바꾸기에는 끝나지 않은 관측의 수와 NIC 상한을 다시 보아야 한다(SHALL).

#### Scenario: 기간을 늘리거나 줄인다

- **WHEN** `web`에 지금부터 30일이 채 안 되는 `until`을 보낸다
- **THEN** 200이고 `spec.until`이 그 값이다
- **AND** 지금보다 뒤이면 앞의 값보다 이른 시각도 받는다
- **AND** 감사 로그의 설명은 `flow watch "web" until <until>`이다

#### Scenario: 메모를 지운다

- **WHEN** `{"note": ""}`를 보낸다
- **THEN** 200이고 `spec.note`가 없어진다

#### Scenario: 범위를 바꾸려 한다

- **WHEN** `{"scope": {}}`나 `log`·`labels`·`name`을 담은 본문을 보낸다
- **THEN** 400이다

#### Scenario: 자리가 없는데 끝난 관측을 다시 켠다

- **GIVEN** 관측 `w0`이 끝났고 끝나지 않은 관측이 64개다
- **WHEN** `w0`에 하루 뒤의 `until`을 보낸다
- **THEN** 409 `flow_watch_limit`이다

#### Scenario: 남겨 둔 관측이 256개일 때 다시 켠다

- **GIVEN** 끝난 관측이 256개이고 끝나지 않은 관측은 없다
- **WHEN** 그 가운데 하나에 지금보다 뒤의 `until`을 보낸다
- **THEN** 200이다(256개 상한은 만들 때만 본다)

#### Scenario: 끝난 관측을 다시 켰다

- **GIVEN** 자리가 있고 `status.expired`가 참인 관측이 있다
- **WHEN** 지금보다 뒤의 `until`을 보낸다
- **THEN** 200이고 답의 `status`에서 `expired`가 바로 없어진다(이어지는 상태 쓰기가 실패하면 리더의 다음 정리가 고친다)

#### Scenario: 끝난 관측의 메모만 바꾼다

- **WHEN** 끝난 관측에 `{"note": "done"}`만 보낸다
- **THEN** 200이고 관측은 끝난 채로 남는다

#### Scenario: 바뀌는 것이 없다

- **WHEN** 지금과 같은 `note`만 보낸다
- **THEN** 200이고 `revision`이 그대로다
- **AND** 감사 로그에 설명을 남기지 않는다

### Requirement: 다른 쓰기와 겹치면 판을 견준다

API는 `If-Match`가 관측의 지금 `revision`과 다르면 바꾸기와 지우기를 412 `revision_mismatch`로 거절하고, `If-Match` 없는 바꾸기가 다른 쓰기와 겹치면 다시 읽어 모두 10번까지 해 본 뒤 409 `busy`로 답해야 한다(SHALL).

#### Scenario: 읽은 뒤 바뀌었다

- **GIVEN** 읽은 뒤 관측의 `revision`이 올랐다
- **WHEN** 읽은 `revision`을 `If-Match`로 주어 `PATCH`나 `DELETE`를 부른다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 판을 주지 않은 바꾸기

- **WHEN** `If-Match` 없이 바꾸는 사이에 리더가 상태를 쓴다
- **THEN** 다시 읽어 바꾸고 200이다

#### Scenario: 판이 숫자가 아니다

- **WHEN** `If-Match`가 `abc`다
- **THEN** 400 `invalid_request`다

### Requirement: 관측을 지워도 남긴 흐름은 남는다

API는 `DELETE /flow-watches/{key}`를 받으면 관측만 지우고 204로 답하며, 그 관측으로 이미 기록한 흐름에는 손대지 않아야 한다(SHALL).

#### Scenario: 켜진 관측을 지운다

- **WHEN** `DELETE /flow-watches/web`을 부른다
- **THEN** 204이고, 그 뒤의 `GET /flow-watches/web`은 404다
- **AND** 감사 로그의 설명은 `flow watch "web"`이다

#### Scenario: 지운 관측의 흐름

- **GIVEN** 관측이 흐름을 기록해 노드에 보관했다
- **WHEN** 그 관측을 지운다
- **THEN** 노드의 기록은 보존 기간대로 남는다

### Requirement: 범위의 종류가 덮는 NIC를 정한다

노드와 리더는 `vms`·`folder`·`labels` 범위면 그 VM의 모든 NIC를, `network` 범위면 그 네트워크에 붙은 NIC만, `security_group` 범위면 그 그룹을 건 NIC만 덮는 것으로 보고, 어느 범위든 템플릿의 NIC와 네트워크가 `user`인 NIC는 빼야 한다(SHALL).

#### Scenario: 폴더와 하위 폴더

- **GIVEN** VM 1은 `/prod`에, VM 2는 `/prod/web`에 있다
- **WHEN** `/prod`를 범위로 셈한다
- **THEN** 두 VM의 NIC를 모두 덮는다
- **AND** `recursive`가 `false`면 VM 1의 NIC만 덮는다

#### Scenario: 네트워크와 보안 그룹

- **GIVEN** VM 1의 NIC 0은 `lan`에 붙고 그룹 `web`을 걸었으며, NIC 1은 `db`에 붙고 그룹이 없다
- **WHEN** 네트워크 `lan` 범위와 그룹 `web` 범위를 셈한다
- **THEN** VM 1에서는 둘 다 NIC 0만 덮는다

#### Scenario: 레이블이 여럿이다

- **WHEN** `labels`에 두 쌍을 적었다
- **THEN** 두 쌍이 모두 같은 값으로 있는 VM만 덮는다

#### Scenario: 템플릿과 사용자 모드 NAT

- **GIVEN** 범위 안에 템플릿과, 네트워크 `lan`·`user`에 NIC를 하나씩 둔 VM이 있다
- **WHEN** 덮는 NIC를 셈한다
- **THEN** 그 VM의 `lan` NIC만 덮는다

### Requirement: 범위는 늘 지금 상태로 다시 셈한다

노드와 리더는 관측을 만든 때의 VM 목록을 굳히지 않고 지금의 VM·폴더·네트워크·보안 그룹으로 기록할 NIC를 셈하며, 가리키던 대상이 지워졌거나 `until`이 된 관측에는 기록할 NIC가 없는 것으로 보아야 한다(SHALL).

#### Scenario: 폴더에 VM이 새로 들어온다

- **GIVEN** `/prod` 범위의 관측이 NIC 3개를 덮는다
- **WHEN** NIC 하나가 `lan`에 붙은 VM을 `/dev`에서 `/prod/web`으로 옮긴다
- **THEN** 관측을 고치지 않아도 NIC 4개를 덮는다

#### Scenario: 가리키던 대상이 지워졌다

- **GIVEN** 관측이 폴더·네트워크·보안 그룹 하나를 가리킨다
- **WHEN** 그 대상이 지워진다
- **THEN** 관측은 남고 덮는 NIC는 0이다

#### Scenario: 끝 시각이 되었다

- **WHEN** 지금이 `until`과 같거나 지난 뒤에 기록할 NIC를 셈한다
- **THEN** 그 관측으로 기록할 NIC는 없다
- **AND** `until`의 순간에 따로 다시 셈하지는 않으므로, 기록은 노드와 리더가 다음에 규칙을 맞출 때(길어야 60초쯤 뒤) 멈춘다

#### Scenario: 폴더나 레이블만 바뀌었다

- **GIVEN** `/prod` 범위의 관측이 켜져 있다
- **WHEN** NIC를 바꾸지 않고 VM을 `/prod`로 옮긴다
- **THEN** 단순 NIC는 노드가 그 변경을 보고 0.5초 모아 다시 셈하고, SDN NIC는 리더가 다음 60초 차례에 따라간다

### Requirement: NIC 하나를 여러 관측이 덮으면 기록할 것을 합친다

노드와 리더는 끝나지 않은 관측 여럿이 한 NIC를 덮으면 `log.allowed`와 `log.denied`를 저마다 하나라도 참일 때 기록해야 한다(SHALL).

#### Scenario: 막힘만과 허용만이 겹친다

- **GIVEN** 한 관측은 VM 1을 `{"allowed": false, "denied": true}`로, 다른 관측은 네트워크 `lan`을 `{"allowed": true, "denied": false}`로 덮는다
- **WHEN** VM 1의 `lan` NIC와 `db` NIC가 기록할 것을 셈한다
- **THEN** `lan` NIC는 허용과 막힘을 모두, `db` NIC는 막힘만 기록한다

### Requirement: 기록만 그룹을 건 NIC는 관측이 없어도 막힘을 기록한다

노드와 리더는 `mode`가 `audit`인 보안 그룹을 하나라도 건 NIC를 덮는 관측이 없어도 `denied`만 기록하는 관측 NIC로 보아야 한다(SHALL).

#### Scenario: 관측이 하나도 없다

- **GIVEN** 관측이 없고 VM 2의 NIC 0이 기록만 그룹 `audit`를 걸었다
- **WHEN** 관측 NIC를 셈한다
- **THEN** 그 NIC 하나만 `{"allowed": false, "denied": true}`로 든다

#### Scenario: 템플릿과 사용자 모드 NAT

- **WHEN** 기록만 그룹을 건 NIC가 템플릿의 것이거나 네트워크가 `user`다
- **THEN** 관측 NIC로 보지 않는다

### Requirement: 리더는 60초마다 관측의 상태를 다시 쓴다

리더는 60초마다 관측의 `status`(덮는 NIC 수 `nics`, 노드마다의 NIC 수와 수집기 값 `nodes`, 끝났는지 `expired`)를 다시 셈해 바뀐 것만 써야 한다(SHALL).

#### Scenario: 범위에 드는 VM이 늘었다

- **GIVEN** 폴더 범위의 관측 `live`의 `status.nics`가 3이다
- **WHEN** NIC 하나를 가진 VM이 그 폴더로 옮겨 온다
- **THEN** 다음 차례에 `status.nics`가 4가 된다

#### Scenario: 노드 줄

- **GIVEN** 덮인 VM 셋 가운데 하나는 상태의 노드가 A이고 배치된 노드는 B, 하나는 상태의 노드 없이 B에 배치되어 있고, 하나는 둘 다 없다
- **WHEN** 상태를 셈한다
- **THEN** 첫째는 상태의 노드 A의 줄에, 둘째는 배치된 노드 B의 줄에 세고, 셋째는 `nics`에만 센다

#### Scenario: 수집기 값

- **GIVEN** 노드 상태에 수집기의 `last_record_ms`와 `sampled_pct`가 있다
- **WHEN** 상태를 셈한다
- **THEN** 그 노드 줄에 같은 값을 옮긴다(그 관측만의 값이 아니라 노드 전체의 값이다)
- **AND** 수집기 상태가 없는 노드의 줄은 앞 값을 잇는다

#### Scenario: 바뀐 것이 없다

- **WHEN** 다시 셈한 상태가 저장된 것과 같다
- **THEN** 쓰지 않는다

#### Scenario: 만든 직후

- **WHEN** NIC 3개를 덮는 폴더 범위의 관측을 만든다
- **THEN** 리더의 차례를 기다리지 않고 201의 답에 `status.nics`가 3으로 있다
- **AND** 감사 로그의 설명은 `flow watch "<이름>": 3 NICs until <until>`이다

#### Scenario: 끝난 관측의 NIC 수

- **GIVEN** NIC 3개를 덮던 폴더 범위의 관측이 끝났다
- **WHEN** 리더가 상태를 다시 셈한다
- **THEN** `status.expired`는 참이고 `status.nics`는 0이 되지 않고 3으로 남는다(노드 줄도 남는다)
- **AND** 지워지기 전에 그 폴더에 NIC 하나를 가진 VM이 들어오면 4가 된다

#### Scenario: 옛 노드가 남아 있다

- **WHEN** 한 노드가 `flow-observe`를 알리지 않아 만들기·바꾸기·지우기가 409다
- **THEN** 이 정리를 아는 리더는 그대로 상태를 쓰고 끝난 관측을 지운다

### Requirement: 끝난 관측은 7일 남긴 뒤 지운다

리더는 `until`이 지난 관측을 `status.expired`를 참으로 두어 남기고, `until`에서 7일이 지나면 지워야 한다(SHALL).

#### Scenario: 막 끝난 관측

- **WHEN** `until`이 1초 전인 관측을 리더가 정리한다
- **THEN** 지우지 않고 `status.expired`를 참으로 쓴다

#### Scenario: 끝난 지 7일이 지났다

- **WHEN** `until`이 7일 전인 관측을 리더가 정리한다
- **THEN** 관측을 지운다

#### Scenario: 정리하는 사이에 다시 켰다

- **GIVEN** 끝난 지 7일이 지난 관측이다
- **WHEN** 리더가 읽은 뒤 지우기 전에 사용자가 `until`을 늘린다
- **THEN** 읽은 `revision`에서만 지우므로 관측이 남고 다음 차례에 다시 본다

#### Scenario: 리더가 아직 정리하지 않았다

- **WHEN** `until`이 막 지난 관측을 리더의 다음 차례 앞에 읽는다
- **THEN** `status.expired`가 아직 없어 `flow watch list`의 STATE는 `watching`이다
- **AND** 웹의 관측 띠는 `until`도 보므로 그 관측을 세지 않는다

### Requirement: CLI는 범위 하나를 이름으로 받아 관측을 만든다

CLI는 `orbivisorctl flow watch create`에서 `--vm`(여럿)·`--folder`·`--network`·`--security-group`·`--label`(여럿) 가운데 꼭 한 종류를 받아 이름과 폴더 경로를 id로 바꿔 보내고, `--days`(1~30, 기본 7)를 지금부터의 `until`로 바꿔야 한다(SHALL).

#### Scenario: 막힘만 기록하는 폴더 관측

- **WHEN** `flow watch create --folder /prod --denied-only --name w1`을 부른다
- **THEN** 본문은 `scope.folder`에 그 폴더의 id, `until`에 지금부터 7일 뒤, `name`에 `w1`, `log`에 `{"allowed": false, "denied": true}`다
- **AND** 만들면 `flow watch w1 created (<n> NICs)`를 찍고, JSON 출력을 고르면 만든 관측을 그대로 찍는다

#### Scenario: 받지 않는 인자

- **WHEN** 범위를 주지 않거나, `--vm`과 `--folder`를 함께 주거나, `--days 31`이거나, `--label novalue`거나, `--network`에 `--no-recursive`를 붙인다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 맨 위 폴더

- **WHEN** `--folder /`를 준다
- **THEN** `give a VM folder, not the root`로 실패한다

#### Scenario: VM이나 레이블을 여럿 준다

- **WHEN** `--vm web-1 --vm web-2`를 주거나 `--label tier=web --label env=prod`를 준다
- **THEN** 앞은 `scope.vms`에 두 VM의 id, 뒤는 `scope.labels` 하나에 두 쌍이 담긴다

#### Scenario: 메모만 준다

- **WHEN** `--network lan --note why`를 준다
- **THEN** 본문에 `note`가 `why`로 있고, 주지 않은 `name`과 `log`는 본문에 없다

#### Scenario: 찾지 못한 이름

- **WHEN** `--network`에 없는 이름을 준다
- **THEN** `POST /flow-watches`를 보내지 않고 실패한다

### Requirement: CLI로 관측을 보고 늘리고 지운다

CLI의 `flow watch` 명령은 `flow watch list`에서 볼 수 있는 관측을 이름·범위·기록할 것·NIC 수·끝 시각·상태·메모의 표로 찍고, `flow watch extend`에서 `until`을 지금부터 `--days`(1~30)일 뒤로 바꾸고, `flow watch delete`에서 관측을 지워야 한다(SHALL).

#### Scenario: 끝난 관측의 줄

- **GIVEN** 레이블 `tier=web` 범위이고 NIC 3개를 덮던 관측 `w1`이 끝났다
- **WHEN** `flow watch list`를 부른다
- **THEN** 그 줄의 SCOPE는 `labels tier=web`, LOG는 `all`, NICS는 `3`, STATE는 `expired`다

#### Scenario: 폴더 범위의 표시

- **WHEN** 폴더 범위의 관측을 목록에 찍는다
- **THEN** 하위 폴더를 덮으면 `folder <id>/…`, 덮지 않으면 `folder <id>`다

#### Scenario: 늘리기

- **GIVEN** 끝까지 20일 남은 관측 `w1`이 있다
- **WHEN** `flow watch extend w1 --days 14`를 부른다
- **THEN** 남은 날에 더하지 않고 지금부터 14일 뒤로 바꾼다
- **AND** `--days 0`은 인자 오류다

#### Scenario: JSON 출력

- **WHEN** `-o json`으로 `flow watch list`·`extend`·`delete`를 부른다
- **THEN** `list`는 관측의 배열을 찍고, `extend`와 `delete`는 그대로 글 한 줄(`flow watch w1 until <시각>`, `flow watch w1 deleted`)을 찍는다

### Requirement: 웹의 관측 카드는 대상·기간·기록할 것이 맞아야 보낸다

웹의 관측 켜기 카드는 범위(VM 하나·폴더·네트워크·보안 그룹)의 대상을 고르지 않았거나, 기간이 1~30의 정수가 아니거나, 기록할 것을 하나도 고르지 않았으면 요청을 보내지 않고 까닭을 보여야 한다(SHALL).

#### Scenario: 대상을 고르지 않았다

- **WHEN** 카드를 열어 대상 없이 만들기를 누른다
- **THEN** 범위의 대상을 고르라는 글이 보이고 `POST /flow-watches`를 보내지 않는다

#### Scenario: 기본값으로 켠다

- **WHEN** 종류를 VM으로 바꾸고 대상에 이름 `web1`을 쳐 Enter를 누른다
- **THEN** 본문은 `scope.vms`에 그 VM의 id 하나, `until`에 7일 뒤, `log`에 둘 다 참이다

#### Scenario: 흐름 화면의 범위로 연다

- **WHEN** `/flows?vm=<id>&create=1`을 연다
- **THEN** 카드가 그 VM을 대상으로 채운 채 열린다
- **AND** 기간 3, 허용 끔, 메모 `  before cutover `로 만들면 `until`은 3일 뒤, `log`는 막힘만, `note`는 앞뒤 빈칸을 뺀 `before cutover`다

#### Scenario: 기간이나 기록할 것이 틀렸다

- **WHEN** 기간이 `0`·`31`·`1.5`이거나 허용과 막힘을 모두 껐다
- **THEN** 까닭이 보이고 보내지 않는다

#### Scenario: 고를 수 있는 대상

- **WHEN** 카드에서 종류마다 대상 목록을 본다
- **THEN** VM 목록에 템플릿이 없고, 폴더 목록에는 VM을 담는 폴더(`vm`·`workspace`)만 있다
- **AND** 레이블 범위, VM 여럿, 하위 폴더를 뺀 폴더는 카드로 만들 수 없다(API와 CLI만)

#### Scenario: VM 화면에서 연다

- **WHEN** VM 상세의 흐름 보기에서 "이 VM 관측"을 누른다
- **THEN** 카드가 그 VM을 대상으로 채운 채 열린다

### Requirement: 웹의 관측 띠는 켜진 관측과 가장 먼저 끝나는 것을 보인다

웹의 관측 띠는 끝나지 않은 관측의 수와 가장 먼저 끝나는 관측의 이름·남은 날(올림, 적어도 1)을 보이고, VM 화면에서는 그 VM을 덮는 관측만 세어야 한다(SHALL).

#### Scenario: 켜진 관측이 둘이다

- **GIVEN** 하루 남짓 남은 `soon`, 10일 남은 `late`, `until`이 지난 `old`, `expired`가 참인 관측 하나가 있다
- **WHEN** 띠를 그린다
- **THEN** 수는 2이고 이름은 `soon`, 남은 날은 2다

#### Scenario: VM 화면

- **GIVEN** 이 VM을 덮는 `prod`와 다른 것을 덮는 `other`가 켜져 있다
- **WHEN** VM 상세의 흐름을 연다
- **THEN** 띠는 `prod` 하나만 센다

#### Scenario: 상한에 걸린 노드

- **GIVEN** 켜진 관측의 `status.nodes` 가운데 `sampled_pct`가 0보다 큰 줄이 있다
- **WHEN** 띠를 그린다
- **THEN** 기록 상한에 걸린 노드가 있다는 글을 함께 보인다

#### Scenario: 켜진 관측이 없다

- **WHEN** 흐름 화면을 켜진 관측 없이 연다
- **THEN** 띠는 켜진 관측이 없다고 하고 관측 켜기 단추를 보인다

#### Scenario: 목록을 다시 읽는다

- **WHEN** 흐름 화면을 열어 두거나 카드로 관측을 켠다
- **THEN** 관측 목록을 60초마다, 그리고 켠 직후에 다시 읽어 띠를 고친다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 관측을 바꾸는 요청은 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/flow_watches.rs::create_flow_watch` `crates/orbivisor-api/src/flow_watches.rs::patch_flow_watch` `crates/orbivisor-api/src/flow_watches.rs::delete_flow_watch` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/flow_watches.rs::mixed_version_clusters_refuse_flow_watches` | 시험 |
| 범위는 다섯 칸 가운데 하나다 | `crates/orbivisor-types/src/flow_watch.rs::kind` `crates/orbivisor-types/src/flow_watch.rs::validate` | `crates/orbivisor-types/src/flow_watch.rs::validation_and_json` `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` | 시험 |
| 범위가 가리키는 대상은 있어야 한다 | `crates/orbivisor-api/src/flow_watches.rs::require_scope` | `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` | 시험 |
| 관측은 30일 안에 끝난다 | `crates/orbivisor-types/src/flow_watch.rs::check_until` `crates/orbivisor-types/src/flow_watch.rs::DEFAULT_WATCH_SECS` `crates/orbivisor-api/src/flow_watches.rs::create_flow_watch` | `crates/orbivisor-types/src/flow_watch.rs::validation_and_json` `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` | 시험 |
| 관측은 허용과 막힘 가운데 하나는 기록한다 | `crates/orbivisor-types/src/flow_watch.rs::validate` `crates/orbivisor-types/src/flow_watch.rs::LogPolicy` | `crates/orbivisor-types/src/flow_watch.rs::validation_and_json` `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` | 시험 |
| 이름이 없으면 서버가 짓는다 | `crates/orbivisor-api/src/flow_watches.rs::default_name` `crates/orbivisor-api/src/flow_watches.rs::create_flow_watch` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-api/src/flow_watches.rs::upkeep_plan` `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` | 시험 |
| 만들려면 범위의 VM마다 흐름 권한이 있어야 한다 | `crates/orbivisor-api/src/flow_watches.rs::require_scope` `crates/orbivisor-types/src/flow_watch.rs::watch_vms` `crates/orbivisor-api/src/authz/mod.rs::require` `crates/orbivisor-api/src/authz/mod.rs::require_in_folder` | `crates/orbivisor-api/tests/flow_watches.rs::network_flows_is_required_per_vm` `crates/orbivisor-types/src/flow_watch.rs::status_counts_nodes_and_vms` | 시험 |
| 범위의 VM을 모두 볼 수 있는 관측만 보인다 | `crates/orbivisor-api/src/flow_watches.rs::visible` `crates/orbivisor-api/src/flow_watches.rs::list_flow_watches` `crates/orbivisor-api/src/flow_watches.rs::find` | `crates/orbivisor-api/tests/flow_watches.rs::network_flows_is_required_per_vm` | 시험 |
| 울타리 토큰은 울타리 레이블이 붙은 관측만 바꾼다 | `crates/orbivisor-api/src/fence.rs::label_new` `crates/orbivisor-api/src/fence.rs::require_inside` `crates/orbivisor-api/src/flow_watches.rs::patch_flow_watch` `crates/orbivisor-api/src/flow_watches.rs::delete_flow_watch` | `crates/orbivisor-api/tests/flow_watches.rs::a_fenced_token_watches_only_inside_its_fence` | 시험 |
| 관측의 수와 덮는 NIC에는 상한이 있다 | `crates/orbivisor-api/src/flow_watches.rs::check_limits` `crates/orbivisor-types/src/flow_watch.rs::MAX_FLOW_WATCHES` `crates/orbivisor-types/src/flow_watch.rs::MAX_OBSERVED_NICS` `crates/orbivisor-types/src/flow_watch.rs::MAX_STORED_FLOW_WATCHES` | `crates/orbivisor-api/tests/flow_watches.rs::flow_watches_are_limited` `crates/orbivisor-api/src/flow_watches.rs::nic_limit` | 시험 |
| 바꿀 수 있는 것은 끝 시각과 메모다 | `crates/orbivisor-api/src/flow_watches.rs::FlowWatchPatch` `crates/orbivisor-api/src/flow_watches.rs::patch_flow_watch` | `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` `crates/orbivisor-api/tests/flow_watches.rs::flow_watches_are_limited` `crates/orbivisor-api/src/flow_watches.rs::nic_limit` | 시험 |
| 다른 쓰기와 겹치면 판을 견준다 | `crates/orbivisor-api/src/flow_watches.rs::patch_flow_watch` `crates/orbivisor-api/src/flow_watches.rs::delete_flow_watch` `crates/orbivisor-api/src/resources.rs::if_match` | — | 코드 |
| 관측을 지워도 남긴 흐름은 남는다 | `crates/orbivisor-api/src/flow_watches.rs::delete_flow_watch` | — | 코드 |
| 범위의 종류가 덮는 NIC를 정한다 | `crates/orbivisor-types/src/flow_watch.rs::watch_nics` `crates/orbivisor-types/src/flow_watch.rs::Matcher` `crates/orbivisor-types/src/flow_watch.rs::within` | `crates/orbivisor-types/src/flow_watch.rs::observed_nics_table` | 시험 |
| 범위는 늘 지금 상태로 다시 셈한다 | `crates/orbivisor-types/src/flow_watch.rs::observed_nics` `crates/orbivisor-types/src/flow_watch.rs::watch_nics` `crates/orbivisord/src/firewall.rs::observed` `crates/orbivisord/src/firewall.rs::firewall_changed` `crates/orbivisor-api/src/ovn_sync/mod.rs::changed` `crates/orbivisor-api/src/ovn_sync/nb.rs::VmInputs` | `crates/orbivisor-types/src/flow_watch.rs::scope_follows_the_cluster_and_expires` `crates/orbivisor-types/src/flow_watch.rs::observed_nics_table` | 시험 |
| NIC 하나를 여러 관측이 덮으면 기록할 것을 합친다 | `crates/orbivisor-types/src/flow_watch.rs::observed_nics` `crates/orbivisor-types/src/flow_watch.rs::union` | `crates/orbivisor-types/src/flow_watch.rs::observed_nics_table` | 시험 |
| 기록만 그룹을 건 NIC는 관측이 없어도 막힘을 기록한다 | `crates/orbivisor-types/src/flow_watch.rs::observed_nics` `crates/orbivisord/src/firewall.rs::observed` | `crates/orbivisor-types/src/flow_watch.rs::observed_nics_table` `crates/orbivisord/src/firewall.rs::observed_follows_watches_and_audit_groups` | 시험 |
| 리더는 60초마다 관측의 상태를 다시 쓴다 | `crates/orbivisor-api/src/flow_watches.rs::upkeep` `crates/orbivisor-api/src/flow_watches.rs::plan_upkeep` `crates/orbivisor-api/src/flow_watches.rs::STATUS_EVERY` `crates/orbivisor-types/src/flow_watch.rs::watch_status` `crates/orbivisor-types/src/flow_watch.rs::fill_collector` `crates/orbivisor-api/src/flow_watches.rs::create_flow_watch` | `crates/orbivisor-api/tests/flow_watches.rs::the_janitor_keeps_flow_watch_status` `crates/orbivisor-api/tests/flow_watches.rs::a_flow_watch_is_created_extended_and_deleted` `crates/orbivisor-api/src/flow_watches.rs::upkeep_plan` `crates/orbivisor-types/src/flow_watch.rs::status_counts_nodes_and_vms` | 시험 |
| 끝난 관측은 7일 남긴 뒤 지운다 | `crates/orbivisor-api/src/flow_watches.rs::plan_upkeep` `crates/orbivisor-types/src/flow_watch.rs::EXPIRED_KEEP_SECS` | `crates/orbivisor-api/src/flow_watches.rs::upkeep_plan` `crates/orbivisor-api/tests/flow_watches.rs::the_janitor_keeps_flow_watch_status` | 시험 |
| CLI는 범위 하나를 이름으로 받아 관측을 만든다 | `crates/orbivisorctl/src/flow.rs::CreateArgs` `crates/orbivisorctl/src/flow.rs::ScopeArgs` `crates/orbivisorctl/src/flow.rs::scope` `crates/orbivisorctl/src/flow.rs::create_body` | `crates/orbivisorctl/src/flow.rs::parsing` `crates/orbivisorctl/src/flow.rs::body_and_rows` | 시험 |
| CLI로 관측을 보고 늘리고 지운다 | `crates/orbivisorctl/src/flow.rs::flow` `crates/orbivisorctl/src/flow.rs::row` `crates/orbivisorctl/src/flow.rs::scope_cell` | `crates/orbivisorctl/src/flow.rs::body_and_rows` `crates/orbivisorctl/src/flow.rs::parsing` | 시험 |
| 웹의 관측 카드는 대상·기간·기록할 것이 맞아야 보낸다 | `web/src/flows/create/WatchCard.tsx::WatchCard` `web/src/flows/create/WatchCard.tsx::watchBody` `web/src/flows/create/target.tsx::scopeOfTarget` `web/src/flows/scope.tsx::MAX_WATCH_DAYS` `web/src/flows/scope.tsx::useScopeTargets` `web/src/flows/model.ts::watchScopeOf` `web/src/flows/VmFlowsView.tsx::VmFlowsView` | `web/src/flows/FlowsPage.test.tsx` | 시험 |
| 웹의 관측 띠는 켜진 관측과 가장 먼저 끝나는 것을 보인다 | `web/src/flows/model.ts::watchSummary` `web/src/flows/model.ts::watchCovers` `web/src/flows/bands.tsx::WatchBand` `web/src/flows/VmFlowsView.tsx::VmFlowsView` `web/src/flows/api.ts::useFlowWatches` `web/src/flows/api.ts::useCreateWatch` | `web/src/flows/model.test.ts` `web/src/flows/FlowsPage.test.tsx` `web/src/vms/VmMetrics.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-flow-sg-design.md` 5절·12절·14.1절이 리소스·권한·기능 표시를 정했고, 계획 89의 단계 89-2가
  만들었다. 그 단계의 리뷰 1이 남겨 둔 끝난 관측까지 256개라는 상한과 구독 사건의 거르기를 더했다. 단계 89-3·89-4가 수집기 값과 기록만 그룹을
  이었고, 웹의 관측 대화상자는 뒤의 만들기 개편에서 빠른 카드로 바뀌었다.
- **실기 확인**: 계획 89의 마무리 기록은 실험실에서 관측을 켜고 지우는 흐름을 통과로 적었다. 이 capability의 동작을 실제 장비에서 확인하지
  못했다고 적은 곳은 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/flows.md` 관측 켜기 — 만들기 본문이 `{name?, spec: {scope, until, log, note?}}`다 — 코드는 `spec` 없이 `scope`·`until`·`log`·`note`를
    `name`·`labels`와 나란히 받고, 모르는 칸인 `spec`은 400이다.
  - 같은 절 — 웹에 "관측 n개 · NIC n개" 띠와 **관측** 서랍이 있다 — 띠는 켜진 수와 가장 먼저 끝나는 관측의 남은 날을 보이고 NIC 수는 보이지
    않는다. 켜기는 서랍이 아니라 목록 위의 카드이고, 관측의 목록·늘리기·지우기는 웹에서 찾지 못했다(API와 CLI만).
  - 계획 89의 완료 기준 — `network.flows`가 없으면 흐름·관측·제안이 403이다 — 관측의 목록은 200에 빈 목록이고 하나 읽기·바꾸기·지우기는
    404다. 403은 만들기뿐이다.
  - 설계 5.1절 — 상한은 관측 64개와 NIC 5,000이다 — 코드에는 끝난 것까지 256개라는 상한이 더 있다(안내서에는 있다).
  - `docs/guide/flows.md` 쓸 수 있는 때와 권한, 설계 14.3절 — 섞인 판에서는 새 끝점이 409다 — 관측의 목록과 하나 읽기는 기능을 보지 않아 200이다.
  - `docs/guide/flows.md` 관측 켜기의 명령 예 — `--name` 없이 만든 뒤 `fl-shop`을 늘리고 지운다 — 이름을 주지 않으면 `watch-<8자>`라 `fl-shop`은 404다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 관측을 바꾸는 요청은 모든 노드가 기능을 알릴 때만 받는다: "옛 노드가 있을 때의 읽기"의 목록(하나 읽기만 단언한다).
  - 범위는 다섯 칸 가운데 하나다: "한도를 넘었다". "모르는 칸"은 타입의 풀기 실패와 `PATCH`의 400만 단언한다.
  - 범위가 가리키는 대상은 있어야 한다: "없는 네트워크나 보안 그룹", "VM을 담지 못하는 폴더", "이름으로 적었다".
  - 관측은 허용과 막힘 가운데 하나는 기록한다: "빈 메모". "긴 메모"는 타입 검사만 단언한다.
  - 이름이 없으면 서버가 짓는다: "받지 않는 이름". "같은 이름"은 상태 409만 단언하고 코드 `name_taken`은 보지 않는다.
  - 만들려면 범위의 VM마다 흐름 권한이 있어야 한다: "읽을 수만 있는 VM", "범위에 드는 VM이 아직 없다"(시험은 관리자로만 만든다). "템플릿과 NIC 없는
    VM"은 권한을 볼 VM의 목록만 단언한다.
  - 범위의 VM을 모두 볼 수 있는 관측만 보인다: 볼 수 없는 관측의 `PATCH`, "남이 만든 관측", "범위가 나중에 권한 밖 VM을 덮었다".
  - 울타리 토큰은 울타리 레이블이 붙은 관측만 바꾼다: "다른 값의 울타리 레이블"(울타리 함수의 단위 시험만 있다), 울타리 밖 관측의 `PATCH`, "관리자가
    울타리 레이블을 붙여 준 관측".
  - 바꿀 수 있는 것은 끝 시각과 메모다: 이른 시각으로 줄이기, "메모를 지운다"(빈 메모를 보내지만 없어졌는지는 보지 않는다), `log`·`labels`·`name`을 담은
    본문, "끝난 관측을 다시 켰다", "끝난 관측의 메모만 바꾼다", "바뀌는 것이 없다", 감사 설명. "남겨 둔 관측이 256개일 때 다시 켠다"는 상한 함수만
    단언한다.
  - 범위의 종류가 덮는 NIC를 정한다: "레이블이 여럿이다"(시험은 한 쌍이다).
  - 범위는 늘 지금 상태로 다시 셈한다: "끝 시각이 되었다"의 기록이 멈추는 때, "폴더나 레이블만 바뀌었다".
  - 기록만 그룹을 건 NIC는 관측이 없어도 막힘을 기록한다: "템플릿과 사용자 모드 NAT".
  - 리더는 60초마다 관측의 상태를 다시 쓴다: 60초라는 간격(정리 작업이 10초마다 깨어 60초가 지났는지 보므로 실제로는 60~70초이고, 새 리더는 첫 차례에
    바로 셈한다), "노드 줄"의 상태의 노드가 배치된 노드를 이기는 것과 노드가 없는 VM, "만든 직후"의 감사 설명, "끝난 관측의 NIC 수", "옛 노드가 남아
    있다".
  - 끝난 관측은 7일 남긴 뒤 지운다: "정리하는 사이에 다시 켰다", "리더가 아직 정리하지 않았다"의 CLI 쪽.
  - CLI는 범위 하나를 이름으로 받아 관측을 만든다: 이름을 id로 바꾸기, 만든 뒤의 출력, "맨 위 폴더", "찾지 못한 이름". "VM이나 레이블을 여럿 준다"는
    인자 풀기만 단언한다.
  - CLI로 관측을 보고 늘리고 지운다: "늘리기"의 요청과 출력, 지우기(인자 풀기만 단언한다), "JSON 출력".
  - 웹의 관측 카드는 대상·기간·기록할 것이 맞아야 보낸다: "기간이나 기록할 것이 틀렸다", "고를 수 있는 대상", "VM 화면에서 연다".
  - 웹의 관측 띠는 켜진 관측과 가장 먼저 끝나는 것을 보인다: "상한에 걸린 노드"의 글(셈만 단언한다), "켜진 관측이 없다"의 띠 안 단추, "목록을 다시
    읽는다".
- **다루지 않는 것**:
  - 기능 `flow-observe`와 권한 `network.flows`, 흐름의 조회·화면 `/flows`·경보 — `flow-observe`
  - 관측 NIC의 기록 줄과 상한, 수집기, 상대 풀기, 노드의 보관과 보존 기간 — `flow-collect`
  - 제안의 범위와, 제안을 적용할 때 만드는 막힘만의 지켜보기 관측 — `flow-suggestions`
  - 울타리 토큰이 만들 수 있는 범위(`vms`와 울타리 레이블을 담은 `labels`만)와 쓸 수 있는 경로 — `api-tokens`
  - 관측 변경의 구독과 사건 거르기 — `watch-stream`
  - 기록만 모드가 판정에 미치는 것과 규칙을 다시 넣는 때 — `security-group-enforcement`, 규칙 맞은 수 — `security-groups`
  - 내장 역할의 권한과 섞인 판의 역할 쓰기 — `permissions`, 권한의 셈 — `effective-permissions`
  - 관측이 가리키는 폴더를 지우기 — `folders`, 공간으로 바꾸기와 합치기 — `folder-spaces`
  - 감사 기록의 공통 규칙 — `audit-recording`, 노드의 기능 표시 — `version-compat`
  - 관측의 변경이 설정 이력에 남지 않는 것 — `config-history`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 덮는 VM이 없는 관측은 남이 만든 것도 보이고 바뀌고 지워진다. 지금 동작 — 레이블·네트워크·보안 그룹 범위에 드는 VM이 지금 없거나, `vms`의
    VM이 모두 지워졌거나, 가리키던 네트워크·그룹이 지워지면 어디엔가 `network.flows`가 있는 사람은 관리자가 만든 관측도 범위와 메모를 읽고 바꾸고 지울 수
    있다. 폴더 범위는 폴더 자리의 권한을 따로 보므로 들지 않는다. 의심하는 까닭 — 계획 89의 단계 기록은 보기·바꾸기·지우기를 범위의 VM마다 권한이 있는
    관측으로 정하면서 빈 범위를 다루지 않았고, 같은 단계의 리뷰는 폴더 권한만 있는 사용자가 남의 범위와 메모를 본 것을 고쳤다(빈 범위로 만드는 것은 그
    기록이 받아들였다). 앵커 — `crates/orbivisor-api/src/flow_watches.rs::visible`, `crates/orbivisor-api/src/flow_watches.rs::find`.
  - 대장 `Q-923`: 볼 수 없는 VM을 범위로 덮으면 404 글에 그 이름이 담긴다.
  - 결함 의심: VM을 담지 못하는 폴더를 적으면 권한을 보기 전에 폴더 이름이 든 400으로 답한다. 지금 동작 — 어디엔가 `network.flows`가 있으면 볼 수 없는
    폴더의 이름이 나온다. 의심하는 까닭 — 같은 함수의 다른 폴더 답은 보낸 id만 담는다. `Q-923`은 권한 확인의 404 글이 뿌리이고 이것은 종류를 권한보다
    먼저 보는 차례가 뿌리라 따로 고쳐야 한다. 앵커 — `crates/orbivisor-api/src/flow_watches.rs::require_scope`.
  - 결함 의심: 노드 줄이 없는 관측이 켜져 있으면 웹의 흐름 화면이 오류 화면이 될 수 있다. 지금 동작 — 서버는 `status.nodes`가 비면 칸을 빼고 답하는데
    (덮는 NIC가 없거나, 덮은 VM에 노드가 없을 때) 웹의 띠 셈은 켜진 관측마다 그 칸을 있는 것으로 읽는다. `/flows`는 볼 수 있는 켜진 관측 가운데 하나만
    그래도, VM 상세의 흐름 보기는 그 VM을 덮는 관측이 그럴 때 걸린다. 의심하는 까닭 — 생성된 타입은 그 칸이 늘 있다고 하고, 웹 시험의 관측은 모두 빈
    목록을 넣어 이 꼴을 보지 않는다. 화면에서 본 것은 아니다. 앵커 — `web/src/flows/model.ts::watchSummary`,
    `crates/orbivisor-types/src/flow_watch.rs::FlowWatchStatus`.
  - 결함 의심: 관측 목록을 읽지 못해도 띠는 켜진 관측이 없다고 한다. 지금 동작 — 띠는 읽는 중인지만 보고, 실패하면 빈 목록으로 셈한다. 의심하는 까닭 —
    같은 화면의 표는 목록을 읽었을 때만 관측이 꺼져 있다고 한다. 앵커 — `web/src/flows/bands.tsx::WatchBand`, `web/src/flows/FlowsPage.tsx::FlowsPage`.
  - 결함 의심: VM 화면의 띠가 서버가 덮지 않는 VM도 덮인 것으로 센다. 지금 동작 — `vms`·`folder`·`labels` 범위에서 NIC가 없거나 `user` NIC뿐인 VM을, 어느
    범위에서든 템플릿을 빼지 않는다. 의심하는 까닭 — 함수의 주석과 계획 89는 서버의 범위 풀이와 같은 규칙이라고 적었다. 앵커 —
    `web/src/flows/model.ts::watchCovers`, `crates/orbivisor-types/src/flow_watch.rs::watch_nics`.
  - 의문: 볼 수 없는 대상과 없는 대상의 답이 다르다. 없는 VM·폴더는 400, 볼 수 없는 것은 404이고, 네트워크와 보안 그룹은 있는지만 본다. 계획 89의 단계
    기록이 두 답을 저마다 정했지만 둘을 견주면 그 id가 있는지 드러난다는 것은 다루지 않았다(대장 `Q-779`와 증상이 같고 자리가 다르다). 앵커 —
    `crates/orbivisor-api/src/flow_watches.rs::require_scope`.
  - 의문(대장 `Q-808`): 합쳐서 지운 폴더를 가리키던 관측은 따라오지 않는다.
  - 의문: NIC 상한 5,000은 만들 때(제안 적용의 지켜보기 관측도)와 끝난 관측을 다시 켤 때만 본다. 범위에 드는 NIC가 나중에 늘어 넘는 것은 막거나 알리지
    않고, 켜진 관측의 `until`을 늘릴 때도 보지 않는다. 앵커 — `crates/orbivisor-api/src/flow_watches.rs::check_limits`,
    `crates/orbivisor-api/src/flow_watches.rs::plan_upkeep`, `crates/orbivisor-api/src/flow_apply.rs::watch`.
  - 의문: 상한의 셈과 쓰기를 줄 세우는 잠금은 노드 안의 것이다. 두 노드가 함께 만들기를 받으면 상한을 조금 넘을 수 있어 보인다. 앵커 —
    `crates/orbivisor-api/src/flow_watches.rs::create_flow_watch`, `crates/orbivisor-api/src/state.rs::AppState`.
  - 의문: 리더의 상태 쓰기도 `revision`을 올린다. 흐름이 기록되는 동안에는 노드 줄의 `last_record_ms`가 바뀌어 `revision`이 60초마다 오를 수 있으므로,
    조금 전에 읽은 값을 `If-Match`로 준 바꾸기와 지우기가 사람이 바꾼 것이 없어도 412가 될 수 있다. 앵커 —
    `crates/orbivisor-api/src/flow_watches.rs::plan_upkeep`, `crates/orbivisor-types/src/flow_watch.rs::fill_collector`.
  - 의문: 기록되고 있는데도 띠는 켜진 관측이 없다고 할 수 있다. 띠는 볼 수 있는 관측만 세므로, 자기 VM을 덮는 더 넓은 관측이 보이지 않는 사람이나 기록만
    그룹만으로 기록되는 VM에서 그렇다. 앵커 — `web/src/flows/bands.tsx::WatchBand`, `crates/orbivisor-api/src/flow_watches.rs::visible`.
