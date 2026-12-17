import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { HaGroupsPage } from "@/ha-groups/HaGroupsPage";
import { haGroup, NODE, vm } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

function node(id: string, name: string, witness = false): Node {
  return { ...NODE, id, name, spec: { ...NODE.spec, witness } };
}

const NODES = [
  node("n1", "node-a"),
  node("n2", "node-b"),
  node("n3", "node-c"),
  node("w", "wit", true),
];
const OPERATOR = { ...ADMIN, name: "ops", role: "operator" as const };

const rack = haGroup("rack", 1, {
  nodes: [
    { node: "node-b", priority: 1 },
    { node: "node-a", priority: 2 },
  ],
  restricted: true,
});
const plain = haGroup("plain", 2, { nodes: [{ node: "node-c", priority: 0 }] });
const db = vm("db", "running", {
  spec: {
    ...vm("db", "running").spec,
    ha: { state: "started", group: "rack", max_restart: 1, max_relocate: 1, priority: 50 },
  },
});

function cells(table: HTMLElement, name: string) {
  const headers = within(table).getAllByRole("columnheader");
  const row = within(table).getByText(name).closest("tr")!;
  return (header: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === header)];
}

it("lists groups with their nodes by priority, options and VMs", async () => {
  mockLists({ "ha-group": [rack, plain], node: NODES, vm: [db, vm("web", "running")] });
  renderPage(<HaGroupsPage />);
  const table = await screen.findByRole("table", { name: "Automatic recovery (HA)" });
  await within(table).findByText("rack");
  const row = cells(table, "rack");
  // 우선순위가 높은 노드부터
  expect(row("Nodes and priority")).toHaveTextContent("node-a (2), node-b (1)");
  expect(row("Options")).toHaveTextContent("Restricted");
  expect(await within(row("VMs")!).findByText("db")).toBeInTheDocument();
  expect(cells(table, "plain")("Options")).toHaveTextContent("—");
  expect(cells(table, "plain")("VMs")).toHaveTextContent("—");
  // 이름 순
  expect(
    within(table)
      .getAllByRole("row")
      .map((r) => r.firstChild?.textContent),
  ).toEqual(["Name", "plain", "rack"]);
});

/** 이름이 `title`로 시작하는 패널 값 단추 */
const panel = (title: string) => screen.getByRole("button", { name: new RegExp(`^${title}`) });

async function openPanelOf(user: ReturnType<typeof userEvent.setup>, title: string) {
  await user.click(panel(title));
  return screen.findByRole("dialog", { name: new RegExp(`^${title}`) });
}

async function closePanel(user: ReturnType<typeof userEvent.setup>, title: string) {
  await user.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: new RegExp(`^${title}`) })).toBeNull(),
  );
}

/** 노드 차례 줄 */
const item = (dialog: HTMLElement, name: string) =>
  within(within(dialog).getByRole("list", { name: "Node order" }))
    .getAllByRole("listitem")
    .find((li) => li.textContent?.includes(name))!;

it("creates a group of every node at the same priority in one click", async () => {
  mockLists({ "ha-group": [rack], node: NODES });
  let body: unknown;
  server.use(
    http.post(apiUrl("/ha-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haGroup("ha-group", 3), { status: 201 });
    }),
  );
  const { container } = renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Create HA group" }));
  await screen.findByRole("dialog", { name: "Create HA group" });
  // 위트니스는 빼고 모든 노드가 같은 차례
  expect(panel("Node order")).toHaveAccessibleName(/^Node order: Equal: node-a, node-b, node-c/);
  expect(panel("Name")).toHaveAccessibleName(/^Name: ha-group/);
  await expectNoAxeViolations(container, { disable: ["region"] });
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("HA group ha-group created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "ha-group",
    spec: {
      nodes: [
        { node: "node-a", priority: 0 },
        { node: "node-b", priority: 0 },
        { node: "node-c", priority: 0 },
      ],
      restricted: false,
      nofailback: false,
    },
  });
});

it("turns the dragged node order into priorities", async () => {
  mockLists({ "ha-group": [rack], node: NODES });
  let body: unknown;
  server.use(
    http.post(apiUrl("/ha-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haGroup("new", 3), { status: 201 });
    }),
  );
  renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Create HA group" }));
  await screen.findByRole("dialog", { name: "Create HA group" });
  const dialog = await openPanelOf(user, "Node order");
  expect(within(dialog).queryByText("wit")).toBeNull();
  expect(within(dialog).getByLabelText("All nodes equal (spread VMs)")).toBeChecked();
  // 단추로 node-c를 맨 위로(a, c, b → c, a, b)
  await user.click(within(dialog).getByRole("button", { name: "Move node-c up" }));
  await user.click(within(dialog).getByRole("button", { name: "Move node-c up" }));
  expect(within(dialog).getByLabelText("All nodes equal (spread VMs)")).not.toBeChecked();
  expect(within(dialog).getByRole("button", { name: "Move node-c up" })).toBeDisabled();
  // 끌어 놓기: node-b를 맨 위(node-c 자리)로
  const transfer = { setData: () => {}, effectAllowed: "" };
  fireEvent.dragStart(item(dialog, "node-b"), { dataTransfer: transfer });
  fireEvent.dragOver(item(dialog, "node-c"), { dataTransfer: transfer });
  fireEvent.drop(item(dialog, "node-c"), { dataTransfer: transfer });
  expect(
    within(within(dialog).getByRole("list", { name: "Node order" }))
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual([
    expect.stringMatching(/^1node-bpriority 3/),
    expect.stringMatching(/^2node-cpriority 2/),
    expect.stringMatching(/^3node-apriority 1/),
  ]);
  await user.click(within(dialog).getByRole("button", { name: "Remove node-a" }));
  await closePanel(user, "Node order");
  expect(panel("Node order")).toHaveAccessibleName(/^Node order: node-b › node-c/);
  // 이미 있는 이름
  const name = await openPanelOf(user, "Name");
  await user.clear(within(name).getByLabelText("Name"));
  await user.type(within(name).getByLabelText("Name"), "rack");
  expect(within(name).getByLabelText("Name")).toHaveAccessibleDescription(
    expect.stringContaining("An HA group with this name already exists."),
  );
  await user.clear(within(name).getByLabelText("Name"));
  await user.type(within(name).getByLabelText("Name"), "new");
  await user.click(within(name).getByRole("button", { name: "Apply" }));
  const options = await openPanelOf(user, "Options");
  await user.click(within(options).getByLabelText("Only on the group's nodes"));
  await user.click(within(options).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Options/ })).toBeNull());
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("HA group new created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "new",
    spec: {
      nodes: [
        { node: "node-b", priority: 3 },
        { node: "node-c", priority: 2 },
      ],
      restricted: true,
      nofailback: false,
    },
  });
});

