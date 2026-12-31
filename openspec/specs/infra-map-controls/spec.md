# infra-map-controls

> 기준 main `1100a375` (2026-12-31) · 도메인 web · 계보 계획 70, 75, 77, 80, 82, 101 · 안내서 `docs/guide/web-ui.md#클러스터-지도-화면`

## Purpose

인프라 맵을 다루는 법이다. 주소의 `focus`로 원소를 가리키고, 끌기·휠·단추·키로 보기를 움직이며, 노드·VM·포트·레일·화살표를 가리키거나 누르거나
키보드로 골라 카드와 서랍을 열고, 그림 대신 목록으로 본다. 홈의 넓은 서랍(`/?map=1`)에서 연 맵을 기준으로 적고, 홈에 놓인 작은 맵과 다른 조작은 구분한다. 맵이 무엇을 어떻게 그리는지는
`infra-map`, 켜고 끄는 층은 `infra-map-layers`가 다룬다.

## Requirements

### Requirement: 주소의 focus는 네 모양만 알아듣는다

웹은 주소의 `focus`를 `node:<이름|id>`, `vm:<이름|id>`, `port:<노드>/<포트>`, `rail:<운반자>` 가운데 하나로 읽고, 그 밖의 글이면 초점 요청이
없는 것으로 다뤄야 한다(SHALL).

#### Scenario: 알아듣는 글

- **WHEN** `focus`가 `node:n1`, `vm:web:1`, `rail:vmbr0`이다
- **THEN** 차례로 노드 `n1`, VM `web:1`(첫 `:` 뒤가 모두 이름), 레일 `vmbr0`을 가리킨다

#### Scenario: 노드 이름에 빗금이 있는 포트

- **WHEN** `focus`가 `port:a/b/eno1`이다
- **THEN** 마지막 `/` 앞을 노드로 읽어 노드 `a/b`의 포트 `eno1`을 가리킨다

#### Scenario: 알아듣지 못하는 글

- **WHEN** `focus`가 `n1`, `node:`, `port:n1`, `port:/eno1`, `port:n1/`, `disk:x` 가운데 하나다
- **THEN** 맵은 초점 요청 없이 연 것과 같다

### Requirement: 주소로 찾은 노드나 VM에 초점을 준다

웹은 그림 보기에서 거른 뒤 남은 노드·VM을 이름 우선, 그다음 id로 찾고, 해당 노드나 개별 VM 칸이 있으면 맵 안에서는 그 원소에, 화면에서는 소속 노드에 초점을 두되 상세 서랍은 열지 않아야 한다(SHALL).

#### Scenario: VM을 가리킨 주소

- **GIVEN** 그림 보기에서 노드 `n1`에 VM `web`의 개별 타일이 보인다
- **WHEN** `focus=vm:web`으로 맵을 연다
- **THEN** 화면 초점은 `n1`에 있고 맵 안의 초점은 `web`의 타일이며, 큰 맵 서랍 위에 상세 서랍은 열리지 않는다
- **AND** Enter를 누르면 `web`의 서랍이 열린다

#### Scenario: 접힌 꺼진 VM

- **GIVEN** 그림 보기의 `n1`에서 VM 130대 중 꺼진 65대가 띠 하나로 접혀 있고 `bulk004`가 그 안에 있다
- **WHEN** `focus=vm:bulk004`로 맵을 연다
- **THEN** 그 노드의 띠를 펼치고 `bulk004`의 칸에 초점을 준다

#### Scenario: 이름과 id가 겹친다

- **GIVEN** 한 노드의 이름이 다른 노드의 id와 같은 글이다
- **WHEN** 그 글로 `focus=node:…`를 연다
- **THEN** 이름이 맞는 노드를 고른다

#### Scenario: 없는 대상

- **WHEN** 클러스터에 없는 노드를 `focus=node:nope`으로 가리킨다
- **THEN** 이 주소 때문에 초점을 옮기지 않는다

#### Scenario: 요약 단계의 VM

- **GIVEN** 그림의 요약 단계에서 `web`의 칸은 배치돼 있지만 상태 막대만 보인다
- **WHEN** `focus=vm:web`으로 연다
- **THEN** 맵 안의 초점은 `web`에 두되 그 타일이 보이도록 자동 확대하지 않는다

### Requirement: 포트와 레일의 초점은 네트워크 층을 기억하지 않고 켠다

웹은 포트나 레일의 초점 요청에 네트워크 층을 켜고 포트 요청을 처리할 때에는 그림 보기로 전환하되 사용자가 저장한 층과 보기는 바꾸지 않아야 한다(SHALL).

#### Scenario: 포트를 가리킨 주소

- **GIVEN** 사용자가 층을 고른 적이 없다(기본은 부하만)
- **WHEN** `focus=port:n1/eno1`로 맵을 연다
- **THEN** 네트워크 층이 켜지고 물리 관계를 읽은 뒤 `eno1`의 카드가 뜬다
- **AND** 브라우저에 기억한 층은 여전히 없고 포트 서랍은 열리지 않는다

#### Scenario: 목록을 저장한 사용자가 포트 주소를 연다

- **GIVEN** 저장한 보기는 `list`이고 물리 관계에 `n1`의 `eno1`이 있다
- **WHEN** `/?map=1&focus=port:n1/eno1`을 연다
- **THEN** 그림에서 `n1`의 `eno1` 카드가 보이고 브라우저의 `clusterMap.mode`는 `list`다

#### Scenario: 그 뒤에 층을 끈다

- **GIVEN** 그 주소로 연 맵에서 네트워크 층이 켜져 있다
- **WHEN** 사용자가 네트워크 층의 체크를 푼다
- **THEN** 같은 `focus`가 주소에 남아 있어도 층을 다시 켜지 않는다

### Requirement: 주소가 가리키는 포트나 레일의 초점을 정한다

웹은 그림에 남은 노드의 포트 요청에서 본딩을 끊긴 구성 포트 우선으로 풀고 배치에 해당 포트가 없으면 노드로, 레일 요청에서는 운반자가 일치하는 첫 레일에 연결선이 있으면 그 첫 선의 노드를 통해 레일로 초점을 옮겨야 한다(SHALL).

#### Scenario: 본딩 이름

- **GIVEN** `n1`의 `bond0`은 `eno1`과 `eno2`로 되어 있고 둘 다 연결돼 있다
- **WHEN** `focus=port:n1/bond0`을 연다
- **THEN** 첫 구성 포트 `eno1`에 초점을 준다

#### Scenario: 끊긴 구성 포트

- **GIVEN** `bond0`의 구성 포트 가운데 `eno2`가 끊겼다
- **WHEN** `focus=port:n1/bond0`을 연다
- **THEN** 끊긴 `eno2`에 초점을 준다

#### Scenario: 포트 줄에 없는 포트

- **GIVEN** `eno4`는 `n1`에 있지만 포트 줄에 그리지 않는다
- **WHEN** `focus=port:n1/eno4`를 연다
- **THEN** 노드 `n1`에 초점을 준다

#### Scenario: 물리 관계를 읽을 수 없다

- **GIVEN** 위임 등으로 `n1`은 읽을 수 있어 그림에 남았으나 루트 `cluster.read`가 없어 물리 자료가 없거나 `GET /topology/physical`이 403·409로 답한다
- **WHEN** `focus=port:n1/eno1`을 연다
- **THEN** 노드 `n1`에 초점을 준다

#### Scenario: 레일

- **WHEN** `focus=rail:underlay`를 연다
- **THEN** 그 레일에 선이 있는 첫 노드에 화면 초점을 두고 맵 안의 초점은 레일에 둔다

#### Scenario: 요약 단계에서만 감춘 포트

- **GIVEN** `n1`의 `eno1`이 배치에 있지만 요약 단계라 포트 줄이 안 보인다
- **WHEN** 그림에서 `focus=port:n1/eno1`을 연다
- **THEN** 화면 초점은 `n1`이고 맵 안의 초점은 `eno1`이다

### Requirement: 주소의 초점은 한 번만 쓰고 맵은 주소를 고치지 않는다

웹은 큰 맵 서랍을 열어 둔 동안 같은 `focus` 요청을 한 번만 처리하고, 맵 안에서 초점을 옮기거나 상세 서랍을 여닫을 때 주소의 `map`과 `focus`를 유지해야 한다(SHALL).

#### Scenario: 자료가 바뀐다

- **GIVEN** `focus=vm:web`으로 맞춘 뒤 사용자가 다른 노드로 초점을 옮겼다
- **WHEN** VM 목록이 바뀌어 맵을 다시 그린다
- **THEN** 초점을 `web`으로 되돌리지 않는다

#### Scenario: 맵 안에서 옮긴다

- **WHEN** `/?map=1&focus=node:n1`로 연 맵에서 `n2`로 옮겨 서랍을 연다
- **THEN** 주소는 `/?map=1&focus=node:n1` 그대로다

#### Scenario: 요청을 지웠다가 다시 보낸다

- **GIVEN** 그림에서 `focus=node:n1`을 처리한 뒤 `n2`로 이동했다
- **WHEN** 주소에서 `focus`만 지운 뒤 다시 `focus=node:n1`을 넣는다
- **THEN** `n1`로 다시 초점을 옮긴다

#### Scenario: 처음 자료에 없던 노드

- **GIVEN** `focus=node:n9`을 처음 처리할 때 `n9`이 클러스터에 없다
- **WHEN** 주소를 유지한 채 자료 갱신으로 `n9`이 생긴다
- **THEN** 새 노드로 자동 이동하지 않는다

### Requirement: 확대는 맞춘 크기의 0.25배에서 24배까지다

웹은 맵의 확대를 그림 전체를 맞춘 크기의 0.25배에서 24배 사이로 제한하고 휠로 확대하거나 축소할 때에는 맞춤 여백을 반영해 포인터가 가리키는 점을 유지해야 한다(SHALL).

#### Scenario: 확대 단추

- **WHEN** 확대 단추를 스무 번 누른다
- **THEN** 한 번에 1.5배씩 커지다가 24배에서 멈춘다

#### Scenario: 휠

