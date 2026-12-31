# manifest-export

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 77, 88, 91, 102, 178, 181, 184, 185, 193, 194, 195, 200 · 안내서 `docs/guide/declarative.md#화면에서-적용하기` `docs/guide/declarative.md#적용비교계획내보내기`

## Purpose

매니페스트 내보내기는 지금 클러스터의 설정을 선언형 적용이 읽는 것과 같은 문서로 돌려준다. 손으로 만든 클러스터를 YAML로 옮기려는 운영자가
API·CLI·웹으로 쓰고, Terraform 공급자는 같은 API로 리소스를 하나씩 읽고 지운다. 비밀 칸에는 저장한 값을 유지하는 참조를 넣는다. 웹은 상세의 전체 문서와 목록에서 고른 간략한 문서를 구분해 내려받는다.

## Requirements

### Requirement: 모든 노드가 기능을 알릴 때만 매니페스트를 읽고 지운다

API는 `declarative`를 알리지 않은 노드가 하나라도 있으면 `GET /manifests`, `GET /manifests/{kind}/{key}`, `DELETE /manifests/{kind}/{key}`를
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 롤링 업그레이드 중이라 `declarative`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `GET /manifests`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 하나 읽기와 하나 지우기

- **GIVEN** 같은 상태다
- **WHEN** `GET /manifests/vm/web01`이나 `DELETE /manifests/vm/web01`을 부른다
- **THEN** 종류와 이름을 보기 전에 409 `cluster_upgrading`이고 아무것도 지우지 않는다

### Requirement: 내보내기는 볼 수 있는 리소스만 적용 차례로 준다

API는 `GET /manifests`에 요청한 주체가 읽을 수 있는 리소스의 문서만 종류의 적용 차례로 `documents`에 담고, 같은 차례의 리소스 id를 `ids`에, 그때의
클러스터 revision을 `revision`에 담아 200으로 답해야 한다(SHALL).

#### Scenario: 공유 폴더 선언 내보내기

- **WHEN** 읽을 수 있는 공유 폴더를 매니페스트로 내보낸다
- **THEN** `SharedFolder` 문서에 풀 이름을 넣고 실제 하위 볼륨 경로나 사용량은 넣지 않는다. `Volume`과 `Vm`도 함께 있으면 그 두 종류 사이에 온다
- **AND** `/team` 안의 공유 폴더는 `metadata.folder`에 `/team`을 적고 `spec.folder`에 저장한 id는 내보내지 않는다

#### Scenario: 키가 있는 버킷을 내보낸다

- **WHEN** `/team`의 버킷 `logs`에 접근 키를 발급한 뒤 `GET /manifests?kinds=S3Bucket`을 부른다
- **THEN** `metadata.name`은 `logs`, `metadata.folder`는 `/team`이다. `spec`에서 `folder`와 `keys`를 빼고 키 참조도 만들지 않는다
- **AND** 여러 종류를 함께 내보내면 `SharedFolder` 다음, `Vm` 전에 `S3Bucket`을 둔다

#### Scenario: 관리자가 묶음을 내보낸다

- **GIVEN** 적용 묶음 `web`이 폴더·보안 그룹·볼륨·VM 하나씩을 기억한다
- **WHEN** 관리자가 `GET /manifests?apply_set=web`을 부른다
- **THEN** 200이고 `documents`는 `Folder`, `SecurityGroup`, `Volume`, `Vm` 차례로 4개다
- **AND** `ids`도 4개이고 VM 문서와 같은 자리의 값이 그 VM의 id다

#### Scenario: 폴더 사용자가 내보낸다

- **GIVEN** 사용자 `alice`는 폴더 `mine`의 권한만 있고 폴더 `theirs`와 네트워크 `hidden`은 볼 수 없다
- **WHEN** `alice`가 `GET /manifests?kinds=network,folder`를 부른다
- **THEN** 200이고 `documents`에는 `mine`만 있다. 볼 수 없는 것이 있다는 표시는 없다

#### Scenario: 폴더를 따르지 않는 종류

- **GIVEN** 사용자가 루트의 `cluster.read`는 있고 `cluster.admin`은 없다
- **WHEN** 거르지 않고 `GET /manifests`를 부른다
- **THEN** `HaGroup`·`Remote`·`Settings` 같은 문서는 있고, 계정이나 비밀을 담은 `Realm`·`Group`·`Grant`·`NotificationTarget`·`NodeHardware` 문서는
  루트의 `cluster.admin`이 있어야 하므로 없다

### Requirement: 내보낸 문서는 id 대신 이름과 폴더 경로를 쓴다

API는 내보내는 문서에서 종류마다 정한 참조 칸의 id를 이름이나 폴더 경로로, 든 폴더를 `metadata.folder`의 경로로 바꾸고, 리소스의 상태와
`orbivisor.io/`로 시작하는 레이블은 싣지 않아야 한다(SHALL).

#### Scenario: 폴더에 든 VM

- **GIVEN** 꺼진 VM `web01`이 폴더 `/prod`에 있고 적용 묶음 레이블이 붙어 있다
- **WHEN** 그 VM을 내보낸다
- **THEN** 문서의 `metadata.folder`는 `/prod`, `state`는 `stopped`이고 `spec`에는 `folder`와 `power`가 없다
- **AND** `status`가 없고 `orbivisor.io/apply-set` 레이블도 없다

#### Scenario: 노드를 고른 스토리지 풀

- **GIVEN** 노드 `node1`에만 있는 풀 `fast`에 `orbivisor.io/managed-by` 레이블만 붙어 있다
- **WHEN** `GET /manifests/storage-pool/fast`를 부른다
- **THEN** `spec.nodes`는 `["node1"]`이고 `metadata`에 `labels`가 없다

#### Scenario: 이름이나 경로로 바꾸는 칸

- **WHEN** 저장한 스펙이 다른 것을 id로 가리키는 리소스를 내보낸다
- **THEN** `StoragePool`의 `nodes`와 `Certificate`의 노드 목록은 노드 이름, `FloatingIp`의 `target.vm`과 `LoadBalancer` 멤버의 `vm`은 VM 이름, `Group`의
  `members`는 사용자 이름, `GpuPool`의 `allowed_folders`는 폴더 경로다

#### Scenario: 이름이 없는 grant

- **WHEN** grant를 내보낸다
- **THEN** `spec`은 `user`나 `group`, `role`, `target`을 이름과 경로로 적고, `metadata.name`은 `grant-`에 열쇠의 SHA-256 앞 12자를 이은 것이다

### Requirement: 서버가 정하는 칸은 내보내지 않는다

API는 종류마다 정해 둔 서버의 칸(`AcmeAccount`의 `key`, `Vm`의 `node`, `Volume`의 `base`, `LoadBalancer`의 `monitors`, `Remote`의 `ca_pem`, `Settings`의
`subscription`·`licenses`·`image_catalog`)을 내보내는 문서에서 빼고, 클러스터가 스스로 만든 HA 검사는 문서로 내지 않아야 한다(SHALL).

#### Scenario: ACME 계정의 키

- **GIVEN** 서버가 만든 계정 키를 가진 ACME 계정 `zs`가 있다
- **WHEN** `GET /manifests?kinds=AcmeAccount`를 부른다
- **THEN** 문서의 `spec`에 `key`가 없다(참조도 남기지 않는다)

#### Scenario: 종류마다 빼는 칸

- **WHEN** VM, 연결 복제한 볼륨, 부하 분산기, 원격 클러스터, 설정을 내보낸다
- **THEN** VM의 `node`, 볼륨의 `base`, 부하 분산기의 `monitors`, 원격의 `ca_pem`, 설정의 `subscription`·`licenses`·`image_catalog`가 없다

