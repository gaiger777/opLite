import { http, HttpResponse } from "msw";

import { bucketize, sparkPath, sparkXs, timeTicks } from "@/dashboard/Sparkline";
import { fillText } from "@/dashboard/ResourcesWidget";
import i18n from "@/i18n";
import {
  clusterLive,
  emptyLive,
  livePart,
  liveSeries,
  readChartRange,
  refreshSecs,
  smoothLive,
  fetchNodeLive,
  fetchVmUsage,
  historyTrend,
  lastValue,
  mergeSamples,
  nodeTrend,
  rateText,
  RERANK_MS,
  type VmUsage,
  historyQuery,
  homeRangeOf,
} from "@/dashboard/usage";
import { apiUrl, server } from "@/test/server";

const HOUR = 60 * 60 * 1000;

it("appends only newer points and keeps the last hour", () => {
  const old = [{ t: 1 }, { t: 2 }, { t: 3 }];
  expect(mergeSamples(old, [{ t: 2 }, { t: 3 }, { t: 4 }]).map((s) => s.t)).toEqual([1, 2, 3, 4]);
  expect(mergeSamples([{ t: 0 }], [{ t: HOUR }, { t: HOUR + 5 }]).map((s) => s.t)).toEqual([
    HOUR,
    HOUR + 5,
  ]);
  expect(lastValue([1, 2, null])).toBe(2);
  expect(lastValue([null])).toBeNull();
});

it("turns node samples and history into percent memory, summed disk I/O and network", () => {
  const trend = nodeTrend([
    {
      t: 1,
      cpu: 10,
      mem_used_mib: 512,
      mem_total_mib: 1024,
      disk_read_bps: 1,
      disk_write_bps: 2,
      net_rx_bps: 4,
      net_tx_bps: 1,
    },
    { t: 2, cpu: null },
  ]);
  expect(trend).toEqual({
    t: [1, 2],
    cpu: [10, null],
    mem: [50, null],
    io: [3, null],
    net: [5, null],
    rx: [4, null],
    tx: [1, null],
  });
  const history = historyTrend(
    {
      start: 1000,
      step_ms: 60_000,
      columns: {
        cpu: { avg: [5, 6] },
        mem_used: { avg: [1, 2] },
        mem_total: { avg: [4, 4] },
        disk_read: { avg: [1, null] },
        disk_write: { avg: [null, null] },
        net_rx: { avg: [null, 7] },
        net_tx: { avg: [null, 3] },
      },
    } as never,
    "node",
  );
  expect(history).toEqual({
    t: [1000, 61_000],
    cpu: [5, 6],
    mem: [25, 50],
    io: [1, null],
    net: [null, 10],
    rx: [null, 7],
    tx: [null, 3],
  });
});

it("asks the node metrics again with since and joins the new points", async () => {
  const asked: (string | null)[] = [];
  server.use(
    http.get(apiUrl("/metrics/nodes"), ({ request }) => {
      const since = new URL(request.url).searchParams.get("since");
      asked.push(since);
      return HttpResponse.json({
        nodes: [
          { node: "n1", samples: since ? [{ t: 20, cpu: 3 }] : [{ t: 10, cpu: 1 }] },
          { node: "n2", samples: since ? [{ t: 15, cpu: 4 }] : [{ t: 5, cpu: 2 }] },
        ],
        unreachable: [],
        unsupported: [],
      });
    }),
  );
  const first = await fetchNodeLive(undefined);
  const second = await fetchNodeLive(first);
  // 노드 시계마다 다르니 가장 이른 끝 시각부터 묻고 겹친 점은 버린다.
  expect(asked).toEqual([null, "5"]);
  expect(second.series.n1!.map((s) => s.t)).toEqual([10, 20]);
  expect(second.series.n2!.map((s) => s.t)).toEqual([5, 15]);
});

