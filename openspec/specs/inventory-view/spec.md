# inventory-view

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 83, 101, 102, 194, 195, 201 · 안내서 `docs/guide/folders.md#웹-화면`

## Purpose

폴더마다 자원이 몇 개 들었는지 세고, 한 폴더의 내용을 종류를 섞어 보이고, 이름으로 자원을 찾는 조회 API 셋과 그것을 쓰는 CLI
`folder contents`, 웹의 폴더 화면이다. 공간을 맡은 팀과 클러스터 관리자가 같은 화면에서 자기가 볼 수 있는 폴더와 공용 자원을 훑고,
옮길 자원을 고른다. 세 API는 읽기만 하며, 볼 수 없는 자원과 폴더를 줄로도 수로도 담지 않는다. 보이는 줄의 칸에 남는 다른 자원의 id와
네트워크 이름은 거르지 않는다(확인 메모의 의문).

## Requirements

### Requirement: 볼 수 있는 자원과 폴더만 담는다

API는 `GET /folders/counts`, `GET /folders/{id}/contents`, `GET /inventory/search`에서 요청한 주체가(범위 토큰이면 그 범위 안에서) `system.read`를
가진 자원과 폴더만 세고 담아야 한다(SHALL).

#### Scenario: 공간의 보기 구성원이 센다

- **GIVEN** 공간 `team-a`에 VM 1대·템플릿 1개가, 그 아래 VM 폴더 `legacy`에 VM 1대가 있고, 맨 위의 VM 폴더 `teamB`와 폴더 밖에도 VM이 1대씩 있다
- **AND** 앨리스는 `team-a`의 `viewer`다
- **WHEN** 앨리스가 `GET /folders/counts`를 부른다
- **THEN** 200이고 `items`에 `teamB`의 id가 없다
- **AND** `items["root-vm"]`은 `{"direct": {}, "subtree": {"vm": 2, "template": 1, "folder": 1}}`이다

#### Scenario: 볼 수 있는 것만 찾는다

- **GIVEN** 같은 클러스터에 공간의 네트워크 `lan-a`, 폴더 밖의 네트워크 `lan-root`, 공간의 풀 `pool-a`가 있다
- **WHEN** 앨리스가 `GET /inventory/search?q=a`를 부른다
- **THEN** `items`의 이름은 `a1`, `a2`, `lan-a`, `lan-root`, `pool-a`다(`lan-root`는 공용이라 구성원에게 보인다)

#### Scenario: 아무 권한도 없는 사용자

- **GIVEN** 전역 역할이 `none`이고 grant가 없는 사용자다
- **WHEN** `GET /folders/counts`를 부른다
- **THEN** 403이 아니라 200이고 `items`는 빈 객체다

#### Scenario: 폴더 하나로 좁힌 토큰

- **GIVEN** 관리자가 범위의 대상을 `team-a` 하나로, 권한을 `system.read`로 준 토큰을 만들었다
- **WHEN** 그 토큰으로 `GET /folders/counts`를 부른다
- **THEN** 주인은 모두 볼 수 있어도 `items`에 `teamB`의 id와 `root-shared`가 없다
- **AND** `items["root-vm"]`은 앨리스의 답과 같은 `{"direct": {}, "subtree": {"vm": 2, "template": 1, "folder": 1}}`이다

### Requirement: 볼 수 없는 폴더에 든 것은 맨 위에 있는 것으로 보인다

API는 자원이 든 폴더나 폴더의 부모를 주체가 볼 수 없으면 그 자원과 폴더를 자기 트리의 맨 위에 있는 것으로 세고 보여야 한다(SHALL).

#### Scenario: VM 하나만 볼 수 있다

- **GIVEN** 밥은 폴더 `teamB`에 든 VM `b1`에만 `viewer`이고 `teamB`는 볼 수 없다
- **WHEN** 밥이 개수와 `GET /folders/root-vm/contents`, `GET /inventory/search?q=b`를 부른다
- **THEN** 개수의 열쇠는 `root-vm`과 `root-shared` 둘뿐이고 저마다 `direct`와 `subtree`의 `vm`이 1이다
- **AND** 내용의 `items`는 `b1` 하나이고, 찾기의 `folder_path`는 `/`다

#### Scenario: 부모를 볼 수 없는 폴더

- **GIVEN** 공간 `team-a` 아래 공간 `prod`만 볼 수 있는 사용자다
- **WHEN** `GET /folders/root-workspace/contents`를 부른다
- **THEN** `folders`에 `prod`가 있고, `prod`에 든 VM의 `folder_path`는 `/prod`다

### Requirement: 개수는 자리마다 바로 든 것과 하위까지 든 것의 종류별 수다

API는 `GET /folders/counts`에서 보이는 폴더와 트리의 맨 위(`root-vm`·`root-network`·`root-storage`·`root-host`·`root-workspace`)마다 바로 든 것
`direct`와 하위 폴더까지 든 것 `subtree`를 종류별로 세고, 0인 칸과 모두 0인 자리는 빼야 한다(SHALL).

#### Scenario: 공간의 개수

- **GIVEN** 공간 `team-a`에 VM 1·템플릿 1·네트워크 1·풀 1과 하위 폴더 `legacy`가 있고 `legacy`에 VM 1대가 있다
- **WHEN** 관리자가 `GET /folders/counts`를 부른다
- **THEN** `team-a`의 `direct`는 `{"vm": 1, "template": 1, "network": 1, "storage_pool": 1, "folder": 1}`이다
- **AND** `subtree`는 `vm`만 2로 다르고, `legacy`의 `direct`와 `subtree`는 `{"vm": 1}`이다

#### Scenario: 종류 트리의 맨 위

- **GIVEN** 같은 클러스터에 맨 위 VM 폴더 하나(VM 1대)와 폴더 밖 VM 1대가 더 있다
- **WHEN** 관리자가 개수를 읽는다
- **THEN** `root-vm`의 `direct`는 `{"vm": 1, "folder": 1}`이고 `subtree`는 공간에 든 VM까지 세어 `{"vm": 4, "template": 1, "folder": 2}`다

#### Scenario: 공간 트리의 맨 위

- **WHEN** 같은 개수에서 `root-workspace`를 본다
- **THEN** `direct`는 맨 위 공간의 수 `{"folder": 1}`뿐이다
- **AND** `subtree`는 맨 위 공간의 하위 합에 맨 위 공간의 수를 더한 `{"vm": 2, "template": 1, "network": 1, "storage_pool": 1, "folder": 2}`다

#### Scenario: 빈 폴더

- **WHEN** 하위 폴더도 자원도 없는 폴더가 있다
- **THEN** `items`에 그 폴더의 id가 없다

### Requirement: 공용 자리는 어느 폴더에도 들지 않은 모든 종류를 담는다

API는 `root-shared`를 주체에게 어느 폴더에도 들지 않은 것으로 보이는 자원을 종류를 가리지 않고 담고 하위 폴더는 없는 자리로 다루어야 한다(SHALL).

#### Scenario: 관리자가 본다

- **GIVEN** 폴더 밖에 네트워크 `lan`, 보안 그룹 `shared-sg`, VM `root-vm`이 있고 보안 그룹 `a-sg`는 공간에 들었다
- **WHEN** 관리자가 `GET /folders/root-shared/contents`를 부른다
- **THEN** `items`에 앞의 셋이 있고 `a-sg`는 없으며 `folders`는 빈 배열이다

#### Scenario: 공간 구성원이 본다

- **GIVEN** 캐럴은 공간의 `operator`다
- **WHEN** 캐럴이 같은 내용과 개수를 읽는다
- **THEN** 내용은 `lan`과 `shared-sg`뿐이고(템플릿이 아닌 폴더 밖 VM은 보이지 않는다) 개수의 `direct`는 `{"network": 1, "security_group": 1}`이다

#### Scenario: 하위 포함을 켠다

- **WHEN** `GET /folders/root-shared/contents?deep=true`를 부른다
- **THEN** `deep`이 없을 때와 같은 자원이다

### Requirement: 세 조회는 답하는 노드의 지금 상태를 따른다

API는 세 조회에 요청을 받은 노드에 적용된 상태에서 답하고, 그 노드에 새로 적용된 변경을 다음 답부터 담아야 한다(SHALL).

#### Scenario: VM을 만든 바로 뒤

- **GIVEN** 앨리스가 개수를 한 번 읽어 `team-a`의 `direct.vm`이 1이었다
- **WHEN** 관리자가 `team-a`에 VM을 만든 뒤 앨리스가 곧바로 다시 읽는다
- **THEN** `direct.vm`은 2이고 `revision`은 앞 답보다 크다

#### Scenario: 노드를 옮긴 뒤

- **GIVEN** 개수를 한 번 읽은 뒤 노드 `n2`를 호스트 폴더 `rack-a`로 옮기고 그 폴더에 노드 그룹을 만들었다
- **WHEN** 개수를 다시 읽는다
- **THEN** `rack-a`의 `direct`는 `{"node": 1, "node_group": 1}`이다

#### Scenario: 자원은 그대로이고 권한 색인만 새로 만들어졌다

- **GIVEN** 0초에 개수를 읽어 센 답이 있고, `revision`은 그대로인 채 4초에 권한 색인만 다시 만들어졌다
- **WHEN** 같은 주체가 4.5초와 6초에 다시 읽는다
- **THEN** 4.5초에는 앞 답을 그대로 받고, 6초에는 새로 센다(5초는 색인이 바뀐 때가 아니라 앞 답을 센 때부터다)

