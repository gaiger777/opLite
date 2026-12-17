import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { LICENSE_KEY, SETTINGS_KEY } from "@/api/live";
import { LicensePage } from "@/settings/LicensePage";
import { ADMIN, renderPage } from "@/test/render";
import { activeLicense, apiUrl, server } from "@/test/server";

const CORE = {
  ...activeLicense(),
  metric: "core",
  used: 52,
  entitled: 48,
  state: "over_limit",
  over_since: 1798761600,
  grace_until: 1801353600,
  shortfalls: [{ at: 1804118400, entitled: 32, used: 52 }],
  keys: [
    {
      fingerprint: "0123456789ab",
      state: "active",
      id: "acme-a",
      metric: "core",
      quantity: 32,
      term: "subscription",
      starts_at: 1767225600,
      expires_at: 1830297600,
      bound: true,
    },
    {
      fingerprint: "ba9876543210",
      state: "active",
      id: "acme-b",
      metric: "core",
      quantity: 16,
      term: "perpetual",
      starts_at: 1767225600,
      support_until: 1804118400,
      replaced_by: "acme-c",
    },
    { fingerprint: "ffffffffffff", state: "invalid", error: "bad signature" },
  ],
};

it("shows the summary, warnings and keys", async () => {
  server.use(http.get(apiUrl("/license"), () => HttpResponse.json(CORE)));
  renderPage(<LicensePage />);
  const summary = await screen.findByRole("region", { name: "License" });
  for (const text of ["Short", "cores", "52 / 48", "Grace period"]) {
    expect(await within(summary).findByText(text)).toBeInTheDocument();
  }
  expect(within(summary).getByRole("alert")).toHaveTextContent(
    "the license drops to 32 cores while 52 are in use",
  );
  const keys = screen.getByRole("region", { name: "Keys" });
  const rows = within(keys).getAllByRole("row");
  expect(rows).toHaveLength(4);
  expect(rows[1]).toHaveTextContent(/acme-a\(bound\)32 coresSubscription.*Valid/);
  expect(rows[2]).toHaveTextContent(/Perpetual.*support until.*by acme-c/);
  expect(rows[3]).toHaveTextContent(/ffffffffffff.*Invalid.*bad signature/);
  // 클러스터 ID는 복사할 수 있다.
  expect(screen.getByRole("button", { name: "Copy the cluster ID" })).toBeInTheDocument();
  expect(screen.getByText("ab".repeat(32))).toBeInTheDocument();
});

it("warns only about shortfalls within 90 days", async () => {
  const day = 24 * 60 * 60;
  const now = Math.floor(Date.now() / 1000);
  server.use(
    http.get(apiUrl("/license"), () =>
      HttpResponse.json({
        ...CORE,
        state: "active",
        used: 32,
        shortfalls: [
          { at: now + 60 * day, entitled: 16, used: 32 },
          { at: now + 200 * day, entitled: 0, used: 32 },
        ],
      }),
    ),
  );
  renderPage(<LicensePage />);
  const summary = await screen.findByRole("region", { name: "License" });
  const alert = await within(summary).findByRole("alert");
  expect(alert).toHaveTextContent("the license drops to 16 cores");
  expect(alert).not.toHaveTextContent("the license drops to 0 cores");
});

