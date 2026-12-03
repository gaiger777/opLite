import type uPlot from "uplot";

import { formatValue } from "@/charts/format";

// 설정(`test/setup.ts`)은 차트를 가짜로 바꾸므로 진짜 모듈에서 풍선 플러그인만 꺼낸다.
const {
  tooltipPlugin,
  compactTimeAxis,
  timeAxisValues,
  yRange,
  yAxisSize,
  ySplits,
  growOnly,
  Y_AXIS_PAD,
  Y_AXIS_MIN,
} = await vi.importActual<typeof import("@/charts/TimeChart")>("@/charts/TimeChart");

/** 플러그인이 쓰는 만큼만 갖춘 uPlot */
function fakePlot(cursor: { idx?: number | null; left?: number }) {
  const over = document.createElement("div");
  Object.defineProperty(over, "clientWidth", { value: 400 });
  document.body.append(over);
  return {
    over,
    cursor,
    // 시각(초), CPU AVG, CPU MAX, CPU MIN, 메모리 AVG
    data: [
      [1_700_000_000, 1_700_000_060],
      [12.5, 40],
      [20, 50],
      [5, 30],
      [null, 7],
    ],
    series: [
      {},
      { label: "CPU", stroke: "rgb(1, 2, 3)" },
      { label: "CPU max" },
      { label: "CPU min" },
      { label: "Memory", stroke: "rgb(4, 5, 6)" },
    ],
  } as unknown as uPlot;
}

function hover(u: uPlot, mains = [1, 4]) {
  const hooks = tooltipPlugin(mains, "percent").hooks as {
    init: (u: uPlot) => void;
    setCursor: (u: uPlot) => void;
  };
  hooks.init(u);
  hooks.setCursor(u);
  const tip = u.over.querySelector<HTMLElement>('[data-slot="chart-tooltip"]')!;
  return { tip, move: () => hooks.setCursor(u) };
}

afterEach(() => document.body.replaceChildren());

it("shows the time and every line's value at the hovered point", () => {
  const { tip } = hover(fakePlot({ idx: 1, left: 100 }));
  expect(tip.style.display).toBe("block");
  expect(tip).toHaveAttribute("aria-hidden", "true");
  expect(tip.className).toContain("pointer-events-none");
  const rows = [...tip.children].map((r) => r.textContent);
  expect(rows).toHaveLength(3);
  expect(rows[1]).toBe("CPU40 %");
  expect(rows[2]).toBe("Memory7 %");
  // MAX·MIN 띠 가장자리는 따로 줄을 만들지 않는다
  expect(tip.textContent).not.toContain("CPU max");
});

it("shows a dash for a missing value", () => {
  const { tip } = hover(fakePlot({ idx: 0, left: 100 }));
  expect(tip.children[2]!.textContent).toBe("Memory—");
});

it("hides when the cursor leaves the plot", () => {
  const u = fakePlot({ idx: 1, left: 100 });
  const { tip, move } = hover(u);
  expect(tip.style.display).toBe("block");
  u.cursor.idx = null;
  u.cursor.left = -10;
  move();
  expect(tip.style.display).toBe("none");
});

describe("time axis labels (plan 77-6)", () => {
  // 2026-11-28 13:40, 13:50 (현지 시각)
  const at = (h: number, m: number, d = 28) => new Date(2026, 10, d, h, m).getTime() / 1000;
  const u = {} as uPlot;

  it("uses the screen language's clock and adds the date on the first tick and day changes", () => {
    const ko = timeAxisValues("ko")(u, [at(13, 40), at(13, 50), at(0, 0, 29)], 0, 50, 600);
    expect(ko[0]).toMatch(/^오후 1:40\n11월 28일$/);
    expect(ko[1]).toBe("오후 1:50");
    expect(ko[2]).toMatch(/\n11월 29일$/);
    const en = timeAxisValues("en")(u, [at(13, 40), at(13, 50)], 0, 50, 600);
    expect(en[0]).toMatch(/^1:40\sPM\nNov 28$/);
    expect(en[1]).toMatch(/^1:50\sPM$/);
  });

  it("shows only dates for day-long steps", () => {
    expect(timeAxisValues("en")(u, [at(0, 0), at(0, 0, 29)], 0, 50, 86_400)).toEqual([
      "Nov 28",
      "Nov 29",
    ]);
  });
});

