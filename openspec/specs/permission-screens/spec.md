# permission-screens

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 77, 83, 102, 151, 194, 195, 201 · 안내서 `docs/guide/folders.md#권한`

## Purpose

클러스터 관리자는 웹의 관리 › 사용자·권한 › 역할·권한(`/settings/roles`)에서 전역 역할과 grant, 메뉴, 허용 작업을 함께 본다.
대상의 `permission.modify`가 있는 위임자는 자원·폴더의 권한 판과 공간의 구성원 탭에서 그 대상의 grant를 주고 바꾸고 뺀다. "사용자로 확인" 대화상자는 한 사용자가 그 대상에서 무엇을 왜 할 수 있는지 보인다.

## Requirements

### Requirement: 웹의 권한·역할 화면은 관리자에게만 연다

웹은 루트에서 `cluster.admin`이 있는 사용자에게만 `/settings/roles`를 열고, 옛 `/settings/permissions`와 `/settings/menus` 주소는 검색 조건과 주소의 조각을 유지해 이 화면으로 넘겨야 한다(SHALL).

#### Scenario: 관리자가 아닌 사용자가 주소로 연다

- **WHEN** `cluster.admin`이 없는 사용자가 `/settings/permissions`를 연다
- **THEN** `/settings/roles`로 넘어가 접근할 수 없다는 안내를 보이고 권한 표와 추가 단추가 없으며 이 화면의 `GET /grants`를 부르지 않는다

#### Scenario: 관리자가 권한 화면에서 더한다

- **WHEN** 관리자가 역할을 선택한 뒤 권한 추가를 연다
- **THEN** 대상으로 클러스터 전체와 VM·네트워크·스토리지 폴더와 공간을, 주체로 사용자나 그룹 하나를 고를 수 있다
- **AND** 줄 수 있는 역할만 보인다. 보고 있던 역할을 줄 수 있으면 먼저 고르고, 그렇지 않으면 운영자 또는 목록의 첫 역할을 고른다
- **AND** 제출하면 미리 확인 없이 바로 `POST /grants`를 보낸다
- **AND** 자원 하나에 주는 것은 그 자원의 권한 탭이나 서랍에서 한다

#### Scenario: 옛 권한 화면의 주소를 연다

- **WHEN** 관리자가 `/settings/permissions?q=kim`을 연다
- **THEN** `/settings/roles?q=kim`으로 넘어가며 권한 표의 찾기 칸이 `kim`이고 표가 그 글로 걸러진다

#### Scenario: 내장 역할

- **WHEN** 역할 화면에서 `admin`을 고른다
- **THEN** 가진 권한이 묶음별로 보이고 고치기와 지우기 단추는 없다

### Requirement: 역할별로 전역 역할과 grant를 함께 본다

웹은 전역 역할이 `none`이 아닌 사용자의 전역 역할과 루트·폴더·객체의 grant를 각각 한 줄로 세고, 관리자가 고른 역할에 맞춰 표와 메뉴, 허용 작업을 보여야 한다(SHALL).

#### Scenario: 모든 역할을 본다

- **GIVEN** 전역 관리자가 하나, 전역 운영자 bob과 전역 역할이 없는 carol이 있고 그룹 ops는 폴더 운영자, carol은 같은 폴더에서 사용자 정의 역할 `vm-user`를 받았다
- **WHEN** 역할을 고르지 않거나 목록에 없는 역할 이름으로 연다
- **THEN** 전역 역할 두 줄과 grant 두 줄을 주체·역할·대상·전파 여부와 함께 보이고 네 전역 역할의 메뉴 비교표를 보인다
- **AND** `q`는 주체 이름, 역할 표시명, 대상 표시명에서 찾는다. `?q=carol`에는 carol의 grant 한 줄이 남는다

#### Scenario: 한 역할로 좁힌다

- **WHEN** 같은 목록에서 운영자를 고른다
- **THEN** 주소에 `role=operator`를 남기고 이전 `q`를 지우며 bob과 ops 두 줄, 운영자의 메뉴와 허용 작업을 보인다
- **AND** `vm-user`를 고르면 사용자 정의 역할의 id로 grant를 찾아 carol 한 줄과 허용 작업을 보이고, 메뉴는 전역 역할을 따른다고 설명한다

