# effective-permissions

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 83, 101, 102, 151, 161, 171, 175, 177, 193, 194, 195 · 안내서 `docs/guide/folders.md#grant와-평가`

## Purpose

한 주체(사용자나 그 사용자의 토큰)가 대상 하나에서 가진 권한을 전역 역할과 grant로 셈하고, 모든 API 요청을 그 셈으로 거르며, 그 결과와 근거를
보여 준다. 폴더나 공간만 맡은 사용자가 남의 자원을 보지 못한 채 일하게 하는 공통 규칙이고, 위임자와 관리자는 "누가 왜 할 수 있나"를 API와
CLI `perm`으로 확인한다.

## Requirements

### Requirement: 유효 권한은 전역 역할과 grant의 합집합이다

API는 사용자의 유효 권한을 루트에서 모두에게 내려가는 grant로 읽은 전역 역할의 권한과, 그 사용자와 그 사용자가 든 그룹의 grant 가운데 대상에 닿는 것의
권한을 모두 합쳐 정해야 한다(SHALL).

#### Scenario: 버킷 작업의 대상 추적

- **WHEN** 버킷 작업에 대한 권한을 판정한다
- **THEN** 저장된 버킷 ID와 소속 폴더를 사용한다. 사라진 버킷은 폴더 없이 `s3-bucket`과 대상 ID로 판단한다

#### Scenario: 전역 역할

- **GIVEN** grant가 없고 전역 역할이 `viewer`인 사용자
- **WHEN** 루트, 폴더, 폴더 안의 VM, 루트에 있는 VM에서 유효 권한을 셈한다
- **THEN** 네 곳 모두 내장 역할 `viewer`의 권한인 `system.read`·`cluster.read`·`alert.read`다

#### Scenario: 역할 none

- **GIVEN** grant가 없고 전역 역할이 `none`인 사용자
- **WHEN** 같은 네 곳에서 유효 권한을 셈한다
- **THEN** 모두 비어 있다

#### Scenario: 그룹에 건 grant

- **GIVEN** 전역 역할이 `none`인 alice가 그룹 `team-a`의 구성원이고, 그 그룹이 폴더 `/teamA`의 `operator`를 받았다
- **WHEN** alice가 `/teamA`의 VM에서 가진 유효 권한을 셈한다
- **THEN** 내장 역할 `operator`의 권한이다

#### Scenario: grant를 더한다

- **WHEN** 사용자에게 어떤 grant든 하나를 더한다
- **THEN** 어느 대상에서도 유효 권한이 줄지 않는다(권한을 빼는 규칙은 없다)

### Requirement: 폴더 grant는 하위 폴더와 그 안의 객체로 내려간다

API는 `propagate`가 참인 폴더 grant의 권한을 그 폴더 자체, 모든 하위 폴더, 그 폴더들에 든 객체에만 주어야 한다(SHALL).

#### Scenario: 공유 폴더를 바꾸는 Task

- **WHEN** `share-update`의 대상인 공유 폴더가 공간 `team` 안에 있다
- **THEN** Task의 권한을 판정할 때 대상의 종류 `shared-folder`와 id, `team`의 id를 쓴다. 대상이 사라지면 폴더 없이 그 종류와 대상 id로 판정한다

#### Scenario: 하위 폴더의 VM

- **GIVEN** 전역 역할이 `none`인 alice가 `/teamA`에서 `propagate` 참으로 `operator`를 받았다
- **WHEN** `/teamA`의 VM, `/teamA/prod`의 VM, 폴더 `/teamA/prod` 자체에서 alice의 유효 권한을 셈한다
- **THEN** 세 곳 모두 `operator`의 권한이다

#### Scenario: 폴더 밖

- **WHEN** 같은 alice의 유효 권한을 `/teamB`의 VM, 루트에 있는 VM, 루트에서 셈한다
- **THEN** 모두 비어 있다

### Requirement: 내려가지 않는 grant는 대상 자체에만 닿는다

API는 `propagate`가 거짓인 폴더 grant의 권한은 그 폴더 자체에만, 거짓인 루트 grant의 권한은 루트에만 주어야 한다(SHALL).

#### Scenario: 폴더 자체만

- **GIVEN** 전역 역할이 `none`인 alice가 `/teamA`에서 `propagate` 거짓으로 `operator`를 받았다
- **WHEN** 유효 권한을 셈한다
- **THEN** 폴더 `/teamA` 자체에서는 `operator`의 권한이다
- **AND** 하위 폴더 `/teamA/prod`와 `/teamA`에 든 VM에서는 비어 있다

#### Scenario: 루트 자체만

- **GIVEN** 전역 역할이 `none`인 alice가 루트에서 `cluster.read` 하나를 `propagate` 거짓으로 받았다
- **WHEN** alice가 `GET /metrics/cluster`와 `GET /metrics`를 부른다
- **THEN** 앞의 것은 200이다
- **AND** 모든 VM의 값을 담는 뒤의 것은 루트 아래를 읽지 못해 403이다

### Requirement: 객체 grant는 그 객체 하나에만 닿는다

API는 객체에 직접 건 grant의 권한을 `propagate`와 관계없이 종류와 id가 모두 같은 객체에만, 그 객체가 어느 폴더에 있든 주어야 한다(SHALL).

#### Scenario: VM 하나

- **GIVEN** 전역 역할이 `none`인 alice가 VM `a1`에서 `vm.power`만 든 사용자 정의 역할을 `propagate` 거짓으로 받았다
- **WHEN** 유효 권한을 셈한다
- **THEN** `a1`에서는 폴더 안에 있든 루트에 있든 `vm.power`와 `system.read`다
- **AND** 같은 폴더의 다른 VM과, id가 같지만 종류가 네트워크인 대상에서는 비어 있다

### Requirement: 권한이 하나라도 있으면 그 대상을 볼 수 있다

API는 대상에서 권한이 하나라도 있는 주체에게 그 대상의 `system.read`도 있는 것으로 셈해야 한다(SHALL).

#### Scenario: 켜기 권한만 받은 VM

- **GIVEN** 사용자가 VM 하나에서 `vm.power`만 받았다
- **WHEN** 그 VM의 유효 권한을 셈한다
- **THEN** `vm.power`와 `system.read`다

#### Scenario: 범위 토큰

- **GIVEN** 폴더 `/teamA`의 `vm.power`만 범위로 둔 토큰
- **WHEN** 그 토큰으로 `GET /vms`를 부른다
- **THEN** `/teamA`의 VM이 보인다

### Requirement: 없어진 주체·역할·폴더는 권한을 주지 않는다

API는 없는 사용자에게는 빈 유효 권한을, 없어진 역할이나 폴더를 가리키는 grant에는 아무 권한도 주지 않아야 하며, 없는 폴더를 가리키는 객체는 루트에 있는
것으로 셈해야 한다(SHALL).

#### Scenario: 지운 역할

- **GIVEN** 사용자가 사용자 정의 역할로 VM 하나의 `vm.power`를 받았고 그 역할의 기록이 없어졌다
- **WHEN** 그 VM의 유효 권한을 셈한다
- **THEN** 비어 있다

#### Scenario: 없는 폴더를 가리키는 VM

- **GIVEN** 사용자가 `/teamA`의 `operator`만 받았다
- **WHEN** 있지 않은 폴더 id를 가리키는 VM의 유효 권한을 셈한다
- **THEN** 비어 있다. 루트에서 내려오는 권한이 있는 사용자라면 그 권한이 닿는다

### Requirement: 클러스터 권한은 루트에서만 본다

API는 클러스터 전체에 딸린 경로를 열 때 `cluster.read`나 `cluster.admin` 같은 권한을 루트에서 확인하고, 루트에 없으면 폴더나 객체에서 같은 권한을
받았더라도 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 폴더의 operator

- **GIVEN** 전역 역할이 `none`이고 폴더 셋의 `operator`(`cluster.read`가 들어 있다)만 받은 alice
- **WHEN** `cluster.read`를 요구하는 `GET /settings`·`GET /cluster`·`GET /ha-groups`·`GET /metrics/cluster`를 부른다
- **THEN** 모두 403이다

#### Scenario: 관리자의 경로

- **WHEN** 같은 alice가 `cluster.admin`을 요구하는 `GET /users`·`GET /groups`와 루트 `audit.read`로도 열리는 `GET /audit`를 부른다
- **THEN** 모두 403이다

#### Scenario: 루트에서 받은 사용자

- **GIVEN** 전역 역할이 `viewer`인 사용자
- **WHEN** `GET /metrics/cluster`를 부른다
- **THEN** 200이다

#### Scenario: 루트 grant로 받은 cluster.admin

- **GIVEN** 전역 역할이 `none`이고 루트에서 `cluster.admin`이 든 역할을 받은 사용자
- **WHEN** `cluster.admin`을 요구하는 `GET /users`를 부른다
- **THEN** 200이다. 전역 역할이 `admin`인지가 아니라 루트의 유효 권한을 본다

#### Scenario: 대상을 찾기 전에 본다

