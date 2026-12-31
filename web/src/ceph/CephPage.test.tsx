import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { CephStatusView, CephView, Node, Principal, Task } from "@/api/types";
import { CephPage } from "@/ceph/CephPage";
import { resetTasks } from "@/tasks/tasks";
import { CEPH, CEPH_STATUS, DISKS, NET_NODE, NODE, pool, task, vm } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { fillIn, openPanel } from "@/test/composer";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const VIEWER: Principal = { ...ADMIN, name: "view", role: "viewer" };

const NODE_B: Node = {
  ...NODE,
  id: "n2",
  name: "node-b",
  status: { ...NODE.status, online: false },
};
const NODE_D: Node = { ...NODE, id: "n4", name: "node-d" };
const WITNESS: Node = { ...NODE, id: "n5", name: "quorum", spec: { ...NODE.spec, witness: true } };

/** `GET /ceph`와 `GET /ceph/status`의 답 */
function ceph(view: CephView, status: CephStatusView | Response = CEPH_STATUS) {
  server.use(
    http.get(apiUrl("/ceph"), () => HttpResponse.json(view)),
    http.get(apiUrl("/ceph/status"), () =>
      status instanceof Response ? status : HttpResponse.json(status),
    ),
  );
}

/** 화면 머리의 시작 단추로 마법사를 연다. */
async function startSetup(user: ReturnType<typeof userEvent.setup>) {
  const start = await screen.findByRole("button", { name: "Start the Ceph setup" });
  expect(screen.getByText("No Ceph cluster")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  await user.click(start);
}

/** `POST /ceph`에 보낸 본문을 모은다. */
function acceptInit() {
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t-init", "ceph-init", "c1"), { status: 202 });
    }),
  );
  return sent;
}

const NODE_C: Node = { ...NODE, id: "n3", name: "node-c" };

/**
 * 세우기의 요청을 차례대로 모은다(경로와 본문). Task id는 `t-<경로 끝>-<노드|이름>`이고, `tasks`의 상태를 미리 정한다
 * (`fail`에 든 id는 처음 한 번 실패 Task로 돌려준다). 첫 세우기가 실패하지 않으면 그 뒤 `GET /ceph`는 mon 하나짜리 Ceph다.
 */
function acceptSetup(fail: string[] = []) {
  const log: [string, unknown][] = [];
  const failed = new Set<string>();
  let created = false;
  const reply = (path: string) =>
    http.post(apiUrl(path), async ({ request }) => {
      const body = (await request.json()) as { node?: string; name?: string };
      log.push([path, body]);
      let id = `t-${path.split("/").pop()}-${body.node ?? body.name}`;
      if (fail.includes(id) && !failed.has(id)) {
        failed.add(id);
        id = `${id}-failed`;
      } else if (path === "/ceph") {
        created = true;
      }
      return HttpResponse.json(task(id, "ceph-init", "c1"), { status: 202 });
    });
  server.use(
    ...["/ceph", "/ceph/mons", "/ceph/osds", "/ceph/pools", "/ceph/clients"].map(reply),
    http.get(apiUrl("/ceph"), () =>
      created
        ? HttpResponse.json({ ...CEPH, mons: [CEPH.mons[0]], mgrs: ["n1"], osd_nodes: [] })
        : HttpResponse.json({ code: "not_found", message: "no Ceph" }, { status: 404 }),
    ),
    http.get(apiUrl("/nodes/:key/disks"), () => HttpResponse.json(DISKS)),
    http.get(apiUrl("/ceph/status"), () => HttpResponse.json(CEPH_STATUS)),
  );
  return log;
}

/** 이 id들의 Task를 끝난 것으로(실패 id는 실패로) */
function tasksDone(ids: string[], failedIds: string[] = []): Task[] {
  return [
    ...ids.map((id) => {
      const t = task(id, "ceph-init", "c1");
      return { ...t, status: { ...t.status, state: "succeeded" as const } };
    }),
    ...failedIds.map((id) => {
      const t = task(`${id}-failed`, "ceph-init", "c1");
      return { ...t, status: { ...t.status, state: "failed" as const, error: "boom" } };
    }),
  ];
}

/** 노드 패널을 열고 그 노드의 디스크를 고른 뒤 닫는다. */
async function pickDisk(user: ReturnType<typeof userEvent.setup>, node: string, disk: string) {
  const dialog = await openPanel(user, node);
  await user.click(await within(dialog).findByRole("checkbox", { name: disk }));
  await user.click(within(dialog).getByRole("button", { name: "Close" }));
}

