import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { Permissions } from "@/auth/permissions";
import { grantable } from "@/permissions/grants";
import { PermissionsPanel, routingGrants, useObjectNames } from "@/permissions/PermissionsPanel";
import { PRIVILEGES } from "@/auth/permissions";
import i18n from "@/i18n";
import { GroupsPage } from "@/permissions/GroupsPage";
import { RolesPage } from "@/permissions/RolesPage";
import { floatingIpView, folder, folderId, routerView } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const BOB = { user: "00000000-0000-0000-0000-0000000000b0", name: "bob", role: "none" as const };
const A = folderId("teamA");
const GROUP = "00000000-0000-0000-0000-0000000000c1";
const ROLES = {
  revision: 1,
  items: [
    { name: "admin", builtin: true, privileges: ["cluster.admin"], description: "", revision: 0 },
    { name: "operator", builtin: true, privileges: ["vm.power"], description: "", revision: 0 },
    {
      id: "00000000-0000-0000-0000-0000000000d1",
      name: "vm-user",
      builtin: false,
      privileges: ["vm.power", "vm.console"],
      description: "power and console",
      revision: 5,
    },
  ],
};

it("lets a folder delegator find people by name and grant a role (계획 83)", async () => {
  mockLists({ folder: [folder("teamA")] });
  const grants: unknown[] = [];
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { [A]: ["system.read", "permission.modify", "vm.power", "vm.console"] },
        contents: { [A]: ["system.read", "vm.power", "permission.modify"] },
        objects: [],
      }),
    ),
    http.get(apiUrl("/permissions/effective"), () =>
      HttpResponse.json({
        user: BOB.user,
        name: "bob",
        role: "none",
        object: `folder/${A}`,
        privileges: ["system.read", "permission.modify"],
        grants: [],
      }),
    ),
    http.get(apiUrl("/permissions/who"), () =>
      HttpResponse.json({
        object: `folder/${A}`,
        users: [{ id: ADMIN.user, name: "admin", role: "admin" }],
        grants: [
          {
            id: "00000000-0000-0000-0000-0000000000e1",
            name: "g1",
            revision: 1,
            spec: {
              principal: { type: "group", id: GROUP },
              role: { type: "builtin", role: "operator" },
              target: { type: "folder", id: A },
            },
            status: {},
          },
        ],
      }),
    ),
    http.get(apiUrl("/access-roles"), () => HttpResponse.json(ROLES)),
    http.get(apiUrl("/principals"), ({ request }) =>
      HttpResponse.json({
        items:
          new URL(request.url).searchParams.get("q") === "te"
            ? [{ type: "group", id: GROUP, name: "team-a-ops", members: 4 }]
            : [],
      }),
    ),
    http.post(apiUrl("/grants"), async ({ request }) => {
      const body = await request.json();
      if (new URL(request.url).searchParams.get("dry_run")) {
        return HttpResponse.json(body);
      }
      grants.push(body);
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PermissionsPanel target={{ type: "folder", id: A }} label="/teamA" />, { as: BOB });
  // 여기서 준 권한 카드: 그룹 이름을 읽을 수 없어 id 끝, 이 폴더의 permission.modify가 있어 ⋯(역할 바꾸기·빼기)가 있다.
  const here = await screen.findByRole("list", { name: "Granted here" });
  expect(within(here).getByText(GROUP.slice(-8))).toBeInTheDocument();
  expect(
    within(here).getByRole("button", { name: `Actions for ${GROUP.slice(-8)}` }),
  ).toBeInTheDocument();
  // 위임자는 전역 역할 사용자를 보지 못한다.
  expect(screen.getByText(/Only administrators see who they are/)).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /teamA" });
  // UUID를 넣지 않고 이름으로 찾는다(설계 P4).
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "te");
  await user.click(await within(dialog).findByRole("option", { name: /team-a-ops/ }));
  expect(within(dialog).getByRole("list", { name: "Chosen" })).toHaveTextContent("team-a-ops");
  // 줄 수 있는 역할만 고를 수 있다: 아래로 내려가면 폴더 안에 vm.console이 없어 vm-user는 흐림, admin은 늘 흐림.
  const roles = within(dialog).getByRole("radiogroup", { name: "2 Which role" });
  expect(within(roles).getByRole("radio", { name: /^Operator/ })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  expect(within(roles).getByRole("radio", { name: /^vm-user/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(within(roles).getByRole("radio", { name: /^Administrator/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.click(within(dialog).getByRole("radio", { name: /The \/teamA folder only/ }));
  await user.click(within(roles).getByRole("radio", { name: /^vm-user/ }));
  expect(within(roles).getByRole("radio", { name: /^vm-user/ })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  expect(
    await within(dialog).findByText(/team-a-ops \(4 members\) get vm-user on \/teamA/),
  ).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Grant 1" }));
  await waitFor(() =>
    expect(grants).toEqual([
      {
        principal: { type: "group", id: GROUP },
        role: { type: "custom", id: "00000000-0000-0000-0000-0000000000d1" },
        target: { type: "folder", id: A },
        propagate: false,
      },
    ]),
  );
});

it("creates a custom role from the privilege checklist", async () => {
  const posts: { name: string; privileges: string[]; description: string }[] = [];
  server.use(
    http.get(apiUrl("/access-roles"), () =>
      HttpResponse.json({
        ...ROLES,
        items: [
          ...ROLES.items,
          ...posts.map((p) => ({
            ...p,
            id: "00000000-0000-0000-0000-0000000000d2",
            builtin: false,
            revision: 1,
          })),
        ],
      }),
    ),
    http.post(apiUrl("/access-roles"), async ({ request }) => {
      posts.push((await request.json()) as (typeof posts)[number]);
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<RolesPage />, { as: ADMIN });
  // 역할을 고르면 그 권한이 묶음별 체크 트리로 보인다(계획 77-6). 처음엔 모든 역할이다.
  await user.click(await screen.findByRole("button", { name: /^vm-user/ }));
  expect(screen.getByRole("button", { name: /^vm-user/ })).toHaveAttribute("aria-pressed", "true");
  const detail = screen.getByRole("region", { name: "vm-user" });
  expect(within(detail).getByRole("list", { name: "Virtual machines" })).toHaveTextContent(
    "Start and stop VMs vm.power(granted)Start, stop and restart VMs.",
  );
  expect(within(detail).getByRole("list", { name: "Virtual machines" })).toHaveTextContent(
    "vm.snapshot(not granted)",
  );
  expect(within(detail).getByRole("button", { name: "Edit vm-user" })).toBeInTheDocument();
  await expectNoAxeViolations(container);
  // 내장 역할은 고칠 수 없다.
  await user.click(screen.getByRole("button", { name: /^Operator/ }));
  expect(screen.queryByRole("button", { name: /^Edit / })).not.toBeInTheDocument();
  // 내장 역할은 할 수 있는 일과 할 수 없는 일을 설명한다.
  const operator = screen.getByRole("region", { name: /^Operator/ });
  expect(operator).toHaveTextContent(/Create, change and delete VMs/);
  expect(operator).toHaveTextContent(/Cannot change storage pools/);
  await user.click(screen.getByRole("button", { name: "Create a role" }));
  // 작성기 서랍: 이름·"역할에서 복사"·권한 영역 패널
  const sheet = await screen.findByRole("dialog", { name: "Create a role" });
  let pick = await openPanel(user, "Name");
  await fillIn(user, "Name", "operator", pick);
  await user.keyboard("{Enter}");
  await create(user);
  expect(within(sheet).getAllByText(/not admin, operator, viewer or none/).length).toBeGreaterThan(
    0,
  );
  expect(within(sheet).getAllByText("Choose at least one privilege.").length).toBeGreaterThan(0);
  // 만들기는 첫 문제(이름)의 창을 열어 둔다
  pick = await screen.findByRole("dialog", { name: /^Name/ });
  await fillIn(user, "Name", "snapper", pick);
  await user.keyboard("{Enter}");
  // 내장 역할에서 복사(프리셋) — 조회자에서 시작해 VM 권한을 더함
  pick = await openPanel(user, "Copy from a role");
  await choose(user, pick, "Operator");
  expect(
    within(sheet).getByRole("button", { name: /^Copy from a role: From Operator/ }),
  ).toBeInTheDocument();
  pick = await openPanel(user, "Virtual machines");
  await user.click(within(pick).getByRole("option", { name: "vm.power" }));
  await user.click(within(pick).getByRole("option", { name: "vm.snapshot" }));
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "System");
  await user.click(within(pick).getByRole("option", { name: "system.read" }));
  await user.keyboard("{Escape}");
  await expectNoAxeViolations(container);
  await create(user);
  await waitFor(() =>
    expect(posts).toEqual([
      { name: "snapper", privileges: ["system.read", "vm.snapshot"], description: "" },
    ]),
  );
  // 새로 만든 역할을 골라 보인다.
  expect(await screen.findByRole("region", { name: "snapper" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^snapper/ })).toHaveAttribute("aria-pressed", "true");
});

it("keeps privileges this web build does not know when saving a role", async () => {
  // 새 서버가 더한 권한은 고를 칸이 없다. 그대로 보내야 PUT이 지우지 않는다(리뷰 2).
  const puts: unknown[] = [];
  const role = { ...ROLES.items[2], privileges: ["vm.power", "vm.console", "net.future"] };
  server.use(
    http.get(apiUrl("/access-roles"), () =>
      HttpResponse.json({ ...ROLES, items: [...ROLES.items.slice(0, 2), role] }),
    ),
    http.put(apiUrl("/access-roles/:key"), async ({ request }) => {
      puts.push(await request.json());
      return HttpResponse.json({});
    }),
  );
  const user = userEvent.setup();
  renderPage(<RolesPage />, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: /^vm-user/ }));
  await user.click(screen.getByRole("button", { name: "Edit vm-user" }));
  // 고치기도 같은 작성기(저장)
  const sheet = await screen.findByRole("dialog", { name: "Edit role vm-user" });
  expect(within(sheet).getAllByText(/Kept: net\.future/).length).toBeGreaterThan(0);
  expect(within(sheet).queryByRole("button", { name: /^Copy from a role/ })).toBeNull();
  const pick = await openPanel(user, "Virtual machines");
  await user.click(within(pick).getByRole("option", { name: "vm.console" }));
  await user.keyboard("{Escape}");
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(puts).toEqual([
      { privileges: ["vm.power", "net.future"], description: "power and console" },
    ]),
  );
});

it("shows a mapping to a deleted realm and checks the directory group length", async () => {
  // 지운 영역은 선택 칸에 보이지 않아 저장이 죽은 연결을 다시 보냈다(리뷰 2).
  const puts: unknown[] = [];
  server.use(
    http.get(apiUrl("/users"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/realms"), () =>
      HttpResponse.json({ revision: 1, items: [{ name: "corp", backend: { kind: "ldap" } }] }),
    ),
    http.get(apiUrl("/groups"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: GROUP,
            name: "ops",
            revision: 2,
            spec: { members: [], external: [{ realm: "old", group: "cn=ops" }] },
            status: {},
          },
        ],
      }),
    ),
    http.put(apiUrl("/groups/:key"), async ({ request }) => {
      puts.push(await request.json());
      return HttpResponse.json({});
    }),
  );
  const user = userEvent.setup();
  renderPage(<GroupsPage />, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: "Edit ops" }));
  const dialog = screen.getByRole("dialog", { name: "Edit group ops" });
  const realm = within(dialog).getByLabelText("Realm");
  await waitFor(() => expect(realm).toHaveDisplayValue("old (deleted)"));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByText(/names a realm that was deleted/)).toBeInTheDocument();
  await user.selectOptions(realm, "corp");
  const name = within(dialog).getByLabelText("Directory group");
  await user.clear(name);
  await user.click(name);
  await user.paste("x".repeat(1025));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByText(/at most 1024 characters/)).toBeInTheDocument();
  expect(puts).toEqual([]);
});

