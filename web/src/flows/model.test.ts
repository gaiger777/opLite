import type { Vm } from "@/api/types";
import {
  buildGraph,
  type FlowRow,
  type FlowsResponse,
  type FlowWatch,
  flowQuery,
  GRAPH_MAX_VMS,
  groupPrefix,
  labelKeys,
  peerLabel,
  responseBadges,
  ruleLabel,
  serviceName,
  watchCovers,
  watchScopeOf,
  watchSummary,
  withDrop,
  withMove,
} from "@/flows/model";
import { vm as vmFixture } from "@/test/fixtures";

const t = (key: string) => `<${key}>`;

function vm(name: string, labels: Record<string, string> = {}, folder?: string): Vm {
  const v = vmFixture(name, "running");
  return { ...v, labels, spec: { ...v.spec, ...(folder && { folder }) } };
}

const web1 = vm("web1", { tier: "web" });
const web2 = vm("web2", { tier: "web" });
const app1 = vm("app1", { tier: "app" });
const db1 = vm("db1", { tier: "db" });
const VMS = [web1, web2, app1, db1];

function row(part: Partial<FlowRow>): FlowRow {
  return { count: 1, first_ms: 0, last_ms: 0, ...part };
}

describe("buildGraph", () => {
  it("groups VMs into boxes and ranks them from outside", () => {
    const rows = [
      row({
        vm: web1.id,
        dir: "in",
        peer: "203.0.113.5/32",
        peer_ref: { kind: "external" },
        proto: 6,
        port: 443,
        count: 40,
        verdict: "allow",
      }),
      row({
        vm: web2.id,
        dir: "in",
        peer: "203.0.113.6/32",
        peer_ref: { kind: "external" },
        proto: 6,
        port: 80,
        count: 2,
        verdict: "allow",
      }),
      // web → app: 두 번 기록됨(web의 out, app의 in) — in 줄로 한 번만 센다
      row({
        vm: web1.id,
        dir: "out",
        peer_ref: { kind: "vm", id: app1.id },
        proto: 6,
        port: 8080,
        count: 10,
      }),
      row({
        vm: app1.id,
        dir: "in",
        peer_ref: { kind: "vm", id: web1.id },
        proto: 6,
        port: 8080,
        count: 10,
        verdict: "allow",
      }),
      row({
        vm: app1.id,
        dir: "out",
        peer_ref: { kind: "vm", id: db1.id },
        proto: 6,
        port: 5432,
        count: 7,
      }),
      row({
        vm: db1.id,
        dir: "in",
        peer_ref: { kind: "vm", id: app1.id },
        proto: 6,
        port: 5432,
        count: 7,
        verdict: "would_deny",
      }),
    ];
    const g = buildGraph(rows, VMS, "label:tier", (id) => id);
    expect(g.groupsOnly).toBe(false);
    expect(g.boxes.map((b) => [b.id, b.rank, b.vms])).toEqual([
      ["external", 0, []],
      ["g:web", 1, ["web1", "web2"]],
      ["g:app", 2, ["app1"]],
      ["g:db", 3, ["db1"]],
    ]);
    expect(g.edges).toEqual([
      { from: "external", to: "g:web", services: ["TCP 443", "TCP 80"], count: 42, denied: false },
      { from: "g:web", to: "g:app", services: ["TCP 8080"], count: 10, denied: false },
      { from: "g:app", to: "g:db", services: ["TCP 5432"], count: 7, denied: true },
    ]);
  });

  it("ranks by the longest path, so a direct line does not pull a tier left", () => {
    const rows = [
      row({ vm: web1.id, dir: "in", peer_ref: { kind: "external" }, proto: 6, port: 443 }),
      row({ vm: app1.id, dir: "in", peer_ref: { kind: "vm", id: web1.id }, proto: 6, port: 8080 }),
      row({ vm: db1.id, dir: "in", peer_ref: { kind: "vm", id: app1.id }, proto: 6, port: 5432 }),
      // 볼 수 없는 VM이 db에 바로, db가 web으로 되돌아감(고리)
      row({ vm: db1.id, dir: "in", peer_ref: { kind: "vm_hidden" }, proto: 6, port: 22 }),
      row({ vm: web1.id, dir: "in", peer_ref: { kind: "vm", id: db1.id }, proto: 6, port: 9100 }),
    ];
    const g = buildGraph(rows, VMS, "label:tier", (id) => id);
    expect(Object.fromEntries(g.boxes.map((b) => [b.id, b.rank]))).toEqual({
      external: 0,
      hidden: 0,
      "g:web": 1,
      "g:app": 2,
      "g:db": 3,
    });
  });

  it("counts an out row when the peer did not record it", () => {
    // db1은 범위 밖이라 스스로 기록하지 않았다
    const rows = [
      row({
        vm: app1.id,
        dir: "out",
        peer_ref: { kind: "vm", id: db1.id },
        proto: 6,
        port: 5432,
        count: 3,
      }),
    ];
    const g = buildGraph(rows, VMS, "label:tier", (id) => id);
    expect(g.edges).toEqual([
      { from: "g:app", to: "g:db", services: ["TCP 5432"], count: 3, denied: false },
    ]);
    // 바깥이 없으면 들어오는 선이 없는 상자가 맨 왼쪽
    expect(g.boxes.map((b) => [b.id, b.rank])).toEqual([
      ["g:app", 0],
      ["g:db", 1],
    ]);
  });

  it("puts hidden VMs, load balancers and nodes in their own boxes", () => {
    const rows = [
      row({
        vm: web1.id,
        dir: "in",
        peer: "10.0.0.9/32",
        peer_ref: { kind: "vm_hidden" },
        proto: 6,
        port: 22,
      }),
      row({
        vm: web1.id,
        dir: "in",
        peer_ref: { kind: "lb_monitor", id: "lb1" },
        proto: 6,
        port: 80,
      }),
      row({ vm: web1.id, dir: "out", peer_ref: { kind: "node", id: "n1" }, proto: 17, port: 53 }),
      // 목록에 없는 VM의 줄도 볼 수 없는 VM 상자로
      row({ vm: "gone", dir: "out", peer_ref: { kind: "external" }, proto: 1 }),
    ];
    const g = buildGraph(rows, VMS, "folder", () => "/prod");
    expect(new Set(g.boxes.map((b) => b.id))).toEqual(
      new Set(["g:/", "hidden", "lb", "node", "external"]),
    );
    expect(g.boxes.find((b) => b.id === "hidden")?.vms).toEqual([]);
    // 들어오는 선이 없는 볼 수 없는 VM·부하 분산기는 바깥과 같은 맨 왼쪽 단
    expect(g.boxes.filter((b) => b.rank === 0).map((b) => b.id)).toEqual([
      "external",
      "lb",
      "hidden",
    ]);
    expect(g.edges.find((e) => e.from === "hidden")?.services).toEqual(["ICMP"]);
  });

  it("keeps only group boxes over the VM cap", () => {
    const many = Array.from({ length: GRAPH_MAX_VMS + 1 }, (_, i) => vm(`v${i}`, { tier: "web" }));
    const rows = many.map((v) =>
      row({ vm: v.id, dir: "in", peer_ref: { kind: "external" }, proto: 6, port: 443 }),
    );
    const g = buildGraph(rows, many, "label:tier", (id) => id);
    expect(g.groupsOnly).toBe(true);
    expect(g.boxes.find((b) => b.id === "g:web")).toMatchObject({
      count: GRAPH_MAX_VMS + 1,
      vms: [],
    });
  });
});

