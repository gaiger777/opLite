# folder-members

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 66, 67, 83, 101, 102, 194, 195 · 안내서 `docs/guide/folders.md#폴더`

## Purpose

이미 있는 VM·네트워크·스토리지 풀·노드 같은 자원을 폴더나 공간으로 옮기고 맨 위로 되돌린다. 옮기면 그 자원에 닿는 권한과 할당량이 새 자리를
따르므로, 클러스터 관리자와 옮기기 권한을 맡은 사람이 API·CLI·웹으로 쓰며 옮기기 전에 할당량과 권한이 어떻게 바뀌는지 미리 본다. 웹에서 새 자원을
둘 폴더를 고르는 규칙도 다룬다.

## Requirements

### Requirement: 자원은 자기 종류를 받는 폴더나 공간에만 옮긴다

API는 옮길 자원의 종류를 대상 폴더가 받지 않으면 그 자원을 옮기지 않고 그 항목의 `error.code`를 `invalid_request`로 답해야 한다(SHALL).

#### Scenario: 폴더 종류마다 받는 자원

- **WHEN** 자원을 폴더로 옮긴다
- **THEN** `vm` 폴더는 `vm`(템플릿 포함)을, `storage` 폴더는 `storage-pool`·`shared-folder`·`s3-bucket`을, `host` 폴더는 `node`와 `node-group`을 받는다
- **AND** `network` 폴더는 `network`, `router`, `floating-ip`, `load-balancer`, `network-migration`, `tls-certificate`, `security-group`을 받고, 공간(`workspace`)은 이 열세 가지를 모두 받는다

#### Scenario: 공간으로 버킷을 옮긴다

- **WHEN** 권한이 있는 사용자가 디스크 상한이 없는 공간을 대상으로 `POST /folders/{id}/members`에 `{"items":[{"kind":"s3-bucket","key":"free"}]}`를 보낸다
- **THEN** 버킷의 `spec.folder`를 그 공간 id로 바꾼다. `key`에 버킷 id를 적어도 된다

#### Scenario: 받지 않는 폴더

- **GIVEN** 종류 폴더를 아직 쓰는(`spaces-only`를 모르는 노드가 있는) 클러스터에 VM 폴더 `apps`가 있다
- **WHEN** 노드 `n2`를 `apps`로 옮긴다
- **THEN** 응답은 200이고 그 항목의 `error.code`는 `invalid_request`, 메시지는 `node cannot go in a vm folder`다

#### Scenario: 여러 종류를 한 번에 공간으로

- **WHEN** VM `a-web`, 네트워크 `a-lan`, 스토리지 풀 `a-pool`을 한 요청으로 공간 `team-a`에 옮긴다
- **THEN** 세 항목의 `ok`가 모두 참이다

#### Scenario: 폴더에 들지 않는 종류

- **WHEN** 항목의 `kind`가 `volume`이다
- **THEN** 응답은 200이고 그 항목의 `error.code`는 `invalid_request`, 메시지는 `volume cannot be put in folders`다

### Requirement: 없거나 받지 않는 폴더를 가리키는 쓰기는 저장되지 않는다

상태 머신은 자원을 만들거나 옮기는 쓰기의 `folder`가 없는 폴더이거나 그 종류를 받지 않는 폴더이면 쓰기를 거절하고, API는 이를 만들기 요청에는 404 `not_found`로, 옮기기 요청에는 그 항목의 `error.code` `not_found`로 답해야 한다(SHALL).

#### Scenario: 만들면서 받지 않는 폴더를 적는다

- **GIVEN** 공간 `team-a` 아래에 VM 폴더 `legacy`가 있다
- **WHEN** `spec.folder`를 `legacy`의 id로 적어 `POST /networks`를 부른다
- **THEN** 404 `not_found`다

#### Scenario: 옮기는 사이에 대상이 지워진다

- **GIVEN** 옮기기 요청이 대상 폴더를 찾은 뒤 자원을 쓰기 전에 그 폴더가 지워졌다
- **WHEN** API가 자원의 새 `folder`를 쓴다
- **THEN** 응답은 200이고 그 항목의 `error.code`는 `not_found`이며 자원은 원래 자리에 남는다

#### Scenario: 폴더가 하나도 없다

- **GIVEN** 마지막 폴더를 지웠다
- **WHEN** 지운 폴더의 id를 가리키는 쓰기가 온다
- **THEN** 폴더가 하나도 없어도 거절한다

#### Scenario: 폴더를 바꾸지 않는 쓰기

- **GIVEN** VM의 `folder`가 없는 폴더를 가리킨 채 저장돼 있다
- **WHEN** `folder`는 그대로 두고 `memory_mib`를 바꾼다
- **THEN** 폴더를 다시 확인하지 않고 받는다

### Requirement: 옮기기에는 대상 폴더와 자원 양쪽의 권한이 든다

API는 `POST /folders/{id}/members`에 대상 폴더 자체의 `inventory.move`를, 옮길 항목마다 지금 자리에서 그 자원의 `inventory.move`를 요구해야 한다(SHALL).

#### Scenario: 대상 폴더에 권한이 없다

- **GIVEN** alice가 폴더 `/teamA`에서 `operator`다(`inventory.move`가 없다)
- **WHEN** alice가 `/teamA`로 VM을 옮긴다
- **THEN** 요청 전체가 403이다. 볼 수 없는 폴더로 옮기면 없는 폴더와 같은 404다

#### Scenario: 양쪽에 권한이 있다

- **GIVEN** 사용자가 두 폴더에서 `inventory.move`만 든 역할을 받았다
- **WHEN** 한 폴더의 공유 CPU VM `web`을 다른 폴더로 옮긴다
- **THEN** 그 항목의 `ok`가 참이다

#### Scenario: 자원 쪽에 권한이 없다

- **GIVEN** 사용자가 대상 폴더의 `inventory.move`는 있고, 자원은 읽기만 할 수 있거나 볼 수 없다
- **WHEN** 그 자원을 옮긴다
- **THEN** 응답은 200이고, 읽을 수 있는 자원의 항목은 `error.code`가 `forbidden`, 볼 수 없는 자원의 항목은 없는 자원과 같은 `not_found`다
- **AND** 어느 쪽도 옮기지 않는다

#### Scenario: 대상 폴더 자체에만 받은 권한

- **GIVEN** 사용자가 `/src`에서는 아래로 내려가는 grant로, `/dst`에서는 내려가지 않는(`propagate`가 거짓) grant로 `inventory.move`를 받았다
- **WHEN** `/src`의 VM을 `/dst`로 옮기고, `/dst`에 있던 다른 VM을 `/src`로 옮긴다
- **THEN** 앞의 항목은 옮겨지고, 뒤의 항목은 `not_found`다(폴더 자체에만 건 grant는 그 안의 자원에 닿지 않는다)

#### Scenario: 폴더에 들지 않은 자원

- **GIVEN** 사용자가 공간 `team-a`에서만 아래로 내려가는 grant로 `inventory.move`를 받았다
- **WHEN** 맨 위의 공용 네트워크 `lan`과 맨 위의 VM `r1`을 `team-a`로 옮긴다
- **THEN** `lan`은 `forbidden`, `r1`은 `not_found`다
- **AND** 맨 위의 자원은 루트에서 아래로 내려가는 `inventory.move`나 그 자원에 건 grant가 있어야 옮긴다

#### Scenario: 객체 하나에 받은 권한

- **GIVEN** 사용자가 VM 하나에 건 grant로 그 VM의 `inventory.move`를, 자기 폴더에서 `inventory.move`를 받았다
- **WHEN** 그 VM을 자기 폴더로 옮긴다
- **THEN** 옮겨지고, 그 뒤 그 VM은 새 폴더의 권한을 따른다

