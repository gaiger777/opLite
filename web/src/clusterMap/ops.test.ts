import type { PlacementMove, Task } from "@/api/types";
import { toModel } from "@/clusterMap/model";
import { LINGER_MS, liveOps, RECENT_MS, withOps } from "@/clusterMap/ops";
import { mapNode, mapVm, vmId } from "@/test/clusterMap";

const NOW = 1_800_000_000_000;
const A = mapNode(1, "n1");
const DOWN = mapNode(2, "n2", { status: { online: false } });
const C = mapNode(3, "n3");

function task(
  id: string,
  op: Task["spec"]["op"],
  target: string,
  node: string,
  extra: Partial<Task["status"]> = {},
): Task {
  return {
    id,
    name: id,
    revision: 1,
    spec: { op, target, node },
    status: { state: "succeeded", error: null, finished_at: NOW - 10_000, ...extra },
  };
}

const ha = { spec: { ha: true, power: "running" } } as const;

it("HA recovery: waiting VMs on a down node and recovered VMs by stage", () => {
  const vms = [
    // 아직 받을 노드 없음
    mapVm(1, "wait", DOWN.id, "stopped", ha),
    // 받을 노드 정함(아직 꺼짐) · 시작 중 · 완료 · 실패
    mapVm(2, "assigned", C.id, "stopped", ha),
    mapVm(3, "starting", C.id, "starting", ha),
    mapVm(4, "done", A.id, "running", ha),
    mapVm(5, "bad", A.id, "failed", ha),
    // HA가 아닌 VM·꺼 둔 VM은 기다리지 않는다
    mapVm(6, "plain", DOWN.id, "stopped"),
    mapVm(7, "off", DOWN.id, "stopped", { spec: { ha: true, power: "stopped" } }),
  ];
  const rec = (n: number, to: string) =>
    task(`t${n}`, { kind: "vm-ha-recover", from: DOWN.id }, vmId(n), to);
  const ops = liveOps({
    nodes: [A, DOWN, C],
    vms,
    tasks: [rec(2, C.id), rec(3, C.id), rec(4, A.id), rec(5, A.id)],
    placed: [],
    now: NOW,
  });
  expect(ops.runs).toHaveLength(1);
  const run = ops.runs[0]!;
  expect(run).toMatchObject({ key: `ha:${DOWN.id}`, kind: "ha", done: 1, active: true });
  expect(run.steps.map((s) => [s.vmName, s.stage, s.to])).toEqual([
    ["wait", "waiting", null],
    ["assigned", "assigned", C.id],
    ["starting", "starting", C.id],
    ["done", "done", A.id],
    ["bad", "failed", A.id],
  ]);
  // 받을 노드가 있는 것만 화살표
  expect(ops.moves.map((m) => [m.kind, m.vmName, m.from, m.to, m.stage])).toEqual([
    ["op", "assigned", DOWN.id, C.id, "assigned"],
    ["op", "starting", DOWN.id, C.id, "starting"],
    ["op", "done", DOWN.id, A.id, "done"],
    ["op", "bad", DOWN.id, A.id, "failed"],
  ]);
  expect(ops.nodes.get(DOWN.id)).toEqual({ kind: "recovery", done: 1, total: 5 });
});

it("a finished run lingers, then disappears; old records are not runs", () => {
  const vm = mapVm(1, "web", A.id, "running", ha);
  const rec = (at: number) =>
    task("t1", { kind: "vm-ha-recover", from: DOWN.id }, vm.id, A.id, { finished_at: at });
  const at = (finished: number, now: number) =>
    liveOps({ nodes: [A, DOWN], vms: [vm], tasks: [rec(finished)], placed: [], now }).runs;
  expect(at(NOW - 1000, NOW)[0]).toMatchObject({ active: false, done: 1 });
  expect(at(NOW - LINGER_MS - 1, NOW)).toEqual([]);
  expect(at(NOW - RECENT_MS - 1, NOW)).toEqual([]);
});

it("frozen nodes are not failures", () => {
  const frozen = mapNode(2, "n2", {
    status: { online: false, shutdown: { action: "freeze" } as never },
  });
  const ops = liveOps({
    nodes: [frozen],
    vms: [mapVm(1, "web", frozen.id, "stopped", ha)],
    tasks: [],
    placed: [],
    now: NOW,
  });
  expect(ops.runs).toEqual([]);
});

it("standby nodes are not failures", () => {
  const ops = liveOps({
    nodes: [DOWN],
    vms: [mapVm(1, "web", DOWN.id, "stopped", ha)],
    tasks: [],
    placed: [],
    standby: new Set([DOWN.id]),
    now: NOW,
  });
  expect(ops.runs).toEqual([]);
});

