import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { clusterCapacity, usage } from "@/dashboard/CapacityWidget";
import { setPin } from "@/lib/recent";
import { DashboardPage, recentTasks } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, pool, task, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { activeLicense, apiUrl, server } from "@/test/server";

const VIEWER = { ...ADMIN, role: "viewer" as const };
const OPERATOR = { ...ADMIN, role: "operator" as const };

beforeEach(() => {
  localStorage.clear();
});

/** 상태 띠의 노드 타일이 다 읽혔다(정상 수 / 전체) */
const nodesLoaded = (healthy: number, total: number) =>
  vi.waitFor(() =>
    expect(screen.getByRole("group", { name: "Nodes" })).toHaveTextContent(
      `${healthy} / ${total} healthy`,
    ),
  );

const cluster = (leader: string | null, members: { id: string; name?: string | null }[] = []) =>
  http.get(apiUrl("/cluster"), () =>
    HttpResponse.json({
      name: "lab",
      ca_fingerprint: "x",
      leader,
      node: "n1",
      members: members.map((m) => ({
        cluster_address: "a",
        cluster_addresses: ["a"],
        online: true,
        voter: true,
        ...m,
      })),
    }),
  );

it("answers whether the cluster is healthy: status pill, quorum, nodes, VMs, alerts", async () => {
  const down = { ...NODE, id: "n2", name: "node-b", status: { ...NODE.status, online: false } };
  const broken = vm("db", "failed");
  // 옮기는 중인 VM도 실행 중으로 센다.
  const app = vm("app", "running");
  const migrating = { ...app, status: { ...app.status, phase: "migrating" as const } };
  mockLists({ node: [NODE, down], vm: [vm("web", "running"), migrating, broken] });
  server.use(
    cluster("n1", [
      { id: "n1", name: "node-a" },
      { id: "n2", name: "node-b", online: false } as never,
      { id: "n3" },
    ]),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r1",
            rule_name: "hot",
            severity: "critical",
            state: "firing",
            since: 1,
            condition: "node_metric",
            subject: { kind: "node", id: "n1", name: "node-a" },
          },
          {
            rule: "r2",
            rule_name: "fyi",
            severity: "info",
            state: "firing",
            since: 1,
            condition: "node_metric",
            subject: { kind: "node", id: "n1", name: "node-a" },
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  const { container } = renderPage(<DashboardPage />);
  const health = await screen.findByRole("region", { name: "Cluster health" });
  await nodesLoaded(1, 2);
  const nodes = within(health).getByRole("group", { name: "Nodes" });
  expect(nodes).toHaveAttribute("data-tone", "danger");
  expect(nodes).toHaveTextContent("1 offline");
  // 타일 전체가 그 화면으로 가는 링크다(이름 + 값 + 줄)
  expect(
    within(nodes).getByRole("link", { name: "Nodes: 1 / 2 healthy · 1 offline" }),
  ).toHaveAttribute("href", "/nodes");
  const vms = within(health).getByRole("group", { name: "Virtual machines" });
  expect(vms).toHaveTextContent("2 / 3 running0 stopped · 1 failed");
  expect(within(vms).getByRole("link", { name: "1 failed" })).toHaveAttribute(
    "href",
    "/vms?phase=failed",
  );
  // 머리: 클러스터 이름이 제목, 그 아래 리더·노드·VM 수
  expect(await screen.findByRole("heading", { level: 1, name: "lab cluster" })).toBeVisible();
  expect(await screen.findByText(/^leader node-a/)).toHaveTextContent(
    "leader node-a · 2 nodes · 3 virtual machines",
  );
  // 제어부: 투표 멤버 3 가운데 2 온라인 — 쿼럼은 지키지만 더 잃으면 멈춘다
  const quorum = within(health).getByRole("group", { name: "Control plane (quorum)" });
  expect(quorum).toHaveAttribute("data-tone", "warning");
  expect(quorum).toHaveTextContent(
    "Quorum held2/3 voters online · leader node-a · one more stopped voter stops it",
  );
  expect(within(quorum).getByRole("link")).toHaveAttribute("href", "/nodes");
  // info 경보는 울리는 수에 넣지 않는다.
  const alerts = within(health).getByRole("group", { name: "Alerts firing" });
  await vi.waitFor(() => expect(alerts).toHaveTextContent("1 critical · 0 warning"));
  expect(
    within(alerts).getByRole("link", { name: "Alerts firing: 1 · 1 critical · 0 warning" }),
  ).toHaveAttribute("href", "/alerts");
  // 배지는 "지금 처리할 것"과 같은 것을 센다(계획 115): 가장 높은 심각도(위험), 줄 수, 가장 급한 이유 + "외 N". 누르면 목록으로
  const list = screen.getByRole("region", { name: "Needs your attention" });
  const badge = await screen.findByRole("button", {
    name: /^Cluster state Critical — \d+ items to handle, go to the list$/,
  });
  // 목록 제목 옆의 수와 배지의 수가 같다
  await waitFor(() =>
    expect(badge).toHaveTextContent(
      `Critical ${list.querySelector("h2 + span")?.textContent ?? "?"}`,
    ),
  );
  // 꺼진 노드(클러스터 영향 — 위험)가 처음 네 줄 안에 한 줄로, 그 화면으로
  const nodesLine = [...list.querySelectorAll("li")].find((li) =>
    li.textContent?.startsWith("Nodes: 1 / 2 healthy · 1 offline"),
  )!;
  expect(nodesLine).toHaveAttribute("data-attention-kind", "health");
  expect(within(nodesLine).getByRole("link", { name: "View" })).toHaveAttribute("href", "/nodes");
  // 배지 옆은 가장 급한 줄 하나 + "외 N"
  expect(badge.querySelector("[data-health-reason]")).toHaveTextContent(
    `${list.querySelector("li p span")!.textContent} and `,
  );
  await userEvent.click(badge);
  expect(document.activeElement).toHaveAttribute("id", "home-attention");
  // 지난 홈의 노드별 표와 실패 목록은 없다(노드 부하·작업 위젯이 맡는다).
  expect(screen.queryByRole("table", { name: "Nodes" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("counts only VMs whose QEMU runs on the node", () => {
  const at = (name: string, phase: "failed" | "stopping" | "running" | "migrating", node: string) =>
    vm(name, phase, {
      status: {
        phase,
        node,
        pid: null,
        last_error: null,
        snapshot: null,
        schedule_error: null,
      },
    });
  // 실패한 VM도 status.node가 남는다. 옮기는 중인 VM은 확정할 때까지 원본 노드에서 돈다.
  const list = [
    vm("web", "running"),
    at("db", "failed", "n1"),
    at("app", "stopping", "n1"),
    at("far", "running", "n2"),
    at("mig", "migrating", "n1"),
  ];
  expect(usage(NODE, list)).toEqual({ vms: 3, vcpus: 6, memoryMib: 6144 });
  // 오프라인 노드와 위트니스는 용량에 넣지 않는다.
  const off = { ...NODE, id: "n2", status: { ...NODE.status, online: false } };
  const witness = { ...NODE, id: "n3", spec: { ...NODE.spec, witness: true } };
  expect(clusterCapacity([NODE, off, witness], list)).toEqual({
    cpus: 8,
    vcpus: 6,
    memoryMib: 16384,
    usedMib: 6144,
  });
});

/** 섞인 판 클러스터(기능 `operator-dashboard`가 모두에 없음): 지난 홈의 위젯과 안내 한 줄 */
const upgrading = () =>
  http.get(apiUrl("/capacity"), () =>
    HttpResponse.json({ code: "cluster_upgrading", message: "upgrading" }, { status: 409 }),
  );

it("shows how much CPU and memory running VMs take", async () => {
  mockLists({ node: [NODE], vm: [vm("web", "running"), vm("off", "stopped")] });
  server.use(cluster("n1"), upgrading());
  renderPage(<DashboardPage />);
  const capacity = await screen.findByRole("region", { name: "Capacity" });
  const cpu = await within(capacity).findByRole("meter", {
    // 도는 VM의 몫이다 — 홈의 "할당"(있는 모든 VM)과 다른 수라 "실행 중"(Running)이라 부른다
    name: "vCPUs given to running VMs Running",
  });
  expect(cpu).toHaveAttribute("aria-valuenow", "25");
  expect(cpu).toHaveAttribute("aria-valuetext", "Running 25 %, 2 of 8 cores");
  expect(
    within(capacity).getByRole("meter", { name: "Memory given to running VMs Running" }),
  ).toHaveAttribute("aria-valuetext", "Running 13 %, 2 GiB / 16 GiB");
  // 섞인 판이라 대시보드 대신 안내 한 줄
  expect(screen.getByText(/^Upgrade every node to see the operator dashboard/)).toBeInTheDocument();
  expect(screen.queryByRole("complementary", { name: "Details" })).not.toBeInTheDocument();
});

it("shows loading instead of zeros, then errors", async () => {
  let fail: (() => void) | undefined;
  mockLists({});
  server.use(
    http.get(
      apiUrl("/nodes"),
      () =>
        new Promise<Response>((resolve) => {
          fail = () =>
            resolve(
              HttpResponse.json(
                { code: "forbidden", message: "permission denied" },
                { status: 403 },
              ),
            );
        }),
    ),
    http.get(apiUrl("/vms"), () => new Promise<never>(() => {})),
    http.get(apiUrl("/cluster"), () => new Promise<never>(() => {})),
  );
  renderPage(<DashboardPage />);
  const nodes = await screen.findByRole("group", { name: "Nodes" });
  expect(nodes).toHaveTextContent("Loading…");
  expect(nodes).not.toHaveTextContent("0 / 0");
  expect(screen.getByRole("group", { name: "Virtual machines" })).toHaveTextContent("Loading…");

  // 요청이 핸들러에 닿은 뒤에 실패시킨다(부하가 크면 화면이 먼저 그려진다).
  await vi.waitFor(() => expect(fail).toBeDefined());
  fail!();
  expect(await within(nodes).findByText("You do not have permission to do this.")).toBeVisible();
});

it("says when there is no leader", async () => {
  mockLists({});
  server.use(cluster(null, [{ id: "n1" }]));
  renderPage(<DashboardPage />);
  expect(await screen.findByText(/^No leader · /)).toBeInTheDocument();
  const quorum = screen.getByRole("group", { name: "Control plane (quorum)" });
  expect(quorum).toHaveAttribute("data-tone", "danger");
  expect(quorum).toHaveTextContent("No leader1/1 voters online");
});

it("names the leader from cluster members, then from its id", async () => {
  const id = "019a0f3c-0000-7000-8000-00000000abcd";
  mockLists({ node: [NODE] });
  server.use(cluster(id, [{ id, name: "joining" }]));
  const { unmount } = renderPage(<DashboardPage />);
  expect(await screen.findByText(/^leader joining/)).toBeInTheDocument();
  unmount();

  server.use(cluster(id, [{ id, name: null }]));
  renderPage(<DashboardPage />);
  expect(await screen.findByText(/^leader 0000abcd/)).toBeInTheDocument();
});

it("shows the recent tasks in their own card", async () => {
  const web = vm("web", "running");
  mockLists({
    node: [NODE],
    vm: [web],
    task: [
      {
        ...task("019a0f3c-8a10-7000-8000-000000000009", "vm-start", web.id),
        status: { state: "succeeded", error: null },
      },
    ],
  });
  server.use(cluster("n1"));
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Recent tasks" });
  // 짧은 목록(계획 80-9): 한 줄에 상태·작업·시각, 작업은 상세 서랍을 연다.
  const list = await within(card).findByRole("list", { name: "Recent tasks" });
  const item = (await within(list).findByRole("link", { name: "Start web" })).closest("li")!;
  expect(within(item).getByRole("link", { name: "Start web" })).toHaveAttribute(
    "href",
    "/?task=019a0f3c-8a10-7000-8000-000000000009",
  );
  expect(item).toHaveTextContent("Succeeded");
  expect(item.querySelector("time")).not.toBeNull();
  expect(within(card).getByRole("link", { name: "All tasks" })).toHaveAttribute("href", "/tasks");
});

it("gives a failed task's reason its own line in the recent tasks card (plan 110-1)", async () => {
  const web = vm("web", "running");
  const reason =
    "cannot open backup store lab-store: connection refused by 192.168.0.181:8007 after 3 tries";
  mockLists({
    node: [NODE],
    vm: [web],
    task: [
      {
        ...task("019a0f3c-8a10-7000-8000-000000000009", "vm-start", web.id),
        status: { state: "failed", error: reason },
      },
    ],
  });
  server.use(cluster("n1"));
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Recent tasks" });
  const item = (await within(card).findByRole("link", { name: "Start web" })).closest("li")!;
  const line = item.querySelector("[data-task-error]")!;
  // 잘리지 않는 전체 글(두 줄까지 꺾는다), 줄 전체 폭
  expect(line).toHaveTextContent(reason);
  expect(line).toHaveAttribute("title", reason);
  expect(line.className).toContain("col-span-3");
  expect(line.className).not.toContain("truncate");
});

it("folds repeated failures of the same job into one line of what needs your attention (plan 110-2)", async () => {
  const web = vm("web", "running");
  const idAt = (ago: number, n: number) => {
    const hex = (Date.now() - ago).toString(16).padStart(12, "0");
    return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${String(n).padStart(12, "0")}`;
  };
  const failed = (ago: number, n: number) => ({
    ...task(idAt(ago, n), "vm-start", web.id),
    status: { state: "failed" as const, error: `cannot start web: try ${n}` },
  });
  const newest = failed(60_000, 1);
  mockLists({ node: [NODE], vm: [web], task: [newest, failed(120_000, 2)] });
  server.use(cluster("n1"));
  renderPage(<DashboardPage />);
  const list = await screen.findByRole("region", { name: "Needs your attention" });
  const item = await waitFor(() => {
    const els = list.querySelectorAll<HTMLElement>('[data-attention-kind="task"]');
    expect(els).toHaveLength(1);
    return els[0]!;
  });
  // 마지막 실패의 까닭, 횟수, 그 작업의 상세 서랍
  // 한 줄: 제목 · 짧은 원인(원문의 마지막 절 — 전체는 줄의 풍선과 상세 서랍)
  expect(item).toHaveTextContent("Start web — failed 2 times · try 1");
  expect(item.querySelector("p")).toHaveAttribute("title", "Start web — failed 2 times · try 1");
  expect(within(item).getByRole("link", { name: "Details" })).toHaveAttribute(
    "href",
    `/?task=${newest.id}`,
  );
});

it("warns while nodes run different versions", async () => {
  const at = (id: string, version?: string) => ({
    ...NODE,
    id,
    name: id,
    status: { ...NODE.status, version },
  });
  // 버전을 모르는 노드(옛 노드)는 세지 않고, 같은 버전은 한 번만 보인다. Debian 순서로 보인다(~는
  // 정식 버전보다 낮다).
  mockLists({
    node: [at("a", "0.10.0"), at("b", "0.9.0"), at("c", "0.9.0"), at("d"), at("e", "0.10.0~rc1")],
    vm: [],
  });
  server.use(cluster("a"));
  const { unmount } = renderPage(<DashboardPage />);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Nodes run different Orbivisor versions (0.9.0, 0.10.0~rc1, 0.10.0). Finish the upgrade on every node.",
  );
  expect(screen.getByText(/^leader a · /)).toHaveTextContent("leader a · mixed versions · 5 nodes");
  unmount();

  mockLists({ node: [at("a", "0.10.0"), at("b", "0.10.0"), at("d")], vm: [] });
  renderPage(<DashboardPage />);
  await nodesLoaded(3, 3);
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  expect(screen.getByText(/^leader a · /)).toHaveTextContent("leader a · version 0.10.0 · 3 nodes");
});

it("lists the license notice in what needs attention (plans 110-2, 119)", async () => {
  mockLists({ node: [NODE], vm: [] });
  server.use(
    cluster("n1"),
    http.get(apiUrl("/license"), () =>
      HttpResponse.json({ ...activeLicense(), state: "none", used: 1, entitled: 0, keys: [] }),
    ),
  );
  renderPage(<DashboardPage />);
  const list = await screen.findByRole("region", { name: "Needs your attention" });
  const item = await waitFor(() => {
    const el = list.querySelector<HTMLElement>('[data-attention-kind="subscription"]');
    expect(el).not.toBeNull();
    return el!;
  });
  expect(item).toHaveTextContent("This cluster has no license key.");
  expect(within(item).getByRole("link", { name: "License settings" })).toHaveAttribute(
    "href",
    "/settings/license",
  );
});

it("lists favorites with their state and a power button", async () => {
  const web = vm("web", "running");
  const db = vm("db", "stopped");
  const gone = vm("gone", "stopped");
  for (const ref of [web, db, gone]) {
    setPin(ADMIN.user, { kind: "vm", id: ref.id, name: ref.name }, true);
  }
  setPin(ADMIN.user, { kind: "node", id: NODE.id, name: NODE.name }, true);
  const local = pool("local");
  setPin(ADMIN.user, { kind: "storage-pool", id: local.id, name: "local" }, true);
  mockLists({ node: [NODE], vm: [web, db], "storage-pool": [local] });
  let started = false;
  server.use(
    cluster("n1"),
    http.post(apiUrl(`/vms/${db.id}/actions/start`), () => {
      started = true;
      return HttpResponse.json(task("t1", "vm-start", db.id), { status: 202 });
    }),
  );
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "Favorites" });
  const list = await within(card).findByRole("list", { name: "Favorites" });
  // 지운 VM은 빠진다.
  await vi.waitFor(() => expect(within(list).getAllByRole("listitem")).toHaveLength(4));
  expect(within(list).getByRole("link", { name: "node-a" })).toHaveAttribute(
    "href",
    "/nodes/node-a",
  );
  expect(within(list).getByRole("link", { name: "local" })).toHaveAttribute(
    "href",
    "/storage-pools?pool=local",
  );
  const webItem = within(list).getByRole("link", { name: "web" }).closest("li")!;
  expect(webItem).toHaveTextContent("Running");
  // 실행 중이면 정지(확인), 꺼져 있으면 시작(바로)
  await userEvent.click(within(webItem).getByRole("button", { name: "Stop web" }));
  expect(await screen.findByRole("alertdialog", { name: "Stop web?" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await userEvent.click(within(list).getByRole("button", { name: "Start db" }));
  await vi.waitFor(() => expect(started).toBe(true));
});

it("leaves out the empty favorites card and hides power buttons from viewers", async () => {
  const web = vm("web", "running");
  setPin(ADMIN.user, { kind: "vm", id: web.id, name: "web" }, true);
  mockLists({ node: [NODE], vm: [web] });
  server.use(cluster("n1"));
  const { unmount } = renderPage(<DashboardPage />, { as: VIEWER });
  const card = await screen.findByRole("region", { name: "Favorites" });
  expect(await within(card).findByRole("link", { name: "web" })).toBeInTheDocument();
  expect(within(card).queryByRole("button")).not.toBeInTheDocument();
  unmount();

  // 즐겨찾기가 없으면 빈 카드를 그리지 않는다 — "화면 구성" 중에만 자리와 안내가 보인다
  localStorage.clear();
  const plain = renderPage(<DashboardPage />);
  await nodesLoaded(1, 1);
  expect(screen.queryByRole("region", { name: "Favorites" })).not.toBeInTheDocument();
  plain.unmount();
  renderPage(<DashboardPage />, { url: "/?edit=1" });
  expect(
    await screen.findByText(/^No favorites yet\. Mark VMs, nodes and storage pools/),
  ).toBeInTheDocument();
});

it("walks a new cluster through its first steps", async () => {
  mockLists({ node: [NODE] });
  server.use(cluster("n1"));
  const { unmount } = renderPage(<DashboardPage />);
  let steps = await screen.findByRole("region", { name: "First steps" });
  const items = () => within(steps).getAllByRole("listitem");
  expect(items()[0]).toHaveAttribute("aria-current", "step");
  expect(within(items()[0]!).getByRole("link", { name: "Create a pool" })).toHaveAttribute(
    "href",
    "/storage-pools?create=1",
  );
  unmount();

  // 풀이 있으면 첫 단계는 끝났고 ISO·이미지 단계가 지금 단계다.
  mockLists({ node: [NODE], "storage-pool": [pool("local")] });
  const second = renderPage(<DashboardPage />);
  steps = await screen.findByRole("region", { name: "First steps" });
  await vi.waitFor(() => expect(items()[1]).toHaveAttribute("aria-current", "step"));
  expect(items()[0]).toHaveTextContent("(done)");
  expect(within(items()[0]!).queryByRole("link")).not.toBeInTheDocument();
  expect(within(items()[1]!).getByRole("link", { name: "Upload an OS image" })).toHaveAttribute(
    "href",
    "/images?create=1",
  );
  expect(within(items()[1]!).getByRole("link", { name: "or upload an ISO" })).toHaveAttribute(
    "href",
    "/images?tab=iso&create=1",
  );
  second.unmount();

  mockLists({
    node: [NODE],
    "storage-pool": [pool("local")],
    volume: [volume("root", "local")],
  });
  const third = renderPage(<DashboardPage />);
  steps = await screen.findByRole("region", { name: "First steps" });
  await vi.waitFor(() => expect(items()[2]).toHaveAttribute("aria-current", "step"));
  expect(within(items()[2]!).getByRole("link", { name: "Create a VM" })).toHaveAttribute(
    "href",
    "/vms/-new",
  );
  third.unmount();

  // VM이 생기면 사라진다. viewer에게는 보이지 않는다.
  mockLists({ node: [NODE], "storage-pool": [pool("local")], vm: [vm("web", "stopped")] });
  const fourth = renderPage(<DashboardPage />);
  expect(await screen.findByRole("region", { name: "Recent tasks" })).toBeInTheDocument();
  await nodesLoaded(1, 1);
  expect(screen.queryByRole("region", { name: "First steps" })).not.toBeInTheDocument();
  fourth.unmount();
  mockLists({ node: [NODE] });
  renderPage(<DashboardPage />, { as: VIEWER });
  await nodesLoaded(1, 1);
  expect(screen.queryByRole("region", { name: "First steps" })).not.toBeInTheDocument();
});

it("tells an operator to ask an admin for the pool instead of leaving them stuck", async () => {
  mockLists({ node: [NODE] });
  server.use(cluster("n1"));
  renderPage(<DashboardPage />, { as: OPERATOR });
  const steps = await screen.findByRole("region", { name: "First steps" });
  const items = within(steps).getAllByRole("listitem");
  expect(items[0]).toHaveAttribute("aria-current", "step");
  expect(items[0]).toHaveTextContent("Ask an admin to create a storage pool.");
  // 풀이 없으면 뒤 단계(ISO 올리기·VM 만들기)의 버튼도 없다.
  expect(within(steps).queryByRole("link")).not.toBeInTheDocument();
});

it("stacks the widgets in layout order on a phone while upgrading", async () => {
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
    mockLists({ node: [NODE], vm: [vm("web", "running")] });
    server.use(cluster("n1"), upgrading());
    renderPage(<DashboardPage />);
    await nodesLoaded(1, 1);
    // 자원 줄은 늦게 읽어 들이는 조각이다 — 뜰 때까지 기다린 뒤 차례를 본다.
    await screen.findByRole("region", { name: "Resources" });
    const names = screen.getAllByRole("region").map((r) => {
      const id = r.getAttribute("aria-labelledby");
      return r.getAttribute("aria-label") ?? (id ? document.getElementById(id)?.textContent : "");
    });
    // 화면 안내 → 상태 띠 → 지금 처리할 것 → 지난 24시간 → 자원 줄 → 노드별 현황(섞인 판: 지난 용량·노드 부하) → … → 경보
    expect(names.slice(0, 7)).toEqual([
      "About this page",
      "Cluster health",
      "Needs your attention",
      "Last 24 hours",
      "Resources",
      "Capacity",
      "Node load",
    ]);
    expect(names).toContain("Active alerts");
    // 섞인 판: 자원 줄의 사용률은 모르고("—") 할당은 노드·VM 목록으로 셈한다
    const cpu = await screen.findByRole("group", { name: "CPU" });
    expect(cpu).toHaveTextContent("—");
    await waitFor(() =>
      expect(cpu.querySelector('[data-fact="Allocated"]')).toHaveTextContent("Allocated2 / 8 vCPU"),
    );
    // 할당은 숫자다(막대 없음), 실행 중은 서버가 말해 줄 때까지 모른다
    expect(within(cpu).queryByRole("meter")).toBeNull();
    // 휴대폰에서는 큰 차트를 그리지 않는다.
    expect(screen.queryByRole("region", { name: "Cluster load" })).not.toBeInTheDocument();
  } finally {
    media.mockRestore();
  }
});

it("leaves out the cluster widgets for a folder-only user instead of loading forever", async () => {
  // 루트 권한이 없는 폴더 사용자(계획 62 리뷰 1): 노드·리더·용량·차트를 묻지 않고 한 줄로 알린다.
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
    http.get(apiUrl("/cluster"), () => {
      asked.push("cluster");
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
    http.get(apiUrl("/metrics/cluster"), () => {
      asked.push("metrics");
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
    ),
  );
  mockLists({ vm: [vm("web", "running")] });
  renderPage(<DashboardPage />, { as: { ...ADMIN, role: "none" } });
  expect(
    await screen.findByText(
      "Nodes, capacity and cluster charts need permission to read the cluster.",
    ),
  ).toBeInTheDocument();
  const health = screen.getByRole("region", { name: "Cluster health" });
  expect(within(health).getByRole("group", { name: "Virtual machines" })).toBeInTheDocument();
  expect(within(health).queryByRole("group", { name: "Nodes" })).not.toBeInTheDocument();
  expect(within(health).queryByRole("group", { name: "CPU" })).not.toBeInTheDocument();
  await vi.waitFor(() => expect(screen.queryByText("Loading…")).not.toBeInTheDocument());
  expect(screen.queryByText("You do not have permission to do this.")).not.toBeInTheDocument();
  expect(asked).toEqual([]);
});

it("puts running and failed tasks first in the recent tasks card (plan 80-9)", () => {
  const at = (n: number, state: "pending" | "running" | "succeeded" | "failed") => ({
    ...task(`019a0f3c-8a10-7000-8000-00000000000${n}`, "vm-start", "x"),
    status: { state, error: null },
  });
  const order = recentTasks(
    [at(1, "running"), at(2, "succeeded"), at(3, "failed"), at(4, "succeeded"), at(5, "pending")],
    4,
  ).map((t) => t.id.slice(-1));
  expect(order).toEqual(["5", "1", "3", "4"]);
});
