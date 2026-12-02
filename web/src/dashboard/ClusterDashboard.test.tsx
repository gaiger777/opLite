// 클러스터 대시보드: 상태 띠(쿼럼 셈·장애 대비·보호 타일), 자원 줄(네 카드와 큰 차트 대화상자), 최근 작업의 상대 시각.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { quorumOf } from "@/dashboard/HealthStrip";
import { usedPct } from "@/dashboard/ResourcesWidget";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { REPORT } from "@/test/capacity";
import { backup, backupJob, NODE, task, vm } from "@/test/fixtures";
import { CAPACITY } from "@/test/physical";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

beforeEach(() => localStorage.clear());

const member = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: id,
  cluster_address: "a",
  cluster_addresses: ["a"],
  online: true,
  voter: true,
  ...extra,
});

const cluster = (members: unknown[] = [member("n1", { name: "node-a" })]) =>
  http.get(apiUrl("/cluster"), () =>
    HttpResponse.json({ name: "lab", ca_fingerprint: "x", leader: "n1", node: "n1", members }),
  );

/** UUIDv7의 앞 48비트가 만든 시각(ms) */
const v7 = (ms: number, tail = "000000000001") => {
  const hex = ms.toString(16).padStart(12, "0");
  return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${tail}`;
};

/** 판정 "충족" */
const READY_OK = {
  stale: false,
  readiness: {
    level: "ok",
    spare_mib: 4096,
    nodes: [{ node: "n1", name: "node-a", level: "ok", ha_vms: 1, moves: 1, spare_mib: 4096 }],
  },
};

/** 켜진 경보 규칙 하나(없으면 경보 타일은 "규칙 꺼짐") */
const rules = (enabled = true) =>
  http.get(apiUrl("/alert-rules"), () =>
    HttpResponse.json({
      revision: 1,
      items: [
        {
          id: "r1",
          name: "cpu-hot",
          revision: 1,
          labels: {},
          spec: {
            enabled,
            condition: { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
            for_secs: 300,
            severity: "critical",
            targets: [],
            repeat_secs: 0,
            send_resolved: true,
          },
          status: {},
        },
      ],
    }),
  );

const alertsOf = (alerts: unknown[], unreachable: string[] = []) =>
  http.get(apiUrl("/alerts"), () => HttpResponse.json({ alerts, unreachable, unsupported: [] }));

const CRITICAL = {
  rule: "r1",
  rule_name: "cpu-hot",
  severity: "critical",
  state: "firing",
  since: 1,
  condition: "node_metric",
  subject: { kind: "node", id: "n1", name: "node-a" },
};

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
  mockLists({
    node: [NODE],
    vm: [web],
    "backup-job": [backupJob("nightly", 1)],
    backup: [
      backup("b1", web, 1, { status: { phase: "ready", created_at: now - 3600 } }),
      // 실패한 백업은 서버가 만든 시각을 적지 않는다 — id(UUIDv7)의 시각으로 센다
      {
        ...backup("b2", web, 2, { status: { phase: "failed", created_at: null } }),
        id: v7(Date.now() - 2 * 3600_000),
      },
      // 어제보다 오래된 실패(옛 id)는 세지 않는다
      backup("b3", web, 3, { status: { phase: "failed", created_at: null } }),
      backup("b4", web, 4, { status: { phase: "ready", created_at: now - 3 * 24 * 3600 } }),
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
  await waitFor(() => expect(protection).toHaveAttribute("data-tone", "warning"));
  expect(within(protection).getByRole("link", { name: /No schedule/ })).toHaveAttribute(
    "href",
    "/backup-jobs",
  );
  const ha = await screen.findByRole("group", { name: "Failure readiness (HA)" });
  await waitFor(() => expect(ha).toHaveTextContent("No verdict"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  // 판정 없는 타일은 전체 상태에 넣지 않는다 — 백업 하나만 주의
  expect(
    await screen.findByRole("button", { name: "Cluster state Warning — show 1 reason" }),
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
  const opener = within(memory).getByRole("button", { name: "Memory, open the large chart" });
  await userEvent.click(opener);
  const dialog = await screen.findByRole("dialog", { name: "Cluster Memory" });
  // 큰 차트도 머리에 통계 한 줄, 요약 표는 "표로 보기"로(계획 85 — 차트마다 같은 모양)
  await userEvent.click(
    await within(dialog).findByRole("button", { name: "Show Memory as a table" }),
  );
  const legend = await within(dialog).findByRole("table", { name: "Memory summary" });
  expect(within(legend).getByRole("row", { name: /^Used/ })).toHaveTextContent(
    "Used6.7 GiB8 GiB4 GiB",
  );
  // 닫으면 연 카드 제목으로 포커스가 돌아간다
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(opener).toHaveFocus();
});

it("says exactly when a recent task ran, with the full date on hover", async () => {
  const web = vm("web", "running");
  const id = (ms: number) => v7(ms);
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
  // 정확한 시각(`12-02 20:41:07`) — "5분 전"·"방금" 같은 상대 낱말을 쓰지 않는다. 긴 날짜는 풍선에.
  expect(time).toHaveTextContent(/^\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  expect(time.className).toContain("tabular-nums");
  expect(time.title).not.toBe("");
  expect(list).not.toHaveTextContent(/ago|just now/);
});

it("warns when a cluster with every voter online cannot lose one, but not for a single node", async () => {
  mockLists({ node: [NODE], vm: [] });
  // 위트니스 없는 2대: 쿼럼은 지키지만 한 대만 멈춰도 멈춘다
  server.use(cluster([member("n1", { name: "node-a" }), member("n2")]));
  const two = renderPage(<DashboardPage />);
  let quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveAttribute("data-tone", "warning"));
  expect(quorum).toHaveTextContent(
    "No failure headroom2/2 voters online · leader node-aone stopped node stops it · add a witness",
  );
  // 멤버 표와 위트니스 설명이 있는 클러스터 화면으로
  expect(within(quorum).getByRole("link")).toHaveAttribute("href", "/cluster");
  two.unmount();

  // 3대(위트니스 포함)면 한 대를 더 견딘다
  server.use(cluster([member("n1"), member("n2"), member("w", { witness: true })]));
  const three = renderPage(<DashboardPage />);
  quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveAttribute("data-tone", "success"));
  expect(quorum).toHaveTextContent("tolerates 1 more failure");
  three.unmount();

  server.use(cluster());
  renderPage(<DashboardPage />);
  quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveAttribute("data-tone", "success"));
  expect(quorum).toHaveTextContent("Single node1/1 voters online · leader node-a");
});

/** 모든 타일이 정상인 한 대짜리 클러스터(판정만 바꿔 가며 본다) */
function healthy(readiness: Parameters<typeof http.get>[1]) {
  mockLists({ node: [NODE], vm: [vm("web", "running")], "backup-job": [backupJob("nightly", 1)] });
  server.use(cluster(), rules(), http.get(apiUrl("/ha/readiness"), readiness));
}

const pill = () => document.querySelector("[data-health]");

it("says healthy only when every tile is known and fine", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  renderPage(<DashboardPage />);
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
  expect(pill()).toHaveTextContent("Healthy");
});

it("says checking while a tile is still loading, never healthy or critical", async () => {
  healthy(() => new Promise<never>(() => {}));
  renderPage(<DashboardPage />);
  const ha = await screen.findByRole("group", { name: "Failure readiness (HA)" });
  expect(ha).toHaveTextContent("Loading…");
  // 다른 타일이 모두 정상이 된 뒤에도 "확인 중"
  await waitFor(() =>
    expect(screen.getByRole("group", { name: "Protection (backup)" })).toHaveAttribute(
      "data-tone",
      "success",
    ),
  );
  expect(pill()).toHaveAttribute("data-health", "checking");
  expect(pill()).toHaveTextContent("Checking");
});

it("says partly unknown when a tile failed to load, and keeps the tile with its error", async () => {
  healthy(() => HttpResponse.json({ code: "internal", message: "boom" }, { status: 500 }));
  renderPage(<DashboardPage />);
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "partial"), {
    timeout: 4000,
  });
  expect(pill()).toHaveTextContent("Partly unknown");
  expect(screen.getByRole("group", { name: "Failure readiness (HA)" })).toHaveAttribute(
    "data-tone",
    "neutral",
  );
});

it("leaves out the HA tile only on a mixed-version cluster", async () => {
  healthy(() => HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 }));
  renderPage(<DashboardPage />);
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
  expect(screen.queryByRole("group", { name: "Failure readiness (HA)" })).toBeNull();
});

it("treats an empty member list as unknown, not as lost quorum", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  server.use(cluster([]));
  renderPage(<DashboardPage />);
  const quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveTextContent("UnknownMembers are not known yet"));
  expect(quorum).toHaveAttribute("data-tone", "neutral");
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "partial"));
});

it("shows the quorum and the leader as unknown when the cluster cannot be read again", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  const { queryClient } = renderPage(<DashboardPage />);
  const quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveTextContent("Single node"));
  expect(screen.getByText(/^leader node-a/)).toBeInTheDocument();
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ code: "internal", message: "boom" }, { status: 500 }),
    ),
  );
  await queryClient.refetchQueries({ queryKey: ["cluster"] });
  await waitFor(() => expect(quorum).toHaveTextContent("UnknownCould not read the cluster again"));
  expect(quorum).toHaveAttribute("data-tone", "neutral");
  // 이름은 그대로, 리더는 옛 값을 말하지 않는다
  expect(screen.getByRole("heading", { level: 1, name: "lab cluster" })).toBeInTheDocument();
  expect(screen.getByText(/^leader unknown/)).toBeInTheDocument();
  expect(pill()).toHaveAttribute("data-health", "partial");
});

it("lets a click on the nodes tile through unless it lands on the hardware chip", async () => {
  const down = { ...NODE, id: "n2", name: "node-b", status: { ...NODE.status, online: false } };
  mockLists({ node: [NODE, down], vm: [] });
  server.use(cluster());
  renderPage(<DashboardPage />);
  const nodes = await screen.findByRole("group", { name: "Nodes" });
  await waitFor(() => expect(nodes).toHaveTextContent("1 offline"));
  // 하드웨어 칩이 없으면 타일 안에 따로 눌리는 것이 없다(타일 링크 하나)
  expect(within(nodes).getAllByRole("link")).toHaveLength(1);
});

it("reads the cluster again on an interval (members and the leader have no watch)", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let hits = 0;
    healthy(() => HttpResponse.json(READY_OK));
    server.use(
      http.get(apiUrl("/cluster"), () => {
        hits += 1;
        return HttpResponse.json({
          name: "lab",
          ca_fingerprint: "x",
          leader: "n1",
          node: "n1",
          members: [member("n1")],
        });
      }),
    );
    renderPage(<DashboardPage />);
    await waitFor(() => expect(hits).toBe(1));
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(() => expect(hits).toBeGreaterThan(1));
  } finally {
    vi.useRealTimers();
  }
});

it("keeps quorum with one of three voters down, as a warning", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  server.use(
    cluster([member("n1", { name: "node-a" }), member("n2"), member("n3", { online: false })]),
  );
  renderPage(<DashboardPage />);
  const quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveAttribute("data-tone", "warning"));
  expect(quorum).toHaveTextContent(
    "Quorum held2/3 voters online · leader node-aone more stopped voter stops it",
  );
});

it("says HA is off when no node can take HA VMs: neutral, not unknown and not met", async () => {
  healthy(() =>
    HttpResponse.json({ stale: false, readiness: { level: "ok", spare_mib: 0, nodes: [] } }),
  );
  renderPage(<DashboardPage />);
  const ha = await screen.findByRole("group", { name: "Failure readiness (HA)" });
  await waitFor(() => expect(ha).toHaveTextContent("HA offno node has fencing set up"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  // 모름이 아니다 — 다른 타일이 모두 정상이면 전체 상태는 정상
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
});

it("says partly unknown for a stale HA verdict", async () => {
  healthy(() => HttpResponse.json({ ...READY_OK, stale: true }));
  renderPage(<DashboardPage />);
  const ha = await screen.findByRole("group", { name: "Failure readiness (HA)" });
  await waitFor(() => expect(ha).toHaveTextContent("No verdictThe last verdict is old"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "partial"));
});

it("says the alert rules are off instead of a quiet zero", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  server.use(rules(false));
  renderPage(<DashboardPage />);
  const alerts = await screen.findByRole("group", { name: "Alerts firing" });
  await waitFor(() => expect(alerts).toHaveTextContent("Rules offNo alert rule is turned on"));
  expect(alerts).toHaveAttribute("data-tone", "neutral");
  expect(within(alerts).getByRole("link")).toHaveAttribute("href", "/alerts?tab=rules");
  // 정상도 모름도 아니다 — 전체 상태를 막지 않는다
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
});

it("marks the alerts tile unknown when nodes did not answer", async () => {
  healthy(() => HttpResponse.json(READY_OK));
  server.use(alertsOf([], ["node-c"]));
  renderPage(<DashboardPage />);
  const alerts = await screen.findByRole("group", { name: "Alerts firing" });
  await waitFor(() =>
    expect(alerts).toHaveTextContent("00 critical · 0 warning1 node did not answer"),
  );
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "partial"));
});

it("turns the pill critical for a critical alert, even while another tile is loading", async () => {
  healthy(() => new Promise<never>(() => {}));
  server.use(alertsOf([CRITICAL]));
  renderPage(<DashboardPage />);
  const alerts = await screen.findByRole("group", { name: "Alerts firing" });
  await waitFor(() => expect(alerts).toHaveAttribute("data-tone", "danger"));
  expect(screen.getByRole("group", { name: "Failure readiness (HA)" })).toHaveTextContent(
    "Loading…",
  );
  expect(
    await screen.findByRole("button", { name: "Cluster state Critical — show 1 reason" }),
  ).toBeInTheDocument();
  expect(pill()).toHaveAttribute("data-health", "danger");
});

it("counts suspicious and failed-verification backups as a warning", async () => {
  const web = vm("web", "running");
  const now = Math.floor(Date.now() / 1000);
  const suspicion = {
    at: now,
    reason: "entropy",
    change: 0.9,
    ratio: 1,
    baseline_change: 0.1,
    baseline_ratio: 2,
  };
  mockLists({
    node: [NODE],
    vm: [web],
    "backup-job": [backupJob("nightly", 1)],
    backup: [
      backup("b1", web, 1, { status: { phase: "ready", created_at: now - 60, suspicion } }),
      // 오탐으로 표시한 의심은 세지 않는다
      backup("b2", web, 2, {
        status: {
          phase: "ready",
          created_at: now - 60,
          suspicion: { ...suspicion, dismissed_at: now },
        },
      }),
      // 오래된 백업이라도 지난 24시간에 검증이 실패했으면 센다
      backup("b3", web, 3, {
        status: {
          phase: "ready",
          created_at: now - 5 * 24 * 3600,
          verify: { at: now - 60, state: "failed" },
        },
      }),
    ],
  });
  server.use(cluster(), rules());
  renderPage(<DashboardPage />);
  const protection = await screen.findByRole("group", { name: "Protection (backup)" });
  await waitFor(() => expect(protection).toHaveAttribute("data-tone", "warning"));
  expect(protection).toHaveTextContent(
    "1 schedule24 h: 2 ok · 0 failed · 1 suspicious · 1 failed verification",
  );
});

it("treats a node taken down for maintenance as a warning, not as critical", async () => {
  const resting = {
    ...NODE,
    id: "n2",
    name: "node-b",
    spec: { ...NODE.spec, maintenance: true },
    status: { ...NODE.status, online: false },
  };
  mockLists({ node: [NODE, resting], vm: [] });
  server.use(cluster());
  renderPage(<DashboardPage />);
  const nodes = await screen.findByRole("group", { name: "Nodes" });
  await waitFor(() => expect(nodes).toHaveTextContent("1 / 2 healthy1 in maintenance"));
  expect(nodes).toHaveAttribute("data-tone", "warning");
  expect(nodes).not.toHaveTextContent("offline");
});

it("writes small and nearly full percentages without rounding them to 0 % or 100 %", () => {
  expect(usedPct(0, 100)).toBe("0 %");
  expect(usedPct(0.4, 100)).toBe("<1 %");
  expect(usedPct(41.4, 100)).toBe("41 %");
  expect(usedPct(99, 100)).toBe("99 %");
  expect(usedPct(99.6, 100)).toBe(">99 %");
  expect(usedPct(100, 100)).toBe("100 %");
  expect(usedPct(1, 0)).toBe("—");
});

it("says which online nodes are missing from the live network figure", async () => {
  const other = { ...NODE, id: "n2", name: "node-b" };
  mockLists({ node: [NODE, other], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/metrics/nodes"), () =>
      HttpResponse.json({
        nodes: [{ node: "n1", samples: [{ t: 6000, net_rx_bps: 2048, net_tx_bps: 1024 }] }],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  await waitFor(() => expect(row).toHaveTextContent("Not included: node-b (no live metrics)."));
});
