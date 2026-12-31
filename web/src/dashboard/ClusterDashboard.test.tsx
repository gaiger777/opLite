// 클러스터 대시보드: 상태 띠(쿼럼 셈·장애 대비·보호 타일), 자원 줄(네 카드와 큰 차트 대화상자), 최근 작업의 상대 시각.
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { listKey } from "@/api/live";
import i18n from "@/i18n";
import { formatValue } from "@/charts/format";
import { quorumOf } from "@/dashboard/HealthStrip";
import { RefreshNote } from "@/dashboard/ChartRange";
import { RESOURCE_CARD_MIN, RESOURCE_ROW_HOLD } from "@/dashboard/resourceRow";
import {
  clusterDefined,
  definedOf,
  isLiveFresh,
  LIVE_STALE_MS,
  usedPct,
} from "@/dashboard/ResourcesWidget";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { REPORT } from "@/test/capacity";
import { backup, backupJob, NODE, task, vm } from "@/test/fixtures";
import { limits, totals } from "@/test/overcommit";
import { CAPACITY } from "@/test/physical";
import { ADMIN, mockLists, renderPage } from "@/test/render";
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
  const ha = await within(health).findByRole("group", { name: "Node failure cover" });
  await waitFor(() => expect(ha).toHaveAttribute("data-tone", "danger"));
  expect(
    within(ha).getByRole("link", {
      // 쉬운 말(대시보드 2차): "N+1" 대신 무슨 일이 생기는지와 그 까닭
      name: "Node failure cover: VMs lost if 1 node fails · If node-b fails, 1 HA VM has nowhere to restart",
    }),
  ).toHaveAttribute("href", "/capacity-planning?tab=ha");
  // 전문 용어는 작은 꼬리표로만, ⓘ가 무엇을 재는지 말한다(타일 링크 위에서 따로 눌린다)
  expect(ha.querySelector("[data-tile-tag]")).toHaveTextContent("N+1");
  expect(within(ha).getByRole("link")).not.toHaveTextContent("N+1");
  expect(within(ha).getByRole("button", { name: "Help: Node failure cover" })).toBeInTheDocument();
  // 도움말은 두 문장으로 무엇을 재는지 말한다(HA로 지키는 VM을 남은 노드가 받을 수 있는지) — ko·en
  for (const lng of ["ko", "en"]) {
    expect(i18n.t("helpInfo.home.ha.what", { lng })).toMatch(/HA/);
    expect(i18n.t("helpInfo.home.ha.how", { lng })).not.toBe("helpInfo.home.ha.how");
    expect(i18n.t("home.health.haLevel.ok", { lng })).not.toMatch(/N\+1/);
  }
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
  const ha = await screen.findByRole("group", { name: "Node failure cover" });
  await waitFor(() => expect(ha).toHaveTextContent("Not known yet"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  // 판정 없는 타일은 전체 상태에 넣지 않는다 — 백업 하나만 주의. 배지는 "지금 처리할 것" 목록과 같은 것을 센다(계획 115)
  const badge = await screen.findByRole("button", { name: /^Cluster state Warning — 1 item/ });
  expect(badge).toHaveTextContent("Warning 1Protection (backup): No schedule");
  const list = screen.getByRole("region", { name: "Needs your attention" });
  expect(list.querySelectorAll("li")).toHaveLength(1);
  expect(list.querySelector('[data-attention-kind="health"]')).toHaveTextContent(
    "Protection (backup): No schedule · 24 h: 0 ok · 0 failed",
  );
});

const CLUSTER_DAY = {
  tier: "min5",
  step_ms: 780_000,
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
  unreachable: [],
  unsupported: [],
};

/** 노드 5초 점(1시간 차트의 자료): 세 눈금(15초 묶음 둘 — 끝 묶음은 차는 중) */
const liveNodes = () =>
  http.get(apiUrl("/metrics/nodes"), () =>
    HttpResponse.json({
      nodes: [
        {
          node: NODE.id,
          samples: [
            { t: 1_800_000_005_000, cpu: 10, mem_used_mib: 4096, mem_total_mib: 16384 },
            { t: 1_800_000_010_000, cpu: 20, mem_used_mib: 4096, mem_total_mib: 16384 },
            {
              t: 1_800_000_015_000,
              cpu: 40,
              mem_used_mib: 8192,
              mem_total_mib: 16384,
              net_rx_bps: 2048,
              net_tx_bps: 1024,
              disk_read_bps: 1024,
              disk_write_bps: 1024,
            },
          ],
        },
      ],
      unreachable: [],
      unsupported: [],
    }),
  );

