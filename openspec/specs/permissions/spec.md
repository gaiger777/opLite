# permissions

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 83, 101, 102, 151, 175, 183, 178, 194, 195 · 안내서 `docs/guide/folders.md#권한`

## Purpose

역할은 권한 이름의 묶음이고, grant는 사용자나 로컬 그룹에게 루트·폴더·자원 하나에서 역할을 주는 기록이다. 클러스터 관리자는 사용자 정의 역할을 만들고, 관리자와 폴더를
맡은 위임자는 API·CLI·선언형 문서·Terraform으로 grant를 주고 뺀다. 위임자는 자기가 가진 권한으로 된 역할만 줄 수 있어, 폴더를 맡기는 것이 클러스터 전체를 맡기는 것이 되지
않는다.

## Requirements

### Requirement: 내장 역할은 admin·operator·viewer·auditor 네 종류다

API는 저장하지 않은 내장 역할 `admin`(권한 42개 전부), `operator`(24개), `viewer`(`system.read`·`alert.read`·`cluster.read`)와 조회 권한에 `audit.read`를 더한 `auditor`를 지원해야 한다(SHALL).

#### Scenario: 버킷과 접근 키의 권한을 구별한다

- **WHEN** 운영자와 `storage.allocate`만 추가로 받은 조회자가 버킷을 만든다
- **THEN** 두 사용자 모두 버킷을 만들 수 있으나 키 생성·변경·교체·삭제에 필요한 `bucket.keys`는 운영자에게만 있다

#### Scenario: 조회자 역할을 본다

- **WHEN** `GET /access-roles/viewer`를 부른다
- **THEN** 200이고 `builtin`은 `true`, `revision`은 0, `privileges`는 `["system.read", "alert.read", "cluster.read"]`이며 `id`는 없다

#### Scenario: 운영자 역할에 든 것과 없는 것

- **WHEN** `GET /access-roles/operator`를 부른다
- **THEN** `viewer`의 권한에 `vm.create`·`vm.delete`·`vm.config`·`vm.power`·`vm.console`·`vm.snapshot`·`vm.migrate`·`vm.clone`·`vm.disk`, `backup.create`·`backup.restore`·`backup.delete`·`backup.job`,
  `storage.allocate`, `network.assign`, `network.flows`, `assistant.use`, `gpu.use`, `node_group.assign`, `share.use`, `bucket.keys`가 더 있다
- **AND** `permission.modify`, `inventory.*`, `storage.config`, `network.config`, `alert.manage`, `vm.dedicated`, `vm.export`, `vm.fleet_move`, `backup.file_restore`, `backup.lock`, `node.maintain`, `node.power`,
  `cluster.admin`, `audit.read`, `vm.container`는 없다

#### Scenario: 감사자에게 더해지는 권한

- **WHEN** 내장 `auditor`와 `viewer`의 권한을 비교한다
- **THEN** `auditor`에는 `viewer`의 세 권한과 `audit.read`만 있다
- **AND** `vm.container`는 내장 역할 가운데 `admin`만 가진다

### Requirement: 역할은 로그인한 누구나 본다

API는 권한이 하나도 없는 사용자에게도 `GET /access-roles`와 `GET /access-roles/{key}`에 내장 역할과 모든 사용자 정의 역할의 이름·설명·권한 목록을 답해야 한다(SHALL).

#### Scenario: 위임자가 역할 목록을 읽는다

- **GIVEN** 사용자 정의 역할 `lead`가 있고 alice의 전역 역할은 `none`이다
- **WHEN** alice가 `GET /access-roles`를 부른다
- **THEN** 200이고 `admin`, `operator`, `viewer`, `auditor`, `lead`가 있다

#### Scenario: 없는 역할

- **WHEN** `GET /access-roles/nope`을 부른다
- **THEN** 404 `not_found`다

### Requirement: 역할은 클러스터 관리자만 쓴다

API는 루트의 `cluster.admin`이 없는 사용자의 `POST /access-roles`, `PUT /access-roles/{key}`, `DELETE /access-roles/{key}`를 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 위임자가 역할을 만들려 한다

- **GIVEN** alice는 폴더 `/teamA`에서만 `permission.modify`를 가졌다
- **WHEN** alice가 `{"name": "x", "privileges": ["vm.power"]}`로 `POST /access-roles`를 부른다
- **THEN** 403 `forbidden`이고 역할은 생기지 않는다

### Requirement: 모든 노드가 `folders`를 알려야 역할을 쓰고 grant를 준다

API는 기능 `folders`를 알리지 않은 노드가 하나라도 있으면 역할 만들기·바꾸기와 `POST /grants`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `folders`를 알리지 않은 노드가 하나 있다
- **WHEN** 관리자가 `POST /access-roles`와 `POST /grants`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 줄이는 쪽은 막지 않는다

- **GIVEN** 같은 클러스터에 grant와 쓰이지 않는 사용자 정의 역할이 있다
- **WHEN** 관리자가 그 grant와 역할을 지운다
- **THEN** 둘 다 204다

### Requirement: 기능이 딸린 권한은 모든 노드가 그 기능을 알릴 때만 역할에 넣는다

API는 역할의 권한 목록에 기능이 딸린 권한이 있고 그 기능을 알리지 않은 노드가 있으면, 이름과 목록의 다른 검증보다 먼저 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: USB 장치를 새로 할당하는 권한

- **WHEN** 내장 역할만 있고 별도 권한을 받지 않았다
- **THEN** `admin`에만 `usb.use`가 있다. 새 참조에는 폴더의 사용 권한과 장치 노드의 조회 권한이 모두 필요하다. 기존 참조를 빼는 변경에는 추가 할당 권한 검사를 하지 않는다

#### Scenario: 파일 복원을 모르는 노드가 있다

- **GIVEN** 기능 `file-restore`를 알리지 않은 노드가 있다
- **WHEN** `{"privileges": ["backup.file_restore", "no.such"]}`로 역할을 바꾼다
- **THEN** 모르는 이름의 400이 아니라 409 `cluster_upgrading`이다

#### Scenario: 권한과 기능의 짝

- **WHEN** 역할에 아래 권한을 넣는다
- **THEN** `backup.file_restore`는 `file-restore`, `vm.export`는 `vm-export`, `backup.lock`은 `backup-locks`, `assistant.use`는 `ai-assistant`, `vm.disk`는 `disk-attach`, `network.flows`는 `flow-observe`,
  `vm.fleet_move`는 `fleet-migrate`, `gpu.use`는 `gpu`, `usb.use`는 `usb-redirect`, `audit.read`는 `audit-hardening`, `vm.container`는 `containers`, `share.use`는 `shared-folders`를 모든 노드가 알려야 한다

#### Scenario: 감사 또는 컨테이너 권한을 모르는 노드

- **WHEN** 지원하지 않는 노드가 있는데 새 역할에 `audit.read` 또는 `vm.container`를 넣는다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `audit.read`는 기존 역할을 바꾸거나 토큰의 권한 범위에 넣을 때도 같은 기능을 확인한다

### Requirement: 역할 이름은 리소스 이름 꼴이고 내장 역할의 이름이 아니다

API는 새 역할의 이름이 1~63자의 영문 소문자·숫자·`-`(처음과 끝은 `-`가 아님)가 아니거나, UUID 모양이거나, `admin`·`operator`·`viewer`·`auditor`·`none` 가운데 하나이면 400 `invalid_request`로
거절해야 한다(SHALL).

#### Scenario: 내장 역할의 이름

- **WHEN** 관리자가 이름 `none`으로 역할을 만든다
- **THEN** 400이고 문구는 `"none" is a built-in role name`이다

#### Scenario: 이미 있는 이름

- **GIVEN** 사용자 정의 역할 `lead`가 있다
- **WHEN** 이름 `lead`로 다시 만든다
- **THEN** 409 `name_taken`이다

### Requirement: 역할은 아는 권한을 하나 이상 가진다

API는 권한 목록이 비었거나 모르는 권한 이름이 있거나 설명이 256자를 넘으면 역할 쓰기를 400으로 거절하고, 이미 저장된 역할에 든 모르는 이름은 버리고 읽어야 한다(SHALL).

#### Scenario: 받지 않는 목록

- **WHEN** 역할을 `privileges: []`로, 이어서 `privileges: ["vm.power", "vm.teleport"]`로 만든다
- **THEN** 둘 다 400이고 문구는 차례로 `a role needs at least one privilege`, `unknown privilege "vm.teleport"`다