- **GIVEN** 그림과 상자의 가로세로 비가 같아 맞춤 여백이 없고 현재 배율은 1배다
- **WHEN** 그림 위에서 픽셀 단위 `deltaY=-100`으로 휠을 굴린다
- **THEN** 포인터가 가리키는 점을 유지하며 1.35배로 커진다

#### Scenario: 그림 양옆에 맞춤 여백이 있다

- **GIVEN** 원점이 (0, 0)인 100×100 보기를 200×100px 상자 가운데에 맞춰 양옆에 50px씩 남았다
- **WHEN** 상자 왼쪽 위에서 (75, 50)px인 점을 기준으로 1.35배 확대한다
- **THEN** 그 위치의 보기 좌표는 확대 전후 모두 (25, 50)이다

#### Scenario: 축소의 한도

- **WHEN** 축소 단추를 거듭 누른다
- **THEN** 맞춘 크기의 0.25배에서 멈춘다

#### Scenario: 휠 단위와 한 번의 한도

- **GIVEN** 각각 1배에서 시작한다
- **WHEN** 휠을 −10px, −3줄, −1쪽만큼 각각 굴린다
- **THEN** 한 줄은 33px, 한 쪽은 800px로 환산하고 100px당 한 눈금, 한 번에 최대 두 눈금까지 반영해 각각 `1.35^0.1`, `1.35^0.99`, `1.35²`배가 된다

#### Scenario: 가운데를 기준으로 확대하고 축소한다

- **GIVEN** 그림 전체를 맞췄다
- **WHEN** 확대 단추나 `+`로 한 번 확대하고 축소 단추나 `-`로 한 번 축소한다
- **THEN** 보기 중심은 그대로이고 배율은 1배에서 1.5배로, 다시 1배로 바뀐다

### Requirement: 두 손가락의 간격에 따라 확대하거나 축소한다

웹은 두 번째 손가락이 닿으면 진행 중인 VM 끌기를 취소하고, 두 손가락이 닿은 동안 맞춤 여백을 반영한 두 손가락의 중점을 기준으로 간격의 변화 비율만큼 보기를 확대하거나 축소해야 한다(SHALL).

#### Scenario: 두 손가락의 중점

- **GIVEN** 맞춤 여백이 없고 1배인 그림 위에 손가락 둘을 80px 간격으로 댔다
- **WHEN** 중점을 유지하며 120px로 벌렸다가 60px로 오므린다
- **THEN** 중점을 기준으로 배율이 1.5배, 0.75배가 된다

#### Scenario: 위아래에 맞춤 여백이 있는 그림의 두 손가락 확대

- **GIVEN** 원점이 (0, 0)인 100×100 보기를 100×200px 상자 가운데에 맞추고 상자 왼쪽 위에서 (20, 75)px와 (60, 75)px에 손가락을 댔다
- **WHEN** 두 번째 손가락을 (80, 75)px로 움직인다
- **THEN** 새 중점 (50, 75)px에 해당하는 보기 좌표 (50, 25)를 기준으로 1.5배 확대한다

#### Scenario: 두 번째 손가락을 댔다가 뗀다

- **GIVEN** 터치로 `web`을 끌고 있다
- **WHEN** 다른 손가락을 대고 나서 그 손가락을 떼거나 해당 포인터 입력을 취소한다
- **THEN** 두 번째 손가락이 닿을 때 VM 끌기가 취소되고 두 손가락 중 하나가 떨어지거나 취소되면 확대·축소가 끝난다

### Requirement: 마우스 조작을 안내하고 빈 곳을 끌면 보기를 옮긴다

웹은 맵의 위치와 화면 폭, 노드 수, 권한에 맞는 마우스 조작을 그림 아래에 안내하고, 끌어 옮길 수 있는 VM 타일이 아닌 곳을 끌면 포인터가 움직인 만큼 보기를 옮겨야 한다(SHALL).

#### Scenario: 큰 맵과 홈에서 마우스 조작을 읽는다

- **WHEN** 큰 맵과 홈 맵을 각각 그림으로 본다
- **THEN** 두 곳 모두 클릭으로 상세 정보 보기와 빈 곳 끌기를 안내한다. 큰 맵에는 더블클릭으로 노드·VM 열기와 휠로 확대·축소하기가 나온다
- **AND** 홈에서는 더블클릭 안내가 없고 확대·축소는 Ctrl과 휠을 함께 쓰라고 안내한다. 목록 보기에는 이 마우스 안내가 없다

#### Scenario: 끌어 옮기기 안내를 표시한다

- **GIVEN** 그림에 노드 블록이 2개 있고 사용자가 한 곳 이상에서 `vm.migrate`를 갖는다
- **WHEN** 화면 폭이 768px일 때 홈 맵을 연다
- **THEN** 실행 중인 VM을 다른 노드로 끌면 확인 창이 열린다고 안내한다
- **AND** 홈에서 화면 폭이 767px 이하이거나 그림의 노드 블록이 하나뿐이거나 해당 권한이 어디에도 없으면 그 줄을 생략한다. 큰 맵에는 이 폭 제한이 없다

#### Scenario: 노드나 꺼진 VM에서 시작한 끌기

- **WHEN** 노드 블록이나 꺼진 VM의 타일을 눌러 오른쪽 아래로 끈다
- **THEN** 보기가 움직이고 VM을 들지 않는다

#### Scenario: 상자가 그림보다 넓다

- **GIVEN** 1000 × 1000 크기의 보기를 2000 × 500px 상자에 맞춰 그렸다
- **WHEN** 1px 끈다
- **THEN** 더 줄어든 세로에 맞춰 보기를 2만큼 옮긴다

#### Scenario: 오른쪽 단추와 취소

- **WHEN** 그림을 마우스 오른쪽 단추로 20px 끌거나, 왼쪽 단추로 누른 뒤 포인터 입력이 취소된 상태에서 20px 움직인다
- **THEN** 어느 경우에도 그 20px만큼 보기를 옮기지 않는다

### Requirement: 보기를 움직인 뒤에는 자료가 바뀌어도 다시 맞추지 않는다

웹은 맞춘 뒤 보기 이동이나 배율 조절이 없을 때만 그림 크기 변화에 맞춰 보기를 다시 맞춰야 한다(SHALL).

#### Scenario: 움직인 적이 없다

- **WHEN** 노드가 하나 늘어 그림이 커진다
- **THEN** 그림 전체가 들어가게 다시 맞춘다

#### Scenario: 확대한 뒤

- **GIVEN** 사용자가 한 노드를 확대해 보고 있다
- **WHEN** 노드가 하나 늘어 그림이 커진다
- **THEN** 보기는 그대로다. 맞추기 단추나 `0`을 누르면 다시 저절로 맞춘다

### Requirement: 초점의 기준점이 보기 밖이면 가운데로 옮긴다

웹은 그림에서 탐색 키나 주소 요청으로 초점을 옮길 때 대상의 기준점이 현재 보기 밖에 있으면 배율을 유지한 채 그 점을 중앙에 두고 자동 맞춤을 멈춰야 한다(SHALL).

#### Scenario: 보기 밖의 노드

- **GIVEN** 보기의 가로·세로 범위가 각각 0~100이고 `n2`의 윗면 중심은 (140, 50)이다
- **WHEN** →로 `n2`에 이동한다
- **THEN** 가로 범위가 90~190으로 바뀌고 세로 범위는 그대로이며, 다음 자료 갱신으로 그림이 커져도 다시 맞추지 않는다

#### Scenario: 보기 안의 타일

- **GIVEN** 가로·세로 범위가 각각 0~100이고 `web`의 윗면 중심은 (75, 20)이다
- **WHEN** `focus=vm:web`을 처리한다
- **THEN** 초점만 바꾸고 보기 범위는 그대로 둔다

### Requirement: 확대 키는 Ctrl이나 ⌘과 함께면 브라우저에 남긴다

웹은 그림에 초점이 있을 때 `+`·`=`를 확대, `-`를 축소, `0`을 맞추기로 받되 Ctrl·⌘·Alt와 함께 누른 것은 막지 않아야 한다(SHALL).

#### Scenario: 그냥 누른다

- **WHEN** 노드에 초점을 두고 `-`나 `0`을 누른다
- **THEN** 맵이 키를 받아 축소하거나 맞춘다

#### Scenario: Ctrl이나 ⌘과 함께

- **WHEN** Ctrl이나 ⌘을 누른 채 `-`, `+`, `=`, `0`을 누른다
- **THEN** 맵은 키를 막지 않아 브라우저의 쪽 확대가 그대로 된다

#### Scenario: Alt와 함께

- **WHEN** 노드에서 Alt와 `+`를 함께 누른다
- **THEN** 맵이 키를 가로채지 않는다

### Requirement: 가리킨 것과 이어진 것만 진하게 남긴다

웹은 VM을 끌지 않을 때 마우스가 가리킨 원소를 키보드 초점보다 우선해 카드를 띄우고, 노드·타일·포트는 소속 노드와 화살표로 이어진 이웃을, 레일이면 같은 운반자에 연결된 노드들을 강조해야 한다(SHALL).

#### Scenario: 포트를 가리킨다

- **WHEN** 노드 `n1`의 포트 `eno3`을 마우스로 가리킨다
- **THEN** 노드가 아니라 그 포트의 카드가 뜬다

#### Scenario: 레일을 가리킨다

- **GIVEN** 판 `a`의 `n1`과 판 `b`의 `n2`에 각각 `underlay`로 가는 선이 있고 `n3`에는 그 선이 없다
- **WHEN** 판 `a`의 레일 `underlay`를 가리킨다
- **THEN** `n1`과 `n2`가 진해지고, 화살표로만 `n1`에 이어진 `n3`은 흐리다

#### Scenario: 꼬리표를 가리킨다

- **GIVEN** 위트니스의 `⚠ 1` 꼬리표가 다른 노드의 블록 위에 그려졌다
- **WHEN** 그 꼬리표를 가리킨다
- **THEN** 꼬리표가 붙은 위트니스의 카드가 뜬다

#### Scenario: 포인터와 초점이 함께 있다

