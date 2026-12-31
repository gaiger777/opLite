# screen-learning

> 기준 main `439f0bb0` (2026-12-31) · 도메인 web · 계보 계획 116, 161, 198 · 안내서 `docs/guide/web-ui.md`

## Purpose

처음 쓰는 사람은 메뉴 화면별로 그림과 설명을 읽고 해당 화면에서 직접 작업한다. 웹은 읽음 표시와 현재 자원 목록에서 확인한 실습 결과로 진행률을 계산한다. 작업 중 상태의 뜻이나 다음 조치는 설명이 달린 상태 글에서 확인한다.

## Requirements

### Requirement: 학습 목차에는 열 수 있는 단원만 남긴다

웹은 `/learn`에서 정해 둔 여덟 장의 순서를 유지하면서 메뉴 표에서 화면을 찾고 `pageVisible`을 통과한 단원만 보여야 한다(SHALL).

#### Scenario: 볼 수 없는 단원을 뺀다

- **WHEN** 기본 viewer가 학습 목차를 연다
- **THEN** 대시보드는 보이고 AI 도우미 설정 단원은 없다
- **AND** 남은 단원이 없는 장은 빼고 화면에 남은 장만 1부터 번호를 붙인다

#### Scenario: 같은 화면을 두 번 배우지 않는다

- **WHEN** 메뉴 표와 학습 목차를 대조한다
- **THEN** 단원 주소는 각각 메뉴에 있고 서로 다르다. `/patches`는 데이터 보호와 재해 복구, `/shares`는 확장과 자동화에 속한다

### Requirement: 주소에 지정한 단원이나 아직 마치지 않은 첫 단원을 연다

웹은 `unit`이 있으면 해당 단원을, 없으면 현재 목차에서 미완료인 첫 단원을 선택하고, 찾지 못하면 첫 단원을 열어야 한다(SHALL).

#### Scenario: 첫 방문과 다시 방문

- **GIVEN** 완료한 단원이 없다
- **WHEN** `/learn`에서 대시보드의 다음 단원으로 간 뒤 `/learn`을 다시 연다
- **THEN** 노드가 열린다. 대시보드에는 완료 표시가 있다

#### Scenario: 직접 지정한다

- **WHEN** `/learn?unit=networks`를 연다
- **THEN** 앞에 미완료 단원이 있어도 네트워크를 선택한다
- **AND** `/`의 단원 이름은 `home`이고 `/networks/topology`는 `networks-topology`다. 없는 이름과 권한으로 빠진 이름은 첫 단원으로 돌아간다

### Requirement: 단원은 메뉴와 같은 도움말을 읽고 실습할 화면으로 잇는다

웹은 선택한 단원의 장 목표와 해당 주제의 그림·설명·시작 단계를 보이고 “화면에서 실행하기”를 그 메뉴의 주소로 연결해야 한다(SHALL).

#### Scenario: 대시보드에서 시작한다

- **WHEN** 대시보드 단원을 연다
- **THEN** 대시보드 그림과 `/`로 가는 링크가 보인다. 학습 화면 자체의 안내는 겹쳐 그리지 않는다
- **AND** 설명은 무엇·언제·동작 방식·주의 순으로 있는 부분만 보이고, 시작 단계가 없으면 그 구역도 빠진다

#### Scenario: 흐름을 읽는다

- **WHEN** 한국어 또는 영어로 흐름 그림이 있는 단원을 연다
- **THEN** 칸들을 왼쪽부터 화살표로 이어 그리고 이름이 있는 화살표는 그 글도 보인다. 그림에는 대체 설명이 있다

### Requirement: 실습 완료는 현재 목록으로 판정한다

웹은 시작 단계가 하나 이상이고 각 단계의 목록을 읽을 권한이 있으며 조회에 성공해 모든 조건을 만족하면 그 단원을 자동 완료로 세어야 한다(SHALL).

#### Scenario: 하나의 풀로 두 단계를 마친다

- **WHEN** 스토리지 풀 목록에 공유 풀이 하나 있다
- **THEN** 풀 생성과 공유 풀 선택을 모두 마친 것으로 센다. 공유 풀이 사라지고 읽음 표시도 없으면 완료에서 빠진다

#### Scenario: VM을 만들었다

- **WHEN** 풀과 네트워크, 이미지 또는 ISO가 있고 템플릿 이외의 VM이 있다
- **THEN** 네 목록을 읽어 조건을 확인한 뒤 가상 머신 단원을 완료로 센다
- **AND** 네트워크 단원은 네트워크와 보안 그룹을 모두 확인해야 한다. 조회 대기·실패나 읽기 권한 부족은 자동 완료로 세지 않는다

### Requirement: 읽음 표시와 실습을 합쳐 단원마다 한 번만 센다

