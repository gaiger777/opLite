# infra-map-controls

> 기준 main `6f633c4b` (2026-12-24) · 도메인 web · 계보 계획 70, 75, 77 · 안내서 `docs/guide/web-ui.md#클러스터-지도-화면`

## Purpose

인프라 맵을 다루는 법이다. 주소의 `focus`로 원소를 가리키고, 끌기·휠·단추·키로 보기를 움직이며, 노드·VM·포트·레일·화살표를 가리키거나 누르거나
키보드로 골라 카드와 서랍을 열고, 그림 대신 목록으로 본다. 홈의 넓은 서랍(`/?map=1`)에서 연 맵을 기준으로 적는다. 맵이 무엇을 어떻게 그리는지는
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

### Requirement: 노드와 VM은 이름이나 id로 찾아 초점만 준다

웹은 `focus`가 가리키는 노드나 VM을 이름으로 찾고 없으면 id로 찾아, 그 원소가 보이게 하고 화면 초점을 그 노드에 두되 서랍은 열지 않아야 한다(SHALL).

#### Scenario: VM을 가리킨 주소

- **GIVEN** VM `web`이 노드 `n1` 위에 있다
- **WHEN** `focus=vm:web`으로 맵을 연다
- **THEN** 화면 초점은 `n1`에 있고 맵 안의 초점은 `web`의 타일이며, 열린 서랍은 없다
- **AND** Enter를 누르면 `web`의 서랍이 열린다

#### Scenario: 접힌 꺼진 VM

- **GIVEN** `n1`에 VM이 64대를 넘어 꺼진 VM이 띠 하나로 접혀 있고 `bulk004`가 그 안에 있다
- **WHEN** `focus=vm:bulk004`로 맵을 연다
- **THEN** 그 노드의 띠를 펼치고 `bulk004`의 칸에 초점을 준다

#### Scenario: 이름과 id가 겹친다

- **GIVEN** 한 노드의 이름이 다른 노드의 id와 같은 글이다
- **WHEN** 그 글로 `focus=node:…`를 연다
- **THEN** 이름이 맞는 노드를 고른다

#### Scenario: 없는 대상

- **WHEN** 클러스터에 없는 노드를 `focus=node:nope`으로 가리킨다
- **THEN** 아무 원소에도 초점을 주지 않는다

### Requirement: 포트와 레일의 초점은 네트워크 층을 기억하지 않고 켠다

웹은 `focus`가 포트나 레일이면 네트워크 층을 켜서 그리되 사용자의 층 기억은 바꾸지 않아야 한다(SHALL).

#### Scenario: 포트를 가리킨 주소

- **GIVEN** 사용자가 층을 고른 적이 없다(기본은 부하만)
- **WHEN** `focus=port:n1/eno1`로 맵을 연다
- **THEN** 네트워크 층이 켜지고 물리 관계를 읽은 뒤 `eno1`의 카드가 뜬다
- **AND** 브라우저에 기억한 층은 여전히 없고 열린 서랍도 없다

#### Scenario: 그 뒤에 층을 끈다

- **GIVEN** 그 주소로 연 맵에서 네트워크 층이 켜져 있다
- **WHEN** 사용자가 네트워크 층의 체크를 푼다
- **THEN** 같은 `focus`가 주소에 남아 있어도 층을 다시 켜지 않는다

### Requirement: 줄에 없는 포트는 갈 수 있는 가까운 원소로 바꾼다

웹은 `focus`의 포트가 본딩 이름이면 그 본딩의 구성 포트로, 노드의 포트 줄에 그 포트가 없으면 그 노드로, 레일이면 그 레일에 선이 있는 노드에서
들어간 레일로 초점을 주어야 한다(SHALL).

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

- **GIVEN** 사용자에게 루트의 `cluster.read`가 없거나 `GET /topology/physical`이 403·409로 답한다
- **WHEN** `focus=port:n1/eno1`을 연다
- **THEN** 노드 `n1`에 초점을 준다

#### Scenario: 레일

- **WHEN** `focus=rail:underlay`를 연다
- **THEN** 그 레일에 선이 있는 첫 노드에 화면 초점을 두고 맵 안의 초점은 레일에 둔다

### Requirement: 주소의 초점은 한 번만 쓰고 맵은 주소를 고치지 않는다

웹은 같은 `focus`로는 한 번만 원소를 맞추고, 맵 안에서 초점을 옮기거나 서랍을 여닫아도 주소의 `map`과 `focus`를 바꾸지 않아야 한다(SHALL).

#### Scenario: 자료가 바뀐다

