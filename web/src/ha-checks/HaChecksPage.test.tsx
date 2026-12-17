import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { HaCheck, Node } from "@/api/types";
import { HaChecksPage } from "@/ha-checks/HaChecksPage";
import { haCheck, NET_NODE, NODE, pool } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const NODES: Node[] = [
  NET_NODE,
  { ...NODE, id: "n2", name: "node-b" },
  { ...NODE, id: "w", name: "wit", spec: { ...NODE.spec, witness: true } },
];
const POOLS = [
  pool("local"),
  pool("nas", { backend: { kind: "nfs", server: "nas", export: "/x" } }),
];
const OPERATOR = { ...ADMIN, name: "ops", role: "operator" as const };

const stor = haCheck("stor", 1, {
  target: { kind: "pool", name: "nas" },
  grace_secs: 15,
  nodes: { "node-b": { kind: "pool", name: "nas" } },
});
const lan = haCheck("lan", 2, {
  role: "vm",
  target: { kind: "ping", addresses: ["10.0.0.1", "10.0.0.2"], via: "bond0", need: 2 },
  on_fail: "fence",
  enabled: false,
});

/** 검사 목록. 바꾼 뒤 다시 읽는 수를 센다. */
function checks(...list: HaCheck[]) {
  const reads = { n: 0 };
  server.use(
    http.get(apiUrl("/ha-checks"), () => {
      reads.n += 1;
      return HttpResponse.json({ revision: 1, items: list });
    }),
  );
  return reads;
}

function cells(table: HTMLElement, name: string) {
  const headers = within(table).getAllByRole("columnheader");
  const row = within(table).getByText(name).closest("tr")!;
  return (header: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === header)];
}

it("lists checks with their target, reaction and grace", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks(stor, lan);
  renderPage(<HaChecksPage />);
  const table = await screen.findByRole("table", { name: "HA failure checks" });
  await within(table).findByText("stor");
  const s = cells(table, "stor");
  expect(s("What it checks")).toHaveTextContent("Shared storage connection");
  expect(s("Target")).toHaveTextContent("pool:nas");
  // 대응을 정하지 않으면 역할의 기본이다.
  expect(s("On failure")).toHaveTextContent("Restart elsewhere(default)");
  expect(s("Wait time")).toHaveTextContent("15 s");
  expect(s("Node overrides")).toHaveTextContent("node-b=pool:nas");
  expect(s("State")).toHaveTextContent("On");
  const l = cells(table, "lan");
  expect(l("Target")).toHaveTextContent("ping:10.0.0.1,10.0.0.2@bond0 need=2");
  expect(l("On failure")).toHaveTextContent("Power off the node");
  // 서버가 쓰지 않은 기본 grace
  expect(l("Wait time")).toHaveTextContent("10 s");
  expect(l("Node overrides")).toHaveTextContent("—");
  expect(l("State")).toHaveTextContent("Off");
  expect(
    within(table)
      .getAllByRole("row")
      .map((r) => r.firstChild?.textContent),
  ).toEqual(["Name", "lan", "stor"]);
});

it("deletes a check and reads the list again", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  const reads = checks(stor);
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/ha-checks/${stor.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Actions for stor" }));
  await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Delete HA check stor?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("HA check stor deleted.")).toBeInTheDocument();
  expect(deleted).toBe(true);
  expect(reads.n).toBe(2);
});