#### Scenario: 클러스터가 스스로 만든 HA 검사

- **WHEN** `GET /manifests?kinds=ha-check`를 부른다
- **THEN** 이름이 `cluster-link-`로 시작하는 검사는 문서로 나오지 않는다
- **AND** 그 이름으로 `GET /manifests/ha-check/{key}`나 `DELETE /manifests/ha-check/{key}`를 불러도 404다

### Requirement: 비밀 칸은 참조로 내보낸다

API는 종류마다 정한 비밀 칸에 값이 있으면 그 값 대신 `{"secretRef": "<종류>/<이름>/<칸>"}`을 내보내고, 값이 없으면 참조도 적지 않아야 한다(SHALL).

#### Scenario: 영역의 프로비저닝 상태는 내보내지 않는다

- **GIVEN** 영역에 SCIM 토큰이 있다
- **WHEN** `Realm` 매니페스트를 내보낸다
- **THEN** `spec.scim` 전체가 빠지므로 토큰 목록과 그 비밀 참조도 없다

#### Scenario: VM의 cloud-init 비밀번호

- **GIVEN** VM `db01`에 cloud-init 비밀번호가 있고 서버는 그 해시를 저장했다
- **WHEN** `GET /manifests/vm/db01`을 부른다
- **THEN** `spec.cloud_init.password`는 `{"secretRef": "Vm/db01/cloud_init.password"}`이고 답에 해시가 없다

#### Scenario: 종류마다의 비밀 칸

- **WHEN** 비밀이 든 리소스를 내보낸다
- **THEN** 참조로 바뀌는 칸은 `Vm`의 `cloud_init.password`·`cloud_init.user_data`, `BackupStore`의 `encryption.key`·`backend.s3.secret_access_key`,
  `StoragePool`의 `backend.iscsi.chap.secret`·`backend.iscsi.chap.mutual.secret`·`backend.nvme.auth.key`·`backend.nvme.auth.mutual.key`, `Remote`의 `token`, `Realm`의
  `backend.bind_password`·`backend.client_secret`이다
- **AND** `NotificationTarget`의 `target.password`·`target.token`, `NodeHardware`의 `bmc.password`, `AcmeAccount`의 `eab.hmac_key`, `AcmeDns`의
  `provider.api_token`·`provider.secret_access_key`·`provider.secret`·`provider.api_key`도 그렇다
- **AND** `TlsCertificate.key_pem`과 `Router`의 `bgp.neighbors`, `NetworkZone`의 `evpn.neighbors`에서 인덱스 0~3 항목의 `password`도 참조로 바꾼다

#### Scenario: 관리자도 값을 받지 못한다

- **GIVEN** 바인드 비밀번호가 있는 LDAP 영역 `corp`
- **WHEN** `cluster.admin`이 있는 관리자가 내보낸다
- **THEN** `spec.backend.bind_password`는 `{"secretRef": "Realm/corp/backend.bind_password"}`이고 값을 보이게 하는 인자는 없다

### Requirement: webhook의 URL과 헤더 값은 줄여서 내보낸다

API는 webhook 알림 대상을 내보낼 때 URL은 호스트까지만 남긴 줄인 글로, 헤더는 이름만 남기고 값은 빈 글로 바꿔야 한다(SHALL).

#### Scenario: 경로에 비밀이 든 webhook

- **GIVEN** URL의 경로와 헤더 `X-Api-Key`의 값에 비밀이 든 알림 대상 `hook`
- **WHEN** 내보낸다
- **THEN** `spec.target.url`은 `https://hooks.example.com/…`이고 `spec.target.headers`의 `X-Api-Key`는 빈 글이다
- **AND** `spec.target.token`은 비밀 칸이므로 `secretRef`다

### Requirement: 내보낸 문서를 같은 클러스터에 적용하면 바뀌는 것이 없다

API는 `minimal` 없이 내보낸 문서를(되지 않는 종류와 폴더는 확인 메모의 "왕복이 깨지는 경우") 그대로 같은 클러스터의 `POST /apply`에 주면 모든 단계를 `unchanged`로 계획해야 한다(SHALL).

#### Scenario: 묶음 왕복

- **WHEN** `GET /manifests?apply_set=web`의 `documents` 4개를 `"apply_set": "web"`과 함께 `POST /apply?dry_run=true`에 준다
- **THEN** `summary`는 `unchanged`가 4이고 `create`·`update`·`delete`·`blocked`는 0이다

#### Scenario: 서버가 채운 MAC

- **GIVEN** VM `web01`의 MAC은 서버가 만들었다
- **WHEN** `minimal` 없이 내보낸다
- **THEN** `spec.nics[0].mac`이 있다(다른 클러스터에 만들어도 같은 MAC을 쓴다)

#### Scenario: 비밀이 든 문서

- **GIVEN** 영역·webhook·SMTP 알림 대상·경보 규칙·설정을 내보냈다
- **WHEN** 그 5개를 그대로 적용한다
- **THEN** 계획은 `unchanged` 5이고, 적용한 뒤에도 저장한 비밀번호·토큰·webhook URL·헤더 값이 그대로다

### Requirement: minimal은 지정된 주소 필드와 빼도 뜻이 같은 빈값을 생략한다

API는 `minimal=true`이면 VM NIC의 `mac`·`ips`와 유동 IP의 `address`를 먼저 뺀 뒤, `spec` 객체에서 `null`·`false`·빈 목록·빈 객체인 칸 중 제거해도 정규화한 저장 값에 차이가 없는 칸만 빼야 한다(SHALL).

#### Scenario: 빈 칸

- **WHEN** `spec`에 `null`, `false`, 빈 목록, 빈 객체인 칸과 숫자 `0`인 칸이 있는 리소스를 `minimal=true`로 내보낸다
- **THEN** 앞의 넷과 비게 된 부모 객체를 모두 제거한 뒤 저장 형태로 변환하고 정규화한 결과에 차이가 없으면 함께 뺀다. `0`과 빈 문자열은 제거 후보가 아니다
- **AND** 한꺼번에 빼면 달라질 때는 안쪽 칸부터 하나씩 빼 보고, 원래 값이나 후보를 저장 형태로 변환·정규화할 수 없으면 해당 칸을 보존한다

#### Scenario: 끈 설정과 기본 설정으로 켠 기능

- **WHEN** `guest_agent: {}`인 VM과 `guest_agent: {freeze_fs: false}`인 VM, `external.snat`이 거짓인 라우터를 `GET /manifests?minimal=true`로 내보낸다
- **THEN** 두 VM의 `guest_agent`와 라우터의 `snat: false`는 남고, 생략해도 같은 VM의 빈 `disks`는 빠진다
- **AND** 두 VM 문서만 다시 미리 보면 `summary.unchanged`가 2다

#### Scenario: 목록 항목 안의 빈 칸

- **GIVEN** 부팅 차례를 정하지 않은 디스크가 붙은 VM
- **WHEN** `minimal=true`로 내보낸다
- **THEN** `spec.disks[0].boot_order`는 `null`로 남는다. 일반적인 빈값 검사는 목록 항목 안으로 내려가지 않는다

#### Scenario: 다른 이름으로 다시 만들 파일

- **WHEN** `orbivisorctl export --set web --minimal --dir ./minimal`을 부른다
- **THEN** 쓴 파일 어디에도 `mac:`이 없어, 이름과 폴더를 바꿔 적용하면 새 VM은 새 MAC을 받는다

#### Scenario: 유동 IP

- **WHEN** 서버가 주소를 고른 유동 IP를 `minimal=true`로 내보낸다
- **THEN** `spec`에 `address`가 없다

