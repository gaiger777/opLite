import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Grant } from "@/api/types";
import { InventoryPage } from "@/inventory/InventoryPage";
import { expectNoAxeViolations } from "@/test/axe";
import { PROD, TEAM_A, teamWorld, useFakeInventory } from "@/test/inventory";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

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

it("previews new access in plain words and moves between role cards with the arrow keys", async () => {
  const w = world();
  w.users![0]!.groups = [];
  useFakeInventory(w);
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${PROD}` });
  await user.click(await screen.findByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /team-a/prod" });
  const roles = within(dialog).getByRole("radiogroup", { name: "2 Which role" });
  // radio 무리처럼 Tab 자리는 하나(고른 카드)
  const operator = await within(roles).findByRole("radio", { name: /^Operator/ });
  expect(operator).toHaveAttribute("aria-checked", "true");
  expect(
    within(roles)
      .getAllByRole("radio")
      .filter((r) => r.tabIndex === 0),
  ).toEqual([operator]);
  operator.focus();
  await user.keyboard("{ArrowDown}");
  const next = document.activeElement as HTMLElement;
  expect(next).not.toBe(operator);
  expect(next).toHaveAttribute("role", "radio");
  expect(next).toHaveAttribute("aria-checked", "true");
  expect(next.tabIndex).toBe(0);
  expect(operator.tabIndex).toBe(-1);
  await user.keyboard("{ArrowUp}");
  expect(document.activeElement).toBe(operator);
  expect(operator).toHaveAttribute("aria-checked", "true");

  // 새로 생기는 권한은 사람 말로(권한 이름 `vm.power`가 아니라)
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "al");
  await user.click(await within(dialog).findByRole("option", { name: /alice/ }));
  const fresh = await within(dialog).findByText(/^New for alice:/);
  expect(fresh).toHaveTextContent(/Start and stop VMs, Console/);
  expect(fresh).toHaveTextContent(/\(already has View and 2 more\)/);
  expect(fresh).not.toHaveTextContent("cluster.read");
  expect(fresh).not.toHaveTextContent("vm.power");
});

it("re-reads and warns when changing a role only half worked", async () => {
  useFakeInventory(world());
  server.use(
    http.delete(apiUrl("/grants/:id"), () =>
      HttpResponse.json({ code: "internal", message: "store unavailable" }, { status: 500 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${PROD}` });
  const here = await screen.findByRole("list", { name: "Granted here" });
  expect(within(here).getAllByText("alice")).toHaveLength(1);
  await user.click(within(here).getByRole("button", { name: "Actions for alice" }));
  await user.click(await screen.findByRole("menuitem", { name: "Change role" }));
  const dialog = await screen.findByRole("dialog", { name: "Change the role of alice" });
  await user.selectOptions(within(dialog).getByLabelText("Role"), "builtin:operator");
  await user.click(within(dialog).getByRole("button", { name: "Change role" }));
  expect(
    await screen.findByText(/alice got the new role, but the old one could not be removed/),
  ).toBeInTheDocument();
  // 새 grant가 더해진 것을 다시 읽어 보인다(둘 다 걸려 있다).
  await waitFor(() =>
    expect(
      // 대화상자는 까닭을 보이며 열려 있다(뒤의 목록은 그동안 가려져 있다).
      within(screen.getByRole("list", { name: "Granted here", hidden: true })).getAllByText(
        "alice",
      ),
    ).toHaveLength(2),
  );
});

it("says why the suggested roles could not be made and why people cannot be found", async () => {
  useFakeInventory(world());
  server.use(
    http.post(apiUrl("/access-roles"), () =>
      HttpResponse.json({ code: "forbidden", message: "forbidden" }, { status: 403 }),
    ),
    http.get(apiUrl("/principals"), () =>
      HttpResponse.json({ code: "forbidden", message: "forbidden" }, { status: 403 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${PROD}` });
  await user.click(await screen.findByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /team-a/prod" });
  await user.click(within(dialog).getByRole("button", { name: "Create suggested roles" }));
  expect(
    await screen.findByText(
      "Could not create the suggested roles: only cluster administrators can create roles",
    ),
  ).toBeInTheDocument();
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "al");
  expect(
    await within(dialog).findByText("You can look people up only where you can give access."),
  ).toBeInTheDocument();
  expect(within(dialog).queryByText("No one matches.")).not.toBeInTheDocument();
});

it("counts the grants given on a folder in its summary line", async () => {
  useFakeInventory(world());
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  expect(await screen.findByText("grant here")).toBeInTheDocument();
  expect(screen.getByText("grant here")).toHaveTextContent(/^1 grant here$/);
});

it("names the people on grants for a delegate who cannot read the user list", async () => {
  // bob은 team-a에서 권한을 줄 수 있지만 사용자·그룹 목록(루트 cluster.admin)은 읽지 못한다.
  const delegated = ["system.read", "permission.modify", "vm.power"];
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { [TEAM_A]: delegated, [PROD]: delegated },
        contents: { [TEAM_A]: delegated, [PROD]: delegated },
        objects: [],
      }),
    ),
  );
  useFakeInventory(world());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, {
    path: "/inventory",
    url: `/inventory?folder=${PROD}`,
    as: { user: "00000000-0000-0000-0000-0000000000c1", name: "bob", role: "none" },
  });
  // 서버가 grant와 함께 준 주체 이름(id 끝 여덟 글자가 아니라)
  const here = await screen.findByRole("list", { name: "Granted here" });
  expect(await within(here).findByText("alice")).toBeInTheDocument();
  const inherited = screen.getByRole("list", { name: "Inherited" });
  expect(within(inherited).getByText("team-a-ops")).toBeInTheDocument();

  // 사용자로 확인의 근거도 그룹 이름으로
  await user.click(screen.getByRole("button", { name: /Check access as/ }));
  const dialog = await screen.findByRole("dialog");
  await user.type(within(dialog).getByRole("combobox", { name: "User to check" }), "al");
  await user.click(await within(dialog).findByRole("option", { name: /alice/ }));
  const list = await within(dialog).findByRole("list", { name: "Permissions" });
  expect(within(list).getByText("Start and stop VMs").closest("li")).toHaveTextContent(
    /group team-a-ops · Operator/,
  );
});
