// 사용(실시간) 스파크라인(계획 80-5, 설계 §3·§7): SVG 경로 하나(uPlot 없이 — 첫 화면 묶음), 선 1.5px + 12% 면 + 끝점.
// 색은 자원마다 하나(`--chart-cpu`·`--chart-mem`·`--chart-io`·`--chart-net`). 새 점은 움직이지 않고 끝점만 바뀐다. 올리면 그
// 시각·값. 모든 차트는 같은 높이의 옅은 바탕 칸 안에 그린다 — 값이 낮아 선이 바닥에 붙어도 칸마다 높이·위치가 같아 보이게(사용자
// 피드백). 점이 칸 폭보다 훨씬 많으면(1시간 = 720점) 묶어 평균한다 — 막대처럼 들쭉날쭉한 톱니가 되지 않게. 묶음은 시각에
// 맞춘다(대시보드 2차): 지난 묶음은 그대로 있고 끝 묶음만 5초 점마다 바뀐다 — 번호로 묶던 때는 새 점마다 모든 묶음의 경계가
// 밀려 선 전체가 조금씩 흔들렸고, 60묶음(1분)이라 선이 1분에 한 번만 나아갔다. `axis`면 세로 눈금(꼭대기·0)을 왼쪽에 적는다 —
// 눈금 없는 선은 얼마인지 읽을 수 없다(사용자: "가로 세로축 정보가 필요"). 가로 눈금은 `TimeAxis`(카드마다 하나).
import { cn } from "cn";
import { useState } from "react";

import type { Range } from "@/charts/metrics";
import { formatStamp } from "@/lib/format";

export type Resource = "cpu" | "mem" | "io" | "net";

const COLOR: Record<Resource, string> = {
  cpu: "var(--chart-cpu)",
  mem: "var(--chart-mem)",
  io: "var(--chart-io)",
  net: "var(--chart-net)",
};

/** 그릴 점의 최대 수(가장 넓은 노드 카드 차트에도 점 하나가 몇 px) */
export const MAX_POINTS = 60;

/**
 * 점을 `max`개 이하로 묶는다: 묶음마다 아는 값의 평균(모두 모르면 `null`)과 마지막 시각. 적으면 그대로다.
 */
export function bucketize(
  values: readonly (number | null)[],
  times: readonly number[] | undefined,
  max = MAX_POINTS,
): { values: (number | null)[]; times?: number[] } {
  const n = values.length;
  if (n <= max) return { values: [...values], times: times && [...times] };
  if (times && times.length === n) return timeBuckets(values, times, max);
  const outV: (number | null)[] = [];
  const outT: number[] = [];
  for (let b = 0; b < max; b += 1) {
    const from = Math.floor((b * n) / max);
    const to = Math.floor(((b + 1) * n) / max);
    let total = 0;
    let known = 0;
    for (let i = from; i < to; i += 1) {
      const v = values[i];
      if (v !== null && v !== undefined && Number.isFinite(v)) {
        total += v;
        known += 1;
      }
    }
    outV.push(known > 0 ? total / known : null);
    if (times) outT.push(times[to - 1]!);
  }
  return { values: outV, times: times && outT };
}

/**
 * 시각에 맞춘 묶음: 묶음 폭은 점 간격의 배수(창 ÷ `max`를 올림)이고 경계는 시각 0에 맞춘다 — 창이 밀려도 지난 묶음의 값은 바뀌지
 * 않고, 아직 차는 끝 묶음만 새 점마다 바뀐다. 묶음마다 아는 값의 평균(모두 모르면 `null`)과 그 묶음의 마지막 점 시각.
 */
function timeBuckets(
  values: readonly (number | null)[],
  times: readonly number[],
  max: number,
): { values: (number | null)[]; times: number[] } {
  const n = values.length;
  const step = Math.max(1, (times[n - 1]! - times[0]!) / (n - 1));
  const width = Math.ceil(n / max) * step;
  const outV: (number | null)[] = [];
  const outT: number[] = [];
  let bucket = Number.NaN;
  let total = 0;
  let known = 0;
  const flush = (lastT: number) => {
    outV.push(known > 0 ? total / known : null);
    outT.push(lastT);
    total = 0;
    known = 0;
  };
  for (let i = 0; i < n; i += 1) {
    const b = Math.floor(times[i]! / width);
    if (i > 0 && b !== bucket) flush(times[i - 1]!);
    bucket = b;
    const v = values[i];
    if (v !== null && v !== undefined && Number.isFinite(v)) {
      total += v;
      known += 1;
    }
  }
  flush(times[n - 1]!);
  return { values: outV, times: outT };
}

