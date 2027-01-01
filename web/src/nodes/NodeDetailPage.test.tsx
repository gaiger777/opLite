import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { listKey } from "@/api/live";
import type { Node } from "@/api/types";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { READINESS } from "@/test/capacity";
import { expectNoAxeViolations } from "@/test/axe";
import { history, NODE, NODE_FIELDS, task, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const at = { path: "/nodes/:name", url: "/nodes/node-a" };
// 지표 차트는 "모니터" 탭(계획 85-4 — 첫 탭은 개요)
const monitor = { ...at, url: "/nodes/node-a?tab=monitor" };

it("shows the node's charts with AVG, MAX, MIN and exact percentiles", async () => {
  const ranges: (string | null)[] = [];
  mockLists({
    node: [NODE],
    vm: [
      vm("web", "running"),
      vm("far", "stopped", { spec: { ...vm("far", "stopped").spec, node: "n2" } }),
    ],
  });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), ({ request, params }) => {
      expect(params.key).toBe("n1");
      ranges.push(new URL(request.url).searchParams.get("range"));
      return HttpResponse.json(history(NODE_FIELDS));
    }),
  );
  renderPage(<NodeDetailPage />, monitor);
  expect(await screen.findByRole("heading", { level: 1, name: "node-a" })).toBeInTheDocument();
  const cpu = await screen.findByRole("img", { name: /^CPU, last 1 hour:/ });
  expect(cpu).toHaveAccessibleName("CPU, last 1 hour: CPU average 20 %, max 40 %, min 5 %");
  // 머리의 통계 한 줄(계획 85): 지금 · 평균 · 최대. 요약 표는 "표로 보기"를 눌렀을 때만 펴진다
  const cpuCard = screen.getByRole("region", { name: "CPU" });
  expect(cpuCard).toHaveTextContent(/Now 30 %\s*· avg 20 %\s*· max 40 %/);
  expect(screen.queryByRole("table", { name: "CPU summary" })).not.toBeInTheDocument();
  for (const title of ["CPU", "Memory", "Network"]) {
    await userEvent.click(screen.getByRole("button", { name: `Show ${title} as a table` }));
  }
  const legend = screen.getByRole("table", { name: "CPU summary" });
  expect(within(legend).getByRole("columnheader", { name: "p95" })).toBeInTheDocument();
  expect(within(legend).getByRole("row", { name: /CPU/ })).toHaveTextContent(
    "CPU20 %40 %5 %20 %38 %",
  );
  expect(screen.getByRole("table", { name: "Memory summary" })).toHaveTextContent("Used");
  expect(screen.getByRole("table", { name: "Network summary" })).toHaveTextContent("Received");
  // VM 상세와 같은 차례의 탭(계획 85-4). 그 노드의 VM만 VM 탭에(계획 77-6).
  expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
    "Overview",
    "Monitor",
    "Hardware",
    "CPU",
    "NUMA",
    "Network",
    "Logs",
    "VMs",
    "History",
  ]);
  await userEvent.click(screen.getByRole("tab", { name: "VMs" }));
  const vms = await screen.findByRole("table", { name: "Virtual machines" });
  expect(within(vms).getByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  expect(within(vms).queryByText("far")).not.toBeInTheDocument();
  expect(ranges[0]).toBe("hour");
});

it("changes the range with the picker and marks approximate percentiles", async () => {
  const ranges: (string | null)[] = [];
  mockLists({ node: [NODE], vm: [] });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), ({ request }) => {
      const range = new URL(request.url).searchParams.get("range");
      ranges.push(range);
      return HttpResponse.json(history(NODE_FIELDS, { approx: range !== "hour" }));
    }),
  );
  const { router } = renderPage(<NodeDetailPage />, monitor);
  const picker = await screen.findByRole("radiogroup", { name: "Time range" });
  expect(within(picker).getByRole("radio", { name: "1 hour" })).toBeChecked();
  await userEvent.click(within(picker).getByRole("radio", { name: "1 week" }));
  expect(await screen.findByRole("img", { name: /^CPU, last 1 week:/ })).toBeInTheDocument();
  expect(router.state.location.search).toBe("?tab=monitor&range=week");
  expect(ranges).toContain("week");
  // 화살표 키로 옮긴다.
  await userEvent.keyboard("{ArrowRight}");
  expect(within(picker).getByRole("radio", { name: "1 month" })).toHaveFocus();
  await userEvent.click(screen.getByRole("button", { name: "Show CPU as a table" }));
  const legend = screen.getByRole("table", { name: "CPU summary" });
  expect(within(legend).getByRole("columnheader", { name: "p95 ≈" })).toBeInTheDocument();
  expect(
    screen.getAllByText(/Percentiles over this range are computed from averages/),
  ).not.toHaveLength(0);
});

