import { useEffect, useMemo, useRef } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";

import { useChartColors, withAlpha, type ChartColors } from "@/charts/chartColors";
import { formatValue, type Unit } from "@/charts/format";
import type { Range } from "@/charts/metrics";
import { formatTime } from "@/lib/format";

/** 차트의 선 하나. `max`·`min`이 있으면 그 사이를 옅은 띠로 그린다. `null`은 끊어 그린다. */
export interface ChartLine {
  label: string;
  /** `--chart-N`의 N - 1 */
  color: number;
  values: (number | null)[];
  max?: (number | null)[];
  min?: (number | null)[];
  /** 시리즈 색 대신 상태 색(용량 예측의 주의·가득 기준선 — 계획 81) */
  tone?: "warning" | "danger";
  /** 점선(캔버스 `setLineDash`, 예: `[6, 4]`) */
  dash?: number[];
  /** 선 아래를 옅게 채운다(홈 자원 카드 — 선 하나짜리 차트) */
  fill?: boolean;
}

export interface ChartMark {
  /** 유닉스 ms */
  time: number;
  symbol: string;
  tone?: "danger";
}

export interface TimeChartProps {
  /** 점마다의 시각(유닉스 ms) */
  times: number[];
  lines: ChartLine[];
  unit: Unit;
  height: number;
  /**
   * 카드 안의 작은 차트(대시보드 2차): 축 글 11px, 좁은 세로축, 가로축 눈금은 `range`에 맞춘 짧은 숫자 꼴(1시간·1일은 시각
   * `20:15`, 1주·1개월은 날짜 `12-02`, 1년은 `2026-03`).
   */
  compact?: Range;
  /**
   * 가로축 창 `[시작, 끝]`(유닉스 ms). 주면 자료의 처음·끝이 아니라 이 창을 그린다 — 1시간 실시간 차트가 새 점마다 창을 5초씩
   * 밀어(끝 점이 늘 오른쪽 끝) 선이 왼쪽으로 흐른다. 자료만 바뀌므로 캔버스만 다시 그린다(자리·크기는 그대로).
   */
  window?: [number, number];
  /** 시각마다의 일(자동 확장의 늘림·줄임·실패 — 계획 178): 세로 점선과 꼭대기의 기호. 화면 읽기 글은 부르는 쪽이 둔다. */
  marks?: ChartMark[];
  /** 세로축 꼭대기를 이 값 이상으로(메모리 차트의 전체 메모리 — 사용 선이 "얼마 중 얼마"로 읽히게) */
  top?: number;
}

/**
 * y축 범위. 백분율(CPU 사용률)은 0~100% 고정 — 최댓값에 맞추면 0.5%의 흔들림이 차트 가득 큰 부하처럼 보였다(2026-11-30 사용자).
 * 100%를 넘는 값(여러 vCPU를 쓰는 VM 따위)이 있으면 그만큼 넓힌다. 그 밖의 단위는 최댓값 + 10%.
 */
export function yRange(unit: Unit, max: number, top?: number): [number, number] {
  if (unit === "percent") {
    return [0, max > 100 ? max * 1.1 : 100];
  }
  if (top !== undefined && top > 0 && max <= top) {
    return [0, top];
  }
  // 값이 없거나 아주 작아도 눈금 셋이 서로 다른 글로 들어갈 만큼은 연다(`Y_STEP_FLOOR` × 4)
  return [0, Math.max(max * 1.1, Y_STEP_FLOOR[unit] * 4)];
}

/** 세로축 눈금 선(10px)·글과의 틈(5px)·왼쪽 여유 */
export const Y_AXIS_PAD = 20;
/**
 * 축의 최소 폭. 위아래로 쌓인 차트(CPU "100 %", 디스크 "64 MiB/s")의 그림 왼쪽 끝이 나란하도록 흔한 눈금 글이 다 드는
 * 폭을 함께 쓴다 — 이보다 긴 글("976.6 KiB/s")이 있는 차트만 더 넓다.
 */
export const Y_AXIS_MIN = 76;
/** 카드 안 작은 차트의 축 최소 폭("100 %"가 드는 폭 — 긴 글이면 넓어진다) */
export const Y_AXIS_MIN_COMPACT = 44;

