# 계획 133: 인프라 지도 실시간 진행(HA 복구·HA 검사·최적 배치) — 계획

설계: [2026-12-18-plan133-live-ops-map-design.md](../specs/2026-12-18-plan133-live-ops-map-design.md)

1. `ops.ts` 순수 셈(`liveOps`·`withOps`) + `ops.test.ts` → 확인: vitest 초록
2. 지도에 얹기: `MapMove`/`MapLink` 종류 `op`, 노드 꼬리표 `op`, 화살표 색·글, 서랍의 `op` 화살표 → 확인: model·labels·MapScene DOM 시험
3. `OpsStrip.tsx`(늦은 조각): Task·시계·배치 기억 → `onOps`, 띠 그리기 + DOM 시험 → 확인: vitest 초록
4. `InfraMap.tsx`에 붙이기(그림 뒤 받기, 줄 누르기 → 맞추기·서랍) → 확인: ClusterMapPage 시험, 성능 시험, 조각 크기 ≤ 26 KiB
5. 문구 en·ko(지도 문구 조각), 문서(web-ui 지도 절, docs/index.md)
6. 보안 검토를 설계 §4.1에, typecheck·lint·prettier·vitest → 병합

## 결과

- 모두 끝남(2026-12-18). 서버 변경 없음.
- 시험: `ops.test.ts` 8, `OpsStrip.test.tsx` 3, `MapScene.dom.test.tsx`에 실시간 작업 그림 1, `ClusterMapPage.test.tsx`에 띠 → 노드 서랍 1.
  `src/clusterMap` 전체·성능 시험(`test:perf`) 초록.
- 조각 크기(gzip): `InfraMap` 25.93 → 26.32 kB(예산 26,624바이트 안), 늦은 조각 `OpsStrip` 2.86 kB.
- 화면 찍기: 모의 서버 E2E가 없어(E2E는 진짜 opld) 하지 않음. 실험실 배포 안 함.
