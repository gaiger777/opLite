# infra-map

> 기준 main `1100a375` (2026-12-31) · 도메인 web · 계보 계획 70, 75, 77, 80, 93, 101, 161 · 안내서 `docs/guide/web-ui.md#클러스터-지도-화면`

## Purpose

인프라 맵은 클러스터의 노드를 영역 판 위의 블록으로, VM을 그 블록 위의 타일로 그린 한 장의 그림이다. 운영자는 어느 노드가 바쁘고 무엇이 고장
났는지, VM이 어디에 있는지를 홈의 작은 맵이나 넓은 서랍에서 한눈에 본다. 이 스펙은 맵이 무엇을 읽어 어디에 어떤 색으로 그리고, 확대에 따라 얼마나
자세히 보이며, 무엇을 거르고 기억하는지를 정한다.

## Requirements

### Requirement: 큰 맵은 홈 위의 서랍이고 주소에 남는다

웹은 홈의 주소에 `map`이 있으면 홈 위에 큰 인프라 맵 서랍을 열고, 서랍을 닫으면 주소에서 `map`과 `focus`를 빼야 한다(SHALL).

#### Scenario: 홈의 맵에서 크게 보기

- **WHEN** 노드별 현황의 맵 보기에서 `/?map=1` 링크를 누른다
- **THEN** 이름이 "인프라 맵"인 서랍이 오른쪽에서 열리고 주소의 질의는 `?map=1`이다
- **AND** 서랍을 닫으면 질의가 빈다

#### Scenario: 가리키는 주소로 연 서랍을 닫는다

- **WHEN** `/?map=1&focus=node:node-a`로 연 서랍을 닫는다
- **THEN** `map`과 `focus`가 함께 빠지고 홈의 다른 질의는 남으며, 브라우저 기록에 새 줄이 생기지 않는다

#### Scenario: 큰 서랍과 홈의 그림 크기

- **WHEN** `sm` 미만과 `sm` 이상 화면에서 큰 맵을 연다
- **THEN** 서랍 폭은 각각 화면 전체와 최대 `min(92vw, 100rem)`이고, 안쪽 그림 높이는 모두 `max(18rem, 100dvh - 15rem)`이다
- **AND** 홈 안의 그림 높이는 휴대폰에서 16rem, 그 밖에서 26rem이다

### Requirement: 홈 맵은 누른 원소를 홈에 알리고 쪽의 스크롤을 유지한다

홈에 놓인 맵은 노드·VM·포트·레일을 그냥 누르면 맵 자체의 상세 서랍 대신 선택을 홈에 알리며, 쪽의 초점과 스크롤을 가로채지 않아야 한다(SHALL).

#### Scenario: 홈에서 노드를 누른다

- **WHEN** 홈의 노드별 현황에서 맵의 노드 블록을 누른다
- **THEN** 홈은 그 노드의 자세히 판을 큰 화면에서는 대화상자로, 휴대폰에서는 아래 서랍으로 연다

#### Scenario: 선택만 받는 홈 맵

- **GIVEN** 선택을 받아도 상세 화면을 띄우지 않는 맵이다
- **WHEN** 노드 블록을 누르고 이어 빈 곳을 누른다
- **THEN** 처음에는 그 노드가, 다음에는 고른 것 없음이 전해진다

#### Scenario: 홈이 맵에 가리킬 곳을 준다

- **GIVEN** 화면 초점이 홈의 다른 단추에 있다
- **WHEN** 홈이 맵에 포트 `n1`의 `eno1`을 가리키게 한다
- **THEN** 맵은 그 포트를 밝히고 카드를 보이지만 화면 초점은 그 단추에 남는다

#### Scenario: 홈에서 휠을 굴리거나 세로로 쓴다

- **WHEN** 홈의 맵 위에서 Ctrl이나 ⌘ 없이 휠을 굴리거나 한 손가락으로 세로로 쓴다
- **THEN** 맵은 확대되지 않고 쪽이 스크롤된다

#### Scenario: 노드도 VM도 아닌 것을 누른다

- **WHEN** 상세 화면을 띄우지 않는 홈 맵에서 `n2`의 "볼 수 없음" 칸을, 이어 `web`의 마이그레이션 화살표를 누른다
- **THEN** 처음에는 노드 `n2`가, 다음에는 VM `web`이 홈에 전해진다
- **AND** 꺼진 VM 띠는 알리지 않고 펼치거나 접으며, "배치 안 됨" 판은 아무것도 알리지 않는다

#### Scenario: 홈에서 상세 화면으로 간다

- **WHEN** 홈의 맵에서 노드 `n1`을 Ctrl이나 ⌘과 함께 누른다
- **THEN** 홈에 알리지 않고 노드 상세 화면 `/nodes/n1`로 간다

### Requirement: 맵은 목록과 요약의 연속 변경을 1초 단위로 모은다

맵은 노드·VM·스토리지 풀의 실시간 목록과 `GET /placement`(루트 `cluster.read`가 있을 때 15초마다)·`GET /cluster`(10초마다)·
`GET /alerts`(30초마다)를 읽고, 첫 변경을 반영한 뒤에는 이 자료의 후속 변경을 1초씩 모아 마지막 값으로 그려야 한다(SHALL).

#### Scenario: 사건이 몰려온다

- **GIVEN** 맵을 연 뒤 처음 바뀐 VM 상태가 이미 반영됐다
- **WHEN** 그 뒤 900ms 동안 100ms마다 VM 상태가 바뀐다
- **THEN** 맵은 그 아홉 번의 변경을 모아 첫 반영에서 1초가 될 때 마지막 값으로 한 번 갱신한다
- **AND** 물리 관계와 실시간 작업은 이 묶음을 기다리지 않고 따로 합친다

#### Scenario: 처음 예약한 갱신보다 다음 변경이 빠르다

- **WHEN** 첫 변경을 지연 없이 예약하고 그 갱신이 실행되기 전에 둘째 변경이 들어온다
- **THEN** 첫 예약을 취소하고 최신 상태만 반영한다

#### Scenario: 상관없는 작업의 진행

- **WHEN** 마이그레이션이 아닌 백업 작업의 진행률만 바뀐다
- **THEN** 맵은 자리를 다시 셈하지 않는다

### Requirement: 노드와 VM 목록만 있으면 그린다

맵은 비어 있지 않은 노드 목록과 VM 목록이 오면 배치 요약과 클러스터를 읽지 못해도 그림을 그려야 한다(SHALL).

#### Scenario: 요약과 클러스터를 읽지 못한다

- **GIVEN** `GET /placement`는 503, `GET /cluster`는 403이다
- **WHEN** 맵을 연다
- **THEN** 노드 블록과 VM 타일이 보이고, 노드의 부하는 모름이며 리더 꼬리표는 없다

#### Scenario: 목록을 읽지 못하거나 노드가 없다

- **WHEN** 노드나 VM 목록의 첫 읽기가 실패한다
- **THEN** 그림 대신 그 오류를 보인다
- **AND** 두 목록이 왔고 노드가 하나도 없으면 "노드가 없습니다"는 빈 상태를 보인다

#### Scenario: 다시 읽을 때의 실패

- **GIVEN** 목록과 경보, 클러스터 이름과 리더가 표시되어 있다
- **WHEN** 배치 요약이 503, 클러스터가 403으로 실패하고 목록과 경보도 다시 읽지 못한다
- **THEN** 배치 요약과 클러스터는 즉시 재시도하지 않고 부하는 모름, 클러스터 이름은 기본값이 되며 리더 표시는 사라진다
- **AND** 목록과 경보는 직전 자료가 남고, 클러스터의 403 이외 오류에는 한 번 더 시도한다

### Requirement: 노드 목록과 배치 요약의 읽기 권한을 따로 판단한다

맵은 루트 `cluster.read`, 내용에 `system.read`가 있는 폴더, 직접 권한을 받은 노드 중 하나라도 있으면 노드 목록을 요청하고 배치 요약은 루트 `cluster.read`가 있을 때만 요청해야 한다(SHALL).

#### Scenario: 노드 하나에 직접 받은 권한

- **GIVEN** 루트 `cluster.read` 없이 `n1`에 직접 권한을 받았다
- **WHEN** 맵을 연다
- **THEN** 노드 목록을 요청하고 서버가 허용한 노드를 그리며 `GET /placement`는 요청하지 않는다

#### Scenario: 호스트 폴더를 위임받았다

- **WHEN** 폴더 내용에만 `system.read`가 있는 사용자가 맵을 연다
- **THEN** 노드 목록을 요청하고 VM·스토리지 풀도 서버가 목록에 돌려준 범위 안에서만 표시한다