it("does not hold since back on a node that stopped answering", async () => {
  const asked: (string | null)[] = [];
  let calls = 0;
  server.use(
    http.get(apiUrl("/metrics/nodes"), ({ request }) => {
      asked.push(new URL(request.url).searchParams.get("since"));
      calls += 1;
      // 두 번째부터 n2는 답하지 않는다(닿지 않음).
      const nodes =
        calls === 1
          ? [
              { node: "n1", samples: [{ t: 10, cpu: 1 }] },
              { node: "n2", samples: [{ t: 5, cpu: 2 }] },
            ]
          : [{ node: "n1", samples: [{ t: 10 + calls * 5, cpu: 1 }] }];
      return HttpResponse.json({
        nodes,
        unreachable: calls === 1 ? [] : ["n2"],
        unsupported: [],
      });
    }),
  );
  const first = await fetchNodeLive(undefined);
  const second = await fetchNodeLive(first);
  const third = await fetchNodeLive(second);
  // 둘째는 아직 n2가 답했던 시각부터, 셋째는 답한 n1의 끝 시각부터(리뷰 C1)
  expect(asked).toEqual([null, "5", "20"]);
  // 답하지 않는 노드의 옛 점은 둔다(선이 끊기지 않게).
  expect(third.series.n2!.map((s) => s.t)).toEqual([5]);
  expect(third.answered).toEqual(["n1"]);
});

const usage = (vm: string, samples: { t: number; cpu?: number }[]): VmUsage => ({
  vm,
  name: vm,
  phase: "running",
  node: "n1",
  alloc: { vcpus: 2, memory_mib: 2048, disk_bytes: 1 << 30 },
  usage: "ok",
  samples,
});

it("ranks VMs once a minute and only asks for new points of the same VMs in between", async () => {
  const asked: Record<string, string>[] = [];
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      const q = Object.fromEntries(new URL(request.url).searchParams);
      asked.push(q);
      const vms = q.sort
        ? [usage("b", [{ t: 1, cpu: 90 }]), usage("a", [{ t: 2, cpu: 50 }])]
        : // 이름 순으로 오지만 지난 순위를 지킨다.
          [usage("a", [{ t: 7, cpu: 99 }]), usage("b", [{ t: 6, cpu: 10 }])];
      return HttpResponse.json({ vms, total: 9, unreachable: [], unsupported: [] });
    }),
  );
  const first = await fetchVmUsage("cpu", 8, undefined, 1000);
  expect(asked[0]).toEqual({ sort: "cpu", limit: "8" });
  expect(first.vms.map((v) => v.vm)).toEqual(["b", "a"]);
  const second = await fetchVmUsage("cpu", 8, first, 1000 + 5000);
  expect(asked[1]).toEqual({ vms: "b,a", limit: "8", since: "1" });
  expect(second.vms.map((v) => v.vm)).toEqual(["b", "a"]);
  expect(second.vms[0]!.samples.map((s) => s.t)).toEqual([1, 6]);
  expect(second.total).toBe(9);
  await fetchVmUsage("cpu", 8, second, 1000 + RERANK_MS);
  expect(asked[2]).toEqual({ sort: "cpu", limit: "8" });
  // 창을 주면(홈 노드별 — VM 100대) 순위를 매길 때도 점은 처음엔 창만큼, 그 뒤로는 지난 점 뒤로만 받는다
  const windowed = await fetchVmUsage("cpu", 100, undefined, 400_000, 300_000);
  expect(asked[3]).toEqual({ sort: "cpu", limit: "100", since: "100000" });
  await fetchVmUsage("cpu", 100, windowed, 400_000 + RERANK_MS, 300_000);
  expect(asked[4]).toEqual({ sort: "cpu", limit: "100", since: "1" });
});

it("breaks the sparkline at unknown points", () => {
  const { line, area } = sparkPath([0, 50, null, 100], 100, 10);
  expect(line).toBe("M0,10L33.33,5M100,0L100.01,0");
  expect(area.match(/Z/g)).toHaveLength(2);
  expect(sparkPath([], 1, 10)).toEqual({ line: "", area: "" });
});

it("keeps the rate text short for the narrow value cells", () => {
  expect(rateText(0)).toBe("0 B/s");
  expect(rateText(5.3 * 1024 * 1024)).toBe("5.3 MiB/s");
  expect(rateText(44.4 * 1024 * 1024)).toBe("44 MiB/s");
  // 1000 넘으면 다음 단위(9자 안)
  expect(rateText(1022 * 1024)).toBe("1 MiB/s");
  expect(rateText(999.7)).toBe("1 KiB/s");
});