it("shows each resource as a number, a live bar, labelled facts and a chart with its own range", async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  const asked: string[] = [];
  server.use(
    cluster(),
    // 새 서버: 할당 = 있는 모든 VM(꺼진 것도) — `vcpus_defined`·`defined_mib`
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({
        ...CAPACITY,
        totals: {
          ...CAPACITY.totals,
          cpu: { ...CAPACITY.totals.cpu, vcpus_defined: 40 },
          memory: { ...CAPACITY.totals.memory, defined_mib: 81920 },
        },
      }),
    ),
    http.get(apiUrl("/metrics/cluster"), ({ request }) => {
      asked.push(new URL(request.url).searchParams.get("range")!);
      return HttpResponse.json(CLUSTER_DAY);
    }),
    liveNodes(),
  );
  const { container } = renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const cpu = within(row).getByRole("group", { name: "CPU" });
  await waitFor(() => expect(cpu).toHaveTextContent("25 %used"));
  // 막대는 지금 쓰는 양뿐이다(실시간). 할당은 고정 값이라 숫자다 — 회색 할당 막대가 없다
  expect(
    within(cpu)
      .getAllByRole("meter")
      .map((m) => m.getAttribute("aria-label")),
  ).toEqual(["CPU used"]);
  expect(cpu.querySelector('[data-kind="alloc"]')).toBeNull();
  // 할당 = 있는 모든 VM 40(용량 32를 넘어 ×1.3 — 공유 vCPU는 ×4까지 정상), 실행 중 = 켜진 VM 24
  const fact = (card: HTMLElement, name: string) =>
    card.querySelector<HTMLElement>(`[data-fact="${name}"]`)!;
  expect(fact(cpu, "Allocated")).toHaveTextContent("Allocated40 / 32 vCPU×1.3");
  // 할당의 배수는 중립이다(꺼진 VM까지 더해 용량을 넘는 것은 위험이 아니다 — 색·세모 없음). 주의·위험은 실행 중에만
  expect(fact(cpu, "Allocated").querySelector('[data-ratio="neutral"]')).toHaveTextContent("×1.3");
  expect(fact(cpu, "Allocated").querySelector("svg")).toBeNull();
  expect(fact(cpu, "Running")).toHaveTextContent("Running24 vCPU");
  // "할당"이 무엇인지 ⓘ가 말한다
  expect(within(cpu).getByRole("button", { name: "Help: Allocated" })).toBeInTheDocument();
  expect(i18n.t("helpInfo.home.alloc.what")).toMatch(/stopped VM still counts/);
  expect(i18n.t("helpInfo.home.alloc.what", { lng: "ko" })).toMatch(/정지된 VM도/);

  // 1시간 차트는 노드의 5초 점을 모은 것이다(자원 카드는 클러스터 모으기를 기다리지 않는다): 15초 평균 둘 — 15, 그리고 차는 끝 묶음 40
  expect(
    await within(cpu).findByRole("img", { name: "Usage over the last hour, now 40 %" }),
  ).toBeInTheDocument();
  expect(cpu).toHaveTextContent("Usage (%)");
  expect(cpu).toHaveTextContent("avg 27.5 % · max 40 %updates every 5 s");

  const memory = within(row).getByRole("group", { name: "Memory" });
  expect(memory).toHaveTextContent("38 %used · 36 GiB / 96 GiB");
  expect(fact(memory, "Allocated")).toHaveTextContent("Allocated80 GiB / 96 GiB");
  expect(fact(memory, "Running")).toHaveTextContent("Running60 GiB");
  // 스토리지: 세 숫자(전체 용량·할당·사용)와 할당 대비 사용 — 막대는 사용 ÷ 전체
  const storage = within(row).getByRole("group", { name: "Storage" });
  expect(storage).toHaveTextContent("18 %used");
  expect(fact(storage, "Capacity")).toHaveTextContent("Capacity1.1 TiB");
  expect(fact(storage, "Allocated")).toHaveTextContent("Allocated450 GiB");
  expect(fact(storage, "Used")).toHaveTextContent("Used195 GiB");
  expect(fact(storage, "Used of allocated")).toHaveTextContent("Used of allocated43 %");
  expect(within(storage).getByRole("meter", { name: "Storage used" })).toHaveAttribute(
    "aria-valuenow",
    "18",
  );
  // 스토리지 카드의 추세는 디스크 I/O(읽기 + 쓰기)
  expect(storage).toHaveTextContent("Disk I/O (bytes/s)");
  // 네트워크 지금 값은 노드 5초 지표의 합
  const network = within(row).getByRole("group", { name: "Network" });
  await waitFor(() => expect(network).toHaveTextContent("3 KiB/sin + out"));
  expect(fact(network, "Received")).toHaveTextContent("Received2 KiB/s");
  expect(fact(network, "Sent")).toHaveTextContent("Sent1 KiB/s");
  expect(within(network).queryByRole("meter")).toBeNull();
  await expectNoAxeViolations(container);

  // 기간은 차트마다 따로다: CPU만 1일로 — 그 카드만 클러스터 모으기(1일)를 읽고 "1분마다"가 된다
  const range = within(cpu).getByRole("radiogroup", { name: "CPU chart range" });
  await userEvent.click(within(range).getByRole("radio", { name: "1d" }));
  expect(
    await within(cpu).findByRole("img", { name: "Usage over the last day, now 30 %" }),
  ).toBeInTheDocument();
  expect(cpu).toHaveTextContent("avg 20 % · max 30 %updates every minute");
  expect(asked).toContain("day");
  expect(memory).toHaveTextContent("updates every 5 s");
  // 사용자별·차트별로 기억한다(다시 열어도 그대로)
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.range.cpu`)).toBe("day");
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.range.memory`)).toBeNull();

  // 카드 제목을 누르면 그 지표의 큰 차트(평균·최대·최소 표) — 옛 "클러스터 부하" 위젯의 숫자가 한 번에 닿는다
  const opener = within(memory).getByRole("button", { name: "Memory, open the large chart" });
  await userEvent.click(opener);
  const dialog = await screen.findByRole("dialog", { name: "Cluster Memory" });
  // 큰 차트도 제 기간 고르기가 있다(카드와 같은 기억)
  expect(
    within(dialog).getByRole("radiogroup", { name: "Memory chart range" }),
  ).toBeInTheDocument();
  // 무엇을 재고 어떻게 계산했는지, 노드별 값과 그 합
  const basis = await within(dialog).findByRole("region", { name: "How it is calculated" });
  expect(basis).toHaveTextContent("Total memory (MemTotal) − available memory (MemAvailable)");
  expect(basis).toHaveTextContent("3 measurements taken 5 seconds apart");
  const parts = within(basis).getByRole("table", { name: "Now by node" });
  expect(within(parts).getByRole("row", { name: /^Cluster/ })).toHaveTextContent(
    "Cluster8 GiB16 GiB",
  );
  // 큰 차트도 머리에 통계 한 줄, 요약 표는 "표로 보기"로(계획 85 — 차트마다 같은 모양)
  await userEvent.click(
    await within(dialog).findByRole("button", { name: "Show Memory as a table" }),
  );
  const legend = await within(dialog).findByRole("table", { name: "Memory summary" });
  // 1시간: 큰 차트는 카드와 **같은 자료**(노드 5초 지표를 모은 실시간 선)다 — 평균·최대가 카드의 것과 같다
  expect(within(legend).getByRole("row", { name: /^Used/ })).toHaveTextContent(
    "Used6 GiB8 GiB4 GiB",
  );
  expect(memory).toHaveTextContent("avg 6 GiB · max 8 GiB");
  // 기간은 한 값이다: 큰 차트에서 1일로 바꾸면 카드도 1일이 되고(둘 다 같은 클러스터 모으기), 그대로 기억된다
  await userEvent.click(
    within(within(dialog).getByRole("radiogroup", { name: "Memory chart range" })).getByRole(
      "radio",
      { name: "1d" },
    ),
  );
  await waitFor(() =>
    expect(within(legend).getByRole("row", { name: /^Used/ })).toHaveTextContent(
      "Used6.7 GiB8 GiB4 GiB",
    ),
  );
  expect(memory).toHaveTextContent("avg 6.7 GiB · max 8 GiBupdates every minute");
  expect(basis).toHaveTextContent("averaged over 13 min per point");
  expect(memory.querySelector('[data-chart-range] [data-state="on"]')).toHaveTextContent("1d");
  expect(localStorage.getItem(`opl.${ADMIN.user}.home.range.memory`)).toBe("day");
  // 닫으면 연 카드 제목으로 포커스가 돌아간다
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(opener).toHaveFocus();
});

