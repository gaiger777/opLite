import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Grant } from "@/api/types";
import { InventoryPage } from "@/inventory/InventoryPage";
import { expectNoAxeViolations } from "@/test/axe";
import { LEGACY, PROD, TEAM_A, teamWorld, useFakeInventory } from "@/test/inventory";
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

// 계획 102-4: 공간의 구성원 탭 — 역할 셋, 물려받은 구성원, 고급 grant 묶음, 구성원 더하기
it("lists members with their roles, inherited ones and advanced grants, and adds members", async () => {
  const w = world();
  w.grants!.push(
    grant(3, {
      principal: { type: "user", id: ALICE },
      role: { type: "builtin", role: "operator" },
      target: { type: "folder", id: PROD },
      propagate: true,
    }),
  );
  useFakeInventory(w);
  const user = userEvent.setup();
  const { container } = renderPage(<InventoryPage />, {
    path: "/inventory",
    url: `/inventory?folder=${PROD}`,
  });
  // admin은 권한을 줄 수 있으니 구성원 탭이 먼저다.
  expect(await screen.findByRole("tab", { name: "Members" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const members = await screen.findByRole("list", { name: "Members" });
  expect(within(members).getByRole("combobox", { name: "Role of alice" })).toHaveValue("operator");
  expect(within(members).getByText(/This workspace and below · reaches 1 VM/)).toBeInTheDocument();
  // 물려받은 구성원: 흐리게, 그 공간으로
  expect(within(members).getByText("team-a-ops")).toBeInTheDocument();
  expect(within(members).getByRole("link", { name: "Inherited from team-a" })).toHaveAttribute(
    "href",
    `/inventory?folder=${TEAM_A}&tab=permissions`,
  );
  // 폴더 자체에만 건 grant는 고급 묶음(읽기만)
  expect(screen.getByText("1 advanced grant")).toBeInTheDocument();
  const advanced = screen.getByRole("list", { name: "Advanced grants", hidden: true });
  expect(within(advanced).getByText(/Viewer · This folder only/)).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });

  await user.click(screen.getByRole("button", { name: "Add members" }));
  const dialog = await screen.findByRole("dialog", { name: "Add members to /team-a/prod" });
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "ops");
  await user.click(await within(dialog).findByRole("option", { name: /team-a-ops/ }));
  expect(within(dialog).getByRole("radio", { name: "User" })).toBeChecked();
  await user.click(within(dialog).getByRole("radio", { name: "Viewer" }));
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Add 1" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(w.grants!.at(-1)!.spec).toEqual({
    principal: { type: "group", id: OPS },
    role: { type: "builtin", role: "viewer" },
    target: { type: "folder", id: PROD },
    propagate: true,
  });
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
  // 아직 공간으로 바뀌지 않은 종류 폴더와 자원 하나의 권한은 grant 대화상자 그대로다.
  const w = world();
  w.users![0]!.groups = [];
  w.grants![1]!.spec.target = { type: "folder", id: LEGACY };
  useFakeInventory(w);
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${LEGACY}` });
  await user.click(await screen.findByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /team-a/legacy" });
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

it("re-reads and warns when changing a member's role only half worked", async () => {
  const w = world();
  w.grants!.push(
    grant(3, {
      principal: { type: "user", id: ALICE },
      role: { type: "builtin", role: "viewer" },
      target: { type: "folder", id: PROD },
      propagate: true,
    }),
  );
  useFakeInventory(w);
  server.use(
    http.delete(apiUrl("/grants/:id"), () =>
      HttpResponse.json({ code: "internal", message: "store unavailable" }, { status: 500 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${PROD}` });
  const members = await screen.findByRole("list", { name: "Members" });
  // 역할을 고르면 바로 저장한다.
  await user.selectOptions(
    within(members).getByRole("combobox", { name: "Role of alice" }),
    "operator",
  );
  expect(
    await within(members).findByText(
      /alice got the new role, but the old one could not be removed/,
    ),
  ).toBeInTheDocument();
  // 새 grant가 더해진 것을 다시 읽어 보인다(둘 다 걸려 있다).
  await waitFor(() =>
    expect(within(members).getAllByRole("combobox", { name: "Role of alice" })).toHaveLength(2),
  );
});

it("says why people cannot be found", async () => {
  useFakeInventory(world());
  server.use(
    http.get(apiUrl("/principals"), () =>
      HttpResponse.json({ code: "forbidden", message: "forbidden" }, { status: 403 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${PROD}` });
  await user.click(await screen.findByRole("button", { name: "Add members" }));
  const dialog = await screen.findByRole("dialog", { name: "Add members to /team-a/prod" });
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
  const members = await screen.findByRole("list", { name: "Members" });
  expect(await within(members).findByText("team-a-ops")).toBeInTheDocument();
  const advanced = screen.getByRole("list", { name: "Advanced grants", hidden: true });
  expect(within(advanced).getByText("alice")).toBeInTheDocument();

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