it("lists the preferred label keys the VMs have, in preferred order", () => {
  expect(labelKeys([vm("a", { zone: "1", tier: "web" }), vm("b", { app: "x" })])).toEqual([
    "tier",
    "app",
  ]);
});

it("names peers, showing only the address of hidden VMs", () => {
  const names = { vm: (id: string) => (id === web1.id ? "web1" : undefined) };
  expect(peerLabel("10.0.0.5/32", { kind: "vm", id: web1.id }, names, t)).toEqual({
    name: "web1",
    address: "10.0.0.5",
    hidden: false,
  });
  expect(peerLabel("10.0.0.9/32", { kind: "vm_hidden" }, names, t)).toEqual({
    name: "10.0.0.9",
    hidden: true,
  });
  expect(peerLabel("198.51.100.0/24", { kind: "external" }, names, t).name).toBe("198.51.100.0/24");
  expect(peerLabel(undefined, undefined, names, t).name).toBe("<flows.peer.anywhere>");
  expect(serviceName(6, 443)).toBe("TCP 443");
  expect(serviceName(1, 8)).toBe("ICMP");
  expect(serviceName(47, undefined)).toBe("IP 47");
});

it("builds the flow query: live for an hour, hour-aligned ranges otherwise", () => {
  const now = Date.UTC(2026, 11, 6, 10, 42);
  expect(flowQuery({ kind: "vm", id: "v1" }, "hour", { groupBy: "flow" }, now)).toEqual({
    live: true,
    query: { group_by: "flow", vm: "v1", minutes: 60 },
  });
  const day = flowQuery(
    { kind: "all" },
    "day",
    { groupBy: "peer", verdict: "deny,would_deny" },
    now,
  );
  const end = Date.UTC(2026, 11, 6, 11) - 1;
  expect(day).toEqual({
    live: false,
    query: { group_by: "peer", verdict: "deny,would_deny", from: end + 1 - 86_400_000, to: end },
  });
  expect(watchScopeOf({ kind: "vm", id: "v1" })).toEqual({ vms: ["v1"], recursive: true });
  expect(watchScopeOf({ kind: "all" })).toBeUndefined();
});