// 대시보드 2차(사용자: "VM이 정지되어 있어도 메모리·디스크·CPU는 할당된 것"): 1 vCPU VM 셋 가운데 둘이 꺼져 있어도 할당은 3
it("counts stopped VMs as allocated, also when the server is too old to say so", async () => {
  mockLists({
    node: [NODE],
    vm: [vm("web", "running"), vm("db", "stopped"), vm("old", "stopped")],
  });
  server.use(
    cluster(),
    // 옛 서버: 새 칸이 없다 — 웹이 VM 목록으로 센다(자리 잡은 수 `vcpus_allocated`는 켜진 VM 1뿐)
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({
        ...CAPACITY,
        totals: {
          ...CAPACITY.totals,
          cpu: { ...CAPACITY.totals.cpu, threads: 8, vcpus_allocated: 1 },
          memory: { ...CAPACITY.totals.memory, allocated_mib: 1024 },
        },
      }),
    ),
    liveNodes(),
  );
  renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const cpu = within(row).getByRole("group", { name: "CPU" });
  const each = vm("web", "running").spec;
  const vcpu = (each.cpu.sockets ?? 1) * each.cpu.cores;
  await waitFor(() =>
    expect(cpu.querySelector('[data-fact="Allocated"]')).toHaveTextContent(
      `Allocated${3 * vcpu} / 8 vCPU`,
    ),
  );
  expect(cpu.querySelector('[data-fact="Running"]')).toHaveTextContent("Running1 vCPU");
  const memory = within(row).getByRole("group", { name: "Memory" });
  expect(memory.querySelector('[data-fact="Allocated"]')).toHaveTextContent(
    `Allocated${formatValue(3 * each.memory_mib, "mib")} / 96 GiB`,
  );
});