it("averages dense points into buckets so a long range does not draw a saw", () => {
  expect(bucketize([1, 2, 3], [1, 2, 3], 4)).toEqual({ values: [1, 2, 3], times: [1, 2, 3] });
  // 6점 → 3묶음: 평균, 모르는 점은 빼고, 모두 모르면 null, 시각은 묶음의 마지막
  expect(bucketize([0, 10, null, 4, null, null], [0, 1, 2, 3, 4, 5], 3)).toEqual({
    values: [5, 4, null],
    times: [1, 3, 5],
  });
  // 묶음은 시각에 맞춘다(대시보드 2차): 창이 한 점 밀려도 지난 묶음의 값은 그대로이고 끝 묶음만 바뀐다 — 번호로 묶으면 새 점마다
  // 모든 묶음의 경계가 밀려 선 전체가 흔들렸다
  const at = (from: number, n: number) => Array.from({ length: n }, (_, i) => (from + i) * 5000);
  const val = (from: number, n: number) => Array.from({ length: n }, (_, i) => (from + i) % 7);
  const before = bucketize(val(0, 720), at(0, 720), 120);
  const after = bucketize(val(1, 720), at(1, 720), 120);
  expect(before.times![10]).toBe(after.times![10]);
  expect(before.values.slice(1, 119)).toEqual(after.values.slice(1, 119));
  // 끝 묶음은 아직 차는 중: 새 5초 점이 오면 그 시각으로 나아간다
  expect(after.times!.at(-1)).toBe(720 * 5000);
  expect(before.times!.at(-1)).toBe(719 * 5000);
  expect(
    bucketize(
      Array.from({ length: 720 }, (_, i) => i),
      undefined,
    ).values,
  ).toHaveLength(60);
});

it("asks the dashboard VMs since the last point of the VMs that were read", async () => {
  const asked: Record<string, string>[] = [];
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      asked.push(Object.fromEntries(new URL(request.url).searchParams));
      return HttpResponse.json({
        vms: [usage("a", [{ t: 50, cpu: 1 }]), { ...usage("b", []), usage: "stopped" }],
        total: 2,
        unreachable: [],
        unsupported: [],
      });
    }),
  );
  // b는 꺼져 옛 점(t 3)만 남았다 — 그 점에 `since`가 묶이지 않는다(리뷰 C1).
  const prev = {
    vms: [
      usage("a", [{ t: 40, cpu: 1 }]),
      { ...usage("b", [{ t: 3, cpu: 1 }]), usage: "stopped" as const },
    ],
    total: 2,
    unreachable: [],
    unsupported: [],
    rankedAt: 1000,
  };
  await fetchVmUsage("cpu", 8, prev, 2000);
  expect(asked[0]!.since).toBe("40");
});

it("moves saved old home periods to the nearest new one and asks history by range", () => {
  expect(["1h", "6h", "24h", "7d", "30d", "1y"].map(homeRangeOf)).toEqual([
    "hour",
    "day",
    "day",
    "week",
    "month",
    "year",
  ]);
  expect(homeRangeOf("week")).toBe("week");
  expect(homeRangeOf(null)).toBe("hour");
  expect(homeRangeOf("12h")).toBe("hour");
  expect(historyQuery("month")).toEqual({ range: "month", points: 120 });
});

