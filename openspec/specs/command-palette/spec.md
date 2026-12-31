# command-palette

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 web · 계보 계획 61, 62, 70, 77, 78, 80, 83, 84, 87, 88, 110, 195, 200, 201 · 안내서 `docs/guide/web-ui.md#명령-팔레트`

## Purpose

명령 팔레트는 웹 어디서나 입력 칸 하나로 리소스, 화면, 명령, VM 동작을 찾아 여는 창이다. 이미 받은 목록에서만 찾고, 실수로 VM이 멈추거나
옮겨지지 않게 확인이 필요한 동작은 확인 대화상자까지만 연다. 즐겨찾기와 최근에 본 리소스를 사용자 설정으로 동기화해 팔레트와 다른 화면에 내준다.

## Requirements

### Requirement: 팔레트는 단축키와 찾기 단추로 열고 닫는다

웹은 ⌘K나 Ctrl+K를 누르거나 찾기 단추를 누르면 명령 팔레트를 열고, 열린 채 같은 키를 다시 누르면 닫아야 한다(SHALL).

#### Scenario: Ctrl+K로 연다

- **WHEN** 홈에서 Ctrl+K를 누른다
- **THEN** 이름이 "명령 팔레트"인 대화상자가 열리고 초점은 빈 입력 칸에 있다

#### Scenario: 찾기 단추로 열고 ⌘K로 닫는다

- **WHEN** "검색 또는 명령" 단추로 연 뒤 ⌘K를 누른다
- **THEN** 팔레트가 닫힌다

#### Scenario: 다른 대화상자가 열려 있다

- **GIVEN** VM 정지를 묻는 확인 대화상자가 열려 있다
- **WHEN** ⌘K를 누른다
- **THEN** 팔레트가 열리지 않는다

#### Scenario: 끌어 놓기로 부품을 들고 있다

- **WHEN** 키보드로 부품을 든 채 ⌘K를 누른다
- **THEN** 팔레트가 열리지 않는다

#### Scenario: 글을 쓰는 칸 안

- **WHEN** 목록의 찾기 칸에 글을 쓰다가 ⌘K를 누른다
- **THEN** 한 글자 단축키와 달리 팔레트가 열린다

### Requirement: 고르지 않고 닫으면 초점을 연 곳으로 돌려준다

웹은 항목을 실행하지 않고 팔레트를 닫으면 팔레트를 열 때 초점이 있던 요소로 초점을 돌려야 한다(SHALL).

#### Scenario: Esc로 닫는다

- **GIVEN** 계정 단추에 초점을 둔 채 Ctrl+K로 팔레트를 열었다
- **WHEN** Esc를 누른다
- **THEN** 팔레트가 닫히고 초점이 계정 단추에 있다

### Requirement: 볼 수 있는 리소스만 찾는다

팔레트는 서버가 이 사용자에게 준 목록에 있는 VM, 노드, 스토리지 풀, 볼륨, 네트워크, 보안 그룹, 백업 일정, HA 그룹, 폴더만 결과로 보여야
한다(SHALL).

#### Scenario: 다른 폴더의 VM

- **GIVEN** 사용자가 `/teamA`만 볼 수 있고 `a1`은 그 안에, `b1`은 `/teamB`에 있다
- **WHEN** 팔레트에 `b1`을, 이어 `a1`을 친다
- **THEN** `b1`은 나오지 않고 `a1`은 "가상 머신" 묶음에 나온다

#### Scenario: 노드를 읽을 수 없는 사용자

- **GIVEN** 루트 `cluster.read`가 없고 위임받은 노드도 없다
- **WHEN** VM 이름을 친다
- **THEN** VM 줄에 상태는 보이지만 노드 이름은 없고 "노드" 묶음도 없다

### Requirement: 이미 받은 자료에서만 찾는다

팔레트는 웹이 실시간으로 받아 둔 목록과 이 창의 캐시에 남아 있는 게스트 정보에서만 찾고, 입력에 따라 찾기 요청을 서버로 보내지 않아야
한다(SHALL).

#### Scenario: 게스트 정보를 받지 않은 VM

- **GIVEN** VM `db`가 DHCP로 `10.0.0.40`을 받았고 이 창은 `db`의 게스트 정보를 받은 적이 없다
- **WHEN** `10.0.0.40`을 친다
- **THEN** `db`가 나오지 않는다

#### Scenario: 게스트 정보를 받은 VM

- **GIVEN** 같은 VM의 게스트 정보가 이 창의 캐시에 있다
- **WHEN** `10.0.0.40`을 친다
- **THEN** `db`가 나온다

### Requirement: 리소스 항목은 종류마다 정한 화면을 연다

팔레트는 VM 줄에 상태, 노드, 첫 IPv4 주소를, 노드 줄에 API 주소를 이름과 함께 보이고, VM, 노드, 보안 그룹 항목을 고르면 그 상세 화면을, 폴더
항목을 고르면 그 폴더를 고른 공간 화면을, 볼륨과 백업 일정과 HA 그룹 항목을 고르면 그 종류의 목록 화면을 열어야 한다(SHALL).

#### Scenario: VM

- **WHEN** `web-`을 치고 첫 줄 `web-db`에서 Enter를 누른다
- **THEN** 팔레트가 닫히고 주소가 `/vms/web-db`다

#### Scenario: 폴더

- **WHEN** `sub`를 치고 "폴더" 묶음의 `/teamA/sub`를 누른다
- **THEN** 주소가 `/inventory?folder=<폴더 id>`다

#### Scenario: 상세 화면이 없는 종류

- **WHEN** 볼륨 `root`를 고른다
- **THEN** 주소가 `/volumes`다

#### Scenario: 이름 옆의 글

- **GIVEN** 관리자에게 `node1`에서 도는 VM `web`(고정 IP `10.0.0.21/24`)과 API 주소가 `10.0.9.2:8006`인 노드 `node2`가 보인다
- **WHEN** `web`을, 이어 `node2`를 친다
- **THEN** `web` 줄에는 "실행 중 · node1 · 10.0.0.21"이, `node2` 줄에는 `10.0.9.2:8006`이 흐리게 붙는다

### Requirement: 결과는 맞은 정도가 높은 차례다

팔레트는 한 묶음의 결과를 대소문자를 가리지 않고 이름이 정확히 같은 것, 앞부분이 맞는 것, 낱말의 앞부분이 맞는 것, 가운데가 맞는 것의
차례로 늘어놓고, 통째로 맞지 않는 여러 낱말의 입력은 모든 낱말이 맞을 때만 낱말 앞부분 이하의 점수로 받아야 한다(SHALL).

#### Scenario: 네 단계

- **WHEN** 이름이 `my-web`, `aweb`, `webserver`, `web`인 항목에서 `web`을 찾는다
- **THEN** `web`, `webserver`, `my-web`, `aweb` 차례다

#### Scenario: 여러 낱말

- **WHEN** "Create: Storage pool" 항목에 `create pool`과 `create ceph`를 견준다
- **THEN** `create pool`은 낱말 앞부분 점수로 맞고 `create ceph`는 맞지 않는다

#### Scenario: 이름 말고 맞은 낱말

- **GIVEN** VM `web`이 노드 `node-a`에 있다
- **WHEN** `node-a`를 친다
- **THEN** `web`도 맞지만 점수는 낱말 앞부분을 넘지 않는다

### Requirement: 점수가 같으면 즐겨찾기와 최근 항목이 앞이다

팔레트는 점수가 같은 결과에서 즐겨찾기를 먼저, 그다음 최근에 본 것을 최근 차례로, 나머지를 그 뒤에 두어야 한다(SHALL).

#### Scenario: 앞부분이 똑같이 맞는 넷

- **GIVEN** `web-4`는 즐겨찾기이고 `web-3`은 `web-2`보다 최근에 봤으며 `web-1`은 둘 다 아니다
- **WHEN** `web`을 찾는다
- **THEN** `web-4`, `web-3`, `web-2`, `web-1` 차례다

