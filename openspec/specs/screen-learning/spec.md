# screen-learning

> 기준 main `1100a375` (2026-12-31) · 도메인 web · 계보 계획 116, 161, 198, 200 · 안내서 `docs/guide/web-ui.md`

## Purpose

사용자는 작업 화면에서 도움말 매뉴얼을 열어 해당 기능을 찾고 다른 단원이나 대상 화면으로 이동한다. 상태 글과 칩에서는 상태의 뜻과 다음 조치를 확인한다.

## Requirements

### Requirement: 도움말은 현재 화면의 단원에서 열린다

웹은 도움말 단추를 누르면 현재 주소에 대응하는 메뉴 화면을 찾아 매뉴얼을 대화상자로 열어야 한다(SHALL).

#### Scenario: 현재 화면에서 연다

- **WHEN** 네트워크 화면에서 머리줄의 도움말을 누른다
- **THEN** 네트워크 단원이 선택되고 해당 그림과 설명을 보인다. 메뉴 화면을 찾지 못하면 대시보드 주소를 사용한다

#### Scenario: 이전 학습 주소로 들어온다

- **WHEN** `/learn?unit=networks#x`를 직접 연다
- **THEN** 기록을 `/?unit=networks#x`로 교체하고 매뉴얼을 열지 않는다. 매뉴얼은 별도 단원 주소나 읽음 진행률을 사용하지 않는다

### Requirement: 매뉴얼은 열 수 있는 화면만 목차에 싣는다

웹은 여덟 장에서 메뉴 화면을 찾고 `pageVisible`이 허용한 단원만 목차에 표시해야 한다(SHALL).

#### Scenario: 역할별 메뉴에서만 숨긴 화면

- **WHEN** 관리자가 조회자에게 네트워크 메뉴를 숨긴 뒤 조회자가 `/networks`를 열고 도움말을 누른다
- **THEN** 사이드바에는 네트워크가 없어도 목차에서 해당 단원을 선택하고 본문의 바로 가기 주소도 유지한다
- **AND** 매뉴얼은 여덟 장 56개 단원에서 접근할 수 있는 화면을 추린다. 메뉴 숨김 목록으로 다시 거르지 않는다

#### Scenario: 조회자에게 보이는 단원

- **WHEN** 기본 조회자 역할로 목차를 연다
- **THEN** 대시보드는 보이고 AI 도우미 설정 단원은 없다. 남은 단원이 없는 장은 숨기되 원래 장 번호는 유지한다

#### Scenario: 단원 목록에 없는 화면

- **WHEN** 현재 화면이 매뉴얼에 없거나 권한으로 걸러져 목록에서 빠졌다
- **THEN** 볼 수 있는 첫 단원을 연다. 단원이 하나도 없으면 본문을 그리지 않는다

### Requirement: 검색은 장 제목과 단원 이름과 본문을 함께 살핀다

웹은 공백으로 나눈 검색어가 모두 포함된 단원을 대소문자 구분 없이 찾아야 한다(SHALL).

#### Scenario: 설명으로 찾는다

- **WHEN** 제목에는 없고 도움말 본문에 있는 단어로 검색한다
- **THEN** 장 제목·단원 이름·무엇·언제·동작 방식·주의 문구를 검사한 결과가 목차에 반영된다

#### Scenario: 일치하는 단원이 없다

- **WHEN** 어떤 단원에도 없는 단어를 입력한다
- **THEN** 검색 결과가 없다는 안내를 표시하고 목차의 단원 단추를 숨긴다. 이미 선택한 본문은 유지한다

### Requirement: 매뉴얼은 화면 안내의 그림과 설명을 함께 쓴다

웹은 선택한 단원의 제목과 장 목표, 있는 그림·본문·시작 단계와 해당 화면으로 가는 링크를 보여야 한다(SHALL).

#### Scenario: 같은 안내를 읽는다

- **WHEN** 그림이 있는 단원을 연다
- **THEN** 화면 안내와 같은 주제의 그림과 설명을 쓰고 해당 메뉴로 가는 링크를 보인다

#### Scenario: 해당 화면으로 간다

- **WHEN** 본문의 화면 링크를 일반 클릭한다
- **THEN** 목적지로 이동하며 매뉴얼을 닫는다. Ctrl이나 Meta를 누른 클릭에서는 본문의 닫기 처리를 건너뛴다

### Requirement: 단원을 바꿀 때는 권한을 적용한 전체 순서를 따른다

웹은 목차에서 고른 단원으로 이동하고 이전·다음 단추는 검색 전의 전체 허용 단원 순서로 연결해야 한다(SHALL).

#### Scenario: 앞뒤로 이동한다

- **WHEN** 처음이나 마지막이 아닌 단원에서 다음을 누른 뒤 이전을 누른다
- **THEN** 원래 단원으로 돌아온다. 첫 단원에는 이전 단추가 없고 마지막에는 다음 단추가 없다

#### Scenario: 검색 결과에서 이동한다

- **WHEN** 검색 결과로 목차를 좁힌 뒤 다음 단원을 연다
- **THEN** 검색에서 제외된 단원도 권한이 있으면 순서에 포함한다. 단원 이동 중에는 매뉴얼을 닫지 않는다

