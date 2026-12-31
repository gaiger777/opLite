# screen-learning

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 web · 계보 계획 116, 161, 195, 198, 200, 201 · 안내서 `docs/guide/web-ui.md`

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

웹은 내 역할을 첫 단원에 두고 여덟 장의 화면 후보 중 접근을 허용한 화면에서 현재 전역 역할에 숨긴 메뉴의 단원을 제외해야 한다(SHALL).

#### Scenario: 역할별 메뉴에서만 숨긴 화면

- **WHEN** 관리자가 조회자에게 네트워크 메뉴를 숨긴 뒤 조회자가 `/networks`를 열고 도움말을 누른다
- **THEN** 주소로 네트워크는 열리지만 목차에는 그 단원이 없고 내 역할을 읽게 된다
- **AND** 화면 후보 56개에는 버킷 `/buckets`과 통합한 역할·권한 `/settings/roles`가 있다. 예전 고급 권한과 역할별 메뉴를 별도 단원으로 두지 않는다

#### Scenario: 조회자에게 보이는 단원

- **WHEN** 기본 조회자 역할로 목차를 연다
- **THEN** 대시보드는 있고 AI 도우미 설정과 전체 클러스터, 보안 패치는 없다. 빈 장은 빼고 남은 장에 1부터 연속 번호를 붙인다. 내 역할에는 번호가 없다

#### Scenario: 단원 목록에 없는 화면

- **WHEN** 현재 화면이 매뉴얼에 없거나 권한으로 걸러져 목록에서 빠졌다
- **THEN** 요청한 메뉴 화면의 단원이 목차에 없으면 내 역할을 연다

### Requirement: 내 역할은 기본 역할과 추가 권한을 구분한다

웹은 내 역할 단원에서 전역 역할로 가능한 일과 제한되는 일을 설명하고 기본 역할에 없는 권한을 어느 곳에서든 받았으면 그 이름을 별도로 보여야 한다(SHALL).

#### Scenario: 조회자가 첫 단원을 읽는다

- **WHEN** 조회자가 목차의 첫 단원을 선택한다
- **THEN** 조회자의 가능한 작업과 제한되는 작업, 추가 권한을 요청하는 방법을 보인다. 관리자는 요청 방법을 생략한다

#### Scenario: 리소스에 추가 권한을 받았다

- **WHEN** 조회자가 특정 VM에만 `vm.power`를 받아 내 역할 단원을 연다
- **THEN** 전역 역할의 안내와 함께 추가로 부여된 권한에 전원 동작을 표시한다. 전역 역할이 `none`이면 권한을 받은 폴더와 리소스에 관한 설명을 쓴다

### Requirement: 검색은 장 제목과 단원 이름과 본문을 함께 살핀다

웹은 공백으로 나눈 검색어가 모두 포함된 단원을 대소문자 구분 없이 찾아야 한다(SHALL).

#### Scenario: 설명으로 찾는다

- **WHEN** 제목에는 없고 도움말 본문에 있는 단어로 검색한다
- **THEN** 장 제목·단원 이름·무엇·언제·동작 방식·주의 문구를 검사한 결과가 목차에 반영된다

#### Scenario: 일치하는 단원이 없다

- **WHEN** 어떤 단원에도 없는 단어를 입력한다
- **THEN** 검색 결과가 없다는 안내를 표시하고 목차의 단원 단추를 숨긴다. 이미 선택한 본문은 유지한다

### Requirement: 매뉴얼은 화면 안내의 그림과 설명을 함께 쓴다

웹은 선택한 화면 단원의 제목과 장 목표, ⓘ 패널과 공통인 설명과 해당 화면으로 가는 링크를 보여야 한다(SHALL).

#### Scenario: 같은 안내를 읽는다

- **WHEN** 그림이 있는 단원을 연다
- **THEN** 화면 안내와 같은 주제의 그림과 설명을 쓰고 해당 메뉴로 가는 링크를 보인다

#### Scenario: 해당 화면으로 간다

- **WHEN** 본문의 화면 링크를 일반 클릭한다
- **THEN** 목적지로 이동하며 매뉴얼을 닫는다. Ctrl이나 Meta를 누른 클릭에서는 본문의 닫기 처리를 건너뛴다

### Requirement: 화면 설명은 현재 권한으로 구역을 선택한다

웹은 ⓘ 패널과 매뉴얼에서 주제별 작업 권한을 어디에서든 가진 권한과 대조해 조회 전용 설명 또는 일반 설명을 고르고 부족한 권한이 있으면 표시해야 한다(SHALL).

#### Scenario: 볼륨을 조회만 한다

- **WHEN** `storage.allocate`가 없는 조회자가 볼륨의 설명을 읽는다
- **THEN** 그림 다음에 조회 전용이라는 표시와 없는 권한, 관리자에게 요청하는 방법을 보인다. 개요·확인할 것·동작 방식을 표시하고 사용 시기·예·주의·시작 단계를 생략한다

#### Scenario: 일부 작업만 가능하다

- **WHEN** 기본 운영자가 VM 설명을 읽는다
- **THEN** 가능한 작업에 `vm.create`, 권한이 없는 작업에 `vm.export`가 해당하는 이름을 보인다. 일반 설명은 개요·사용 시기·동작 방식·예·주의·시작 단계 중 있는 부분을 쓴다
- **AND** 버킷은 `storage.allocate`와 `bucket.keys`를 각각 확인한다. 한 곳에서만 부여받은 권한도 설명을 고를 때 포함한다

#### Scenario: 권한 안내가 필요하지 않다

