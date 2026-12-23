import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";
import { useState } from "react";

import type { Node, Vm } from "@/api/types";
import { builtinPrivileges, PRIVILEGES } from "@/auth/permissions";
import { cpuPending } from "@/cpu/cpu";
import { usageBars } from "@/folders/UsageBars";
import i18n from "@/i18n";
import { NodeTopologySection } from "@/numa/NodeTopologySection";
import { NumaChoice, NumaSection } from "@/numa/NumaSection";
import { VmPlacement } from "@/numa/VmPlacement";
import {
  autoHostReserveMib,
  coresFor,
  cpuGrid,
  cpuRoles,
  describeNuma,
  emptyNuma,
  formatCpuList,
  type NodeTopologyInfo,
  nodeCounts,
  numaErrors,
  numaFrom,
  numaOverride,
  numaSpec,
  overrideErrors,
  parseCpuList,
  ownUse,
  pinningRows,
  resourcesFrom,
  resourcesTo,
  roomOn,
} from "@/numa/numa";
import { NodesPage } from "@/nodes/NodesPage";
import { hardware, NODE, SVC01_TOPOLOGY, task, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { emptyForm, toSpec } from "@/vms/form";
import { VmCloneDialog } from "@/vms/VmCloneDialog";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { BuilderPage } from "@/vmBuilder/BuilderPage";
import { VmMigrateDialog } from "@/vms/VmMigrateDialog";
import { pendingFieldLabel } from "@/vms/hotplug";

afterEach(() => {
  toast.dismiss();
});

const t = i18n.t;

/** 2소켓 × 4코어 × 2스레드, 호스트 노드 둘(0: 0-7, 1: 8-15), 노드마다 L3 하나와 2M 512개 */
const TOPOLOGY: NodeTopologyInfo["topology"] = {
  sockets: 2,
  threads_per_core: 2,
  cpus: "0-15",
  nodes: [
    { id: 0, cpus: "0-7", memory_mib: 32768, hugepages: [{ size_kib: 2048, total: 512 }] },
    { id: 1, cpus: "8-15", memory_mib: 32768, hugepages: [{ size_kib: 2048, total: 512 }] },
  ],
  distances: [
    [10, 21],
    [21, 10],
  ],
  siblings: ["0,4", "1,5", "2,6", "3,7", "8,12", "9,13", "10,14", "11,15"],
  l3: ["0-7", "8-15"],
  page_sizes_kib: [2048, 1048576],
  pinning: true,
  cpuset: true,
  probed_at: 1,
};

const INFO: NodeTopologyInfo = {
  node: "node-a",
  topology: TOPOLOGY,
  host_resources: { reserved_cpus: "0", dedicated_cpus: "8-15" },
  sets: { reserved: "0", dedicated: "8-15", shared: "1-7" },
  host_nodes: [
    {
      id: 0,
      cpus: "0-7",
      memory_mib: 32768,
      dedicated: "",
      dedicated_used: "",
      hugepages: [{ size: "2M", total: 512, used: 0 }],
    },
    {
      id: 1,
      cpus: "8-15",
      memory_mib: 32768,
      dedicated: "8-15",
      dedicated_used: "8-9",
      hugepages: [{ size: "2M", total: 512, used: 128 }],
    },
  ],
  vms: [
    {
      vm: "db",
      host_nodes: [1],
      vcpus: [8, 9],
      siblings: "",
      emulator: "",
      page: "2M",
      pages: 128,
    },
  ],
  live: {
    affinity_ok: false,
    nodes: [
      { id: 0, memory_free_mib: 20000, hugepages: [{ size_kib: 2048, free: 500, surplus: 0 }] },
      { id: 1, memory_free_mib: 10000, hugepages: [{ size_kib: 2048, free: 384, surplus: 0 }] },
    ],
  },
  warnings: ["host processes may run on the dedicated CPUs 8-15; see the host preparation guide"],
};

/** 2 vCPU 전용·2M hugepages로 켠 VM(호스트 노드 1의 CPU 8·9) */
const DB: Vm = vm("db", "running", {
  spec: {
    ...vm("db", "running").spec,
    cpu: { sockets: 1, cores: 2, model: "host", policy: "dedicated" },
    hugepages: "2M",
  },
  status: {
    ...vm("db", "running").status,
    hardware: hardware({
      cpu: { sockets: 1, cores: 2, model: "host", policy: "dedicated" },
      layout: null,
      numa: {
        nodes: [{ sockets: [0], memory_mib: 2048 }],
        page: "2M",
        policy: "dedicated",
        thread_policy: "prefer",
        emulator: "shared",
        memory: "strict",
      },
      host_placement: { node: "n1", vcpus: [8, 9], host_nodes: [1], emulator: "" },
    }),
  },
});

// ---- 순수 함수

it("parses and formats CPU lists like the server", () => {
  expect(parseCpuList("0-3, 8,10-11")).toEqual([0, 1, 2, 3, 8, 10, 11]);
  expect(parseCpuList("")).toEqual([]);
  expect(parseCpuList("3-1")).toBeNull();
  expect(parseCpuList("a")).toBeNull();
  expect(parseCpuList("4096")).toBeNull();
  expect(formatCpuList([11, 0, 1, 2, 3, 8, 10, 3])).toBe("0-3,8,10-11");
  expect(formatCpuList([])).toBe("");
});

it("leaves a VM without plan-64 fields byte-identical", () => {
  const spec = toSpec(emptyForm("q35"), "stopped");
  expect(spec.cpu).toEqual({ sockets: 1, cores: 2, model: "host" });
  expect("numa" in spec).toBe(false);
  expect("hugepages" in spec).toBe(false);
  expect(numaSpec(emptyNuma())).toEqual({ cpu: {} });
});

it("round-trips the placement fields through the form", () => {
  const spec = {
    ...vm("x", "stopped").spec,
    cpu: {
      sockets: 2,
      cores: 4,
      model: "host",
      policy: "dedicated" as const,
      thread_policy: "isolate" as const,
      emulator: "isolate" as const,
    },
    numa: {
      nodes: [
        { cpus: 4, memory_mib: 1024 },
        { cpus: 4, memory_mib: 1024 },
      ],
      memory: "preferred" as const,
    },
    hugepages: "1G" as const,
  };
  const values = numaFrom(spec);
  expect(values.mode).toBe("list");
  expect(numaSpec(values)).toEqual({
    cpu: { policy: "dedicated", thread_policy: "isolate", emulator: "isolate" },
    numa: spec.numa,
    hugepages: "1G",
  });
  expect(describeNuma(t, spec)).toBe(
    "2 NUMA nodes, Dedicated (Isolate cores, Own dedicated CPU), hugepages 1G, Preferred",
  );
  expect(describeNuma(t, vm("y", "stopped").spec)).toBe("Shared, no NUMA");
});

it("checks node counts, node lists, require pairs and 1G with memory hotplug", () => {
  expect(nodeCounts(1)).toEqual([1]);
  expect(nodeCounts(4)).toEqual([1, 2, 4]);
  expect(nodeCounts(12)).toEqual([1, 2, 3, 4, 6]);
  const vmValues = { sockets: 2, cores: "3", maxVcpus: "", memory: "4096", maxMemory: "" };
  expect(numaErrors({ ...emptyNuma(), mode: "count", count: "3" }, vmValues)).toEqual({
    "numa.count": "numa.errors.count",
  });
  expect(
    numaErrors(
      { ...emptyNuma(), policy: "dedicated", threadPolicy: "require", hugepages: "1G" },
      { ...vmValues, maxMemory: "8192" },
    ),
  ).toEqual({
    "numa.threads": "numa.errors.requireOdd",
    "numa.hugepages": "numa.errors.hugepagesHotplug",
  });
  const list = (rows: [string, string][]) => ({
    ...emptyNuma(),
    mode: "list" as const,
    list: rows.map(([cpus, memory]) => ({ cpus, memory })),
  });
  expect(numaErrors(list([["2", "2048"]]), vmValues)).toEqual({
    "numa.list.0.cpus": "numa.errors.listCpus",
  });
  expect(numaErrors(list([["3", "2048"]]), vmValues)).toEqual({
    "numa.list": "numa.errors.listCpusSum",
  });
  expect(
    numaErrors(
      list([
        ["3", "2048"],
        ["3", "1024"],
      ]),
      vmValues,
    ),
  ).toEqual({ "numa.list": "numa.errors.listMemorySum" });
  expect(
    numaErrors(
      list([
        ["3", "2048"],
        ["3", "2048"],
      ]),
      vmValues,
    ),
  ).toEqual({});
});

it("sends only the changed placement fields as clone overrides", () => {
  const from = numaFrom(DB.spec);
  expect(numaOverride(null, from)).toEqual({});
  expect(numaOverride(from, from)).toEqual({});
  expect(numaOverride({ ...from, hugepages: "" }, from)).toEqual({ no_hugepages: true });
  expect(numaOverride({ ...from, policy: "shared" }, from)).toEqual({ cpu_policy: "shared" });
  expect(
    numaOverride({ ...from, threadPolicy: "isolate", mode: "count", count: "1" }, from),
  ).toEqual({ cpu_thread_policy: "isolate", numa: { nodes: 1 } });
  const isolated = { ...from, threadPolicy: "isolate" as const };
  expect(numaOverride({ ...isolated, threadPolicy: "" }, isolated)).toEqual({
    cpu_thread_policy: "prefer",
  });
  // 가져오기는 새 VM이라 지울 것이 없다.
  expect(numaOverride(emptyNuma(), emptyNuma(), false)).toEqual({});
  expect(
    numaOverride({ ...emptyNuma(), mode: "auto", memory: "strict" }, emptyNuma(), false),
  ).toEqual({ numa: { nodes: "auto", memory: "strict" } });
});

it("guesses which nodes have room for dedicated CPUs and hugepages", () => {
  const usage = [
    {
      node: "n1",
      pinning: true,
      dedicated_total: 4,
      dedicated_used: 2,
      hugepages: [{ size: "2M" as const, total_mib: 4096, used_mib: 0 }],
    },
    {
      node: "n2",
      pinning: true,
      dedicated_total: 8,
      dedicated_used: 0,
      hugepages: [{ size: "1G" as const, total_mib: 8192, used_mib: 0 }],
    },
    { node: "n3", pinning: false, dedicated_total: 0, dedicated_used: 0, hugepages: [] },
  ];
  expect(roomOn(usage, DB.spec)).toEqual(["n1"]);
  expect(roomOn(usage, { ...DB.spec, hugepages: "any" })).toEqual(["n1", "n2"]);
  expect(
    roomOn(usage, { ...DB.spec, cpu: { ...DB.spec.cpu, max_vcpus: 4 }, hugepages: undefined }),
  ).toEqual(["n2"]);
  expect(roomOn(usage, vm("x", "stopped").spec)).toEqual(["n1", "n2", "n3"]);
  // 리뷰 1 웹 M2: 고치는 VM이 이미 잡은 것은 그 노드에서 빈 것으로 센다.
  const full = [
    {
      ...usage[0]!,
      dedicated_used: 4,
      hugepages: [{ size: "2M" as const, total_mib: 4096, used_mib: 4096 }],
    },
  ];
  expect(roomOn(full, DB.spec)).toEqual([]);
  const own = ownUse(DB, (id) => (id === "n1" ? "n1" : undefined));
  expect(own).toEqual({ node: "n1", pcpus: 2, page: "2M", mib: 2048 });
  expect(roomOn(full, DB.spec, own)).toEqual(["n1"]);
});

it("keeps the vCPU count when the sockets change", () => {
  expect(coresFor(1, "4", 2)).toBe(2);
  expect(coresFor(2, "2", 4)).toBe(1);
  expect(coresFor(1, "4", 3)).toBeNull();
  expect(coresFor(1, "", 2)).toBeNull();
});

it("checks host resources and clears them with an empty object", () => {
  const online = parseCpuList("0-7")!;
  expect(
    resourcesTo({ reservedMemory: "", reserved: "", dedicated: "", hugepages: [] }, online),
  ).toEqual({
    errors: {},
    value: {},
  });
  expect(
    resourcesTo({ reservedMemory: "", reserved: "0-1", dedicated: "1-3", hugepages: [] }, online)
      .errors,
  ).toEqual({
    dedicated: "numa.resources.errors.overlap",
  });
  expect(
    resourcesTo({ reservedMemory: "", reserved: "0", dedicated: "1-7", hugepages: [] }, online)
      .errors,
  ).toEqual({
    dedicated: "numa.resources.errors.noShared",
  });
  expect(
    resourcesTo({ reservedMemory: "", reserved: "9", dedicated: "x", hugepages: [] }, online)
      .errors,
  ).toEqual({
    reserved: "numa.resources.errors.offline",
    dedicated: "numa.resources.errors.cpuList",
  });
  expect(
    resourcesTo(
      {
        reservedMemory: "",
        reserved: "1,0",
        dedicated: "4-6",
        hugepages: [
          { size: "2M", count: "1024", hostNode: "0" },
          { size: "1G", count: "4", hostNode: "" },
        ],
      },
      online,
    ),
  ).toEqual({
    errors: {},
    value: {
      reserved_cpus: "0-1",
      dedicated_cpus: "4-6",
      hugepages: [
        { size: "2M", count: 1024, host_node: 0 },
        { size: "1G", count: 4 },
      ],
    },
  });
  expect(
    resourcesTo(
      {
        reservedMemory: "",
        reserved: "",
        dedicated: "",
        hugepages: [
          { size: "2M", count: "", hostNode: "" },
          { size: "2M", count: "1", hostNode: "" },
        ],
      },
      online,
    ).errors,
  ).toEqual({
    "hugepages.0.count": "numa.resources.errors.count",
    "hugepages.1.count": "numa.resources.errors.duplicate",
  });
  // 리뷰 1 M5: 같은 크기를 노드마다와 노드 전체로 섞지 않는다.
  expect(
    resourcesTo(
      {
        reservedMemory: "",
        reserved: "",
        dedicated: "",
        hugepages: [
          { size: "2M", count: "1", hostNode: "0" },
          { size: "2M", count: "2", hostNode: "" },
        ],
      },
      online,
    ).errors,
  ).toEqual({
    "hugepages.0.count": "numa.resources.errors.mixed",
    "hugepages.1.count": "numa.resources.errors.mixed",
  });
});

it("groups CPUs by host node, L3 and core, and colours them by set and VM", () => {
  const grid = cpuGrid(TOPOLOGY!);
  expect(grid.map((n) => n.node)).toEqual([0, 1]);
  expect(grid[0]!.l3[0]!.cores.slice(0, 2)).toEqual([
    [0, 4],
    [1, 5],
  ]);
  const roles = cpuRoles(INFO);
  expect(roles.get(0)).toEqual({ role: "reserved" });
  expect(roles.get(3)).toEqual({ role: "shared" });
  expect(roles.get(8)).toEqual({ role: "used", vm: "db" });
  expect(roles.get(10)).toEqual({ role: "free" });
});

it("lists the pinning of each vCPU slot from the record", () => {
  expect(pinningRows(DB.status.hardware!)).toEqual([
    { slot: 0, guestNode: 0, hostNode: 1, pcpu: 8 },
    { slot: 1, guestNode: 0, hostNode: 1, pcpu: 9 },
  ]);
});

it("treats a pending NUMA change as a power cycle, and keeps vm.dedicated out of operator", () => {
  const pending = {
    ...DB,
    status: {
      ...DB.status,
      hardware: {
        ...DB.status.hardware!,
        pending: [
          {
            field: "numa",
            running: "1 node",
            wanted: "2 nodes",
            reason: "restart" as const,
          },
        ],
      },
    },
  };
  expect(cpuPending(pending)?.field).toBe("numa");
  // 리뷰 1 웹 M1: 보류 이름과 띠 문구
  expect(pendingFieldLabel("numa", t)).toBe("CPU placement and NUMA");
  expect(t("cpu.pending.required")).toMatch(/the CPU or its placement changes/);
  expect(PRIVILEGES).toContain("vm.dedicated");
  expect(builtinPrivileges("operator")).not.toContain("vm.dedicated");
});

it("shows the dedicated vCPU quota bar only when used or limited", () => {
  const view = {
    folder: "f",
    path: "/a",
    binding: {},
    limits: [],
    usage: { vcpus: 2, memory_mib: 1024, disk_bytes: 0, vms: 1 },
  };
  expect(usageBars(view).map((b) => b.dim)).toEqual(["vcpus", "memory_mib", "disk_bytes", "vms"]);
  expect(
    usageBars({ ...view, usage: { ...view.usage, dedicated_vcpus: 3 } }).map((b) => b.dim),
  ).toContain("dedicated_vcpus");
});

// ---- 화면

const X86: Node = { ...NODE, status: { ...NODE.status, arch: "x86_64" } };

it("saves CPU placement and NUMA from the VM form and shows where it fits", async () => {
  mockLists({ node: [X86] });
  const bodies: unknown[] = [];
  server.use(
    http.get(apiUrl("/topology/usage"), () =>
      HttpResponse.json({
        nodes: [
          {
            node: "node-a",
            pinning: true,
            dedicated_total: 8,
            dedicated_used: 0,
            hugepages: [{ size: "2M", total_mib: 8192, used_mib: 0 }],
          },
          { node: "node-b", pinning: false, dedicated_total: 0, dedicated_used: 0, hugepages: [] },
        ],
      }),
    ),
    http.post(apiUrl("/vms"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(vm("db", "stopped"), { status: 201 });
    }),
  );
  // 만들기 화면(계획 77-5)의 고급 설정 서랍
  renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "db");
  await user.click(screen.getByRole("button", { name: "Advanced settings" }));
  await user.click(await screen.findByText("CPU placement and NUMA"));
  // 소켓이 하나면 노드 수는 1뿐이고 그렇다고 말한다.
  expect(screen.getByText(/With one socket the guest has one NUMA node/)).toBeInTheDocument();
  // vCPU 2개를 나눌 수 있는 소켓 수만(리뷰 1 웹 I1)
  expect(
    within(screen.getByLabelText("Sockets"))
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["1", "2"]);
  await user.selectOptions(screen.getByLabelText("Sockets"), "2");
  // vCPU 수는 그대로이고 코어 칸이 소켓당 코어가 된다.
  expect(screen.getByLabelText("Cores per socket")).toHaveValue(1);
  expect(screen.getByText("2 sockets × cores = 2 vCPUs")).toBeInTheDocument();
  await user.selectOptions(screen.getByLabelText("Guest NUMA nodes"), "2 NUMA nodes");
  await user.selectOptions(screen.getByLabelText("CPU policy"), "dedicated");
  await user.selectOptions(screen.getByLabelText("Emulator threads"), "isolate");
  await user.selectOptions(screen.getByLabelText("Hugepages"), "2M");
  expect(
    await screen.findByText("Room for this VM's dedicated CPUs and hugepages on: node-a"),
  ).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]).toMatchObject({
    spec: {
      cpu: { sockets: 2, cores: 1, policy: "dedicated", emulator: "isolate" },
      numa: { nodes: 2 },
      hugepages: "2M",
    },
  });
});