### Requirement: 종류와 폴더, 적용 묶음으로 거른다

API는 `GET /manifests`의 `kinds`(쉼표로 이은 종류), `folder`(그 경로와 그 아래), `apply_set`(그 묶음이 기억하는 객체)을 모두 만족하는 문서만 주고, 모르는
종류와 틀린 경로는 400, 없는 묶음은 404로 거절해야 한다(SHALL).

#### Scenario: 종류 이름의 두 꼴

- **WHEN** `kinds=floating-ip`와 `kinds=FloatingIp`로 부른다
- **THEN** 둘 다 200이고 같은 문서를 준다

#### Scenario: 모르는 종류

- **WHEN** `kinds=node`로 부른다
- **THEN** 노드는 매니페스트 종류가 아니므로 400 `invalid_request`다

#### Scenario: 폴더로 거르기

- **GIVEN** 폴더 `/demo/web`에 VM 둘이 있고 그 디스크 볼륨이 풀에 있다
- **WHEN** `folder=/demo/web`으로 부른다
- **THEN** 폴더 `web`의 문서와 VM 둘이 나온다
- **AND** 볼륨은 폴더 칸이 없어 나오지 않는다. 폴더 칸이 없는 종류는 `/`에 있는 것으로 친다

#### Scenario: 경로가 같은 다른 종류의 폴더

- **GIVEN** VM 폴더 `/prod`와 네트워크 폴더 `/prod`가 따로 있고 저마다 VM과 네트워크가 하나씩 들었다
- **WHEN** `folder=/prod`로 부른다
- **THEN** 폴더의 종류를 가리지 않아 폴더 문서 둘과 네트워크, VM이 함께 나온다

#### Scenario: 틀린 질의

- **WHEN** 모르는 칸 `name=web01`을 붙여 부르고, 이어서 값이 빈 `kinds=`로 부른다
- **THEN** 앞은 400이고, 뒤는 200이며 전체가 아니라 빈 `documents`다

#### Scenario: 없는 폴더와 없는 묶음

- **WHEN** 없는 경로 `folder=/nope`으로 부르고, 이어서 없는 묶음 `apply_set=nope`으로 부른다
- **THEN** 앞은 200이고 `documents`가 비어 있으며, 뒤는 404 `not_found`다

### Requirement: 하나 읽기는 id나 열쇠로 찾는다

API는 `GET /manifests/{kind}/{key}`에서 `key`를 리소스 id나 문서의 열쇠(이름, 폴더는 `종류:경로`, grant는 내용)로 보고 그 리소스의 문서를 200으로
답하며, 없거나 볼 수 없으면 똑같이 404로 거절해야 한다(SHALL).

#### Scenario: 이름으로 읽기

- **WHEN** 관리자가 `GET /manifests/vm/web01`을 부른다
- **THEN** 200이고 `kind`는 `Vm`이다. `minimal`은 없고 모든 칸이 나온다

#### Scenario: 없는 이름

- **WHEN** `GET /manifests/Vm/nope`을 부른다
- **THEN** 404다

#### Scenario: 볼 수 없는 리소스

- **GIVEN** 있는 VM `secret`을 볼 수 없는 사용자
- **WHEN** 이름이나 id로 읽는다
- **THEN** 없는 VM과 같은 404 `not_found`다

### Requirement: 옛 폴더 열쇠로 물으면 물은 꼴로 답한다

API는 모든 노드가 `spaces-only`를 알린 뒤 옛 종류 폴더의 열쇠(`vm:`·`network:`·`storage:`·`host:`로 시작하는 경로)로 폴더나 grant를 읽거나 지우면 같은 경로의
공간에서 찾고, 읽기의 답에는 문서의 폴더 종류와 grant 대상을 물은 꼴로 되돌려 적어야 한다(SHALL).

#### Scenario: 옛 꼴로 읽는 폴더

- **GIVEN** `kind: vm`으로 선언한 폴더 `tf`가 공간으로 만들어졌다
- **WHEN** `GET /manifests/Folder/vm:%2Ftf`를 부른다
- **THEN** 200이고 `spec.kind`는 `workspace`가 아니라 `vm`이다

#### Scenario: 옛 꼴로 읽는 grant

- **WHEN** `GET /manifests/Grant/user:alice%20operator%20vm:%2Ftf`를 부른다
- **THEN** 200이고 `spec.target`은 `vm:/tf`이며 `metadata.name`도 옛 열쇠로 셈한 이름이다

#### Scenario: 옛 꼴로 지우는 폴더

- **GIVEN** `kind: vm`으로 선언한 폴더 `tf`가 공간으로 만들어졌고 비어 있다
- **WHEN** 지울 권한이 있는 사용자가 `DELETE /manifests/Folder/vm:%2Ftf`를 부른다
- **THEN** 200이고 공간 `tf`가 지워진다

### Requirement: 하나 지우기는 그 종류의 지우기 권한을 요구한다

API는 `DELETE /manifests/{kind}/{key}`에서 볼 수 없는 리소스는 404로, 볼 수 있지만 그 종류의 지우기 경로가 요구하는 권한이 없으면 403 `forbidden`으로
거절해야 한다(SHALL).

#### Scenario: 읽기만 있는 사용자

- **GIVEN** VM `web01`의 `system.read`는 있고 `vm.delete`는 없는 사용자
- **WHEN** `DELETE /manifests/vm/web01`을 부른다
- **THEN** 403 `forbidden`이고 VM은 그대로다

#### Scenario: 종류마다의 권한

- **WHEN** 볼륨, 네트워크, 스토리지 풀, 폴더, HA 묶음을 지우려 한다
- **THEN** 차례로 그 리소스의 `storage.allocate`, `network.config`, `storage.config`, `inventory.folder`와 루트의 `cluster.admin`이 있어야 한다

#### Scenario: 레이블 울타리가 있는 토큰

- **GIVEN** 레이블 울타리(`scope.fence`)가 있는 API 토큰
- **WHEN** 울타리 안의 VM을 `DELETE /manifests/vm/{key}`로 지우려 한다
- **THEN** 이 경로는 울타리 토큰에 열려 있지 않아 403 `fence_violation`이다

### Requirement: 하나 지우기는 그 종류의 처리기로 지운다

API는 `DELETE /manifests/{kind}/{key}`를 그 종류의 지우기 처리기로 실행해(라우터는 인터페이스를 먼저 비운다) 처리기의 거절을 그대로 돌려주고, 지웠으면 200으로
답하며 처리기가 만든 Task가 있으면 끝나기를 기다리지 않고 그 id를 `task`에 담아야 한다(SHALL).

#### Scenario: 스토리지 풀

- **WHEN** 관리자가 쓰는 곳이 없는 풀 `fast`를 `DELETE /manifests/storage-pool/fast`로 지운다
- **THEN** 200이고 풀이 없어졌으며 답에 `task`가 없다
- **AND** 감사 로그의 설명은 `manifest delete StoragePool fast`다

#### Scenario: 볼륨

- **WHEN** `DELETE /manifests/volume/data`를 부른다
- **THEN** 200이고 `task`에 볼륨 지우기 Task의 id가 있다. 볼륨은 그 Task가 끝나야 없어진다

#### Scenario: 버킷을 지운다

- **WHEN** `DELETE /manifests/s3-bucket/logs`로 준비된 버킷 삭제를 요청한다
- **THEN** 읽은 리비전과 `purge=false`를 버킷 처리기에 전달한다. 200이면 `task`에 `bucket-delete`의 id가 있다. 버킷에 객체가 남아 있으면 이 Task가 실패한다