/**
 * 점마다의 가로 자리(0~100): 시각이 있으면 **시각에 비례**한다 — 점이 빠진 구간(노드가 꺼져 있던 때)만큼 실제로 벌어져 카드
 * 아래의 시각 눈금(`TimeAxis`)과 맞는다. 시각이 없으면 번호로 고르게.
 */
export function sparkXs(n: number, times?: readonly number[]): number[] {
  const span = times && times.length === n && n > 1 ? times[n - 1]! - times[0]! : 0;
  return Array.from({ length: n }, (_, i) =>
    n <= 1 ? 100 : span > 0 ? ((times![i]! - times![0]!) / span) * 100 : (i / (n - 1)) * 100,
  );
}

/** 그릴 경로(가로 0~100, 세로 0~`h`, 위가 큰 값). 모르는 점은 선을 끊는다. `xs`는 점마다의 가로 자리(없으면 고르게). */
export function sparkPath(
  values: readonly (number | null)[],
  max: number,
  h: number,
  xs?: readonly number[],
): { line: string; area: string } {
  const n = values.length;
  const x = (i: number) => xs?.[i] ?? (n <= 1 ? 100 : (i / (n - 1)) * 100);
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
  values: raw,
  times: rawTimes,
  resource,
  max,
  label,
  format,
  dim = false,
  axis = false,
  points = MAX_POINTS,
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
  /** 세로 눈금 글(꼭대기 값·0)을 왼쪽에 적는다 — `format`이 단위를 붙인다. 표의 아주 작은 차트는 끈 채(올리면 값) */
  axis?: boolean;
  /** 그릴 점의 최대 수(넓은 카드 차트는 더 촘촘히) */
  points?: number;
  className?: string;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const { values, times } = bucketize(raw, rawTimes, points);
  const known = values.filter((v): v is number => v !== null && Number.isFinite(v));
  const peak = known.length > 0 ? Math.max(...known) : 0;
  const top = max !== undefined ? Math.max(max, peak) : peak > 0 ? peak * 1.1 : 1;
  const H = 32;
  const xs = sparkXs(values.length, times);
  const { line, area } = sparkPath(values, top, H, xs);
  let lastIdx = values.length - 1;
  while (lastIdx >= 0 && !Number.isFinite(values[lastIdx] ?? Number.NaN)) lastIdx -= 1;
  const n = values.length;
  const pos = (i: number) => xs[i] ?? 100;
  const color = COLOR[resource];
  const tip = hover !== null && values[hover] != null && format && (
    <span
      className="pointer-events-none absolute -top-6 z-10 -translate-x-1/2 rounded border bg-popover px-1.5 py-0.5 text-[11px] whitespace-nowrap text-popover-foreground tabular-nums shadow-sm"
      style={{ left: `${pos(hover)}%` }}
    >
      {/* 정확한 시각(날짜·초까지) + 값 */}
      {times?.[hover] !== undefined && `${formatStamp(new Date(times[hover]!))} · `}
      {format(values[hover]!)}
    </span>
  );
  const chart = (
    <div
      role="img"
      aria-label={label}
      data-resource={resource}
      className={cn(
        "relative h-6 min-w-0 rounded-[3px] bg-muted/60",
        dim && "opacity-45",
        axis ? "h-full flex-1" : className,
      )}
      onPointerMove={(e) => {
        if (n === 0) return;
        const box = e.currentTarget.getBoundingClientRect();
        const r = box.width > 0 ? (e.clientX - box.left) / box.width : 1;
        // 가리킨 자리에 가장 가까운 점(가로 자리가 시각에 비례하므로 번호로 셈하지 않는다)
        let best = 0;
        for (let i = 1; i < n; i += 1) {
          if (Math.abs(xs[i]! - r * 100) < Math.abs(xs[best]! - r * 100)) best = i;
        }
        setHover(best);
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
  if (!axis) return chart;
  return (
    <div data-spark-axis className={cn("flex h-9 min-w-0 items-stretch gap-1.5", className)}>
      {/* 세로 눈금: 꼭대기 값과 0(단위는 꼭대기 글에) — 폭이 같아 줄마다 그림 왼쪽 끝이 나란하다 */}
      <span
        aria-hidden
        className={cn(
          "flex shrink-0 flex-col justify-between text-right text-[10px] leading-none text-muted-foreground tabular-nums",
          Y_GUTTER,
        )}
      >
        <span data-y-top className="truncate">
          {format ? format(top) : top}
        </span>
        <span data-y-zero>0</span>
      </span>
      {chart}
    </div>
  );
}

/** 세로 눈금 글의 폭("999 MiB/s"가 든다) — `TimeAxis`가 같은 만큼 들여 쓴다 */
const Y_GUTTER = "w-[3.25rem]";

const MIN = 60_000;
const HOUR = 60 * MIN;
const two = (n: number) => String(n).padStart(2, "0");

/**
 * 가로 눈금(시각)과 그 글: 기간에 맞는 간격 — 1시간은 15분마다 시각(`20:15`), 1일은 6시간마다 시각, 1주는 이틀마다·1개월은
 * 이레마다 날짜(`12-02`), 1년은 석 달마다(`2026-03`). 눈금은 이 브라우저 시간대의 깔끔한 시각(정각·자정·달의 첫날)에 선다.
 */
export function timeTicks(from: number, to: number, range: Range): { at: number; text: string }[] {
  if (!(to > from)) return [];
  const ticks: { at: number; text: string }[] = [];
  const clock = (d: Date) => `${two(d.getHours())}:${two(d.getMinutes())}`;
  const day = (d: Date) => `${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  if (range === "year") {
    const d = new Date(from);
    d.setDate(1);
    d.setHours(0, 0, 0, 0);
    // 석 달 눈금(1·4·7·10월의 첫날)
    for (; d.getTime() <= to; d.setMonth(d.getMonth() + 1)) {
      if (d.getTime() >= from && d.getMonth() % 3 === 0) {
        ticks.push({ at: d.getTime(), text: `${d.getFullYear()}-${two(d.getMonth() + 1)}` });
      }
    }
    return ticks;
  }
  if (range === "week" || range === "month") {
    const every = range === "week" ? 2 : 7;
    const d = new Date(to);
    d.setHours(0, 0, 0, 0);
    // 끝(오늘)에서 거꾸로 — 오늘 자정이 늘 눈금이다
    for (; d.getTime() >= from; d.setDate(d.getDate() - every)) {
      ticks.unshift({ at: d.getTime(), text: day(d) });
    }
    return ticks;
  }
  const step = range === "hour" ? 15 * MIN : 6 * HOUR;
  // 시간대의 어긋남(분 단위 시간대 포함)을 넣어 이 브라우저의 정각에 맞춘다
  const offset = new Date(to).getTimezoneOffset() * MIN;
  for (let at = Math.ceil((from - offset) / step) * step + offset; at <= to; at += step) {
    ticks.push({ at, text: clock(new Date(at)) });
  }
  return ticks;
}

/**
 * 카드 하나의 가로 눈금 줄: 그 카드의 차트들이 같은 창(`from`~`to`)을 그리므로 맨 아래에 한 번만 적는다. `axis` 차트와 같은 만큼
 * 왼쪽을 들여 쓴다. 눈에 보이는 눈금이라 읽어 주기에서는 뺀다(차트의 이름이 기간을 말한다).
 */
export function TimeAxis({
  from,
  to,
  range,
  className,
}: {
  from: number | undefined;
  to: number | undefined;
  range: Range;
  className?: string;
}) {
  const ticks = from !== undefined && to !== undefined ? timeTicks(from, to, range) : [];
  return (
    <div aria-hidden data-time-axis={range} className={cn("flex h-3.5 gap-1.5", className)}>
      <span className={cn("shrink-0", Y_GUTTER)} />
      <span className="relative min-w-0 flex-1 text-[10px] leading-none text-muted-foreground tabular-nums">
        {ticks.map((tick) => {
          const x = ((tick.at - from!) / (to! - from!)) * 100;
          return (
            <span
              key={tick.at}
              className="absolute top-0.5 whitespace-nowrap"
              // 끝에 붙은 눈금 글은 칸 밖으로 나가지 않게 안쪽으로 맞춘다
              style={
                x > 92
                  ? { right: `${100 - x}%` }
                  : { left: `${x}%`, transform: x < 8 ? undefined : "translateX(-50%)" }
              }
            >
              {tick.text}
            </span>
          );
        })}
      </span>
    </div>
  );
}
