import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SecurityGroupsPage } from "@/security-groups/SecurityGroupsPage";
import { NODE, sdnNetwork, securityGroup, vm } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { FLOW_NODE } from "@/test/flows";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const ssh = securityGroup(
  "ssh",
  [
    { direction: "in", action: "accept", protocol: "tcp", ports: "22" },
    { direction: "in", action: "accept", protocol: "icmp" },
  ],
  "SSH from anywhere",
);
const web = vm("web", "running", {
  spec: {
    ...vm("web", "running").spec,
    nics: [{ network: "lan", model: "virtio", security_groups: ["ssh"] }],
  },
});

it("lists groups with their rule counts and the VMs that use them", async () => {
  mockLists({ "security-group": [ssh, securityGroup("empty")], vm: [web] });
  renderPage(<SecurityGroupsPage />);
  const table = await screen.findByRole("table", { name: "Firewall" });
  const headers = within(table).getAllByRole("columnheader");
  const cell = (row: HTMLElement, name: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === name)];
  const row = (await within(table).findByRole("link", { name: "ssh" })).closest("tr")!;
  expect(within(row).getByRole("link", { name: "ssh" })).toHaveAttribute(
    "href",
    "/security-groups/ssh",
  );
  expect(cell(row, "Rules")).toHaveTextContent("2");
  expect(cell(row, "Description")).toHaveTextContent("SSH from anywhere");
  expect(cell(row, "VMs")).toHaveTextContent("1");
  // VM NIC가 쓰는 그룹은 지울 수 없다 — 까닭은 ⋯ 메뉴 항목에.
  const del = await rowMenuItem("ssh", "Delete");
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription("Remove it from the VM interfaces first.");
  await userEvent.keyboard("{Escape}");
  const empty = within(table).getByRole("link", { name: "empty" }).closest("tr")!;
  expect(cell(empty, "Rules")).toHaveTextContent("0");
  expect(cell(empty, "Description")).toHaveTextContent("—");
  expect(await rowMenuItem("empty", "Delete")).not.toHaveAttribute("aria-disabled");
});

it("judges nothing without the VMs", async () => {
  mockLists({ "security-group": [ssh] });
  server.use(
    http.get(apiUrl("/vms"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<SecurityGroupsPage />);
  await screen.findByRole("link", { name: "ssh" });
  expect(await rowMenuItem("ssh", "Delete")).toHaveAttribute("aria-disabled", "true");
});

it("creates a group with SSH rules from the quick card in one Enter", async () => {
  mockLists({ "security-group": [ssh] });
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/security-groups"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(securityGroup("ssh-2"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { router, container } = renderPage(<SecurityGroupsPage />);
  await user.click(await screen.findByRole("button", { name: "Create a security group" }));
  const card = await screen.findByRole("form", { name: "Create a security group" });
  // 기본 프리셋은 "SSH만", 이름은 그 프리셋에서 겹치지 않게
  const name = within(card).getByLabelText("Name");
  await waitFor(() => expect(name).toHaveFocus());
  expect(name).toHaveValue("ssh-2");
  expect(within(card).getByLabelText("Rules")).toHaveValue("ssh");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(bodies).toHaveLength(1));
  // 같은 요청 꼴 — 빈 규칙 대신 프리셋 규칙
  expect(bodies[0]).toEqual({
    name: "ssh-2",
    spec: { rules: [{ direction: "in", action: "accept", protocol: "tcp", ports: "22" }] },
  });
  expect(router.state.location.pathname).toBe("/");
  await expectNoAxeViolations(container);

  // 웹 프리셋: 이름이 따라 바뀐다
  await user.selectOptions(within(card).getByLabelText("Rules"), "web");
  expect(within(card).getByLabelText("Name")).toHaveValue("web");
  expect(within(card).getByLabelText("Rules")).toHaveAccessibleDescription(/TCP 80 and 443/);
  await user.click(within(card).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1]).toEqual({
    name: "web",
    spec: {
      rules: [
        { direction: "in", action: "accept", protocol: "tcp", ports: "80" },
        { direction: "in", action: "accept", protocol: "tcp", ports: "443" },
      ],
    },
  });
});

