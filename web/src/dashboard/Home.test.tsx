// 계획 80-5 홈(대시보드 2차에서 다시 짬): 노드별 현황 카드(할당은 숫자 + 눈금 있는 사용 차트), 표·맵 전환, VM별 사용량,
// 차트마다의 기간, 화면 구성 서랍.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { NODE_LIVE_KEY } from "@/dashboard/usage";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { limits } from "@/test/overcommit";
import { CAP_A, CAP_B, CAPACITY, LAB, SVC01, SVC02 } from "@/test/physical";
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

it("shows a card per node with allocation as numbers and scaled live charts (polled with since)", async () => {
  // 새 서버: 노드의 할당 = 그 노드에 속한 모든 VM(꺼진 것도)
  const asked = home({
    capacity: {
      ...CAPACITY,
      nodes: [
        {
          ...CAP_A,
          cpu: { ...CAP_A.cpu, vcpus_defined: 40 },
          memory: { ...CAP_A.memory, defined_mib: 49152 },
        },
        CAP_B,
      ],
    },
  });
  const { container, queryClient } = renderPage(<DashboardPage />);
  const card = await screen.findByRole("group", { name: "node-a" });
  // 할당 = 숫자(고정 값은 막대로 그리지 않는다 — 대시보드 2차). 용량을 넘으면 몇 배인지
  expect(within(card).queryByRole("meter")).toBeNull();
  const line = (r: string) => card.querySelector<HTMLElement>(`[data-resource-line="${r}"]`)!;
  expect(line("cpu").querySelector("[data-facts]")).toHaveTextContent("Allocated40 / 16 vCPU×2.5");
  expect(line("mem").querySelector("[data-facts]")).toHaveTextContent("Allocated48 GiB / 64 GiB");
  // 스토리지: 전체 용량 · 할당(만든 디스크 크기 합) · 사용(풀이 실제 쓴 양) — 세 숫자
  expect(line("io").querySelector("[data-facts]")).toHaveTextContent(
    "Capacity100 GiBAllocated150 GiB×1.5Used95 GiB",
  );
  expect(line("io").querySelector("[data-facts] [title]")).toHaveAttribute(
    "title",
    "Used of allocated: 63 %",
  );
  // 사용 = 실시간 차트와 현재 값, 세로 눈금(꼭대기 값·0)이 차트 왼쪽에 있다
  expect(
    await within(card).findByRole("img", { name: "CPU over the last hour, now 41 %" }),
  ).toBeInTheDocument();
  expect(line("cpu").querySelector("[data-y-top]")).toHaveTextContent("100 %");
  expect(line("cpu").querySelector("[data-y-zero]")).toHaveTextContent("0");
  expect(line("net").querySelector("[data-y-top]")).toHaveTextContent(/KiB\/s$/);
  expect(
    within(card).getByRole("img", { name: "Memory over the last hour, now 63 %" }),
  ).toBeVisible();
  // 가로 눈금(시각)은 카드 맨 아래 한 줄이 네 차트에 함께 쓰인다
  expect(card.querySelectorAll("[data-time-axis]")).toHaveLength(1);
  // 네트워크: 받기 + 보내기 차트, 할당 대신 받기·보내기 따로
  expect(
    within(card).getByRole("img", { name: "Network over the last hour, now 3 KiB/s" }),
  ).toBeVisible();
  expect(card).toHaveTextContent("Received 2 KiB/s");
  expect(card).toHaveTextContent("Sent 1 KiB/s");
  // "할당"이 무엇인지(있는 모든 VM — 꺼져 있어도) ⓘ가 말한다: 자원 카드·노드별 현황·VM별 사용량
  expect(screen.getAllByRole("button", { name: "Help: Allocated" }).length).toBeGreaterThanOrEqual(
    3,
  );
  expect(within(card).getByText("Leader")).toBeInTheDocument();
  expect(within(card).getByText("1 VM")).toBeInTheDocument();
  // 회색 할당 막대와 그 범례는 없다. 차트가 몇 초마다 새로 그려지는지 말한다
  const overview = screen.getByRole("region", { name: "Nodes overview" });
  expect(overview).not.toHaveTextContent("Allocated (fixed)");
  expect(overview).toHaveTextContent("updates every 5 s");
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
  // VM 목록 2차: 이름(둘째 줄 노드 · 주소) · 할당 한 칸(vCPU · 메모리, 디스크) · 사용 넷(차트 + 값 + 막대)
  expect(heads).toEqual([
    "VM",
    "Allocated · fixed",
    // 사용 열은 보이는 이름에 "사용"을 단다(할당 열과 헷갈리지 않게 — 노드별 보기 고침)
    "CPU use",
    "Memory use",
    // 디스크 칸은 실제 사용 / 할당 · I/O(볼륨 사용을 모르면 I/O만)
    "Disk use",
    "Network use",
  ]);
  const db = await within(table).findByRole("row", { name: /db/ });
  // 상태는 이름 앞 점(글은 화면 읽기), 둘째 줄은 노드와 주소(모르면 까닭)
  expect(db).toHaveTextContent("db · Running");
  expect(db).toHaveTextContent("node-a·No NIC");
  expect(db).toHaveTextContent("4 vCPU · 8 GiBDisk 20 GiB");
  expect(
    within(db).getByRole("img", { name: "CPU of db over the last hour, now 92 %" }),
  ).toBeVisible();
  // 메모리는 할당 대비(값 · / 할당 · %)와 막대
  expect(
    within(db).getByRole("img", { name: /^Memory of db .* now 6 GiB \/ 8 GiB · 75 %$/ }),
  ).toBeVisible();
  // 막대(꾸밈 — 값은 글로): CPU는 vCPU 대비 %
  expect(db.querySelector("[data-part=fill]")).toHaveStyle({ width: "92%" });
  expect(within(db).getByRole("img", { name: /^Disk I\/O of db .* now 3 KiB\/s$/ })).toBeVisible();
  // 꺼진 VM은 할당과 상태 칩만(0 막대 없음)
  const old = within(table).getByRole("row", { name: /old/ });
  expect(within(old).queryByRole("img")).toBeNull();
  expect(within(old).queryByRole("meter")).toBeNull();
  expect(old).toHaveTextContent("Stopped");
  // 표 위 한 줄 요약
  expect(screen.getByText("Running 1 · Stopped 1 · Failed 0")).toBeInTheDocument();
  expect(screen.getByText(/^Most CPU:/).parentElement).toHaveTextContent("Most CPU: db 92 %");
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

// VM status가 남긴 것(서버 `started_at`·`guest_os`): 도는 VM은 이름에 올리면(카드는 글로) 켜진 시각, 꺼진 VM은 마지막 게스트 OS
it("shows when a VM was started and the remembered OS of a stopped VM", async () => {
  home();
  const started = new Date(2026, 11, 3, 9, 15, 30).getTime();
  mockLists({
    node: [NODE_A, NODE_B],
    vm: [
      { ...DB, status: { ...DB.status, started_at: started } },
      { ...OLD, status: { ...OLD.status, guest_os: "Ubuntu 24.04.1 LTS" } },
    ],
  });
  renderPage(<DashboardPage />);
  const table = await screen.findByRole("table", { name: "VM usage" });
  const db = await within(table).findByRole("row", { name: /db/ });
  await waitFor(() =>
    expect(within(db).getByRole("link", { name: "db" })).toHaveAttribute(
      "title",
      "db · Started 2026-12-03 09:15:30",
    ),
  );
  expect(db).toHaveTextContent("Started 2026-12-03 09:15:30");
  const old = within(table).getByRole("row", { name: /old/ });
  expect(old).toHaveTextContent("Ubuntu 24.04.1 LTS");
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
    await within(card).findByText(/^Upgrade every node to see allocation and live use per VM/),
  ).toBeInTheDocument();
  const table = await within(card).findByRole("table", { name: "VM usage" });
  const db = within(table).getByRole("row", { name: /db/ });
  // 상태는 이름 앞 점(글은 화면 읽기)과 노드 줄
  expect(db).toHaveTextContent("db · Running");
  expect(db).toHaveTextContent("node-a·No NIC");
  expect(db).toHaveTextContent("2 vCPU · 2 GiBDisk 0 B");
  expect(db).toHaveTextContent("Node needs upgrade");
  // 옛 노드에는 노드별로 묶을 자료가 없다 — 보기 전환이 없다
  expect(within(card).queryByRole("radiogroup", { name: "VM view" })).toBeNull();
  expect(asked.vms).toEqual([]);
});

// 대시보드 2차(사용자: "1시간·1일·1주·1개월·1년을 각 차트별로"): 홈 머리의 고르기는 없고 차트마다 제 고르기가 있다
it("gives each chart its own range and remembers it per chart and user", async () => {
  const asked = home();
  const user = userEvent.setup();
  const view = renderPage(<DashboardPage />);
  await screen.findByRole("group", { name: "node-a" });
  expect(screen.queryByRole("radiogroup", { name: "Time range" })).toBeNull();
  // 자원 카드 넷 + 노드별 현황 + VM별 사용량
  const groups = () => screen.getAllByRole("radiogroup", { name: / chart range$/ });
  await waitFor(() =>
    expect(groups().map((g) => g.getAttribute("aria-label"))).toEqual([
      "CPU chart range",
      "Memory chart range",
      "Storage chart range",
      "Network chart range",
      "Nodes overview chart range",
      "VM usage chart range",
    ]),
  );
  const pick = (name: string, range: string) =>
    user.click(
      within(screen.getByRole("radiogroup", { name: `${name} chart range` })).getByRole("radio", {
        name: range,
      }),
    );
  // 노드별 현황만 1일: 노드 기록만 읽는다 — VM 기록은 묻지 않는다
  await pick("Nodes overview", "1d");
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=day&points=120"));
  expect(
    await within(screen.getByRole("group", { name: "node-a" })).findByRole("img", {
      name: "CPU over the last day, now 20 %",
    }),
  ).toBeInTheDocument();
  expect(asked.history.filter((h) => h.startsWith("vm "))).toEqual([]);
  expect(screen.getByRole("region", { name: "Nodes overview" })).toHaveTextContent(
    "updates every minute",
  );
  // VM별 사용량만 1년
  await pick("VM usage", "1y");
  await waitFor(() => expect(asked.history).toContain(`vm db ?range=year&points=120`));
  expect(asked.history).not.toContain("node node-a ?range=year&points=120");
  await pick("Nodes overview", "1w");
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=week&points=120"));
  await pick("Nodes overview", "1mo");
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=month&points=120"));
  // 차트마다·사용자마다 기억한다
  const saved = (chart: string) => localStorage.getItem(`opl.${ADMIN.user}.home.range.${chart}`);
  expect([saved("nodes"), saved("vms"), saved("cpu")]).toEqual(["month", "year", null]);
  // 다시 열어도 그대로
  view.unmount();
  renderPage(<DashboardPage />);
  await screen.findByRole("group", { name: "node-a" });
  const on = (name: string) =>
    within(screen.getByRole("radiogroup", { name: `${name} chart range` }))
      .getAllByRole("radio")
      .find((r) => r.getAttribute("data-state") === "on")!.textContent;
  expect([on("Nodes overview"), on("VM usage"), on("CPU")]).toEqual(["1mo", "1y", "1h"]);
});

it("starts every chart from the old page-level period, read as the nearest new one", async () => {
  // 1차 대시보드까지는 홈 머리의 기간 하나였다(`home.range`) — 차트별 값이 없으면 그것을 따른다
  localStorage.setItem(`opl.${ADMIN.user}.home.range`, "30d");
  const asked = home();
  renderPage(<DashboardPage />);
  await waitFor(() => expect(asked.history).toContain("node node-a ?range=month&points=120"));
  const on = screen
    .getAllByRole("radio", { name: "1mo" })
    .filter((r) => r.getAttribute("data-state") === "on");
  expect(on.length).toBeGreaterThanOrEqual(5);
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

// VM 목록 2차: 보기 "전체 | 노드별"(사용자별로 기억). 노드별의 노드 머리 줄은 노드를 말한다(사용자 2026-12-03 — "CPU 0.02 /
// 1 vCPU"는 노드 줄로 읽히지 않았다): 노드 전체, 노드 사용(노드 지표), 할당(모든 VM — 꺼진 것도)과 켜진 몫. 노드별 현황
// 카드와 같은 수다. 모든 노드(VM 없는 노드·오프라인 표시)가 보이고 노드 하나를 골라 볼 수 있다(사용자별로 기억).
it("groups VM usage under rows describing each node, like the node cards, and focuses one node", async () => {
  const asked = home({
    capacity: {
      ...CAPACITY,
      nodes: [
        {
          ...CAP_A,
          cpu: { ...CAP_A.cpu, vcpus_defined: 6, vcpus_allocated: 4 },
          memory: { ...CAP_A.memory, defined_mib: 10240, allocated_mib: 8192 },
        },
        { ...CAP_B, online: false },
      ],
    },
  });
  const user = userEvent.setup();
  const { container, unmount } = renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "VM usage" });
  const view = within(card).getByRole("radiogroup", { name: "VM view" });
  expect(within(view).getByRole("radio", { name: "All" })).toBeChecked();
  // 노드 고르기는 노드별 보기에만
  expect(within(card).queryByRole("radiogroup", { name: "Node" })).toBeNull();
  await user.click(within(view).getByRole("radio", { name: "By node" }));
  // VM 100개까지 묻되 점은 최근 5분만(1분마다 다시 매길 때도 지난번 뒤로만)
  await waitFor(() =>
    expect(asked.vms.some((q) => /^\?sort=cpu&limit=100&since=\d+$/.test(q))).toBe(true),
  );
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.vmUsageView`)).toBe("nodes");
  expect(card).toHaveTextContent("Nodes by name · top 3 VMs per node (Highest CPU)");
  const table = within(card).getByRole("table", { name: "VM usage" });
  const head = await within(table).findByRole("row", { name: /Node node-a/ });
  // 이름·VM 수(꺼진 VM은 그 노드에 둔 것으로), 노드 전체(할당 열)
  expect(head).toHaveTextContent("Running 1 · Stopped 1");
  expect(head).toHaveTextContent("16 vCPU · 64 GiBNode capacity");
  // CPU: 노드 사용(노드 지표 41 %) + 할당 = 모든 VM 6 / 노드 16 vCPU, 켜진 몫 4
  const cells = within(head).getAllByRole("cell");
  await waitFor(() => expect(cells[2]).toHaveTextContent("41 %"));
  expect(cells[2]).toHaveTextContent("Allocated 6 / 16 vCPU (4 running)");
  // 메모리: 노드 사용 5 / 8 GiB = 63 % → 64 GiB의 40 GiB, 할당 10 GiB(켜진 8 GiB)
  expect(cells[3]).toHaveTextContent("40 GiB/ 64 GiB · 63 %");
  expect(cells[3]).toHaveTextContent("Allocated 10 GiB (8 GiB running)");
  expect(within(head).getByRole("link", { name: "node-a" })).toHaveAttribute(
    "href",
    "/nodes/node-a",
  );
  // 노드별 현황 카드와 같은 수(할당·사용)
  const nodeCard = await screen.findByRole("group", { name: "node-a" });
  const line = (r: string) => nodeCard.querySelector<HTMLElement>(`[data-resource-line="${r}"]`)!;
  expect(line("cpu").querySelector("[data-facts]")).toHaveTextContent("Allocated6 / 16 vCPU");
  expect(line("mem").querySelector("[data-facts]")).toHaveTextContent("Allocated10 GiB / 64 GiB");
  expect(
    await within(nodeCard).findByRole("img", { name: "CPU over the last hour, now 41 %" }),
  ).toBeVisible();
  expect(within(nodeCard).getByRole("img", { name: /^Memory .* now 63 %$/ })).toBeVisible();
  // VM이 없는 노드도 한 줄(오프라인 표시) — 할당은 VM 목록으로(옛 서버), 사용은 모름
  const b = within(table).getByRole("row", { name: /Node node-b/ });
  expect(b).toHaveTextContent("Offline");
  expect(b).toHaveTextContent("No VMs");
  expect(b).toHaveTextContent("Allocated 0 / 8 vCPU (0 running)");
  // 그 아래 줄이 그 노드의 VM(정렬 순), 노드는 이름 순
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map((r) => r.textContent?.slice(0, 12))).toEqual([
    expect.stringContaining("node-a"),
    expect.stringContaining("db"),
    expect.stringContaining("old"),
    expect.stringContaining("node-b"),
  ]);
  await expectNoAxeViolations(container);
  // 노드 하나를 고르면 그 노드만(사용자별로 기억)
  const nodes = within(card).getByRole("radiogroup", { name: "Node" });
  expect(
    within(nodes)
      .getAllByRole("radio")
      .map((r) => r.textContent),
  ).toEqual(["All nodes", "node-a", "node-b"]);
  expect(within(nodes).getByRole("radio", { name: "All nodes" })).toBeChecked();
  await user.click(within(nodes).getByRole("radio", { name: "node-b" }));
  expect(within(table).queryByRole("row", { name: /Node node-a/ })).toBeNull();
  expect(within(table).getByRole("row", { name: /Node node-b/ })).toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.vmUsageNode`)).toBe("n2");
  unmount();
  renderPage(<DashboardPage />);
  const again = await screen.findByRole("region", { name: "VM usage" });
  expect(within(again).getByRole("radio", { name: "By node" })).toBeChecked();
  expect(await within(again).findByRole("radio", { name: "node-b" })).toBeChecked();
  // 고른 노드의 VM은 전체 보기만큼(8)
  expect(again).toHaveTextContent("top 8 VMs per node");
});

