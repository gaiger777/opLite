# data-table

> 기준 main `369fe894` (2026-12-30) · 도메인 web · 계보 계획 8·61·77·80·85·110 · 안내서 `docs/guide/web-ui.md#목록`

## Purpose

웹의 목록 화면이 함께 쓰는 표와, 목록 위에 여는 서랍의 주소다. 운영자가 목록마다 같은 방법으로 찾고 정렬하게 하고, 그 기능을 켠 목록에서는 여러 줄을 고르고 미리 보게 한다.
값이 실시간으로 바뀌어도 읽던 줄이 움직이지 않게 한다. 목록마다의 열·동작·권한은 그 화면을 가진 스펙에 있다.

## Requirements

### Requirement: 찾기·정렬·거름은 주소에 남는다

목록에서 찾는 글, 정렬, 거름을 바꾸면, 표는 그 값을 주소의 `q`, `sort`, 거름 이름의 쿼리에 방문 기록을 늘리지 않고 쓰고 모든 조건에 맞는 줄만 보여야 한다(SHALL).

#### Scenario: 주소로 연 목록

- **GIVEN** 찾기가 이름을 보고 거름 `kind`가 있는 목록
- **WHEN** `?q=a&sort=-size`로 열고 거름 `kind`에서 `b`를 고른다
- **THEN** 이름에 `a`가 든 줄 가운데 `kind`가 `b`인 줄만 크기가 큰 것부터 보인다
- **AND** 주소는 `?q=a&sort=-size&kind=b`다

#### Scenario: 값을 지운다

- **WHEN** 찾는 글이나 거름을 비운다
- **THEN** 그 쿼리가 주소에서 빠지고 표의 것이 아닌 쿼리는 그대로 남는다

#### Scenario: 찾는 글을 견주는 법

- **WHEN** 찾기 칸에 ` WEB `을 친다
- **THEN** 앞뒤 공백과 대소문자를 무시하고 `web`이 든 줄을 찾는다

#### Scenario: 상세 화면 안의 표

- **WHEN** VM 상세의 백업 탭처럼 주소를 쓰지 않는 표를 연다
- **THEN** 찾기 칸, 거름, 정렬하는 열 머리가 없다

### Requirement: 찾기 칸은 줄이 여덟을 넘을 때 보인다

찾기를 쓰는 목록의 줄이 8개를 넘거나 찾는 글이 이미 있으면, 표는 찾기 칸을 보이고 그 화면을 떠날 때까지 남겨야 한다(SHALL).

#### Scenario: 여덟 줄과 아홉 줄

- **WHEN** 줄이 8개인 목록과 9개인 목록을 연다
- **THEN** 8개인 목록에는 찾기 칸이 없고 9개인 목록에는 있다

#### Scenario: 짧은 목록을 찾는 주소로 연다

- **GIVEN** 줄이 4개인 목록
- **WHEN** `?q=row-01`로 열고 칸의 글을 모두 지운다
- **THEN** 찾기 칸이 그대로 남아 다른 글을 이어서 칠 수 있다

#### Scenario: 기록 화면의 찾기 칸

- **WHEN** 줄이 3개인 작업, 변경 기록, 감사 로그, 보낸 알림 화면을 연다
- **THEN** 거르기 줄의 찾기 칸이 줄 수와 상관없이 있다

### Requirement: 정렬은 주소, 마지막 정렬, 기본 정렬의 차례로 정한다

목록을 그릴 때, 표는 주소의 `sort`를 먼저 쓰고 없으면 그 사용자가 이 목록에서 마지막으로 고른 정렬을, 그것도 없거나 정렬할 수 없는 열이면 목록의 기본 정렬을 써야 한다(SHALL).

#### Scenario: 고른 정렬을 기억한다

- **GIVEN** 기본 정렬이 만든 시각의 내림차순인 목록
- **WHEN** 이름 열의 머리를 누르고 나중에 `sort` 없는 주소로 다시 연다
- **THEN** 이름의 오름차순으로 보이고 그 머리의 `aria-sort`는 `ascending`이다

#### Scenario: 머리를 처음 누른다

- **GIVEN** 이름과 크기 가운데 어느 것으로도 정렬하지 않은 목록
- **WHEN** 크기처럼 값이 숫자인 열의 머리를 누른다
- **THEN** 큰 것부터 보이고, 이름처럼 값이 글인 열이면 오름차순으로 보인다

#### Scenario: 정렬을 지운다

- **GIVEN** 기본 정렬이 크기의 내림차순이고 지금은 크기의 오름차순이다
- **WHEN** 같은 머리를 한 번 더 누른다
- **THEN** 기본 정렬로 돌아가고 머리의 화살표도 내림차순을 보인다

#### Scenario: 없는 열로 저장된 정렬

- **WHEN** 저장된 정렬이 이 표에 없는 열을 가리킨다
- **THEN** 그 정렬을 무시한다

### Requirement: 지금 조건을 저장 보기로 남긴다

저장 보기가 있는 목록에서 이름을 적어 저장하면, 웹은 주소에 있는 찾기·정렬·거름을 그 이름으로 남기고, 보기를 고르면 표의 쿼리를 그 보기의 것으로 바꿔야 한다(SHALL).

#### Scenario: 저장하고 다시 고른다

- **GIVEN** `?q=al`로 거른 목록
- **WHEN** 이름 `Mine`으로 저장한 뒤 기본 보기 `kind=a`를 고른다
- **THEN** `Mine`은 `q=al`로 남고 주소는 `?kind=a`가 된다

#### Scenario: 같은 이름으로 저장한다

- **WHEN** 이미 있는 이름으로 저장한다
- **THEN** 앞의 보기를 새 조건으로 바꾼다

#### Scenario: 보기를 지우고 되돌린다

- **WHEN** 저장한 보기를 지우고 알림의 "되돌리기"를 누른다
- **THEN** 그 보기가 다시 생기고, 그 사이 같은 이름으로 저장한 보기가 있으면 되돌리지 않고 그것을 둔다

### Requirement: 보기 탭은 보기마다 맞는 줄 수를 보인다

보기를 탭으로 놓은 목록에서, 표는 탭마다 그 보기에 맞는 줄 수를 보이고 줄이 없는 기본 보기는 지금 보기가 아니면 숨기며 보기에 정렬이 없으면 지금 정렬을 이어 가야 한다(SHALL).

#### Scenario: 수와 숨은 탭

- **GIVEN** 실행 중 2대, 정지 1대, 실패 0대인 VM 목록
- **WHEN** 목록을 연다
- **THEN** "모두" 3, 실행 중 2, 정지 1이 보이고 실패 탭은 없다

#### Scenario: 저장한 보기의 탭

- **WHEN** 실행 중만 거른 채 `On`으로 저장한다
- **THEN** `On` 탭이 수 2와 함께 생기고, 저장한 보기는 0개여도 숨지 않는다

#### Scenario: 정렬한 채 탭을 바꾼다

- **GIVEN** 주소에 `sort=-memory`가 있다
- **WHEN** 정렬이 없는 보기의 탭을 누른다
- **THEN** 거름만 바뀌고 `sort=-memory`는 남는다

### Requirement: 거르기 칩은 고르는 대로 거른다

거르기 칩에서 값을 고르거나 상태 칩을 누르면, 칩을 쓰는 목록과 기록 화면은 "적용" 단추 없이 곧바로 주소를 바꾸고, 기본값이 아닌 값을 고른 거르기 칩에는 그 값과 지우기 단추를 보여야 한다(SHALL).

#### Scenario: 고르고 지운다

- **WHEN** "노드" 칩에서 `svc02`를 고른다
- **THEN** 주소에 `node=svc02`가 생기고 칩은 "노드: svc02"가 된다
- **AND** 지우기 단추를 누르면 그 쿼리가 빠진다

