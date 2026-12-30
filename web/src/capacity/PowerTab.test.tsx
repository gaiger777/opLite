import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { CapacityPlanningPage } from "@/capacity/CapacityPlanningPage";
import { expectNoAxeViolations } from "@/test/axe";
import { forecast, REPORT } from "@/test/capacity";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const node = (id: string, name: string, features: string[]): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features },
});

const DPM = {
  saved_wh: 42_000,
  standby: 1,
  settings: { mode: "recommend" },
  board: {
    cluster_u: 23.4,
    computed_at: 1_800_000_000,
    hold: "in_transition",
    recommendations: [
      {
        id: "r1",
        action: "standby",
        node: "n2",
        name: "node-b",
        since: 1_800_000_000,
        off: { node: "n2", moves: 2, readiness_after: "ok", reasons: [], saved_w: 120 },
      },
      { id: "r2", action: "wake", node: "n3", name: "node-c", since: 1, reason: "load" },
    ],
    skipped: [{ node: "n1", code: "voter", detail: "" }],
    actions: [
      { action: "standby", at: 1_799_990_000, node: "n3", name: "node-c", detail: "load 18 %" },
    ],
  },
  nodes: [
    {
      node: "n3",
      name: "node-c",
      phase: "standby",
      by: "dpm",
      since: 1_799_990_000,
      cycles: 4,
      dpm: "auto",
      saved_wh: 12_500,
      wake: ["wol", "bmc"],
      wake_verified: { method: "wol", at: 1, secs: 94 },
    },
  ],
};

function setup(features = ["power-metrics", "dpm"]) {
  mockLists({ node: [node("n1", "node-a", features), node("n2", "node-b", features)] });
  const applied: string[] = [];
  server.use(
    http.get(apiUrl("/forecast"), () => HttpResponse.json(forecast())),
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
    http.get(apiUrl("/dpm"), () => HttpResponse.json(DPM)),
    http.post(apiUrl("/dpm/recommendations/:id/apply"), ({ params }) => {
      applied.push(params.id as string);
      return HttpResponse.json({ task: "t1" }, { status: 202 });
    }),
  );
  return applied;
}

it("shows DPM recommendations, the last decision, node phases and recent actions (plan 93-7)", async () => {
  const applied = setup();
  const { container } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=power",
  });
  const tab = await screen.findByRole("link", { name: "Power", current: "page" });
  expect(tab).toBeInTheDocument();
  expect(await screen.findByText("Recommend")).toHaveAttribute("data-dpm-mode");
  expect(screen.getByText("cluster use 23 %")).toBeInTheDocument();
  const recs = screen.getByRole("region", { name: "Recommendations" });
  expect(recs).toHaveTextContent("Would power off node-b: 2 VMs move · N+1 still ok");
  expect(recs).toHaveTextContent("Wake node-c — load is high");
  const decision = screen.getByRole("region", { name: "Last decision" });
  expect(decision).toHaveTextContent("Another node is changing power state — one at a time.");
  expect(within(decision).getByRole("table")).toHaveTextContent(
    "Voting member — never powered off",
  );
  const nodes = screen.getByRole("table", { name: "Nodes with power settings" });
  expect(within(nodes).getByRole("row", { name: /node-c/ })).toHaveTextContent(
    /^node-cStandby.*Wake-on-LAN → BMC power onWake-on-LAN, 94 s412\.5 kWh$/,
  );
  expect(screen.getByRole("list", { name: "Recent actions" })).toHaveTextContent(
    "Power off node-cload 18 %",
  );
  await expectNoAxeViolations(container);
  await userEvent.click(within(recs).getAllByRole("button", { name: "Apply" })[0]!);
  expect(await screen.findByText(/Applied — the leader checked again/)).toBeInTheDocument();
  expect(applied).toEqual(["r1"]);
});

it("has no power tab on a cluster without DPM", async () => {
  setup(["power-metrics"]);
  renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=power",
  });
  expect(
    await screen.findByRole("link", { name: /Forecast/, current: "page" }),
  ).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Power" })).not.toBeInTheDocument();
});
