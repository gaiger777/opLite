// 손으로 그린 작은 SVG 도식의 조각(상자·선·글 — 네트워크 쉽게 보기에서 나와 스토리지 종류 그림이 함께 쓴다, 계획 116). 색은 테마
// 토큰이라 밝게·어둡게 함께 맞는다. 그림은 비율을 맞추지 않는다 — 크기는 글로 적는다.
import type { ReactNode } from "react";

export type Tone = "plain" | "brand" | "ok" | "bad" | "warn" | "muted";

export const STROKE: Record<Tone, string> = {
  plain: "var(--muted-foreground)",
  brand: "var(--brand)",
  ok: "var(--success)",
  bad: "var(--danger)",
  warn: "var(--warning)",
  muted: "var(--muted-foreground)",
};
export const FILL: Record<Tone, string> = {
  plain: "var(--card)",
  brand: "var(--info-soft)",
  ok: "var(--success-soft)",
  bad: "var(--danger-soft)",
  warn: "var(--warning-soft)",
  muted: "var(--muted)",
};

/** 글 한 줄 */
export function Text({
  x,
  y,
  children,
  tone,
  anchor = "middle",
  size = 11,
  bold,
}: {
  x: number;
  y: number;
  children: ReactNode;
  tone?: Tone;
  anchor?: "start" | "middle" | "end";
  size?: number;
  bold?: boolean;
}) {
  return (
    <text
      x={x}
      y={y}
      textAnchor={anchor}
      dominantBaseline="middle"
      fontSize={size}
      fontWeight={bold ? 600 : 400}
      fill={!tone || tone === "plain" ? "var(--foreground)" : STROKE[tone]}
    >
      {children}
    </text>
  );
}

/** 둥근 상자: 가운데 `label`, 그 아래 작은 `sub` */
export function Box({
  x,
  y,
  w,
  h,
  tone = "plain",
  label,
  sub,
  dashed,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  tone?: Tone;
  label?: ReactNode;
  sub?: ReactNode;
  dashed?: boolean;
}) {
  const mid = y + h / 2;
  return (
    <g>
      <rect
        x={x}
        y={y}
        width={w}
        height={h}
        rx={6}
        fill={dashed ? "none" : FILL[tone]}
        stroke={STROKE[tone]}
        strokeWidth={1.25}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      {label !== undefined && (
        <Text x={x + w / 2} y={sub === undefined ? mid : mid - 7} bold={sub !== undefined}>
          {label}
        </Text>
      )}
      {sub !== undefined && (
        <Text x={x + w / 2} y={mid + 9} size={9.5} tone="muted">
          {sub}
        </Text>
      )}
    </g>
  );
}

/** 선(`head`면 끝에 화살촉). `label`은 선 가운데에서 `dy`만큼 */
export function Line({
  x1,
  y1,
  x2,
  y2,
  tone = "muted",
  dashed,
  width = 1.5,
  head,
  label,
  dy = -9,
}: {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  tone?: Tone;
  dashed?: boolean;
  width?: number;
  head?: boolean;
  label?: ReactNode;
  dy?: number;
}) {
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const tip = (da: number) => `${x2 - 7 * Math.cos(angle + da)},${y2 - 7 * Math.sin(angle + da)}`;
  return (
    <g>
      <line
        x1={x1}
        y1={y1}
        x2={x2}
        y2={y2}
        stroke={STROKE[tone]}
        strokeWidth={width}
        strokeDasharray={dashed ? "4 3" : undefined}
      />
      {head && <polygon points={`${x2},${y2} ${tip(0.45)} ${tip(-0.45)}`} fill={STROKE[tone]} />}
      {label !== undefined && (
        <Text x={(x1 + x2) / 2} y={(y1 + y2) / 2 + dy} size={10.5} tone={tone}>
          {label}
        </Text>
      )}
    </g>
  );
}
