import type uPlot from "uplot";

import { formatValue } from "@/charts/format";

// 설정(`test/setup.ts`)은 차트를 가짜로 바꾸므로 진짜 모듈에서 풍선 플러그인만 꺼낸다.
const { tooltipPlugin, timeAxisValues, yRange, yAxisSize, ySplits, Y_AXIS_PAD } =
  await vi.importActual<typeof import("@/charts/TimeChart")>("@/charts/TimeChart");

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
  expect(yRange("bytesRate", 0)).toEqual([0, 1]);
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
    // 짧은 글이면 좁다(차트 자리를 더 준다)
    expect(yAxisSize(["0 %", "50 %", "100 %"], measure)).toBeLessThan(size);
    expect(yAxisSize([], measure)).toBeGreaterThan(0);
  });

  it.each([
    ["percent", 100],
    ["percent", 220],
    ["mib", 8336], // 7.4 GiB + 10 % — "4.9 GiB" 하나만 보이던 메모리 차트
    ["mib", 563],
    ["bytesRate", 1_074_000],
    ["bytesRate", 1],
    ["opsRate", 0.4],
    ["opsRate", 1730],
    ["vcpu", 17.6],
  ] as const)("draws at least three ticks for %s up to %d", (unit, top) => {
    const ticks = ySplits(unit, top);
    expect(ticks.length).toBeGreaterThanOrEqual(3);
    expect(ticks.length).toBeLessThanOrEqual(8);
    expect(ticks[0]).toBe(0);
    expect(ticks.at(-1)!).toBeLessThanOrEqual(top);
    // 눈금 글이 서로 다르다(같은 글이 두 번 나오면 축을 읽을 수 없다)
    const labels = ticks.map((v) => formatValue(v, unit));
    expect(new Set(labels).size).toBe(labels.length);
  });

  it("uses round steps: quarters for percent, powers of two for bytes", () => {
    expect(ySplits("percent", 100)).toEqual([0, 25, 50, 75, 100]);
    expect(ySplits("mib", 8336).map((v) => formatValue(v, "mib"))).toEqual([
      "0 B",
      "2 GiB",
      "4 GiB",
      "6 GiB",
      "8 GiB",
    ]);
    expect(ySplits("bytesRate", 0)).toEqual([0]);
  });
});
