// 계획 80-5 홈: 노드별 현황 카드(할당 고정 막대 + 사용 스파크라인), 표·맵 전환, VM별 사용량, 기간, 화면 구성 서랍.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { NODE_LIVE_KEY } from "@/dashboard/usage";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { CAP_A, CAP_B, CAPACITY } from "@/test/physical";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

vi.mock("@/dashboard/HomeMap", () => ({ HomeMap: () => <p>big map</p> }));

const FEATURES = ["link-alerts", "vm-metrics-list"];
const NODE_A = { ...NODE, status: { ...NODE.status, features: FEATURES } };
const NODE_B = { ...NODE_A, id: "n2", name: "node-b" };
const DB = vm("db", "running", { status: { ...vm("db", "running").status, node: "n1" } });
const OLD = vm("old", "stopped");

const usageOf = (name: string, phase: "running" | "stopped", cpu?: number) => ({
  vm: vm(name, phase).id,
  name,
  phase,
  node: phase === "running" ? "n1" : null,
  alloc: { vcpus: 4, memory_mib: 8192, disk_bytes: 20 * 1024 ** 3 },
  usage: phase === "running" ? "ok" : "stopped",
  samples:
    cpu === undefined
      ? []
      : [
          { t: 1000, cpu: cpu - 10, mem_rss_mib: 4096, disk_read_bps: 1024, disk_write_bps: 0 },
          { t: 6000, cpu, mem_rss_mib: 6144, disk_read_bps: 2048, disk_write_bps: 1024 },
        ],
});

function home({ nodes = [NODE_A, NODE_B], capacity = CAPACITY } = {}) {
  const asked = { nodes: [] as string[], vms: [] as string[], history: [] as string[] };
  mockLists({ node: nodes, vm: [DB, OLD] });
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(capacity)),
    http.get(apiUrl("/metrics/nodes"), ({ request }) => {
      asked.nodes.push(new URL(request.url).search);
      return HttpResponse.json({
        nodes: [
          {
            node: "n1",
            samples: [
              { t: 1000, cpu: 30, mem_used_mib: 4096, mem_total_mib: 8192 },
              {
                t: 6000,
                cpu: 41,
                mem_used_mib: 5120,
                mem_total_mib: 8192,
                disk_read_bps: 1024,
                net_rx_bps: 2048,
                net_tx_bps: 1024,
              },
            ],
          },
        ],
        unreachable: [],
        unsupported: [],
      });
    }),
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      asked.vms.push(new URL(request.url).search);
      return HttpResponse.json({
        vms: [usageOf("db", "running", 92), usageOf("old", "stopped")],
        total: 2,
        unreachable: [],
        unsupported: [],
      });
    }),
    http.get(apiUrl("/nodes/:key/metrics/history"), ({ request, params }) => {
      asked.history.push(`node ${String(params.key)} ${new URL(request.url).search}`);
      return HttpResponse.json({
        start: 0,
        step_ms: 60_000,
        columns: { cpu: { avg: [10, 20] }, mem_used: { avg: [1, 2] }, mem_total: { avg: [4, 4] } },
      });
    }),
    http.get(apiUrl("/vms/:key/metrics/history"), ({ request, params }) => {
      asked.history.push(`vm ${String(params.key)} ${new URL(request.url).search}`);
      return HttpResponse.json({ start: 0, step_ms: 60_000, columns: { cpu: { avg: [5, 7] } } });
    }),
  );
  return asked;
}

beforeEach(() => localStorage.clear());

