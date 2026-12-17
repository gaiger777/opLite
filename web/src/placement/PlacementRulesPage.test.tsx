import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { PlacementRulesPage } from "@/placement/PlacementRulesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { NODE, placementRule, vm } from "@/test/fixtures";
import { ADMIN, findEnabledButton, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

function node(id: string, name: string, labels: Record<string, string> = {}): Node {
  return { ...NODE, id, name, labels };
}

const NODES = [node("n1", "node-a", { zone: "rack-a" }), node("n2", "node-b")];
const VMS = [
  vm("web1", "running", { labels: { app: "web" } }),
  vm("web2", "running", { labels: { app: "web" } }),
  vm("db", "running"),
];
const VIEWER = { ...ADMIN, name: "viewer", role: "viewer" as const };
const SLOW = 30_000;

const spread = placementRule("spread", 1);
const zone = placementRule("zone", 2, {
  kind: "node-affinity",
  vms: undefined,
  vm_tag: "app=db",
  node_tag: "zone=rack-a",
  ha_may_violate: true,
});
const prefer = placementRule("prefer", 3, {
  kind: "soft-node-affinity",
  vms: ["web1"],
  nodes: ["node-b"],
  weight: 20,
  enabled: false,
});

function cells(table: HTMLElement, name: string) {
  const headers = within(table).getAllByRole("columnheader");
  const row = within(table).getByText(name).closest("tr")!;
  return (header: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === header)];
}

const panelOf = (name: string) => screen.getByRole("group", { name: new RegExp(`^${name}(,|$)`) });

async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await findEnabledButton("Create placement rule"));
  return screen.findByRole("dialog", { name: "Create placement rule" });
}

it("lists rules with their kind, VMs, nodes, weight and state", async () => {
  mockLists({ "placement-rule": [zone, spread, prefer], node: NODES });
  renderPage(<PlacementRulesPage />);
  const table = await screen.findByRole("table", { name: "Placement rules" });
  await within(table).findByText("spread");
  const s = cells(table, "spread");
  expect(s("Rule")).toHaveTextContent("Different nodes (hard)");
  expect(s("VMs")).toHaveTextContent("web1, web2");
  expect(s("Nodes")).toHaveTextContent("—");
  expect(s("Importance")).toHaveTextContent("—");
  expect(s("State")).toHaveTextContent("On");
  const z = cells(table, "zone");
  expect(z("VMs")).toHaveTextContent("app=db");
  expect(z("Nodes")).toHaveTextContent("zone=rack-a");
  expect(z("State")).toHaveTextContent("OnHA may break");
  const p = cells(table, "prefer");
  expect(p("Rule")).toHaveTextContent("On these nodes if possible");
  expect(p("Importance")).toHaveTextContent("20");
  expect(p("State")).toHaveTextContent("Off");
});