it("summarises the active watches", () => {
  const watch = (name: string, until: number, extra: Partial<FlowWatch["status"]> = {}) =>
    ({
      id: name,
      name,
      revision: 1,
      labels: {},
      spec: { scope: { folder: "f" }, until, log: { allowed: true, denied: true } },
      status: { expired: false, nodes: [], ...extra },
    }) as unknown as FlowWatch;
  const now = 1_000_000;
  const s = watchSummary(
    [
      watch("late", now + 10 * 86_400),
      watch("soon", now + 86_400 + 5, { nodes: [{ node: "n1", sampled_pct: 2 }] as never }),
      watch("old", now - 1),
      watch("expired", now + 86_400, { expired: true }),
    ],
    now,
  );
  expect(s.active.map((w) => w.name)).toEqual(["soon", "late"]);
  expect(s.soonest?.name).toBe("soon");
  expect(s.daysLeft).toBe(2);
  expect(s.sampled).toBe(true);
  expect(watchSummary([], now)).toMatchObject({ active: [], daysLeft: undefined, sampled: false });
});

it("lists the response badges", () => {
  const res: FlowsResponse = {
    from_ms: 0,
    to_ms: 1,
    live: false,
    group_by: "flow",
    vms: 1,
    rows: [row({ sampled: true }), row({ folded: true })],
    truncated: true,
    incomplete_nodes: ["node-b"],
    truncated_before_ms: 5,
  };
  expect(responseBadges(res)).toEqual([
    "truncated",
    "incomplete",
    "truncatedBefore",
    "sampled",
    "folded",
  ]);
  expect(
    responseBadges({
      ...res,
      rows: [],
      truncated: false,
      incomplete_nodes: [],
      truncated_before_ms: undefined,
    }),
  ).toEqual([]);
});

it("names rule tags by group and 1-based number", () => {
  const id = "019a0f3c-0000-7000-8005-000000000ssh";
  const groups = new Map([[groupPrefix(id), "ssh"]]);
  expect(groupPrefix(id)).toBe("8005000000000ssh".slice(-12));
  expect(ruleLabel(`${groupPrefix(id)}.0`, groups, t)).toBe("ssh #1");
  expect(ruleLabel("default-in", groups, t)).toBe("<flows.rule.default-in>");
  expect(ruleLabel("abcdefabcdef.3", groups, t)).toBe("abcdefabcdef.3");
  expect(ruleLabel(undefined, groups, t)).toBe("—");
});

it("edits moves and drops without losing the others", () => {
  const e1 = withMove(undefined, "v1", "db", "app");
  expect(e1).toEqual({ drop: [], renames: {}, moves: { v1: "db" } });
  const e2 = withDrop(e1, "web.2", true);
  expect(e2).toEqual({ drop: ["web.2"], renames: {}, moves: { v1: "db" } });
  expect(withMove(e2, "v1", "app", "app").moves).toEqual({});
  expect(withDrop(e2, "web.2", false).drop).toEqual([]);
});

it("tells whether a watch scope covers a VM", () => {
  const prod = "f-prod";
  const web = {
    ...vm("web", { tier: "web" }, "f-web"),
  };
  web.spec.nics = [{ network: "lan", model: "virtio", security_groups: ["ssh"] }];
  const names = {
    folderPath: (id: string) => ({ "f-prod": "/prod", "f-web": "/prod/web" })[id] ?? "?",
    network: (id: string) => (id === "n-lan" ? "lan" : undefined),
    group: (id: string) => (id === "g-ssh" ? "ssh" : undefined),
  };
  const covers = (scope: Parameters<typeof watchCovers>[0]) => watchCovers(scope, web, names);
  expect(covers({ folder: prod, recursive: true })).toBe(true);
  expect(covers({ folder: prod, recursive: false })).toBe(false);
  expect(covers({ folder: "f-web", recursive: false })).toBe(true);
  expect(covers({ network: "n-lan", recursive: true })).toBe(true);
  expect(covers({ network: "n-other", recursive: true })).toBe(false);
  expect(covers({ security_group: "g-ssh", recursive: true })).toBe(true);
  expect(covers({ labels: { tier: "web" }, recursive: true })).toBe(true);
  expect(covers({ labels: { tier: "db" }, recursive: true })).toBe(false);
  expect(covers({ vms: [web.id], recursive: true })).toBe(true);
  expect(covers({ vms: ["x"], recursive: true })).toBe(false);
});