#### Scenario: 컨테이너를 옮긴다

- **WHEN** 양쪽의 이동 권한은 있지만 도착 폴더에 `vm.container`가 없는 사용자가 커널을 공유하는 컨테이너를 그 폴더로 옮긴다
- **THEN** 해당 항목은 `forbidden`으로 거절한다. 강한 격리에는 이 추가 권한이 필요 없다

### Requirement: 맨 위로 옮기면 폴더가 없는 자원이 된다

API는 폴더 id 자리에 `root`를 받으면 루트의 `inventory.move`를 확인하고 자원의 `folder` 칸을 없애야 한다(SHALL).

#### Scenario: 맨 위로

- **GIVEN** VM `a1`이 폴더에 들어 있다
- **WHEN** 관리자가 `POST /folders/root/members`로 `a1`을 옮긴다
- **THEN** 200이고 그 뒤 `GET /vms/a1`의 `spec`에 `folder` 칸이 없다

#### Scenario: 루트의 권한이 없다

- **GIVEN** 사용자가 자기 폴더에서만 `inventory.move`를 받았다
- **WHEN** 그 폴더의 VM을 `root`로 옮긴다
- **THEN** 요청 전체가 403이다

#### Scenario: 여러 종류

- **WHEN** VM과 네트워크를 한 요청으로 `root`에 옮긴다
- **THEN** 종류를 가리지 않고 받는다

### Requirement: 항목의 실패는 그 항목에만 남는다

API는 옮기지 못한 항목의 까닭을 그 항목의 `error`에 담고 나머지 항목은 옮기며 200으로 답해야 한다(SHALL).

#### Scenario: 섞인 결과

- **GIVEN** 종류 폴더를 아직 쓰는 클러스터에 VM 폴더 `/teamB`가 있다
- **WHEN** VM `a1`, 네트워크 `lan-a`, 없는 VM `nope`을 한 요청으로 `/teamB`에 옮긴다
- **THEN** 200이고 `items`는 요청한 차례대로 `ok`가 참, 거짓, 거짓이며 뒤의 둘은 `error.code`가 `invalid_request`와 `not_found`다
- **AND** `a1`은 `/teamB`로 옮겨진다

#### Scenario: 할당량을 넘는 항목

- **GIVEN** 라우터 상한 1이 찬 폴더다
- **WHEN** 맨 위의 라우터를 그 폴더로 옮긴다
- **THEN** 200이고 그 항목의 `error.code`는 `quota_exceeded`다

#### Scenario: 읽을 수 없는 요청

- **WHEN** `items[].kind`가 없는 종류 이름이거나 본문에 모르는 칸이 있다
- **THEN** 항목을 하나도 옮기지 않고 요청 전체를 400으로 거절한다

#### Scenario: 빈 목록

- **WHEN** 대상 폴더의 권한이 있는 사용자가 `items`를 빈 배열로 보낸다
- **THEN** 200이고 응답의 `items`도 빈 배열이다

### Requirement: 이미 그 폴더에 있는 자원은 다시 쓰지 않는다

API는 옮길 자원이 이미 대상 폴더에 있으면 자원을 쓰지 않고 그 항목을 성공(`ok`)으로 답해야 한다(SHALL).

#### Scenario: 같은 폴더로

- **GIVEN** VM `a1`이 이미 `/team-a`에 있고 `/team-a`의 VM 수 상한이 찼다
- **WHEN** `a1`을 `/team-a`로 옮긴다
- **THEN** 할당량을 보지 않고 `ok`가 참이다

### Requirement: 옮기기는 자원의 폴더만 바꾼다

API는 자원을 옮길 때 저장된 스펙에서 `folder`만 바꾸고 레이블과 나머지 칸은 그대로 두며, VM이 켜져 있어도 옮겨야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** VM `bare`가 켜져 있다
- **WHEN** 폴더 `dev`로, 이어서 폴더 `prod`로 옮긴다
- **THEN** 두 번 모두 항목의 `ok`가 참이고 VM의 전원을 바꾸지 않는다

#### Scenario: VM에 딸린 것

- **GIVEN** VM `web`에 볼륨이 붙어 있고 백업이 있다
- **WHEN** `web`을 `/team-a`에서 `/team-b`로 옮긴다
- **THEN** 따로 옮기지 않아도 그 볼륨(공유 디스크는 빼고)과 백업, `web`의 Task에 닿는 권한이 `/team-b`를 따른다

#### Scenario: VM이 쓰는 네트워크와 풀

- **GIVEN** VM `web`의 NIC와 디스크가 `/team-a`의 네트워크와 스토리지 풀을 쓴다
- **WHEN** `web`만 `/team-b`로 옮긴다
- **THEN** 네트워크와 풀은 `/team-a`에 남고, 그것을 새로 붙일 때 드는 `network.assign`이나 `storage.allocate`는 보지 않는다

### Requirement: 그사이 바뀐 자원은 다시 읽어 옮긴다

API는 읽은 뒤 쓰기 전에 자원이 바뀌었으면 다시 읽어 권한부터 다시 확인하기를 모두 10번까지 하고, 그래도 쓰지 못하면 그 항목의 `error.code`를 `busy`로 답해야 한다(SHALL).

#### Scenario: 계속 바뀌는 자원

- **GIVEN** 다른 쓰기가 자원 `web`의 리비전을 계속 바꾼다
- **WHEN** 열 번 모두 리비전이 어긋난다
- **THEN** 그 항목의 `error.code`는 `busy`이고 메시지는 `vm "web" kept changing; try again`이다

### Requirement: 모든 노드가 아는 종류만 옮긴다

API는 `folders`를 모르는 노드가 있으면 옮기기 요청 전체를 409 `cluster_upgrading`으로 거절하고, 보안 그룹은 `spaces-only`를, 노드와 노드 그룹은 `folder-hosts`를 모르는 노드가 있으면 그 항목만 `error.code`를 `cluster_upgrading`으로 답해야 한다(SHALL).

#### Scenario: 섞인 판에서 노드와 VM을 함께 옮긴다

- **GIVEN** 모든 노드가 `folders`를 알고 한 노드가 `folder-hosts`를 모른다
- **WHEN** VM 하나와 노드 하나를 공간으로 옮긴다
- **THEN** 200이고 VM은 옮겨지며 노드 항목은 `error.code`가 `cluster_upgrading`이다. 미리 보기도 노드 항목에 같은 답을 한다

### Requirement: 노드 그룹은 새 자리에서 맞는 스펙일 때만 옮긴다

API는 노드 그룹을 옮길 때 새 폴더를 넣은 스펙을 노드 그룹 바꾸기와 같은 검사로 확인하고, 맞지 않으면 옮기지 않고 까닭을 그 항목의 `error`에 담아야 한다(SHALL).

#### Scenario: 공간 전용 그룹을 맨 위로

- **GIVEN** 노드 그룹 `a-hosts`가 공간 `team-a`에 있고 `reserve`의 `for`가 `folder`다
- **WHEN** `a-hosts`를 `root`로 옮긴다
- **THEN** 응답은 200이고 그 항목의 `error.code`는 `invalid_request`, 메시지는 `reserve for folder needs the group in a folder`다

#### Scenario: 멤버 노드의 자리

- **WHEN** 노드 그룹을 다른 폴더로 옮긴다
- **THEN** 그룹의 `folder`만 바뀌고 멤버 노드의 `folder`는 그대로다

### Requirement: 미리 보기는 확인만 하고 쓰지 않는다

API는 `dry_run=true`이면 항목마다 따로 종류·권한·기능과 VM의 전용 자원 권한·할당량, 공유 폴더와 버킷의 크기 제한 유무, 노드 그룹의 스펙을 확인해 옮기기와 같은 꼴로 답하고 아무것도 쓰지 않아야 한다(SHALL).