#### Scenario: 판이 섞인 동안

- **GIVEN** 기능 `spaces-only`를 모르는 노드가 남아 종류 폴더와 공간이 함께 있다
- **WHEN** 세 조회를 부른다
- **THEN** 409로 막지 않고 200으로 답하며 종류 폴더와 공간을 모두 센다

### Requirement: 인벤토리는 열한 종류의 자원을 다룬다

API는 세 조회에 VM(템플릿 포함)·네트워크·라우터·유동 IP·부하 분산기·스토리지 풀·노드·노드 그룹·보안 그룹·공유 폴더·S3 버킷만 담고, `kinds`에 그 밖의 종류가
있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 스토리지의 공유 폴더만 찾는다

- **WHEN** `GET /folders/root-storage/contents?deep=true&kinds=shared-folder`를 호출한다
- **THEN** 볼 수 있는 공유 폴더만 남는다. 별도로 `GET /folders/counts`를 호출하면 바로 아래 공유 폴더가 하나일 때 `items["root-storage"].direct.shared_folder`가 1이다

#### Scenario: 스토리지의 버킷만 찾는다

- **WHEN** `GET /folders/root-storage/contents?deep=true&kinds=s3-bucket`을 호출한다
- **THEN** 그 범위에서 볼 수 있는 버킷만 남는다. `GET /folders/counts`에서는 바로 든 수와 하위까지 포함한 수를 각각 `direct.s3_bucket`과 `subtree.s3_bucket`에 넣는다. 0인 칸은 생략한다

#### Scenario: 볼륨으로 거른다

- **WHEN** `GET /folders/{id}/contents?kinds=volume`을 부른다
- **THEN** 400 `invalid_request`이고 메시지에 쓸 수 있는 종류 `vm, template, network, router, floating-ip, load-balancer, storage-pool, node, node-group or security-group`이 있다

#### Scenario: 네트워크 옮기기 기록

- **GIVEN** 폴더에 네트워크 옮기기 기록이 들어 있다
- **WHEN** 그 폴더의 개수와 내용을 읽는다
- **THEN** 그 기록은 세지도 보이지도 않고, `kinds=network-migration`은 400이다

### Requirement: 내용은 종류를 섞어 이름순으로 끊어 준다

API는 `GET /folders/{id}/contents`에서 그 자리의 자원을 종류를 섞어 이름(같으면 id) 차례로 `limit`줄(1~500, 기본 100)까지 주고, 더 있으면 다음
요청의 `after`에 쓸 `next`를 담아야 한다(SHALL).

#### Scenario: 여러 종류가 든 공간

- **GIVEN** 공간 `team-a`에 VM `a1`, 네트워크 `lan-a`, 풀 `pool-a`, 템플릿 `t1`이 있다
- **WHEN** `GET /folders/{id}/contents`를 부른다
- **THEN** `items`는 `a1`, `lan-a`, `pool-a`, `t1` 차례이고 `next`가 없다

#### Scenario: 두 줄씩 읽는다

- **WHEN** `limit=2`로 읽고, 받은 `next`를 `after`에 넣어 다시 읽는다
- **THEN** 첫 답은 `a1`·`lan-a`와 `next`이고, 둘째 답은 `pool-a`·`t1`이며 `next`가 없다

#### Scenario: 받은 `next`의 자원이 지워졌다

- **GIVEN** `limit=2`로 읽어 `lan-a`까지 받은 뒤 `lan-a`가 지워졌다
- **WHEN** 받은 `next`를 `after`에 넣어 다시 읽는다
- **THEN** 오류 없이 그 이름 뒤인 `pool-a`부터 이어진다(`next`는 순번이 아니라 이름과 id다)

### Requirement: 하위 폴더는 첫 페이지에만 온다

API는 내용의 `folders`에 그 자리 바로 아래의 보이는 하위 폴더를 대소문자를 무시한 이름순으로 담되, `after`를 준 요청에는 빈 배열로 답해야 한다(SHALL).

#### Scenario: 첫 페이지와 다음 페이지

- **GIVEN** 공간 `team-a`에 하위 폴더 `legacy`가 있다
- **WHEN** `limit=2`로 두 페이지를 읽는다
- **THEN** 첫 페이지의 `folders`는 `legacy` 하나이고 둘째 페이지의 `folders`는 빈 배열이다

#### Scenario: 맨 위 공간

- **WHEN** `team-a`를 볼 수 있는 사용자가 `GET /folders/root-workspace/contents`를 부른다
- **THEN** `folders`는 `team-a`다

#### Scenario: 자원을 거른 요청

- **WHEN** `?kinds=vm&deep=true`로 `team-a`의 내용을 읽는다
- **THEN** `folders`는 그대로 바로 아래의 `legacy`다(`kinds`와 `deep`은 `folders`를 바꾸지 않는다)

#### Scenario: 하위 폴더가 `limit`보다 많다

- **WHEN** 하위 폴더가 3개인 폴더를 `limit=2`로 읽는다
- **THEN** 첫 답의 `folders`에 3개가 모두 있다(`limit`은 자원만 센다)

### Requirement: 내용은 종류·이름·하위 포함으로 거른다

API는 내용의 자원을 쉼표로 나눈 `kinds`, 이름에 든 글자 `q`(대소문자 무시), 하위 폴더까지 담는 `deep`으로 걸러야 한다(SHALL).

#### Scenario: 종류로 거른다

- **WHEN** `team-a`의 내용을 `kinds=vm`으로, 이어 `kinds=template,network`로 읽는다
- **THEN** 앞은 `a1`뿐이고(템플릿 `t1`은 빠진다) 뒤는 `lan-a`, `t1`이다

#### Scenario: 하위 포함

- **GIVEN** `legacy`에 VM `a2`가 있다
- **WHEN** `kinds=vm&deep=true`로 읽는다
- **THEN** `items`는 `a1`, `a2`다

#### Scenario: 이름으로 거른다

- **WHEN** `q=LEG`로 읽는다
- **THEN** `folders`는 `legacy`이고 `items`는 비어 있다(`q`는 하위 폴더의 이름에도 걸린다)

### Requirement: 트리의 맨 위는 그 트리의 자원만 담는다

API는 `root-vm`·`root-network`·`root-storage`·`root-host`의 내용에 그 트리에 속한 종류만 담되 `deep`이면 공간에 든 것까지 모두 담고,
`root-workspace`의 자원은 `deep`일 때만 공간에 든 것으로 담아야 한다(SHALL).

#### Scenario: VM 트리의 맨 위

- **GIVEN** 폴더 밖에 VM `r1`과 네트워크 `lan-root`가 있다
- **WHEN** 관리자가 `GET /folders/root-vm/contents`를 부른다
- **THEN** `items`는 `r1`뿐이고 `folders`는 맨 위의 VM 폴더 `teamB`뿐이다

#### Scenario: VM 트리 전부

- **WHEN** 앨리스가 `GET /folders/root-vm/contents?deep=true`를 부른다
- **THEN** 볼 수 있는 VM과 템플릿 전부인 `a1`, `a2`, `t1`이다(모두 공간 `team-a` 아래에 있다)

#### Scenario: 공간 트리의 맨 위

- **WHEN** `GET /folders/root-workspace/contents`를 `deep` 없이, 이어 `deep=true`로 부른다
- **THEN** 앞의 `items`는 비어 있고, 뒤는 보이는 공간과 그 하위 폴더에 든 모든 종류의 자원이다

### Requirement: 자원 줄은 종류에 맞는 요약을 담는다

API는 내용과 찾기의 줄마다 `kind`·`id`·`name`·`folder`와 함께, 종류마다 정해진 칸만 채운 `summary`를 담아야 한다(SHALL).

#### Scenario: VM과 템플릿

- **WHEN** 꺼진 템플릿 `t1`이 든 폴더의 내용을 읽는다
- **THEN** `t1`의 `kind`는 `vm`, `summary.template`은 `true`, `summary.phase`는 `stopped`다
- **AND** `summary`에는 `vcpus`와 `memory_mib`가 있고, 도는 노드나 정한 노드가 있으면 `node`도 있다

#### Scenario: 버킷의 크기와 제한

- **WHEN** `quota_bytes`가 1073741824이고 `status.used_bytes`가 1048576인 버킷을 조회한다
- **THEN** `summary.used_bytes`는 1048576, `summary.capacity_bytes`는 1073741824다. 알 수 없는 사용량과 설정하지 않은 크기 제한은 생략한다. 객체 수와 접근 키는 요약에 넣지 않는다

#### Scenario: 공유 폴더의 풀과 용량

- **WHEN** 풀 `files`의 공유 폴더가 10 GiB 제한 중 2 GiB를 쓴다
- **THEN** `summary.type`은 `files`이고 `used_bytes`는 2147483648, `capacity_bytes`는 10737418240이다. 모르는 사용량이나 없는 제한은 생략한다

#### Scenario: 네트워크와 풀

- **WHEN** 브리지 네트워크와 디렉터리 풀을 읽는다
- **THEN** 네트워크의 `summary.type`은 `bridge`이고(그 밖은 `vlan`·`vxlan`·`sdn`·`provider`) 서브넷이 있으면 첫 서브넷이 `cidr`다
- **AND** 풀의 `summary.type`은 백엔드 이름 `dir`이다

