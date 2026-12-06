import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SecurityGroupsPage } from "@/security-groups/SecurityGroupsPage";
import { sdnNetwork, securityGroup, vm } from "@/test/fixtures";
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

it("creates a group and opens it to add rules", async () => {
  mockLists({});
  let body: unknown;
  server.use(
    http.post(apiUrl("/security-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(securityGroup("web"), { status: 201 });
    }),
  );
  const { router } = renderPage(<SecurityGroupsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a security group" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a security group" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "Web");
  await userEvent.type(within(dialog).getByLabelText("Description (optional)"), "x".repeat(201));
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByText(/^Use 1–63 lowercase letters/)).toBeVisible();
  expect(within(dialog).getByText("Use at most 200 characters.")).toBeVisible();
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "web");
  await userEvent.clear(within(dialog).getByLabelText("Description (optional)"));
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Created security group web.")).toBeInTheDocument();
  // 설명이 비면 보내지 않는다.
  expect(body).toEqual({ name: "web", spec: { rules: [] } });
  expect(router.state.location.pathname).toBe("/security-groups/web");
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
  renderPage(<SecurityGroupsPage />);
  const table = await screen.findByRole("table", { name: "Firewall" });
  const row = (await within(table).findByRole("link", { name: "ssh" })).closest("tr")!;
  expect(await within(row).findByText("1 simple · 1 SDN")).toBeVisible();
  // SDN 카드와의 차이(OVN ACL)는 화면 도움말 패널로 옮겼다.
  expect(screen.getByRole("button", { name: "Help: About Firewall" })).toBeVisible();
});

it("explains an empty group list with a create button and more help", async () => {
  mockLists({ "security-group": [] });
  renderPage(<SecurityGroupsPage />);
  expect(await screen.findByText("No security groups (firewall rule bundles).")).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Learn more" })).toBeInTheDocument();
  // 머리의 단추와 빈 상태 판의 단추 — 둘 다 같은 대화상자를 연다
  const create = screen.getAllByRole("button", { name: "Create a security group" });
  expect(create).toHaveLength(2);
  await userEvent.click(create[1]!);
  expect(
    await screen.findByRole("dialog", { name: "Create a security group" }),
  ).toBeInTheDocument();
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