- **GIVEN** 루트에 `cluster.admin`이 없는 사용자
- **WHEN** 없는 그룹 이름으로 `GET /groups/{key}`를 부른다
- **THEN** 404가 아니라 403이다

#### Scenario: 감사 권한의 적용 범위

- **WHEN** `operator`가 폴더에 `audit.read`가 든 grant만 받고 `GET /audit`을 요청한다
- **THEN** 403이고 루트 `auditor` grant를 더하면 200이다

#### Scenario: 감사 전용 읽기와 기존 관리자 호환

- **WHEN** 전역 `auditor`로 `GET /audit`, `GET /audit/verify`, `GET /users`를 요청한다
- **THEN** 차례로 200, 200, 403이다
- **AND** 루트에서 `cluster.admin`만 주는 사용자 정의 역할도 두 감사 경로를 200으로 읽는다

### Requirement: 계정과 비밀을 담은 종류는 읽기도 cluster.admin이다

API는 종류 단위로 루트를 확인할 때 계정·비밀을 담은 종류는 읽기에도 `cluster.admin`을, 따로 정한 권한이 없는 그 밖의 종류는 읽기에 `cluster.read`와
쓰기·동작에 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 계정과 비밀의 종류

- **GIVEN** 전역 역할이 `operator`나 `viewer`인 사용자
- **WHEN** 사용자, API 토큰, 합류 토큰, CA 요청, 사용자 화면 설정, 인증 영역, 세션, 노드 펜싱, 노드 하드웨어, PDU, 상태 백업, AI 도우미 설정, 알림 대상, grant, 그룹, SCIM 그룹(`scim-group`), 2단계 인증
  종류의 읽기를 루트에서 확인한다
- **THEN** 모두 거절한다. `admin`은 통과한다
- **AND** 자기 토큰을 읽는 `GET /tokens`와 볼 수 있는 grant만 주는 `GET /grants`는 이 확인을 쓰지 않아 200이다

#### Scenario: 그 밖의 종류

- **WHEN** 같은 사용자들이 Ceph 종류의 읽기와 쓰기를 확인받는다
- **THEN** 읽기는 둘 다 통과하고(`cluster.read`) 쓰기는 둘 다 거절된다(`cluster.admin`)

#### Scenario: 따로 정한 권한

- **WHEN** 경보 규칙과 무음, 백업 저장소, 복구 시험을 읽는다
- **THEN** 경보 규칙과 무음은 `alert.read`, 백업 저장소와 복구 시험은 `system.read`를 루트에서 본다

### Requirement: 볼 수 없는 객체는 없는 객체와 같이 404다

API는 경로가 가리키는 객체에서 요청이 요구하는 권한이 없으면, 그 객체를 읽을 수도 없는 주체에게는 없는 객체와 같은 404 `not_found`로, 읽을 수는 있는
주체에게는 403 `forbidden`으로 핸들러보다 먼저 답해야 한다(SHALL).

#### Scenario: 남의 VM

- **GIVEN** `/teamA`의 `operator`만 받은 alice와 `/teamB`의 VM `b1`
- **WHEN** alice가 `GET /vms/b1`, `DELETE /vms/b1`, `GET /vms/b1/snapshots`를 부른다
- **THEN** 모두 404다. 문구는 `vm "b1" not found`로, 없는 VM을 부를 때와 코드와 꼴이 같다

#### Scenario: 볼 수 있으나 권한이 없다

- **GIVEN** 같은 alice가 네트워크 `lan-a`가 든 폴더의 `operator`도 받았다
- **WHEN** `DELETE /networks/lan-a`를 부른다(`network.config`가 든다)
- **THEN** 403 `forbidden`이고 문구는 `permission denied`다

#### Scenario: 대상 객체가 없는 Task

- **GIVEN** 노드 작업처럼 대상 객체가 없는 Task
- **WHEN** 루트에 `cluster.read`가 없는 alice가 `GET /tasks/{key}`로 읽는다
- **THEN** 404다. 이런 Task를 읽을 수 있는지는 `system.read`가 아니라 루트의 `cluster.read`로 본다

### Requirement: 본문이 가리키는 객체도 그 객체의 권한으로 본다

API는 본문이 새로 가리키는 네트워크·보안 그룹·볼륨·ISO·스토리지 풀의 사용 권한을 확인해 해당 객체를 볼 수 없으면 404 `not_found`로, 볼 수 있지만
권한이 부족하면 403 `forbidden`으로 거절하며, 이중화 보조 노드를 새로 지정할 때는 해당 VM의 `vm.migrate`가 없으면 403으로 거절해야 한다(SHALL).

#### Scenario: VM과 공유 폴더의 권한이 다르다

- **GIVEN** 전역 `viewer`인 사용자가 VM 공간에서만 `operator`이고 공유 폴더 `docs`는 다른 공간에 있다
- **WHEN** 새 VM의 `shares`에 `docs`를 넣는다
- **THEN** 403 `forbidden`이다. `docs`가 든 공간에서 `share.use`를 물려받으면 같은 VM 생성은 201이다

#### Scenario: 볼 수 없는 네트워크와 보안 그룹

- **GIVEN** 자기 폴더의 `operator`인 사용자와, 그 사용자가 볼 수 없는 폴더의 네트워크 `lan-b`·보안 그룹 `b-sg`
- **WHEN** 자기 폴더에 VM을 만들며 NIC에 `lan-b`를 적거나 `b-sg`를 건다(둘 다 `network.assign`이 든다)
- **THEN** 둘 다 404다

#### Scenario: 볼 수 없는 풀과 ISO

- **GIVEN** 볼 수 없는 풀 `pool-b`와 그 풀의 ISO `iso-b`
- **WHEN** `POST /vms/a1/migrate`의 `pool`에 `pool-b`를, 새 VM의 CD-ROM에 `iso-b`를 준다
- **THEN** 둘 다 404고 문구는 `storage pool "pool-b" not found`와 `volume "iso-b" not found`다

#### Scenario: 볼 수 있으나 권한이 모자란다

- **GIVEN** 네트워크 `shared`의 `network.assign`은 있고 `network.config`는 없는 사용자
- **WHEN** 자기 폴더에 만드는 라우터의 인터페이스로 `shared`를 잇는다(`network.config`가 든다)
- **THEN** 403이다. 같은 네트워크에 VM의 NIC를 붙이는 것은 `network.assign`이면 된다

#### Scenario: 디스크와 ISO

- **WHEN** VM에 볼륨을 디스크로 붙이거나 ISO를 CD-ROM에 넣는다
- **THEN** 볼륨은 그 주인(붙은 VM, 아니면 풀)의 `storage.allocate`를, ISO는 그 주인의 `system.read`를 본다
- **AND** VM을 고칠 때 이미 붙어 있던 네트워크·보안 그룹·볼륨·ISO는 다시 보지 않는다

#### Scenario: 보조 노드를 새로 지정한다

- **GIVEN** 사용자가 `web`의 `vm.config`와 디스크 풀의 `storage.allocate`를 가졌고 `web`에 이중화가 설정되어 있지 않다
- **WHEN** `PUT /vms/web/ft`의 `secondary_node`에 다른 노드의 id를 준다
- **THEN** `web`에 `vm.migrate`가 없으면 403이고 보조 노드 자동 선택으로 같은 설정을 보내면 이 권한은 필요하지 않다

#### Scenario: 보조 디스크를 둘 풀을 선택한다

- **GIVEN** `web`의 두 디스크가 서로 다른 풀 `p1`·`p2`에 있고 두 풀 모두 공용이 아니다
- **WHEN** 이중화를 켜거나 그 설정을 바꾼다
- **THEN** `pool`을 지정하면 그 풀에서, 생략하면 `p1`과 `p2`에서 각각 `storage.allocate`를 확인한다
- **AND** 공용 풀에는 VM 디스크를 만드는 공간 구성원 예외가 적용된다
- **AND** 같은 이중화 설정을 그대로 다시 보내면 보조 노드 선택과 풀 사용에 대한 추가 권한 검사를 생략한다

### Requirement: 목록은 볼 수 있는 것만 준다

API는 폴더를 따르는 종류와 그 딸린 객체의 리소스 목록을 요청하면 권한이 모자란다고 거절하는 대신, 주체가 읽을 수 있는 항목만 원래 차례대로 담아 200으로 답해야
한다(SHALL).

#### Scenario: 폴더 하나만 맡은 사용자

- **GIVEN** VM `a1`·`a2`는 `/teamA`, `b1`은 `/teamB`, `r1`은 루트에 있고 alice는 `/teamA`의 `operator`만 있다
- **WHEN** alice와 관리자가 `GET /vms`를 부른다
- **THEN** alice에게는 `a1`·`a2`만, 관리자에게는 넷이 다 온다

#### Scenario: 볼 것이 없는 목록

- **WHEN** 노드에 권한이 없는 alice가 `GET /nodes`를 부른다
- **THEN** 200이고 `items`는 빈 배열이다

### Requirement: 규칙이 없는 경로는 막는다