- **GIVEN** 키보드 초점은 `n1`에 있다
- **WHEN** 마우스로 `n2`를 가리킨다
- **THEN** `n2`의 카드를 보이고, 포인터가 그림을 떠나면 `n1`의 카드로 돌아온다. 터치는 가리키기로 보지 않는다

### Requirement: 카드는 꼬리표와 색이 뜻하는 까닭을 글로 보인다

웹은 노드 카드에 상태와 경보 수·앞 세 경보 이름 및 강제 차단 확인 실패 사유를 해당할 때 표시하고, 위트니스 이외의 노드에는 자원과 자료가 있는 하드웨어 상태를, VM 카드에는 사양·상태·HA 보호 여부를 표시해야 한다(SHALL).

#### Scenario: 강제 차단 장치 확인 실패

- **GIVEN** `n1`의 마지막 강제 차단 장치 확인이 `ipmi: timeout`으로 실패했다
- **WHEN** `n1`의 카드가 뜬다
- **THEN** 실패했다는 글과 `ipmi: timeout`이 있다

#### Scenario: HA를 무시하도록 정한 VM

- **WHEN** `spec.ha`가 `true`인 VM과 상태가 `ignored`인 VM의 카드를 본다
- **THEN** 앞의 것에만 HA 칩이 있다

#### Scenario: 경보가 많은 노드

- **GIVEN** 노드에 울리는 경보가 다섯이다
- **WHEN** 그 노드의 카드가 뜬다
- **THEN** 경보 수 5와 앞의 셋의 이름만 있다

#### Scenario: 일반 노드의 자원과 VM 수

- **GIVEN** `n1`은 온라인이고 CPU 72%, 메모리 64%, 할당률 80%이며 VM 3대 중 2대가 실행 중이고 따로 숨김 1대와 템플릿 1대가 있다
- **WHEN** 사용률 30%인 로컬 풀 `a`와 준비되지 않은 `b`가 있는 `n1`을 가리킨다
- **THEN** 상태·부하·CPU 수와 메모리 용량·할당률, 실행 2대와 전체 3대, 숨김·템플릿 각 1대, `a`의 30%와 `b`의 미준비가 보인다

#### Scenario: 자료가 없는 노드와 위트니스

- **WHEN** 부하와 하드웨어 자료가 없는 일반 노드 `n2`와 위트니스 `w1`의 카드를 차례로 본다
- **THEN** `n2`에는 부하 모름 안내가 있고 하드웨어 표가 없으며, `w1`에는 자원·VM 수·풀·하드웨어 부분이 없다

#### Scenario: 이상 부품이 넷이다

- **WHEN** 이상 부품이 네 개인 일반 노드 `n1`을 가리킨다
- **THEN** 하드웨어 상태와 앞 세 부품의 이름·상태, 남은 한 개라는 표시가 있다

#### Scenario: 옮겨 오는 VM의 자리

- **GIVEN** `mig`는 소켓 수가 생략된 4코어, 2048 MiB VM으로 `n1`에서 `n2`로 디스크를 62% 복사했다
- **WHEN** `n2`의 유령 타일을 가리킨다
- **THEN** `mig`의 상태, 4 vCPU, 2 GiB, `n1`과 대상 `n2`, 62%가 보인다

### Requirement: 누른 점에서 맨 앞에 보이는 것을 고른다

웹은 가리키거나 누른 점에서 화살표의 선·글, 나중에 그린 노드 글·꼬리표, 앞쪽 노드부터 타일·포트·블록, 레일, 대상이 속한 노드 순으로 찾고 요약 단계와 묶음의 타일 자리는 노드로 처리해야 한다(SHALL).

#### Scenario: 쌓인 타일

- **GIVEN** 한 노드에 VM이 17대라 타일이 두 층이다
- **WHEN** 첫 타일의 윗면 가운데를 누른다
- **THEN** 그 위에 쌓인 타일의 VM을 고른다. 아래 타일은 보이는 옆면을 누르면 고른다

#### Scenario: 요약 단계와 묶음 노드

- **WHEN** 요약 단계의 상태 막대나, 묶음으로 그린 노드의 칸 자리를 누른다
- **THEN** 그 노드를 고른다

#### Scenario: 빈 곳

- **WHEN** 화살표·글·꼬리표·블록·타일·포트·레일이 하나도 걸치지 않은 일반 판의 빈 바닥을 누른다
- **THEN** 아무것도 고르지 않는다

#### Scenario: 화살표 글과 노드 이름이 겹친다

- **GIVEN** `mig`의 화살표 글이 `n1`의 이름 위에 있다
- **WHEN** 화살표 글을 가리킨 뒤 누른다
- **THEN** 카드에는 `mig`의 화살표 이름이 나오고 화살표 서랍이 열린다

### Requirement: 누르거나 Enter를 치면 그 원소의 서랍이 열린다

웹은 큰 맵 서랍에서 노드·VM·화살표·포트·레일을 클릭하거나 탐색 가능한 원소에서 Enter·Space를 받으면 해당 서랍을, "+N"·볼 수 없는 VM·"배치 안 됨" 판에서는 VM 목록 서랍을 열어야 한다(SHALL).

#### Scenario: VM 타일

- **WHEN** 켜진 VM `web`의 타일을 끌지 않고 누른다
- **THEN** `web`의 서랍이 열리고 VM을 들지 않는다

#### Scenario: 포트

- **WHEN** 포트 `eno1`에 초점을 두고 Enter를 누른다
- **THEN** 스위치와 브리지, 네트워크가 적힌 `eno1`의 서랍이 열린다

#### Scenario: VM 목록 서랍

- **WHEN** `n2`의 "볼 수 없음" 칸에서 서랍을 연다
- **THEN** 제목은 `n2`의 VM이고 사용자가 볼 수 있는 VM만 있다. 이름의 일부를 적으면 대소문자를 가리지 않고 거른다

#### Scenario: 끌다가 뗀 누르기

- **WHEN** 일반 끌기에서 누른 점과 마지막 `click` 지점이 가로 3px, 세로 4px 떨어져 있다
- **THEN** 직선거리가 5px라 서랍을 열지 않는다. 실제 VM 끌기를 끝낸 직후의 클릭은 거리와 관계없이 무시한다

#### Scenario: 휴대폰

- **WHEN** 화면 너비가 각각 767 CSS px와 767.5 CSS px일 때 노드를 누른다
- **THEN** `max-width: 767px`에 맞는 첫 화면은 아래에서, 둘째는 오른쪽에서 노드 서랍이 나온다

#### Scenario: 누른 자리 근처로 돌아온다

- **GIVEN** VM을 끌지 않았다
- **WHEN** 20px 움직였다가 처음 누른 점에서 4px 떨어진 `n1`을 클릭한다
- **THEN** `n1`의 서랍이 열린다

#### Scenario: 원본과 유령 타일

- **GIVEN** `mig`가 `n1`에서 `n2`로 이동 중이다
- **WHEN** `n2`에 보이는 유령 타일을 누른다
- **THEN** 원본과 같은 `mig`의 VM 서랍이 열린다

#### Scenario: VM 목록에서 이름을 거른다

- **GIVEN** `n2`의 VM 목록에 `web01`이 있고 템플릿 `web02`는 빠져 있다
- **WHEN** 검색어로 `  WEB  `을 넣고 이어서 `db99`로 바꾼다
- **THEN** 앞뒤 공백과 대소문자를 무시해 처음에는 `web01`이 나오고 일치 항목이 없는 `db99`에는 VM이 없다는 안내가 나온다

### Requirement: Shift+Enter는 서랍 없이 상세 화면으로 간다

웹은 Shift+Enter나 Ctrl·⌘ 클릭으로 노드·VM을 고르면 이름을 URL로 부호화한 `/nodes/<이름>`·`/vms/<이름>`으로 이동하고, VM 목록 칸·배치 안 됨 판·화살표·포트·레일에는 해당 서랍을 열어야 한다(SHALL).

#### Scenario: 노드

- **WHEN** 노드 `n1`에 초점을 두고 Shift+Enter를 누른다
- **THEN** 주소가 `/nodes/n1`이 된다

#### Scenario: 상세 화면이 없는 원소

- **WHEN** `n2`의 "볼 수 없음" 칸에서 Shift+Enter를 누른다
- **THEN** `n2`의 VM 목록 서랍이 열리고, 닫으면 초점은 `n2`로 돌아온다

#### Scenario: Ctrl이나 ⌘과 함께 누르기

- **WHEN** ⌘을 누른 채 VM `web`의 타일을 누른다
- **THEN** 서랍 없이 `/vms/web`으로 간다

#### Scenario: 더블클릭 이벤트가 그림에 도착한다

- **WHEN** 그림이 이름이 `web:1`인 VM 타일에서 `dblclick`을 받는다
- **THEN** `/vms/web%3A1`로 이동한다

### Requirement: Esc는 안쪽부터 하나씩 닫는다

웹은 Esc를 받으면 맵 위에 열린 서랍, 타일·포트·레일 단계, 끌어 옮기기 가운데 안쪽 하나만 물리고, 그런 것이 없을 때만 큰 맵 서랍을 닫아야 한다(SHALL).

#### Scenario: 타일 단계

- **GIVEN** 맵 서랍에서 `n1`의 타일에 들어가 있다
- **WHEN** Esc를 누른다
- **THEN** 초점이 노드 `n1`로 나오고 맵 서랍은 열려 있다

#### Scenario: 노드 서랍이 열려 있다

- **WHEN** 맵 위에 열린 `n1`의 서랍에서 Esc를 누른다
- **THEN** 그 서랍만 닫히고 초점은 `n1`로 돌아온다. 서랍이 막 열린 때에 온 Esc도 같다

#### Scenario: 노드 단계

- **WHEN** 안쪽에 열린 것이 없고 노드에 초점이 있을 때 Esc를 누른다
- **THEN** 큰 맵 서랍이 닫힌다. 그때 주소에서 빠지는 것은 `infra-map`이 다룬다

### Requirement: 화살표 키가 모든 노드에 닿는다