#### Scenario: 처리기가 거절한다

- **GIVEN** VM이 쓰는 볼륨 `web01-root`
- **WHEN** `DELETE /manifests/volume/web01-root`를 부른다
- **THEN** `DELETE /volumes/{key}`와 같은 409 `volume_in_use`이고 볼륨은 그대로다

#### Scenario: 템플릿 VM

- **GIVEN** 템플릿으로 바꾼 VM `golden`
- **WHEN** `DELETE /manifests/vm/golden`을 부른다
- **THEN** 409 `vm_is_template`이고 템플릿은 그대로다

#### Scenario: 인터페이스가 남은 라우터

- **GIVEN** 네트워크 하나에 인터페이스가 있고 정책과 다음 홉은 없는 라우터 `edge`
- **WHEN** `DELETE /manifests/router/edge`를 부른다
- **THEN** 인터페이스를 비운 뒤 라우터를 지우고 200이다(`DELETE /routers/edge`는 409 `router_in_use`로 거절한다)

### Requirement: 하나 지우기는 켜진 VM을 먼저 끈다

API는 `DELETE /manifests/vm/{key}`의 대상이 켜져 있으면 원하는 전원을 꺼짐으로 바꿔 멈추기를 600초까지 기다린 뒤 지우고, 그 안에 멈추지 않으면 지우지 않고
409 `vm_running`으로 답해야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** 게스트가 종료 요청에 응하는 켜진 VM `web01`
- **WHEN** `vm.config`와 `vm.delete`가 있는 사용자가 `DELETE /manifests/vm/web01`을 부른다
- **THEN** VM이 꺼진 뒤 지워지고 200이다(`DELETE /vms/web01`은 켜진 VM을 409 `vm_running`으로 거절한다)

#### Scenario: 멈추지 않는 게스트

- **GIVEN** 종료 요청에 응하지 않는 VM
- **WHEN** 600초가 지난다
- **THEN** 409 `vm_running`이고 VM은 남는다. 바꿔 둔 원하는 전원은 되돌리지 않아 꺼짐이다

### Requirement: 설정은 지울 수 없다

API는 `DELETE /manifests/settings/cluster`를 400으로 거절하고 클러스터 설정을 그대로 두어야 한다(SHALL).

#### Scenario: 설정 지우기

- **WHEN** 관리자가 `DELETE /manifests/settings/cluster`를 부른다
- **THEN** 400 `invalid_request`이고 설정은 그대로다

### Requirement: CLI는 YAML로 쓰거나 종류마다 파일로 나눈다

CLI는 하위 명령 없는 `export`에서 받은 문서를 `---`로 이은 YAML로 표준 출력에 쓰고, `--dir`이 있으면 종류마다 정해진 이름의 파일로 그 디렉터리에
써야 한다(SHALL).

#### Scenario: 묶음을 디렉터리로

- **WHEN** 폴더·네트워크·볼륨·VM이 든 묶음을 `orbivisorctl export --set web --dir ./exported`로 내보낸다
- **THEN** 디렉터리가 없으면 만들고 `10-folders.yaml`, `30-networks.yaml`, `70-volumes.yaml`, `80-vms.yaml`을 쓴다
- **AND** 그 디렉터리로 `orbivisorctl diff -f ./exported --set web`을 부르면 끝 코드가 0이다

#### Scenario: 공유 폴더와 버킷과 VM이 함께 있다

- **WHEN** `--dir`로 `SharedFolder`와 `S3Bucket`과 `Vm`을 내보낸다
- **THEN** 각각 `320-shared-folders.yaml`, `330-s3-buckets.yaml`, `80-vms.yaml`에 쓴다. 파일 번호와 별개로 서버는 VM보다 공유 폴더와 버킷을 먼저 적용한다

#### Scenario: 표준 출력

- **WHEN** `orbivisorctl export --kind vm --kind Volume --folder /demo/web --minimal`을 부른다
- **THEN** `GET /manifests`에 `kinds=vm,Volume`, `folder=/demo/web`, `minimal=true`를 실어 보내고 문서마다 앞에 `---` 줄을 둔 YAML을 쓴다
- **AND** `-o json`이면 YAML 대신 문서의 JSON 배열을 쓴다

#### Scenario: 이미 파일이 있는 디렉터리

- **GIVEN** 앞서 내보낸 `80-vms.yaml`이 있는 디렉터리
- **WHEN** VM이 하나도 나오지 않는 내보내기를 같은 `--dir`로 한다
- **THEN** 나온 종류의 파일만 덮어쓰고 옛 `80-vms.yaml`은 지우지 않는다

#### Scenario: 디렉터리와 JSON 출력을 함께 준다

- **WHEN** VM 문서 2개가 나오는 내보내기를 `-o json`과 `--dir ./exported`로 부른다
- **THEN** JSON 대신 YAML 파일을 쓰고, 표준 출력에는 파일마다 `./exported/80-vms.yaml (2 documents)` 꼴의 줄을 쓴다

#### Scenario: 하위 명령과 섞는다

- **WHEN** `orbivisorctl export --minimal list`를 부른다
- **THEN** 인자 오류로 끝나고 요청을 보내지 않는다

### Requirement: 웹은 서버의 매니페스트를 YAML로 보이고 내려받게 한다

웹 화면은 리소스 메뉴나 세트 상세에서 "YAML로 내보내기"를 고르면 서버에서 받은 매니페스트를 YAML로 바꿔 대화상자에 보이고, 문서를 받은 뒤에만 복사와 내려받기 단추를 두어야 한다(SHALL).

#### Scenario: VM 메뉴에서

- **WHEN** VM `web`의 메뉴에서 "YAML로 내보내기"를 고른다
- **THEN** 그 VM의 id로 `GET /manifests/vm/{key}`를 부르고, 대화상자에 `---`로 시작하는 YAML을 보인다

#### Scenario: 적용 묶음 화면에서

- **WHEN** 묶음 `web-prod`의 화면에서 "YAML로 내보내기"를 고른다
- **THEN** `GET /manifests?apply_set=web-prod`로 세트가 기억하는 리소스 중 지금 읽을 수 있는 것의 현재 설정을 받는다. `minimal`은 요청하지 않으며 비밀은 `secretRef`로 보이고 복사와 내려받기 단추가 있다

#### Scenario: 받지 못했다

- **WHEN** 서버가 오류로 답한다
- **THEN** 다시 부르지 않고 오류를 보이며 복사와 내려받기 단추가 없다

#### Scenario: 메뉴가 있는 자리와 파일 이름

- **WHEN** VM과 보안 그룹의 상세 머리, 또는 보안 그룹·네트워크·볼륨·라우터·유동 IP·부하 분산기·백업 작업·배치 규칙·HA 그룹 목록의 줄 메뉴를 연다
- **THEN** "YAML로 내보내기"가 있고, 내려받는 파일의 이름은 `vm-web.yaml`처럼 종류와 이름을 이은 것이다. 묶음 화면에서는 `web-prod.yaml`이다

#### Scenario: CLI가 다시 읽는다

- **GIVEN** 값이 `true`·`No`·`null` 같은 글이거나 제어 문자가 든 문서
- **WHEN** 웹이 YAML로 바꾼 글을 `orbivisorctl apply -f`가 읽는다
- **THEN** 웹이 그런 글을 큰따옴표로 써서 원래 문서와 같은 값이 된다

### Requirement: 웹 목록은 선택한 열쇠와 일치하는 문서를 내보낸다

웹 화면은 `/apply-sets` 목록의 내보내기와 YAML 적용의 현재 설정 불러오기에서 `GET /manifests?minimal=true`로 받은 문서 중 선택한 열쇠와 일치하는 것을 응답 순서대로 사용해야 한다(SHALL).