### Requirement: 노드는 묶기마다 판으로 나뉜다

맵은 노드를 영역(레이블 `zone`), 랙(`rack`), 고른 레이블 키의 값마다 판 하나로 나누거나 묶지 않고 판 하나에 두며, 값이 없는 노드는 맨 끝 판에 두어야 한다(SHALL).

#### Scenario: 영역으로 묶는다

- **GIVEN** 노드 넷의 `zone`이 `z10`이고 그 가운데 셋의 `rack`이 `r2`, `r1`, `r1`이며, 하나는 `zone`이 `z2`, 하나는 레이블이 없다
- **WHEN** 기본 묶기인 영역으로 그린다
- **THEN** 판은 `z2`, `z10`, "영역 없음"의 차례다
- **AND** `z10` 판은 `r1`, `r2`의 줄과 랙 없는 노드의 줄로 나뉜다

#### Scenario: 추가 레이블과 긴 랙

- **GIVEN** 노드들이 `zone`, `rack`, `team10`, `team2`를 여러 번 쓰고 같은 영역의 한 랙에 일반 노드가 9대, 랙 없는 일반 노드가 10대 있다
- **WHEN** 묶기 후보를 보고 영역으로 묶는다
- **THEN** 추가 키는 `team2`, `team10` 순으로 한 번씩 보이고 랙의 9대는 한 줄이다
- **AND** 뒤의 랙 없는 노드는 가장 긴 랙의 폭을 따라 9대와 1대로 나뉜다

#### Scenario: 묶지 않는다

- **GIVEN** 클러스터 이름이 `prod`이고 일반 노드가 셋이다
- **WHEN** 묶지 않음을 고른다
- **THEN** `prod` 판 하나에 노드가 이름 순으로 두 열씩 놓인다(열 수는 투표 전용을 뺀 노드 수 제곱근의 올림이고 많아야 8이다)

#### Scenario: 아무 노드에도 그 레이블이 없다

- **WHEN** 영역으로 묶는데 `zone` 레이블을 가진 노드가 없다
- **THEN** 판 하나로 그린다

#### Scenario: 판의 이름

- **GIVEN** 영역 `a`에 노드가 둘 있다
- **WHEN** 영역으로 그린다
- **THEN** 판 앞에 "a · 노드 2개"가 보이고, 투표 전용 노드도 그 수에 든다
- **AND** 묶지 않은 판은 클러스터 이름을 쓰고, `GET /cluster`를 읽지 못하면 "클러스터"라고 적는다

#### Scenario: 판이 많다

- **WHEN** 노드 40대가 영역 열 개에 넷씩 있는 클러스터를 그린다
- **THEN** 판이 여러 줄로 놓이고, 그림의 긴 변은 짧은 변의 3배보다 짧다

### Requirement: 같은 자료는 같은 그림이고 상태가 바뀌어도 자리는 그대로다

맵은 노드와 VM을 숫자를 숫자로 보는 이름 차례로 놓아 목록의 차례가 바뀌어도 같은 그림을 그리고, 꺼진 VM을 접거나 감추지 않은 동안은 VM의 상태가 바뀌어도
자리를 바꾸지 않아야 한다(SHALL).

#### Scenario: VM의 상태가 바뀐다

- **GIVEN** 한 노드에 `vm0`부터 `vm19`까지 켜져 있다
- **WHEN** 그 가운데 몇 대가 꺼지거나 실패한다
- **THEN** 타일 스무 개의 자리는 그대로이고 상태 색이 바뀌며 드러난 실패 칸에는 ×가 붙는다
- **AND** `vm10`은 `vm9` 다음 칸에 있다

#### Scenario: 붐비는 노드에서 VM이 꺼진다

- **GIVEN** 한 노드에 켜진 VM이 70대 있다
- **WHEN** 그 가운데 이름이 맨 앞인 VM이 꺼진다
- **THEN** 그 칸은 "꺼짐 1" 띠로 들어가고 나머지 69대가 앞 칸부터 다시 놓인다

### Requirement: VM은 도는 노드 위에, 자리가 없으면 배치 안 됨 판에 둔다

맵은 VM을 노드 목록에서 찾은 실행 노드(`status.node`)에, 찾지 못하면 목록에서 찾은 고정 노드(`spec.node`)에, 둘 다 없으면 판들 앞의 "배치 안 됨" 판에 두어야 한다(SHALL).

#### Scenario: 도는 곳과 고정한 곳이 다르다

- **GIVEN** VM의 `spec.node`는 `n10`, `status.node`는 `n2`다
- **WHEN** 맵을 그린다
- **THEN** 타일은 `n2` 위에 있다

#### Scenario: 지운 노드를 가리킨다

- **GIVEN** VM의 `status.node`가 지운 노드이고 `spec.node`는 `n2`다
- **WHEN** 맵을 그린다
- **THEN** 타일은 `n2` 위에 있다

#### Scenario: 아직 자리가 없다

- **GIVEN** `spec.node`도 `status.node`도 없는 꺼진 VM이 있다
- **WHEN** 맵을 그린다
- **THEN** 타일은 "배치 안 됨 · VM 1개" 판에 있다
- **AND** 그런 VM이 300대여도 그 판은 노드 블록보다 커지지 않는다

### Requirement: 위트니스는 기둥으로, 템플릿은 수로만 보인다

맵은 투표 전용 노드를 판 뒤 가장자리의 좁은 기둥으로 그리고, 템플릿 VM은 타일로 그리지 않고 그 노드의 수로만 세어야 한다(SHALL).

#### Scenario: 투표 전용 노드

- **GIVEN** `spec.witness`가 참인 노드 `w1`이 있다
- **WHEN** 맵을 그린다
- **THEN** `w1`은 VM 타일이 없는 기둥이고 화면 읽기 이름은 "투표 전용 노드 w1"로 시작한다

#### Scenario: 템플릿

- **GIVEN** 한 노드에 VM 하나와 템플릿 하나가 있다
- **WHEN** 맵을 그린다
- **THEN** 타일은 하나이고 노드의 카드가 템플릿을 1개로 센다

### Requirement: 숨김 칸까지 64칸을 넘는 노드는 한 층의 촘촘한 격자다

맵은 노드 윗면에 VM을 한 층에 16칸씩 네 층까지 쌓고, 숨김 칸까지 64칸을 넘으면 한 층의 촘촘한 격자로 바꾸고 1,024칸에 다 담지 못할 때는 숨김 칸 자리를 남겨 두고 보이는 VM의 초과분을 "+N" 한 칸으로 합쳐야 한다(SHALL).

#### Scenario: 20대와 70대

- **WHEN** 한 노드에 켜진 VM이 20대 있다
- **THEN** 타일은 두 층이다
- **AND** 70대면 보통보다 작은 타일 70개가 한 층에 놓인다

#### Scenario: 아주 많은 VM

- **WHEN** 숨긴 VM이 없는 한 노드에 켜진 VM이 1,029대 있다
- **THEN** 1,024칸을 그리고 마지막 칸은 "+6"이다

#### Scenario: 초과 칸과 숨김 칸이 함께 있다

- **WHEN** 켜진 VM 1,029대가 보이고 2대가 숨겨진 노드를 그린다
- **THEN** 1,022대의 타일, 초과 "+7", 숨김 "+2" 차례로 1,024칸이다
- **AND** 꺼진 VM을 접는 띠는 이 한도 밖에 따로 붙는다

### Requirement: 붐비는 노드의 꺼진 VM은 띠 하나로 접는다

맵은 숨김 칸까지 64칸을 넘는 노드와 16칸을 넘는 "배치 안 됨" 판의 꺼진 VM을 수를 적은 띠 하나로 접고, 띠를 누를 때마다 펼치거나 다시 접어야 한다(SHALL).

#### Scenario: 꺼진 VM이 많은 노드

- **GIVEN** 한 노드의 VM 131대 가운데 66대가 꺼져 있다
- **WHEN** 맵을 그린다
- **THEN** 켜진 65대가 타일이고 윗면 앞쪽에 "꺼짐 66" 띠가 있다
- **AND** 띠를 누르면 131대가 모두 타일로 보이고, 띠는 다시 접는 단추로 남는다

#### Scenario: 맵을 다시 연다

- **GIVEN** 띠를 펼친 채 맵을 닫았다
- **WHEN** 주소에 초점을 주지 않고 맵을 다시 연다
- **THEN** 띠는 접혀 있다
- **AND** 접힌 VM을 `?focus=vm:…`으로 가리켜 열면 그 VM이 있는 띠는 다시 펼쳐진다

### Requirement: 볼 수 없는 VM은 노드마다 수로만 보인다

