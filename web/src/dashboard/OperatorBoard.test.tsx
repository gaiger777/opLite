import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { delay, http, HttpResponse } from "msw";

import type { MapSelection } from "@/dashboard/selection";
import type { NodeTopologyInfo } from "@/numa/numa";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import type { Task } from "@/api/types";
import { NODE, task, vm, volume } from "@/test/fixtures";
import { PHYSICAL_KEY } from "@/physical/api";
import { CAPACITY, LAN, PHYSICAL } from "@/test/physical";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

// 접힌 "위젯 더 보기"(77-6)는 따로 본다. 다른 시험은 연 채로 표를 본다.
beforeEach(() => localStorage.setItem(`opl.${ADMIN.user}.home.more`, "1"));
afterEach(() => localStorage.removeItem(`opl.${ADMIN.user}.home.more`));

// 지도(5단계 `clusterMap/InfraMap`)는 가짜: 받은 초점을 글로 보이고, 단추로 고른다.
vi.mock("@/dashboard/HomeMap", () => ({
  HomeMap: ({
    onSelect,
    focus,
    selected,
  }: {
    onSelect(s: MapSelection | null): void;
    focus?: string;
    selected?: MapSelection;
  }) => (
    <div>
      <p>map focus: {focus ?? "none"}</p>
      <p>map selected: {selected ? selected.kind : "none"}</p>
      <button
        type="button"
        onClick={() => onSelect({ kind: "vm", id: "019a0f3c-0000-7000-8000-0000000000db" })}
      >
        map vm db
      </button>
      <button type="button" onClick={() => onSelect({ kind: "rail", id: "vmbr0" })}>
        map rail lan
      </button>
      <button
        type="button"
        onClick={() => onSelect({ kind: "vm", id: "019a0f3c-0000-7000-8000-00000000dead" })}
      >
        map vm gone
      </button>
    </div>
  ),
}));

const VIEWER = { ...ADMIN, role: "viewer" as const };

const TOPO: NodeTopologyInfo = {
  node: "node-a",
  host_nodes: [],
  vms: [
    { vm: "db", host_nodes: [1], vcpus: [8, 9], siblings: "", emulator: "", page: "2M", pages: 64 },
  ],
  sets: { reserved: "0", dedicated: "8-15", shared: "1-7" },
  warnings: [],
};

// 링크 경보를 아는 노드(옛 판 노드가 없으면 "링크 경보 켜기"가 열린다)
const LINKED = { ...NODE, status: { ...NODE.status, features: ["link-alerts"] } };
const NODE_B = { ...LINKED, id: "n2", name: "node-b" };
const DB = vm("db", "running", {
  spec: {
    ...vm("db", "running").spec,
    disks: [{ volume: "db-root", bus: "virtio-blk" }],
    nics: [{ network: "tenant", model: "virtio" }],
  },
});
const WEB = vm("web", "running", {
  spec: { ...vm("web", "running").spec, nics: [{ network: "lan", model: "virtio" }] },
});

function dashboard({ rules = [] as unknown[], tasks = [] as Task[] } = {}) {
  const volumes = [volume("db-root", "fast")];
  mockLists({ node: [LINKED, NODE_B], vm: [DB, WEB], task: tasks });
  server.use(
    // VM 판은 디스크의 볼륨만 하나씩 묻는다(목록 전체를 지켜보지 않음).
    http.get(apiUrl("/volumes/:key"), ({ params }) => {
      const v = volumes.find((x) => x.name === params.key);
      return v
        ? HttpResponse.json(v)
        : HttpResponse.json({ code: "not_found", message: "no" }, { status: 404 });
    }),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(CAPACITY)),
    http.get(apiUrl("/topology/physical"), () => HttpResponse.json(PHYSICAL)),
    http.get(apiUrl("/nodes/:key/topology"), ({ params }) =>
      HttpResponse.json(
        params.key === "node-a"
          ? TOPO
          : { node: params.key, host_nodes: [], vms: [], warnings: [] },
      ),
    ),
    http.get(apiUrl("/nodes/:key/metrics"), ({ params }) =>
      HttpResponse.json({
        node: params.key,
        samples: [
          { t: 1, cpu: 10 },
          {
            t: 2,
            cpu: 12,
            interfaces: [{ name: "eno2", rx_bps: 2048, tx_bps: 1024, rx_errors: 3, tx_errors: 0 }],
          },
        ],
      }),
    ),
    http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items: rules })),
    // 노드 판의 CPU·메모리 사용 기록(지난 1시간)
    http.get(apiUrl("/nodes/:key/metrics/history"), () =>
      HttpResponse.json({
        tier: "raw5s",
        start: 0,
        step_ms: 5000,
        columns: {
          cpu: { avg: [10, 30] },
          mem_used: { avg: [1024, 2048] },
          mem_total: { avg: [4096, 4096] },
        },
      }),
    ),
  );
}