#### Scenario: 고른 값을 다시 누른다

- **GIVEN** "노드: svc02" 칩
- **WHEN** 칩의 값 목록에서 `svc02`를 다시 누른다
- **THEN** 주소에서 `node`가 빠진다

#### Scenario: 목록에 없는 값을 친다

- **GIVEN** 변경 기록의 사용자 칩에 `admin`과 `ci`만 있다
- **WHEN** 칩의 칸에 `alice`를 치고 `Enter`를 누른다
- **THEN** 칩이 "사용자: alice"가 되고 그 사용자로 거른다

#### Scenario: 상태 칩

- **GIVEN** 주소가 `?tab=x`인 기록 화면
- **WHEN** 상태 칩 "실패"를 누른다
- **THEN** 주소가 `?tab=x&status=failed`가 되고, "모두"를 누르면 `status`가 빠진다

#### Scenario: 수를 모르는 상태 칩

- **WHEN** 상태 칩 가운데 하나의 수를 아직 모른다
- **THEN** 그 칩은 0이 아니라 이름만 보인다

#### Scenario: 고를 값이 없는 거름

- **WHEN** 값 목록이 없는 거름이 켜진 주소(`/vms?template=1`)로 연다
- **THEN** 그 이름과 지우기 단추만 있는 칩이 보인다

#### Scenario: 기본값이 있는 칩

- **GIVEN** 기본값이 "지난 7일"인 기간 칩
- **WHEN** 주소에 기간이 없다
- **THEN** 칩은 "지난 7일"을 보이고 지우기 단추는 없다

### Requirement: 표의 설정은 브라우저에 사용자마다 남는다

저장 보기, 숨긴 열, 마지막 정렬을 바꾸면, 웹은 그것을 이 브라우저의 사용자·목록마다의 자리에 두고 꼴이 틀린 값은 버려야 한다(SHALL).

#### Scenario: 한 브라우저의 두 사용자

- **GIVEN** 한 사용자가 VM 목록의 보기와 열을 바꿨다
- **WHEN** 같은 브라우저에서 다른 사용자가 VM 목록을 연다
- **THEN** 앞 사용자의 보기와 열이 보이지 않는다

#### Scenario: 예전의 공용 설정

- **GIVEN** 사용자 구분 없이 저장된 옛 보기와 열 설정
- **WHEN** 자기 설정이 없는 사용자가 처음 읽는다
- **THEN** 그 사용자의 것으로 옮기고 공용 자리에서는 지운다

#### Scenario: 깨진 값

- **WHEN** 저장된 보기가 JSON이 아니거나 일부에 이름이 없다
- **THEN** 읽을 수 있는 보기만 남기고 화면은 그대로 열린다

### Requirement: 열은 골라 숨길 수 있다

"열" 메뉴에서 열의 표시를 끄면, 표는 그 열을 감추고 다음에도 감춘 채로 두되 첫 열과 동작 열은 메뉴에 두지 않아야 한다(SHALL).

#### Scenario: 열을 숨긴다

- **WHEN** "크기" 열의 표시를 끈다
- **THEN** 표에서 그 열이 빠지고 이 목록의 숨긴 열로 `size`가 남는다

#### Scenario: 메뉴에 없는 열

- **WHEN** "열" 메뉴를 연다
- **THEN** 첫 열과 동작 열이 없다
- **AND** 늘 접혀 있는 열은 줄을 펼칠 수 있는 목록에는 "(자세히에만)"이라는 말과 함께 있고, 펼치기를 끈 목록(VM)에는 없다

### Requirement: 좁은 폭에서 접힌 열은 줄을 펼쳐 본다

창이 좁아 순위가 낮은 열을 접으면, 표는 줄마다 펼치기 단추를 두어 접힌 열의 이름과 값을 그 줄 아래에 보여야 한다(SHALL).

#### Scenario: 접히는 폭

- **WHEN** 창의 폭을 줄인다
- **THEN** 2순위 열은 1024px, 3순위는 1280px, 3.25순위는 1440px, 3.5순위는 1600px, 5순위는 1920px보다 좁을 때 접힌다
- **AND** 4순위 열은 어느 폭에서나 접혀 있다

#### Scenario: 줄을 펼친다

- **GIVEN** 접힌 열이 있는 줄
- **WHEN** 펼치기 단추를 누른다
- **THEN** 단추의 `aria-expanded`가 `true`가 되고 줄 아래에 접힌 열의 이름과 값이 나온다

#### Scenario: 펼치기를 두지 않는 목록

- **WHEN** 줄을 누르면 상세가 열리는 목록이거나 펼치기를 끈 목록이다
- **THEN** 펼치기 단추가 없다

### Requirement: 휴대폰에서는 줄을 카드로 그린다

창의 폭이 768px보다 좁으면, 표는 줄마다 카드를 그려 이름, 동작, 1순위 열이나 그 목록이 정한 몸통을 보이고 "열" 메뉴를 두지 않아야 한다(SHALL).

#### Scenario: 카드의 내용

- **GIVEN** 이름이 1순위이고 크기가 2순위인 목록
- **WHEN** 767px 폭에서 연다
- **THEN** 표 대신 줄 수만큼의 카드가 나오고 카드에는 이름이 있고 크기는 없다

#### Scenario: 넓은 화면에서 숨긴 열

- **GIVEN** 넓은 화면의 "열" 메뉴에서 1순위 열을 숨겼다
- **WHEN** 휴대폰에서 연다
- **THEN** 카드에는 그 열이 보인다

#### Scenario: 카드의 "자세히"

- **GIVEN** 카드의 몸통을 따로 정하지 않았고 줄을 누르면 서랍이 열리지도 않는 목록
- **WHEN** 카드의 "자세히"를 누른다
- **THEN** 카드 아래에 1순위가 아닌 열의 이름과 값이 나온다
- **AND** 몸통을 정한 목록(VM)의 카드에는 "자세히"가 없다

### Requirement: 한 쪽의 줄 수는 창 높이에 맞춘다

창 높이에 맞추게 놓인 목록에서, 표는 한 화면에 드는 만큼을 한 쪽의 줄 수로 삼되 5줄보다 줄이지 않아야 한다(SHALL).

#### Scenario: 1080px 창

- **GIVEN** 줄 높이와 표 밖 높이를 따로 정하지 않은 목록
- **WHEN** 창 높이가 1080px이다
- **THEN** 한 쪽은 편안한 밀도에서 18줄, 촘촘한 밀도에서 23줄이다

#### Scenario: 낮은 창

- **WHEN** 창 높이가 400px이다
- **THEN** 한 쪽은 5줄이다

#### Scenario: 창을 키운다

- **GIVEN** 줄 30개를 14줄씩 보인다
- **WHEN** 창 높이를 1600px로 키운다
- **THEN** 30줄이 한 쪽에 들고 쪽 넘기기가 사라진다

#### Scenario: 창 높이에 맞추지 않는 목록

- **WHEN** 창 높이가 1080px인 화면에서 VM 131개의 목록과 노드·볼륨·백업 목록을 연다
- **THEN** VM 목록은 한 쪽이 50줄이고, 노드·볼륨·백업 목록은 쪽을 나누지 않는다

### Requirement: 쪽 넘기기는 보던 자리를 지킨다

줄이 한 쪽을 넘으면, 표는 위와 아래에 쪽 넘기기를 두고, 조건이나 정렬이 바뀌면 첫 쪽으로, 쪽 크기가 바뀌면 보던 첫 줄이 든 쪽으로 옮겨야 한다(SHALL).

#### Scenario: 범위와 넘기기

- **GIVEN** 줄 30개, 한 쪽 14줄
- **WHEN** 위의 "다음"을 누른다
- **THEN** 위와 아래가 모두 30개 가운데 15–28을 말한다

#### Scenario: 조건이 바뀐다

