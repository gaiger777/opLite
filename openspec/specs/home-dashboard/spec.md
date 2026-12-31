# home-dashboard

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 web · 계보 계획 61, 62, 75, 77, 80, 81, 85, 93, 94, 110, 115, 161, 201 · 안내서 `docs/guide/web-ui.md#홈과-첫-걸음`

## Purpose

웹의 홈(`web:/`)은 클러스터의 지금 상태를 카드(위젯)로 모아 보이는 첫 화면이다. 운영자는 어느 카드를 어떤 차례와 열로 볼지 프리셋이나 편집으로 정하고,
그 배치는 사용자별로 클러스터에 저장하고 브라우저에도 사본을 남긴다. 이 스펙은 배치와 편집, 권한과 섞인 판에 따라 빠지는 카드, 머리 줄, 그리고 첫 걸음·최근 작업·활성 경보·즐겨찾기·
풀 사용·용량 여유·클러스터 부하 카드를 다룬다.

## Requirements

### Requirement: 홈의 배치는 브라우저에 사용자마다 남는다

웹은 홈의 배치를 브라우저 저장소의 `opl.<사용자>.home.layout`에 위젯의 차례(`order`), 끈 위젯(`hidden`), 옮긴 열(`place`), 판(`v`, 지금 5)으로 두고,
저장한 것이 없거나 읽을 수 없으면 운영자 프리셋을 써야 한다(SHALL).

#### Scenario: 서버 설정 동기화

- **WHEN** 사용자가 다른 브라우저에 로그인한다
- **THEN** 서버에서 받은 `home.layout`을 사용자별 사본과 맞춘다. 미전송 변경과 조회 실패 처리는 `user-preferences`를 따른다

#### Scenario: 두 사용자

- **GIVEN** 같은 브라우저에서 `alice`가 용량 계획 프리셋을 저장했고 `bob`은 저장한 적이 없다
- **WHEN** 두 사용자의 배치를 읽는다
- **THEN** `alice`는 용량 계획 프리셋이고 `bob`은 운영자 프리셋이다

#### Scenario: 읽을 수 없는 값

- **WHEN** 저장된 글이 JSON이 아니거나 `order`가 배열이 아니다
- **THEN** 운영자 프리셋을 쓴다

### Requirement: 모르는 위젯은 버리고 새 위젯은 끝에 붙인다

웹은 저장한 배치를 읽을 때 모르는 위젯과 겹친 위젯을 버리고, 배치에 없는 위젯은 끝에 붙여 운영자 프리셋이 켜는 것이면 켜고 아니면 꺼 두어야 한다(SHALL).

#### Scenario: 위젯 셋만 저장돼 있다

- **GIVEN** 판 표시가 없는 배치의 `order`가 `alerts`, `gone`, `summary`, `alerts`다
- **WHEN** 배치를 읽는다
- **THEN** `gone`과 두 번째 `alerts`는 없고 나머지 위젯이 끝에 붙는다
- **AND** 붙은 `nodes`는 켜져 있고 `pools`는 꺼져 있다

#### Scenario: 없어진 맵 축소판

- **WHEN** 판 2의 배치에 `map`이 있다
- **THEN** `map`을 버리고 나머지의 차례는 그대로다

### Requirement: 옛 판의 배치는 고른 것을 지키며 옮긴다

웹은 판 4보다 옛 배치의 `summary`를 그 자리의 `health`와 `resources`로 바꾸고, 켠 위젯과 차례가 클러스터 부하 차트를 빼고 옛 운영자 기본과
같으면 지금의 운영자 프리셋으로, 다르면 차례와 켜짐을 그대로 두고 읽어야 한다(SHALL).

#### Scenario: 옛 기본을 쓰던 사용자

- **GIVEN** 판 3의 운영자 기본(클러스터 부하 차트 켜짐)이 그대로 저장돼 있다
- **WHEN** 배치를 읽는다
- **THEN** 지금의 운영자 프리셋과 같다(클러스터 부하 차트는 꺼진다)

#### Scenario: 손댄 배치

- **GIVEN** 판 3의 배치가 `alerts`를 맨 앞에 두고 클러스터 부하 차트를 켜고 용량 여유를 껐다
- **WHEN** 배치를 읽는다
- **THEN** `alerts`, `health`, `resources` 차례이고 켜고 끈 것은 그대로다

#### Scenario: 끈 요약 숫자

- **WHEN** 옛 배치의 `hidden`에 `summary`가 있다
- **THEN** `health`와 `resources`가 모두 꺼져 있다

#### Scenario: 판 4의 배치

- **WHEN** `v`가 4인 배치에 `place`가 들어 있다
- **THEN** 차례와 켜짐은 그대로이고 `place`는 읽지 않아 모두 기본 열이다

### Requirement: 프리셋 셋은 정한 위젯을 정한 차례로 켠다

웹은 프리셋을 고르면 에너지와 GPU 카드를 뺀 위젯 가운데 그 프리셋의 것만 정한 차례로 켜고 모두 기본 열로 돌리며, 두 카드를 빼고 켠 위젯과 차례가 프리셋과 같고
그 위젯들이 기본 열에 있을 때만 그 프리셋을 고른 것으로 보여야 한다(SHALL).

#### Scenario: 운영자

- **WHEN** 운영자 프리셋이나 "기본값으로"를 고른다
- **THEN** 상태 띠, 자원 줄, 노드별 현황, VM별 사용량, 경보, 최근 작업, 용량 여유, 즐겨찾기 차례로 켜진다
- **AND** 편집 도구 줄에 "운영자"가 고른 것으로 보인다

#### Scenario: 용량 계획

- **WHEN** 용량 계획 프리셋을 고른다
- **THEN** 상태 띠, 자원 줄, 노드별 현황, 스토리지 풀 사용, 클러스터 부하 차트, VM별 사용량, 용량 여유 차례로 켜진다

#### Scenario: 최소

- **WHEN** 최소 프리셋을 고른다
- **THEN** 상태 띠, 자원 줄, 경보, 최근 작업만 켜진다

#### Scenario: 열만 옮긴 배치

- **WHEN** 운영자 프리셋에서 최근 작업을 왼쪽 열로 옮긴다
- **THEN** 고른 프리셋이 없다

#### Scenario: GPU 카드가 끼어 있다

- **GIVEN** 운영자 프리셋의 홈에 GPU 카드가 용량 여유 뒤에 끼어 있다
- **WHEN** GPU 카드를 숨기거나 다른 열로 옮긴다
- **THEN** 편집 도구 줄에 "운영자"가 그대로 고른 것으로 보인다

### Requirement: 위젯은 한 줄 전체나 두 열에 놓인다

웹은 상태 띠와 자원 줄을 한 줄 전체에, 그 사이에 이어진 나머지 위젯을 왼쪽 열과 오른쪽 기둥의 한 묶음에 배치의 차례대로 놓고, 창 폭이 768px보다 좁으면
모든 위젯을 그 차례의 한 열로 쌓아야 한다(SHALL).

#### Scenario: 운영자 프리셋

- **WHEN** 넓은 창에서 운영자 프리셋의 홈을 연다
- **THEN** 왼쪽 열은 노드별 현황, VM별 사용량이고 오른쪽 기둥은 경보, 최근 작업, 용량 여유, 즐겨찾기다

#### Scenario: 상태 띠가 가운데 있다

- **WHEN** 보이는 위젯이 `alerts`, `health`, `tasks` 차례다
- **THEN** 경보, 상태 띠, 최근 작업이 저마다 한 줄이다

#### Scenario: 휴대폰

- **WHEN** 창 폭이 768px보다 좁다
- **THEN** 상태 띠, 자원 줄, 노드별 현황이 배치의 차례대로 한 열에 쌓인다

