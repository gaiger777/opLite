import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { WIDGETS, writeLayout } from "@/dashboard/layout";
import { DashboardPage } from "@/pages/DashboardPage";
import { NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const GIB = 1024 ** 3;

const DIGEST = {
  tier: "raw5s",
  step_ms: 30_000,
  start: 1_800_000_000_000,
  columns: {
    cpu: { avg: [10, 30, null] },
    mem_used: { avg: [4096, 4096, 4096] },
    mem_total: { avg: [16384, 16384, 16384] },
  },
  nodes: [
    {
      node: "n1",
      name: "node-a",
      cpus: 8,
      avg: {
        cpu: 25.5,
        mem_used: 4096,
        mem_total: 16384,
        disk_read: 1024,
        disk_write: 1024,
        net_rx: null,
        net_tx: null,
      },
      cpu: [20, 30, null],
    },
  ],
  node_count: 30,
  top: [{ vm: "v1", name: "web", node: "node-a", cpu: 87.25, mem_rss: 2048 }],
  pools: [
    { pool: "p1", name: "fast", shared: false, used_bytes: 90 * GIB, total_bytes: 100 * GIB },
    { pool: "p2", name: "bulk", shared: true, used_bytes: 10 * GIB, total_bytes: 100 * GIB },
  ],
  unreachable: ["node-c"],
  unsupported: [],
  skewed: ["node-d"],
};

const ALERT = {
  rule: "r1",
  rule_name: "cpu-hot",
  severity: "critical",
  condition: "node_metric",
  subject: { kind: "node", id: "n1", name: "node-a", node: "node-a" },
  state: "firing",
  since: 1_800_000_000_000,
  value: 97.123,
  threshold: 90,
};

// 노드 부하·풀·용량 위젯은 섞인 판 클러스터의 홈에만 있다(계획 75 — 새 홈은 할당·사용 표가 맡는다). 풀·클러스터 차트는
// 기본 프리셋에서 꺼져 있어 모든 위젯을 켜 둔다(계획 80-5 화면 구성).
beforeEach(() => {
  writeLayout(ADMIN.user, { order: [...WIDGETS], hidden: [], place: {} });
  server.use(
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({ code: "cluster_upgrading", message: "upgrading" }, { status: 409 }),
    ),
  );
});

function cluster() {
  return http.get(apiUrl("/cluster"), () =>
    HttpResponse.json({ name: "lab", ca_fingerprint: "x", leader: "n1", node: "n1", members: [] }),
  );
}