맵은 VM 읽기가 일부 폴더나 자원으로 좁은 사용자에게, 배치 요약의 노드별 VM 수에서 보이는 비템플릿 중 그 노드에 고정하고 켜 둔 수를 뺀 값이 양수이면 이름 없는 "+N" 한 칸과 화면 읽기 이름으로 알려야 한다(SHALL).

#### Scenario: 한 폴더의 VM만 읽는 사용자

- **GIVEN** 배치 요약은 `n2`에 켜 둔 VM을 1대로 세는데 사용자는 그것을 볼 수 없다
- **WHEN** 그 사용자가 맵을 연다
- **THEN** 칸에는 "+1"이 보이고 `n2`의 화면 읽기 이름에는 "볼 수 없음 1"이 들어간다

#### Scenario: 실제 위치와 고정 위치가 다르다

- **GIVEN** 읽기 범위가 좁고 `n1`의 배치 수는 2다. 보이는 비템플릿 중 하나만 `spec.node=n1`, `spec.power=running`이고 `status.node=n2`다
- **WHEN** 맵을 그린다
- **THEN** 타일은 `n2`에 있어도 `n1`에서 1대를 빼 숨김 "+1"이 된다
- **AND** 배치 수가 0으로 바뀌어도 숨김 수는 0 아래로 내려가지 않는다

#### Scenario: 모든 VM을 읽는 관리자

- **GIVEN** VM이 방금 꺼져 배치 요약이 아직 1대로 센다
- **WHEN** 관리자가 맵을 연다
- **THEN** 볼 수 없는 VM은 0이고 그 칸이 없다

### Requirement: 옮겨 오는 VM은 받을 노드에 점선 타일로 미리 보인다

맵은 진행 중인 마이그레이션의 VM을 원본 노드의 제자리에 옅은 바탕과 테두리로 그리고, 받을 노드에 빈 칸이 있으면 그 칸에 바탕 없는 점선 타일을 하나 더 두어야
한다(SHALL).

#### Scenario: 옮기는 중

- **GIVEN** `web`이 `a`에서 `b`로 옮기는 중이고 `b`에는 `db`가 있다
- **WHEN** 맵을 그린다
- **THEN** `a`에는 옮기는 중 모양의 `web`이, `b`에는 `db` 다음 칸에 `web`의 점선 타일이 있다

#### Scenario: 받을 곳이 꽉 찼다

- **WHEN** 64칸이 모두 켜진 VM으로 찬 노드로 한 대가 옮겨 온다
- **THEN** 점선 타일을 위해 촘촘한 격자로 바꾸지 않으며 빈 칸이 없어 점선 타일도 그리지 않는다

### Requirement: 블록 윗면은 CPU와 메모리 가운데 높은 부하의 색이다

맵은 부하 층을 켜면 대기 상태가 아닌 온라인 노드의 블록 윗면을 CPU와 메모리 사용률 가운데 높은 값으로 70% 밑, 70% 이상, 90% 이상의 세 색으로 칠해야 한다(SHALL).

#### Scenario: 문턱

- **WHEN** CPU 69.9%에 메모리 10%, CPU 10%에 메모리 70%, CPU 0%에 메모리 90%인 노드 셋을 그린다
- **THEN** 차례로 조용한 색, 경고색, 위험색이다

#### Scenario: 옆면

- **WHEN** 부하를 아는 온라인 노드를 그린다
- **THEN** 왼쪽 면은 메모리, 오른쪽 면은 CPU 사용률만큼 아래에서 채워진다
- **AND** 요약에서는 두 값 중 높은 값의 색을 양쪽에 쓰고 타일·자세히에서는 각 값의 색을 쓴다

#### Scenario: 오프라인 노드의 블록

- **WHEN** 대기 상태가 아닌 오프라인 노드를 그린다
- **THEN** 윗면은 부하 층을 켜든 끄든 바랜 색이다. 요약 단계에서는 세 면, 타일·자세히 단계에서는 윗면만 빨간 테두리다

### Requirement: 모르는 부하는 값처럼 보이지 않는다

맵은 배치 요약을 읽지 못하거나 요약에 그 노드의 새 표본(`age_secs`)이 없으면 부하를 "부하 모름"으로 보이고, 앞서 받은 값이나 대신 채운 값을 쓰지 않아야 한다(SHALL).

#### Scenario: 요약을 다시 읽다 실패한다

- **GIVEN** `n1`이 "CPU 72%, 메모리 38%"로 보인다
- **WHEN** 다음 `GET /placement`가 503 `placement_unavailable`로 끝난다
- **THEN** `n1`은 "부하 모름"이 되고, 리더의 배치 요약을 읽을 수 없다는 안내가 도구 띠 아래에 나온다

#### Scenario: 표본이 없는 노드

- **GIVEN** 요약의 한 노드에 `age_secs`가 없고 `cpu_use_pct`만 있다
- **WHEN** 맵을 그린다
- **THEN** 그 노드의 윗면은 빗금이고 부하 값을 보이지 않는다

#### Scenario: 배치 요약을 볼 권한이 없다

- **GIVEN** 루트 `cluster.read` 없이 노드 일부만 볼 수 있는 사용자다
- **WHEN** 맵을 연다
- **THEN** 맵은 `GET /placement`를 묻지 않고, 노드는 "부하 모름"이다

### Requirement: 부하 층을 끄면 윗면은 메모리 할당률이다

맵은 부하 층을 끄면 대기 상태가 아닌 온라인 노드에서 켜 둔 VM의 메모리 할당률을 정수로 반올림해 70%·90% 문턱에 맞춰 윗면을 칠하고, 그 비율을 모르면 중립 색을 써야 한다(SHALL).

#### Scenario: 부하 층을 끈다

- **GIVEN** 메모리를 94%와 25% 할당한 노드, 할당을 모르는 노드가 있다
- **WHEN** 부하 층을 끈다
- **THEN** 윗면은 차례로 위험색, 조용한 색, 중립 색이다
- **AND** 옆면의 채움은 비고, 자세히 단계의 CPU·메모리 글은 남는다

#### Scenario: 실측 표본이 없고 할당량만 있다

- **GIVEN** 총 메모리는 양수이고 `age_secs`가 없으며 메모리 할당률은 각각 69.6%, 89.6%, 100.4%다
- **WHEN** 부하 층을 끈다
- **THEN** 70%, 90%, 100%로 판정해 경고색, 위험색, 위험색이 되고 100%에는 초과 할당 꼬리표와 띠가 없다

### Requirement: VM 타일은 상태를 색과 모양으로 가른다

맵은 VM 타일을 켜짐·꺼짐·바뀌는 중·실패·옮기는 중으로 달리 그리고, 오프라인 노드의 타일은 마지막으로 알려진 자리라는 빗금으로 그려야 한다(SHALL).

#### Scenario: 실패한 VM

- **WHEN** 이름순 20칸 중 5~8번째가 실패, 나머지가 켜짐인 노드를 타일 단계로 그린다
- **THEN** 실패한 네 타일은 위험색이고 드러난 윗면에 ×가 있다
- **AND** 대신 1~4번째만 실패라면 17~20번째가 그 윗면을 덮어 ×는 없다

#### Scenario: 오프라인 노드의 VM

- **GIVEN** 노드가 오프라인이고 그 위 VM의 상태가 켜짐으로 남아 있다
- **WHEN** 맵을 그린다
- **THEN** 타일은 빗금이고 화면 읽기 이름에 "노드 오프라인, 마지막으로 알려진 자리"가 붙는다

#### Scenario: 이동 중인 VM의 상태

- **WHEN** 켜진 VM의 원본과 다른 유효한 목적지를 가리키는 이동 정보가 들어온다
- **THEN** 타일은 켜짐보다 옮기는 중 표시가 우선이고 요약 막대에서는 바뀌는 중에 합산된다

### Requirement: 확대 단계의 칸 수는 화면과 겹치는 노드 단위로 센다

맵은 확대 단계를 고를 때 화면과 일부라도 겹치는 노드의 칸을 모두 더하고 상태별 수로 묶어 그리는 노드는 제외해야 한다(SHALL).

#### Scenario: 모서리만 걸친 노드

- **WHEN** 1×1인 보기 영역이 두 칸을 가진 한 노드의 모서리에만 닿는다
- **THEN** 확대 단계의 기준은 두 칸이다

#### Scenario: 자원 수와 칸 수가 다르다