웹은 그림을 탭 정지 하나로 두고, 노드에 초점이 있으면 ←·→로 같은 줄의 옆 노드, ↑·↓로 앞뒤 줄의 가장 가까운 노드, 판의 끝에서는 이웃 판의 가장 가까운
노드, Home·End로 읽는 차례의 첫·끝 노드로 옮겨야 한다(SHALL).

#### Scenario: 판을 넘는다

- **GIVEN** 판 `x`의 오른쪽 끝이 `b`이고 옆 판 `y`에 `d`가 있다
- **WHEN** `b`에서 →를 누른다
- **THEN** 초점이 `d`로 가고, `d`에서 →를 누르면 갈 곳이 없어 그대로다

#### Scenario: 배치 안 됨 판

- **WHEN** 마지막 줄의 노드에서 ↓를 누르거나 End를 누른다
- **THEN** 초점이 "배치 안 됨" 판으로 가고 그 판에 테두리가 보인다

#### Scenario: 탭 정지

- **WHEN** `n1`에서 `n2`로 옮긴다
- **THEN** `n2`만 `tabindex`가 0이고 나머지 노드는 -1이다

#### Scenario: 초점이 있던 노드가 사라졌다

- **GIVEN** `n2`에 초점이 있고 읽는 차례의 첫 노드는 `n1`이다
- **WHEN** `n2`가 그림에서 사라진다
- **THEN** `n1`이 `tabindex=0`인 다음 탭 진입점이 된다

### Requirement: 대괄호로 노드의 타일에 들어가고 나온다

웹은 노드에서 `]`를 누르면 요약 단계에서는 VM 목록 서랍을 열고 그 밖에는 옮겨 오는 VM의 자리를 건너뛰어 첫 칸이 있으면 들어가며, `[`나 Esc로 노드로 나와야 한다(SHALL).

#### Scenario: 들어가고 나온다

- **GIVEN** `n1`에 `db`, `mig`, `web`이 있다
- **WHEN** `n1`에서 `]`를 누른다
- **THEN** 맵 안의 초점은 이름 순 첫 VM `db`이고 화면 초점은 `n1`에 남는다. `[`를 누르면 `n1`로 나온다

#### Scenario: 들어갈 타일이 없다

- **WHEN** 요약 이외의 단계에서 칸이 전혀 없거나 옮겨 오는 VM의 자리만 있는 노드에서 `]`를 누른다
- **THEN** 초점은 노드에 그대로 있다

#### Scenario: 요약 단계

- **GIVEN** 노드 100대에 VM이 50대씩이라 요약 단계로 그렸다
- **WHEN** 노드에서 `]`를 누른다
- **THEN** 그 노드의 VM 목록을 연다

#### Scenario: VM 이름이 붙은 칸은 없다

- **GIVEN** 요약 이외의 단계에서 `n1`에는 볼 수 없는 VM 한 칸만, `n2`에는 꺼진 VM 65대가 접힌 띠만 있다
- **WHEN** 두 노드에서 각각 `]`를 누른다
- **THEN** `n1`에서는 볼 수 없는 VM 칸, `n2`에서는 꺼진 VM 띠로 들어간다

### Requirement: 타일 단계의 화살표는 이름 순과 층을 따른다

웹은 타일에서 ←·→로 앞뒤 칸, Home·End로 첫·끝 칸에 가고, ↑·↓로 칸 크기가 20 미만이면 이웃 줄의 가장 가까운 열로, 그 밖에는 위·아래 층의 같은 자리로 이동해야 한다(SHALL).

#### Scenario: 층을 오간다

- **GIVEN** 한 노드에 VM이 20대이고 한 층은 16칸이다
- **WHEN** 셋째 칸에서 ↑를 누른다
- **THEN** 열아홉째 칸으로 간다. 열째 칸에서는 위 층의 같은 자리가 비어 그 층의 끝인 스무째 칸으로 간다

#### Scenario: 촘촘한 격자

- **GIVEN** VM 131대 중 65대가 켜져 있고 66대가 꺼져 접혔으며 칸 크기가 20 미만인 한 층 격자다
- **WHEN** 마지막 VM 줄의 끝 칸에서 ↓를 누른다
- **THEN** 꺼진 VM의 띠로 가고, 띠에서 ↑를 누르면 마지막 VM 줄의 첫 칸으로 간다

#### Scenario: 모든 칸에 닿는다

- **WHEN** `]`로 들어가 →만 거듭 누른다
- **THEN** 옮겨 오는 VM의 자리만 빼고 그 노드의 모든 칸을 한 번씩 지난다

#### Scenario: 띠가 없는 격자

- **GIVEN** `n1`의 VM 131대가 모두 켜졌고 칸 크기는 20 미만이다
- **WHEN** 마지막 줄에서 ↓를 누른다
- **THEN** 다음 줄이나 띠가 없어 현재 칸에 머문다

### Requirement: p와 아래 화살표로 포트와 레일에 들어간다

웹은 포트 줄이 보이면 노드에서 `p`로 첫 포트에 들어가고 ←·→로 같은 줄의 포트나 같은 판의 레일 사이를, ↓로 포트에서 연결된 레일을, ↑로 레일에서 진입 노드의 연결 포트나 그 노드를 찾으며, `[`나 Esc로 노드로 나와야 한다(SHALL).

#### Scenario: 포트에서 레일로

- **GIVEN** `n1`의 `eno1`·`eno2`는 `bond0`으로 묶여 레일 `vmbr0`을 싣는다
- **WHEN** `n1`에서 `p`, →, ↓를 차례로 누른다
- **THEN** `eno1`, `eno2`, `vmbr0`으로 옮겨 간다. 이때 화면 초점은 계속 `n1`에 있다

#### Scenario: 레일에서 돌아온다

- **GIVEN** `n1`의 `eno2`에서 `vmbr0`으로 내려왔고 본딩의 선은 `eno1`에서 나간다
- **WHEN** ↑를 누르고 이어 Esc를 누른다
- **THEN** `eno1`로, 다시 노드 `n1`로 간다

#### Scenario: 포트 줄이 없다

- **GIVEN** 네트워크 층이 꺼져 있다
- **WHEN** 노드에서 `p`를 누른다
- **THEN** 그림은 이 키를 가로채지 않는다

#### Scenario: 첫 포트와 끝 포트

- **GIVEN** 포트 줄에 `eno1`, `eno2`가 차례로 있다
- **WHEN** 포트에서 End, Home을 누른 뒤 레일에서도 두 키를 누른다
- **THEN** 포트에서는 `eno2`, `eno1` 순으로 가고 레일에서는 머문다

#### Scenario: 해당 포트에 맞는 선이 없다

- **GIVEN** `n1`의 `eno3`에 맞는 선은 없고 `n1`의 첫 선은 `vmbr0`으로 간다
- **WHEN** `eno3`에서 ↓를 누른다
- **THEN** `vmbr0`으로 간다. `n1`에 선이 하나도 없으면 `eno3`에 머문다

#### Scenario: 다른 레일에서 올라온다

- **GIVEN** `n1`에서 레일에 진입한 뒤 →로 `n1`의 연결 포트가 없는 레일로 이동했다
- **WHEN** ↑를 누른다
- **THEN** 노드 `n1`로 돌아간다

### Requirement: 맵에 초점이 있으면 대괄호는 맵이 받는다

웹은 그림에 초점이 있을 때 `[`와 `]`를 맵이 받아 화면의 전역 단축키로 넘기지 않아야 한다(SHALL).

#### Scenario: 그림 안

- **GIVEN** 사이드바가 펼쳐져 있다
- **WHEN** `n1`에서 `]`로 들어가 `[`로 나온다
- **THEN** 사이드바는 펼친 그대로다

#### Scenario: 그림 밖

- **WHEN** 큰 맵 서랍 안의 보기 전환 단추에서 `[`를 누른다
- **THEN** 큰 맵 서랍 자체가 대화상자라 사이드바가 바뀌지 않는다

#### Scenario: 큰 맵 서랍을 닫았다

- **GIVEN** 홈에서 열린 메뉴·대화상자가 없고 끌기 중이 아니며 입력 칸과 그림 밖에 초점이 있다
- **WHEN** `[`를 누른다
- **THEN** 사이드바를 접거나 편다(`web-shell`)

### Requirement: 노드 서랍은 그 노드의 VM과 경보와 화살표를 모은다

웹은 노드 서랍에 미리 보기·상세 링크·`/networks/topology` 링크와 읽을 수 있는 비템플릿 VM 목록을 두고, 그 노드를 오가는 화살표와 울리는 경보가 있으면 각각 표시하며, 위트니스 이외에는 하드웨어 자료가 있을 때 상태를 보여야 한다(SHALL).

#### Scenario: VM 목록의 차례

- **GIVEN** `n1`에 켜진 `web`, 실패한 `db`, 옮기는 중인 `mig`가 있다
- **WHEN** `n1`의 서랍을 연다
- **THEN** 목록은 `db`, `mig`, `web` 차례이고, `web`을 누르면 `web`의 서랍으로 바뀐다

#### Scenario: 경보

- **GIVEN** `w1`이 대상인 경보가 울린다
- **WHEN** `w1`의 서랍을 연다
- **THEN** 경보의 이름과 `/alerts`로 가는 링크가 있다

#### Scenario: 화살표

- **GIVEN** 추천 층을 켰고 `mig`가 `n2`로 옮기는 중이며 `job`을 `n2`에서 옮기라는 추천이 있다
- **WHEN** `n2`의 서랍을 연다
- **THEN** "마이그레이션과 추천"에 둘 다 있고, 누르면 그 화살표의 서랍으로 바뀐다

#### Scenario: 지워진 노드를 가리키는 VM

- **GIVEN** VM `stray`의 `status.node`는 없는 노드이고 `spec.node`는 `n2`다
- **WHEN** `n2`의 서랍을 연다
- **THEN** 그림이 그린 자리와 같게 `stray`가 목록에 있다

#### Scenario: 경보가 여러 개거나 없다

