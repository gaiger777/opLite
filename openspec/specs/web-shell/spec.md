# web-shell

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 web · 계보 계획 61, 77, 80, 85, 110, 116, 151, 161, 194, 195, 198, 199, 200, 201 · 안내서 `docs/guide/web-ui.md#메뉴사이드바`

## Purpose

화면 틀은 로그인한 사용자가 보는 모든 웹 화면을 둘러싼다. 왼쪽 메뉴, 화면 위의 탭과 이동 경로, 머리줄, 단축키가 여기에 든다. 사용자는
이 틀로 볼 수 있는 화면만 찾아 옮겨 다니고, 옛 주소로 들어와도 지금 화면에 닿으며, 화면을 열지 못하면 까닭과 다음에 할 일을 본다. 화면 제목
옆의 ⓘ로 여는 도움말 패널도 이 스펙이 다룬다.

## Requirements

### Requirement: 메뉴는 할 일 네 묶음과 아래에 고정된 관리로 나뉜다

웹의 메뉴는 개요·가상 머신·인프라·보호 묶음을 스크롤되는 칸에 두고 루트 `cluster.admin`이 있는 사용자에게만 그 아래에 관리 묶음을 고정해야 한다(SHALL).

#### Scenario: 관리자의 메뉴

- **WHEN** 관리자가 창 폭 1280px 이상에서 홈을 연다
- **THEN** 개요에는 대시보드 `/`, 경보 `/alerts`, 활동 `/activity`가 있다. 매뉴얼은 머리줄의 도움말로 연다
- **AND** 보호에는 백업과 복제·재해 복구가 있다. 관리에는 전체 클러스터 `/fleet`, 설정 `/settings`, 사용자·권한 `/settings/users`, 보안 패치 `/patches`가 이 순서로 있다

#### Scenario: 사용자와 권한을 관리한다

- **WHEN** 관리자가 사용자·권한을 연다
- **THEN** 사용자, 그룹, 로그인 방식(인증 영역), 역할·권한 순으로 탭을 보인다. `/settings/roles`에서 권한 부여와 사용자 정의 역할, 역할별 메뉴를 다룬다
- **AND** 라이선스는 설정의 `/settings/license`에서 연다

#### Scenario: 메뉴에 없는 화면

- **WHEN** 사용자가 메뉴에서 내 API 토큰, 내 2단계 인증, VM 만들기를 찾는다
- **THEN** 메뉴에는 없다. 앞의 둘은 사용자 메뉴에서 `/settings/tokens`와 `/settings/account`로 열고, VM 만들기는 머리줄의 만들기로 연다

#### Scenario: 메뉴가 창보다 길다

- **WHEN** 지금 화면의 항목이 스크롤 칸의 보이지 않는 곳에 있다
- **THEN** 그 항목이 보이도록 스크롤한다

### Requirement: 메뉴는 볼 수 있는 화면만 잇는다

웹은 사용자가 볼 수 있는 화면이 하나라도 있는 항목만 메뉴에 두어 그 항목의 보이는 첫 화면으로 잇고, 보이는 항목이 없는 묶음은 감춰야 한다(SHALL).

#### Scenario: 기능 확인과 고정 탭

- **WHEN** 관리자가 메뉴를 편집할 때 노드 조회 결과가 아직 없거나 빈 목록이다
- **THEN** 결과가 아직 없으면 기능 확인만으로 편집을 막지 않는다. 빈 목록은 지원하지 않는 것으로 본다
- **AND** 숨김은 사이드바와 팔레트의 이동 항목에 적용한다. 휴대폰의 고정 하단 탭은 그대로 둔다

#### Scenario: 특정 역할만 편집한다

- **GIVEN** 운영자와 조회자 모두 네트워크를 숨겼다
- **WHEN** 관리자가 운영자만 골라 모두 표시하고 저장한다
- **THEN** 운영자의 숨김 목록은 비고 조회자의 `network`는 남는다. 역할을 따로 고르지 않으면 네 전역 역할의 비교표가 보인다
- **AND** 모든 역할의 대시보드 및 관리자의 사용자·권한은 숨길 수 없다. 운영자·조회자·감사자에게 관리 항목을 켜는 칸도 없다

#### Scenario: 클러스터에 없는 항목을 숨겨 둔 경우

- **GIVEN** 조회자가 숨긴 항목에 `kubernetes`가 있고 해당 레이블의 VM이 없다
- **WHEN** 관리자가 조회자에게 네트워크도 숨긴 뒤 저장한다
- **THEN** 편집 목록에는 쿠버네티스가 없어도 저장하는 조회자의 목록에는 `kubernetes`와 `network`가 함께 남는다. 해당 VM이 생기면 쿠버네티스 항목이 선택 해제된 채 나타난다

#### Scenario: 운영자

- **WHEN** 루트에 감사 읽기나 클러스터 관리자 권한이 없는 `operator`가 메뉴를 본다
- **THEN** 관리 묶음이 없다. 조회자와 감사자도 루트 `cluster.admin`이 없으면 관리 묶음이 없다
- **AND** 활동의 화면 탭에 감사 로그가 없다

#### Scenario: 폴더 안의 권한만 있는 사용자

- **GIVEN** 루트 권한이 없고 어느 폴더 안의 것에만 `system.read`와 `vm.create`가 있다
- **WHEN** 메뉴를 본다
- **THEN** 관리 묶음이 없고, 활동에는 `/activity`·`/tasks`·`/history`만 있다
- **AND** 폴더 자체를 볼 수 없으므로 공간 항목도 없다

#### Scenario: 공유 폴더와 버킷

- **WHEN** 루트 권한 없이 스토리지 항목을 본다
- **THEN** 볼륨 다음에 공유 폴더 `/shares`와 S3 버킷 `/buckets`이 있다. `shared-folder`와 `s3-bucket` 목록은 객체마다 걸러 받는다
- **AND** 보안 패치 `/patches`는 관리 묶음에 있어 보이지 않는다

#### Scenario: 역할별 메뉴 설정

- **WHEN** 관리자가 `/settings/roles`에서 조회자의 메뉴를 숨기고 저장한다
- **THEN** `PATCH /settings`에 현재 리비전과 `hidden_menus` 전체 선택을 보낸다. 조회한 노드 중 `role-menus`를 지원하지 않는 노드가 있으면 편집을 막고 서버도 기능이 공통이 아니면 409로 거절한다
- **AND** 모든 역할의 목록이 비어 있으면 설정을 비운다. 설정을 읽기 전이거나 저장 중이면 수정할 수 없다

#### Scenario: 숨길 항목의 한계

- **WHEN** `admin`·`operator`·`viewer`·`auditor` 각각의 숨길 메뉴 id를 서버가 확인한다
- **THEN** 역할별로 정렬하고 중복을 없앤 뒤 64개까지 허용한다. id는 영문자·숫자·하이픈 1~40자다. `dashboard`는 누구에게도, `users`는 관리자에게 숨길 수 없다

#### Scenario: 숨겨도 접근 권한은 유지한다

- **WHEN** 전역 역할에 따라 로컬 메뉴에서 항목을 숨긴다
- **THEN** 해당 역할의 메뉴에서 빠지지만 기존 권한으로 주소를 직접 열 수 있다. 원격 화면과 전역 역할이 없는 사용자는 이 숨김 설정을 적용하지 않는다

#### Scenario: 위임받은 노드

- **GIVEN** 루트 `cluster.read`가 없고 호스트 폴더로 노드를 위임받았다
- **WHEN** 메뉴를 본다
- **THEN** 볼 수 있는 노드가 있으면 노드·클러스터 항목이 있고 그 화면은 `/nodes`와 `/node-groups`다
- **AND** 볼 수 있는 노드가 없으면 그 항목이 없다

#### Scenario: 감사 기록을 읽을 수 있는 사용자

- **WHEN** 루트에서 `audit.read` 또는 `cluster.admin`을 갖고 있다
- **THEN** 메뉴의 감사 로그와 활동 화면의 감사 로그 탭이 모두 보인다
- **AND** 둘 다 없으면 두 곳에서 모두 숨긴다. 주소로 직접 접근한 뒤의 처리는 `audit-log`에서 다룬다

### Requirement: 클러스터에 없는 기능은 메뉴에서만 빠진다

웹은 기능 `metering`을 모르는 노드가 있으면 사용량을, 레이블 `k8s.orbivisor.io/cluster`를 단 VM이 없으면 쿠버네티스를 메뉴에서, GPU를 알린 노드가 없으면
GPU를 화면 탭에서 빼되 주소로 연 화면은 막지 않아야 한다(SHALL).

#### Scenario: 계량을 모르는 노드

- **WHEN** 노드 하나가 `metering`을 알리지 않는다
- **THEN** 가상 머신 묶음에 사용량이 없고, 모든 노드가 알리면 나타난다

#### Scenario: GPU가 없는 클러스터

- **WHEN** 노드·클러스터의 화면 `/node-groups`를 연다
- **THEN** 화면 탭은 노드, 용량 계획, 노드 그룹이다
- **AND** 주소로 `/gpu`를 열면 화면이 열리고 그 탭도 보인다

#### Scenario: 노드를 읽을 수 없다

- **WHEN** 노드를 읽을 수 없는 사용자가 메뉴를 보거나, 노드 목록 읽기가 실패했다
- **THEN** 사용량을 감추지 않고, 읽기가 실패한 때에는 GPU도 감추지 않는다
- **AND** 노드 목록을 읽는 중에는 둘 다 감춘다

#### Scenario: VM 목록을 아직 모른다

- **WHEN** VM 목록을 읽는 중이거나 읽지 못했다
- **THEN** 사용량·GPU와 달리 쿠버네티스를 감춘다

### Requirement: 지금 항목은 주소에 맞는 가장 긴 앞부분으로 정한다