#### Scenario: 1400px보다 좁은 창

- **WHEN** 창 폭이 768px 이상 1400px 미만이다
- **THEN** 오른쪽 기둥의 위젯은 왼쪽 열 아래에 폭에 맞는 만큼 나란히 놓인다

#### Scenario: 오른쪽 기둥의 위젯만 이어진다

- **WHEN** 최소 프리셋의 홈을 연다
- **THEN** 경보와 최근 작업은 창 폭 1024px부터 두 칸, 1536px부터 세 칸인 줄에 나란히 놓이고, 그보다 좁으면 한 열이다

### Requirement: 에너지와 GPU 카드는 용량 여유 뒤에 끼운다

웹은 에너지 카드나 GPU 카드를 쓸 수 있는 클러스터에서 저장한 배치에 그 카드가 없으면 용량 여유 뒤에 켜진 채 끼우고, 배치에 있으면 저장한 자리와 켜짐을
따르며, 쓸 수 없으면 배치에서 빼야 한다(SHALL).

#### Scenario: 전력을 읽는 클러스터

- **GIVEN** 배치에 `energy`가 없고 전력 원천이 있는 노드가 있다
- **WHEN** 관리자가 홈을 연다
- **THEN** 에너지 카드가 용량 여유 바로 뒤에 있다

#### Scenario: 두 카드를 함께 끼운다

- **WHEN** 배치에 `energy`와 `gpu`가 모두 없고 둘 다 쓸 수 있다
- **THEN** 용량 여유, GPU, 에너지의 차례다

#### Scenario: 끈 GPU 카드

- **WHEN** 저장한 배치의 `hidden`에 `gpu`가 있다
- **THEN** 배치를 다시 읽어도 GPU 카드는 꺼져 있다

#### Scenario: 쓸 수 없는 클러스터

- **WHEN** GPU를 알린 노드가 없다
- **THEN** GPU 카드가 없고 다른 위젯의 차례는 그대로다

### Requirement: 클러스터를 읽을 수 없으면 클러스터 위젯을 뺀다

웹은 루트의 `cluster.read`가 없는 사용자의 홈에서 자원 줄, 노드별 현황, 풀 사용, 클러스터 부하 차트, 용량 여유, 에너지, GPU 위젯을 빼고, 그 위젯의 자료를
묻지 않으며, 권한이 있어야 보인다는 한 줄을 보여야 한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 루트 권한이 없고 VM `web`을 볼 수 있는 사용자가 있다
- **WHEN** 그 사용자가 홈을 연다
- **THEN** 노드·용량·클러스터 차트는 클러스터를 읽을 권한이 있어야 보인다는 줄이 있다
- **AND** `GET /cluster`, `GET /metrics/cluster`, `GET /capacity`, `GET /topology/physical`을 부르지 않는다

### Requirement: 섞인 판이면 노드별 현황 자리에 옛 위젯을 둔다

웹은 `GET /capacity`가 409 `cluster_upgrading`이면 노드별 현황 자리에만 업그레이드 안내 한 줄과 용량 카드, 노드 부하 표를 두고 다른 위젯은 배치대로 보여야
한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **WHEN** `GET /capacity`가 409 `cluster_upgrading`이다
- **THEN** 모든 노드를 업그레이드하면 운영자 대시보드가 보인다는 줄과 "용량", "노드 부하"가 자원 줄 다음에 있다

#### Scenario: 노드 부하 표

- **GIVEN** 노드 30대 가운데 서버가 `node-a` 하나를 답했고, 그 네트워크 평균은 모른다
- **WHEN** 노드 부하 표를 본다
- **THEN** 줄에 평균 CPU `25.5 %`와 코어 수, 메모리 `4 GiB / 16 GiB`, 디스크 `2 KiB/s`, 네트워크 "—"가 있고 이름은 `/nodes/node-a`로 간다
- **AND** 30대 가운데 가장 바쁜 1대만 보인다고 적는다

#### Scenario: 모두 새 판이다

- **WHEN** `GET /capacity`가 200이다
- **THEN** 용량 카드와 노드 부하 표가 없고 노드별 현황이 있다

#### Scenario: 첫 답을 기다린다

- **WHEN** 첫 `GET /capacity`의 답이 아직 오지 않았다
- **THEN** 노드별 현황 자리만 "불러오는 중"이고 다른 위젯은 배치대로 보인다

#### Scenario: 용량을 읽지 못했다

- **WHEN** 첫 `GET /capacity`가 409 `cluster_upgrading`이 아닌 오류로 끝난다
- **THEN** 용량 카드와 노드 부하 표가 아니라 노드별 현황을 그린다

#### Scenario: 지표 기록이 없다

- **WHEN** 409인 동안 고른 기간의 `GET /metrics/cluster`가 답한 노드가 없다
- **THEN** 노드 부하 표에 지표 기록이 있는 노드가 없다고 적는다
- **AND** 이 표의 기간은 노드별 현황의 기간과 같은 기억을 쓴다

### Requirement: 옛 용량 카드는 도는 VM의 몫만 센다

웹의 용량 카드는 위트니스가 아닌 온라인 노드의 CPU와 메모리 가운데 그 노드에서 시작 중·실행 중·정지 중·옮기는 중인 VM이 나눠 받은 vCPU와 메모리를 보여야
한다(SHALL).

#### Scenario: 실패한 VM과 다른 노드의 VM

- **GIVEN** `node-a`에 실행 중, 정지 중, 옮기는 중, 실패한 VM이 하나씩 있고 저마다 vCPU 2개다
- **WHEN** `node-a`의 몫을 센다
- **THEN** 실패한 VM을 뺀 3대의 vCPU 6개다

#### Scenario: 빼는 노드

- **WHEN** 8코어인 온라인 노드와 오프라인 노드, 위트니스가 하나씩 있다
- **THEN** 전체는 8코어다

#### Scenario: 막대의 수준

- **WHEN** 전체가 8코어이고 도는 VM의 vCPU가 24개, 26개, 32개다
- **THEN** 코어의 4배(32개)를 한도로 보아 차례로 정상, 주의, 위험이다
- **AND** 메모리는 전체의 80 %부터 주의, 95 %부터 위험이다

### Requirement: 머리 줄은 클러스터의 이름과 크기를 한 줄로 말한다

웹 홈은 클러스터 이름을 제목으로, 리더, 버전, 노드 수, 볼 수 있는 VM 수를 그 아래 한 줄로 보이되, 아직 모르는 것은 줄에서 빼야 한다(SHALL).

#### Scenario: 두 노드 클러스터

- **GIVEN** 클러스터 `lab`의 리더가 `node-a`이고 노드 2대, VM 3대가 있으며 노드가 버전을 알리지 않았다
- **WHEN** 관리자가 홈을 연다
- **THEN** 제목은 "lab 클러스터"이고 줄은 "리더 node-a · 노드 2 · 가상 머신 3"이다

#### Scenario: 버전

- **WHEN** 버전을 알린 노드가 모두 `0.10.0`이다
- **THEN** 줄에 `0.10.0`이 있고, 둘 이상의 버전이 섞였으면 버전 대신 섞였다고 적는다

#### Scenario: 이름을 아직 모르는 리더

- **WHEN** 리더가 노드 목록에 없다
- **THEN** 클러스터 멤버의 이름을 쓰고, 그 이름도 없으면 id의 끝 8자를 쓴다

#### Scenario: 리더가 없다

- **WHEN** `GET /cluster`의 `leader`가 `null`이다
- **THEN** 줄이 "리더 없음"으로 시작한다