#### Scenario: 라우터·유동 IP·부하 분산기

- **WHEN** 이 종류들을 읽는다
- **THEN** 라우터는 바깥 네트워크가 `network`에, 유동 IP와 부하 분산기는 네트워크가 `network`에, 주소가 정해졌으면 `address`에 있다

#### Scenario: 노드와 노드 그룹

- **WHEN** 켜져 있는 유지보수 중인 노드와 멤버가 둘인 노드 그룹을 읽는다
- **THEN** 노드의 `summary.state`는 `maintenance`이고 `vcpus`와 `memory_mib`가 있으며, 노드 그룹의 `summary.members`는 2다

### Requirement: 없는 자리는 404이고 틀린 질의는 400이다

API는 내용의 `{id}`가 없는 폴더, 볼 수 없는 폴더, 모르는 `root-` 이름이면 똑같이 404 `not_found`로, 질의가 틀리면 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: 볼 수 없는 폴더와 없는 폴더

- **WHEN** 앨리스가 볼 수 없는 `teamB`, 없는 id, `root-nope`의 내용을 차례로 부른다
- **THEN** 셋 다 404다

#### Scenario: 틀린 질의

- **WHEN** 볼 수 있는 폴더의 내용을 `limit=0`, `limit=501`, `sort=size`, `after=x`로 부른다
- **THEN** 모두 400이다

#### Scenario: 모르는 질의 칸

- **WHEN** 세 조회 가운데 내용이나 찾기에 정하지 않은 칸(예: `depth=1`)을 준다
- **THEN** 400 `invalid_request`다

### Requirement: 찾기는 이름으로 찾아 보이는 경로와 함께 준다

API는 `GET /inventory/search`에서 볼 수 있는 자원을 종류를 섞어 이름순으로 `limit`줄(1~200, 기본 50)까지 주고 줄마다 주체에게 보이는 폴더 경로를
`folder_path`에 담아야 한다(SHALL).

#### Scenario: 하위 폴더에 든 VM

- **WHEN** 앨리스가 `q=a`로 찾는다
- **THEN** `legacy`에 든 `a2`의 `folder_path`는 `/team-a/legacy`이고 줄에 `movable`은 없다

#### Scenario: 폴더 밖의 것만

- **WHEN** `folder=root`로 찾는다
- **THEN** 어느 폴더에도 들지 않은 것과 볼 수 없는 폴더에 든 것만 온다(관리자에게 `lan-root`·`node1`·`r1`, 밥에게 `b1`)

#### Scenario: 받지 않는 질의

- **WHEN** `folder`에 폴더 id를 주거나 `limit=201`을 준다
- **THEN** 400이다

#### Scenario: 견주는 칸

- **WHEN** 앨리스가 `q=A1`로, 이어 `q` 없이 `kinds=storage-pool`로 찾는다
- **THEN** 앞은 `a1`이고 뒤는 `pool-a`다
- **AND** `q`는 앞뒤 빈칸을 떼고 자원 이름의 일부를 대소문자 없이 견주며, 레이블·주소·id·폴더 이름은 보지 않는다(비면 거르지 않는다)

#### Scenario: 맞는 것이 `limit`보다 많다

- **WHEN** 맞는 자원이 60개인데 `limit` 없이 찾는다
- **THEN** 이름순으로 앞의 50개만 오고 `next`는 없다

### Requirement: 찾기는 줄마다 옮길 수 있는지 판정한다

API는 찾기에 `movable_to`(폴더 id나 `root`)가 있으면 줄마다 `movable`에 `true`를, 옮길 수 없으면 종류·이미 있음·권한의 차례로 본 첫 까닭
`{code, message}`를 담아야 한다(SHALL).

#### Scenario: 옮길 수 있는 것과 이미 있는 것

- **WHEN** 관리자가 `movable_to`에 `team-a`를 주고 `q=1`로 찾는다
- **THEN** `a1`의 `movable`은 `{"code": "already_here", "message": "already in /team-a"}`이고 `b1`과 `r1`은 `true`다

#### Scenario: 폴더가 받지 않는 종류

- **WHEN** `movable_to`에 VM 폴더 `legacy`를 주고 네트워크를 찾는다
- **THEN** `movable.code`는 `wrong_kind`다

#### Scenario: 옮길 권한이 없다

- **WHEN** `viewer`인 앨리스가 `movable_to`에 `legacy`를 주고 `a1`을 찾는다
- **THEN** `movable.code`는 `forbidden`이다(대상이나 그 자원의 `inventory.move`가 없을 때)

#### Scenario: 맨 위와 볼 수 없는 대상

- **WHEN** `movable_to=root`로 폴더 밖 VM `r1`을 찾고, 앨리스가 볼 수 없는 `teamB`를 `movable_to`에 준다
- **THEN** 앞은 `already_here`이고 뒤는 404다

### Requirement: CLI는 폴더 내용을 끝까지 이어 한 표로 보인다

CLI는 `folder contents`에서 `--deep`·`--kinds`·`--name`을 서버의 거르기로 보내고 페이지를 끝까지 이어 받아 하위 폴더 다음에 자원을 보여야 한다(SHALL).

#### Scenario: 하위 포함으로 본다

- **GIVEN** 폴더 `/teamA`에 하위 폴더 `prod`와 VM `web`이, `prod`에 템플릿 `base`가 있다
- **WHEN** `orbivisorctl folder contents /teamA --deep --kinds vm,template`을 부른다
- **THEN** 요청의 질의는 `deep=true&kinds=vm%2Ctemplate&limit=500`이다
- **AND** 표의 칸은 `KIND`, `NAME`, `SUMMARY`, `FOLDER`이고 줄은 `vm folder prod`, `vm web running 2 vCPUs 2.0GiB /teamA`, `template base stopped 1 vCPUs 512.0MiB /teamA/prod` 차례다

#### Scenario: 하위 포함이 아니다

- **WHEN** `--deep` 없이 부른다
- **THEN** 표에 `FOLDER` 칸이 없다

#### Scenario: 자원이 500개를 넘는다

- **WHEN** 답에 `next`가 있다
- **THEN** 그 값을 `after`에 넣어 `next`가 없을 때까지 다시 읽고 한 표로 보인다

#### Scenario: JSON으로 받는다

- **WHEN** `--output json`으로 부른다
- **THEN** 이어 붙인 `{"folders": […], "items": […]}` 하나다

### Requirement: CLI의 맨 위는 접두사가 정한 트리의 맨 위다

CLI는 `folder contents`의 인자가 `/`면 접두사로 적은 트리의 맨 위를, 접두사가 없으면 VM 트리의 맨 위를 읽어야 한다(SHALL).

#### Scenario: 접두사가 없다

- **WHEN** `orbivisorctl folder contents /`를 부른다
- **THEN** `GET /folders/root-vm/contents`를 읽는다

#### Scenario: 접두사를 적었다

- **WHEN** `network:/`, `workspace:/`, `host:/`를 준다
- **THEN** 차례로 `root-network`, `root-workspace`, `root-host`의 내용을 읽는다

### Requirement: 폴더 화면은 볼 수 있는 폴더나 루트의 `system.read`가 있을 때만 열린다

웹은 `/inventory`를 `system.read`가 있는 폴더가 하나라도 있거나 루트에 `system.read`가 있는 사용자에게만 열고, 그 밖에는 볼 권한이 없다는 안내를
보여야 한다(SHALL).

#### Scenario: 공간 하나의 구성원

- **GIVEN** 전역 역할이 `none`이고 공간 하나에서만 `system.read`가 있다
- **WHEN** `/inventory`를 연다
- **THEN** 폴더 화면이 열린다

#### Scenario: 루트의 조회자

- **GIVEN** 전역 역할이 `viewer`이고 폴더는 하나도 없다
- **WHEN** `/inventory`를 연다
- **THEN** 폴더 화면이 열린다

#### Scenario: 폴더 안의 VM에만 권한이 있다

- **GIVEN** 폴더 자체에는 권한이 없고 그 안의 VM에만 권한이 있다
- **WHEN** 주소로 `/inventory`를 바로 연다
- **THEN** 트리와 표 대신 볼 권한이 없다는 안내가 보인다

### Requirement: 웹의 트리는 공용과 공간을 먼저 보인다

웹의 `/inventory` 화면은 폴더 트리의 맨 위에 공용을, 그 아래에 공간을 두고, VM·네트워크·스토리지·호스트 묶음은 그 종류의 맨 위 폴더가 남아 있을 때만
보여야 한다(SHALL).

#### Scenario: 공용 자리의 표시 이름을 맞춘다

- **WHEN** 공용을 트리에서 골라 내용과 옆 칸을 확인한다
- **THEN** 트리와 내용 머리, 옆 칸에서 같은 번역 키 `folders.root`로 공용을 보인다. 서버에서 쓰는 `root-shared` 식별자는 유지한다

#### Scenario: 종류 폴더가 남아 있다

- **GIVEN** 공간 `team-a`와 VM 폴더 `infra`, 네트워크 폴더 `dmz`, 스토리지 폴더 `ceph`가 맨 위에 있다
- **WHEN** 화면을 연다
- **THEN** 줄은 공용, `team-a`, VM·템플릿 묶음과 `infra`, 네트워크 묶음과 `dmz`, 스토리지 풀 묶음과 `ceph` 차례다