it("shows cluster charts, node load, top VMs, pools and alerts", async () => {
  const ranges: (string | null)[] = [];
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  server.use(
    cluster(),
    http.get(apiUrl("/metrics/cluster"), ({ request }) => {
      ranges.push(new URL(request.url).searchParams.get("range"));
      return HttpResponse.json(DIGEST);
    }),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          ALERT,
          {
            ...ALERT,
            rule_name: "default-vm-failed",
            severity: "warning",
            condition: "vm_failed",
            subject: { kind: "vm", id: "v1", name: "web", node: "node-a" },
            value: undefined,
            threshold: undefined,
            clear_since: 1_800_000_060_000,
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<DashboardPage />);

  // 활성 경보: 심각도 칩, 대상, 경보 화면 링크
  const alerts = await screen.findByRole("region", { name: "Active alerts" }, { timeout: 3000 });
  const list = await within(alerts).findByRole("list", { name: "Active alerts" });
  const items = within(list).getAllByRole("listitem");
  expect(items[0]).toHaveTextContent("Critical");
  expect(items[0]).toHaveTextContent("cpu-hot");
  // 기본 안전 규칙은 규칙 이름 대신 조건 종류의 말
  expect(items[1]).toHaveTextContent("VM failed");
  expect(items[1]).not.toHaveTextContent("default-vm-failed");
  expect(items[1]).toHaveTextContent("vm/web@node-a");
  expect(items[1]).toHaveTextContent("Clearing");
  expect(within(alerts).getByRole("link", { name: "View all alerts" })).toHaveAttribute(
    "href",
    "/alerts",
  );

  // 풀: 80 %부터 주의(글과 색), 95 %부터 위험
  const pools = screen.getByRole("region", { name: "Storage pool usage" });
  const fast = await within(pools).findByRole("meter", { name: "fast Used" });
  expect(fast).toHaveAttribute("aria-valuenow", "90");
  expect(fast).toHaveAttribute("aria-valuetext", expect.stringMatching(/^Used 90 %, .+, Warning$/));
  expect(fast).toHaveAttribute("data-level", "warn");
  expect(within(fast).getByText("Warning")).toBeInTheDocument();
  expect(within(pools).getByRole("meter", { name: "bulk Used" })).toHaveAttribute(
    "data-level",
    "ok",
  );

  // 클러스터 차트: AVG 열에서 셈한 요약
  const load = screen.getByRole("region", { name: "Cluster load" });
  expect(
    within(load).getByRole("img", {
      name: "CPU, last 1 hour: CPU average 20 %, max 30 %, min 10 %",
    }),
  ).toBeInTheDocument();
  expect(
    within(load).getByText("Not included: node-c (did not answer), node-d (clock is off)."),
  ).toBeInTheDocument();

  // 노드 줄: 상세 링크, 20개만 보였다는 안내
  const nodes = screen.getByRole("table", { name: "Node load" });
  expect(within(nodes).getByRole("link", { name: "node-a" })).toHaveAttribute(
    "href",
    "/nodes/node-a",
  );
  expect(within(nodes).getByRole("row", { name: /node-a/ })).toHaveTextContent(
    "25.5 %8 cores4 GiB / 16 GiB2 KiB/s—",
  );
  expect(screen.getByText("Showing the 1 busiest of 30 nodes.")).toBeInTheDocument();

  // 상위 VM(범위 평균 CPU 순): VM별 사용량 표의 할당 열은 그대로, 사용은 업그레이드 뒤(리뷰 1 중요 4)
  const top = await screen.findByRole("table", { name: "VM usage" });
  expect(within(top).getByRole("link", { name: "web" })).toHaveAttribute(
    "href",
    "/vms/web?tab=monitor",
  );
  expect(within(top).getByRole("row", { name: /web/ })).toHaveTextContent("Node needs upgrade");

  // 범위는 차트마다 따로다(대시보드 2차) — 클러스터 부하 카드의 고르기를 바꾸면 그 카드가 그 범위로 다시 읽는다.
  await userEvent.click(
    within(within(load).getByRole("radiogroup", { name: "Cluster load chart range" })).getByRole(
      "radio",
      { name: "1mo" },
    ),
  );
  expect(await within(load).findByRole("img", { name: /^CPU, last 1 month:/ })).toBeInTheDocument();
  // (늦게 읽는 위젯이 따로 붙으면 같은 범위를 한 번 더 읽을 수 있다 — 범위만 본다.)
  expect([...new Set(ranges)].sort()).toEqual(["hour", "month"]);
});

it("does not raise alerts as toasts", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [ALERT], unreachable: [], unsupported: [] }),
    ),
  );
  renderPage(<DashboardPage />);
  const alerts = await screen.findByRole("region", { name: "Active alerts" }, { timeout: 3000 });
  expect(await within(alerts).findByText("cpu-hot")).toBeInTheDocument();
  // sonner 알림이 없다(종 서랍이 맡는다).
  expect(document.querySelector("[data-sonner-toast]")).toBeNull();
});

it("says when there are no alerts, pools or history", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(cluster());
  renderPage(<DashboardPage />);
  expect(await screen.findByText("No active alerts.")).toBeInTheDocument();
  expect(await screen.findByText("No storage pools.")).toBeInTheDocument();
  expect(screen.getByText("No node has metrics history yet.")).toBeInTheDocument();
  expect(await screen.findByText("No VMs you can see.")).toBeInTheDocument();
});
