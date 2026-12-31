import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { RolesPage } from "@/permissions/RolesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, folderId } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const A = folderId("teamA");
const GROUP = "00000000-0000-0000-0000-0000000000c1";
const BOB = "00000000-0000-0000-0000-0000000000b0";
const VM_USER = "00000000-0000-0000-0000-0000000000d1";
const grant = (id: string, spec: object) => ({ id, name: id, revision: 1, spec, status: {} });

/** 사용자 셋(관리자 · 운영자 bob · 전역 역할이 없는 carol), 그룹 하나, 폴더 grant 둘 */
function mock() {
  const calls: { roles: unknown[]; removed: string[] } = { roles: [], removed: [] };
  mockLists({ folder: [folder("teamA")] });
  server.use(
    http.get(apiUrl("/access-roles"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          ...["admin", "operator", "viewer", "auditor"].map((name) => ({
            name,
            builtin: true,
            privileges: name === "admin" ? ["cluster.admin"] : ["system.read"],
            description: "",
            revision: 0,
          })),
          {
            id: VM_USER,
            name: "vm-user",
            builtin: false,
            privileges: ["vm.power"],
            description: "power",
            revision: 5,
          },
        ],
      }),
    ),
    http.get(apiUrl("/users"), () =>
      HttpResponse.json({
        items: [
          { id: ADMIN.user, name: "admin", role: "admin" },
          { id: BOB, name: "bob", role: "operator" },
          { id: "00000000-0000-0000-0000-0000000000b1", name: "carol", role: "none" },
        ],
      }),
    ),
    http.put(apiUrl("/users/:key"), async ({ params, request }) => {
      calls.roles.push([params.key, await request.json()]);
      return HttpResponse.json({});
    }),
    http.get(apiUrl("/groups"), () =>
      HttpResponse.json({
        items: [{ id: GROUP, name: "ops", revision: 1, labels: {}, spec: { members: [] } }],
      }),
    ),
    http.get(apiUrl("/grants"), () =>
      HttpResponse.json({
        items: [
          grant("g-ops", {
            principal: { type: "group", id: GROUP },
            role: { type: "builtin", role: "operator" },
            target: { type: "folder", id: A },
          }),
          grant("g-carol", {
            principal: { type: "user", id: "00000000-0000-0000-0000-0000000000b1" },
            role: { type: "custom", id: VM_USER },
            target: { type: "folder", id: A },
            propagate: false,
          }),
        ].filter((g) => !calls.removed.includes(g.id)),
      }),
    ),
    http.delete(apiUrl("/grants/:id"), ({ params }) => {
      calls.removed.push(String(params.id));
      return new HttpResponse(null, { status: 204 });
    }),
    http.get(apiUrl("/permissions/effective"), () =>
      HttpResponse.json({
        user: ADMIN.user,
        name: "admin",
        role: "admin",
        object: "root",
        privileges: ["cluster.admin"],
        grants: [],
      }),
    ),
  );
  return calls;
}

/** 표의 줄(머리 줄 빼고) */
const rows = () =>
  within(screen.getByRole("table", { name: /(Permissions of|with this role)/ }))
    .getAllByRole("row")
    .slice(1);

/** 사용자와 권한을 받아 이만큼 보일 때까지 */
const loaded = (count: number) =>
  waitFor(() => {
    expect(rows()).toHaveLength(count);
    expect(rows()[0]).not.toHaveTextContent("Loading");
    expect(screen.getByRole("button", { name: /^vm-user/ })).toHaveTextContent(/1$/);
  });

it("shows who has a role, its menus and privileges in one place", async () => {
  mock();
  const user = userEvent.setup();
  const { container, router } = renderPage(<RolesPage />, {
    as: ADMIN,
    path: "/settings/roles",
    url: "/settings/roles",
  });
  // 모든 역할: 전역 역할과 grant가 한 표에 있고, 전역 역할이 없는 사용자는 grant로만 나온다
  await loaded(4);
  const all = rows().map((r) => r.textContent);
  expect(all.find((r) => r!.startsWith("bob"))).toMatch(/Operator.*Whole cluster.*Global role/);
  expect(all.find((r) => r!.startsWith("ops"))).toMatch(/Group.*Operator.*\/teamA/);
  expect(all.find((r) => r!.startsWith("carol"))).toMatch(/vm-user.*\/teamA.*No/);
  // 역할마다 메뉴를 견주는 표
  expect(await screen.findByRole("table", { name: /menu/i })).toBeInTheDocument();

  // 역할 하나: 그 역할을 가진 것만, 그 역할의 메뉴, 허용 작업
  const operator = screen.getByRole("button", { name: /^Operator/ });
  expect(operator).toHaveTextContent(/2$/);
  await user.click(operator);
  expect(router.state.location.search).toBe("?role=operator");
  expect(rows().map((r) => r.querySelector("td, th")!.textContent)).toEqual(
    expect.arrayContaining([expect.stringMatching(/^bob/), expect.stringMatching(/^ops/)]),
  );
  expect(rows()).toHaveLength(2);
  const detail = screen.getByRole("region", { name: /^Operator/ });
  for (const name of [/with this role/, /menu/i, /privileges/i]) {
    expect(within(detail).getByRole("region", { name })).toBeInTheDocument();
  }
  await expectNoAxeViolations(container);

  // 사용자 정의 역할에는 고를 메뉴가 없고, 왜 그런지 말한다
  await user.click(screen.getByRole("button", { name: /^vm-user/ }));
  expect(rows()).toHaveLength(1);
  expect(screen.getByText(/The left menu follows the global role/)).toBeInTheDocument();
});

it("changes a global role and removes a permission without leaving the page", async () => {
  const calls = mock();
  const user = userEvent.setup();
  renderPage(<RolesPage />, {
    as: ADMIN,
    path: "/settings/roles",
    url: "/settings/roles?role=operator",
  });
  await loaded(2);
  await user.click(screen.getByRole("button", { name: "Actions for bob" }));
  await user.click(await screen.findByRole("menuitem", { name: "Change role" }));
  let dialog = await screen.findByRole("dialog", { name: /bob/ });
  await user.click(within(dialog).getByRole("combobox"));
  await user.click(
    within(await screen.findByRole("listbox")).getByRole("option", { name: /^Viewer/ }),
  );
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(calls.roles).toEqual([[BOB, { role: "viewer" }]]));

  await user.click(screen.getByRole("button", { name: "Actions for ops" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove" }));
  dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(calls.removed).toEqual(["g-ops"]));
  await waitFor(() => expect(rows()).toHaveLength(1));
});

it("opens at what a user has from the user list", async () => {
  mock();
  renderPage(<RolesPage />, {
    as: ADMIN,
    path: "/settings/roles",
    url: "/settings/roles?q=carol",
  });
  await loaded(1);
  expect(rows()[0]).toHaveTextContent(/^carol.*vm-user/);
});

it("does not let an administrator take the role from themselves", async () => {
  mock();
  const user = userEvent.setup();
  renderPage(<RolesPage />, {
    as: ADMIN,
    path: "/settings/roles",
    url: "/settings/roles?role=admin",
  });
  await loaded(1);
  await user.click(screen.getByRole("button", { name: "Actions for admin" }));
  expect(await screen.findByRole("menuitem", { name: /Change role/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
});

it("tells other roles that administrators manage this", async () => {
  mock();
  renderPage(<RolesPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText("Only administrators can manage users.")).toBeInTheDocument();
  expect(screen.queryByRole("table")).toBeNull();
});