#### Scenario: 클러스터를 읽을 수 없는 사용자

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 홈을 연다
- **THEN** 제목은 "대시보드"다

### Requirement: 편집은 홈 위에서 하고 바꾸는 즉시 저장한다

웹은 홈의 "편집"을 누르면 주소에 `?edit=1`을 붙여 그 자리에서 편집을 열고, 바꿀 때마다 배치를 저장하며, "취소"는 편집에 들어올 때의 배치를 다시 저장하고
"완료"는 바꾼 채로 편집을 닫아야 한다(SHALL).

#### Scenario: 일반 화면에서 조절한 옆 칸 폭을 편집에도 쓴다

- **WHEN** 창 너비가 1400px 이상이고 일반 홈의 왼쪽과 오른쪽 열이 모두 찬 행에서 경계를 끈 뒤 편집한다
- **THEN** `side.dashboard`에 기억한 폭을 양쪽에 적용한다. 편집 화면은 별도의 폭 조절 손잡이를 제공하지 않는다

#### Scenario: 위젯을 숨기고 완료한다

- **WHEN** 편집에서 VM별 사용량을 숨긴다
- **THEN** 곧바로 저장한 배치의 `hidden`에 `vmUsage`가 있다
- **AND** "완료"를 누르면 주소에서 `edit`이 빠지고 편집 도구 줄이 사라진다

#### Scenario: 취소한다

- **GIVEN** 편집에서 경보와 최근 작업의 차례를 바꿨다
- **WHEN** "취소"를 누른다
- **THEN** 편집 전의 차례로 돌아가고 저장한 배치도 그 차례다

#### Scenario: 주소로 연다

- **WHEN** `/?edit=1`을 연다
- **THEN** 편집이 열린 홈이다

#### Scenario: 뒤로 간다

- **WHEN** 다른 화면에서 홈으로 와 편집을 열고 닫은 뒤 브라우저의 뒤로 가기를 누른다
- **THEN** 편집이 아니라 홈 앞에 보던 화면으로 간다

#### Scenario: 편집 중에 새로 고친다

- **WHEN** 편집에서 VM별 사용량을 숨기고 화면을 새로 고친 뒤 "취소"를 누른다
- **THEN** 새로 고친 때의 배치로 돌아가 VM별 사용량은 숨은 채다

### Requirement: 편집은 단추와 키보드로도 옮기고 옮긴 자리를 말한다

웹은 편집 중인 위젯마다 끄는 손잡이와 위·아래, 숨기기 단추를 두고, 손잡이에서 Space로 들어 화살표로 자리를 고르고 Space로 놓거나 Esc로 그만두게 하며, 한 일을
화면 읽기 프로그램에 알려야 한다(SHALL).

#### Scenario: 위로 단추

- **GIVEN** 한 열의 편집에서 VM별 사용량 바로 뒤에 경보가 있다
- **WHEN** 경보의 위로 단추를 누른다
- **THEN** 경보가 VM별 사용량 앞으로 가고 그 자리를 상태 글로 알린다

#### Scenario: 더 갈 곳이 없다

- **WHEN** 상태 띠가 맨 앞에 있다
- **THEN** 상태 띠의 위로 단추는 누를 수 없다

#### Scenario: 키보드로 옮긴다

- **WHEN** 최근 작업의 손잡이에서 Space, 위 화살표 두 번, Space를 누른다
- **THEN** 놓을 자리에 빈 칸이 열렸다가 최근 작업이 그 자리로 가고 초점은 그 손잡이에 남는다

#### Scenario: 그만둔다

- **WHEN** 든 채 화살표로 옮기고 Esc를 누른다
- **THEN** 차례가 바뀌지 않는다

#### Scenario: 터치로 옮긴다

- **WHEN** 터치로 손잡이를 0.35초 누른 뒤 움직인다
- **THEN** 위젯이 끌려 손을 뗀 자리에 놓인다
- **AND** 움직이지 않고 떼면 든 채로 남아, 다른 위젯을 누르면 그 자리에 놓인다

#### Scenario: 숨긴 뒤

- **WHEN** 위젯의 숨기기 단추를 누른다
- **THEN** 숨겼고 "위젯 추가"에서 다시 켠다고 상태 글로 알리고, 초점은 다음 위젯(없으면 앞 위젯)의 손잡이로 간다

### Requirement: 놓으면 모양이 바뀌는 자리만 받는다

웹의 편집은 한 줄 전체 위젯은 줄 사이에만, 열 위젯은 열 안이나 두 열 묶음에 붙지 않은 줄 사이에만 놓게 하고, 놓아도 보이는 모양이 그대로인 자리는 제자리로
쳐야 한다(SHALL).

#### Scenario: 상태 띠를 열 안에 놓으려 한다

- **WHEN** 운영자 프리셋의 넓은 화면에서 상태 띠를 왼쪽 열의 노드별 현황 앞으로 끈다
- **THEN** 그 자리는 받지 않고, 두 열 묶음의 앞이나 맨 끝은 받는다

#### Scenario: 바로 뒤 칸

- **WHEN** 최근 작업을 바로 다음 위젯인 용량 여유 앞에 놓는다
- **THEN** 배치가 바뀌지 않는다

#### Scenario: 한 열 화면

- **WHEN** 한 열 편집에서 상태 띠를 노드별 현황 앞에 놓는다
- **THEN** 받는다

### Requirement: 넓은 화면에서는 두 열 사이로도 옮긴다

웹의 편집은 창 폭이 1400px 이상이면 열 위젯을 끌거나 열 단추로 왼쪽 열과 오른쪽 기둥 사이를 옮기고, 기본 열이 아닌 열만 배치의 `place`에 적어야 한다(SHALL).

#### Scenario: 끌어 옮긴다

- **WHEN** 오른쪽 기둥의 최근 작업을 마우스로 왼쪽 열의 VM별 사용량 앞에 놓는다
- **THEN** 왼쪽 열은 노드별 현황, 최근 작업, VM별 사용량이고 저장한 `place`는 `{"tasks": "main"}`이다

#### Scenario: 기본 열로 돌린다

- **WHEN** 그 최근 작업의 열 단추를 누른다
- **THEN** 오른쪽 기둥으로 돌아가고 `place`에서 `tasks`가 빠진다

#### Scenario: 좁은 화면

- **WHEN** 창 폭이 1400px보다 좁은 편집에서 최근 작업을 맨 앞으로 옮긴다
- **THEN** 차례만 바뀌고 `place`는 그대로다

### Requirement: 숨긴 위젯은 위젯 추가로 다시 켠다

웹의 편집은 숨긴 위젯의 차례와 열을 배치에 남겨, 도구 줄의 "위젯 추가"로 켜면 남은 자리에, 열 끝의 추가 칸으로 켜면 그 열의 끝에,
맨 끝의 추가 칸으로 켜면 배치 차례의 맨 끝에 두어야 한다(SHALL).

#### Scenario: 도구 줄에서 켠다

- **GIVEN** VM별 사용량을 숨겼다
- **WHEN** "위젯 추가"에서 VM별 사용량을 고른다
- **THEN** 홈에 다시 보이고 저장한 `hidden`에서 빠진다

#### Scenario: 맨 끝에 더한다

- **WHEN** 맨 끝의 추가 칸에서 스토리지 풀 사용을 고른다
- **THEN** 마지막 위젯이 되고 초점이 그 손잡이로 간다

#### Scenario: 왼쪽 열 끝에 더한다

- **WHEN** 왼쪽 열 끝의 추가 칸을 연다
- **THEN** 한 줄 전체 위젯은 목록에 없고, 스토리지 풀 사용을 고르면 왼쪽 열 끝에 붙어 `place`에 `pools`가 `main`으로 남는다