#### Scenario: 서로 다른 트리에 같은 경로의 폴더가 있다

- **WHEN** VM과 네트워크 트리의 `/prod` 중 한 폴더를 고른다
- **THEN** 웹의 `docKey`는 폴더 종류와 부모 경로 및 이름만 사용하고 `spec.kind`를 넣지 않는다. 선택 수는 1이지만 내보내기 필터는 두 문서를 모두 통과시킨다
- **AND** 서버가 트리까지 포함해 비교하는 방식과 다르다

#### Scenario: 종류와 이름·폴더로 찾는다

- **WHEN** `Vm`을 선택하고 검색어 `WEB prod`를 입력한다
- **THEN** 이름과 폴더를 합쳐 두 낱말이 모두 들어 있는 VM을 대소문자 구별 없이 보인다. 모두 선택은 현재 보이고 고를 수 있는 문서에만 적용한다
- **AND** 문서를 고른 뒤 필터를 바꿔도 이미 고른 다른 항목은 유지된다. 선택이 없으면 추가나 내려받기 단추를 비활성화한다

#### Scenario: 목록에서 여러 리소스를 한 파일로 저장한다

- **GIVEN** 응답에 볼륨과 VM이 차례로 있다
- **WHEN** VM을 먼저 고르고 볼륨을 고른 뒤 내려받는다
- **THEN** `orbivisor.yaml` 한 파일에 볼륨과 VM 순서로 문서마다 `---`를 붙여 저장한다. 응답의 `revision`과 `ids`는 쓰지 않는다
- **AND** 다운로드는 브라우저가 `application/yaml`로 만든다. 세트 상세의 복사·미리 보기 창을 거치지 않는다

#### Scenario: 현재 설정을 작성 중인 YAML에 추가한다

- **WHEN** 편집기에 VM `web`이 이미 있고 현재 설정에서 다른 리소스를 골라 추가한다
- **THEN** `Vm/web`은 이미 추가된 것으로 표시해 고르지 못하게 한다. 폴더 문서는 부모 경로와 이름으로 구분한다
- **AND** 고른 문서의 `orbivisor.io/apply-set`·`orbivisor.io/managed-by` 표시를 제거하고 편집 중인 글 뒤에 붙인다. 이 단계에서는 적용 요청을 보내지 않는다

### Requirement: 부하 분산기와 인증서를 내보낼 때 공개 범위를 지킨다

내보내기는 올린 인증서의 개인 키를 숨기고 부하 분산기의 참조를 호출자가 읽을 수 있는 인증서에 한해 이름으로 적어야 한다(SHALL).

#### Scenario: 저장한 구성을 다시 내보낸다

- **WHEN** 적용한 부하 분산기와 올린 인증서를 함께 내보낸다
- **THEN** 개인 키 원문 없이 `uploaded` 이름이 나온다. 읽을 수 없는 인증서라면 ID로 되돌린다
- **AND** VM을 내보낼 때 `appliance`가 있는 관리 VM은 결과에서 제외한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 기능을 알릴 때만 매니페스트를 읽고 지운다 | `crates/orbivisor-api/src/declarative/mod.rs::list_manifests` `crates/orbivisor-api/src/declarative/mod.rs::get_manifest` `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest` | `crates/orbivisor-api/tests/declarative.rs::old_nodes_make_apply_wait_for_the_upgrade` | 시험 |
| 내보내기는 볼 수 있는 리소스만 적용 차례로 준다 | `crates/orbivisor-api/src/declarative/export.rs::list` `crates/orbivisor-api/src/declarative/kinds/mod.rs::readable` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-types/src/authz.rs::kind_privilege` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::lives` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::lives` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::tree` `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_manifest` | `crates/orbivisor-api/tests/declarative.rs::hidden_folders_and_networks_read_as_missing` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/shares.rs::shared_folders_are_declared` `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` | 시험 |
| 내보낸 문서는 id 대신 이름과 폴더 경로를 쓴다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::PoolAdapter` `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::LbAdapter` `crates/orbivisor-api/src/declarative/kinds/group.rs::GroupAdapter` `crates/orbivisor-api/src/declarative/kinds/gpu_pool.rs::GpuPoolAdapter` `crates/orbivisor-api/src/declarative/kinds/grant.rs::export_name` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` `crates/orbivisor-api/tests/declarative_kinds_b.rs::load_balancers_name_their_member_vms_and_keep_server_addresses` `crates/orbivisor-api/tests/declarative_kinds_b.rs::ha_and_access_kinds_apply_in_order_and_round_trip` `crates/orbivisor-api/tests/declarative_kinds_b.rs::gpu_kinds_apply_in_order_and_round_trip` | 시험 |
| 서버가 정하는 칸은 내보내지 않는다 | `crates/orbivisor-api/src/declarative/kinds/acme_account.rs::AccountAdapter` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter` `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::LbAdapter` `crates/orbivisor-api/src/declarative/kinds/remote.rs::RemoteAdapter` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SERVER` `crates/orbivisor-api/src/declarative/kinds/ha_check.rs::HaCheckAdapter` `crates/orbivisor-types/src/ha_check.rs::AUTO_PREFIX` | `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` `crates/orbivisor-api/tests/declarative_kinds_a.rs::remotes_apply_and_keep_their_token` `crates/orbivisor-api/tests/declarative_kinds_b.rs::load_balancers_name_their_member_vms_and_keep_server_addresses` | 시험 |
| 비밀 칸은 참조로 내보낸다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` `crates/orbivisor-types/src/manifest.rs::secret_fields` `crates/orbivisor-api/src/declarative/kinds/realm.rs::to_manifest` `crates/orbivisor-api/src/declarative/kinds/realm.rs::without_scim` | `crates/orbivisor-api/tests/declarative.rs::secrets_are_compared_without_being_shown_or_exported` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` `crates/orbivisor-api/tests/pools_nvme.rs::nvme_keys_are_write_only_and_can_be_replaced` `crates/orbivisor-api/tests/pools_nvme.rs::declarative_keeps_nvme_keys_by_reference` `crates/orbivisor-api/tests/declarative_kinds_a.rs::saml_realms_keep_their_scim_tokens` | 시험 |
| webhook의 URL과 헤더 값은 줄여서 내보낸다 | `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::export` `crates/orbivisor-types/src/alert.rs::redact_url` | `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::exported_webhooks_keep_the_stored_url_headers_and_token` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` | 시험 |
| 내보낸 문서를 같은 클러스터에 적용하면 바뀌는 것이 없다 | `crates/orbivisor-api/src/declarative/export.rs::document` `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` | 시험 |
| minimal은 지정된 주소 필드와 빼도 뜻이 같은 빈값을 생략한다 | `crates/orbivisor-api/src/declarative/export.rs::document` `crates/orbivisor-api/src/declarative/diff.rs::strip_empty` `crates/orbivisor-api/src/declarative/diff.rs::leaf_paths` `crates/orbivisor-api/src/declarative/diff.rs::diff` | `crates/orbivisor-api/tests/declarative.rs::a_minimal_export_means_the_same` `crates/orbivisor-api/src/declarative/diff.rs::minimal_drops_empty_values` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 종류와 폴더, 적용 묶음으로 거른다 | `crates/orbivisor-api/src/declarative/export.rs::list` `crates/orbivisor-api/src/declarative/export.rs::parse_kind` `crates/orbivisor-api/src/declarative/export.rs::ManifestQuery` | — | 코드 |
| 하나 읽기는 id나 열쇠로 찾는다 | `crates/orbivisor-api/src/declarative/export.rs::one` `crates/orbivisor-api/src/declarative/export.rs::find` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` | 시험 |
| 옛 폴더 열쇠로 물으면 물은 꼴로 답한다 | `crates/orbivisor-api/src/declarative/export.rs::legacy_key` `crates/orbivisor-api/src/declarative/export.rs::one` | `crates/orbivisor-api/tests/spaces_only.rs::old_folder_keys_in_manifests_find_the_workspace` | 시험 |
| 하나 지우기는 그 종류의 지우기 권한을 요구한다 | `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest` `crates/orbivisor-api/src/declarative/kinds/mod.rs::check_route` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/fence.rs::check_route` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::delete` `crates/orbivisor-api/src/buckets.rs::delete_bucket` `crates/orbivisor-api/src/tasks/bucket.rs::check_delete` | — | 코드 |
| 하나 지우기는 그 종류의 처리기로 지운다 | `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest` `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter` `crates/orbivisor-api/src/declarative/kinds/router.rs::RouterAdapter` `crates/orbivisor-api/src/vms.rs::delete_vm` | `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` `crates/orbivisor-api/tests/declarative_kinds_b.rs::acme_kinds_keep_secrets_out_and_round_trip` | 시험 |
| 하나 지우기는 켜진 VM을 먼저 끈다 | `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` `crates/orbivisor-api/src/declarative/kinds/vm.rs::STOP_WAIT` | — | 코드 |
| 설정은 지울 수 없다 | `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` | 시험 |
| CLI는 YAML로 쓰거나 종류마다 파일로 나눈다 | `crates/orbivisorctl/src/declarative.rs::export` `crates/orbivisorctl/src/declarative.rs::export_file` `crates/orbivisorctl/src/declarative.rs::to_yaml` | `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` `crates/orbivisorctl/src/declarative.rs::yaml_written_for_export_reads_back_the_same` `crates/orbivisorctl/src/cli.rs::parses_vm_export_and_export_commands` | 시험 |
| 웹은 서버의 매니페스트를 YAML로 보이고 내려받게 한다 | `web/src/declarative/ExportYamlDialog.tsx::ExportYamlDialog` `web/src/declarative/api.ts::fetchSetManifests` `web/src/declarative/toYaml.ts::toYaml` `web/src/declarative/ConfigMenu.tsx::useConfigMenu` `web/src/declarative/configPanel.tsx::ConfigPanel` | `web/src/declarative/ConfigMenu.test.tsx` `web/src/declarative/ApplySetPage.test.tsx` `web/src/declarative/toYaml.test.ts` `crates/orbivisorctl/src/web_cross.rs::web_yaml_export_reads_back_as_the_same_documents` | 시험 |
| 웹 목록은 선택한 열쇠와 일치하는 문서를 내보낸다 | `web/src/declarative/ApplySetsPage.tsx::ApplySetsPage` `web/src/declarative/ExportLiveDialog.tsx::ExportLiveDialog` `web/src/declarative/LivePicker.tsx::LivePicker` `web/src/declarative/api.ts::fetchAllManifests` `web/src/declarative/api.ts::saveText` `web/src/declarative/documents.ts::docKey` `web/src/declarative/documents.ts::withoutOwner` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/toYaml.ts::toYaml` | — | 코드 |
| 부하 분산기와 인증서를 내보낼 때 공개 범위를 지킨다 | `crates/orbivisor-api/src/declarative/export.rs::document` `crates/orbivisor-api/src/declarative/kinds/vm.rs::lives` `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::secret_paths` | `crates/orbivisor-api/tests/lb_tls.rs::manifests_name_the_certificates_and_keep_the_key` `crates/orbivisor-api/tests/lb_tls.rs::attaching_needs_the_right_on_each_new_certificate` `crates/orbivisor-api/tests/lb_proxy.rs::users_cannot_touch_the_proxies` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 버킷과 공유 폴더를 경로로 내보내는 동작, 키 제외, 삭제 인자와 CLI 파일 번호를 대조했다.