it("lets only admins change checks", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks(stor);
  renderPage(<HaChecksPage />, { as: OPERATOR });
  const table = await screen.findByRole("table", { name: "HA failure checks" });
  await within(table).findByText("stor");
  expect(screen.queryByRole("button", { name: "Create HA check" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Edit stor" })).not.toBeInTheDocument();
});

it("explains HA checks and offers to create one when there are none", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks();
  renderPage(<HaChecksPage />);
  expect(await screen.findByText("No HA checks.")).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 머리의 단추(첫째)와 빈 상태 판의 단추(둘째)가 같은 이름이다 — 빈 상태 판의 것을 누른다
  await userEvent.click(screen.getAllByRole("button", { name: "Create HA check" })[1]!);
  expect(await screen.findByRole("dialog", { name: "Create HA check" })).toBeVisible();
});

// 계획 82-7: 다중 조건 검사 — 문장, "관찰" 배지, "했을 일" 열, 관찰 끝내기, 편집기로 가기
const rack = haCheck("rack", 9, {
  role: "node",
  on_fail: "fence",
  grace_secs: 30,
  observe: true,
  when: {
    kind: "any",
    of: [
      { kind: "power_off" },
      {
        kind: "all",
        of: [
          { kind: "link", iface: "bond0" },
          { kind: "pool", name: "nas" },
        ],
      },
    ],
  },
});
delete (rack.spec as { target?: unknown }).target;
const READY_NODES = NODES.map((n) => ({
  ...n,
  status: { ...n.status, features: ["ha-checks", "rule-builder"] },
}));

it("shows checks with several conditions, what they would have done and ends observing", async () => {
  mockLists({ node: READY_NODES, "storage-pool": POOLS });
  checks(rack, stor);
  let put: { body: unknown; ifMatch: string | null } | undefined;
  server.use(
    http.get(apiUrl("/ha-checks/-observed"), () =>
      HttpResponse.json({
        checks: [
          {
            check: "rack",
            count: 3,
            last_at: 1_795_000_000_000,
            last_node: "node-a",
            last_would: "fence",
            last_detail: "link(bond0) and pool(nas)",
          },
        ],
      }),
    ),
    http.put(apiUrl("/ha-checks/:key"), async ({ request }) => {
      put = { body: await request.json(), ifMatch: request.headers.get("If-Match") };
      return HttpResponse.json(rack);
    }),
  );
  const { router } = renderPage(<HaChecksPage />, { path: "/ha-checks" });
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: "HA failure checks" });
  await within(table).findByText("rack");
  const r = cells(table, "rack");
  expect(r("Name")).toHaveTextContent("rackObserve");
  expect(r("What it checks")).toHaveTextContent("Whole node");
  expect(r("Target")).toHaveTextContent(
    "the node is powered off (checked by BMC), or (link bond0 is down, and pool nas can’t be reached)",
  );
  expect(await within(table).findByText("3")).toBeInTheDocument();
  expect(cells(table, "stor")("Would have acted")).toHaveTextContent("-");
  expect(screen.getByRole("link", { name: "Create with several conditions" })).toHaveAttribute(
    "href",
    "/ha-checks/-new",
  );
  expect(
    screen.getByText(/Observing · would have acted 3 times in the last 7 days/),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "End observing and turn on" }));
  const dialog = await screen.findByRole("alertdialog", {
    name: "End observing rack and turn it on?",
  });
  expect(dialog).toHaveTextContent("It would have acted 3 times in the last 7 days.");
  await user.click(within(dialog).getByRole("button", { name: "End observing and turn on" }));
  await waitFor(() => expect(put).toBeDefined());
  expect(put!.ifMatch).toBe("1");
  expect((put!.body as { spec: Record<string, unknown> }).spec.observe).toBeUndefined();
  expect((put!.body as { spec: Record<string, unknown> }).spec.when).toEqual(rack.spec.when);
  // 다중 조건 검사의 편집은 편집기 쪽으로
  await user.click(screen.getByRole("button", { name: "Edit rack" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/ha-checks/rack"));
});

/** 이름이 `title`로 시작하는 패널 값 단추 */
const panel = (title: string) => screen.getByRole("button", { name: new RegExp(`^${title}`) });

async function openPanelOf(user: ReturnType<typeof userEvent.setup>, title: string) {
  await user.click(panel(title));
  return screen.findByRole("dialog", { name: new RegExp(`^${title}`) });
}

const gone = (title: string) =>
  waitFor(() => expect(screen.queryByRole("dialog", { name: new RegExp(`^${title}`) })).toBeNull());

async function applyIn(
  user: ReturnType<typeof userEvent.setup>,
  dialog: HTMLElement,
  title: string,
) {
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await gone(title);
}

async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  await waitFor(() =>
    expect(screen.getAllByRole("button", { name: "Create HA check" })[0]).toBeEnabled(),
  );
  await user.click(screen.getAllByRole("button", { name: "Create HA check" })[0]!);
  return screen.findByRole("dialog", { name: "Create HA check" });
}