#### Scenario: 넓은 화면의 맨 끝

- **GIVEN** 창 폭이 1400px 이상이고 운영자 프리셋이라 마지막 줄이 두 열 묶음이다
- **WHEN** 맨 끝의 추가 칸에서 클러스터 부하 차트를 고른다
- **THEN** 차트는 새 줄이 아니라 그 묶음의 왼쪽 열 끝에 놓인다

#### Scenario: 더 켤 것이 없다

- **WHEN** 모든 위젯이 보이는 홈에서 "위젯 추가"를 연다
- **THEN** 모든 위젯이 이미 있다고 적혀 있고, 전력 원천이나 GPU를 알린 노드가 없는 클러스터에서는 에너지와 GPU 카드가 목록에 없다

### Requirement: 그릴 수 없는 위젯은 까닭과 함께 막는다

웹은 켜져 있어도 사용자가 볼 수 없는 클러스터 위젯과 창 폭 768px 아래의 클러스터 부하 차트를 그리지 않고, "위젯 추가"에서는 에너지와 GPU 카드를 뺀 그 위젯들을
까닭을 적어 고를 수 없게 해야 한다(SHALL).

#### Scenario: 폴더 사용자

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 "위젯 추가"를 연다
- **THEN** 자원 줄은 고를 수 없고 클러스터를 읽을 권한이 있어야 보인다고 적혀 있다

#### Scenario: 휴대폰의 큰 차트

- **GIVEN** 클러스터 부하 차트를 켜 두었다
- **WHEN** 창 폭 768px 아래에서 홈을 연다
- **THEN** 그 차트가 없고, "위젯 추가"에는 휴대폰에서 보이지 않는다고 적혀 있다

### Requirement: 상태 띠를 숨겨도 처리할 것은 남는다

웹은 상태 띠를 숨기면 "지금 처리할 것"과 "지난 24시간"을 위젯들 위에 따로 보이고, 켠 위젯 가운데 그릴 수 있는 종류가 하나도 없으면 편집에서 위젯을 추가하라고 적어야 한다(SHALL).

#### Scenario: 상태 띠만 숨겼다

- **WHEN** `hidden`에 `health`가 있는 홈을 연다
- **THEN** 상태 띠는 없고 두 목록이 맨 위에 있다

#### Scenario: 모두 숨겼다

- **WHEN** 모든 위젯을 숨기고 편집을 마친다
- **THEN** 두 목록과 켠 위젯이 없다는 글이 보인다

### Requirement: 첫 걸음 카드는 VM이 없을 때만 나온다

웹 홈은 루트의 `vm.config`가 있는 사용자에게 스토리지 풀, 볼륨, VM 목록을 모두 읽은 뒤 볼 수 있는 VM이 하나도 없을 때만 첫 걸음 카드를 보여야 한다(SHALL).

#### Scenario: 새 클러스터

- **WHEN** 관리자가 VM이 없는 클러스터의 홈을 연다
- **THEN** 위젯들 위에 첫 걸음 카드가 있다

#### Scenario: VM이 생겼다

- **WHEN** 멈춘 VM 하나가 있다
- **THEN** 카드가 없다

#### Scenario: 읽기만 하는 사용자

- **WHEN** 내장 역할 `viewer`인 사용자가 VM이 없는 클러스터의 홈을 연다
- **THEN** 카드가 없다

### Requirement: 첫 걸음은 지금 할 단계를 가리킨다

첫 걸음 카드는 스토리지 풀, OS 이미지나 ISO, VM의 차례로 끝나지 않은 첫 단계를 지금 단계로 보이고, 풀 단계를 할 수 없는 사용자에게는 관리자에게
부탁하라고 적으며, 지금 단계를 할 수 없으면 뒤 단계의 단추도 감춰야 한다(SHALL).

#### Scenario: 풀이 없다

- **WHEN** 관리자가 풀이 없는 새 클러스터의 홈을 연다
- **THEN** 첫 단계가 지금 단계이고 단추는 `/storage-pools?create=1`로 간다

#### Scenario: 풀이 있다

- **WHEN** 풀은 있고 볼륨이 없다
- **THEN** 첫 단계는 끝난 것으로 보여 단추가 없고, 둘째 단계의 단추는 `/images?create=1`, ISO 링크는 `/images?tab=iso&create=1`로 간다

#### Scenario: 볼륨이 있다

- **WHEN** 풀과 볼륨이 하나씩 있다
- **THEN** 셋째 단계가 지금 단계이고 단추는 `/vms/-new`로 간다

#### Scenario: 풀을 만들 수 없는 사용자

- **GIVEN** 루트의 `cluster.admin`이 없는 `operator`가 풀이 없는 클러스터의 홈을 연다
- **WHEN** 카드를 본다
- **THEN** 첫 단계에 관리자에게 풀 만들기를 요청하라고 적혀 있고 카드에 링크가 하나도 없다

### Requirement: 첫 걸음 카드는 남은 처음 설정 하나를 함께 말한다

웹은 설정을 바꿀 수 있는 사용자의 첫 걸음 카드 아래에, 풀을 뺀 처음 설정 단계 가운데 그 사용자가 할 수 있고 끝나지 않은 첫 단계를 이름과 까닭, 만들기 링크로
한 줄 보여야 한다(SHALL).

#### Scenario: 아무것도 설정하지 않았다

- **GIVEN** VM, 풀, 네트워크, 백업 작업, 알림 받을 곳이 없다
- **WHEN** 관리자가 홈을 연다
- **THEN** 첫 걸음 카드 안에 VM이 쓸 네트워크가 없다는 줄이 하나 있고, 카드 밖에 같은 줄이 또 없다
- **AND** 그 줄의 "남은 설정 2개 더"는 `/settings#setup-guide`로 간다

#### Scenario: 나중에

- **WHEN** 그 줄의 "나중에"를 누른다
- **THEN** 줄이 사라지고 설정 화면의 처음 설정 도우미도 그 사용자에게 숨겨진다

#### Scenario: 다시 보기

- **WHEN** 설정을 바꿀 수 있는 사용자가 홈을 연다
- **THEN** 머리의 "처음 설정 다시 보기"가 `/settings?guide=1`로 간다

### Requirement: 최근 작업은 오래 도는 것과 실패를 먼저 넷까지 보인다

웹의 최근 작업 카드는 시작한 지(시작 시각이 없으면 만든 지) 3초 이상인 대기·실행 중 작업, 실패한 작업, 나머지의 차례로, 그 안에서는 새로 만든 것부터 네 개까지 보여야 한다(SHALL).

#### Scenario: 다섯 작업

- **GIVEN** 오래된 것부터 실행 중 1, 성공 2, 실패 3, 성공 4, 대기 5이고 모두 시작한 지 오래됐다
- **WHEN** 카드를 본다
- **THEN** 5, 1, 3, 4의 차례다

#### Scenario: 방금 시작한 작업

- **WHEN** 실행한 지 1초 된 작업과 어제 실패한 작업이 있다
- **THEN** 실패한 작업이 앞이다

#### Scenario: 작업이 잇달아 생긴다

- **GIVEN** 홈을 연 지 오래됐고 카드를 만지거나 이 창에서 일을 시키지 않는다
- **WHEN** 다른 사용자의 작업 셋이 1초 간격으로 생긴다
- **THEN** 첫 작업은 곧바로, 나머지는 그로부터 5초 뒤에 한꺼번에 들어온다
- **AND** 이미 보이는 줄의 상태는 기다리지 않고 바뀐다

### Requirement: 최근 작업의 줄은 상태가 바뀌어도 짜임이 그대로다