it("creates an empty group and opens it to add rules, after checking its fields", async () => {
  mockLists({});
  let body: unknown;
  server.use(
    http.post(apiUrl("/security-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(securityGroup("web"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<SecurityGroupsPage />, {
    path: "/security-groups",
    url: "/security-groups?create=1",
  });
  const card = await screen.findByRole("form", { name: "Create a security group" });
  await user.selectOptions(within(card).getByLabelText("Rules"), "empty");
  await user.clear(within(card).getByLabelText("Name"));
  await user.type(within(card).getByLabelText("Name"), "Web");
  await user.click(within(card).getByRole("button", { name: /^Description \(optional\)/ }));
  await user.type(within(card).getByLabelText("Description (optional)"), "x".repeat(201));
  await user.click(within(card).getByRole("button", { name: "Create" }));
  expect(within(card).getByRole("alert")).toHaveTextContent(/^Use 1–63 lowercase letters/);
  await user.clear(within(card).getByLabelText("Name"));
  await user.type(within(card).getByLabelText("Name"), "web");
  await user.click(within(card).getByRole("button", { name: "Create" }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Use at most 200 characters.");
  expect(body).toBeUndefined();

  await user.clear(within(card).getByLabelText("Description (optional)"));
  await user.click(within(card).getByRole("button", { name: "Create" }));
  // 토스트(카드의 알림 줄도 같은 글일 수 있다)
  expect((await screen.findAllByText("Created security group web.")).length).toBeGreaterThan(0);
  // 설명이 비면 보내지 않는다.
  expect(body).toEqual({ name: "web", spec: { rules: [] } });
  expect(router.state.location.pathname).toBe("/security-groups/web");
});

it("offers database rules only when every node knows remote groups", async () => {
  mockLists({ node: [NODE] });
  const user = userEvent.setup();
  renderPage(<SecurityGroupsPage />);
  await user.click(await screen.findByRole("button", { name: "Create a security group" }));
  const card = await screen.findByRole("form", { name: "Create a security group" });
  expect(
    within(card).getByRole("option", { name: "Database from the same group (5432, 3306)" }),
  ).toBeDisabled();
});

it("opens database rules only to the same group", async () => {
  mockLists({ node: [{ ...NODE, status: { ...NODE.status, features: ["sg-remote-group"] } }] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/security-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(securityGroup("db"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<SecurityGroupsPage />);
  await user.click(await screen.findByRole("button", { name: "Create a security group" }));
  const card = await screen.findByRole("form", { name: "Create a security group" });
  const db = within(card).getByRole("option", {
    name: "Database from the same group (5432, 3306)",
  });
  expect(db).not.toBeDisabled();
  await user.selectOptions(within(card).getByLabelText("Rules"), "db");
  await user.click(within(card).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "db",
    spec: {
      rules: [
        { direction: "in", action: "accept", protocol: "tcp", ports: "5432", remote_group: "db" },
        { direction: "in", action: "accept", protocol: "tcp", ports: "3306", remote_group: "db" },
      ],
    },
  });
});

it("deletes an unused group and shows why a delete failed", async () => {
  const lab = securityGroup("lab");
  mockLists({ "security-group": [lab] });
  server.use(
    http.delete(apiUrl(`/security-groups/${lab.id}`), () =>
      HttpResponse.json(
        { code: "security_group_in_use", message: 'security group "lab" is used by VM "x"' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<SecurityGroupsPage />);
  await screen.findByRole("link", { name: "lab" });
  await userEvent.click((await rowMenuItem("lab", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "A VM interface uses this security group. Remove it from the VM first.",
  );
});

it("hides changes from operators", async () => {
  mockLists({ "security-group": [ssh] });
  renderPage(<SecurityGroupsPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByRole("link", { name: "ssh" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create a security group" })).not.toBeInTheDocument();
  expect(await rowMenuItem("ssh", "Delete")).toBeNull();
});

it("counts the simple and SDN interfaces that use a group", async () => {
  const tenant = sdnNetwork("tenant", [{ cidr: "10.10.0.0/24" }]);
  const both = {
    ...web,
    spec: {
      ...web.spec,
      nics: [
        { network: "lan", model: "virtio" as const, security_groups: ["ssh"] },
        { network: "tenant", model: "virtio" as const, security_groups: ["ssh"] },
      ],
    },
  };
  mockLists({ "security-group": [ssh], vm: [both], network: [tenant] });
  renderPage(<SecurityGroupsPage />, { path: "/security-groups" });
  const table = await screen.findByRole("table", { name: "Firewall" });
  const row = (await within(table).findByRole("link", { name: "ssh" })).closest("tr")!;
  expect(await within(row).findByText("1 simple · 1 SDN")).toBeVisible();
  // SDN 카드와의 차이(OVN ACL)는 화면 도움말 패널로 옮겼다.
  expect(screen.getByRole("button", { name: "Help: About Firewall" })).toBeVisible();
});

it("explains an empty group list with a create button and more help", async () => {
  mockLists({ "security-group": [] });
  renderPage(<SecurityGroupsPage />, { path: "/security-groups" });
  expect(await screen.findByText("No security groups.")).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  const empty = screen
    .getByText("No security groups.")
    .closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(within(empty).queryByRole("button")).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Create a security group" }));
  expect(await screen.findByRole("form", { name: "Create a security group" })).toBeInTheDocument();
});

it("marks audit groups and shows the firewall tabs (plan 89-8)", async () => {
  const audit = { ...securityGroup("trial"), spec: { rules: [], mode: "audit" as const } };
  mockLists({ "security-group": [ssh, audit], node: [FLOW_NODE] });
  renderPage(<SecurityGroupsPage />, { path: "/security-groups" });
  const table = await screen.findByRole("table", { name: "Firewall" });
  const row = (await within(table).findByRole("link", { name: "trial" })).closest("tr")!;
  expect(within(row).getByText("Audit only")).toBeInTheDocument();
  const sshRow = within(table).getByRole("link", { name: "ssh" }).closest("tr")!;
  expect(within(sshRow).queryByText("Audit only")).not.toBeInTheDocument();
  const tabs = await screen.findByRole("navigation", { name: /Firewall/ });
  expect(within(tabs).getByRole("link", { name: "Security groups" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  expect(within(tabs).getByRole("link", { name: "Suggestions" })).toHaveAttribute(
    "href",
    "/flow-suggestions",
  );
});

it("shows no firewall tabs to a viewer without network.flows", async () => {
  mockLists({ "security-group": [ssh], node: [FLOW_NODE] });
  renderPage(<SecurityGroupsPage />, {
    path: "/security-groups",
    as: { ...ADMIN, role: "viewer" },
  });
  await screen.findByRole("table", { name: "Firewall" });
  expect(screen.queryByRole("navigation", { name: /Firewall/ })).not.toBeInTheDocument();
});