- **GIVEN** 셋째 쪽을 보고 있다
- **WHEN** 찾는 글을 치거나 정렬을 바꾼다
- **THEN** 첫 쪽부터 보인다

#### Scenario: 쪽 크기가 바뀐다

- **GIVEN** 14줄씩 셋째 쪽이라 첫 줄이 29번째 줄이다
- **WHEN** 한 쪽이 10줄로 준다
- **THEN** 21–30번째 줄의 쪽을 보인다

#### Scenario: 줄이 줄어 지금 쪽이 없어진다

- **WHEN** 셋째 쪽을 보는 동안 줄이 두 쪽 몫으로 준다
- **THEN** 마지막 쪽을 보인다

#### Scenario: 떠났다가 돌아온다

- **GIVEN** `?q=web`으로 거른 목록의 셋째 쪽
- **WHEN** 줄의 상세 화면으로 갔다가 뒤로 오거나 새로 고친다
- **THEN** 찾는 글은 남고 첫 쪽부터 보인다

### Requirement: 줄을 범위와 쪽 단위로 고른다

줄을 고를 수 있는 목록에서, 표는 Shift를 누른 채 고르면 지금 쪽에 보이는 앞서 누른 줄부터 그 줄까지를 함께 바꾸고, "모두 고르기"는 지금 쪽의 줄만 바꾸며, 다른 쪽에서 고른 줄은 그대로 두어야 한다(SHALL).

#### Scenario: Shift로 범위를 고른다

- **GIVEN** 차례가 alpha, beta, gamma, delta인 목록에서 alpha를 골랐다
- **WHEN** Shift를 누른 채 gamma를 고른다
- **THEN** 셋이 골라지고 막대에 고른 수 3이 보인다

#### Scenario: 정렬이 바뀐 뒤의 범위

- **GIVEN** alpha를 고른 뒤 차례가 gamma, alpha, delta, beta로 바뀌었다
- **WHEN** Shift를 누른 채 delta를 고른다
- **THEN** alpha와 delta만 골라진다

#### Scenario: 앞서 누른 줄이 보이지 않는다

- **GIVEN** 첫 쪽에서 `vm-0`을 고르고 다음 쪽으로 넘겼다
- **WHEN** Shift를 누른 채 `vm-4`를 고른다
- **THEN** `vm-4` 하나만 더 골라진다

#### Scenario: 쪽을 넘어 고른다

- **GIVEN** 한 쪽 3줄인 목록의 첫 쪽에서 `vm-0`을 골랐다
- **WHEN** 다음 쪽에서 "모두 고르기"를 누른다
- **THEN** 한꺼번에 하는 동작은 `vm-0`, `vm-3`, `vm-4`, `vm-5`를 받는다

### Requirement: 보이지 않게 된 줄은 고르기에서 빠진다

고른 줄이 찾기·거름에 맞지 않게 되거나 자료에서 지워지면, 표는 그 줄을 고르기와 한꺼번에 하는 동작에서 빼야 한다(SHALL).

#### Scenario: 거름이 감춘 줄

- **GIVEN** alpha, beta, gamma를 골랐다
- **WHEN** beta가 맞지 않는 거름을 켰다가 끈다
- **THEN** 거름이 켜진 동안 동작은 alpha와 gamma만 받고, 거름을 끈 뒤에도 beta는 고른 채가 아니다

#### Scenario: 지워졌지만 잠깐 남은 줄

- **GIVEN** 고른 줄 a, b, c, d 가운데 b가 자료에서 지워져 흐리게 남아 있다
- **WHEN** 고른 수를 본다
- **THEN** 3개이고 동작은 a, c, d만 받는다
- **AND** 남은 줄은 누르거나 포커스할 수 없고 체크 칸이 없으며 `Enter`와 `x`도 듣지 않는다

### Requirement: 목록 단축키로 줄을 다룬다

단축키를 켠 목록에서 키를 누르면, 표는 `j`·`k`로 지금 쪽의 지금 줄을 옮기고, 줄을 고를 수 있으면 `x`로 고르고, 미리 보기가 있으면 `Space`로 여닫고, 상세가 있으면 `Enter`로 그 줄의 상세를 열어야 한다(SHALL).

#### Scenario: 줄을 옮기고 연다

- **GIVEN** 줄이 alpha, beta, gamma, delta인 목록
- **WHEN** `j`를 세 번, `k`를 한 번 누르고 `x`를 누른다
- **THEN** beta가 지금 줄이 되고 골라진다
- **AND** 미리 보기 없이 `Enter`를 누르면 그 줄의 상세 주소로 간다

#### Scenario: 한글 입력 상태

- **WHEN** 한글 자판에서 `J` 자리의 글쇠를 누른다
- **THEN** `j`와 같이 줄을 옮긴다

#### Scenario: 고르기와 상세가 없는 목록

- **WHEN** 볼륨, 백업, 작업, 감사 로그 목록에서 지금 줄을 두고 `x`, `Space`, `Enter`를 누른다
- **THEN** 아무 일도 없고 `j`와 `k`만 줄을 옮긴다

#### Scenario: 쪽의 끝 줄

- **GIVEN** 지금 줄이 첫 쪽의 마지막 줄이다
- **WHEN** `j`를 누른다
- **THEN** 다음 쪽으로 넘어가지 않고 그 줄에 머문다

#### Scenario: 포커스가 줄 안의 단추에 있다

- **WHEN** 줄 안의 단추, 링크, 체크 칸에 포커스가 있을 때 `x`, `Space`, `Enter`를 누른다
- **THEN** 표가 받지 않고 그 요소에 맡기며, `j`와 `k`는 줄을 옮긴다

#### Scenario: 받지 않는 때

- **WHEN** 입력 칸 안이거나, 미리 보기가 아닌 대화상자나 메뉴가 열려 있거나, ⌘·Ctrl·Alt를 함께 누른다
- **THEN** 표는 그 키를 받지 않는다

### Requirement: 좁은 창의 미리 보기는 서랍이다

미리 보기가 있는 목록의 창이 1280px보다 좁으면, 표는 줄이나 휴대폰 카드의 눈 단추를 누르거나 `Space`를 누를 때 그 줄의 요약을 오른쪽 서랍에 보이고 서랍이 열린 채 `j`·`k`로 옮긴 줄을 따라가야 한다(SHALL).

#### Scenario: 서랍이 줄을 따라간다

- **GIVEN** beta의 서랍이 열려 있다
- **WHEN** `j`를 누른다
- **THEN** 서랍이 gamma의 요약으로 바뀌고 `Esc`가 서랍을 닫는다

#### Scenario: 휴대폰

- **WHEN** 휴대폰 폭에서 카드의 눈 단추를 누른다
- **THEN** 그 줄의 서랍이 열린다
- **AND** 카드의 빈 곳을 누르는 것은 서랍을 열지 않는다

### Requirement: 넓은 창의 미리 보기는 목록 옆의 판이다

옆 판을 쓰는 목록의 창이 1280px 이상이면, 표는 줄을 누를 때 요약을 목록 오른쪽 판에 보이고 그 줄의 이름을 주소의 `sel`에 적어야 한다(SHALL).

#### Scenario: 주소로 열고 옮긴다

- **WHEN** `/vms?sel=web`으로 연 뒤 `db` 줄을 누르고 `k`를 누른다
- **THEN** 판이 web, db, web의 차례로 바뀌고 주소의 `sel`도 따라간다
- **AND** 목록은 그대로 있고 판이 보이는 줄에는 `aria-current`가 붙는다

#### Scenario: 판을 닫는다

- **WHEN** `Esc`를 누른다
- **THEN** 판이 사라지고 `sel`이 주소에서 빠진다

#### Scenario: 판이 열린 동안의 열