it("keeps dedicated CPUs and hugepages out of reach without vm.dedicated", async () => {
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.read", "vm.create", "vm.config"],
        root_contents: ["system.read", "vm.create", "vm.config"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  mockLists({ node: [X86] });
  renderPage(<BuilderPage />, {
    path: "/vms/-new",
    url: "/vms/-new?purpose=blank",
    as: { ...ADMIN, role: "operator" },
  });
  await userEvent.click(await screen.findByRole("button", { name: "Advanced settings" }));
  await userEvent.click(await screen.findByText("CPU placement and NUMA"));
  await waitFor(() => expect(screen.getByRole("option", { name: "Dedicated" })).toBeDisabled());
  expect(screen.getByRole("option", { name: "2 MiB" })).toBeDisabled();
  expect(screen.getAllByText(/need the vm.dedicated privilege/)).toHaveLength(2);
});

it("shows the CPU placement and the vCPU pinning of a running VM", async () => {
  mockLists({ vm: [DB], node: [NODE] });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/db?tab=hardware" });
  const section = await screen.findByRole("region", { name: "CPU placement" });
  expect(within(section).getByText("automatic NUMA, Dedicated, hugepages 2M")).toBeInTheDocument();
  expect(
    within(section).getByText("1 node (2 vCPU slots, 2048 MiB), Dedicated, hugepages 2M, Strict"),
  ).toBeInTheDocument();
  await userEvent.click(within(section).getByText("vCPU pinning"));
  const rows = within(within(section).getByRole("table", { name: "vCPU pinning" })).getAllByRole(
    "row",
  );
  expect(rows.map((r) => r.textContent)).toEqual([
    "vCPU slotGuest nodeHost nodeHost CPU",
    "0018",
    "1019",
  ]);
});

it("shows the node topology and saves host resources through a forced 409", async () => {
  const puts: { force: string | null; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/nodes/:key/topology"), () => HttpResponse.json(INFO)),
    http.put(apiUrl("/nodes/:key"), async ({ request }) => {
      const force = new URL(request.url).searchParams.get("force");
      puts.push({ force, body: await request.json() });
      if (!force) {
        return HttpResponse.json(
          {
            code: "host_cpus_in_use",
            message:
              'running VMs are pinned to CPUs outside the new dedicated CPUs of node "node-a": db (8-9)',
            details: { vms: ["db"] },
          },
          { status: 409 },
        );
      }
      return HttpResponse.json(NODE, {
        headers: { "orbivisor-warning": "db is pinned outside the dedicated CPUs" },
      });
    }),
  );
  const node = { ...NODE, spec: { ...NODE.spec, host_resources: INFO.host_resources } };
  mockLists({ node: [node] });
  renderPage(<NodeTopologySection node={node} />);
  const section = await screen.findByRole("region", { name: "NUMA topology" });
  expect(
    await within(section).findByText("2 sockets · 2 NUMA nodes · 16 CPUs · 2 threads per core", {
      exact: false,
    }),
  ).toBeInTheDocument();
  expect(
    within(section).getByText(/host processes may run on the dedicated CPUs/),
  ).toBeInTheDocument();
  expect(within(section).getByText(/does not run on the reserved CPUs/)).toBeInTheDocument();
  expect(
    within(section).getByRole("img", { name: "CPU 8: Dedicated, in use by db" }),
  ).toBeInTheDocument();
  // 호스트 노드 표: 크기마다 hugepages 막대, 지금 빈 것은 덧붙임 글, 메모리는 지금 쓰는 몫
  expect(within(section).getByRole("meter", { name: "Node 1 Hugepages 2M" })).toHaveAttribute(
    "aria-valuetext",
    "2M 25 %, 128 of 512 used",
  );
  expect(within(section).getByText(/2M \(384 free, 0 other\)$/)).toBeInTheDocument();
  expect(within(section).getByRole("meter", { name: "Node 1 Memory Used" })).toBeInTheDocument();
  expect(within(section).getByRole("table", { name: "Distances" })).toHaveTextContent("21");

  const user = userEvent.setup();
  await user.click(within(section).getByRole("button", { name: "Host resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Host resources of node-a" });
  expect(within(dialog).getByLabelText("Dedicated CPUs")).toHaveValue("8-15");
  // 격자를 누르면 전용에서 뺀다.
  await user.click(within(dialog).getByRole("button", { name: "CPU 8: Dedicated, in use by db" }));
  await user.click(within(dialog).getByRole("button", { name: "CPU 9: Dedicated, in use by db" }));
  expect(within(dialog).getByLabelText("Dedicated CPUs")).toHaveValue("10-15");
  await user.click(within(dialog).getByRole("button", { name: "Add reservation" }));
  await user.type(within(dialog).getByLabelText("Pages"), "1024");
  await user.selectOptions(within(dialog).getByLabelText("Host node"), "1");
  // 계획 147: 호스트 예약 메모리 — 비우면 자동(16 GiB 노드는 1843 MiB)
  const memory = within(dialog).getByLabelText("Host memory reserve (MiB)");
  expect(memory).toHaveValue("");
  expect(within(dialog).getByText(/Empty means automatic \(1843 MiB\)/)).toBeInTheDocument();
  await user.type(memory, "2048");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText("db")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Save anyway" }));
  await waitFor(() => expect(puts).toHaveLength(2));
  expect(puts.map((p) => p.force)).toEqual([null, "true"]);
  expect(puts[1]!.body).toMatchObject({
    spec: {
      host_resources: {
        reserved_cpus: "0",
        dedicated_cpus: "10-15",
        hugepages: [{ size: "2M", count: 1024, host_node: 1 }],
        reserved_memory_mib: 2048,
      },
    },
  });
  expect(await screen.findByText("db is pinned outside the dedicated CPUs")).toBeInTheDocument();
});

/** 계획 147: 자동 호스트 예약은 서버와 같은 셈이고, 대화상자 값은 MiB 숫자나 빈 칸(자동)이다. */
it("computes the automatic host reserve and checks the reserve field", () => {
  expect([0, 2048, 4096, 8192, 16384, 65536, 143360, 1048576].map(autoHostReserveMib)).toEqual([
    0, 512, 1024, 1433, 1843, 4300, 8192, 8192,
  ]);
  const online = parseCpuList("0-7")!;
  const empty = { reserved: "", dedicated: "", hugepages: [] };
  expect(resourcesTo({ ...empty, reservedMemory: " 0 " }, online)).toEqual({
    errors: {},
    value: { reserved_memory_mib: 0 },
  });
  for (const bad of ["-1", "2G", "1.5", "9999999999"]) {
    expect(resourcesTo({ ...empty, reservedMemory: bad }, online).errors).toEqual({
      reservedMemory: "numa.resources.errors.memory",
    });
  }
  expect(resourcesFrom({ reserved_memory_mib: 4096 }).reservedMemory).toBe("4096");
  expect(resourcesFrom(undefined).reservedMemory).toBe("");
});

/** 계획 147: 예약 CPU가 없는 노드(CPU 4개 이상)에는 하나를 권하는 경고, 예약이 있으면 없다. */
it("recommends reserving a core when no CPU is reserved", async () => {
  server.use(
    http.get(apiUrl("/nodes/:key/topology"), () =>
      HttpResponse.json({
        ...INFO,
        host_resources: undefined,
        sets: { reserved: "", dedicated: "", shared: "0-15" },
        warnings: [],
        live: undefined,
      }),
    ),
  );
  mockLists({ node: [NODE] });
  renderPage(<NodeTopologySection node={NODE} />);
  const section = await screen.findByRole("region", { name: "NUMA topology" });
  expect(await within(section).findByText(/No CPU is reserved/)).toBeInTheDocument();
  await i18n.changeLanguage("ko");
  try {
    expect(
      await within(section).findByText(/예약 CPU가 없습니다\. .*코어 하나\(형제 스레드 포함\)/),
    ).toBeInTheDocument();
  } finally {
    await i18n.changeLanguage("en");
  }
});

/** 리뷰 1 웹 C1: svc01처럼 SMT·L3·거리·hugepages가 없는 노드(서버가 빈 목록을 보내지 않음)도 그린다. */
it("shows a node without SMT, L3 or hugepages like svc01", async () => {
  server.use(
    http.get(apiUrl("/nodes/:key/topology"), () =>
      HttpResponse.json({
        node: "node-a",
        topology: SVC01_TOPOLOGY,
        host_nodes: [
          {
            id: 0,
            cpus: "0-3",
            memory_mib: 7940,
            dedicated: "",
            dedicated_used: "",
            hugepages: [],
          },
        ],
        vms: [],
        warnings: [],
      }),
    ),
  );
  mockLists({ node: [NODE] });
  renderPage(<NodeTopologySection node={NODE} />);
  const section = await screen.findByRole("region", { name: "NUMA topology" });
  expect(
    await within(section).findByText("1 sockets · 1 NUMA nodes · 4 CPUs · 1 threads per core", {
      exact: false,
    }),
  ).toBeInTheDocument();
  for (const cpu of [0, 1, 2, 3]) {
    expect(within(section).getByRole("img", { name: `CPU ${cpu}: Shared` })).toBeInTheDocument();
  }
  expect(within(section).queryByRole("table", { name: "Distances" })).not.toBeInTheDocument();
  expect(cpuGrid(SVC01_TOPOLOGY)).toEqual([{ node: 0, l3: [{ cores: [[0], [1], [2], [3]] }] }]);
  // 대화상자도 열린다.
  await userEvent.click(within(section).getByRole("button", { name: "Host resources" }));
  expect(
    await screen.findByRole("dialog", { name: "Host resources of node-a" }),
  ).toBeInTheDocument();
});

/**
 * 리뷰 1 웹 I2: 대화상자는 연 때의 판으로 쓴다(지켜보기가 노드를 갱신해도) — 그사이 바뀌었으면 412를 보인다. 모두
 * 비우면 한 번 묻고서야 `{}`를 보낸다. 리뷰 1 웹 M4: 틀린 목록은 격자를 눌러 덮지 않는다.
 */
it("writes host resources with the revision it opened with and asks before clearing", async () => {
  const puts: { ifMatch: string | null; body: unknown }[] = [];
  let stale = true;
  server.use(
    http.get(apiUrl("/nodes/:key/topology"), () => HttpResponse.json(INFO)),
    http.put(apiUrl("/nodes/:key"), async ({ request }) => {
      puts.push({ ifMatch: request.headers.get("if-match"), body: await request.json() });
      if (stale) {
        return HttpResponse.json(
          { code: "revision_mismatch", message: "revision mismatch" },
          { status: 412 },
        );
      }
      return HttpResponse.json(NODE);
    }),
  );
  const first = {
    ...NODE,
    revision: 5,
    spec: { ...NODE.spec, host_resources: INFO.host_resources },
  };
  function Live() {
    const [node, setNode] = useState<Node>(first);
    return (
      <>
        <button
          type="button"
          onClick={() =>
            setNode({
              ...first,
              revision: 6,
              spec: { ...first.spec, host_resources: { dedicated_cpus: "4-15" } },
            })
          }
        >
          bump
        </button>
        <NodeTopologySection node={node} />
      </>
    );
  }
  mockLists({ node: [first] });
  renderPage(<Live />);
  const user = userEvent.setup();
  const section = await screen.findByRole("region", { name: "NUMA topology" });
  await user.click(await within(section).findByRole("button", { name: "Host resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Host resources of node-a" });
  // 다른 곳에서 바뀐 노드가 지켜보기로 들어온다.
  fireEvent.click(screen.getByText("bump"));
  // 틀린 목록은 격자를 눌러도 그대로이고 먼저 고치라고 한다.
  await user.clear(within(dialog).getByLabelText("Dedicated CPUs"));
  await user.type(within(dialog).getByLabelText("Dedicated CPUs"), "8-");
  await user.click(within(dialog).getByRole("button", { name: /^CPU 10:/ }));
  expect(within(dialog).getByLabelText("Dedicated CPUs")).toHaveValue("8-");
  expect(
    within(dialog).getByText("Fix this CPU list before picking CPUs on the grid."),
  ).toBeInTheDocument();
  // 모두 비우면 묻는다(보내지 않음).
  await user.clear(within(dialog).getByLabelText("Dedicated CPUs"));
  await user.clear(within(dialog).getByLabelText("Reserved CPUs"));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(
    await within(dialog).findByText(/saving clears the host resource settings/),
  ).toBeInTheDocument();
  expect(puts).toHaveLength(0);
  await user.click(within(dialog).getByRole("button", { name: "Clear settings" }));
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]).toEqual({
    ifMatch: "5",
    body: { labels: {}, spec: { ...first.spec, host_resources: {} } },
  });
  expect(await within(dialog).findByText(/Someone else changed it first/)).toBeInTheDocument();
  stale = false;
});

it("says when a node has no topology", async () => {
  renderPage(<NodeTopologySection node={NODE} />);
  expect(await screen.findByText(/has not reported a NUMA topology/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Host resources" })).not.toBeInTheDocument();
});

it("lists dedicated CPUs and hugepages per node", async () => {
  server.use(
    http.get(apiUrl("/cluster"), () => HttpResponse.json({ name: "lab", node: "n1", nodes: [] })),
    http.get(apiUrl("/topology/usage"), () =>
      HttpResponse.json({
        nodes: [
          {
            node: "node-a",
            pinning: true,
            dedicated_total: 4,
            dedicated_used: 2,
            hugepages: [{ size: "2M", total_mib: 2048, used_mib: 512 }],
          },
        ],
      }),
    ),
  );
  mockLists({ node: [NODE] });
  renderPage(<NodesPage />, { path: "/nodes" });
  const row = (await screen.findByRole("link", { name: "node-a" })).closest("tr")!;
  expect(await within(row).findByText("2 of 4 used")).toBeInTheDocument();
  expect(within(row).getByText("2M: 512 MiB of 2 GiB")).toBeInTheDocument();
});

it("disables migration targets that cannot place the VM's dedicated CPUs", async () => {
  const node = (id: string, name: string): Node => ({
    ...NODE,
    id,
    name,
    status: { ...NODE.status, arch: "aarch64" },
  });
  mockLists({ vm: [DB], node: [node("n1", "node-a"), node("n2", "node-b"), node("n3", "node-c")] });
  server.use(
    http.get(apiUrl("/vms/:key/numa"), () =>
      HttpResponse.json({
        spec: { policy: "dedicated", hugepages: "2M" },
        wanted: "auto, dedicated, hugepages 2M",
        nodes: [
          {
            node: "node-b",
            fits: false,
            reason:
              'node "node-b" has 1 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one',
          },
          { node: "node-c", fits: true, plan: { host_nodes: [0], pcpus: "2-3", page: "2M" } },
        ],
      }),
    ),
  );
  const { unmount } = renderPage(<VmMigrateDialog vm={DB} onClose={() => {}} />);
  let dialog = await screen.findByRole("dialog", { name: "Migrate db" });
  const b = await within(dialog).findByRole("option", {
    name: "node-b (cannot place the VM's CPUs or memory)",
  });
  expect(b).toBeDisabled();
  // 처음에는 자동이다(서버가 들어가는 노드를 고른다).
  expect(within(dialog).getByLabelText("Target node")).toHaveValue("auto");
  unmount();
  // 팔레트가 못 들어가는 노드를 골랐으면 까닭을 보이고 보내지 않는다.
  renderPage(<VmMigrateDialog vm={DB} initialNode="n2" onClose={() => {}} />);
  dialog = await screen.findByRole("dialog", { name: "Migrate db" });
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("has 1 free dedicated CPUs");
  expect(within(dialog).getByRole("button", { name: "Migrate" })).toBeDisabled();
});

/** 리뷰 1 웹 M3: `vm.dedicated`가 없는 사용자가 전용·hugepages VM을 복제하면 미리 말하고 칸을 펼친다. */
it("warns before cloning a dedicated VM without vm.dedicated", async () => {
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.read", "vm.create", "vm.config", "vm.clone"],
        root_contents: ["system.read", "vm.create", "vm.config", "vm.clone"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  const stopped = {
    ...DB,
    spec: { ...DB.spec, power: "stopped" as const },
    status: vm("db", "stopped").status,
  };
  mockLists({ vm: [stopped], node: [NODE] });
  renderPage(<VmCloneDialog vm={stopped} onClose={() => {}} />, {
    as: { ...ADMIN, role: "operator" },
  });
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  expect(
    await within(dialog).findByText(/This VM uses dedicated CPUs or hugepages/),
  ).toBeInTheDocument();
  expect(within(dialog).getByLabelText("Hugepages")).toBeInTheDocument();
});

it("clones a VM without its hugepages", async () => {
  const stopped = {
    ...DB,
    spec: { ...DB.spec, power: "stopped" as const },
    status: vm("db", "stopped").status,
  };
  mockLists({ vm: [stopped], node: [NODE] });
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/clone"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(task("t1", "vm-clone", stopped.id), { status: 202 });
    }),
  );
  renderPage(<VmCloneDialog vm={stopped} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  const user = userEvent.setup();
  const name = await within(dialog).findByLabelText("New VM name");
  await user.clear(name);
  await user.type(name, "db2");
  // 배치·NUMA는 "자세히…"에 있다(만들기 개편 CX-9 — 빠른 카드).
  await user.click(within(dialog).getByRole("button", { name: "More options…" }));
  await user.click(within(dialog).getByText("CPU placement and NUMA"));
  await user.selectOptions(within(dialog).getByLabelText("Hugepages"), "");
  await user.click(within(dialog).getByRole("button", { name: "Clone" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(JSON.stringify(bodies[0])).toBe(
    '{"name":"db2","snapshot":null,"pool":null,"no_hugepages":true}',
  );
});

// ---- 리뷰 2 웹

/** 리뷰 2 웹 I2: 메모리 상한이 있는 VM의 노드 목록은 켤 때 나눔이다 — 메모리를 늘려도 목록을 고치지 않는다. */
it("treats the per-node memory as the boot split of a memory hotplug VM", () => {
  const list = {
    ...emptyNuma(),
    mode: "list" as const,
    list: [
      { cpus: "4", memory: "2048" },
      { cpus: "4", memory: "2048" },
    ],
  };
  const running = { sockets: 2, cores: "4", maxVcpus: "", memory: "6144", maxMemory: "8192" };
  expect(numaErrors(list, running)).toEqual({});
  expect(numaErrors(list, { ...running, maxMemory: "" })).toEqual({
    "numa.list": "numa.errors.listMemorySum",
  });
  expect(numaErrors(list, { ...running, memory: "2048" })).toEqual({
    "numa.list": "numa.errors.listMemoryOver",
  });
  expect(numaErrors(list, { ...running, memory: "4097" })).toEqual({
    "numa.list": "numa.errors.listMemoryUnit",
  });
});

/** 리뷰 2 웹 I1: 배포의 vCPU 덮어쓰기는 소켓 1이고, 메모리 덮어쓰기는 노드 목록 합과 견준다. */
it("checks the NUMA choice against the overridden vCPUs and memory", () => {
  const spec = {
    ...vm("t", "stopped").spec,
    cpu: { sockets: 2, cores: 4, model: "host" as const },
    memory_mib: 4096,
  };
  const two = { ...emptyNuma(), mode: "count" as const, count: "2" };
  expect(overrideErrors(two, spec, "", "")).toEqual({});
  expect(overrideErrors(two, spec, "8", "")).toEqual({ "numa.count": "numa.errors.count" });
  const list = {
    ...emptyNuma(),
    mode: "list" as const,
    list: [
      { cpus: "4", memory: "2048" },
      { cpus: "4", memory: "2048" },
    ],
  };
  expect(overrideErrors(list, spec, "", "8192")).toEqual({
    "numa.list": "numa.errors.listMemorySum",
  });
  expect(
    overrideErrors({ ...emptyNuma(), policy: "dedicated", threadPolicy: "require" }, spec, "3", ""),
  ).toEqual({ "numa.threads": "numa.errors.requireOdd" });
});

/** 리뷰 2 웹 M1: 서버는 한 크기로만 놓고, 메모리 핫플러그 VM의 `any`는 2M이다. */
it("guesses room for any hugepages in one page size, and 2M with memory hotplug", () => {
  const usage = [
    {
      node: "split",
      pinning: true,
      dedicated_total: 0,
      dedicated_used: 0,
      hugepages: [
        { size: "2M" as const, total_mib: 2048, used_mib: 0 },
        { size: "1G" as const, total_mib: 2048, used_mib: 0 },
      ],
    },
    {
      node: "big1g",
      pinning: true,
      dedicated_total: 0,
      dedicated_used: 0,
      hugepages: [{ size: "1G" as const, total_mib: 8192, used_mib: 0 }],
    },
  ];
  const any = { ...vm("x", "stopped").spec, memory_mib: 4096, hugepages: "any" as const };
  expect(roomOn(usage, any)).toEqual(["big1g"]);
  expect(roomOn(usage, { ...any, max_memory_mib: 8192 })).toEqual([]);
});

/** 리뷰 2 웹 P1·M1·I2: 소켓 목록은 vCPU 상한도 나누고, 핫플러그 VM에 `any`·노드 목록의 도움말을 보인다. */
it("offers sockets that divide the maximum vCPUs and explains hotplug memory", async () => {
  const spec = {
    ...vm("x", "stopped").spec,
    cpu: { sockets: 1, cores: 6, max_vcpus: 8, model: "host" as const },
    memory_mib: 4096,
    max_memory_mib: 8192,
    hugepages: "any" as const,
  };
  renderPage(
    <NumaSection
      sockets={1}
      cores="6"
      maxVcpus="8"
      value={{
        ...emptyNuma(),
        hugepages: "any",
        mode: "list",
        list: [{ cpus: "8", memory: "4096" }],
      }}
      onChange={() => {}}
      onSockets={() => {}}
      errors={{}}
      canDedicate
      spec={spec}
      running={false}
    />,
  );
  const sockets = await screen.findByLabelText("Sockets");
  // 6 vCPU를 나누는 1·2·3·6 가운데 상한 8도 나누는 것만
  expect(
    within(sockets)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["1", "2"]);
  expect(
    screen.getByText(/memory can grow while running, Any uses 2 MiB pages/),
  ).toBeInTheDocument();
  expect(screen.getByText(/added memory is spread evenly/)).toBeInTheDocument();
});

/** 리뷰 2 웹 I1: 복제·배포·가져오기의 NUMA 칸은 받은 오류를 보이며 펼친다. */
it("opens the NUMA choice and shows errors from the overridden values", async () => {
  renderPage(
    <NumaChoice
      id="x"
      sockets={1}
      value={{
        ...emptyNuma(),
        mode: "list",
        list: [{ cpus: "4", memory: "2048" }],
      }}
      onChange={() => {}}
      errors={{ "numa.list": "numa.errors.listMemorySum" }}
    />,
  );
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "The node memory must add up to the VM's memory.",
  );
  expect(screen.getByLabelText("Guest NUMA nodes")).toBeInTheDocument();
});

/** 리뷰 2 웹 M3: 폴더 사용자(루트 `cluster.read` 없음)에게는 호스트 노드·pCPU를 보이지 않는다. */
it("hides host CPUs of the placement from folder-only users", async () => {
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<VmPlacement vm={DB} />, { as: { ...ADMIN, role: "operator" } });
  const section = await screen.findByRole("region", { name: "CPU placement" });
  await waitFor(() => expect(within(section).queryByText("Host NUMA nodes")).toBeNull());
  expect(within(section).getByText("Running layout")).toBeInTheDocument();
  expect(within(section).queryByText("Emulator CPUs")).toBeNull();
  expect(within(section).queryByText("vCPU pinning")).toBeNull();
});

/** 리뷰 2 웹 M2·M4: VM별 배치 표, 격자는 Tab 한 번(화살표로 움직임), 목록을 고치면 "먼저 고치세요"가 사라진다. */
it("lists the VMs on a node, roves the CPU grid and clears a fixed list error", async () => {
  server.use(http.get(apiUrl("/nodes/:key/topology"), () => HttpResponse.json(INFO)));
  const node = { ...NODE, spec: { ...NODE.spec, host_resources: INFO.host_resources } };
  mockLists({ node: [node] });
  renderPage(<NodeTopologySection node={node} />);
  const section = await screen.findByRole("region", { name: "NUMA topology" });
  const table = await within(section).findByRole("table", { name: "VMs on this node" });
  expect(
    within(table)
      .getAllByRole("row")
      .map((r) => r.textContent),
  ).toEqual([
    "VMHost NUMA nodesvCPU host CPUsHeld sibling threadsEmulator CPUsHugepages",
    "db18-9——128 × 2M",
  ]);

  const user = userEvent.setup();
  await user.click(within(section).getByRole("button", { name: "Host resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Host resources of node-a" });
  const cpus = within(dialog).getAllByRole("button", { name: /^CPU \d+:/ });
  expect(cpus).toHaveLength(16);
  expect(cpus.filter((b) => b.tabIndex === 0)).toHaveLength(1);
  cpus[0]!.focus();
  await user.keyboard("{ArrowRight}");
  expect(document.activeElement).toBe(cpus[1]);
  expect(cpus[1]!.tabIndex).toBe(0);
  expect(cpus[0]!.tabIndex).toBe(-1);
  await user.keyboard("{End}");
  expect(document.activeElement).toBe(cpus[15]);

  const field = within(dialog).getByLabelText("Dedicated CPUs");
  await user.clear(field);
  await user.type(field, "8-");
  await user.click(cpus[3]!);
  const fixFirst = "Fix this CPU list before picking CPUs on the grid.";
  expect(within(dialog).getByText(fixFirst)).toBeInTheDocument();
  await user.type(field, "15");
  expect(within(dialog).queryByText(fixFirst)).toBeNull();
});