웹은 진단에서는 대상 종류의 목록 주소를, 그 밖에는 지금 주소를 기준으로 경로 조각이 맞는 가장 긴 앞부분의 항목을 표시하고 VM 만들기 화면이면 가상 머신을 표시해야 한다(SHALL).

#### Scenario: 상세 화면

- **WHEN** `/vms/web/edit`, `/dr-runs/r1`, `/imports/esxi-1`을 차례로 연다
- **THEN** 지금 항목은 가상 머신, 복제·재해 복구, 이전·가져오기다

#### Scenario: 같은 앞부분을 가진 두 항목

- **WHEN** `/settings/users`와 `/settings/notifications`를 연다
- **THEN** 지금 항목은 차례로 사용자·권한과 설정이다

#### Scenario: VM 만들기

- **WHEN** `/vms/-new`를 연다
- **THEN** 메뉴의 가상 머신이 지금 항목이다

#### Scenario: 앞 글자만 같은 주소

- **WHEN** `/vmsx`를 연다
- **THEN** 어느 항목도 지금 항목이 아니다

#### Scenario: 메뉴의 항목이 아닌 화면

- **WHEN** `/settings/tokens`나 대상 종류가 빠진 `/diagnose`를 연다
- **THEN** 메뉴의 어느 항목도 지금 항목이 아니다. 앞의 것은 설정으로도 표시하지 않는다
- **AND** 종류가 빠진 `/diagnose`는 이동 경로가 없고 틀이 권한 안내로 바꾸지도 않는다

#### Scenario: 진단 대상의 목록을 표시한다

- **WHEN** `/diagnose?kind=task&id=t1`을 연다
- **THEN** 왼쪽 메뉴의 지금 항목은 활동(`/activity`)이다
- **AND** `kind=vm`은 가상 머신(`/vms`), `kind=node`는 노드·클러스터(`/nodes`), `kind=alert`는 경보(`/alerts`)다

### Requirement: 메뉴는 보지 않은 경보와 실패를 점으로 알린다

웹은 보지 않은 울리는 경보(`info` 제외)가 있으면 경보 항목에, 지난 24시간 안에 끝난 보지 않은 실패한 Task가 있으면 활동 항목에 점을 켜고, 경보
화면의 활성 보기나 전체 활동 `/activity`를 열면 그 항목의 점을 꺼야 한다(SHALL).

#### Scenario: 실패한 작업

- **GIVEN** 1분 전에 실패한 Task와 이틀 전에 실패한 Task가 있다
- **WHEN** 메뉴를 본다
- **THEN** 활동에 점이 있고 가리키면 확인하지 않은 실패가 1개라고 한다
- **AND** 펼친 메뉴의 활동 항목은 `/activity?kind=task&result=failed`로 잇는다

#### Scenario: 본 뒤

- **WHEN** `/activity`나 경보 화면의 활성 보기 `/alerts`를 연다
- **THEN** 그때까지의 실패나 그때 울리던 경보는 본 것이 되어 점이 꺼지고, 활동 항목은 `/activity`로 잇는다
- **AND** 새 경보가 울리면 점이 다시 켜진다

#### Scenario: 끝난 시각이 없는 실패

- **WHEN** 실패한 Task에 `finished_at`이 없다
- **THEN** 세지 않는다

#### Scenario: 공간 항목

- **WHEN** 볼 수 있는 폴더가 120개다
- **THEN** 공간 항목에는 점이 아니라 수가 `99+`로 보인다

#### Scenario: 같은 항목의 다른 화면

- **WHEN** 점이 켜진 채 `/tasks`나 `/alerts?tab=rules`를 연다
- **THEN** 점이 남는다

### Requirement: 메뉴를 접은 상태는 사용자마다 기억한다

웹은 사용자가 메뉴를 접거나 편 것을 그 브라우저에 사용자마다 기억하고, 고른 적이 없으면 창 폭 1280px 이상에서만 펼친 채 시작해야 한다(SHALL).

#### Scenario: 접는다

- **WHEN** 넓은 창에서 메뉴 아래의 단추나 `[` 키로 메뉴를 접는다
- **THEN** 묶음마다 아이콘 하나인 좁은 메뉴가 되고 다음에도 그렇게 열린다

#### Scenario: 좁은 창의 첫 방문

- **WHEN** 고른 적이 없는 사용자가 1280px보다 좁은 창에서 연다
- **THEN** 좁은 메뉴로 시작한다

### Requirement: 접은 메뉴는 묶음마다 항목 창을 연다

웹은 접은 메뉴에서 묶음 아이콘을 누르면 그 묶음의 보이는 항목을 담은 창을 열고, 관리의 항목은 아래에 아이콘 링크로 두어야 한다(SHALL).

#### Scenario: 키보드로 연다

- **WHEN** `/volumes`에서 인프라 아이콘에 초점을 두고 Enter를 누른다
- **THEN** 노드·클러스터, 스토리지, 네트워크, 방화벽, 가용성·배치가 있는 창이 열리고 스토리지가 지금 항목이다
- **AND** Esc를 누르면 창이 닫히고 초점이 아이콘으로 돌아간다

#### Scenario: 이름과 알림

- **WHEN** 묶음 아이콘을 가리키거나 키보드로 온다
- **THEN** 묶음 이름이 풍선으로 보이고, 창이 열린 동안에는 풍선이 없다
- **AND** 지금 화면의 묶음이라는 것과 보지 않은 경보·실패의 수를 화면 읽기 프로그램에 설명으로 준다

### Requirement: 낮은 창에서는 지금 묶음과 하나만 펼친다

웹은 창 높이가 879px 이하이면 펼친 메뉴에서 지금 화면의 묶음을 늘 펼치고, 나머지 묶음은 이름을 접기 단추로 바꿔 한 번에 하나만 펼쳐야 한다(SHALL).

#### Scenario: 처음 연 화면

- **WHEN** 낮은 창에서 `/nodes`를 연다
- **THEN** 인프라와 개요가 펼쳐져 있고 가상 머신과 보호는 접혀 있다
- **AND** 인프라의 이름은 단추가 아니고 관리는 접히지 않는다

#### Scenario: 다른 묶음을 편다

- **WHEN** 보호를 펴고 이어서 가상 머신을 편다
- **THEN** 개요는 보호를 펼 때, 보호는 가상 머신을 펼 때 접힌다
- **AND** 가상 머신을 다시 누르면 인프라만 펼쳐져 있다

### Requirement: 휴대폰 폭에서는 아래 탭 막대와 메뉴 서랍을 쓴다

웹은 창 폭이 768px보다 좁으면 왼쪽 메뉴 대신 홈·VM·경보·활동·메뉴가 있는 아래 막대를 보이고, 막대의 메뉴와 머리줄의 단추가 같은 메뉴를 서랍으로
열어야 한다(SHALL).

#### Scenario: 막대

- **WHEN** 휴대폰 폭에서 `/vms/web`을 연다
- **THEN** 막대의 링크는 `/`, `/vms`, `/alerts`, `/activity`이고 VM이 지금 항목이다

#### Scenario: 서랍에서 고른다

- **WHEN** 메뉴 서랍을 열고 템플릿이나 맨 위의 제품 이름을 누른다
- **THEN** 그 화면이나 홈으로 가고 서랍이 닫힌다

#### Scenario: 휴대폰에서 작업 진단을 연다

- **WHEN** 폭 390px에서 `/diagnose?kind=task&id=t1`을 연다
- **THEN** 아래 막대의 활동 탭이 `aria-current="page"`다

### Requirement: 화면 탭은 한 항목의 어느 화면에서나 같다

웹은 항목에 볼 수 있는 화면이 둘 이상이면 그 항목의 목록 화면마다 같은 탭을 같은 차례로 보이되 클러스터에 없는 기능의 탭은 주소로 연 그 화면에만
더하고, 상세 화면과 설정에는 탭을 두지 않아야 한다(SHALL).

#### Scenario: 네트워크

- **WHEN** `/floating-ips`를 연다
- **THEN** 탭은 네트워크, 네트워크 구성도, 라우터, 유동 IP, 부하 분산, TLS 인증서, 포트 미러링, SDN 상태의 차례이고 유동 IP가 지금 탭이다
- **AND** SDN 네트워크가 하나도 없어도 같다

#### Scenario: 상세 화면

- **WHEN** `/vms/web`이나 `/migrations/-new`를 연다
- **THEN** 화면 탭이 없다

### Requirement: 한 화면의 보기는 주소의 `tab`으로 바뀐다

웹은 화면이 가진 보기가 둘 이상이면 화면 탭과 따로 아래 줄에 보이고, 보기를 바꾸면 `?tab=<보기>`로 가되 화면이 남기기로 한 키 말고는 앞 보기의 질의를
잇지 않아야 한다(SHALL).

#### Scenario: 사용량의 폴더별 보기

- **GIVEN** 사용량은 `period`와 `basis`를 남기기로 했다
- **WHEN** `/usage?basis=allocated&q=web`에서 폴더별 보기를 고른다
- **THEN** 주소는 `/usage?tab=folders&basis=allocated`가 된다

#### Scenario: 첫 보기

- **WHEN** `/usage?tab=folders&period=month&q=web&sort=name`에서 첫 보기를 고른다
- **THEN** 주소는 `tab` 없이 `/usage?period=month`가 된다

### Requirement: 이동 경로는 묶음부터 지금 자원까지 보인다

웹은 머리줄에 묶음 › 항목 › 화면 › 자원의 이동 경로를 보이되 묶음은 링크로 만들지 않고 이웃한 칸의 이름이 같으면 한 번만 써야 한다(SHALL).

#### Scenario: 상세 화면

- **WHEN** `/nodes/svc01`을 연다
- **THEN** 인프라 › 노드·클러스터 › 노드 › `svc01`이고, 가운데 두 칸은 `/nodes`로 잇는다