#### Scenario: 공간만 있다

- **GIVEN** 볼 수 있는 폴더가 공간 `prod` 하나이고 그 부모는 볼 수 없다
- **WHEN** 화면을 연다
- **THEN** 줄은 공용과 `prod` 둘이고 묶음은 없다

#### Scenario: 처음 펼친 모습

- **GIVEN** 공간 `team-a` 아래에 공간 `prod`가 있다
- **WHEN** `/inventory`를, 이어 `/inventory?folder=<prod의 id>`를 연다
- **THEN** 앞에서는 `team-a`가 접혀 있고, 뒤에서는 `team-a`가 펼쳐져 `prod`가 보인다

#### Scenario: 좁은 창

- **WHEN** 창의 폭이 768px보다 좁다
- **THEN** 트리 대신 "폴더 고르기" 단추가 있고, 누르면 서랍에서 트리가 열린다
- **AND** 1280px보다 좁으면 옆 칸은 내용 아래에 온다

### Requirement: 트리의 줄은 하위까지 든 자원의 수를 보인다

웹의 트리는 공용과 폴더의 줄마다 개수 API의 `subtree`에서 하위 폴더를 뺀 자원의 합을, 0이 아닐 때만 보여야 한다(SHALL).

#### Scenario: 개수가 붙은 트리

- **GIVEN** 폴더 밖에 자원이 3개, `team-a`와 그 하위에 8개가 있고 `ceph`는 비었다
- **WHEN** 트리를 본다
- **THEN** 공용은 3, `team-a`는 8이고 `ceph`에는 숫자가 없다

#### Scenario: 직접 준 권한의 표시

- **GIVEN** 보는 사람이 어디에든 `permission.modify`를 가졌다
- **WHEN** 어떤 폴더에 grant가 직접 걸려 있다
- **THEN** 그 줄에 방패가 붙는다(`permission.modify`가 없는 사람에게는 grant 목록을 읽지 않으므로 붙지 않는다)

### Requirement: 트리의 찾기는 폴더와 자원을 함께 찾는다

웹은 트리의 찾기 칸에 적은 글자로 이름이 맞는 폴더와 그 조상만 트리에 남기고, 두 글자부터는 `GET /inventory/search`로 찾은 자원을 8줄까지 함께 보여야
한다(SHALL).

#### Scenario: 폴더 이름

- **WHEN** `leg`를 적는다
- **THEN** 트리는 공용, `team-a`, `legacy`만 남는다

#### Scenario: 자원 이름

- **GIVEN** VM `db-02`가 폴더 `infra`에 있다
- **WHEN** `db-0`을 적고 찾은 줄 `db-02`를 누른다
- **THEN** 주소가 `folder=<infra의 id>`와 `hl=<db-02의 id>`가 되고 `infra`의 내용이 열린다
- **AND** 내용 표에서 그 VM의 줄이 강조된다

### Requirement: 줄이 많은 트리는 보이는 줄만 그린다

웹의 트리는 줄이 200개를 넘으면 보이는 창 둘레의 줄만 그리면서 키보드로는 모든 줄에 닿게 해야 한다(SHALL).

#### Scenario: 폴더 2,000개

- **GIVEN** 맨 위 VM 폴더가 2,000개다
- **WHEN** 첫 줄에서 End를 누른다
- **THEN** 그려진 줄은 200개보다 적고, 초점은 마지막 폴더로 가며 그 줄의 `aria-posinset`과 `aria-setsize`는 2000이다
- **AND** 맨 위 공간이 2,000개면 공용과 같은 단계라 둘 다 2001이다

#### Scenario: 초점이 있는 줄에서 멀리 스크롤한다

- **WHEN** 마지막 줄에 초점을 둔 채 맨 위로 스크롤한다
- **THEN** 초점이 있는 줄은 지워지지 않고 초점도 그대로다

#### Scenario: 키보드로 움직인다

- **WHEN** 트리의 줄에서 화살표·Home·End·Enter·Space를 누른다
- **THEN** 위·아래는 이웃한 줄로, Home과 End는 양 끝 줄로 가고 Enter와 Space는 그 줄을 고른다
- **AND** 오른쪽은 접힌 줄을 펼치고 이미 펼친 줄에서는 첫 하위로 가며, 왼쪽은 펼친 줄을 접고 그 밖에는 부모로 간다

### Requirement: 내용 표는 하위 폴더 다음에 섞인 자원을 보인다

웹은 고른 자리의 하위 폴더를 먼저, 그다음 자원을 서버가 준 차례로 100줄씩 이어 보이고, 종류 칩과 하위 포함 전환으로 거르게 해야 한다(SHALL).

#### Scenario: 공간을 고른다

- **WHEN** 트리에서 `team-a`를 누른다
- **THEN** 표의 줄은 하위 폴더 `legacy`·`prod` 다음에 `team-a`에 바로 든 자원 6개다
- **AND** 칩은 전체 6, VM 2처럼 바로 든 수를 함께 보인다

#### Scenario: 칩으로 거르고 하위를 포함한다

- **WHEN** VM 칩을 누른 뒤 하위 포함을 켠다
- **THEN** 네트워크 줄이 사라지고, `prod`와 `legacy`의 VM이 폴더 열과 함께 보인다

#### Scenario: 라우터·유동 IP·부하 분산기

- **WHEN** 네트워크 자원이 든 자리의 칩을 본다
- **THEN** 이 세 종류는 칩 하나로 묶여 `kinds=router,floating-ip,load-balancer`로 읽는다

#### Scenario: 표 위의 요약 줄

- **GIVEN** `team-a`에 grant가 하나 직접 걸려 있다
- **WHEN** 어디에든 `permission.modify`가 있는 사용자가 `team-a`를 연다
- **THEN** 표 위에 하위까지 든 종류별 수, 바로 아래 하위 폴더의 수, 여기서 준 권한 1이 보이고 0인 것은 빠진다
- **AND** 하위 폴더 줄의 요약은 그 폴더의 하위까지 든 종류별 수다

#### Scenario: 보일 줄이 없다

- **WHEN** 빈 폴더를 열고, 이어 맞는 것이 없는 이름으로 찾는다
- **THEN** 앞은 "아직 자원이 없습니다."와 다음에 할 일이, 뒤는 "맞는 것이 없습니다."만 보인다

#### Scenario: 공유 폴더만 고른다

- **WHEN** 스토리지 폴더의 표에서 공유 폴더 종류를 고른다
- **THEN** `shared-folder`로 거르고 `shared_folder`의 수를 쓴다. 풀은 별도의 `storage-pool`로 거른다

#### Scenario: 버킷만 고른다

- **WHEN** 공간이나 스토리지 폴더의 내용 표에서 버킷을 선택한다
- **THEN** `s3-bucket`으로 거르고 `s3_bucket`의 수를 쓴다. 사용량과 크기 제한이 모두 양수이면 두 값을 크기 단위로 바꾸어 나란히 표시한다

### Requirement: 자원의 이름은 그 자원을 볼 수 있는 곳을 연다

웹은 내용 표에서 VM과 노드의 이름을 그 상세 화면으로, 노드 그룹은 노드 그룹 목록으로 잇고, 그 밖의 자원은 권한 서랍을 열게 해야 한다(SHALL).

#### Scenario: VM과 노드

- **WHEN** 표에 VM `a-gateway`와 노드 `svc01`이 있다
- **THEN** 이름의 링크는 `/vms/a-gateway`와 `/nodes/svc01`이다

#### Scenario: 네트워크

- **WHEN** 네트워크의 이름을 누른다
- **THEN** 화면을 떠나지 않고 그 네트워크의 권한 서랍이 열린다

#### Scenario: 하나만 골랐다

- **WHEN** 표에서 네트워크 하나를 고른다
- **THEN** "권한 보기"가 나와 그 네트워크의 권한 서랍을 연다
- **AND** 폴더·노드·노드 그룹을 골랐거나 둘 이상 골랐으면 나오지 않는다

### Requirement: 웹은 볼 수 없는 폴더의 자원을 공용에 보인다

웹은 자원이 든 폴더가 받은 폴더 목록에 없으면 그 자원을 공용에 있는 것으로 다루어야 한다(SHALL).

#### Scenario: 찾은 자원을 연다

- **GIVEN** VM `db-02`는 볼 수 있지만 그 폴더 `infra`는 볼 수 없다
- **WHEN** 트리의 찾기에서 `db-02`를 누른다
- **THEN** 주소에 `folder=`가 없이 공용이 열리고, 공용의 표에 `db-02`가 있다

### Requirement: 할 수 없는 동작은 화면에 두지 않는다

웹은 고른 자리에서 새 공간·새 폴더·자원 추가·여기에 만들기·이름 바꾸기·할당량·지우기의 단추와 메뉴를 그 동작의 권한이 있을 때만 보여야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 공간 `prod`에 `system.read`만 있는 사용자다
- **WHEN** `prod`를 연다
- **THEN** 새 공간, 자원 추가, 새 폴더 단추가 없다

#### Scenario: 여기에 만들기

- **GIVEN** 공간 `team-a`에 `vm.create`·`network.config`·`storage.config`를 가졌지만 클러스터 관리자가 아니다
- **WHEN** 더 보기 메뉴를 연다
- **THEN** VM과 네트워크 만들기는 있고 풀 만들기는 없다(풀 만들기는 `cluster.admin`일 때만 보인다)