#### Scenario: 뒤 버전이 더한 권한이 저장돼 있다

- **GIVEN** 저장된 역할의 목록이 `["vm.console", "vm.teleport", "vm.power"]`이고 이 버전은 `vm.teleport`를 모른다
- **WHEN** 역할을 읽는다
- **THEN** `privileges`는 서버의 권한 차례대로 `["vm.power", "vm.console"]`이다
- **AND** 이 역할의 grant는 아는 두 권한만 준다

### Requirement: 내장 역할은 바꾸거나 지울 수 없다

API는 `{key}`가 실제로 내장 역할 `admin`·`operator`·`viewer`·`auditor`를 가리키는 `PUT /access-roles/{key}`와 `DELETE /access-roles/{key}`를 400으로 거절해야 한다(SHALL).

#### Scenario: 관리자 역할을 지우려 한다

- **WHEN** 관리자가 `DELETE /access-roles/admin`을 부른다
- **THEN** 400이고 문구는 `built-in roles cannot be changed`다

### Requirement: 역할을 바꾸면 그 역할의 모든 grant가 바뀐다

API는 `PUT /access-roles/{key}`에서 권한 목록과 설명을 본문의 값으로 통째로 바꾸고, grant를 고치지 않아도 그 역할로 준 모든 grant가 다음 확인부터 새 목록을 주게 해야 한다(SHALL).

#### Scenario: 권한을 줄인다

- **GIVEN** 역할 `lead`(`vm.power`, `vm.console`)로 폴더 둘에 grant를 주었다
- **WHEN** 관리자가 `{"privileges": ["vm.power"]}`로 `PUT /access-roles/lead`를 부른다
- **THEN** 200이고 두 grant의 주체는 그 폴더에서 `vm.console`을 잃는다
- **AND** 본문에 없는 `description`은 빈 글이 되고 역할의 레이블은 그대로다

#### Scenario: 읽은 뒤 다른 사람이 바꿨다

- **GIVEN** 리비전 7에서 읽은 역할을 다른 관리자가 먼저 바꿨다
- **WHEN** `If-Match: 7`로 `PUT`한다
- **THEN** 412 `revision_mismatch`다
- **AND** `DELETE`도 같지만, 그 역할을 쓰는 grant가 있으면 리비전을 보기 전에 409 `role_in_use`다

### Requirement: grant가 쓰는 역할은 지울 수 없다

API는 그 역할을 주는 grant가 하나라도 있으면 `DELETE /access-roles/{key}`를 409 `role_in_use`로 거절해야 한다(SHALL).

#### Scenario: grant가 하나 남아 있다

- **GIVEN** 역할 `lead`를 주는 grant가 하나다
- **WHEN** 관리자가 `DELETE /access-roles/lead`를 부른다
- **THEN** 409 `role_in_use`이고 문구는 `role "lead" is used by 1 grant(s); remove them first`다

### Requirement: grant는 주체와 역할과 대상 하나씩이고 기본으로 아래로 내려간다

API는 `POST /grants`에서 사용자나 로컬 그룹인 `principal`, 내장이나 사용자 정의인 `role`, 루트·폴더·자원인 `target`을 받고, `propagate`가 없으면 `true`로 보아야 한다(SHALL).

#### Scenario: 네트워크 자원에 따른 권한 범위

- **WHEN** 올린 인증서와 포트 미러링을 조회하거나 바꾼다
- **THEN** `tls-certificate` 생성은 네트워크 폴더의 `network.config`, 개별 읽기는 객체 읽기 권한, 변경·삭제는 해당 객체의 `network.config`를 확인하고 네트워크 폴더의 권한을 반영한다
- **AND** 미러링의 전역 조회는 루트 `cluster.read`, 작성·변경·삭제는 루트 `cluster.admin`, VM별 조회는 해당 VM 읽기 권한을 요구한다

#### Scenario: 폴더에 준다

- **WHEN** 관리자가 `principal: {"type": "group", "id": …}`, `role: {"type": "builtin", "role": "operator"}`, `target: {"type": "folder", "id": …}`로 `POST /grants`를 부른다
- **THEN** 201이고 답은 `name`이 자기 id와 같은 새 grant이며, 기본값인 `propagate`는 답에 나오지 않는다

#### Scenario: 받지 않는 역할과 대상

- **WHEN** 역할을 `none`으로 하거나, 대상을 `volume`이나 `backup` 종류의 자원으로 한다
- **THEN** 400 `invalid_request`다
- **AND** 자원 대상은 `vm`, `network`, `router`, `floating-ip`, `load-balancer`, `tls-certificate`, `network-migration`, `security-group`, `storage-pool`, `shared-folder`, `s3-bucket`, `node`, `node-group`만 받는다

#### Scenario: 같은 grant를 다시 준다

- **GIVEN** alice가 폴더 `/teamB`에서 역할 `escal`을 `propagate: false`로 받았다
- **WHEN** 주체·역할·대상·`propagate`가 모두 같은 grant를 다시 준다
- **THEN** 201이고 id가 다른 grant가 하나 더 생긴다

### Requirement: 없는 주체와 역할은 400이고 없거나 볼 수 없는 대상은 404다

API는 `POST /grants`의 사용자·그룹·사용자 정의 역할이 없으면 400으로, 대상 폴더나 자원이 없거나 요청한 사람이 볼 수 없으면 404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 없는 사용자

- **WHEN** 관리자가 없는 사용자 id를 주체로 준다
- **THEN** 400이고 문구는 `user <id> not found`다

#### Scenario: 볼 수 없는 폴더

- **GIVEN** alice는 `/teamA`만 볼 수 있다
- **WHEN** alice가 `/teamB`의 id를 대상으로 준다
- **THEN** 폴더가 없을 때와 같은 404 `folder <id> not found`다

### Requirement: 루트 grant는 `cluster.admin`이, 그 밖은 대상의 `permission.modify`가 있어야 준다

API는 대상이 루트이면 루트의 `cluster.admin`을, 폴더나 자원이면 그 대상의 `permission.modify`를 요구하고, 전역 역할이나 grant로 볼 수 있는 대상에 그 권한이 없으면 403 `forbidden`으로 거절해야
한다(SHALL).

#### Scenario: 위임자가 루트에 준다

- **GIVEN** alice는 폴더 `/teamA`에서 `permission.modify`를 가졌다
- **WHEN** alice가 대상 `root`에 `viewer`를 준다
- **THEN** 403 `forbidden`이다

#### Scenario: 볼 수만 있는 폴더에 준다

- **GIVEN** alice는 `/teamA`에서 `operator`라 폴더를 볼 수 있지만 `permission.modify`는 없다
- **WHEN** alice가 그 폴더에 `viewer`를 준다
- **THEN** 404가 아니라 403 `forbidden`이다

### Requirement: grant가 닿는 모든 곳에서 자기가 가진 권한만 준다

API는 역할의 권한(폴더·자원이면 `permission.modify`도) 가운데 요청한 사람이 대상에서, 아래로 내려가는 grant이면 그 아래 모두에서도 가지지 않은 것이 있으면 403 `forbidden`으로
거절하고 모자란 권한의 이름을 답해야 한다(SHALL).

#### Scenario: 자기보다 넓은 역할

- **GIVEN** alice는 `/teamA`에서 `operator`이고 `permission.modify`가 있다
- **WHEN** alice가 그 폴더에 `admin`을 준다
- **THEN** 403이고 문구는 `cannot grant privileges you do not hold: `로 시작해 모자란 권한을 늘어놓는다
- **AND** `operator`를 주는 것은 201이다

#### Scenario: 폴더 자체에만 받은 권한을 아래로 넓힌다

- **GIVEN** alice는 `/teamB`에서 `permission.modify`·`vm.delete`가 든 역할을 `propagate: false`로 받았다
- **WHEN** alice가 같은 역할을 같은 폴더에 `propagate: true`로 준다
- **THEN** 403이고 문구는 `cannot grant privileges you do not hold everywhere inside: `로 시작하며 `vm.delete`가 있다
- **AND** `propagate: false`로 주는 것은 201이다

#### Scenario: 루트에서 아래로 넓힌다

- **GIVEN** 사용자의 권한은 루트에서 `propagate: false`로 받은 `admin` 하나뿐이다
- **WHEN** 루트에 `admin`을 `propagate: true`로 준다
- **THEN** 403이고 문구는 `cannot grant privileges you do not hold everywhere below: `로 시작한다

