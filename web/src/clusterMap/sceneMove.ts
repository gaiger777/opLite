// 지도 끌어 옮기기의 그림 몫(계획 71 §10): 놓을 수 있음 밝히기, 가장자리 보기 옮기기, 키보드 옮기기 모드(`m`). 끌기가
// 있을 때만 쓰므로 서랍 조각과 함께 받는다(`dragLogic.scene` — 지도 조각 예산 24 KiB). 오기 전에는 끌기가 없다.
import type { TFunction } from "i18next";

import type { Focus, NavKey } from "@/clusterMap/keys";
import type { MapScene as Scene } from "@/clusterMap/layout";
import { scrollStep } from "@/dnd/autoscroll";
import type { DndApi } from "@/dnd/DndProvider";
import type { Item, Point as DndPoint, Verdict } from "@/dnd/types";

/** 동작 줄이기에서 끌기 가장자리 보기 옮기기의 뛰기 사이(ms) — 미끄러지지 않고 한 번에 뛴다 */
const JUMP_MS = 600;

type Level = "ok" | "warn" | "blocked";

/** 끌기 틀의 판정 → 밝히기 수준 */
export function levelOf(v: Verdict): Level {
  return !v.ok ? "blocked" : v.warn ? "warn" : "ok";
}

/** 든 VM을 놓을 수 있는지 노드마다(원래 노드와 "배치 안 됨" 판은 빼고) */
function dropLevels(
  scene: Scene,
  dnd: DndApi,
  held: Item,
  origin: string | undefined,
): [string, Level][] {
  return scene.nodes
    .filter((n) => n.kind !== "unplaced" && n.key !== origin)
    .map((n) => [n.key, levelOf(dnd.verdict(held, n.key))]);
}

/**
 * 끌어 옮기기의 밝히기(계획 71 §10.1): 노드마다 놓을 수 있음(브랜드 테두리)·경고(노랑 테두리)·막힘(빗금 흐림), 포인터 아래
 * 노드는 더 굵게. 원래 노드는 꼬리표("여기서")만. 블록을 다시 그리지 않고 `<style>` 한 장이다.
 */