- **WHEN** 판이 열려 있다
- **THEN** 3순위부터의 열을 모두 감추고 2순위 열은 창이 1600px보다 좁으면 감춘다
- **AND** 닫으면 창의 폭에 맞는 열이 다시 보인다

#### Scenario: 판과 방문 기록

- **GIVEN** 홈에서 `/vms`로 와서 `web`의 판을 열고 `db`로 옮겼다
- **WHEN** 뒤로 간다
- **THEN** 판이 닫히는 것이 아니라 홈으로 간다

#### Scenario: 거름에 맞지 않게 된 줄

- **GIVEN** 판이 열린 줄이 자료에는 있다
- **WHEN** 그 줄이 맞지 않는 거름을 켠다
- **THEN** 줄은 목록에서 빠지고 판은 남는다

### Requirement: 줄 어디를 눌러도 상세가 열린다

줄이 상세를 여는 목록에서 줄의 단추나 링크가 아닌 곳을 누르면, 표는 이름 칸이 여는 것과 같은 상세를 열어야 한다(SHALL).

#### Scenario: 이름 밖을 누른다

- **WHEN** 스토리지 풀 목록에서 줄의 빈 곳을 누른다
- **THEN** 그 풀의 상세 서랍이 열린다

#### Scenario: 줄 안의 단추를 누른다

- **WHEN** 같은 줄의 ⋯ 단추를 누른다
- **THEN** 상세는 열리지 않고 메뉴만 열린다

### Requirement: 드나드는 줄은 한데 모아 보인다

실시간으로 줄이 생기거나 사라지면, 표는 줄의 드나듦을 5초에 한 번만 따르고, 줄을 읽는 동안에는 새 줄을 끼우지 않은 채 그 수를 알려야 한다(SHALL).

#### Scenario: 사라진 줄

- **GIVEN** 방금 줄이 드나든 표
- **WHEN** 1초 뒤 줄 하나가 자료에서 사라진다
- **THEN** 그 줄은 흐리게 남았다가 길어도 5초 안에 빠지고, 읽는 동안에도 그 시간을 넘기지 않는다

#### Scenario: 읽는 동안 새 줄이 온다

- **GIVEN** 포커스가 줄 안에 있거나, 줄을 만진 지 5초가 지나지 않았다
- **WHEN** 새 줄 둘이 온다
- **THEN** 줄은 그대로이고 "새 줄 2개 보기" 단추가 뜨며, 쪽을 나눈 목록이면 "새 줄 2개 보기(다른 쪽 포함)"다
- **AND** 누르면 정렬 자리에 끼우고 포커스는 첫 새 줄로 간다

#### Scenario: 손을 뗀다

- **GIVEN** 포커스가 줄 안에 없다
- **WHEN** 마지막으로 만진 지 5초가 지난다
- **THEN** 기다리던 줄을 끼운다

### Requirement: 실시간 값의 정렬은 천천히 따른다

실시간으로 바뀌는 값 때문에 차례가 달라지면, 표는 줄의 값은 곧바로 바꾸되 차례는 10초에 한 번만 다시 맞추고 그때까지 정렬한 열 머리의 화살표를 시계로 바꾸고 화면 읽기 프로그램에 곧 다시 정렬한다고 알려야 한다(SHALL).

#### Scenario: 방금 차례를 맞춘 표

- **GIVEN** 크기로 정렬한 표가 방금 차례를 다시 맞췄다
- **WHEN** 1초 뒤 값이 또 바뀐다
- **THEN** 차례는 그대로이고 머리에 "곧 다시 정렬"이 붙으며, 10초가 지나면 새 차례가 되고 그 말이 사라진다

#### Scenario: 포커스가 열 머리에 있다

- **WHEN** 포커스가 줄이 아니라 도구 줄이나 열 머리에 있다
- **THEN** 읽는 중으로 치지 않고 차례를 따른다

#### Scenario: 화면을 연 직후

- **WHEN** 목록을 열거나 찾기·거름·정렬을 바꾼 지 3초 안에 늦게 온 값으로 차례가 달라진다
- **THEN** 10초를 기다리지 않고 곧바로 새 차례로 보인다

### Requirement: 밀린 바뀜은 30초를 넘기지 않는다

사용자가 줄을 계속 읽는 중이어도, 표는 읽는 동안 줄이나 차례가 처음 바뀐 때부터 30초가 지나면 밀린 새 줄과 차례를 따라야 한다(SHALL).

#### Scenario: 포커스가 줄에 머문다

- **GIVEN** 포커스가 줄에 있는 채로 차례가 바뀌었다
- **WHEN** 30초가 지난다
- **THEN** 새 차례로 보인다

### Requirement: 사용자가 부른 바뀜은 곧바로 보인다

사용자가 찾기·거름·정렬을 바꾸면 줄과 차례를, 스스로 줄을 만들거나 지우면 줄의 드나듦을, 표는 간격을 기다리지 않고 곧바로 보여야 한다(SHALL).

#### Scenario: 정렬을 바꾼다

- **GIVEN** 새 줄 하나가 기다리고 지워진 줄 하나가 남아 있다
- **WHEN** 열 머리를 눌러 정렬을 바꾼다
- **THEN** 새 줄은 들어오고 지워진 줄은 빠지며 "새 줄 보기" 단추가 사라진다

#### Scenario: 스스로 만든 줄

- **WHEN** 이 창이 바꾸는 요청을 보내거나 그 답을 받은 지 10초 안에, 또는 표 밖을 누르거나 친 지 1.5초 안에 줄이 생기거나 사라진다
- **THEN** 곧바로 따른다

#### Scenario: 스스로 바꾼 값의 차례

- **GIVEN** 메모리로 정렬한 목록이 화면을 연 지 3초가 지났고 방금 차례를 다시 맞췄다
- **WHEN** 이 창에서 VM의 메모리를 바꿔 차례가 달라진다
- **THEN** 값은 곧바로 바뀌고 차례는 10초 간격을 기다린다

#### Scenario: 표 안을 누른 직후

- **WHEN** 표 안의 체크 칸을 누른 직후 다른 곳에서 만든 새 줄이 온다
- **THEN** 사용자가 부른 것으로 치지 않고 기다리게 한다

### Requirement: 열 폭은 값이 바뀌어도 그대로다

칸의 값만 바뀌면, 표는 내용이 지금 폭을 넘을 때만 열의 폭을 다시 재고 그 밖에는 폭을 그대로 두어야 한다(SHALL).

#### Scenario: 한 픽셀 미만의 넘침

- **GIVEN** 테두리를 뺀 폭이 1,000px이고 고정한 세 열의 폭이 차례로 400, 300, 300px이다
- **WHEN** 둘째 열의 내용이 300.3px로 늘어 표의 실측 폭이 직전에 재어 둔 표의 폭보다 0.01px 넘게 커진다
- **THEN** 열의 최소 폭을 풀고 다시 재서 세 열의 합이 1,000px 안에 들어온다
- **AND** 열마다 현재 자연 폭과 지금까지 필요한 폭 중 큰 값을 올림해 최소 폭으로 적용한다. 그때 표가 상자보다 0.01px 넘게 넓으면 최소 폭을 지운다. 측정 키(열·쪽·밀도·언어·로딩 상태 등)나 상자 폭이 달라지거나 글꼴 로딩이 끝날 때까지 재시도를 보류한다

#### Scenario: 짧아진 값

- **GIVEN** 폭이 400, 300, 300인 세 열
- **WHEN** 첫 열의 가장 긴 줄이 사라진다
- **THEN** 폭은 400, 300, 300 그대로다

#### Scenario: 넘친 값이 되풀이된다

- **WHEN** 한 열의 값이 폭을 넘었다가 줄고 다시 같은 길이가 된다
- **THEN** 처음 넘을 때 한 번만 폭이 바뀐다

#### Scenario: 상자보다 넓은 표