- **GIVEN** `focus=vm:web`으로 맞춘 뒤 사용자가 다른 노드로 초점을 옮겼다
- **WHEN** VM 목록이 바뀌어 맵을 다시 그린다
- **THEN** 초점을 `web`으로 되돌리지 않는다

#### Scenario: 맵 안에서 옮긴다

- **WHEN** `/?map=1&focus=node:n1`로 연 맵에서 `n2`로 옮겨 서랍을 연다
- **THEN** 주소는 `/?map=1&focus=node:n1` 그대로다

### Requirement: 확대는 맞춘 크기의 0.25배에서 24배까지다

웹은 맵의 확대를 그림 전체를 맞춘 크기의 0.25배에서 24배 사이로 묶어야 한다(SHALL).

#### Scenario: 확대 단추

- **WHEN** 확대 단추를 스무 번 누른다
- **THEN** 한 번에 1.5배씩 커지다가 24배에서 멈춘다

#### Scenario: 휠

- **WHEN** 맵 서랍의 그림 위에서 휠을 위로 한 눈금 굴린다
- **THEN** 포인터 자리를 그대로 둔 채 1.35배 커진다. 한 번에 크게 굴려도 두 눈금(1.35의 제곱)까지다

#### Scenario: 축소의 한도

- **WHEN** 축소 단추를 거듭 누른다
- **THEN** 맞춘 크기의 0.25배에서 멈춘다

### Requirement: 그림을 끌면 보기가 손을 따라 움직인다

웹은 끌어 옮길 수 있는 VM 타일이 아닌 곳을 끌면 보기를 포인터가 움직인 만큼 옮겨야 한다(SHALL).

#### Scenario: 노드나 꺼진 VM에서 시작한 끌기

- **WHEN** 노드 블록이나 꺼진 VM의 타일을 눌러 오른쪽 아래로 끈다
- **THEN** 보기가 움직이고 VM을 들지 않는다

#### Scenario: 상자가 그림보다 넓다

- **GIVEN** 1000 × 1000 크기의 보기를 2000 × 500px 상자에 맞춰 그렸다
- **WHEN** 1px 끈다
- **THEN** 더 줄어든 세로에 맞춰 보기를 2만큼 옮긴다

### Requirement: 보기를 움직인 뒤에는 자료가 바뀌어도 다시 맞추지 않는다

웹은 사용자가 보기를 움직이거나 확대하지 않았을 때만, 그림의 크기가 바뀌면 보기를 다시 맞춰야 한다(SHALL).

#### Scenario: 움직인 적이 없다

- **WHEN** 노드가 하나 늘어 그림이 커진다
- **THEN** 그림 전체가 들어가게 다시 맞춘다

#### Scenario: 확대한 뒤

- **GIVEN** 사용자가 한 노드를 확대해 보고 있다
- **WHEN** 노드가 하나 늘어 그림이 커진다
- **THEN** 보기는 그대로다. 맞추기 단추나 `0`을 누르면 다시 저절로 맞춘다

### Requirement: 확대 키는 Ctrl이나 ⌘과 함께면 브라우저에 남긴다

웹은 그림에 초점이 있을 때 `+`·`=`를 확대, `-`를 축소, `0`을 맞추기로 받되 Ctrl·⌘·Alt와 함께 누른 것은 막지 않아야 한다(SHALL).

#### Scenario: 그냥 누른다

- **WHEN** 노드에 초점을 두고 `-`나 `0`을 누른다
- **THEN** 맵이 키를 받아 축소하거나 맞춘다

#### Scenario: Ctrl이나 ⌘과 함께

- **WHEN** Ctrl이나 ⌘을 누른 채 `-`, `+`, `=`, `0`을 누른다
- **THEN** 맵은 키를 막지 않아 브라우저의 쪽 확대가 그대로 된다

### Requirement: 가리킨 것과 이어진 것만 진하게 남긴다

웹은 포인터로 가리킨 원소나 키보드 초점이 간 원소의 카드를 띄우고, 그 원소의 노드(레일이면 그 레일에 선이 있는 노드)와 화살표로 이어진 노드만 남기고
나머지 노드를 흐리게 해야 한다(SHALL).

#### Scenario: 포트를 가리킨다

- **WHEN** 노드 `n1`의 포트 `eno3`을 마우스로 가리킨다
- **THEN** 노드가 아니라 그 포트의 카드가 뜬다

#### Scenario: 레일을 가리킨다

- **WHEN** 레일 `underlay`를 가리킨다
- **THEN** 그 레일에 선이 있는 노드만 진하고 나머지는 흐리다

#### Scenario: 꼬리표를 가리킨다