// 대시보드 2차(사용자: "실시간인데 차트 움직임이 느리다"): 1시간 차트의 끝은 노드의 5초 점이 먹인다
describe("live cluster line from the 5 s node samples", () => {
  const T = 1_800_000_000_000;
  const s = (i: number, skew: number, cpu: number, extra: object = {}) => ({
    t: T + i * 5000 + skew,
    cpu,
    mem_used_mib: 1000,
    mem_total_mib: 4000,
    disk_read_bps: 10,
    disk_write_bps: 20,
    net_rx_bps: 1,
    net_tx_bps: 2,
    ...extra,
  });
  // 두 노드가 2초 어긋나게 잰다(실습 환경에서 본 그대로). a는 8스레드, b는 24스레드
  const a = [0, 1, 2, 3].map((i) => s(i, 91, 10));
  const b = [0, 1, 2].map((i) => s(i, 2279, 30));
  const cpus = { a: 8, b: 24 };

  it("sums nodes on a 5 s grid, weights CPU by threads and stops where every node has answered", () => {
    const live = clusterLive({ a, b }, ["a", "b"], cpus);
    // a의 넷째 점은 b가 아직 다다르지 않았다 — 한 노드만의 합으로 선이 꺼지지 않게 기다린다
    expect(live.t).toEqual([T, T + 5000, T + 10000]);
    expect(live.cpu).toEqual([25, 25, 25]);
    expect(live.memUsed).toEqual([2000, 2000, 2000]);
    expect(live.memTotal).toEqual([8000, 8000, 8000]);
    expect(live.io).toEqual([60, 60, 60]);
    expect(live.net).toEqual([6, 6, 6]);
  });

  it("advances by one point per 5 s sample: the newest point appears as soon as the nodes report it", () => {
    const before = clusterLive({ a, b }, ["a", "b"], cpus);
    const after = clusterLive({ a, b: [...b, s(3, 2279, 70)] }, ["a", "b"], cpus);
    // 지난 점은 그대로(다시 그려도 자리가 같다), 끝에 한 점이 붙는다 — 5초 뒤의 것
    expect(after.t.slice(0, -1)).toEqual(before.t);
    expect(after.cpu.slice(0, -1)).toEqual(before.cpu);
    expect(after.t.at(-1)! - before.t.at(-1)!).toBe(5000);
    expect(after.cpu.at(-1)).toBe((10 * 8 + 70 * 24) / 32);
  });

  it("bridges one skipped grid slot and leaves out a node that stopped answering", () => {
    // 5.003초 간격이 눈금 하나를 건너뛰면 바로 앞 점으로 메운다
    const gap = [s(0, 2400, 30), s(2, 2400, 30)];
    expect(clusterLive({ a, b: gap }, ["a", "b"], cpus).cpu).toEqual([25, 25, 25]);
    // 답하지 않는 노드에 묶이지 않는다: 그 노드의 옛 점은 그 시각의 합에만 든다
    const live = clusterLive({ a, b: b.slice(0, 1) }, ["a"], cpus);
    expect(live.t).toHaveLength(4);
    expect(live.cpu).toEqual([25, 25, 10, 10]);
    expect(clusterLive({}, [], {})).toEqual(emptyLive());
  });

  it("splits the newest point into the share of each node", () => {
    const data = {
      series: { a, b: [...b, s(3, 2279, 70, { net_rx_bps: 5 })] },
      answered: ["a", "b"],
    };
    const whole = liveSeries(smoothLive(clusterLive(data.series, data.answered, cpus))).columns;
    const part = (id: string) => livePart(data, cpus, id).columns;
    const [pa, pb] = [part("a"), part("b")];
    for (const f of ["mem_used", "mem_total", "disk_read", "disk_write", "net_rx", "net_tx"]) {
      expect(pa[f]!.avg.at(-1)! + pb[f]!.avg.at(-1)!).toBeCloseTo(whole[f]!.avg.at(-1)!);
    }
    const [ca, cb] = [pa.cpu!.avg.at(-1)!, pb.cpu!.avg.at(-1)!];
    expect((ca * 8 + cb * 24) / 32).toBeCloseTo(whole.cpu!.avg.at(-1)!);
  });

  it("smooths to 15 s points whose newest point still moves with every 5 s sample", () => {
    const line = (n: number) =>
      clusterLive({ a: Array.from({ length: n }, (_, i) => s(i, 0, i * 3)) }, ["a"], { a: 1 });
    const six = smoothLive(line(6));
    const seven = smoothLive(line(7));
    const eight = smoothLive(line(8));
    // 다 찬 묶음은 바뀌지 않는다(15초 평균 — 톱니가 되지 않게)
    expect(seven.cpu.slice(0, six.cpu.length)).toEqual(six.cpu);
    expect(six.cpu).toEqual([3, 12]);
    // 끝 묶음은 차는 중: 5초 점이 올 때마다 시각(가로)과 값(세로)이 함께 나아간다
    expect(seven.t.at(-1)).toBe(T + 6 * 5000);
    expect(eight.t.at(-1)).toBe(T + 7 * 5000);
    expect([seven.cpu.at(-1), eight.cpu.at(-1)]).toEqual([18, 19.5]);
    expect(eight.t).toHaveLength(seven.t.length);
  });
});

it("remembers the range per chart and falls back to the old page-level period", () => {
  localStorage.clear();
  expect(readChartRange("u", "cpu")).toBe("hour");
  localStorage.setItem("opl.u.home.range", "7d");
  expect(readChartRange("u", "cpu")).toBe("week");
  localStorage.setItem("opl.u.home.range.cpu", "year");
  expect(readChartRange("u", "cpu")).toBe("year");
  expect(readChartRange("u", "memory")).toBe("week");
  // 남의 기간은 넘어오지 않는다
  expect(readChartRange("other", "cpu")).toBe("hour");
  // 실시간(1시간)은 5초마다, 나머지는 1분마다 새 점
  expect([refreshSecs("hour"), refreshSecs("day"), refreshSecs("year")]).toEqual([5, 60, 60]);
  localStorage.clear();
});