/**
 * 세로축 폭: 가장 긴 눈금 글이 축 안에 다 들어가게(`measure`는 그 글의 px 폭). 글이 없으면 최소 폭이다.
 */
export function yAxisSize(
  labels: readonly string[],
  measure: (text: string) => number,
  min = Y_AXIS_MIN,
): number {
  const widest = Math.max(0, ...labels.map(measure));
  return Math.max(min, Math.ceil(widest) + Y_AXIS_PAD);
}

/** 축 폭은 줄지 않는다: 지금까지의 폭과 새로 잰 폭 가운데 큰 것 */
export function growOnly(before: number, measured: number): number {
  return Math.max(before, measured);
}

const BINARY_UNITS: readonly Unit[] = ["mib", "bytesRate"];

/**
 * 눈금 간격의 바닥: 눈금 글(`formatValue`)이 값을 그대로 쓸 수 있는 가장 작은 간격. 소수 한 자리로 쓰는 단위는 0.1,
 * 바이트·MiB는 1(그 아래 간격은 "0.3 B/s"·"0.8 B/s"처럼 반올림된 글이 된다).
 */
export const Y_STEP_FLOOR: Record<Unit, number> = {
  percent: 0.1,
  opsRate: 0.1,
  vcpu: 0.1,
  celsius: 0.1,
  watts: 0.1,
  count: 1,
  ms: 0.1,
  mib: 1,
  bytesRate: 1,
};

/**
 * 세로축 눈금 값(0부터 `top`까지): **적어도 셋**(메모리 차트에 "4.9 GiB" 하나만 있던 것 — 계획 85 진단 C10), 많아야 여덟.
 * 눈금 글이 눈금 값과 같고 서로 다르게 간격을 고른다:
 * - 바이트 단위는 `top`의 단위(KiB·MiB·…)로 0.5·1·2·4·…·512 — "512 KiB · 1 MiB · 1.5 MiB", "2 GiB · 4 GiB · 6 GiB"
 * - 그 밖은 1·2·2.5·5 × 10ⁿ(0.1 단위에서는 1·2·5 — 0.25는 소수 한 자리로 못 쓴다)
 * - 0~100 % 차트는 25 % 간격
 * 간격은 단위의 바닥(`Y_STEP_FLOOR`) 아래로 내려가지 않는다.
 */
export function ySplits(unit: Unit, top: number, compact = false): number[] {
  if (!(top > 0) || !Number.isFinite(top)) {
    return [0];
  }
  const floor = Y_STEP_FLOOR[unit];
  let step: number;
  if (unit === "percent" && top === 100) {
    // 작은 차트는 0·50·100 %(눈금 글 다섯이 100px 높이에 빽빽하다)
    step = compact ? 50 : 25;
  } else if (BINARY_UNITS.includes(unit)) {
    // top의 단위(1024ⁿ)로 본 값 t(1 ≤ t < 1024): t ÷ 간격이 3 이상인 가장 큰 2ᵏ, 다만 0.5 단위 아래로는 가지 않는다
    const scale = 1024 ** Math.max(0, Math.floor(Math.log(top) / Math.log(1024)));
    const t = top / scale;
    step = Math.max(0.5, 2 ** Math.floor(Math.log2(t / 3))) * scale;
  } else {
    const base = Math.max(floor, 10 ** Math.floor(Math.log10(top / 3)));
    // 0.1 단위에서 2.5배(0.25)는 글로 쓸 수 없다
    const steps = base < 1 ? [1, 2, 5] : [1, 2, 2.5, 5];
    step = base * Math.max(...steps.filter((m) => top / (base * m) >= 3), 1);
  }
  step = Math.max(step, floor);
  // 작은 차트는 눈금 넷까지(0 포함) — 간격을 두 배씩 넓힌다
  while (compact && top / step > 4 - 1e-9) {
    step *= 2;
  }
  const count = Math.floor(top / step + 1e-9);
  // 0.1 × 3 = 0.30000000000000004 같은 꼬리를 뗀다
  return Array.from({ length: count + 1 }, (_, i) => +(i * step).toPrecision(12));
}