#### Scenario: 점수가 다르다

- **WHEN** 즐겨찾기인 `aweb`과 아닌 `web`에서 `web`을 찾는다
- **THEN** `web`이 앞이다

### Requirement: 묶음마다 여덟 개까지 보인다

팔레트는 입력이 있든 비었든 한 묶음에 8개까지만 보이고 넘친 묶음이 다른 묶음의 자리를 줄이지 않아야 한다(SHALL).

#### Scenario: VM이 열둘 맞는다

- **WHEN** VM 12개와 노드 1개가 맞는 입력을 친다
- **THEN** "가상 머신" 묶음에 8개, "노드" 묶음에 1개가 보인다

#### Scenario: 빈 입력의 명령

- **WHEN** 관리자가 아무것도 치지 않은 팔레트를 본다
- **THEN** 명령 묶음에는 만들기 일곱과 "AI에게 묻기"만 있고, 테마와 로그아웃 같은 나머지 명령은 그 이름을 쳐야 나온다

### Requirement: 묶음의 차례는 정해져 있다

팔레트는 "AI에게 묻기" 줄을 뺀 결과 묶음을 즐겨찾기, 최근, 동작, 가상 머신, 노드, 스토리지 풀, 볼륨, 네트워크, 보안 그룹, 백업 일정, HA 그룹, 폴더, 이동, 명령의 차례로
놓고 빈 묶음은 보이지 않아야 한다(SHALL).

#### Scenario: VM 이름을 그대로 친다

- **GIVEN** 관리자가 볼 수 있는 VM `web`과 `web-db`가 있다
- **WHEN** `web`을 친다
- **THEN** `web`의 동작이 먼저, "가상 머신" 묶음의 `web`과 `web-db`가 그 뒤에 나오고 화살표 키도 그 차례로 옮긴다

### Requirement: IP와 MAC과 대역으로 찾는다

팔레트는 VM의 cloud-init 고정 IP, NIC의 MAC, 이미 받은 게스트 IP와 노드 API 주소의 호스트가 입력으로 시작하면 그 VM이나 노드를 찾고, 입력이
IPv4 CIDR이면 그 대역에 드는 주소를 가진 것을 찾아야 한다(SHALL).

#### Scenario: 고정 IP와 MAC

- **GIVEN** VM `web`의 cloud-init 고정 IP가 `10.0.0.21/24`, NIC의 MAC이 `52:54:00:aa:bb:cc`다
- **WHEN** `10.0.0.21`이나 `52:54:00:aa`를 친다
- **THEN** `web`이 나온다

#### Scenario: 주소의 가운데

- **WHEN** 같은 VM을 `0.0.21`로 찾는다
- **THEN** 맞지 않는다

#### Scenario: 대역

- **GIVEN** 노드의 API 주소는 `10.0.9.1:8006`과 `10.0.9.2:8006`이다
- **WHEN** `10.0.0.0/24`를 친다
- **THEN** `web`은 나오고 노드는 나오지 않는다

#### Scenario: 노드 주소

- **WHEN** `10.0.9.2`를 친다
- **THEN** 그 주소의 노드 `node2`가 나온다

### Requirement: 메뉴 항목과 화면 탭은 열 수 있는 것만 이동 항목으로 낸다

팔레트는 메뉴 지도의 항목, 화면 탭, 폴더 보기를 `묶음 › 항목 › 탭` 이름의 이동 항목으로 내되, 이 사용자의 권한으로 열 수 없는 항목과 화면 탭, 그리고
기능을 알리지 않는 노드가 있거나 레이블을 단 VM이 없어 메뉴에서 뺀 항목은 빼고, GPU를 알린 노드가 없어 메뉴에서 뺀 GPU 화면은 남겨야 한다(SHALL).

#### Scenario: 관리 묶음과 내 계정

- **WHEN** 루트 `cluster.admin`이 없는 운영자가 전체 클러스터·설정·사용자·권한·보안 패치 화면을 찾는다
- **THEN** 네 관리 항목과 탭은 이동 결과에 없다. 별도 내 계정의 토큰과 2단계 인증은 계속 찾을 수 있다

#### Scenario: 전역 역할로 숨긴 로컬 메뉴

- **WHEN** 해당 역할의 메뉴를 숨긴 뒤 이동할 화면을 검색한다
- **THEN** 숨긴 항목과 그 탭은 이동 결과에 나오지 않는다. 리소스 검색과 직접 주소의 접근 권한은 이 설정으로 바꾸지 않는다

#### Scenario: 화면 탭으로 간다

- **WHEN** 관리자가 `capacity planning`을 치고 "Infrastructure › Nodes & cluster › Capacity planning"을 누른다
- **THEN** 주소가 `/capacity-planning`이다

#### Scenario: 권한이 없는 화면

- **GIVEN** 폴더 권한만 있고 루트 `cluster.read`가 없는 사용자다
- **WHEN** `network`를 친다
- **THEN** 네트워크 목록 화면은 나오고 "SDN status"는 나오지 않는다

#### Scenario: GPU가 없는 클러스터

- **GIVEN** GPU를 알린 노드가 없어 메뉴에 GPU 탭이 없다
- **WHEN** 관리자가 `GPU`를 친다
- **THEN** "Nodes & cluster › GPU" 항목이 나온다

#### Scenario: 모든 노드가 계량을 알지 못한다

- **GIVEN** 기능 `metering`을 알리지 않는 노드가 하나 있다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 사용량 화면의 이름을 친다
- **THEN** 메뉴와 마찬가지로 이동 항목이 없다

#### Scenario: 쿠버네티스로 쓰는 VM이 없다

- **GIVEN** 레이블 `k8s.orbivisor.io/cluster`를 단 VM이 하나도 없다
- **WHEN** 관리자가 `kubernetes`를 친다
- **THEN** 메뉴와 마찬가지로 쿠버네티스 화면의 이동 항목이 없다

#### Scenario: 폴더 보기

- **WHEN** 관리자가 영어 화면에서 `vm folders`를 친다
- **THEN** "Virtual machines › Virtual machines › VM folders"가 나온다

#### Scenario: 메뉴에 없는 내 계정

- **WHEN** `viewer`가 `내 API 토큰`을 친다
- **THEN** 사이드바에는 없는 "내 계정 › 내 API 토큰"이 나온다

#### Scenario: 감사 화면 찾기

- **WHEN** 루트의 `audit.read` 또는 `cluster.admin`을 가진 사용자가 감사 로그 화면을 찾는다
- **THEN** `/audit`으로 가는 항목이 나온다. 두 권한이 모두 없으면 빠진다

### Requirement: 옛 이름과 다른 이름으로도 화면을 찾는다

팔레트는 화면의 지금 이름뿐 아니라 메뉴 지도가 그 화면과 묶음에 적어 둔 옛 이름과 다른 이름으로도 이동 항목을 찾아야 한다(SHALL).

#### Scenario: 바뀐 메뉴 이름

- **WHEN** 한국어 화면에서 `VMware 이전`을 친다
- **THEN** "가상 머신 › 이전·가져오기"가 나온다

#### Scenario: 옛 묶음 이름

- **WHEN** 관리자가 영어 화면에서 예전 영역 이름 `settings`를 친다
- **THEN** 관리 묶음의 "Administration › Settings › General & updates"가 나온다

#### Scenario: 통합한 역할 화면과 버킷을 찾는다

- **GIVEN** 관리자에게 사용자·권한과 스토리지 메뉴가 보인다
- **WHEN** 한국어 화면에서 `역할별 메뉴`와 `RGW`를 각각 검색한다
- **THEN** 앞의 결과는 통합한 `/settings/roles`, 뒤의 결과는 S3 버킷 목록 `/buckets`으로 연결된다