describe("grantable", () => {
  const perms = new Permissions({
    all: false,
    root: ["system.read"],
    root_contents: ["system.read"],
    folders: { [A]: ["system.read", "permission.modify", "vm.power"] },
    contents: { [A]: ["system.read", "permission.modify"] },
    objects: [{ kind: "vm", id: "v1", privileges: ["vm.console", "permission.modify"] }],
  });
  it("needs the role's privileges and permission.modify where the grant reaches", () => {
    const folderA = { type: "folder", id: A } as const;
    expect(grantable(perms, ["vm.power"], folderA, false)).toBe(true);
    // 아래로 내려가면 폴더 안에 vm.power가 없다.
    expect(grantable(perms, ["vm.power"], folderA, true)).toBe(false);
    expect(grantable(perms, ["system.read"], folderA, true)).toBe(true);
    const v1 = { type: "object", kind: "vm", id: "v1", folder: A } as const;
    expect(grantable(perms, ["vm.console", "system.read"], v1, true)).toBe(true);
    expect(grantable(perms, ["vm.power"], v1, true)).toBe(false);
    // 루트 grant는 cluster.admin이 있어야 한다.
    expect(grantable(perms, ["system.read"], { type: "root" }, false)).toBe(false);
    expect(
      grantable(Permissions.fromRole("admin"), ["cluster.admin"], { type: "root" }, true),
    ).toBe(true);
  });
});