it(
  "creates a node rule chosen by node label and sends only what the kind takes",
  async () => {
    mockLists({ "placement-rule": [spread], node: NODES, vm: VMS });
    let body: unknown;
    server.use(
      http.post(apiUrl("/placement-rules"), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json(zone, { status: 201 });
      }),
    );
    renderPage(<PlacementRulesPage />);
    const user = userEvent.setup();
    const sheet = await openCreate(user);
    // 겹치지 않는 이름이 "자동"으로 들어 있다(spread는 이미 있다)
    expect(screen.getByRole("button", { name: "Name: spread-2" })).toBeInTheDocument();
    expect(within(panelOf("Name")).getByText("Auto")).toHaveAttribute("title", "A free name");
    const name = await openPanel(user, "Name");
    await fillIn(user, "Name", "zone", name);
    await user.keyboard("{Enter}");

    // VM끼리 규칙은 VM이 둘 이상이다 — 아직 없는 VM 이름도 적는다
    const vms = await openPanel(user, "VMs");
    await fillIn(user, "A VM not created yet", "db2", vms);
    await user.keyboard("{Enter}");
    expect(within(vms).getByRole("listitem")).toHaveTextContent("db2");
    await user.keyboard("{Escape}");
    await create(user);
    expect(within(panelOf("VMs")).getByText("Name at least two VMs.")).toBeVisible();
    expect(body).toBeUndefined();
    await user.keyboard("{Escape}");

    // 노드 쪽: 레이블로 고르면 노드 규칙이 되고, 레이블에 맞는 노드 수를 보인다
    const nodes = await openPanel(user, "Nodes");
    await choose(user, nodes, "Nodes by label");
    await fillIn(user, "Node label", "zone=rack-a", nodes);
    expect(within(nodes).getByText("1 matches now")).toBeVisible();
    await user.keyboard("{Escape}");
    const kind = await openPanel(user, "Rule");
    expect(
      within(kind)
        .getAllByRole("option")
        .map((o) => o.dataset.label),
    ).toEqual([
      "Only on these nodes (hard)",
      "Never on these nodes (hard)",
      "On these nodes if possible",
      "Away from these nodes if possible",
    ]);
    await choose(user, kind, "Only on these nodes (hard)");
    await waitFor(() => expect(kind).not.toBeInTheDocument());
    // hard 규칙에는 벌점이 없고 HA가 어길 수 있는지를 고른다
    const options = await openPanel(user, "Importance and HA");
    expect(within(options).queryByLabelText("Importance")).not.toBeInTheDocument();
    await user.click(within(options).getByLabelText("HA recovery may break this rule"));
    await user.keyboard("{Escape}");
    expect(
      screen.getAllByText("Only on these nodes (hard): 0 VMs and 1 nodes match now.")[0],
    ).toBeVisible();
    await create(user);
    expect(await screen.findByText("Placement rule zone created.")).toBeInTheDocument();
    expect(body).toEqual({
      name: "zone",
      spec: {
        kind: "node-affinity",
        vms: ["db2"],
        node_tag: "zone=rack-a",
        ha_may_violate: true,
        enabled: true,
      },
    });
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
  },
  SLOW,
);

it(
  "picks VMs from the list, counts them and shows a contradiction the server finds",
  async () => {
    mockLists({ "placement-rule": [spread], node: NODES, vm: VMS });
    let body: unknown;
    server.use(
      http.post(apiUrl("/placement-rules"), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json(
          {
            code: "rule_conflict",
            message: 'placement rule "together" contradicts other rules: spread',
            details: { rules: ["spread"] },
          },
          { status: 422 },
        );
      }),
    );
    renderPage(<PlacementRulesPage />);
    const user = userEvent.setup();
    const sheet = await openCreate(user);
    const name = await openPanel(user, "Name");
    await fillIn(user, "Name", "together", name);
    await user.keyboard("{Enter}");
    const kind = await openPanel(user, "Rule");
    await choose(user, kind, "Same node (hard)");
    const vms = await openPanel(user, "VMs");
    await choose(user, vms, "web1");
    await choose(user, vms, "web2");
    await user.keyboard("{Escape}");
    expect(screen.getByRole("button", { name: "VMs: web1, web2" })).toBeInTheDocument();
    expect(within(sheet).getAllByText("Same node (hard): 2 VMs match now.")[0]).toBeVisible();
    await create(user);
    expect(await within(sheet).findByRole("alert")).toHaveTextContent(
      'The rule contradicts other placement rules: placement rule "together" contradicts other rules: spread',
    );
    expect(body).toEqual({
      name: "together",
      spec: { kind: "affinity", vms: ["web1", "web2"], enabled: true },
    });
  },
  SLOW,
);