#### Scenario: 범위 있는 토큰으로 준다

- **GIVEN** alice는 `/teamA`와 `/teamB`에서 `operator`이고 `permission.modify`가 있으며, 토큰의 범위는 `/teamA`의 `permission.modify`와 `vm.power`다
- **WHEN** 그 토큰으로 `/teamA`에 `operator`를, 이어서 `vm.power`만 든 역할을 준다
- **THEN** 가진 권한을 토큰 범위로 좁혀 보아, 앞은 403 `cannot grant privileges you do not hold: …`이고 뒤는 201이다
- **AND** 범위 밖인 `/teamB`에 주면 404다

### Requirement: 미리 확인은 같은 검사를 하고 쓰지 않는다

API는 `POST /grants?dry_run=true`에서 실제로 줄 때와 같은 검사를 하고, 지나면 grant를 저장하지 않고 200과 `revision`이 0인 grant를, 아니면 같은 오류를 답해야 한다(SHALL).

#### Scenario: 줄 수 있다

- **GIVEN** carol은 `/team-a`에서 `operator`이고 `permission.modify`가 있다
- **WHEN** carol이 그 폴더에 `viewer`를 `dry_run=true`로 준다
- **THEN** 200이고 `revision`은 0이며 grant의 수는 그대로다

#### Scenario: 줄 수 없다

- **WHEN** carol이 `admin`을, 이어서 볼 수 없는 폴더에 `viewer`를 `dry_run=true`로 준다
- **THEN** 앞은 403과 `cannot grant privileges you do not hold`, 뒤는 404다

### Requirement: grant는 클러스터에 10,000개까지다

API는 grant가 이미 10,000개 이상이면 `POST /grants`를 409 `too_many_grants`로 거절해야 한다(SHALL).

#### Scenario: 상한에 닿았다

- **GIVEN** 클러스터에 grant가 10,000개 있다
- **WHEN** 관리자가 하나를 더 준다
- **THEN** 409 `too_many_grants`이고 문구는 `a cluster can have at most 10000 grants`다

### Requirement: 빼기는 주기와 같은 규칙을 따른다

API는 `DELETE /grants/{id}`를, 요청한 사람이 볼 수 없는 grant이면 404로, 그 grant를 줄 수 없는 사람이면 주기와 같은 403으로 거절하고, 아니면 지운 뒤 204로 답해야 한다(SHALL).

#### Scenario: 자기보다 넓은 grant를 뺀다

- **GIVEN** alice는 `/teamB` 자체에만 `permission.modify`가 있고, 관리자가 bob에게 `/teamB`의 `viewer`를 아래로 내려가게 주었다
- **WHEN** alice가 bob의 grant를 지운다
- **THEN** 403 `forbidden`이고 grant는 남는다
- **AND** alice가 자기가 준 `propagate: false`인 grant를 지우면 204다

#### Scenario: 대상이 이미 없다

- **GIVEN** 지운 폴더를 가리키는 grant가 정리되기 전이다
- **WHEN** 그 grant의 주체가 지우려 한다
- **THEN** 루트의 `cluster.admin`이 없으면 403이고, 있으면 204다

#### Scenario: 역할이 이미 없다

- **GIVEN** 없는 사용자 정의 역할을 가리키는 grant가 폴더에 남아 있다
- **WHEN** 그 폴더 자체와 그 안 모두에서 `permission.modify`가 있는 사람이 지운다
- **THEN** 역할의 권한을 빈 것으로 보아 204다

### Requirement: grant는 자기 것과 다스리는 대상의 것만 보인다

API는 `GET /grants`와 `GET /grants/{id}`에서 루트의 `cluster.admin`이 있으면 모든 grant를, 없으면 자기나 자기 그룹이 주체인 것과 대상에서 `permission.modify`가 있는 것만 보여야
한다(SHALL).

#### Scenario: 폴더 사용자의 목록

- **GIVEN** alice가 든 그룹은 grant 셋을 받았고, alice는 어디에도 `permission.modify`가 없으며, 다른 사용자의 grant도 있다
- **WHEN** alice가 `GET /grants`를 부른다
- **THEN** 200이고 자기 그룹의 셋만 있다

#### Scenario: 남의 grant 하나를 읽는다

- **WHEN** alice가 볼 수 없는 grant의 id로 `GET /grants/{id}`를 부른다
- **THEN** 없는 grant와 같은 404 `not_found`다

#### Scenario: 대상이 없어진 grant

- **GIVEN** 지운 자원을 가리키는 다른 사람의 grant가 남아 있다
- **WHEN** 루트의 `permission.modify`가 없는 위임자가 목록을 읽는다
- **THEN** 그 grant는 없다

#### Scenario: 범위 있는 토큰의 목록

- **GIVEN** alice와 alice의 그룹이 `/teamA`와 `/teamB`에서 grant를 받았고, 토큰의 범위는 `/teamA`뿐이다
- **WHEN** 그 토큰으로 `GET /grants`를 부른다
- **THEN** alice와 그 그룹이 주체인 grant는 범위 밖인 `/teamB`의 것까지 보인다

### Requirement: grant 목록은 대상과 주체로 좁힌다

API는 `GET /grants`의 `target`(`root`, `folder/<id>`, 또는 `vm`·`network`·`storage-pool`·`router`·`floating-ip`·`load-balancer`·`tls-certificate`·`network-migration`·`shared-folder`·`s3-bucket`의 `<종류>/<id>`)과 `principal`(`user/<id>`,
`group/<id>`)에 정확히 맞는 grant만 답하고, 꼴이 다른 값은 400으로 거절해야 한다(SHALL).

#### Scenario: 버킷을 직접 지정한 권한

- **WHEN** `target=s3-bucket/<id>`로 좁힌다
- **THEN** 버킷에 직접 부여한 권한을 반환한다. 선언형 `Grant`에서도 버킷을 대상으로 지정할 수 있다

#### Scenario: 폴더 하나의 grant

- **GIVEN** `/teamA`와 그 하위 폴더 `/teamA/prod`에 grant가 하나씩 있다
- **WHEN** 관리자가 `GET /grants?target=folder/<teamA의 id>`를 부른다
- **THEN** `/teamA`에 직접 건 것 하나만 있다

#### Scenario: 공유 폴더에 직접 준 역할

- **WHEN** 관리자가 `GET /grants?target=shared-folder/<공유 폴더 id>`를 부른다
- **THEN** 그 공유 폴더에 직접 준 grant만 보인다. 상위 공간에 준 grant는 빠진다

#### Scenario: 이름이나 모르는 종류

- **WHEN** `target=vm/web`, `target=volume/<id>`, `principal=alice`를 차례로 준다
- **THEN** 모두 400이고 문구는 `bad target "vm/web"`처럼 받은 값을 적는다

### Requirement: 주체나 대상이 없어진 grant는 지운다

API는 사용자·폴더·VM·네트워크·스토리지 풀·라우터·유동 IP·부하 분산기·올린 TLS 인증서·네트워크 옮기기를 지우는 요청에서 그것을 지운 직후에, 공유 폴더 삭제 Task는 객체를 지운 뒤에, 리더는 60초 간격으로, 없는 주체나 없는 대상을 가리키는 grant를 한 번에
200개까지 지워야 한다(SHALL).

#### Scenario: 노드와 그룹에 직접 건 권한이 남는다

- **GIVEN** 주체와 대상이 모두 있는 노드·노드 그룹·보안 그룹의 직접 grant가 있다
- **WHEN** 고아 grant를 정리한다
- **THEN** 세 대상에 걸린 grant가 모두 남는다

#### Scenario: 자원과 폴더를 지운다

- **GIVEN** 폴더 `empty`와 VM `r1`에 grant가 하나씩 있다
- **WHEN** 관리자가 둘을 지운다
- **THEN** 두 grant는 404다

#### Scenario: 앞서 놓친 grant

- **GIVEN** 오래전에 지운 폴더를 가리키는 grant가 남아 있다
- **WHEN** 다른 사용자 `bob`을 지운다
- **THEN** bob의 grant와 함께 남아 있던 grant도 없어진다

#### Scenario: 한꺼번에 많이 남았다

- **GIVEN** 고아가 된 grant가 450개다
- **WHEN** 리더의 정리만 돈다
- **THEN** 60초 간격으로 200개, 200개, 50개를 지운다

#### Scenario: 지우기 요청을 거치지 않고 VM이 없어진다