#### Scenario: 전역 역할을 바꾸고 그룹 grant를 뺀다

- **WHEN** 관리자가 bob의 역할을 조회자로 저장한 뒤 ops의 grant 빼기를 확인한다
- **THEN** `PUT /users/{key}`에 `{"role":"viewer"}`를 보내고, grant에는 `DELETE /grants/{id}`를 보낸다. 성공하면 각각 사용자 목록과 grant·권한 정보를 다시 읽는다
- **AND** 관리자 자신의 전역 역할 변경은 막는다. 이 표에서 grant에 제공하는 행 동작은 빼기다

### Requirement: 웹의 권한 판은 직접 건 grant와 물려받은 grant를 갈라 보인다

웹의 자원·폴더 권한 판(탭과 서랍)은 대상의 `permission.modify`가 있으면 그 대상에 직접 건 grant와 조상에서 물려받은 grant를 갈라 보이고, 없으면 내 권한만 보여야 한다(SHALL).

#### Scenario: 위임자가 폴더의 권한 판을 연다

- **GIVEN** bob은 폴더 `teamA`와 그 안에서 `permission.modify`와 `vm.power`를 가졌고 `cluster.admin`은 없다
- **WHEN** `teamA`의 권한 판을 연다
- **THEN** 직접 건 grant마다 주체·역할·닿는 범위가 보이고, `admin`처럼 bob이 줄 수 없는 역할의 grant에는 역할 바꾸기와 빼기가 없다
- **AND** 전역 역할로 접근하는 사용자는 이름 대신 관리자만 볼 수 있다는 안내가 나온다

#### Scenario: 물려받은 grant

- **WHEN** 권한 판을 연 폴더의 조상에 아래로 내려가는 grant가 있다
- **THEN** 물려받은 권한 묶음에 출처의 권한 탭으로 가는 링크와 함께 보이고, 여기에는 바꾸기와 빼기가 없다

#### Scenario: 공간에 든 자원

- **GIVEN** VM이 공간 `/team-w`에 있고, 공간과 VM에 grant가 하나씩 걸려 있다
- **WHEN** 관리자가 그 VM의 권한 판을 연다
- **THEN** VM에 직접 건 grant만 보이고 물려받은 권한 묶음은 없다
- **AND** 구성원은 그 공간에서 관리하라는 안내와 `/inventory?folder=<공간 id>&tab=permissions`로 가는 링크가 있다

#### Scenario: 권한을 줄 수 없는 사용자

- **WHEN** 대상을 볼 수 있지만 `permission.modify`가 없는 사용자가 권한 판을 연다
- **THEN** 그 대상에서 가진 자기 권한만 보이고 grant 목록과 주기 단추는 없다

### Requirement: 웹은 줄 수 있는 역할만 고르게 하고 미리 확인이 거절하면 막는다

웹의 자원·폴더 권한 판에서 여는 권한 주기 대화상자는 지금 사용자가 그 대상과 범위에 줄 수 없는 역할을 고르지 못하게 하고, 고른 주체마다 `dry_run=true`로 물어 하나라도 거절되면 까닭을 보이고 주기
단추를 막아야 한다(SHALL).

#### Scenario: 아래로 내려가면 줄 수 없는 역할

- **GIVEN** bob은 폴더 자체에서는 `vm.console`이 있지만 폴더 안에서는 없다
- **WHEN** 폴더와 그 아래 모두에 주는 대화상자에서 `vm.console`이 든 역할을 본다
- **THEN** 그 역할은 흐리게 막혀 있고, 범위를 이 폴더만으로 바꾸면 고를 수 있다

#### Scenario: 서버가 거절한다

- **WHEN** 미리 확인이 403 `cannot grant privileges you do not hold: vm.migrate`로 답한다
- **THEN** `Cannot give it to ops: `에 서버의 문구를 이어 보이고 주기 단추는 막혀 있다
- **AND** 미리 확인의 답이 오기 전에는 단추가 열려 있고, 그때 눌러도 `POST /grants`가 같은 검사로 거절한다

