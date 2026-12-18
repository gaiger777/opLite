# 계획 132: 네트워크 구성도 — 라우터 묶음 접기·초점 보기·"라우터 N개" 꼬리표·LB 빈 상태 글

설계: [2026-12-18-plan132-topology-scale-design.md](../specs/2026-12-18-plan132-topology-scale-design.md)

## 할 일

1. 배치(`vertical.ts`): `folds`·`autoFold`·`routersFrom` 선택, `GROUP_FOLD_AT` = 12, `group` 원소, 접힌 라우터의 네트워크·VM 수,
   펼친 첫 라우터 밑에 공유 네트워크 + `shared` 꼬리표 → 확인: `vertical.test.ts`(문턱 12·13, 라우터 하나, 고른 접기가 새 객체에도,
   단추 자리·화살표, 꼬리표와 감춘 라우터).
2. 초점(`vertical.ts`): `parseFocus`·`focusOf`·`focusGraph` → 확인: 라우터·네트워크·물리 네트워크·VM 이웃, 없는 대상은 null.
3. 그림(`VerticalScene.tsx`·`shapes.tsx`·`labels.ts`): 펼치기·접기 단추, 꼬리표, 과녁 표시, F·Esc 키, 접기 고름(전체·초점 따로),
   들어가고 나올 때 초점 옮기기, 읽어 주기 이름 → 확인: `TopologyPage.test.tsx`.
4. 화면(`TopologyPage.tsx`): `?focus=`, 위치 줄·요약·"전체로", 큰 그림 띠는 초점 보기에서 감춤 → 확인: 화면 시험 넷(접기·새로 읽기,
   F·Esc, 주소로 열기·목록, 볼 수 없는 대상).
5. LB 빈 상태 글(en·ko) → 확인: `LoadBalancersPage.test.tsx`.
6. 성능(`vertical.perf.test.tsx`): 50·10·1000 그대로(다 펼침), 저절로 접기, 라우터 40·네트워크 200·VM 2000 접음·펼침, 접힌 그림 원소 수.
7. 화면 찍기(랩 크기·라우터 40 접음·펼침·초점, 밝음·어둠) → `opLite-wt/shots-p132/`.
8. typecheck·eslint·prettier·vitest, 빌드 조각, 보안 검토(설계 §보안), 안내서·목록.

## 결과

- 모든 할 일 끝. 화면: `shots-p132/lab.png`(꼬리표), `lab-focus-network.png`, `40r-collapsed.png`(+ `-full`), `40r-expanded.png`
  (꼬리표·과녁 표시), `40r-focus-router.png`, `40r-focus-vm.png`, 각 `-dark`.