### Requirement: 빈 입력에는 즐겨찾기와 최근 항목부터 보인다

팔레트는 입력이 비어 있으면 즐겨찾기, 즐겨찾기에 들지 않은 최근 항목, 이동, 명령만 보이고 다른 리소스와 VM 동작은 보이지 않아야 한다(SHALL).

#### Scenario: 즐겨찾기와 최근이 겹친다

- **GIVEN** VM `app`이 즐겨찾기와 최근에 모두 있고 노드 `node2`는 최근에만 있다
- **WHEN** 팔레트를 연다
- **THEN** 첫 묶음 "즐겨찾기"에 `app`이, "최근"에는 `node2`만 있다

#### Scenario: 기억이 없는 사용자

- **GIVEN** 즐겨찾기와 최근 항목이 없다
- **WHEN** 팔레트를 연다
- **THEN** 이동과 명령 묶음만 보인다

### Requirement: 명령은 할 수 있는 것만 보인다

팔레트는 테마, 밀도, 단축키 도움말, 매뉴얼, 로그아웃 명령을 누구나 찾게 하고, 만들기 명령은 그 종류를 만들 권한이 루트나 어느 폴더에든(VM 가져오기, 스토리지 풀,
백업 일정은 루트에) 있을 때만, 인프라 맵 명령은 루트 `cluster.read`가, 처음 설정 도우미 명령은 설정 쓰기 권한이 있을 때만 보여야 한다(SHALL).

#### Scenario: 현재 화면의 매뉴얼을 연다

- **WHEN** 매뉴얼 명령을 고른다
- **THEN** 현재 경로가 속한 메뉴 화면을 찾아 매뉴얼을 연다. 대응하는 화면이 없으면 대시보드를 쓴다. 단축키 표와는 별도 명령이다. 허용한 목차에 해당 화면이 없으면 내 역할 단원을 연다.

#### Scenario: 만들기

- **WHEN** 관리자가 영어 화면에서 `create storage`를 치고 Enter를 누른다
- **THEN** 주소가 `/storage-pools?create=1`이다

#### Scenario: 만들 수 없는 사용자

- **WHEN** `viewer`가 `create`를 친다
- **THEN** "맞는 것이 없습니다."가 보인다

#### Scenario: 인프라 맵

- **WHEN** 관리자와, 루트 `cluster.read`가 없는 사용자가 저마다 `map`을 친다
- **THEN** 관리자에게는 `/?map=1`을 여는 "인프라 맵 크게 보기"가 있고 다른 사용자에게는 없다

#### Scenario: 테마

- **WHEN** 영어 화면에서 `theme dark`를 치고 Enter를 누른다
- **THEN** 다른 화면으로 가지 않고 어두운 테마로 바뀐다

#### Scenario: 만들 수 있는 종류

- **WHEN** 관리자가 `만들기`를 친다
- **THEN** 만들기 명령은 가상 머신, VM 가져오기, 스토리지 풀, 네트워크, 백업 일정, OS 이미지 올리기, ISO 올리기의 일곱이다

#### Scenario: 폴더에서만 만들 수 있다

- **GIVEN** 사용자의 만들기 권한이 폴더 `/teamA`의 `vm.create`뿐이다
- **WHEN** `만들기`를 친다
- **THEN** 만들기 명령은 가상 머신 하나이고, 루트의 `vm.create`가 있어야 하는 VM 가져오기는 없다

### Requirement: 동작 문법은 두 언어의 동사를 앞이나 뒤에서 읽는다

팔레트는 두 낱말 이상의 입력에서 첫 낱말이나 마지막 낱말이 영어나 한국어 동사이면 `시작`, `정지`, `재시작`, `강제 정지`, `옮기기`, `스냅샷`, `콘솔`,
`열기` 가운데 하나의 동작으로 읽어 이름이 대상으로 시작하는 VM마다 한 줄씩 내고, 대상의 조사와 노드의 조사를 떼며, 노드는 옮기기에서만 받아야
한다(SHALL).

#### Scenario: 영어 차례

- **WHEN** `migrate web to node2`나 `move web node2`를 친다
- **THEN** 대상이 `web`, 노드가 `node2`인 옮기기로 읽는다

#### Scenario: 한국어 차례와 조사

- **WHEN** `web을 node2로 옮기기`나 `web 강제 정지`를 친다
- **THEN** 앞의 것은 대상 `web`, 노드 `node2`인 옮기기로, 뒤의 것은 `web`의 강제 정지로 읽는다

#### Scenario: 옮기기가 아닌 동작의 노드

- **WHEN** `start web node2`를 친다
- **THEN** 대상이 `web`인 시작으로 읽고 `node2`는 버린다

#### Scenario: 동작이 아닌 입력

- **WHEN** `web server`를 친다
- **THEN** 동작으로 읽지 않는다

#### Scenario: 별칭과 띄어 쓴 동사

- **WHEN** `restart web`, `web 다시 시작`, `force stop web`을 친다
- **THEN** 앞의 둘은 `web`의 재시작으로, 셋째는 `web`의 강제 정지로 읽는다

#### Scenario: 앞부분이 맞는 VM이 여럿이다

- **GIVEN** 관리자가 볼 수 있는 VM `web`과 `web-db`가 있다
- **WHEN** `snapshot web`을 친다
- **THEN** 이름이 정확히 같은 `web`의 줄이 앞에, `web-db`의 줄이 그 뒤에 나온다(맞는 VM이 많으면 8줄까지)

### Requirement: 동사만 치면 대상 VM을 고르게 한다

팔레트는 입력이 동사 하나이거나 한 동사로만 정해지는 두 글자 이상의 앞부분이면, 그 동작의 권한이 있는 VM을 최근에 본 것부터 이름 차례로 8개까지
동작 줄로 보여야 한다(SHALL).

#### Scenario: 스냅샷

- **GIVEN** 최근 항목이 없고 VM `web`, `web-db`, `app`이 있다
- **WHEN** 관리자가 `스냅샷`을 친다
- **THEN** 동작 묶음에 `app`, `web`, `web-db` 차례로 스냅샷 줄이 나온다

#### Scenario: 하나로 정해지지 않는 앞부분

- **WHEN** `st`나 `s`를 친다
- **THEN** 동사로 읽지 않는다

### Requirement: VM 이름을 그대로 치면 그 VM의 동작을 보인다

팔레트는 입력이 대소문자를 빼고 VM 이름과 같으면 그 VM의 시작, 정지, 재시작, 강제 정지, 옮기기, 스냅샷, 콘솔을 이 차례로 보이고, VM 줄에서 Tab을
누르면 입력을 그 VM의 이름으로 바꿔야 한다(SHALL).

#### Scenario: Tab으로 동작 보기

- **GIVEN** 관리자가 `ap`를 쳐 VM `app`이 나왔고 동작 묶음은 없다
- **WHEN** Tab을 누른다
- **THEN** 입력이 `app`이 되고 동작 묶음에 일곱 줄이 그 차례로 나온다

### Requirement: 권한이 있는 VM의 동작만 보인다

팔레트는 전원 동작은 `vm.power`, 옮기기는 `vm.migrate`와 루트 `cluster.read`, 스냅샷은 `vm.snapshot`, 콘솔은 `vm.console`이 그 VM에 있을 때만 동작
줄을 보여야 한다(SHALL).

#### Scenario: viewer

- **WHEN** `viewer`가 `start app`을 친다
- **THEN** 동작 줄이 없다

#### Scenario: 노드를 읽을 수 없는 사용자의 옮기기

- **GIVEN** 사용자에게 VM `app`의 `vm.power`와 `vm.migrate`가 있고 루트 `cluster.read`는 없다
- **WHEN** `app`을 친다
- **THEN** 시작 줄은 있고 옮기기 줄은 없다

### Requirement: 콘솔과 열기, 이름을 정확히 친 시작만 바로 한다