- `Q-2047`은 저장된 적용 묶음 및 Terraform 레이블이 최소 내보내기에서 사라지는 것을 두 풀로 확인했다. `Q-2046`은 예전 VM·네트워크 폴더가 공존하는 응답을 모의해 저장 함수의 YAML까지 확인했다. 모두 `spaces-only`를 알리는 클러스터에서 종류별 폴더 두 개를 새로 만들 수 있다는 뜻은 아니다. [재현 기록](../../reviews/1100a375/reproduction.md)

- **1100a375 대조** — 계획 200의 `docs/superpowers/specs/2026-12-31-plan200-console-help-yaml-menus-notes-design.md`와 `minimal`, 웹의 선택 및 파일 만들기를 대조했다.
  `Q-1655`·`Q-1656`의 일괄 생략은 저장 형태를 비교하는 방식으로 수정됐다. `crates/orbivisor-api/tests/declarative.rs::a_minimal_export_means_the_same`는
  VM 두 종류의 에이전트 설정과 라우터 `snat` 보존을 단언하며 재적용 계획은 VM 두 건만 본다. 종전 의문에 포함된 grant·GPU 풀 등 전 종류의 재생성은 확인하지 않았다.
  `crates/orbivisor-api/src/declarative/export.rs::document`의 주소 생략은 저장 형태 비교 전에 하며 주소가 자동 할당인지 별도로 판별하지 않는다.

- **439f0bb0 대조** — 공유 폴더 선언 내보내기 조건을 반영했다. 내보내기 필드는 어댑터와 선언 API 시험을 대조했다.

- **369fe894 대조** — `Realm` 어댑터에서 SCIM 필드를 제거한다. 매니페스트를 다른 클러스터에 적용하면 별도 토큰 발급이 필요하다.