#### Scenario: 쓰지 않는다

- **GIVEN** VM 수 상한이 1인 공간 `/team-a`에 VM `a1`이 있고 VM `x`는 폴더 `/old`에 있다
- **WHEN** `x`와 `a1`을 `/team-a`로 옮기는 미리 보기를 부른다
- **THEN** 200이고 클러스터 리비전과 `x`의 폴더가 그대로다
- **AND** `x`의 `error.code`는 `quota_exceeded`, `a1`의 `ok`는 참이다. `x`를 실제로 옮겨도 같은 `quota_exceeded`다

#### Scenario: 디스크 상한이 있는 공간으로 옮긴다

- **GIVEN** NFS 풀의 공유 폴더 `docs`에 크기 제한이 없다
- **WHEN** `items`에 `{"kind":"shared-folder","key":"docs"}`를 넣어 디스크 상한 1 GiB인 공간으로 옮긴다
- **THEN** 미리 보기와 실제 요청 모두 그 항목의 `ok`가 거짓이고 `error.code`는 `share_limit_required`다

#### Scenario: 버킷에 객체 수 제한만 있다

- **WHEN** 버킷의 `quota_bytes`가 없고 도착지 또는 그 조상에 `disk_bytes` 상한이 있다
- **THEN** 미리 보기와 실제 옮기기 모두 해당 항목의 `error.code`는 `bucket_limit_required`다. 버킷의 원래 위치를 유지한다

#### Scenario: 미리 보기에만 있는 칸

- **WHEN** `dry_run` 없이 옮긴다
- **THEN** 응답에 `quota`와 `access`가 없다

### Requirement: 미리 보기는 대상 폴더의 할당량 전·후를 보인다

API는 대상이 폴더인 미리 보기에 대상 폴더의 하위 트리 사용량과, 대상과 그 조상 가운데 할당량이 있는 폴더마다의 상한과 사용량을 옮기기 전과 뒤로 나눠 `quota`에 담아야 한다(SHALL).

#### Scenario: 상한을 넘는 옮기기

- **GIVEN** 상한이 `{"vms": 1}`인 공간 `/team-a`에 VM이 한 대 있다
- **WHEN** VM `x`를 `/team-a`로 옮기는 미리 보기를 부른다
- **THEN** `quota.before.vms`는 1, `quota.after.vms`는 2다. 할당량에 막힌 항목도 옮긴 것으로 센다
- **AND** `quota.limits[0]`은 `path`가 `/team-a`, `quota`가 `{"vms": 1}`, `after.vms`가 2다

#### Scenario: 맨 위로 옮기기

- **WHEN** 대상이 `root`인 미리 보기를 부른다
- **THEN** 응답에 `quota`가 없다

#### Scenario: 볼 수 없는 조상의 상한

- **GIVEN** 부르는 사람이 대상 폴더는 읽지만 상한이 있는 부모 폴더는 읽지 못한다
- **WHEN** 미리 보기를 부른다
- **THEN** 그 부모는 `quota.limits`에 나오지 않는다

### Requirement: 미리 보기는 권한이 빠지는 주체를 유효 권한으로 가린다

API는 미리 보기에서 자원의 지금 자리에 grant가 닿는 사용자(전역 역할과 그룹의 grant까지 합친 권한)와 그룹(그 그룹의 grant만 합친 권한)마다 지금 자리와 대상 자리의 권한을 견줘, 빠지는 권한이 있는 주체만 `access`의 `loses`에 `lost_privileges`와 함께 담아야 한다(SHALL).

#### Scenario: 대상 쪽 그룹으로 이어지는 사용자

- **GIVEN** erin은 `src`에서 `operator`이고, erin이 든 그룹은 `dst`에서 `operator`다
- **AND** frank는 `src`에서 `operator`, `dst`에서 `viewer`다
- **WHEN** `src`의 VM을 `dst`로 옮기는 미리 보기를 부른다
- **THEN** `loses`에는 frank만 있고, `lost_privileges`에는 `vm.power`가 있으며 `system.read`는 없다

#### Scenario: 그룹

- **GIVEN** 그룹 `legacy-ops`가 `/old`에서 `viewer`를 받았다
- **WHEN** `/old`의 VM `x`를 `/team-a`로 옮기는 미리 보기를 부른다
- **THEN** `loses`에 `type`이 `group`, `name`이 `legacy-ops`인 줄이 있고 `lost_privileges`는 `system.read`, `alert.read`, `cluster.read`다

#### Scenario: 잃는 것이 없는 항목

- **WHEN** 항목이 이미 대상 폴더에 있거나 아무도 권한을 잃지 않는다
- **THEN** 그 항목은 `access`에 나오지 않는다

#### Scenario: 거절된 항목

- **WHEN** 한 항목은 할당량·전용 자원 권한·노드 그룹 스펙의 검사에 막히고, 다른 항목은 종류·권한·기능 때문에 거절된다
- **THEN** 앞의 항목은 `ok`가 거짓이어도 잃는 주체가 있으면 `access`에 나오고, 뒤의 항목은 나오지 않는다

### Requirement: 미리 보기는 볼 수 없는 grant의 내용을 숨긴다

API는 미리 보기의 `lost_privileges`에 부르는 사람이 볼 수 있는 grant가 주는 권한만 담고, 그것이 비는 주체는 이름 없이 `hidden`의 수로만 세야 한다(SHALL).

#### Scenario: grant를 하나도 볼 수 없다

- **GIVEN** dave는 두 폴더에서 `inventory.move`만 받아 그룹 `legacy-ops`의 grant를 볼 수 없다
- **WHEN** dave가 그 그룹이 권한을 잃는 옮기기의 미리 보기를 부른다
- **THEN** `loses`는 비어 있고 `hidden`은 1이다

#### Scenario: 일부만 볼 수 있다

- **GIVEN** gina가 `/src/sub`에서 `viewer`, `/src`에서 `operator`를 받았고, carl은 `/src/sub`의 grant만 볼 수 있다
- **WHEN** carl이 `/src/sub`의 VM을 다른 폴더로 옮기는 미리 보기를 부른다
- **THEN** gina의 `lost_privileges`에 `system.read`는 있고 `vm.power`는 없으며 `hidden`은 0이다

### Requirement: 옮기기는 원본 폴더까지 감사에 남긴다

API는 성공한 항목이 하나라도 있으면 그 항목들의 종류·이름·원본 폴더 경로와 대상 경로를 한 감사 설명에 적고, 대상과 원본 폴더의 id를 감사 줄에 남겨야 한다(SHALL).

#### Scenario: 여러 항목

- **WHEN** 맨 위의 VM `a-web`, 네트워크 `a-lan`, 풀 `a-pool`을 `/team-a`로 옮긴다
- **THEN** 감사 설명은 `folder move vm a-web /, network a-lan /, storage-pool a-pool / -> /team-a`다

#### Scenario: 폴더에서 폴더로

- **WHEN** VM `x`를 `/old`에서 `/team-a`로 옮긴다
- **THEN** 감사 설명은 `folder move vm x /old -> /team-a`이고, 감사 줄의 `folders`에 두 폴더의 id가 모두 있다

#### Scenario: 폴더의 기록에서 찾는다

- **GIVEN** VM `web`을 `/team-a/prod`로 옮긴 뒤 `/team-a`의 이름을 바꿨다
- **WHEN** 관리자가 그 폴더의 감사 기록을 하위까지 본다
- **THEN** `folder move vm web / -> /team-a/prod`가 나온다

#### Scenario: 미리 보기의 기록

- **WHEN** 미리 보기를 부른다
- **THEN** 감사 줄의 결과는 `dry_run`이다

### Requirement: CLI는 여러 트리의 항목을 공간으로만 함께 옮긴다