it("shows a card per node with fixed allocation bars and live sparklines (polled with since)", async () => {
  const asked = home();
  const { container, queryClient } = renderPage(<DashboardPage />);
  const card = await screen.findByRole("group", { name: "node-a" });
  // 할당 = 고정 막대·숫자(한 줄)
  expect(within(card).getByRole("meter", { name: "CPU of node-a Allocated" })).toHaveAttribute(
    "aria-valuetext",
    "Allocated 200 %, 14 / 7 vCPU, ×2.0 overcommitted",
  );
  expect(within(card).getByText("×2.0")).toBeInTheDocument();
  expect(within(card).getByRole("meter", { name: "Memory of node-a Allocated" })).toBeVisible();
  // 디스크 할당 = 만든 볼륨 크기 합 / 로컬 풀 용량(사용자 요청으로 "프로비전" 대신 "할당")
  expect(within(card).getByRole("meter", { name: "Storage of node-a Allocated" })).toBeVisible();
  // 사용 = 실시간 스파크라인과 현재 값
  expect(
    await within(card).findByRole("img", { name: "CPU over the last hour, now 41 %" }),
  ).toBeInTheDocument();
  expect(
    within(card).getByRole("img", { name: "Memory over the last hour, now 63 %" }),
  ).toBeVisible();
  // 네트워크: 받기 + 보내기 스파크라인, 할당 대신 받기·보내기 따로
  expect(
    within(card).getByRole("img", { name: "Network over the last hour, now 3 KiB/s" }),
  ).toBeVisible();
  expect(card).toHaveTextContent("Received 2 KiB/s");
  expect(card).toHaveTextContent("Sent 1 KiB/s");
  // 노드 용량도 vCPU로 — ⓘ가 논리 CPU(스레드) = 1:1 vCPU 용량을 말한다
  expect(screen.getAllByRole("button", { name: /vCPU capacity/ }).length).toBeGreaterThanOrEqual(2);
  expect(within(card).getByText("Leader")).toBeInTheDocument();
  expect(within(card).getByText("1 VM")).toBeInTheDocument();
  // 같은 범례가 색만이 아니라 글로도 할당·사용을 나눈다.
  const overview = screen.getByRole("region", { name: "Nodes overview" });
  expect(overview).toHaveTextContent("Allocated (fixed)");
  expect(overview).toHaveTextContent("Used (live)");
  // 다음 읽기는 마지막 시각부터(5초 폴링), 보이지 않는 탭에서는 멈춘다.
  await queryClient.refetchQueries({ queryKey: NODE_LIVE_KEY });
  await waitFor(() => expect(asked.nodes).toEqual(["", "?since=6000"]));
  const observer = queryClient.getQueryCache().find({ queryKey: NODE_LIVE_KEY })!.observers[0]!;
  expect(observer.options.refetchInterval).toBe(5000);
  expect(observer.options.refetchIntervalInBackground).toBe(false);
  // 노드 카드를 누르면 자세히 판(팝업)
  await userEvent.click(within(card).getByRole("button", { name: "node-a" }));
  const panel = await screen.findByRole("dialog", { name: "Details" });
  expect(within(panel).getByRole("heading", { name: "Node node-a" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await expectNoAxeViolations(container);
});

it("uses the table from 13 nodes and remembers the chosen view", async () => {
  const many = Array.from({ length: 13 }, (_, i) => ({
    ...(i % 2 ? CAP_B : CAP_A),
    id: `m${i}`,
    node: `node-${String(i).padStart(2, "0")}`,
  }));
  // node-05는 꺼짐 — 접힌 목록(12개)에서 살필 노드가 앞에 와 가려지지 않는다
  many[5] = { ...many[5]!, online: false };
  home({ capacity: { ...CAPACITY, nodes: many } });
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "Allocation and use by node" });
  expect(within(table).getByRole("columnheader", { name: "Network" })).toBeInTheDocument();
  const bodyRows = () => within(table).getAllByRole("row").slice(1);
  expect(bodyRows()).toHaveLength(12);
  expect(bodyRows()[0]).toHaveTextContent("node-05");
  await user.click(screen.getByRole("button", { name: "Show all 13 nodes" }));
  expect(bodyRows()).toHaveLength(13);
  expect(bodyRows()[0]).toHaveTextContent("node-00");
  await user.click(screen.getByRole("button", { name: "Show fewer" }));
  expect(bodyRows()).toHaveLength(12);
  const view = screen.getByRole("radiogroup", { name: "Node view" });
  expect(within(view).getByRole("radio", { name: "Table" })).toBeChecked();
  await user.click(within(view).getByRole("radio", { name: "Cards" }));
  expect(await screen.findByRole("group", { name: "node-00" })).toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.nodesView`)).toBe("cards");
  await user.click(within(view).getByRole("radio", { name: "Map" }));
  expect(await screen.findByText("big map")).toBeInTheDocument();
});

it("lists VM usage with fixed allocation columns and live mini charts, sortable", async () => {
  const asked = home();
  const user = userEvent.setup();
  const { container } = renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "VM usage" });
  const heads = within(table)
    .getAllByRole("columnheader")
    .map((h) => h.textContent);
  expect(heads).toEqual([
    "Allocated · fixed",
    "Used · live",
    // 상태는 이름 앞 점(돌지 않으면 첫 사용 칸에 칩) — 네 사용 열을 넣을 폭
    "Name",
    // 묶음 머리와 잇게 열 이름 앞에 화면 읽기용 묶음 이름(리뷰 2 작음 10)
    "Allocated · fixed vCPU",
    "Allocated · fixed Memory",
    "Allocated · fixed Disk",
    "Used · live CPU",
    "Used · live Memory",
    "Used · live Disk I/O",
    "Used · live Network",
  ]);
  const db = await within(table).findByRole("row", { name: /db/ });
  expect(db).toHaveTextContent("dbRunning · node-a48 GiB20 GiB");
  expect(
    within(db).getByRole("img", { name: "CPU of db over the last hour, now 92 %" }),
  ).toBeVisible();
  expect(within(db).getByRole("img", { name: /^Memory of db .* now 6 GiB$/ })).toBeVisible();
  expect(within(db).getByRole("img", { name: /^Disk I\/O of db .* now 3 KiB\/s$/ })).toBeVisible();
  // 꺼진 VM은 할당과 상태 칩만
  const old = within(table).getByRole("row", { name: /old/ });
  expect(within(old).queryByRole("img")).toBeNull();
  expect(old).toHaveTextContent("Stopped");
  expect(asked.vms[0]).toBe("?sort=cpu&limit=8");
  expect(screen.getByRole("link", { name: "View all" })).toHaveAttribute(
    "href",
    "/vms?sort=-use_cpu",
  );
  await user.click(screen.getByRole("radio", { name: "Memory" }));
  await waitFor(() => expect(asked.vms).toContain("?sort=memory&limit=8"));
  expect(screen.getByRole("link", { name: "View all" })).toHaveAttribute(
    "href",
    "/vms?sort=-use_mem",
  );
  expect(screen.getByText("Most memory · top 8")).toBeInTheDocument();
  // 네트워크 정렬 — "모두 보기"는 VM 목록의 네트워크 사용 열로
  await user.click(screen.getByRole("radio", { name: "Network" }));
  await waitFor(() => expect(asked.vms).toContain("?sort=network&limit=8"));
  expect(screen.getByRole("link", { name: "View all" })).toHaveAttribute(
    "href",
    "/vms?sort=-use_net",
  );
  await expectNoAxeViolations(container);
});

it("keeps the allocation columns while the connected node does not know the VM usage list", async () => {
  const asked = home({ nodes: [{ ...NODE_A, status: { ...NODE_A.status, features: [] } }] });
  server.use(
    http.get(apiUrl("/metrics/cluster"), () =>
      HttpResponse.json({
        nodes: [],
        top: [{ vm: DB.id, name: "db", node: "node-a", cpu: 50, mem_rss: 512 }],
        pools: [],
        unreachable: [],
        unsupported: [],
        skewed: [],
      }),
    ),
  );
  renderPage(<DashboardPage />);
  // 안내는 카드 안의 작은 글, 할당 열은 VM 목록에서(리뷰 1 중요 4) — 사용 칸만 "노드 업그레이드 필요"
  const card = await screen.findByRole("region", { name: "VM usage" });
  expect(
    within(card).getByText(/^Upgrade every node to see allocation and live use per VM/),
  ).toBeInTheDocument();
  const table = await within(card).findByRole("table", { name: "VM usage" });
  const db = within(table).getByRole("row", { name: /db/ });
  // 상태는 이름 앞 점(글은 화면 읽기)과 노드 줄
  expect(db).toHaveTextContent("dbRunning · node-a22 GiB");
  expect(db).toHaveTextContent("Node needs upgrade");
  expect(asked.vms).toEqual([]);
});

it("reads node and VM history for longer periods", async () => {
  const asked = home();
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await screen.findByRole("group", { name: "node-a" });
  // 홈 머리의 기간 고르기 하나(클러스터 부하와 같은 다섯) — 위젯 안에 따로 고르기가 없다
  expect(screen.getAllByRole("radiogroup", { name: "Time range" })).toHaveLength(1);
  await user.click(
    within(screen.getByRole("radiogroup", { name: "Time range" })).getByRole("radio", {
      name: "1 day",
    }),
  );
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=day&points=120"));
  await waitFor(() => expect(asked.history).toContain(`vm db ?range=day&points=120`));
  expect(
    await within(screen.getByRole("group", { name: "node-a" })).findByRole("img", {
      name: "CPU over the last day, now 20 %",
    }),
  ).toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.range`)).toBe("day");
  await user.click(screen.getByRole("radio", { name: "1 week" }));
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=week&points=120"));
  await user.click(screen.getByRole("radio", { name: "1 month" }));
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=month&points=120"));
  await user.click(screen.getByRole("radio", { name: "1 year" }));
  await waitFor(() => expect(asked.history).toContain(`vm db ?range=year&points=120`));
  expect(
    await within(screen.getByRole("group", { name: "node-a" })).findByRole("img", {
      name: "CPU over the last year, now 20 %",
    }),
  ).toBeInTheDocument();
});