API는 권한 규칙표에 (메서드, 경로)가 없는 요청을 인증을 보기 전에 403 `forbidden`으로 거절하고, `HEAD`는 같은 경로의 `GET` 규칙으로 보아야 한다(SHALL).

#### Scenario: SCIM 전용 경로의 권한 규칙

- **WHEN** `/scim/v2/{realm}/` 아래 사용자·그룹·서비스 정보와 나머지 경로를 합친 여덟 경로 패턴을 호출한다
- **THEN** `Scim` 규칙에서 대상 영역의 토큰을 따로 확인한다. 일반 사용자 세션이나 API 토큰으로는 통과할 수 없다
- **AND** `/realms/{key}/scim`과 토큰 발급·삭제는 `cluster.admin`을 검사하는 관리 경로다

#### Scenario: 표에 없는 경로

- **GIVEN** 라우터에는 있지만 규칙표에 빠진 경로
- **WHEN** 관리자가 그 경로를 부른다
- **THEN** 403이고 서버 로그에 `route without an authorization rule`이 남는다

#### Scenario: HEAD

- **WHEN** `HEAD /vms`의 규칙을 찾는다
- **THEN** `GET /vms`와 같은 목록 규칙이다

### Requirement: 폴더에만 권한이 있으면 만들 때 폴더를 주어야 한다

API는 폴더에 드는 객체(VM·네트워크·스토리지 풀·보안 그룹·라우터·유동 IP·부하 분산기)를 폴더 없이 만드는 요청을, 루트에는 만들 권한이 없고 다른 곳에는
있으면 400 `folder_required`로, 어디에도 없으면 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 폴더를 빠뜨렸다

- **GIVEN** `/teamA`의 `operator`만 받은 alice
- **WHEN** `spec.folder` 없이 `POST /vms`를 부른다
- **THEN** 400 `folder_required`다. 문구는 `give a folder: you may not create a vm at the root`다

#### Scenario: 어디에도 권한이 없다

- **GIVEN** 전역 역할이 `viewer`이고 grant가 없는 사용자
- **WHEN** 폴더 없이 `POST /vms`를 부른다
- **THEN** 403이다

### Requirement: 만들 폴더의 권한은 그 안에 내려가는 것으로 본다

API는 새 객체를 둘 폴더의 권한을 그 폴더 안의 객체가 받는 권한으로 보고, 모자라면 그 폴더나 그 안을 읽을 수 있는 주체에게는 403 `forbidden`으로, 읽을 수
없는 주체에게는 없는 폴더와 같은 404 `not_found`로 답해야 한다(SHALL).

#### Scenario: 볼 수 없는 폴더

- **GIVEN** `/teamA`의 `operator`만 받은 alice
- **WHEN** `spec.folder`에 `/teamB`의 id를 주고 `POST /vms`를 부른다
- **THEN** 404다. 자기 폴더를 주면 201이다

#### Scenario: 볼 수 있으나 만들 수 없는 폴더

- **GIVEN** 공간 `team-a`의 `operator`인 carol
- **WHEN** 그 공간에 `POST /security-groups`를 부른다(`network.config`가 든다)
- **THEN** 403이다

#### Scenario: 폴더 자체에만 받은 권한

- **GIVEN** 사용자가 폴더에서 `propagate` 거짓으로 `operator`를 받았다
- **WHEN** 그 폴더를 주고 VM을 만든다
- **THEN** 403이다(폴더는 볼 수 있지만 `vm.create`가 그 안으로 내려가지 않는다)

### Requirement: 공간 구성원은 공용 자원을 grant 없이 쓴다

API는 공간 구성원에게 어느 폴더에도 들지 않은 네트워크와 보안 그룹의 `system.read`·`network.assign`, 스토리지 풀의 `system.read`, 템플릿의
`system.read`·`vm.clone`을 받은 grant에 더해 주어야 한다(SHALL).

#### Scenario: 공용 자원 보기

- **GIVEN** 루트에 네트워크 `shared-lan`, 풀 `shared-pool`, 템플릿 `tpl`, 템플릿이 아닌 VM `admin-vm`이 있고, alice는 공간 하나의 `operator`만 있다
- **WHEN** alice가 `GET /networks`·`GET /storage-pools`·`GET /vms`를 부른다
- **THEN** `shared-lan`, `shared-pool`, `tpl`만 온다
- **AND** `GET /vms/admin-vm`은 404다

#### Scenario: 쓰되 바꾸지는 못한다

- **WHEN** alice가 자기 공간에 `shared-lan`에 붙는 NIC가 든 VM을 만들고, 이어 `DELETE /networks/shared-lan`과 `DELETE /vms/tpl`을 부른다
- **THEN** 만들기는 201이다
- **AND** 지우기는 둘 다 403이다

#### Scenario: 구성원이 아니다

- **GIVEN** 전역 역할이 `none`이고 grant가 없는 bob
- **WHEN** 같은 목록을 부른다
- **THEN** 모두 비어 있다

#### Scenario: 공용이 아닌 종류

- **GIVEN** 어느 폴더에도 들지 않은 노드, 노드 그룹, 라우터, 유동 IP, 부하 분산기, 네트워크 옮기기
- **WHEN** 공간 구성원 alice가 거기서 가진 유효 권한을 셈한다
- **THEN** 모두 비어 있다(공용 자원이 아니라 루트에 있는 객체다)

### Requirement: 구성원은 아래로 내려가는 폴더 grant로 정한다

API는 사용자나 그 사용자가 든 그룹에 권한이 하나라도 든 역할의, `propagate`가 참인 폴더 grant가 하나라도 있을 때만 그 사용자를 공간 구성원으로 보아야
한다(SHALL).

#### Scenario: 그룹으로 받은 grant

- **GIVEN** alice가 든 그룹이 폴더 하나의 `viewer`를 `propagate` 참으로 받았다
- **WHEN** 공용 네트워크에서 alice의 유효 권한을 셈한다
- **THEN** `network.assign`이 있다

#### Scenario: 객체 grant만 있다

- **GIVEN** alice가 VM 하나의 `operator`만 받았다
- **WHEN** 같은 권한을 셈한다
- **THEN** 비어 있다

#### Scenario: 폴더 자체에만 건 grant

- **GIVEN** alice의 폴더 grant가 `propagate` 거짓 하나뿐이다
- **WHEN** 같은 권한을 셈한다
- **THEN** 비어 있다

### Requirement: 구성원은 공용 풀에 VM 디스크를 두되 볼륨을 따로 만들지 못한다

API는 공용 스토리지 풀에 새 디스크를 둘 때 VM에 붙는 디스크이면 공간 구성원에게 허락하고, 따로 두는 볼륨이면 그 풀의 `storage.allocate`를 요구해야
한다(SHALL).

#### Scenario: 템플릿에서 배포

- **GIVEN** 공간 구성원 alice와 공용 풀 `shared-pool`
- **WHEN** 공용 템플릿을 `pool` `shared-pool`로 자기 공간에 복제한다
- **THEN** 202다

#### Scenario: 따로 두는 볼륨

- **WHEN** 같은 alice가 `spec.pool`이 `shared-pool`인 `POST /volumes`를 부른다
- **THEN** 403이다

### Requirement: 권한의 변경은 다음 요청부터 반영된다

노드는 폴더·grant·사용자 정의 역할·그룹·사용자의 변경이 자기에게 적용되면, 사용자를 다시 로그인시키지 않고 바로 다음 권한 확인부터 바뀐 상태로 셈해야
한다(SHALL).

#### Scenario: SCIM 사용자를 끈 뒤

- **WHEN** 비활성화 변경을 해당 노드가 적용하고 권한 인덱스를 다시 만든다
- **THEN** 활성 사용자만 불러오고 빠진 주체를 다시 조회할 때도 비활성 사용자의 권한을 복구하지 않는다
- **AND** 다른 노드에도 변경이 적용되면 세션과 API 토큰으로 다시 접근할 수 없다

#### Scenario: grant를 주고 뺀다

- **GIVEN** 전역 역할이 `none`인 alice와 폴더 `a`의 VM `web`
- **WHEN** 폴더 `a`의 `viewer`를 주고, 확인한 뒤 그 grant를 뺀다
- **THEN** 준 뒤의 확인에서 `web`을 읽을 수 있고, 뺀 뒤의 확인에서 폴더 `a`는 404다

#### Scenario: 전역 역할을 바꾼다

- **WHEN** alice의 전역 역할을 `none`에서 `viewer`로 바꾼다
- **THEN** 다음 확인부터 루트의 `cluster.read`와 모든 VM의 읽기가 통과한다

### Requirement: 객체의 폴더는 확인할 때 읽는다

API는 권한을 확인할 때마다 객체가 지금 든 폴더를 읽어, 객체를 옮기면 grant를 바꾸지 않아도 옮긴 폴더의 권한으로 판단해야 한다(SHALL).

#### Scenario: 다른 폴더로 옮긴 VM

- **GIVEN** alice가 `/teamA`의 `operator`이고 그 폴더에 VM `a1`·`a2`가 있다
- **WHEN** 관리자가 `a1`을 `/teamB`로 옮긴다
- **THEN** alice의 `GET /vms`에는 `a2`만 남는다

