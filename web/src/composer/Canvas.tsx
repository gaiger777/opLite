// 작성기 캔버스(만들기 개편 설계 §4.1·§4.5): 흐름의 구조를 패널로 놓은 격자(흐름이 정한 칸 자리), 뜻이 있는 관계만 SVG 선 한
// 장(인프라 지도처럼 2D). 화살표로 격자 이웃 패널로 옮긴다(Tab 차례 = 읽는 차례 = 위→아래·왼→오른). 390은 한 열, 선은 숨김.
import {
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

import type { GridAt, LinkSpec } from "@/composer/types";

export interface CanvasItem {
  id: string;
  at: GridAt;
  node: ReactNode;
}

interface Line {
  key: string;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

/** 격자 이웃: `dir` 쪽으로 가장 가까운 칸(같은 줄·열을 먼저) */
export function neighbour(
  items: readonly { id: string; at: GridAt }[],
  from: string,
  dir: "up" | "down" | "left" | "right",
): string | null {
  const me = items.find((x) => x.id === from);
  if (!me) {
    return null;
  }
  const { col, row } = me.at;
  const cands = items.filter((x) => {
    if (x.id === from) {
      return false;
    }
    switch (dir) {
      case "right":
        return x.at.row === row && x.at.col > col;
      case "left":
        return x.at.row === row && x.at.col < col;
      case "down":
        return x.at.row > row;
      case "up":
        return x.at.row < row;
    }
  });
  const cost = (x: { at: GridAt }) =>
    dir === "left" || dir === "right"
      ? Math.abs(x.at.col - col)
      : Math.abs(x.at.row - row) * 100 + Math.abs(x.at.col - col);
  return cands.sort((a, b) => cost(a) - cost(b))[0]?.id ?? null;
}

const ARROWS: Record<string, "up" | "down" | "left" | "right"> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};

export function Canvas({
  label,
  items,
  links = [],
  cols = 2,
}: {
  label: string;
  items: readonly CanvasItem[];
  links?: readonly LinkSpec[];
  cols?: number;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [lines, setLines] = useState<Line[]>([]);
  const ids = items.map((x) => x.id).join(" ");
  const linkKey = links.map((l) => `${l.from}>${l.to}`).join(" ");
  // 선: 그린 뒤 칸 자리를 재서(크기가 바뀌면 다시) — 옆이면 오른쪽 가운데 → 왼쪽 가운데, 아니면 아래 가운데 → 위 가운데
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || links.length === 0) {
      setLines([]);
      return;
    }
    const measure = () => {
      const base = el.getBoundingClientRect();
      const rect = (id: string) =>
        el.querySelector<HTMLElement>(`[data-cell="${CSS.escape(id)}"]`)?.getBoundingClientRect();
      const next: Line[] = [];
      for (const l of links) {
        const a = rect(l.from);
        const b = rect(l.to);
        if (!a || !b) {
          continue;
        }
        const side = b.left >= a.right;
        next.push({
          key: `${l.from}>${l.to}`,
          x1: (side ? a.right : a.left + a.width / 2) - base.left,
          y1: (side ? a.top + a.height / 2 : a.bottom) - base.top,
          x2: (side ? b.left : b.left + b.width / 2) - base.left,
          y2: (side ? b.top + b.height / 2 : b.top) - base.top,
        });
      }
      setLines(next);
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
    // 칸·선이 바뀔 때만 다시 잰다(내용은 ResizeObserver가).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ids, linkKey]);

  // 보이는 칸이 없는 줄은 건너뛴다(빈 줄도 격자 틈을 차지한다).
  const rows = [...new Set(items.map((x) => x.at.row))].sort((a, b) => a - b);

  const keys = (e: KeyboardEvent<HTMLDivElement>) => {
    const dir = ARROWS[e.key];
    const target = e.target as HTMLElement;
    // 고르기 창(포털 — React 이벤트는 거쳐 옴)·입력 칸 안의 화살표는 그쪽 것
    if (
      !dir ||
      e.defaultPrevented ||
      !box.current?.contains(target) ||
      target.matches("input, textarea, select")
    ) {
      return;
    }
    const cell = target.closest<HTMLElement>("[data-cell]");
    const to = cell && neighbour(items, cell.dataset.cell!, dir);
    const into = to && box.current.querySelector<HTMLElement>(`[data-cell="${CSS.escape(to)}"]`);
    // 그 칸의 값 단추(`data-panel-button`), 없으면 첫 단추
    const next =
      into &&
      (into.querySelector<HTMLElement>("[data-panel-button]") ?? into.querySelector("button"));
    if (next) {
      e.preventDefault();
      next.focus();
    }
  };

  return (
    <div
      ref={box}
      role="group"
      aria-label={label}
      className="cx-canvas"
      style={{ "--cx-cols": cols } as CSSProperties}
      onKeyDown={keys}
    >
      {lines.length > 0 && (
        <svg aria-hidden className="cx-lines">
          <defs>
            <marker
              id="cx-arrow"
              viewBox="0 0 8 8"
              refX="7"
              refY="4"
              markerWidth="8"
              markerHeight="8"
              orient="auto-start-reverse"
            >
              <path d="M0 0L8 4L0 8z" fill="currentColor" />
            </marker>
          </defs>
          {lines.map((l) => (
            <line
              key={l.key}
              data-link={l.key}
              x1={l.x1}
              y1={l.y1}
              x2={l.x2}
              y2={l.y2}
              stroke="currentColor"
              strokeWidth={1.5}
              markerEnd="url(#cx-arrow)"
            />
          ))}
        </svg>
      )}
      {items.map((x) => (
        <div
          key={x.id}
          data-cell={x.id}
          className="cx-cell"
          style={{
            gridColumn: `${x.at.col} / span ${x.at.span ?? 1}`,
            gridRow: rows.indexOf(x.at.row) + 1,
          }}
        >
          {x.node}
        </div>
      ))}
    </div>
  );
}