#### Scenario: 여러 주체 가운데 일부만 됐다

- **GIVEN** 주체 셋을 골라 주기를 눌렀다
- **WHEN** 주체마다 보낸 `POST /grants` 가운데 하나가 실패한다
- **THEN** 된 수와 실패한 수, 실패한 주체의 까닭을 저절로 사라지지 않는 알림으로 보이고 대화상자를 닫는다
- **AND** 모두 실패하면 대화상자를 닫지 않는다

#### Scenario: 감사자 역할의 참조

- **WHEN** 권한을 줄 수 있는 사용자가 내장 `auditor`를 선택한다
- **THEN** grant의 `role`은 `{"type":"builtin","role":"auditor"}`다
- **AND** 업그레이드 전 만든 같은 이름의 사용자 정의 역할은 `type=custom`과 그 역할의 `id`로 보낸다

### Requirement: 웹의 역할 바꾸기는 새 grant를 준 뒤 옛 grant를 뺀다

웹은 grant의 역할을 바꿀 때 주체·대상·범위가 같은 새 grant를 먼저 주고 그다음에 옛 grant를 빼며, 빼기가 실패하면 두 역할이 함께 남았다고 알리고 목록을 다시 읽어야 한다(SHALL).

#### Scenario: 옛 grant를 빼지 못했다

- **GIVEN** alice는 공간 `prod`의 `viewer` 구성원이다
- **WHEN** 관리자가 alice의 역할을 `operator`로 바꾸는데 `POST /grants`는 되고 `DELETE /grants/{id}`가 500이다
- **THEN** alice에게 새 역할은 주었지만 옛 역할을 빼지 못했다고 알린다
- **AND** 다시 읽은 목록에 alice의 줄이 둘이다

#### Scenario: 새 grant를 주지 못했다

- **WHEN** `POST /grants`가 403으로 거절된다
- **THEN** 서버의 까닭을 보이고 옛 grant는 빼지 않는다
- **AND** 역할을 바꾸는 길은 `dry_run`으로 미리 묻지 않는다

### Requirement: 공간의 구성원 탭은 아래로 내려가는 내장 역할 grant를 구성원으로 보인다

웹의 공간 구성원 탭은 공간이나 조상에 아래로 내려가게 건 `admin`·`operator`·`viewer` grant를 구성원(관리자·사용자·보기)으로 보이고, 그 밖에 그 공간에 닿는 grant는 고급 묶음에 읽기만으로 보여야
한다(SHALL).

#### Scenario: 직접 구성원, 물려받은 구성원, 고급 grant

- **GIVEN** 공간 `/team-a`에서 그룹 `team-a-ops`가 `operator`를, `/team-a/prod`에서 alice가 `operator`를 아래로 내려가게 받았고, alice는 `/team-a/prod`에서 `viewer`를 `propagate: false`로도 받았다
- **WHEN** 관리자가 `/team-a/prod`의 구성원 탭을 연다
- **THEN** alice는 역할을 고르는 칸과 함께, `team-a-ops`는 `/team-a`의 구성원 탭으로 가는 링크와 함께 바꾸기 없이 보인다
- **AND** `propagate: false`인 grant는 고급 묶음에 하나로 보이고 바꾸기와 빼기가 없다
- **AND** 역할을 고르면 저장 단추 없이 바로 바꾼다

#### Scenario: 구성원을 더한다

- **WHEN** 관리자가 `team-a-ops`와 역할 보기를 골라 더한다
- **THEN** `viewer`를 그 공간에 `propagate: true`로 주는 `POST /grants`를 미리 확인 없이 보낸다
- **AND** 여러 주체 가운데 하나라도 실패하면 대화상자를 닫지 않고 주체별 까닭을 보인다
- **AND** 줄 수 없는 역할은 고를 수 없다

#### Scenario: 구성원 탭이 나오지 않는 자리

- **WHEN** `permission.modify`가 없는 사용자가 공간을 고르거나, 클러스터 관리자가 공용을 고른다
- **THEN** 앞은 내 권한만 있는 권한 판이고, 뒤는 구성원 대신 전역 역할이 `admin`인 사용자의 수와 `/users`로 가는 링크다