### Requirement: 상태에 설명이 있으면 포인터와 키보드로 읽을 수 있다

웹은 설명을 받은 상태 칩과 설명 글에 점선 밑줄을 긋고 초점과 보조 기술용 설명을 연결해야 한다(SHALL).

#### Scenario: 상태가 뜻하는 것을 확인한다

- **WHEN** 설명이 있는 칩에 포인터를 올린다
- **THEN** 설명이 뜬다. 열기 전에도 `tabindex=0`과 `aria-describedby`로 숨은 설명을 연결한다

#### Scenario: 서랍이 상태 칩에 초점을 준다

- **WHEN** 대화상자 밖에서 안으로 처음 초점이 옮겨 온다
- **THEN** 자동으로 설명이 뜨지 않는다. 안의 다른 단추로 옮겼다가 키보드로 돌아오면 열린다

#### Scenario: 원격 연결이나 복구 검사가 끝나지 않았다

- **WHEN** 연결할 수 없는 원격에 오류와 확인 시각이 모두 없다
- **THEN** 대기 설명을 쓴다. 둘 중 하나가 있으면 연결 실패를 설명하고 오류가 없으면 `—`를 넣는다
- **AND** 복구 검사는 `pending`·`failed`·`cancelled`·`kept`에 상태 설명을 더한다. 설명 문구를 읽지 못하면 설명만 비운다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 도움말은 현재 화면의 단원에서 열린다 | `web/src/guide/manualEntry.tsx::ManualButton` `web/src/guide/manualEntry.tsx::ManualHost` `web/src/guide/manualEntry.tsx::openManual` `web/src/layout/nav.ts::LEGACY_REDIRECTS` `web/src/layout/Redirect.tsx` `web/src/guide/path.ts` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/guide/Manual.test.tsx` | 시험 |
| 매뉴얼은 열 수 있는 화면만 목차에 싣는다 | `web/src/guide/Manual.tsx::Manual` `web/src/guide/path.ts::CHAPTERS` `web/src/layout/nav.ts::pageVisible` `web/src/guide/Manual.tsx` `web/src/layout/menuGate.ts` | `web/src/guide/Manual.test.tsx` | 시험 |
| 검색은 장 제목과 단원 이름과 본문을 함께 살핀다 | `web/src/guide/Manual.tsx::Manual` | `web/src/guide/Manual.test.tsx` | 시험 |
| 매뉴얼은 화면 안내의 그림과 설명을 함께 쓴다 | `web/src/guide/Manual.tsx::Lesson` `web/src/guide/PageGuide.tsx::GuideSteps` `web/src/guide/PageGuide.tsx::TopicPart` `web/src/guide/manualEntry.tsx::closeManual` | `web/src/guide/Manual.test.tsx` | 시험 |
| 단원을 바꿀 때는 권한을 적용한 전체 순서를 따른다 | `web/src/guide/Manual.tsx::Manual` `web/src/guide/Manual.tsx::Lesson` `web/src/guide/manualEntry.tsx::openManual` | `web/src/guide/Manual.test.tsx` | 시험 |
| 상태에 설명이 있으면 포인터와 키보드로 읽을 수 있다 | `web/src/components/Hint.tsx::Hint` `web/src/components/Hint.tsx::skipOpeningFocus` `web/src/components/StatusChip.tsx::StatusChip` `web/src/stateHints/stateHint.tsx::stateHint` `web/src/remotes/unreachableHint.tsx::unreachableHint` `web/src/backups/recovery/checkHint.tsx::checkHint` | `web/src/components/base.test.tsx` | 시험 |

## 확인 메모

- **1100a375 대조** — 옛 주소의 질의와 해시 보존, 접근 권한과 메뉴 숨김의 차이를 대조했다. 조회자의 메뉴와 목차는 모의 웹 시험으로 확인했다. 이전 읽음 기록은 사용하지 않는다.

- **계보** — 계획 198에서 만든 학습 경로는 `439f0bb0` 검토 이후 계획 200에서 매뉴얼로 바뀌었다. 옛 주소는 홈으로 연결한다. 과거 학습 진행률과 읽음 표시에 대한 검증 기록은 [이전 검토](../../revision-439f0bb0.md)에 남겼다.
- **문서와 코드의 차이** — `docs/guide/web-ui.md`의 현재 화면 선택과 검색, 권한 조건을 대조했다. 장 번호와 이전·다음 단원의 선택 기준은 코드에서 추가로 확인했다.
- **시험이 없는 시나리오** — 빈 목차, 검색 뒤의 이전·다음 이동과 Ctrl·Meta 클릭, 상태 설명을 불러오지 못한 경우는 코드 대조다.
- **다루지 않는 것** — 역할별 메뉴 표시와 화면 안내 접기는 `web-shell`에서 다룬다.
- **남은 의문** — Q-2040의 학습 진도 표시는 사라졌다. 목차의 `pageVisible`과 메뉴의 `visibleItems`는 역할별 숨김과 기능 조건 적용 범위가 다르다. 실제 역할과 클러스터 조합은 따로 확인해야 한다.