- **GIVEN** 노드 `n1` 자체의 id에 맞는 경보 1개와 주체의 노드명이 `n1`인 경보 3개가 `firing`이고 `n2`에는 울리는 경보가 없다
- **WHEN** 두 노드의 서랍을 차례로 연다
- **THEN** `n1`에는 네 건 모두의 심각도·이름과 `/alerts` 링크가 있고 `n2`에는 경보 절과 링크가 없다

#### Scenario: 템플릿과 하드웨어

- **GIVEN** 하드웨어 자료가 있는 일반 노드 `n1`에 일반 VM `web`과 템플릿 `base`가 있다
- **WHEN** `n1`과 위트니스 `w1`의 서랍을 차례로 연다
- **THEN** `n1`에는 하드웨어 표와 `web`만 있는 VM 목록이 보이고 위트니스에는 하드웨어 표가 없다

### Requirement: 노드 서랍은 관리자에게 노드 동작 메뉴를 보인다

웹은 노드 서랍에서 루트 `cluster.admin`이 있는 관리자에게 "노드 동작" 메뉴를 보이고 읽기 권한만 있는 사용자에게는 숨겨야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 유지보수 중이 아닌 일반 노드 `n1`의 서랍을 연다
- **THEN** "노드 동작"이 있고 그 안에 유지보수 시작 항목이 있다

#### Scenario: 읽기만 하는 사용자

- **WHEN** 루트의 `cluster.read`만 있는 사용자가 노드 서랍을 연다
- **THEN** 노드의 미리 보기는 있고 "노드 동작"은 없다

### Requirement: VM 서랍에서 옮기기 대화상자를 연다

웹은 VM 서랍에 미리 보기를 두고 허용된 동작이 있을 때만 메뉴를 보이며, `vm.migrate`가 있으면 별도 "옮기기…" 단추를 보이되 라이브와 콜드 이동이 모두 막히면 사유를 표시하고 실행을 막아야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 관리자가 켜진 VM `web`의 서랍에서 "옮기기…"를 누른다
- **THEN** `web`의 옮기기 대화상자가 열린다. 대화상자의 규칙은 `live-migration`이 다룬다

#### Scenario: 옮길 권한이 없다

- **WHEN** 그 VM의 `vm.migrate`가 없는 사용자가 VM 서랍을 연다
- **THEN** "옮기기…" 단추가 없다

#### Scenario: 꺼진 VM을 옮긴다

- **GIVEN** `job`이 꺼져 있고 진행 중인 작업이 없어 콜드 이동이 가능하다
- **WHEN** 관리자가 `job`의 "옮기기…"를 누른다
- **THEN** 라이브 이동은 불가능해도 옮기기 대화상자가 열린다

#### Scenario: 이동 중인 VM

- **GIVEN** `mig`가 이미 이동 중이라 두 방식 모두 막혔다
- **WHEN** 관리자가 Tab으로 "옮기기…"에 도달해 Enter를 누른다
- **THEN** 단추는 `aria-disabled=true`이고 라이브 이동을 막은 이유인 이동 중이라는 안내가 보이며 대화상자는 열리지 않는다

#### Scenario: 동작 권한이 없는 사용자

- **WHEN** 읽기만 가능한 `web`의 VM 서랍을 연다
- **THEN** `/vms/web` 상세 링크는 있고 동작 메뉴와 전원·콘솔 단추는 없다

#### Scenario: 전원과 콘솔

- **GIVEN** 사용자가 `web`의 `vm.power`와 `vm.console`을 가지고 VM은 정지와 콘솔 사용이 가능한 실행 상태다
- **WHEN** 서랍에서 콘솔을 누른다
- **THEN** 시작 대신 정지 단추가 보이고 `/vms/web/console`이 새 탭에 열린다

#### Scenario: 옮기기 단추와 메뉴의 조건

- **GIVEN** 위임으로 맵을 보고 `web`에 `vm.migrate`가 있지만 루트 `cluster.read`는 없다
- **WHEN** `web`의 서랍을 연다
- **THEN** 별도 "옮기기…" 단추가 있고 메뉴 안에는 옮기기 항목이 없다

### Requirement: 화살표 서랍은 진행을 단계에 맞게 적는다

웹은 마이그레이션 화살표 서랍에 원본과 대상, `/tasks` 링크를 두고 진행을 디스크 복사 중에는 퍼센트로, 메모리 이동 중에는 단계 이름으로, 어느 쪽도 모르면 "—"로 적어야 한다(SHALL).

#### Scenario: 메모리를 옮기는 중

- **GIVEN** `mig`의 마이그레이션이 `migrating-memory` 단계이고 Task에는 디스크 복사 때의 바이트가 남아 있다
- **WHEN** `mig`의 화살표를 누른다
- **THEN** 서랍의 진행은 메모리를 옮기는 중이라는 글이고 퍼센트가 아니다

#### Scenario: 작업으로 가는 링크

- **WHEN** 목록 보기에서 `mig`의 화살표를 눌러 서랍을 연다
- **THEN** `/tasks`로 가는 "작업 열기"가 있다

#### Scenario: 디스크 복사와 단계 미상

- **WHEN** `mig`의 `copying-disks` 진행이 100바이트 중 62바이트일 때와 진행 자료가 없을 때 화살표 서랍을 연다
- **THEN** 각각 62%와 "—"가 보인다

### Requirement: 추천의 적용은 그 VM을 옮길 수 있는 사람이 확인한 뒤에만 보낸다

웹은 원래 추천과 해당 VM을 읽을 수 있고 그 VM의 `vm.migrate`가 있는 사용자에게만 "적용"을 보이며, 확인 대화상자에서 다시 적용할 때만 `POST /placement/recommendations/{id}/apply`를 보내고 성공하면 추천 서랍을 닫아야 한다(SHALL).

#### Scenario: 관리자가 적용한다

- **GIVEN** `job`을 `n2`에서 `n1`로 옮기라는 추천이 있고 추천 층이 켜져 있다
- **WHEN** 화살표를 눌러 복사할 메모리 2 GiB를 보고 "적용"과 확인을 누른다
- **THEN** 확인 전에는 전송하지 않고 확인 뒤 그 추천의 id로 한 번 보낸다
- **AND** 성공 응답의 Task `t2`를 추적하고 배치 질의 갱신을 기다린 뒤 추천 서랍을 닫는다

#### Scenario: 옮길 권한이 없다

- **WHEN** `job`의 `vm.migrate`가 없는 사용자가 `job`의 추천 화살표를 누른다
- **THEN** 원본과 대상, 복사할 메모리는 보이고 "적용"은 없다

#### Scenario: 폴더에서만 권한이 있다

- **GIVEN** 사용자의 `vm.migrate`가 루트에는 없고 `job`이 든 폴더에만 있다
- **WHEN** `job`의 추천 화살표를 누른다
- **THEN** "적용"이 있다

#### Scenario: 확인 전 취소

- **WHEN** `job`의 추천 서랍에서 "적용"을 누른 뒤 확인 대화상자에서 취소한다
- **THEN** 적용 요청은 0건이고 추천 서랍은 열린 채다

#### Scenario: 응답 대기와 실패

- **GIVEN** `job`의 적용을 확인했고 추천과 화살표는 그대로 남아 있다
- **WHEN** 요청 중 다시 적용하거나 닫으려 하고 이어서 요청이 실패한다
- **THEN** 기다리는 동안 확인·취소가 막히며 닫히지 않고, 실패하면 `role=alert`로 오류를 표시하고 다시 확인할 수 있다

#### Scenario: 추천 이유

- **GIVEN** `job`의 추천 비용은 2048 MiB다
- **WHEN** `reason=rule`이고 규칙이 `apart`인 경우와 균형 추천에서 `gain_pct=120`인 경우를 본다
- **THEN** 2 GiB와 함께 각각 `apart`와 개선율 12.0%가 보인다

#### Scenario: 추천과 VM 자료가 어긋난다

- **GIVEN** `job`의 추천 화살표는 아직 보인다
- **WHEN** 원 추천이 새 배치 자료에서 빠졌거나 사용자가 VM을 읽을 수 없는 상태로 추천 서랍을 연다
- **THEN** 어느 경우에도 "적용"이 없다. 원 추천이 빠졌다면 복사 비용과 이유도 보이지 않는다

### Requirement: 서랍을 닫으면 연 자리로 초점이 돌아온다

웹은 상세 서랍을 닫을 때 복귀할 노드나 목록 단추가 화면에 남아 있으면 그곳으로, 목록 화살표 단추가 사라졌으면 같은 열쇠의 단추, 같은 VM의 마이그레이션 단추, 화살표 절 머리글, 출발 노드 중 처음 찾은 곳으로 초점을 돌려야 한다(SHALL).

#### Scenario: 그림에서 연 서랍

- **WHEN** `n1`의 타일에서 연 VM 서랍을 닫는다
- **THEN** 화면 초점이 노드 `n1`로 돌아온다

#### Scenario: 추천을 적용해 화살표가 바뀌었다

- **GIVEN** 하나뿐인 맵 목록에서 `job`의 추천을 열어 적용했고, 추천의 단추가 사라지고 `job`의 마이그레이션이 생겼다
- **WHEN** 서랍이 닫힌다
- **THEN** 초점은 `job`의 마이그레이션 단추로 간다

#### Scenario: 서랍을 연 채 마이그레이션이 끝났다

- **GIVEN** 열린 맵 목록은 하나이고 `mig`의 화살표 서랍을 열어 두었으며 `job`의 화살표도 남아 있다
- **WHEN** 마이그레이션이 끝나 화살표가 사라진다
- **THEN** 서랍이 닫히고 초점은 "마이그레이션과 추천" 머리글로 간다

#### Scenario: 마지막 화살표가 사라진다

- **GIVEN** 맵 목록이 하나이고 `n1`에서 나가는 `mig`가 유일한 화살표다
- **WHEN** 그 서랍이 열려 있는 동안 이동이 끝난다
- **THEN** 화살표 절이 없어져 초점은 출발 노드 `n1`의 단추로 간다

#### Scenario: 닫은 뒤에 단추가 사라진다