- **WHEN** 화면 안에 켜진 VM 3대, 접힌 꺼진 VM 70대, 숨긴 VM 7대, 옮겨 오는 VM 1대가 있는 노드의 격자와 묶음으로 표시한 다른 노드가 있다
- **THEN** 일반 3칸에 접기 띠, 숨김 "+7", 점선 타일을 한 칸씩 더해 요약과 자세히의 문턱을 모두 6칸으로 판단한다

### Requirement: 확대에 따라 요약·타일·자세히를 고른다

맵은 화면 안 칸이 3,000개를 넘으면 항상 요약을 쓰고 그 이하는 첫 그림에서 기본 타일 한 변이 6px 미만이면 요약, 18px 이상이면서 300칸 미만이면 자세히, 나머지는 타일을 쓰며 이후에는 이 세 문턱에 15% 여유를 두어야 한다(SHALL).

#### Scenario: 요약 단계

- **WHEN** 노드 100대에 VM 5,000대인 클러스터를 화면에 맞춰 연다
- **THEN** 노드마다 VM 타일 대신 켜짐·바뀌는 중·실패·꺼짐의 비율로 나눈 막대를 그린다

#### Scenario: 자세히 단계

- **GIVEN** 타일 단계이고 화면 안 타일이 250개다
- **WHEN** 타일이 20.8px이 되도록 확대한다
- **THEN** 윗면이 드러난 보통 타일에 VM 이름의 앞 8자(`slice(0, 8)`)가 보이고, 배치 규칙을 어긴 VM에는 경고 삼각형이 붙는다
- **AND** 윗면이 덮이면 둘 다 없다. "+N"과 꺼짐 띠의 글은 드러난 칸에 타일 단계부터 보인다

#### Scenario: 문턱에서 흔들리지 않는다

- **GIVEN** 화면 안에 250칸이 있고 요약 단계다
- **WHEN** 기본 타일 한 변이 6.5px, 6.9px, 19px, 20.8px이 되도록 차례로 확대한다
- **THEN** 단계는 요약, 타일, 타일, 자세히 순이다
- **AND** 자세히에서 15.3px 이상이고 345칸 이하면 유지한다. 16px에서 346칸이 되면 타일로 돌아간다

#### Scenario: 한 단계를 건너뛴다

- **WHEN** 요약에서 20.7px 이상으로 바로 확대하고 화면 안에 254칸만 남는다
- **THEN** 자세히로 바뀐다. 같은 확대에서 255칸이 남았다면 타일이다
- **AND** 자세히에서 5.1px 미만으로 축소하거나 칸 수가 3,001개가 되면 곧바로 요약으로 바뀐다

#### Scenario: 노드 이름 아래의 글

- **GIVEN** VM이 3대이고 CPU 72%, 메모리 38%인 노드가 있다
- **WHEN** 그 노드를 타일 단계로 본다
- **THEN** 이름 아래에 "VM 3개"가 있다
- **AND** 자세히 단계에서는 "VM 3개 · CPU 72% · 메모리 38%"이고, 요약 단계에는 이 글이 없다

#### Scenario: 드문 실패도 막대에 보인다

- **WHEN** VM 1,000대 가운데 하나만 실패한 노드를 요약 단계로 그린다
- **THEN** 막대에 실패의 조각이 있다. 조각마다 최소 너비가 있어 비율이 작아도 사라지지 않는다

### Requirement: 칸이 작은 붐비는 노드는 상태별 수로 묶는다

맵은 요약이 아닌 단계에서 촘촘한 격자의 칸이 화면에서 6px보다 작은 노드를 타일 대신 상태 막대와 상태별 VM 수로 묶되, 한 번 정해진 뒤에는 그 문턱에 15%의 여유를
두고, 키보드 초점이 그 노드의 VM에 들어가 있는 동안은 펼쳐야 한다(SHALL).

#### Scenario: 붐비는 노드 여럿

- **GIVEN** VM이 150대씩인 노드 30대를 타일 단계로 보는데 칸이 6px보다 작다
- **WHEN** 맵을 그린다
- **THEN** 노드마다 "▶75 ↻25 ✕25 ■25"처럼 상태별 수가 보인다
- **AND** 한 노드의 VM으로 키보드 초점을 옮기면 그 노드만 격자가 되고, 나오면 다시 묶인다

#### Scenario: 더 확대한다

- **GIVEN** 칸이 작아 묶인 노드가 있다
- **WHEN** 칸이 6.5px이 되도록 확대하고, 이어 7px이 되도록 확대한다
- **THEN** 6.5px에서는 묶인 채이고, 문턱을 15% 넘긴 6.9px부터 묶음이 풀려 VM마다 칸이 보인다
- **AND** 다시 축소하면 5.1px 밑에서 묶인다

#### Scenario: 촘촘한 칸의 이름

- **GIVEN** 자세히 단계이고, 촘촘한 격자의 칸이 이름 없이 보인다
- **WHEN** 그 칸이 20.7px 이상이 되도록 확대한다
- **THEN** 화면 안에 있는 노드의 칸에만 VM 이름이 보인다

#### Scenario: 배치 안 됨 판의 작은 칸

- **WHEN** 배치 안 됨 판의 칸이 기본 크기보다 작아진다
- **THEN** 일반 노드와 달리 상태별 수로 묶지 않으며 자세히 단계에서도 그 칸에 VM 이름을 표시하지 않는다

### Requirement: 노드의 상태와 장애 꼬리표는 층과 상관없이 붙는다

맵은 오프라인·얼림·유지보수·비우는 중·리더·경보 수·정수로 반올림한 메모리 할당률의 100% 초과·하드웨어 이상·강제 차단 장치 확인 실패·로컬 풀 준비 안 됨을 켠 층과 상관없이 노드 이름 아래 꼬리표로 보여야 한다(SHALL).

#### Scenario: 층을 모두 끈다

- **GIVEN** 하드웨어가 위험인 노드, 강제 차단 확인이 실패한 노드, 로컬 풀이 준비 안 된 노드가 있다
- **WHEN** 층을 모두 끈다
- **THEN** 세 노드에 저마다 하드웨어 위험, "강제 차단 장치 확인 실패", "풀 준비 안 됨" 꼬리표가 있다

#### Scenario: 유지보수로 비우는 노드

- **GIVEN** 유지보수 중인 노드에서 VM이 옮겨 나가고 있다
- **WHEN** 맵을 그린다
- **THEN** 유지보수 꼬리표와 옮기는 수, 켜 둔 VM 수를 적은 "비우는 중" 꼬리표가 함께 있다
- **AND** 켜 둔 수는 템플릿을 빼고 이 노드에 고정된 `spec.power=running` VM 수다
- **AND** 블록 윗면의 앞쪽에 줄무늬 띠가 있다

#### Scenario: 메모리를 넘게 할당했다

- **WHEN** 켜 둔 VM에 메모리를 112% 할당한 노드를 그린다
- **THEN** "실행 중 메모리 112%" 꼬리표와 왼쪽 면 위의 빨간 띠가 있다
- **AND** 할당이 꼭 100%인 노드에는 둘 다 없다

#### Scenario: 얼림과 하드웨어 경고

- **WHEN** `shutdown.action=freeze`인 온라인 노드와 오프라인 노드를 그린다
- **THEN** 오프라인 노드에만 얼림 꼬리표가 붙는다
- **AND** 하드웨어 상태가 `warning`이면 경고 꼬리표가, `critical`이면 위험색 꼬리표가 붙는다

#### Scenario: 그림이 글을 가리지 않는다

- **WHEN** 앞뒤로 놓인 노드에 VM 타일이 쌓여 있다
- **THEN** 노드 이름과 꼬리표, 판 이름은 모든 블록과 타일보다 앞에 보인다

#### Scenario: 하드웨어를 모른다

- **WHEN** 하드웨어 상태가 `unknown`인 노드를 그린다
- **THEN** 하드웨어 꼬리표는 없다

### Requirement: 노드의 경보 꼬리표는 울리는 경보만 센다

맵은 읽은 경보 가운데 그 노드와 그 노드 위의 자원에 걸린 울리는(`firing`) 것만 세고, 가장 높은 심각도의 색을 써야 한다(SHALL).

#### Scenario: 여러 대상의 경보

- **GIVEN** `n10`에 경고 경보가, `n10`의 VM에 위험 경보가, `n10`의 풀에 정보 경보가 울리고 `n2`의 경보는 아직 `pending`이다
- **WHEN** 맵을 그린다
- **THEN** `n10`의 꼬리표는 위험색 "⚠ 3"이고 `n2`에는 경보 꼬리표가 없다

#### Scenario: 경보가 가리키는 노드

- **WHEN** 노드 경보의 `subject.id`가 알려진 `n1`을, `subject.node`가 `n2`의 이름을 가리킨다
- **THEN** `n1`에 센다. 노드 ID로 찾지 못하면 이름이 맞는 `n2`에 세고 둘 다 없으면 제외한다

