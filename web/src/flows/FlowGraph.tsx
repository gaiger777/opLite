import { useId } from "react";
import { useTranslation } from "react-i18next";

import { EDGE_LABELS, type Graph, type GraphBox, type GraphEdge } from "@/flows/model";

const BOX_W = 176;
const LINE_H = 16;
const HEAD_H = 28;
const PAD = 10;
const COL_GAP = 132;
const ROW_GAP = 28;
/** 단을 건너뛰는 선이 상자들 밑으로 지나는 길: 첫 길까지, 길 사이, 꺾는 둥글기 */
const LANE_TOP = 24;
const LANE_GAP = 18;
const TURN = 8;
/** 상자 안에 이름을 보일 VM 수(나머지는 `+n`) */
const NAMES = 6;

interface Placed extends GraphBox {
  x: number;
  y: number;
  h: number;
}

/** 상자 크기와 자리: 단마다 한 열, 열 안에서는 위에서 아래로 */
function place(boxes: readonly GraphBox[]): { placed: Map<string, Placed>; w: number; h: number } {
  const cols = new Map<number, GraphBox[]>();
  for (const b of boxes) {
    cols.set(b.rank, [...(cols.get(b.rank) ?? []), b]);
  }
  const ranks = [...cols.keys()].sort((a, b) => a - b);
  const placed = new Map<string, Placed>();
  let height = 0;
  ranks.forEach((rank, col) => {
    let y = 0;
    for (const b of cols.get(rank)!) {
      const lines = b.kind === "group" ? Math.min(b.vms.length, NAMES + 1) || 1 : 0;
      const h = HEAD_H + (lines > 0 ? lines * LINE_H + PAD : 0);
      placed.set(b.id, { ...b, x: col * (BOX_W + COL_GAP), y, h });
      y += h + ROW_GAP;
    }
    height = Math.max(height, y - ROW_GAP);
  });
  return { placed, w: Math.max(1, ranks.length) * (BOX_W + COL_GAP) - COL_GAP, h: height };
}

/**
 * 2D SVG 묶음 그림(설계 §11 — 새 그림 라이브러리 없이 계획 70의 2D 방법): 묶음은 상자(VM 이름), 볼 수 없는 VM·부하 분산기·노드는
 * 작은 상자, 바깥은 구름 하나. 선은 연결 방향 화살표와 서비스 이름표(연결 수 큰 것 셋 + `+n`), 막힌(막힐 뻔한) 연결이 있는 선은
 * 끊은 선. 화면 읽기 프로그램에는 선 목록을 함께 준다(그림은 `img`).
 */