// 리뷰 1: 합의 분모는 온라인 노드의 용량이다 — 오프라인 노드의 VM을 분자에 섞지 않는다(노드마다의 수를 더하면 합이 된다).
// 뺀 몫은 조용한 한 줄로 적는다. 템플릿은 켜지 않는 VM이라 vCPU·메모리 할당에 세지 않는다
it("keeps offline nodes' VMs and templates out of the allocation total, and says what was left out", async () => {
  const on = (name: string, node: string | null, extra: object = {}) => {
    const v = vm(name, "stopped");
    return { ...v, spec: { ...v.spec, ...extra }, status: { ...v.status, node } };
  };
  const OFF = { ...NODE, id: "n9", name: "node-z", status: { ...NODE.status, online: false } };
  const vms = [
    vm("web", "running"), // n1, 2 vCPU
    on("db", "n1"),
    on("new", null), // 아직 노드가 없다 — 합에 든다
    on("gone-1", "n9"),
    on("gone-2", "n9"),
    on("golden", "n1", { template: true }),
  ];
  expect(definedOf(vms)).toMatchObject({ vms: 5, vcpus: 10 });
  expect(definedOf(vms, "n1")).toMatchObject({ vms: 2, vcpus: 4, memoryMib: 4096 });
  const both = clusterDefined(vms, [NODE, OFF]);
  expect(both.total).toMatchObject({ vms: 3, vcpus: 6 });
  expect(both.offline).toMatchObject({ vms: 2, vcpus: 4, memoryMib: 4096 });
  // 온라인 노드마다의 수(n1: 4) + 노드 없는 VM(2) = 합(6)
  expect(definedOf(vms, "n1").vcpus + 2).toBe(both.total.vcpus);

  mockLists({ node: [NODE, OFF], vm: vms });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(CAPACITY)),
    liveNodes(),
  );
  renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const cpu = within(row).getByRole("group", { name: "CPU" });
  await waitFor(() =>
    expect(cpu.querySelector('[data-fact="Allocated"]')).toHaveTextContent("Allocated6 / 32 vCPU"),
  );
  expect(row.querySelector("[data-alloc-excluded]")).toHaveTextContent(
    "Not counting 2 VMs on offline nodes · 4 vCPU · 4 GiB",
  );
});