#### Scenario: 폴더가 받지 않는 종류

- **WHEN** 관리자가 VM 폴더 `infra`의 메뉴를 연다
- **THEN** `/vms/-new?folder=<infra의 id>`로 가는 VM 만들기만 있고 네트워크 만들기는 없다

#### Scenario: 공용을 골랐다

- **WHEN** 공용을 고른다
- **THEN** 자원 추가와 새 폴더 단추가 없고 안내 한 줄이 보인다

### Requirement: 옆 칸의 탭은 자리와 권한을 따른다

웹은 옆 칸에 요약 탭을 늘 두고, 할당량 탭은 공간·VM·네트워크 폴더에서만, 기록 탭은 폴더에서 `cluster.admin`일 때만, 공용의 관리자 탭은 `cluster.admin`일 때만
두어야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** `permission.modify`도 `cluster.admin`도 없는 사용자다
- **WHEN** 공간을 연다
- **THEN** 처음 고른 탭은 요약이고 기록 탭은 없다

#### Scenario: 권한을 줄 수 있는 사용자

- **GIVEN** 고른 공간에 `permission.modify`가 있다
- **WHEN** 주소에 `tab`이 없이 연다
- **THEN** 처음 고른 탭은 구성원이다

#### Scenario: 넓은 화면에서 구성원을 본다

- **WHEN** `xl` 이상에서 오른쪽 열의 경계를 끈다
- **THEN** 기본 폭은 `22rem`이다. 조절할 때 240픽셀과 그리드 폭의 60%를 경계로 삼고 `side.inventory`로 폭을 기억한다
- **AND** 구성원 탭에 고급 권한 묶음이 보일 때 그 안의 링크는 `/settings/roles`로 간다

#### Scenario: 네트워크 폴더의 할당량

- **WHEN** `/inventory?folder=<dmz의 id>&tab=quota`를 연다
- **THEN** 할당량 탭이 골라져 있다

#### Scenario: 그 자리에 없는 탭을 가리킨 주소

- **GIVEN** `permission.modify`가 없는 사용자다
- **WHEN** 스토리지 폴더 `ceph`를 `tab=quota`로 연다
- **THEN** 할당량 탭은 없고 오류 없이 요약 탭이 골라져 있다

#### Scenario: 둘째 탭의 이름

- **WHEN** 공간을 `permission.modify`가 있는 사람과 없는 사람이 열고, 이어 VM 폴더를 연다
- **THEN** 둘째 탭의 이름은 차례로 구성원, 권한, 권한이다(공용에서는 관리자다)

#### Scenario: 폴더의 요약 탭

- **WHEN** 하위 폴더가 둘이고 하위까지 VM 3대와 네트워크 1개가 든 공간 `team-a`의 요약 탭을 연다
- **THEN** 경로 `/team-a`, 폴더의 종류, VM 3, 네트워크 1, 하위 폴더 2가 보이고 0인 종류는 빠진다

### Requirement: 기록 탭은 지난 30일의 감사 줄을 100개까지 보인다

웹은 기록 탭에서 `GET /audit`를 `folder=<고른 폴더의 id>`, `deep=true`, `limit=100`, `since=<지금에서 30일을 뺀 밀리초>`로 읽어 줄마다 한 일과 시각과
사용자를 보여야 한다(SHALL).

#### Scenario: 폴더의 기록

- **GIVEN** 관리자가 `team-a`에서 그룹 `team-a-ops`에 `operator`를 주었다
- **WHEN** `team-a`의 기록 탭을 연다
- **THEN** 감사 줄의 `detail`인 `grant add group:team-a-ops operator on /team-a (propagate)`가 시각·사용자와 함께 보인다
- **AND** `detail`이 없는 줄은 동작을 풀어 쓴 말로, 그것도 없으면 `action`의 이름으로 보인다

#### Scenario: 거절된 요청

- **WHEN** 줄의 `status`가 403이다
- **THEN** 한 일 뒤에 `(403)`이 붙는다(400 이상일 때만 붙는다)

#### Scenario: 보일 줄이 없다

- **WHEN** 모든 노드가 답했고 30일 안에 그 폴더에 관한 줄이 없다
- **THEN** "최근 30일 동안 바뀐 것이 없습니다."가 보인다

#### Scenario: 읽지 못했다

- **WHEN** `GET /audit`가 오류로 끝난다
- **THEN** "기록을 읽지 못했습니다."가 보인다

### Requirement: 주소가 고른 자리와 거르기를 담는다

웹은 고른 자리와 옆 칸 탭과 거르기를 주소의 `folder`·`tab`·`deep`·`type`·`q`에 두고, 그 주소를 열면 같은 자리를 보여야 한다(SHALL).

#### Scenario: 주소로 연다

- **WHEN** `/inventory?folder=<dmz의 id>&tab=quota`를 연다
- **THEN** 제목이 `dmz`이고 할당량 탭이 골라져 있다

#### Scenario: 다른 폴더로 간다

- **GIVEN** 주소에 `deep=1`, `tab=summary`, `type=vm`, `q=web`이 있다
- **WHEN** 다른 폴더를 누른다
- **THEN** `deep`과 `tab`은 남고 `type`·`q`·`hl`은 지워진다

#### Scenario: 없는 폴더를 가리킨다

- **WHEN** 지웠거나 볼 수 없는 폴더의 id로 연다
- **THEN** 오류 화면이 아니라 공용이 보인다

#### Scenario: 뒤로 가기

- **GIVEN** `team-a`를 고른 뒤 `infra`를 고르고, 이어 종류 칩·하위 포함·옆 칸 탭을 바꾸었다
- **WHEN** 브라우저의 뒤로 가기를 한 번 누른다
- **THEN** `team-a`가 보인다(폴더를 고를 때만 방문 기록이 쌓인다)

#### Scenario: 이동 경로

- **WHEN** `team-a`를 볼 수 없는 사용자가 그 아래 `prod`를 열고, 다른 사용자가 맨 위 VM 폴더 `infra`를 연다
- **THEN** 앞의 이동 경로는 `prod`뿐이고, 뒤는 VM·템플릿 묶음의 링크 다음에 `infra`다

### Requirement: 열린 화면은 바뀐 개수와 내용을 다시 읽는다

웹은 개수를 15초마다 다시 읽고, VM·네트워크·스토리지 풀·폴더·라우터·유동 IP·부하 분산기의 사건이 오면 개수와 내용을 1초 모아 다시 읽어야 한다(SHALL).

#### Scenario: 다른 사람이 VM을 옮긴다

- **GIVEN** 폴더의 내용이 열려 있다
- **WHEN** 다른 사용자가 그 폴더로 VM을 옮겨 `vm` 사건이 온다
- **THEN** 새로 고치지 않아도 1초쯤 뒤 개수와 표에 그 VM이 나타난다

### Requirement: 옛 폴더 상세 주소는 폴더 화면으로 넘어간다

웹은 `/vm-folders/:id`, `/network-folders/:id`, `/storage-folders/:id`를 `/inventory?folder=<id>`로 바꾸고, `tab`은 `quota`와 `permissions`일 때만
이어야 한다(SHALL).

#### Scenario: 권한 탭

- **WHEN** `/vm-folders/f1?tab=permissions`를 연다
- **THEN** `/inventory?folder=f1&tab=permissions`로 간다

#### Scenario: 없어진 탭

- **WHEN** `/network-folders/f2?tab=contents`를 연다
- **THEN** `/inventory?folder=f2`로 간다

#### Scenario: 옛 맨 위