팔레트는 콘솔 열기와 상세 열기, 그리고 친 대상이 대소문자를 빼고 VM 이름과 같은 시작만 고르는 즉시 하고, 나머지 동작은 줄 끝에 `…`를 붙이고 VM 화면과
같은 대화상자를 열어야 한다(SHALL).

#### Scenario: 정지

- **WHEN** `web 정지`를 치고 Enter를 누른다
- **THEN** "web을(를) 정지할까요?" 확인 대화상자가 열리고, 확인하기 전에는 요청을 보내지 않는다

#### Scenario: 정확한 이름의 시작

- **WHEN** 꺼진 VM `app`이 있을 때 `start app`을 치고 Enter를 누른다
- **THEN** 묻지 않고 `POST /vms/{key}/actions/start`를 보낸다

#### Scenario: 앞부분만 맞는 시작

- **WHEN** `start ap`를 치고 Enter를 누른다
- **THEN** `app`의 시작 확인 대화상자가 열리고, 확인해야 요청을 보낸다

#### Scenario: 동사만 친 시작

- **WHEN** 관리자가 `start`를 치고 꺼진 VM `app`의 줄을 누른다
- **THEN** 요청을 보내지 않고 `app`의 시작 확인 대화상자를 연다

#### Scenario: 앞부분만 친 콘솔

- **GIVEN** 이름이 `ap`로 시작하는 VM은 도는 `app` 하나다
- **WHEN** 관리자가 `console ap`를 치고 Enter를 누른다
- **THEN** 묻지 않고 주소가 `/vms/app/console`이 된다

#### Scenario: 확인 대화상자를 닫는다

- **GIVEN** 계정 단추에 초점을 둔 채 연 팔레트에서 `web 정지`로 확인 대화상자를 열었다
- **WHEN** 확인하지 않고 닫는다
- **THEN** 초점이 계정 단추에 있다

### Requirement: 노드를 적은 옮기기는 그 노드를 고른 대화상자를 연다

팔레트는 라이브로 옮길 수 있는 VM의 옮기기에 노드를 적으면 이름이 같거나 앞부분이 맞는 노드를 골라 둔 옮기기 대화상자를 열고, 맞는 노드가 없거나 그
노드가 지금 노드이거나 위트니스, 오프라인, 유지보수, 다른 아키텍처이면 줄을 막아야 한다(SHALL).

#### Scenario: 받을 수 있는 노드

- **GIVEN** 도는 VM `web`이 `node1`에 있다
- **WHEN** `migrate web to node2`를 치고 Enter를 누른다
- **THEN** 대상 노드가 `node2`인 옮기기 대화상자가 열리고 옮기기 요청은 보내지 않는다

#### Scenario: 없는 노드

- **WHEN** `migrate web to node9`를 친다
- **THEN** 줄이 흐리고 "node9 노드가 없습니다"가 보인다

#### Scenario: 지금 있는 노드

- **WHEN** `migrate web to node1`을 친다
- **THEN** 줄이 흐리고 그 노드로 옮길 수 없다는 글이 보인다

### Requirement: 지금 할 수 없는 동작은 까닭과 함께 막는다

팔레트는 권한은 있지만 VM의 상태나 끝나지 않은 Task 때문에 할 수 없는 전원 동작과 콘솔, 라이브로도 콜드로도 옮길 수 없는 VM의 옮기기, 켜지거나 꺼지는
중인 VM의 스냅샷을 까닭과 함께 흐리게 보이고, 골라도 아무것도 하지 않아야 한다(SHALL).

#### Scenario: 도는 VM의 시작

- **GIVEN** VM `web`이 `running`이다
- **WHEN** `start web`을 치고 Enter를 누른다
- **THEN** 줄이 `aria-disabled`이고 까닭 "VM이 실행 중입니다."가 보이며, 팔레트가 열린 채 요청을 보내지 않는다

### Requirement: 키로 고르고 실행한다

팔레트는 `↑`와 `↓`로 고른 줄을 옮기되 끝에서 반대쪽 끝으로 돌고, Ctrl+Home과 Ctrl+End로 첫 줄과 마지막 줄을 고르며, Enter로 고른 줄을 실행하고, 입력이 바뀌면 첫 줄을 골라야 한다(SHALL).

#### Scenario: 첫 줄에서 위로

- **GIVEN** 결과가 여럿이고 첫 줄이 골라져 있다
- **WHEN** `↑`를 누른다
- **THEN** 마지막 줄이 골라지고 입력 칸의 `aria-activedescendant`가 그 줄을 가리킨다

#### Scenario: 새로 친 뒤의 Enter

- **WHEN** 입력을 `web-`으로 바꾸고 Enter를 누른다
- **THEN** 첫 줄 `web-db`의 상세로 간다

#### Scenario: 끝으로 뛴다

- **GIVEN** 결과가 여럿이다
- **WHEN** Ctrl+End를, 이어 Ctrl+Home을 누른다
- **THEN** 마지막 줄이, 이어 첫 줄이 골라진다

#### Scenario: 마우스

- **WHEN** 셋째 줄 위로 마우스를 옮긴다
- **THEN** 셋째 줄이 골라지고 입력 칸의 초점은 그대로다

### Requirement: 한글 조합을 끝내는 Enter는 실행하지 않는다

팔레트는 글자를 조합하는 중의 키를 받지 않아야 하며, 조합이 끝났다고 알리면서 `keyCode`가 229인 Enter도 조합 중으로 보아야 한다(SHALL).

#### Scenario: 조합 중의 Enter

- **GIVEN** `start app`을 쳐 시작 줄이 골라져 있다
- **WHEN** `isComposing`이 참이거나 `keyCode`가 229인 Enter가 온다
- **THEN** 팔레트가 열린 채이고 요청을 보내지 않는다

#### Scenario: 다음 Enter

- **WHEN** 이어서 보통 Enter를 누른다
- **THEN** `app`을 시작한다

### Requirement: 수정 키와 함께 고르면 새 탭에서 연다

팔레트는 ⌘나 Ctrl과 함께 Enter나 누르기로 고르면 주소가 있는 항목은 새 탭에서 열고 팔레트를 열린 채 두며, 주소가 없는 항목은 그냥 고른 것처럼
실행해야 한다(SHALL).

#### Scenario: VM을 새 탭으로

- **WHEN** VM `web` 줄에서 ⌘Enter를 누른다
- **THEN** `/vms/web`이 새 탭에서 열리고 지금 화면과 팔레트는 그대로다

#### Scenario: 주소가 없는 명령

- **WHEN** 테마 명령에서 ⌘Enter를 누른다
- **THEN** 팔레트가 닫히고 테마가 바뀐다

### Requirement: AI에게 묻기 줄은 질문일 때만 맨 위다

팔레트는 루트 `assistant.use`가 있는 사용자가 무엇이든 치면 "AI에게 묻기: <입력>" 줄을 보이되, 입력이 물음표로 끝나거나 묻는 말로 시작하면 맨 위에,
아니면 맨 아래에 두고, 고르면 그 질문을 건네며 AI 도우미 서랍을 열어야 한다(SHALL).

#### Scenario: 이름이나 명령

- **WHEN** 관리자가 `migrate web to node2`를 친다
- **THEN** 첫 줄은 옮기기이고 마지막 줄이 "AI에게 묻기: migrate web to node2"다

#### Scenario: 질문

- **WHEN** `why is web slow?`를 치고 Enter를 누른다
- **THEN** 첫 줄이던 "AI에게 묻기"가 실행되어 그 질문을 받은 도우미 서랍이 열린다

#### Scenario: 빈 입력

- **WHEN** 관리자가 아무것도 치지 않은 팔레트를 본다
- **THEN** 질문이 붙은 줄은 없고 명령 묶음에 도우미를 여는 "AI에게 묻기"가 있다

#### Scenario: 도우미를 쓸 수 없는 사용자