// 리뷰 1: 서버가 새 칸을 주지 않는데 이 사용자가 모든 VM을 볼 수 없으면(폴더로 걸러진 목록) 목록으로 센 "할당"은 모자란
// 수다 — 보이지 않는다
it("hides the list-counted allocation when the user cannot see every VM", async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running")] });
  server.use(
    cluster(),
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["cluster.read"],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(CAPACITY)),
    liveNodes(),
  );
  renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const cpu = within(row).getByRole("group", { name: "CPU" });
  await waitFor(() => expect(cpu).toHaveTextContent("25 %used"));
  const fact = cpu.querySelector('[data-fact="Allocated"]')!;
  expect(fact).toHaveTextContent(/^Allocated—$/);
  expect(fact.querySelector("[title]")).toHaveAttribute(
    "title",
    expect.stringMatching(/^Cannot be counted from the VMs you can see/),
  );
  // 켜져 있는 VM의 몫은 서버가 센 것이라 그대로 보인다
  expect(cpu.querySelector('[data-fact="Running"]')).toHaveTextContent("Running24 vCPU");
});

// 리뷰 1: 카드 조각을 받는 동안의 빈 칸과 카드가 같은 높이 상수를 쓴다(도착할 때 아래가 밀리지 않게)
it("holds the resource row at the cards' own height while the chunk loads", async () => {
  expect(RESOURCE_CARD_MIN).toBe("min-h-[10.6rem] md:min-h-[23.5rem]");
  // 줄 = 휴대폰·좁은 화면 2×2(카드 둘 + 틈), 넓은 화면 한 줄 — 카드 최소 높이에서 나온 값
  expect(RESOURCE_ROW_HOLD).toBe(
    "h-[calc(2*10.6rem+0.5rem)] md:h-[calc(2*23.5rem+0.75rem)] xl:h-[23.5rem]",
  );
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () => HttpResponse.json(CAPACITY)),
  );
  renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  for (const card of within(row).getAllByRole("group")) {
    expect(card.className).toContain(RESOURCE_CARD_MIN);
  }
});

// 리뷰 1: 선이 실제로 나아가지 않으면 "5초마다 갱신"이라 말하지 않는다
it("does not claim live updates when the line has stopped advancing", async () => {
  expect(isLiveFresh(1000, 1000 + LIVE_STALE_MS - 1, false)).toBe(true);
  expect(isLiveFresh(1000, 1000 + LIVE_STALE_MS, false)).toBe(false);
  // 읽기가 실패하고 있으면(옛 점은 남아 있어도) 살아 있지 않다. 점이 아직 없어도 마찬가지
  expect(isLiveFresh(1000, 1001, true)).toBe(false);
  expect(isLiveFresh(undefined, 0, false)).toBe(false);
  renderPage(<RefreshNote secs={5} stalled />);
  expect(await screen.findByText("not updating")).toHaveAttribute("data-refresh", "stalled");
});