/** 그리는 동안 바뀌는 값(창·꼭대기)을 차트를 다시 만들지 않고 읽게 하는 상자 */
interface Live {
  window?: [number, number];
  top?: number;
  marks?: ChartMark[];
}

/** 일의 세로 점선과 기호를 선 위에 그린다. */
function marksPlugin(colors: ChartColors, live: { current: Live }): uPlot.Plugin {
  return {
    hooks: {
      draw: (u) => {
        const { ctx, bbox } = u;
        ctx.save();
        ctx.font = `${11 * uPlot.pxRatio}px sans-serif`;
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        ctx.setLineDash([3 * uPlot.pxRatio, 3 * uPlot.pxRatio]);
        for (const m of live.current.marks ?? []) {
          const x = Math.round(u.valToPos(m.time / 1000, "x", true));
          if (x < bbox.left || x > bbox.left + bbox.width) {
            continue;
          }
          ctx.strokeStyle = ctx.fillStyle = m.tone ? colors[m.tone] : colors.text;
          ctx.beginPath();
          ctx.moveTo(x, bbox.top + 14 * uPlot.pxRatio);
          ctx.lineTo(x, bbox.top + bbox.height);
          ctx.stroke();
          ctx.fillText(m.symbol, x, bbox.top);
        }
        ctx.restore();
      },
    },
  };
}

function options(
  lines: ChartLine[],
  unit: Unit,
  width: number,
  height: number,
  colors: ChartColors,
  compact: Range | undefined,
  live: { current: Live },
): uPlot.Options {
  let widest = 0;
  const series: uPlot.Series[] = [{}];
  const bands: uPlot.Band[] = [];
  const mains: number[] = [];
  for (const line of lines) {
    const color = line.tone ? colors[line.tone] : colors.series[line.color % colors.series.length]!;
    mains.push(series.length);
    series.push({
      label: line.label,
      stroke: color,
      width: 1.5,
      points: { show: false },
      ...(line.dash && { dash: line.dash }),
      ...(line.fill && { fill: withAlpha(color, 0.14) }),
    });
    if (line.max && line.min) {
      const edge = { stroke: withAlpha(color, 0.25), width: 1, points: { show: false } };
      series.push({ label: `${line.label} max`, ...edge }, { label: `${line.label} min`, ...edge });
      bands.push({ series: [series.length - 2, series.length - 1], fill: withAlpha(color, 0.12) });
    }
  }
  const axis = {
    stroke: colors.text,
    grid: { stroke: colors.grid, width: 1 },
    ticks: { stroke: colors.grid, width: 1 },
    ...(compact && { font: `11px ${getComputedStyle(document.body).fontFamily || "sans-serif"}` }),
  };
  const language = document.documentElement.lang || "en";
  return {
    width,
    height,
    series,
    bands,
    legend: { show: false },
    plugins: [tooltipPlugin(mains, unit), marksPlugin(colors, live)],
    ...(compact && { padding: [8, 8, 0, 0] as uPlot.Padding }),
    scales: {
      x: {
        range: (_u, min, max) => {
          const w = live.current.window;
          return w ? [w[0] / 1000, w[1] / 1000] : [min, max];
        },
      },
      y: { range: (_u, _min, max) => yRange(unit, max, live.current.top) },
    },
    axes: [
      compact
        ? // 작은 차트: 짧은 숫자 꼴("20:15"·"12-02")이라 눈금 사이 56px이면 겹치지 않는다
          { ...axis, space: 56, size: 26, values: compactTimeAxis(compact) }
        : // 눈금 사이 80px — 기본 50px이면 "오후 12:40"처럼 긴 시각 글이 넓은 차트에서 서로 겹친다.
          { ...axis, space: 80, values: timeAxisValues(language) },
      {
        ...axis,
        // 축 폭은 눈금 글에 맞춘다(72px 고정이던 때 "976.6 KiB/s"가 "76.6"으로 잘렸다 — 계획 85 진단 C10)
        size: (u, values, axisIdx, cycle) => {
          const self = u.axes[axisIdx] as uPlot.Axis & { _size?: number; font?: unknown };
          // uPlot은 크기가 바뀌면 다시 재어 본다 — 둘째 바퀴부터는 정한 값을 그대로(끝없이 돌지 않게)
          if (cycle > 1 && self._size) {
            return self._size;
          }
          const font = Array.isArray(self.font) ? String(self.font[0]) : undefined;
          if (font) {
            u.ctx.font = font;
          }
          // 이 차트가 사는 동안 축은 넓어지기만 한다(값이 오르내릴 때 그림이 좌우로 떨리지 않게)
          widest = growOnly(
            widest,
            yAxisSize(
              values ?? [],
              (text) => u.ctx.measureText(text).width / uPlot.pxRatio,
              compact ? Y_AXIS_MIN_COMPACT : Y_AXIS_MIN,
            ),
          );
          return widest;
        },
        splits: (_u, _axisIdx, _min, max) => ySplits(unit, max, !!compact),
        values: (_u, splits) => splits.map((v) => formatValue(v, unit)),
      },
    ],
  };
}