- **WHEN** 표가 놓인 자리보다 내용이 넓다
- **THEN** 폭을 고정하지 않는다

#### Scenario: 처음부터 다시 재는 때

- **WHEN** 보이는 열, 밀도, 언어, 쪽이나 표가 놓인 자리의 폭이 바뀐다
- **THEN** 앞서 본 폭을 잊고 지금 내용으로 다시 잰다

### Requirement: 줄이 없는 까닭을 가려 말한다

보일 줄이 없으면, 표는 읽는 중, 읽지 못함, 목록이 빔, 조건에 맞는 것이 없음을 서로 다르게 보여야 한다(SHALL).

#### Scenario: 처음 읽는 중

- **WHEN** 목록을 처음 읽고 있다
- **THEN** 표에는 자리만 잡은 줄 다섯과 읽는 중이라는 글이 있고, 휴대폰 카드 목록에는 그 글만 있다

#### Scenario: 읽지 못했다

- **WHEN** 서버가 403 `forbidden`으로 답한다
- **THEN** 빈 목록이라는 말 대신 권한이 없다는 까닭을 보이고 휴대폰 카드 목록에서도 까닭을 보인다

#### Scenario: 빈 목록과 맞는 것 없음

- **WHEN** 줄이 하나도 없는 목록을 연다
- **THEN** 빈 상태 안내가 있는 목록은 표 대신 그 안내를 보이고, 없는 목록(노드)은 표 안에 없다는 글을 보인다
- **AND** 줄이 있는데 조건에 맞는 것이 없으면 표 안에 찾기나 거름에 맞는 것이 없다고 말한다

### Requirement: 고정 줄은 늘 맨 위에 있다

리소스가 아닌 고정 줄이 있는 목록에 줄이 하나라도 있으면, 표는 고정 줄을 찾기·정렬·쪽과 상관없이 맨 위에 두고 고르기와 수에서 빼야 한다(SHALL).

#### Scenario: 찾기와 쪽

- **GIVEN** 고정 줄 하나와 줄 20개, 창에 맞는 14줄
- **WHEN** 정렬하고, 쪽을 넘기고, 맞는 것이 없는 글로 찾는다
- **THEN** 고정 줄은 늘 첫 줄이고 한 쪽에는 그 아래로 13줄까지 든다

#### Scenario: 고르기

- **WHEN** "모두 고르기"를 누른다
- **THEN** 고정 줄에는 체크 칸이 없고 고른 수에도 들지 않는다

### Requirement: 줄 묶음은 접고 펼 수 있다

줄을 묶어 보이는 목록에서, 표는 묶음마다 머리 줄을 두어 누르면 접고 펴며, 찾거나 거르는 동안에는 접어 둔 묶음도 펴야 한다(SHALL).

#### Scenario: 처음 모양과 펴기

- **GIVEN** 켜진 규칙이 없는 묶음은 접어 두는 경보 규칙 목록
- **WHEN** 목록을 연다
- **THEN** 접힌 묶음은 머리 줄만 있고 머리를 누르면 그 줄이 보인다

#### Scenario: 접힌 묶음에 든 줄을 찾는다

- **WHEN** 접힌 묶음의 줄에 맞는 글로 찾는다
- **THEN** 그 묶음이 펴져 줄이 보이고, 맞는 줄이 없는 묶음은 머리도 없다

#### Scenario: 찾기를 끝낸다

- **GIVEN** 접어 둔 묶음이 있는 목록을 찾는 동안 다른 묶음을 접었다
- **WHEN** 찾는 글을 지운다
- **THEN** 묶음은 찾기 전에 접고 펴 둔 모양으로 돌아간다

### Requirement: 상세 서랍은 주소로 열리고 뒤로 가기로 닫힌다

서랍 주소를 쓰는 목록(스토리지 풀, 네트워크, 영역, 백업 저장소, 쿠버네티스, 사용량)에서 대상의 서랍을 열면, 웹은 대상의 이름(사용량은 VM id)을 주소에 적고 방문 기록을 하나 더해 뒤로 가기가 서랍을 닫게 하며, 주소로 바로 연 서랍을 닫을 때는 기록을 바꿔 써야 한다(SHALL).

#### Scenario: 주소로 바로 연다

- **WHEN** `/storage-pools?pool=bk&tab=settings`로 연다
- **THEN** `bk`의 서랍이 설정 탭으로 열리고, `Esc`로 닫으면 `pool`과 `tab`이 주소에서 빠진다

#### Scenario: 목록에서 연 서랍

- **WHEN** 목록에서 `local`의 서랍을 연 뒤 뒤로 간다
- **THEN** 서랍이 닫히고 목록은 그대로다

#### Scenario: 서랍의 탭을 바꾼다

- **WHEN** 네트워크 `lan`의 서랍에서 "연결된 VM" 탭을 누른다
- **THEN** 주소가 `?network=lan&tab=vms`가 되고 방문 기록은 늘지 않는다

#### Scenario: 포커스가 돌아간다

- **WHEN** 풀 목록의 이름 단추로 연 서랍을 닫기 단추, `Esc`, 뒤로 가기 가운데 하나로 닫는다
- **THEN** 포커스가 그 이름 단추로 돌아간다
- **AND** 주소로 바로 연 서랍이었으면 목록의 제목으로 간다

#### Scenario: 서랍이 열린 채 정렬이 바뀐다

- **GIVEN** 목록에서 연 풀 `local`의 서랍
- **WHEN** 표가 주소에 `sort=name`을 쓴 뒤 `Esc`로 닫는다
- **THEN** 서랍을 열기 전의 주소로 돌아간다

### Requirement: 없는 대상의 서랍 주소는 지운다

서랍 주소가 이름으로 가리키는 대상이 다 읽은 목록에 없으면, 웹은 주소에서 그 이름을 빼고 서랍을 열지 않으며, 열려 있던 대상이 지워진 것이 아니면 찾지 못했다고 알려야 한다(SHALL).

#### Scenario: 없는 이름의 주소

- **WHEN** `/storage-pools?pool=gone&tab=settings`로 연다
- **THEN** 풀 `gone`을 찾지 못했다는 알림이 나오고 주소에서 `pool`과 `tab`이 빠진다

#### Scenario: 아직 읽는 중

- **WHEN** 대상을 정하는 데 필요한 목록 가운데 하나를 아직 읽고 있다
- **THEN** 없다고 알리지 않고 다 읽을 때까지 기다린다

#### Scenario: 열어 둔 대상이 지워진다

- **GIVEN** 목록의 줄에서 연 풀 `bk`의 서랍
- **WHEN** `bk`가 목록에서 지워진다
- **THEN** 알림 없이 서랍이 닫히고 포커스는 목록의 제목으로 간다

#### Scenario: 지운 VM의 사용량

- **WHEN** 사용량 화면을 목록에 없는 VM id의 `/usage?vm=<id>`로 연다
- **THEN** 지운 VM의 사용량을 보는 주소이므로 알리거나 지우지 않고 그 서랍을 연다

### Requirement: 한 번 쓰는 주소는 읽고 지운다

`?create=1`이나 `?open=<id>`를 받는 목록을 그 주소로 열면, 웹은 그 목록의 만들기나 그 대상의 상세를 한 번 열고 읽은 쿼리를 주소에서 지우되 만들 권한이 없으면 열지 않아야 한다(SHALL).

#### Scenario: 만들기를 연다

- **WHEN** `/networks?create=1&preset=private&from=web&draft=d1&panel=subnets&x=1`로 연다
- **THEN** 만들기가 네 값을 받아 한 번 열리고 주소에는 `?x=1`만 남는다

#### Scenario: 권한이 없다

- **WHEN** 만들 권한이 없는 사용자가 `/storage-pools?create=1`로 연다
- **THEN** 대화상자가 열리지 않고 쿼리는 지워진다

#### Scenario: 권한을 아직 읽는 중이다