### Requirement: 웹은 자기 접근을 빼기 전에 대상 이름을 받는다

웹 화면은 빼려는 grant가 자기에게 건 것이거나, 그 화면이 읽은 자기 권한의 근거에 든 그룹의 것이면, 대상의 이름을 그대로 넣기 전에는 빼기 단추를 막아야 한다(SHALL).

#### Scenario: 위임자가 자기 grant를 뺀다

- **GIVEN** bob이 폴더 `teamA`에서 받은 grant의 빼기를 눌렀다
- **WHEN** 확인 칸에 자기 id의 끝자리를 넣는다
- **THEN** 빼기 단추는 막혀 있다
- **AND** `teamA`를 넣으면 열리고 `DELETE /grants/{id}`를 보낸다

#### Scenario: 자기가 든 그룹의 grant를 뺀다

- **GIVEN** bob이 든 그룹이 폴더 `teamA`에서 아래로 내려가는 grant를 받았다
- **WHEN** bob이 `teamA`의 권한 판에서 그 grant의 빼기를 누른다
- **THEN** `teamA`를 넣어야 뺄 수 있다
- **AND** 화면이 읽는 근거는, 권한 판과 구성원 탭에서는 그 자원이나 폴더 안에 닿는 grant이고, `/settings/roles`에서는 루트에 닿는 grant와 자기가 구성원 목록에 있는 로컬 그룹의 grant다

### Requirement: 웹 "사용자로 확인"은 한 사용자가 할 수 있는 것과 근거를 보인다

웹의 "사용자로 확인" 대화상자는 `GET /permissions/effective`로 한 사용자가 그 대상에서 할 수 있는 것과 없는 것을 권한 묶음마다 보이고 할 수 있는 것에는 근거를
붙이며, 다른 사용자를 고르는 칸은 그 대상의 `permission.modify`가 있는 사람에게만 보여야 한다(SHALL).

#### Scenario: 그룹으로 받은 권한

- **GIVEN** alice가 든 그룹 `team-a-ops`가 폴더 `/team-a`의 `operator`를 받았다
- **WHEN** 관리자가 `/team-a`의 대화상자에서 alice를 고른다
- **THEN** VM을 켜고 끄는 줄에 그룹 `team-a-ops`, 역할 `operator`, 건 곳 `/team-a`가 근거로 보인다
- **AND** 권한을 주는 줄처럼 할 수 없는 것에는 근거가 없다

#### Scenario: 사용자 목록을 읽지 못하는 위임자

- **GIVEN** 폴더의 `permission.modify`는 있고 루트 권한은 없는 bob
- **WHEN** 같은 대화상자에서 alice를 고른다
- **THEN** 근거의 그룹이 id가 아니라 이름 `team-a-ops`로 보인다

#### Scenario: 폴더의 두 보기

- **WHEN** 폴더나 루트에서 대화상자를 연다
- **THEN** 처음에는 그 안 자원의 권한(`scope=contents`)을 보이고, 단추로 폴더 자체의 권한(`scope=self`)으로 바꾼다
- **AND** 객체에서 열면 이 단추가 없고 `scope`를 보내지 않는다

#### Scenario: 권한을 줄 수 없는 사람

- **WHEN** 그 대상의 `permission.modify`가 없는 사람이 연다
- **THEN** 사용자를 고르는 칸이 없고 자기가 할 수 있는 것이 보인다

#### Scenario: 권한이 둘인 묶음

- **WHEN** 사용자에게 `backup.create`는 있고 `backup.restore`는 없다
- **THEN** 백업 묶음은 할 수 없는 것으로 보인다

### Requirement: 웹의 역할 작성기는 틀린 이름과 빈 권한 목록을 보내지 않는다

웹의 역할 작성기는 새 역할의 이름이 틀렸거나 내장 역할의 이름이거나 고른 권한이 하나도 없으면 까닭을 보이고 요청을 보내지 않아야 한다(SHALL).

#### Scenario: 내장 역할의 이름과 빈 권한