it("shows the server's reason when a grant is refused and confirms removing your own access", async () => {
  mockLists({ folder: [folder("teamA")] });
  const MINE = {
    id: "00000000-0000-0000-0000-0000000000e2",
    name: "g2",
    revision: 1,
    spec: {
      principal: { type: "user", id: BOB.user },
      role: { type: "builtin", role: "operator" },
      target: { type: "folder", id: A },
    },
    status: {},
  };
  const deleted: string[] = [];
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { [A]: ["system.read", "permission.modify", "vm.power"] },
        contents: { [A]: ["system.read", "permission.modify", "vm.power"] },
        objects: [],
      }),
    ),
    http.get(apiUrl("/permissions/effective"), () =>
      HttpResponse.json({
        user: BOB.user,
        name: "bob",
        role: "none",
        object: `folder/${A}`,
        privileges: ["system.read", "permission.modify", "vm.power"],
        grants: [MINE],
      }),
    ),
    http.get(apiUrl("/permissions/who"), () =>
      // 관리자가 아니면 전역 역할 사용자는 비어 온다(리뷰 1).
      HttpResponse.json({
        object: `folder/${A}`,
        users: [],
        grants: [
          MINE,
          {
            ...MINE,
            id: "00000000-0000-0000-0000-0000000000e3",
            spec: {
              ...MINE.spec,
              principal: { type: "group", id: GROUP },
              role: { type: "builtin", role: "admin" },
            },
          },
        ],
      }),
    ),
    http.get(apiUrl("/access-roles"), () => HttpResponse.json(ROLES)),
    http.get(apiUrl("/principals"), () =>
      HttpResponse.json({ items: [{ type: "group", id: GROUP, name: "ops", members: 2 }] }),
    ),
    http.post(apiUrl("/grants"), () =>
      HttpResponse.json(
        { code: "forbidden", message: "cannot grant privileges you do not hold: vm.migrate" },
        { status: 403 },
      ),
    ),
    http.delete(apiUrl("/grants/:id"), ({ params }) => {
      deleted.push(String(params.id));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PermissionsPanel target={{ type: "folder", id: A }} label="/teamA" />, { as: BOB });
  await screen.findByRole("list", { name: "Granted here" });
  expect(screen.getByText(/Only administrators see who they are/)).toBeInTheDocument();

  // 서버 dry_run이 미리 거절하면 까닭을 보이고 주지 못한다.
  await user.click(screen.getByRole("button", { name: "Grant access" }));
  const dialog = await screen.findByRole("dialog", { name: "Grant access on /teamA" });
  await user.type(within(dialog).getByRole("combobox", { name: "Find users and groups" }), "op");
  await user.click(await within(dialog).findByRole("option", { name: /ops/ }));
  expect(
    await within(dialog).findByText(
      "Cannot give it to ops: cannot grant privileges you do not hold: vm.migrate",
    ),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("button", { name: "Grant 1" })).toBeDisabled();
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

  // 줄 수 없는 역할(admin)의 grant는 서버가 빼기도 막으니 빼기 단추가 없다(리뷰 2).
  expect(
    screen.queryByRole("button", { name: `Actions for ${GROUP.slice(-8)}` }),
  ).not.toBeInTheDocument();
  // 나에게 건 grant를 빼면 대상(폴더) 이름을 넣어야 한다. 주체 id 끝이 아니다(리뷰 2).
  const name = BOB.user.slice(-8);
  await user.click(screen.getByRole("button", { name: `Actions for ${name}` }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm).toHaveTextContent(/This grant gives you access/);
  const remove = within(confirm).getByRole("button", { name: "Remove" });
  expect(remove).toBeDisabled();
  await user.type(within(confirm).getByRole("textbox"), name);
  expect(remove).toBeDisabled();
  await user.clear(within(confirm).getByRole("textbox"));
  await user.type(within(confirm).getByRole("textbox"), "teamA");
  await user.click(remove);
  await waitFor(() => expect(deleted).toEqual([MINE.id]));
});

