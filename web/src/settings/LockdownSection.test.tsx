import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { LOCKDOWN_FEATURE, splitUsers, usersError } from "@/settings/LockdownSection";
import { SettingsPage } from "@/settings/SettingsPage";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

function node(name: string, lockdown?: Node["status"]["lockdown"], features = [LOCKDOWN_FEATURE]) {
  return {
    ...NODE,
    id: name,
    name,
    status: { ...NODE.status, features, ...(lockdown && { lockdown }) },
  };
}

const A = node("node-a", {
  mode: "normal",
  ssh: "restricted",
  cockpit: "off",
  console: "on",
  missing_users: ["ops"],
});
const B = node("node-b", {
  mode: "normal",
  ssh: "on",
  cockpit: "on",
  console: "on",
  overridden: true,
});

const saveAll = () =>
  userEvent.click(
    within(screen.getByRole("region", { name: "Save changes" })).getByRole("button", {
      name: "Save",
    }),
  );

beforeEach(() => {
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
  );
});

it("checks exception users like the server", () => {
  expect(splitUsers(" admin, ops admin,,")).toEqual(["admin", "ops"]);
  expect(usersError(["admin", "ops-2", "_x"])).toBeNull();
  expect(usersError(["root"])).toEqual({ key: "settingsUi.lockdown.errors.root" });
  expect(usersError(["Admin"])).toEqual({ key: "settingsUi.lockdown.errors.name", name: "Admin" });
  expect(usersError(Array.from({ length: 17 }, (_, i) => `u${i}`))).toEqual({
    key: "settingsUi.lockdown.errors.tooMany",
  });
});

it("asks before strict and sends the confirmation with the exception users", async () => {
  mockLists({ node: [A, B] });
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { lockdown: { mode: string } };
      sent.push(body);
      return HttpResponse.json({
        ...SETTINGS,
        revision: 4,
        spec: {
          ...SETTINGS.spec,
          lockdown: { mode: body.lockdown.mode, exception_users: ["admin"] },
        },
      });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Lockdown mode" });
  // 노드마다 맞춘 결과
  const a = card.querySelector<HTMLElement>("[data-lockdown-node='node-a']")!;
  expect(within(a).getByText("SSH for exception users")).toBeInTheDocument();
  expect(within(a).getByText("Missing users: ops")).toBeInTheDocument();
  const b = card.querySelector<HTMLElement>("[data-lockdown-node='node-b']")!;
  expect(within(b).getByText("Released (emergency)")).toBeInTheDocument();

  await user.click(within(card).getByRole("radio", { name: /Strict/ }));
  const confirm = await screen.findByRole("alertdialog", { name: "Turn on strict lockdown?" });
  await user.click(within(confirm).getByRole("button", { name: "Use strict" }));
  await waitFor(() => expect(within(card).getByRole("radio", { name: /Strict/ })).toBeChecked());
  expect(within(card).getByText(/systemd.unit=rescue.target/)).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Change Exception users" }));
  await user.type(within(card).getByLabelText("User names, separated by commas"), "admin");
  await saveAll();
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    lockdown: { mode: "strict", exception_users: ["admin"], confirm: "strict" },
  });
});

it("refuses root as an exception user and hides the card on old clusters", async () => {
  mockLists({ node: [A] });
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Lockdown mode" });
  await user.click(within(card).getByRole("radio", { name: /Normal/ }));
  await user.click(within(card).getByRole("button", { name: "Change Exception users" }));
  await user.type(within(card).getByLabelText("User names, separated by commas"), "root");
  expect(within(card).getByRole("alert")).toHaveTextContent("root cannot be an exception user.");
  unmount();
  mockLists({ node: [A, node("old", undefined, [])] });
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  await screen.findByText(/Nothing to set here yet/);
  expect(screen.queryByRole("region", { name: "Lockdown mode" })).not.toBeInTheDocument();
});
