import type { Cf } from "@/charts/metrics";
import type { Autoscale } from "@/lb/autoscale/autoscale";
import { type LbMemberTraffic, pending, scaleMarks, shares } from "@/lb/monitor/monitor";

const member = (listener: string, n: number, open: number): LbMemberTraffic => ({
  listener,
  port: 80,
  new: n,
  open,
  bytes_in: 0,
  bytes_out: 0,
});
const cf = (avg: (number | null)[]): Cf => ({ avg, max: avg });
const CFG: Autoscale = {
  enabled: true,
  source: "s",
  max_clones: 3,
  scale_out: { cpu_percent: 80, minutes: 5 },
  scale_in: { percent: 30, minutes: 10 },
};
const at = (autoscale: Record<string, Cf>) => ({ start: 1000, step_ms: 60_000, autoscale });

it("shares count inside one listener and fall back to open connections", () => {
  expect(
    shares([
      member("tcp/80", 3, 0),
      member("tcp/80", 1, 9),
      member("tcp/443", 0, 2),
      member("tcp/443", 0, 2),
      member("udp/53", 0, 0),
    ]),
  ).toEqual([0.75, 0.25, 0.5, 0.5, 0]);
});

it("marks the buckets where something was scaled or failed", () => {
  const { marks, counts } = scaleMarks(
    at({
      lb_scale_out: { avg: [0.1, 0, null], max: [1, 0, null] },
      lb_scale_failed: { avg: [0, 0, 1], max: [0, 0, 1] },
    }),
  );
  expect(counts).toEqual([1, 0, 1]);
  expect(marks).toEqual([
    { time: 1000, symbol: "▲" },
    { time: 121_000, symbol: "✕", tone: "danger" },
  ]);
});

it("tells how long the current condition has lasted", () => {
  expect(pending(CFG, at({ lb_cpu: cf([90, 10, 85, 80, null]) }), 0)).toEqual({
    kind: "above",
    minutes: 3,
  });
  const idle = at({ lb_cpu: cf([90, 30, 20]), lb_members: cf([2, 2, 2]) });
  expect(pending(CFG, idle, 1)).toEqual({ kind: "below", minutes: 2 });
  expect(pending(CFG, at({ lb_cpu: cf([90, 50]) }), 1)).toBeUndefined();
  expect(pending(CFG, at({ lb_cpu: cf([null, null]) }), 1)).toBeUndefined();
});

it("does not promise to scale in when the server would not", () => {
  const cpu = cf([20, 20]);
  // 서비스 중인 복제가 없다
  expect(pending(CFG, at({ lb_cpu: cpu, lb_members: cf([2, 2]) }), 0)).toBeUndefined();
  // 도는 VM이 하나뿐이다
  expect(pending(CFG, at({ lb_cpu: cpu, lb_members: cf([1, 1]) }), 1)).toBeUndefined();
  // 한 대를 빼면 늘림 기준에 닿는다
  const tight = { ...CFG, scale_out: { cpu_percent: 40, minutes: 5 } };
  expect(pending(tight, at({ lb_cpu: cpu, lb_members: cf([2, 2]) }), 1)).toBeUndefined();
  // 기준으로 쓰는 지표 하나를 재지 못했다
  const both = { ...CFG, scale_out: { cpu_percent: 80, memory_percent: 80, minutes: 5 } };
  expect(pending(both, at({ lb_cpu: cpu, lb_members: cf([2, 2]) }), 1)).toBeUndefined();
});