- **GIVEN** 맵 목록이 하나이고 `job`의 추천 서랍을 닫아 그 단추로 돌아갔다
- **WHEN** 닫은 지 2초 미만인 1초 뒤 단추가 마이그레이션 단추로 바뀐다
- **THEN** 초점이 `body`로 떨어졌으면 새 단추로 돌리고, 이미 사용자가 `n2`로 옮겼으면 건드리지 않는다

#### Scenario: 키보드로 레일 서랍을 연다

- **GIVEN** `n1`에서 `vmbr0`으로 이동해 Enter를 눌렀다
- **WHEN** 레일 서랍을 닫는다
- **THEN** 그림의 `n1`으로 화면 초점이 돌아온다

### Requirement: 목록 보기는 같은 맵을 판과 노드와 VM으로 늘어놓는다

웹은 "목록"을 고르면 그림 대신 판마다 노드와 그 위의 VM, 그림에 그리는 화살표, 배치 안 된 VM을 목록으로 보이고, 이름을 누르면 그림과 같은 서랍을 열어야
한다(SHALL).

#### Scenario: 목록으로 바꾼다

- **GIVEN** 판 `a`에 노드가 둘이고 `n1`에 `web`이 있으며 `loose`는 배치되지 않았다
- **WHEN** "목록"을 고른다
- **THEN** 판 `a`의 머리글과 `web`, "배치 안 됨" 아래의 `loose`가 있고, `n1`을 누르면 노드 서랍이 열린다

#### Scenario: 추천 층이 꺼져 있다

- **GIVEN** 옮기는 중인 `mig`와 `job`의 추천이 있고 추천 층은 꺼져 있다
- **WHEN** 목록 보기를 연다
- **THEN** "마이그레이션과 추천"에 `mig`만 있다

#### Scenario: 그림으로 돌아온다

- **GIVEN** 그림에서 `n2`에 초점을 둔 채 목록으로 바꿨다
- **WHEN** "그림"을 다시 고른다
- **THEN** 그림의 탭 정지는 `n2`이고 화면 초점은 전환 단추에 남는다

#### Scenario: 상태와 순서

- **GIVEN** 판 `a`에서 `n1`, `n2` 순으로 읽으며 `n1`의 CPU는 72%, 메모리는 38%, 경보는 1건이다
- **WHEN** `n1`의 VM `web`, `db`, `mig` 중 `mig`가 `n2`로 이동할 때 목록을 본다
- **THEN** 노드 상태·부하·경보 수 아래에 `db`, `mig`, `web` 순으로 VM과 상태가 보이고 `mig`에는 대상 `n2`도 적힌다

#### Scenario: 노드만 있다

- **GIVEN** 모형에 노드 `n1`만 있고 VM은 0대다
- **WHEN** 목록을 연다
- **THEN** `n1`과 함께 VM이 없다는 안내가 나온다

### Requirement: 노드의 이름과 키보드 이동을 화면 읽기에 알린다

웹은 그림의 노드에 상태를 담은 `aria-label`을 주고, 일반 키보드 탐색으로 노드·타일·포트·레일 사이를 이동할 때 도착한 원소의 이름을 `aria-live="polite"` 줄에 적어야 한다(SHALL).

#### Scenario: 노드의 이름

- **GIVEN** 판 `rack-a`의 `n3`이 비우는 중이고 CPU 72%, 메모리 64%, 볼 수 있는 VM 3대, 울리는 경보 둘이다
- **WHEN** 한국어 화면에서 `n3`에 초점이 간다
- **THEN** 이름은 "노드 n3, 판 rack-a, 온라인, 비우는 중 1/2, CPU 72%, 메모리 64%"로 시작하고 VM의 상태별 수와 "경보 2"를 담는다

#### Scenario: 타일로 옮겨 간다

- **GIVEN** `n1`의 첫 타일은 실패한 `db`다
- **WHEN** `n1`에서 `]`를 누른다
- **THEN** `aria-live` 줄이 "VM db"로 시작하는 이름과 상태, 노드를 읽는다

#### Scenario: 포트의 이름

- **GIVEN** 한국어 화면에서 `n3`의 `eno1`과 `eno2`가 끊겼고 `eno2`에 LLDP 정보가 없으며 10 Gb/s 본딩 `bond0`의 레일 `vmbr0`에서 네트워크 2개와 VM 3개에 영향이 있다
- **WHEN** `eno2`에 초점이 간다
- **THEN** 이름은 "노드 n3의 포트 eno2, 끊김, 본딩 bond0, 레일 vmbr0, 10 Gb/s, 네트워크 2개·VM 3개 끊김"이다

#### Scenario: 그림에 처음 진입한다

- **WHEN** 그림을 처음 열어 Tab으로 `n1`에 진입하거나 주소로 `n1`에 초점을 둔다
- **THEN** 그림이 `aria-describedby`로 키 안내를 가리키고 노드 이름은 `aria-label`에 있다. 이동 알림 줄은 비어 있고 가리키기 카드는 `aria-hidden`이다

#### Scenario: 레일 상태의 수

- **GIVEN** `vmbr0`의 네트워크 2개와 노드 2개 중 끊김 1건, 저하와 모름은 0건이다
- **WHEN** 키보드로 레일에 이동한다
- **THEN** 레일 이름에는 네트워크 2개, 노드 2개와 끊김 1건이 있고 저하·모름은 없다

#### Scenario: VM 상태와 위트니스