### Requirement: 권한 플러그인은 루트 확인만 정한다

API는 내장 규칙 대신 권한 플러그인을 쓰면 핸들러가 `authorize`로 묻는 종류 단위 루트 확인의 답을 플러그인에게 맡기되 토큰 요청에는 내장 규칙의 루트 권한도
함께 요구하고, 폴더를 따르는 객체는 그대로 역할과 grant로 확인해야 한다(SHALL).

#### Scenario: 모두 거절하는 플러그인

- **GIVEN** 어떤 확인이든 거절하는 플러그인
- **WHEN** 관리자가 `GET /metrics/cluster`를 부른다
- **THEN** 403이다. 로그인하지 않은 요청은 그대로 401이다

#### Scenario: 객체의 확인

- **WHEN** 같은 플러그인을 쓰는 동안 관리자가 VM 하나를 `GET /vms/{key}`로 읽는다
- **THEN** 플러그인에게 묻지 않고 관리자의 유효 권한으로 200이다

#### Scenario: 플러그인이 역할보다 넓게 허락한다

- **GIVEN** 어떤 확인이든 허락하는 플러그인과 전역 역할이 `viewer`인 사용자
- **WHEN** `authorize`로 `cluster.admin`을 묻는 동작을 세션으로, 이어 그 사용자의 범위 없는 토큰으로 부른다
- **THEN** 세션은 권한 확인을 지나고 토큰은 403이다

### Requirement: 내 권한을 대상별로 나눠 준다

API는 `GET /permissions/mine`에 루트에서 내려가는 모든 권한이 있고 범위 토큰이 아닌 주체이면 `all`을 참으로, 그 밖에는 요청한 주체의 유효 권한을
`root`·`root_contents`·`folders`·`contents`·`objects`로 나누고 공간 구성원이 공용 자원에서 더 가지는 권한을 `shared`로 답해야 한다(SHALL).

#### Scenario: 폴더만 맡은 사용자

- **GIVEN** 전역 역할이 `none`이고 `/teamA`의 `operator`인 alice
- **WHEN** `GET /permissions/mine`을 부른다
- **THEN** `all`은 거짓, `root`는 빈 배열이고 `contents`의 `/teamA` id에 `vm.power`가 있다

#### Scenario: 관리자

- **WHEN** 전역 역할이 `admin`인 사용자가 부른다
- **THEN** `all`이 참이다

#### Scenario: 칸의 뜻

- **WHEN** 폴더와 객체에 권한을 받은 사용자가 부른다
- **THEN** `folders`는 폴더 자체의, `contents`는 그 폴더 안 객체의, `root_contents`는 루트에 있는 객체의 권한이고 권한이 없는 폴더는 빠진다
- **AND** `objects`에는 직접 받은 객체마다 `kind`·`id`·`privileges`가 있다
- **AND** 범위 토큰이 아니면 객체의 유효 권한은 그 객체의 자리(`contents`나 `root_contents`)와 `objects`를, 공용 자원이면 `shared`까지 합친 것이다

#### Scenario: 범위 토큰의 폴더 칸

- **GIVEN** `/teamA`의 `operator`인 alice가 만든, `/teamA`의 `vm.power`만 범위로 둔 토큰
- **WHEN** 그 토큰으로 부른다
- **THEN** `contents`의 `/teamA` id는 `["system.read", "vm.power"]`다
- **AND** 주인이 `admin`이어도 범위 토큰이면 `all`은 거짓이다

#### Scenario: 공간 구성원

- **GIVEN** 공간 구성원과, grant가 없는 사용자
- **WHEN** 각각 부른다
- **THEN** 구성원의 `shared`는 `network`와 `security-group`이 `["system.read", "network.assign"]`, `storage-pool`이 `["system.read"]`, `template`이
  `["system.read", "vm.clone"]`이다
- **AND** grant가 없는 사용자의 답에는 `shared`가 없다

### Requirement: 남의 유효 권한은 권한을 줄 수 있는 사람만 본다

API는 `GET /permissions/effective`의 `user`가 요청한 사람이 아니면 `object`에서 `permission.modify`를 요구하고, 볼 수 있는 대상에 그 권한이 없으면 사용자가
있는지 찾기 전에 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 자기 것

- **GIVEN** `/teamA`를 볼 수 있고 `permission.modify`는 없는 alice
- **WHEN** `user` 없이, 또는 자기 이름이나 id로 `/teamA`의 유효 권한을 묻는다
- **THEN** 200이다

#### Scenario: 있는 사용자와 없는 사용자

- **WHEN** 같은 alice가 `user=admin`과 `user=nobody-here`로 묻는다
- **THEN** 둘 다 403이다

#### Scenario: 권한이 있는 사람이 없는 사용자를 묻는다

- **WHEN** 관리자가 `user=nobody-here`로 묻는다
- **THEN** 404 `not_found`다

#### Scenario: 폴더 안을 물어도 폴더 자체의 권한이다

- **WHEN** alice가 `user=bob`과 `scope=contents`로 묻는다
- **THEN** 폴더 자체의 `permission.modify`를 보아 403이다

### Requirement: 유효 권한은 권한마다 근거를 준다

API는 `GET /permissions/effective`의 `sources`에 `privileges`의 권한마다 그것을 주는 근거를 `grant`(그 id)·`global_role`(역할)·`shared`(공용 자원)로 담고,
대상에 닿는 그 사용자와 그룹의 grant를 `grants`에, 그 주체의 이름을 `principals`에 담아야 한다(SHALL).

#### Scenario: grant와 전역 역할

- **GIVEN** 폴더의 `operator`를 받은 alice와 전역 역할이 `viewer`인 bob
- **WHEN** 관리자가 그 폴더 안의 권한을 사용자마다 묻는다
- **THEN** alice의 `sources["vm.power"]`는 `[{"type": "grant", "id": <grant id>}]`다
- **AND** bob의 `sources["system.read"]`는 `[{"type": "global_role", "role": "viewer"}]`다

#### Scenario: 근거가 둘이다

- **GIVEN** alice가 같은 폴더에서 `propagate` 거짓인 `viewer`와 참인 `operator`를 받았다
- **WHEN** 폴더 자체의 권한을 묻는다
- **THEN** `sources["system.read"]`에 두 grant가 다 있다

#### Scenario: 공용 자원

- **WHEN** 공간 구성원이 `object=network/shared-lan`으로 자기 권한을 묻는다
- **THEN** `sources["network.assign"]`은 `[{"type": "shared"}]`다

#### Scenario: 범위 토큰

- **GIVEN** 주인의 권한보다 좁은 범위의 토큰
- **WHEN** 그 토큰으로 자기 권한을 묻는다
- **THEN** 범위가 뺀 권한은 `privileges`에도 `sources`에도 없다
- **AND** `grants`와 `principals`는 줄지 않고 주인에게 닿는 것이 그대로 온다

### Requirement: 폴더 안의 권한은 scope=contents로 묻는다

API는 `GET /permissions/effective`의 `object`가 폴더나 루트이면 `scope`를 주지 않거나 `self`일 때 그 자체의 권한을, `contents`일 때 그 안에 든 자원의 권한을
셈하고, 객체이면 `scope`를 쓰지 않아야 한다(SHALL).

#### Scenario: 폴더 자체에만 닿는 grant

- **GIVEN** alice가 폴더에서 `propagate` 거짓인 `viewer`만 받았다
- **WHEN** 관리자가 `scope` 없이 묻고, 이어 `scope=contents`로 묻는다
- **THEN** 앞의 답에는 `system.read`가 있다
- **AND** 뒤의 답은 `privileges`가 `[]`, `sources`가 `{}`, `grants`가 `[]`다

### Requirement: 대상에 닿는 사람은 권한을 줄 수 있는 사람만 본다

API는 `GET /permissions/who`에 `object`의 `permission.modify`를 요구해 대상에 닿는 grant와 그 주체의 이름을 답하고, 전역 역할이 `none`이 아닌 사용자를 담는
`users`는 루트에 `cluster.admin`이 있는 요청자에게만 채워야 한다(SHALL).

#### Scenario: 위임자

- **GIVEN** `/teamA`의 `permission.modify`를 받았고 루트 권한은 없는 alice
- **WHEN** `object=folder/<teamA>`로 부른다
- **THEN** 200이고 `users`는 빈 배열이다

#### Scenario: 관리자

- **WHEN** 관리자가 같은 대상을 부른다
- **THEN** `users`에 `admin`이 `id`·`name`·`role`로 있다

#### Scenario: 권한이 없다

- **WHEN** 대상을 볼 수 있으나 `permission.modify`가 없는 사용자가 부른다
- **THEN** 403이다. 대상을 볼 수 없으면 404다

#### Scenario: 위에서 내려온 grant

- **GIVEN** VM `a1`이 든 폴더 `/teamA`에 `propagate` 참인 grant가 있고, alice는 `a1`에서 `permission.modify`를 받았다
- **WHEN** alice가 `object=vm/a1`로 부른다
- **THEN** `a1`에 직접 건 grant와 `/teamA`·루트에서 내려온 grant가 `grants`에, 그 주체의 이름이 `principals`에 있다