it("previews a key before adding it", async () => {
  const sent: { path: string; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/license"), () => HttpResponse.json({ ...CORE, keys: [] })),
    http.post(apiUrl("/license/keys/preview"), async ({ request }) => {
      sent.push({ path: "preview", body: await request.json() });
      return HttpResponse.json({
        ok: true,
        before: { state: "over_limit", metric: "core", used: 52, entitled: 48 },
        after: { state: "active", metric: "core", used: 52, entitled: 64 },
        key: {
          fingerprint: "1",
          state: "active",
          id: "acme-c",
          metric: "core",
          quantity: 64,
          term: "subscription",
        },
        retires: ["acme-a"],
      });
    }),
    http.post(apiUrl("/license/keys"), async ({ request }) => {
      sent.push({ path: "add", body: await request.json() });
      return HttpResponse.json({ ...CORE, state: "active", entitled: 64 });
    }),
  );
  const { queryClient } = renderPage(<LicensePage />);
  queryClient.setQueryData(SETTINGS_KEY, {});
  const add = await screen.findByRole("region", { name: "Add a key" });
  const apply = within(add).getByRole("button", { name: "Add key" });
  // 미리 보기 전에는 넣지 못한다.
  expect(apply).toBeDisabled();
  await userEvent.type(within(add).getByLabelText("License key"), "  opl2.abc.def\n");
  await userEvent.click(within(add).getByRole("button", { name: "Preview" }));
  const preview = await within(add).findByRole("region", { name: "If you add this key" });
  expect(preview).toHaveTextContent("cores: 52 used, licensed 48 → 64");
  expect(preview).toHaveTextContent("Retires acme-a when it starts.");
  expect(preview).toHaveTextContent("acme-c: 64 cores, Subscription — Valid");
  await userEvent.click(apply);
  expect(await screen.findByText("License key added.")).toBeInTheDocument();
  expect(sent).toEqual([
    { path: "preview", body: { key: "opl2.abc.def" } },
    { path: "add", body: { key: "opl2.abc.def" } },
  ]);
  expect(queryClient.getQueryData(LICENSE_KEY)).toMatchObject({ entitled: 64 });
  expect(queryClient.getQueryState(SETTINGS_KEY)?.isInvalidated).toBe(true);
  // 키를 비운다.
  expect(within(add).getByLabelText("License key")).toHaveValue("");
});

it("says why a key cannot be added", async () => {
  server.use(
    http.post(apiUrl("/license/keys/preview"), () =>
      HttpResponse.json({
        ok: false,
        code: "license_metric_mismatch",
        error: "this cluster counts nodes; the key counts cores",
        before: { state: "active", used: 1, entitled: 10 },
        after: { state: "active", used: 1, entitled: 10 },
      }),
    ),
  );
  renderPage(<LicensePage />);
  const add = await screen.findByRole("region", { name: "Add a key" });
  await userEvent.type(within(add).getByLabelText("License key"), "opl2.x.y");
  await userEvent.click(within(add).getByRole("button", { name: "Preview" }));
  expect(await within(add).findByRole("alert")).toHaveTextContent(
    "this cluster counts nodes; the key counts cores",
  );
  expect(within(add).getByRole("button", { name: "Add key" })).toBeDisabled();
});

it("removes a key after confirming", async () => {
  const removed: string[] = [];
  server.use(
    http.delete(apiUrl("/license/keys/:key"), ({ params }) => {
      removed.push(String(params.key));
      return HttpResponse.json({ ...activeLicense(), state: "none", keys: [] });
    }),
  );
  renderPage(<LicensePage />);
  await userEvent.click(await screen.findByRole("button", { name: "Remove key sub-1" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog).toHaveTextContent("Remove key sub-1?");
  expect(removed).toEqual([]);
  await userEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
  expect(await screen.findByText("License key removed.")).toBeInTheDocument();
  expect(removed).toEqual(["sub-1"]);
  expect(
    await screen.findByText("No license keys. Every feature works without one."),
  ).toBeInTheDocument();
});

it("shows the license read-only to everyone but admins", async () => {
  renderPage(<LicensePage />, { as: { ...ADMIN, role: "operator" } });
  const keys = await screen.findByRole("region", { name: "Keys" });
  expect(within(keys).queryByRole("button")).not.toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Add a key" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Download" })).not.toBeInTheDocument();
  // 클러스터 ID는 누구나 복사한다.
  expect(screen.getByRole("button", { name: "Copy the cluster ID" })).toBeInTheDocument();
});