CLI `folder members move`는 `KIND/NAME` 항목을 한 요청으로 보내되, 서로 다른 트리의 항목이 섞였으면 대상이 공간일 때만 보내고 아니면 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 한 요청으로 보낸다

- **WHEN** `orbivisorctl folder members move /teamA vm/web vm/db`를 실행한다
- **THEN** CLI는 경로를 폴더 id로 풀어 `POST /folders/{id}/members`를 한 번 부르고, 본문의 `items`는 `vm`/`web`, `vm`/`db` 차례다

#### Scenario: 섞인 항목을 맨 위로

- **WHEN** `orbivisorctl folder members move / vm/web network/lan`을 실행한다
- **THEN** 폴더 목록만 읽고 옮기기 요청은 보내지 않은 채 VM, 네트워크 트리의 자원, 스토리지 풀을 따로 옮기거나 공간으로 옮기라는 오류로 끝난다

#### Scenario: 받는 항목의 꼴

- **WHEN** 항목을 적는다
- **THEN** `vm`, `network`, `router`, `floating-ip`(`fip`), `load-balancer`(`lb`), `network-migration`, `storage-pool`(`pool`), `node`, `node-group`을 받는다
- **AND** `volume/x`처럼 모르는 종류이거나 `vm/`처럼 이름이 없으면 요청을 보내기 전에 실패한다

### Requirement: CLI는 옮기지 못한 항목이 있으면 실패로 끝난다

CLI `folder members move`는 표 출력에서 항목마다 결과 한 줄을 보이고 옮기지 못한 항목이 하나라도 있으면 그 수를 알리며 실패로 끝나야 한다(SHALL).

#### Scenario: 둘 가운데 하나가 실패한다

- **GIVEN** `vm/web`은 옮겨지고 `vm/db`는 `quota_exceeded`로 거절된다
- **WHEN** 둘을 `/teamA`로 옮긴다
- **THEN** 앞은 `vm web: moved to /teamA`, 뒤는 `vm db: folder /teamA would use 3 of 2 VMs (quota_exceeded)`로 보인다
- **AND** 명령은 `1 of 2 items were not moved`로 실패한다

### Requirement: 네트워크와 풀 목록을 폴더로 거른다

CLI의 `network list`와 `pool list`는 `--folder`를 받으면 그 폴더에 바로 든 자원만, `--recursive`까지 받으면 하위 폴더에 든 자원까지 보여야 한다(SHALL).

#### Scenario: 하위까지

- **GIVEN** 공간 `/team-a`에 네트워크 `lan1`, 그 하위 폴더에 `lan2`가 있다
- **WHEN** `network list --folder /team-a`와, 거기에 `--recursive`를 더한 명령을 실행한다
- **THEN** 앞은 `lan1`만, 뒤는 `lan1`과 `lan2`를 보인다

#### Scenario: 폴더 없이 recursive만

- **WHEN** `--folder` 없이 `--recursive`를 준다
- **THEN** 명령을 거절한다

### Requirement: 웹은 끌어 놓아도 확인 창을 거친다

웹 화면은 자원을 트리의 폴더에 끌어 놓거나 "폴더로 옮기기"를 누르면 바로 옮기지 않고, 대상과 미리 보기의 할당량 전·후, 권한을 잃는 주체, 옮길 수 없는 까닭을 담은 확인 창을 먼저 띄워야 한다(SHALL).

#### Scenario: 끌어 놓기

- **GIVEN** `/team-a`의 vCPU 상한은 16, 사용량은 6이고, vCPU 4개인 VM `db-01`에 그룹 `infra-ops`의 grant가 닿는다
- **WHEN** `db-01`을 트리의 `team-a`에 놓는다
- **THEN** 대상이 `team-a`로 골라진 확인 창에 vCPU `6 → 10 of 16`과, `infra-ops`가 잃는 권한이 사람 말로 보인다
- **AND** 확인을 눌러야 `db-01`을 옮기는 요청이 간다

#### Scenario: 여러 행을 끈다

- **GIVEN** 내용 표에서 자원 셋을 골랐고 그 가운데 하나는 옮길 권한이 없다
- **WHEN** 고른 행 가운데 옮길 수 있는 하나를 끈다
- **THEN** 옮길 수 있는 둘이 함께 간다. 고르지 않은 행을 끌면 그 행만 가고, 옮길 권한이 없는 행은 끌리지 않는다

#### Scenario: 폴더로 옮기기 단추

- **WHEN** 목록에서 여러 자원을 고른다
- **THEN** "폴더로 옮기기" 단추가 고른 수 가운데 옮길 권한이 있는 수를 `2/3`처럼 보이고, 0이면 잠긴다
- **AND** VM 목록에서는 볼 수 있는 공간이나 VM 폴더가 하나도 없거나 어디에도 `inventory.move`가 없으면 단추가 없다

### Requirement: 웹은 놓을 수 없는 자리를 까닭과 함께 거절한다

웹 화면은 끄는 자원 가운데 하나라도 그 자리가 받지 않거나, 사용자에게 그 자리의 `inventory.move`가 없거나, 모두 이미 거기에 있으면 그 까닭을 보이고 놓기를 받지 않아야 한다(SHALL).

#### Scenario: 받지 않는 종류

- **GIVEN** 종류 폴더가 남은 클러스터에 VM 폴더 `infra`와 스토리지 폴더 `ceph`가 있다
- **WHEN** VM을 `ceph` 위로, VM·네트워크·스토리지 풀을 함께 `infra` 위로 끈다
- **THEN** 앞은 VM이 스토리지 폴더에 들 수 없다고, 뒤는 고른 것 가운데 들 수 없는 네트워크와 스토리지 풀만 모아 알린다
- **AND** 공간과 공용은 세 종류를 모두 받는다

#### Scenario: 공간 묶음의 맨 위

- **WHEN** 어떤 자원이든 공간 묶음의 맨 위로 끈다
- **THEN** 그 자리에는 공간만 두니 공간 하나에 놓으라고 알린다

#### Scenario: 옮기기 권한이 없는 자리

- **GIVEN** 사용자에게 공간 `team-b`의 `inventory.move`가 없다
- **WHEN** VM을 `team-b`에 놓는다
- **THEN** `team-b`의 옮기기 권한이 없다고 알리고 확인 창을 띄우지 않는다

#### Scenario: 이미 거기에 있다

- **WHEN** 끄는 자원이 모두 그 폴더에 있다
- **THEN** 이미 이 폴더에 있다고 알린다. 하나라도 다른 자리에 있으면 놓을 수 있다

### Requirement: 웹은 할당량을 넘는 옮기기를 막는다

웹 화면은 미리 보기에서 상한을 넘으면서 늘어나는 차원이 하나라도 있으면 경고를 보이고 옮기기 단추를 잠가야 한다(SHALL).

#### Scenario: 상한을 넘는다

- **GIVEN** `/team-a`의 vCPU 상한이 4다
- **WHEN** VM `db-01`의 옮길 곳으로 `/team-a`를 고른다
- **THEN** 상한을 넘는다는 줄과 경고가 보이고 옮기기 단추가 잠긴다

### Requirement: 웹의 확인 창은 옮길 수 있는 것만 보낸다

웹 화면의 확인 창은 고른 자원을 모두 받고 사용자에게 `inventory.move`가 있는 자리만 대상으로 내놓고, 이미 그 자리에 있는 자원과 미리 보기가 거절한 자원을 뺀 나머지만 옮긴 뒤 성공과 실패의 수를 알려야 한다(SHALL).

#### Scenario: 옮기기에서 공용을 고른다