- **WHEN** 이름에 `operator`를 넣고 권한을 고르지 않은 채 만들기를 누른다
- **THEN** 이름과 권한의 까닭을 보이고 `POST /access-roles`를 보내지 않는다

#### Scenario: 있는 역할에서 시작한다

- **WHEN** 새 역할에서 복사할 역할로 `operator`를 고르고 권한 몇을 끄고 켠 뒤 이름 `snapper`로 만든다
- **THEN** `operator`의 권한이 골라진 채로 시작하고, 고친 목록만 `POST /access-roles`로 보낸다
- **AND** 고치기에는 복사할 역할을 고르는 칸이 없다. 저장에 성공하면 목록을 다시 읽고 저장한 역할을 선택한다

#### Scenario: 공유 폴더와 버킷 키 권한을 복사한다

- **WHEN** `operator`를 복사한 역할의 권한을 확인한다
- **THEN** `share` 묶음의 `share.use`와 `bucket` 묶음의 `bucket.keys`가 선택돼 있다. 두 권한은 각각 끌 수 있다

#### Scenario: 감사자 이름은 예약되어 있다

- **WHEN** 새 역할에 `auditor`와 유효한 권한을 입력한다
- **THEN** `POST /access-roles`를 보내지 않는다

### Requirement: 웹은 모르는 권한을 지키며 역할을 저장한다

웹의 역할 작성기는 이 웹이 모르는 권한 이름이 역할에 있으면 지킨다고 알리고, 고친 목록 끝에 그대로 붙여 보내야 한다(SHALL).

#### Scenario: 새 서버가 더한 권한

- **GIVEN** 역할 `vm-user`의 권한이 `vm.power`, `vm.console`, `net.future`이고 웹은 `net.future`를 모른다
- **WHEN** `vm.console`을 끄고 저장한다
- **THEN** 보내는 `privileges`는 `["vm.power", "net.future"]`다
- **AND** 읽은 역할의 리비전을 `If-Match`로 보낸다

### Requirement: 역할과 권한의 설명을 선택한 언어로 읽는다

역할 화면은 내장 역할에 요약과 할 수 있는 일·할 수 없는 일·대상을 붙이고 권한을 묶음별 이름과 설명, 부여 여부로 보여야 한다(SHALL).

#### Scenario: 내장 역할과 사용자 정의 역할을 비교한다

- **WHEN** 한국어나 영어로 내장 역할을 선택한 뒤 직접 만든 역할을 본다
- **THEN** 내장 역할에는 목록의 짧은 안내와 상세의 세 항목이 있고 사용자 정의 역할에는 목록에 설명이나 권한 수가 보인다
- **AND** 알려진 권한은 번역한 묶음과 이름·설명, 부여 여부로 읽고 목록에 없는 권한은 받은 식별자를 유지한다

### Requirement: USB 사용 권한 선택

웹은 권한 목록에 `usb.use`를 제공하고 VM의 장치 추가와 제거를 구분해야 한다(SHALL).

#### Scenario: 설정 권한만 가지고 장치를 뺀다

