// 역할별 메뉴(사용자 2026-12-31): 관리자가 역할마다 왼쪽 메뉴에 보일 항목을 고른다
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { GROUPS } from "@/layout/nav";
import { NavTree } from "@/layout/Sidebar";
import { RoleMenusPage } from "@/roleMenus/RoleMenusPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

function mockSettings(hidden_menus?: object, features = ["role-menus"]) {
  mockLists({ node: [{ ...NODE, status: { ...NODE.status, features } }] });
  const sent: unknown[] = [];
  const settings = (menus?: object) => ({
    id: "s1",
    name: "cluster",
    revision: 7,
    labels: {},
    spec: { updates: { channel: "stable" }, ...(menus && { hidden_menus: menus }) },
    status: {},
  });
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings(hidden_menus))),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { hidden_menus: object };
      sent.push(body);
      return HttpResponse.json({ ...settings(body.hidden_menus), revision: 8 });
    }),
  );
  return sent;
}

it("hides a menu from a role and saves the whole choice", async () => {
  const sent = mockSettings({ viewer: ["network"] });
  const user = userEvent.setup();
  renderPage(<RoleMenusPage />, { path: "/settings/menus" });
  const table = await screen.findByRole("table", { name: "Menus shown per role" });
  const box = (role: string, menu: string) =>
    within(table).getByRole("checkbox", { name: `Show ${menu} to ${role}` });
  await waitFor(() => expect(box("Viewer", "Networking")).not.toBeChecked());
  expect(box("Operator", "Networking")).toBeChecked();
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  await user.click(box("Operator", "Settings"));
  await user.click(box("Viewer", "Networking"));
  expect(screen.getByText("You have changes that are not saved.")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(sent).toEqual([
      { hidden_menus: { admin: [], operator: ["settings"], viewer: [], auditor: [] } },
    ]),
  );
  await waitFor(() => expect(screen.getByRole("button", { name: "Save" })).toBeDisabled());
  expect(box("Operator", "Settings")).not.toBeChecked();
});

it("keeps the menus that lead back here, and explains what a role cannot see anyway", async () => {
  mockSettings();
  const { container } = renderPage(<RoleMenusPage />, { path: "/settings/menus" });
  const table = await screen.findByRole("table", { name: "Menus shown per role" });
  const users = within(table).getByRole("row", { name: /^Users & permissions/ });
  expect(within(users).queryByRole("checkbox")).toBeNull();
  expect(users).toHaveTextContent("Always");
  expect(users).toHaveTextContent("The Viewer role has no permission to see this menu");
  const home = within(table).getByRole("row", { name: /^Dashboard/ });
  expect(within(home).queryByRole("checkbox")).toBeNull();
  await expectNoAxeViolations(container);
});

it("waits until every node knows the setting, and is for admins only", async () => {
  mockSettings(undefined, []);
  const { unmount } = renderPage(<RoleMenusPage />, { path: "/settings/menus" });
  expect(
    await screen.findByText("You can change this after every node runs this version."),
  ).toBeVisible();
  expect(screen.getAllByRole("checkbox")[0]).toBeDisabled();
  unmount();
  renderPage(<RoleMenusPage />, { path: "/settings/menus", as: { ...ADMIN, role: "operator" } });
  await screen.findByRole("heading", { level: 1 });
  expect(screen.queryByRole("table")).toBeNull();
});

it("leaves the hidden menus out of the sidebar of that role only", async () => {
  mockSettings({ viewer: ["network", "alerts"] });
  const { unmount } = renderPage(<NavTree />, { path: "/", as: { ...ADMIN, role: "viewer" } });
  expect(await screen.findByRole("link", { name: "Storage" })).toBeVisible();
  await waitFor(() => expect(screen.queryByRole("link", { name: "Networking" })).toBeNull());
  expect(screen.queryByRole("link", { name: /^Alerts/ })).toBeNull();
  unmount();
  renderPage(<NavTree />, { path: "/", as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByRole("link", { name: "Networking" })).toBeVisible();
});

it("uses menu ids the server accepts", () => {
  // `HiddenMenus::checked`(crates/orbivisor-types/src/settings.rs)
  const ids = GROUPS.flatMap((g) => g.items.map((i) => i.id));
  expect(ids.filter((id) => !/^[A-Za-z0-9-]{1,40}$/.test(id))).toEqual([]);
  expect(new Set(ids).size).toBe(ids.length);
});