const SETUP_IDS = [
  "t-ceph-n1",
  "t-mons-n3",
  "t-mons-n4",
  "t-osds-n1",
  "t-osds-n3",
  "t-osds-n4",
  "t-pools-ceph",
];

it("sets up Ceph from the node map and runs the requests in the same order", async () => {
  mockLists({ node: [NET_NODE, NODE_B, NODE_C, NODE_D, WITNESS], task: tasksDone(SETUP_IDS) });
  const log = acceptSetup();
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  // 노드 지도: 위트니스는 없고, 첫 노드·모니터 둘을 미리 칠한다(꺼진 노드는 역할 없음).
  expect(await screen.findByRole("button", { name: /^First node: node-a/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Network: 10\.0\.0\.0\/24/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^node-c: monitor/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^node-b: Offline/ })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^quorum/ })).not.toBeInTheDocument();
  // 쓰는 중인 디스크는 고를 수 없다.
  const a = await openPanel(user, "node-a");
  expect(await within(a).findByRole("checkbox", { name: "/dev/sda" })).toBeDisabled();
  expect(within(a).getByRole("checkbox", { name: "Monitor" })).toBeDisabled();
  await user.click(within(a).getByRole("button", { name: "Close" }));
  for (const node of ["node-a", "node-c", "node-d"]) {
    await pickDisk(user, node, "/dev/sdb");
  }
  expect(screen.getByRole("button", { name: /^First pool: ceph · 3 copies/ })).toBeInTheDocument();
  // 앱 틀 없이 화면만 그린다.
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  expect(await screen.findByText("Ceph is set up.")).toBeInTheDocument();
  const byId = "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4";
  expect(JSON.stringify(log)).toBe(
    JSON.stringify([
      ["/ceph", { node: "n1", public_network: "10.0.0.0/24" }],
      ["/ceph/mons", { node: "n3" }],
      ["/ceph/mons", { node: "n4" }],
      ["/ceph/osds", { node: "n1", device: byId, wipe: false }],
      ["/ceph/osds", { node: "n3", device: byId, wipe: false }],
      ["/ceph/osds", { node: "n4", device: byId, wipe: false }],
      ["/ceph/pools", { name: "ceph", size: 3 }],
    ]),
  );
  // 진행 지도: 노드마다 그 노드의 단계
  const c = screen.getByRole("group", { name: "node-c" });
  expect(within(c).getByText("Add a Ceph monitor on node-c")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Finish" }));
  expect(await screen.findByText("Health")).toBeInTheDocument();
});

