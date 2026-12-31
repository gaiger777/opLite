import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SettingsPage } from "@/settings/SettingsPage";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

function setup(features: string[]) {
  const patches: unknown[] = [];
  const settings = {
    id: "00000000-0000-0000-0000-000000000000",
    name: "cluster",
    revision: 3,
    labels: {},
    spec: { updates: { channel: "stable" } },
    status: {},
  };
  mockLists({ node: [{ ...NODE, status: { ...NODE.status, features } }] });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      patches.push(await request.json());
      return HttpResponse.json({ ...settings, revision: 4 });
    }),
  );
  return patches;
}

it("turns memory reclaim on", async () => {
  const user = userEvent.setup();
  const patches = setup(["memory-reclaim"]);
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  await user.click(await screen.findByRole("switch", { name: "Memory reclaim" }));
  const bar = await screen.findByRole("region", { name: "Save changes" });
  await user.click(within(bar).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(patches).toMatchObject([{ memory_reclaim: { enabled: true } }]));
});

it("is hidden until every node knows it", async () => {
  setup(["overcommit"]);
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  expect(await screen.findByRole("region", { name: /Overcommit/ })).toBeInTheDocument();
  expect(screen.queryByRole("switch", { name: "Memory reclaim" })).not.toBeInTheDocument();
});