it("shows the values as a table on request", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
  );
  renderPage(<NodeDetailPage />, monitor);
  await screen.findByRole("img", { name: /^CPU,/ });
  const cpu = screen.getByRole("region", { name: "CPU" });
  expect(within(cpu).queryByRole("table", { name: "CPU values" })).not.toBeInTheDocument();
  await userEvent.click(within(cpu).getByRole("button", { name: "Show CPU as a table" }));
  const table = within(cpu).getByRole("table", { name: "CPU values" });
  // 머리 줄과 점 셋. 모르는 점은 "—"
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  expect(within(table).getAllByRole("row")[2]).toHaveTextContent("—");
  expect(within(cpu).getByRole("button", { name: "Hide the CPU table" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
});

it("says why the history could not be read", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: 'node "node-a" does not keep metrics history yet' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<NodeDetailPage />, monitor);
  expect(
    await within(await screen.findByRole("region", { name: "CPU" })).findByText(
      'The cluster is being upgraded: node "node-a" does not keep metrics history yet',
    ),
  ).toBeInTheDocument();
});

it("does not ask a witness for history", async () => {
  // 기록을 물으면 처리하지 않은 요청으로 실패한다.
  mockLists({ node: [{ ...NODE, spec: { ...NODE.spec, witness: true } }], vm: [] });
  renderPage(<NodeDetailPage />, at);
  expect(
    await screen.findByText("Vote-only nodes (witnesses) keep no metrics history."),
  ).toBeInTheDocument();
  expect(screen.queryByRole("radiogroup")).not.toBeInTheDocument();
});

