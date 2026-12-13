import { appendPoint, MetricsHub, SUBSCRIBE_BATCH_MS } from "@/api/metricsStream";

afterEach(() => vi.useRealTimers());

function series(start: number, cpu: (number | null)[]) {
  return {
    tier: "raw5s" as const,
    step_ms: 5_000,
    start,
    columns: { cpu: { avg: cpu }, mem_used: { avg: cpu.map(() => 1), max: cpu.map(() => 1) } },
    stats: {},
    pct: {},
  };
}

describe("appendPoint", () => {
  it("puts the point in its slot and keeps the length", () => {
    const next = appendPoint(series(10_000, [1, 2, 3]), 25_100, { cpu: 4, mem_used: 2 });
    expect(next.start).toBe(15_000);
    expect(next.columns.cpu?.avg).toEqual([2, 3, 4]);
    expect(next.columns.mem_used).toEqual({ avg: [1, 1, 2], max: [1, 1, 2] });
  });

  it("drops points that overlap and leaves gaps empty", () => {
    const s = series(10_000, [1, 2, 3]);
    expect(appendPoint(s, 20_000, { cpu: 9 })).toBe(s);
    const next = appendPoint(s, 35_000, { cpu: 9 });
    expect(next.start).toBe(25_000);
    expect(next.columns.cpu?.avg).toEqual([null, null, 9]);
    // 모르는 칸은 비운다.
    expect(next.columns.mem_used?.avg).toEqual([null, null, null]);
    // 범위를 넘게 건너뛰면 그대로 둔다(다시 읽기가 메운다).
    expect(appendPoint(s, 60_000, { cpu: 9 })).toBe(s);
  });
});

describe("MetricsHub", () => {
  it("batches subscriptions, routes samples and tracks streaming", () => {
    vi.useFakeTimers();
    const hub = new MetricsHub();
    const sent: unknown[] = [];
    hub.attach((text) => sent.push(JSON.parse(text)));
    expect(sent).toEqual([{ type: "metrics-subscribe", targets: [] }]);
    const got: unknown[] = [];
    const a = { kind: "node" as const, id: "n1" };
    const stopA = hub.subscribe(a, (e) => got.push(e));
    const stopB = hub.subscribe({ kind: "vm", id: "v1" }, () => {});
    vi.advanceTimersByTime(SUBSCRIBE_BATCH_MS);
    expect(sent.at(-1)).toEqual({
      type: "metrics-subscribe",
      targets: [a, { kind: "vm", id: "v1" }],
    });
    expect(sent).toHaveLength(2);

    expect(hub.streaming(a)).toBe(false);
    hub.handle({ type: "metrics", kind: "node", id: "n1", at: 5, values: { cpu: 1 } });
    hub.handle({ type: "metrics", kind: "node", id: "n1", at: 10, values: { cpu: 2 } });
    hub.handle({ type: "metrics-gap" });
    expect(got).toEqual([
      { type: "sample", at: 5, values: { cpu: 1 }, first: true },
      { type: "sample", at: 10, values: { cpu: 2 }, first: false },
      { type: "gap" },
    ]);
    expect(hub.streaming(a)).toBe(true);

    // 끊기면 폴링으로, 다시 이어지면 묶음을 바로 보내고 첫 점을 기다린다.
    hub.detach();
    expect(hub.streaming(a)).toBe(false);
    hub.attach((text) => sent.push(JSON.parse(text)));
    expect(sent).toHaveLength(3);

    hub.handle({ type: "metrics-denied", reason: "forbidden", targets: [a] });
    hub.handle({ type: "metrics", kind: "node", id: "n1", at: 15, values: {} });
    expect(hub.streaming(a)).toBe(false);
    expect(got).toHaveLength(3);

    stopA();
    stopB();
    vi.advanceTimersByTime(SUBSCRIBE_BATCH_MS);
    expect(sent.at(-1)).toEqual({ type: "metrics-subscribe", targets: [] });
  });
});