it("puts time ticks on round times that suit the range", () => {
  const at = (d: number, h = 0, m = 0) => new Date(2026, 11, d, h, m).getTime();
  // 1시간: 15분마다 시각
  expect(timeTicks(at(2, 20, 37), at(2, 21, 37), "hour").map((x) => x.text)).toEqual([
    "20:45",
    "21:00",
    "21:15",
    "21:30",
  ]);
  // 1일: 6시간마다 시각
  expect(timeTicks(at(1, 21, 37), at(2, 21, 37), "day").map((x) => x.text)).toEqual([
    "00:00",
    "06:00",
    "12:00",
    "18:00",
  ]);
  // 1주: 이틀마다 날짜(오늘 자정에서 거꾸로), 1개월: 이레마다
  expect(timeTicks(at(2, 21) - 7 * 86_400_000, at(2, 21), "week").map((x) => x.text)).toEqual([
    "11-26",
    "11-28",
    "11-30",
    "12-02",
  ]);
  expect(timeTicks(at(2, 21) - 30 * 86_400_000, at(2, 21), "month").map((x) => x.text)).toEqual([
    "11-04",
    "11-11",
    "11-18",
    "11-25",
    "12-02",
  ]);
  // 1년: 석 달마다 해-달
  expect(timeTicks(at(2) - 365 * 86_400_000, at(2), "year").map((x) => x.text)).toEqual([
    "2026-01",
    "2026-04",
    "2026-07",
    "2026-10",
  ]);
  // 눈금은 창 안에만 있다
  const ticks = timeTicks(at(2, 20, 37), at(2, 21, 37), "hour");
  expect(ticks.every((x) => x.at >= at(2, 20, 37) && x.at <= at(2, 21, 37))).toBe(true);
  expect(timeTicks(5, 5, "hour")).toEqual([]);
});

it("says used-of-allocated as a share, or that more is used than allocated", () => {
  const t = i18n.getFixedT("en");
  const GIB = 1024 ** 3;
  // 만든 디스크 450 GiB 가운데 195 GiB를 씀
  expect(fillText(t, 195 * GIB, 450 * GIB)).toBe("43 %");
  expect(fillText(t, 0, 450 * GIB)).toBe("0 %");
  // 풀에 디스크 말고 다른 자료가 있어 할당보다 많이 썼으면 1500 % 같은 수가 아니라 그렇다고 말한다(실습 환경)
  expect(fillText(t, 32 * GIB, 2 * GIB)).toBe("More than allocated");
  expect(fillText(t, 5, 0)).toBe("—");
});