웹의 최근 작업 카드는 줄마다 작업 이름, 폭이 정해진 상태 칩, `YYYY-MM-DD HH:mm:ss`의 시각을 같은 자리에 두고, 실패의 까닭은 그 아래 제 줄에 보여야
한다(SHALL).

#### Scenario: 실행 중에서 성공으로

- **GIVEN** VM `web`을 멈추는 작업이 실행 중이다
- **WHEN** 그 작업이 성공으로 바뀐다
- **THEN** 상태 칩의 글만 바뀌고 줄의 짜임과 시각은 그대로다

#### Scenario: 실패한 작업

- **WHEN** 작업이 긴 오류로 실패했다
- **THEN** 오류가 줄 전체 폭의 제 줄에 있고 전체 글은 그 줄의 `title`에 있다

#### Scenario: 까닭을 아는 실패

- **WHEN** 실패한 작업에 사전에 있는 원인 코드가 있다
- **THEN** 그 줄은 원문 대신 사전의 짧은 이름을 보이고 원문은 `title`에 있다

#### Scenario: 오류가 남은 성공

- **WHEN** 작업이 성공했지만 오류 글이 남아 있다
- **THEN** 그 글을 위험이 아니라 주의 색으로 보인다

#### Scenario: 작업을 연다

- **WHEN** 작업 이름을 누른다
- **THEN** `/?task=<작업 id>`로 가고, 카드 머리의 링크는 `/tasks`로 간다

### Requirement: 활성 경보 카드는 앞의 다섯과 나머지 수를 보인다

웹의 활성 경보 카드는 `GET /alerts`가 답한 차례로 아직 울리지 않은 `pending`까지 다섯 줄을 심각도, 이름, 대상, 단계, 조건이 참이 된
시각과 함께 보이고, 더 있으면 남은 수를 적어야 한다(SHALL).

#### Scenario: 위험과 경고가 하나씩

- **GIVEN** `cpu-hot` 위험 경보와 기본 규칙 `default-vm-failed`의 경고가 있다
- **WHEN** 홈을 연다
- **THEN** 위험이 첫 줄이고, 둘째 줄은 규칙 이름 대신 조건의 말과 `vm/web@node-a`를 보인다
- **AND** 카드 머리의 링크는 `/alerts`로 간다

#### Scenario: 경보가 여덟 개다

- **WHEN** 답에 경보가 8개다
- **THEN** 다섯 줄과 "경보 3개 더"를 보인다

#### Scenario: 대기와 무음

- **WHEN** 답에 `pending`인 경보와 무음 `night`가 막는 경보가 있다
- **THEN** 앞의 것은 "대기"로 적힌다
- **AND** 뒤의 것에는 무음의 이름이 붙어 `/alerts?tab=silences#silence-night`로 간다

#### Scenario: 처음 읽기가 실패한다

- **WHEN** 첫 `GET /alerts`가 실패한다
- **THEN** 목록 대신 오류 글을 보인다

### Requirement: 즐겨찾기 카드는 고정한 리소스의 상태를 보인다

웹 홈은 즐겨찾기에서 읽은 목록에 없는 리소스를 빼고, 남은 것마다 상세 링크를, VM에는 단계와 `vm.power`가 있는 사용자의 전원 단추를, 노드에는 온라인 여부를 보이고, 보일 것이 없으면
편집 중일 때만 카드를 그려야 한다(SHALL).

#### Scenario: VM 셋과 노드, 풀

- **GIVEN** VM `web`(실행 중), `db`(정지), 지운 VM `gone`, 노드 `node-a`, 풀 `local`을 고정했다
- **WHEN** 홈을 연다
- **THEN** `gone`을 뺀 네 줄이고 풀은 `/storage-pools?pool=local`로 간다

#### Scenario: 전원 단추

- **WHEN** `web`의 전원 단추를 누르고, 이어 `db`의 전원 단추를 누른다
- **THEN** `web`은 정지할지 먼저 묻고, `db`는 곧바로 `POST /vms/{key}/actions/start`를 부른다

#### Scenario: 읽기만 하는 사용자

- **WHEN** `viewer`가 홈을 연다
- **THEN** 즐겨찾기에 단추가 없다

#### Scenario: 즐겨찾기가 없다

- **WHEN** 고정한 것이 없는 사용자가 홈을 연다
- **THEN** 카드가 없고, `/?edit=1`에서는 별표로 고정하라는 안내가 있는 카드가 보인다

#### Scenario: 목록이 아직 오지 않았다

- **WHEN** VM 목록은 읽었고 노드 목록은 아직 읽는 중이다
- **THEN** 고정한 노드는 브라우저가 기억한 이름과 링크로, 온라인 여부 없이 보인다

### Requirement: 풀 사용 카드는 풀마다 사용률과 수준을 보인다

웹의 스토리지 풀 사용 카드는 `GET /metrics/cluster?range=hour`가 답한 풀마다 사용량, 전체, 백분율을 보이고 80 %부터 주의, 95 %부터 위험으로 적어야 한다(SHALL).

#### Scenario: 90 %와 10 %

- **WHEN** 풀 `fast`가 90 GiB / 100 GiB, `bulk`가 10 GiB / 100 GiB를 쓴다
- **THEN** `fast`는 `90 %`와 "주의"이고 `bulk`는 수준 글이 없다

#### Scenario: 풀이 없다

- **WHEN** 답에 풀이 없다
- **THEN** 스토리지 풀이 없다고 적는다

#### Scenario: 처음 읽기가 실패한다

- **WHEN** 첫 `GET /metrics/cluster?range=hour`가 실패한다
- **THEN** 풀이 없다고 하지 않고 오류 글을 보인다

### Requirement: 용량 여유 카드는 네 자원이 언제 차는지 보인다

웹의 용량 여유 카드는 `GET /forecast`로 클러스터의 CPU, 메모리, 가장 먼저 차는 풀, 실행 중 vCPU의 지금 양과 가득 찰 날을 한 줄씩 보이고, 답이 409
`cluster_upgrading`이면 업그레이드 안내만 보여야 한다(SHALL).

#### Scenario: 자료가 있는 클러스터

- **GIVEN** 메모리가 약 20일 뒤에 차고 CPU는 늘지 않는다
- **WHEN** 카드를 본다
- **THEN** 메모리 줄에 남은 날, 날짜, 그 앞뒤 구간이 있고 CPU 줄에는 늘지 않아 가득 찰 날이 없다고 적혀 있다
- **AND** 확신이 낮은 줄에는 그렇다고 덧붙이고, 카드 머리의 링크는 `/capacity-planning`으로 간다

#### Scenario: 막 만든 클러스터

- **WHEN** 예측에 7일의 자료가 더 있어야 하고 풀이 없다
- **THEN** 풀 줄 없이 세 줄 모두 7일의 자료가 더 필요하다고 적는다

#### Scenario: 섞인 판

- **WHEN** `GET /forecast`가 409 `cluster_upgrading`이다
- **THEN** 모든 노드를 업그레이드하라는 안내만 있다

#### Scenario: 가득 찰 날의 색

- **GIVEN** 메모리는 빠르면 14일 뒤, 실행 중 vCPU는 빠르면 40일 뒤에 차고 CPU는 늘지 않는다
- **WHEN** 카드를 본다
- **THEN** 메모리의 글은 30일 안이라 위험 색, vCPU의 글은 주의 색, CPU의 글은 흐린 색이다
- **AND** 이미 가득 찬 자원의 글은 위험 색이다

#### Scenario: 찰 날을 아는 풀이 없다

- **WHEN** 어느 풀도 가득 찰 날을 모른다
- **THEN** 지금 사용률이 가장 높은 풀을 보이되, 자료가 모자란 풀은 더 차 있어도 뒤로 미룬다