### Requirement: 대상은 정해진 꼴로 준다

API는 `GET /permissions/effective`와 `GET /permissions/who`의 `object`를 `root`나 `<종류>/<이름이나 id>`로만 받아, 모르는 꼴과 종류와 질의 칸은 400
`invalid_request`로, 없거나 볼 수 없는 폴더와 객체는 404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 받는 종류

- **WHEN** 종류로 `folder`, `vm`, `network`, `storage-pool`, `router`, `floating-ip`, `load-balancer`, `network-migration`, `tls-certificate`, `node`, `node-group`, `security-group`, `shared-folder`, `s3-bucket`를 준다
- **THEN** 그 객체를 찾아 답한다

#### Scenario: 모르는 종류

- **WHEN** `object=volume/data`나 `object=web`을 준다
- **THEN** 400이고 문구는 `bad object`로 시작한다

#### Scenario: 볼 수 없는 대상

- **WHEN** alice가 볼 수 없는 폴더의 VM을 `object=vm/b1`로 준다
- **THEN** 404고 문구는 없는 VM을 줄 때와 꼴이 같다

#### Scenario: 루트

- **GIVEN** 루트에 아무 권한이 없는 alice
- **WHEN** `object=root`로 자기 유효 권한을 묻고, 이어 같은 대상으로 `GET /permissions/who`를 부른다
- **THEN** 앞의 것은 200이고 `privileges`가 빈 배열이다(루트는 볼 수 있는지 보지 않는다)
- **AND** 뒤의 것은 `permission.modify` 확인에서 404다

### Requirement: CLI가 내 권한을 표로 보인다

CLI는 `perm mine`에서 모든 권한이 있는 사용자에게는 한 줄로, 그 밖에는 대상마다 자체의 권한과 그 안의 권한을 나란히 보여야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 `orbivisorctl perm mine`을 부른다
- **THEN** `all privileges everywhere (admin)` 한 줄이다

#### Scenario: 폴더 사용자

- **WHEN** 폴더와 객체에 권한을 받은 사용자가 부른다
- **THEN** 열은 `TARGET`, `ON IT`, `ON ITS CONTENTS`이고 첫 줄은 `root`다. 폴더는 `workspace:/teamA`처럼 종류와 경로로, 객체는 `vm/<id>`로 보인다
- **AND** 권한이 없는 칸은 `-`다

### Requirement: CLI가 유효 권한과 근거를 보인다

CLI는 `perm effective`(별칭 `perm check`)에서 `/teamA`·`vm/web` 같은 대상 인자를 서버의 `object` 꼴로 바꿔 묻고, 사용자·전역 역할·대상·권한을 한 줄로 보인 뒤
닿는 grant가 있으면 그 표를, `--sources`를 주면 그 대신 권한마다 근거의 표를 보여야 한다(SHALL).

#### Scenario: 사용자로 확인

- **WHEN** `orbivisorctl perm check /teamA/prod --user alice`를 부른다
- **THEN** 요청은 `object=folder/<id>&user=alice`이고 첫 줄은 `alice (role none) on /teamA/prod: system.read,vm.power` 꼴이다

#### Scenario: 폴더 안 자원의 근거

- **WHEN** 같은 명령에 `--sources --contents`를 준다
- **THEN** 요청에 `scope=contents`가 붙고, 표 `PRIVILEGE`·`FROM`에 `system.read  global role viewer`처럼 근거가 보인다

#### Scenario: 대상 인자의 꼴

- **WHEN** 대상으로 `/`, `network:/lan`, `pool/fast`, `volume/data`를 차례로 준다
- **THEN** 앞의 셋은 `object=root`, 네트워크 트리에서 찾은 폴더의 `object=folder/<id>`, `object=storage-pool/fast`로 묻는다(`lb/`와 `fip/`도 줄임이다)
- **AND** 모르는 종류인 마지막은 서버에 묻지 않고 `unknown kind` 오류로 끝난다

### Requirement: CLI가 대상에 닿는 grant와 사용자를 보인다

CLI는 `perm who`에서 대상에 닿는 grant의 표와, 서버가 준 전역 역할 사용자의 표를 차례로 보여야 한다(SHALL).

#### Scenario: 그룹으로 닿는 사용자

- **GIVEN** alice(전역 역할 `none`)는 그룹 `team-a`로만 `/teamA`의 `operator`를 가진다
- **WHEN** 관리자가 `orbivisorctl perm who vm/a1`을 부른다
- **THEN** grant 표에 `group:team-a`가, 사용자 표에 `admin`이 있다
- **AND** `alice`는 어느 표에도 없다

### Requirement: 웹은 내 권한 응답으로 객체마다 할 수 있는 것을 셈한다

웹은 화면의 동작을 보일지 정할 때 `GET /permissions/mine`의 답에서 객체의 권한을 그 폴더의 `contents`(폴더가 없거나 답에 없으면 `root_contents`)와
`objects`의 그 객체를 합쳐 셈하고, 폴더 없는 네트워크·보안 그룹·스토리지 풀에는 `shared`를 더하며, 답이 없으면 전역 역할의 권한으로 셈해야 한다(SHALL).

#### Scenario: 폴더와 객체의 권한

- **GIVEN** `contents`의 폴더 A에 `vm.power`가, `objects`의 VM 하나에 `vm.console`이 있고 `root_contents`는 비어 있다
- **WHEN** 그 VM의 권한을 셈한다
- **THEN** VM이 A에 있으면 `vm.power`가 있고 루트에 있으면 없다. `vm.console`은 어디에 있든 있다

#### Scenario: 답에 없는 폴더

- **GIVEN** `root_contents`에 `vm.power`가 있고, 권한을 읽은 뒤 폴더 B가 생겼다
- **WHEN** B에 든 VM의 권한을 셈한다
- **THEN** `vm.power`가 있다

#### Scenario: 공용 네트워크

- **GIVEN** `shared`의 `network`가 `["system.read", "network.assign"]`이다
- **WHEN** 네트워크의 `network.assign`을 셈한다
- **THEN** 폴더가 없는 네트워크에는 있고, 폴더 B의 네트워크와 새로 만들 네트워크에는 없다

#### Scenario: 답을 받기 전

- **WHEN** 답을 아직 받지 못했거나 읽지 못했다
- **THEN** 전역 역할이 `operator`이면 어느 VM에서나 `vm.power`가 있는 것으로, `none`이면 아무 권한도 없는 것으로 셈한다

#### Scenario: 웹의 내장 감사자