- **WHEN** 모든 작업 권한이 있는 관리자가 볼륨의 설명을 보거나 주제별 작업 권한을 지정하지 않은 화면을 연다
- **THEN** 별도 권한 안내 없이 일반 설명을 표시한다. 시작 단계의 목록 판정과 링크는 `web-shell`에서 다룬다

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
| 도움말은 현재 화면의 단원에서 열린다 | `web/src/guide/manualEntry.tsx::ManualButton` `web/src/guide/manualEntry.tsx::ManualHost` `web/src/guide/manualEntry.tsx::openManual` `web/src/layout/nav.ts::LEGACY_REDIRECTS` `web/src/layout/Redirect.tsx::Redirect` `web/src/guide/path.ts::CHAPTERS` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/guide/Manual.test.tsx` | 시험 |
| 매뉴얼은 열 수 있는 화면만 목차에 싣는다 | `web/src/guide/Manual.tsx::Manual` `web/src/guide/path.ts::CHAPTERS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/menuGate.ts::useMenuGate` | `web/src/guide/Manual.test.tsx` | 시험 |
| 내 역할은 기본 역할과 추가 권한을 구분한다 | `web/src/guide/Manual.tsx::RoleLesson` `web/src/auth/permissions.ts::builtinPrivileges` `web/src/auth/permissions.ts::Permissions` | `web/src/guide/Manual.test.tsx` | 시험 |
| 검색은 장 제목과 단원 이름과 본문을 함께 살핀다 | `web/src/guide/Manual.tsx::Manual` | `web/src/guide/Manual.test.tsx` | 시험 |
| 매뉴얼은 화면 안내의 그림과 설명을 함께 쓴다 | `web/src/guide/Manual.tsx::Lesson` `web/src/guide/PageLesson.tsx::PageLesson` `web/src/guide/PageLesson.tsx::TopicPart` `web/src/guide/manualEntry.tsx::closeManual` | `web/src/guide/Manual.test.tsx` `web/src/guide/PageLesson.test.tsx` | 시험 |
| 화면 설명은 현재 권한으로 구역을 선택한다 | `web/src/guide/access.ts::PAGE_PRIVILEGES` `web/src/guide/access.ts::pageAccess` `web/src/guide/PageLesson.tsx::AccessNote` `web/src/guide/PageLesson.tsx::PageLesson` `web/src/guide/Manual.tsx::Lesson` `web/src/auth/permissions.ts::Permissions` | `web/src/guide/PageLesson.test.tsx` | 시험 |
| 단원을 바꿀 때는 권한을 적용한 전체 순서를 따른다 | `web/src/guide/Manual.tsx::Manual` `web/src/guide/Manual.tsx::Turn` `web/src/guide/manualEntry.tsx::openManual` | `web/src/guide/Manual.test.tsx` | 시험 |
| 상태에 설명이 있으면 포인터와 키보드로 읽을 수 있다 | `web/src/components/Hint.tsx::Hint` `web/src/components/Hint.tsx::skipOpeningFocus` `web/src/components/StatusChip.tsx::StatusChip` `web/src/stateHints/stateHint.tsx::stateHint` `web/src/remotes/unreachableHint.tsx::unreachableHint` `web/src/backups/recovery/checkHint.tsx::checkHint` | `web/src/components/base.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 198의 학습 경로는 계획 200에서 매뉴얼로 바뀌고 계획 201에서 내 역할과 권한별 설명이 추가됐다. 과거 진도 표시는 [이전 검토](../../revision-439f0bb0.md)에 있다(`Q-2040`).
- **문서와 코드의 차이** — `docs/guide/web-ui.md`의 본문 검색은 실제로 장·단원 제목과 네 구역에 한정된다. 계획 201에서 추가한 조회 전용 설명과 목차 조건의 차이는 아래에 적었다.
- **시험이 없는 시나리오** — 옛 주소, 숨긴 메뉴와 내 역할 대체, 장 번호 재배정, 추가 권한 및 전역 역할 없음, 버킷 권한과 화면별 권한 미지정, 검색 뒤 이전·다음 이동과 Ctrl·Meta 클릭, 상태 설명을 읽지 못한 경우는 코드 대조다.
- **다루지 않는 것** — 메뉴와 제목 옆 ⓘ, 시작 단계와 칸 단위 도움말은 `web-shell`에서 다룬다.
- **남은 의문**
  - 결함 의심 `Q-2055` (모의 재현) — 조회자의 볼륨 설명에는 ‘사용량’이 보이지만 검색은 이 말이 든 `view`를 빼고 표시하지 않는 `caution`의 ‘삭제하면’을 포함한다. 보이는 문구와 검색 결과가 다를 수 있다(`web/src/guide/Manual.tsx::Manual`, `web/src/guide/PageLesson.tsx::PageLesson`, `web/src/help/i18n/ko.json::helpInfo.volumes.page`).
  - 결함 의심 `Q-2056` (목차 모의 확인) — 목차는 왼쪽 메뉴에서 열 수 있는 화면만 둔다는 주석과 달리 `pageVisible`과 역할별 숨김만 적용한다. 레이블을 단 VM이 없어도 `/kubernetes`, 계량을 모르는 노드가 있어도 `/usage`가 남을 수 있다. 두 메뉴에 둔 `itemPresent` 조건을 목차에서는 보지 않는다(`web/src/guide/Manual.tsx::Manual`, `web/src/layout/nav.ts::GROUPS`, `web/src/layout/nav.ts::visibleItems`, `web/src/layout/nav.ts::itemPresent`).