- **WHEN** VM 설정을 바꿀 수 있지만 USB 사용 권한은 없다
- **THEN** 기존 참조를 뺄 수 있고 새 참조를 넣는 버튼은 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 웹의 권한·역할 화면은 관리자에게만 연다 | `web/src/layout/nav.ts::LEGACY_REDIRECTS` `web/src/layout/Redirect.tsx::Redirect` `web/src/layout/AppLayout.tsx::AppLayout` `web/src/permissions/RolesPage.tsx::RolesPage` `web/src/permissions/PermissionsPanel.tsx::AddGrantDialog` | `web/src/layout/nav.test.ts` `web/src/permissions/RolesPage.test.tsx` `web/src/permissions/permissions.test.tsx` | 시험 |
| 역할별로 전역 역할과 grant를 함께 본다 | `web/src/permissions/RolesPage.tsx::RolesPage` `web/src/permissions/RolesPage.tsx::Holders` `web/src/permissions/RolesPage.tsx::holds` `web/src/accounts/UsersPage.tsx::RoleDialog` `web/src/roleMenus/RoleMenus.tsx::RoleMenus` | `web/src/permissions/RolesPage.test.tsx` | 시험 |
| 웹의 권한 판은 직접 건 grant와 물려받은 grant를 갈라 보인다 | `web/src/permissions/PermissionsPanel.tsx::PermissionsPanel` `web/src/permissions/PermissionsPanel.tsx::grantedHere` `web/src/permissions/PermissionsPanel.tsx::sourceHref` `web/src/permissions/PermissionsSheet.tsx::PermissionsSheet` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹은 줄 수 있는 역할만 고르게 하고 미리 확인이 거절하면 막는다 | `web/src/permissions/GrantDialog.tsx::GrantDialog` `web/src/permissions/grants.ts::grantable` `web/src/permissions/PrincipalPicker.tsx::PrincipalPicker` `web/src/permissions/GrantDialog.tsx::roleRef` | `web/src/permissions/permissions.test.tsx` | 시험 (실기 미확인) |
| 웹의 역할 바꾸기는 새 grant를 준 뒤 옛 grant를 뺀다 | `web/src/permissions/PermissionsPanel.tsx::ChangeRoleDialog` `web/src/inventory/MembersPanel.tsx::MembersPanel` | `web/src/inventory/Permissions.test.tsx` | 시험 |
| 공간의 구성원 탭은 아래로 내려가는 내장 역할 grant를 구성원으로 보인다 | `web/src/inventory/MembersPanel.tsx::memberRole` `web/src/inventory/MembersPanel.tsx::MembersPanel` `web/src/inventory/MembersPanel.tsx::AddMembersDialog` `web/src/inventory/MembersPanel.tsx::SharedPanel` `web/src/inventory/SidePanel.tsx::SidePanel` | `web/src/inventory/Permissions.test.tsx` | 시험 |
| 웹은 자기 접근을 빼기 전에 대상 이름을 받는다 | `web/src/permissions/grants.ts::revokesSelf` `web/src/permissions/grants.ts::targetName` `web/src/permissions/PermissionsPanel.tsx::PermissionsPanel` `web/src/inventory/MembersPanel.tsx::MembersPanel` `web/src/permissions/RolesPage.tsx::RolesPage` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹 "사용자로 확인"은 한 사용자가 할 수 있는 것과 근거를 보인다 | `web/src/permissions/CheckAccessDialog.tsx::CheckAccessDialog` `web/src/permissions/human.ts::HUMAN` | `web/src/inventory/Permissions.test.tsx` | 시험 (실기 미확인) |
| 웹의 역할 작성기는 틀린 이름과 빈 권한 목록을 보내지 않는다 | `web/src/permissions/create/role.tsx::roleProblems` `web/src/permissions/create/role.tsx::roleSpec` `web/src/permissions/create/role.tsx::RESERVED` `web/src/auth/permissions.ts::PRIVILEGES` `web/src/auth/permissions.ts::builtinPrivileges` `web/src/permissions/RolesPage.tsx::PRIVILEGE_GROUPS` `web/src/permissions/create/role.tsx::PRIVILEGE_AREAS` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 웹은 모르는 권한을 지키며 역할을 저장한다 | `web/src/permissions/create/role.tsx::rolePrivileges` `web/src/permissions/create/role.tsx::RoleComposer` | `web/src/permissions/permissions.test.tsx` | 시험 |
| 역할과 권한의 설명을 선택한 언어로 읽는다 | `web/src/permissions/RolesPage.tsx::RolesPage` `web/src/permissions/RolesPage.tsx::PrivilegeTree` `web/src/permissions/i18n/ko.json` `web/src/permissions/i18n/en.json` | `web/src/permissions/permissions.test.tsx` | 시험 |
| USB 사용 권한 선택 | `web/src/auth/permissions.ts::PRIVILEGES` `web/src/usb/VmUsbSection.tsx::VmUsbSection` | — | 코드 |

## 확인 메모