- **GIVEN** 다른 클러스터로 옮기는 VM의 원본에 grant가 걸려 있다
- **WHEN** 옮기기가 끝나 원본의 VM 기록이 없어진다
- **THEN** 그 grant는 곧바로 없어지지 않고, 리더의 다음 정리나 다른 것을 지우는 요청의 정리 때 없어진다
- **AND** 받기를 물린 쪽의 VM과 전환을 물린 VMware 가져오기의 VM도 같다

### Requirement: 역할과 grant를 바꾼 일은 감사에 남는다

API는 역할과 grant의 쓰기가 끝나면 감사 항목에 무엇을 누구에게 어디에서 했는지를 적고, 대상이 폴더인 grant이면 그 폴더의 id도 달아야 한다(SHALL).

#### Scenario: grant를 주고 뺀다

- **WHEN** 관리자가 alice에게 `/team-a`의 `viewer`를 주고, 이어서 뺀다
- **THEN** 설명은 `grant add user:alice viewer on /team-a`, `grant remove user:alice viewer on /team-a`다
- **AND** 폴더 이름을 `team-x`로 바꾼 뒤에도 그 폴더의 감사 기록에서 이 항목들을 찾는다

#### Scenario: 내려가지 않는 grant와 미리 확인

- **WHEN** 같은 grant를 `propagate: false`와 `dry_run=true`로 준다
- **THEN** 설명은 ` (no propagate)`로 끝나고 항목의 결과는 미리 보기로 적힌다

#### Scenario: 역할

- **WHEN** 관리자가 역할 `lead`를 만들고 바꾸고 지운다
- **THEN** 설명은 `role create lead`, `role set lead`, `role delete lead`다

### Requirement: 주체 찾기는 권한을 줄 수 있는 사람만 쓰고 감사에 남는다

API는 `GET /principals`를 루트·폴더·자원 가운데 어디에도 `permission.modify`가 없는 사용자에게는 403으로 거절하고, 답할 때마다 찾은 글과 수를 감사에 남겨야 한다(SHALL).

#### Scenario: 위임자가 찾는다

- **GIVEN** carol은 폴더 하나에서 `permission.modify`를 가졌고 사용자 목록은 읽을 수 없다
- **WHEN** carol이 `GET /principals?q=al`을 부른다
- **THEN** 200이고 alice의 `type`·`id`·`name`이 있다
- **AND** 읽기 요청이지만 감사에 `principal search "al": 1 found`가 남는다

#### Scenario: 권한을 줄 수 없는 사용자

- **WHEN** 어디에도 `permission.modify`가 없는 alice가 같은 요청을 한다
- **THEN** 403 `forbidden`이다

### Requirement: 주체 찾기는 두 글자부터 20개까지 이름만 준다

API는 `GET /principals`의 `q`에서 앞뒤 공백을 뗀 글이 두 글자 이상이고 `limit`이 1~20(기본 20)일 때만, 대소문자를 가리지 않고 이름에 그 글이 든 그룹과 사용자를 그룹 먼저, 앞부분이 맞는 것 먼저,
이름 차례로 답해야 한다(SHALL).

#### Scenario: 짧은 글과 큰 상한

- **WHEN** `q`를 빼거나, `q=a`, `q=%20a%20`, `q=al&limit=21`로 부른다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 그룹과 사용자가 함께 맞는다

- **GIVEN** 구성원이 없는 그룹 `team-a-ops`와 이름에 `te`가 든 사용자가 있다
- **WHEN** `q=te`로 찾는다
- **THEN** 첫 항목은 `type`이 `group`이고 `members`가 0인 `team-a-ops`다
- **AND** 외부 그룹을 이은 그룹에는 `external: true`가 붙고, 사용자 항목에는 `type`·`id`·`name`만 있어 전역 역할이 드러나지 않는다

### Requirement: CLI의 역할 명령은 권한 이름을 받아 서버에 전한다

CLI는 `role list`·`role get`·`role create`·`role set`·`role delete`를 역할 API로 보내고, `role set`에 `--description`이 없으면 지금 설명을 읽어 그대로 보내며, `role privileges`는 서버에 묻지 않고 자기가
아는 권한 이름을 한 줄에 하나씩 보여야 한다(SHALL).

#### Scenario: 권한만 바꾼다

- **GIVEN** 역할 `lead`의 설명은 `ops`다
- **WHEN** `role set lead --privileges vm.power,vm.console`을 부른다
- **THEN** 보내는 본문은 `{"privileges": ["vm.power", "vm.console"], "description": "ops"}`이고 `role lead updated`를 출력한다

#### Scenario: 목록

- **WHEN** `role list`를 부른다
- **THEN** 열은 `NAME`, `KIND`(`builtin`이나 `custom`), `PRIVILEGES`다

### Requirement: CLI의 grant 명령은 이름과 경로를 id로 바꾼다

CLI는 `grant add`와 `grant list`에서 사용자·그룹·역할의 이름과 `--on`의 폴더 경로·`<종류>/<이름>`을 id로 바꿔 보내고, `grant list`의 표에는 다시 이름과 경로로 보이되 이름을 찾지 못한 것은 id로 보여야
한다(SHALL).

#### Scenario: 폴더와 자원에 준다

- **WHEN** `grant add --group team-a --role operator --on /teamA`와 `grant add --user <id> --role vm-power --on vm/web --no-propagate`를 부른다
- **THEN** 앞은 그룹 id, 내장 역할, 폴더 id, `propagate: true`를 보낸다
- **AND** 뒤는 사용자 정의 역할의 id와 VM의 id, `propagate: false`를 보낸다
- **AND** 접두사 없는 경로는 VM 트리에서 찾고, `network:/lan`처럼 트리를 적을 수 있다

#### Scenario: 주체를 주지 않는다

- **WHEN** `grant add --role viewer --on root`를 부른다
- **THEN** 요청을 보내지 않고 `give --user or --group`으로 실패한다

#### Scenario: 표로 본다

- **WHEN** 관리자가 `grant list --on /teamA`를 부른다
- **THEN** 열은 `ID`, `PRINCIPAL`, `ROLE`, `TARGET`, `PROPAGATE`이고 줄은 `group:team-a`, `operator`, `workspace:/teamA`, `true`를 보인다
- **AND** 첫 열의 id를 `grant remove <ID>`에 준다
- **AND** 대상의 이름을 찾는 자원은 `vm`·`network`·`storage-pool`·`router`·`floating-ip`·`load-balancer`뿐이라, 노드와 노드 그룹에 건 grant는 관리자에게도 `node/<id>`처럼 보인다

#### Scenario: 대상으로 받는 종류

- **WHEN** `--on`에 `<종류>/<이름>`을 준다
- **THEN** 종류는 `vm`, `network`, `router`, `floating-ip`(`fip`), `load-balancer`(`lb`), `storage-pool`(`pool`), `node`, `node-group`이다
- **AND** API가 받는 `security-group`·`tls-certificate`·`network-migration`·`shared-folder`·`s3-bucket`는 `unknown kind`로 실패하고 grant는 생기지 않는다

#### Scenario: 사용자 목록을 읽을 수 없는 위임자

- **WHEN** 위임자가 `--user`에 자기 이름이 아닌 이름을 준다
- **THEN** `cannot look up user <이름>; give the user id`로 시작하는 문구로 실패하고, 사용자 id를 주면 된다
- **AND** `--group`에 이름을 주어도 `GET /groups/{key}`가 403이라 실패하고, 그룹 id를 주면 된다

#### Scenario: 내장 역할과 같은 이름을 이전 판에서 사용했다

- **WHEN** CLI에서 `auditor`를 이름으로 지정한다
- **THEN** 목록의 `builtin`이 참이면 내장 역할 이름을, 거짓이면 사용자 정의 역할 id를 쓴다

### Requirement: 선언형 문서와 Terraform의 grant는 내용 전체가 열쇠다

API는 선언형 `Grant` 문서를 `user`나 `group`, `role`, `target`, `propagate`의 이름으로 받아 그 내용 전체로 같은 grant인지 가리고, 내용이 바뀐 문서는 다른 grant로 보아 새로 주어야 한다(SHALL).

#### Scenario: 열쇠

- **WHEN** 문서의 `spec`이 `{"group": "ops", "role": "web", "target": "vm/web01", "propagate": false}`다
- **THEN** 열쇠는 `group:ops web vm/web01 no-propagate`이고 `metadata.name`은 열쇠에 들지 않는다
- **AND** 내보낸 문서의 이름은 `grant-` 뒤에 열쇠의 SHA-256 앞 12자리를 붙인 것이다