- **WHEN** `/vm-folders/root`와 `/network-folders/root?tab=permissions`를 연다
- **THEN** `folder`는 차례로 `root-vm`, `root-network`다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 볼 수 있는 자원과 폴더만 담는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/inventory.rs::View` `crates/orbivisor-api/src/inventory.rs::count` `crates/orbivisor-api/src/inventory.rs::contents` `crates/orbivisor-api/src/inventory.rs::search` `crates/orbivisor-api/src/authz/index.rs::EffectiveIndex` | `crates/orbivisor-api/tests/inventory.rs::counts_include_only_what_the_caller_sees` `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` `crates/orbivisor-api/tests/inventory.rs::search_finds_visible_resources_and_judges_moves` | 시험 |
| 볼 수 없는 폴더에 든 것은 맨 위에 있는 것으로 보인다 | `crates/orbivisor-api/src/inventory.rs::View` | `crates/orbivisor-api/tests/inventory.rs::counts_include_only_what_the_caller_sees` `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` `crates/orbivisor-api/tests/inventory.rs::search_finds_visible_resources_and_judges_moves` | 시험 |
| 개수는 자리마다 바로 든 것과 하위까지 든 것의 종류별 수다 | `crates/orbivisor-api/src/inventory.rs::count` `crates/orbivisor-api/src/inventory.rs::InventoryCounts` | `crates/orbivisor-api/tests/inventory.rs::counts_include_only_what_the_caller_sees` `crates/orbivisor-api/src/inventory.rs::counts_add_up` | 시험 |
| 공용 자리는 어느 폴더에도 들지 않은 모든 종류를 담는다 | `crates/orbivisor-api/src/inventory.rs::SHARED_KEY` `crates/orbivisor-api/src/inventory.rs::Place` `crates/orbivisor-types/src/authz_eval.rs::object_target` | `crates/orbivisor-api/tests/shared_resources.rs::the_shared_place_lists_root_resources_of_every_kind` | 시험 |
| 세 조회는 답하는 노드의 지금 상태를 따른다 | `crates/orbivisor-api/src/inventory.rs::Inventory` `crates/orbivisor-api/src/inventory.rs::Snapshot` `crates/orbivisor-api/src/inventory.rs::folder_counts` `crates/orbivisor-api/src/inventory.rs::COUNTS_TTL` | `crates/orbivisor-api/tests/inventory.rs::counts_follow_new_resources_at_once` `crates/orbivisor-api/tests/node_folders.rs::inventory_counts_and_permissions_cover_nodes` | 시험 |
| 인벤토리는 열한 종류의 자원을 다룬다 | `crates/orbivisor-api/src/inventory.rs::MEMBER_KINDS` `crates/orbivisor-api/src/inventory.rs::KindSel` `crates/orbivisor-api/src/inventory.rs::parse_list` `crates/orbivisor-api/src/inventory.rs::add_entry` `crates/orbivisor-api/src/inventory.rs::InventoryCounts` `crates/orbivisor-api/src/inventory.rs::count` | — | 코드 |
| 내용은 종류를 섞어 이름순으로 끊어 준다 | `crates/orbivisor-api/src/inventory.rs::contents` `crates/orbivisor-api/src/inventory.rs::ContentsQuery` `crates/orbivisor-api/src/inventory.rs::parse_cursor` | `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` | 시험 |
| 하위 폴더는 첫 페이지에만 온다 | `crates/orbivisor-api/src/inventory.rs::contents` `crates/orbivisor-api/src/inventory.rs::ContentsResponse` | `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` | 시험 |
| 내용은 종류·이름·하위 포함으로 거른다 | `crates/orbivisor-api/src/inventory.rs::KindSel` `crates/orbivisor-api/src/inventory.rs::name_matches` `crates/orbivisor-api/src/inventory.rs::contents` | `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` | 시험 |
| 트리의 맨 위는 그 트리의 자원만 담는다 | `crates/orbivisor-api/src/inventory.rs::contents` `crates/orbivisor-types/src/folder.rs::of` | `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` | 시험 |
| 자원 줄은 종류에 맞는 요약을 담는다 | `crates/orbivisor-api/src/inventory.rs::entry_of` `crates/orbivisor-api/src/inventory.rs::InventorySummary` `crates/orbivisor-api/src/inventory.rs::InventoryItem` | — | 코드 |
| 없는 자리는 404이고 틀린 질의는 400이다 | `crates/orbivisor-api/src/inventory.rs::place` `crates/orbivisor-api/src/inventory.rs::contents` `crates/orbivisor-api/src/error.rs::Query` | `crates/orbivisor-api/tests/inventory.rs::contents_mix_kinds_page_by_name_and_hide_the_rest` | 시험 |
| 찾기는 이름으로 찾아 보이는 경로와 함께 준다 | `crates/orbivisor-api/src/inventory.rs::search` `crates/orbivisor-api/src/inventory.rs::SearchQuery` `crates/orbivisor-api/src/inventory.rs::name_matches` | `crates/orbivisor-api/tests/inventory.rs::search_finds_visible_resources_and_judges_moves` | 시험 |
| 찾기는 줄마다 옮길 수 있는지 판정한다 | `crates/orbivisor-api/src/inventory.rs::search` `crates/orbivisor-api/src/inventory.rs::NotMovable` `crates/orbivisor-types/src/folder.rs::accepts` | `crates/orbivisor-api/tests/inventory.rs::search_finds_visible_resources_and_judges_moves` | 시험 |
| CLI는 폴더 내용을 끝까지 이어 한 표로 보인다 | `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::summary_text` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` | 시험 |
| CLI의 맨 위는 접두사가 정한 트리의 맨 위다 | `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::split_tree` `crates/orbivisorctl/src/access.rs::Folders` | — | 코드 |
| 폴더 화면은 볼 수 있는 폴더나 루트의 `system.read`가 있을 때만 열린다 | `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | — | 코드 |
| 웹의 트리는 공용과 공간을 먼저 보인다 | `web/src/inventory/InventoryTree.tsx::InventoryTree` `web/src/inventory/model.ts::buildInventory` `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/inventory/ContentsPane.tsx` `web/src/inventory/InventoryTree.tsx` `web/src/inventory/SidePanel.tsx` `web/src/inventory/model.ts` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 트리의 줄은 하위까지 든 자원의 수를 보인다 | `web/src/inventory/InventoryTree.tsx::InventoryTree` `web/src/inventory/model.ts::countOf` `web/src/inventory/InventoryPage.tsx::useShields` `web/src/inventory/api.ts::useFolderGrantCounts` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 트리의 찾기는 폴더와 자원을 함께 찾는다 | `web/src/inventory/InventoryPage.tsx::TreePane` `web/src/inventory/InventoryTree.tsx::InventoryTree` `web/src/inventory/api.ts::useInventorySearch` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 줄이 많은 트리는 보이는 줄만 그린다 | `web/src/inventory/InventoryTree.tsx::VIRTUAL_MIN` `web/src/inventory/InventoryTree.tsx::InventoryTree` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 내용 표는 하위 폴더 다음에 섞인 자원을 보인다 | `web/src/inventory/ContentsPane.tsx::Contents` `web/src/inventory/model.ts::CHIPS` `web/src/inventory/api.ts::useContents` `web/src/inventory/ContentsPane.tsx::folderSummary` `web/src/inventory/model.ts::chipsOf` `web/src/inventory/model.ts::countOf` `web/src/inventory/ContentsPane.tsx::Summary` `web/src/inventory/model.ts::COUNT_KEY` | `web/src/inventory/InventoryPage.test.tsx` `web/src/inventory/Permissions.test.tsx` | 시험 |
| 자원의 이름은 그 자원을 볼 수 있는 곳을 연다 | `web/src/inventory/ContentsPane.tsx::Contents` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 웹은 볼 수 없는 폴더의 자원을 공용에 보인다 | `web/src/inventory/model.ts::visibleFolder` `web/src/inventory/model.ts::placeOf` | `web/src/inventory/InventoryPage.test.tsx` `web/src/inventory/model.test.ts` | 시험 |
| 할 수 없는 동작은 화면에 두지 않는다 | `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/inventory/ContentsPane.tsx::HeadActions` | `web/src/inventory/InventoryPage.test.tsx` `web/src/inventory/AddResources.test.tsx` | 시험 (실기 미확인) |
| 옆 칸의 탭은 자리와 권한을 따른다 | `web/src/inventory/SidePanel.tsx::sideTabs` `web/src/inventory/SidePanel.tsx::hasQuota` `web/src/inventory/SidePanel.tsx::SidePanel` `web/src/inventory/SidePanel.tsx::SummaryTab` `web/src/inventory/MembersPanel.tsx::MembersPanel` `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/components/resize.tsx::useSideColumn` | `web/src/inventory/InventoryPage.test.tsx` `web/src/inventory/Permissions.test.tsx` | 시험 |
| 기록 탭은 지난 30일의 감사 줄을 100개까지 보인다 | `web/src/inventory/api.ts::useFolderAudit` `web/src/inventory/SidePanel.tsx::HistoryTab` `web/src/inventory/SidePanel.tsx::sideTabs` | — | 코드 |
| 주소가 고른 자리와 거르기를 담는다 | `web/src/inventory/InventoryPage.tsx::InventoryPage` `web/src/inventory/ContentsPane.tsx::folderHref` `web/src/inventory/ContentsPane.tsx::Contents` `web/src/inventory/ContentsPane.tsx::ContentsPane` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 열린 화면은 바뀐 개수와 내용을 다시 읽는다 | `web/src/api/live.ts::REFRESH_ON` `web/src/api/live.ts::REFRESH_BATCH_MS` `web/src/inventory/api.ts::useFolderCounts` | — | 코드 |
| 옛 폴더 상세 주소는 폴더 화면으로 넘어간다 | `web/src/layout/Redirect.tsx::FolderRedirect` `web/src/layout/nav.ts::LEGACY_FOLDER_PATHS` | `web/src/inventory/InventoryPage.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 버킷의 인벤토리 필터·개수·요약과 웹의 종류 선택, 옆 칸 폭과 고급 권한 링크를 확인했다.

- **1100a375 대조** — 인벤토리 트리와 내용, 옆 칸의 공용 표시를 대조했다. 공용의 서버 식별자와 웹의 선택 키를 코드로 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md`와 계획 83이 조회 API 셋, CLI `folder contents`, 통합 폴더 화면과 옛 주소의
    넘기기를 만들었다. 리뷰에서 `folder=root`와 리비전을 따르는 개수 캐시가 더해졌다.
  - 계획 101(설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`)이 노드·노드 그룹과 `root-host`를 더했다. 계획 101의 계획 문서는 찾지 못했다.
  - 계획 102(설계 `docs/superpowers/specs/2026-12-13-space-simplify-design.md` §5.1)가 공용 자리 `root-shared`와 보안 그룹을 더하고, 트리의 종류 거르기 칩을 없앴다.