#### Scenario: 이름이 겹친다

- **WHEN** `/vms/web%20db/edit`을 연다
- **THEN** 가상 머신 › `web db`다

#### Scenario: 휴대폰 폭

- **WHEN** 768px보다 좁은 창에서 `/vms/web`을 연다
- **THEN** 지금 이름 `web`과 `/vms`로 돌아가는 단추만 보인다

#### Scenario: 이름을 바꾸어 보이는 칸과 옛 목록

- **WHEN** `/migrations/-new`를 연다
- **THEN** 끝 칸은 새로 만들기다
- **AND** `/vmware-migrations/wave1`의 끝 칸은 `wave1`이고 그 앞 칸은 옛 주소 `/vmware-migrations`를 거쳐 VMware만 거른 이전 목록으로 간다
- **AND** `/backups/<id>/files`의 끝 칸은 id 대신 백업 이름이고, 백업 목록에서 찾지 못하면 id다

#### Scenario: 진단에서 목록으로 돌아간다

- **WHEN** 넓은 화면에서 `/diagnose?kind=task&id=t1`을 연다
- **THEN** 이동 경로 끝에 활동 › 진단이 보이고 활동은 `/activity`로 이어지며 진단은 `aria-current="page"`다
- **AND** VM·노드·경보를 진단하면 진단 바로 앞 링크는 각각 `/vms`·`/nodes`·`/alerts`다

### Requirement: 탭과 제목과 이동 경로의 끝은 같은 이름이다

웹은 메뉴가 잇는 화면마다(홈과 VM 만들기 제외) 화면 탭이나 설정 목차의 이름, 화면 제목, 이동 경로의 마지막 칸을 같은 이름으로 보이되 설정의 첫
화면은 목차 이름만 달리해야 한다(SHALL).

#### Scenario: 탭이 있는 화면

- **WHEN** `/backup-jobs`를 연다
- **THEN** 지금 탭, 제목, 이동 경로의 끝이 모두 백업 일정이다

#### Scenario: 화면이 하나인 항목

- **WHEN** `/security-groups`를 연다
- **THEN** 제목과 이동 경로의 끝은 메뉴의 이름인 방화벽이다

#### Scenario: 설정의 첫 화면

- **WHEN** `/settings`를 연다
- **THEN** 제목과 이동 경로의 끝은 설정이고 목차의 지금 줄은 일반이다

### Requirement: 볼 수 없는 화면은 권한이 없다고 알린다

웹은 사용자의 권한을 읽은 뒤 지금 주소의 화면을 볼 수 없으면 그 화면을 그리지 않고 화면 이름과 볼 권한이 없다는 안내를 보여야 한다(SHALL).

#### Scenario: 감춘 화면의 주소

- **GIVEN** 아무 권한도 없는 사용자다
- **WHEN** `/nodes`를 주소로 연다
- **THEN** 화면 제목과 "이 화면을 볼 권한이 없습니다."가 보이고 관리자에게 역할이나 권한 변경을 요청하라고 안내한다

#### Scenario: 운영자가 관리 화면으로 이동한다

- **WHEN** 기본 운영자가 `/settings`, `/fleet`, `/patches`, `/settings/roles`에 직접 접근한다
- **THEN** 각 화면 대신 권한 안내를 표시한다. `/remotes`, `/settings/tokens`, `/settings/account`는 계속 열 수 있다

#### Scenario: 작업과 진단에서 대상 화면 링크를 고른다

- **WHEN** `useCanOpen`이 운영자의 링크를 검사한다
- **THEN** 질의와 해시를 빼고 검사해 `/settings#card-energy-carbon`과 `/fleet/moves`는 제외한다. `/vms/web?tab=disks`와 메뉴에 등록되지 않은 주소는 허용한다

#### Scenario: 옛 주소

- **WHEN** 설정을 읽을 수 없는 사용자가 `/settings/remotes`를 연다
- **THEN** 막지 않고 먼저 새 주소로 넘긴다

#### Scenario: 권한을 읽기 전

- **WHEN** 권한을 아직 받지 못했다
- **THEN** 안내를 보이지 않는다

#### Scenario: 노드 화면을 주소로 연다

- **GIVEN** 루트 `cluster.read`는 없고 폴더 하나의 `system.read`가 있으며 볼 수 있는 노드가 없다
- **WHEN** `/nodes`를 주소로 연다
- **THEN** 메뉴에는 노드·클러스터가 없지만 화면은 막지 않는다. 목록은 서버가 거른다

### Requirement: 화면이 바뀌면 초점을 새 제목으로 옮긴다

웹은 경로가 바뀌면 본문의 제목(없으면 본문)으로 초점을 옮기고 이동 경로를 화면 읽기 프로그램에 알려야 한다(SHALL).

#### Scenario: 다른 화면으로 간다

- **WHEN** 홈에서 `g`와 `d`를 차례로 누른다
- **THEN** `/storage-pools`가 열리고 제목 스토리지 풀에 초점이 있다

#### Scenario: 첫 화면과 질의만 바뀐 때

- **WHEN** 웹을 처음 열거나 같은 경로에서 질의만 바뀐다
- **THEN** 초점을 옮기지 않는다

#### Scenario: 본문으로 건너뛰기

- **WHEN** 화면을 연다
- **THEN** 본문 `#main`으로 가는 건너뛰기 링크가 있다

### Requirement: 받지 못한 화면은 새 버전으로 안내한다

웹은 열려 있는 틀에서 다른 화면을 내려받는 동안 창 맨 위에 진행 막대를 보이고, 그 화면 조각을 받지 못하면 틀 안에서 새 버전이 있다고 알리며
새로고침 단추를 주어야 한다(SHALL).

#### Scenario: 새로 배포한 뒤

- **GIVEN** 웹을 연 사이 새 판이 배포되어 옛 화면 파일이 없다
- **WHEN** 설정 목차에서 라이선스를 누른다
- **THEN** 메뉴는 남고 본문에 "새 버전이 있습니다"와 새로고침 단추가 보인다

#### Scenario: 화면 밖의 조각을 미리 받지 못했다

- **WHEN** 브라우저가 화면 조각을 미리 받다 여러 번 실패한다
- **THEN** 새로고침 단추가 있는 알림을 하나만 띄우고 저절로 지우지 않는다

#### Scenario: 늦게 받는 화면을 주소로 바로 연다

- **WHEN** 웹을 새로 열면서 주소가 `/audit`이다
- **THEN** 화면을 받을 때까지 진행 막대도 없이 아무것도 그리지 않는다

### Requirement: 화면의 다른 오류는 틀을 남기고 짧게 알린다

웹은 틀 안의 화면을 그리다 난 그 밖의 오류를 메뉴와 머리줄을 남긴 채 오류 글 한 줄과 새로고침 단추, 홈 링크로 보여야 한다(SHALL).

#### Scenario: 화면이 던진 오류

- **WHEN** 화면을 그리다 `boom`이라는 오류가 난다
- **THEN** "이 화면을 여는 중 문제가 생겼습니다"와 `boom`, 새로고침 단추, `/`로 가는 링크가 보인다

#### Scenario: 틀이 던진 오류

- **WHEN** 메뉴나 머리줄을 그리다 오류가 난다
- **THEN** 메뉴와 머리줄 없이 같은 오류 화면이 보인다

### Requirement: 실시간 연결이 끊기면 본문 위에 알린다

웹은 실시간 연결이 끊긴 동안 본문 위에 화면이 최신이 아닐 수 있다는 띠와 새로고침 단추를 보이고, 이어져 있으면 띠를 두지 않아야 한다(SHALL).

#### Scenario: 끊겼다

- **WHEN** 연결 상태가 `offline`이 된다
- **THEN** 띠가 보이고, 새로고침 단추는 페이지를 다시 읽는다
- **AND** 머리줄은 눈에 보이는 표시 없이 화면 읽기 프로그램에만 끊긴 것을 알린다

### Requirement: 옛 주소는 질의를 이어 새 주소로 넘긴다

웹은 화면이 없어진 옛 주소를 열면 질의와 해시를 이어 새 주소(`/infra`는 권한을 읽은 뒤 인프라 묶음에서 보이는 첫 항목의 첫 화면)로 바꾸고, 뒤로
가기가 옛 주소로 돌아가지 않게 기록을 바꿔 써야 한다(SHALL).

#### Scenario: 계정과 관리의 옛 주소

- **WHEN** `/users`, `/realms`, `/tokens`, `/settings/subscription`을 연다
- **THEN** 차례로 `/settings/users`, `/settings/realms`, `/settings/tokens`, `/settings/license`로 간다
- **AND** `/settings/remotes`와 `/remotes/-manage`는 `/fleet/connections`로 간다

#### Scenario: 역할 화면으로 합쳐진 주소

- **WHEN** `/settings/permissions?q=alice#list`와 `/settings/menus`를 연다
- **THEN** 기록을 각각 `/settings/roles?q=alice#list`, `/settings/roles`로 바꾼다. 새 화면에 관리자 조건을 적용한다

#### Scenario: 합쳐진 화면

- **WHEN** `/protect`, `/cluster`, `/vms/-new/builder`, `/vmware-sources`를 연다
- **THEN** 차례로 `/backups`, `/nodes`, `/vms/-new`, `/migrations/sources`로 간다

#### Scenario: 갈 곳에 질의가 있다

- **WHEN** `/imports?x=1#h`를 연다
- **THEN** `/migrations?source=import&x=1#h`로 간다
- **AND** `/vmware-migrations`는 `/migrations?source=vmware`, `/vmware-migrations/-new`는 `/migrations/-new?source=vmware`, `/isos`는 `/images?tab=iso`로 간다

#### Scenario: 옛 클러스터 지도