- **GIVEN** `web`은 HA 보호를 받으며 `n5`로 62% 옮겼고 `db`는 규칙 한 건을 어기며 `old`는 오프라인 노드에 있다
- **WHEN** 세 VM과 위트니스 `w1`의 읽기 이름을 확인한다
- **THEN** `web`은 HA와 이동 대상·진행률, `db`는 위반 1건, `old`는 마지막으로 알려진 자리가 표시되며 `w1`은 부하·VM·경보 수를 생략한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 주소의 focus는 네 모양만 알아듣는다 | `web/src/clusterMap/selection.ts::parseFocus` | `web/src/clusterMap/selection.test.ts` | 시험 |
| 주소로 찾은 노드나 VM에 초점을 준다 | `web/src/clusterMap/selection.ts::focusOf` `web/src/clusterMap/selection.ts::foldedOwner` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/InfraMap.tsx::filterModel` `web/src/clusterMap/layout.ts::planCells` `web/src/clusterMap/MapScene.tsx::MapScene` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/selection.test.ts` | 시험 |
| 포트와 레일의 초점은 네트워크 층을 기억하지 않고 켠다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 주소가 가리키는 포트나 레일의 초점을 정한다 | `web/src/clusterMap/selection.ts::focusOf` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/layout.ts::portRowShown` `web/src/physical/api.ts::isUnavailable` `web/src/auth/permissions.ts::Permissions` `web/src/api/live.ts::useList` `web/src/clusterMap/data.ts::useClusterMapData` | `web/src/clusterMap/selection.test.ts` | 시험 |
| 주소의 초점은 한 번만 쓰고 맵은 주소를 고치지 않는다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/pages/DashboardPage.tsx::closeMap` | — | 코드 |
| 확대는 맞춘 크기의 0.25배에서 24배까지다 | `web/src/components/iso/viewport.ts::toView` `web/src/components/iso/viewport.ts::zoomAt` `web/src/components/iso/viewport.ts::wheelFactor` `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/clusterMap/MapScene.tsx::MapScene` | `web/src/components/iso/viewport.test.ts` | 시험 |
| 두 손가락의 간격에 따라 확대하거나 축소한다 | `web/src/components/iso/viewport.ts::toView` `web/src/components/iso/viewport.ts::zoomAt` `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/clusterMap/MapScene.tsx::MapScene` | — | 코드 |
| 마우스 조작을 안내하고 빈 곳을 끌면 보기를 옮긴다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/components/data-table/DataTable.tsx::useIsPhone` `web/src/clusterMap/i18n/ko.json` `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/components/iso/viewport.ts::unitsPerPixel` | `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/components/iso/viewport.test.ts` | 시험 |
| 보기를 움직인 뒤에는 자료가 바뀌어도 다시 맞추지 않는다 | `web/src/components/iso/viewport.ts::useIsoViewport` | — | 코드 |
| 초점의 기준점이 보기 밖이면 가운데로 옮긴다 | `web/src/clusterMap/MapScene.tsx::moveTo` `web/src/clusterMap/MapScene.tsx::anchorOf` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/components/iso/viewport.ts::useIsoViewport` | — | 코드 |
| 확대 키는 Ctrl이나 ⌘과 함께면 브라우저에 남긴다 | `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 가리킨 것과 이어진 것만 진하게 남긴다 | `web/src/clusterMap/MapScene.tsx::glowStyle` `web/src/clusterMap/MapScene.tsx::hitAt` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/MapScene.tsx::ownerOf` | `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` | 시험 |
| 카드는 꼬리표와 색이 뜻하는 까닭을 글로 보인다 | `web/src/clusterMap/MapCard.tsx::NodeCard` `web/src/clusterMap/MapCard.tsx::VmCard` `web/src/hardware/HardwareChip.tsx::HardwareMini` `web/src/clusterMap/MapCard.tsx::mapCard` `web/src/clusterMap/MapCard.tsx::Meter` | `web/src/clusterMap/MapCard.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/src/hardware/surfaces.test.tsx` | 시험 |
| 누른 점에서 맨 앞에 보이는 것을 고른다 | `web/src/clusterMap/hit.ts::hitTest` `web/src/clusterMap/hit.ts::hitsBox` `web/src/clusterMap/MapScene.tsx::hitAt` `web/src/clusterMap/MapScene.tsx::Link` `web/src/clusterMap/MapCard.tsx::mapCard` `web/src/clusterMap/hit.ts::hitNode` | `web/src/clusterMap/hit.test.ts` `web/src/clusterMap/ClusterMapDrag.test.tsx` | 시험 |
| 누르거나 Enter를 치면 그 원소의 서랍이 열린다 | `web/src/clusterMap/InfraMap.tsx::targetOf` `web/src/clusterMap/InfraMap.tsx::onOpen` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/clusterMap/MapSheet.tsx::VmsSheet` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/MapScene.tsx::onKey` `web/src/components/data-table/DataTable.tsx::useIsPhone` `web/src/clusterMap/MapSheet.tsx::VmList` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| Shift+Enter는 서랍 없이 상세 화면으로 간다 | `web/src/clusterMap/InfraMap.tsx::onDetail` `web/src/clusterMap/MapScene.tsx::onKey` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/InfraMap.tsx::targetOf` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| Esc는 안쪽부터 하나씩 닫는다 | `web/src/clusterMap/MapDrawer.tsx::MapDrawer` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/MapDrawer.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 화살표 키가 모든 노드에 닿는다 | `web/src/clusterMap/keys.ts::neighbor` `web/src/clusterMap/keys.ts::nodeNeighbor` `web/src/clusterMap/keys.ts::readingOrder` `web/src/clusterMap/MapScene.tsx::MapScene` | `web/src/clusterMap/keys.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 대괄호로 노드의 타일에 들어가고 나온다 | `web/src/clusterMap/keys.ts::neighbor` `web/src/clusterMap/keys.ts::focusableCells` `web/src/clusterMap/MapScene.tsx::onKey` `web/src/clusterMap/layout.ts::nodePlan` `web/src/clusterMap/layout.ts::denseGrid` | `web/src/clusterMap/keys.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 타일 단계의 화살표는 이름 순과 층을 따른다 | `web/src/clusterMap/keys.ts::tileNeighbor` `web/src/clusterMap/layout.ts::denseGrid` `web/src/clusterMap/layout.ts::nodePlan` | `web/src/clusterMap/keys.test.ts` | 시험 |
| p와 아래 화살표로 포트와 레일에 들어간다 | `web/src/clusterMap/keys.ts::portNeighbor` `web/src/clusterMap/keys.ts::railNeighbor` `web/src/clusterMap/layout.ts::portRowShown` `web/src/clusterMap/MapScene.tsx::onKey` `web/src/clusterMap/layout.ts::layoutCluster` | `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 맵에 초점이 있으면 대괄호는 맵이 받는다 | `web/src/clusterMap/MapScene.tsx::onKey` `web/src/lib/shortcuts.ts::useShortcuts` `web/src/lib/shortcuts.ts::dialogOpen` `web/src/clusterMap/MapDrawer.tsx::MapDrawer` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 노드 서랍은 그 노드의 VM과 경보와 화살표를 모은다 | `web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/clusterMap/MapSheet.tsx::NodeAlerts` `web/src/clusterMap/MapSheet.tsx::VmList` `web/src/clusterMap/model.ts::placeOf` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/nodes/NodePeek.tsx::NodePeek` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` | 시험 |
| 노드 서랍은 관리자에게 노드 동작 메뉴를 보인다 | `web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/nodes/NodeActions.tsx::items` `web/src/auth/permissions.ts::kindPrivilege` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| VM 서랍에서 옮기기 대화상자를 연다 | `web/src/clusterMap/MapSheet.tsx::VmSheet` `web/src/vms/VmMenu.tsx::VmMenu` `web/src/vms/VmPeek.tsx::VmPeek` `web/src/vms/actions.ts::moveAvailability` `web/src/vms/actions.ts::availability` `web/src/components/Reason.tsx::ReasonButton` `web/src/auth/usePermissions.ts::useVmCan` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/vms/actions.test.ts` | 시험 |
| 화살표 서랍은 진행을 단계에 맞게 적는다 | `web/src/clusterMap/MapSheet.tsx::MoveSheet` `web/src/clusterMap/model.ts::toModel` `web/src/tasks/tasks.ts::migrationPercent` `web/src/tasks/tasks.ts::migrationStageText` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 추천의 적용은 그 VM을 옮길 수 있는 사람이 확인한 뒤에만 보낸다 | `web/src/clusterMap/MapSheet.tsx::MoveSheet` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/components/ConfirmDialog.tsx::ConfirmDialog` `web/src/auth/usePermissions.ts::useVmCan` `web/src/auth/permissions.ts::Permissions` `web/src/tasks/tasks.ts::trackTask` `web/src/placement/balance.ts::moveReasonText` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 서랍을 닫으면 연 자리로 초점이 돌아온다 | `web/src/clusterMap/InfraMap.tsx::resolveReturn` `web/src/clusterMap/InfraMap.tsx::beforeReturn` `web/src/components/focusBack.ts::focusBack` `web/src/clusterMap/MapList.tsx::MapList` `web/src/clusterMap/data.ts::COALESCE_MS` `web/src/clusterMap/MapScene.tsx::open` `web/src/clusterMap/MapScene.tsx::ownerOf` `web/src/clusterMap/MapSheet.tsx::MapSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 목록 보기는 같은 맵을 판과 노드와 VM으로 늘어놓는다 | `web/src/clusterMap/MapList.tsx::MapList` `web/src/clusterMap/InfraMap.tsx::switchMode` `web/src/clusterMap/MapList.tsx::nodeState` `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/keys.ts::readingOrder` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 노드의 이름과 키보드 이동을 화면 읽기에 알린다 | `web/src/clusterMap/labels.ts::mapLabels` `web/src/clusterMap/MapScene.tsx::moveTo` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/labels.ts::railText` `web/src/clusterMap/labels.ts::nodeText` `web/src/clusterMap/labels.ts::vmText` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 (실기 미확인) |

## 확인 메모

- `Q-2054`는 `matchMedia`에서 휴대폰 조건을 켜고 끈 모의 시험으로 확인했다. 두 경우 모두 설명에 `m`이 있지만 넓은 화면에서만 이동이 시작됐다. 실제 단말의 키 입력은 확인하지 않았다. [재현 기록](../../reviews/1100a375/reproduction.md)

