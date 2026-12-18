# 계획 134: 인프라 지도 네트워크 층 — 레일 색·포트 줄무늬·가려지지 않는 선 길

설계: [2026-12-18-plan134-map-network-design.md](../specs/2026-12-18-plan134-map-network-design.md)

## 할 일

1. 레일 색 토큰(`index.css` `--rail-1..8`, 두 테마) + `colors.ts` `RAIL_COLORS`/`netPaths.ts` `NET_RAILS` → 확인: `colors.test.ts`
   (두 테마 3:1, 두 표 같음).
2. 배치(`layout.ts`): `PortItem.rails`, `RailItem.color`·`nets`, `RailWire`의 `lane`(줄 앞 길 y, 앞줄은 null)·`trunk`·`color`,
   `laneExtra`(줄 앞 틈 넓힘), 판 오른쪽 줄기 몫, 계단 레일, 레일 이름 글 범위 → 확인: `layout.route.test.ts`(1·4·9·24·64노드 ×
   1·3·8레일: 선의 모든 점이 블록 바닥 밖이고 화면에서 블록·쌓인 타일에 가려지지 않음, 선은 포트 줄무늬에서 나가 레일 띠 뒤
   가장자리에서 끝남, 줄기는 앞 레일 끝보다 오른쪽, 레일마다 길·줄기가 다름), `layout.net.test.ts`.
3. 경로(`netPaths.ts`): `wireGeometry`(토막·버스·이음 점), `wirePieces`, `litPieces`, `WIRE_ALL`·`wiresShown`, 레일 색마다 띠,
   포트 줄무늬 → 확인: 줄무늬·크기 규칙·밝힘 시험(`layout.route.test.ts`).
4. 그림(`netUi.tsx`): 바닥 묶음(밝히면 35%) + 밝힌 선 묶음, 레일 이름을 레일 왼쪽 밖으로, 포트 카드 레일 줄, 레일 카드 색 견본·포트;
   `MapScene`의 밝힘 선 경로를 늦은 조각으로 옮김 → 확인: `MapScene.dom.test.tsx`(원소 수 = 셈, 고른 레일의 선·포트 둘레·흐림).
5. 글: 레일 이름 "vmbr0 · lan, v100 (VLAN 100)"(`InfraMap.tsx`), 포트 읽기 글에 "레일 vmbr0"(`labels.ts`), 범례 레일마다 색·이음 점
   (en·ko) → 확인: `labels.test.ts`, `ClusterMapPage.test.tsx`.
6. 화면 찍기(랩 2노드×1레일, 9노드×3레일 + 어둠 + 밝힘, 32노드×8레일 + 밝힘) → `opLite-wt/shots-p134/`.
7. typecheck·lint·prettier·vitest(clusterMap)·perf·빌드 조각 크기, 보안 검토(설계 §보안), 안내서·목록.

## 결과

- 모든 할 일 끝. 화면: `shots-p134/lab-2n-1r.png`, `9n-3r.png`, `9n-3r-dark.png`, `9n-3r-lit-rail.png`, `32n-8r.png`,
  `32n-8r-lit-rail.png`.
