import i18n from "@/i18n";
import {
  amountText,
  firstFullPool,
  fullText,
  newStep,
  poolName,
  poolScope,
  projection,
  scopeOf,
  slopeText,
  statusKey,
  statusTone,
  stepBody,
  stepError,
  stepsError,
  stepsYaml,
  t90,
} from "@/capacity/model";
import {
  CPU_FLAT,
  forecast,
  GENERATED_AT,
  insufficient,
  MEMORY_FILLS,
  TODAY,
  VCPUS_LOW,
} from "@/test/capacity";

const t = i18n.t.bind(i18n);

it("says in plain words when a resource fills up or why it does not say", () => {
  expect(fullText(t, MEMORY_FILLS, GENERATED_AT, "en")).toBe(
    "Full in about 20 days · Dec 21 (Dec 15 – Jan 9)",
  );
  expect(fullText(t, VCPUS_LOW, GENERATED_AT, "en")).toBe(
    "Full in about 59 days · Jan 29 (Jan 10 at the earliest)",
  );
  expect(fullText(t, CPU_FLAT, GENERATED_AT, "en")).toBe("Not growing — no full date");
  expect(fullText(t, insufficient(1), GENERATED_AT, "en")).toBe("Needs 7 more days of data");
  expect(fullText(t, { ...CPU_FLAT, status: "already_full" }, GENERATED_AT, "en")).toBe(
    "Already full (over the limit)",
  );
  expect(
    fullText(t, { ...CPU_FLAT, status: "beyond_horizon", horizon_days: 84 }, GENERATED_AT, "en"),
  ).toBe("Not full within 84 days");
  // 쓸 수 있는 몫이 0(리뷰 1 — 서버 `no_baseline`)
  const noBaseline = { ...CPU_FLAT, status: "no_baseline" as const, capacity: 0 };
  expect(fullText(t, noBaseline, GENERATED_AT, "en")).toBe(
    "No baseline — nothing of this resource is available, so no forecast",
  );
  expect(fullText(i18n.getFixedT("ko"), noBaseline, GENERATED_AT, "ko")).toBe(
    "기준 없음 — 이 리소스의 사용 가능 용량이 없어 예측하지 않습니다",
  );
  expect(fullText(i18n.getFixedT("ko"), MEMORY_FILLS, GENERATED_AT, "ko")).toMatch(
    /^약 20일 후 가득 참 · 12월 21일/,
  );
  // 오늘 차면 "약 0일 뒤"가 아니라 "오늘"(리뷰 1 S7)
  const today = { ...MEMORY_FILLS, full_at: TODAY, full_range: undefined };
  expect(fullText(t, today, GENERATED_AT, "en")).toBe("Full today · Dec 1");
  expect(fullText(i18n.getFixedT("ko"), today, GENERATED_AT, "ko")).toBe("오늘 가득 참 · 12월 1일");
});

it("counts CPUs as vCPUs and memory in bytes, with the daily growth", () => {
  expect(amountText(CPU_FLAT)).toBe("4 / 16 vCPU");
  expect(amountText(MEMORY_FILLS)).toBe("7.7 GiB / 9.8 GiB");
  expect(slopeText(t, MEMORY_FILLS)).toBe("+100 MiB/day");
  expect(slopeText(t, VCPUS_LOW)).toBe("+0.4 vCPU/day");
  expect(slopeText(t, insufficient(1))).toBe("—");
});

it("colours a fill within 30 days as danger and no growth as fine", () => {
  expect(statusTone(MEMORY_FILLS, GENERATED_AT)).toBe("danger");
  expect(statusTone(VCPUS_LOW, GENERATED_AT)).toBe("warning");
  expect(statusTone(CPU_FLAT, GENERATED_AT)).toBe("success");
  expect(statusTone(insufficient(1), GENERATED_AT)).toBe("neutral");
  expect(statusTone({ ...CPU_FLAT, status: "no_baseline" }, GENERATED_AT)).toBe("neutral");
  expect(statusKey({ ...CPU_FLAT, status: "no_baseline" }, GENERATED_AT)).toBe(
    "capacityPlan.status.no_baseline",
  );
});

it("projects the fitted line with an 80% band that widens into the future", () => {
  const p = projection(MEMORY_FILLS, GENERATED_AT, 28);
  // 창 28일 + 오늘부터 늦은 끝(39일) + 7일
  expect(p.times).toHaveLength(28 + 47);
  expect(p.times[28]).toBe(TODAY);
  expect(p.daily[27]).toBe(7900);
  expect(p.daily[28]).toBeNull();
  // 직선은 창 전체에도(점선), 구간은 오늘부터
  expect(p.line[0]).toBe(8000 - 28 * 100);
  expect(p.line[28]).toBe(8000);
  expect(p.upper[27]).toBeNull();
  expect(p.upper[28]).toBeCloseTo(8000, 6); // 잔차가 없는 직선이면 구간도 없다
  expect(p.capacity.every((v) => v === 10000)).toBe(true);
  expect(p.warn[0]).toBe(8000);
  // 자료가 모자라면 직선·구간이 없고 앞날도 없다
  const none = projection(insufficient(100), GENERATED_AT, 28);
  expect(none.times).toHaveLength(29);
  expect(none.line.every((v) => v === null)).toBe(true);
});