// 리뷰 1: 상태 띠의 타일과 용량 여유 카드의 칩은 같은 읽기(`haVerdict`)다 — HA 꺼짐·오래된 판정·판정 전·지킬 VM 없음에
// 카드만 초록 "버팀"인 일이 없다
describe("node failure cover reads the same on the tile and the capacity card", () => {
  const node = { node: "n1", name: "node-a", level: "ok", moves: 0, spare_mib: 4096 };
  const cases: [string, object, string, string][] = [
    [
      "HA off (no node can take HA VMs)",
      { stale: false, readiness: { level: "ok", spare_mib: 0, nodes: [] } },
      "off",
      "HA off",
    ],
    ["a stale verdict", { ...READY_OK, stale: true }, "unknown", "Not known yet"],
    ["no verdict yet", { stale: false }, "unknown", "Not known yet"],
    [
      "an ok verdict with no HA VM to protect",
      {
        stale: false,
        readiness: { level: "ok", spare_mib: 4096, nodes: [{ ...node, ha_vms: 0 }] },
      },
      "none",
      "No HA VMs to protect",
    ],
  ];
  it.each(cases)("%s", async (_name, report, kind, text) => {
    healthy(() => HttpResponse.json(report));
    renderPage(<DashboardPage />);
    const tile = await screen.findByRole("group", { name: "Node failure cover" });
    await waitFor(() => expect(tile).toHaveTextContent(text));
    expect(tile).toHaveAttribute("data-tone", "neutral");
    const card = await screen.findByRole("region", { name: "Capacity runway" });
    const chip = await waitFor(() => {
      const el = card.querySelector("[data-ha-readiness]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(chip).toHaveAttribute("data-ha-readiness", kind);
    expect(chip).toHaveTextContent(text);
    expect(chip).not.toHaveTextContent("Survives");
    expect(chip.querySelector('[data-tone="success"]')).toBeNull();
  });

  it("an ok verdict with HA VMs is green on both", async () => {
    healthy(() => HttpResponse.json(READY_OK));
    renderPage(<DashboardPage />);
    const tile = await screen.findByRole("group", { name: "Node failure cover" });
    await waitFor(() => expect(tile).toHaveAttribute("data-tone", "success"));
    const card = await screen.findByRole("region", { name: "Capacity runway" });
    await waitFor(() =>
      expect(card.querySelector("[data-ha-readiness]")).toHaveAttribute("data-ha-readiness", "ok"),
    );
    expect(card.querySelector('[data-ha-readiness] [data-tone="success"]')).toHaveTextContent(
      "Survives 1 node loss",
    );
  });
});

// 대시보드 2차(사용자: "성공 ↔ 진행 중으로 바뀌면 '방금'이 옆으로 밀린다 … 고정 형태, '방금' 대신 날짜"): 줄마다 같은 꼴 —
// 고정 폭 자리의 상태 칩과 제 열의 정확한 시각
it("shows recent tasks in fixed slots with exact timestamps, never relative words", async () => {
  const web = vm("web", "running");
  const at = new Date(2026, 11, 2, 20, 41, 7).getTime();
  const row = (ms: number, op: "vm-start" | "vm-stop", state: "succeeded" | "running") => ({
    ...task(v7(ms), op, web.id),
    status: { state, error: null },
  });
  mockLists({
    node: [NODE],
    vm: [web],
    task: [row(at, "vm-start", "succeeded"), row(at + 5_000, "vm-stop", "running")],
  });
  server.use(cluster());
  const { queryClient } = renderPage(<DashboardPage />);
  const list = await screen.findByRole("list", { name: "Recent tasks" });
  const start = (await within(list).findByRole("link", { name: "Start web" })).closest("li")!;
  const time = start.querySelector("time")!;
  // 해는 늘 "YYYY-MM-DD HH:mm:ss", 숫자 폭이 같다. 올리면 온 날짜
  expect(time).toHaveTextContent(/^2026-12-02 20:41:07$/);
  expect(time.className).toContain("tabular-nums");
  expect(time.title).not.toBe("");
  expect(list).not.toHaveTextContent(/just now|ago/);
  // 줄의 꼴: 이름(한 줄) · 상태 칩 자리 · 시각 — 자리의 폭은 가장 긴 상태 글이 정한다(네 글이 보이지 않게 겹쳐 있다)
  const stop = within(list).getByRole("link", { name: "Stop web" }).closest("li")!;
  const slot = stop.querySelector("[data-state-slot]")!;
  expect(
    [...slot.querySelectorAll("[data-label]")].map((e) => e.getAttribute("data-label")),
  ).toEqual(["Pending", "Running", "Succeeded", "Failed"]);
  expect(slot).toHaveTextContent(/^Running$/);
  const shape = (li: Element) =>
    [...li.children].map(
      (c) => c.tagName + (c.className.match(/col-span-3|truncate/g) ?? []).join("."),
    );
  const before = shape(stop);
  // 상태가 바뀌어도 줄의 짜임(원소·자리)은 그대로이고 시각 글도 그대로다
  act(() => {
    queryClient.setQueryData(listKey("task"), (old: object) => ({
      ...old,
      items: [row(at, "vm-start", "succeeded"), row(at + 5_000, "vm-stop", "succeeded")],
    }));
  });
  await waitFor(() => expect(slot).toHaveTextContent(/^Succeeded$/));
  expect(shape(stop)).toEqual(before);
  expect(stop.querySelector("time")).toHaveTextContent(/^2026-12-02 20:41:12$/);
});

it("warns when a cluster with every voter online cannot lose one, but not for a single node", async () => {
  mockLists({ node: [NODE], vm: [] });
  // 위트니스 없는 2대: 쿼럼은 지키지만 한 대만 멈춰도 멈춘다
  server.use(cluster([member("n1", { name: "node-a" }), member("n2")]));
  const two = renderPage(<DashboardPage />);
  let quorum = await screen.findByRole("group", { name: "Control plane (quorum)" });
  await waitFor(() => expect(quorum).toHaveAttribute("data-tone", "warning"));
  expect(quorum).toHaveTextContent(
    "No failure headroom2/2 voters online · leader node-a · one stopped node stops it · add a witness",
  );
  // 역할 열과 과반 설명이 있는 노드 목록으로(계획 85-4 — 클러스터 화면은 노드 목록에 합침)
  expect(within(quorum).getByRole("link")).toHaveAttribute("href", "/nodes");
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
  const ha = await screen.findByRole("group", { name: "Node failure cover" });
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
  expect(screen.getByRole("group", { name: "Node failure cover" })).toHaveAttribute(
    "data-tone",
    "neutral",
  );
});

it("leaves out the HA tile only on a mixed-version cluster", async () => {
  healthy(() => HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 }));
  renderPage(<DashboardPage />);
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
  expect(screen.queryByRole("group", { name: "Node failure cover" })).toBeNull();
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
    "Quorum held2/3 voters online · leader node-a · one more stopped voter stops it",
  );
});

