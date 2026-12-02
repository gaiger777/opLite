// 클러스터 대시보드: 상태 띠(쿼럼 셈·장애 대비·보호 타일), 자원 줄(네 카드와 큰 차트 대화상자), 최근 작업의 상대 시각.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { quorumOf } from "@/dashboard/HealthStrip";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { REPORT } from "@/test/capacity";
import { backup, backupJob, NODE, task, vm } from "@/test/fixtures";
import { CAPACITY } from "@/test/physical";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

beforeEach(() => localStorage.clear());

const cluster = () =>
  http.get(apiUrl("/cluster"), () =>
    HttpResponse.json({
      name: "lab",
      ca_fingerprint: "x",
      leader: "n1",
      node: "n1",
      members: [
        {
          id: "n1",
          name: "node-a",
          cluster_address: "a",
          cluster_addresses: ["a"],
          online: true,
          voter: true,
        },
      ],
    }),
  );

it("counts the voters a cluster can still lose before it stops", () => {
  const members = (
    online: number,
    total: number,
    extra: { voter: boolean; online: boolean }[] = [],
  ) => [
    ...Array.from({ length: total }, (_, i) => ({ voter: true, online: i < online })),
    ...extra,
  ];
  expect(quorumOf(members(3, 3))).toEqual({ voters: 3, online: 3, held: true, spare: 1 });
  expect(quorumOf(members(2, 3))).toEqual({ voters: 3, online: 2, held: true, spare: 0 });
  expect(quorumOf(members(1, 3))).toEqual({ voters: 3, online: 1, held: false, spare: 0 });
  // 2대 클러스터는 한 대도 잃을 수 없고, 반만 남으면 과반이 아니다
  expect(quorumOf(members(2, 2))).toMatchObject({ held: true, spare: 0 });
  expect(quorumOf(members(1, 2))).toMatchObject({ held: false });
  expect(quorumOf(members(5, 5))).toMatchObject({ spare: 2 });
  // 투표하지 않는 멤버(관찰 노드)는 세지 않는다
  expect(quorumOf(members(2, 3, [{ voter: false, online: true }]))).toMatchObject({
    voters: 3,
    online: 2,
  });
});

it("shows failure readiness and backup protection as status tiles", async () => {
  const web = vm("web", "running");
  const now = Math.floor(Date.now() / 1000);
  const made = (n: number, phase: "ready" | "failed", created_at: number) =>
    backup(`b${n}`, web, n, { status: { phase, created_at } });
  mockLists({
    node: [NODE],
    vm: [web],
    "backup-job": [backupJob("nightly", 1)],
    backup: [
      made(1, "ready", now - 3600),
      made(2, "failed", now - 7200),
      // 어제보다 오래된 백업은 세지 않는다
      made(3, "failed", now - 3 * 24 * 3600),
    ],
  });
  server.use(
    cluster(),
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
  );
  renderPage(<DashboardPage />);
  const health = await screen.findByRole("region", { name: "Cluster health" });
  const ha = await within(health).findByRole("group", { name: "Failure readiness (HA)" });
  await waitFor(() => expect(ha).toHaveAttribute("data-tone", "danger"));
  expect(
    within(ha).getByRole("link", {
      name: "Failure readiness (HA): N+1 short · 1 VM can't start if node-b fails",
    }),
  ).toHaveAttribute("href", "/capacity-planning?tab=ha");
  const protection = await within(health).findByRole("group", { name: "Protection (backup)" });
  // 지난 24시간에 실패한 백업이 있으면 주의
  expect(protection).toHaveAttribute("data-tone", "warning");
  expect(
    within(protection).getByRole("link", {
      name: "Protection (backup): 1 schedule · 24 h: 1 ok · 1 failed",
    }),
  ).toHaveAttribute("href", "/backups");
});

