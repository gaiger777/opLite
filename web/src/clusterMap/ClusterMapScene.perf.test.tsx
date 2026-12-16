// 큰 클러스터의 예산(계획 70 §9.2): 100 노드 × 50 VM(5000 VM, 판 10개)의 배치 + 경로 시간과 단계마다 SVG 원소 수, 노드마다
// VM이 많은 20 노드 × 300 VM(계획 77-8 — 꺼진 VM 덩어리·촘촘한 격자).
// 원소 수는 그리기 없이 장면으로 센다(`elementCount`) — 화면(스테이지 2)이 같은 셈을 따르고 그린 DOM으로도 잰다.
// 지도 칸(`InfraMap` 조각) 크기 예산은 gzip 26 KiB(26,624바이트 — 계획 75 §4.2의 24 KiB에서 2026-12-07에 올림)이고 `vite build` 출력으로 잰다(이 시험 밖).
// 2026-11-27 화면 버그 고침(글 층)에서 25 KiB로 올렸던 것을 계획 77-8에서 되돌렸다: 범례·조작 안내(펼칠 때)와 가리키기
// 카드(그림을 그린 뒤)를 늦게 받는 조각으로 옮겨 24.19 kB.
// 화면 고도화 1 3일차(2026-12-04, 이 Mac): 30 노드 × 150 VM(4500 VM, 노드마다 촘촘한 격자) 배치 + 경로 13~14ms, 원소는
// 묶음 548 · 격자 512 · 자세히(화면 안 노드 셋에 이름) 887. 브라우저(Chromium, 1920 × 1080)에서 2초 끌기 동안 프레임 간격은
// 진행 문서(docs/superpowers/plans/2026-12-04-infra-map-upgrade.md 3일차)에.
import { boxBounds } from "@/components/iso/iso";
import { layoutCluster } from "@/clusterMap/layout";
import { aggregated, denseLevels, denseView } from "@/clusterMap/lod";
import { toModel } from "@/clusterMap/model";
import { netPaths } from "@/clusterMap/netPaths";
import { elementCount, scenePaths } from "@/clusterMap/paths";
import { bigCluster, physicalTopology } from "@/test/clusterMap";
import { budget } from "@/test/timing";

/** 이 Mac 기록의 예산(ms) — `pnpm test:perf`에서만 엄격하게([`budget`]). */
const BUDGET_MS = budget(30, 150);
/**
 * 노드당 VM 수백(계획 77-8)의 예산. 칸이 모두 한 층에 보여(위 층이 가리는 윗면이 없음) 같은 VM 수의 100 × 50보다 경로 글이
 * 1.4배 길다 — 이 Mac 혼자 20ms 안팎이고, 전체 시험을 함께 돌리면(작업자 여럿) 30ms를 넘는 때가 있어 따로 둔다.
 */
const BUSY_BUDGET_MS = budget(45, 150);

function build(input: ReturnType<typeof bigCluster>) {
  const scene = layoutCluster(toModel(input));
  return { scene, tiles: scenePaths(scene, "tiles") };
}

it("lays out 100 nodes × 50 VMs with merged paths within the time budget", () => {
  const input = bigCluster(100, 50, 10);
  build(input); // 데우기(JIT)
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    build(input);
    best = Math.min(best, performance.now() - t0);
  }
  expect(best).toBeLessThan(BUDGET_MS);
});

it("keeps the 100 × 50 picture within the element budget at every level of detail", () => {
  const { scene, tiles } = build(bigCluster(100, 50, 10));
  expect(scene.slabs).toHaveLength(10);
  expect(scene.tiles.size).toBe(100 * 50);
  const summary = elementCount(scene, scenePaths(scene, "summary"), "summary");
  const tiled = elementCount(scene, tiles, "tiles");
  const all = elementCount(scene, tiles, "tiles", [
    "load",
    "storage",
    "network",
    "ha",
    "recommendations",
  ]);
  expect(summary).toBeLessThan(1500);
  expect(tiled).toBeLessThan(3000);
  expect(all).toBeLessThan(4000);
  // 견줌: 타일마다 <g> + 다각형 셋이면 타일만 2만
  expect(tiled).toBeLessThan((100 * 50 * 4) / 6);
});

it("keeps a 20 × 20 picture within the detail budget", () => {
  const { scene, tiles } = build(bigCluster(20, 20, 4));
  expect(elementCount(scene, tiles, "detail")).toBeLessThan(2500);
});

/** 큰 클러스터의 물리 관계: 노드마다 포트 셋(본딩 둘 + underlay)·레일 둘, 열 노드 중 하나는 포트가 끊김 */
function withPhysical(input: ReturnType<typeof bigCluster>) {
  const down: Record<string, string[]> = {};
  input.nodes.forEach((n, i) => {
    if (i % 10 === 3) {
      down[n.name] = i % 20 === 3 ? ["eno1"] : ["eno1", "eno2", "eno3"];
    }
  });
  return { ...input, physical: physicalTopology(input.nodes, down) };
}

function buildNet(input: ReturnType<typeof withPhysical>) {
  const scene = layoutCluster(toModel(input), { rails: true });
  const tiles = scenePaths(scene, "tiles");
  netPaths(scene, "tiles");
  return { scene, tiles };
}