- **실기 확인**: 계획 83과 102의 실행 기록은 개수·찾기·CLI 내용·`root-shared`를 실험실에서 확인했다고 적었다. 계획 83은 화면에서 공간 만들기 → 자원 추가 →
  권한 주기 → 다른 사용자로 확인하는 흐름을 "남은 것"으로 적었고 완료 기준의 같은 줄도 비어 있으며, 닫혔다는 기록을 찾지 못했다(대장 `U-57`). 이 스펙에서는 다른 사용자로
  화면을 보는 "할 수 없는 동작은 화면에 두지 않는다"에만 `(실기 미확인)`을 붙였다. 앞의 세 걸음은 `folders`·`folder-members`·`permission-screens`의 몫이다.
- **종류 폴더가 나오는 시나리오**: 모든 노드가 기능 `spaces-only`를 알면 리더가 종류 폴더를 공간으로 바꾸므로(`folder-spaces`) VM·네트워크·스토리지·호스트 폴더는 판이 섞인
  클러스터에만 남는다. 인벤토리 시험도 이 기능을 끈 채 돈다.
- **문서와 코드의 차이**:
  - `crates/orbivisor-api/src/inventory.rs::parse_list`는 `shared-folder`와 `s3-bucket`을 받지만 잘못된 종류일 때의 안내와 `ContentsQuery` 설명에는 두 값이 없다.
  - `docs/guide/folders.md` API 절 — `GET /folders/counts`는 "5초 캐시"다 — 자원이나 폴더가 바뀌면 앞 답을 바로 버린다. 5초는 리비전이 그대로이고 권한
    색인만 새로 만들어졌을 때만이다.
  - 같은 절 — 내용이 받는 자리는 `root-vm`·`root-network`·`root-storage`·`root-workspace`이고 찾기의 질의는 `q`·`kinds`·`movable_to`·`limit`이다 —
    `root-shared`와 `root-host`, 내용의 `sort`(값은 `name`만), 찾기의 `folder=root`도 받는다.
  - `GET /folders/{id}/contents`의 API 설명과 `FolderCountsResponse`의 설명 — `root-host`가 없다 — 받고 센다. `InventoryItem.kind`의 설명에도 노드·노드
    그룹·보안 그룹이 없다. `crates/orbivisor-api/src/inventory.rs`
  - CLI `folder contents --kinds`의 도움말 — 종류 목록에 `security-group`이 없다 — 값을 그대로 보내므로 서버가 받는다.
  - `docs/guide/folders.md` 웹 화면 절 — "VM 이름은 상세로, 다른 자원은 권한 서랍으로 간다" — 노드는 상세로, 노드 그룹은 목록으로 간다.
  - `docs/guide/folders.md`의 웹 화면 절과 3분 예, `docs/guide/web-ui.md`의 두 곳 — 화면은 "개요 › 공간"("개요 › 폴더")에 있다 — 메뉴의 가상 머신 묶음 맨 위에 있다(계획 110-8이 옮겼다고
    `web/src/layout/nav.ts`의 주석이 적었다).
  - `docs/guide/folders.md` 웹 화면 절 — 폭 1024 아래에서 옆 칸이 내용 아래로 간다 — 1280 아래에서 간다(설계 2026-12-01 §4의 1024~1279는 맞다). `web/src/inventory/InventoryPage.tsx::InventoryPage`
  - `docs/guide/folders.md` 웹 화면 절 — 기록은 최근 30일의 감사 줄이다 — 그 가운데 최근 100개까지다. `web/src/inventory/api.ts::useFolderAudit`
  - `docs/guide/folders.md` 웹 화면 절 — 단추와 서랍의 이름이 "새 공간"(가운데 칸), "공간 옮기기", "공간 고르기"다 — 화면의 글은 "새 폴더", "폴더 옮기기…", "폴더 고르기"다.
    `web/src/inventory/i18n/ko.json`
  - `docs/guide/network.md`와 `docs/guide/web-ui.md`의 네트워크 폴더 상세 — 그 화면에 할당량 탭과 내용 탭이 있다 — 화면은 `/inventory`로 합쳐졌고 내용은 탭이 아니라
    가운데 표다. `web/src/layout/Redirect.tsx::FolderRedirect`
  - 설계 2026-12-01 §4.2의 트리 — 찾기는 폴더 경로도 견주고, 할당량을 넘으면 주의 점이 있고, 글자를 쳐서 줄을 찾고, 1000개를 넘으면 보이는 줄만 그리고, 처음에 두 단계를
    펼친다 — 이름만 견주고, 주의 점과 글자로 찾기는 없고, 200줄을 넘으면 그리며, 공간은 맨 위 한 단계만 보인다(주의 점을 뺀 까닭은 계획 83의 실행 기록에 있다).
    `web/src/inventory/InventoryTree.tsx::InventoryTree`
  - 설계 2026-12-01 §4.1과 `InventoryPage`의 주석 — 주소의 `kind`가 종류 거르기이고 옛 목록 주소와 VM·네트워크·풀 목록의 폴더 링크가 그 거르기로 연다 — 화면은
    `kind`를 읽지 않으므로 `/inventory?kind=vm`은 공용을 연다. 거르기 칩은 계획 102가 없앴고 링크와 넘기기의 `kind`만 남았다. 내용의 종류 칩은 `type`이다.
  - `crates/orbivisor-api/src/inventory.rs`의 `Snapshot.nodes` 주석 — 노드는 폴더에 들지 않아 개수·내용·찾기에 없다 — 계획 101부터 있다.
  - 공용을 골랐을 때의 안내 문구 — 모든 공간 구성원이 보고 쓸 수 있는 자원이다 — 공용의 표에는 구성원에게 보이지 않는 폴더 밖의 VM·노드와, 볼 수 없는
    폴더에 든 자원도 나온다. `web/src/inventory/i18n/ko.json`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 공유 폴더와 버킷의 개수·종류 필터·요약, 웹의 버킷 선택과 표시, 인벤토리 옆 칸의 너비와 고급 권한 링크는 코드로 확인했다.
  - 볼 수 있는 자원과 폴더만 담는다: "아무 권한도 없는 사용자", "폴더 하나로 좁힌 토큰".
  - 볼 수 없는 폴더에 든 것은 맨 위에 있는 것으로 보인다: "부모를 볼 수 없는 폴더"(웹의 트리는 `InventoryPage.test.tsx`가 가짜 서버로 본다).
  - 개수는 자리마다 …: "빈 폴더". `root-host`와 `root-storage`의 값을 단언하는 시험은 찾지 못했다.
  - 공용 자리는 …: "하위 포함을 켠다".
  - 세 조회는 답하는 노드의 지금 상태를 따른다: "자원은 그대로이고 권한 색인만 새로 만들어졌다". 노드가 여럿일 때 다른 노드가 답하는 것도 시험이 없다.
  - 내용은 종류를 섞어 …: 기본 100줄, "받은 `next`의 자원이 지워졌다".
  - 하위 폴더는 첫 페이지에만 온다: "자원을 거른 요청", "하위 폴더가 `limit`보다 많다", 대소문자를 무시한 차례.
  - 트리의 맨 위는 …: "공간 트리의 맨 위"의 `deep=true`.
  - 없는 자리는 …: "모르는 질의 칸", 오류 코드 이름(시험은 상태만 본다).
  - 찾기는 이름으로 …: 기본 50줄과 "맞는 것이 `limit`보다 많다", "견주는 칸"의 대소문자·빈칸과 보지 않는 칸.
  - 찾기는 줄마다 …: `r1`이 `true`인 것(시험의 셋째 줄은 `node1`이다).
  - CLI는 폴더 내용을 …: "하위 포함이 아니다", "자원이 500개를 넘는다", "JSON으로 받는다", `--name`.
  - 트리의 줄은 …: "직접 준 권한의 표시".
  - 웹의 트리는 …: "좁은 창", "처음 펼친 모습"의 주소로 연 때(시험은 누른 뒤에 하위가 보이는 것을 본다).
  - 줄이 많은 트리는 …: 맨 위 공간의 2001, "키보드로 움직인다"의 위·왼쪽·Space와 펼친 줄의 오른쪽.
  - 트리의 찾기는 …: 8줄 상한과 줄의 강조(시험은 주소의 `hl`까지 본다).
  - 내용 표는 …: 100줄씩 잇기, "라우터·유동 IP·부하 분산기", "보일 줄이 없다", "표 위의 요약 줄"에서 권한 수가 아닌 것.
  - 자원의 이름은 …: "네트워크"와 노드 그룹, "하나만 골랐다".
  - 할 수 없는 동작은 …: "공용을 골랐다"의 단추(안내 한 줄은 시험이 본다).
  - 옆 칸의 탭은 …: 공용의 관리자 탭, 스토리지·호스트 폴더에 할당량 탭이 없는 것, "그 자리에 없는 탭을 가리킨 주소", "폴더의 요약 탭", "둘째 탭의 이름"에서 구성원이 아닌 것.
  - 주소가 …: "다른 폴더로 간다", "없는 폴더를 가리킨다", "뒤로 가기", "이동 경로".