// 디스크 사용 정확히(실험실 svc01·svc02 모양): 한 파일시스템의 풀 여럿은 디스크 하나로 한 번 세고, 사용은 VM 디스크 실제 사용과
// 그 외(운영체제·이미지·백업)로 나눈다. 백업 풀이 VM 디스크와 같은 디스크면 조용히 말한다. VM 줄의 디스크 칸은 실제 사용 /
// 할당(%) · I/O, 노드 줄은 그 노드 VM 디스크의 합과 노드의 디스크.
it("counts pools on one disk once and splits disk use on the home cards, node cards and VM rows", async () => {
  const a = { ...SVC01, id: "n1", node: "node-a" };
  const b = { ...SVC02, id: "n2", node: "node-b" };
  home({ capacity: { ...LAB, nodes: [a, b] } });
  const db = vm("db", "running", {
    spec: { ...DB.spec, disks: [{ volume: "root", bus: "virtio-blk" }] },
    status: DB.status,
  });
  mockLists({
    node: [NODE_A, NODE_B],
    vm: [db, OLD],
    volume: [
      {
        id: "v1",
        name: "root",
        revision: 1,
        labels: {},
        spec: { pool: "local", size_bytes: 2 * 1024 ** 3, format: "qcow2" },
        status: {
          phase: "ready",
          allocated_bytes: 1.2 * 1024 ** 3,
          allocated_at: Date.UTC(2026, 11, 3, 7, 0, 0),
          attached_to: null,
          node: "n1",
        },
      },
    ],
  });
  const user = userEvent.setup();
  const { container } = renderPage(<DashboardPage />);
  // 홈 스토리지 카드: 디스크 둘(풀 다섯)의 합, 사용 = VM 디스크 + 그 외, 백업 주의
  await waitFor(() =>
    expect(container.querySelector('[data-resource-card="disk"]')).toHaveTextContent(
      "77.2 GiB (2 disk(s), 5 pools share)",
    ),
  );
  const res = container.querySelector<HTMLElement>('[data-resource-card="disk"]')!;
  expect(res).toHaveTextContent("16 %used");
  expect(res).toHaveTextContent("VM disks actual use1.2 GiB");
  expect(res).toHaveTextContent("Other (OS, images, backups)10.8 GiB");
  expect(within(res).getByText(/^Backups are on the same disk as VM disks/)).toBeVisible();
  // 노드 카드: 디스크 하나(풀 셋 공유) — 3배가 아니다
  const card = await screen.findByRole("group", { name: "node-a" });
  const io = card.querySelector<HTMLElement>('[data-resource-line="io"] [data-facts]')!;
  expect(io).toHaveTextContent(
    "Capacity38.6 GiB (1 disk(s), 3 pools share)Allocated2.1 GiBVM disks1.2 GiBOther4.8 GiB",
  );
  expect(io.querySelector("[data-backups-shared]")).not.toBeNull();
  // VM 줄: 디스크 칸은 실제 사용 / 할당(%) · I/O, 막대는 사용 ÷ 할당
  const table = await screen.findByRole("table", { name: "VM usage" });
  const row = await within(table).findByRole("row", { name: /db/ });
  await waitFor(() => expect(row).toHaveTextContent("1.2 GiB/ 2 GiB (60 %)· I/O 3 KiB/s"));
  // 노드별: 노드 줄은 그 노드 VM 디스크의 합과 노드의 디스크(한 번)
  await user.click(screen.getByRole("radio", { name: "By node" }));
  const head = await within(await screen.findByRole("table", { name: "VM usage" })).findByRole(
    "row",
    { name: /Node node-a/ },
  );
  const disk = head.querySelector<HTMLElement>("[data-host-disk]")!;
  await waitFor(() => expect(disk).toHaveTextContent("1.2 GiB/ 2.1 GiB (57 %)· I/O"));
  expect(disk).toHaveTextContent("Disk 6 GiB / 38.6 GiB (1 disk(s), 3 pools share)");
  expect(within(disk).getByRole("img", { name: /^Backups are on the same disk/ })).toBeVisible();
  await expectNoAxeViolations(container);
});