- **GIVEN** 위트니스의 `⚠ 1` 꼬리표가 다른 노드의 블록 위에 그려졌다
- **WHEN** 그 꼬리표를 가리킨다
- **THEN** 꼬리표가 붙은 위트니스의 카드가 뜬다

#### Scenario: 포인터와 초점이 함께 있다

- **GIVEN** 키보드 초점은 `n1`에 있다
- **WHEN** 마우스로 `n2`를 가리킨다
- **THEN** `n2`의 카드를 보이고, 포인터가 그림을 떠나면 `n1`의 카드로 돌아온다. 터치는 가리키기로 보지 않는다

### Requirement: 카드는 꼬리표와 색이 뜻하는 까닭을 글로 보인다

웹은 노드 카드에 하드웨어 상태와 이상 부품, 강제 차단 장치 확인이 실패한 까닭, 울리는 경보의 이름을, VM 카드에 HA로 지키는 VM인지를 글로 보여야 한다(SHALL).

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

### Requirement: 누른 점에서 맨 앞에 보이는 것을 고른다

웹은 누르거나 가리킨 점에서 앞에 그린 노드부터 타일, 포트, 블록의 차례로 찾고 노드가 없을 때만 레일을 고르며, 요약 단계와 묶음으로 그린 노드에서는
타일 대신 노드를 골라야 한다(SHALL).

#### Scenario: 쌓인 타일

- **GIVEN** 한 노드에 VM이 17대라 타일이 두 층이다
- **WHEN** 첫 타일의 윗면 가운데를 누른다
- **THEN** 그 위에 쌓인 타일의 VM을 고른다. 아래 타일은 보이는 옆면을 누르면 고른다

#### Scenario: 요약 단계와 묶음 노드

- **WHEN** 요약 단계의 상태 막대나, 묶음으로 그린 노드의 칸 자리를 누른다
- **THEN** 그 노드를 고른다

#### Scenario: 빈 곳

- **WHEN** 블록이 가리지 않는 판의 바닥이나 그림 밖을 누른다
- **THEN** 아무것도 고르지 않는다

### Requirement: 누르거나 Enter를 치면 그 원소의 서랍이 열린다

웹은 맵 서랍에서 원소를 누르거나 Enter·Space를 치면 노드는 노드 서랍, VM은 VM 서랍, 화살표는 화살표 서랍, 포트와 레일은 카드와 같은 내용의 서랍,
"+N"·볼 수 없는 VM·"배치 안 됨" 판은 그 자리의 VM 목록 서랍을 열어야 한다(SHALL).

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

- **WHEN** 누른 자리에서 4px 넘게 움직인 뒤 뗀다
- **THEN** 서랍을 열지 않는다

#### Scenario: 휴대폰

- **WHEN** 폭이 768px보다 좁은 화면에서 노드를 누른다
- **THEN** 서랍이 오른쪽이 아니라 아래에서 나온다

### Requirement: Shift+Enter는 서랍 없이 상세 화면으로 간다

웹은 노드나 VM에서 Shift+Enter를 치거나 Ctrl·⌘을 누른 채 누르면 서랍을 열지 않고 `/nodes/<이름>`이나 `/vms/<이름>`으로 가고, 상세 화면이 없는
원소면 그 서랍을 열어야 한다(SHALL).

#### Scenario: 노드

- **WHEN** 노드 `n1`에 초점을 두고 Shift+Enter를 누른다
- **THEN** 주소가 `/nodes/n1`이 된다

#### Scenario: 상세 화면이 없는 원소

- **WHEN** `n2`의 "볼 수 없음" 칸에서 Shift+Enter를 누른다
- **THEN** `n2`의 VM 목록 서랍이 열리고, 닫으면 초점은 `n2`로 돌아온다

#### Scenario: Ctrl이나 ⌘과 함께 누르기

- **WHEN** ⌘을 누른 채 VM `web`의 타일을 누른다
- **THEN** 서랍 없이 `/vms/web`으로 간다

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

- **WHEN** 초점이 있던 노드가 그림에서 없어진 뒤 화살표를 누른다
- **THEN** 읽는 차례의 첫 노드로 간다

### Requirement: 대괄호로 노드의 타일에 들어가고 나온다

웹은 노드에서 `]`를 누르면 그 노드의 첫 VM 타일로 들어가고 `[`나 Esc로 노드로 나오며, 요약 단계에서는 타일 대신 그 노드의 VM 목록 서랍을 열어야 한다(SHALL).

#### Scenario: 들어가고 나온다

- **GIVEN** `n1`에 `db`, `mig`, `web`이 있다
- **WHEN** `n1`에서 `]`를 누른다
- **THEN** 맵 안의 초점은 이름 순 첫 VM `db`이고 화면 초점은 `n1`에 남는다. `[`를 누르면 `n1`로 나온다