export function FlowGraph({ graph }: { graph: Graph }) {
  const { t } = useTranslation();
  const uid = useId();
  const { placed, w, h: boxesH } = place(graph.boxes);
  // 앞으로 가며 단을 건너뛰는 선(web → db를 app 너머로)은 사이 상자를 지나지 않게 밑의 길로 — 선마다 길 하나
  const lanes = new Map<GraphEdge, number>();
  for (const e of graph.edges) {
    const a = placed.get(e.from);
    const b = placed.get(e.to);
    if (a && b && b.x - a.x > BOX_W + COL_GAP) {
      lanes.set(e, lanes.size);
    }
  }
  const h = lanes.size > 0 ? boxesH + LANE_TOP + (lanes.size - 1) * LANE_GAP + TURN : boxesH;
  const name = (b: GraphBox) =>
    b.kind === "group" ? b.label || t("flows.graph.ungrouped") : t(`flows.graph.box.${b.kind}`);
  const margin = 16;
  return (
    <figure className="flex min-w-0 flex-col gap-2">
      {graph.groupsOnly && (
        <p role="status" className="text-sm text-warning-fg">
          {t("flows.graph.groupsOnly")}
        </p>
      )}
      <svg
        role="img"
        aria-labelledby={`${uid}-title`}
        viewBox={`${-margin} ${-margin} ${w + margin * 2} ${h + margin * 2}`}
        className="h-auto max-h-[70vh] w-full rounded-md border bg-card"
        style={{ maxWidth: w + margin * 2 }}
      >
        <title id={`${uid}-title`}>
          {t("flows.graph.title", { boxes: graph.boxes.length, edges: graph.edges.length })}
        </title>
        <defs>
          <marker
            id={`${uid}-arrow`}
            viewBox="0 0 10 10"
            refX="10"
            refY="5"
            markerWidth="7"
            markerHeight="7"
            orient="auto-start-reverse"
          >
            <path d="M0,0 L10,5 L0,10 z" className="fill-muted-foreground" />
          </marker>
        </defs>
        {graph.edges.map((e) => {
          const a = placed.get(e.from);
          const b = placed.get(e.to);
          if (!a || !b) {
            return null;
          }
          const self = a.id === b.id;
          // 같은 단의 선(되돌아가는 것 포함)은 오른쪽으로 둥글게
          const side = self || a.x === b.x;
          const forward = !side && b.x > a.x;
          const x1 = forward || side ? a.x + BOX_W : a.x;
          const y1 = a.y + Math.min(a.h / 2, HEAD_H);
          const x2 = forward ? b.x : b.x + BOX_W;
          const y2 = b.y + Math.min(b.h / 2, HEAD_H) + (self ? 14 : 0);
          const bend = side ? 48 : forward ? (x2 - x1) / 2 : 60;
          const lane = lanes.get(e);
          let d: string;
          let mx: number;
          let my: number;
          if (lane !== undefined) {
            // 나가는 단 뒤 틈에서 내려가 길을 따라 가고, 들어갈 단 앞 틈에서 올라간다(길마다 틈 안 자리도 달리)
            const low = boxesH + LANE_TOP + lane * LANE_GAP;
            const gx1 = x1 + COL_GAP / 2 - lane * 6;
            const gx2 = x2 - COL_GAP / 2 + lane * 6;
            const r = TURN;
            d =
              `M${x1},${y1} H${gx1 - r} Q${gx1},${y1} ${gx1},${y1 + r} V${low - r} ` +
              `Q${gx1},${low} ${gx1 + r},${low} H${gx2 - r} Q${gx2},${low} ${gx2},${low - r} ` +
              `V${y2 + r} Q${gx2},${y2} ${gx2 + r},${y2} H${x2}`;
            mx = (gx1 + gx2) / 2;
            my = low;
          } else {
            d = forward
              ? `M${x1},${y1} C${x1 + bend},${y1} ${x2 - bend},${y2} ${x2},${y2}`
              : `M${x1},${y1} C${x1 + (side ? bend : -bend)},${y1} ${x2 + bend},${y2} ${x2},${y2}`;
            mx = forward ? (x1 + x2) / 2 : Math.max(x1, x2) + bend * 0.75;
            my = (y1 + y2) / 2;
          }
          const more = e.services.length - EDGE_LABELS;
          const label = e.services.slice(0, EDGE_LABELS).join(", ") + (more > 0 ? ` +${more}` : "");
          return (
            <g key={`${e.from}>${e.to}`}>
              <path
                d={d}
                fill="none"
                strokeWidth={1.5}
                strokeDasharray={e.denied ? "5 4" : undefined}
                className={e.denied ? "stroke-danger" : "stroke-muted-foreground"}
                markerEnd={`url(#${uid}-arrow)`}
              />
              {!graph.groupsOnly && (
                <text
                  x={mx}
                  y={my - 4}
                  textAnchor="middle"
                  className="fill-foreground text-[11px]"
                  paintOrder="stroke"
                  stroke="var(--color-card)"
                  strokeWidth={4}
                >
                  {label}
                </text>
              )}
            </g>
          );
        })}
        {[...placed.values()].map((b) => (
          <g key={b.id} transform={`translate(${b.x},${b.y})`}>
            {b.kind === "external" ? (
              <path
                d={`M24,${b.h} a18,18 0 0 1 0,-${b.h - 4} a24,20 0 0 1 44,-2 a22,18 0 0 1 60,2 a18,18 0 0 1 24,${b.h - 4} z`}
                transform={`translate(${(BOX_W - 172) / 2},0)`}
                className="fill-muted stroke-border"
              />
            ) : (
              <rect
                width={BOX_W}
                height={b.h}
                rx={8}
                className={
                  b.kind === "group" ? "fill-background stroke-brand" : "fill-muted stroke-border"
                }
                strokeWidth={b.kind === "group" ? 1.5 : 1}
              />
            )}
            <text x={12} y={19} className="fill-foreground text-[12px] font-semibold">
              {truncate(name(b), 20)}
              {b.kind === "group" && ` · ${b.count}`}
            </text>
            {b.vms.slice(0, NAMES).map((vm, i) => (
              <text
                key={vm}
                x={12}
                y={HEAD_H + PAD / 2 + (i + 1) * LINE_H - 4}
                className="fill-muted-foreground text-[11px]"
              >
                {truncate(vm, 24)}
              </text>
            ))}
            {b.vms.length > NAMES && (
              <text
                x={12}
                y={HEAD_H + PAD / 2 + (NAMES + 1) * LINE_H - 4}
                className="fill-muted-foreground text-[11px]"
              >
                {t("flows.graph.more", { count: b.vms.length - NAMES })}
              </text>
            )}
          </g>
        ))}
      </svg>
      <figcaption className="text-xs text-muted-foreground">{t("flows.graph.legend")}</figcaption>
      <ul className="sr-only">
        {graph.edges.map((e) => (
          <li key={`${e.from}>${e.to}`}>
            {t("flows.graph.edge", {
              from: name(placed.get(e.from)!),
              to: name(placed.get(e.to)!),
              services: e.services.join(", "),
              count: e.count,
            })}
          </li>
        ))}
      </ul>
    </figure>
  );
}

function truncate(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}