- **WHEN** `GET /permissions/mine`의 답이 오지 않았다
- **THEN** 열지도 지우지도 않고 기다렸다가, 답이 권한을 주면 연다

#### Scenario: 만들기에 필요한 목록을 읽는 중이다

- **WHEN** `/storage-pools?create=1`로 열었는데 풀 목록을 아직 읽지 못했다
- **THEN** 만들기를 열지 않고 `create=1`을 주소에 둔 채 풀 목록을 읽을 때까지 기다린다

#### Scenario: 대상을 여는 링크

- **WHEN** 경보의 링크 `/backups?q=<백업 이름>&open=<백업 id>`로 연다
- **THEN** 그 백업의 상세가 열리고 `open`만 주소에서 빠져 목록은 그 이름으로 걸러진 채다

### Requirement: 같은 항목의 보조 행은 따로 선택하지 않는다

표는 일반 행의 `companion`이 칸을 돌려주면 해당 행 아래에 보이는 열 순서로 보조 행을 그려야 한다(SHALL).

#### Scenario: 이중화 사본의 칸만 지정한다

- **WHEN** VM 표가 보조 노드와 자원 칸을 주고 선택 열도 있다
- **THEN** `data-companion` 행의 선택 칸과 값이 없는 칸은 비고 일반 행만 선택할 수 있다
- **AND** 고정 행이나 사라진 행은 보조 행을 요청하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 찾기·정렬·거름은 주소에 남는다 | `web/src/components/data-table/state.ts::useTableState` `web/src/components/data-table/DataTable.tsx::DataTable` `web/src/backups/BackupTable.tsx::BackupTable` | `web/src/components/data-table/DataTable.test.tsx` `web/src/components/data-table/LogFilters.test.tsx` `web/src/alerts/AlertsPage.test.tsx` | 시험 |
| 찾기 칸은 줄이 여덟을 넘을 때 보인다 | `web/src/components/data-table/DataTable.tsx::SEARCH_MIN_ROWS` `web/src/components/data-table/LogFilters.tsx::LogFilters` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 정렬은 주소, 마지막 정렬, 기본 정렬의 차례로 정한다 | `web/src/components/data-table/state.ts::useTableState` `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 지금 조건을 저장 보기로 남긴다 | `web/src/components/data-table/Toolbar.tsx::ViewMenu` `web/src/components/data-table/ViewTabs.tsx::ViewTabs` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 보기 탭은 보기마다 맞는 줄 수를 보인다 | `web/src/components/data-table/ViewTabs.tsx::ViewTabs` `web/src/components/data-table/ViewTabs.tsx::viewQuery` | `web/src/vms/VmListPage.test.tsx` | 시험 |
| 거르기 칩은 고르는 대로 거른다 | `web/src/components/data-table/FilterChips.tsx::FilterChips` `web/src/components/data-table/LogFilters.tsx::LogFilters` | `web/src/components/data-table/LogFilters.test.tsx` `web/src/vms/VmListPage.test.tsx` `web/src/history/HistoryPage.test.tsx` | 시험 |
| 표의 설정은 브라우저에 사용자마다 남는다 | `web/src/components/data-table/state.ts::readViews` `web/src/components/data-table/state.ts::readCols` `web/src/lib/prefs.ts::readUserPref` | `web/src/components/data-table/state.test.ts` | 시험 |
| 열은 골라 숨길 수 있다 | `web/src/components/data-table/Toolbar.tsx::ColumnMenu` `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 좁은 폭에서 접힌 열은 줄을 펼쳐 본다 | `web/src/components/data-table/DataTable.tsx::PRIORITY_CLASS` `web/src/components/data-table/DataTable.tsx::DETAIL_CLASS` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 휴대폰에서는 줄을 카드로 그린다 | `web/src/components/data-table/DataTable.tsx::useIsPhone` `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 한 쪽의 줄 수는 창 높이에 맞춘다 | `web/src/components/data-table/DataTable.tsx::fitRows` `web/src/vms/VmListPage.tsx::PAGE_SIZE` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 쪽 넘기기는 보던 자리를 지킨다 | `web/src/components/Pager.tsx::usePage` `web/src/components/Pager.tsx::Pager` | `web/src/components/Pager.test.tsx` `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 줄을 범위와 쪽 단위로 고른다 | `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 보이지 않게 된 줄은 고르기에서 빠진다 | `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 목록 단축키로 줄을 다룬다 | `web/src/components/data-table/DataTable.tsx::DataTable` `web/src/lib/shortcuts.ts::letterKey` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 좁은 창의 미리 보기는 서랍이다 | `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 넓은 창의 미리 보기는 목록 옆의 판이다 | `web/src/components/data-table/DockPanel.tsx::DockPanel` `web/src/components/data-table/DataTable.tsx::DOCKED_CLASS` | `web/src/vms/VmListPage.test.tsx` | 시험 |
| 줄 어디를 눌러도 상세가 열린다 | `web/src/components/data-table/DataTable.tsx::INTERACTIVE` `web/src/storage/PoolsPage.tsx::PoolsPage` | — | 코드 |
| 드나드는 줄은 한데 모아 보인다 | `web/src/components/data-table/calm.ts::calmOrder` `web/src/components/data-table/PendingRows.tsx::PendingRows` | `web/src/components/data-table/calm.test.ts` `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 실시간 값의 정렬은 천천히 따른다 | `web/src/components/data-table/calm.ts::calmOrder` | `web/src/components/data-table/calm.test.ts` `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 밀린 바뀜은 30초를 넘기지 않는다 | `web/src/components/data-table/calm.ts::CALM_BUSY_CAP_MS` | `web/src/components/data-table/calm.test.ts` | 시험 |
| 사용자가 부른 바뀜은 곧바로 보인다 | `web/src/components/data-table/calm.ts::useCalmRows` `web/src/api/client.ts::lastOwnWrite` | `web/src/components/data-table/calm.test.ts` `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 열 폭은 값이 바뀌어도 그대로다 | `web/src/components/data-table/calm.ts::pinColumns` `web/src/components/data-table/calm.ts::useStableColumns` `web/src/components/data-table/calm.ts::innerWidth` | `web/src/components/data-table/calm.test.ts` | 시험 |
| 줄이 없는 까닭을 가려 말한다 | `web/src/components/TableMessage.tsx::tableMessage` `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` `web/src/vms/VmListPage.test.tsx` | 시험 |
| 고정 줄은 늘 맨 위에 있다 | `web/src/components/data-table/DataTable.tsx::DataTable` | `web/src/components/data-table/DataTable.test.tsx` | 시험 |
| 줄 묶음은 접고 펼 수 있다 | `web/src/components/data-table/DataTable.tsx::RowGroups` | `web/src/alerts/AlertsPage.test.tsx` | 시험 |
| 상세 서랍은 주소로 열리고 뒤로 가기로 닫힌다 | `web/src/lib/drawerParam.ts::useDrawerParam` `web/src/lib/drawerParam.ts::useDrawerTarget` `web/src/components/data-table/state.ts::useTableState` `web/src/components/RowActions.tsx::useOpener` | `web/src/storage/PoolsPage.test.tsx` `web/src/networks/NetworksPage.test.tsx` | 시험 |
| 없는 대상의 서랍 주소는 지운다 | `web/src/lib/drawerParam.ts::useDrawerTarget` `web/src/usage/UsagePage.tsx::UsagePage` | `web/src/storage/PoolsPage.test.tsx` `web/src/kubernetes/KubernetesPage.test.tsx` | 시험 |
| 한 번 쓰는 주소는 읽고 지운다 | `web/src/lib/createParam.ts::useCreateParam` `web/src/lib/createParam.ts::useOpenParam` | `web/src/lib/createParam.test.tsx` `web/src/backups/guard.test.tsx` | 시험 |
| 같은 항목의 보조 행은 따로 선택하지 않는다 | `web/src/components/data-table/DataTable.tsx::DataTable` `web/src/vms/VmListPage.tsx::VmListPage` | `web/src/vms/VmListPage.test.tsx` | 시험 |