#### Scenario: 들어갈 타일이 없다

- **WHEN** VM이 없는 노드나, 옮겨 오는 VM의 자리만 있는 노드에서 `]`를 누른다
- **THEN** 초점은 노드에 그대로 있다

#### Scenario: 요약 단계

- **GIVEN** 노드 100대에 VM이 50대씩이라 요약 단계로 그렸다
- **WHEN** 노드에서 `]`를 누른다
- **THEN** 그 노드의 VM 목록을 연다

### Requirement: 타일 단계의 화살표는 이름 순과 층을 따른다

웹은 타일에 초점이 있으면 ←·→로 이름 순 앞뒤 칸, ↑·↓로 위·아래 층의 같은 자리, Home·End로 첫·끝 칸으로 옮기고, 한 층짜리 촘촘한 격자에서는
↑·↓를 뒤·앞 줄로 옮기는 데 써야 한다(SHALL).

#### Scenario: 층을 오간다

- **GIVEN** 한 노드에 VM이 20대이고 한 층은 16칸이다
- **WHEN** 셋째 칸에서 ↑를 누른다
- **THEN** 열아홉째 칸으로 간다. 열째 칸에서는 위 층의 같은 자리가 비어 그 층의 끝인 스무째 칸으로 간다

#### Scenario: 촘촘한 격자

- **GIVEN** VM이 131대인 노드가 한 층의 촘촘한 격자다
- **WHEN** 맨 앞 줄에서 ↓를 누른다
- **THEN** 꺼진 VM의 띠로 가고, 띠에서 ↑를 누르면 맨 앞 줄의 첫 칸으로 간다

#### Scenario: 모든 칸에 닿는다

- **WHEN** `]`로 들어가 →만 거듭 누른다
- **THEN** 옮겨 오는 VM의 자리만 빼고 그 노드의 모든 칸을 한 번씩 지난다

### Requirement: p와 아래 화살표로 포트와 레일에 들어간다

웹은 포트 줄을 그린 노드에서 `p`로 첫 포트에 들어가고, 포트에서 ←·→로 앞뒤 포트, ↓로 그 포트가 실은 레일, 레일에서 ←·→로 같은 판의 앞뒤 레일, ↑로
그 노드의 포트, `[`나 Esc로 노드로 옮겨야 한다(SHALL).

#### Scenario: 포트에서 레일로

- **GIVEN** `n1`의 `eno1`·`eno2`는 `bond0`으로 묶여 레일 `vmbr0`을 싣는다
- **WHEN** `n1`에서 `p`, →, ↓를 차례로 누른다
- **THEN** `eno1`, `eno2`, `vmbr0`으로 옮겨 간다. 이때 화면 초점은 계속 `n1`에 있다

#### Scenario: 레일에서 돌아온다

- **WHEN** `vmbr0`에서 ↑를 누르고 이어 Esc를 누른다
- **THEN** `n1`의 포트로, 다시 노드 `n1`로 간다

#### Scenario: 포트 줄이 없다

- **GIVEN** 네트워크 층이 꺼져 있다
- **WHEN** 노드에서 `p`를 누른다
- **THEN** 맵은 키를 받지 않고 맵 밖의 단축키에 남긴다

### Requirement: 맵에 초점이 있으면 대괄호는 맵이 받는다

웹은 그림에 초점이 있을 때 `[`와 `]`를 맵이 받아 화면의 전역 단축키로 넘기지 않아야 한다(SHALL).

#### Scenario: 그림 안

- **GIVEN** 사이드바가 펼쳐져 있다
- **WHEN** `n1`에서 `]`로 들어가 `[`로 나온다
- **THEN** 사이드바는 펼친 그대로다

#### Scenario: 그림 밖

- **WHEN** 그림에 초점이 없을 때 `[`를 누른다
- **THEN** 사이드바를 접거나 편다(`web-shell`)

### Requirement: 노드 서랍은 그 노드의 VM과 경보와 화살표를 모은다

웹은 노드 서랍에 노드의 미리 보기와 상세 링크, 하드웨어 상태, 울리는 경보와 `/alerts` 링크, `/networks/topology` 링크, 실패한 VM이 먼저인 VM 목록,
그 노드에서 나가거나 들어오는 화살표를 보여야 한다(SHALL).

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

### Requirement: 노드 동작은 노드를 고칠 수 있는 사람에게만 보인다

웹은 노드 서랍의 "노드 동작" 메뉴를 노드를 쓸 권한이 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: 관리자

- **WHEN** 관리자가 노드 서랍을 연다
- **THEN** 노드 목록의 행 메뉴와 같은 동작을 담은 "노드 동작"이 있다