/** 지도 머리의 "클러스터 정보"로 팝업을 연다. */
async function openCluster(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Cluster info" }));
  return screen.findByRole("dialog", { name: "Details" });
}

const regionNames = () =>
  screen.getAllByRole("region").map((r) => {
    const id = r.getAttribute("aria-labelledby");
    return r.getAttribute("aria-label") ?? (id ? document.getElementById(id)?.textContent : "");
  });

it("lays out the map, the details panel and the allocation table on a wide screen", async () => {
  dashboard();
  const { container } = renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  const names = regionNames();
  // 지도 → 표 → (그 뒤) 지금 위젯
  expect(names.indexOf("Infrastructure map")).toBeLessThan(
    names.indexOf("Allocation and use by node"),
  );
  expect(names.indexOf("Allocation and use by node")).toBeLessThan(names.indexOf("Active alerts"));
  // 지난 홈의 용량·노드 부하 위젯은 표가 대신한다.
  expect(screen.queryByRole("region", { name: "Capacity" })).not.toBeInTheDocument();
  expect(screen.queryByRole("table", { name: "Node load" })).not.toBeInTheDocument();

  // 자세히 판은 지도 옆 칸이 아니라 팝업이다 — 고른 것이 없으면 닫혀 있다.
  expect(screen.queryByRole("complementary", { name: "Details" })).not.toBeInTheDocument();
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

  // 행: 막대(넘침 꼬리), 오버커밋, 문제
  const a = within(table).getByRole("row", { name: /node-a/ });
  // 할당과 사용은 겹치지 않는 두 줄 막대: 줄마다 이름·백분율. 공유 vCPU ×2는 넘쳐도 정상(×4까지) — 빗금과 "×2.0 overcommitted"
  const cpu = within(a).getByRole("meter", { name: "CPU of node-a Allocated" });
  expect(cpu).toHaveAttribute(
    "aria-valuetext",
    "Allocated 200 %, 14 shared vCPU / 7 threads, ×2.0 overcommitted",
  );
  expect(cpu).toHaveAttribute("data-level", "ok");
  expect(cpu.querySelector("[data-part=over]")).not.toBeNull();
  expect(within(cpu).getByText("×2.0 overcommitted")).toBeInTheDocument();
  // 사용률은 노드 전체(분모가 달라 따로 줄)
  expect(within(a).getByRole("meter", { name: "CPU of node-a Used" })).toHaveAttribute(
    "aria-valuetext",
    "Used 40 %, of the whole node",
  );
  // 절대값 글은 아래 한 줄(줄이면 title로 다 보인다), 전용은 덧붙임
  expect(within(a).getByText(/^Allocated 14 shared vCPU/)).toHaveAttribute(
    "title",
    "Allocated 14 shared vCPU / 7 threads · Used of the whole node · dedicated 2 / 8",
  );
  expect(
    within(a)
      .getByRole("meter", { name: "Memory of node-a Allocated" })
      .querySelector("[data-part=over]"),
  ).toBeNull();
  // 프로비전이 전체를 넘으면 위험(색·글), 사용 95 %도 위험
  const provisioned = within(a).getByRole("meter", { name: "Storage of node-a Provisioned" });
  expect(provisioned).toHaveAttribute(
    "aria-valuetext",
    "Provisioned 150 %, 150 GiB / 100 GiB, ×1.5 overcommitted, Critical",
  );
  expect(provisioned).toHaveAttribute("data-level", "danger");
  expect(within(a).getByRole("meter", { name: "Storage of node-a Used" })).toHaveAttribute(
    "aria-valuetext",
    "Used 95 %, 95 GiB / 100 GiB, Critical",
  );
  // 공유 vCPU ×2는 문제가 아니다(×4 넘음부터) — 문제 칸(마지막 칸)에 오버커밋이 없다.
  const problems = within(a).getAllByRole("cell").at(-1)!;
  expect(problems).not.toHaveTextContent("overcommitted");
  expect(problems).toHaveTextContent("over 90 %");
  await waitFor(() => expect(a).toHaveTextContent("1 link fault"));
  expect(within(table).getByRole("row", { name: /node-b/ })).toHaveTextContent("1 pool not ready");
  expect(
    screen.getByText(
      /^Shared pools: ceph used 100 GiB \/ 1000 GiB, provisioned 300 GiB \(2\/3 nodes\)/,
    ),
  ).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("opens cluster info in a popup with allocation, use charts and storage (home popup)", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const button = await screen.findByRole("button", { name: "Cluster info" });
  await user.click(button);
  const panel = await screen.findByRole("dialog", { name: "Details" });
  // 초점이 팝업 안으로 옮긴다.
  expect(panel).toContainElement(document.activeElement as HTMLElement);
  expect(within(panel).getByRole("heading", { name: "Cluster" })).toBeInTheDocument();
  // CPU·메모리: 첫 줄 할당(쉬운 말), 그 아래 사용 기록 차트
  // CPU·메모리: 할당·사용을 줄마다 큰 백분율로
  expect(within(panel).getByRole("meter", { name: "CPU Allocated" })).toHaveAttribute(
    "aria-valuetext",
    expect.stringMatching(/^Allocated \d+ %, \d+ shared vCPU \/ \d+ threads/),
  );
  expect(within(panel).getByRole("meter", { name: "Memory Allocated" })).toHaveAttribute(
    "aria-valuetext",
    "Allocated 63 %, 60 GiB / 96 GiB",
  );
  expect(within(panel).getByRole("meter", { name: "Memory Used" })).toHaveAttribute(
    "aria-valuetext",
    "Used 38 %, 36 GiB / 96 GiB",
  );
  expect(within(panel).getByRole("region", { name: "CPU use" })).toBeInTheDocument();
  expect(within(panel).getByRole("region", { name: "Memory use" })).toBeInTheDocument();
  expect(within(panel).getByRole("radiogroup", { name: "Time range" })).toBeInTheDocument();
  // 스토리지도 프로비전·사용 두 줄. 막대 옆에 이름이 있어 범례가 따로 없다.
  expect(within(panel).getByRole("meter", { name: "Storage Provisioned" })).toBeInTheDocument();
  expect(within(panel).getByRole("meter", { name: "Storage Used" })).toBeInTheDocument();
  expect(within(panel).queryByRole("list", { name: "How to read the bars" })).toBeNull();
  expect(await within(panel).findByRole("button", { name: "bond0 on node-a" })).toBeInTheDocument();
  await expectNoAxeViolations(panel);
  // Esc로 닫으면 초점이 단추로 돌아온다.
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await waitFor(() => expect(button).toHaveFocus());
});

it("closes the popup and clears the pick together", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await user.click(await screen.findByRole("button", { name: "map vm db" }));
  const panel = await screen.findByRole("dialog", { name: "Details" });
  expect(within(panel).getByRole("heading", { name: "db" })).toBeInTheDocument();
  expect(screen.getByText("map selected: vm")).toBeInTheDocument();
  await user.click(within(panel).getAllByRole("button", { name: "Close" }).at(-1)!);
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(screen.getByText("map selected: none")).toBeInTheDocument();
});