## 확인 메모

- **369fe894 대조** — `getBoundingClientRect`와 양쪽 테두리의 실수 폭으로 비교한다. 폭이 0이면 직전 측정을 유지한다. `calm.test.ts`에서 0.3px 사례를 확인했고 실제 고배율 화면의 스크롤바 표시는 확인하지 않았다.

- **계보**: 표의 꼴은 `docs/superpowers/specs/2026-11-18-ui-ux-redesign-design.md` §5.3과 "S4 공통 표 모양"·"S4 주소 상태"·"사용자별 저장"(계획 61)이 정했다.
  계획 77이 줄 펼침·쪽·빈 상태를, 계획 80이 보기 탭과 거르기 칩을 더했다. 계획 85(`docs/superpowers/specs/2026-12-02-screen-audit.md` §4.1)가 찾기 칸의 기준, 창 높이 쪽,
  차분한 줄, 서랍 주소를 정하고 목록 대부분을 이 표로 옮겼다. 계획 110-5·110-6이 옆 판과 줄 누르기를 더하고 "열기" 단추를 없앴다. `?create=1`에 딸린 네 쿼리는 만들기 개편
  설계(`docs/superpowers/specs/2026-12-06-create-ux-design.md` §4.7)의 것이다. 계획 문서는 표를 다룬 줄만 검색해 읽었고, 계획 8은 열지 않았고 115·116에서는 표를 정한 글을 찾지 않았다.