[차이 대장](../../README.md#6-차이-대장) · `D-1390`~`D-1397` · `Q-1936`~`Q-1949` · `U-162`

- **계보** — 설계 `docs/superpowers/specs/2026-11-24-cluster-view-design.md` 10절·18절(계획 70 — 가리키기·누르기·키보드·목록 보기·주소로 가리키기), 계획
  75(포트·레일 단계와 `?focus=port:`·`rail:`), 계획 77(접힌 꺼진 VM으로 초점, 촘촘한 격자의 ↑·↓). 계획 82(카드와 서랍의 하드웨어 표)와 화면 고도화 1
  (`docs/superpowers/plans/2026-12-04-infra-map-upgrade.md` — 묶음 노드의 맞힘과 `]`)이 더했다. 계획 80에서 `/cluster/map` 화면을 홈의 서랍으로 바꿨다. 계획 101의 위임 권한은 노드 목록과 맵 서랍에서 다르게 적용된다.
- **홈 맵의 안내** — `935c6bdd`와 `docs/guide/web-ui.md`의 ‘인프라 지도’를 대조했다. `web/src/clusterMap/InfraMap.tsx::InfraMapBody`는 `s.nodes.length`와 `perms.anywhere`로 안내를 고른다. 이 길이에는 위트니스와 ‘배치 안 됨’ 블록도 포함될 수 있다(`web/src/clusterMap/layout.ts::layoutCluster`). 개별 VM과 대상 노드의 판정은 `live-migration`에서 다룬다.
- **문서와 코드의 차이**
  - `docs/guide/web-ui.md` 979행 키보드 표 — 확대·축소·맞추기가 초점 원소를 화면 안에 둔다. 확대·축소는 보기 중심을 기준으로 하고 0은 전체를 맞춘다(`web/src/components/iso/viewport.ts::useIsoViewport`).
  - `docs/guide/web-ui.md` 1521행 한계 — 다른 화면에서 지도로 가는 링크가 없다. 포트가 있는 노드 경보 대상은 `/?map=1&focus=port:<노드>/<포트>`로 연결된다(`web/src/tasks/target.ts::alertHref`).
  - `docs/guide/web-ui.md` 966~967행 키보드 — 노드와 VM 두 단계이고 VM 단계에서만 Esc를 받는다. 포트와 레일에서도 Esc로 노드에 돌아간다(`web/src/clusterMap/keys.ts::neighbor`).
  - `docs/guide/web-ui.md` 971행 방향키 — 타일의 ↑·↓는 층 이동이다. 칸 크기가 20 미만이면 이웃 줄로 이동한다(`web/src/clusterMap/keys.ts::tileNeighbor`).
  - `docs/guide/web-ui.md` 996~997행 휴대폰 — 768px 미만에서 그림 높이가 min(70vh, 560px)이다. 휴대폰 기준은 최대 767px이며 홈의 큰 서랍은 그림 높이를 max(18rem, 100dvh - 15rem)으로 정한다(`web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/components/data-table/DataTable.tsx::useIsPhone`).
  - `docs/superpowers/specs/2026-11-24-cluster-view-design.md` 10.1절 — 카드 내용이 원소의 aria-label과 같다. 노드에 직접 이름을 주고 타일은 이동 알림을 쓰며 VM 카드의 vCPU·메모리는 읽기 이름에 없다(`web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/labels.ts::vmText`).
  - `docs/guide/web-ui.md` 938행 노드 동작 — 노드 목록의 행 메뉴와 같은 유지보수 등이 있다. 맵 메뉴는 유지보수를 포함할 수 있고 목록은 주 동작으로 분리한다(`web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/nodes/NodesPage.tsx::NodesPage` `web/src/nodes/NodeActions.tsx::items`).
  - `docs/superpowers/specs/2026-11-24-cluster-view-design.md` 10.1절 강조 — 가리킨 노드와 같은 판도 밝힌다. 노드와 그 노드를 통해 연결된 이웃만 강조한다(`web/src/clusterMap/MapScene.tsx::glowStyle`).
- **시험이 없는 시나리오**(코드로만 확인한 경우와 일부 조건)
  - 큰 맵의 더블클릭·끌기·휠과 홈의 클릭·Ctrl+휠·더블클릭 생략은 시험에서 안내 문구를 확인한다. 홈에서 Ctrl과 ⌘ 모두 휠로 확대하는 동작은 `web/src/components/iso/viewport.ts::useIsoViewport`에서 확인했다. 휴대폰 폭 경계, 노드 수·권한별 안내 생략 및 목록 보기의 안내 부재는 코드에서 확인했다.
  - 저장한 목록에서 포트 요청을 받으면 그림으로 바뀌고 저장값이 남는 것은 같은 맵을 단독으로 띄워 확인한다. 경보 링크에서 홈 서랍까지 이어지는 전 과정은 시험하지 않았다.
  - 주소 초점에서 이름과 id가 겹치는 경우, 요약 단계 VM·포트, 네트워크 층 다시 끄기, 끊긴 본딩 구성 포트 우선, 물리 자료가 없을 때의 초점 대체.
  - 확대·축소의 실제 단추·휠 좌표와 0.25배 하한, 쪽 단위, Alt 조합, 마우스 오른쪽 단추와 포인터 취소. 맞춤 여백이 있을 때의 좌표 변환과 확대는 모의 상자에서 계산을 시험했고 실제 브라우저의 휠과 두 손가락 조작은 확인하지 않았다.
  - 서로 다른 판의 레일 강조, 포인터와 초점의 우선순위, 터치, 자원·위트니스 카드, 경보 세 건 제한, 유령 타일의 카드와 서랍, 화살표와 글이 겹친 경우.
  - VM 목록 검색, 4px 경계와 되돌아온 클릭, 상세 서랍의 휴대폰 경계, Ctrl·⌘ 클릭 및 더블클릭 이벤트의 주소 부호화.
  - 노드 삭제 후 실제 탭 진입점, 숨김 칸이나 띠만 남은 노드 진입, 띠 없는 격자 끝, 포트·레일의 Home·End와 선이 없을 때 이동, 전환 단추에서 대괄호.
  - 노드 서랍의 템플릿 제외·하드웨어, 경보 여러 건과 0건, 관리자 메뉴 구성. VM 서랍의 권한별 메뉴·전원·콘솔과 옮기기 차단 표시, 콜드 이동 단추 실행.
  - 화살표 서랍의 62%와 단계 미상, 추천 이유와 원 자료 누락, 적용 전 취소·중복 차단·실패·Task 추적과 갱신 순서.
  - 마지막 화살표와 2초 이내의 재탐색 조건, 레일 복귀, 목록의 순서·빈 VM 안내와 그림 복귀 시 탭 정지, 첫 진입·주소 요청의 읽기 줄과 카드 숨김.
- **실기 미확인** — 맵 탐색 중 VoiceOver가 실제로 어떻게 읽는지는 확인하지 않았다. `docs/superpowers/plans/2026-11-24-plan70-cluster-view.md` 73행은 손 확인을 배포 때로 미뤘다. 시험은 이름과 알림 줄의 글을 확인한다.
- **다루지 않는 것**
  - 맵이 그리는 자료·자리·색·확대 단계·거르기·기억과 꺼진 VM 띠의 접고 펴기, 묶음으로 그린 노드가 초점이 들면 펼쳐지는 것, 서랍을 닫을 때 주소에서 `map`·`focus`가 빠지는 것, 홈의 맵 칸에서 고른 것을 알리는 것 —
    `infra-map`. 층이 그리는 것과 포트·레일 카드의 내용, 실시간 작업의 띠와 화살표 — `infra-map-layers`.
  - 타일을 끌거나 `m`으로 옮기기, 옮기기 대화상자 — `live-migration`. 추천의 셈과 서버의 적용 처리 — `optimal-placement`. 대기 노드의 판정 — `node-standby`.
  - 하드웨어 상태의 값 — `hardware-health`. 포트·레일의 상태와 영향, 링크 경보의 맵 주소 — `physical-network`. 네트워크 토폴로지 화면과 그 화면의 `?focus=` — `network-topology`.
  - 노드 상세와 노드 동작 — `nodes`. 경보 화면 — `alerts`. 작업 화면 — `tasks`. 옛 `/cluster/map` 주소와 사이드바 단축키 — `web-shell`. 홈의 노드별 현황 — `home-nodes`.
  - VM 상세·전원·콘솔은 `vm-config`·`vm-power`·`vm-console`, 콜드 이동은 `cold-move`, 노드 유지보수 실행은 `node-maintenance`, 유효 권한은 `effective-permissions`이 다룬다.
- **남은 의문** — 코드로만 확인했고 재현하지 않았다.
  - 결함 의심 — 767px 이하 홈에서는 ‘키보드로 조작’이 `m`으로 VM을 옮길 수 있다고 안내하지만 `noDrag`가 참이라 `MapScene`에 `drag`를 넘기지 않는다. 이 폭에서 키보드로 타일을 고르면 `m` 처리 조건을 충족할 수 없다. `web/src/clusterMap/i18n/ko.json`의 `clusterMap.keys`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapScene.tsx::onKey`.
  - 결함 의심: 거르기로 사라진 주소 대상 — 판 선택이나 꺼진 VM 감추기로 없어진 대상을 찾지 못해도 요청을 처리한 것으로 친다. 접힌 VM은 펼쳐 주지만 거른 대상은 안내도 재시도도 없다(`web/src/clusterMap/InfraMap.tsx::filterModel` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/selection.ts::focusOf`). 코드로만 확인, 재현하지 않음.
  - `Q-1937`의 남은 범위 — 포트 이외의 주소 초점은 저장한 목록 보기에서 대상을 가리키지 않는다. 노드·VM은 목록에도 있지만 `focusRequest`는 그림만 받고 레일은 목록에 없다. 앵커 — `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapList.tsx::MapList`.
  - 결함 의심: 대기 노드의 서랍 표시 — 대기 중이고 online이 거짓인 노드의 미리 보기가 오프라인으로 표시된다. 같은 노드의 그림·카드·목록은 대기로 표시한다(`web/src/nodes/NodePeek.tsx::NodePeek` `web/src/clusterMap/MapCard.tsx::NodeCard` `web/src/clusterMap/MapList.tsx::nodeState`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: 더블클릭의 두 번째 입력 — 첫 클릭이 즉시 서랍과 화면을 덮는 배경을 열어 두 번째 클릭이 그림에 닿지 않을 수 있다. 안내서 920행과 설계 10.2절은 서랍 없이 상세로 이동한다고 적었다(`web/src/clusterMap/MapScene.tsx::MapScene` `web/src/components/ui/sheet.tsx::SheetOverlay`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: 꺼진 추천 층의 강조 — 추천 층을 꺼도 추천만으로 이어진 이웃을 강조한다. 그림과 목록은 해당 추천을 제외하지만 강조는 모든 선을 본다(`web/src/clusterMap/MapScene.tsx::glowStyle` `web/src/clusterMap/MapScene.tsx::MapScene`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: 사라진 타일의 Enter — 타일이 없어지면 노드를 강조하면서도 Enter는 이전 VM의 열쇠를 쓸 수 있다. 노드가 사라진 경우에도 새 탭 진입점과 내부 초점이 어긋날 수 있다(`web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/MapScene.tsx::onKey`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: 맵 목록이 두 개일 때의 복귀 — 화살표 단추가 사라지면 문서 첫 맵 목록에서 복귀할 대상을 찾는다. 홈 맵과 넓은 서랍이 모두 목록이면 뒤쪽 홈 단추가 선택될 수 있다(`web/src/clusterMap/InfraMap.tsx::resolveReturn` `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/NodesOverview.tsx::NodesOverview` `web/src/dashboard/HomeMap.tsx::HomeMap`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: VM 카드와 서랍의 노드 불일치 — 카드는 status.node를, 서랍은 spec.node를 우선한다. 두 값이 다르면 한 VM의 노드명이 다르며 모르는 status.node도 카드는 —로 표시하고 그림은 spec.node로 대체한다(`web/src/clusterMap/MapCard.tsx::VmCard` `web/src/vms/VmPeek.tsx::VmPeek` `web/src/clusterMap/model.ts::placeOf`). 코드로만 확인, 재현하지 않음.
  - 결함 의심: 위임된 유지보수 메뉴 누락 — MapSheet의 NodeSheet는 actions.write만 검사해 루트 cluster.admin 없이 node.maintain만 위임받은 사람에게 메뉴를 숨긴다. 노드 목록은 actions.maintains(node)도 확인해 위임받은 사람에게 유지보수를 제공한다(`web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/nodes/NodesPage.tsx::NodesPage`). 코드로만 확인, 재현하지 않음.
  - 의문: 목록의 문제 표시 — 목록에는 문제만 강조와 하드웨어·강제 차단·풀·링크 장애 및 숨김 수가 없다. 안내서 970~972행은 같은 모형의 목록이라고 하지만 모든 장애를 표시해야 하는지는 불분명하다(`web/src/clusterMap/MapList.tsx::nodeState` `web/src/clusterMap/InfraMap.tsx::InfraMapBody`). 코드로만 확인, 재현하지 않음.
  - 의문: 꺼진 VM 감추기와 서랍의 수 — 카드와 읽기 이름의 VM 수는 줄어도 노드 서랍의 수와 목록은 그대로다. 서랍이 거르기 전 자료를 쓰는 범위가 명확하지 않다(`web/src/clusterMap/InfraMap.tsx::filterModel` `web/src/clusterMap/MapSheet.tsx::MapSheet`). 코드로만 확인, 재현하지 않음.
  - 의문: 접힌 띠의 상세 조작 — 꺼진 VM 띠에서는 Shift+Enter와 Ctrl·⌘ 클릭이 동작하지 않는다. 일반 누르기는 띠를 바꾸지만 상세 대상에는 띠가 없다(`web/src/clusterMap/InfraMap.tsx::onDetail` `web/src/clusterMap/InfraMap.tsx::targetOf`). 코드로만 확인, 재현하지 않음.
  - 의문: 마우스로 연 레일의 복귀 — 마우스로 레일을 누르면 복귀 대상을 따로 지정하지 않는다. 키보드로 열면 진입한 노드가 있지만 레일에는 소유 노드가 없다(`web/src/clusterMap/MapScene.tsx::ownerOf` `web/src/clusterMap/MapScene.tsx::open` `web/src/components/focusBack.ts::focusBack`). 코드로만 확인, 재현하지 않음.