it("says the physical state is unknown instead of 'no faults' when it cannot be read", async () => {
  dashboard();
  let fail = true;
  server.use(
    http.get(apiUrl("/topology/physical"), () =>
      fail
        ? HttpResponse.json({ code: "internal", message: "leader changed" }, { status: 500 })
        : HttpResponse.json(PHYSICAL),
    ),
  );
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  let panel = await openCluster(user);
  expect(
    await within(panel).findByText(/Physical link state unknown/, undefined, { timeout: 5000 }),
  ).toBeInTheDocument();
  expect(within(panel).queryByText("No link or bond faults.")).not.toBeInTheDocument();
  const table = screen.getByRole("table", { name: "Allocation and use by node", hidden: true });
  expect(within(table).getByRole("row", { name: /node-c/, hidden: true })).toHaveTextContent(
    "link state unknown",
  );
  // 배지는 "?"이고 누르면 다시 묻는다.
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  fail = false;
  await user.click(screen.getByRole("button", { name: /Physical state unknown/ }));
  panel = await openCluster(user);
  expect(await within(panel).findByRole("button", { name: "bond0 on node-a" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  expect(screen.getByRole("button", { name: "1 physical fault" })).toBeInTheDocument();
});

it("says the answer is stale instead of 'no faults' when a refresh fails", async () => {
  dashboard();
  let fail = false;
  server.use(
    http.get(apiUrl("/topology/physical"), () =>
      fail
        ? HttpResponse.json({ code: "internal", message: "leader changed" }, { status: 500 })
        : HttpResponse.json({
            ...PHYSICAL,
            nodes: PHYSICAL.nodes.map((n) => ({ ...n, impact: [] })),
          }),
    ),
  );
  const user = userEvent.setup();
  const { queryClient } = renderPage(<DashboardPage />);
  const panel = await openCluster(user);
  expect(await within(panel).findByText("No link or bond faults.")).toBeInTheDocument();
  fail = true;
  await queryClient.refetchQueries({ queryKey: PHYSICAL_KEY });
  await waitFor(
    () => expect(within(panel).queryByText("No link or bond faults.")).not.toBeInTheDocument(),
    { timeout: 5000 },
  );
  expect(
    within(panel).getByText("Could not refresh — showing the last answer."),
  ).toBeInTheDocument();
  // 배지 줄에도(판을 보지 않아도 알게)
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(
    screen
      .getAllByRole("status")
      .some((el) => el.textContent === "Could not refresh — showing the last answer."),
  ).toBe(true);
});

it("says the links are being checked before the first physical answer", async () => {
  dashboard();
  server.use(
    http.get(apiUrl("/topology/physical"), async () => {
      await delay("infinite");
      return HttpResponse.json(PHYSICAL);
    }),
  );
  renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  const a = within(table).getByRole("row", { name: /node-a/ });
  expect(a).toHaveTextContent("checking links");
  expect(a).not.toHaveTextContent("OK");
});

it("folds bond member faults, shows missing ports and forgets them", async () => {
  dashboard();
  const forgot: unknown[] = [];
  const node = PHYSICAL.nodes[0]!;
  const physical = {
    ...PHYSICAL,
    nodes: [
      {
        ...node,
        ports: [
          ...node.ports,
          { name: "eno9", kind: "ethernet", state: "missing", role: "uplink", health: "down" },
        ],
        impact: [
          ...(node.impact ?? []),
          {
            port: "eno9",
            severity: "down",
            missing: true,
            bridges: [],
            networks: [],
            vms: 0,
            vm_ids: [],
          },
        ],
      },
      ...PHYSICAL.nodes.slice(1),
    ],
  };
  server.use(
    http.get(apiUrl("/topology/physical"), () => HttpResponse.json(physical)),
    http.post(apiUrl("/nodes/:key/forget-ports"), async ({ params, request }) => {
      forgot.push([params.key, await request.json()]);
      return HttpResponse.json(NODE);
    }),
  );
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const panel = await openCluster(user);
  const bond = (await within(panel).findByRole("button", { name: "bond0 on node-a" })).closest(
    "li",
  )!;
  expect(bond).toHaveTextContent("eno1 down");
  const gone = within(panel).getByRole("button", { name: "eno9 on node-a" }).closest("li")!;
  expect(gone).toHaveTextContent("missing");
  await user.click(within(gone).getByRole("button", { name: "Forget" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Forget eno9 on node-a?" });
  await user.click(within(dialog).getByRole("button", { name: "Forget" }));
  await waitFor(() => expect(forgot).toEqual([["node-a", { ports: ["eno9"] }]]));
});

it("sorts the table and filters it to the nodes with problems", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  const order = () =>
    within(table)
      .getAllByRole("row")
      .slice(1)
      .map((r) => within(r).getAllByRole("button")[0]!.textContent);
  expect(order()).toEqual(["node-a", "node-b", "node-c"]);
  const memory = within(table).getByRole("columnheader", { name: "Memory" });
  await user.click(within(memory).getByRole("button"));
  // 수치 열은 큰 것부터
  expect(memory).toHaveAttribute("aria-sort", "descending");
  expect(order()).toEqual(["node-b", "node-a", "node-c"]);
  await user.click(within(memory).getByRole("button"));
  expect(order()).toEqual(["node-c", "node-a", "node-b"]);
  await user.click(screen.getByRole("checkbox", { name: "Problems only" }));
  expect(order()).toEqual(["node-a", "node-b"]);
});

it("opens a node in four sections with the thread grid and the network chain", async () => {
  dashboard();
  const user = userEvent.setup();
  const { container } = renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  await user.click(within(table).getByRole("button", { name: "node-a" }));
  const panel = await screen.findByRole("dialog", { name: "Details" });
  expect(within(panel).getByRole("heading", { name: "Node node-a" })).toBeInTheDocument();
  expect(within(table).getByRole("row", { name: /node-a/, hidden: true })).toHaveAttribute(
    "aria-current",
    "true",
  );
  for (const name of ["CPU", "Memory", "Storage", "Network"]) {
    expect(within(panel).getByRole("group", { name })).toBeInTheDocument();
  }
  // CPU·메모리 칸에 그 노드의 사용 기록(지난 1시간)
  expect(
    within(within(panel).getByRole("group", { name: "CPU" })).getByRole("region", {
      name: "CPU use",
    }),
  ).toBeInTheDocument();
  expect(
    await within(within(panel).getByRole("group", { name: "Memory" })).findByRole("table", {
      name: "Memory use summary",
    }),
  ).toHaveTextContent("4 GiB");

  // CPU: NUMA 둘, 예약 0, 전용 8-15 가운데 db가 8·9에 고정
  const cpu = within(panel).getByRole("group", { name: "CPU" });
  const grid = await within(cpu).findByRole("img", {
    name: /^16 threads: 1 reserved, 8 dedicated/,
  });
  expect(within(cpu).getByText("NUMA node 0")).toBeInTheDocument();
  expect(within(cpu).getByText("NUMA node 1")).toBeInTheDocument();
  const cell = (n: number) => grid.querySelector(`[data-cpu="${n}"]`)!;
  expect(cell(0)).toHaveAttribute("data-kind", "reserved");
  await waitFor(() => expect(cell(8)).toHaveAttribute("title", "CPU 8 — dedicated (db)"));
  expect(cell(1)).toHaveAttribute("data-kind", "shared");
  expect(
    within(cpu).getByText("14 shared vCPUs on 7 threads — overcommit ×2.0"),
  ).toBeInTheDocument();
  // VM에 올리면 그 VM의 칸: 고정이면 그 스레드, 공유면 공유 칸 전체
  await user.hover(within(cpu).getByRole("button", { name: "db" }));
  expect(grid.querySelectorAll("[data-lit]")).toHaveLength(2);
  expect(cell(8)).toHaveAttribute("data-lit");
  await user.hover(within(cpu).getByRole("button", { name: "web" }));
  expect([...grid.querySelectorAll("[data-lit]")].map((c) => c.getAttribute("data-kind"))).toEqual(
    Array(7).fill("shared"),
  );

  // 메모리: NUMA별 묶임과 hugepages
  const memory = within(panel).getByRole("group", { name: "Memory" });
  // NUMA 노드마다 작은 막대 묶음(묶인 메모리, 전용 CPU)
  expect(within(memory).getByRole("meter", { name: "NUMA node 1 Bound" })).toBeInTheDocument();
  expect(
    within(memory).getByText(/^Hugepages \(size used\/total\): 2M 128\/1024/),
  ).toBeInTheDocument();

  // 스토리지: 씬 비율, 공유 풀
  const storage = within(panel).getByRole("group", { name: "Storage" });
  expect(within(storage).getByRole("meter", { name: "Pool fast Provisioned" })).toHaveAttribute(
    "aria-valuetext",
    "Provisioned 150 %, 150 GiB / 100 GiB, ×1.5 overcommitted, Critical",
  );
  expect(within(storage).getByText(/thin ×1\.50$/)).toBeInTheDocument();
  expect(within(storage).getByText("2/3 nodes")).toBeInTheDocument();

  // 네트워크: 장애 포트 eno1에서 본딩·VLAN·브리지·네트워크까지 저하(빗금)
  const network = within(panel).getByRole("group", { name: "Network" });
  const chain = within(network).getByRole("img", { name: /^Network chain with faults:/ });
  expect(chain.getAttribute("aria-label")).toContain("eno1 (degraded)");
  expect(chain.getAttribute("aria-label")).toContain("lan (degraded)");
  const box = (id: string) => chain.querySelector(`[data-item="${id}"]`)!;
  expect(box("i:eno1")).toHaveAttribute("data-fault", "degraded");
  expect(box("i:eno1")).toHaveTextContent("× eno1");
  expect(box("i:eno2")).not.toHaveAttribute("data-fault");
  expect(box(`n:${LAN}`)).toHaveTextContent("1 VM");
  // 포트 표: LLDP·속도·실시간 표본
  const ports = within(network).getByRole("table", { name: "Ports" });
  expect(within(ports).getByRole("row", { name: /^eno1/ })).toHaveTextContent("tor-1 / Gi1/0/1");
  expect(within(ports).getByRole("row", { name: /^eno1/ })).toHaveTextContent("no carrier");
  expect(
    await within(ports).findByText(
      (_, el) => el?.textContent === "↓ 2 KiB/s ↑ 1 KiB/s3 errors/drops",
    ),
  ).toBeInTheDocument();
  expect(within(network).getByText("1 unused port not shown.")).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("falls back to one thread group without NUMA", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  await user.click(within(table).getByRole("button", { name: "node-b" }));
  const cpu = within(await screen.findByRole("dialog", { name: "Details" })).getByRole("group", {
    name: "CPU",
  });
  const grid = within(cpu).getByRole("img", { name: /^8 threads:/ });
  expect(grid.querySelectorAll("[data-kind=shared]")).toHaveLength(8);
  expect(within(cpu).queryByText(/^NUMA node/)).not.toBeInTheDocument();
});

it("jumps from the fault badge to the port and focuses the map on it", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await user.click(await screen.findByRole("button", { name: "1 physical fault" }));
  const panel = await screen.findByRole("dialog", { name: "Details" });
  expect(within(panel).getByRole("heading", { name: "eno1 on node-a" })).toBeInTheDocument();
  // 포트의 노드는 id다(지도 `focus`는 이름·id 둘 다 받는다).
  expect(screen.getByText("map focus: port:n1/eno1")).toBeInTheDocument();
  // 포트만: 네트워크 칸과 그 포트 강조
  expect(within(panel).queryByRole("group", { name: "CPU" })).not.toBeInTheDocument();
  const chain = within(panel).getByRole("img", { name: /^Network chain/ });
  expect(chain.querySelector('[data-item="i:eno1"]')).toHaveAttribute("data-highlight", "true");
  expect(
    within(within(panel).getByRole("table", { name: "Ports" })).getByRole("row", { name: /^eno1/ }),
  ).toHaveAttribute("aria-current", "true");
  await user.click(within(panel).getByRole("button", { name: "Whole node" }));
  expect(within(panel).getByRole("heading", { name: "Node node-a" })).toBeInTheDocument();
});

it("goes to cluster info when the picked thing is gone (review 2)", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await user.click(await screen.findByRole("button", { name: "map vm gone" }));
  const panel = await screen.findByRole("dialog", { name: "Details" });
  await user.click(await within(panel).findByRole("button", { name: "Show the cluster" }));
  // 팝업은 열린 채 클러스터 정보로 바뀌고 고름은 풀린다.
  expect(
    await within(screen.getByRole("dialog", { name: "Details" })).findByRole("heading", {
      name: "Cluster",
    }),
  ).toBeInTheDocument();
  expect(screen.getByText("map selected: none")).toBeInTheDocument();
});

it("shows a VM with its path and a network with its nodes", async () => {
  dashboard();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await user.click(await screen.findByRole("button", { name: "map vm db" }));
  let panel = await screen.findByRole("dialog", { name: "Details" });
  // 지금 VmPeek
  expect(within(panel).getByRole("heading", { name: "db" })).toBeInTheDocument();
  const path = within(panel).getByRole("region", { name: "Path of this VM" });
  expect(await within(path).findByText("2 vCPUs pinned to 8, 9")).toBeInTheDocument();
  expect(within(path).getByText(/NUMA 1/)).toBeInTheDocument();
  expect(within(path).getByText("db-root → fast")).toBeInTheDocument();
  expect(
    within(path).getByText(
      (_, el) =>
        el?.tagName === "DD" &&
        el.textContent === "tenant → vmbr100 → × eno1 (down), eno2 (up) · degraded",
    ),
  ).toBeInTheDocument();

  // 팝업을 닫고 지도에서 다시 고른다.
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "map rail lan" }));
  panel = await screen.findByRole("dialog", { name: "Details" });
  // 레일 id는 운반자(브리지 vmbr0) — 그 위의 네트워크 lan
  expect(within(panel).getByRole("heading", { name: "Rail vmbr0" })).toBeInTheDocument();
  const nodes = within(panel).getByRole("list", { name: "Nodes on lan" });
  expect(
    within(nodes)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["node-adegraded", "node-bup"]);
  await user.click(within(nodes).getByRole("button", { name: "node-b" }));
  expect(within(panel).getByRole("heading", { name: "Node node-b" })).toBeInTheDocument();
});

it("stacks health, alerts, map and table cards on a phone and opens details in a sheet", async () => {
  const media = vi.spyOn(window, "matchMedia").mockImplementation(
    (query: string) =>
      ({
        matches: query === "(max-width: 767px)",
        media: query,
        addEventListener: () => {},
        removeEventListener: () => {},
      }) as unknown as MediaQueryList,
  );
  try {
    dashboard();
    const user = userEvent.setup();
    renderPage(<DashboardPage />);
    const cards = await screen.findByRole("list", { name: "Allocation and use by node" });
    expect(regionNames().slice(0, 4)).toEqual([
      "Cluster health",
      "Active alerts",
      "Infrastructure map",
      "Allocation and use by node",
    ]);
    expect(screen.queryByRole("complementary", { name: "Details" })).not.toBeInTheDocument();
    await user.click(within(cards).getByRole("button", { name: "node-b" }));
    const sheet = await screen.findByRole("dialog", { name: "Details" });
    expect(within(sheet).getByRole("heading", { name: "Node node-b" })).toBeInTheDocument();
    // 휴대폰은 아래에서 올라오는 서랍
    expect(sheet).toHaveAttribute("data-side", "bottom");
  } finally {
    media.mockRestore();
  }
});

it("offers to turn on link alerts until a link rule exists", async () => {
  dashboard();
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "019a0f3c-0000-7000-8011-000000000001",
            name: "ops",
            revision: 1,
            enabled: true,
            target: {
              kind: "webhook",
              url: "https://h/…",
              format: "json",
              header_names: [],
              has_token: false,
            },
          },
        ],
      }),
    ),
    http.post(apiUrl("/alert-rules/link-defaults"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ created: [], existing: ["node-link-down", "bond-degraded"] });
    }),
  );
  const user = userEvent.setup();
  const { unmount } = renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Link alerts" });
  await user.click(within(card).getByRole("button", { name: "Turn on link alerts" }));
  const dialog = await screen.findByRole("dialog", { name: "Turn on link alerts" });
  expect(
    within(dialog)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual([
    expect.stringMatching(/Critical · for 30 s$/),
    expect.stringMatching(/Warning · for 60 s$/),
  ]);
  await user.click(within(dialog).getByLabelText("ops"));
  await user.click(within(dialog).getByRole("button", { name: "Create 2 rules" }));
  await waitFor(() => expect(sent).toEqual([{ targets: ["ops"] }]));
  unmount();

  // 링크 규칙이 하나라도 있으면, 또는 규칙을 바꾸지 못하면 숨는다.
  dashboard({
    rules: [
      {
        id: "019a0f3c-0000-7000-8010-000000000001",
        name: "mine",
        revision: 1,
        spec: {
          condition: { kind: "bond_degraded" },
          enabled: true,
          for_secs: 0,
          severity: "warning",
          targets: ["ops"],
          repeat_secs: 14400,
          send_resolved: true,
        },
        status: {},
      },
    ],
  });
  const second = renderPage(<DashboardPage />);
  await screen.findByRole("table", { name: "Allocation and use by node" });
  await screen.findByRole("button", { name: "1 physical fault" });
  expect(screen.queryByRole("region", { name: "Link alerts" })).not.toBeInTheDocument();
  second.unmount();
  dashboard();
  renderPage(<DashboardPage />, { as: VIEWER });
  await screen.findByRole("table", { name: "Allocation and use by node" });
  expect(screen.queryByRole("region", { name: "Link alerts" })).not.toBeInTheDocument();
});

