import { http, HttpResponse } from "msw";

import { bucketize, sparkPath } from "@/dashboard/Sparkline";
import {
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
  expect(bucketize([0, 10, null, 4, null, null], [1, 2, 3, 4, 5, 6], 3)).toEqual({
    values: [5, 4, null],
    times: [2, 4, 6],
  });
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