- **WHEN** `/cluster/map?focus=node:node-a`를 연다
- **THEN** `/?map=1&focus=node:node-a`로 가서 홈의 인프라 맵이 열린다

#### Scenario: 옛 폴더 목록

- **WHEN** `/vm-folders`, `/network-folders`, `/storage-folders`를 연다
- **THEN** `/inventory`로 가고 `kind`는 차례로 `vm`, `network`, `storage`다
- **AND** `/network-folders?folder=root`이면 `folder`를 `root-network`로 고친다

#### Scenario: 옛 인프라 주소

- **WHEN** 관리자가 `/infra`를 연다
- **THEN** `/nodes`로 간다
- **AND** 폴더 안의 것에만 권한이 있어 노드 화면을 볼 수 없는 사용자는 권한 없음 안내 대신 `/storage-pools`로 간다

### Requirement: 없는 주소는 찾을 수 없다고 알린다

웹은 어느 화면에도 맞지 않는 주소(`/*`)를 열면 메뉴를 남긴 채 페이지를 찾을 수 없다는 제목과 대시보드로 가는 링크를 보여야 한다(SHALL).

#### Scenario: 모르는 주소

- **WHEN** `/somewhere`를 연다
- **THEN** "페이지를 찾을 수 없습니다"와 `/`로 가는 링크가 보이고 이동 경로는 없다

#### Scenario: 아는 항목 아래의 모르는 주소

- **WHEN** `/nodes/a/b`를 연다
- **THEN** 같은 안내가 보이되 지금 항목은 노드·클러스터이고 이동 경로는 `a`로 끝난다
- **AND** 노드 화면을 볼 수 없는 사용자에게는 권한이 없다는 안내가 보인다

### Requirement: 만들기 단추는 만들 것이 있을 때만 있다

웹은 VM·가져오기·스토리지 풀·네트워크·백업 일정·이미지·ISO 가운데 하나라도 만들 권한이 있는 사용자의 머리줄에 만들기 단추를 두어 `c` 키로도 만들기
판을 열게 하고, 아무것도 만들 수 없는 사용자에게는 단추를 두지 않아야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** 역할 `viewer`인 사용자가 웹을 연다
- **THEN** 만들기 단추가 없다

#### Scenario: 폴더에서만 만들 수 있다

- **GIVEN** 한 폴더에만 `vm.create`가 있다
- **WHEN** 웹을 연다
- **THEN** 단추가 있다. 루트의 `vm.create`가 있어야 하는 가져오기는 만들 수 있는 것에 들지 않는다

### Requirement: 만들기 판은 만들 수 있는 종류를 묶음으로 보인다

웹의 만들기 판은 사용자가 만들 권한이 있는 종류만 여섯 묶음으로 보이고, 고르면 그 종류의 만들기 화면이나 `?create=1`을 붙인 목록 화면을 열어야 한다(SHALL).

#### Scenario: CephFS 검색

- **WHEN** 만들기 판에서 `cephfs`를 찾는다
- **THEN** 저장소 풀과 Ceph 구성 항목 모두 검색어가 일치한다. 앞 항목은 루트의 `cluster.admin`, 뒤 항목은 Ceph 쓰기 권한을 적용한다
- **AND** 각각 `/storage-pools?create=1`과 `/ceph?create=1`로 연결한다

#### Scenario: 관리자

- **WHEN** 관리자가 판을 열고 스토리지 풀을 고른다
- **THEN** 30가지 종류가 있고, `/storage-pools?create=1`로 가며 판이 닫힌다

#### Scenario: 운영자

- **WHEN** 역할 `operator`인 사용자가 판을 연다
- **THEN** VM과 백업 일정은 있고 스토리지 풀과 사용자는 없다

#### Scenario: 낱말로 찾는다

- **WHEN** `c`로 판을 열고 `net`을 친 뒤 Enter를 누른다
- **THEN** 첫 결과인 네트워크가 골라져 `/networks?create=1`로 간다
- **AND** 맞는 것이 없으면 없다고 알린다

#### Scenario: 고르지 않고 닫는다

- **WHEN** Esc로 판을 닫는다
- **THEN** 초점이 만들기 단추로 돌아간다

#### Scenario: 최근에 만든 것

- **GIVEN** 이 브라우저에 이 사용자가 만든 네트워크 `web`의 기록이 있다
- **WHEN** 판을 연다
- **THEN** 비슷하게 만들기가 있고, 고르면 `/networks?create=1&from=web`으로 간다. 기록은 다섯 개까지 둔다

#### Scenario: 비슷하게 만들 수 없는 기록

- **WHEN** 기록의 종류를 지금은 만들 권한이 없거나 그 종류가 비슷하게 만들기를 받지 않는다
- **THEN** 그 기록은 판에 나오지 않는다

#### Scenario: 휴대폰

- **WHEN** 폭이 639px 이하인 창에서 판을 연다
- **THEN** 아래에서 올라오는 전체 시트로 열리고 찾기 칸에 초점이 있다

### Requirement: 클러스터 전환은 열 때 원격 목록을 읽는다

웹은 루트 `cluster.read`가 있는 사용자의 머리줄에 이 클러스터의 이름을 단 전환 단추를 1024px 이상의 폭에서 두고, 원격 목록은 `cluster.admin`이 있는 사용자가 메뉴를 열 때만 읽어야 한다(SHALL).

#### Scenario: 원격을 고른다

- **GIVEN** 관리자이고 원격 `west`와 `east`가 있다
- **WHEN** 전환 메뉴를 열어 `west`를 고른다
- **THEN** 열기 전에는 `GET /remotes`를 부르지 않고, 고르면 `/remotes/west`로 간다

#### Scenario: 이 클러스터를 고른다

- **WHEN** 전환 메뉴에서 이 클러스터를 고른다
- **THEN** 홈으로 간다

#### Scenario: 클러스터 읽기만 있다

- **WHEN** 루트 `cluster.read`가 있고 `cluster.admin`이 없는 사용자가 전환 메뉴를 연다
- **THEN** 현재 클러스터로 가는 항목만 보인다. 이 단추는 원격 목록을 요청하지 않는다

#### Scenario: 클러스터를 읽을 수 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 웹을 연다
- **THEN** 전환 단추가 없다

#### Scenario: 원격이 없다

- **WHEN** 관리자가 원격이 하나도 없는 클러스터에서 전환 메뉴를 연다
- **THEN** 이 클러스터 아래에 원격이 없다는 글이 보인다

### Requirement: `g` 다음 키는 1초 안에 눌러야 옮겨 간다

웹은 `g`를 누르고 1초 안에 정한 글자를 누르면 그 항목의 보이는 첫 화면으로 가고, 1초가 지나면 앞의 `g`를 잊어야 한다(SHALL).

#### Scenario: 정한 글자

- **WHEN** `g` 다음에 `h`, `v`, `i`, `d`, `n`, `c`, `b`, `a`, `s`를 누른다
- **THEN** 차례로 대시보드, 가상 머신, 이미지, 스토리지, 네트워크, 노드·클러스터, 백업, 활동, 설정으로 간다

#### Scenario: 늦게 누른다

- **WHEN** `/vms`에서 `g`를 누르고 1.5초 뒤 `h`를 누른다
- **THEN** 화면이 바뀌지 않는다

#### Scenario: 볼 수 없는 항목

- **WHEN** 볼 수 있는 화면이 없는 항목의 글자를 누른다
- **THEN** 아무 일도 하지 않는다

#### Scenario: 맞지 않는 키

- **WHEN** `g`, `x`, `g`, `i`를 1초 안에 이어 누른다
- **THEN** `x`에서 앞의 `g`를 잊고 다음 `g`로 새로 시작해 이미지로 간다

### Requirement: 한 글자 단축키는 글을 쓰는 곳에서 받지 않는다

웹은 한 글자 단축키와 순서 키를 입력 칸과 열린 대화상자·메뉴 밖에서만 받고, 끌어 놓을 것을 들고 있는 동안에는 틀의 전역 단축키(⌘K·⌘J 포함)를 모두
받지 않아야 한다(SHALL).

#### Scenario: 입력 칸

- **WHEN** 입력 칸에서 `g`와 `h`를 친다
- **THEN** 화면이 바뀌지 않는다

#### Scenario: 대화상자

- **WHEN** 단축키 도움말이 열린 채 `g`와 `v`를 누른다
- **THEN** 화면이 바뀌지 않는다

#### Scenario: 목록 찾기와 즐겨찾기

- **WHEN** 목록 화면에서 `/`를, 상세 화면에서 `f`를 누른다
- **THEN** 차례로 목록의 찾기 칸에 초점이 가고 즐겨찾기 단추가 눌린다

#### Scenario: 한글 입력 상태

- **WHEN** 한글 자판에서 `g` 자리의 글쇠를 눌러 `ㅎ`이 들어온다
- **THEN** `g`로 받는다. 영문을 내는 다른 자판에서는 글쇠 자리가 아니라 들어온 글자로 받는다

#### Scenario: 도우미 서랍의 키

- **WHEN** `assistant.use`가 있는 사용자가 입력 칸에서 ⌘J(맥 밖에서는 Ctrl J)를 누른다
- **THEN** 한 글자 단축키와 달리 도우미 서랍이 열리고, 다시 누르면 닫힌다
- **AND** 다른 대화상자가 열려 있으면 받지 않는다

### Requirement: 단축키 도움말은 단축키 표를 묶음으로 보인다

웹은 `?` 키나 사용자 메뉴로 도움말을 열어 일반·이동·목록·만들기 단축키를 묶음마다 보이고, 전원과 지우기에는 한 글자 단축키를 두지 않아야 한다(SHALL).

#### Scenario: 도움말

- **WHEN** `?`를 누른다
- **THEN** 가상 머신으로 가는 키가 `g` 다음 `v`로 보이고, 만들기 묶음의 되돌리기는 맥에서 `⌘Z`, 그 밖에서 `Ctrl Z`로 보인다