- **WHEN** `assistant.use`가 없는 `viewer`가 같은 질문을 친다
- **THEN** "AI에게 묻기" 줄이 없다

### Requirement: 별표로 VM과 노드와 스토리지 풀을 즐겨찾기에 둔다

웹은 VM과 노드의 상세 머리와 미리 보기 서랍, 스토리지 풀의 줄과 서랍 머리에 별표를 두어 누를 때마다 즐겨찾기에 넣거나 빼고, 뺀 뒤에는 되돌리기
단추가 있는 알림을 보여야 한다(SHALL).

#### Scenario: VM을 넣는다

- **WHEN** VM `web`의 상세 머리에서 별표를 누른다
- **THEN** 별표의 `aria-pressed`가 `true`가 되고 즐겨찾기에 `web`의 종류, id, 이름이 남는다

#### Scenario: 뺐다가 되돌린다

- **GIVEN** `web`이 즐겨찾기에 있다
- **WHEN** 별표를 다시 누르고 알림의 "되돌리기"를 누른다
- **THEN** `web`이 다시 즐겨찾기에 있다(알림은 10초 동안 남는다)

#### Scenario: 풀의 줄

- **WHEN** 풀 목록에서 `local` 줄의 별표를 누른다
- **THEN** `local`이 즐겨찾기에 들고, 단축키 `f`는 이 별표를 누르지 않는다

### Requirement: 상세를 연 리소스를 최근 항목으로 스무 개 기억한다

웹은 VM, 노드, 보안 그룹의 상세 화면을 열면 그 리소스를 최근 항목의 맨 앞에 넣고, 이미 있던 것은 앞으로 옮기며, 20개를 넘으면 오래된 것부터 버려야
한다(SHALL).

#### Scenario: VM 상세를 연다

- **WHEN** `/vms/web`을 연다
- **THEN** 최근 항목에 VM `web`이 남는다

#### Scenario: 스무 개를 넘는다

- **GIVEN** VM `vm0`부터 `vm24`까지 차례로 봤다
- **WHEN** `vm10`을 다시 본다
- **THEN** 최근 항목은 20개이고 맨 앞이 `vm10`이며 `vm10`은 한 번만 있고 `vm4`는 없다

### Requirement: 즐겨찾기와 최근 항목은 브라우저에 사용자마다 따로 둔다

웹은 즐겨찾기와 최근 항목을 계정별 화면 설정으로 동기화하고, 사본을 브라우저 저장소의 사용자 id별 열쇠 `opl.<사용자 id>.pins`와 `opl.<사용자 id>.recent`에 두며, 저장소를
쓸 수 없거나 값이 깨졌으면 오류 없이 읽을 수 있는 것만 써야 한다(SHALL).

#### Scenario: 한 브라우저의 두 사용자

- **WHEN** 사용자 `u1`이 `web`을 즐겨찾기에 넣고 `u2`가 같은 브라우저를 쓴다
- **THEN** `u2`의 즐겨찾기와 최근 항목은 비어 있다

#### Scenario: 깨진 값

- **GIVEN** `u1`의 최근 항목 값이 JSON이 아니고 즐겨찾기에는 `id`가 없는 항목과 온전한 항목이 하나씩 있다
- **WHEN** 둘을 읽는다
- **THEN** 최근 항목은 비어 있고 즐겨찾기는 온전한 항목 하나다

#### Scenario: 쓸 수 없는 저장소

- **WHEN** 저장소가 쓰기를 거절하는 브라우저에서 VM 상세를 연다
- **THEN** 오류 없이 화면이 열린다

#### Scenario: 같은 브라우저의 다른 창

- **GIVEN** 같은 사용자가 같은 브라우저의 두 창에 VM `web`의 상세를 열어 두었다
- **WHEN** 한 창에서 별표를 누른다
- **THEN** 다른 창의 별표도 새로고침 없이 눌린 모양이 된다

#### Scenario: 다른 브라우저로 로그인한다

- **WHEN** 즐겨찾기와 최근 항목의 동기화를 끝낸 뒤 같은 클러스터에 같은 계정으로 새 브라우저에서 로그인한다
- **THEN** 서버에서 받은 `pins`와 `recent`가 해당 사용자 사본에 반영된다

### Requirement: 없어진 리소스는 빼고 지금 이름으로 보인다

팔레트는 즐겨찾기와 최근 항목을 종류와 id로 지금 목록과 맞춰, 목록에 없는 것은 보이지 않고 이름이 바뀐 것은 지금 이름으로 보여야 한다(SHALL).

#### Scenario: 지운 VM과 이름이 바뀐 노드