/**
 * x축 눈금 글(계획 77-6): 화면 언어의 시각 형식(ko "오후 1:40", en "1:40 PM" — 12/24시간은 그 언어의 관례). uPlot 기본은 언어와
 * 상관없이 "1:40pm"이다. 하루 넘는 간격이면 날짜만, 아니면 시각이고 첫 눈금과 날이 바뀐 눈금에는 날짜를 둘째 줄에 더한다.
 * `splits`는 초다.
 */
export function timeAxisValues(language: string) {
  const time = new Intl.DateTimeFormat(language, { hour: "numeric", minute: "2-digit" });
  const day = new Intl.DateTimeFormat(language, { month: "short", day: "numeric" });
  return (_u: uPlot, splits: number[], _axis: number, _space: number, incr: number): string[] => {
    let prev: string | null = null;
    return splits.map((split) => {
      const date = new Date(split * 1000);
      const today = day.format(date);
      if (incr >= 86_400) {
        return today;
      }
      const text = prev === today ? time.format(date) : `${time.format(date)}\n${today}`;
      prev = today;
      return text;
    });
  };
}

/**
 * 작은 차트의 x축 눈금 글(대시보드 2차 — "가로축 정보가 필요하다"): 범위에 맞는 짧고 정확한 숫자 꼴, 이 브라우저의 시간대.
 * 1시간·1일은 시각(`20:15` — 24시간), 1주·1개월은 날짜(`12-02`), 1년은 해와 달(`2026-03`). 시각 눈금에서 날이 바뀌면 그 눈금은
 * 날짜(`12-03`)다 — 어느 날인지 알게. `splits`는 초다.
 */