### Requirement: 판 하나만 보거나 꺼진 VM을 감춘다

맵은 고른 판의 노드와 그 위 VM만 남기거나 꺼진 VM을 빼고 자리를 다시 셈하며, 노드가 200대를 넘는데 판을 고르지 않았으면 판 하나만 보기를 권해야 한다(SHALL).

#### Scenario: 판 하나

- **GIVEN** 영역 `a`와 `b`에 노드가 있다
- **WHEN** "보일 판"에서 `a`를 고른다
- **THEN** `a`의 노드와 그 위 VM, `a` 안에서 오가는 화살표만 그린다. 다른 판과 "배치 안 됨" 판은 없다

#### Scenario: 보일 판을 고르는 칸

- **GIVEN** "보일 판"에서 영역 `a`를 골랐다
- **WHEN** 묶기를 랙으로 바꾼다
- **THEN** 보일 판은 모든 판으로 돌아간다
- **AND** 묶은 판이 하나뿐이면 "보일 판" 칸이 없다

#### Scenario: 꺼진 VM을 감춘다

- **GIVEN** 한 노드에 켜진 VM 셋과 꺼진 VM 둘이 있고, 자리가 없는 꺼진 VM이 하나 있다
- **WHEN** "꺼진 VM 감추기"를 켠다
- **THEN** 그 노드의 타일은 셋이고 "배치 안 됨" 판이 없다

#### Scenario: 큰 클러스터

- **WHEN** 영역이 둘 이상이고 노드가 201대인 맵을 모든 판으로 연다
- **THEN** "노드가 많습니다: 판 하나만 보면 읽기 쉽습니다."가 보인다
- **AND** 판을 하나 고르면 안내가 사라지고 "배치 안 됨"은 판 선택지 수에 들지 않는다

### Requirement: 문제만 보기보다 가리킴과 선택을 우선한다

맵은 그림에서 "문제만"을 켜고 별도의 강조 대상이 없으면 오프라인·유지보수·경보·하드웨어 이상·강제 차단 확인 실패·준비 안 된 로컬 풀·진행 중인 HA 복구나 HA 검사 실패·90% 이상 부하·
실패한 VM·사용 가능한 물리 자료의 링크 장애가 있는 노드의 블록과 글만 진하게 두고, 나머지 노드의 블록과 글을 흐리게 해야 한다(SHALL).

#### Scenario: 장애 셋과 멀쩡한 노드

- **GIVEN** 하드웨어 위험, 강제 차단 확인 실패, 풀 준비 안 됨인 노드 셋과 멀쩡한 노드 하나가 있다
- **WHEN** "문제만"을 켠다
- **THEN** 앞의 셋은 진하고, 멀쩡한 노드의 블록과 이름은 흐리다. 흐린 노드도 그 자리에 남는다

#### Scenario: 실패한 VM이 있는 노드

- **WHEN** 실패한 VM만 있고 꼬리표가 없는 노드를 "문제만"으로 본다
- **THEN** 그 노드는 진하다

#### Scenario: 문제와 별도로 노드를 가리킨다

- **GIVEN** "문제만"을 켜서 문제 없는 노드가 불투명도 0.3으로 흐려져 있다
- **WHEN** 한 노드를 가리키거나 초점을 주거나 고른다
- **THEN** 강조 대상과 연결 노드가 진해지고 관계없는 문제 노드는 불투명도 0.35, 관계없는 정상 노드는 0.3이다

#### Scenario: 층을 꺼도 남는 문제 표시

- **GIVEN** 홈에서 읽은 물리 관계에 링크 장애가 있고 물리 조회가 403·409 상태가 아니다
- **WHEN** 가리킴이나 선택 없이 네트워크와 부하 층을 끄고 "문제만"을 켠다
- **THEN** 링크 장애와 실측 부하 90%는 각각 문제로 센다. 할당률 100% 초과만으로는 세지 않는다

### Requirement: 보기와 거르기는 사용자마다 기억한다

맵은 그림과 목록 가운데 고른 것, 묶기, 켠 층, 거르기를 브라우저에 사용자마다 기억해 다음에 열 때 쓰되, 포트 초점 요청으로 그림을 열 때에는 저장한 보기를 바꾸지 않고 기억한 레이블이나 판이 없어졌으면 기본으로 되돌려야 한다(SHALL).

#### Scenario: 다시 연다

- **GIVEN** 목록 보기, 부하와 스토리지 층, 묶지 않음을 골랐다
- **WHEN** 맵을 닫고 초점 요청 없이 다시 연다
- **THEN** 같은 보기로 열린다. 기억은 `clusterMap.mode`의 `list`, `clusterMap.layers`의 `load,storage`, `clusterMap.group`의 `none`이다

#### Scenario: 목록을 기억한 상태에서 포트를 가리킨다

- **GIVEN** 사용자가 기억한 `clusterMap.mode`는 `list`다
- **WHEN** 맵이 `focus=port:n1/eno1` 요청을 처리한다
- **THEN** 그림 보기가 열리고 `clusterMap.mode`는 `list`로 남는다

#### Scenario: 홈의 층은 따로 기억한다

- **WHEN** 홈의 맵에서 층을 바꾼다
- **THEN** `clusterMap.homeLayers`만 바뀌고 큰 맵의 층은 그대로다. 보기·묶기·거르기를 적는 열쇠는 두 맵이 같다

#### Scenario: 없어진 레이블과 판

- **GIVEN** 묶기로 레이블 `gone`을, 보일 판으로 없는 판을 기억하고 있다
- **WHEN** 맵을 연다
- **THEN** 묶기는 영역, 보일 판은 모든 판이고 기억도 그렇게 고쳐진다

#### Scenario: 읽을 수 없는 기억

- **GIVEN** `clusterMap.group`이 모르는 글이고 `clusterMap.filter`가 깨진 JSON이며, `clusterMap.layers`는 빈 글이다
- **WHEN** 큰 맵을 연다
- **THEN** 영역으로 묶고 아무것도 거르지 않으며, 층은 모두 꺼져 있다(빈 글은 층을 모두 끈 기억이다)

#### Scenario: 예전 기억과 잘못된 값

- **GIVEN** 이전 공용 열쇠만 있고 보기 값은 `other`, 층은 `storage,unknown,load`, 거르기는 `{"slab":3,"problems":"true","hideStopped":true}`다
- **WHEN** 사용자 설정을 읽는다
- **THEN** 공용 값을 사용자 열쇠로 옮겨 공용 열쇠를 지우고 그림 보기, 부하·스토리지 순서, 꺼진 VM 감추기만 적용한다
- **AND** 저장할 수 없어도 지금 화면에서 바꾼 선택은 유지된다

#### Scenario: 다른 기기에서 설정을 지웠다

- **GIVEN** 한 번 동기화한 `clusterMap.layers`가 있고 보내지 않은 수정은 없다
- **WHEN** 다음 로그인에서 서버가 돌려준 설정에 그 열쇠가 없다
- **THEN** 이전 값을 지워 맵의 기본 층으로 돌아간다

### Requirement: 휴대폰에서는 도구를 보기 설정 하나로 접는다

맵은 폭 767 CSS px 이하의 화면과 홈에서 묶기·보일 판·층·거르기를 "보기 설정" 단추가 여는 아래 서랍으로 접어야 한다(SHALL).

#### Scenario: 휴대폰

- **WHEN** 휴대폰 폭에서 큰 맵을 연다
- **THEN** 묶기 칸이 보이지 않고 "보기 설정"을 누르면 묶기와 층의 체크 상자가 서랍에 나온다
- **AND** 767.5 CSS px에서는 큰 맵의 도구를 펼치고 홈 맵에서는 계속 접는다

### Requirement: 동작 줄이기를 켠 사용자에게는 움직이지 않는다

맵은 운영체제가 동작 줄이기를 요청하면 화살표의 흐름과 맥박을 멈추고 진행률 글은 남겨야 한다(SHALL).

#### Scenario: 마이그레이션 중

- **GIVEN** `prefers-reduced-motion: reduce`이고 `mig`가 62% 옮겨졌다
- **WHEN** 맵을 그린다
- **THEN** 그림에 움직임 키프레임이 없고 "mig → n2 · 62%"는 보인다

### Requirement: 범례는 접혀 있고 켠 층의 뜻만 보인다

맵은 그림 아래에 마우스 안내를 항상 표시하고 범례는 접어 두며, 범례를 펼치면 타일·꼬리표와 켠 층의 뜻에 이어 키보드 안내를 따로 펼칠 수 있게 해야 한다(SHALL).