it("reads a saved old home period as the nearest new one", async () => {
  localStorage.setItem(`opl.${ADMIN.user}.home.range`, "30d");
  const asked = home();
  renderPage(<DashboardPage />);
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=month&points=120"));
  expect(screen.getByRole("radio", { name: "1 month" })).toHaveAttribute("data-state", "on");
});

it("customizes the home in a drawer: switches, order, presets and reset, saved per user", async () => {
  home();
  const user = userEvent.setup();
  const { container } = renderPage(<DashboardPage />);
  await screen.findByRole("group", { name: "node-a" });
  const widgets = () =>
    [...container.querySelectorAll("[data-widget]")].map((el) => el.getAttribute("data-widget"));
  await user.click(screen.getByRole("button", { name: "Customize" }));
  const drawer = await screen.findByRole("dialog", { name: "Customize" });
  const list = within(drawer).getByRole("list", { name: "Widgets" });
  // 끄기 → 홈에서 빠지고 저장된다.
  await user.click(within(list).getByRole("switch", { name: "Show VM usage" }));
  expect(widgets()).not.toContain("vmUsage");
  const saved = () => JSON.parse(localStorage.getItem(`opl.${ADMIN.user}.home.layout`)!);
  expect(saved().hidden).toContain("vmUsage");
  // 키보드로 순서 바꾸기
  await user.click(within(list).getByRole("button", { name: "Move Alerts up" }));
  expect(saved().order.indexOf("alerts")).toBeLessThan(saved().order.indexOf("vmUsage"));
  // 프리셋: 최소 → 상태 띠·자원 줄·경보·작업만
  await user.click(within(drawer).getByRole("radio", { name: "Minimal" }));
  expect(widgets()).toEqual(["health", "resources", "alerts", "tasks"]);
  await user.click(within(drawer).getByRole("button", { name: "Reset to default" }));
  // 상태 띠·자원 줄(한 줄 전체) → 왼쪽 노드·VM → 오른쪽 기둥 경보·작업·용량 여유·즐겨찾기
  expect(widgets()).toEqual([
    "health",
    "resources",
    "nodes",
    "vmUsage",
    "alerts",
    "tasks",
    "capacity",
    "favorites",
  ]);
  // 화면 구성 중에는 빈 즐겨찾기도 자리가 보인다
  expect(screen.getByRole("region", { name: "Favorites" })).toHaveTextContent("No favorites yet");
  expect(within(drawer).getByRole("radio", { name: "Operator" })).toBeChecked();
  await expectNoAxeViolations(drawer);
  await user.click(within(drawer).getByRole("button", { name: "Done" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("shows what is left of the setup on the dashboard and reopens the guide from the menu (review 1)", async () => {
  home();
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  // 네 단계가 모두 남았다 — 앞 단계(풀)를 이름·까닭으로, 나머지는 "3개 더"
  const nudge = await waitFor(() => {
    const el = document.querySelector<HTMLElement>("[data-setup-nudge]");
    expect(el).not.toBeNull();
    return el!;
  });
  expect(nudge).toHaveAttribute("data-step", "pool");
  expect(nudge).toHaveTextContent(
    "There is no storage pool for VM disks — VMs need a pool before you can create them.",
  );
  expect(within(nudge).getByRole("link", { name: "Add a storage pool →" })).toHaveAttribute(
    "href",
    "/storage-pools?create=1&setup=pool",
  );
  expect(within(nudge).getByRole("link", { name: "3 more setup steps" })).toHaveAttribute(
    "href",
    "/settings#setup-guide",
  );
  await expectNoAxeViolations(nudge);
  await user.click(screen.getByRole("button", { name: "Dashboard menu" }));
  expect(
    await screen.findByRole("menuitem", { name: "Show the setup guide again" }),
  ).toHaveAttribute("href", "/settings?guide=1");
});

it("hides the setup line with Later, like hiding the guide in the settings", async () => {
  home();
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  const user = userEvent.setup();
  renderPage(<DashboardPage />);
  await waitFor(() => expect(document.querySelector("[data-setup-nudge]")).not.toBeNull());
  await user.click(screen.getByRole("button", { name: "Later" }));
  expect(document.querySelector("[data-setup-nudge]")).toBeNull();
  expect(localStorage.getItem(`opl.${ADMIN.user}.settings.setupGuide`)).toBe("hidden");
});

it("does not nag on the dashboard once the guide is hidden", async () => {
  localStorage.setItem(`opl.${ADMIN.user}.settings.setupGuide`, "hidden");
  home();
  renderPage(<DashboardPage />);
  await screen.findByRole("group", { name: "node-a" });
  expect(document.querySelector("[data-setup-nudge]")).toBeNull();
});

it("shows one setup area on a new cluster: the first steps with the rest of the setup below (review 2)", async () => {
  home();
  mockLists({ node: [NODE_A, NODE_B], vm: [] });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  renderPage(<DashboardPage />);
  const first = await waitFor(() => {
    const el = document.querySelector("[data-first-steps]");
    expect(el).not.toBeNull();
    return el!;
  });
  // 남은 처음 설정은 첫 걸음 카드 안의 한 줄 — 따로 한 벌 더 뜨지 않는다
  await waitFor(() => expect(document.querySelectorAll("[data-setup-nudge]")).toHaveLength(1));
  // 카드가 이미 말하는 풀은 빼고 다음 단계(네트워크)
  expect(first.querySelector("[data-setup-nudge]")).toHaveTextContent(/^There is no network/);
});

it("counts nodes with hardware problems in the node figure and marks their cards (plan 82)", async () => {
  const hw = (overall: string) => ({ overall, sources: [], components: [] });
  const sick = { ...NODE_A, status: { ...NODE_A.status, hardware: hw("critical") } };
  const fine = { ...NODE_B, status: { ...NODE_B.status, hardware: hw("ok") } };
  home({ nodes: [sick, fine] as never });
  const { container } = renderPage(<DashboardPage />);
  const figure = await screen.findByRole("group", { name: "Nodes" });
  // 하나면 그 노드의 하드웨어 탭으로
  expect(await within(figure).findByRole("link", { name: "1 hardware issue" })).toHaveAttribute(
    "href",
    "/nodes/node-a?tab=hardware",
  );
  const card = await screen.findByRole("group", { name: "node-a" });
  expect(within(card).getByText("Hardware Critical")).toBeInTheDocument();
  // 칩이 많으면 머리 줄이 다음 줄로 넘어가고 노드 이름은 최소 폭을 지킨다(이름이 잘려 없어지지 않게)
  const name = within(card).getByRole("button", { name: "node-a" });
  expect(name).toHaveClass("min-w-20");
  expect(name.parentElement).toHaveClass("flex-wrap");
  expect(
    within(await screen.findByRole("group", { name: "node-b" })).queryByText(/^Hardware/),
  ).toBeNull();
  await expectNoAxeViolations(container);
});

it("hides the hardware figure when every node is fine", async () => {
  home();
  renderPage(<DashboardPage />);
  const figure = await screen.findByRole("group", { name: "Nodes" });
  await waitFor(() => expect(figure).toHaveTextContent("2 / 2 healthy"));
  expect(within(figure).queryByText(/hardware/i)).toBeNull();
});