- **WHEN** 내 권한 응답을 아직 받지 못한 상태에서 전역 역할이 `auditor`다
- **THEN** 웹은 `viewer`의 세 권한과 `audit.read`를 적용한다. `operator`만으로는 `audit.read`가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 유효 권한은 전역 역할과 grant의 합집합이다 | `crates/orbivisor-types/src/authz_eval.rs::effective` `crates/orbivisor-api/src/authz/index.rs::build` `crates/orbivisor-api/src/authz/index.rs::get` `crates/orbivisor-api/src/authz/owners.rs::task` `crates/orbivisor-api/src/permissions.rs` | `crates/orbivisor-types/src/authz_eval.rs::global_role_is_a_root_grant` `crates/orbivisor-types/src/authz_eval.rs::group_grants_reach_members_and_external_users` `crates/orbivisor-api/src/authz/tests.rs::adding_a_grant_never_removes_privileges` `crates/orbivisor-api/src/authz/tests.rs::index_matches_reference` `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| 폴더 grant는 하위 폴더와 그 안의 객체로 내려간다 | `crates/orbivisor-types/src/authz_eval.rs::reaches` `crates/orbivisor-types/src/authz_eval.rs::ancestors` `crates/orbivisor-api/src/authz/index.rs::resolve` `crates/orbivisor-api/src/authz/owners.rs::task` `crates/orbivisor-api/src/authz/owners.rs::stored` | `crates/orbivisor-types/src/authz_eval.rs::folder_grants_propagate_down_only` `crates/orbivisor-api/src/authz/tests.rs::permission_matrix` | 시험 |
| 내려가지 않는 grant는 대상 자체에만 닿는다 | `crates/orbivisor-types/src/authz_eval.rs::reaches` `crates/orbivisor-api/src/prometheus.rs::get_prometheus` | `crates/orbivisor-types/src/authz_eval.rs::non_propagating_grants_touch_only_their_target` `crates/orbivisor-api/src/authz/tests.rs::a_non_propagating_grant_stays_on_its_folder` `crates/orbivisor-api/tests/permissions.rs::permission_views_do_not_leak` | 시험 |
| 객체 grant는 그 객체 하나에만 닿는다 | `crates/orbivisor-types/src/authz_eval.rs::reaches` `crates/orbivisor-api/src/authz/index.rs::add` | `crates/orbivisor-types/src/authz_eval.rs::object_grants_and_custom_roles` | 시험 |
| 권한이 하나라도 있으면 그 대상을 볼 수 있다 | `crates/orbivisor-types/src/authz.rs::with_implied` | `crates/orbivisor-types/src/authz_eval.rs::object_grants_and_custom_roles` `crates/orbivisor-api/tests/permissions.rs::my_permissions_and_scoped_tokens` | 시험 |
| 없어진 주체·역할·폴더는 권한을 주지 않는다 | `crates/orbivisor-types/src/authz_eval.rs::role_privileges` `crates/orbivisor-types/src/authz_eval.rs::ancestors` `crates/orbivisor-api/src/authz/mod.rs::load` | `crates/orbivisor-types/src/authz_eval.rs::object_grants_and_custom_roles` `crates/orbivisor-types/src/authz_eval.rs::folder_grants_propagate_down_only` `crates/orbivisor-types/src/authz_eval.rs::global_role_is_a_root_grant` | 시험 |
| 클러스터 권한은 루트에서만 본다 | `crates/orbivisor-api/src/authz/mod.rs::require_root` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/mod.rs::holds` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/src/authz/tests.rs::permission_matrix` `crates/orbivisor-api/tests/permissions.rs::auditor_reads_audit_but_not_accounts_or_grants_and_changes_nothing` `crates/orbivisor-api/tests/permissions.rs::audit_read_works_by_root_grant_only` `crates/orbivisor-api/tests/permissions.rs::a_custom_cluster_admin_role_still_reads_the_audit_log` `crates/orbivisor-api/src/authz_routes.rs::auditor_differs_from_viewer_only_on_the_audit_routes` | 시험 |
| 계정과 비밀을 담은 종류는 읽기도 cluster.admin이다 | `crates/orbivisor-types/src/authz.rs::is_account_kind` `crates/orbivisor-types/src/authz.rs::kind_privilege` `crates/orbivisor-api/src/auth.rs::authorize` | `crates/orbivisor-api/src/auth.rs::builtin_privileges_match_role_authorizer` | 시험 |
| 볼 수 없는 객체는 없는 객체와 같이 404다 | `crates/orbivisor-api/src/authz/mod.rs::require` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz_routes.rs::resolve` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/src/authz/tests.rs::the_evaluator_follows_commits` | 시험 |
| 본문이 가리키는 객체도 그 객체의 권한으로 본다 | `crates/orbivisor-api/src/authz/mod.rs::require_networks_with` `crates/orbivisor-api/src/authz/mod.rs::require_security_groups` `crates/orbivisor-api/src/authz/mod.rs::require_volumes` `crates/orbivisor-api/src/authz/mod.rs::require_isos` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/ft_api.rs::check_use_of` `crates/orbivisor-api/src/ft_api.rs::enable_ft` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` `crates/orbivisor-api/src/shares.rs::check_vm` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/permissions.rs::migrate_pools_isos_and_clone_folders_are_checked` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` `crates/orbivisor-api/tests/sdn_routing.rs::review1_router_interfaces_and_chosen_addresses` `crates/orbivisor-api/tests/ft_api.rs::ft_needs_the_right_to_the_other_node` `crates/orbivisor-api/tests/shares.rs::attaching_needs_share_use` | 시험 |
| 목록은 볼 수 있는 것만 준다 | `crates/orbivisor-api/src/authz/mod.rs::filter` `crates/orbivisor-api/src/authz/mod.rs::filter_by` | `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| 규칙이 없는 경로는 막는다 | `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/authz_routes.rs::rule` `crates/orbivisor-api/src/authz_routes.rs::scim_caller` | — | 코드 |
| 폴더에만 권한이 있으면 만들 때 폴더를 주어야 한다 | `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/authz/index.rs::anywhere` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/vms.rs::operators_manage_vms_and_viewers_only_read` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` | 시험 |
| 만들 폴더의 권한은 그 안에 내려가는 것으로 본다 | `crates/orbivisor-api/src/authz/mod.rs::require_in_folder` | `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` | 시험 |
| 공간 구성원은 공용 자원을 grant 없이 쓴다 | `crates/orbivisor-types/src/authz_eval.rs::shared_privileges` `crates/orbivisor-types/src/authz_eval.rs::object_target` `crates/orbivisor-api/src/authz/index.rs::get` | `crates/orbivisor-types/src/authz_eval.rs::space_members_use_shared_resources` `crates/orbivisor-types/src/authz_eval.rs::object_target_picks_shared_only_at_the_root` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` `crates/orbivisor-api/tests/shared_resources.rs::security_groups_live_in_workspaces_and_root_ones_are_shared` | 시험 |
| 구성원은 아래로 내려가는 폴더 grant로 정한다 | `crates/orbivisor-types/src/authz_eval.rs::is_member` | `crates/orbivisor-types/src/authz_eval.rs::space_members_use_shared_resources` | 시험 |
| 구성원은 공용 풀에 VM 디스크를 두되 볼륨을 따로 만들지 못한다 | `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` `crates/orbivisor-api/src/authz/mod.rs::require_pool` | `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` | 시험 |
| 권한의 변경은 다음 요청부터 반영된다 | `crates/orbivisor-api/src/authz/mod.rs::bumps` `crates/orbivisor-api/src/authz/mod.rs::generation` `crates/orbivisor-api/src/authz/mod.rs::index` `crates/orbivisor-api/src/authz/mod.rs::load` | `crates/orbivisor-api/src/authz/tests.rs::the_evaluator_follows_commits` `crates/orbivisor-api/tests/scim.rs::turning_a_user_off_reaches_sessions_tokens_and_permissions` `crates/orbivisor-api/tests/two_nodes.rs::turning_a_scim_user_off_on_one_node_ends_access_on_the_other` | 시험 |
| 객체의 폴더는 확인할 때 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::resolve` `crates/orbivisor-api/src/authz/mod.rs::authz_target` | `crates/orbivisor-api/src/authz/tests.rs::the_evaluator_follows_commits` `crates/orbivisor-api/tests/permissions.rs::moving_members_needs_both_sides_and_changes_the_view` | 시험 |
| 권한 플러그인은 루트 확인만 정한다 | `crates/orbivisor-api/src/auth.rs::Authorizer` `crates/orbivisor-api/src/auth.rs::authorize` `crates/orbivisor-api/src/authz_routes.rs::check` | — | 코드 |
| 내 권한을 대상별로 나눠 준다 | `crates/orbivisor-api/src/permissions.rs::my_permissions` `crates/orbivisor-api/src/authz/index.rs::layers` | `crates/orbivisor-api/tests/permissions.rs::my_permissions_and_scoped_tokens` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` | 시험 |
| 남의 유효 권한은 권한을 줄 수 있는 사람만 본다 | `crates/orbivisor-api/src/permissions.rs::effective_permissions` | `crates/orbivisor-api/tests/permissions.rs::permission_views_do_not_leak` `crates/orbivisor-api/tests/previews.rs::effective_shows_scope_and_sources` | 시험 |
| 유효 권한은 권한마다 근거를 준다 | `crates/orbivisor-api/src/permissions.rs::effective_permissions` `crates/orbivisor-api/src/permissions.rs::grant_principals` `crates/orbivisor-types/src/authz_eval.rs::sources` | `crates/orbivisor-api/tests/previews.rs::effective_shows_scope_and_sources` `crates/orbivisor-api/src/authz/tests.rs::sources_add_up_to_the_reference` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` | 시험 |
| 폴더 안의 권한은 scope=contents로 묻는다 | `crates/orbivisor-api/src/permissions.rs::EffectiveScope` `crates/orbivisor-api/src/permissions.rs::contents_of` | `crates/orbivisor-api/tests/previews.rs::effective_shows_scope_and_sources` | 시험 |
| 대상에 닿는 사람은 권한을 줄 수 있는 사람만 본다 | `crates/orbivisor-api/src/permissions.rs::who_permissions` | — | 코드 |
| 대상은 정해진 꼴로 준다 | `crates/orbivisor-api/src/permissions.rs::object_target` `crates/orbivisor-api/src/permissions.rs::EffectiveQuery` `crates/orbivisor-api/src/permissions.rs::WhoQuery` | — | 코드 |
| CLI가 내 권한을 표로 보인다 | `crates/orbivisorctl/src/access.rs::perm` `crates/orbivisorctl/src/access.rs::privilege_list` | — | 코드 |
| CLI가 유효 권한과 근거를 보인다 | `crates/orbivisorctl/src/access.rs::perm` `crates/orbivisorctl/src/access.rs::permission_object` `crates/orbivisorctl/src/access.rs::object_arg` | `crates/orbivisorctl/src/access.rs::grants_resolve_names` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| CLI가 대상에 닿는 grant와 사용자를 보인다 | `crates/orbivisorctl/src/access.rs::perm` | `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 웹은 내 권한 응답으로 객체마다 할 수 있는 것을 셈한다 | `web/src/auth/permissions.ts::Permissions` `web/src/auth/usePermissions.ts::usePermissions` `web/src/auth/permissions.ts::builtinPrivileges` | `web/src/auth/permissions62.test.ts` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 버킷의 폴더 상속과 작업 권한을 대조했다. 삭제 뒤 대상 판정은 코드 근거다.

- **369fe894 대조** — `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm`은 새 SCIM 사례에 한정된 시험이다. 전용 토큰의 영역 범위와 두 노드의 사용자 비활성화 전파를 구분한다. 요청 종료와 모든 노드의 변경 적용이 같은 순간이라고 가정하지 않는다.

- **계보**:
  - 계획 151이 루트 `audit.read` 검사와 `cluster.admin` 호환을 더했다. 계획 161·171은 화면 설정과 CA 요청을 계정 종류로 분류했고 계획 175는 `vm.container`를 추가했다.
  - 계획 62(설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` §6.1, §7, §8, §18): 합집합 셈, 노드마다의 색인, 경로 규칙표, 404와 403,
    `GET /permissions/*`와 CLI `perm`을 만들었다.
  - 계획 83(설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md` §6.3, §8): 응답에 `sources`·`principals`, 질의에 `scope`, CLI에 `--sources`·`--contents`를 더했다.
  - 계획 101: 노드와 노드 그룹도 폴더를 따르게 해 대상의 종류를 늘렸다. 설계 `docs/superpowers/specs/2026-12-12-node-folders-design.md`는 보기 권한(`system.read`)과 목록 거르기를 적은
    줄만 찾아 읽었다.
  - 계획 102(설계 `docs/superpowers/specs/2026-12-13-space-simplify-design.md` §4.1): 공용 자원과 공간 구성원, 근거 `shared`, `GET /permissions/mine`의 `shared`를 더했다.
- **문서와 코드의 차이**:
  - 설계(계획 83) §8 — `scope`의 기본은 `contents`다 — 기본은 `self`다(`crates/orbivisor-api/src/permissions.rs::EffectiveScope`).
  - 설계(계획 62) §7과 `crates/orbivisor-api/src/authz/mod.rs`의 머리 주석 — 토큰의 커밋도 권한의 세대를 올린다 — 올리지 않는다(`crates/orbivisor-api/src/authz/mod.rs::bumps`,
    대장 `Q-20`).
  - `docs/guide/folders.md#api`의 표 — `GET /permissions/mine`의 칸 여섯과 `sources`의 두 종류만 적는다 — `mine`에는 `shared`도, 근거에는 `shared`도 있다(같은 문서의 공용
    자원 절은 둘 다 적는다).
  - `docs/guide/folders.md#위임과-상승-막기` — 남의 유효 권한은 `permission.modify`가 없으면 사용자가 있든 없든 403이다 — 대상을 볼 수 없으면 404다.
  - `crates/orbivisor-api/src/permissions.rs::EffectiveQuery`·`WhoQuery`의 API 설명과 CLI `perm effective`의 도움말 — 대상은 루트·폴더·VM·네트워크·스토리지 풀이다 — 서버는
    루트를 빼고 폴더와 객체 13종류를 받는다.
  - `docs/guide/folders.md#404와-403-거르는-곳` — 이름이나 id로 남의 객체가 있는지 알 수 없다 — 경로에서는 맞지만, 본문에 적은 이름은 볼 수 없으면 404, 없으면 400이라 갈린다
    (`crates/orbivisor-api/src/authz/mod.rs::require_networks_with`, 남은 의문).
  - `docs/guide/folders.md#공용-자원` — `GET /permissions/mine`의 `shared`는 구성원이 아니면 빈 것이다 — 칸이 응답에서 빠진다
    (`crates/orbivisor-api/src/permissions.rs::MyPermissions`).
  - 노드 지표의 권한은 대장 `D-537`에 있다.