// 2026-11-30 사용자: CPU 사용률 차트는 0~100% 고정
it("keeps percent charts at 0-100% and fits other units to the data", () => {
  expect(yRange("percent", 0.5)).toEqual([0, 100]);
  expect(yRange("percent", 0)).toEqual([0, 100]);
  expect(yRange("percent", 200)[1]).toBeCloseTo(220);
  expect(yRange("mib", 1000)[1]).toBeCloseTo(1100);
  // 값이 없어도 눈금 셋이 서로 다른 글로 들어갈 만큼 연다
  expect(yRange("bytesRate", 0)).toEqual([0, 4]);
  expect(yRange("opsRate", 0.05)).toEqual([0, 0.4]);
});

describe("y axis (plan 85 — labels were clipped at a fixed 72px)", () => {
  // 글자 하나 7px로 재는 가짜 자(jsdom에는 캔버스가 없다)
  const measure = (text: string) => text.length * 7;

  it("makes the axis wide enough for its longest tick label", () => {
    const labels = [0, 262144, 524288, 786432, 1000038].map((v) => formatValue(v, "bytesRate"));
    expect(labels).toContain("976.6 KiB/s");
    const size = yAxisSize(labels, measure);
    for (const label of labels) {
      expect(measure(label) + Y_AXIS_PAD).toBeLessThanOrEqual(size);
    }
    // 옛 고정 폭(72px)에는 "976.6 KiB/s"가 들어가지 않았다
    expect(size).toBeGreaterThan(72);
  });

  it("shares a minimum width so stacked charts line up, and never shrinks", () => {
    // 흔한 눈금 글은 모두 최소 폭 안 — 쌓인 차트의 그림 왼쪽 끝이 같다
    for (const labels of [["0 %", "100 %"], ["0 B", "8 GiB"], ["0 B/s", "64 MiB/s"], []]) {
      expect(yAxisSize(labels, measure)).toBe(Y_AXIS_MIN);
    }
    expect(yAxisSize(["976.6 KiB/s"], measure)).toBeGreaterThan(Y_AXIS_MIN);
    // 값이 내려가 눈금 글이 짧아져도 축은 그대로다
    expect(growOnly(97, 76)).toBe(97);
    expect(growOnly(76, 97)).toBe(97);
  });

  // [단위, 값의 최대] — `yRange`가 연 범위의 눈금을 본다(차트가 실제로 그리는 것)
  const CASES = [
    ["percent", 12],
    ["percent", 200],
    ["mib", 7578], // 7.4 GiB — "4.9 GiB" 하나만 보이던 메모리 차트
    ["mib", 512],
    ["mib", 0],
    ["bytesRate", 976_600], // 한 단위를 막 넘는 범위(1.05 MiB/s)
    ["bytesRate", 1_300_000],
    ["bytesRate", 5_000_000_000],
    ["bytesRate", 0], // 쉬는 VM: 모두 0
    ["bytesRate", 0.4],
    ["bytesRate", 3],
    ["opsRate", 0],
    ["opsRate", 0.1], // "0/s, 0/s, 0.1/s, 0.1/s"가 나오던 범위
    ["opsRate", 0.37],
    ["opsRate", 1573],
    ["vcpu", 0],
    ["vcpu", 16],
  ] as const;

  it.each(CASES)(
    "draws 3–8 distinct ticks whose labels equal their values for %s up to %d",
    (unit, max) => {
      const [, top] = yRange(unit, max);
      const ticks = ySplits(unit, top);
      expect(ticks.length).toBeGreaterThanOrEqual(3);
      expect(ticks.length).toBeLessThanOrEqual(8);
      expect(ticks[0]).toBe(0);
      expect(ticks.at(-1)!).toBeLessThanOrEqual(top);
      const labels = ticks.map((v) => formatValue(v, unit));
      // 같은 글이 두 번 나오지 않는다
      expect(new Set(labels).size).toBe(labels.length);
      // 글이 값을 반올림하지 않는다: 글을 다시 읽으면 눈금 값이다
      expect(labels.map((label) => parse(label, unit))).toEqual(ticks);
    },
  );

  it("uses round steps: quarters for percent, the top's unit for bytes, tenths at the least", () => {
    expect(ySplits("percent", 100)).toEqual([0, 25, 50, 75, 100]);
    const labels = (unit: "mib" | "bytesRate" | "opsRate", max: number) =>
      ySplits(unit, yRange(unit, max)[1]).map((v) => formatValue(v, unit));
    expect(labels("mib", 7578)).toEqual(["0 B", "2 GiB", "4 GiB", "6 GiB", "8 GiB"]);
    expect(labels("bytesRate", 976_600)).toEqual(["0 B/s", "512 KiB/s", "1 MiB/s"]);
    expect(labels("bytesRate", 0)).toEqual(["0 B/s", "1 B/s", "2 B/s", "3 B/s", "4 B/s"]);
    expect(labels("opsRate", 0.1)).toEqual(["0/s", "0.1/s", "0.2/s", "0.3/s", "0.4/s"]);
    expect(ySplits("bytesRate", 0)).toEqual([0]);
  });
});