export function compactTimeAxis(range: Range) {
  const two = (n: number) => String(n).padStart(2, "0");
  const day = (d: Date) => `${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  return (_u: unknown, splits: number[]): string[] => {
    let prev: string | null = null;
    return splits.map((split) => {
      const d = new Date(split * 1000);
      if (range === "year") {
        return `${d.getFullYear()}-${two(d.getMonth() + 1)}`;
      }
      if (range === "week" || range === "month") {
        return day(d);
      }
      const today = day(d);
      const text =
        prev !== null && prev !== today ? today : `${two(d.getHours())}:${two(d.getMinutes())}`;
      prev = today;
      return text;
    });
  };
}

/**
 * 가리키는 시각의 값 풍선(범례를 끄면 uPlot은 십자선만 그린다). 차트 위 겹(`u.over`)에 붙고 포인터를 가로채지 않는다.
 * `mains`는 AVG 선의 시리즈 번호(MAX·MIN 띠 가장자리는 빼고)다. 값은 `setData`로 바뀌어도 늘 `u.data`에서 읽는다.
 */
export function tooltipPlugin(mains: number[], unit: Unit): uPlot.Plugin {
  let tip: HTMLDivElement | null = null;
  const row = (text: string, value?: string, color?: string) => {
    const el = document.createElement("div");
    el.className = "flex items-center gap-1.5";
    if (color) {
      const dot = document.createElement("span");
      dot.className = "inline-block size-2 shrink-0 rounded-full";
      dot.style.background = color;
      el.append(dot);
    }
    const name = document.createElement("span");
    name.textContent = text;
    el.append(name);
    if (value !== undefined) {
      const v = document.createElement("span");
      v.className = "ml-auto pl-3 font-medium tabular-nums";
      v.textContent = value;
      el.append(v);
    }
    return el;
  };
  return {
    hooks: {
      init: (u) => {
        tip = document.createElement("div");
        tip.setAttribute("aria-hidden", "true");
        tip.dataset.slot = "chart-tooltip";
        tip.className =
          "pointer-events-none absolute top-1 left-0 z-10 rounded-md border bg-popover px-2 py-1 text-xs whitespace-nowrap text-popover-foreground shadow-md";
        tip.style.display = "none";
        u.over.append(tip);
      },
      setCursor: (u) => {
        if (!tip) {
          return;
        }
        const { idx, left } = u.cursor;
        const time = idx === null || idx === undefined ? undefined : u.data[0][idx];
        if (time === undefined || left === undefined || left < 0) {
          tip.style.display = "none";
          return;
        }
        tip.replaceChildren(
          row(formatTime(new Date(time * 1000), document.documentElement.lang || "en")),
          ...mains.map((i) => {
            const s = u.series[i];
            const color = typeof s?.stroke === "string" ? s.stroke : undefined;
            return row(String(s?.label ?? ""), formatValue(u.data[i]?.[idx!], unit), color);
          }),
        );
        tip.style.display = "block";
        // 커서 오른쪽, 넘치면 왼쪽
        const width = tip.offsetWidth;
        const room = u.over.clientWidth;
        const x = left + 12 + width > room ? left - 12 - width : left + 12;
        tip.style.transform = `translateX(${Math.max(0, Math.round(x))}px)`;
      },
    },
  };
}

/** uPlot의 데이터: 시각(초)과 선마다 AVG(·MAX·MIN) 열 */
function toData(times: number[], lines: ChartLine[]): uPlot.AlignedData {
  const columns: (number | null)[][] = [];
  for (const line of lines) {
    columns.push(line.values);
    if (line.max && line.min) {
      columns.push(line.max, line.min);
    }
  }
  return [times.map((t) => t / 1000), ...columns] as uPlot.AlignedData;
}

/**
 * uPlot 시간 차트. 폭은 컨테이너를 따르고(`ResizeObserver`), 색은 테마 토큰에서 읽는다. 무거우므로
 * `lazyTimeChart`로 차트를 그릴 때만 내려받는다. 시험에서는 가짜로 바꾼다(`test/setup.ts`).
 */
export default function TimeChart({
  times,
  lines,
  unit,
  height,
  compact,
  window: span,
  top,
  marks,
}: TimeChartProps) {
  const box = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const colors = useChartColors();
  const data = useMemo(() => toData(times, lines), [times, lines]);
  // 선의 구성이 바뀔 때만 차트를 새로 만든다. 값만 바뀌면 `setData`다.
  const shape = lines
    .map((l) => `${l.label}:${l.color}:${l.tone}:${l.dash}:${l.fill}:${l.max && l.min ? 1 : 0}`)
    .join("|");
  const latest = useRef({ data, lines });
  const live = useRef<Live>({ window: span, top, marks });
  const from = span?.[0];
  const to = span?.[1];

  // 새 값은 그리던 차트에 넣는다. 아래에서 차트를 새로 만들 때도 이 값을 쓴다(이 효과가 먼저 돈다). 창·꼭대기는 눈금 셈이
  // 읽는 상자에 먼저 넣는다 — `setData`가 눈금을 다시 잡으며 읽는다.
  useEffect(() => {
    latest.current = { data, lines };
    live.current = {
      window: from === undefined || to === undefined ? undefined : [from, to],
      top,
      marks,
    };
    plot.current?.setData(data);
  }, [data, lines, from, to, top, marks]);

  useEffect(() => {
    const el = box.current!;
    const { data: first, lines: current } = latest.current;
    const u = new uPlot(
      options(current, unit, el.clientWidth || 300, height, colors, compact, live),
      first,
      el,
    );
    plot.current = u;
    const observer = new ResizeObserver(([entry]) => {
      const width = Math.floor(entry?.contentRect.width ?? 0);
      if (width > 0 && width !== u.width) {
        u.setSize({ width, height });
      }
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      u.destroy();
      plot.current = null;
    };
  }, [shape, unit, height, colors, compact]);

  return <div ref={box} className="w-full" />;
}