#### Scenario: 읽기만 하는 사용자

- **WHEN** 루트의 `cluster.read`만 있는 사용자가 노드 서랍을 연다
- **THEN** 노드의 미리 보기는 있고 "노드 동작"은 없다

### Requirement: VM 서랍에서 옮기기 대화상자를 연다

웹은 VM 서랍에 VM의 미리 보기와 동작 메뉴를 두고, 그 VM의 `vm.migrate`가 있으면 옮기기 대화상자를 여는 단추를 더하되 지금 옮길 수 없으면 까닭과 함께
막아야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 관리자가 켜진 VM `web`의 서랍에서 "옮기기…"를 누른다
- **THEN** `web`의 옮기기 대화상자가 열린다. 대화상자의 규칙은 `live-migration`이 다룬다

#### Scenario: 옮길 권한이 없다

- **WHEN** 그 VM의 `vm.migrate`가 없는 사용자가 VM 서랍을 연다
- **THEN** "옮기기…" 단추가 없다

### Requirement: 화살표 서랍은 진행을 단계에 맞게 적는다

웹은 옮기는 중인 VM의 화살표 서랍에 원본과 대상, `/tasks` 링크를 두고, 진행을 디스크 복사 중에는 퍼센트로, 메모리를 옮기는 중에는 단계의 이름으로
적어야 한다(SHALL).

#### Scenario: 메모리를 옮기는 중

- **GIVEN** `mig`의 마이그레이션이 `migrating-memory` 단계이고 Task에는 디스크 복사 때의 바이트가 남아 있다
- **WHEN** `mig`의 화살표를 누른다
- **THEN** 서랍의 진행은 메모리를 옮기는 중이라는 글이고 퍼센트가 아니다

#### Scenario: 작업으로 가는 링크

- **WHEN** 목록 보기에서 `mig`의 화살표를 눌러 서랍을 연다
- **THEN** `/tasks`로 가는 "작업 열기"가 있다

### Requirement: 추천의 적용은 그 VM을 옮길 수 있는 사람이 확인한 뒤에만 보낸다

웹은 추천 화살표의 서랍에서 그 VM의 `vm.migrate`가 있는 사용자에게만 "적용"을 보이고, 확인 대화상자에서 다시 누른 뒤에만
`POST /placement/recommendations/{id}/apply`를 보내야 한다(SHALL).

#### Scenario: 관리자가 적용한다

- **GIVEN** `job`을 `n2`에서 `n1`로 옮기라는 추천이 있고 추천 층이 켜져 있다
- **WHEN** 화살표를 눌러 복사할 메모리 2 GiB를 보고 "적용"과 확인을 누른다
- **THEN** 그 추천의 id로 적용 요청을 한 번 보내고 서랍을 닫는다

#### Scenario: 옮길 권한이 없다

- **WHEN** `job`의 `vm.migrate`가 없는 사용자가 같은 화살표를 누른다
- **THEN** 원본과 대상, 복사할 메모리는 보이고 "적용"은 없다

#### Scenario: 폴더에서만 권한이 있다

- **GIVEN** 사용자의 `vm.migrate`가 루트에는 없고 `job`이 든 폴더에만 있다
- **WHEN** 같은 화살표를 누른다
- **THEN** "적용"이 있다

### Requirement: 서랍을 닫으면 연 자리로 초점이 돌아온다

웹은 서랍을 닫으면 그것을 연 노드나 목록의 단추로 화면 초점을 돌리고, 목록에서 연 화살표가 그사이 사라졌으면 같은 VM의 새 화살표, "마이그레이션과 추천"
머리글, 출발 노드의 차례로 있는 것에 돌려야 한다(SHALL).

#### Scenario: 그림에서 연 서랍

- **WHEN** `n1`의 타일에서 연 VM 서랍을 닫는다
- **THEN** 화면 초점이 노드 `n1`로 돌아온다

#### Scenario: 추천을 적용해 화살표가 바뀌었다

- **GIVEN** 목록 보기에서 `job`의 추천을 열어 적용했고, 추천의 단추가 사라지고 `job`의 마이그레이션이 생겼다
- **WHEN** 서랍이 닫힌다
- **THEN** 초점은 `job`의 마이그레이션 단추로 간다

#### Scenario: 서랍을 연 채 마이그레이션이 끝났다

- **GIVEN** 목록 보기에서 `mig`의 화살표 서랍을 열어 두었다
- **WHEN** 마이그레이션이 끝나 화살표가 사라진다
- **THEN** 서랍이 닫히고 초점은 "마이그레이션과 추천" 머리글로 간다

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

### Requirement: 원소마다 화면 읽기 이름이 있고 초점이 옮겨 가면 읽는다