#### Scenario: 대상을 바꿔 다시 적용한다

- **GIVEN** 적용 묶음에 `ops`에게 `vm:/prod`의 역할을 주는 문서가 있다
- **WHEN** `target`을 `/`로 바꿔 같은 묶음에 가지치기(`prune: true`)를 켜고 적용한다
- **THEN** 새 grant를 만들고 옛 grant를 지운다
- **AND** `prune`을 켜지 않으면(기본값) 새 grant만 생기고 옛 grant는 남는다

#### Scenario: 없는 사용자

- **WHEN** 문서의 `user`가 없는 사용자의 이름이다
- **THEN** 계획에서 그 단계가 `missing_reference`로 막히고 문구는 `user "<이름>" not found`다

#### Scenario: Terraform

- **WHEN** `orbivisor_grant`의 `user`·`group`·`role`·`target`·`propagate` 가운데 하나를 바꾼다
- **THEN** 자원을 새로 만들어 바꾼다
- **AND** `terraform import`의 id는 `group:web-team operator vm:/prod/web`처럼 grant의 열쇠다

#### Scenario: 선언형 grant에서 기존 감사자 이름을 참조한다

- **WHEN** 이전 판에서 만든 사용자 정의 `auditor` 역할이 있는데 선언형 문서가 그 이름을 참조한다
- **THEN** 기존 역할의 id를 쓴다. 이 이름으로 만든 역할이 없을 때만 내장 감사자를 가리킨다

### Requirement: 선언형 계획은 줄 수 없는 grant를 막는다

API는 `POST /apply`의 계획에서 `Grant` 문서를 주기와 같은 위임 규칙으로 보고, 요청한 사람이 줄 수 없으면 그 단계를 `forbidden`으로 막아야 한다(SHALL).

#### Scenario: 위임자가 루트에 주는 문서

- **GIVEN** alice는 폴더 `/teamA`에서만 `permission.modify`를 가졌다
- **WHEN** alice가 `target`이 `/`인 `Grant` 문서를 `POST /apply?dry_run=true`로 보낸다
- **THEN** 200이고 그 단계는 `forbidden`으로 막혀 있다
- **AND** `dry_run` 없이 보내면 409 `plan_blocked`이고 grant는 생기지 않는다

#### Scenario: 대상이나 역할을 같은 묶음이 만든다

- **WHEN** 아직 없는 폴더나 사용자 정의 역할과 그것을 쓰는 `Grant` 문서를 함께 보낸다
- **THEN** 계획에서는 그 grant의 위임 규칙을 건너뛰고, 적용할 때 `POST /grants`와 같은 검사를 한다

#### Scenario: 레이블만 바뀐 grant

- **GIVEN** 열쇠가 같은 grant가 이미 있고 문서의 레이블만 다르다
- **WHEN** 그 grant를 뺄 수 없는 사람이 적용한다
- **THEN** 그 단계는 `forbidden`으로 막힌다

### Requirement: 선언형 문서와 Terraform의 역할은 제자리에서 고친다

API는 이미 있는 사용자 정의 역할의 `AccessRole` 문서가 바뀌면 같은 역할을 제자리에서 고치고, 새 역할에 내장 역할 이름을 쓰거나 알 수 없는 권한을 지정하면 계획에서 막아야 한다(SHALL).

#### Scenario: 권한을 하나 더한다

- **GIVEN** 적용 묶음이 역할 `web-admin`(`vm.power`)과 그 역할의 grant를 만들었다
- **WHEN** 문서의 `privileges`를 `["vm.power", "vm.console"]`로 바꿔 다시 적용한다
- **THEN** 계획은 바뀌는 것 하나이고, 역할의 id와 grant는 그대로다

#### Scenario: 내장 역할

- **WHEN** 이름이 `viewer`인 `AccessRole` 문서를 보낸다
- **THEN** 그 단계는 `"viewer" is a built-in role name`으로 막힌다
- **AND** 내보낸 문서에는 사용자 정의 역할만 있고 내장 역할은 없다

#### Scenario: Terraform

- **WHEN** `orbivisor_access_role`의 `privileges`를 바꾼다
- **THEN** 자원을 새로 만들지 않고 제자리에서 고친다

#### Scenario: 이전 판에서 만든 사용자 정의 감사자 역할을 고친다

- **WHEN** 기존 사용자 정의 `auditor`를 같은 이름으로 두고 유효한 권한을 수정한다
- **THEN** 신규 역할에 적용하는 예약 이름 검사를 생략하고 권한은 검사한다

### Requirement: 내장 감사자 부여에는 기능과 역할 이름을 확인한다

API는 내장 `auditor`를 지정하는 요청에서 모든 노드의 `audit-hardening` 지원을 확인한 뒤 같은 이름의 사용자 정의 역할이 있으면 부여를 거절해야 한다(SHALL).

#### Scenario: 판이 섞인 클러스터

- **WHEN** 관리자가 사용자 생성·수정, 영역의 기본 역할이나 그룹 매핑, 2단계 정책, grant 또는 그 미리 보기에 `auditor`를 지정한다
- **THEN** 한 노드라도 기능을 알리지 않으면 409 `cluster_upgrading`이다
- **AND** 기존 `viewer`를 `operator`로 변경하면 200이다

#### Scenario: 이미 쓰는 이름

- **WHEN** 기능을 모두 지원하지만 사용자 정의 `auditor`가 있는데 내장 역할을 부여한다
- **THEN** 409 `role_name_taken`이다

### Requirement: 기존 사용자 정의 auditor는 지울 때까지 이름을 유지한다

API는 기존 사용자 정의 `auditor`가 있으면 목록과 이름 조회에서 내장 역할을 가리고 기존 권한과 grant를 유지해야 한다(SHALL).

#### Scenario: 이전 사용자 정의 역할이 있는 동안

- **WHEN** `vm.power`만 있는 사용자 정의 `auditor`를 `GET /access-roles/auditor`로 읽는다
- **THEN** 200이고 `builtin=false`이며 목록에는 `auditor`가 하나뿐이다
- **AND** 기존 역할의 id로 grant를 받아도 `GET /audit`은 403이다. `PUT`과 선언형 문서로 해당 역할을 수정할 수 있다

#### Scenario: 기존 grant를 빼고 사용자 정의 역할 삭제

