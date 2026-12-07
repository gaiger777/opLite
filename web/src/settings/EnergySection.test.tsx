import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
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

const node = (id: string, name: string, features: string[]): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features },
});
const FEATURES = ["power-metrics", "dpm"];

function setup(nodes = [node("n1", "node-a", FEATURES), node("n2", "node-b", FEATURES)]) {
  const sent: { patches: unknown[]; previews: unknown[] } = { patches: [], previews: [] };
  mockLists({ node: nodes });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      sent.patches.push(await request.json());
      return HttpResponse.json({ ...SETTINGS, revision: 4 });
    }),
    http.post(apiUrl("/dpm/preview"), async ({ request }) => {
      sent.previews.push(await request.json());
      return HttpResponse.json({
        settings: {},
        plan: {
          transitions: 0,
          off: { node: "n2", moves: 3, readiness_after: "ok", reasons: [], saved_w: 140 },
          wake: [],
          skipped: [
            { node: "n1", code: "leader", detail: "holds the Raft lead" },
            { node: "n3", code: "local_disks", detail: "vm db on local-lvm" },
          ],
        },
      });
    }),
  );
  return sent;
}

const bar = () => screen.getByRole("region", { name: "Save bar" });
const saveAll = () => userEvent.click(within(bar()).getByRole("button", { name: "Save" }));

it("sets the carbon intensity with a weekly schedule and checks the fields (plan 93-7)", async () => {
  const sent = setup();
  renderPage(<SettingsPage />);
  const card = await screen.findByRole("region", { name: "Carbon" });
  await userEvent.click(within(card).getByRole("switch", { name: "Count carbon" }));
  expect(within(card).getByLabelText("Base intensity")).toHaveValue("424");
  await userEvent.type(within(card).getByLabelText("Time zone"), "Mars/Base");
  await userEvent.click(within(card).getByRole("button", { name: "Add schedule row" }));
  await userEvent.click(within(card).getByRole("button", { name: "Sat" }));
  await userEvent.type(within(card).getByLabelText("Intensity"), "120");
  await saveAll();
  expect(await within(card).findByText(/Unknown time zone/)).toBeInTheDocument();
  expect(sent.patches).toEqual([]);
  await userEvent.clear(within(card).getByLabelText("Time zone"));
  await userEvent.type(within(card).getByLabelText("Time zone"), "Asia/Seoul");
  await expectNoAxeViolations(card);
  await saveAll();
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(sent.patches).toEqual([
    {
      energy: {
        carbon: {
          intensity_g_per_kwh: 424,
          timezone: "Asia/Seoul",
          schedule: [
            {
              days: ["mon", "tue", "wed", "thu", "fri", "sat"],
              from: "09:00",
              until: "18:00",
              intensity_g_per_kwh: 120,
            },
          ],
        },
      },
    },
  ]);
});

it("previews DPM with unsaved changes, lists why nodes are not candidates and saves only the change", async () => {
  const sent = setup();
  renderPage(<SettingsPage />);
  const card = await screen.findByRole("region", { name: "Power management (DPM)" });
  await userEvent.click(within(card).getByRole("radio", { name: /^Recommend/ }));
  expect(bar()).toHaveTextContent("Mode");
  await userEvent.click(within(card).getByRole("button", { name: "Preview" }));
  const preview = await within(card).findByRole("status");
  expect(preview).toHaveTextContent("Would power off node-b: 3 VMs move · N+1 still ok");
  const table = within(preview).getByRole("table", { name: "Why nodes are not candidates" });
  expect(within(table).getByRole("row", { name: /node-a Cluster leader/ })).toBeInTheDocument();
  expect(within(table).getByText(/Has VMs on node-local disks/)).toBeInTheDocument();
  expect(sent.previews).toEqual([{ settings: { mode: "recommend" } }]);
  await expectNoAxeViolations(card);
  await saveAll();
  expect((await screen.findAllByText("Settings saved."))[0]).toBeInTheDocument();
  expect(sent.patches).toEqual([{ energy: { dpm: { mode: "recommend" } } }]);
});

it("refuses thresholds too close together", async () => {
  const sent = setup();
  renderPage(<SettingsPage />);
  const card = await screen.findByRole("region", { name: "Power management (DPM)" });
  await userEvent.click(within(card).getByRole("button", { name: "Change Thresholds" }));
  const high = within(card).getByLabelText("High mark");
  await userEvent.clear(high);
  await userEvent.type(high, "50");
  await saveAll();
  expect(await within(card).findByText(/at least 10 above/)).toBeInTheDocument();
  expect(sent.patches).toEqual([]);
});

it("hides the energy cards on a cluster that does not know them", async () => {
  setup([node("n1", "node-a", FEATURES), node("n2", "node-b", [])]);
  renderPage(<SettingsPage />);
  await screen.findByRole("region", { name: /Telemetry|Updates/ });
  expect(screen.queryByRole("region", { name: "Carbon" })).not.toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Power management (DPM)" })).not.toBeInTheDocument();
});