### Requirement: 모양 설정은 브라우저에 남고 바로 바뀐다

웹은 사용자 메뉴에서 고른 밀도, 테마, 언어를 브라우저 사본에 두고 페이지를 새로 읽지 않고 바로 적용하며 로그인한 사용자의 변경은 클러스터와 동기화해야 한다(SHALL).

#### Scenario: 처음 값

- **WHEN** 고른 적이 없거나 남은 값이 알 수 없는 값이다
- **THEN** 밀도는 편안하게, 테마는 시스템 설정이다
- **AND** 언어는 브라우저의 언어가 한국어면 한국어, 아니면 영어다

#### Scenario: 다른 계정으로 로그인

- **GIVEN** 이전 사용자의 공용 사본에 어두운 테마가 남아 있다
- **WHEN** 로그인 화면에서 별도로 테마를 선택하지 않고 테마 설정이 없는 다른 계정으로 들어간다
- **THEN** 이전 사용자의 테마를 넘기지 않는다. 사본을 합치는 조건과 재전송은 `user-preferences`에서 다룬다.

#### Scenario: 휴대폰 폭의 밀도

- **GIVEN** 촘촘하게를 골랐다
- **WHEN** 창 폭이 768px보다 좁아졌다가 다시 넓어진다
- **THEN** 좁은 동안은 편안하게이고 넓어지면 촘촘하게로 돌아온다

#### Scenario: 저장소를 쓸 수 없다

- **WHEN** 브라우저가 저장소를 막는다
- **THEN** 저장된 값을 읽지 못하면 기본값으로 열린다

#### Scenario: 운영체제의 밝기

- **GIVEN** 테마가 시스템 설정이다
- **WHEN** 운영체제가 밝은 모양에서 어두운 모양으로 바뀐다
- **THEN** 웹도 바로 어두워진다

#### Scenario: 사용자 메뉴의 자리

- **WHEN** 창 폭이 768px 이상이다
- **THEN** 사용자 메뉴는 왼쪽 메뉴의 맨 아래에 있고, 그보다 좁으면 머리줄의 끝에 있다. 열면 이름과 전역 역할이 보인다

### Requirement: 옛 판이 남긴 메뉴 기억은 옮기거나 지운다

웹은 옛 판이 브라우저에 남긴 펼침 기억은 메뉴가 바뀌었다고 한 번 알린 뒤 지우고, 사용자 이름 없는 접힘 기억은 제 기억이 없는 사용자의 것으로 옮기고,
마지막 탭 기억은 알리지 않고 지워야 한다(SHALL).

#### Scenario: 옛 메뉴를 쓰던 사용자

- **GIVEN** 브라우저에 그 사용자의 옛 펼침 기억이 있다
- **WHEN** 웹을 두 번 연다
- **THEN** 처음에만 메뉴가 바뀌었다는 알림이 뜬다

#### Scenario: 새 사용자

- **WHEN** 옛 기억이 없는 사용자가 웹을 연다
- **THEN** 알림이 없다

#### Scenario: 사용자별이 아니던 기억

- **GIVEN** 접은 메뉴의 기억이 사용자 이름 없이 남아 있고 이 사용자의 기억은 없다
- **WHEN** 한 사용자가 웹을 연다
- **THEN** 그 값을 이 사용자의 것으로 옮기고 공용 기억은 지운다
- **AND** 이 사용자의 기억이 이미 있으면 그것을 쓰고 공용 기억은 그대로 둔다

#### Scenario: 마지막 탭 기억

- **GIVEN** 그 사용자의 `nav.last.` 기억이 남아 있다
- **WHEN** 펼친 메뉴나 메뉴 서랍을 그린다
- **THEN** 알리지 않고 지운다

### Requirement: 제목 옆의 정보 단추로 화면 안내를 연다

웹은 도움말 주제가 있는 화면의 제목 옆에 ⓘ를 두고 누르면 해당 화면의 설명과 표시할 시작 단계를 도움말 패널에 표시해야 한다(SHALL).

#### Scenario: 화면에서 매뉴얼로 이동한다

- **WHEN** `/load-balancers`의 제목 옆 ⓘ를 누른다
- **THEN** 본문에는 안내 띠가 없고 오른쪽 패널에 그림과 권한별 설명이 나타난다
- **AND** 매뉴얼에 수록된 주제이면 장으로 가는 단추가 있다. 누르면 해당 화면 주소로 매뉴얼을 요청한다

#### Scenario: 짧은 소개 글이 있다

- **WHEN** 소개 글과 도움말 주제가 있는 화면의 ⓘ를 누른다
- **THEN** 소개 글은 패널에서 설명보다 먼저 보인다. 화면 제목 아래에 소개 글을 반복하지 않는다

#### Scenario: 완료한 일과 현재 화면에서 하는 일

- **GIVEN** 스토리지 풀은 있고 볼륨은 없다
- **WHEN** 관리자가 `/volumes`의 ⓘ를 누른다
- **THEN** 스토리지 풀 만들기에는 했다는 표가 붙고 링크가 없다
- **AND** 이 화면 자신의 일인 빈 볼륨 만들기는 링크 없이 글로만 보인다

#### Scenario: 바로 가는 링크

- **GIVEN** 준비된 이미지 `alma`와 더 나중의 `ubuntu`, 아직 준비 중인 `debian`이 있다
- **WHEN** 관리자가 `/images`의 ⓘ를 누른다
- **THEN** 이미지로 VM 만들기가 `/vms/-new?purpose=image&image=ubuntu`로 잇는다
- **AND** 이미지가 하나도 없으면 링크 대신 이미지를 올리면 갈 수 있다는 까닭이 붙는다

#### Scenario: 미완료 단계의 권한이 없다

- **GIVEN** 볼륨을 만들 수 있고 풀은 없으며 `storage.config`가 어디에도 없다
- **WHEN** 볼륨의 시작 단계를 본다
- **THEN** 풀 생성은 링크 없이 권한이 있는 사용자가 수행하는 일로 표시한다

#### Scenario: 목록을 읽지 못한다

- **WHEN** 할 일이 보는 종류의 목록을 읽지 못했거나 읽을 권한이 없다
- **THEN** 했다는 표를 붙이지 않는다

### Requirement: 도움말은 패널 하나에 정해진 차례로 보인다

웹은 화면 주제에는 매뉴얼과 공통인 본문을 쓰고 칸 주제에는 무엇·동작 방식·언제·그림·예·주의 중 있는 부분을 차례로 보이며 패널을 닫을 때 연 단추가 남아 있으면 그곳으로 초점을 돌려야 한다(SHALL).

#### Scenario: 주제를 연다

- **WHEN** 무엇·어떻게·언제·주의와 그림이 있는 칸 주제를 연다
- **THEN** 오른쪽 패널에 있는 구역만 그 차례로 보이고 그림은 언제와 주의 사이에 있다
- **AND** 창 폭이 767px 이하이면 패널이 아래에서 올라온다. 본문의 링크를 일반 클릭하면 패널을 닫고 Ctrl·⌘ 클릭이면 이 닫기 처리를 건너뛴다

#### Scenario: 글이 없는 주제

- **WHEN** 도움말 글이 없는 주제를 연다
- **THEN** 그 칸의 한 줄 설명만 보이고, 그것도 없으면 더 볼 설명이 없다고 한다

#### Scenario: 빈 화면의 자세히

- **WHEN** 화면 제목의 ⓘ와 같은 주제를 가진 빈 화면이 함께 보인다
- **THEN** 빈 화면에는 자세히가 없고, 주제가 다르면 있다

#### Scenario: 도움말 칸이 있는 설정 화면