- **WHEN** `DELETE /access-roles/auditor`가 204로 끝난 뒤 같은 이름을 조회한다
- **THEN** `builtin=true`인 내장 역할이 보이며 루트에 부여하면 감사 조회가 200이다
- **AND** 그 이름으로 사용자 정의 역할을 다시 만들면 400이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 내장 역할은 admin·operator·viewer·auditor 네 종류다 | `crates/orbivisor-types/src/authz.rs::builtin_privileges` `crates/orbivisor-api/src/permissions.rs::builtin_view` `crates/orbivisor-types/src/auth.rs::Role::BUILTIN` `crates/orbivisor-types/src/authz.rs` `crates/orbivisor-api/src/authz_routes.rs` | `crates/orbivisor-types/src/authz.rs::builtin_roles_nest` `crates/orbivisor-types/src/authz.rs::privilege_names_round_trip` `crates/orbivisor-types/src/authz.rs::auditor_is_viewer_plus_audit_read` `crates/orbivisor-types/src/authz.rs::operator_and_viewer_do_not_have_audit_read` `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| 역할은 로그인한 누구나 본다 | `crates/orbivisor-api/src/permissions.rs::list_access_roles` `crates/orbivisor-api/src/permissions.rs::get_access_role` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` | 시험 |
| 역할은 클러스터 관리자만 쓴다 | `crates/orbivisor-api/src/permissions.rs::create_access_role` `crates/orbivisor-api/src/permissions.rs::update_access_role` `crates/orbivisor-api/src/permissions.rs::delete_access_role` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` | 시험 |
| 모든 노드가 `folders`를 알려야 역할을 쓰고 grant를 준다 | `crates/orbivisor-api/src/permissions.rs::create_access_role` `crates/orbivisor-api/src/permissions.rs::update_access_role` `crates/orbivisor-api/src/permissions.rs::create_grant` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/permissions.rs::folder_writes_wait_for_every_node` | 시험 |
| 기능이 딸린 권한은 모든 노드가 그 기능을 알릴 때만 역할에 넣는다 | `crates/orbivisor-api/src/permissions.rs::check_privilege_features` `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-types/src/authz.rs::builtin_privileges` `crates/orbivisor-api/src/permissions.rs::check_privilege_features` | `crates/orbivisor-api/tests/file_restore_types.rs::file_restore_privilege_needs_every_node` `crates/orbivisor-api/tests/vm_disks.rs::attach_conflicts` `crates/orbivisor-api/tests/permissions.rs::auditor_needs_every_node_to_know_the_feature` `crates/orbivisor-api/tests/containers.rs::containers_wait_for_every_node` | 시험 |
| 역할 이름은 리소스 이름 꼴이고 내장 역할의 이름이 아니다 | `crates/orbivisor-types/src/authz.rs::validate_role_name` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-types/src/authz.rs::role_names_are_reserved` | 시험 |
| 역할은 아는 권한을 하나 이상 가진다 | `crates/orbivisor-types/src/authz.rs::AccessRoleSpec` `crates/orbivisor-types/src/authz.rs::check_known` `crates/orbivisor-types/src/authz.rs::from_names` | `crates/orbivisor-types/src/authz.rs::access_role_storage_and_validation` | 시험 |
| 내장 역할은 바꾸거나 지울 수 없다 | `crates/orbivisor-api/src/permissions.rs::builtin_fixed` `crates/orbivisor-api/src/permissions.rs::builtin_named` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` | 시험 |
| 역할을 바꾸면 그 역할의 모든 grant가 바뀐다 | `crates/orbivisor-api/src/permissions.rs::update_access_role` `crates/orbivisor-api/src/resources.rs::if_match` `crates/orbivisor-api/src/authz/mod.rs::bumps` | — | 코드 |
| grant가 쓰는 역할은 지울 수 없다 | `crates/orbivisor-api/src/permissions.rs::delete_access_role` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` | 시험 |
| grant는 주체와 역할과 대상 하나씩이고 기본으로 아래로 내려간다 | `crates/orbivisor-types/src/authz.rs::GrantSpec` `crates/orbivisor-types/src/authz.rs::GrantTarget` `crates/orbivisor-types/src/folder.rs::of` `crates/orbivisor-api/src/permissions.rs::create_grant` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/permissions.rs::object_target` `crates/orbivisor-api/src/authz/owners.rs` | `crates/orbivisor-types/src/authz.rs::validates_grants` `crates/orbivisor-types/src/authz.rs::grant_storage_format` `crates/orbivisor-api/tests/port_mirrors.rs` `crates/orbivisor-api/tests/lb_tls.rs` | 시험 |
| 없는 주체와 역할은 400이고 없거나 볼 수 없는 대상은 404다 | `crates/orbivisor-api/src/permissions.rs::principal_name` `crates/orbivisor-api/src/permissions.rs::role_set` `crates/orbivisor-api/src/permissions.rs::check_delegation` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` | 시험 |
| 루트 grant는 `cluster.admin`이, 그 밖은 대상의 `permission.modify`가 있어야 준다 | `crates/orbivisor-api/src/permissions.rs::check_delegation` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` `crates/orbivisor-api/tests/permissions.rs::a_non_propagating_grant_cannot_be_widened` | 시험 |
| grant가 닿는 모든 곳에서 자기가 가진 권한만 준다 | `crates/orbivisor-api/src/permissions.rs::check_delegation` `crates/orbivisor-api/src/permissions.rs::contents_of` | `crates/orbivisor-api/tests/permissions.rs::delegation_cannot_escalate` `crates/orbivisor-api/tests/permissions.rs::a_non_propagating_grant_cannot_be_widened` | 시험 |
| 미리 확인은 같은 검사를 하고 쓰지 않는다 | `crates/orbivisor-api/src/permissions.rs::create_grant` | `crates/orbivisor-api/tests/previews.rs::grant_dry_run_checks_delegation_without_writing` | 시험 |
| grant는 클러스터에 10,000개까지다 | `crates/orbivisor-types/src/authz.rs::MAX_GRANTS` `crates/orbivisor-api/src/permissions.rs::create_grant` | — | 코드 |
| 빼기는 주기와 같은 규칙을 따른다 | `crates/orbivisor-api/src/permissions.rs::delete_grant` `crates/orbivisor-api/src/permissions.rs::visible_grant` | `crates/orbivisor-api/tests/permissions.rs::a_non_propagating_grant_cannot_be_widened` | 시험 |
| grant는 자기 것과 다스리는 대상의 것만 보인다 | `crates/orbivisor-api/src/permissions.rs::grant_visible` `crates/orbivisor-api/src/permissions.rs::visible_grant` `crates/orbivisor-api/src/permissions.rs::grant_target_or_root` | — | 코드 |
| grant 목록은 대상과 주체로 좁힌다 | `crates/orbivisor-api/src/permissions.rs::list_grants` `crates/orbivisor-api/src/permissions.rs::parse_grant_target` `crates/orbivisor-api/src/permissions.rs::parse_principal` `crates/orbivisor-api/src/permissions.rs` `crates/orbivisor-api/src/declarative/kinds/grant.rs` | — | 코드 |
| 주체나 대상이 없어진 grant는 지운다 | `crates/orbivisor-api/src/permissions.rs::drop_orphans` `crates/orbivisor-api/src/permissions.rs::ORPHANS_PER_PASS` `crates/orbivisor-api/src/janitor.rs::GRANT_SWEEP_EVERY` `crates/orbivisor-api/src/permissions.rs::orphan_grant` `crates/orbivisor-api/src/tasks/share.rs::forget` | `crates/orbivisor-api/tests/permissions.rs::deleting_users_folders_and_objects_drops_their_grants` `crates/orbivisor-api/tests/permissions.rs::grants_on_nodes_and_groups_survive_the_orphan_cleanup` | 시험 |
| 역할과 grant를 바꾼 일은 감사에 남는다 | `crates/orbivisor-api/src/permissions.rs::create_grant` `crates/orbivisor-api/src/permissions.rs::delete_grant` `crates/orbivisor-api/src/permissions.rs::target_folder` `crates/orbivisor-api/src/permissions.rs::target_name` | `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` | 시험 |
| 주체 찾기는 권한을 줄 수 있는 사람만 쓰고 감사에 남는다 | `crates/orbivisor-api/src/principals.rs::list_principals` `crates/orbivisor-api/src/authz/mod.rs::require_anywhere` | `crates/orbivisor-api/tests/inventory.rs::delegates_find_principals_by_name` | 시험 |
| 주체 찾기는 두 글자부터 20개까지 이름만 준다 | `crates/orbivisor-api/src/principals.rs::list_principals` `crates/orbivisor-api/src/principals.rs::rank` `crates/orbivisor-api/src/principals.rs::MAX_PRINCIPALS` `crates/orbivisor-api/src/principals.rs::MIN_QUERY` | `crates/orbivisor-api/tests/inventory.rs::delegates_find_principals_by_name` | 시험 |
| CLI의 역할 명령은 권한 이름을 받아 서버에 전한다 | `crates/orbivisorctl/src/access.rs::RoleCmd` `crates/orbivisorctl/src/access.rs::role` | — | 코드 |
| CLI의 grant 명령은 이름과 경로를 id로 바꾼다 | `crates/orbivisorctl/src/access.rs::grant` `crates/orbivisorctl/src/access.rs::grant_target` `crates/orbivisorctl/src/access.rs::user_id` `crates/orbivisorctl/src/access.rs::role_ref` `crates/orbivisorctl/src/access.rs::Names` | `crates/orbivisorctl/src/access.rs::grants_resolve_names` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 선언형 문서와 Terraform의 grant는 내용 전체가 열쇠다 | `crates/orbivisor-api/src/declarative/kinds/grant.rs::key` `crates/orbivisor-api/src/declarative/kinds/grant.rs::export_name` `crates/orbivisor-api/src/declarative/kinds/grant.rs::store` `terraform/internal/resources/kinds.go::grantKey` | `crates/orbivisor-api/src/declarative/kinds/grant.rs::grant_documents_key_on_their_whole_content` `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` `terraform/internal/resources/convert_test.go::TestKeys` | 시험 |
| 선언형 계획은 줄 수 없는 grant를 막는다 | `crates/orbivisor-api/src/declarative/kinds/grant.rs::delegation` `crates/orbivisor-api/src/declarative/kinds/grant.rs::may_create` `crates/orbivisor-api/src/declarative/kinds/grant.rs::may_update_extra` `crates/orbivisor-api/src/declarative/plan.rs::forbidden` | — | 코드 |
| 선언형 문서와 Terraform의 역할은 제자리에서 고친다 | `crates/orbivisor-api/src/declarative/kinds/access_role.rs::RoleAdapter` `crates/orbivisor-api/src/declarative/kinds/access_role.rs::precheck` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` | 시험 |
| 내장 감사자 부여에는 기능과 역할 이름을 확인한다 | `crates/orbivisor-api/src/permissions.rs::check_auditor` `crates/orbivisor-api/src/permissions.rs::create_grant` `crates/orbivisor-api/src/realms.rs::require_role_features` `crates/orbivisor-api/src/two_factor.rs::check_policy` | `crates/orbivisor-api/tests/permissions.rs::auditor_needs_every_node_to_know_the_feature` `crates/orbivisor-api/tests/permissions.rs::a_custom_role_named_auditor_blocks_the_builtin` | 시험 |
| 기존 사용자 정의 auditor는 지울 때까지 이름을 유지한다 | `crates/orbivisor-api/src/permissions.rs::list_access_roles` `crates/orbivisor-api/src/permissions.rs::builtin_named` `crates/orbivisor-api/src/declarative/kinds/access_role.rs::precheck` | `crates/orbivisor-api/tests/permissions.rs::a_custom_role_named_auditor_blocks_the_builtin` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 권한 42종과 버킷 대상 조회·선언을 반영했다. 역할 저장 시 `share.use`와 달리 `bucket.keys`는 별도 기능 검사 목록에 없다. 구판 노드 혼용 시의 영향은 미확인이다.

- 기존 사용자 정의 `auditor`를 가리키는 CLI와 선언형 문서의 분기는 코드로 확인했다.
- **계보**:
  - 계획 151이 내장 감사자와 `audit.read`, 이전 사용자 정의 역할과의 이름 충돌 처리를 더했다. 계획 175는 `vm.container`를 더했다.
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md`와 계획 62가 역할·grant·위임을 만들었다. 닿는 모든 곳의 확인(`everywhere inside`)은 계획 62의 첫 보안 검토, 고아
    grant 정리와 10,000개 상한은 둘째 검토에서 더해졌다.
  - 설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md`와 계획 83이 `GET /principals`와 `POST /grants?dry_run=true`, 감사의 폴더 id를 더했다.
  - 계획 101이 `node_group.assign`·`node.maintain`·`node.power`와 노드·노드 그룹 대상을, 계획 102가 보안 그룹 대상을 더했다.
    계획 101은 설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`로 잡았고 계획 문서는 찾지 못했다.
  - 기능이 딸린 권한은 계획 69·72·78·84·88·89·90·94가 하나씩 더했고, 선언형 문서는 계획 73이다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md#권한-목록` — 권한 표에 `backup.lock`·`network.flows`·`vm.fleet_move`·`gpu.use`·`share.use`·`bucket.keys`가 없다 — 코드의 권한은 42개이고 여섯 권한도 역할에 넣을 수 있다. 앵커 —
    `crates/orbivisor-types/src/authz.rs::Privilege`.
  - `docs/guide/folders.md#내장-역할과-전역-역할` — `operator` 줄에 `vm.disk`·`network.flows`·`gpu.use`·`node_group.assign`·`share.use`·`bucket.keys`가 없다 — 코드의 `operator`에는 있다. 앵커 —
    `crates/orbivisor-types/src/authz.rs::builtin_privileges`.
  - `docs/guide/folders.md#grant와-평가`, `docs/guide/folders.md#grant-주기와-보기` — 자원 대상은 VM·네트워크·스토리지 풀이다(400의 문구는 다섯 종류를 적는다) — 코드는 12종류를 받고, CLI의 `--on`도
    `router/`·`floating-ip/`·`load-balancer/`·`node/`·`node-group/`을 받는다. 앵커 — `crates/orbivisor-types/src/folder.rs::of`, `crates/orbivisorctl/src/access.rs::object_arg`.
  - `docs/guide/folders.md#위임과-상승-막기` — 위임자는 사용자 이름 대신 id로 주고, 웹은 이미 접근하는 주체를 고르기 목록으로 준다 — `GET /principals`로 이름을 찾을 수 있고 웹은 이것을 쓴다. id가
    드는 것은 CLI뿐이다. 앵커 — `crates/orbivisor-api/src/principals.rs::list_principals`, `web/src/permissions/PrincipalPicker.tsx::PrincipalPicker`.
  - `GET /grants`의 `target` 설명(OpenAPI) — `floating-ip/<id>`까지만 적는다 — `load-balancer/<id>`·`tls-certificate/<id>`·`network-migration/<id>`·`shared-folder/<id>`·`s3-bucket/<id>`도 받는다. 앵커 —
    `crates/orbivisor-api/src/permissions.rs::parse_grant_target`.
  - `docs/superpowers/specs/2026-12-01-folder-workspace-design.md` §6.2·§8 — 주체 찾기는 표시 이름으로도 찾고 `display_name`을 준다 — 이름만 견주고 그런 칸이 없다. 앵커 —
    `crates/orbivisor-api/src/principals.rs::PrincipalMatch`.
  - `docs/guide/folders.md#위임과-상승-막기` — 지우면 grant를 함께 지우는 대상은 폴더·VM·네트워크·풀이고 지운 뒤 곧바로다 — 라우터·유동 IP·부하 분산기·올린 TLS 인증서·네트워크 옮기기도 곧바로 지우고, 다른 클러스터로 옮긴 VM처럼
    지우기 요청을 거치지 않은 것은 다음 정리 때 지운다. 앵커 — `crates/orbivisor-api/src/permissions.rs::drop_orphans`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `share.use`의 전체 노드 확인과 `shared-folder`에 직접 준 grant의 조회·정리는 코드에서 대조했다. 폴더에 이 권한을 주면 VM에 붙일 수 있는 경우는 `crates/orbivisor-api/tests/shares.rs::attaching_needs_share_use`가 확인한다.
  - 내장 역할은 admin·operator·viewer·auditor 네 종류다: API 답의 `revision`과 `id`, `operator`의 전체 목록(시험은 있어야 할 것과 없어야 할 것의 일부만 본다. `node_group.assign`·`node.maintain`·`node.power`는 보지 않는다).
  - 역할은 로그인한 누구나 본다: "없는 역할". 역할은 클러스터 관리자만 쓴다: 바꾸기와 지우기의 403.
  - 모든 노드가 `folders`를 알려야 역할을 쓰고 grant를 준다: 역할 바꾸기, "줄이는 쪽은 막지 않는다".
  - 기능이 딸린 권한은 모든 노드가 그 기능을 알릴 때만 역할에 넣는다: 시험이 있는 짝은 `file-restore`·`vm-export`(`crates/orbivisor-api/tests/vmware_types.rs::vm_export_privilege_needs_every_node`)·`disk-attach`이고,
    나머지 짝은 코드로 확인했다.
  - 역할 이름은 리소스 이름 꼴이고 내장 역할의 이름이 아니다: UUID 모양과 "이미 있는 이름". 시험은 타입의 검증만 보고 HTTP 상태는 보지 않는다. "역할은 아는 권한을 하나 이상 가진다"도 같다.
  - 내장 역할은 바꾸거나 지울 수 없다: 바꾸기. grant가 쓰는 역할은 지울 수 없다: 문구.
  - grant는 주체와 역할과 대상 하나씩이고 기본으로 아래로 내려간다: 대상 `load-balancer`·`tls-certificate`·`network-migration`·`security-group`. "같은 grant를 다시 준다"의 201은
    `a_non_propagating_grant_cannot_be_widened`가 지나가며 본다.
  - 없는 주체와 역할은 400이고 없거나 볼 수 없는 대상은 404다: "없는 사용자"와 없는 역할(요구사항의 앞 절반인 400). grant가 닿는 모든 곳에서 자기가 가진 권한만 준다: "루트에서 아래로 넓힌다", "범위 있는 토큰으로
    준다".
  - 빼기는 주기와 같은 규칙을 따른다: "대상이 이미 없다", "역할이 이미 없다", 볼 수 없는 grant의 404.
  - 주체나 대상이 없어진 grant는 지운다: 네트워크·풀·라우터·유동 IP·부하 분산기·올린 TLS 인증서·네트워크 옮기기의 지우기, 리더의 60초 정리, "한꺼번에 많이 남았다", "지우기 요청을 거치지 않고
    VM이 없어진다".
  - 역할과 grant를 바꾼 일은 감사에 남는다: 빼기의 설명, "내려가지 않는 grant와 미리 확인", "역할".
  - 주체 찾기는 두 글자부터 20개까지 이름만 준다: 이름 차례, `external`, `limit`이 0일 때.
  - CLI의 grant 명령은 이름과 경로를 id로 바꾼다: "사용자 목록을 읽을 수 없는 위임자", "대상으로 받는 종류"의 거절, 이름을 찾지 못한 대상의 표.
  - 선언형 문서와 Terraform의 grant는 내용 전체가 열쇠다: `prune`을 켜지 않은 적용, "없는 사용자", Terraform에서 grant의 칸을 바꾸면 새로 만드는 것.
  - 선언형 문서와 Terraform의 역할은 제자리에서 고친다: "내장 역할". "Terraform"은 실제 서버가 드는 시험 `terraform/internal/provider/acc_test.go::TestAccAccess`가 본다.