it("asks for a node before creating", async () => {
  mockLists({ "ha-group": [], node: NODES });
  const post = vi.fn();
  server.use(http.post(apiUrl("/ha-groups"), post));
  renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Create HA group" }));
  await screen.findByRole("dialog", { name: "Create HA group" });
  const dialog = await openPanelOf(user, "Node order");
  for (const n of ["node-a", "node-b", "node-c"]) {
    await user.click(within(dialog).getByRole("button", { name: `Remove ${n}` }));
  }
  await closePanel(user, "Node order");
  await user.click(screen.getByRole("button", { name: "Create" }));
  const again = await screen.findByRole("dialog", { name: /^Node order/ });
  expect(within(again).getByText("Choose at least one node.")).toBeVisible();
  // 더하기 단추로 다시
  await user.click(within(again).getByRole("button", { name: "Add node-b" }));
  expect(item(again, "node-b")).toBeVisible();
  expect(post).not.toHaveBeenCalled();
});

it("creates a similar group from a row", async () => {
  mockLists({ "ha-group": [rack], node: NODES });
  let body: unknown;
  server.use(
    http.post(apiUrl("/ha-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(haGroup("rack-2", 3), { status: 201 });
    }),
  );
  renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  await user.click((await rowMenuItem("rack", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create HA group" });
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "rack-2",
    spec: {
      nodes: [
        { node: "node-a", priority: 2 },
        { node: "node-b", priority: 1 },
      ],
      restricted: true,
      nofailback: false,
    },
  });
});

it("replaces a group with its revision and keeps unchanged groups from saving", async () => {
  mockLists({ "ha-group": [rack], node: NODES });
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.put(apiUrl(`/ha-groups/${rack.id}`), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json(rack);
    }),
  );
  renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  // 바꾼 것이 없으면 보내지 않는다
  await user.click(await screen.findByRole("button", { name: "Edit rack" }));
  await screen.findByRole("dialog", { name: "Edit rack" });
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(sent).toEqual([]);
  await user.click(screen.getByRole("button", { name: "Edit rack" }));
  await screen.findByRole("dialog", { name: "Edit rack" });
  expect(panel("Node order")).toHaveAccessibleName(/^Node order: node-a › node-b/);
  expect(screen.queryByRole("button", { name: /^Name/ })).toBeNull();
  const options = await openPanelOf(user, "Options");
  await user.click(within(options).getByLabelText("No failback"));
  await user.click(within(options).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Options/ })).toBeNull());
  const nodes = await openPanelOf(user, "Node order");
  await user.click(within(nodes).getByRole("button", { name: "Remove node-b" }));
  await closePanel(user, "Node order");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("HA group rack saved.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      ifMatch: "1",
      body: {
        labels: {},
        spec: { nodes: [{ node: "node-a", priority: 2 }], restricted: true, nofailback: true },
      },
    },
  ]);
});

it("says why a group in use cannot be deleted", async () => {
  mockLists({ "ha-group": [rack], node: NODES, vm: [db] });
  server.use(
    http.delete(apiUrl(`/ha-groups/${rack.id}`), () =>
      HttpResponse.json(
        { code: "group_in_use", message: 'HA group "rack" is used by VM "db"' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<HaGroupsPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Actions for rack" }));
  await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Delete HA group rack?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    'The HA group is in use. Take the VMs out of the group first: HA group "rack" is used by VM "db"',
  );
});

it("lets only admins change groups", async () => {
  mockLists({ "ha-group": [rack], node: NODES });
  renderPage(<HaGroupsPage />, { as: OPERATOR });
  const table = await screen.findByRole("table", { name: "Automatic recovery (HA)" });
  await within(table).findByText("rack");
  expect(screen.queryByRole("button", { name: "Create HA group" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Edit rack" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Actions for rack" })).not.toBeInTheDocument();
});

it("explains HA groups and offers to create one when there are none", async () => {
  mockLists({ "ha-group": [], node: NODES, vm: [] });
  renderPage(<HaGroupsPage />);
  expect(await screen.findByText("No HA groups.")).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 머리의 단추(첫째)와 빈 상태 판의 단추(둘째)가 같은 이름이다 — 빈 상태 판의 것을 누른다
  await userEvent.click(screen.getAllByRole("button", { name: "Create HA group" })[1]!);
  expect(await screen.findByRole("dialog", { name: "Create HA group" })).toBeVisible();
});