- **계보**: 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §8.4(내보내기)와 뒤쪽의 구현 결정 절(§18). 계획 73이 만들었고, 코드 주석에 따르면
  계획 77이 `ids`를, 88이 `user_data`의 참조를, 91이 iSCSI CHAP 비밀의 참조를, 102가 옛 폴더 열쇠를, 181이 NVMe 인증 키의 참조를 더했다. 계획 문서는 읽지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md` 적용·비교·계획·내보내기 — `--folder /p`는 "그 아래 모두"를 거른다 — 폴더 칸이 없는 종류는 `/`에 있는 것으로 쳐서, 그
    폴더에 든 VM의 볼륨은 나오지 않는다.
  - 설계 §8.4 및 CLI `--minimal`의 도움말은 기본값과 같은 필드를 제거한다고 한다(`D-1196`). 코드는 주소를 별도로 빼고, 빈값 후보만 정규화 후 비교한다.
    `docs/guide/declarative.md`의 “없어도 뜻이 같은 것”은 이 조건을 반영한다. `0`처럼 기본값일 수 있는 모든 값을 검사하지는 않는다.
  - `docs/guide/web-ui.md`의 한계에는 여러 줄의 YAML 내보내기가 없다고 적혀 있지만, 현재 세트 목록 상단의 별도 선택 창에서 여러 리소스를 골라 한 파일로 받는다.
  - 설계 §8.4 — 답은 `{ revision, documents }`이고 id를 내지 않는다(§18 스테이지 5) — `ids`가 더 있다.
  - 설계 §8.4와 §13 — 읽을 수 있는 것만이고 목록 권한과 같다 — 네 종류가 다르다. `GET /grants`는 자기 grant와 맡은 폴더의 grant를, `GET /network-zones`는 공간
    구성원에게도, `GET /access-roles`는 로그인한 누구에게나 보이고 `GET /node-groups/{key}`는 그 그룹의 읽기 권한을 보지만, 내보내기는 `Grant`에 루트의 `cluster.admin`을,
    나머지에 루트의 읽기 권한을 요구한다.
  - `docs/guide/declarative.md` 매니페스트 "비밀" — 비밀 칸을 늘어놓은 목록에 iSCSI CHAP 비밀·NVMe 인증 키·BMC 비밀번호가 없다 — 모두 비밀 칸이고 `secretRef`로 나온다(BMC는 아래 표의
    `NodeHardware` 줄에만 있다).
  - 같은 절 종류 표의 `Settings` 줄 — 매니페스트 밖은 구독 키와 이미지 카탈로그다 — 라이선스 키 목록(`licenses`)도 뺀다.
  - `docs/guide/web-ui.md` "⋯ 메뉴 두 줄" — 폴더 상세에 "YAML로 내보내기"가 있다 — 폴더 화면에는 이 메뉴가 없다. 거꾸로 유동 IP와 보안 그룹 목록의 줄에는 있는데 적혀 있지 않다.
  - `docs/guide/declarative.md`의 `export --dir` 줄과 CLI `--dir`의 도움말 — 파일 번호는 적용 차례다 — `280-node-groups.yaml`·`290-gpu-pools.yaml`·`300-network-zones.yaml`·`310-tls-certificates.yaml`·`320-shared-folders.yaml`·`330-s3-buckets.yaml`은 뒤 번호지만
    올린 TLS 인증서는 부하 분산기보다, 네트워크 영역은 네트워크보다, 노드 그룹과 GPU 풀은 볼륨보다, 공유 폴더와 버킷은 VM보다 먼저 적용한다. 차례는 서버가 다시 정하므로 적용에는 영향이 없다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 버킷을 포함한 여러 종류의 내보내기 순서와 매니페스트 경유 버킷 삭제는 코드로 대조했다.
  - 모든 노드가 기능을 알릴 때만 매니페스트를 읽고 지운다: "하나 읽기와 하나 지우기".
  - 내보내기는 볼 수 있는 리소스만 적용 차례로 준다: "폴더를 따르지 않는 종류", 내보낸 `documents`의 차례(시험은 계획의 차례만 단언한다).
  - 내보낸 문서는 id 대신 이름과 폴더 경로를 쓴다: 유동 IP의 VM과 인증서의 노드, "이름이 없는 grant"의 이름 꼴, VM 문서에 `power`·`status`·`orbivisor.io/apply-set`이 없는 것.
  - 서버가 정하는 칸은 내보내지 않는다: VM의 `node`, 볼륨의 `base`, 설정의 세 칸(`subscription`은 시험이 보지만 저장한 값이 없는 상태다), "클러스터가 스스로 만든 HA 검사".
  - 비밀 칸은 참조로 내보낸다: "종류마다의 비밀 칸" 가운데 `BackupStore`·`NodeHardware`의 값과 `Remote` 참조의 꼴(원격의 토큰이 문서에 없고 다시 적용해도 그대로인 것은
    `remotes_apply_and_keep_their_token`이, CHAP은 `crates/orbivisor-api/tests/pools_chap.rs`가 본다). 칸 목록이 어댑터와 같은 것은 `kinds/mod.rs`의 단위 시험이 본다.
  - minimal의 빈값 생략 — “목록 항목 안의 빈 칸”, “유동 IP”, VM NIC의 `ips`와 변환 실패 시 보존은 코드로 확인했다.
  - 하나 읽기는 id나 열쇠로 찾는다: "볼 수 없는 리소스"(목록에서 빠지는 것만 시험이 있다).
  - 옛 폴더 열쇠로 물으면 물은 꼴로 답한다: grant의 `metadata.name`, "옛 꼴로 지우는 폴더".
  - 하나 지우기는 그 종류의 처리기로 지운다: 감사 설명, "볼륨"의 `task`(시험은 있으면 기다린다), "처리기가 거절한다", "템플릿 VM", "인터페이스가 남은 라우터".
  - 설정은 지울 수 없다: 오류 코드 `invalid_request`(시험은 400만 본다).
  - CLI는 YAML로 쓰거나 종류마다 파일로 나눈다: "공유 폴더와 버킷과 VM이 함께 있다", "표준 출력", "이미 파일이 있는 디렉터리", "디렉터리와 JSON 출력을 함께 준다". `--dir`의 시험은 기능 `qemu-it`에서만 돈다.
  - 웹은 서버의 매니페스트를 YAML로 보이고 내려받게 한다: "받지 못했다", "메뉴가 있는 자리와 파일 이름"에서 VM 머리와 HA 그룹 목록 말고의 자리와 파일 이름.
  - 웹 목록에서 직접 다운로드한 결과를 단언하는 시험은 찾지 못했다. `web/src/declarative/ApplyYamlDialog.test.tsx`는 같은 선택 창에서 검색한 VM 한 건을
    편집기로 불러올 때 관리 레이블이 빠지는 것만 본다. `web/src/declarative/toYaml.test.ts`는 여러 문서의 직렬화를 본다.
  - 근거가 `코드`인 "종류와 폴더, 적용 묶음으로 거른다"도 `kinds`와 `apply_set`의 정상 경로는 `crates/orbivisor-api/tests/declarative.rs`의 시험이 지난다. `folder`와 400·404를
    단언하는 시험은 찾지 못했다.
- **다루지 않는 것**:
  - 계획과 적용, Task `apply`, 기능 `declarative`의 뜻, 문서의 공통 꼴과 매니페스트 종류의 목록(안내서 종류 표에 `NodePower`·`TlsCertificate`·`SharedFolder`·`S3Bucket`이 없는 것 포함) — `declarative-apply`
  - 비교의 규칙, 적용할 때 `secretRef`와 줄인 URL을 저장한 값으로 푸는 것, `secretFrom`, 명령 `diff`·`plan` — `declarative-compare`
  - 묶음의 객체·드리프트·가지치기와 저장된 선언의 편집·복원 — `apply-sets`. 설정 이력의 비밀 가리기와 되돌리기 — `config-history`
  - 하위 명령이 있는 `export`(VM의 OVA) — `vm-export`
  - 라우터 지우기의 나머지 규칙 — `sdn-routers`, 스스로 만드는 HA 검사 — `ha-checks`
  - 레이블 울타리의 규칙 — `api-tokens`, 권한의 계산 — `permissions`·`effective-permissions`, 종류마다의 지우기 규칙 — 그 종류의 스펙(`vm-config`·`volumes`·
    `networks`·`storage-pools`·`folders` 등)
  - `GET /vms`·`GET /volumes`가 가리는 칸 — `install-media`·`disk-encryption`, webhook URL을 줄이는 규칙 — `notification-targets`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 내보내기가 암호화 볼륨과 암호화 VM의 감싼 데이터 키를 가리지 않는다. 지금 동작 — `encryption`의 `wrapped`와 `nonce`가 비밀 칸 목록에 없어 `Volume`·`Vm`
    문서에 그대로 실리고, 그 리소스를 읽을 수 있으면 받는다. CLI 파일·웹 YAML도 같다. 감싼 키라 키 공급자의 키 없이는 풀리지
    않는다. 의심하는 까닭 — `GET /volumes`·`GET /vms`, watch, 설정 이력은 같은 두 칸을 빼고, `key_provider.rs`의 머리 주석은 보기·watch·이력·감사에서 뺀다고 한다. 공유 변경 응답(`Q-161`)은 두 값을 가리도록 수정됐으며 이 내보내기는 별도 경로다. 앵커 — `crates/orbivisor-types/src/manifest.rs::secret_fields`,
    `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter`, `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`,
    `crates/orbivisor-types/src/history.rs::secret_paths`.
  - 결함 의심: 내보내기가 VM의 `vendor_data`를 읽기 권한만 있는 사람에게도 준다. 지금 동작 — `cloud_init.vendor_data`가 원문으로 나온다. 의심하는 까닭 — `GET /vms`는 그 VM의
    `vm.config`가 없으면 비밀이 들 수 있다며 같은 칸을 가린다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`,
    `crates/orbivisor-api/src/vms.rs::mask_data`.
  - 결함 의심 — 현재 설정을 고르는 창은 `web/src/declarative/documents.ts::managedBy`에서 관리 레이블을 읽어 기존 세트·Terraform 관리 여부를 표시한다.
    그런데 `crates/orbivisor-api/src/declarative/kinds/mod.rs::World::manifest_of`가 `orbivisor.io/`로 시작하는 모든 레이블을 제거하므로 일반 응답에는 두 표시에 필요한 값이 없다.
    `web/src/test/declarative.ts::LIVE_MANIFESTS`의 VM은 실제 응답과 달리 세트 레이블을 담아 이 차이가 드러나지 않는다. 소유권 충돌 판정은 서버에서 별도로 한다.
  - 결함 의심(확신 중간): 켜진 VM을 지울 때 끄는 권한을 보지 않는다. 지금 동작 — 지우기 경로의 `vm.delete`만 보고 VM 바꾸기 처리기를 바로 불러 끈다. `vm.config`·`vm.power`가 없는 사용자도 켜진 VM을
    끄고 지우게 된다. 끄고 지우는 것 자체는 설계 §18과 안내서가 적은 의도다. 의심하는 까닭 — `DELETE /vms/{key}`는 켜진 VM을 409로 거절하고 `PUT /vms/{key}`는 경로표에서 `vm.config`를
    요구하는데, 그 확인은 처리기 안이 아니라 경로표에 있다. 선언형 적용의 지우기 단계(`declarative-apply`)도 같은 코드다. `vm.power` 없이 켜고 끄는 다른 길은 `Q-237`이다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`, `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest`, `crates/orbivisor-api/src/vms.rs::update_vm`.
  - 결함 의심(확신 중간): 지울 수 없는 VM도 먼저 끈다. 지금 동작 — 스냅샷이 남은 켜진 VM은 꺼진 다음에야 409 `vm_has_snapshots`로 거절되고, 지워지지 않은 채 꺼져 있다. 적용의 지우기
    단계도 같은 코드다. 의심하는 까닭 — 끄기 전에 알 수 있는 거절인데 VM이 멈춘 결과만 남고, 이를 적은 문서는 찾지 못했다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`,
    `crates/orbivisor-api/src/vms.rs::delete_vm`.
  - 결함 의심: 유동 IP와 부하 분산기의 문서가 볼 수 없는 VM의 이름을 낸다. 지금 동작 — 유동 IP나 부하 분산기는 읽을 수 있고 거기 붙은 VM은 읽을 수 없는 사용자에게 `target.vm`과 멤버의 `vm`이 그
    VM의 이름으로 나온다. 의심하는 까닭 — `GET /floating-ips/{key}`와 부하 분산기 보기는 VM을 읽을 수 있을 때만 이름을 준다. 스토리지 풀의 `nodes`도 노드를 볼 수 있는지 보지 않고 이름으로
    바꾼다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/floating_ip.rs::FipAdapter`, `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::LbAdapter`, `crates/orbivisor-api/src/declarative/kinds/mod.rs::World`,
    `crates/orbivisor-api/src/routing.rs::fip_view`.
  - 결함 의심: 폴더에 든 노드 그룹의 문서는 다시 적용할 수 없다. 지금 동작 — 문서에 `metadata.folder`의 경로와 `spec.folder`의 폴더 id가 함께 나오고, 이 문서가 하나라도 섞이면 `POST /apply`가 단계를
    세우기 전에 요청 전체를 400 `manifest_invalid`로 거절한다. 의심하는 까닭 — 안내서와 설계는 내보낸 것을 그대로 적용하면 모두 `unchanged`라고 한다. 왕복 시험의 노드 그룹은 폴더에 들지
    않았다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/node_group.rs::NodeGroupAdapter`, `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of`, `crates/orbivisor-api/src/declarative/plan.rs::check_documents`.
  - 결함 의심(확신 중간): 이름으로 바꾸지 않고 id로 내보내는 칸이 있다. 지금 동작 — VM의 `replication[].node`, 설정의 `overcommit.nodes`의 열쇠, 블록 풀에서 연결 복제로 만든 암호화 볼륨의 `encryption.shared_from`이 UUID로 나온다. 의심하는 까닭 — 안내서와 설계는 id 대신 이름을 쓴다고
    하고, 같은 클러스터의 왕복은 되지만 다른 클러스터에서는 그 노드나 볼륨을 가리키지 못한다.
    암호화 문서는 서버가 정한 `kek_id`도 함께 나와 새로 만드는 처리기가 받지 않는다. 오버커밋은 안내서 `docs/guide/capacity.md`가 칸을 그대로 담는다고 적어 의도일 수 있다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`, `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter`, `crates/orbivisor-types/src/replication.rs::ReplicationTarget`,
    `crates/orbivisor-api/src/encryption.rs::fill`.
  - 의문: 폴더의 권한만 맡은 사용자는 자기가 줄 수 있는 grant를 매니페스트로 읽거나 지우지 못한다. 지금 동작 — `Grant`는 루트의 `cluster.admin`이 있어야 보이므로 404다. `GET /grants`와
    `DELETE /grants/{id}`는 맡은 폴더의 grant를 다룬다. Terraform은 404를 지워진 것으로 읽는다. 의도인지 정하지 못했다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/mod.rs::readable`, `crates/orbivisor-api/src/permissions.rs::list_grants`.
  - 의문: `apply_set`으로 거르면 묶음을 볼 수 없는 사용자도 그 이름의 묶음이 있는지 안다. 있으면 200, 없으면 404다. `GET /apply-sets`는 루트의 `system.read`를 요구한다. 앵커 —
    `crates/orbivisor-api/src/declarative/export.rs::list`.
  - 대장에 이미 있는 것: 깨우기 명령의 글이 `NodePower` 문서에 그대로 나오는 것은 `Q-468`, 사용자 정보만 든 webhook URL은 `Q-1469`, 옛 열쇠로 찾는 공간이 다른 팀의 것일 수 있는
    것은 `Q-801`(하나 읽기와 하나 지우기도 같은 열쇠 풀이를 쓴다), 정책이나 다음 홉이 서브넷에 기대는 라우터를 지우지 못하는 것은 `Q-1238`이다. 스스로 만든 HA 검사의 이름이 `auto-`로
    시작한다는 글은 `D-324`이고, 안내서 종류 표의 `HaCheck` 줄과 설계 §18도 같은 말을 한다.
  - 왕복이 깨지는 경우: 위의 폴더에 든 노드 그룹(`Q-1660`)과, 이름에 대문자·한글·공백이 있는 폴더와 그 안의 리소스(`declarative-apply`의 `Q-1667`), 노드·노드 그룹·보안 그룹의 grant(`Q-756`), 지운
    사용자가 남은 그룹(`Q-725`)이다. 앞의 둘은 그 문서가 하나라도 섞이면 요청 전체가 400 `manifest_invalid`다.
- **증분 근거** — 인증서를 읽을 수 없는 경우는 ID, 볼 수 있으면 이름으로 내보내는 것을 시험했다. CLI는 `crates/orbivisorctl/src/declarative.rs::export_file`에서 TLS를 310번 파일로 쓴다.