- **WHEN** 오른쪽 도움말 칸이 붙은 설정 화면에서 ⓘ를 누른다
- **THEN** 떠 있는 패널을 열지 않고 칸에 맡긴다
- **AND** 대화상자 안의 ⓘ이면 패널이 그 위에 뜬다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 메뉴는 할 일 네 묶음과 아래에 고정된 관리로 나뉜다 | `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::ADMIN_GROUP` `web/src/layout/Sidebar.tsx::NavTree` `web/src/layout/UserMenu.tsx::UserMenu` | `web/src/layout/AppLayout.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 메뉴는 볼 수 있는 화면만 잇는다 | `web/src/layout/nav.ts::pageVisible` `web/src/layout/nav.ts::visibleItems` `web/src/layout/nav.ts::visibleGroups` `web/src/layout/nav.ts::itemHome` `web/src/layout/menuGate.ts::useMenuGate` `web/src/layout/nav.ts::readsAudit` `web/src/activity/ActivityPage.tsx::ActivityPage` `web/src/auth/permissions.ts::perObject` `web/src/App.tsx` `web/src/roleMenus/RoleMenus.tsx::useRoleMenus` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::HiddenMenus::checked` `web/src/roleMenus/RoleMenus.tsx::normal` `web/src/roleMenus/RoleMenus.tsx::usePresentMenus` `web/src/roleMenus/RoleMenus.tsx::RoleMenus` `web/src/permissions/RolesPage.tsx::RolesPage` `web/src/layout/nav.ts::itemPresent` `web/src/layout/AppLayout.tsx::PhoneTabBar` | `web/src/layout/nav.test.ts` `web/src/layout/AppLayout.test.tsx` `web/src/roleMenus/RoleMenus.test.tsx` `crates/orbivisor-api/tests/settings.rs::hidden_menus_are_checked_admin_only_and_wait_for_the_feature` | 시험 |
| 클러스터에 없는 기능은 메뉴에서만 빠진다 | `web/src/layout/menuGate.ts::useMenuGate` `web/src/layout/nav.ts::visibleItems` `web/src/layout/PageTabs.tsx::areaTabs` | `web/src/usage/UsagePage.test.tsx` `web/src/kubernetes/chip.test.tsx` `web/src/routes.test.tsx` | 시험 |
| 지금 항목은 주소에 맞는 가장 긴 앞부분으로 정한다 | `web/src/layout/nav.ts::placeOf` `web/src/layout/Sidebar.tsx::NavTree` `web/src/layout/Sidebar.tsx::RailNav` `web/src/layout/nav.ts::navOf` `web/src/layout/nav.ts::isCurrentItem` | `web/src/layout/nav.test.ts` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 메뉴는 보지 않은 경보와 실패를 점으로 알린다 | `web/src/layout/badges.ts::useNavBadges` `web/src/layout/badges.ts::recentFailures` `web/src/layout/badges.ts::unseenAlerts` `web/src/layout/badges.ts::markFailuresSeen` `web/src/layout/badges.ts::markAlertsSeen` `web/src/layout/Sidebar.tsx::BadgeCount` `web/src/layout/Sidebar.tsx::ItemLink` | `web/src/layout/AppLayout.test.tsx` | 시험 |
| 메뉴를 접은 상태는 사용자마다 기억한다 | `web/src/layout/Sidebar.tsx::readRail` `web/src/layout/Sidebar.tsx::useRail` | `web/src/layout/AppLayout.test.tsx` `web/src/layout/HeaderTools.test.tsx` | 시험 |
| 접은 메뉴는 묶음마다 항목 창을 연다 | `web/src/layout/Sidebar.tsx::RailGroup` `web/src/layout/Sidebar.tsx::RailItem` `web/src/layout/Sidebar.tsx::RailNav` | `web/src/layout/AppLayout.test.tsx` | 시험 |
| 낮은 창에서는 지금 묶음과 하나만 펼친다 | `web/src/layout/Sidebar.tsx::NavTree` `web/src/layout/Sidebar.tsx::NavSection` `web/src/layout/Sidebar.tsx::SHORT` | `web/src/layout/AppLayout.test.tsx` | 시험 |
| 휴대폰 폭에서는 아래 탭 막대와 메뉴 서랍을 쓴다 | `web/src/layout/AppLayout.tsx::PhoneTabBar` `web/src/layout/AppLayout.tsx::MobileNav` | `web/src/layout/AppLayout.test.tsx` | 시험 |
| 화면 탭은 한 항목의 어느 화면에서나 같다 | `web/src/layout/PageTabs.tsx::areaTabs` `web/src/layout/PageTabs.tsx::PageTabs` `web/src/layout/nav.ts::onListPage` | `web/src/layout/pageTabs.test.ts` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 한 화면의 보기는 주소의 `tab`으로 바뀐다 | `web/src/layout/pageViews.ts::viewHref` `web/src/layout/pageViews.ts::usePageViews` `web/src/layout/PageTabs.tsx::PageViewsBar` | `web/src/layout/pageViews.test.ts` `web/src/images/DiskImagesView.test.tsx` `web/src/storage/kinds/KindGuide.test.tsx` | 시험 |
| 이동 경로는 묶음부터 지금 자원까지 보인다 | `web/src/layout/nav.ts::placeOf` `web/src/layout/nav.ts::crumbsOf` `web/src/layout/Breadcrumbs.tsx::Breadcrumbs` | `web/src/layout/nav.test.ts` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 탭과 제목과 이동 경로의 끝은 같은 이름이다 | `web/src/layout/nav.ts::pageTitleKey` | `web/src/layout/naming.test.tsx` | 시험 |
| 볼 수 없는 화면은 권한이 없다고 알린다 | `web/src/layout/AppLayout.tsx::AppLayout` `web/src/layout/nav.ts::hitVisible` `web/src/layout/nav.ts::isLegacyPath` `web/src/layout/useCanOpen.ts::useCanOpen` | `web/src/layout/useCanOpen.test.tsx` `web/src/layout/AppLayout.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 화면이 바뀌면 초점을 새 제목으로 옮긴다 | `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/routes.test.tsx` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 받지 못한 화면은 새 버전으로 안내한다 | `web/src/layout/RouteError.tsx::RouteError` `web/src/layout/RouteError.tsx::isChunkError` `web/src/layout/RouteError.tsx::onPreloadError` `web/src/layout/RouteError.tsx::NavProgress` `web/src/main.tsx` | `web/src/routes.test.tsx` `web/src/layout/RouteError.test.tsx` | 시험 |
| 화면의 다른 오류는 틀을 남기고 짧게 알린다 | `web/src/layout/RouteError.tsx::RouteError` `web/src/App.tsx::appRoutes` | `web/src/layout/RouteError.test.tsx` | 시험 |
| 실시간 연결이 끊기면 본문 위에 알린다 | `web/src/layout/AppLayout.tsx::OfflineBanner` `web/src/layout/AppLayout.tsx::LiveBadge` | `web/src/layout/OfflineBanner.test.tsx` | 시험 |
| 옛 주소는 질의를 이어 새 주소로 넘긴다 | `web/src/layout/nav.ts::LEGACY_REDIRECTS` `web/src/layout/nav.ts::legacyTarget` `web/src/layout/Redirect.tsx::Redirect` `web/src/App.tsx::appRoutes` | `web/src/routes.test.tsx` `web/src/layout/nav.test.ts` `web/src/inventory/InventoryPage.test.tsx` | 시험 |
| 없는 주소는 찾을 수 없다고 알린다 | `web/src/pages/NotFoundPage.tsx::NotFoundPage` `web/src/App.tsx::appRoutes` | `web/src/App.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 만들기 단추는 만들 것이 있을 때만 있다 | `web/src/layout/HeaderTools.tsx::CreateMenu` `web/src/layout/create.ts::createItems` | `web/src/layout/HeaderTools.test.tsx` `web/src/layout/create.test.ts` | 시험 |
| 만들기 판은 만들 수 있는 종류를 묶음으로 보인다 | `web/src/composer/Launcher.tsx::Launcher` `web/src/composer/Launcher.tsx::matchScore` `web/src/composer/catalog.ts::CATALOG` `web/src/composer/catalog.ts::allowedEntries` `web/src/composer/catalog.ts::similarHref` `web/src/composer/recent.ts::readCreated` | `web/src/layout/HeaderTools.test.tsx` `web/src/composer/recent.test.ts` | 시험 |
| 클러스터 전환은 열 때 원격 목록을 읽는다 | `web/src/layout/HeaderTools.tsx::ClusterSwitch` `web/src/auth/permissions.ts::kindPrivilege` | `web/src/layout/HeaderTools.test.tsx` `web/src/layout/AppLayout.test.tsx` | 시험 |
| `g` 다음 키는 1초 안에 눌러야 옮겨 간다 | `web/src/lib/shortcuts.ts::createSequence` `web/src/lib/shortcuts.ts::SEQUENCE_MS` `web/src/layout/AppLayout.tsx::GO_TARGETS` | `web/src/lib/shortcuts.test.ts` `web/src/layout/HeaderTools.test.tsx` | 시험 |
| 한 글자 단축키는 글을 쓰는 곳에서 받지 않는다 | `web/src/lib/shortcuts.ts::useShortcuts` `web/src/lib/shortcuts.ts::isTyping` `web/src/lib/shortcuts.ts::dialogOpen` `web/src/lib/shortcuts.ts::dndHeld` `web/src/lib/shortcuts.ts::letterKey` | `web/src/layout/HeaderTools.test.tsx` `web/src/lib/shortcuts.test.ts` | 시험 |
| 단축키 도움말은 단축키 표를 묶음으로 보인다 | `web/src/layout/ShortcutsHelp.tsx::ShortcutsHelp` `web/src/lib/shortcuts.ts::SHORTCUTS` `web/src/lib/shortcuts.ts::keyLabel` | `web/src/layout/HeaderTools.test.tsx` `web/src/lib/shortcuts.test.ts` | 시험 |
| 모양 설정은 브라우저에 남고 바로 바뀐다 | `web/src/lib/density.tsx::DensityProvider` `web/src/lib/theme.tsx::ThemeProvider` `web/src/i18n/index.ts::setLanguage` `web/src/lib/prefs.ts::readPref` `web/src/layout/UserMenu.tsx::UserMenu` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts` | `web/src/layout/AppLayout.test.tsx` `web/src/lib/density.test.tsx` `web/src/lib/prefsSync.test.ts` | 시험 |
| 옛 판이 남긴 메뉴 기억은 옮기거나 지운다 | `web/src/layout/AppLayout.tsx::useMenuChangedNotice` `web/src/layout/Sidebar.tsx::dropLastTabs` `web/src/lib/prefs.ts::readUserPref` | `web/src/layout/AppLayout.test.tsx` | 시험 |
| 제목 옆의 정보 단추로 화면 안내를 연다 | `web/src/components/PageHeader.tsx::PageHeader` `web/src/help/pageTopic.ts::useRegisterPageTopic` `web/src/guide/PageLesson.tsx::PageHelp` `web/src/guide/PageLesson.tsx::StepRow` `web/src/guide/steps.ts::GUIDE_STEPS` `web/src/guide/steps.ts::newestImageVm` `web/src/guide/path.ts::chapterOf` `web/src/guide/manualEntry.tsx::openManual` | `web/src/guide/PageLesson.test.tsx` `web/src/help/HelpPanel.test.tsx` | 시험 |
| 도움말은 패널 하나에 정해진 차례로 보인다 | `web/src/help/HelpPanel.tsx::HelpPanel` `web/src/help/HelpBody.tsx::HelpBody` `web/src/help/help.ts::openHelp` `web/src/help/pageTopic.ts::useIsPageTopic` `web/src/components/InfoButton.tsx::InfoButton` `web/src/components/EmptyState.tsx::EmptyState` | `web/src/help/HelpPanel.test.tsx` `web/src/guide/PageLesson.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 61(설계 `docs/superpowers/specs/2026-11-18-ui-ux-redesign-design.md`)이 평평하던 메뉴를 영역으로 묶고 만들기 단추와 단축키를 넣었다. 계획
    77(설계 `2026-11-27-ux-overhaul-design.md`)이 두 단 메뉴와 `nav.ts`의 표 하나로, 계획 80(설계 `2026-11-30-ui-renewal-design.md`)이 아래에
    고정된 관리와 휴대폰 탭 막대로 바꿨다.
  - 계획 85(진단 `2026-12-02-screen-audit.md`)가 이동 경로와 이름 규칙을, 만들기 개편(계획 문서 `docs/superpowers/plans/2026-12-06-create-ux.md`)이
    만들기 판을, 계획 110(설계 `2026-12-16-ux-redesign-design.md`)이 활동·화면의 보기·설명 감추기·없는 GPU 감추기를, 계획 116이 어디서나 같은
    화면 탭과 이미지 한 화면, "이 화면" 안내(설계 `2026-12-17-operator-experience-design.md`)를 더했다. 도움말 패널은 계획 77-4가 넣었다.
  - 옛 주소는 계획 80-7(이전·가져오기), 83(폴더), 85-4(클러스터), 90(원격 연결), 116(ISO), 119(라이선스)가 하나씩 더했다. 계획 87-5·88-10·110-4가
    사용량·쿠버네티스·GPU의 조건을 더했다.
  - 계획 195에서 스토리지에 버킷을 추가했다. 계획 201에서 관리 묶음을 관리자 전용으로 바꾸고 권한과 메뉴 편집을 통합했다. 안내는 제목 옆 ⓘ에서 연다. 설명을 감추는 설정과 맵의 키 묶음은 없어졌다.