- **WHEN** 웹에서 맨 위로 옮길 대상이나 공용에 있는 자원의 현재 폴더를 확인한다
- **THEN** 공용이라는 표시 이름을 쓴다. 폴더가 있는 자원은 그 경로를 보이고 맨 위로 옮길 때는 `root`를 쓴다. 공용 내용 조회에 쓰는 `root-shared`와 구분한다

#### Scenario: 일부만 옮길 수 있다

- **GIVEN** 고른 VM 셋 가운데 하나는 이미 대상 폴더에 있고 하나는 미리 보기에서 `forbidden`이다
- **WHEN** 확인 창을 본다
- **THEN** 이미 그 자리에 있는 수와 거절된 까닭이 보이고, 단추는 한 개를 옮긴다고 적는다

#### Scenario: 옮긴 결과

- **WHEN** 둘을 옮겨 하나가 실패한다
- **THEN** 두 개 중 한 개가 성공하고 한 개가 실패했다는 알림이 실패한 자원의 이름과 까닭을 담고 닫을 때까지 남는다

### Requirement: 웹의 자원 추가는 서버가 옮길 수 있다고 한 자원만 고르게 한다

웹의 "자원 추가" 창은 찾은 자원 가운데 서버가 그 폴더로 옮길 수 있다고 판정한 줄만 고를 수 있게 하고, 고른 자원의 미리 보기를 보인 뒤 한 요청으로 옮겨야 한다(SHALL).

#### Scenario: 여러 종류를 추가한다

- **GIVEN** 공간 `team-a`에 라우터 `a-gateway`가 이미 있고, 사용자는 `locked-vm`을 옮길 권한이 없다
- **WHEN** "자원 추가"에서 VM `db-02`와 네트워크 `a-backend`를 골라 옮긴다
- **THEN** `a-gateway`와 `locked-vm`의 줄은 까닭과 함께 고를 수 없다
- **AND** 고른 수와 할당량 전·후, 권한을 잃는 그룹이 보이고, 두 항목이 요청 하나로 `team-a`에 간다

#### Scenario: 찾는 범위

- **GIVEN** VM 폴더 `infra`와 공간 `team-a`가 있고, VM `db-02`는 `infra`에, `db-01`은 맨 위에 있다
- **WHEN** `infra`의 "자원 추가"를 열고, `team-a`의 "자원 추가"에서 맨 위만 보기를 고른다
- **THEN** 앞의 종류 거르기에는 그 폴더가 받는 VM과 템플릿만 있고, 뒤에는 서버가 거른 `db-01`은 있고 `db-02`는 없다
- **AND** 한 번에 50줄까지 찾는다

### Requirement: 웹은 새 자원을 둘 폴더를 만들 권한이 있는 자리로 정한다

웹 화면은 네트워크·라우터·부하 분산기·유동 IP·스토리지 풀·노드 그룹을 만들 때 그 종류를 받는 폴더와 맨 위 가운데 사용자가 그 종류의 설정 권한을 가진 자리만 새 자원을 둘 곳으로 써야 한다(SHALL).

#### Scenario: 고를 수 있는 자리

- **GIVEN** 사용자가 공간 `team-a`와 `team-b`를 볼 수 있지만 `network.config`는 `team-a` 안에서만 받았다
- **WHEN** 네트워크 만들기 화면의 폴더 칸을 연다
- **THEN** `/team-a`만 있고 맨 위와 `/team-b`는 없다
- **AND** 보는 권한은 네트워크·라우터·부하 분산기·유동 IP가 `network.config`, 스토리지 풀이 `storage.config`, 노드 그룹이 `cluster.admin`이다

#### Scenario: 처음 값

- **WHEN** 주소에 `?folder=<폴더 id>`가 있고 그 폴더가 고를 수 있는 자리다
- **THEN** 그 폴더로 시작한다
- **AND** 그렇지 않으면 맨 위로, 맨 위에 권한이 없으면 고를 수 있는 폴더 가운데 경로가 가장 앞선 것으로 시작한다

#### Scenario: 폴더 칸이 없다