- **시험이 없는 시나리오**:
  - 공유 폴더 Task의 주인 판정과 `shared-folder/docs`에 대한 두 권한 조회는 코드로 확인했다.
  - 계정과 비밀을 담은 종류: "따로 정한 권한"의 값은 시험이 역할마다의 답으로만 본다.
  - 클러스터 권한: "루트 grant로 받은 cluster.admin", "대상을 찾기 전에 본다". 계정과 비밀을 담은 종류: 자기 토큰과 grant를 읽는 경로.
  - 본문이 가리키는 객체: "디스크와 ISO"의 볼륨과, 이미 붙어 있던 것을 다시 보지 않는 것.
  - 공용 자원: "공용이 아닌 종류"는 라우터의 판정만 시험이 본다.
  - 볼 수 없는 객체: 403의 문구. 규칙이 없는 경로: 요구사항의 근거가 `코드`이고, 규칙표가 OpenAPI의 모든 경로를 담는지는
    `crates/orbivisor-api/src/authz_routes.rs::every_openapi_path_has_a_rule`이, `HEAD`는 같은 파일의 `head_follows_get_and_any_matches_every_method`가 본다.
  - 만들 폴더의 권한: "폴더 자체에만 받은 권한". 구성원: "폴더 자체에만 건 grant".
  - 없어진 주체·역할·폴더: 없어진 폴더를 가리키는 grant, 루트에서 내려오는 권한이 있는 사용자.
  - 권한 플러그인: 근거가 `코드`다. 모두 거절하는 플러그인에서 지표 경로가 403이고 로그인하지 않으면 401인 것만 `crates/orbivisor-api/tests/metrics.rs`와
    `crates/orbivisor-api/tests/metrics_history.rs`가 본다.
  - 내 권한: "칸의 뜻"의 `objects`·`folders`·`root_contents`, "범위 토큰의 폴더 칸", `shared`의 `storage-pool`.
  - 남의 유효 권한: "권한이 있는 사람이 없는 사용자를 묻는다". 근거: "범위 토큰", `principals`. `scope`: 루트 대상과 객체 대상.
  - 대상에 닿는 사람: 근거가 `코드`다. `permission.modify`를 받은 사람의 200과 `users` 가리기는
    `crates/orbivisor-api/tests/permissions.rs::permission_views_do_not_leak`이 보지만, 이 규칙의 핵심인 403을 단언하는 시험은 찾지 못했다.
  - CLI: `--sources`를 주지 않은 때의 grant 표, "대상 인자의 꼴"의 `/`와 모르는 종류로 부르는 것(인자 풀기는 `crates/orbivisorctl/src/access.rs::parses_items_targets_and_externals`가 일부 본다).
  - 웹의 셈: 답이 없을 때 전역 역할로 바꾸는 것(셈 자체는 시험이 본다).
  - “보조 디스크를 둘 풀을 선택한다”에서 풀 지정, 서로 다른 풀의 디스크, 공용 풀과 같은 설정의 재요청은 코드로 확인했다.