it("offers to attach targets while every link rule only shows on screen", async () => {
  // 기본 안전 규칙(계획 79)은 대상이 없다 — 카드는 숨지 않고 대상 붙이기를 권한다.
  dashboard({
    rules: [
      {
        id: "019a0f3c-0000-7000-8010-000000000002",
        name: "default-node-link-down",
        revision: 1,
        labels: { "orbivisor.io/default": "true" },
        spec: {
          condition: { kind: "node_link_down", role: "uplink" },
          enabled: true,
          for_secs: 30,
          severity: "critical",
          targets: [],
          repeat_secs: 14400,
          send_resolved: true,
        },
        status: {},
      },
    ],
  });
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "019a0f3c-0000-7000-8011-000000000001",
            name: "ops",
            revision: 1,
            enabled: true,
            target: {
              kind: "webhook",
              url: "https://h/…",
              format: "json",
              header_names: [],
              has_token: false,
            },
          },
        ],
      }),
    ),
    http.post(apiUrl("/alert-rules/attach-defaults"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ updated: ["default-node-link-down"], unchanged: [] });
    }),
  );
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Link alerts" });
  expect(card).toHaveTextContent("Link alerts only show on screen");
  expect(
    within(card).queryByRole("button", { name: "Turn on link alerts" }),
  ).not.toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Attach notification targets" }));
  const dialog = await screen.findByRole("dialog", { name: "Attach targets to default rules" });
  await user.click(within(dialog).getByLabelText("ops"));
  await user.click(within(dialog).getByRole("button", { name: "Attach" }));
  await waitFor(() => expect(sent).toEqual([{ targets: ["ops"] }]));
});

