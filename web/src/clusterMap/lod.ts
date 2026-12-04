// 자세히 보기 세 단계(계획 70 §9.2): 화면에서 타일 한 칸의 크기(px)와 VM 수로 "요약 · 타일 · 자세히"를 고른다. 문턱
// 둘레 15% 이력(hysteresis)이 있어 확대·축소 중 문턱에서 깜박이지 않는다.
import { boxBounds } from "@/components/iso/iso";
import type { ViewBox } from "@/components/iso/viewport";
import { TILE, type MapScene, type NodeItem } from "@/clusterMap/layout";

export type Lod = "summary" | "tiles" | "detail";

/** 타일 한 칸이 이보다 작으면(px) 요약 */
export const SUMMARY_PX = 6;
/** 이 이상(px)이고 화면 안 타일이 `DETAIL_TILES` 밑이면 자세히 */
export const DETAIL_PX = 18;
/** 보이는 VM이 이보다 많으면 늘 요약 */
export const SUMMARY_VMS = 3000;
export const DETAIL_TILES = 300;
/** 이력: 들어가려면 문턱보다 15% 더, 나오려면 15% 덜 */
export const HYSTERESIS = 0.15;

export interface LodInput {
  /** 화면에서 타일 한 변의 크기(px) — `tilePx` */
  tilePx: number;
  /** 그림의 VM 타일 수 */
  vms: number;
  /** 화면 안(viewBox 안) 타일 수 — `tilesInView` */
  inView: number;
}

/** 단계 고르기. `prev`(지금 단계)가 있으면 문턱 둘레 이력을 쓴다. */
export function lodFor(input: LodInput, prev?: Lod): Lod {
  if (input.vms > SUMMARY_VMS) {
    return "summary";
  }
  const enter = prev === undefined ? 1 : 1 + HYSTERESIS;
  const leave = prev === undefined ? 1 : 1 - HYSTERESIS;
  const summary =
    prev === "summary" ? input.tilePx < SUMMARY_PX * enter : input.tilePx < SUMMARY_PX * leave;
  if (summary) {
    return "summary";
  }
  const detail =
    prev === "detail"
      ? input.tilePx >= DETAIL_PX * leave && input.inView <= DETAIL_TILES * enter
      : input.tilePx >= DETAIL_PX * enter && input.inView < DETAIL_TILES * leave;
  return detail ? "detail" : "tiles";
}

/** viewBox가 `size`(px) 상자에 맞춰 그려질 때(`preserveAspectRatio` 기본 meet) 타일 한 변의 화면 크기 */
export function tilePx(view: ViewBox, size: { width: number; height: number }): number {
  const scale = Math.min(size.width / view.w, size.height / view.h);
  return Number.isFinite(scale) ? scale * TILE : 0;
}

/** 노드가 viewBox와 겹치는가(쌓인 타일 높이까지) */
function inView(node: NodeItem, view: ViewBox): boolean {
  const b = boxBounds({ ...node.box, h: node.box.h + node.stack });
  return (
    b.maxX >= view.x && b.minX <= view.x + view.w && b.maxY >= view.y && b.minY <= view.y + view.h
  );
}

/**
 * viewBox와 겹치는 노드 위 타일 수(노드 단위로 — 노드가 조금이라도 보이면 그 타일 모두). `skip`(묶음으로 그리는 노드)의
 * 타일은 그리지 않으므로 세지 않는다.
 */
export function tilesInView(
  scene: MapScene,
  view: ViewBox,
  skip: ReadonlySet<string> = new Set(),
): number {
  let n = 0;
  for (const node of scene.nodes) {
    const cells = node.grid?.cells.length ?? 0;
    if (cells > 0 && !skip.has(node.key) && inView(node, view)) {
      n += cells;
    }
  }
  return n;
}

// 노드마다 한 단계 더(화면 고도화 1 3일차): 단계 고르기는 보통 타일(20) 크기로 하므로 VM이 많은 노드의 촘촘한 격자는 칸이
// 3px인데도 타일 단계가 된다. 촘촘한 격자 칸의 화면 크기로 노드마다 "묶음(상태 막대 + 상태별 수) · 격자 · 이름"을 고른다.

/** 촘촘한 격자 칸이 화면에서 이보다 작으면(px) 그 노드는 묶음 */
export const DENSE_PX = 6;

export type DenseLod = "aggregate" | "grid" | "names";

/** 촘촘한 격자 칸 한 변의 화면 크기(px) → 노드 단계. 이름은 `DETAIL_PX`부터. 문턱 둘레 이력은 `lodFor`와 같다. */
export function denseLod(cellPx: number, prev?: DenseLod): DenseLod {
  const enter = prev === undefined ? 1 : 1 + HYSTERESIS;
  const leave = prev === undefined ? 1 : 1 - HYSTERESIS;
  if (cellPx < DENSE_PX * (prev === "aggregate" ? enter : leave)) {
    return "aggregate";
  }
  return cellPx >= DETAIL_PX * (prev === "names" ? leave : enter) ? "names" : "grid";
}

/** 촘촘한 격자(VM이 많은 노드 — 배치 안 됨 판은 아님) */
export function isDense(node: NodeItem): boolean {
  return node.kind === "node" && node.grid !== null && node.grid.size < TILE;
}

/** 촘촘한 격자 노드마다 단계(`tilePx` = 기본 타일의 화면 크기, `prev` = 지난 단계) */
export function denseLevels(
  scene: MapScene,
  px: number,
  prev?: ReadonlyMap<string, DenseLod>,
): Map<string, DenseLod> {
  const out = new Map<string, DenseLod>();
  for (const node of scene.nodes) {
    if (isDense(node)) {
      out.set(node.key, denseLod((node.grid!.size * px) / TILE, prev?.get(node.key)));
    }
  }
  return out;
}

/** 그리는 쪽이 쓰는 노드별 단계: 묶음으로 그릴 노드, 칸에 이름을 적을 촘촘한 격자 노드 */
export interface DenseView {
  agg: ReadonlySet<string>;
  named: ReadonlySet<string>;
}

export const NO_DENSE: DenseView = { agg: new Set(), named: new Set() };

/** 묶음으로 그릴 노드 열쇠(요약 단계는 모든 노드가 막대라 따로 고르지 않는다) */
export function aggregated(levels: ReadonlyMap<string, DenseLod>): Set<string> {
  return new Set([...levels].filter(([, l]) => l === "aggregate").map(([k]) => k));
}

/**
 * 노드별 단계 → 그리기. 이름은 자세히 단계에서 화면 안 노드만(자세히는 화면 안 타일이 `DETAIL_TILES` 밑일 때라 이름 글 수가
 * 묶인다 — 화면 밖 노드까지 적으면 30 × 150에서 이름만 수천).
 */
export function denseView(
  scene: MapScene,
  levels: ReadonlyMap<string, DenseLod>,
  agg: ReadonlySet<string>,
  lod: Lod,
  view: ViewBox,
): DenseView {
  if (lod === "summary") {
    return NO_DENSE;
  }
  const named = new Set<string>();
  if (lod === "detail") {
    for (const [key, level] of levels) {
      const node = scene.byKey.get(key);
      if (level === "names" && node && inView(node, view)) {
        named.add(key);
      }
    }
  }
  return { agg, named };
}