it("creates a check with a node override and reads the list again", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  const reads = checks(stor);
  let body: unknown;
  server.use(
    http.post(apiUrl("/ha-checks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haCheck("uplink", 3), { status: 201 });
    }),
  );
  const { container } = renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await screen.findByText("stor");
  await openCreate(user);
  expect(panel("What it checks")).toHaveAccessibleName(
    /^What it checks: Shared storage connection/,
  );
  expect(panel("Check")).toHaveAccessibleName(/^Check: Link/);
  await expectNoAxeViolations(container, { disable: ["region"] });
  // 대상이 비었다 — 만들기를 누르면 그 창으로
  await user.click(screen.getByRole("button", { name: "Create" }));
  let dialog = await screen.findByRole("dialog", { name: /^Target/ });
  expect(
    within(dialog).getByText("Use an interface name of 1–15 characters without /, : or spaces."),
  ).toBeVisible();
  await user.keyboard("{Escape}");
  await gone("Target");
  dialog = await openPanelOf(user, "What it checks");
  await user.click(within(dialog).getByRole("option", { name: /^VM network/ }));
  await gone("What it checks");
  // VM 네트워크 검사는 풀을 보지 않는다.
  dialog = await openPanelOf(user, "Check");
  expect(within(dialog).getByRole("option", { name: /^Pool/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.keyboard("{Escape}");
  await gone("Check");
  // 인터페이스 후보는 노드들이 보고한 이름이다.
  dialog = await openPanelOf(user, "Target");
  const iface = within(dialog).getByLabelText("Interface");
  expect(iface).toHaveAttribute("list", "ha-check-ifaces");
  expect(
    [...document.querySelectorAll("#ha-check-ifaces option")].map((o) => o.getAttribute("value")),
  ).toEqual(["bond0", "eno1", "eno2", "vmbr0"]);
  await user.type(iface, "vmbr0");
  await applyIn(user, dialog, "Target");
  // 이름은 대상에서 — 자동 검사 이름은 쓸 수 없다
  expect(panel("Name")).toHaveAccessibleName(/^Name: link-vmbr0/);
  dialog = await openPanelOf(user, "Name");
  await user.clear(within(dialog).getByLabelText("Name"));
  await user.type(within(dialog).getByLabelText("Name"), "cluster-link-9");
  expect(within(dialog).getByLabelText("Name")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Names starting with cluster-link- are for the nodes' own cluster link checks.",
    ),
  );
  await user.clear(within(dialog).getByLabelText("Name"));
  await user.type(within(dialog).getByLabelText("Name"), "uplink");
  await applyIn(user, dialog, "Name");
  dialog = await openPanelOf(user, "On failure");
  await user.click(within(dialog).getByRole("option", { name: /^Restart elsewhere/ }));
  await gone("On failure");
  dialog = await openPanelOf(user, "Wait and state");
  await user.type(within(dialog).getByLabelText("Wait time (seconds)"), "30");
  await applyIn(user, dialog, "Wait and state");
  dialog = await openPanelOf(user, "Node overrides");
  await user.click(within(dialog).getByRole("button", { name: "Add node override" }));
  // 위트니스는 고를 수 없고, 남은 첫 노드가 골라진다.
  const node = within(dialog).getByLabelText("Node of override 1");
  expect(within(node).queryByRole("option", { name: "wit" })).not.toBeInTheDocument();
  expect(node).toHaveValue("node-a");
  await user.selectOptions(node, "node-b");
  await user.type(within(dialog).getByLabelText("Interface on node-b"), "br-vm");
  await applyIn(user, dialog, "Node overrides");
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("HA check uplink created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "uplink",
    spec: {
      role: "vm",
      target: { kind: "link", iface: "vmbr0" },
      on_fail: "restart_elsewhere",
      grace_secs: 30,
      nodes: { "node-b": { kind: "link", iface: "br-vm" } },
      enabled: true,
    },
  });
  // watch 종류가 아니므로 만든 뒤 목록을 다시 읽는다.
  await waitFor(() => expect(reads.n).toBe(2));
});

it("picks the only shared pool for a storage pool check", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks();
  let body: unknown;
  server.use(
    http.post(apiUrl("/ha-checks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haCheck("pool-nas", 3), { status: 201 });
    }),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await openCreate(user);
  let dialog = await openPanelOf(user, "Check");
  await user.click(within(dialog).getByRole("option", { name: /^Pool/ }));
  await gone("Check");
  // 공유 풀이 하나뿐이라 그것(로컬 풀은 고를 수 없다)
  expect(panel("Target")).toHaveAccessibleName(/^Target: pool:nas/);
  expect(panel("Name")).toHaveAccessibleName(/^Name: pool-nas/);
  dialog = await openPanelOf(user, "Target");
  expect(
    within(dialog)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["nas"]);
  await user.keyboard("{Escape}");
  await gone("Target");
  // 스토리지 역할은 라이브 마이그레이션을 쓰지 않는다.
  dialog = await openPanelOf(user, "On failure");
  expect(within(dialog).queryByRole("option", { name: /^Live migrate/ })).toBeNull();
  await user.keyboard("{Escape}");
  await gone("On failure");
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("HA check pool-nas created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "pool-nas",
    spec: { role: "storage", target: { kind: "pool", name: "nas" }, grace_secs: 10, enabled: true },
  });
});