- **WHEN** 그 종류를 받는 폴더가 하나도 보이지 않거나, 유동 IP를 빠른 만들기로 만든다
- **THEN** 폴더 칸이 없고 처음 값의 자리에 만든다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 자원은 자기 종류를 받는 폴더나 공간에만 옮긴다 | `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-types/src/folder.rs::FolderKind` `crates/orbivisor-types/src/folder.rs::of` `crates/orbivisor-types/src/folder.rs::member_kinds` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` `crates/orbivisor-api/tests/workspaces.rs::workspace_parent_rules` `crates/orbivisor-api/tests/workspaces.rs::one_workspace_one_grant_covers_every_kind` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` `crates/orbivisor-types/src/folder.rs::workspace_accepts_every_tree` `crates/orbivisor-api/tests/buckets.rs::a_quota_folder_needs_a_size` `crates/orbivisor-types/src/folder.rs::folder_kind_maps_resource_kinds` | 시험 |
| 없거나 받지 않는 폴더를 가리키는 쓰기는 저장되지 않는다 | `crates/orbivisor-cluster/src/folders.rs::check_write` | `crates/orbivisor-cluster/src/folders.rs::a_missing_folder_is_refused_even_when_no_folder_is_left` `crates/orbivisor-cluster/src/folders.rs::a_resource_must_point_to_a_folder_of_its_tree` `crates/orbivisor-cluster/src/folders.rs::an_unchanged_folder_reference_is_not_checked` `crates/orbivisor-api/tests/workspaces.rs::workspace_parent_rules` | 시험 |
| 옮기기에는 대상 폴더와 자원 양쪽의 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-types/src/authz.rs::InventoryMove` `crates/orbivisor-types/src/authz_eval.rs::reaches` `crates/orbivisor-api/src/containers.rs::check_privilege` | `crates/orbivisor-api/tests/permissions.rs::moving_members_needs_both_sides_and_changes_the_view` `crates/orbivisor-api/tests/numa.rs::moving_a_dedicated_vm_needs_the_privilege_in_the_new_folder` | 시험 |
| 맨 위로 옮기면 폴더가 없는 자원이 된다 | `crates/orbivisor-api/src/folders.rs::move_members` | `crates/orbivisor-api/tests/permissions.rs::moving_members_needs_both_sides_and_changes_the_view` | 시험 |
| 항목의 실패는 그 항목에만 남는다 | `crates/orbivisor-api/src/folders.rs::move_members` `crates/orbivisor-api/src/folders.rs::MemberRef` | `crates/orbivisor-api/tests/permissions.rs::moving_members_needs_both_sides_and_changes_the_view` `crates/orbivisor-api/tests/quotas.rs::creating_past_the_vm_count_is_refused_with_the_folder_path` `crates/orbivisor-api/tests/sdn_routing.rs::routers_follow_network_folders` | 시험 |
| 이미 그 폴더에 있는 자원은 다시 쓰지 않는다 | `crates/orbivisor-api/src/folders.rs::move_one` | — | 코드 |
| 옮기기는 자원의 폴더만 바꾼다 | `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-api/src/authz/owners.rs::backup` `crates/orbivisor-api/src/authz/owners.rs::task` | — | 코드 |
| 그사이 바뀐 자원은 다시 읽어 옮긴다 | `crates/orbivisor-api/src/folders.rs::move_one` | — | 코드 |
| 모든 노드가 아는 종류만 옮긴다 | `crates/orbivisor-api/src/folders.rs::move_members` `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/cluster.rs::require_feature` | — | 코드 |
| 노드 그룹은 새 자리에서 맞는 스펙일 때만 옮긴다 | `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/node_groups.rs::check` `crates/orbivisor-types/src/gpu/group.rs::validate` | — | 코드 |
| 미리 보기는 확인만 하고 쓰지 않는다 | `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/folders.rs::move_members` `crates/orbivisor-api/src/shares.rs::check_limit` `crates/orbivisor-api/src/buckets.rs::check_limit` `crates/orbivisor-api/src/quota.rs::limits_disk` | `crates/orbivisor-api/tests/previews.rs::move_dry_run_previews_quota_and_lost_access` `crates/orbivisor-api/tests/shares.rs::a_folder_with_a_disk_quota_needs_limited_shares` | 시험 |
| 미리 보기는 대상 폴더의 할당량 전·후를 보인다 | `crates/orbivisor-api/src/quota.rs::preview_moves` | `crates/orbivisor-api/tests/previews.rs::move_dry_run_previews_quota_and_lost_access` | 시험 |
| 미리 보기는 권한이 빠지는 주체를 유효 권한으로 가린다 | `crates/orbivisor-api/src/folders.rs::access_losses` `crates/orbivisor-api/src/folders.rs::move_members` | `crates/orbivisor-api/tests/previews.rs::move_preview_compares_effective_privileges` `crates/orbivisor-api/tests/previews.rs::move_dry_run_previews_quota_and_lost_access` | 시험 |
| 미리 보기는 볼 수 없는 grant의 내용을 숨긴다 | `crates/orbivisor-api/src/folders.rs::access_losses` `crates/orbivisor-api/src/permissions.rs::grant_visible` | `crates/orbivisor-api/tests/previews.rs::move_preview_hides_privileges_of_unseen_grants` `crates/orbivisor-api/tests/previews.rs::move_dry_run_previews_quota_and_lost_access` | 시험 |
| 옮기기는 원본 폴더까지 감사에 남긴다 | `crates/orbivisor-api/src/folders.rs::move_members` `crates/orbivisor-api/src/audit.rs::AuditNote` | `crates/orbivisor-api/tests/workspaces.rs::one_workspace_one_grant_covers_every_kind` `crates/orbivisor-api/tests/previews.rs::audit_filters_by_folder` | 시험 |
| CLI는 여러 트리의 항목을 공간으로만 함께 옮긴다 | `crates/orbivisorctl/src/access.rs::members_move` `crates/orbivisorctl/src/access.rs::member_item` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` `crates/orbivisorctl/src/access.rs::parses_items_targets_and_externals` | 시험 |
| CLI는 옮기지 못한 항목이 있으면 실패로 끝난다 | `crates/orbivisorctl/src/access.rs::members_move` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 네트워크와 풀 목록을 폴더로 거른다 | `crates/orbivisorctl/src/access.rs::FolderFilter` | — | 코드 |
| 웹은 끌어 놓아도 확인 창을 거친다 | `web/src/folders/MoveDialog.tsx::MoveDialog` `web/src/folders/MoveDialog.tsx::MovePreviewBox` `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/inventory/ContentsPane.tsx::ContentsPane` `web/src/folders/MoveButton.tsx::MoveButton` `web/src/vms/VmListPage.tsx::VmListPage` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 웹은 놓을 수 없는 자리를 까닭과 함께 거절한다 | `web/src/inventory/model.ts::dropRefusal` `web/src/inventory/model.ts::alreadyThere` `web/src/inventory/InventoryPage.tsx::TreePane` `web/src/inventory/InventoryTree.tsx::InventoryTree` | `web/src/inventory/model.test.ts` | 시험 |
| 웹은 할당량을 넘는 옮기기를 막는다 | `web/src/folders/MoveDialog.tsx::quotaOver` `web/src/inventory/AddResourcesDialog.tsx::AddResourcesDialog` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 웹의 확인 창은 옮길 수 있는 것만 보낸다 | `web/src/folders/MoveDialog.tsx::moveTargets` `web/src/folders/MoveDialog.tsx::MoveDialog` `web/src/folders/MoveDialog.tsx::announceMove` `web/src/folders/MoveDialog.tsx::nodeLabel` `web/src/inventory/AddResourcesDialog.tsx` | — | 코드 |
| 웹의 자원 추가는 서버가 옮길 수 있다고 한 자원만 고르게 한다 | `web/src/inventory/AddResourcesDialog.tsx::AddResourcesDialog` | `web/src/inventory/AddResources.test.tsx` | 시험 (실기 미확인) |
| 웹은 새 자원을 둘 폴더를 만들 권한이 있는 자리로 정한다 | `web/src/folders/FolderSelect.tsx::useNewFolder` `web/src/folders/FolderSelect.tsx::FolderSelect` `web/src/networks/create/common.tsx::folderPanel` `web/src/routing/create/FipQuick.tsx::FipQuick` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 버킷이 들어갈 수 있는 트리와 위치 변경 전 크기 검사, CLI 종류 목록을 확인했다.

- **1100a375 대조** — 자원을 공용으로 옮기는 값과 공용 내용을 조회하는 값을 구분했다. 표시 변경이며 옮기기 요청의 계약은 같다.