it("HA check: failing check, action record, eviction, and hidden VMs", () => {
  const node = mapNode(1, "n1", {
    status: { checks: [{ name: "nas", state: "failing", since: NOW / 1000 - 120 }] },
  });
  const vms = [
    mapVm(1, "evicting", node.id, "running", {
      ...ha,
      status: {
        ha: { relocations: [], evict: { from: node.id, check: "nas", reason: "x", at: 1 } },
      },
    }),
    mapVm(2, "moved", C.id, "running", ha),
    mapVm(3, "live", node.id, "migrating", {
      ...ha,
      status: { migration: { node: C.id, task: "m3" } },
    }),
  ];
  const record = task(
    "r1",
    {
      kind: "ha-check",
      check: "nas",
      action: "restart_elsewhere",
      vms: ["evicting", "moved", "live", "secret"],
      detail: "",
    },
    node.id,
    node.id,
  );
  const migrate = task("m3", { kind: "vm-migrate", node: C.id, pools: {} }, vmId(3), node.id, {
    state: "running",
    progress: { stage: "copying-disks", done_bytes: 50, total_bytes: 200 },
  });
  const ops = liveOps({ nodes: [node, C], vms, tasks: [record, migrate], placed: [], now: NOW });
  const run = ops.runs.find((r) => r.kind === "check")!;
  expect(run).toMatchObject({
    key: `check:${node.id}:nas`,
    check: "nas",
    action: "restart_elsewhere",
    failing: true,
    hidden: 1,
    active: true,
  });
  expect(run.steps.map((s) => [s.vmName, s.stage, s.progress])).toEqual([
    ["evicting", "stopping", null],
    ["moved", "done", null],
    ["live", "running", 25],
  ]);
  // 라이브 옮기기는 마이그레이션 화살표가 이미 있다 — `op` 화살표는 옮겨 켠 VM 하나
  expect(ops.moves.map((m) => m.vmName)).toEqual(["moved"]);
  expect(ops.nodes.get(node.id)).toMatchObject({ kind: "check" });
  // 볼 수 없는 VM의 이름은 어디에도 없다
  expect(JSON.stringify(ops)).not.toContain("secret");
});

it("a check that is only failing shows without steps; observe records say so", () => {
  const node = mapNode(1, "n1", {
    status: { checks: [{ name: "link", state: "failing", since: NOW / 1000 - 60 }] },
  });
  const observe = task(
    "o1",
    { kind: "ha-check-observe", check: "link", would: "fence", detail: "" },
    node.id,
    node.id,
  );
  const ops = liveOps({ nodes: [node], vms: [], tasks: [observe], placed: [], now: NOW });
  expect(ops.runs).toEqual([
    expect.objectContaining({
      check: "link",
      observe: true,
      action: "fence",
      steps: [],
      active: true,
    }),
  ]);
});

it("placement run: queued, moving with percent, done, failed", () => {
  const move = (n: number, task: string): PlacementMove => ({
    id: `p${n}`,
    vm: vmId(n),
    vm_name: `vm${n}`,
    from: A.id,
    from_name: "n1",
    to: C.id,
    to_name: "n3",
    cost_mib: 1024,
    gain_pct: 10,
    reason: "balance",
    task,
  });
  const vms = [1, 2, 3, 4].map((n) => mapVm(n, `vm${n}`, A.id, "running"));
  const op = { kind: "vm-migrate", node: C.id, pools: {} } as const;
  const tasks = [
    task("a", op, vmId(1), A.id, { state: "pending", finished_at: undefined }),
    task("b", op, vmId(2), A.id, {
      state: "running",
      finished_at: undefined,
      progress: { stage: "copying-disks", done_bytes: 1, total_bytes: 4 },
    }),
    task("c", op, vmId(3), A.id),
    task("d", op, vmId(4), A.id, { state: "failed" }),
  ];
  const ops = liveOps({
    nodes: [A, C],
    vms,
    tasks,
    placed: [move(1, "a"), move(2, "b"), move(3, "c"), move(4, "d"), move(5, "gone")],
    now: NOW,
  });
  const run = ops.runs[0]!;
  expect(run).toMatchObject({ key: "placement", done: 1, active: true });
  expect(run.steps.map((s) => [s.vmName, s.stage, s.progress])).toEqual([
    ["vm1", "queued", null],
    ["vm2", "running", 25],
    ["vm3", "done", null],
    ["vm4", "failed", null],
  ]);
});

it("withOps adds arrows and node tags and drops recommendations for the same VM", () => {
  const vm = mapVm(1, "web", C.id, "starting", ha);
  const model = toModel({ nodes: [A, DOWN, C], vms: [vm] });
  model.moves.push({
    key: "rec:x",
    kind: "recommendation",
    vm: vm.id,
    vmName: "web",
    from: C.id,
    to: A.id,
    progress: null,
    stage: null,
    task: null,
    recommendation: "x",
  });
  const ops = liveOps({
    nodes: [A, DOWN, C],
    vms: [vm],
    tasks: [task("t1", { kind: "vm-ha-recover", from: DOWN.id }, vm.id, C.id)],
    placed: [],
    now: NOW,
  });
  const m = withOps(model, ops);
  expect(m.moves.map((x) => x.kind)).toEqual(["op"]);
  expect(m.nodes.find((n) => n.id === DOWN.id)?.op).toEqual({
    kind: "recovery",
    done: 0,
    total: 1,
  });
  expect(withOps(model, { runs: [], moves: [], nodes: new Map() })).toBe(model);
});