#### Scenario: 처음 읽기가 실패한다

- **WHEN** 첫 `GET /forecast`가 409가 아닌 오류로 끝난다
- **THEN** 네 줄 대신 오류 글을 보이고 15분마다 다시 읽는다

### Requirement: 용량 여유 카드의 장애 대비 칩은 상태 띠와 같은 판정이다

웹의 용량 여유 카드는 상태 띠의 장애 대비 타일과 같은 판정을 칩으로 보이되, 답에 판정이 없거나 오래됐거나 HA가 꺼졌거나 지킬 HA VM이 없으면 버틴다고
하지 않고 중립으로 적고, 답을 읽지 못했으면 칩을 두지 않아야 한다(SHALL).

#### Scenario: 판정이 오래됐다

- **WHEN** `GET /ha/readiness`의 `stale`이 `true`다
- **THEN** 타일과 칩이 모두 중립 "아직 모름"이다

#### Scenario: 지킬 VM이 없다

- **WHEN** 판정은 `ok`이지만 모든 노드의 `ha_vms`가 0이다
- **THEN** 타일과 칩이 모두 중립이고 지킬 HA VM이 없다고 적는다

#### Scenario: 켤 곳이 없는 VM이 있다

- **WHEN** `node-b`가 멈추면 HA VM 하나를 켤 곳이 없다
- **THEN** 칩이 노드 이름과 VM 수를 말하고 `/capacity-planning?tab=ha`로 간다

#### Scenario: 판정을 읽지 못했다

- **WHEN** `GET /ha/readiness`를 아직 읽는 중이거나, 409 `cluster_upgrading`이거나, 읽은 뒤 다시 읽기가 실패한다
- **THEN** 칩이 없고 용량의 네 줄은 그대로다

### Requirement: 클러스터 부하 카드는 합에 넣지 못한 노드를 적는다

웹의 클러스터 부하 차트 카드는 고른 기간의 `GET /metrics/cluster`로 CPU, 메모리, 디스크, 네트워크 차트를 그리고, 답하지 않았거나 이 기록을 모르거나 시계가 어긋난
노드를 까닭과 함께 적어야 한다(SHALL).

#### Scenario: 두 노드가 빠졌다

- **GIVEN** 답의 `unreachable`에 `node-c`, `skewed`에 `node-d`가 있다
- **WHEN** 카드를 본다
- **THEN** `node-c`는 답하지 않았고 `node-d`는 시계가 어긋나 넣지 못했다고 적는다

#### Scenario: 기간을 바꾼다

- **WHEN** 카드의 기간을 1개월로 바꾼다
- **THEN** `range=month`로 다시 읽어 그린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 홈의 배치는 브라우저에 사용자마다 남는다 | `web/src/lib/prefsSync.ts::applyPrefs` `web/src/dashboard/layout.ts::readLayout` `web/src/dashboard/layout.ts::writeLayout` `web/src/lib/prefs.ts::readUserPref` | `web/src/dashboard/layout.test.ts` `web/src/lib/prefsSync.test.ts` | 시험 |
| 모르는 위젯은 버리고 새 위젯은 끝에 붙인다 | `web/src/dashboard/layout.ts::parseLayout` | `web/src/dashboard/layout.test.ts` | 시험 |
| 옛 판의 배치는 고른 것을 지키며 옮긴다 | `web/src/dashboard/layout.ts::parseLayout` `web/src/dashboard/layout.ts::LAYOUT_VERSION` | `web/src/dashboard/layout.test.ts` | 시험 |
| 프리셋 셋은 정한 위젯을 정한 차례로 켠다 | `web/src/dashboard/layout.ts::PRESETS` `web/src/dashboard/layout.ts::presetLayout` `web/src/dashboard/edit/ops.ts::presetOf` | `web/src/dashboard/layout.test.ts` `web/src/dashboard/Home.test.tsx` | 시험 |
| 위젯은 한 줄 전체나 두 열에 놓인다 | `web/src/dashboard/layout.ts::rowsOf` `web/src/dashboard/layout.ts::PLACE` `web/src/pages/DashboardPage.tsx::DashboardPage` | `web/src/dashboard/layout.test.ts` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 에너지와 GPU 카드는 용량 여유 뒤에 끼운다 | `web/src/dashboard/layout.ts::withEnergy` `web/src/dashboard/layout.ts::withGpuCard` | `web/src/dashboard/EnergyWidget.test.tsx` `web/src/gpu/use/GpuWidget.test.tsx` | 시험 |
| 클러스터를 읽을 수 없으면 클러스터 위젯을 뺀다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/pages/DashboardPage.tsx::CLUSTER_ONLY` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 섞인 판이면 노드별 현황 자리에 옛 위젯을 둔다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/NodeStripWidget.tsx::NodeStripWidget` `web/src/physical/api.ts::isUpgrading` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/widgets.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 옛 용량 카드는 도는 VM의 몫만 센다 | `web/src/dashboard/CapacityWidget.tsx::usage` `web/src/dashboard/CapacityWidget.tsx::clusterCapacity` `web/src/physical/capacity.ts::LEGACY_CPU_WARN_RATIO` `web/src/components/UsageMeter.tsx::meterLevel` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 머리 줄은 클러스터의 이름과 크기를 한 줄로 말한다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/HealthStrip.tsx::useClusterHealth` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 편집은 홈 위에서 하고 바꾸는 즉시 저장한다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/edit/EditMode.tsx::EditToolbar` `web/src/pages/DashboardPage.tsx` `web/src/dashboard/edit/EditMode.tsx::Board` `web/src/components/resize.tsx::useSideColumn` | `web/src/dashboard/Home.test.tsx` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 편집은 단추와 키보드로도 옮기고 옮긴 자리를 말한다 | `web/src/dashboard/edit/EditMode.tsx::EditCanvas` `web/src/dashboard/edit/ops.ts::stepSlot` `web/src/dnd/core.ts::step` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/edit/ops.test.ts` | 시험 |
| 놓으면 모양이 바뀌는 자리만 받는다 | `web/src/dashboard/edit/ops.ts::canDrop` `web/src/dashboard/edit/ops.ts::settle` | `web/src/dashboard/edit/ops.test.ts` | 시험 |
| 넓은 화면에서는 두 열 사이로도 옮긴다 | `web/src/dashboard/edit/ops.ts::applyDrop` `web/src/dashboard/edit/ops.ts::setColumn` `web/src/dashboard/edit/EditMode.tsx::EditCanvas` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/edit/ops.test.ts` | 시험 |
| 숨긴 위젯은 위젯 추가로 다시 켠다 | `web/src/dashboard/edit/ops.ts::toggle` `web/src/dashboard/edit/EditMode.tsx::EditToolbar` `web/src/dashboard/edit/EditMode.tsx::EditCanvas` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 그릴 수 없는 위젯은 까닭과 함께 막는다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/edit/EditMode.tsx::useHidden` | — | 코드 |
| 상태 띠를 숨겨도 처리할 것은 남는다 | `web/src/pages/DashboardPage.tsx::DashboardPage` | — | 코드 |
| 첫 걸음 카드는 VM이 없을 때만 나온다 | `web/src/dashboard/FirstSteps.tsx::useFirstStepsShown` `web/src/auth/permissions.ts::kindPrivilege` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 첫 걸음은 지금 할 단계를 가리킨다 | `web/src/dashboard/FirstSteps.tsx::FirstSteps` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 첫 걸음 카드는 남은 처음 설정 하나를 함께 말한다 | `web/src/pages/DashboardPage.tsx::SetupNudge` `web/src/settings/SetupGuide.tsx::useSetupSteps` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 최근 작업은 오래 도는 것과 실패를 먼저 넷까지 보인다 | `web/src/pages/DashboardPage.tsx::recentTasks` `web/src/tasks/unread.ts::RUNNING_SHOW_MS` `web/src/components/data-table/calm.ts::calmOrder` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 최근 작업의 줄은 상태가 바뀌어도 짜임이 그대로다 | `web/src/tasks/TaskTable.tsx::TaskTable` `web/src/tasks/TaskTable.tsx::TaskStateSlot` `web/src/tasks/failures/failure.ts::failureTitle` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 활성 경보 카드는 앞의 다섯과 나머지 수를 보인다 | `web/src/dashboard/ActiveAlertsWidget.tsx::ActiveAlertsWidget` `web/src/alerts/AlertList.tsx::AlertList` `web/src/alerts/alerts.ts::alertPhase` | — | 코드 |
| 즐겨찾기 카드는 고정한 리소스의 상태를 보인다 | `web/src/dashboard/FavoritesWidget.tsx::FavoritesWidget` `web/src/lib/recent.ts::alive` `web/src/vms/VmPowerButton.tsx::VmPowerButton` | `web/src/pages/DashboardPage.test.tsx` `web/src/lib/recent.test.ts` | 시험 |
| 풀 사용 카드는 풀마다 사용률과 수준을 보인다 | `web/src/dashboard/PoolUsageWidget.tsx::PoolUsageWidget` `web/src/components/UsageMeter.tsx::meterLevel` | `web/src/dashboard/widgets.test.tsx` | 시험 |
| 용량 여유 카드는 네 자원이 언제 차는지 보인다 | `web/src/capacity/ForecastWidget.tsx::ForecastWidget` `web/src/capacity/model.ts::firstFullPool` `web/src/capacity/model.ts::fullText` `web/src/capacity/model.ts::statusTone` | `web/src/capacity/widgets.test.tsx` `web/src/capacity/model.test.ts` | 시험 |
| 용량 여유 카드의 장애 대비 칩은 상태 띠와 같은 판정이다 | `web/src/capacity/haVerdict.ts::haVerdict` `web/src/capacity/ForecastWidget.tsx::ForecastWidget` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/capacity/widgets.test.tsx` | 시험 |
| 클러스터 부하 카드는 합에 넣지 못한 노드를 적는다 | `web/src/dashboard/ClusterChartsWidget.tsx::ClusterChartsWidget` | `web/src/dashboard/widgets.test.tsx` | 시험 |

