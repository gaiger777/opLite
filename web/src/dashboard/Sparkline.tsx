// 사용(실시간) 스파크라인(계획 80-5, 설계 §3·§7): SVG 경로 하나(uPlot 없이 — 첫 화면 묶음), 선 1.5px + 12% 면 + 끝점.
// 색은 자원마다 하나(`--chart-cpu`·`--chart-mem`·`--chart-io`). 새 점은 움직이지 않고 끝점만 바뀐다. 올리면 그 시각·값.
import { cn } from "cn";
import { useState } from "react";

export type Resource = "cpu" | "mem" | "io";

const COLOR: Record<Resource, string> = {
  cpu: "var(--chart-cpu)",
  mem: "var(--chart-mem)",
  io: "var(--chart-io)",
};

/** 그릴 경로(가로 0~100, 세로 0~`h`, 위가 큰 값). 모르는 점은 선을 끊는다. */
export function sparkPath(
  values: readonly (number | null)[],
  max: number,
  h: number,
): { line: string; area: string } {
  const n = values.length;
  const x = (i: number) => (n <= 1 ? 100 : (i / (n - 1)) * 100);
  const y = (v: number) => h - (Math.min(Math.max(v, 0), max) / max) * h;
  let line = "";
  let area = "";
  let run: [number, number][] = [];
  const flush = () => {
    if (run.length === 0) return;
    const pts =
      run.length === 1 ? [run[0]!, [run[0]![0] + 0.01, run[0]![1]] as [number, number]] : run;
    const d = pts
      .map(([px, py], i) => `${i === 0 ? "M" : "L"}${+px.toFixed(2)},${+py.toFixed(2)}`)
      .join("");
    line += d;
    area += `${d}L${+pts.at(-1)![0].toFixed(2)},${h}L${+pts[0]![0].toFixed(2)},${h}Z`;
    run = [];
  };
  values.forEach((v, i) => {
    if (v === null || !Number.isFinite(v)) {
      flush();
    } else {
      run.push([x(i), y(v)]);
    }
  });
  flush();
  return { line, area };
}

/**
 * `values`(시각 순)의 스파크라인. `max`가 없으면 가장 큰 값의 1.1배(모두 0이면 1)다 — 백분율은 100을 준다(0.5 % 흔들림이 큰
 * 부하처럼 보이지 않게, 넘치면 넓힌다). `label`은 화면 읽기 이름("CPU 최근 6시간, 지금 41 %").
 */
export function Sparkline({
  values,
  times,
  resource,
  max,
  label,
  format,
  dim = false,
  className,
}: {
  values: readonly (number | null)[];
  times?: readonly number[];
  resource: Resource;
  max?: number;
  label: string;
  format?: (v: number) => string;
  /** 유지보수·꺼짐 노드: 흐리게 */
  dim?: boolean;
  className?: string;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const known = values.filter((v): v is number => v !== null && Number.isFinite(v));
  const peak = known.length > 0 ? Math.max(...known) : 0;
  const top = max !== undefined ? Math.max(max, peak) : peak > 0 ? peak * 1.1 : 1;
  const H = 32;
  const { line, area } = sparkPath(values, top, H);
  let lastIdx = values.length - 1;
  while (lastIdx >= 0 && !Number.isFinite(values[lastIdx] ?? Number.NaN)) lastIdx -= 1;
  const n = values.length;
  const pos = (i: number) => (n <= 1 ? 100 : (i / (n - 1)) * 100);
  const color = COLOR[resource];
  const tip = hover !== null && values[hover] != null && format && (
    <span
      className="pointer-events-none absolute -top-6 z-10 -translate-x-1/2 rounded border bg-popover px-1.5 py-0.5 text-[11px] whitespace-nowrap text-popover-foreground tabular-nums shadow-sm"
      style={{ left: `${pos(hover)}%` }}
    >
      {times?.[hover] !== undefined &&
        `${new Date(times[hover]!).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} · `}
      {format(values[hover]!)}
    </span>
  );
  return (
    <div
      role="img"
      aria-label={label}
      data-resource={resource}
      className={cn("relative h-8 min-w-0", dim && "opacity-45", className)}
      onPointerMove={(e) => {
        if (n === 0) return;
        const box = e.currentTarget.getBoundingClientRect();
        const r = box.width > 0 ? (e.clientX - box.left) / box.width : 1;
        setHover(Math.max(0, Math.min(n - 1, Math.round(r * (n - 1)))));
      }}
      onPointerLeave={() => setHover(null)}
    >
      <svg
        aria-hidden
        viewBox={`0 0 100 ${H}`}
        preserveAspectRatio="none"
        className="block size-full overflow-visible"
      >
        <path d={area} fill={color} fillOpacity={0.12} stroke="none" />
        <path
          d={line}
          fill="none"
          stroke={color}
          strokeWidth={1.5}
          strokeLinejoin="round"
          vectorEffect="non-scaling-stroke"
        />
      </svg>
      {lastIdx >= 0 && (
        <span
          aria-hidden
          className="absolute size-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full"
          style={{
            left: `${pos(lastIdx)}%`,
            top: `${(1 - Math.min(values[lastIdx]!, top) / top) * 100}%`,
            background: color,
          }}
        />
      )}
      {hover !== null && (
        <span
          aria-hidden
          className="pointer-events-none absolute inset-y-0 w-px bg-border"
          style={{ left: `${pos(hover)}%` }}
        />
      )}
      {tip}
    </div>
  );
}