/** 눈금 글을 그 단위의 값으로 되읽는다("1.5 MiB/s" → 1572864, "2 GiB"(MiB 단위) → 2048) */
function parse(label: string, unit: "percent" | "mib" | "bytesRate" | "opsRate" | "vcpu"): number {
  const n = parseFloat(label);
  if (unit !== "mib" && unit !== "bytesRate") {
    return n;
  }
  const power = ["B", "KiB", "MiB", "GiB", "TiB"].findIndex((u) =>
    new RegExp(` ${u}(/s)?$`).test(label),
  );
  const bytes = n * 1024 ** power;
  return unit === "mib" ? bytes / 1024 ** 2 : bytes;
}

// 대시보드 2차(사용자: "가로 세로축에 대한 정보도 필요"): 카드 안 작은 차트의 축
describe("compact card chart axes", () => {
  const secs = (...d: [number, number, number, number?, number?]) =>
    new Date(d[0], d[1], d[2], d[3] ?? 0, d[4] ?? 0).getTime() / 1000;

  it("labels the x axis with clock times for 1h and 1d and dates for longer ranges", () => {
    const u = undefined;
    // 1시간·1일: 시각(24시간). 날이 바뀐 눈금은 날짜 — 어느 날인지 알게
    expect(
      compactTimeAxis("hour")(u, [secs(2026, 11, 2, 20, 15), secs(2026, 11, 2, 20, 30)]),
    ).toEqual(["20:15", "20:30"]);
    expect(
      compactTimeAxis("day")(u, [
        secs(2026, 11, 2, 12),
        secs(2026, 11, 2, 18),
        secs(2026, 11, 3, 0),
        secs(2026, 11, 3, 6),
      ]),
    ).toEqual(["12:00", "18:00", "12-03", "06:00"]);
    // 1주·1개월: 날짜
    for (const range of ["week", "month"] as const) {
      expect(compactTimeAxis(range)(u, [secs(2026, 10, 26), secs(2026, 11, 2)])).toEqual([
        "11-26",
        "12-02",
      ]);
    }
    // 1년: 해와 달
    expect(compactTimeAxis("year")(u, [secs(2026, 2, 1), secs(2026, 5, 1)])).toEqual([
      "2026-03",
      "2026-06",
    ]);
  });

  it("labels the y axis with the unit, from zero to the top, in at most four ticks", () => {
    // 0~100 %: 0·50·100
    expect(ySplits("percent", 100, true).map((v) => formatValue(v, "percent"))).toEqual([
      "0 %",
      "50 %",
      "100 %",
    ]);
    for (const [unit, top] of [
      ["mib", 15192],
      ["bytesRate", 140_000_000],
      ["bytesRate", 1_700_000],
      ["percent", 180],
    ] as const) {
      const splits = ySplits(unit, top, true);
      const labels = splits.map((v) => formatValue(v, unit));
      expect(splits[0]).toBe(0);
      expect(splits.length).toBeGreaterThanOrEqual(2);
      expect(splits.length).toBeLessThanOrEqual(4);
      // 눈금 글이 서로 다르고 단위가 붙는다
      expect(new Set(labels).size).toBe(labels.length);
      expect(labels.at(-1)).toMatch(/ (%|[KMGT]iB(\/s)?)$/);
    }
  });

  it("keeps the memory axis at the total so the line reads as used of total", () => {
    // 꼭대기(전체 메모리)를 주면 값이 낮아도 0~전체, 값이 넘으면 값에 맞춘다
    expect(yRange("mib", 3000, 15192)).toEqual([0, 15192]);
    expect(yRange("mib", 20000, 15192)[1]).toBeGreaterThan(20000);
    expect(yRange("percent", 9, 50)).toEqual([0, 100]);
  });
});