## 확인 메모

- **Q-2076 간헐적 시험 실패** — `web/src/dashboard/Home.test.tsx`에서 위로 이동한 뒤 최근 작업 손잡이에 초점을 두고 Space를 누르면 이전 위젯의 이동 안내가 남는 경우가 있었다. 파일 전체와 단독 실행 결과가 달랐다. `web/src/dashboard/edit/EditMode.tsx::focusLater`가 다음 프레임에 초점을 되돌리지만 실패 원인과 실기 영향은 확정하지 않았다. [실행 순서와 대조](../../reviews/8c7a58b3/reproduction.md#q-2076)

- **8c7a58b3 대조** — 일반·편집 화면의 옆 칸 폭을 확인했다. 실제 장치의 포인터 동작은 미확인이다.

- **계보**:
  - 계획 61(설계 `docs/superpowers/specs/2026-11-18-ui-ux-redesign-design.md` §5.6·§5.7)이 첫 걸음과 즐겨찾기 카드를, 계획 62가 폴더 사용자의 홈을, 계획 75
    (설계 `docs/superpowers/specs/2026-11-26-operator-dashboard-design.md`)가 섞인 판의 홈을 만들었다.
  - 계획 80(설계 `docs/superpowers/specs/2026-11-30-ui-renewal-design.md` §3)이 위젯과 프리셋, 배치 저장을, 계획 81
    (설계 `docs/superpowers/specs/2026-12-01-capacity-forecast-design.md` §4)이 용량 여유 카드를 만들었다. 계획 93·94가 에너지와 GPU 카드를 배치에 끼웠고, 계획 110이
    최근 작업의 실패 줄을, 계획 85가 그 줄이 드나드는 간격을, 계획 115가 상태 띠 위젯에 두 목록을 붙였다.
  - 화면에서 바로 고치는 편집(판 5)은 계획 문서 없이 커밋 `4ee43d3f`와 안내서로만 남아 있다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 홈과 첫 걸음의 "지난 홈", 휴대폰과 당직 보기 — 섞인 판이면 대시보드 대신 계획 74까지의 홈이고, 첫 `/capacity` 답까지 자원 줄 아래가 모두
    "읽는 중"이며, 휴대폰에서는 경보, 건강 띠, 즐겨찾기 차례다 — 노드별 현황 자리만 바뀌고(첫 답도 그 자리만 기다린다) 다른 위젯은 휴대폰에서도 배치의 차례다.
    `web/src/pages/DashboardPage.tsx::DashboardPage`
  - "지난 홈" — 옛 용량 카드는 85 %를 넘으면 경고색이다 — 80 %부터 주의, 95 %부터 위험이고 vCPU는 코어의 4배를 100 %로 놓고 본다.
    `web/src/components/UsageMeter.tsx::meterLevel`
  - "지난 홈" — 루트 `cluster.read`가 없는 사용자는 자기 VM과 경보만 본다 — 지금 처리할 것, 지난 24시간, VM별 사용량, 최근 작업, 즐겨찾기도 보인다.
    `web/src/pages/DashboardPage.tsx::CLUSTER_ONLY`
  - 같은 절의 "첫 걸음"과 설계 §5.6 — 첫 걸음 카드가 VM 목록 위에도 보인다 — 홈에만 있다. `web/src/dashboard/FirstSteps.tsx::FirstSteps`
  - 같은 절의 "오른쪽 기둥" — 최근 작업의 오류는 상태 칩 옆 한 줄이다 — 그 아래 제 줄에 두 줄까지다. `web/src/tasks/TaskTable.tsx::TaskTable`
- **관련 관찰** `Q-1872` — 위젯 추가 창의 설명과 카드가 실제로 보여 주는 항목의 차이는 대장에 따로 기록했다.
- **시험이 없는 시나리오**(근거가 "시험"인 요구사항 안에서 코드로만 확인):
  - 프리셋 셋은…: "GPU 카드가 끼어 있다", 용량 계획의 차례(옛 배치를 옮긴 결과로만 단언한다)
  - 위젯은 한 줄 전체나 두 열에 놓인다: "1400px보다 좁은 창"과 "오른쪽 기둥의 위젯만 이어진다"(열 폭은 CSS 등급으로만 확인), "휴대폰"은 앞 여섯 구역의 차례만 본다
  - 에너지와 GPU 카드는…: "두 카드를 함께 끼운다", "전력을 읽는 클러스터"(시험은 배치 함수만 보고 홈을 그리지 않는다)
  - 섞인 판이면…: "첫 답을 기다린다", "용량을 읽지 못했다", 기간의 기억. 다른 위젯이 함께 있는 것은 단언하지만 차례는 휴대폰의 앞 여섯 구역만 본다
  - 옛 용량 카드는…: "막대의 수준"
  - 머리 줄은…: "클러스터를 읽을 수 없는 사용자"
  - 편집은 홈 위에서…: "뒤로 간다", "편집 중에 새로 고친다"
  - 편집은 단추와 키보드로도…: "터치로 옮긴다"(홈에서는 보지 않는다), "숨긴 뒤"의 초점
  - 숨긴 위젯은…: "넓은 화면의 맨 끝", "더 켤 것이 없다", 도구 줄로 켤 때 남은 자리로 돌아오는 것(시험은 다시 보이는 것만 본다)
  - 첫 걸음 카드는 남은 처음 설정…: "나중에", "남은 설정 2개 더"
  - 최근 작업은…: "방금 시작한 작업", "작업이 잇달아 생긴다"(드나드는 간격은 표의 시험 `web/src/components/data-table/calm.test.ts`가 본다)
  - 최근 작업의 줄은…: "까닭을 아는 실패", "오류가 남은 성공"
  - 즐겨찾기 카드는…: 노드의 온라인 여부, "목록이 아직 오지 않았다"(시험은 거르는 함수만 본다)
  - 풀 사용 카드는…: 95 %의 위험, "처음 읽기가 실패한다"
  - 용량 여유 카드는 네 자원이…: "처음 읽기가 실패한다". 색과 풀 고르기는 함수만 단언한다
  - 용량 여유 카드의 장애 대비 칩은…: "판정을 읽지 못했다"
- **근거가 "코드"인 까닭**: 활성 경보 카드는 줄의 내용과 `/alerts` 링크, 경보가 없을 때의 글에 시험(`web/src/dashboard/widgets.test.tsx`)이 있지만 다섯 줄 한도와 나머지 수,
  대기와 무음을 단언하지 않는다. 그릴 수 없는 위젯과 상태 띠를 숨겼을 때를 보는 시험은 찾지 못했다.
- **다루지 않는 것**:
  - 상태 띠, 머리 배지, 지금 처리할 것, 지난 24시간, 다시 읽지 못한 리더를 모른다고 하는 것 — `home-attention`, 판이 섞였다는 경고 — `version-compat`
  - 자원 줄, VM별 사용량, 차트마다의 기간 — `home-usage`, 노드별 현황과 자세히 판 — `home-nodes`, `?map=1`의 인프라 맵 — `infra-map`
  - 에너지 카드의 조건과 값 — `energy`, GPU 카드의 조건과 값 — `gpu-monitoring`(경보를 세는 법의 의문은 대장 `Q-1705`), 링크 경보 카드 — `alert-defaults`
  - 예측과 장애 대비의 판정, 용량 계획 화면 — `capacity`·`ha-simulation`, `GET /metrics/cluster`의 값 — `metrics-history`, 경보의 상태와 차례 — `alerts`
  - 즐겨찾기를 넣고 빼는 별표와 저장 — `command-palette`, 처음 설정의 단계 판정과 도우미 — `settings-ui`, 작업의 상태와 상세 서랍 — `tasks`
  - 줄을 읽는 동안과 스스로 시킨 일의 드나듦 규칙 — `data-table`, 조각을 받는 동안 자원 줄의 빈 칸 — `home-usage`, 메뉴와 머리줄 — `web-shell`, 원격의 홈 — `fleet-remote-screens`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 최근 작업 카드가 작업 목록을 읽는 중이거나 읽지 못했을 때도 "작업이 없습니다."라고 한다. 의심하는 까닭 — 같은 기둥의 경보, 풀 사용, 용량 여유 카드는 그때
    "불러오는 중"이나 오류 글을 보인다. 앵커 — `web/src/pages/DashboardPage.tsx::RecentTasksWidget`
  - 결함 의심: 활성 경보 카드가 답하지 않은 노드가 있어도 알리지 않아 "활성 경보가 없습니다."로 보일 수 있다. 의심하는 까닭 — 같은 답을 읽는 상태 띠의 경보 타일과 경보 화면은
    `unreachable`·`unsupported` 노드를 말한다. 앵커 — `web/src/dashboard/ActiveAlertsWidget.tsx::ActiveAlertsWidget`
  - 결함 의심: 첫 걸음의 둘째 단계를 할 수 없는 사용자에게 안내 글 대신 번역 키 `firstSteps.media.askAdmin`이 보인다. 조건 — 루트에 `vm.config`는 있고 `storage.allocate`는 없는
    사용자 정의 역할, 풀이 있고 볼 수 있는 볼륨과 VM이 없다. 의심하는 까닭 — 막힌 단계마다 그 이름의 글을 찾는데 한국어와 영어 모두 풀 단계에만 글이 있다. 없는 키를 그대로 보이는 것은
    번역 라이브러리의 기본 동작이라 화면으로 확인하지 않았다. 앵커 — `web/src/dashboard/FirstSteps.tsx::FirstSteps`
  - 의문: 프리셋이나 "기본값으로"를 고르면 꺼 둔 에너지와 GPU 카드가 다시 켜진다. 전력이나 GPU를 알린 노드가 없거나 노드 목록을 아직 읽지 못한 동안 배치를 바꿔도 끈 기억이 지워지고,
    `/?edit=1`로 바로 열어 그때 편집이 시작됐으면 "취소"도 그렇다. 앵커 — `web/src/dashboard/layout.ts::withEnergy` `web/src/dashboard/layout.ts::withGpuCard`
    `web/src/dashboard/edit/EditMode.tsx::EditToolbar`
  - 의문: 용량 여유, 풀 사용, 활성 경보 카드는 다시 읽기가 실패해도 옛 값을 표시 없이 그대로 보인다. 앵커 — `web/src/capacity/ForecastWidget.tsx::ForecastWidget`
    `web/src/dashboard/PoolUsageWidget.tsx::PoolUsageWidget` `web/src/dashboard/ActiveAlertsWidget.tsx::ActiveAlertsWidget`
  - 의문: 노드를 고정한 뒤 노드를 읽을 권한을 모두 잃은 사용자의 즐겨찾기 카드에 그 노드의 이름과 링크가 남는다. 그 브라우저가 전에 기억한 이름이고 새로 드러나는 값은 없다. VM과 풀은
    서버가 거른 목록이 와서 빠진다. 앵커 — `web/src/lib/recent.ts::alive` `web/src/dashboard/FavoritesWidget.tsx::FavoritesWidget` `web/src/auth/permissions.ts::Permissions`
  - 의문: 첫 걸음 카드는 `vm.create`가 아니라 루트의 `vm.config`를 본다. 폴더에서만 만들 수 있거나 `vm.create`만 있는 사용자에게는 카드가 없고, `vm.config`만 있는 사용자에게는 만들 수
    없는데도 "VM 만들기" 단추가 나온다. 안내서는 VM을 만들 권한이 있을 때라고 한다. 앵커 — `web/src/dashboard/FirstSteps.tsx::useFirstStepsShown` `web/src/auth/permissions.ts::kindPrivilege`
  - 의문: 저장한 배치가 없는 사용자가 편집을 열었다가 아무것도 바꾸지 않고 "취소"해도 지금의 기본 배치가 저장된다. 그 뒤 제품의 기본이 바뀌어도 따라가지 않는다(저절로 옮기는 것은 판 4보다
    옛 배치뿐이다). 앵커 — `web/src/dashboard/edit/EditMode.tsx::EditToolbar` `web/src/dashboard/layout.ts::parseLayout`
  - 의문: 머리 줄의 VM 수에 템플릿이 든다. 자원 줄의 할당은 템플릿을 뺀다. 앵커 — `web/src/pages/DashboardPage.tsx::DashboardPage`
  - 의문: "위젯 추가"의 설명이 카드와 다르다. 풀 사용은 디스크 할당도, 즐겨찾기는 VM과 노드만, 상태 띠는 자원 줄까지라고 하지만, 풀 사용 카드는 사용만, 즐겨찾기는 풀도 보이고 자원 줄은
    따로인 위젯이다. 앵커 — `web/src/dashboard/edit/EditMode.tsx::EditToolbar` `web/src/dashboard/PoolUsageWidget.tsx::PoolUsageWidget`