it("lays out 100 × 50 with the network layer (ports, rails) within the time budget", () => {
  const input = withPhysical(bigCluster(100, 50, 10));
  buildNet(input);
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    buildNet(input);
    best = Math.min(best, performance.now() - t0);
  }
  expect(best).toBeLessThan(BUDGET_MS);
});

it("keeps 100 × 50 with every layer and the network layer's ports and rails under 4,500 elements", () => {
  const { scene, tiles } = buildNet(withPhysical(bigCluster(100, 50, 10)));
  expect(scene.ports.size).toBe(100 * 3);
  expect(scene.rails.size).toBe(10 * 2);
  const layers = ["load", "storage", "network", "ha", "recommendations"] as const;
  const all = elementCount(scene, tiles, "tiles", [...layers]);
  const before = elementCount(layoutCluster(toModel(bigCluster(100, 50, 10))), tiles, "tiles", [
    ...layers,
  ]);
  expect(all).toBeLessThan(4500);
  // 포트·레일·선은 합친 경로라 노드 수에 따라 늘지 않는다(글과 장애 꼬리표만 노드마다)
  expect(all - before).toBeLessThan(200);
  const summary = elementCount(scene, scenePaths(scene, "summary"), "summary", [...layers]);
  expect(summary).toBeLessThan(2000);
});

it("lays out 20 nodes × 300 VMs (busy nodes: folded stopped VMs, dense grids) within the budgets", () => {
  const input = bigCluster(20, 300, 4);
  build(input);
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    build(input);
    best = Math.min(best, performance.now() - t0);
  }
  expect(best).toBeLessThan(BUSY_BUDGET_MS);
  const { scene, tiles } = build(input);
  // 노드마다 한 층, 꺼진 VM은 띠 하나
  for (const n of scene.nodes) {
    expect(n.grid!.layers).toBe(1);
    expect(n.grid!.cells.filter((c) => c.kind === "fold")).toHaveLength(1);
  }
  expect(elementCount(scene, scenePaths(scene, "summary"), "summary")).toBeLessThan(400);
  expect(elementCount(scene, tiles, "tiles")).toBeLessThan(1000);
  expect(elementCount(scene, tiles, "detail")).toBeLessThan(1000);
});

it("lays out 2 nodes × 1000 VMs (one dense grid each, nothing past +N) within the budgets", () => {
  const input = bigCluster(2, 1000, 1);
  build(input);
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    build(input);
    best = Math.min(best, performance.now() - t0);
  }
  expect(best).toBeLessThan(BUDGET_MS);
  const { scene, tiles } = build(input);
  for (const n of scene.nodes) {
    const cells = n.grid!.cells;
    expect(n.grid!.layers).toBe(1);
    expect(cells.filter((c) => c.kind === "fold")).toHaveLength(1);
    expect(cells.some((c) => c.kind === "more")).toBe(false);
  }
  // 펼친 노드(꺼진 VM도 칸)는 1000칸 모두 — DENSE_MAX 안
  const open = layoutCluster(toModel(input), { open: new Set([scene.nodes[0]!.key]) });
  expect(open.nodes[0]!.grid!.cells.filter((c) => c.kind === "vm")).toHaveLength(1000);
  expect(elementCount(scene, scenePaths(scene, "summary"), "summary")).toBeLessThan(100);
  expect(elementCount(scene, tiles, "tiles")).toBeLessThan(200);
  expect(elementCount(scene, tiles, "detail")).toBeLessThan(200);
  const openTiles = scenePaths(open, "tiles");
  expect(elementCount(open, openTiles, "detail")).toBeLessThan(200);
});

it("lays out 30 nodes × 150 VMs and keeps each per-node level within its element budget", () => {
  // 화면 고도화 1 3일차: VM이 많은 노드의 묶음(칸 < 6px) · 격자 · 이름(칸 ≥ 18px, 화면 안 노드만)
  const input = bigCluster(30, 150, 3);
  build(input);
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    build(input);
    best = Math.min(best, performance.now() - t0);
  }
  expect(best).toBeLessThan(BUDGET_MS);
  const { scene, tiles } = build(input);
  // 기본 타일 10px(칸 약 3.5px) — 30 노드 모두 묶음
  const agg = aggregated(denseLevels(scene, 10));
  expect(agg.size).toBe(30);
  const aggregate = elementCount(scene, scenePaths(scene, "tiles", agg), "tiles", ["load"], {
    agg,
    named: new Set(),
  });
  const grid = elementCount(scene, tiles, "tiles");
  // 자세히: 칸이 18px 넘게 확대하면 화면에는 노드 하나 남짓 — 그 노드만 이름
  const levels = denseLevels(scene, 60);
  const b = boxBounds(scene.nodes[0]!.box);
  const dense = denseView(scene, levels, aggregated(levels), "detail", {
    x: b.minX,
    y: b.minY,
    w: b.maxX - b.minX,
    h: b.maxY - b.minY,
  });
  expect(dense.named.size).toBeGreaterThan(0);
  const detail = elementCount(scene, tiles, "detail", ["load"], dense);
  expect(aggregate).toBeLessThan(800);
  expect(grid).toBeLessThan(1500);
  expect(detail).toBeLessThan(2500);
  expect(elementCount(scene, scenePaths(scene, "summary"), "summary")).toBeLessThan(800);
});