it("says when the node does not exist", async () => {
  mockLists({ node: [NODE] });
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/gone" });
  expect(await screen.findByRole("heading", { name: "Node gone not found" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Back to nodes" })).toHaveAttribute("href", "/nodes");
});

it("opens the node dialogs from the header menu", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
  );
  renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-a" }));
  // 원인 찾기(계획 138-3)
  expect(screen.getByRole("menuitem", { name: "Diagnose" })).toBeInTheDocument();
  await userEvent.click(await screen.findByRole("menuitem", { name: /interfaces/i }));
  expect(
    await screen.findByRole("dialog", { name: "Network interfaces of node-a" }),
  ).toBeInTheDocument();
});

it('shows "if this node fails" on the overview below the allocation, so it never pushes it (review 1 M3)', async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  server.use(
    http.get(apiUrl("/ha/readiness"), () =>
      HttpResponse.json({
        readiness: { ...READINESS, nodes: [{ ...READINESS.nodes[0]!, node: NODE.id }] },
        computed_at: 1,
        stale: false,
      }),
    ),
  );
  renderPage(<NodeDetailPage />, at);
  const alloc = await screen.findByRole("region", { name: "Allocation & disks" });
  const panel = await screen.findByRole("region", { name: "If this node fails" });
  expect(alloc.compareDocumentPosition(panel) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

it("moves the old metrics tab address to the monitor tab", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
  );
  const { router } = renderPage(<NodeDetailPage />, {
    ...at,
    url: "/nodes/node-a?tab=metrics&range=day",
  });
  expect(await screen.findByRole("tab", { name: "Monitor" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(router.state.location.search).toBe("?tab=monitor&range=day");
});

it("shows usage tiles, the busiest VMs, recent tasks and hardware on the overview", async () => {
  const web = vm("web", "running", { status: { ...vm("web", "running").status, node: "n1" } });
  const db = vm("db", "running", { status: { ...vm("db", "running").status, node: "n1" } });
  mockLists({
    node: [{ ...NODE, status: { ...NODE.status, features: ["vm-metrics-list"] } }],
    vm: [web, db],
    task: [
      {
        ...task("019a0f3c-8a10-7000-8000-000000000001", "node-cpu-probe", "n1"),
        status: { state: "succeeded" as const, error: null },
      },
      // 다른 노드에서 돈 다른 대상의 작업은 빠진다
      {
        ...task("019a0f3c-8a10-7000-8000-000000000002", "vm-start", "other"),
        spec: { op: { kind: "vm-start" }, target: "other", node: "n2" },
      } as never,
    ],
  });
  const t = Date.now();
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        node: "n1",
        leader: "n1",
        members: [],
      }),
    ),
    http.get(apiUrl("/metrics/nodes"), () =>
      HttpResponse.json({
        nodes: [
          { node: "n1", samples: [{ t, cpu: 42, mem_used_mib: 4096, mem_total_mib: 16384 }] },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
    http.get(apiUrl("/metrics/vms"), () =>
      HttpResponse.json({
        total: 2,
        unreachable: [],
        unsupported: [],
        vms: [web, db].map((v, i) => ({
          vm: v.id,
          name: v.name,
          node: "n1",
          phase: "running",
          usage: "ok",
          alloc: { vcpus: 1, memory_mib: 512, disk_bytes: 0 },
          samples: [{ t, cpu: i === 0 ? 5 : 60 }],
        })),
      }),
    ),
  );
  const { container } = renderPage(<NodeDetailPage />, at);
  expect(await screen.findByText("(connected)")).toBeInTheDocument();
  const usage = await screen.findByRole("region", { name: "Current use" });
  expect(await within(usage).findByText("42 %")).toBeInTheDocument();
  expect(within(usage).getByText("25 %")).toBeInTheDocument();
  // CPU 많이 쓰는 VM이 먼저
  const top = screen.getByRole("region", { name: "Busiest VMs (CPU)" });
  await vi.waitFor(() =>
    expect(
      within(top)
        .getAllByRole("link")
        .map((a) => a.textContent),
    ).toEqual(["All 2 VMs", "db", "web"]),
  );
  // 이 노드의 작업만, 정확한 시각(해 포함)
  const recent = screen.getByRole("region", { name: "Recent tasks" });
  expect(within(recent).getAllByRole("listitem")).toHaveLength(1);
  expect(within(recent).getByRole("time")).toHaveTextContent(/^\d{4}-\d{2}-\d{2} /);
  expect(screen.getByRole("region", { name: "Hardware" })).toHaveTextContent(
    "This node does not report hardware health.",
  );
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("keeps the long list of unknown files on the security tab and only its state on the overview", async () => {
  const watched: Node = {
    ...NODE,
    status: { ...NODE.status, features: ["host-trust", "exec-watch"] },
  };
  mockLists({ node: [watched] });
  server.use(
    http.get(apiUrl("/nodes/:key/trust"), () =>
      HttpResponse.json({
        node: NODE.name,
        id: NODE.id,
        mode: "audit",
        verdict: "unapproved",
        pcrs: [],
        exec_watch: {
          state: "active",
          entries: 10,
          unknown_total: 1,
          folders: [{ path: "/opt/qemu/bin", count: 1 }],
          unknown: [{ path: "/opt/qemu/bin/qemu", sha256: "a".repeat(64), first_seen: 1 }],
        },
      }),
    ),
  );
  renderPage(<NodeDetailPage />, { ...at, url: `/nodes/${NODE.name}` });
  const card = await screen.findByRole("region", { name: "Security" });
  expect(await within(card).findByText("1 unknown file")).toBeInTheDocument();
  expect(within(card).getByText("Not approved")).toBeInTheDocument();
  expect(screen.queryByText("/opt/qemu/bin")).not.toBeInTheDocument();
  await userEvent.click(within(card).getByRole("link", { name: "Details" }));
  expect(await screen.findByRole("tab", { name: "Security" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const watch = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(watch).getByText("/opt/qemu/bin")).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "Host trust" })).toBeInTheDocument();
});

it("lists this node's tasks on the history tab", async () => {
  mockLists({
    node: [NODE],
    vm: [],
    task: [
      task("019a0f3c-8a10-7000-8000-000000000001", "node-cpu-probe", "n1"),
      {
        ...task("019a0f3c-8a10-7000-8000-000000000002", "vm-start", "x"),
        spec: { op: { kind: "vm-start" }, target: "x", node: "n2" },
      } as never,
    ],
  });
  renderPage(<NodeDetailPage />, { ...at, url: "/nodes/node-a?tab=history" });
  const table = await screen.findByRole("table", { name: "Tasks" });
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  expect(screen.getByRole("button", { name: "Configuration history…" })).toBeInTheDocument();
});

it("says the allocation needs cluster read instead of loading forever, and does not ask /cluster", async () => {
  let clusterAsked = 0;
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read"],
        root_contents: ["system.read"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
    http.get(apiUrl("/cluster"), () => {
      clusterAsked++;
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
  );
  mockLists({ node: [NODE], vm: [] });
  renderPage(<NodeDetailPage />, { ...at, as: { ...ADMIN, role: "operator" } });
  const alloc = await screen.findByRole("region", { name: "Allocation & disks" });
  expect(
    await within(alloc).findByText("No permission to see the allocation (cluster read is needed)."),
  ).toBeInTheDocument();
  expect(within(alloc).queryByText("Loading…")).not.toBeInTheDocument();
  expect(clusterAsked).toBe(0);
});

describe("moving the node's VMs to another node at once (plan 148)", () => {
  const arm = { ...NODE, status: { ...NODE.status, arch: "aarch64" as const } };
  const nodeB = { ...arm, id: "n2", name: "node-b" };
  const nodeC = { ...arm, id: "n3", name: "node-c" };
  const busy = { ...arm, id: "n4", name: "node-d", spec: { ...arm.spec, maintenance: true } };
  const mac = {
    ...arm,
    id: "n5",
    name: "node-mac",
    status: { ...arm.status, hypervisor: "qemu-hvf" },
  };
  const vmsTab = { ...at, url: "/nodes/node-a?tab=vms" };

  it("lists the secondary of a fault tolerant VM that runs on another node", async () => {
    const base = vm("pair", "running");
    const pair = vm("pair", "running", {
      spec: { ...base.spec, node: nodeB.id, ft: {} },
      status: {
        ...base.status,
        node: nodeB.id,
        ft: { epoch: 1, primary: nodeB.id, secondary: arm.id, state: { kind: "protected" } },
      },
    });
    mockLists({ node: [arm, nodeB], vm: [pair] });
    renderPage(<NodeDetailPage />, vmsTab);
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    const row = (await within(table).findByText("Standby")).closest("tr")!;
    expect(row).toHaveTextContent(/pairStandbyIn sync/);
    expect(within(row).queryByRole("checkbox")).not.toBeInTheDocument();
  });

  it("selects the VMs of the shown page only", async () => {
    const many = Array.from({ length: 12 }, (_, i) =>
      vm(`vm-${String(i).padStart(2, "0")}`, "running"),
    );
    mockLists({ node: [arm, nodeB], vm: many });
    renderPage(<NodeDetailPage />, vmsTab);
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    await within(table).findByRole("link", { name: "vm-00" });
    const all = () => within(table).getByRole("checkbox", { name: "Select all" });
    await userEvent.click(all());
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    expect(bar).toHaveTextContent("10 selected");
    await userEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(all()).not.toBeChecked();
    await userEvent.click(all());
    expect(bar).toHaveTextContent("12 selected");
    await userEvent.click(all());
    expect(bar).toHaveTextContent("10 selected");
  });

  it("selects all, excludes this node from the targets and migrates the running ones", async () => {
    const web = vm("web", "running");
    const app = vm("app", "running");
    const off = vm("off", "stopped");
    mockLists({ node: [arm, nodeB, nodeC, busy, mac], vm: [web, app, off] });
    const migrated: { key: string; node: string }[] = [];
    server.use(
      http.post(apiUrl("/vms/:key/migrate"), async ({ request, params }) => {
        const body = (await request.json()) as { node: string };
        migrated.push({ key: String(params.key), node: body.node });
        return HttpResponse.json(task(`t-m${migrated.length}`, "vm-migrate", String(params.key)), {
          status: 202,
        });
      }),
    );
    const { queryClient } = renderPage(<NodeDetailPage />, vmsTab);
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    await within(table).findByRole("link", { name: "web" });
    // 고르기 전에는 일괄 막대가 없다
    expect(screen.queryByRole("region", { name: "Bulk actions" })).not.toBeInTheDocument();
    await userEvent.click(within(table).getByRole("checkbox", { name: "Select all" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    expect(bar).toHaveTextContent("3 selected");
    // 꺼진 VM은 콜드로 옮길 수 있어 막대는 모두 가능으로 센다. 대화상자는 라이브로 열리고 꺼진 VM은 건너뛴다.
    await userEvent.click(
      within(bar).getByRole("button", { name: "Migrate (3 possible, 0 not possible)" }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Migrate 3 VMs" });
    const target = within(dialog).getByLabelText("Target node");
    // 이 노드와 유지보수 중인 노드, macOS(HVF) 노드는 대상 목록에 없다
    expect(
      within(target)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["node-b", "node-c"]);
    expect(within(dialog).getByText("The VM is stopped.")).toBeInTheDocument();
    await userEvent.selectOptions(target, "n3");
    await userEvent.click(within(dialog).getByRole("button", { name: "Migrate" }));
    await waitFor(() => expect(migrated).toHaveLength(2));
    expect(migrated.sort((a, b) => a.key.localeCompare(b.key))).toEqual(
      [
        { key: app.id, node: "n3" },
        { key: web.id, node: "n3" },
      ].sort((a, b) => a.key.localeCompare(b.key)),
    );
    // 시작한 방식은 그대로다 — 옮긴 VM이 대상 노드에 닿아 라이브로 할 VM이 없어져도(꺼진 VM은 콜드로 할 수
    // 있다) 제목이 콜드로 바뀌지 않는다(랩에서 본 것).
    const onC = (v: typeof web) => ({
      ...v,
      spec: { ...v.spec, node: "n3" },
      status: { ...v.status, node: "n3" },
    });
    act(() => {
      queryClient.setQueryData(listKey("vm"), { revision: 2, items: [onC(web), onC(app), off] });
    });
    // react-query는 구독자에게 타이머로 알린다
    await within(dialog).findAllByText("node-c");
    expect(screen.getByRole("dialog", { name: "Migrate 3 VMs" })).toBe(dialog);
    // 시작하면 고르기가 풀린다
    await userEvent.click(within(dialog).getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("region", { name: "Bulk actions" })).not.toBeInTheDocument();
    expect(within(table).getByRole("checkbox", { name: "Select all" })).not.toBeChecked();
  });

  it("migrates stopped VMs cold, and lets the user switch running ones to cold", async () => {
    const off = vm("off", "stopped");
    const down = vm("down", "stopped");
    mockLists({ node: [arm, nodeB], vm: [off, down], volume: [], "storage-pool": [] });
    const moved: { key: string; body: unknown }[] = [];
    let live = 0;
    server.use(
      http.post(apiUrl("/vms/:key/move"), async ({ request, params }) => {
        moved.push({ key: String(params.key), body: await request.json() });
        return HttpResponse.json(task(`t-c${moved.length}`, "vm-move-cold", String(params.key)), {
          status: 202,
        });
      }),
      http.post(apiUrl("/vms/:key/migrate"), () => {
        live += 1;
        return HttpResponse.json({}, { status: 500 });
      }),
    );
    renderPage(<NodeDetailPage />, vmsTab);
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    await within(table).findByRole("link", { name: "off" });
    await userEvent.click(within(table).getByRole("checkbox", { name: "Select all" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    await userEvent.click(
      within(bar).getByRole("button", { name: "Migrate (2 possible, 0 not possible)" }),
    );
    // 모두 꺼져 있어 콜드 방식으로 열린다(단일 VM 대화상자와 같은 이름).
    const dialog = await screen.findByRole("dialog", { name: "Cold migrate 2 VMs" });
    expect(within(dialog).getByRole("radio", { name: /^Cold/ })).toBeChecked();
    // 라이브로 바꾸면 꺼진 VM은 할 수 없다.
    await userEvent.click(within(dialog).getByRole("radio", { name: /^Live/ }));
    expect(within(dialog).getAllByText("The VM is stopped.")).toHaveLength(2);
    await userEvent.click(within(dialog).getByRole("radio", { name: /^Cold/ }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Cold migrate" }));
    await waitFor(() => expect(moved).toHaveLength(2));
    expect(moved.map((m) => m.body)).toEqual([
      { node: "n2", cold: true },
      { node: "n2", cold: true },
    ]);
    expect(live).toBe(0);
  });

  it("skips VMs the user may not migrate", async () => {
    const web = vm("web", "running");
    const app = vm("app", "running");
    server.use(
      http.get(apiUrl("/permissions/mine"), () =>
        HttpResponse.json({
          all: false,
          root: ["system.read", "cluster.read"],
          root_contents: ["system.read", "cluster.read"],
          folders: {},
          contents: {},
          objects: [{ kind: "vm", id: web.id, privileges: ["vm.migrate"] }],
        }),
      ),
    );
    mockLists({ node: [arm, nodeB], vm: [web, app] });
    renderPage(<NodeDetailPage />, { ...vmsTab, as: { ...ADMIN, role: "operator" } });
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    await userEvent.click(await within(table).findByRole("checkbox", { name: "Select app" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    expect(within(bar).getByRole("button", { name: /^Migrate \(0 possible/ })).toBeDisabled();
    await userEvent.click(within(table).getByRole("checkbox", { name: "Select web" }));
    await userEvent.click(within(bar).getByRole("button", { name: /^Migrate \(1 possible/ }));
    const dialog = await screen.findByRole("dialog", { name: "Migrate 2 VMs" });
    expect(within(dialog).getByText("You do not have permission for this VM.")).toBeInTheDocument();
  });

  it("shows no checkboxes to viewers", async () => {
    mockLists({ node: [arm, nodeB], vm: [vm("web", "running")] });
    renderPage(<NodeDetailPage />, { ...vmsTab, as: { ...ADMIN, role: "viewer" } });
    const table = await screen.findByRole("table", { name: "Virtual machines" });
    await within(table).findByRole("link", { name: "web" });
    expect(within(table).queryByRole("checkbox")).not.toBeInTheDocument();
  });
});