it("says HA is off when no node can take HA VMs: neutral, not unknown and not met", async () => {
  healthy(() =>
    HttpResponse.json({ stale: false, readiness: { level: "ok", spare_mib: 0, nodes: [] } }),
  );
  renderPage(<DashboardPage />);
  const ha = await screen.findByRole("group", { name: "Node failure cover" });
  await waitFor(() => expect(ha).toHaveTextContent("N+1HA offno node has fencing set up"));
  expect(ha).toHaveAttribute("data-tone", "neutral");
  // 모름이 아니다 — 다른 타일이 모두 정상이면 전체 상태는 정상
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "success"));
});

it("says partly unknown for a stale HA verdict", async () => {
  healthy(() => HttpResponse.json({ ...READY_OK, stale: true }));
  renderPage(<DashboardPage />);
  const ha = await screen.findByRole("group", { name: "Node failure cover" });
  await waitFor(() => expect(ha).toHaveTextContent("Not known yetThe last verdict is old"));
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
    expect(alerts).toHaveTextContent("00 critical · 0 warning · 1 node did not answer"),
  );
  await waitFor(() => expect(pill()).toHaveAttribute("data-health", "partial"));
});

it("turns the pill critical for a critical alert, even while another tile is loading", async () => {
  healthy(() => new Promise<never>(() => {}));
  server.use(alertsOf([CRITICAL]));
  renderPage(<DashboardPage />);
  const alerts = await screen.findByRole("group", { name: "Alerts firing" });
  await waitFor(() => expect(alerts).toHaveAttribute("data-tone", "danger"));
  expect(screen.getByRole("group", { name: "Node failure cover" })).toHaveTextContent("Loading…");
  expect(
    await screen.findByRole("button", {
      name: "Cluster state Critical — 1 item to handle, go to the list",
    }),
  ).toHaveTextContent("Critical 1cpu-hot · node-a");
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
    "1 schedule24 h: 2 ok · 0 failed · 1 possible ransomware · 1 failed verification",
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

// 계획 86-4: 한도 없는 업그레이드한 클러스터에는 자원 줄 아래 권유 한 줄 — 설정으로 가고, 닫으면 이 사용자에게 다시 없다
it("suggests the overcommit limit below the resources until dismissed", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({ ...CAPACITY, overcommit_suggested: true }),
    ),
    liveNodes(),
  );
  const { unmount } = renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const nudge = await within(row).findByText(/The overcommit limit is off/);
  expect(within(row).getByRole("link", { name: "Preview in Settings" })).toHaveAttribute(
    "href",
    "/settings#card-overcommit",
  );
  expect(nudge).toBeVisible();
  await userEvent.click(within(row).getByRole("button", { name: "Dismiss" }));
  expect(within(row).queryByText(/The overcommit limit is off/)).not.toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.overcommit.nudge`)).toBe("dismissed");
  unmount();
  renderPage(<DashboardPage />);
  const again = await screen.findByRole("region", { name: "Resources" });
  await within(again).findByRole("group", { name: "CPU" });
  expect(within(again).queryByText(/The overcommit limit is off/)).not.toBeInTheDocument();
});

it("does not suggest the overcommit limit to users who cannot change settings", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({ ...CAPACITY, overcommit_suggested: true }),
    ),
    liveNodes(),
  );
  renderPage(<DashboardPage />, { as: { ...ADMIN, role: "operator" } });
  const row = await screen.findByRole("region", { name: "Resources" });
  await within(row).findByRole("group", { name: "CPU" });
  expect(within(row).queryByText(/The overcommit limit is off/)).not.toBeInTheDocument();
});

// 계획 86-5: 한도가 있으면 자원 카드의 할당 = 켜기로 된 VM ÷ 할당 가능(물리 × 배율), 꺼진 것까지는 "만든 VM 전체"(중립)
it("shows allocated against the allocatable limit and all VMs on the resource cards", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster(),
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({
        ...CAPACITY,
        nodes: [
          { ...CAPACITY.nodes[0], limits: limits() },
          { ...CAPACITY.nodes[1], limits: limits({ over_memory: true }) },
        ],
        totals: {
          ...CAPACITY.totals,
          limits: totals({ vcpus_committed: 62, vcpus_defined: 90, over_nodes: 1 }),
        },
      }),
    ),
    liveNodes(),
  );
  const { container } = renderPage(<DashboardPage />);
  const row = await screen.findByRole("region", { name: "Resources" });
  const fact = (card: HTMLElement, name: string) =>
    card.querySelector<HTMLElement>(`[data-fact="${name}"]`)!;
  const cpu = within(row).getByRole("group", { name: "CPU" });
  // 64의 97 % — 한도(×1)에 가까워 위험 글, 덧붙임은 물리 스레드 × 배율(노드가 모두 ×4)
  await waitFor(() =>
    expect(fact(cpu, "Allocated")).toHaveTextContent(
      "Allocated62 / 64 vCPUCritical16 physical × 4",
    ),
  );
  expect(fact(cpu, "All VMs")).toHaveTextContent("All VMs90 vCPU· over if all start");
  expect(fact(cpu, "Running")).toBeNull();
  const memory = within(row).getByRole("group", { name: "Memory" });
  // 메모리가 넘친 노드 하나 — "초과"
  expect(fact(memory, "Allocated")).toHaveTextContent("Allocated8 GiB / 32 GiB");
  expect(fact(memory, "Allocated").querySelector("[data-over]")).toHaveTextContent(/^1 over/);
  expect(fact(memory, "All VMs")).toHaveTextContent("All VMs12 GiB");
  expect(fact(memory, "All VMs").querySelector("[data-hint]")).toBeNull();
  expect(within(cpu).getByRole("button", { name: "Help: Allocated" })).toBeInTheDocument();
  await expectNoAxeViolations(container);
});