it("uses the server's t table for the band", () => {
  expect(t90(1)).toBe(3.078);
  expect(t90(26)).toBe(1.315);
  expect(t90(31)).toBe(1.282);
  expect(t90(0)).toBe(Number.POSITIVE_INFINITY);
  // 잔차가 0인 직선이면 구간도 0
  const exact = projection(MEMORY_FILLS, GENERATED_AT, 28);
  expect(exact.upper[30]).toBeCloseTo(exact.line[30]!, 6);
  const noisy = projection(
    {
      ...MEMORY_FILLS,
      daily: MEMORY_FILLS.daily.map((d, i) => ({ ...d, value: d.value! + (i % 2 ? 50 : -50) })),
    },
    GENERATED_AT,
    28,
  );
  expect(noisy.upper[30]! - noisy.line[30]!).toBeGreaterThan(50);
  const width = (i: number) => noisy.upper[i]! - noisy.lower[i]!;
  expect(width(60)).toBeGreaterThan(width(28));
  expect(noisy.upper[28]! - noisy.line[28]!).toBeCloseTo(noisy.line[28]! - noisy.lower[28]!, 6);
});

it("picks the pool that fills first, then the fullest", () => {
  const f = forecast();
  expect(firstFullPool(f.pools)?.pool).toBe("local");
  const later = f.pools.map((p) => ({
    ...p,
    used: { ...p.used, full_at: undefined, full_range: undefined },
  }));
  expect(firstFullPool(later)?.pool).toBe("local");
  // 날을 모르면 막 만든 풀(자료 모자람)은 더 차 있어도 뒤로
  const fresh = [
    ...later,
    {
      ...later[0]!,
      pool: "aaa-new",
      used: {
        ...later[0]!.used,
        status: "insufficient_data" as const,
        current: later[0]!.used.capacity,
      },
    },
  ];
  expect(firstFullPool(fresh)?.pool).toBe("local");
  expect(firstFullPool([])).toBeUndefined();
});

it("tells a local pool's row on each node apart and keeps old shared-pool links", () => {
  const f = forecast();
  const base = f.pools[0]!;
  const shared = { ...base, id: "s", pool: "nfs", shared: true, node: "n1" };
  const on1 = { ...base, id: "l", pool: "local", shared: false, node: "n1" };
  const on2 = { ...on1, node: "n2" };
  const g = { ...f, pools: [shared, on1, on2] };
  expect([shared, on1, on2].map(poolScope)).toEqual(["pool:s", "pool:l@n1", "pool:l@n2"]);
  expect([shared, on2].map(poolName)).toEqual(["nfs", "local (n2)"]);
  const picked = (v: string) => {
    const s = scopeOf(v, g);
    return s.kind === "pool" ? `${s.pool.pool}/${s.pool.node}` : s.kind;
  };
  expect(picked("pool:l@n2")).toBe("local/n2");
  expect(picked("pool:s")).toBe("nfs/n1");
  // 고치기 전 주소(노드 없음)는 그 풀의 첫 줄
  expect(picked("pool:l")).toBe("local/n1");
  expect(picked("pool:zz")).toBe("cluster");
});

it("checks simulation steps and turns them into the request and a CLI file", () => {
  expect(stepError(newStep("fail"))).toBe("capacityPlan.sim.err.failNodes");
  expect(stepError({ kind: "fail", nodes: [], tag: "zone" })).toBe("capacityPlan.sim.err.tag");
  expect(stepError(newStep("fail", "svc02"))).toBeUndefined();
  const vms = {
    kind: "add_vms",
    count: "20",
    vcpus: "4",
    memoryGib: "8",
    pool: "ceph",
    diskGib: "100",
    ha: "web",
  } as const;
  expect(stepError({ ...vms, count: "0" })).toBe("capacityPlan.sim.err.vmCount");
  expect(stepError(newStep("add_vms"))).toBeUndefined();
  expect(stepError(vms)).toBeUndefined();
  expect(stepError({ ...vms, diskGib: "" })).toBe("capacityPlan.sim.err.disk");
  expect(stepError(newStep("add_nodes"))).toBe("capacityPlan.sim.err.like");
  expect(stepError({ kind: "add_nodes", like: "svc01", count: "33" })).toBe(
    "capacityPlan.sim.err.nodeCount",
  );
  expect(stepError(newStep("drain"))).toBe("capacityPlan.sim.err.drainNode");
  expect(stepsError([])).toBe("capacityPlan.sim.err.none");
  expect(
    stepsError([
      { ...vms, count: "300" },
      { ...vms, count: "300" },
    ]),
  ).toBe("capacityPlan.sim.err.vmTotal");

  const steps = [
    stepBody({ kind: "add_nodes", like: "svc01", count: "1" }),
    stepBody(vms),
    stepBody({ ...vms, pool: "", ha: "" }),
    stepBody({ ...vms, ha: "*" }),
    stepBody({ kind: "drain", node: "svc03" }),
    stepBody({ kind: "fail", nodes: ["svc02"], tag: "" }),
    stepBody({ kind: "fail", nodes: ["svc02"], tag: " zone=rack-a " }),
  ];
  expect(steps).toEqual([
    { add_nodes: { like: "svc01", count: 1 } },
    {
      add_vms: {
        count: 20,
        vcpus: 4,
        memory_mib: 8192,
        disks: [{ pool: "ceph", size_bytes: 100 * 1024 ** 3 }],
        ha: { group: "web" },
      },
    },
    { add_vms: { count: 20, vcpus: 4, memory_mib: 8192 } },
    { add_vms: expect.objectContaining({ ha: {} }) },
    { drain: { node: "svc03" } },
    { fail: { nodes: ["svc02"] } },
    { fail: { node_tag: "zone=rack-a" } },
  ]);
  expect(stepsYaml(steps.slice(4))).toBe(
    [
      "# orbivisorctl simulate -f steps.yaml",
      '- drain: {"node":"svc03"}',
      '- fail: {"nodes":["svc02"]}',
      '- fail: {"node_tag":"zone=rack-a"}',
      "",
    ].join("\n"),
  );
});