웹은 사용자별 `learn.read`에 담긴 알려진 단원과 실습 완료 단원의 합집합 중 현재 목차에 있는 것만 장별·전체 진행률에 반영해야 한다(SHALL).

#### Scenario: 다음 단원으로 간다

- **WHEN** 아직 실습을 마치지 않은 단원에서 다음을 누른다
- **THEN** 현재 단원을 읽음으로 남기고 목차의 다음 단원으로 간다. 마지막 단원에는 다음 링크가 없다
- **AND** 단원 이름은 `opl.<사용자>.learn.read`에 쉼표로 이어 쓴다. `home,not-a-unit`에서 읽어 오는 단원은 `home`뿐이다

#### Scenario: 실습과 읽음 표시를 구별한다

- **WHEN** 실습을 마치지 않은 단원의 읽음 표시를 켜거나 해제한다
- **THEN** 해당 표시와 진행률이 바뀐다. 실습으로 완료된 단원에는 이 단추를 두지 않고 다음을 눌러도 읽음 표시를 추가하지 않는다
- **AND** `unit` 없이 연 화면은 진행률이 바뀌면 아직 마치지 않은 첫 단원을 다시 고른다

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
| 학습 목차에는 열 수 있는 단원만 남긴다 | `web/src/App.tsx` `web/src/guide/path.ts::CHAPTERS` `web/src/guide/LearnPage.tsx::LearnPage` `web/src/layout/nav.ts::pageVisible` | `web/src/guide/LearnPage.test.tsx` `web/src/guide/PageGuide.test.tsx` | 시험 |
| 주소에 지정한 단원이나 아직 마치지 않은 첫 단원을 연다 | `web/src/guide/steps.ts::guideId` `web/src/guide/LearnPage.tsx::LearnPage` | `web/src/guide/LearnPage.test.tsx` | 시험 |
| 단원은 메뉴와 같은 도움말을 읽고 실습할 화면으로 잇는다 | `web/src/guide/LearnPage.tsx::Lesson` `web/src/guide/PageGuide.tsx::TopicPart` `web/src/guide/PageGuide.tsx::GuideSteps` `web/src/help/HelpText.tsx::HelpText` `web/src/help/diagrams/Flow.tsx::FlowDiagram` | `web/src/guide/LearnPage.test.tsx` `web/src/guide/PageGuide.test.tsx` | 시험 |
| 실습 완료는 현재 목록으로 판정한다 | `web/src/guide/LearnPage.tsx::useStepsDone` `web/src/guide/steps.ts::GUIDE_STEPS` | — | 코드 |
| 읽음 표시와 실습을 합쳐 단원마다 한 번만 센다 | `web/src/guide/LearnPage.tsx::useRead` `web/src/guide/LearnPage.tsx::LearnPage` `web/src/guide/LearnPage.tsx::Lesson` `web/src/lib/prefs.ts::writeUserPref` | `web/src/guide/LearnPage.test.tsx` | 시험 |
| 상태에 설명이 있으면 포인터와 키보드로 읽을 수 있다 | `web/src/components/Hint.tsx::Hint` `web/src/components/Hint.tsx::skipOpeningFocus` `web/src/components/StatusChip.tsx::StatusChip` `web/src/stateHints/stateHint.tsx::stateHint` `web/src/remotes/unreachableHint.tsx::unreachableHint` `web/src/backups/recovery/checkHint.tsx::checkHint` | `web/src/components/base.test.tsx` | 시험 |

## 확인 메모

- **계보**
  - `docs/superpowers/specs/2026-12-30-plan198-learn-by-screen-design.md`의 학습 경로와 `docs/guide/web-ui.md`의 클라우드 배우기를 화면과 대조했다.
- **문서와 코드의 차이**
  - 안내서의 장 순서는 구현과 같다. 화면 안내에서 보이는 장 안의 번호는 `web/src/guide/path.ts::placeInPath`가 권한 필터 전 전체 단원으로 계산한다. 학습 목차의 분모는 `web/src/guide/LearnPage.tsx::LearnPage`가 권한을 적용한 뒤 센다.
- **시험이 없는 시나리오**
  - 빈 장 제거, 없는 단원, 설명 순서, 마지막 단원, 읽음 해제와 자동 선택 변경, 상태별 설명 문구·수신 실패는 코드로 확인했다. 실습 시험은 공유 풀이 있어도 완료 수 1과 2를 모두 허용한다.
- **다루지 않는 것**
  - 메뉴와 화면별 안내 접기·도움말 패널은 `web-shell`, 개인 설정 동기화는 `user-preferences`에서 다룬다.
- **남은 의문**
  - `web/src/guide/LearnPage.tsx::LearnPage`는 화면의 권한만 확인한다. `web/src/layout/nav.ts::visibleItems`가 메뉴에서 숨긴 사용량이나 쿠버네티스도 단원에는 남을 수 있다. 해당 기능이 없는 클러스터의 동작은 직접 재현하지 않았다.