it("follows the bootstrap stages before the monitors", async () => {
  mockLists({
    node: [NET_NODE, NODE_C],
    task: [
      {
        ...task("t-ceph-n1", "ceph-init", "c1"),
        status: {
          state: "running",
          error: null,
          progress: { stage: "installing-packages", done_bytes: 0, total_bytes: 0 },
        },
      } as Task,
    ],
  });
  const log = acceptSetup();
  let created = false;
  server.use(
    http.post(apiUrl("/ceph"), async ({ request }) => {
      log.push(["/ceph", await request.json()]);
      created = true;
      return HttpResponse.json(task("t-ceph-n1", "ceph-init", "c1"), { status: 202 });
    }),
    // 세우는 동안의 Ceph
    http.get(apiUrl("/ceph"), () =>
      created
        ? HttpResponse.json({ ...CEPH, phase: "bootstrapping", mons: [], mgrs: [], osd_nodes: [] })
        : HttpResponse.json({ code: "not_found", message: "no Ceph" }, { status: 404 }),
    ),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  await user.click(await screen.findByRole("button", { name: "Set up Ceph" }));
  const stages = await screen.findByRole("list", { name: "Setup steps" });
  expect(within(stages).getByText("Installing packages")).toHaveAttribute("aria-current", "step");
  expect(within(stages).getByText("Checking the node")).toHaveClass("line-through");
  // 첫 세우기가 끝나기 전에는 모니터를 더하지 않는다(한 번에 하나).
  expect(log.map(([path]) => path)).toEqual(["/ceph"]);
  expect(screen.queryByRole("button", { name: "Finish" })).not.toBeInTheDocument();
});

it("opens the setup straight away from the create board (?create=1)", async () => {
  mockLists({ node: [NET_NODE, NODE_C] });
  acceptSetup();
  renderPage(<CephPage />, { url: "/?create=1" });
  expect(await screen.findByRole("button", { name: /^First node: node-a/ })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Start the Ceph setup" })).not.toBeInTheDocument();
});

it("sends the networks the admin typed and makes a pool only with Ceph disks", async () => {
  mockLists({ node: [NODE], task: tasksDone(["t-ceph-n1"]) });
  const log = acceptSetup();
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  // 인터페이스를 모르는 노드는 채우지 않는다(비우면 서버가 정한다).
  const net = await openPanel(user, "Network");
  expect(within(net).getByLabelText("Public network")).toHaveValue("");
  await fillIn(user, "Public network", "192.168.0.0/24", net);
  await fillIn(user, "Cluster network", "10.9.0.0/24", net);
  await user.click(within(net).getByRole("button", { name: "Apply" }));
  // 디스크를 고르지 않으면 풀은 저절로 꺼진다 — 켜면 OSD가 있어야 한다.
  expect(screen.getByRole("button", { name: /^First pool: No pool now/ })).toBeInTheDocument();
  const pool = await openPanel(user, "First pool");
  await user.click(within(pool).getByLabelText(/Create a Ceph pool/));
  await user.click(within(pool).getByRole("button", { name: "Apply" }));
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  expect(
    (await screen.findAllByText(/Choose at least one Ceph disk for the pool/)).length,
  ).toBeGreaterThan(0);
  expect(log).toEqual([]);
  // 막은 패널이 열린다.
  const off = await screen.findByRole("dialog", { name: /^First pool/ });
  await user.click(within(off).getByLabelText(/Create a Ceph pool/));
  await user.click(within(off).getByRole("button", { name: "Apply" }));
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  await waitFor(() =>
    expect(log).toEqual([
      ["/ceph", { node: "n1", public_network: "192.168.0.0/24", cluster_network: "10.9.0.0/24" }],
    ]),
  );
});

it("erases a disk only after its name is typed", async () => {
  mockLists({ node: [NODE], task: tasksDone(["t-ceph-n1", "t-osds-n1", "t-pools-ceph"]) });
  const log = acceptSetup();
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  const a = await openPanel(user, "node-a");
  await user.click(await within(a).findByRole("checkbox", { name: "/dev/sdc" }));
  expect(
    within(a).getByText(
      "The disk is not empty: gpt partition table, ext4 filesystem. Everything on it is erased.",
    ),
  ).toBeInTheDocument();
  await user.click(within(a).getByRole("button", { name: "Close" }));
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  expect(log).toEqual([]);
  const again = await screen.findByRole("dialog", { name: /^node-a/ });
  await fillIn(user, "Type /dev/sdc to erase all data on it", "sdc", again);
  await user.click(within(again).getByRole("button", { name: "Close" }));
  // 디스크 하나 — 사본 1은 확인해야 한다.
  const pool = await openPanel(user, "First pool");
  await user.click(within(pool).getByLabelText("I understand that there is no redundancy"));
  await user.click(within(pool).getByRole("button", { name: "Apply" }));
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  await waitFor(() =>
    expect(log.slice(1)).toEqual([
      ["/ceph/osds", { node: "n1", device: "/dev/sdc", wipe: true }],
      ["/ceph/pools", { name: "ceph", size: 1 }],
    ]),
  );
});

it("stops at a failed step and retries it without repeating the done steps", async () => {
  mockLists({
    node: [NET_NODE, NODE_C, NODE_D],
    task: tasksDone(SETUP_IDS, ["t-mons-n3"]),
  });
  const log = acceptSetup(["t-mons-n3"]);
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  await screen.findByRole("button", { name: /^node-c: monitor/ });
  await user.click(screen.getByRole("button", { name: "Set up Ceph" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Add a Ceph monitor on node-c failed: boom",
  );
  // 실패에서 멈춘다: 다음 모니터를 내지 않는다.
  expect(log.map(([path, body]) => `${path} ${(body as { node: string }).node}`)).toEqual([
    "/ceph n1",
    "/ceph/mons n3",
  ]);
  await user.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText("Ceph is set up.")).toBeInTheDocument();
  expect(log.map(([path, body]) => `${path} ${(body as { node?: string }).node ?? ""}`)).toEqual([
    "/ceph n1",
    "/ceph/mons n3",
    "/ceph/mons n3",
    "/ceph/mons n4",
  ]);
});

it("shows why setting up failed and retries on the same node", async () => {
  mockLists({
    node: [NET_NODE],
    task: [
      {
        ...task("t-ceph-n1-failed", "ceph-init", "c1"),
        status: { state: "failed", error: "apt-get install failed" },
      } as Task,
    ],
  });
  const log = acceptSetup(["t-ceph-n1"]);
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await startSetup(user);
  await user.click(await screen.findByRole("button", { name: "Set up Ceph" }));
  expect(
    await screen.findByText("Setting up Ceph failed: apt-get install failed"),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Retry" }));
  // 다시 하면 노드만 보낸다(옛 마법사와 같음).
  await waitFor(() =>
    expect(log).toEqual([
      ["/ceph", { node: "n1", public_network: "10.0.0.0/24" }],
      ["/ceph", { node: "n1" }],
    ]),
  );
});

it("tells other roles that no Ceph is set up", async () => {
  mockLists({ node: [NODE] });
  renderPage(<CephPage />, { as: VIEWER });
  expect(await screen.findByText(/No Ceph cluster is set up/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Start the Ceph setup" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Set up Ceph" })).not.toBeInTheDocument();
});

it("shows the health, daemons, OSDs, placement groups and pools", async () => {
  mockLists({ node: [NODE] });
  ceph(CEPH);
  renderPage(<CephPage />, { as: VIEWER });
  expect(await screen.findByText("HEALTH_WARN")).toBeInTheDocument();
  const checks = screen.getByRole("list", { name: "Health checks" });
  expect(within(checks).getByText("OSD_DOWN").closest("li")).toHaveTextContent(
    "WRN OSD_DOWN 1 osds down",
  );
  expect(within(checks).getByText("MON_DOWN").closest("li")).toHaveTextContent("(muted)");
  const mons = screen.getByRole("table", { name: "Monitors: 3 (2 in quorum)" });
  expect(within(mons).getByText("node-c").closest("tr")).toHaveTextContent("Out of quorum");
  expect(screen.getByText("node-a (active) · standby: node-b")).toBeInTheDocument();
  expect(screen.getByText(/3 GiB used, 77 GiB of 80 GiB available/)).toBeInTheDocument();
  const pgs = screen.getByRole("list", { name: "Placement group states" });
  expect(
    within(pgs)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["120 active+clean", "9 active+undersized"]);
  const osds = screen.getByRole("table", { name: "OSDs: 3 up, 3 in, 4 total on 2 hosts" });
  expect(within(osds).getByText("node-a: 1 of 2 up")).toBeInTheDocument();
  expect(within(osds).getByText("osd.1").closest("tr")).toHaveTextContent("/dev/sdcssddownin");
  expect(within(osds).getByText("osd.3").closest("tr")).toHaveTextContent("osd.3——upout—");
  const pools = screen.getByRole("table", { name: "Pools" });
  expect(within(pools).getByRole("link", { name: "vms" })).toHaveAttribute(
    "href",
    "/storage-pools",
  );
  expect(within(pools).getByText("vmpool").closest("tr")).toHaveTextContent(
    "vmpoolvms21Node1 GiB (3.8%)25 GiB",
  );
  // 뷰어는 바꾸지 못한다.
  expect(screen.queryByRole("button", { name: "Add monitor" })).not.toBeInTheDocument();
});

it("shows recovery with time left, OSD latency and what losing a node would do", async () => {
  mockLists({ node: [NODE] });
  const [first, ...rest] = CEPH_STATUS.osds;
  ceph(
    CEPH,
    HttpResponse.json({
      ...CEPH_STATUS,
      osds: [{ ...first!, commit_latency_ms: 12, apply_latency_ms: 12 }, ...rest],
      recovery: {
        degraded_objects: 30,
        degraded_total: 600,
        misplaced_objects: 0,
        misplaced_total: 600,
        unfound_objects: 0,
        recovering_bytes_per_sec: 2097152,
        recovering_objects_per_sec: 1,
      },
    }),
  );
  renderPage(<CephPage />, { as: VIEWER });
  expect(
    await screen.findByText("5.0% degraded · 0.0% misplaced · 2 MiB/s · about 30s left"),
  ).toBeInTheDocument();
  expect(screen.getByRole("meter", { name: "Recovery" })).toHaveAttribute("aria-valuenow", "95");
  const osds = screen.getByRole("table", { name: "OSDs: 3 up, 3 in, 4 total on 2 hosts" });
  expect(within(osds).getByText("osd.2").closest("tr")).toHaveTextContent(
    "1 GiB / 20 GiB (5%)12 ms",
  );
  expect(
    screen.getByText(
      "If one node is lost: pools .mgr, vmpool stay degraded because too few nodes are left for all copies.",
    ),
  ).toBeInTheDocument();
});

it("warns when the status is old and says when it cannot be read at all", async () => {
  mockLists({ node: [NODE] });
  ceph(CEPH, HttpResponse.json({ ...CEPH_STATUS, stale: true, error: "no monitor answered" }));
  const { unmount } = renderPage(<CephPage />);
  expect(await screen.findByText(/It cannot be read now: no monitor answered/)).toBeInTheDocument();
  unmount();
  ceph(
    CEPH,
    HttpResponse.json(
      { code: "ceph_unreachable", message: "cannot read the Ceph status from any monitor node: x" },
      { status: 503 },
    ),
  );
  renderPage(<CephPage />);
  expect(
    await screen.findByText(
      "Could not read the Ceph status: cannot read the Ceph status from any monitor node: x",
    ),
  ).toBeInTheDocument();
  // 상태를 읽지 못해도 동작 단추는 있다.
  expect(screen.getByRole("button", { name: "Add Ceph disk (OSD)" })).toBeEnabled();
});

it("shows the last error of an unfinished setup and retries it", async () => {
  mockLists({ node: [NODE] });
  ceph({
    ...CEPH,
    phase: "bootstrapping",
    mons: [],
    mgrs: [],
    osd_nodes: [],
    last_error: "timed out waiting for quorum",
  });
  const sent = acceptInit();
  renderPage(<CephPage />);
  const user = userEvent.setup();
  expect(await screen.findByText("timed out waiting for quorum")).toBeInTheDocument();
  expect(screen.getByText("Setting up Ceph did not finish.")).toBeInTheDocument();
  // 준비되기 전에는 더하기를 막는다(클라이언트 꾸러미는 된다).
  expect(screen.getByRole("button", { name: "Add monitor" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Install client packages" })).toBeEnabled();
  await user.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText("Set up Ceph on node-a")).toBeInTheDocument();
  expect(sent).toEqual([{ node: "n1" }]);
});

it("moves an unfinished setup off an offline node", async () => {
  // n2(오프라인)에서 돌다 만 부트스트랩 Task는 버려진 것으로 보고, 온라인 노드를 골라 다시 한다.
  const stuck = task("t-old", "ceph-init", "c1");
  mockLists({
    node: [NODE, NODE_B, NODE_D, WITNESS],
    task: [
      {
        ...stuck,
        spec: { ...stuck.spec, node: "n2" },
        status: { ...stuck.status, state: "running" },
      },
    ],
  });
  ceph({
    ...CEPH,
    phase: "bootstrapping",
    mons: [],
    mgrs: [],
    osd_nodes: [],
    init_node: "n2",
    tasks: ["t-old"],
  });
  const sent = acceptInit();
  renderPage(<CephPage />);
  const user = userEvent.setup();
  const select = await screen.findByLabelText("node-b is offline; set Ceph up on");
  expect(
    within(select)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["node-a", "node-d"]);
  await user.selectOptions(select, "n4");
  await user.click(screen.getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(sent).toEqual([{ node: "n4" }]));
});

it("adds a monitor from the quick card and warns about an even count", async () => {
  mockLists({ node: [NODE, NODE_D, WITNESS] });
  ceph(CEPH);
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph/mons"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t-mon", "ceph-mon-add", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Add monitor" }));
  const card = await screen.findByRole("form", { name: "Add a Ceph monitor" });
  // mon이 있는 노드와 위트니스는 고를 수 없다.
  expect(
    within(card)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["node-d"]);
  expect(within(card).getByText(/An odd number of monitors/)).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Add a Ceph monitor on node-d")).toBeInTheDocument();
  expect(sent).toEqual([{ node: "n4" }]);
});

it("does not add a sixth monitor", async () => {
  mockLists({ node: [NODE, NODE_D] });
  const five = ["n1", "n2", "n3", "n6", "n7"].map((node, i) => ({
    node,
    name: `m${i}`,
    addr: `10.0.0.${i + 1}`,
  }));
  ceph({ ...CEPH, mons: five });
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Add monitor" }));
  expect(await screen.findByText(/already has 5 monitors/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Create ↵/ })).not.toBeInTheDocument();
});

it("removes an OSD only after its name is typed and blocks hosts that are not nodes", async () => {
  mockLists({ node: [NODE] });
  const osds = CEPH_STATUS.osds.map((o) => (o.host === "node-a" ? { ...o, node: "node-a" } : o));
  ceph(CEPH, { ...CEPH_STATUS, osds });
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph/osds/:id/remove"), async ({ request, params }) => {
      sent.push([params.id, await request.json()]);
      return HttpResponse.json(task("t-rm", "ceph-osd-remove", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: /^OSDs:/ });
  // node-b는 Orbivisor 노드로 찾지 못한 호스트다.
  await user.click(within(table).getByRole("button", { name: "Actions for osd.2" }));
  expect(await screen.findByRole("menuitem", { name: /^Remove/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.keyboard("{Escape}");
  await user.click(within(table).getByRole("button", { name: "Actions for osd.0" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Remove osd.0" });
  const confirm = within(dialog).getByRole("button", { name: "Remove" });
  expect(confirm).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox"), "osd.0");
  await user.click(within(dialog).getByRole("checkbox", { name: /Wipe the disk/ }));
  await user.click(confirm);
  await waitFor(() => expect(sent).toEqual([["0", { zap: true }]]));
});

it("restarts the daemons one node at a time from the title row and can upgrade first", async () => {
  mockLists({ node: [NODE] });
  ceph(CEPH, CEPH_STATUS);
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph/restart"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t-rr", "ceph-rolling-restart", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Rolling restart" }));
  const dialog = await screen.findByRole("alertdialog", {
    name: "Restart the Ceph daemons one node at a time?",
  });
  await user.click(within(dialog).getByRole("checkbox", { name: /Also upgrade the packages/ }));
  await user.click(within(dialog).getByRole("button", { name: "Upgrade and restart" }));
  await waitFor(() => expect(sent).toEqual([{ upgrade: true }]));
});

it("changes a pool policy after a preview and the typed name, and blocks foreign pools", async () => {
  mockLists({ node: [NODE] });
  ceph(CEPH, CEPH_STATUS);
  const previews: unknown[] = [];
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph/pools/:pool/preview"), async ({ request }) => {
      const body = (await request.json()) as { size?: number; allow_min_size_one?: boolean };
      previews.push(body);
      if (body.size === 3) {
        return HttpResponse.json(
          {
            code: "bad_request",
            message: "size 3 needs OSDs on at least 3 hosts (now 2)",
          },
          { status: 400 },
        );
      }
      return HttpResponse.json({
        pool: "vmpool",
        storage_pool: "vms",
        before: { size: 2, min_size: 1, failure_domain: "host", rule: "replicated_rule" },
        after: { size: 2, min_size: 2, failure_domain: "host", rule: "replicated_rule" },
        places: 2,
        moves_data: false,
        written_bytes: 0,
        freed_bytes: 0,
        loss_blocks_io: true,
        refill: false,
        warnings: ["loss-blocks-io", "no-refill"],
      });
    }),
    http.post(apiUrl("/ceph/pools/:pool/policy"), async ({ request, params }) => {
      sent.push([params.pool, await request.json()]);
      return HttpResponse.json(task("t-pc", "ceph-pool-change", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: "Pools" });
  expect(
    within(table).getByRole("columnheader", { name: "Minimum copies (min_size)" }),
  ).toBeVisible();
  // .mgr는 Orbivisor 풀이 아니다.
  await user.click(within(table).getByRole("button", { name: "Actions for .mgr" }));
  expect(await screen.findByRole("menuitem", { name: /^Change policy/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.keyboard("{Escape}");
  await user.click(within(table).getByRole("button", { name: "Actions for vmpool" }));
  await user.click(await screen.findByRole("menuitem", { name: "Change policy" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Change the policy of vmpool" });
  const confirm = within(dialog).getByRole("button", { name: "Change" });
  await user.type(within(dialog).getByRole("textbox"), "vmpool");
  // 아무것도 고르지 않으면 바꿀 수 없다.
  expect(confirm).toBeDisabled();
  await user.selectOptions(within(dialog).getByLabelText("Copies (size)"), "3");
  expect(
    await within(dialog).findByText("size 3 needs OSDs on at least 3 hosts (now 2)"),
  ).toBeVisible();
  expect(confirm).toBeDisabled();
  await user.selectOptions(within(dialog).getByLabelText("Copies (size)"), "");
  await user.selectOptions(within(dialog).getByLabelText("Minimum copies (min_size)"), "2");
  const preview = await within(dialog).findByRole("list", { name: "Preview" });
  expect(within(preview).getByText("Copies/min_size: 2/1 → 2/2")).toBeVisible();
  expect(
    within(preview).getByText("Losing one failure domain stops reads and writes on this pool"),
  ).toBeVisible();
  await waitFor(() => expect(confirm).toBeEnabled());
  await user.click(confirm);
  await waitFor(() => expect(sent).toEqual([["vmpool", { min_size: 2 }]]));
  expect(previews).toContainEqual({ min_size: 2 });
});

it("shows where the node labels put the Ceph hosts and matches them after a confirm", async () => {
  mockLists({ node: [NODE] });
  ceph(CEPH, CEPH_STATUS);
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/ceph/crush"), () =>
      HttpResponse.json({
        hosts: [
          {
            host: "node-a",
            node: "node-a",
            now: {},
            want: { room: "hall", rack: "r1" },
            moves: true,
          },
          { host: "far", now: { rack: "r9" }, want: { rack: "r9" }, moves: false },
        ],
        problems: [],
      }),
    ),
    http.post(apiUrl("/ceph/crush"), () => {
      sent.push("crush");
      return HttpResponse.json(task("t-crush", "ceph-crush-sync", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: "Rack layout" });
  const row = within(table).getByText("node-a").closest("tr")!;
  expect(row).toHaveTextContent("node-aDefaulthall / r1To move");
  expect(within(table).getByText("far").closest("tr")).toHaveTextContent("farr9—In place");
  await user.click(screen.getByRole("button", { name: "Match the labels" }));
  const dialog = await screen.findByRole("alertdialog", {
    name: "Match CRUSH to the node labels?",
  });
  expect(dialog).toHaveTextContent("Moves 1 host(s)");
  await user.click(within(dialog).getByRole("button", { name: "Match the labels" }));
  await waitFor(() => expect(sent).toEqual(["crush"]));
});

it("shows the client key name and rotates or revokes it after a confirm", async () => {
  mockLists({ node: [NODE] });
  ceph(
    {
      ...CEPH,
      client: {
        id: "orbivisor-1",
        generation: 1,
        rotating: false,
        old: [{ id: "orbivisor", retired_at: 5 }],
      },
    },
    CEPH_STATUS,
  );
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/ceph/keys/rotate"), () => {
      sent.push("rotate");
      return HttpResponse.json(task("t-rot", "ceph-key-rotate", "c1"), { status: 202 });
    }),
    http.post(apiUrl("/ceph/keys/revoke"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t-rev", "ceph-key-revoke", "c1"), { status: 202 });
    }),
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  expect(await screen.findByText("client.orbivisor-1")).toBeInTheDocument();
  expect(screen.getByText("Old keys not revoked: client.orbivisor")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Rotate key" }));
  let dialog = await screen.findByRole("alertdialog", { name: "Rotate the client key?" });
  await user.click(within(dialog).getByRole("button", { name: "Rotate key" }));
  await waitFor(() => expect(sent).toEqual(["rotate"]));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "Revoke old keys" }));
  dialog = await screen.findByRole("alertdialog", { name: "Revoke the old client keys?" });
  expect(dialog).toHaveTextContent("Deletes client.orbivisor from Ceph");
  await user.click(within(dialog).getByRole("checkbox"));
  await user.click(within(dialog).getByRole("button", { name: "Revoke old keys" }));
  await waitFor(() => expect(sent).toEqual(["rotate", { force: true }]));
});

// 계획 194: 파일 시스템 칸 — MDS마다 상태, standby 없음, 만들기 전부터 켜진 VM. 옛 노드가 있으면 단추가 없다.
const FS_NODES = [NODE, { ...NODE_B, status: NODE.status }, NODE_C].map((n) => ({
  ...n,
  status: { ...n.status, online: true, features: ["ceph-fs"] },
}));
const FS = {
  name: "files",
  active: "node-a",
  standby: ["node-b"],
  state: "active",
  clients: 3,
  used_bytes: 3 * 2 ** 30,
  available_bytes: 2 ** 40,
};
const FILES = pool("files", {
  backend: { kind: "cephfs", fs: "files", conf: CEPH.managed_conf },
});

it("shows the file system with each metadata server and removes one after its name is typed", async () => {
  mockLists({ node: FS_NODES, "storage-pool": [FILES] });
  ceph(
    { ...CEPH, fs: "files", fs_made: true, mds: ["n1", "n2", "n3"] },
    { ...CEPH_STATUS, fs: FS },
  );
  const sent: string[] = [];
  server.use(
    http.delete(apiUrl("/ceph/mds/:node"), ({ request, params }) => {
      sent.push(`${String(params.node)} ${new URL(request.url).search}`);
      return HttpResponse.json(task("t-mds", "ceph-mds-remove", "c1"), { status: 202 });
    }),
  );
  const { container } = renderPage(<CephPage />);
  const user = userEvent.setup();
  expect(await screen.findByRole("heading", { name: /^File system files/ })).toHaveTextContent(
    "Active",
  );
  expect(screen.getByText(/3 GiB used \(including copies\), 1 TiB available/)).toHaveTextContent(
    "3 clients connected",
  );
  const table = screen.getByRole("table", { name: "Metadata servers (MDS)" });
  const row = (name: string) => within(table).getByText(name).closest("tr")!;
  expect(row("node-a")).toHaveTextContent("Active");
  expect(row("node-b")).toHaveTextContent("Standby");
  expect(row("node-c")).toHaveTextContent("No reply");
  expect(screen.queryByText(/There is no standby MDS/)).not.toBeInTheDocument();
  // 파일 시스템은 하나만 만든다.
  expect(screen.queryByRole("button", { name: "Create file system" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Add MDS" })).toBeEnabled();
  await expectNoAxeViolations(container);
  await user.click(within(table).getByRole("button", { name: "Actions for node-c" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Remove the MDS on node-c" });
  await user.type(within(dialog).getByRole("textbox"), "node-c");
  await user.click(within(dialog).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(sent).toEqual(["node-c ?force=false"]));
});

it("warns when no standby is left and names the VMs that keep the old permissions", async () => {
  mockLists({ node: FS_NODES, "storage-pool": [FILES], vm: [vm("web", "running")] });
  ceph(
    {
      ...CEPH,
      fs: "files",
      fs_made: true,
      mds: ["n1"],
      wide_vms: [vm("web", "running").id, "gone"],
    },
    { ...CEPH_STATUS, fs: { ...FS, standby: [] } },
  );
  renderPage(<CephPage />);
  const user = userEvent.setup();
  expect(await screen.findByText(/There is no standby MDS/)).toBeInTheDocument();
  expect(
    await screen.findByText(/^2 VMs still use the storage permissions .*: gone, web\./),
  ).toBeInTheDocument();
  // 마지막 MDS는 뺄 수 없다.
  const table = screen.getByRole("table", { name: "Metadata servers (MDS)" });
  await user.click(within(table).getByRole("button", { name: "Actions for node-a" }));
  expect(await screen.findByRole("menuitem", { name: /^Remove/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
});

it("shows the file system as stopped when every MDS died", async () => {
  mockLists({ node: FS_NODES, "storage-pool": [FILES] });
  const dead = { ...FS, active: undefined, standby: [], state: "active(laggy)" };
  ceph({ ...CEPH, fs: "files", mds: ["n1"] }, { ...CEPH_STATUS, fs: dead });
  renderPage(<CephPage />);
  expect(await screen.findByRole("heading", { name: /^File system files/ })).toHaveTextContent(
    "Stopped",
  );
});

it("offers to create the file system again when it was not finished, and hides it on old nodes", async () => {
  mockLists({ node: FS_NODES, "storage-pool": [] });
  ceph({ ...CEPH, fs: "files", mds: ["n1"] });
  const { unmount } = renderPage(<CephPage />);
  const user = userEvent.setup();
  expect(await screen.findByText(/The file system is not finished yet/)).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Create file system" })).toBeEnabled();
  // 만들다 멈췄으면 마지막 MDS도 뺄 수 있다(서버와 같은 기준).
  const mds = screen.getByRole("table", { name: "Metadata servers (MDS)" });
  await user.click(within(mds).getByRole("button", { name: "Actions for node-a" }));
  const remove = await screen.findByRole("menuitem", { name: /^Remove/ });
  expect(remove).not.toHaveAttribute("aria-disabled", "true");
  await user.keyboard("{Escape}");
  unmount();
  mockLists({ node: [...FS_NODES, NODE_D], "storage-pool": [] });
  ceph(CEPH);
  renderPage(<CephPage />);
  expect(await screen.findByRole("button", { name: "Create pool" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create file system" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add MDS" })).not.toBeInTheDocument();
});