- **계보**:
  - 계획 201의 관리자 메뉴 개편과 함께 역할·권한 화면에 전역 역할, grant와 역할별 메뉴를 모았다. 계획 195로 역할 목록에 `bucket.keys`가 들어왔다.
  - 계획 151이 새 역할의 예약 이름과 grant가 참조하는 내장 역할에 `auditor`를 추가했다.
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md`와 계획 62가 권한 탭과 설정의 권한·역할 화면을 만들었다.
  - 권한 묶음 표시는 계획 77의 77-6, 역할 작성기는 `docs/superpowers/plans/2026-12-06-create-ux.md`의 CX-5다(문서의 그 줄만 읽었고 커밋은 확인하지 않았다).
  - 설계 `docs/superpowers/specs/2026-12-01-folder-workspace-design.md`와 계획 83이 지금의 웹 대화상자(권한 주기, 사용자로 확인)를 더했다.
  - 계획 102(설계 `docs/superpowers/specs/2026-12-13-space-simplify-design.md` §5.1)가 공간의 구성원 탭·공용의 관리자 탭을 더했다.
- **실기 확인**: 계획 83의 실행 기록은 실험실에 배포한 뒤에도 "남은 것"으로 화면에서 공간 만들기 → 자원 추가 → 권한 주기 → 다른 사용자로 확인을 적었다. 그래서 웹의 권한 주기 대화상자와 "사용자로 확인"에
  `(실기 미확인)`을 붙였다(대장 `U-57`). 마지막 걸음은 이 대화상자로도, 다른 사용자로 로그인해 보는 것으로도 읽혀 뒤의 뜻은 `inventory-view`에 붙였다. 계획 102의 실험실 기록은 구성원이 공용 자원을 쓰는 것이고, 구성원 탭을 확인했는지는 적지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md#위임과-상승-막기` — 위임자는 사용자 이름 대신 id로 주고, 웹은 이미 접근하는 주체를 고르기 목록으로 준다 — `GET /principals`로 이름을 찾을 수 있고 웹은 이것을 쓴다. id가
    드는 것은 CLI뿐이다. 앵커 — `crates/orbivisor-api/src/principals.rs::list_principals`, `web/src/permissions/PrincipalPicker.tsx::PrincipalPicker`.
  - D-610 · `docs/guide/folders.md#공간`은 다른 역할이나 내려가지 않는 grant를 관리 › 사용자·권한 › 역할·권한에서 바꾼다고 한다. 그 화면에서 전역 역할은 직접 바꿀 수 있지만, grant는 더하거나 빼는 동작만 제공한다. `web/src/permissions/RolesPage.tsx::Holders`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 옛 링크에서 검색어와 주소 조각을 유지하는 과정, 권한 추가의 최초 역할과 대상 선택, 비관리자의 grant 요청 차단은 코드로 확인했다. 단독 화면 시험은 비관리자 안내와 표가 없는 것을 본다.
  - 목록에 없는 이름으로 들어갈 때의 기본 화면, 역할을 바꿀 때 검색어 제거, 역할명·대상명 검색, `share.use`·`bucket.keys`의 복사 상태는 코드로 확인했다.
  - 내장 감사자와 같은 이름의 사용자 정의 역할을 구별해 보내는 것, `auditor` 이름으로 새 역할을 만들지 못하는 것.
  - 웹의 권한 판은 직접 건 grant와 물려받은 grant를 갈라 보인다: "물려받은 grant", "권한을 줄 수 없는 사용자".
  - 웹은 줄 수 있는 역할만 고르게 하고 미리 확인이 거절하면 막는다: 미리 확인의 답이 오기 전의 단추, "여러 주체 가운데 일부만 됐다".
  - 웹의 역할 바꾸기는 새 grant를 준 뒤 옛 grant를 뺀다: "새 grant를 주지 못했다". 시험은 구성원 탭을 보고, 권한 판의 역할 바꾸기는 코드로 확인했다.
  - 공간의 구성원 탭은 아래로 내려가는 내장 역할 grant를 구성원으로 보인다: 더하기의 실패, "구성원 탭이 나오지 않는 자리".
  - 웹은 자기 접근을 빼기 전에 대상 이름을 받는다: "자기가 든 그룹의 grant를 뺀다". 시험은 사용자에게 직접 건 grant를 폴더의 권한 판에서 뺀다. 구성원 탭과 `/settings/roles`는 코드로 확인했다.
  - 웹 "사용자로 확인": "폴더의 두 보기", "권한을 줄 수 없는 사람", "권한이 둘인 묶음".
  - 웹은 모르는 권한을 지키며 역할을 저장한다: `If-Match`.