- **GIVEN** 최근 항목에 지운 VM `gone`과, 저장된 이름은 `old-name`이지만 지금 이름이 `node2`인 노드가 있다
- **WHEN** 팔레트를 빈 입력으로 연다
- **THEN** "최근"에 `node2`만 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 팔레트는 단축키와 찾기 단추로 열고 닫는다 | `web/src/layout/AppLayout.tsx::AppLayout` `web/src/lib/shortcuts.ts::useShortcuts` `web/src/lib/shortcuts.ts::keyName` `web/src/layout/HeaderTools.tsx::SearchButton` | `web/src/palette/CommandPalette.test.tsx` `web/src/lib/shortcuts.test.ts` `web/src/dnd/DndProvider.test.tsx` | 시험 |
| 고르지 않고 닫으면 초점을 연 곳으로 돌려준다 | `web/src/palette/CommandPalette.tsx::CommandPalette` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 볼 수 있는 리소스만 찾는다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/api/live.ts::useList` `web/src/api/LiveProvider.tsx::LiveProvider` | `web/e2e/permissions.spec.ts` | 시험 |
| 이미 받은 자료에서만 찾는다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/palette/CommandPalette.tsx::vmAddresses` `web/src/vms/guest.ts::guestAddresses` `web/src/api/queryClient.ts::createQueryClient` | — | 코드 |
| 리소스 항목은 종류마다 정한 화면을 연다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/folders/folders.ts::inventoryHref` | — | 코드 |
| 결과는 맞은 정도가 높은 차례다 | `web/src/palette/rank.ts::matchScore` `web/src/palette/rank.ts::candidateScore` `web/src/palette/rank.ts::rank` | `web/src/palette/rank.test.ts` | 시험 |
| 점수가 같으면 즐겨찾기와 최근 항목이 앞이다 | `web/src/palette/rank.ts::rank` | `web/src/palette/rank.test.ts` | 시험 |
| 묶음마다 여덟 개까지 보인다 | `web/src/palette/rank.ts::rank` `web/src/palette/rank.ts::GROUP_LIMIT` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/palette/rank.test.ts` | 시험 |
| 묶음의 차례는 정해져 있다 | `web/src/palette/CommandPalette.tsx::GROUPS` `web/src/palette/CommandPalette.tsx::usePaletteItems` | — | 코드 |
| IP와 MAC과 대역으로 찾는다 | `web/src/palette/rank.ts::candidateScore` `web/src/palette/rank.ts::inCidr` `web/src/palette/CommandPalette.tsx::vmAddresses` `web/src/palette/CommandPalette.tsx::hostOf` | `web/src/palette/rank.test.ts` `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 메뉴 항목과 화면 탭은 열 수 있는 것만 이동 항목으로 낸다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/layout/nav.ts::visibleItems` `web/src/layout/nav.ts::pageVisible` `web/src/layout/menuGate.ts::useMenuGate` `web/src/layout/nav.ts::readsAudit` `web/src/layout/menuGate.ts` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 옛 이름과 다른 이름으로도 화면을 찾는다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/layout/nav.ts::GROUPS` `web/src/i18n/ko.json` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 빈 입력에는 즐겨찾기와 최근 항목부터 보인다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 명령은 할 수 있는 것만 보인다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/layout/create.ts::createItems` `web/src/layout/create.ts::CREATE_ITEMS` `web/src/guide/manualEntry.tsx::openManual` | `web/src/palette/CommandPalette.test.tsx` `web/src/layout/create.test.ts` `web/src/guide/Manual.test.tsx` | 시험 |
| 동작 문법은 두 언어의 동사를 앞이나 뒤에서 읽는다 | `web/src/palette/parse.ts::parseCommand` `web/src/palette/parse.ts::VERB_ALIASES` `web/src/palette/parse.ts::PHRASES` `web/src/palette/CommandPalette.tsx::byPrefix` | `web/src/palette/parse.test.ts` `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 동사만 치면 대상 VM을 고르게 한다 | `web/src/palette/parse.ts::verbOnly` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/palette/CommandPalette.test.tsx` `web/src/palette/parse.test.ts` | 시험 |
| VM 이름을 그대로 치면 그 VM의 동작을 보인다 | `web/src/palette/CommandPalette.tsx::VM_VERBS` `web/src/palette/CommandPalette.tsx::PaletteBody` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 권한이 있는 VM의 동작만 보인다 | `web/src/palette/CommandPalette.tsx::VERB_PRIVILEGE` `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/auth/permissions.ts::Permissions` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 콘솔과 열기, 이름을 정확히 친 시작만 바로 한다 | `web/src/palette/CommandPalette.tsx::DIRECT` `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/vms/VmActionHost.tsx::VmActionHost` `web/src/vms/VmMenu.tsx::VmConfirm` `web/src/components/focusBack.ts::focusBack` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 노드를 적은 옮기기는 그 노드를 고른 대화상자를 연다 | `web/src/palette/CommandPalette.tsx::byPrefix` `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/vms/migrate.ts::migrationTargets` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 지금 할 수 없는 동작은 까닭과 함께 막는다 | `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/vms/actions.ts::availability` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 키로 고르고 실행한다 | `web/src/palette/CommandPalette.tsx::PaletteBody` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 한글 조합을 끝내는 Enter는 실행하지 않는다 | `web/src/palette/CommandPalette.tsx::PaletteBody` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 수정 키와 함께 고르면 새 탭에서 연다 | `web/src/palette/CommandPalette.tsx::PaletteBody` | — | 코드 |
| AI에게 묻기 줄은 질문일 때만 맨 위다 | `web/src/palette/CommandPalette.tsx::looksLikeQuestion` `web/src/palette/CommandPalette.tsx::usePaletteItems` `web/src/layout/assistantEntry.tsx::openAssistant` | `web/src/palette/CommandPalette.test.tsx` | 시험 |
| 별표로 VM과 노드와 스토리지 풀을 즐겨찾기에 둔다 | `web/src/components/PinButton.tsx::PinButton` `web/src/lib/recent.ts::togglePin` `web/src/lib/undo.ts::undoToast` | `web/src/components/PinButton.test.tsx` | 시험 |
| 상세를 연 리소스를 최근 항목으로 스무 개 기억한다 | `web/src/components/PinButton.tsx::useVisit` `web/src/lib/recent.ts::pushRecent` `web/src/lib/recent.ts::MAX_RECENT` | `web/src/lib/recent.test.ts` `web/src/components/PinButton.test.tsx` | 시험 |
| 즐겨찾기와 최근 항목은 브라우저에 사용자마다 따로 둔다 | `web/src/lib/recent.ts::readPins` `web/src/lib/recent.ts::readRecent` `web/src/lib/recent.ts::useRefs` `web/src/lib/prefs.ts::readPref` `web/src/lib/prefs.ts::writePref` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::flushPrefs` | `web/src/lib/recent.test.ts` | 시험 |
| 없어진 리소스는 빼고 지금 이름으로 보인다 | `web/src/lib/recent.ts::alive` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/palette/CommandPalette.test.tsx` `web/src/lib/recent.test.ts` | 시험 |

## 확인 메모

