import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { toast } from "sonner";

import type { Grant } from "@/api/types";
import { InventoryPage } from "@/inventory/InventoryPage";
import { expectNoAxeViolations } from "@/test/axe";
import { PROD, TEAM_A, teamWorld, useFakeInventory } from "@/test/inventory";
import { renderPage } from "@/test/render";

afterEach(() => toast.dismiss());

const OPS = "00000000-0000-0000-0000-0000000000b1";
const ALICE = "00000000-0000-0000-0000-0000000000a1";

function grant(n: number, spec: Grant["spec"]): Grant {
  return {
    id: `019a0f3c-0000-7000-800a-${String(n).padStart(12, "0")}`,
    name: "",
    revision: 1,
    labels: {},
    spec,
    status: {},
  } as unknown as Grant;
}

function world() {
  const w = teamWorld();
  w.users![0]!.groups = [OPS];
  w.grants = [
    grant(1, {
      principal: { type: "group", id: OPS },
      role: { type: "builtin", role: "operator" },
      target: { type: "folder", id: TEAM_A },
      propagate: true,
    }),
    grant(2, {
      principal: { type: "user", id: ALICE },
      role: { type: "builtin", role: "viewer" },
      target: { type: "folder", id: PROD },
      propagate: false,
    }),
  ];
  w.audit = [
    {
      id: "019a0f3c-0000-7000-800d-000000000001",
      time: Date.UTC(2026, 11, 1, 3),
      user: "admin",
      method: "POST",
      action: "POST /grants",
      path: "/grants",
      status: 201,
      ip: "10.0.0.1",
      node: "node-a",
      duration_ms: 3,
      auth: "session",
      detail: "grant add group:team-a-ops operator on /team-a (propagate)",
    } as never,
  ];
  return w;
}

it("splits access into granted here, inherited and global roles, and grants by name", async () => {
  useFakeInventory(world());
  const user = userEvent.setup();
  const { container } = renderPage(<InventoryPage />, {
    path: "/inventory",
    url: `/inventory?folder=${PROD}`,
  });
  // admin은 권한을 줄 수 있으니 권한 탭이 먼저다.
  const here = await screen.findByRole("list", { name: "Granted here" });
  expect(within(here).getByText("alice")).toBeInTheDocument();
  expect(within(here).getByText("This folder only")).toBeInTheDocument();
  const inherited = screen.getByRole("list", { name: "Inherited" });
  expect(within(inherited).getByText("team-a-ops")).toBeInTheDocument();
  expect(within(inherited).getByRole("link", { name: "/team-a" })).toHaveAttribute(
    "href",
    `/inventory?folder=${TEAM_A}&tab=permissions`,
  );
  expect(screen.getByText("Global roles: 1 people")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });

  await user.click(screen.getByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /team-a/prod" });
  // admin에게 추천 역할 만들기를 제안한다.
  await user.click(within(dialog).getByRole("button", { name: "Create suggested roles" }));
  const roles = within(dialog).getByRole("radiogroup", { name: "2 Which role" });
  expect(
    await within(roles).findByRole("radio", { name: /^Workspace operator/ }),
  ).toBeInTheDocument();
  expect(within(roles).getByRole("radio", { name: /^Workspace admin/ })).toBeInTheDocument();
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "al");
  await user.click(await within(dialog).findByRole("option", { name: /alice/ }));
  await user.click(within(roles).getByRole("radio", { name: /^Workspace operator/ }));
  // 미리 보기: 무엇에(하위 포함 수), alice에게 새로 생기는 권한
  expect(
    await within(dialog).findByText(/alice get Workspace operator on 1 VM in/),
  ).toBeInTheDocument();
  // alice는 그룹 team-a-ops(운영자)로 이미 다 가졌다.
  expect(await within(dialog).findByText(/alice already has all of it/)).toBeInTheDocument();
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Grant 1" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("checks what a user can do with the reason for each permission", async () => {
  useFakeInventory(world());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  await user.click(await screen.findByRole("button", { name: /Check access as/ }));
  const dialog = await screen.findByRole("dialog");
  await user.type(within(dialog).getByRole("combobox", { name: "User to check" }), "al");
  await user.click(await within(dialog).findByRole("option", { name: /alice/ }));
  expect(
    await within(dialog).findByRole("heading", { name: "What alice can do in /team-a" }),
  ).toBeInTheDocument();
  const list = await within(dialog).findByRole("list", { name: "Permissions" });
  const power = within(list).getByText("Start and stop VMs").closest("li")!;
  expect(power).toHaveTextContent(/group team-a-ops · Operator · from \/team-a/);
  expect(within(list).getByText("Give access").closest("li")).not.toHaveTextContent("—");
  expect(within(dialog).getByText(/Everything above comes from groups/)).toBeInTheDocument();
  await expectNoAxeViolations(dialog);
});

it("shows the history of a folder to administrators", async () => {
  useFakeInventory(world());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  await user.click(await screen.findByRole("tab", { name: "History" }));
  expect(
    await screen.findByText("grant add group:team-a-ops operator on /team-a (propagate)"),
  ).toBeInTheDocument();
});