- **실기 확인**: 계획 80과 110은 실험실에 배포해 화면을 봤다고 적었다. 계획 83과 85는 배포 뒤 화면 확인을 빈 칸으로
    남겼지만 그 예는 공간·VM·작업·노드·풀 화면이고 이 틀의 규칙이 아니어서 `(실기 미확인)`을 붙이지 않았다.
    계획 80은 폭·언어·테마마다의 전체 스크린샷 비교를 다음으로 넘겼다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md`의 메뉴 표에는 관리가 라이선스를 포함한 다섯 항목이다. `web/src/layout/nav.ts::GROUPS`에는 네 항목이고 라이선스는 설정 안에 있다.
  - 같은 절의 "숫자·점" — 경보 옆에 울리는 경보 수가 보인다 — 점이고 수는 가리킬 때의 글에만 있으며 본 경보는 세지 않는다.
    `web/src/layout/Sidebar.tsx::BadgeCount`
  - 같은 절의 메뉴 표·"원격"·"옛 주소" — 원격 연결은 보호 묶음의 `/remotes/-manage` 탭이고, `/settings/remotes`는 그리로, `/activity`는 `/tasks`로
    넘긴다 — 원격 연결은 관리 › 전체 클러스터의 `/fleet/connections`이고 두 옛 주소가 그리로 간다. `/activity`는 활동 화면이다.
    `web/src/layout/nav.ts::LEGACY_REDIRECTS` (`docs/guide/backup.md`의 같은 갈래는 대장 `D-476`)
  - 같은 절의 메뉴 표 — 사용량, 쿠버네티스, 장애 미리보기(`/ha-preview`), 설정의 상태 백업(`/settings/state-backup`)이 없다 — 메뉴 표에 있다(상태 백업은
    같은 안내서의 설정 절을 다룬 `D-460`과 같은 갈래). `web/src/layout/nav.ts::GROUPS`
  - 같은 절 — 묶음 머리는 접는 단추가 아니다 — 창 높이 879px 이하에서는 접기 단추다. `web/src/layout/Sidebar.tsx::NavSection`
  - 같은 절의 "창 높이"와 "이동 경로" — 960px 이하에서 한 줄이 28px이고 위 메뉴는 16개이며, 768px보다 좁으면 마지막 둘만 보인다 — 한 줄은 26px이고 위 메뉴는 최대 17개이며, 좁으면 마지막
    하나와 위 단계로 가는 단추만 보인다. `web/src/layout/Sidebar.tsx::ItemLink`, `web/src/layout/Breadcrumbs.tsx::Breadcrumbs`
  - ‘설명 끄기’와 ‘내 화면 설정’ 절에는 안내를 감추는 선택이 남아 있지만 `web/src/layout/UserMenu.tsx::UserMenu`에서 이 기능이 빠졌다. `Q-2044`의 단추와 표시 불일치도 더는 해당하지 않는다.
  - 같은 문서의 휴대폰과 당직 보기·단축키·한계 — 아래 막대와 `g` `a`는 작업으로 가고 마지막 탭을 기억한다 — 둘 다 활동으로 가고, 옛 마지막 탭의
    기억은 지운다. `web/src/layout/AppLayout.tsx::PhoneTabBar`, `web/src/layout/Sidebar.tsx::dropLastTabs`
  - 같은 문서의 머리줄 — 실시간 표시가 있고 만들기 판의 종류는 28가지다 — 실시간 표시는 화면 읽기 프로그램에만 있고 종류는 30가지다.
    `web/src/layout/AppLayout.tsx::LiveBadge`, `web/src/composer/catalog.ts::CATALOG`
  - 같은 안내서의 사용자·권한 탭은 역할·권한 다음이 영역이다. `web/src/layout/nav.ts::GROUPS`는 영역 다음에 역할·권한을 둔다.
  - 같은 문서의 메뉴 "내 것은 사용자 메뉴에"와 머리줄 — 사용자 메뉴는 오른쪽 위이고 머리줄에 도우미 단추가 없다 — 768px 이상에서는 왼쪽 메뉴의 맨 아래이고(메뉴 절
    첫머리는 맞다) 만들기 다음에 도우미와 도움말 단추가 있다. `web/src/layout/AppLayout.tsx::AppLayout`
  - 같은 문서의 메뉴 "권한" — 루트에서 읽을 수 없으면 보안 그룹 항목을 숨긴다 — 객체마다 거르는 종류라 누구에게나 방화벽이 보인다.
    `web/src/auth/permissions.ts::perObject`
  - 같은 문서의 메뉴 "상세 화면은 그 항목에 속한다" — 이동 경로가 이전 › 이전·가져오기이고 `/remotes/dr`은 원격 클러스터·복제다 — 가상 머신 › 이전·가져오기와 복제·재해
    복구다(개요 › 폴더는 `D-650`). `web/src/layout/nav.ts::GROUPS`
  - 화면 설명 절은 시작 단계마다 바로 가기가 있다고 쓴다. `web/src/guide/PageLesson.tsx::StepRow`는 완료한 일, 권한이 없는 일, 같은 화면의 만들기와 목적지 없는 일에는 링크를 붙이지 않는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 버킷 탭과 루트 권한이 없는 사용자의 조합, 옛 권한 주소의 질의·해시 보존, 각 화면의 링크 표시까지는 코드로 확인했다. `useCanOpen` 시험은 링크 허용 여부를 직접 확인한다.
  - 클러스터에 없는 기능은 메뉴에서만 빠진다: "노드를 읽을 수 없다", "VM 목록을 아직 모른다". "계량을 모르는 노드"는 메뉴 표의 갈래만 단언하고 노드의 `features`를 세는
    `useMenuGate`는 단언하지 않는다.
  - 진단을 열었을 때 접은 메뉴와 휴대폰 아래 막대의 표시. 시험은 넓은 화면에서 대상 네 종류의 메뉴와 이동 경로를 본다.
  - 지금 항목은 주소에 맞는 가장 긴 앞부분으로 정한다: "메뉴의 항목이 아닌 화면"(`/settings/tokens`가 내 계정에 드는 것은 시험이 본다).
  - 메뉴를 접은 상태는 사용자마다 기억한다: 저장된 값으로 다시 여는 것(시험은 저장된 값만 본다).
  - 탭과 제목과 이동 경로의 끝은 같은 이름이다: "설정의 첫 화면"의 목차 이름(제목과 이동 경로는 시험이 본다).
  - 받지 못한 화면은 새 버전으로 안내한다: "늦게 받는 화면을 주소로 바로 연다", 알림을 저절로 지우지 않는 것.
  - 없는 주소는 찾을 수 없다고 알린다: 홈 링크와 메뉴가 남는 것, "아는 항목 아래의 모르는 주소".
  - 만들기 판은 만들 수 있는 종류를 묶음으로 보인다: `?from=` 주소는 시험이 `similarHref`를 바꿔 끼운 값으로 보고 실제 함수는 코드로 봤다. 권한이 없어진 종류의 기록.
  - 화면 안내에서 장으로 이동하는 동작, 단계별 권한이 없는 경우와 목록을 읽지 못하는 경우.
  - 도움말은 패널 하나에 정해진 차례로 보인다: 구역의 차례, 닫은 뒤의 초점, 링크 클릭과 좁은 창의 자리, "글이 없는 주제", "도움말 칸이 있는 설정 화면".
  - 메뉴는 보지 않은 경보와 실패를 점으로 알린다: "끝난 시각이 없는 실패", "공간 항목", "같은 항목의 다른 화면". "본 뒤"는 본 것으로 두는 함수를 시험이 직접 부른다. 두 화면이 그
    함수를 부르는 것은 코드로 봤다(`web/src/activity/ActivityPage.tsx`, `web/src/alerts/AlertsPage.tsx`).
  - 이동 경로는 묶음부터 지금 자원까지 보인다: "휴대폰 폭"은 단추와 그 표시 조건(클래스)만 단언한다. `-new`의 이름, 백업 이름.
  - 볼 수 없는 화면은 권한이 없다고 알린다: "권한을 읽기 전". "옛 주소"는 옛 주소인지의 판정만 단언한다.
  - 화면이 바뀌면 초점을 새 제목으로 옮긴다: "첫 화면과 질의만 바뀐 때"와 이동 경로를 알리는 것.
  - 화면의 다른 오류는 틀을 남기고 짧게 알린다: "틀이 던진 오류", 메뉴와 머리줄이 남는 것(시험은 오류 화면만 그린다. 받지 못한 화면에서는 남는 것을 단언한다).
  - 클러스터 전환은 열 때 원격 목록을 읽는다: "이 클러스터를 고른다", "원격이 없다", 1024px의 폭, 관리자가 아닐 때 원격을 요청하지 않는 것.
  - `g` 다음 키는 1초 안에 눌러야 옮겨 간다: "정한 글자" 가운데 화면이 열리는 것까지 보는 시험은 `v`·`n`·`d`·`a`뿐이다. `i`·`c`·`s`는 단축키의 id까지만 보고
    `h`·`b`는 표로만 확인했다. "볼 수 없는 항목".
  - 한 글자 단축키는 글을 쓰는 곳에서 받지 않는다: 끌어 놓을 것을 들고 있는 동안, 입력 칸에 초점을 둔 채의 ⌘J(시험은 서랍이 열린 채 닫는 것까지 본다). 목록 단축키는 공용 표가
    따로 듣고 들고 있는지 보지 않는다(`data-table`).
  - 단축키 도움말에서 지도 묶음이 빠지고 네 묶음만 나오는 결과.
  - 모양 설정은 브라우저에 남고 바로 바뀐다: 테마와 언어의 처음 값, 저장소가 쓰기를 막을 때, "운영체제의 밝기", "사용자 메뉴의 자리".
  - 옛 판이 남긴 메뉴 기억은 옮기거나 지운다: "사용자별이 아니던 기억", "마지막 탭 기억".
- **다루지 않는 것**:
  - 매뉴얼 목차와 본문, 상태별 설명 — `screen-learning`
  - 명령 팔레트(⌘K, 메뉴 맨 위의 찾기 단추가 여는 것)와 즐겨찾기·최근 — `command-palette`, 홈 `/` — `home-dashboard`·`home-usage`·`home-nodes`,
    상태 띠·지금 처리할 것·지난 24시간·활동 `/activity` — `home-attention`, 인프라 맵 `/?map=1`과 조작 — `infra-map`, 목록의 찾기·단축키와 `?create=1` — `data-table`, 데몬이
    웹 파일을 내주는 것 — `web-assets`
  - 메뉴가 여는 화면의 내용 — 그 화면을 가진 capability. 설정의 목차와 옛 카드 주소 — `settings-ui`, 폴더 화면이 열리는 조건과 옛 폴더 상세 주소
    `/vm-folders/:id` — `inventory-view`
  - 감사 화면의 권한 안내 — `audit-log`, 콘솔 화면에서 탭과 단축키를 빼는 것 — `vm-console`, 원격에 들어간 화면과 그 이동 경로, 거기서 만들기 단추가 없는 것 —
    `fleet-remote-screens`
  - 종의 수와 알림 센터 — `tasks`, 도우미 단추와 서랍 — `ai-chat`(⌘J를 받는 때는 여기), 만들기 판의 "도우미에게 말로 설명하기" — `ai-proposals`, 복구 보류 띠 —
    `cluster-restore`
  - 비밀번호 바꾸기와 외부 사용자에게 그 메뉴가 없는 것 — `users`, 로그아웃과 로그인 화면 — `login-sessions`, 끊김을 알아채고 다시 잇는 것 — `watch-stream`
  - 넓은 설정 화면의 도움말 칸 — `settings-ui`, 도움말과 안내의 글 — 그 화면을 가진 capability, `/diagnose`의 대상 권한 — `diagnose`
  - VM 만들기 화면 — `vm-create-wizard`, 만들기 창의 칸 — 그 자원을 가진 capability
- **남은 의문** — 아래는 현재 코드 대조이고 이전 판에서의 [모의 재현](../../reviews/1100a375/reproduction.md)과 구분한다.
  - 결함 의심 `Q-2042` — 초안을 만든 뒤 설정 조회 결과가 바뀌면 이전 초안 전체를 최신 리비전으로 저장할 수 있다. 역할별 변경이 서로 덮일 수 있다(`web/src/roleMenus/RoleMenus.tsx::useRoleMenus`, `web/src/settings/save.ts::patchSettings`).
  - 결함 의심 `Q-2043` — 현재 클러스터에서 잠시 숨은 항목과 달리 웹 메뉴 표에 없는 다른 판의 id는 정규화에서 빠진다. 다른 역할만 편집해도 전체를 저장하므로 해당 id가 지워질 수 있다(`web/src/roleMenus/RoleMenus.tsx::normal`).
  - 결함 의심: 만들기 단추가 있는지를 만들기 판보다 좁은 표로 정한다. 지금 동작 — 단추는 VM·가져오기·스토리지 풀·네트워크·백업 일정·이미지·ISO의 권한만 보고
    판은 30가지를 본다. 그래서 흐름 관측(`network.flows`), 백업 저장소(루트 `storage.config`), 경보 규칙(루트 `alert.manage`)의 권한만 받은 사용자는 판이 보여 줄 종류가 있어도 단추가
    없고 `c`도 듣지 않는다. 의심하는 까닭 — `CreateMenu`의 주석은 만들 수 있는 것이 하나도 없으면 단추가 없다고 하고 안내서는 viewer에게만 없다고 한다. 앵커 —
    `web/src/layout/HeaderTools.tsx::CreateMenu`, `web/src/layout/create.ts::CREATE_ITEMS`, `web/src/composer/catalog.ts::allowedEntries`.
  - 결함 의심: 메뉴가 바뀌었다는 알림이 없는 자리를 가리킨다. 지금 동작 — 알림 글은 감사 로그와 구독이 메뉴 아래의 관리에 있다고 한다. 의심하는 까닭 — 감사 로그는 개요 ›
    활동의 탭이고 구독(지금은 라이선스)은 설정 안에 있다. 앵커 — `web/src/layout/AppLayout.tsx::useMenuChangedNotice`, `web/src/layout/nav.ts::GROUPS`.
  - 의문: 활동의 점이 여는 목록에 그 실패가 없을 수 있다. 점은 Task가 끝난 시각으로, 활동 화면은 만든 시각으로 24시간을 재므로 24시간 넘게 돌다 실패한 Task는 점만
    켠다. 접은 메뉴의 항목 창은 실패만 거르는 주소로 가지도 않는다. 앵커 — `web/src/layout/badges.ts::recentFailures`,
    `web/src/activity/ActivityPage.tsx::ActivityPage`, `web/src/layout/Sidebar.tsx::RailGroup`.
  - 의문: 본 실패와 본 경보의 기억이 사용자별이 아니라 브라우저에 하나다. 같은 브라우저에서 다른 사용자가 화면을 열면 그 뒤 사용자의 점도 꺼지고, 이미 열린 다른
    탭은 따르지 않는다. 종의 읽음 기록은 다른 탭도 따른다(`tasks`). 앵커 — `web/src/layout/badges.ts::markFailuresSeen`, `web/src/layout/badges.ts::markAlertsSeen`.
  - 결함 의심: DR 실행 화면의 이동 경로가 없는 주소로 잇는다. 지금 동작 — `/dr-runs/<id>`의 복제·재해 복구 칸과 휴대폰의 돌아가는 단추가 `/dr-runs`로 가는데 그 화면도 넘기기도 없어
    페이지를 찾을 수 없다고 나온다. 의심하는 까닭 — 같은 꼴의 `/imports`·`/vmware-migrations`는 넘기기가 있다. 앵커 — `web/src/layout/nav.ts::crumbsOf`, `web/src/App.tsx::appRoutes`.
  - 결함 의심: 로그인 화면의 조각을 받지 못하면 앱의 오류 화면이 나오지 않는다. 지금 동작 — `/login`은 늦게 받는데 그 경로와 위에 `errorElement`가 없다. 의심하는 까닭 — `RouteError`의
    주석은 라우터의 기본 화면을 보이지 않는다고 한다(기본 동작은 저장소 밖의 사실). 앵커 — `web/src/App.tsx::appRoutes`.
  - 결함 의심: 클러스터 전환이 원격 목록 읽기 실패를 알리지 않는다. 지금 동작 — 실패하면 원격 제목 아래가 빈다. 의심하는 까닭 — 읽는 중과 원격 없음은 글이 있다. 앵커 —
    `web/src/layout/HeaderTools.tsx::ClusterSwitch`.
  - 결함 의심: 새 경보 규칙 주소의 이동 경로가 주소 조각을 보인다. 지금 동작 — `/alerts/rules/-new`의 끝 칸이 `rules`다. 의심하는 까닭 — 다른 만들기 주소는 새로 만들기라고 한다. 앵커 —
    `web/src/layout/nav.ts::crumbsOf`.
  - 의문: 메뉴의 점이 경보나 Task를 읽지 못한 것과 없는 것을 가르지 않는다. 읽기가 실패하면 0으로 세어 점이 없다. 앵커 — `web/src/layout/badges.ts::useNavBadges`.
  - 화면 조각을 받지 못한 까닭은 오류 글로만 가린다. 망이 끊겨 같은 글이 나면 그때도 새 버전이 있다고 안내한다(브라우저의 글은 저장소 밖의 사실). `web/src/layout/RouteError.tsx::isChunkError`.
  - 메뉴와 화면이 같은 권한 판정을 쓰게 된 감사 로그는 대장 `Q-843`(`audit-log`), 메뉴와 주소가 함께 막는 보안 점검은 `Q-869`(`security-baseline`), 자원 하나에만 권한이
    있는 사용자에게 공간 항목이 없는 것은 `Q-821`(`inventory-view`)이다.