#### Scenario: 부하 층을 끈다

- **GIVEN** 범례를 펼쳤다
- **WHEN** 부하 층을 끈다
- **THEN** 부하 문턱 대신 윗면이 메모리 할당률이라는 줄이 보인다

#### Scenario: 키보드 안내만 따로 펼친다

- **WHEN** 큰 맵에서 "범례·조작 안내"를 누른다
- **THEN** 범례와 "키보드로 조작"이 나타난다. 이를 한 번 더 펼치면 Tab으로 노드를 선택하고 화살표로 옮기며 `]`로 VM에 들어가는 방법이 보인다
- **AND** 범례를 다시 접어도 그림의 `aria-describedby`는 화면 읽기용 키 안내를 가리키고 마우스 안내는 남는다

#### Scenario: 홈의 짧은 읽는 법

- **WHEN** 홈의 맵을 연다
- **THEN** 범례는 접혀 있고, 블록과 타일, 부하 세 문턱, 유지보수, 오프라인을 적은 짧은 읽는 법 일곱 줄이 늘 보인다

### Requirement: 두 테마에서 맵의 기본색과 꼬리표의 대비를 확보한다

맵은 밝은 테마와 어두운 테마 모두에서 명암을 입히기 전 켜짐·꺼짐·바뀌는 중·실패·"+N" 타일과 옮기는 타일의 테두리, 경고 이상의 블록, 마이그레이션·추천 화살표의 색을 카드와 화면
바탕에 대해 3:1 이상으로, 꼬리표의 글을 꼬리표 바탕과 4.5:1 이상으로 두어야 한다(SHALL).

#### Scenario: 리더 꼬리표

- **WHEN** 밝은 테마에서 리더 노드를 그린다
- **THEN** 리더 꼬리표는 꽉 찬 브랜드 색이고 판·배치 안 됨 판·카드·화면 바탕 어디에서도 3:1 이상이다

#### Scenario: 두 테마의 꼬리표와 타일 색

- **WHEN** 두 테마에서 꼬리표 여섯 종류와 타일의 기본색을 비교한다
- **THEN** 꼬리표 테두리는 판·배치 안 됨 판·카드·화면 바탕에 대해 3:1 이상이다
- **AND** 켜짐과 "+N"은 각각 꺼짐과 대비가 1.1:1을 넘는다

### Requirement: 클러스터가 커도 그림의 원소 수를 묶는다

맵은 타일 경로를 합쳐 영역 10개와 영역당 랙 2개에 노드 100대와 VM 5,000대를 고르게 나눈 기준 자료를 부하 층만 켠 요약 단계에서 SVG 원소 1,500개 미만으로 그려야 한다(SHALL).

#### Scenario: 100대 × 50대

- **GIVEN** `bigCluster(100, 50, 10)`의 네 가지 VM 상태와 꼬리표 없는 노드를 쓴다
- **WHEN** 부하 층만 켜고 노드 100대에 VM이 50대씩인 클러스터를 연다
- **THEN** 노드 단추는 100개이고 SVG 원소는 1,500개보다 적다
- **AND** 층을 모두 켜면 4,000개보다 적고, 포트와 레일까지 그리면 4,500개보다 적다

#### Scenario: 확대 단계별 경로 수 예산

- **WHEN** 성능 시험의 노드별 VM 분포와 단계로 그릴 SVG 원소 수를 계산한다
- **THEN** 100대 × 50대의 타일은 3,000개 미만, 20대 × 20대의 자세히는 2,500개 미만이다
- **AND** 30대 × 150대의 묶음·격자·자세히는 각각 800개·1,500개·2,500개 미만이다

#### Scenario: 가리키고 끌기