- **다루지 않는 것**:
  - 감사 조회의 루트 검사와 기존 역할 호환은 `effective-permissions`, 영역 매핑은 `auth-realms`, 2단계 정책은 `two-factor`, 컨테이너별 권한은 `containers`가 다룬다.
  - 유효 권한의 셈(전역 역할, 폴더로 내려가기, `propagate`의 뜻, 그룹으로 닿기, 공용 자원), 404와 403을 가르는 공통 규칙, `cluster.admin`의 뜻, `GET /permissions/*`와 `perm` 명령 — `effective-permissions`
  - 웹의 통합 역할·권한 화면(`/settings/roles`), 자원·폴더의 권한 판, 권한 주기 대화상자, 공간의 구성원 탭, 역할 작성기 — `permission-screens`
  - 권한 판과 구성원 탭에서 여는 "사용자로 확인" 대화상자 — `permission-screens`
  - 폴더와 공간, 폴더 옮기기에 드는 권한, 기능 `folders` — `folders`, 자원 옮기기 — `folder-members`, 폴더 할당량 — `folder-quotas`
  - 그룹과 구성원, 외부 그룹 연결, grant가 쓰는 그룹을 지울 때의 409 `group_in_use`, 그룹에 남은 지운 사용자 — `user-groups`
  - 사용자의 전역 역할과 역할 `none`, 사용자를 지울 때 함께 지우는 것, 사용자 만들기의 "공간에 넣기" — `users`
  - 토큰의 범위와 울타리, 범위에 넣는 권한 이름의 검증 — `api-tokens`
  - 감사 한 줄의 꼴과 미리 보기 표시 — `audit-recording`, 감사 항목의 보관과 폴더로 거르기 — `audit-log`, 409 `cluster_upgrading`의 공통 판정 — `version-compat`
  - `grant`·`access-role`의 구독과 권한이 바뀐 구독을 닫는 것 — `watch-stream`
  - 선언형의 계획·적용의 공통 규칙 — `declarative-apply`, 가지치기 — `apply-sets`
  - 권한 하나하나가 여는 동작 — 그 API를 가진 capability
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음): `node`·`node-group`·`security-group` 세 종류로는 grant 목록을 좁힐 수 없다. 지금 동작 — `GET /grants?target=node/<id>`는 400 `bad target`이고, 그래서 `grant list --on node/<이름>`도 이름을 id로 바꾼 뒤 실패한다.
    의심하는 까닭 — `POST /grants`와 CLI의 `--on`은 노드와 노드 그룹을 받는다. 앵커 — `crates/orbivisor-api/src/permissions.rs::parse_grant_target`, `crates/orbivisorctl/src/access.rs::target_query`.
  - 결함 의심(확신 높음): 선언형 `Grant` 문서의 대상에 `node`·`node-group`·`security-group`·`tls-certificate`를 적을 수 없다. 지금 동작 — 문서의 `target`이 받는 자원은 `shared-folder`를 포함한 여덟 종류인데, 저장된 grant를 문서로 바꿀 때는 종류를 가리지 않고 `node/…`처럼 적는다.
    내보낸 문서를 다시 적용하면 `target`이 틀렸다고 막히고, 열쇠를 만들지 못해 그런 문서의 이름은 모두 같다. 의심하는 까닭 — 선언형 시험은 내보낸 `Grant` 문서를 다시 적용해 바뀌는 것이 없음을 본다(폴더와 루트 대상만). 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/grant.rs::OBJECT_KINDS`, `crates/orbivisor-api/src/declarative/kinds/grant.rs::manifest`.
  - 결함 의심(낮음): `node_group.assign`·`node.maintain`·`node.power`·`vm.dedicated`는 기능을 보지 않고 역할에 넣는다. 지금 동작 — 이 권한을 모르는 옛 노드가 남아 있어도 받는다. 의심하는 까닭 —
    `check_privilege_features`의 주석은 옛 노드가 모르는 이름을 버려 권한 판단이 노드마다 달라지는 것을 막으려는 검사라고 하고, 같은 때 생긴 기능 `folder-hosts`와 `numa`가 있다. 옛 노드는 더 좁게
    판단하므로 권한이 넓어지지는 않는다. 앵커 — `crates/orbivisor-api/src/permissions.rs::check_privilege_features`.
  - 결함 의심(낮음): 공간 구성원에게 보이는 공용 자원에 grant를 주려 하면 403이 아니라 404다. 지금 동작 — 폴더 없는 네트워크·스토리지 풀·템플릿·보안 그룹은 공간 구성원에게 grant 없이 보이는데, `POST /grants`는
    구성원으로서 가진 권한을 세지 않아 없는 대상과 같은 404로 답한다. 의심하는 까닭 — 볼 수 있는 대상에 권한이 모자라면 403이라는 공통 규칙과 다르고, 같은 자원의 `GET /permissions/who`는 403이다. 더 엄한
    쪽이라 권한이 넓어지지는 않는다. 앵커 — `crates/orbivisor-api/src/permissions.rs::grant_target`, `crates/orbivisor-types/src/authz_eval.rs::object_target`.
  - 의문(낮음): 공간 구성원이 되어 얻는 공용 자원의 권한은 위임 검사가 보지 않는다. 조건 — 루트에서 아래로 내려가는 grant로 `permission.modify`를 가졌지만 `network.assign`이나 `vm.clone`은 없는 사람이 폴더에
    아래로 내려가는 grant를 준다. 결과 — 받은 사람은 공간 구성원이 되어 공용 네트워크·보안 그룹의 `network.assign`, 공용 템플릿의 `vm.clone`, 공용 풀의 VM 디스크 만들기를 얻는데, 주는 사람에게 그 권한이
    있는지는 보지 않는다. 구성원이 공용 자원을 쓰는 것은 계획 102 설계 §4.1의 의도이고, 위임 검사와 만나는 이 경우를 적은 곳은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/permissions.rs::check_delegation`,
    `crates/orbivisor-types/src/authz_eval.rs::is_member`, `crates/orbivisor-types/src/authz_eval.rs::shared_privileges`.
  - 의문(낮음): 역할 지우기는 grant를 센 뒤 따로 지운다. 그 사이 같은 역할로 grant를 주면 없는 역할을 가리키는 grant가 남는다. 아무 권한도 주지 않지만 고아 정리는 역할을 보지 않아 손으로 빼야 한다. 앵커 —
    `crates/orbivisor-api/src/permissions.rs::delete_access_role`, `crates/orbivisor-api/src/permissions.rs::orphan_grant`. 10,000개 상한도 동시에 주면 조금 넘을 수 있는데, 이것은 설계 문서가 밝혀 두었다.
  - 의문(낮음): `POST /grants`는 대상의 권한보다 주체가 있는지를 먼저 본다. 권한이 없는 사용자에게도 없는 사용자 id는 400, 있는 id는 403이나 404로 답이 갈린다. 남의 유효 권한 조회는 사용자가 있든 없든 403으로
    맞췄다. id는 추측하기 어려운 UUID라 영향은 낮다. 앵커 — `crates/orbivisor-api/src/permissions.rs::create_grant`.
  - 의문(낮음): grant의 감사 설명은 VM·네트워크·스토리지 풀만 이름으로 적고 라우터·유동 IP·부하 분산기·노드 등은 id로 적는다. 의도인지 문서에서 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/permissions.rs::target_name`.