// 리뷰 1: 답하지 않게 된 노드의 옛 점이 선을 망치지 않는다
describe("live cluster line with dead, stalled and lagging nodes", () => {
  const T = 1_800_000_000_000;
  const HOUR_SLOTS = 720;
  const run = (from: number, n: number, cpu: number) =>
    Array.from({ length: n }, (_, i) => ({ t: T + (from + i) * 5000, cpu, net_rx_bps: cpu }));

  it("drops a node whose samples are older than the window: no stale start, no stale average", () => {
    // b는 5시간 전에 멈췄다(그때 CPU 95) — 남아 있던 옛 점. a는 지금 CPU 10으로 1시간 치
    const dead = run(-5 * HOUR_SLOTS, HOUR_SLOTS, 95);
    const alive = run(0, HOUR_SLOTS, 10);
    const live = clusterLive({ a: alive, b: dead }, ["a"], { a: 4, b: 4 });
    // 창(1시간) 안의 점만: 옛 시각에서 시작해 몇 천 눈금을 돌지 않는다
    expect(live.t).toHaveLength(HOUR_SLOTS);
    expect(live.t[0]).toBe(T);
    // 평균·최대에 죽은 노드만의 값이 섞이지 않는다(52.5/95가 아니라 10/10)
    const known = live.cpu.filter((v): v is number => v !== null);
    expect(Math.max(...known)).toBe(10);
    expect(known.reduce((x, y) => x + y, 0) / known.length).toBe(10);
    expect(live.lagging).toEqual([]);
  });

  it("keeps the total when a node's daemon restarts, and drops it when the node is really gone", () => {
    const mem = (n: number) => run(0, n, 10).map((p) => ({ ...p, mem_total_mib: 100 }));
    const total = (from: number, to: number) => {
      const b = mem(40).filter((_, i) => i < from || i >= to);
      return clusterLive({ a: mem(40), b }, ["a", "b"], { a: 1, b: 1 }).memTotal;
    };
    expect(total(10, 14)).toEqual(Array.from({ length: 40 }, () => 200));
    const gone = total(10, 30);
    expect(gone[20]).toBe(100);
    expect(gone[30]).toBe(200);
  });

  it("clamps to the window even when a node's own series is longer", () => {
    const long = run(-HOUR_SLOTS, 2 * HOUR_SLOTS, 20);
    const live = clusterLive({ a: long }, ["a"], { a: 1 });
    expect(live.t).toHaveLength(HOUR_SLOTS);
    expect(live.t.at(-1)).toBe(T + (HOUR_SLOTS - 1) * 5000);
  });

  it("does not let a stalled, empty or slow-clock node freeze the line, and names it", () => {
    const a = run(0, 100, 10);
    // b는 답은 하지만 새 점이 1분 전에 멈췄다 / c는 빈 답 / d는 시계가 5분 느리다
    const b = run(0, 88, 30);
    const d = run(-60, 100, 50);
    const live = clusterLive({ a, b, c: [], d }, ["a", "b", "c", "d"], { a: 1, b: 1, d: 1 });
    // 끝은 가장 새 노드(a)를 따른다 — 뒤처진 노드를 기다리지 않는다
    expect(live.t.at(-1)).toBe(T + 99 * 5000);
    expect(live.lagging.sort()).toEqual(["b", "c", "d"]);
    // 뒤처진 노드는 점이 있는 구간의 합에만 든다
    expect(live.net.at(-1)).toBe(10);
    expect(live.net[live.t.indexOf(T + 50 * 5000)]).toBe(10 + 30);
    // 몇 초 어긋난 것(15초 안)은 뒤처진 것이 아니다 — 그 노드가 다다른 데까지만 그리고 기다린다
    const near = clusterLive({ a, b: run(0, 98, 30) }, ["a", "b"], { a: 1, b: 1 });
    expect(near.lagging).toEqual([]);
    expect(near.t.at(-1)).toBe(T + 97 * 5000);
  });

  it("forgets a silent node's samples once they leave the window", async () => {
    const reply = (nodes: object[]) =>
      server.use(
        http.get(apiUrl("/metrics/nodes"), () =>
          HttpResponse.json({ nodes, unreachable: [], unsupported: [] }),
        ),
      );
    reply([
      { node: "a", samples: [{ t: T, cpu: 1 }] },
      { node: "b", samples: [{ t: T, cpu: 2 }] },
    ]);
    const first = await fetchNodeLive(undefined);
    // b가 답하지 않는다: 아직 창 안이면 옛 점을 둔다
    reply([{ node: "a", samples: [{ t: T + 30 * 60_000, cpu: 1 }] }]);
    const half = await fetchNodeLive(first);
    expect(Object.keys(half.series).sort()).toEqual(["a", "b"]);
    // 1시간이 지나면 버린다
    reply([{ node: "a", samples: [{ t: T + 61 * 60_000, cpu: 1 }] }]);
    const later = await fetchNodeLive(half);
    expect(Object.keys(later.series)).toEqual(["a"]);
  });

  it("hands the big chart the same line as a history-shaped series", () => {
    const smooth = smoothLive(clusterLive({ a: run(0, 7, 12) }, ["a"], { a: 1 }));
    const series = liveSeries(smooth);
    expect(series.step_ms).toBe(15_000);
    expect(series.start).toBe(T);
    expect(series.columns.cpu!.avg).toEqual(smooth.cpu);
    expect(Object.keys(series.columns).sort()).toEqual(
      ["cpu", "disk_read", "disk_write", "mem_total", "mem_used", "net_rx", "net_tx"].sort(),
    );
  });
});

// 리뷰 1: 점의 가로 자리는 시각에 비례한다 — 점이 빠진 구간만큼 벌어져 카드 아래의 시각 눈금과 맞는다
it("places sparkline points by time, not by index", () => {
  // 0·10·20분, (빈 구간), 60분
  const times = [0, 10, 20, 60].map((m) => m * 60_000);
  expect(sparkXs(4, times).map((x) => +x.toFixed(1))).toEqual([0, 16.7, 33.3, 100]);
  // 시각이 없으면 고르게
  expect(sparkXs(4).map((x) => +x.toFixed(1))).toEqual([0, 33.3, 66.7, 100]);
  expect(sparkPath([0, 5, 10, 10], 10, 10, sparkXs(4, times)).line).toBe(
    "M0,10L16.67,5L33.33,0L100,0",
  );
  expect(sparkXs(1, [5])).toEqual([100]);
});