// 계획 102-4: 공간에 든 자원의 권한 탭은 공간으로 보내고, 그 자원에 직접 건 grant만 보인다.
it("sends a resource in a workspace to the workspace for its members", async () => {
  const W = folderId("team-w");
  const VM = "00000000-0000-0000-0000-0000000000f1";
  mockLists({ folder: [folder("team-w", "workspace")] });
  const grant = (n: number, target: unknown) => ({
    id: `00000000-0000-0000-0000-0000000000e${n}`,
    name: `g${n}`,
    revision: 1,
    spec: {
      principal: { type: "group", id: GROUP },
      role: { type: "builtin", role: "operator" },
      target,
    },
    status: {},
  });
  server.use(
    http.get(apiUrl("/permissions/who"), () =>
      HttpResponse.json({
        object: `vm/${VM}`,
        users: [],
        principals: [{ type: "group", id: GROUP, name: "team-a-ops" }],
        grants: [
          grant(1, { type: "folder", id: W }),
          grant(2, { type: "object", kind: "vm", id: VM }),
        ],
      }),
    ),
    http.get(apiUrl("/access-roles"), () => HttpResponse.json(ROLES)),
  );
  renderPage(
    <PermissionsPanel target={{ type: "object", kind: "vm", id: VM, folder: W }} label="web" />,
  );
  expect(
    await screen.findByText(
      /This resource is in the workspace \/team-w — manage its members there/,
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open the workspace" })).toHaveAttribute(
    "href",
    `/inventory?folder=${W}&tab=permissions`,
  );
  const here = await screen.findByRole("list", { name: "Granted here" });
  expect(within(here).getByText("team-a-ops")).toBeInTheDocument();
  expect(screen.queryByRole("list", { name: "Inherited" })).not.toBeInTheDocument();
});

it("names router and floating IP grants by their names", async () => {
  // 리뷰 1 웹 M5: 라우터·유동 IP grant가 `router/1a2b3c4d`처럼 id 끝으로 보이지 않는다.
  const r1 = routerView("r1");
  const fip = floatingIpView("203.0.113.120", "ext");
  server.use(
    http.get(apiUrl("/routers"), () => HttpResponse.json({ revision: 1, items: [r1] })),
    http.get(apiUrl("/floating-ips"), () => HttpResponse.json({ revision: 1, items: [fip] })),
  );
  mockLists({});
  function Names() {
    const name = useObjectNames({ routers: true, fips: true });
    return (
      <p>
        {name("router", r1.id) ?? "?"} {name("floating-ip", fip.id) ?? "?"}
      </p>
    );
  }
  renderPage(<Names />);
  expect(await screen.findByText("r1 203-0-113-120")).toBeInTheDocument();
});

it("reads routers and floating IPs only for panels that name them", async () => {
  // 리뷰 2 웹 m6: VM·풀 권한 패널마다 라우터 목록(서버의 World 읽기)을 30초마다 읽지 않는다.
  const asked: string[] = [];
  server.use(
    http.get(apiUrl("/routers"), () => {
      asked.push("routers");
      return HttpResponse.json({ revision: 1, items: [] });
    }),
    http.get(apiUrl("/floating-ips"), () => {
      asked.push("floating-ips");
      return HttpResponse.json({ revision: 1, items: [] });
    }),
  );
  mockLists({});
  function Names() {
    const name = useObjectNames();
    return <p>{name("vm", "x") ?? "none"}</p>;
  }
  renderPage(<Names />);
  expect(await screen.findByText("none")).toBeInTheDocument();
  await new Promise((r) => setTimeout(r, 50));
  expect(asked).toEqual([]);
  const grant = (kind: string) =>
    ({ spec: { target: { type: "object", kind, id: "x" } } }) as never;
  expect(routingGrants([grant("vm")])).toEqual({ routers: false, fips: false });
  expect(routingGrants([grant("router"), grant("floating-ip")])).toEqual({
    routers: true,
    fips: true,
  });
  expect(routingGrants(undefined)).toEqual({ routers: false, fips: false });
});

it("explains an empty group list and offers to create a group", async () => {
  server.use(
    http.get(apiUrl("/users"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/realms"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/groups"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  renderPage(<GroupsPage />, { as: ADMIN });
  const empty = (await screen.findByText("No groups.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(empty).toHaveTextContent("give permissions once to the group");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(within(empty).queryByRole("button", { name: "Create a group" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Create a group" }));
  expect(await screen.findByRole("form", { name: "New group" })).toBeInTheDocument();
});

it("creates a group from the quick card with members found by search, or hands it to the dialog", async () => {
  const people = ["ann", "bob", "cho", "dan", "eve", "fay", "gil", "kim"].map((name, i) => ({
    id: `00000000-0000-0000-0000-00000000010${i}`,
    name,
    role: "viewer",
    revision: 1,
  }));
  const posts: unknown[] = [];
  server.use(
    http.get(apiUrl("/users"), () => HttpResponse.json({ revision: 1, items: people })),
    http.get(apiUrl("/realms"), () =>
      HttpResponse.json({ revision: 1, items: [{ name: "corp", backend: { kind: "ldap" } }] }),
    ),
    http.get(apiUrl("/groups"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.post(apiUrl("/groups"), async ({ request }) => {
      posts.push(await request.json());
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  // 사용자 만들기의 "그룹에 넣기"가 넘긴 초안: 구성원 kim
  sessionStorage.setItem(
    "composer:draft:d1",
    JSON.stringify({ kind: "group", at: Date.now(), values: { members: [people[7]!.id] } }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<GroupsPage />, {
    as: ADMIN,
    path: "/settings/groups",
    url: "/settings/groups?create=1&draft=d1",
  });
  const card = await screen.findByRole("form", { name: "New group" });
  const members = within(card).getByRole("list", { name: "Chosen: 1" });
  await waitFor(() => expect(members).toHaveTextContent("kim"));
  await user.type(within(card).getByRole("searchbox"), "bo");
  await user.click(within(card).getByRole("option", { name: "bob" }));
  await user.type(within(card).getByLabelText("Name"), "ops{Enter}");
  await waitFor(() =>
    expect(posts).toEqual([
      {
        name: "ops",
        spec: { members: [people[7]!.id, people[1]!.id], external: [], description: "" },
      },
    ]),
  );
  // 하나 더는 빈 값에서(초안은 한 번만)
  expect(within(card).getByLabelText("Name")).toHaveValue("");
  expect(within(card).queryByRole("list", { name: /^Chosen/ })).toBeNull();
  await expectNoAxeViolations(container);
  // 자세히…: 같은 값을 들고 대화상자로(디렉터리 그룹 연결)
  await user.type(within(card).getByLabelText("Name"), "devs");
  await user.click(within(card).getByRole("option", { name: "ann" }));
  await user.click(within(card).getByRole("button", { name: "More options…" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a group" });
  expect(within(dialog).getByLabelText("Name")).toHaveValue("devs");
  expect(within(dialog).getByRole("checkbox", { name: "ann" })).toBeChecked();
  await user.click(within(dialog).getByRole("button", { name: "Link a directory group" }));
  await user.selectOptions(within(dialog).getByLabelText("Realm"), "corp");
  await user.type(within(dialog).getByLabelText("Directory group"), "cn=devs");
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(posts).toHaveLength(2));
  expect(posts[1]).toEqual({
    name: "devs",
    spec: {
      members: [people[0]!.id],
      external: [{ realm: "corp", group: "cn=devs" }],
      description: "",
    },
  });
});

it("keeps a group's labels when it is edited", async () => {
  const group = {
    id: "00000000-0000-0000-0000-000000000201",
    name: "ops",
    revision: 4,
    labels: { team: "infra" },
    spec: { members: [], external: [], description: "" },
  };
  const puts: unknown[] = [];
  server.use(
    http.get(apiUrl("/users"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/realms"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/groups"), () => HttpResponse.json({ revision: 4, items: [group] })),
    http.put(apiUrl("/groups/:key"), async ({ request }) => {
      puts.push(await request.json());
      return HttpResponse.json(group);
    }),
  );
  const user = userEvent.setup();
  renderPage(<GroupsPage />, { as: ADMIN, path: "/settings/groups", url: "/settings/groups" });
  await user.click(await screen.findByRole("button", { name: /Edit/ }));
  const dialog = await screen.findByRole("dialog");
  await user.type(within(dialog).getByLabelText("Description"), "on call");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(puts).toEqual([
      { labels: { team: "infra" }, spec: { members: [], external: [], description: "on call" } },
    ]),
  );
});

it("describes every built-in role and privilege in both languages", () => {
  const roles = ["admin", "operator", "viewer", "auditor"].flatMap((r) =>
    ["short", "can", "cannot", "who"].map((k) => `roleInfo.builtin.${r}.${k}`),
  );
  const privileges = PRIVILEGES.flatMap((p) => [
    `roleInfo.group.${p.split(".")[0]}`,
    `roleInfo.privilege.${p}.name`,
    `roleInfo.privilege.${p}.detail`,
  ]);
  for (const lng of ["en", "ko"]) {
    const missing = [...roles, ...privileges].filter(
      (k) => !i18n.exists(k, { lng, fallbackLng: [] }),
    );
    expect(missing).toEqual([]);
  }
});