- **근거를 `코드`로 둔 것 가운데 시험이 일부를 보는 것**:
  - 종류 필터에서는 `contents_mix_kinds_page_by_name_and_hide_the_rest`가 `kinds=volume`의 400을 본다. 메시지와 네트워크 옮기기 기록은 보지 않는다.
  - 자원 줄의 요약: 같은 시험이 `template`·`phase`·네트워크의 `type`을, `fleet_rows_from_the_table`이 같은 표에서 만든 fleet 줄로 VM의 vCPU·메모리와 풀의 `dir`을 본다.
  - 화면이 열리는 조건: `web/src/layout/nav.test.ts`가 메뉴 항목이 보이는지로 같은 판정을 본다. 안내로 바뀌는 것은 보지 않는다.
  - 기록 탭: `web/src/inventory/Permissions.test.tsx`가 줄이 보이는 것을 본다. 가짜 서버가 질의를 보지 않아 30일과 100개는 단언하지 않는다.
- **다루지 않는 것**:
  - 폴더 만들기·이름·부모 옮기기·지우기, `GET /folders`와 CLI의 경로 풀기, 네트워크 옮기기 기록만 들어 비어 보이는 폴더를 지울 때의 409 — `folders`. 종류 폴더를
    공간으로 바꾸기 — `folder-spaces`
  - "폴더 옮기기" 메뉴가 보는 권한은 서버와 다르다 — 대장 `Q-773`(`folders`). "공간으로 바꾸기" 메뉴도 그렇다 — `folder-spaces`의 결함 의심. 둘은 그 폴더의
    `inventory.folder`만 보므로 요구사항에서 뺐다
  - 자원을 폴더로 옮기기와 그 미리 보기, 자원 추가·이동 확인 대화상자, 끌어 놓기 — `folder-members`(찾기의 `movable`은 할당량과 기능 게이트를 보지 않으므로 `true`여도
    옮기기가 거절될 수 있다)
  - 할당량 탭의 내용과 사용량 — `folder-quotas`. 구성원·권한 탭과 권한 서랍, 공용의 관리자 탭의 내용 — `permission-screens`. `GET /audit`의 권한·거르기·모으기 —
    `audit-log`
  - 어떤 자원에 `system.read`가 있는지의 셈과 공용 자원의 뜻, `GET /permissions/…` — `effective-permissions`
  - `GET /fleet/inventory`(같은 메모리 표를 쓴다)와 여러 클러스터 찾기 — `fleet-view`
  - 메뉴의 틀과 폴더 항목의 숫자, 옛 목록 주소 `/vm-folders`·`/network-folders`·`/storage-folders`의 넘기기와 그 `?folder=root`를 `root-<종류>`로 고치는 규칙(시험은
    `web/src/inventory/InventoryPage.test.tsx`에 있다) — `web-shell`
  - 웹의 실시간 연결과 사건 거르기 — `watch-stream`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(`Q-2062`). `web/src/inventory/ContentsPane.tsx::Summary`는 버킷과 공유 폴더의 사용량이 0이면 그 값을 빼서 크기 제한만 표시한다. 사용량이 아직 없으면 제한도 표시하지 않는다. 같은 함수에서 스토리지 풀은 사용량이 0일 때도 사용량과 전체 크기를 함께 표시해 구분할 수 있다.
  - 결함 의심: 공용의 요약 탭이 늘 비어 있다. 지금 동작 — 공용에 자원이 있어도 요약 탭은 종류별 수 없이 하위 폴더 0만 보인다. 의심하는 까닭 — 요약 탭은 개수를 화면의
    자리 이름 `cluster`로 찾는데 서버의 열쇠는 `root-shared`다. 같은 화면의 트리와 내용 표는 이름을 바꿔 찾는다. 앵커 — `web/src/inventory/SidePanel.tsx::SummaryTab`,
    `web/src/inventory/model.ts::placeOf`
  - 결함 의심: 열린 화면이 보안 그룹의 변경을 바로 따르지 않는다. 지금 동작 — 다른 사람이 보안 그룹을 만들거나 옮겨도 내용 표는 다시 읽지 않고 개수만 15초마다 바뀐다(이
    화면에서 옮긴 것은 바로 다시 읽는다). 의심하는 까닭 — 표의 주석은 자원이 생기거나 옮겨지면 다시 읽는다고 하고, 보안 그룹의 사건은 이미 받고 있다. 앵커 —
    `web/src/api/live.ts::REFRESH_ON`, `web/src/api/live.ts::KINDS`
  - 결함 의심: 공용에서 보이지 않는 탭이 골라질 수 있다. 지금 동작 — 루트의 `permission.modify`는 있고 `cluster.admin`은 없는 사용자가 공용을 열면, 탭 목록에는 요약만 있는데 고른 탭은
    관리자 탭이다. 의심하는 까닭 — 처음 고를 탭을 정할 때 보이는 탭인지 다시 보지 않는다. 사용자 정의 역할로만 생기는 조합이다. 앵커 —
    `web/src/inventory/SidePanel.tsx::SidePanel`, `web/src/inventory/SidePanel.tsx::sideTabs`
  - 결함 의심: 기록 탭이 빠진 기록을 알리지 않는다. 지금 동작 — 답의 `truncated`·`unreachable`·`disabled`를 쓰지 않아, 닿지 않는 노드의 줄이 빠지거나 100개에서 잘려도 전부인
    것처럼 보이고, 한 줄도 받지 못하면 바뀐 것이 없다고 말한다. 의심하는 까닭 — 같은 답을 쓰는 감사 화면은 셋을 모두 알린다. 앵커 —
    `web/src/inventory/SidePanel.tsx::HistoryTab`, `web/src/audit/AuditPage.tsx::AuditPage`
  - 결함 의심: 트리의 찾기로 연 자원의 줄이 보이지 않을 수 있다. 지금 동작 — 받은 줄 가운데 id가 같은 것만 강조하므로, 그 자원이 100번째 줄 뒤이면 강조할 줄이 없고 앞쪽이어도 그
    줄로 스크롤하지 않는다. 의심하는 까닭 — 안내서는 그 공간을 열고 줄을 강조한다고 한다. 앵커 — `web/src/inventory/ContentsPane.tsx::Contents`
  - 의문: 노드와 노드 그룹의 변경에도 내용 표를 다시 읽지 않는다. 노드는 사건이 잦아 일부러 뺀 것일 수 있고(같은 표의 다른 줄에 그런 주석이 있다), 노드 그룹은 사건 자체를 받지
    않는다. `web/src/api/live.ts::REFRESH_ON`, `web/src/api/live.ts::VIEW_KINDS`
  - 의문: 보이는 줄의 칸에 볼 수 없는 것의 id와 네트워크 이름이 나온다. 조건 — 요청자가 자원이나 폴더는 볼 수 있고, 그것이 든 폴더·부모 폴더·네트워크·노드에는 `system.read`가
    없다. 결과 — 자원 줄의 `folder`와 하위 폴더의 `spec.parent`에 그 폴더의 id가, 라우터·유동 IP·부하 분산기의 `summary.network`에 그 네트워크의 이름이, VM의 `summary.node`에
    노드의 id가 저장된 그대로 있다. `GET /folders`(`folders`)와 `GET /routers`도 같은 값을 주므로 이 API만의 일은 아니다. CLI `folder contents --deep`의 `FOLDER` 칸에도 그
    id가 나온다. `crates/orbivisor-api/src/inventory.rs::InventoryItem`, `crates/orbivisor-api/src/inventory.rs::contents`, `crates/orbivisor-api/src/inventory.rs::entry_of`
  - 의문: 권한을 거둔 직후 개수에 거둔 자원의 수가 최대 5초 더 남을 수 있다. 색인을 먼저, 표를 나중에 얻으므로 그 사이에 grant가 바뀌고 다른 쓰기가 없으면 옛 색인으로 센 답이 새
    `revision`으로 저장된다. 줄과 이름은 저장하지 않는다. `crates/orbivisor-api/src/inventory.rs::folder_counts`
  - 의문: 자원 하나에만 권한이 있는 사용자는 폴더 화면을 열 수 없다. API와 CLI는 그 자원을 맨 위의 것으로 보이고 공용의 표에도 나올 텐데 화면이 열리는 조건이 먼저 막는다.
    시험의 주석은 볼 것이 빈 트리뿐이라서라고 하지만 계획 102가 공용 자리를 더했다. `web/src/layout/nav.ts::pageVisible`
  - 대장 `Q-91`: 풀의 `used_bytes`·`capacity_bytes`는 채우는 코드가 없어 요약에 나오지 않는다. 요구사항에는 쓰지 않았다.
  - 대장 `Q-631`과 같은 어긋남이 이 표에도 있다: 오프라인이면서 유지보수인 노드는 내용·찾기의 `summary.state`에서 `offline`이고, 같은 파일의 fleet 줄에서는 `maintenance`다.
    `crates/orbivisor-api/src/inventory.rs::entry_of`, `crates/orbivisor-api/src/inventory.rs::fleet_rows`
  - 의문: 꺼진 증인 노드도 내용과 찾기의 `summary.state`에서 `witness`로만 보여 꺼진 것을 알 수 없다. `crates/orbivisor-api/src/inventory.rs::entry_of`
  - 의문: CLI `folder contents`의 `SUMMARY`에는 노드의 상태와 노드 그룹의 멤버 수가 없다(웹은 둘 다 보인다). `crates/orbivisorctl/src/access.rs::summary_text`
  - 의문: CLI에는 공용 자리를 읽는 방법이 없다(`/`는 VM 트리의 맨 위다). `crates/orbivisorctl/src/access.rs::Folders`
