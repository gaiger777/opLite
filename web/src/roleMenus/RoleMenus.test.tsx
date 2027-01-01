// 역할별 메뉴(사용자 2026-12-31): 관리자가 역할마다 왼쪽 메뉴에 보일 항목을 고른다
import { useQueryClient } from "@tanstack/react-query";
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { GROUPS } from "@/layout/nav";
import { NavTree } from "@/layout/Sidebar";
import { RoleMenus, useRoleMenus } from "@/roleMenus/RoleMenus";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

/** 역할·권한 화면의 구획(`role`이 없으면 비교표) */
function Menus({ role }: { role?: "operator" | "viewer" }) {
  return <RoleMenus menus={useRoleMenus()} role={role} className="" />;
}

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
  renderPage(<Menus />);
  const table = await screen.findByRole("table", { name: "Menus shown per role" });
  const box = (role: string, menu: string) =>
    within(table).getByRole("checkbox", { name: `Show ${menu} to ${role}` });
  await waitFor(() => expect(box("Viewer", "Networking")).not.toBeChecked());
  expect(box("Operator", "Networking")).toBeChecked();
  expect(screen.getByRole("button", { name: "Save menus" })).toBeDisabled();
  await user.click(box("Operator", "Backups"));
  await user.click(box("Viewer", "Networking"));
  expect(screen.getByText("You have changes that are not saved.")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Save menus" }));
  await waitFor(() =>
    expect(sent).toEqual([
      { hidden_menus: { admin: [], operator: ["backups"], viewer: [], auditor: [] } },
    ]),
  );
  await waitFor(() => expect(screen.getByRole("button", { name: "Save menus" })).toBeDisabled());
  expect(box("Operator", "Backups")).not.toBeChecked();
});

it("keeps the menus that lead back here, and explains what a role cannot see anyway", async () => {
  mockSettings();
  const { container } = renderPage(<Menus />);
  const table = await screen.findByRole("table", { name: "Menus shown per role" });
  const users = within(table).getByRole("row", { name: /^Users & permissions/ });
  expect(within(users).queryByRole("checkbox")).toBeNull();
  expect(users).toHaveTextContent("Always");
  // 관리자만 쓰는 메뉴(사용자 2026-12-31)는 다른 역할에 켤 수 없고, 까닭을 말한다
  for (const menu of [/^Fleet/, /^Settings/, /^Users & permissions/, /^Security check & patches/]) {
    const row = within(table).getByRole("row", { name: menu });
    for (const role of ["Operator", "Viewer", "Auditor"]) {
      expect(row).toHaveTextContent(
        `Only administrators use this menu, so the ${role} role does not see it.`,
      );
    }
  }
  const home = within(table).getByRole("row", { name: /^Dashboard/ });
  expect(within(home).queryByRole("checkbox")).toBeNull();
  await expectNoAxeViolations(container);
});

it("waits until every node knows the setting", async () => {
  mockSettings(undefined, []);
  renderPage(<Menus />);
  expect(
    await screen.findByText("You can change this after every node runs this version."),
  ).toBeVisible();
  expect(screen.getAllByRole("checkbox")[0]).toBeDisabled();
});

it("lists the menus of one role by group, and shows all of that role only", async () => {
  const sent = mockSettings({ operator: ["network"], viewer: ["network"] });
  const user = userEvent.setup();
  const { container } = renderPage(<Menus role="operator" />);
  const box = (menu: string) => screen.getByRole("checkbox", { name: `Show ${menu} to Operator` });
  await waitFor(() => expect(box("Networking")).not.toBeChecked());
  expect(screen.queryByRole("checkbox", { name: /to Viewer$/ })).toBeNull();
  // 이름을 눌러도 바뀐다
  await user.click(screen.getByText("Storage"));
  expect(box("Storage")).not.toBeChecked();
  await expectNoAxeViolations(container);
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(box("Storage")).toBeChecked();
  expect(box("Networking")).not.toBeChecked();
  await user.click(screen.getByRole("button", { name: "Show all" }));
  await user.click(screen.getByRole("button", { name: "Save menus" }));
  await waitFor(() =>
    expect(sent).toEqual([
      { hidden_menus: { admin: [], operator: [], viewer: ["network"], auditor: [] } },
    ]),
  );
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

it("lists Kubernetes only while the menu itself is there, and keeps what was saved for it", async () => {
  const sent = mockSettings({ viewer: ["kubernetes"] });
  const user = userEvent.setup();
  const { unmount } = renderPage(<Menus role="viewer" />);
  await screen.findByRole("checkbox", { name: "Show Networking to Viewer" });
  expect(screen.queryByText("Kubernetes")).toBeNull();
  await user.click(screen.getByRole("checkbox", { name: "Show Networking to Viewer" }));
  await user.click(screen.getByRole("button", { name: "Save menus" }));
  await waitFor(() =>
    expect(sent).toEqual([
      {
        hidden_menus: { admin: [], operator: [], viewer: ["kubernetes", "network"], auditor: [] },
      },
    ]),
  );
  unmount();
  mockSettings({ viewer: ["kubernetes"] });
  mockLists({
    node: [{ ...NODE, status: { ...NODE.status, features: ["role-menus"] } }],
    vm: [vm("w1", "running", { labels: { "k8s.orbivisor.io/cluster": "prod" } })],
  });
  renderPage(<Menus role="viewer" />);
  const box = await screen.findByRole("checkbox", { name: "Show Kubernetes to Viewer" });
  await waitFor(() => expect(box).not.toBeChecked());
});

it("uses menu ids the server accepts", () => {
  // `HiddenMenus::checked`(crates/orbivisor-types/src/settings.rs)
  const ids = GROUPS.flatMap((g) => g.items.map((i) => i.id));
  expect(ids.filter((id) => !/^[A-Za-z0-9-]{1,40}$/.test(id))).toEqual([]);
  expect(new Set(ids).size).toBe(ids.length);
});

it("keeps menus it does not know and what another admin saved meanwhile", async () => {
  const sent = mockSettings({ viewer: ["future-tab", "network"] });
  const user = userEvent.setup();
  function Reload() {
    const queryClient = useQueryClient();
    return <button onClick={() => void queryClient.invalidateQueries()}>Reload</button>;
  }
  renderPage(
    <>
      <Menus />
      <Reload />
    </>,
  );
  const box = (role: string, menu: string) =>
    screen.getByRole("checkbox", { name: `Show ${menu} to ${role}` });
  await waitFor(() => expect(screen.getAllByRole("checkbox").length).toBeGreaterThan(0));
  await waitFor(() => expect(box("Viewer", "Networking")).not.toBeChecked());
  await user.click(box("Operator", "Backups"));
  // 다른 관리자가 감사자의 메뉴를 바꿨다
  const later = mockSettings({ viewer: ["future-tab", "network"], auditor: ["storage"] });
  await user.click(screen.getByRole("button", { name: "Reload" }));
  await waitFor(() => expect(box("Auditor", "Storage")).not.toBeChecked());
  expect(box("Operator", "Backups")).not.toBeChecked();
  await user.click(screen.getByRole("button", { name: "Save menus" }));
  await waitFor(() => expect(later).toHaveLength(1));
  expect(sent).toEqual([]);
  expect(later[0]).toEqual({
    hidden_menus: {
      admin: [],
      operator: ["backups"],
      viewer: ["network", "future-tab"],
      auditor: ["storage"],
    },
  });
});