- **다루지 않는 것**:
  - 개인 설정 API의 세션 제한은 `user-preferences`, 인증서 요청은 `cluster-ca`, 감사 로그 조회와 확인은 `audit-log`·`audit-chain`이 다룬다.
  - 역할의 정의와 권한 목록, grant를 주고 빼기, 위임과 상승 막기, `GET /principals`, 고아 grant 정리 — `permissions`
  - 그룹의 관리, 외부 그룹으로 드는 사용자 정하기, 구성원이 바뀐 뒤의 반영 — `user-groups`. 전역 역할을 주는 것 — `users`
  - 토큰의 범위가 권한을 좁히는 것 — `api-tokens`. 구독을 권한으로 거르고 닫는 것, 웹이 읽을 수 있는 종류를 고르는 것 — `watch-stream`
  - 폴더 트리 — `folders`, 폴더로 옮기기와 `inventory.move` — `folder-members`, 종류 폴더를 공간으로 바꾸기 — `folder-spaces`, 할당량 — `folder-quotas`
  - 유효 권한과 근거를 보이는 웹의 "사용자로 확인" 대화상자, 웹의 권한·역할 화면 — `permission-screens`
  - 폴더별 개수·내용·찾기 — `inventory-view`
  - 딸린 객체의 주인: Task — `tasks`, 볼륨 — `volumes`, VM 스냅샷 — `vm-snapshots`, 볼륨 스냅샷 — `volume-snapshots`, 백업 — `backups`
  - API마다 요구하는 권한 — 그 API의 주인. 공용 템플릿의 배포 — `templates-clones`, 구성원의 카탈로그 읽기 — `image-library`, 네트워크 영역 읽기 —
    `network-zones`(둘 다 루트의 `system.read`나 공간 구성원을 본다). `GET /migrations`의 권한 — `migration-admission`
  - 폴더 만들기는 폴더를 주지 않아도 `folder_required`가 아니라 루트의 `inventory.folder`를 바로 본다 — `folders`. 흐름 읽기(`GET /flows`)는 `network.flows`가 어디에도 없으면
    빈 목록이 아니라 403이다 — `flow-observe`
  - 공유 볼륨을 쓰는 다른 VM들의 권한 — `shared-disks`. 판이 섞인 동안 역할과 grant 쓰기를 막는 것 — `permissions`
  - 원격 클러스터 화면이 쓰는 권한 — `fleet-remote-screens`. 셈한 권한으로 어떤 단추와 메뉴를 숨기는지 — 그 화면의 주인
  - 콘솔이 권한을 잃으면 닫히는 것 — `vm-console`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음): 범위가 공용 자원에 닿지 않는 토큰도 공용 자원의 일부를 쓴다. 지금 동작 — 주인이 공간 구성원이면 범위와 관계없이 구성원으로 보아, 공용 풀에 VM 디스크를
    두는 확인(VM 내보내기의 풀 확인 포함)과 이미지 카탈로그·네트워크 영역 읽기를 지나고 `GET /permissions/mine`의 `shared`에 주인의 공용 권한이 다 나온다. 폴더의 `vm.create` 같은
    나머지 권한은 범위 안에 있어야 하고, 주인에게 없는 권한은 생기지 않는다. 의심하는 까닭 — 안내서와 설계(계획 62)는 토큰의 권한을 주인의 권한과 범위의 교집합이라 하고, 같은
    토큰이 공용 네트워크·풀·템플릿에서 가진 유효 권한은 비어 있다. 앵커 — `crates/orbivisor-api/src/authz/index.rs::is_member`,
    `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool`, `crates/orbivisor-api/src/authz/mod.rs::require_root_or_member`,
    `crates/orbivisor-api/src/vm_exports.rs::export_vm`, `crates/orbivisor-api/src/permissions.rs::my_permissions`.
  - 결함 의심(확신 높음, 대장 `Q-486`과 뿌리가 같고 결과가 다르다): 권한 플러그인을 쓰면 루트 권한을 스스로 보지 않는 경로가 로그인만으로 열린다. 지금 동작 — 규칙표는 플러그인이
    있으면 루트 확인을 건너뛰고 핸들러에 맡기는데, PDU·클러스터 업그레이드·백업 저장소·노드 로그의 파일에는 권한을 보는 호출이 없다. 정규식으로 센 어림으로 루트 규칙 327개 가운데
    100개 남짓이 그렇고, 핸들러 본문을 다 읽지는 않아 정확한 수가 아니다. 제품 코드에는 플러그인을 끼우는 곳이 없고(시험 둘뿐) 내장 규칙에서는 생기지 않는다. 의심하는 까닭 —
    `check`의 주석은 핸들러가 플러그인으로 확인한다고 전제한다. 앵커 — `crates/orbivisor-api/src/authz_routes.rs::check`, `crates/orbivisor-api/src/pdus.rs::create_pdu`,
    `crates/orbivisor-api/src/cluster_upgrades/mod.rs::create_upgrade`.
  - 결함 의심(확신 높음): `GET /permissions/mine`이 범위 토큰의 객체 권한을 빠뜨린다. 지금 동작 — `objects`는 주인이 직접 받은 객체만 담고 값은 그 객체가 루트에 있는 것으로 셈한다.
    범위의 대상이 객체이고 주인의 권한이 폴더나 전역 역할에서 오면 그 객체가 어느 칸에도 없고, 주인의 권한이 객체 grant에서 오고 범위의 대상이 폴더이면 그 객체의
    `privileges`가 빈 배열이다. 실제 요청은 둘 다 통과한다(적게 보일 뿐이다). 의심하는 까닭 — 응답의 설명은 객체의 유효 권한이 칸을 합친 것이라고 한다. 앵커 —
    `crates/orbivisor-api/src/authz/index.rs::layers`, `crates/orbivisor-api/src/permissions.rs::MyPermissions`.
  - 결함 의심(확신 중간, 증상은 대장 `Q-75`·`Q-89`와 같고 자리가 다르다): 요청 본문의 이름으로 볼 수 없는 객체가 있는지 드러난다. 조건 — VM을 만들거나 고칠 수 있는 사용자가 볼 수 없는
    네트워크·보안 그룹·볼륨·ISO·스토리지 풀의 이름을 적는다. 결과 — 있으면 404, 없으면 400이다. 이름이 있다는 것 말고 드러나는 것은 없다. 의심하는 까닭 — 설계(계획 62) §6.1은
    이름과 id로 남의 객체가 있는지 알 수 없게 한다고 하고 예외로 만들기의 409 `name_taken`만 든다. 다만 없는 이름을 검증의 400에 맡긴다는 주석이 있어 알고 둔 것일 수 있다. 앵커 —
    `crates/orbivisor-api/src/authz/mod.rs::require_networks_with`, `crates/orbivisor-api/src/authz/mod.rs::require_security_groups`,
    `crates/orbivisor-api/src/authz/mod.rs::require_volumes`, `crates/orbivisor-api/src/authz/mod.rs::require_isos`,
    `crates/orbivisor-api/src/authz/mod.rs::require_pool`(대장 `Q-779`).
  - 결함 의심(확신 높음): 웹이 공간 구성원에게 공용 템플릿의 복제를 숨긴다. 지금 동작 — 서버는 `shared`의 열쇠를 `template`으로 주는데 웹은 객체의 종류 `vm`으로 찾아, VM 상세 머리와 ⋯
    메뉴에서 복제가 보이지 않는다(템플릿 화면의 배포는 어디에든 `vm.clone`이 있으면 보인다). 의심하는 까닭 — 서버는 같은 사람의 복제를 받고, 웹의 셈은 공용 권한을 더하려는
    것이다. 앵커 — `web/src/auth/permissions.ts::Permissions`, `web/src/vms/VmMenu.tsx`, `web/src/vms/detail/VmHeader.tsx`.
  - 결함 의심(확신 높음): CLI가 공용 자원의 근거를 `grant -`로 보인다. 지금 동작 — `perm effective --sources`는 `global_role`이 아닌 근거를 모두 grant로 다룬다. 의심하는 까닭 —
    서버의 근거에는 id가 없는 `shared`가 있고 안내서는 근거가 "공용 자원"이라고 한다. 앵커 — `crates/orbivisorctl/src/access.rs::perm`.
  - 결함 의심(확신 높음): `perm mine`이 경로가 같은 두 폴더의 줄을 되풀이한다. 지금 동작 — 경로로 차례를 맞춘 뒤 이웃한 같은 id만 지우므로, `vm:/teamA`와 `network:/teamA`처럼 종류가 다른
    같은 경로의 폴더나 부모를 볼 수 없어 둘 다 `/prod`로 보이는 폴더가 있으면 같은 줄이 두 번 나올 수 있다. 의심하는 까닭 — `folders`와 `contents`에 함께 있는 id를 한 줄로 합치려는
    코드다. 앵커 — `crates/orbivisorctl/src/access.rs::perm`, `crates/orbivisorctl/src/access.rs::path`.
  - 의문(중간): 공간 구성원이 공용 풀에 VM 내보내기 파일도 둔다. 지금 동작 — 내보내기가 VM 디스크의 확인을 써서, VM의 `vm.export`가 있는 구성원(공간의 `admin` 등)은 공용 풀의
    `storage.allocate`가 없어도 된다. 의문인 까닭 — 그 확인의 주석과 안내서·설계(계획 102)는 VM에 붙는 디스크만 말하고, 내보내기 API의 설명은 풀의 `storage.allocate`가 든다고 한다.
    주인은 `vm-export`다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::export_vm`, `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool`.
  - 의문(낮음): 폴더 없이 만드는 범위 토큰의 답이 어긋날 수 있다. 지금 동작 — "다른 곳에 권한이 있는지"를 주인과 범위에서 따로 보아, 둘이 서로 다른 폴더에만 닿으면 만들 수 있는 폴더가
    없는데도 403이 아니라 400 `folder_required`다. 앵커 — `crates/orbivisor-api/src/authz/index.rs::anywhere`.
  - 의문(낮음): `perm mine`의 표에 `shared`가 없어 구성원이 공용 자원에서 가진 권한을 알 수 없다(JSON에는 있다). 앵커 — `crates/orbivisorctl/src/access.rs::perm`.
  - 의문(낮음): 위임자가 CLI로 `perm who`·`perm effective`를 부르면 grant의 주체가 id로 보인다. 서버는 그 사람을 위해 `principals`에 이름을 주지만 CLI는 관리자만 읽는
    `GET /users`·`GET /groups`에서 이름을 찾는다. 앵커 — `crates/orbivisorctl/src/access.rs::Names`.
  - 의문(낮음): CLI의 대상 인자는 `security-group`과 `network-migration`을 받지 않는데 서버는 받는다. 같은 함수를 `grant`와 토큰 범위도 쓴다(`permissions`·`api-tokens`).
    앵커 — `crates/orbivisorctl/src/access.rs::object_arg`.
  - 의문(낮음): 공용 자원의 `GET /permissions/who`는 grant 없이 쓰는 공간 구성원을 알리지 않는다. 응답의 설명은 grant와 전역 역할 사용자만 말해 의도로 읽히지만, 관리자가 공용
    자원에 닿는 사람을 다 보았다고 여길 수 있다. 앵커 — `crates/orbivisor-api/src/permissions.rs::who_permissions`.
  - 이미 대장에 있는 것: 토큰의 폐기·만료가 열린 연결에 닿지 않음(`Q-20`), Task 주인 표에 빠진 Task와 지워진 대상(`Q-17`·`Q-170`·`Q-477`·`Q-35`·`Q-185`).