it("warns when VMs have no backup schedule and leaves the HA tile neutral before a verdict", async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  server.use(cluster());
  renderPage(<DashboardPage />);
  const protection = await screen.findByRole("group", { name: "Protection (backup)" });
  expect(protection).toHaveAttribute("data-tone", "warning");
  expect(within(protection).getByRole("link", { name: /No schedule/ })).toHaveAttribute(
    "href",
    "/backup-jobs",
  );
  const ha = await screen.findByRole("group", { name: "Failure readiness (HA)" });
  await waitFor(() => expect(ha).toHaveTextContent("No verdict"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  // 판정 없는 타일은 전체 상태에 넣지 않는다 — 백업 하나만 주의
  expect(
    await screen.findByRole("button", { name: "Cluster state Warning — show 1 reasons" }),
  ).toBeInTheDocument();
});

it("shows CPU, memory, storage and network now with a trend, and opens the large chart", async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(CAPACITY)),
    http.get(apiUrl("/metrics/cluster"), () =>
      HttpResponse.json({
        tier: "raw5s",
        step_ms: 5000,
        start: 1_800_000_000_000,
        columns: {
          cpu: { avg: [10, 30, null] },
          mem_used: { avg: [4096, 8192, 8192] },
          mem_total: { avg: [16384, 16384, 16384] },
          disk_read: { avg: [1024, 2048, 0] },
          disk_write: { avg: [1024, 0, 0] },
          net_rx: { avg: [1024, 1024, 1024] },
          net_tx: { avg: [0, 1024, 3072] },
        },
        nodes: [],
        node_count: 1,
        top: [],
        pools: [],
        unreachable: ["node-c"],
        unsupported: [],
      }),
    ),
    http.get(apiUrl("/metrics/nodes"), () =>
      HttpResponse.json({
        nodes: [{ node: "n1", samples: [{ t: 6000, net_rx_bps: 2048, net_tx_bps: 1024 }] }],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  const { container } = renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const cpu = within(row).getByRole("group", { name: "CPU" });
  await waitFor(() => expect(cpu).toHaveTextContent("25 %used"));
  expect(within(cpu).getByRole("meter", { name: "CPU Allocated" })).toHaveAttribute(
    "aria-valuetext",
    "Allocated 75 %, 24 / 32 vCPU",
  );
  expect(
    await within(cpu).findByRole("img", { name: "CPU over the last hour, now 30 %" }),
  ).toBeInTheDocument();
  expect(cpu).toHaveTextContent("avg 20 % · max 30 %");
  const memory = within(row).getByRole("group", { name: "Memory" });
  expect(memory).toHaveTextContent("38 %used · 36 GiB / 96 GiB");
  expect(memory).toHaveTextContent("Allocated60 GiB / 96 GiB");
  expect(memory).toHaveTextContent("avg 6.7 GiB · max 8 GiB");
  const storage = within(row).getByRole("group", { name: "Storage" });
  expect(storage).toHaveTextContent("18 %used · 195 GiB / 1.1 TiB");
  expect(storage).toHaveTextContent("Allocated450 GiB / 1.1 TiB");
  // 스토리지 카드의 추세는 디스크 I/O(읽기 + 쓰기)
  expect(storage).toHaveTextContent("Disk I/O · avg 1.3 KiB/s · max 2 KiB/s");
  // 네트워크 지금 값은 노드 5초 지표의 합
  const network = within(row).getByRole("group", { name: "Network" });
  await waitFor(() => expect(network).toHaveTextContent("3 KiB/s"));
  expect(network).toHaveTextContent("Received 2 KiB/s · , ↑ Sent 1 KiB/s");
  expect(network).toHaveTextContent("avg 2.3 KiB/s · max 4 KiB/s");
  expect(row).toHaveTextContent("Not included: node-c (did not answer).");
  await expectNoAxeViolations(container);

  // 카드 제목을 누르면 그 지표의 큰 차트(평균·최대·최소 표) — 옛 "클러스터 부하" 위젯의 숫자가 한 번에 닿는다
  await userEvent.click(
    within(memory).getByRole("button", { name: "Memory, open the large chart" }),
  );
  const dialog = await screen.findByRole("dialog", { name: "Cluster load" });
  const legend = await within(dialog).findByRole("table", { name: "Memory summary" });
  expect(within(legend).getByRole("row", { name: /^Used/ })).toHaveTextContent(
    "Used6.7 GiB8 GiB4 GiB",
  );
});

it("says how long ago a recent task ran, with the time on hover", async () => {
  const web = vm("web", "running");
  // UUIDv7의 앞 48비트가 만든 시각(ms)
  const id = (ms: number) => {
    const hex = ms.toString(16).padStart(12, "0");
    return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-000000000001`;
  };
  mockLists({
    node: [NODE],
    vm: [web],
    task: [
      {
        ...task(id(Date.now() - 5 * 60_000), "vm-start", web.id),
        status: { state: "succeeded", error: null },
      },
      {
        ...task(id(Date.now() - 5_000), "vm-stop", web.id),
        status: { state: "succeeded", error: null },
      },
    ],
  });
  server.use(cluster());
  renderPage(<DashboardPage />);
  const list = await screen.findByRole("list", { name: "Recent tasks" });
  const start = (await within(list).findByRole("link", { name: "Start web" })).closest("li")!;
  const time = start.querySelector("time")!;
  expect(time).toHaveTextContent("5 min. ago");
  expect(time.title).not.toBe("");
  expect(within(list).getAllByRole("listitem")[0]).toHaveTextContent("just now");
});