- **계보**:
  - 계획 62(설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` §5·§13)가 종류별 트리와 `POST /folders/{id}/members`, 항목마다의
    결과, 양쪽의 `inventory.move`를 만들었다. 계획 66이 라우터와 유동 IP를, 계획 67이 부하
    분산기와 네트워크 옮기기 기록을 네트워크 트리에 더했다. 계획 62의 리뷰 2는 폴더를 옮길 때만 두 부모 안의 권한까지 요구하고 자원 옮기기는 그대로 두기로 했다(설계의 N1).
  - 계획 83(설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md` §5·§8)이 공간과 미리 보기, 웹의 확인 창과 자원 추가를 더했다.
  - 계획 101(설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`)이 노드와 노드 그룹을, 계획 102(설계
    `docs/superpowers/specs/2026-12-13-space-simplify-design.md`)가 보안 그룹을 옮길 수 있게 하고 루트의 네트워크·풀·템플릿·보안 그룹을 공용으로 만들었다.
  - 설계 문서와 계획 62·66·67·83·102의 문서는 옮기기에 관한 곳만 검색해 읽었다. 계획 101의 계획 문서는 찾지 못했다. 계획 83의 "남은 것"에 화면의 자원
    추가가 있어 그 요구사항에 `(실기 미확인)`을 붙였다(대장 `U-57`).
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` "폴더"의 옮기기 — 항목은 모두 대상 폴더와 같은 트리여야 한다 — 공간과 맨 위는 여러 트리의 항목을 함께 받는다(API). 같은 안내서의
    "공간" 절은 공간이 여러 종류를 담는다고 적었다.
  - `docs/guide/folders.md` "공간"의 담기 — VM을 네트워크 폴더에 넣으면 400이다 — 옮기기는 200이고 그 항목의 `error.code`가 `invalid_request`이며, 만들면서 적으면
    404다. `crates/orbivisor-api/src/folders.rs::move_members`, `crates/orbivisor-cluster/src/folders.rs::check_write`
  - API 설명(`MemberRef`의 `kind`) — `vm`, `network`, `storage-pool`, `node`, `node-group`만 든다 — `router`, `floating-ip`, `load-balancer`,
    `network-migration`, `security-group`도 받는다. `crates/orbivisor-api/src/folders.rs::MemberRef`
  - CLI `folder members move` 도움말 — 받는 항목에 `load-balancer`와 `network-migration`이 없다 — 둘 다 받는다. `crates/orbivisorctl/src/access.rs::member_item`
  - 설계(2026-12-01) §7·§8 — 감사 설명은 `folder move vm a-db-01, network a-backend -> /team-a`, `access`의 줄은 `{item, loses}`다 — 감사 설명은 항목마다 원본
    경로를 담고, `access`의 줄은 `kind`, `key`, `loses`, `hidden`이다. `crates/orbivisor-api/src/folders.rs::AccessLoss`
  - API 설명(`MoveMembersResponse`의 `access`) — 옮길 수 있는 항목 가운데 잃는 것이 있는 것만 담는다 — 할당량·전용 자원 권한·노드 그룹 스펙에 막힌 항목도 담는다.
    `crates/orbivisor-api/src/folders.rs::move_members`
  - 설계(2026-12-12) §4의 옮기기 — 종류 이름이 `node_group`이다 — `node-group`이고 `node_group`은 요청 전체가 400이다(안내서는 맞다).
    `crates/orbivisor-api/src/folders.rs::MemberRef`
  - 설계(2026-12-01) §5 흐름 2 — 다른 화면의 목록 행도 트리에 끌어 놓는다 — 끌기는 `/inventory`의 내용 표에서만 시작하고 다른 목록은 "폴더로 옮기기" 단추를 쓴다.
    `web/src/inventory/ContentsPane.tsx::ContentsPane`
  - `docs/guide/folders.md` "버전이 섞인 클러스터" — 폴더 쪽 기능은 `folders`와 `folder-workspaces`다 — 보안 그룹을 옮기는 데 `spaces-only`가 드는 것이 안내서에 없다.
    `crates/orbivisor-api/src/folders.rs::move_one`
  - `docs/guide/web-ui.md` "한계" — 끌어 놓기는 확인 없이 바로 옮긴다 — 확인 창을 거친다(`docs/guide/folders.md`는 맞다). `web/src/inventory/InventoryPage.tsx::InventoryPage`
- **시험이 없는 시나리오**:
  - 버킷 id로 이동한 결과는 시험에서 단언한다. 이름으로 옮기기와 크기 제한이 없는 버킷의 미리 보기·실제 이동 거절은 코드로 확인했다.
  - 크기 제한이 없는 공유 폴더의 실제 이동 거절은 시험에서, 미리 보기의 같은 거절은 코드에서 확인했다.
  - 자원은 자기 종류를 받는 폴더나 공간에만 옮긴다: "폴더에 들지 않는 종류". "폴더 종류마다 받는 자원"은 종류의 표만 단위 시험이 보고, 거절 메시지는 단언하지 않는다.
  - 없거나 받지 않는 폴더를 가리키는 쓰기는 저장되지 않는다: "옮기는 사이에 대상이 지워진다"(상태 머신의 거절만 시험한다).
  - 옮기기에는 대상 폴더와 자원 양쪽의 권한이 든다: "자원 쪽에 권한이 없다", "대상 폴더 자체에만 받은 권한", "폴더에 들지 않은 자원", "객체 하나에
    받은 권한", 볼 수 없는 대상 폴더의 404.
  - 맨 위로 옮기면 폴더가 없는 자원이 된다: "루트의 권한이 없다", "여러 종류".
  - 항목의 실패는 그 항목에만 남는다: "읽을 수 없는 요청", "빈 목록".
  - 옮기기는 자원의 폴더만 바꾼다(근거 `코드`): "켜진 VM"의 두 번 옮기기가 `ok`인 것은 `crates/orbivisor-api/tests/snapshot_tasks.rs`의 되돌리기 시험이 함께 본다. 전원과 나머지 칸은 단언하지 않는다.
  - 미리 보기는 대상 폴더의 할당량 전·후를 보인다: "볼 수 없는 조상의 상한".
  - 미리 보기는 권한이 빠지는 주체를 유효 권한으로 가린다: "거절된 항목"에서 할당량이 아닌 검사에 막힌 항목과 나오지 않는 항목.
  - 옮기기는 원본 폴더까지 감사에 남긴다: "폴더에서 폴더로"(시험은 모두 맨 위에서 옮긴다), "미리 보기의 기록"(결과 `dry_run`은 `POST /apply`로만 시험한다).
  - CLI는 옮기지 못한 항목이 있으면 실패로 끝난다: 항목마다의 출력 줄.
  - 웹은 끌어 놓아도 확인 창을 거친다: "여러 행을 끈다", "폴더로 옮기기 단추"의 수와 잠금.
  - 웹은 놓을 수 없는 자리를 까닭과 함께 거절한다: "옮기기 권한이 없는 자리"와, 거절된 자리에 놓았을 때 확인 창이 뜨지 않는 것.
  - 웹의 자원 추가는 서버가 옮길 수 있다고 한 자원만 고르게 한다: "찾는 범위"의 50줄.
- **다루지 않는 것**:
  - 공유 폴더와 버킷의 크기 제한 합산과 이동 미리보기 값의 차이 — `folder-quotas`. 공유 폴더 생성·편집 — `shared-folders`.
  - 폴더 만들기·이름 바꾸기·부모 옮기기·지우기와 기능 `folders` — `folders`. 폴더를 옮길 때도 `inventory.move`를 보지만 그 규칙(옛 부모와 새 부모 안 모두)은
    그쪽이다. 종류 폴더와 공간 사이 바꾸기, 합치면서 자원을 옮기는 리더의 일 — `folder-spaces`
  - 폴더의 개수·내용, 자원 찾기와 그 `movable_to` 판정, `/inventory` 화면의 틀 — `inventory-view`
  - 할당량의 셈과 거절의 `details` — `folder-quotas`. 미리 보기의 `quota` 칸은 여기서 다룬다. 켜진 GPU VM을 옮길 때 GPU 상한을 보지 않는 것은 대장 `Q-716`
  - 전용 CPU·hugepages VM을 옮길 때의 `vm.dedicated` — `numa-pinning`
  - 전용 노드 그룹끼리 멤버가 겹칠 때의 409 `node_group_overlap`, 기능 `folder-hosts`, 노드 그룹의 만들기와 바꾸기 — `node-groups`
  - `PUT`으로는 폴더를 바꾸지 못한다는 규칙 — VM은 `vm-config`, 노드는 `nodes`, 노드 그룹은 `node-groups`. `PATCH`에 `folder` 칸이 없는 것 —
    `networks`·`storage-pools`·`sdn-routers`·`floating-ips`·`load-balancers`·`security-groups`. 선언형 문서의 폴더 — `declarative-apply`
  - 스냅샷으로 되돌려도 지금 폴더가 남는 것 — `vm-snapshots`. VM 목록의 `--folder`·`--recursive` — `vm-config`(같은 코드를 쓴다)
  - 만들 때 폴더를 빠뜨린 400 `folder_required`와 새 객체를 둘 폴더에서 보는 권한, 유효 권한의 셈과 공용 자원의 권한 — `effective-permissions`. 역할과 grant 주기 — `permissions`
  - VM 만들기의 폴더 칸과 처음 폴더 — `vm-create-wizard`. 그 밖의 만들기 화면 자체 — `networks`·`sdn-routers`·`load-balancers`·`floating-ips`·`storage-pools`·`node-groups`
  - VM을 따라가는 볼륨·백업·Task의 권한 이름 — `volumes`·`backups`·`tasks`. 울타리 토큰이 옮기기를 부르지 못하는 것 — `api-tokens`
  - 옮긴 뒤 열린 구독이 받는 것 — `watch-stream`, 열린 콘솔이 닫히는 것 — `vm-console`, 감사 기록의 저장과 보기 — `audit-log`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(`Q-2041`). API는 `shared-folder`와 `s3-bucket`을 받아 옮기지만 `crates/orbivisorctl/src/access.rs::member_item`에는 두 종류가 없어 `folder members move`에서는 요청 전에 거절한다.
  - 결함 의심: 맨 위로 옮기는 미리 보기가 잃지 않는 권한까지 잃는다고 한다. 지금 동작 — 공간의 네트워크·풀·보안 그룹·템플릿을 맨 위로 옮기면 공간 구성원은 공용 자원의 권한
    (`system.read`, 네트워크·보안 그룹의 `network.assign`, 템플릿의 `vm.clone`)을 계속 가지는데 `lost_privileges`에 나온다. 의심하는 까닭 — `access`가 맨 위의 자원도 보통
    객체로 놓고 셈하지만 실제 판정은 공용 자원의 권한을 더한다. 앵커 — `crates/orbivisor-api/src/folders.rs::access_losses`, `crates/orbivisor-types/src/authz_eval.rs::object_target`.
  - 의문: 공용 자원을 공간에 넣는 미리 보기에 다른 공간의 구성원이 나오지 않는다. 지금 동작 — 루트의 네트워크·풀·보안 그룹·템플릿을 공간에 넣으면 공용으로 쓰던 다른 공간의
    구성원이 그 자원을 더는 보지 못하지만 `access`에 없다. 설계(2026-12-01) §8은 원본 자리에 grant가 닿던 주체만 담기로 했으므로 정의대로다. 다만 공용 자원은 그 뒤 계획 102에서
    생겼고, 안내서는 확인 창이 권한을 잃는 사람을 보인다고 한다. 앵커 — `crates/orbivisor-api/src/folders.rs::access_losses`.
  - 결함 의심(대장 `Q-790`. 흐름 관측·네트워크 옮기기의 같은 꼴은 `Q-923`): 볼 수 없는 자원의 이름이 옮기기의 오류 글에 나온다. 조건 — 대상 자리의 `inventory.move`는 있고 그 자원은 볼 수 없는 사용자가 자원을 id로 가리킨다. 결과 — 항목은
    `not_found`이고 옮겨지지 않지만, 글이 보낸 id가 아니라 그 자원의 이름을 담아 자원이 있다는 것과 이름이 드러난다. 의심하는 까닭 — 없는 자원의 글은 보낸 값을 담고, 경로로 자원을
    가리키는 요청은 볼 수 없는 객체와 없는 객체의 답이 같다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_one`, `crates/orbivisor-api/src/authz/mod.rs::missing`.
  - 결함 의심: CLI `folder members move`에 `--output json`을 주면 옮기지 못한 항목이 있어도 성공으로 끝난다. 지금 동작 — 응답을 찍고 바로 끝나 실패한 항목을
    세지 않는다. 의심하는 까닭 — 표 출력은 실패로 끝나고 안내서도 하나라도 실패하면 실패라고 한다. 앵커 — `crates/orbivisorctl/src/access.rs::members_move`.
  - 결함 의심: CLI의 `--folder /`가 볼 수 없는 폴더에 든 자원을 뺀다. 지금 동작 — 객체 grant로만 보이는 자원은 `folder`가 목록에 없는 폴더라 `--folder /`에도, 거기에
    `--recursive`를 더해도 나오지 않는다. 의심하는 까닭 — 폴더 화면과 그 API는 그런 자원을 맨 위에 있는 것으로 보인다. 앵커 —
    `crates/orbivisorctl/src/access.rs::FolderFilter`.
  - 결함 의심: CLI로는 보안 그룹을 옮길 수 없다. 지금 동작 — `security-group/NAME`은 `unknown kind`로 실패한다. 의심하는 까닭 — API와 웹은 옮기고, CLI의 다른
    네트워크 트리 자원은 모두 받는다. 앵커 — `crates/orbivisorctl/src/access.rs::member_item`.
  - 결함 의심: 웹의 "자원 추가"는 미리 보기가 거절한 자원도 보낸다. 지금 동작 — 찾기의 판정은 종류·이미 있음·권한만 보므로 전용 CPU 권한이나 기능 때문에 옮길 수 없는 줄도 고를 수
    있고, 미리 보기에 까닭이 나와도 단추의 수와 요청에 그대로 든다. 서버가 거절해 실패 알림이 뜬다. 의심하는 까닭 — 같은 일을 하는 확인 창은 거절된 것을 뺀다. 앵커 —
    `web/src/inventory/AddResourcesDialog.tsx::AddResourcesDialog`.
  - 대장 `Q-712`(네트워크·라우터·유동 IP·부하 분산기의 미리 보기가 상한을 넘는 항목도 `ok`로 답한다)를 고칠 자리는 이 API의 `crates/orbivisor-api/src/folders.rs::move_one`이다.
  - 의문: 미리 보기가 합쳐서 상한을 넘는 VM들을 `ok`로 답한다. 지금 동작 — VM마다 지금 상태에 그 VM 하나만 더해 보므로, 하나씩은 맞고 합치면 넘는 둘은 모두 `ok`인데 실제로 옮기면
    뒤의 것이 `quota_exceeded`다. 합은 `quota.limits[].after`에만 드러나고 웹은 그것으로 막는다. 시험의 주석이 항목 검사는 하나씩이라고 적어 의도로 보인다. 할당량을 아예 보지 않는
    `Q-712`와는 원인이 다르다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_one`, `crates/orbivisor-api/src/quota.rs::precheck_vm`.
  - 의문: GPU를 청구한 VM을 옮길 때 새 폴더의 `gpu.use`와 풀의 `allowed_folders`를 보지 않는다. 조건 — VM과 대상 폴더 양쪽의 `inventory.move`가 있고, 대상 폴더에 `gpu.use`가 없거나
    풀이 그 폴더를 허락하지 않는다. 결과 — 청구를 가진 채 옮겨지고, 켤 때도 할당량만 보므로 허락하지 않은 폴더의 VM이 그 풀의 GPU를 계속 쓴다. 청구를 새로 넣거나 바꾸는 것은 막힌다.
    안내서는 청구가 바뀌지 않으면 `gpu.use`를 보지 않는다고 하고 물려받은 청구의 복제도 같지만, 옮기기를 두고 한 말은 없고 같은 자리에서 `vm.dedicated`는 본다. 앵커 —
    `crates/orbivisor-api/src/folders.rs::move_one`, `crates/orbivisor-api/src/vms.rs::check_gpu_use`.
  - 의문: 이미 대상 폴더에 있어 쓰지 않은 항목도 감사 설명에 옮긴 것처럼 `vm a1 /team-a`로 남는다. 모두 그런 항목이면 `folder move vm a1 /team-a -> /team-a`다. 의도를 적은 곳을 찾지
    못했다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_members`.
  - 대장 `Q-645`(공용 템플릿이 안 보이게 되어도 구독에 `deleted`가 오지 않는다)는 옮기기에서도 드러난다. 옮기기는 자원만 쓰고 이벤트를 가리는 것은 구독이라 여기에는
    요구사항을 두지 않았다. 원인은 `crates/orbivisor-api/src/authz/owners.rs::stored`가 템플릿인지를 모르는 것이다.
  - 의문: 웹의 확인 창과 "자원 추가"에서 미리 보기 요청이 실패하면 오류를 보이지 않고 옮기기 단추가 열려 있는 것으로 보인다(단추는 받은 미리 보기와 진행 중인지만 본다). 서버는 옮길 때 다시
    확인한다. 화면에서 확인하지 않았다. 앵커 —
    `web/src/folders/MoveDialog.tsx::MoveDialog`, `web/src/inventory/AddResourcesDialog.tsx::AddResourcesDialog`.
  - 의문: 노드 그룹의 손 목록에 이미 클러스터에서 뺀 노드가 남으면 그 그룹의 옮기기가 400으로 거절된다. 노드를 뺄 때 그룹의 목록을 고치는 코드는 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/node_groups.rs::check`.
  - 이미 대장에 있는 것: 전용 노드 그룹을 옮기다 볼 수 없는 다른 공간의 전용 그룹과 멤버가 겹치면 그 항목의 오류 글과 `details.group`에 상대 그룹의 이름이 든다(`Q-1715`, `node-groups`). 앵커 —
    `crates/orbivisor-api/src/folders.rs::move_one`, `crates/orbivisor-api/src/node_groups.rs::check_overlap`.