- **계보** — 계획 195의 버킷과 201의 통합 역할 화면은 메뉴 표의 검색어를 쓴다. 관리 묶음은 `pageVisible`의 관리자 조건을 따르고 역할별 숨김은 `visibleItems`가 적용한다. 리소스 목록과 명령은 따로 구성한다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-18-ui-ux-redesign-design.md`의 §5.2·§5.7과 계획 61이 팔레트, 점수, 동작 문법, 즐겨찾기, 최근 항목을 만들었다.
    그 설계의 뒤쪽 결정 기록이 정확한 이름만 바로 시작하는 것과 Safari의 조합 끝 Enter를 정했다.
  - 계획 62가 VM마다의 권한과 폴더 결과를, 계획 70이 맵의 다른 이름으로 홈을 찾는 것을, 계획 77-3의 리뷰(커밋 `a2f3f544`)가 옛 묶음 이름을, 계획 78의 리뷰가 큰
    인프라 맵 명령을, 계획 80이 메뉴 지도의 이름과 옛 낱말, 처음 설정 도우미 명령을, 계획 83이 공간 화면으로 가는 폴더 항목을, 계획 84가 AI에게 묻기 줄을, 계획 87과
    88이 계량과 쿠버네티스 화면을 메뉴와 함께 빼는 조건을, 계획 110이 메뉴가 뺀 GPU 화면을 팔레트에 남기는 것을 더했다.
  - 동사만 치는 찾기는 번호 있는 계획이 아니라 `docs/superpowers/plans/2026-12-04-remaining-work.md`의 "2차 고도화" 기록에 있다.
- **실기 확인**: 팔레트를 실제 브라우저에서 확인하지 못했다고 적은 문서는 찾지 못했다. `web/e2e/vm.spec.ts`와 `web/e2e/permissions.spec.ts`가 Chromium에서
  팔레트를 연다. 이 시험은 기능 `web-it`을 켜야 돌고, CI의 `linux-kvm` 작업은 2026-12-20부터 손으로만 돌며, `scripts/test-all.sh`는 돌리지 않는다. Safari의 조합 끝
  Enter를 실제 Safari로 확인했다는 기록은 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 명령 팔레트의 "확인"과 설계 §5.2 — 권한으로 할 수 없는 동작도 흐리게 까닭과 함께 보인다 — 코드는 권한이 없으면 줄을 내지
    않고, 흐린 줄은 상태나 Task나 노드 때문에 막힌 것뿐이다. 같은 절의 "빠른 명령 찾기"에서 권한 없는 VM이 빠진다는 말은 코드와 같다.
  - 같은 안내서의 "확인" — 옮기기 노드가 그 사이 후보에서 빠지면 다른 노드를 골랐다고 알린다 — 대화상자는 다른 노드를 고르지 않고 비워 두며 다시 고를 때까지
    옮기기를 막는다(`web/src/vms/VmMigrateDialog.tsx::LocalMigrateDialog`). 설계의 뒤쪽 결정 기록은 코드와 같다.
  - 같은 절의 "IP 찾기" — CIDR은 VM 주소를 찾는다 — 노드 API 주소가 그 대역에 들면 노드도 나온다(`web/src/palette/rank.ts::candidateScore`).
  - 같은 안내서 메뉴의 "바뀐 메뉴 알림" — 팔레트가 옛 이름 `이미지·이전`, `클러스터·가용성`으로도 화면을 찾는다 — 두 이름은 메뉴의 이름에도 찾는 낱말에도 없어 이동
    항목이 나오지 않는다. 같은 줄의 `VMware 이전`은 찾는다(`web/src/layout/nav.ts::GROUPS`).
  - 같은 안내서의 홈과 첫 걸음, 클러스터 지도 화면 — 루트 `cluster.read` 없이 노드 읽기만 있는 사용자가 팔레트 명령 "인프라 지도(크게)"로 큰 맵을 연다 — 명령은 루트
    `cluster.read`가 있어야 나오고 이름은 "인프라 맵 크게 보기"다(`web/src/palette/CommandPalette.tsx::usePaletteItems`).
  - 차이로 세지 않은 것: 명령 팔레트 절의 "찾는 것"에 없는 폴더, 큰 맵, 처음 설정 도우미, AI에게 묻기는 같은 안내서의 다른 절에 있다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 팔레트는 단축키와 찾기 단추로 열고 닫는다: "다른 대화상자가 열려 있다", "글을 쓰는 칸 안".
  - 볼 수 있는 리소스만 찾는다: "노드를 읽을 수 없는 사용자"와 VM 말고 다른 종류. "다른 폴더의 VM"은 브라우저 시험 `web/e2e/permissions.spec.ts`만 단언한다.
  - 묶음마다 여덟 개까지 보인다: "빈 입력의 명령", 동작 묶음과 즐겨찾기·최근 묶음의 8개(시험은 `rank`만 본다).
  - 메뉴 항목과 화면 탭은 열 수 있는 것만 이동 항목으로 낸다: "모든 노드가 계량을 알지 못한다", "쿠버네티스로 쓰는 VM이 없다", "메뉴에 없는 내 계정". 관리 묶음 네 항목의 제외, 역할별 숨김, 역할·버킷 검색어와 매뉴얼의 내 역할 대체도 코드 대조다.
  - 빈 입력에는 즐겨찾기와 최근 항목부터 보인다: "기억이 없는 사용자", 다른 리소스 묶음이 없는 것.
  - 명령은 할 수 있는 것만 보인다: 밀도, 로그아웃, 처음 설정 도우미 명령과 그 권한, "만들 수 있는 종류"의 목록 전부("폴더에서만 만들 수 있다"는
    `web/src/layout/create.test.ts`가 표의 셈으로 단언한다).
  - 동작 문법은 두 언어의 동사를 앞이나 뒤에서 읽는다: 맞는 VM이 많을 때 8줄에서 자르는 것(두 줄과 그 차례는 옮기기와 시작으로 단언한다).
  - 동사만 치면 대상 VM을 고르게 한다: 최근에 본 VM이 먼저인 것과 8개에서 자르는 것.
  - 권한이 있는 VM의 동작만 보인다: 스냅샷과 콘솔의 권한을 하나씩 가르는 것.
  - 콘솔과 열기, 이름을 정확히 친 시작만 바로 한다: "앞부분만 친 콘솔", "확인 대화상자를 닫는다", 상세 열기의 결과. "동사만 친 시작"은 요청이 없는 것만 단언한다.
  - 노드를 적은 옮기기는 그 노드를 고른 대화상자를 연다: "없는 노드", "지금 있는 노드", 위트니스·오프라인·유지보수·아키텍처.
  - 지금 할 수 없는 동작은 까닭과 함께 막는다: Task 때문에 막힌 것, 옮기기와 스냅샷이 막힌 것.
  - 키로 고르고 실행한다: "끝으로 뛴다", "마우스".
  - 별표로 VM과 노드와 스토리지 풀을 즐겨찾기에 둔다: 서랍의 별표, 알림이 10초 남는 것.
  - 상세를 연 리소스를 최근 항목으로 스무 개 기억한다: 노드와 보안 그룹 상세.
  - 즐겨찾기와 최근 항목은 브라우저에 사용자마다 따로 둔다: "같은 브라우저의 다른 창", "쓸 수 없는 저장소"에서 화면이 열리는 것(시험은 기록하는 함수가 던지지 않는
    것만 본다).
  - 근거가 `코드`인 요구사항 가운데 "리소스 항목은 …"은 VM과 폴더가 여는 화면과 이름 옆의 글을, "묶음의 차례는 …"은 즐겨찾기가 첫 묶음인 것만
    `web/src/palette/CommandPalette.test.tsx`가 단언한다.
- **캐시에 남은 게스트 정보**: 새로 고치거나 다른 탭이면 없고, 보는 화면이 없어진 뒤 얼마나 남는지는 질의 라이브러리의 기본값에 달렸다(저장소 코드는 목록만 끝없이
  둔다).
- **이 capability가 다루지 않는 것**:
  - 전원 동작을 할 수 있는 때와 그 확인 대화상자 — `vm-power`, 옮기기 대화상자와 CPU·NUMA가 맞지 않는 노드를 거기서 막는 것 — `live-migration`과 `cold-move`, 스냅샷 — `vm-snapshots`, 콘솔을 권하는 조건과
    콘솔 화면에서 단축키를 받지 않는 것 — `vm-console`
  - 메뉴 지도 자체, 단축키 표와 도움말, 찾기 단추가 놓이는 자리, 테마와 밀도의 기억 — `web-shell`
  - 내 권한의 셈과 답을 받기 전의 권한 — `effective-permissions`, 도우미 서랍이 건네받은 질문을 다루는 법 — `ai-chat`
  - 홈의 즐겨찾기 카드 — `home-dashboard`, 큰 인프라 맵 — `infra-map`, 원격 화면의 틀 — `fleet-remote-screens`, 폴더와 공간 화면 — `inventory-view`
  - 만들기 화면마다의 내용은 그 자원을 가진 capability, `?create=1`과 풀 서랍의 주소 — `data-table`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 원격 클러스터 화면에서 연 팔레트가 이 클러스터에 동작한다. 지금 동작 — 팔레트는 원격 범위 밖의 틀에 있어 `/fleet/c/<원격>/…`에서도 이 클러스터의 목록과 권한과 API를 쓴다. 이 클러스터에 같은 이름의 꺼진 VM이 있고 그
    `vm.power`가 있으면 이름을 정확히 친 시작이 묻지 않고 이 클러스터의 VM을 켠다. 만들기 명령도 이 클러스터에 만들고, 이동 항목은 원격 범위를 벗어난다. 어느 클러스터인지 적은 글이 없다. 의심하는 까닭 — 만들기 단추와 `c`는 같은 까닭으로
    원격 화면에서 뺐고, 의도라고 적은 문서를 찾지 못했다. 원격 화면의 다른 조각이 허브의 API를 부르는 것은 대장 `Q-624`다. 앵커 — `web/src/layout/AppLayout.tsx::AppLayout`,
    `web/src/layout/HeaderTools.tsx::CreateMenu`, `web/src/api/scope.tsx::RemoteScope`.
  - 결함 의심: 꺼진 VM과 기밀 VM의 옮기기를 막는다. 지금 동작 — 라이브로 옮길 수 있는지만 보아 콜드로 옮길 수 있는 VM의 줄도 흐리게 한다. 의심하는 까닭 — 팔레트가 여는 바로 그 대화상자는 콜드도 하고, VM 메뉴와 상세는 둘 가운데 하나만 되면
    연다. 팔레트 시험은 멈춘 VM의 옮기기가 흐린 것을 단언하지만 콜드(2026-12-20)가 생기기 전의 것이다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`,
    `web/src/vms/actions.ts::moveAvailability`.
  - 결함 의심: 템플릿과 옮기기를 기다리는 VM의 스냅샷을 막지 않는다. 지금 동작 — 바뀌는 중인지만 보아 대화상자를 연다. 템플릿, 옮기기 Task가 있으나 `phase`가 아직 `migrating`이 아닌 VM, 다른 클러스터와 주고받는 중인 VM이
    그렇다. 의심하는 까닭 — VM 메뉴는 이 경우들을 까닭과 함께 막고, 서버는 템플릿을 409 `vm_is_template`, 옮기는 VM을 409 `vm_busy`로 거절한다. 앵커 —
    `web/src/palette/CommandPalette.tsx::usePaletteItems`, `web/src/vms/VmMenu.tsx::VmMenu`, `crates/orbivisor-api/src/vms.rs::check_not_template`,
    `crates/orbivisor-api/src/snapshots.rs::check_no_migration`.
  - 결함 의심: 스토리지 풀과 네트워크 항목이 그 리소스가 아니라 목록만 연다. 지금 동작 — 즐겨찾기의 풀을 골라도 `/storage-pools`로, 네트워크를 골라도 `/networks`로 간다. 의심하는 까닭 — 두 목록은 `?pool=<이름>`과
    `?network=<이름>`으로 그 서랍을 열고, 홈의 즐겨찾기는 그 주소를 쓰며, 안내서도 즐겨찾기의 풀 링크가 서랍을 연다고 한다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`,
    `web/src/dashboard/FavoritesWidget.tsx::hrefOf`.
  - 결함 의심: 동작 권한이 하나도 없는 사용자는 `open web`으로 VM을 열 수 없다. 지금 동작 — 전원·옮기기·스냅샷·콘솔 권한이 어디에도 없으면 동작 문법을 읽지 않아 "맞는 것이 없습니다."가 나온다. 이름만 치면 열 수 있다. 의심하는 까닭 —
    같은 파일의 주석은 열기는 보이는 VM이면 된다고 하고, 설계와 안내서는 viewer가 이동과 열기를 한다고 한다. 앵커 — `web/src/palette/CommandPalette.tsx::VERB_PRIVILEGE`,
    `web/src/palette/CommandPalette.tsx::usePaletteItems`.
  - 결함 의심: 화면도 대화상자도 열지 않는 항목을 실행하면 초점을 돌려주지 않는다. 지금 동작 — 테마, 밀도, 바로 시작, 지금 화면으로 가는 이동을 고르면 닫으며 초점을 돌려주지 않는다. 그 뒤 초점이 어디로 가는지는 브라우저에 달렸다. 의심하는 까닭 —
    주석은 다른 화면이나 대화상자가 초점을 가져갈 때만 돌려주지 않는다고 하고, 안내서는 팔레트를 닫으면 연 단추로 돌아간다고 한다. 앵커 — `web/src/palette/CommandPalette.tsx::CommandPalette`.
  - 결함 의심: `VM 만들기`와 `create vm`이 VM 만들기가 아니라 VM 가져오기를 찾는다. 지금 동작 — 만들기 명령의 이름은 "만들기: 가상 머신"이고 찾는 낱말에 `vm`이 없다. 두 낱말이 다 맞는 만들기 명령은 "만들기: VM
    가져오기"뿐이라, 루트 `vm.create`가 있으면 Enter가 `/migrations/-new`로 가고 폴더에서만 만들 수 있는 사용자에게는 만들기 명령이 나오지 않는다. 의심하는 까닭 — 안내서는 팔레트의 "VM 만들기"로 `/vms/-new`에 간다고
    한다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`, `web/src/palette/rank.ts::matchScore`, `web/src/layout/create.ts::CREATE_ITEMS`.
  - 결함 의심: 볼 수 있는 폴더가 없는 사용자에게도 폴더 보기 이동 항목이 나온다. 지금 동작 — 루트 `system.read`도 `system.read`가 있는 폴더도 없는 사용자(VM 하나에만 권한을 받은 사용자)에게 "VM 폴더", "스토리지 폴더",
    "네트워크 폴더"가 나오고, 고르면 "이 화면을 볼 권한이 없습니다."가 보인다. 이름이나 수가 새지는 않는다. 의심하는 까닭 — 같은 `/inventory`를 여는 메뉴 항목 "공간"은 그 조건으로 숨기고, 팔레트의 주석도 읽을 수 없는 화면은 내지
    않는다고 한다. 화면 자체가 막는 것은 대장 `Q-821`이다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`, `web/src/layout/nav.ts::pageVisible`.
  - 의문(높음): 원격 화면에서 본 VM과 노드가 이 클러스터의 최근 항목 20자리를 차지한다. 원격과 이 클러스터가 같은 사용자 열쇠를 써서, 이 클러스터의 팔레트에는 보이지 않으면서 최근 항목을 밀어낸다. 원격 VM의 별표도 같은 곳에 쌓이고 홈과 팔레트에는
    나오지 않는다. 질의 캐시는 원격마다 따로 두어 섞이지 않게 했다. 의도를 적은 글을 찾지 못했다. 앵커 — `web/src/components/PinButton.tsx::useVisit`, `web/src/lib/recent.ts::pushRecent`.
  - 의문(높음): 동사만 쳤을 때의 8줄이 모두 막힌 VM일 수 있다. 지금 할 수 있는지를 보지 않고 권한만 보아 최근·이름 차례로 8개를 자른다. 도는 VM이 많으면 `시작`의 줄이 모두 막힌 것일 수 있다. 안내서와 코드의 주석은 그 동작을 할 수 있는
    VM이라고 한다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`.
  - 의문(높음): 동작 문법이 대상 뒤에 남은 낱말을 버린다. VM `web`이 있을 때 `start web db`는 `web`을 묻지 않고 시작한다. 줄에는 `web`이라고 적혀 있다. 정확한 이름일 때만 바로 한다는 뜻이 이 입력까지인지 적은 글이 없다.
    `start web node2`를 `web`으로 읽는 것은 시험이 단언한다. 앵커 — `web/src/palette/parse.ts::parseCommand`.
  - 의문(높음): 노드의 앞부분이 여럿에 맞으면 목록의 첫 노드만 본다. 그것이 지금 노드이면 옮길 수 있는 다른 후보가 있어도 줄을 막는다. 의도를 적은 글을 찾지 못했다. 앵커 —
    `web/src/palette/CommandPalette.tsx::byPrefix`, `web/src/palette/CommandPalette.tsx::usePaletteItems`.
  - 의문(높음): 빈 입력에서 관리자에게 테마, 밀도, 단축키, 로그아웃 명령이 보이지 않는다. 만들기 일곱과 "AI에게 묻기"가 명령 묶음의 8자리를 채운다. 큰 맵과 처음 설정 도우미도 밀린다. 이름을 치면 나온다. 안내서는 빈 칸으로 열면 명령이 보인다고
    하고 종류마다 8개까지라고도 한다. 이 결과를 뜻했는지 적은 글이 없다. 앵커 — `web/src/palette/CommandPalette.tsx::usePaletteItems`, `web/src/palette/rank.ts::rank`.
  - 의문(높음): 팔레트의 만들기 명령은 7가지이고 만들기 판은 30가지다. 라우터나 보안 그룹처럼 만들기 판에 있는 종류를 팔레트에서는 만들기 명령으로 찾지 못한다. `create.ts`의 주석은 그 표를 만들기 메뉴와 팔레트가 함께 쓴다고 하지만 메뉴는 다른
    표로 바뀌었다. 앵커 — `web/src/layout/create.ts::CREATE_ITEMS`, `web/src/composer/catalog.ts::CATALOG`.
  - 의문(중간): 꺼지거나 옮겨진 VM이 앞 상태의 게스트 IP로 나올 수 있다. 게스트 정보 캐시의 열쇠에 노드와 상태가 들어 있고 팔레트는 상태를 가리지 않고 읽어, 앞 상태의 항목이 캐시에 남은 동안 옛 IP로 찾는다. 남는 시간은 질의 라이브러리의
    기본값에 달렸다. 앵커 — `web/src/vms/guest.ts::guestKey`, `web/src/palette/CommandPalette.tsx::usePaletteItems`.
  - 의문(높음): 볼 수 있는 리소스만 찾는 규칙의 시험이 손으로 돌리는 브라우저 시험뿐이다. `web/e2e/permissions.spec.ts`는 기능 `web-it`을 켜야 돌고, CI는 2026-12-20부터 손으로만 돌며,
    `scripts/test-all.sh`는 이 시험을 넣지 않는다. 커밋마다 도는 시험 가운데 이 규칙을 단언하는 것이 없다. CI가 손으로만 도는 것은 대장 `D-1281`이다. 앵커 — `crates/orbivisord/tests/web.rs`,
    `.github/workflows/ci.yml`, `scripts/test-all.sh`.