- **WHEN** 노드 여럿을 가리키고 키보드로 옮기고 같은 확대 단계를 유지하며 그림을 끈다
- **THEN** 노드 블록은 다시 그리지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 큰 맵은 홈 위의 서랍이고 주소에 남는다 | `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/clusterMap/MapDrawer.tsx::MapDrawer` `web/src/components/ui/sheet.tsx::SheetContent` `web/src/components/ui/sizes.ts::SHEET_SIZE` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/dashboard/NodesOverview.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 홈 맵은 누른 원소를 홈에 알리고 쪽의 스크롤을 유지한다 | `web/src/dashboard/HomeMap.tsx::HomeMap` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/selection.ts::selectionOf` `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/dashboard/NodesOverview.tsx::NodesOverview` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 맵은 목록과 요약의 연속 변경을 1초 단위로 모은다 | `web/src/clusterMap/data.ts::useClusterMapData` `web/src/clusterMap/data.ts::useCoalesced` `web/src/clusterMap/data.ts::migrationProgress` `web/src/api/live.ts::useCluster` `web/src/alerts/alerts.ts::useAlerts` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | — | 코드 |
| 노드와 VM 목록만 있으면 그린다 | `web/src/clusterMap/data.ts::useClusterMapData` `web/src/clusterMap/InfraMap.tsx::Body` `web/src/api/live.ts::useCluster` `web/src/alerts/alerts.ts::useAlerts` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 노드 목록과 배치 요약의 읽기 권한을 따로 판단한다 | `web/src/auth/permissions.ts::Permissions` `web/src/api/live.ts::useList` `web/src/clusterMap/data.ts::useClusterMapData` | — | 코드 |
| 노드는 묶기마다 판으로 나뉜다 | `web/src/clusterMap/layout.ts::buckets` `web/src/clusterMap/layout.ts::gridRows` `web/src/clusterMap/layout.ts::layoutCluster` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/model.ts::labelKeys` | `web/src/clusterMap/layout.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 같은 자료는 같은 그림이고 상태가 바뀌어도 자리는 그대로다 | `web/src/clusterMap/model.ts::byName` `web/src/clusterMap/layout.ts::layoutCluster` `web/src/clusterMap/layout.ts::nodePlan` `web/src/clusterMap/layout.ts::planCells` | `web/src/clusterMap/layout.test.ts` `web/src/clusterMap/model.test.ts` | 시험 |
| VM은 도는 노드 위에, 자리가 없으면 배치 안 됨 판에 둔다 | `web/src/clusterMap/model.ts::placeOf` `web/src/clusterMap/layout.ts::layoutCluster` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/layout.test.ts` | 시험 |
| 위트니스는 기둥으로, 템플릿은 수로만 보인다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/layout.ts::layoutCluster` | `web/src/clusterMap/layout.test.ts` `web/src/clusterMap/model.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 숨김 칸까지 64칸을 넘는 노드는 한 층의 촘촘한 격자다 | `web/src/clusterMap/layout.ts::nodePlan` `web/src/clusterMap/layout.ts::denseGrid` `web/src/clusterMap/layout.ts::planCells` | `web/src/clusterMap/layout.test.ts` | 시험 |
| 붐비는 노드의 꺼진 VM은 띠 하나로 접는다 | `web/src/clusterMap/layout.ts::nodePlan` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/selection.ts::foldedOwner` | `web/src/clusterMap/layout.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 볼 수 없는 VM은 노드마다 수로만 보인다 | `web/src/clusterMap/data.ts::useClusterMapData` `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/labels.ts::nodeText` `web/src/clusterMap/MapScene.tsx::CellMarks` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/labels.test.ts` | 시험 |
| 옮겨 오는 VM은 받을 노드에 점선 타일로 미리 보인다 | `web/src/clusterMap/layout.ts::planCells` `web/src/clusterMap/layout.ts::tileTone` `web/src/clusterMap/colors.ts::TILE_COLOR` `web/src/clusterMap/MapScene.tsx::Piece` `web/src/clusterMap/colors.ts::TILE_STROKE` | — | 코드 |
| 블록 윗면은 CPU와 메모리 가운데 높은 부하의 색이다 | `web/src/clusterMap/model.ts::heatTone` `web/src/clusterMap/MapScene.tsx::NodeShape` `web/src/clusterMap/MapScene.tsx::Gauge` `web/src/clusterMap/MapScene.tsx::SummaryGauges` | `web/src/clusterMap/model.test.ts` | 시험 |
| 모르는 부하는 값처럼 보이지 않는다 | `web/src/clusterMap/data.ts::useClusterMapData` `web/src/clusterMap/model.ts::toModel` `web/src/auth/permissions.ts::Permissions` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 부하 층을 끄면 윗면은 메모리 할당률이다 | `web/src/clusterMap/MapScene.tsx::NodeShape` `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/layout.ts::nodeTags` | `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| VM 타일은 상태를 색과 모양으로 가른다 | `web/src/clusterMap/layout.ts::tileTone` `web/src/clusterMap/paths.ts::tilePieces` `web/src/clusterMap/MapScene.tsx::Piece` `web/src/clusterMap/layout.ts::counts` `web/src/clusterMap/paths.ts::coveredTop` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/layout.test.ts` | 시험 |
| 확대 단계의 칸 수는 화면과 겹치는 노드 단위로 센다 | `web/src/clusterMap/lod.ts::tilesInView` `web/src/clusterMap/MapScene.tsx::MapScene` | `web/src/clusterMap/lod.test.ts` | 시험 |
| 확대에 따라 요약·타일·자세히를 고른다 | `web/src/clusterMap/lod.ts::lodFor` `web/src/clusterMap/lod.ts::tilesInView` `web/src/clusterMap/layout.ts::bars` `web/src/clusterMap/paths.ts::cellText` `web/src/clusterMap/MapScene.tsx::nodeLabel` `web/src/clusterMap/MapScene.tsx::CellMarks` `web/src/clusterMap/MapScene.tsx::CellText` | `web/src/clusterMap/lod.test.ts` `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 칸이 작은 붐비는 노드는 상태별 수로 묶는다 | `web/src/clusterMap/lod.ts::denseLod` `web/src/clusterMap/lod.ts::denseLevels` `web/src/clusterMap/lod.ts::denseView` `web/src/clusterMap/MapScene.tsx::CellMarks` `web/src/clusterMap/lod.ts::isDense` `web/src/clusterMap/paths.ts::cellText` | `web/src/clusterMap/lod.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 노드의 상태와 장애 꼬리표는 층과 상관없이 붙는다 | `web/src/clusterMap/layout.ts::nodeTags` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::NodeShape` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/MapScene.tsx::tagLabel` | `web/src/clusterMap/layout.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 노드의 경보 꼬리표는 울리는 경보만 센다 | `web/src/clusterMap/model.ts::toModel` | `web/src/clusterMap/model.test.ts` | 시험 |
| 판 하나만 보거나 꺼진 VM을 감춘다 | `web/src/clusterMap/InfraMap.tsx::filterModel` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | — | 코드 |
| 문제만 보기보다 가리킴과 선택을 우선한다 | `web/src/clusterMap/MapScene.tsx::problem` `web/src/clusterMap/MapScene.tsx::glowStyle` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/physical/api.ts::usePhysicalTopology` `web/src/dashboard/NodesOverview.tsx::NodesOverview` | — | 코드 |
| 보기와 거르기는 사용자마다 기억한다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/InfraMap.tsx::parseGroup` `web/src/clusterMap/InfraMap.tsx::parseFilter` `web/src/clusterMap/InfraMap.tsx::parseLayers` `web/src/lib/prefs.ts::readUserPref` `web/src/lib/prefs.ts::storePref` `web/src/lib/prefsSync.ts::merge` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/lib/prefsSync.test.ts` | 시험 |
| 휴대폰에서는 도구를 보기 설정 하나로 접는다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/components/data-table/DataTable.tsx::useIsPhone` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 동작 줄이기를 켠 사용자에게는 움직이지 않는다 | `web/src/clusterMap/MapScene.tsx::motionStyle` `web/src/clusterMap/MapScene.tsx::useReducedMotion` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/e2e/vm.spec.ts` | 시험 |
| 범례는 접혀 있고 켠 층의 뜻만 보인다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/i18n/ko.json` `web/src/clusterMap/Legend.tsx::Legend` `web/src/clusterMap/InfraMap.tsx::QuickLegend` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 두 테마에서 맵의 기본색과 꼬리표의 대비를 확보한다 | `web/src/clusterMap/colors.ts::TILE_COLOR` `web/src/clusterMap/colors.ts::tagFill` `web/src/clusterMap/colors.ts::tagStroke` `web/src/clusterMap/MapScene.tsx::Piece` `web/src/components/iso/iso.ts::shade` `web/src/clusterMap/colors.ts::tagText` | `web/src/clusterMap/colors.test.ts` | 시험 |
| 클러스터가 커도 그림의 원소 수를 묶는다 | `web/src/clusterMap/paths.ts::scenePaths` `web/src/clusterMap/paths.ts::elementCount` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/test/clusterMap.ts::bigCluster` `web/src/clusterMap/MapScene.tsx::NodeShape` | `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapScene.perf.test.tsx` | 시험 |

## 확인 메모

- `docs/guide/web-ui.md`의 인프라 지도 절은 상시 안내와 펼치는 키 설명을 구분한다. 같은 문서 키보드 절의 “그림 아래 한 줄” 설명은 이 구분을 반영하지 않는다.

[차이 대장](../../README.md#6-차이-대장) · `D-1365`~`D-1377` · `Q-1916`~`Q-1922`

- **계보**:
  - `935c6bdd`에서 홈과 큰 맵에 마우스 안내를 추가하고 키보드 안내는 범례 안에서 한 번 더 펼치게 했다. `docs/guide/web-ui.md`의 ‘인프라 지도’와 대조했다.
  - 계획 70(설계 `docs/superpowers/specs/2026-11-24-cluster-view-design.md`)이 판·블록·타일·부하 색·세 단계·기억을, 계획 75가 홈의 맵과 `homeLayers`를,
    계획 77-8이 촘촘한 격자와 꺼진 VM 띠, 접힌 범례를, 계획 80이 화면 대신 홈의 서랍(`/?map=1`)을 정했다.
  - 번호 없는 계획 `docs/superpowers/plans/2026-12-04-infra-map-upgrade.md`가 층과 상관없는 장애 꼬리표, 노드마다의 묶음, 부하 층을 껐을 때의
    할당률 색을 더했다.
  - 계획 93의 대기 노드 표시, 계획 101의 노드 조회 위임과 계획 161의 사용자 설정 동기화가 맵에서 요청하는 목록과 복원하는 보기에 영향을 준다.
  - 맵의 문구는 맵을 처음 열 때 영어와 한국어를 함께 받는다(`web/src/clusterMap/strings.ts::loadMapStrings`). 규칙으로 쓰지 않았다.
- **문서와 코드의 차이**(모두 `docs/guide/web-ui.md` 클러스터 지도 화면):
  - 부하 층을 끄면 블록이 중립 색이다 — 메모리 할당률의 색이고 모를 때만 중립이다. `web/src/clusterMap/MapScene.tsx::NodeShape`
  - 자세히 보기 표에서 막대의 높이가 수이고, VM이 3,000개를 넘으면 요약이다 — 너비가 비율이고, 화면과 겹치는 노드 전체의 칸 수에서 묶음 노드를 빼고 잰다.
    `web/src/clusterMap/layout.ts::bars`, `web/src/clusterMap/lod.ts::tilesInView`, `web/src/clusterMap/MapScene.tsx::MapScene`
  - "문제만"은 오프라인·유지보수·부하 90%·경보·실패 VM이다 — 하드웨어·강제 차단·풀·실시간 작업·링크 장애도 든다. `web/src/clusterMap/MapScene.tsx::problem`
  - 초과 할당 꼬리표는 "할당 112%"다 — "실행 중 메모리 112%"다. `web/src/clusterMap/MapScene.tsx::tagLabel`
  - `GET /cluster`를 30초마다 읽는다 — 10초마다다. `web/src/api/live.ts::useCluster`
  - 서랍 폭은 `min(1200px, 92vw)`다 — `sm` 미만에서는 화면 전체, 그 이상에서는 최대 `min(92vw, 100rem)`이다. 높이 차이는 `infra-map-controls`의 `D-1394`에 있다.
    `web/src/components/ui/sizes.ts::SHEET_SIZE`, `web/src/components/ui/sheet.tsx::SheetContent`
  - 기억 열쇠는 `mode`·`group`·`layers`·`filter`다 — 홈에서만 쓰는 층 열쇠 `homeLayers`도 있다. `web/src/clusterMap/InfraMap.tsx::InfraMapBody`
  - 상태가 바뀌면 색만 바뀐다 — 붐비는 노드에서 꺼진 VM을 접으면 뒤의 자리도 움직인다. `web/src/clusterMap/layout.ts::nodePlan`
  - 모르는 노드의 VM은 배치 안 됨 판에 둔다 — 보이는 고정 노드가 있으면 그곳에 둔다. `web/src/clusterMap/model.ts::placeOf`
  - 옮기는 VM은 테두리만 그린다 — 원본은 옅게 채우고 목적지의 점선만 채움이 없다. `web/src/clusterMap/colors.ts::TILE_COLOR`, `web/src/clusterMap/MapScene.tsx::Piece`
  - 숨김 타일의 글은 "+N 볼 수 없음"이다 — 그림은 "+N"이고 읽기 이름으로 구별한다. `web/src/clusterMap/MapScene.tsx::CellMarks`, `web/src/clusterMap/labels.ts::nodeText`
  - 자세히 단계의 CPU·메모리는 윗면에 있다 — 노드 이름 아래 둘째 줄에 붙인다. `web/src/clusterMap/MapScene.tsx::nodeLabel`
  - 200대를 넘으면 판 하나만 보기를 권한다 — 판을 고르지 않았을 때만 권하고 미배치 판은 선택지에서 뺀다. `web/src/clusterMap/InfraMap.tsx::InfraMapBody`
- **시험이 없는 시나리오**(저장소의 시험에서 개별 조건을 직접 확인하지 않는 경우):
  - 화면 시험은 홈과 큰 맵의 마우스 안내 및 큰 맵에서 키보드 설명을 펼친 결과를 확인한다. 범례를 접은 뒤의 설명 연결은 코드로 확인했고 화면 읽기 프로그램으로 듣지는 않았다.
  - 서랍·홈의 구체적인 폭과 높이, 767.5px의 도구, 재시도와 실패 후 남는 자료, 긴 랙과 위임 권한 조합은 코드로 확인했다.
  - 점선의 채움과 선 모양, 오프라인 빨간 선의 면별 차이, 덮인 경고 표식과 배치 안 됨 판의 작은 칸은 코드로 확인했다.
  - 초과·숨김 동시 표시, 64칸 포화, 6칸 합산, 확대 단계 건너뛰기, 고정·실행 위치 차이, 할당률 반올림은 임시 Vitest로 확인했다. 저장소의 회귀 시험과는 별개다.
  - 경보 ID와 이름이 다를 때, 얼림과 하드웨어 경고, 판을 고른 뒤의 안내, 강조가 겹친 불투명도, 저장 실패와 동기화 복원 조합은 코드로 확인했다.
  - 큰 맵은 홈 위의 서랍이고 주소에 남는다: "가리키는 주소로 연 서랍을 닫는다".
  - 홈 맵은 누른 원소를 홈에 알리고 쪽의 스크롤을 유지한다: "홈에서 휠을 굴리거나 세로로 쓴다".
  - 노드와 VM 목록만 있으면 그린다: "목록을 읽지 못하거나 노드가 없다".
  - 노드는 묶기마다 판으로 나뉜다: 열이 많아야 8인 것.
  - 붐비는 노드의 꺼진 VM은 띠 하나로 접는다: 띠를 누르는 것(시험은 펼친 배치를 직접 만들거나 주소의 초점으로 펼친다)과 "맵을 다시 연다".
  - 블록 윗면은 CPU와 메모리 가운데 높은 부하의 색이다: "옆면", 그리고 세 문턱을 실제 색으로 칠하는 것(시험은 문턱의 갈래만 본다).
  - 모르는 부하는 값처럼 보이지 않는다: 빗금 무늬(시험은 "부하 모름" 글과 비운 값을 본다).
  - VM 타일은 상태를 색과 모양으로 가른다: 위험색과 빗금 무늬(시험은 상태의 갈래와 ×의 경로를 본다), 화면 읽기 이름.
  - 확대에 따라 요약·타일·자세히를 고른다: 막대의 너비가 비율인 것, 이름 앞 8자, 경고 삼각형의 모양.
  - 보기와 거르기는 사용자마다 기억한다: "홈의 층은 따로 기억한다".
- **시험이 일부만 보는 것**: 근거가 `코드`인 "맵은 목록과 요약의 연속 변경을 1초 단위로 모은다"에서 `web/src/clusterMap/data.test.ts`는 상관없는 작업이
  바뀌어도 진행률 표가 같은 것만 단언한다. `web/src/clusterMap/layout.test.ts`는 점선 타일의 분류와 순서를, `web/src/clusterMap/MapScene.dom.test.tsx`는
  문제 표시 자체를 확인한다. `web/src/clusterMap/ClusterMapScene.perf.test.tsx`의 처리 시간 한도는 시험 환경에 따라 달라 화면의 응답 시간으로 보장하지 않는다.
- **실기 확인**: 위 계획과 설계에서 이 스펙의 동작을 실제 브라우저로 확인하지 못했다고 적은 줄은 검색으로 찾지 못했다. `web/e2e/vm.spec.ts`가 서랍 여닫기, 자세히
  단계의 타일 이름, 동작 줄이기, 휴대폰 폭을 실제 브라우저로 본다.
- **이 capability가 다루지 않는 것**:
  - 로그인 시 설정 병합과 서버에 변경을 보내는 규칙 — `user-preferences`
  - 스토리지·네트워크·HA·추천 층과 층의 기본값, 마이그레이션·추천·실시간 작업의 화살표, 작업 띠 — `infra-map-layers`
  - `?focus=`로 가리키기, Esc의 차례, 누르기·키보드·확대 단추, 카드·서랍·목록 보기, 화면 읽기 이름의 전체 — `infra-map-controls`
  - 홈과 큰 맵에서 마우스 안내의 항목을 고르는 기준 — `infra-map-controls`
  - 끌거나 `m`으로 옮기기 — `live-migration`, 대기 노드의 모습 — `node-standby`, 하드웨어 상태의 값 — `hardware-health`
  - 배치 요약과 추천의 셈 — `optimal-placement`, 노드별 현황의 보기 고르기와 자세히 판 — `home-nodes`, 옛 `/cluster/map`을 넘기기 — `web-shell`,
    맵을 여는 팔레트 명령 — `command-palette`
- **남은 의문**(마지막 대비 계산 외에는 코드로만 확인, 재현하지 않음):
  - 결함 의심: 일부 노드만 보이고 VM의 실행·고정 노드가 모두 보이지 않으면 그 VM이 "배치 안 됨"으로 보인다. 고정 노드가 보이면 실행 중인 곳과 무관하게 그곳에 그린다.
    볼 수 없는 VM은 따로 말하면서 볼 수 없는 노드는 말하지 않아 의심한다. `web/src/clusterMap/model.ts::placeOf`
  - 결함 의심: 노드 목록을 물을 권한이 없는 사용자(VM 하나에만 권한을 받은 사용자 등)가 `/?map=1`을 열면 불러오는 중에서 끝나지 않는다. 목록을 아예 묻지 않아
    자료도 오류도 오지 않는데 맵은 그것을 기다림으로 본다. 메뉴의 다른 화면은 권한 없음을 알리므로 의심한다. 목록을 물을 수 있으나 볼 수 있는 노드가 없으면
    "노드가 없습니다"가 나와 빈 클러스터와 구별되지 않는다. `web/src/clusterMap/InfraMap.tsx::Body`, `web/src/api/live.ts::useList`
  - 의문: "문제만"의 링크 장애는 네트워크 층을 꺼도 공유한 물리 자료가 있으면 센다. 같은 설정에서 앞서 홈이 조회했는지에 따라 강조가 달라질 수 있다.
    `web/src/dashboard/NodesOverview.tsx::NodesOverview`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapScene.tsx::problem`
  - 의문: 볼 수 없는 VM의 수를 노드마다 보이는 것은 설계 70 §5가 알고 정한 것이다. 배치 요약과 VM 목록의 시차 때문에 좁은 사용자에게 수가 잠깐 틀릴 수 있다.
    `web/src/clusterMap/model.ts::toModel`
  - 결함 의심: 영역이 있는 노드와 없는 노드 중 "영역 없음"만 고르면 남은 집합에는 영역 키가 없어 판 이름이 클러스터 이름으로 바뀐다. 선택한 이름과 그림이 다르다.
    `web/src/clusterMap/InfraMap.tsx::filterModel`, `web/src/clusterMap/layout.ts::buckets`
  - 결함 의심: 두 판 중 A만 보던 중 B가 사라지면 A를 계속 거르면서 선택 칸은 사라진다. 미배치 VM을 다시 보려면 묶기를 바꿔야 한다.
    `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/InfraMap.tsx::filterModel`
  - 결함 의심: 밝은 테마에서 타일과 블록 윗면에 흰색을 22% 섞으면 기본색 시험의 3:1에 못 미친다. 임시 Vitest로 `shade`와 대비 시험의 계산식을 적용한 결과 켜짐 타일은 카드·화면에 각각 2.66:1·2.55:1, 경고 블록은 2.61:1·2.50:1이다. 브라우저 실측은 하지 않았다.
    `web/src/clusterMap/MapScene.tsx::Piece`, `web/src/clusterMap/MapScene.tsx::NodeShape`, `web/src/components/iso/iso.ts::shade`, `web/src/test/contrast.ts::contrast`