웹은 노드·타일·화살표·포트·레일마다 상태를 담은 이름을 두고, 맵 안에서 초점을 옮기면 그 이름을 `aria-live` 줄에 적어야 한다(SHALL).

#### Scenario: 노드의 이름

- **GIVEN** 판 `rack-a`의 `n3`이 비우는 중이고 CPU 72%, 메모리 64%, 볼 수 있는 VM 3대, 울리는 경보 둘이다
- **WHEN** 한국어 화면에서 `n3`에 초점이 간다
- **THEN** 이름은 "노드 n3, 판 rack-a, 온라인, 비우는 중 1/2, CPU 72%, 메모리 64%"로 시작하고 VM의 상태별 수와 "경보 2"를 담는다

#### Scenario: 타일로 옮겨 간다

- **WHEN** `n1`에서 `]`를 누른다
- **THEN** `aria-live` 줄이 "VM db"로 시작하는 이름과 상태, 노드를 읽는다

#### Scenario: 포트의 이름

- **GIVEN** 한국어 화면에서 `n3`의 `eno1`과 `eno2`가 끊겼다
- **WHEN** `eno2`에 초점이 간다
- **THEN** 이름은 "노드 n3의 포트 eno2, 끊김, 본딩 bond0, 레일 vmbr0, 10 Gb/s, 네트워크 2개·VM 3개 끊김"이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 주소의 focus는 네 모양만 알아듣는다 | `web/src/clusterMap/selection.ts::parseFocus` | `web/src/clusterMap/selection.test.ts` | 시험 |
| 노드와 VM은 이름이나 id로 찾아 초점만 준다 | `web/src/clusterMap/selection.ts::focusOf` `web/src/clusterMap/selection.ts::foldedOwner` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/selection.test.ts` | 시험 |
| 포트와 레일의 초점은 네트워크 층을 기억하지 않고 켠다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 줄에 없는 포트는 갈 수 있는 가까운 원소로 바꾼다 | `web/src/clusterMap/selection.ts::focusOf` | `web/src/clusterMap/selection.test.ts` | 시험 |
| 주소의 초점은 한 번만 쓰고 맵은 주소를 고치지 않는다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/MapScene.tsx::MapScene` | — | 코드 |
| 확대는 맞춘 크기의 0.25배에서 24배까지다 | `web/src/components/iso/viewport.ts::zoomAt` `web/src/components/iso/viewport.ts::wheelFactor` `web/src/components/iso/viewport.ts::useIsoViewport` | `web/src/components/iso/viewport.test.ts` | 시험 |
| 그림을 끌면 보기가 손을 따라 움직인다 | `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/components/iso/viewport.ts::unitsPerPixel` | `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/src/components/iso/viewport.test.ts` | 시험 |
| 보기를 움직인 뒤에는 자료가 바뀌어도 다시 맞추지 않는다 | `web/src/components/iso/viewport.ts::useIsoViewport` | — | 코드 |
| 확대 키는 Ctrl이나 ⌘과 함께면 브라우저에 남긴다 | `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 가리킨 것과 이어진 것만 진하게 남긴다 | `web/src/clusterMap/MapScene.tsx::glowStyle` `web/src/clusterMap/MapScene.tsx::hitAt` `web/src/clusterMap/MapScene.tsx::MapScene` | `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` | 시험 |
| 카드는 꼬리표와 색이 뜻하는 까닭을 글로 보인다 | `web/src/clusterMap/MapCard.tsx::NodeCard` `web/src/clusterMap/MapCard.tsx::VmCard` `web/src/hardware/HardwareChip.tsx::HardwareMini` | `web/src/clusterMap/MapCard.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/src/hardware/surfaces.test.tsx` | 시험 |
| 누른 점에서 맨 앞에 보이는 것을 고른다 | `web/src/clusterMap/hit.ts::hitTest` `web/src/clusterMap/hit.ts::hitsBox` | `web/src/clusterMap/hit.test.ts` | 시험 |
| 누르거나 Enter를 치면 그 원소의 서랍이 열린다 | `web/src/clusterMap/InfraMap.tsx::targetOf` `web/src/clusterMap/InfraMap.tsx::onOpen` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/clusterMap/MapSheet.tsx::VmsSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| Shift+Enter는 서랍 없이 상세 화면으로 간다 | `web/src/clusterMap/InfraMap.tsx::onDetail` `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| Esc는 안쪽부터 하나씩 닫는다 | `web/src/clusterMap/MapDrawer.tsx::MapDrawer` `web/src/clusterMap/MapSheet.tsx::MapSheet` `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/MapDrawer.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 화살표 키가 모든 노드에 닿는다 | `web/src/clusterMap/keys.ts::neighbor` `web/src/clusterMap/keys.ts::nodeNeighbor` `web/src/clusterMap/keys.ts::readingOrder` | `web/src/clusterMap/keys.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 대괄호로 노드의 타일에 들어가고 나온다 | `web/src/clusterMap/keys.ts::neighbor` `web/src/clusterMap/keys.ts::focusableCells` `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/keys.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 타일 단계의 화살표는 이름 순과 층을 따른다 | `web/src/clusterMap/keys.ts::tileNeighbor` | `web/src/clusterMap/keys.test.ts` | 시험 |
| p와 아래 화살표로 포트와 레일에 들어간다 | `web/src/clusterMap/keys.ts::portNeighbor` `web/src/clusterMap/keys.ts::railNeighbor` `web/src/clusterMap/layout.ts::portRowShown` | `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 맵에 초점이 있으면 대괄호는 맵이 받는다 | `web/src/clusterMap/MapScene.tsx::onKey` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 노드 서랍은 그 노드의 VM과 경보와 화살표를 모은다 | `web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/clusterMap/MapSheet.tsx::NodeAlerts` `web/src/clusterMap/MapSheet.tsx::VmList` `web/src/clusterMap/model.ts::placeOf` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/ClusterMapDrag.test.tsx` | 시험 |
| 노드 동작은 노드를 고칠 수 있는 사람에게만 보인다 | `web/src/clusterMap/MapSheet.tsx::NodeSheet` `web/src/nodes/NodeActions.tsx::useNodeActions` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| VM 서랍에서 옮기기 대화상자를 연다 | `web/src/clusterMap/MapSheet.tsx::VmSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 화살표 서랍은 진행을 단계에 맞게 적는다 | `web/src/clusterMap/MapSheet.tsx::MoveSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 추천의 적용은 그 VM을 옮길 수 있는 사람이 확인한 뒤에만 보낸다 | `web/src/clusterMap/MapSheet.tsx::MoveSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 서랍을 닫으면 연 자리로 초점이 돌아온다 | `web/src/clusterMap/InfraMap.tsx::resolveReturn` `web/src/clusterMap/InfraMap.tsx::beforeReturn` `web/src/components/focusBack.ts::focusBack` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 목록 보기는 같은 맵을 판과 노드와 VM으로 늘어놓는다 | `web/src/clusterMap/MapList.tsx::MapList` `web/src/clusterMap/InfraMap.tsx::switchMode` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 원소마다 화면 읽기 이름이 있고 초점이 옮겨 가면 읽는다 | `web/src/clusterMap/labels.ts::mapLabels` `web/src/clusterMap/MapScene.tsx::moveTo` | `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- 계보: 설계 `docs/superpowers/specs/2026-11-24-cluster-view-design.md` 10절·18절(계획 70 — 가리키기·누르기·키보드·목록 보기·주소로 가리키기), 계획
  75(포트·레일 단계와 `?focus=port:`·`rail:`), 계획 77(접힌 꺼진 VM으로 초점, 촘촘한 격자의 ↑·↓). 계획 82(카드와 서랍의 하드웨어 표)와 화면 고도화 1
  (`docs/superpowers/plans/2026-12-04-infra-map-upgrade.md` — 묶음 노드의 맞힘과 `]`)이 더했다. `/cluster/map` 화면은 뒤에 홈의 서랍이 됐다.
- 문서와 코드의 차이:
  - `docs/guide/web-ui.md` 키보드 표 — `+`·`-`·`0`이 초점 원소를 화면 안에 둔다. 코드는 보기의 가운데를 기준으로 확대만 하고 초점 원소를 따라가지 않는다
    (`web/src/components/iso/viewport.ts::useIsoViewport`).
  - `docs/guide/web-ui.md` 한계 — 다른 화면에서 지도로 가는 링크는 아직 없다. 포트가 있는 노드 경보의 대상은 `/?map=1&focus=port:<노드>/<포트>`로 간다
    (`web/src/tasks/target.ts::alertHref`).
- 시험이 없는 시나리오(코드로만 확인):
  - 노드와 VM은…: 이름과 id가 겹칠 때. 포트와 레일의 초점은…: 그 뒤에 층을 끄는 것. 줄에 없는 포트는…: 끊긴 구성 포트가 먼저인 것, 물리 관계를 읽을 수 없을 때.
  - 확대는…: 0.25배의 한도, 확대 단추와 휠이 화면에서 도는 것(시험은 셈 함수만 본다). 확대 키는…: Alt와 함께 누른 것.
  - 가리킨 것과…: 포인터와 초점이 함께 있을 때의 차례, 터치. 카드는…: 경보를 셋까지만 적는 것.
  - 누르거나…: 이름으로 거르기, 4px 넘게 움직인 누르기, 휴대폰의 아래 서랍. Shift+Enter는…: Ctrl·⌘과 함께 누르기.
  - VM 서랍에서…: 권한이 없을 때와 막힌 까닭. 목록 보기는…: 그림으로 돌아왔을 때의 탭 정지.
- 실기 미확인: 계획 70은 화면 읽기 프로그램(VoiceOver)으로 읽어 보는 확인을 배포 때로 미뤘고 배포 기록에 그 결과가 없다. 이름과 `aria-live` 글은 시험이 본다.
- 다루지 않는 것:
  - 맵이 그리는 자료·자리·색·확대 단계·거르기·기억과 꺼진 VM 띠의 접고 펴기, 묶음으로 그린 노드가 초점이 들면 펼쳐지는 것, 서랍을 닫을 때 주소에서 `map`·`focus`가 빠지는 것, 홈의 맵 칸에서 고른 것을 알리는 것 —
    `infra-map`. 층이 그리는 것과 포트·레일 카드의 내용, 실시간 작업의 띠와 화살표 — `infra-map-layers`.
  - 타일을 끌거나 `m`으로 옮기기, 옮기기 대화상자 — `live-migration`. 추천의 셈과 적용 API — `optimal-placement`. 대기 노드의 모습 — `node-standby`.
  - 하드웨어 상태의 값 — `hardware-health`. 포트·레일의 상태와 영향, 링크 경보의 맵 주소 — `physical-network`. 네트워크 토폴로지 화면과 그 화면의 `?focus=` — `network-topology`.
  - 노드 상세와 노드 동작 — `nodes`. 경보 화면 — `alerts`. 작업 화면 — `tasks`. 옛 `/cluster/map` 주소와 사이드바 단축키 — `web-shell`. 홈의 노드별 현황 — `home-nodes`.
- 남은 의문(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 기억한 거르기가 가린 대상이면 `focus`가 말없이 무시된다. 초점을 거른 모형에서 찾아, 판 하나 보기나 꺼진 VM 감추기로 빠진 노드·VM·포트면 맞추지도
    알리지도 않고 그 요청을 쓴 것으로 친다. 접힌 꺼진 VM은 같은 때 펼쳐 준다(`web/src/clusterMap/InfraMap.tsx::filterModel`, `web/src/clusterMap/selection.ts::focusOf`).
  - 결함 의심: 목록 보기를 기억한 사용자가 `focus`가 든 주소를 열면 목록만 나오고 대상을 가리키지 않는다. 초점은 그림만 받는다. 경보의 대상 링크가 이 길이다
    (`web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapList.tsx::MapList`).
  - 결함 의심: 대기 노드의 서랍은 "오프라인"이라 적는다. 그림·카드·목록은 "대기"라 하지만 서랍의 미리 보기는 `status.online`만 본다
    (`web/src/nodes/NodePeek.tsx::NodePeek`).
  - 결함 의심: 더블클릭이 상세 화면으로 가지 못할 수 있다. 첫 누르기가 화면을 덮는 서랍을 열어 둘째 누르기가 그림에 닿지 않을 수 있다. 안내서와 설계는 더블클릭이 서랍 없이
    상세 화면으로 간다고 하고, 시험은 없다(`web/src/clusterMap/MapScene.tsx::MapScene`, `web/src/components/ui/sheet.tsx::SheetOverlay`).
  - 의문: 목록 보기가 "문제만"을 따르지 않고 하드웨어·강제 차단·풀·링크 장애와 볼 수 없는 VM의 수를 적지 않는다. 안내서는 목록이 같은 모형을 보이는 화면 읽기용이라고 한다
    (`web/src/clusterMap/MapList.tsx::MapList`).
  - 의문: 꺼진 VM을 감추면 카드와 화면 읽기 이름의 VM 수는 줄지만 노드 서랍의 목록과 수는 그대로다(`web/src/clusterMap/InfraMap.tsx::filterModel`,
    `web/src/clusterMap/MapSheet.tsx::MapSheet`).
  - 의문: 꺼진 VM 띠에서 Shift+Enter를 누르거나 Ctrl·⌘을 누른 채 누르면 맵 서랍에서는 아무 일이 없다(`web/src/clusterMap/InfraMap.tsx::onDetail`).
  - 의문: 레일을 마우스로 눌러 연 서랍은 닫을 때 초점을 돌려줄 원소가 없다. 키보드로 열면 들어온 노드로 돌아온다(`web/src/clusterMap/MapScene.tsx::ownerOf`).