function dragStyle(
  svg: string,
  defs: string,
  levels: readonly [string, Level][],
  over: string | null,
): string {
  const of = (level: string) => levels.filter(([, l]) => l === level).map(([k]) => k);
  const rules: [string[], string, string][] = [
    [of("ok"), " .cm-top", "stroke:var(--brand);stroke-width:3"],
    [of("warn"), " .cm-top", "stroke:var(--warning);stroke-width:3"],
    [of("blocked"), "", "opacity:.45"],
    [of("blocked"), " .cm-top", `fill:url(#${defs}-unknown)!important`],
    [over ? [over] : [], " .cm-top", "stroke-width:5"],
  ];
  return rules
    .filter(([keys]) => keys.length > 0)
    .map(([keys, tail, body]) => `${keys.map((k) => `#${svg} g[data-key="${k}"]${tail}`)}{${body}}`)
    .join("");
}

/** 포인터 사건·프레임 사이에 읽는 지금 보기 */
interface Now {
  view: { w: number; h: number };
  pan(dx: number, dy: number): void;
  reduced: boolean;
}

/** 끄는 동안 그림 가장자리 48px 안이면 보기를 그쪽으로 옮긴다(동작 줄이기면 미끄러지지 않고 한 번에 뛴다). 끝내기를 돌려준다. */
function edgeScroll(
  svg: SVGSVGElement,
  now: { current: Now },
  send: DndApi["send"],
  findNode: (p: DndPoint) => string | null,
): () => void {
  let p: DndPoint | null = null;
  let frame = 0;
  let jumped = -Infinity;
  const track = (e: PointerEvent) => {
    p = { x: e.clientX, y: e.clientY };
  };
  const tick = () => {
    frame = requestAnimationFrame(tick);
    const r = svg.getBoundingClientRect();
    const { dx, dy } = p ? scrollStep(r, p) : { dx: 0, dy: 0 };
    if (!p || (dx === 0 && dy === 0) || r.width === 0) {
      return;
    }
    const { view: v, pan: move, reduced: still } = now.current;
    if (still) {
      const at = performance.now();
      if (at - jumped < JUMP_MS) {
        return;
      }
      jumped = at;
      move((Math.sign(dx) * v.w) / 3, (Math.sign(dy) * v.h) / 3);
    } else {
      move((dx * v.w) / r.width, (dy * v.h) / r.width);
    }
    send({ type: "move", point: p, slot: findNode(p) });
  };
  addEventListener("pointermove", track);
  frame = requestAnimationFrame(tick);
  return () => {
    removeEventListener("pointermove", track);
    cancelAnimationFrame(frame);
  };
}

/** 키보드 옮기기가 그림에서 쓰는 것 */
interface MoveCtx {
  scene: Scene;
  dnd: DndApi;
  t: TFunction;
  /** 노드 열쇠 → 메모리 여유 글 */
  free(nodeKey: string): string | null;
  over: string | null;
  origin: { node: string; tile: Focus } | null;
  setFocus(f: Focus): void;
  moveTo(next: Focus, dom: boolean, quiet: boolean): void;
  /** 화살표·Home·End의 이웃 노드(`keys` — 지도 조각에 있으니 여기서 다시 가져오지 않는다) */
  isNavKey(key: string): key is NavKey;
  neighbor(scene: Scene, from: Focus | null, key: NavKey): Focus | null;
  /** 들기 시작(원래 노드 기억) */
  hold(item: Item, tile: { key: string; node: string }): void;
}

/** 노드 위에서 읽을 말: 놓을 수 있음·경고·까닭, 놓을 수 있으면 메모리 여유 */
function overText(
  { scene, dnd, t, free }: Pick<MoveCtx, "scene" | "dnd" | "t" | "free">,
  item: Item,
  key: string,
): string {
  const v: Verdict = dnd.verdict(item, key);
  const slot = scene.byKey.get(key)?.name ?? key;
  const why = (r?: { key: string; values?: Record<string, string | number> }) =>
    r ? t(r.key, r.values) : "";
  const text = v.ok
    ? v.warn
      ? t("dnd.overWarn", { slot, warn: why(v.warn) })
      : t("dnd.overOk", { slot })
    : v.reason
      ? t("dnd.overNo", { slot, reason: why(v.reason) })
      : t("dnd.overNoPlain", { slot });
  const room = v.ok ? free(key) : null;
  return room ? `${text} ${room}` : text;
}

/** 옮기기 모드의 키(§10.3): 화살표·Home·End로 노드, Enter·Space로 놓기, Esc로 취소, Tab은 취소하고 나감 */
function onMoveKey(ctx: MoveCtx, e: React.KeyboardEvent<SVGGElement>, item: Item) {
  const { dnd, over, origin } = ctx;
  const at = over ?? origin?.node ?? null;
  const back = () => {
    if (origin) {
      ctx.setFocus(origin.tile);
    }
  };
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    dnd.send({ type: "cancel" });
    back();
  } else if (e.key === "Tab") {
    dnd.send({ type: "cancel" });
    back();
  } else if ((e.key === "Enter" || e.key === " ") && at) {
    e.preventDefault();
    e.stopPropagation();
    dnd.send({ type: "drop", slot: at });
  } else if (at && ctx.isNavKey(e.key) && e.key !== "[" && e.key !== "]") {
    e.preventDefault();
    e.stopPropagation();
    const next = ctx.neighbor(ctx.scene, { kind: "node", key: at }, e.key);
    if (next?.kind === "node" && next.key !== "unplaced") {
      ctx.moveTo(next, true, true);
      dnd.send({ type: "over", slot: next.key });
      dnd.announce(overText(ctx, item, next.key));
    }
  }
}

/** `m`(VM 타일 단계): 옮기기 모드. 끌 수 없는 VM이면 까닭만 읽는다. */
function startMove(
  ctx: MoveCtx,
  tile: Focus & { kind: "tile" },
  it: Item | string | null,
): boolean {
  const { dnd, t, scene } = ctx;
  if (it === null) {
    return false;
  }
  if (typeof it === "string") {
    dnd.announce(it);
    return true;
  }
  ctx.hold(it, tile);
  dnd.send({ type: "pick", item: it, key: true });
  ctx.setFocus({ kind: "node", key: tile.node });
  const count = scene.nodes.filter(
    (n) => n.kind !== "unplaced" && dnd.verdict(it, n.key).ok,
  ).length;
  dnd.announce(
    count > 0
      ? t("clusterMap.drag.start", { vm: it.label, count })
      : t("clusterMap.drag.none", { vm: it.label }),
  );
  return true;
}

export const sceneMove = { dropLevels, dragStyle, edgeScroll, onMoveKey, overText, startMove };
export type SceneMove = typeof sceneMove;