- **시험**: 근거 표의 시험은 모두 vitest이고 `scripts/test-all.sh`의 web 단계(`pnpm test`)가 돌린다. 환경 변수가 있어야 도는 시험이나 `web/e2e`에만 기대는 요구사항은 없다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` "목록"의 미리 보기 서랍과 VM 목록의 열 — VM·노드 목록에서 행의 눈 아이콘으로 연다 — 두 목록은 줄을 누르거나 `Space`로 열고 눈 단추는 휴대폰 카드에만 있다.
    같은 안내서의 "화면 개편"은 이 점에서 코드와 같다.
  - `docs/guide/web-ui.md` "한계" — 미리 보기는 VM·노드 목록에만, 일괄 동작은 VM 목록(과 노드 상세의 VM 탭)에만 있다 — 활동 화면도 옆 판이 있고, 공간의 내용 표도 여러 줄을 골라
    한꺼번에 다룬다.
  - `docs/guide/web-ui.md` "목록"의 저장 보기 — VM이 아닌 목록에는 "보기" 메뉴가 있다 — 저장 보기를 주는 화면은 VM 목록뿐이고 탭으로 놓아, 그 메뉴(`ViewMenu`)가 나오는 화면이 없다.
  - `docs/guide/web-ui.md` "목록"의 풀·네트워크 상세 서랍과 관리·보호 목록 — 풀·백업 저장소·원격 클러스터·DR 계획·이전의 줄에 "열기" 단추가 있고 풀의 노드마다 사용은 펼쳐 본다 — "열기" 단추와
    펼치기가 없고 줄을 눌러 연다. 같은 안내서의 "화면 개편"은 코드와 같다.
  - `docs/superpowers/specs/2026-12-16-ux-redesign-design.md` D2와 안내서 "목록 옆 상세" — `?sel=`은 새로 고침과 공유에 남고 1280px보다 좁은 창에서는 서랍으로 뜬다 — 좁은 창과 휴대폰은 `sel`을
    읽지 않아 그 주소로 열면 목록만 보인다.
  - 같은 설계의 D2 — 옆 판의 폭을 끌어 바꾸고 기억한다 — 폭은 창에 따라 정해지고 끌 수 없다. 계획 110의 실행 기록은 두지 않았다고 적었다.
  - `docs/superpowers/specs/2026-12-02-screen-audit.md` §4.1 규칙 1 — 2순위 열은 1280px, 3순위는 1600px부터 보인다 — 1024px과 1280px부터이고, 1440·1600·1920px의 순위가 더 있다.
  - `docs/guide/web-ui.md` "목록" — 작업·감사 로그는 검색이 없다 — 두 화면 모두 찾기가 있다. 대장 `D-151`(`tasks`)과 `D-668`(`audit-log`)에 있다.
- **시험이 없는 시나리오**:
  - 찾는 글을 견주는 법, 상세 화면 안의 표, 방문 기록을 늘리지 않는 것(찾기·정렬·거름, 옆 판, 서랍의 탭), 기록 화면의 찾기 칸이 줄 수와 상관없는 것.
  - 없는 열로 저장된 정렬(시험은 꼴이 틀린 값을 준다), 떠났다가 돌아온다.
  - 저장 보기를 지우고 되돌리는 것은 화면에 나오지 않는 "보기" 메뉴로만 단언한다. 같은 이름으로 저장한다, 되돌리는 사이 같은 이름을 저장한 것, 정렬한 채 탭을 바꾼다, 저장한 보기가 0개여도 남는 것.
  - 고른 값을 다시 누른다, 기본값이 있는 칩에 지우기 단추가 없는 것(시험은 칩의 여백만 본다).
  - 메뉴에 없는 열의 첫 열·동작 열, 3.25순위부터의 접히는 폭, 줄을 누르면 상세가 열리는 목록에 펼치기가 없는 것(펼치기를 끈 목록은 시험이 있다), 넓은 화면에서 숨긴 열, 카드의 "자세히".
  - 노드·볼륨·백업 목록이 쪽을 나누지 않는 것, 앞서 누른 줄이 보이지 않는다(시험 하나가 그렇게 적었지만 그때 기준 줄은 보이는 줄이다).
  - 목록 단축키의 고르기와 상세가 없는 목록, 쪽의 끝 줄, 포커스가 줄 안의 단추에 있다, 받지 않는 때.
  - 휴대폰의 눈 단추를 눌러 서랍이 열리는 것(단추가 있는 것만 단언한다)과 카드의 빈 곳, 판이 열린 동안의 2순위 열, 거름에 맞지 않게 된 줄의 옆 판.
  - 쪽을 나눈 목록의 "새 줄 보기" 글, 화면을 연 직후의 3초와 스스로 만든 줄의 10초·1.5초(시험은 그 표시를 직접 준다), 스스로 바꾼 값의 차례, 처음부터 다시 재는 때(열 구성만 단언한다).
  - 휴대폰의 처음 읽는 중, 빈 상태 안내가 없는 목록.
  - 접어 둔 묶음이 찾는 동안 펴지는 것(시험은 이미 편 묶음의 줄을 찾는다)과 찾기를 끝낸다. 맞는 줄이 없는 묶음의 머리가 없는 것은 줄 수로만 드러난다.
  - 주소로 바로 연 서랍을 닫을 때 기록을 바꿔 쓰는 것(시험은 닫은 뒤의 주소만 본다)과 포커스가 목록의 제목으로 가는 것, 지운 VM의 사용량.
  - 만들기에 필요한 목록을 읽는 중이다, `?open=`이 주소에서 빠지고 `q`가 남는 것(시험은 `?open=`만 주고 상세가 열리는 것만 본다).
- **뜻대로인 동작**: 기억한 정렬은 주소와 저장 보기에 들지 않는다. 설계 "S4 주소 상태"가 정렬이 주소에 없으면 마지막 정렬을 쓴다고 정했다. 그래서 `sort` 없는 링크를 받은 사람은 자기의 마지막 정렬로 본다.
- **다루지 않는 것**:
  - 목록마다의 열·찾는 값·동작·권한 — 그 화면의 스펙. VM 목록 — `vm-config`와 그 열을 가진 스펙, 노드 목록의 열 — `nodes`, 한꺼번에 하는 동작의 셈과 확인 — `vm-power`·`vm-snapshots`·
    `live-migration`·`folder-members`, 여러 VM 만들기 — `vm-batch`, 작업 목록의 묶기 — `tasks`, 감사 화면의 거름 — `audit-log`, 경보 규칙의 묶음 — `alert-rules`.
    `nodes`가 넘긴 두 가지(찾기와 줄 미리 보기) 가운데 규칙은 이 스펙에 있고, 노드 목록이 이름과 API 주소를 찾는 것은 `web/src/nodes/NodesPage.tsx`가 표에 주는 값이다.
  - 만들기 주소가 여는 흐름과 초안 — 그 자원을 가진 스펙. 처음 설정 도우미의 `&setup=` — `settings-ui`. AI 도우미가 넘기는 초안 — `ai-proposals`.
  - 화면 탭의 `?tab=`과 보기를 바꿀 때 표의 쿼리를 지우는 것, 단축키 `/`와 도움말, 밀도, 실시간 연결이 끊겼다는 띠 — `web-shell`. 활동 화면 — `home-attention`. 실시간 자료를 받는 흐름 — `watch-stream`.
  - 표 아래 합계 줄과 열 머리의 묶음 띠는 자리만 있고 내용은 쓰는 화면의 것이라 요구사항으로 쓰지 않았다(사용량 — `usage-reports`, VM 목록의 사용 열 — `metrics`).
  - 거르기 칩을 쓰지 않는 목록(백업, 활동)이 거름을 고르기 칸으로 그리는 것은 모양의 차이라 요구사항으로 쓰지 않았다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 줄이 상세를 여는 목록 열 가운데 여덟이 `Enter`를 받지 않는다. 지금 동작 — 네트워크, 영역, 백업 저장소, 부하 분산, 라우터, DR 계획, 이전, 원격 클러스터 목록은 표의 단축키(`keys`)를 켜지
    않아 `j`·`k`도 `Enter`도 듣지 않는다. 풀과 보안 그룹만 듣는다. 의심하는 까닭 — 안내서 "목록 옆 상세"와 계획 110-6의 기록이 이 목록들에서 지금 줄의 `Enter`가 상세를 연다고 적었다. 앵커 —
    `web/src/components/data-table/DataTable.tsx::DataTable`, `web/src/networks/NetworksPage.tsx::NetworksPage`.
  - 결함 의심: "열" 메뉴에 켜고 꺼도 바뀌지 않는 열이 있다. 지금 동작 — 노드와 풀 목록의 메뉴는 늘 접혀 있는 열을 "(자세히에만)"이라는 말과 함께 두지만, 두 목록은 줄 펼침이 없다. 풀의 노드마다 사용 열은 휴대폰
    카드에도 나오지 않고, 노드의 열은 휴대폰 카드의 "자세히"에 숨김과 상관없이 나온다. 의심하는 까닭 — 펼치기를 끈 표에서는 어디에도 보이지 않는 열이라 메뉴에서 뺀다고 주석이 적었고, 줄을 누르면 상세가 열려
    펼치기가 없는 표는 그 조건에 들지 않는다. 앵커 — `web/src/components/data-table/DataTable.tsx::DataTable`, `web/src/nodes/NodesPage.tsx::NodesPage`, `web/src/storage/PoolsPage.tsx::PoolsPage`.
  - 결함 의심: 미리 보기 서랍이 저절로 다시 열릴 수 있다. 지금 동작 — 좁은 창에서 서랍을 연 줄이 지워지거나 거름·쪽 때문에 지금 쪽에서 빠지면 서랍은 닫히지만 열림 상태는 남는다. 그 뒤 `j`·`k`로
    다른 줄을 지금 줄로 삼거나 그 줄이 돌아오면 서랍이 열린다. 의심하는 까닭 — 사용자가 열지 않은 서랍이 뜨고, 상세 서랍 주소는 대상이 사라지면 상태까지 지운다. 앵커 —
    `web/src/components/data-table/DataTable.tsx::DataTable`.
  - 결함 의심: 없는 줄을 가리키는 `?sel=`이 그대로 남는다. 지금 동작 — 넓은 창에서 이름이 맞는 줄이 없으면(지운 VM의 링크, 판을 연 채 지워진 줄) 판도 알림도 없고 주소는 남으며, 낮은 순위의 열은 판이
    열린 때처럼 감춘 채다. 의심하는 까닭 — 코드의 주석은 그렇게 좁게 그리는 것을 짧은 사이로만 보고, 상세 서랍 주소는 알리고 지워 나중에 같은 이름으로 만든 대상이 저절로 열리지 않게 한다. 앵커 —
    `web/src/components/data-table/DataTable.tsx::DOCKED_CLASS`, `web/src/components/data-table/DataTable.tsx::DataTable`.
  - 의문: `?sel=`이 다른 쪽의 줄을 가리키면 판만 열린다. 지금 동작 — 목록은 첫 쪽에 머물러 판이 보이는 줄이 목록에 없다. 의심하는 까닭 — 목록과 판을 함께 보는 것이 옆 판의 목적인데, 뜻을 적은 글을 찾지
    못했다. 앵커 — `web/src/components/data-table/DataTable.tsx::DataTable`.
  - 의문: 줄이 있는 채로 다시 읽지 못하면 표가 말하지 않는다. 지금 동작 — 읽지 못한 까닭은 보일 줄이 없을 때만 보이고, 줄이 있으면 옛 줄을 표시 없이 그대로 둔다. 의심하는 까닭 — 실시간 연결이 끊긴 때는
    `web-shell`의 띠가 알리지만, 주기로 다시 읽는 목록의 실패를 알리는 곳은 확인하지 못했다. 앵커 — `web/src/components/TableMessage.tsx::tableMessage`,
    `web/src/components/data-table/DataTable.tsx::DataTable`.
  - 의문: `?open=`이 없는 대상을 가리키면 알림 없이 지워진다. 지금 동작 — 백업·복구 시험·라우터·부하 분산 목록은 쿼리를 지우고 아무것도 열지 않는다. 의심하는 까닭 — 상세 서랍 주소는 찾지 못했다고 알린다.
    앵커 — `web/src/lib/createParam.ts::useOpenParam`, `web/src/backups/recovery/RecoveryChecksTab.tsx::RecoveryChecksTab`.
  - 의문: 네트워크가 하나도 없으면 고정 줄인 내장 NAT가 보이지 않는다. 지금 동작 — 줄이 없으면 고정 줄보다 빈 상태 안내가 먼저다. 의심하는 까닭 — 안내서는 그 줄이 늘 있다고 하고 `networks`는 맨 위에 둔다고
    적었다. 표의 시험 주석 하나는 고정 줄이 있어도 빈 목록이라고 적어 의도일 수 있다. 앵커 — `web/src/components/data-table/DataTable.tsx::DataTable`, `web/src/networks/NetworksPage.tsx::NetworksPage`.
  - 의문: VM 목록에서 게스트가 알린 주소로 찾으면 못 찾을 수 있다. 지금 동작 — 게스트 주소는 지금 쪽의 VM 것만 새로 읽는다. 그래서 아직 보지 않은 쪽의 VM은 찾지 못하고, `?q=<주소>`로 바로 연 목록은 맞는 줄이
    없어 지금 쪽이 비고 저절로 풀리지 않는다. cloud-init 고정 주소와 SDN 주소는 찾는다. 의심하는 까닭 — 안내서는 찾기가 이름과 IP를 본다고만 적었다. 앵커 —
    `web/src/components/data-table/DataTable.tsx::DataTable`, `web/src/vms/facts.ts::useGuestInfos`.
- **증분 근거** — 고정·사라진 행에서 보조 행을 생략하는 분기는 코드로 확인했다.
