import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { AUDIT_HARDENING_FEATURE, parseDays } from "@/settings/AuditSection";
import { SettingsPage } from "@/settings/SettingsPage";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

function node(name: string, audit?: Node["status"]["audit"], features = [AUDIT_HARDENING_FEATURE]) {
  return { ...NODE, id: name, name, status: { ...NODE.status, features, audit } };
}

const save = () =>
  userEvent.click(
    within(screen.getByRole("region", { name: "Save changes" })).getByRole("button", {
      name: "Save",
    }),
  );

function serve(spec: object) {
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({ ...SETTINGS, spec: { ...SETTINGS.spec, ...spec } }),
    ),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as object;
      sent.push(body);
      return HttpResponse.json({ ...SETTINGS, revision: 4, spec: { ...SETTINGS.spec, ...body } });
    }),
  );
  return sent;
}

it("accepts 90 to 3650 days", () => {
  expect(["89", "90", "3650", "3651", "", "1e3", "-100"].map(parseDays)).toEqual([
    null,
    90,
    3650,
    null,
    null,
    null,
    null,
  ]);
});

it("checks the days, explains block and sends what changed", async () => {
  mockLists({ node: [node("node-a")] });
  const sent = serve({});
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Audit log" });
  await user.click(within(card).getByRole("button", { name: "Change Retention" }));
  const input = within(card).getByLabelText("Days (90 to 3650)");
  await user.type(input, "30");
  expect(within(card).getByRole("alert")).toHaveTextContent("Enter a number from 90 to 3650.");
  await save();
  expect(sent).toEqual([]);
  await user.clear(input);
  await user.type(input, "180");
  await user.click(within(card).getByRole("radio", { name: /Block/ }));
  expect(within(card).getByRole("note")).toHaveTextContent(/refuses changes and console sessions/);
  await save();
  await waitFor(() =>
    expect(sent).toEqual([{ audit: { on_failure: "block", retention_days: 180 } }]),
  );
});

it("sends only on_failure when unblocking, and shows the failing node", async () => {
  mockLists({
    node: [
      node("node-a", {
        seq: 1,
        hash: "",
        at: 0,
        failing: { since: 1, reason: "disk" },
        retention: { oldest_at: 1, bytes: 1024 ** 3, days_left: 12, short: true },
      }),
      node("node-b"),
    ],
  });
  const sent = serve({ audit: { on_failure: "block", retention_days: 365 } });
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const card = await screen.findByRole("region", { name: "Audit log" });
  expect(await within(card).findByText("Not written: not enough disk space")).toBeInTheDocument();
  expect(within(card).getByText("1 GiB kept · disk full in about 12 days")).toBeInTheDocument();
  expect(within(card).getByText("Recording")).toBeInTheDocument();
  await userEvent.click(within(card).getByRole("radio", { name: /Continue/ }));
  await save();
  await waitFor(() => expect(sent).toEqual([{ audit: { on_failure: "continue" } }]));
});

it("is hidden until every node knows the feature, and an auditor cannot change it", async () => {
  mockLists({ node: [node("node-a"), node("node-b", undefined, [])] });
  serve({});
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings/hardening" });
  await waitFor(() => expect(screen.queryByRole("region", { name: "Audit log" })).toBeNull());
  unmount();
  mockLists({ node: [node("node-a")] });
  renderPage(<SettingsPage />, {
    path: "/settings/hardening",
    as: { ...ADMIN, name: "olga", role: "auditor" },
  });
  const card = await screen.findByRole("region", { name: "Audit log" });
  expect(within(card).getByRole("radio", { name: /Block/ })).toBeDisabled();
  expect(within(card).queryByRole("button", { name: "Change Retention" })).toBeNull();
});