it("replaces a check with its revision and keeps unchanged checks from saving", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks(lan);
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.put(apiUrl(`/ha-checks/${lan.id}`), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json(lan);
    }),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Edit lan" }));
  await screen.findByRole("dialog", { name: "Edit lan" });
  // 바꾼 것이 없으면 보내지 않는다
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(sent).toEqual([]);
  await user.click(screen.getByRole("button", { name: "Edit lan" }));
  await screen.findByRole("dialog", { name: "Edit lan" });
  expect(panel("Target")).toHaveAccessibleName(/^Target: ping:10.0.0.1,10.0.0.2@bond0 need=2/);
  let dialog = await openPanelOf(user, "Target");
  expect(within(dialog).getByLabelText("Addresses")).toHaveValue("10.0.0.1, 10.0.0.2");
  expect(within(dialog).getByLabelText("Need")).toHaveValue("2");
  await user.clear(within(dialog).getByLabelText("Need"));
  await user.type(within(dialog).getByLabelText("Need"), "3");
  await applyIn(user, dialog, "Target");
  await user.click(screen.getByRole("button", { name: "Save" }));
  dialog = await screen.findByRole("dialog", { name: /^Target/ });
  expect(
    within(dialog).getByText("Need is a whole number from 1 to the number of addresses."),
  ).toBeVisible();
  await user.clear(within(dialog).getByLabelText("Need"));
  await applyIn(user, dialog, "Target");
  dialog = await openPanelOf(user, "Wait and state");
  await user.click(within(dialog).getByLabelText("Check on all nodes"));
  await applyIn(user, dialog, "Wait and state");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("HA check lan saved.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      ifMatch: "1",
      body: {
        labels: {},
        spec: {
          role: "vm",
          target: { kind: "ping", addresses: ["10.0.0.1", "10.0.0.2"], via: "bond0", need: 1 },
          on_fail: "fence",
          grace_secs: 10,
          enabled: true,
        },
      },
    },
  ]);
});

it("says why the cluster cannot take checks yet", async () => {
  mockLists({ node: NODES, "storage-pool": POOLS });
  checks();
  server.use(
    http.post(apiUrl("/ha-checks"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node node-b does not support ha-checks yet" },
        { status: 409 },
      ),
    ),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  const sheet = await openCreate(user);
  const dialog = await openPanelOf(user, "Target");
  await user.type(within(dialog).getByLabelText("Interface"), "eth0");
  await applyIn(user, dialog, "Target");
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(await within(sheet).findByRole("alert")).toHaveTextContent(
    "The cluster is being upgraded: node node-b does not support ha-checks yet",
  );
});

it("asks the server which nodes fail the check now", async () => {
  const ready = NODES.map((n) => ({
    ...n,
    status: { ...n.status, features: ["ha-checks", "rule-builder"] },
  }));
  mockLists({ node: ready, "storage-pool": POOLS });
  checks();
  const asked: unknown[] = [];
  server.use(
    http.post(apiUrl("/ha-checks/-preview"), async ({ request }) => {
      asked.push(await request.json());
      return HttpResponse.json({
        expression: "link(bond0)",
        notes: [],
        nodes: [
          { node: "node-a", truth: "true", outcome: "warn", leaves: [] },
          { node: "node-b", truth: "false", outcome: "nothing", leaves: [] },
        ],
      });
    }),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await openCreate(user);
  // 대상이 비어 있으면 묻지 않는다
  const dialog = await openPanelOf(user, "Target");
  await user.type(within(dialog).getByLabelText("Interface"), "bond0");
  await applyIn(user, dialog, "Target");
  expect(
    (await screen.findAllByText("Failing now on node-a: the action runs after the wait"))[0],
  ).toBeVisible();
  expect(asked.at(-1)).toEqual({
    spec: {
      role: "storage",
      when: { kind: "link", iface: "bond0" },
      grace_secs: 10,
      enabled: true,
      on_fail: "warn",
    },
  });
});

it("creates a similar check from a row but not from a check with several conditions", async () => {
  mockLists({ node: READY_NODES, "storage-pool": POOLS });
  checks(stor, rack);
  let body: unknown;
  server.use(
    http.get(apiUrl("/ha-checks/-observed"), () => HttpResponse.json({ checks: [] })),
    http.post(apiUrl("/ha-checks/-preview"), () =>
      HttpResponse.json({ expression: "", notes: [], nodes: [] }),
    ),
    http.post(apiUrl("/ha-checks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haCheck("stor-2", 3), { status: 201 });
    }),
  );
  renderPage(<HaChecksPage />);
  const user = userEvent.setup();
  await screen.findByText("stor");
  await user.click(screen.getByRole("button", { name: "Actions for rack" }));
  expect(screen.queryByRole("menuitem", { name: "Create similar…" })).toBeNull();
  await user.keyboard("{Escape}");
  await user.click((await rowMenuItem("stor", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create HA check" });
  expect(panel("Name")).toHaveAccessibleName(/^Name: stor-2/);
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({ name: "stor-2", spec: { ...stor.spec, enabled: true } });
});