it(
  "turns a soft rule back on and changes its weight",
  async () => {
    mockLists({ "placement-rule": [prefer], node: NODES, vm: VMS });
    const sent: { ifMatch: string | null; body: unknown }[] = [];
    server.use(
      http.put(apiUrl(`/placement-rules/${prefer.id}`), async ({ request }) => {
        sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
        return HttpResponse.json(prefer);
      }),
    );
    renderPage(<PlacementRulesPage />);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Edit prefer" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit prefer" });
    // 이름은 고치지 않는다
    expect(screen.queryByRole("button", { name: /^Name:/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Nodes: node-b" })).toBeInTheDocument();
    const options = await openPanel(user, "Importance and HA");
    await fillIn(user, "Importance", "101", options);
    await user.click(within(options).getByLabelText("On (an off rule is ignored)"));
    expect(within(options).getByText("From 1 to 100.")).toBeVisible();
    await user.keyboard("{Escape}");
    // 저장은 첫 문제의 칸으로 간다
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(sent).toEqual([]);
    const again = await screen.findByRole("dialog", { name: "Importance and HA" });
    await waitFor(() => expect(within(again).getByLabelText("Importance")).toHaveFocus());
    await fillIn(user, "Importance", "80", again);
    await user.keyboard("{Escape}");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Placement rule prefer saved.")).toBeInTheDocument();
    expect(sent).toEqual([
      {
        ifMatch: "1",
        body: {
          labels: {},
          spec: {
            kind: "soft-node-affinity",
            vms: ["web1"],
            nodes: ["node-b"],
            weight: 80,
            enabled: true,
          },
        },
      },
    ]);
  },
  SLOW,
);

it(
  "fills from a preset, from the address and from a similar rule",
  async () => {
    mockLists({ "placement-rule": [spread, zone], node: NODES, vm: VMS });
    const user = userEvent.setup();
    renderPage(<PlacementRulesPage />, {
      path: "/placement-rules",
      url: "/placement-rules?create=1&preset=together",
    });
    const sheet = await screen.findByRole("dialog", { name: "Create placement rule" });
    expect(screen.getByRole("button", { name: "Rule: Same node if possible" })).toBeInTheDocument();
    expect(within(panelOf("Importance and HA")).getByText("Auto")).toBeInTheDocument();
    await user.selectOptions(
      within(sheet).getByRole("combobox", { name: "Preset" }),
      "Two on different nodes (hard)",
    );
    expect(
      screen.getByRole("button", { name: "Rule: Different nodes (hard)" }),
    ).toBeInTheDocument();
    await expectNoAxeViolations(sheet);
    // 비워 둔 채 닫으면 묻는다(프리셋을 고름 — 바뀜)
    await user.keyboard("{Escape}");
    await user.click(await screen.findByRole("button", { name: "Discard" }));
    await waitFor(() => expect(sheet).not.toBeInTheDocument());

    await user.click((await rowMenuItem("zone", "Create similar…"))!);
    await screen.findByRole("dialog", { name: "Create placement rule" });
    expect(screen.getByRole("button", { name: "Name: zone-2" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "VMs: app=db" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Nodes: zone=rack-a" })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Rule: Only on these nodes (hard)" }),
    ).toBeInTheDocument();
  },
  SLOW,
);

it("lets only admins change rules", async () => {
  mockLists({ "placement-rule": [spread], node: NODES });
  renderPage(<PlacementRulesPage />, { as: VIEWER });
  const table = await screen.findByRole("table", { name: "Placement rules" });
  await within(table).findByText("spread");
  expect(screen.queryByRole("button", { name: "Create placement rule" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Actions for spread" })).not.toBeInTheDocument();
});

it("explains placement rules with examples and offers to create one when there are none", async () => {
  mockLists({ "placement-rule": [], node: NODES });
  renderPage(<PlacementRulesPage />);
  expect(await screen.findByText("No placement rules.")).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
  expect(screen.getByText(/For example 'the two web VMs on different nodes'/)).toBeVisible();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 머리의 단추(첫째)와 빈 상태 판의 단추(둘째)가 같은 이름이다 — 빈 상태 판의 것을 누른다
  await userEvent.click(screen.getAllByRole("button", { name: "Create placement rule" })[1]!);
  expect(await screen.findByRole("dialog", { name: "Create placement rule" })).toBeVisible();
});