it("explains why link alerts cannot be turned on while an old node is left", async () => {
  dashboard();
  mockLists({ node: [LINKED, { ...NODE, id: "n3", name: "svc03" }], vm: [DB, WEB] });
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Link alerts" });
  expect(card).toHaveTextContent("Some nodes run an older Orbivisor (svc03).");
  expect(within(card).getByRole("button", { name: "Turn on link alerts" })).toBeDisabled();
});

it("does not ask for the dashboard without cluster read", async () => {
  const asked: string[] = [];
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
    http.get(apiUrl("/capacity"), () => {
      asked.push("capacity");
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
    http.get(apiUrl("/topology/physical"), () => {
      asked.push("physical");
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
  );
  mockLists({ vm: [vm("web", "running")] });
  renderPage(<DashboardPage />, { as: { ...ADMIN, role: "none" } });
  expect(
    await screen.findByText(
      "Nodes, capacity and cluster charts need permission to read the cluster.",
    ),
  ).toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Infrastructure map" })).not.toBeInTheDocument();
  expect(asked).toEqual([]);
});

it("folds the allocation table and the other widgets under 'more widgets' at first (plan 77-6)", async () => {
  localStorage.removeItem(`opl.${ADMIN.user}.home.more`);
  dashboard();
  const { container } = renderPage(<DashboardPage />);
  const more = await screen.findByRole("button", { name: "Show more widgets" });
  expect(more).toHaveAttribute("aria-expanded", "false");
  // 접힌 것의 이름은 단추 옆에 적는다.
  expect(screen.getByRole("region", { name: "More widgets" })).toHaveTextContent(
    "Allocation and use by node",
  );
  expect(
    screen.queryByRole("table", { name: "Allocation and use by node" }),
  ).not.toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Recent tasks" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
  await userEvent.click(more);
  expect(
    await screen.findByRole("table", { name: "Allocation and use by node" }),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Hide widgets" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.more`)).toBe("1");
});

it("keeps recent tasks unfolded and counts failed tasks of the last 24 hours in the health strip (plan 77-6)", async () => {
  localStorage.removeItem(`opl.${ADMIN.user}.home.more`);
  const failed = (id: string, finished_at: number): Task => ({
    ...task(id, "vm-migrate", WEB.id),
    status: { state: "failed", error: "boom", finished_at },
  });
  dashboard({
    tasks: [
      failed("019a0f3c-8a10-7000-8000-000000000001", Date.now() - 60_000),
      // 어제보다 오래된 실패는 세지 않는다.
      failed("019a0f3c-8a10-7000-8000-000000000002", Date.now() - 2 * 24 * 60 * 60 * 1000),
    ],
  });
  const { container } = renderPage(<DashboardPage />);
  const health = await screen.findByRole("region", { name: "Cluster health" });
  const stat = await within(health).findByRole("group", { name: "Failed tasks (24 h)" });
  expect(stat).toHaveTextContent(/^Failed tasks \(24 h\)1/);
  expect(within(stat).getByRole("link", { name: "View failed tasks" })).toHaveAttribute(
    "href",
    "/tasks?failed=1",
  );
  // "위젯 더 보기"가 접혀 있어도 최근 작업은 보이고, 접힌 것의 이름에서 빠진다.
  await screen.findByRole("button", { name: "Show more widgets" });
  expect(screen.getByRole("region", { name: "Recent tasks" })).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "More widgets" })).not.toHaveTextContent(
    "Recent tasks",
  );
  await expectNoAxeViolations(container);
});

it("hides the failed-tasks cell when no task failed in the last 24 hours (plan 77-6)", async () => {
  dashboard();
  renderPage(<DashboardPage />);
  const health = await screen.findByRole("region", { name: "Cluster health" });
  await within(health).findByRole("group", { name: "Leader" });
  expect(within(health).queryByRole("group", { name: "Failed tasks (24 h)" })).toBeNull();
});