- **다루지 않는 것**:
  - 역할과 grant의 API·CLI·선언형·Terraform 규칙(위임 검사, `dry_run`, 빼기, 볼 수 있는 grant), 주체 찾기 `GET /principals` — `permissions`
  - 유효 권한의 셈과 근거, `GET /permissions/effective`·`GET /permissions/who`·`GET /permissions/mine`, 웹이 내 권한 응답으로 할 수 있는 동작을 셈하는 공통 규칙 — `effective-permissions`
  - 권한 판·구성원 탭과 "사용자로 확인"이 놓인 폴더 화면의 틀, 옆 칸에 탭이 나오는 조건 — `inventory-view`
  - 그룹 화면 `/settings/groups` — `user-groups`, 사용자 화면(`/users`는 `/settings/users`로 넘어간다)과 사용자 만들기의 "공간에 넣기" — `users`
  - 전역 역할별 메뉴 선택·저장과 실제 메뉴 노출 — `web-shell`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - Q-2060 · 결함 의심(낮음) — 구판의 사용자 정의 역할 `auditor`를 고르면 내장 감사자 메뉴를 편집할 수 있다. `list_access_roles`는 이때 내장 감사자를 목록에서 빼지만 화면은 이름만으로 메뉴를 골라 `hidden_menus.auditor`에 저장한다.
    메뉴를 보는 시점에는 전역 역할을 적용하므로 전역 역할이 `none`이고 이 grant만 받은 사용자의 메뉴에는 적용되지 않는다. 다른 사용자 정의 역할에서 메뉴를 고를 수 없는 동작과 다르다.
    근거는 `crates/orbivisor-api/src/permissions.rs::list_access_roles`, `web/src/permissions/RolesPage.tsx::RolesPage`, `web/src/roleMenus/RoleMenus.tsx::isMenuRole`·`useRoleMenus`, `web/src/layout/menuGate.ts::useMenuGate`다.
  - 결함 의심(낮음): 자기 접근을 빼는데 대상 이름을 묻지 않는 경우가 있다. 지금 동작 — 권한 판은 폴더 안에 닿는 근거만 읽어 그 폴더 자체에만(`propagate: false`) 건 자기 그룹의 grant를, `/settings/roles`는
    루트의 근거와 로컬 구성원 목록만 읽어 외부 그룹 연결로만 든 그룹이 폴더나 자원에서 받은 grant를 보통의 확인만으로 뺀다. 의심하는 까닭 — `revokesSelf`의 주석은 내가 든 그룹의 것과 그 대상에서 내
    권한의 근거인 것을 모두 자기 접근으로 본다. 서버는 자기 것을 빼는 것을 막지 않는다. 앵커 — `web/src/permissions/grants.ts::revokesSelf`,
    `web/src/permissions/PermissionsPanel.tsx::PermissionsPanel`, `web/src/permissions/RolesPage.tsx::RolesPage`.
  - 의문(중간): 클러스터 관리자가 아닌 공간 관리자는 웹의 공간 화면에서 고급 grant를 뺄 수 없다. 지금 동작 — 고급 묶음은 읽기만이고 `/settings/roles`로 가는 링크가 있는데, 그 화면은 `cluster.admin`이 없으면
    안내만 보인다. API와 CLI로는 자기 권한 안의 것을 뺄 수 있다. 읽기만과 링크는 계획 102 설계 §5.1이 정한 것이라 결함으로 보지 않았고, 공간 관리자에게 길이 없는 것까지 의도인지는 찾지 못했다. 앵커 —
    `web/src/inventory/MembersPanel.tsx::MembersPanel`, `web/src/permissions/RolesPage.tsx::RolesPage`.
- **증분 근거** — 영어 화면과 두 언어의 번역 키는 저장소 시험, 한국어 화면 분기는 코드로 대조했다.