// 계획 86-5: 오버커밋 한도가 있으면 노드 카드의 할당 = 켜기로 된 VM ÷ 할당 가능(물리 × 배율), 넘으면 "초과" 꼬리표와 문제 칩
it("shows the allocatable limit on node cards, this node's ratio and an over tag", async () => {
  home({
    capacity: {
      ...CAPACITY,
      nodes: [
        { ...CAP_A, limits: limits({ vcpus_defined: 40 }) },
        {
          ...CAP_B,
          storage: [],
          memory: { ...CAP_B.memory, overcommit: 0.5 },
          limits: limits({
            source: "node",
            cpu_pct: 800,
            vcpus_allocatable: 64,
            vcpus_committed: 70,
            over_cpu: true,
          }),
        },
      ],
    },
  });
  const { container } = renderPage(<DashboardPage />);
  const a = await screen.findByRole("group", { name: "node-a" });
  const facts = (card: HTMLElement, r: string) =>
    card.querySelector<HTMLElement>(`[data-resource-line="${r}"] [data-facts]`)!;
  // ×2.5 넘는 옛 "할당"(있는 모든 VM ÷ 스레드)이 아니라 한도 줄, 만든 VM 전체가 넘으면 한 줄 더
  expect(facts(a, "cpu")).toHaveTextContent(
    "Allocated3 / 32 vCPU8 physical × 4· all VMs 40 vCPU — over if all start",
  );
  expect(facts(a, "mem")).toHaveTextContent("Allocated4 GiB / 16 GiB16 GiB physical × 1");
  expect(facts(a, "cpu").querySelector("[data-over]")).toBeNull();
  const b = screen.getByRole("group", { name: "node-b" });
  expect(facts(b, "cpu")).toHaveTextContent("Allocated70 / 64 vCPUOver");
  expect(facts(b, "cpu")).toHaveTextContent("8 physical · this node ×8");
  expect(facts(b, "cpu").querySelector("[data-over]")).toHaveAttribute(
    "title",
    expect.stringMatching(/only new starts are blocked/),
  );
  // 문제 칩도 서버의 넘침을 따른다(메모리 ×1.5였던 옛 판정이 아니라)
  expect(within(b).getByText("Attention")).toBeInTheDocument();
  // VM별 사용량 노드별: 노드 줄의 할당·고정도 할당 가능(물리 × 배율)
  await userEvent.setup().click(screen.getByRole("radio", { name: "By node" }));
  const head = await within(await screen.findByRole("table", { name: "VM usage" })).findByRole(
    "row",
    { name: /Node node-a/ },
  );
  expect(head).toHaveTextContent("32 vCPU");
  expect(head).toHaveTextContent(/Allocatable · 8 physical × 4/);
  await expectNoAxeViolations(container);
});
