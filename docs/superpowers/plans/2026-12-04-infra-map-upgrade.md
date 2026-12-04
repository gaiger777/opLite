# 화면 고도화 1 — 화면 오류 수정과 인프라 지도 고도화 (2026-12-04)

일정 12/3~12/7. 브랜치 `feat/infra-map`(main `87e0a0a0`, 계획 85-8 포함에서). 설계 보고서: `opLite-wt/infra-map-design.md`.
스크린샷은 git 밖 `opLite-wt/shots-infra-map/day1·day2·day3/`(찍기 도구는 같은 곳 `tools/`).

## 목표
1. 11/27에 고친 화면 오류 셋이 다시 생기지 않았는지 확인하고 전·후를 남긴다.
2. 지도에서 노드·VM 상태, 자원 사용, 장애를 한눈에 본다.
3. VM 100개 넘는 노드도 확대 단계마다 읽히고 빠르게 그린다.

## 1일차 — 화면 오류 셋 다시 보기

정한 것: 사용자에게 묻지 않았다. 85-8에서 휴대폰 아래 메뉴 막대가 카드를 가리지 않음을 재 두었으므로 (a)는 지도 글로 본다.

찍기: 고친 커밋 바로 앞을 빌드(`vite build`)해 "전", 이 브랜치를 "후"로. `vite preview`의 `/api`는 실험실 opld(읽기 전용 — GET 말고
모두 막음)로 넘기고, 지도는 `page.route`로 가짜 `bigCluster(6,12,2)`(watch는 사건 없음)를 준다. 헤드리스 Chromium의 스크롤바
숨김을 꺼서(`--hide-scrollbars` 뺌) 스크롤바가 실제로 그려지게 했다.

| 오류 | 고친 커밋 | "전" 빌드 | 결과 |
|---|---|---|---|
| (a) 지도 그림이 글을 가림 | `d0a45a7b` | `eb11f9ed` | 다시 안 생김. 전: 판 이름 "z1 · 노드 3개"가 n3 블록에 걸림. 후: 이름·꼬리표가 글 층(모든 그림 뒤)에 있고 판 이름이 노드 글을 비켜 감 (`map-*-before/after.png`, 1920·390, 확대 `map-zoom-1920-*`) |
| (b) 탭 옆 스크롤바 | `e43c6d83` | `a847cadd` | 다시 안 생김. 아래 표 |
| (c) 차트에 마우스를 올려도 값이 안 나옴 | `eb11f9ed` | `e43c6d83` | 다시 안 생김. 전: 풍선 없음(`[data-slot=chart-tooltip]` 0). 후: 1920·390 모두 "시각 · CPU 2.5 %" 풍선 (`chart-*`) |

(b) 잰 값(노드 상세 `/nodes/svc01`, VM 상세 `/vms/test-vm`, 노드 목록 `/nodes`; `sby` = 세로 스크롤바 폭, `doc` = 문서 가로 넘침):

| 폭 | 전 | 후 |
|---|---|---|
| 1920 | 영역 탭 `<nav>` 세로 넘침 1px → 세로 스크롤바 15px(세 화면 모두) | 스크롤바 0, 탭 줄 가로 넘침 0 |
| 1024 | 같음(15px) | 스크롤바 0, 가로 넘침 0 |
| 390 | 세로 15px + 가로 스크롤바 15px(영역 탭 68~83px 넘침), VM 상세 문서 92px 넓어짐 | 스크롤바 0, 문서 0, 탭 5 + "더 보기" |

탭 줄(`role=tablist`)의 세로 1px(트리거 밑줄)은 `overflow-y-hidden`이 잘라 스크롤바가 생기지 않는다(85-8 `DetailTabsList`가 탭
줄을 `div.flex` 안으로 옮긴 뒤에도 같음). 시험: `DetailTabsList.test.tsx` — 휴대폰(더 보기 있음)·넓은 화면 모두 탭 줄 넘침 0
(클래스 + 잰 값), "더 보기"는 탭 줄 밖 `flex-none`, 감싼 줄 `min-w-0 max-w-full`.

코드 변경: 없음(시험만).

## 2일차 — 상태·사용량·장애를 한눈에

빈 곳(설계 §2): 하드웨어 이상은 카드·화면 읽기 글에만, 펜스 확인 실패·준비 안 된 풀은 레이어(HA·스토리지)를 켜야만 보였고,
"문제만" 거르기가 이 셋을 빼먹었다. 요약 단계에는 CPU·메모리 게이지가 없었다.

바꾼 것(`web/src/clusterMap`):
- `layout.ts` `NodeTag`에 `hardware`(`isHardwareBad` — 주의·위험, 모름은 아님)·`fence`·`storage`(풀 준비 안 됨). 레이어와
  상관없이 늘 단다. 레이어를 켜면 지금처럼 빗금·둘레가 더해진다(`paths.ts` `nodeMarks`는 HA 레이어의 `fence` 꼬리표를 뺌).
- `MapScene.tsx`: 꼬리표 글·색(하드웨어 위험 = danger, 주의 = warning, 펜스·풀 = danger), 요약 단계 옆면 게이지
  (`SummaryGauges` — 왼쪽 메모리·오른쪽 CPU 채움을 경로 하나로, 색은 높은 쪽의 70·90% 문턱; 부하 레이어, 오프라인 아님).
  노드당 원소 +1(`nodeElements`), 100 노드 요약에서 +100.
- "문제만"(`problem()`): 하드웨어·펜스·풀 꼬리표도 문제.
- 카드(`MapCard`)에 "강제 차단 장치 확인 실패: 까닭", 화면 읽기 글(`labels.ts`)에 펜스 실패·준비 안 된 풀 이름.
- 범례 세 줄, i18n ko/en 짝(`label.fenceFailed`·`label.poolsDown`·`legend.tag*`·`tagPool`).

시험: `layout.test.ts`(꼬리표 — 하드웨어 모름은 꼬리표 없음), `paths.test.ts`(요약 게이지 셈, 레이어 꺼도 펜스·풀 꼬리표),
`MapScene.dom.test.tsx`(레이어 모두 꺼도 꼬리표 셋이 글 층에, 원소 수 = `elementCount`, `data-problem`), `MapCard.test.tsx`,
`labels.test.ts`(ko/en). `pnpm typecheck`·`lint` 통과, `vitest run` 278 파일 3560 시험 통과.

찍기(`day2/`, 전 = `9c95d4b9` 빌드, 후 = 이 커밋; 가짜 `faults.json` = 12 노드 중 n1 하드웨어 위험·n5 주의·n4 펜스 실패·n7 풀
준비 안 됨, 레이어는 기본 "부하"만):
- `faults-before/after-1920·390`: 전에는 네 노드가 멀쩡한 노드와 같아 보임. 후에는 "하드웨어 위험"·"하드웨어 주의"·"강제 차단
  장치 확인 실패"·"풀 준비 안 됨" 꼬리표.
- "문제만": 가짜 자료는 노드마다 실패 VM이 있어 전·후 모두 흐려지는 노드가 없다 — 그림 대신 DOM 시험(`data-problem`)으로 본다.
- `summary-30x150-*-1920`: 요약 단계 — 후에는 블록 옆면에 메모리·CPU 채움(높은 쪽 색).
