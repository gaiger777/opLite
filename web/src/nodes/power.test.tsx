import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { NodePowerSection, StandbyBand } from "@/nodes/power";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const POWER_NODE: Node = {
  ...NODE,
  status: {
    ...NODE.status,
    features: ["power-metrics", "dpm"],
    power: { source: "rapl", idle_w: 80 },
  },
};

const totals = {
  kwh: 4.5,
  coverage: 0.9,
  estimated: true,
  approx: false,
  standby_kwh: 0,
  standby_s: 0,
};

it("shows the node's power now, its source, idle power and the day's energy (plan 93-7)", async () => {
  mockLists({ node: [POWER_NODE] });
  const ranges: string[] = [];
  server.use(
    http.get(apiUrl("/nodes/n1/power"), () =>
      HttpResponse.json({
        node: "n1",
        live: { watts: 187.6, source: "rapl", estimated: true, idle_w: 80, idle_learned: true },
      }),
    ),
    http.get(apiUrl("/energy/history"), ({ request }) => {
      const url = new URL(request.url);
      ranges.push(`${url.searchParams.get("range")} ${url.searchParams.get("node")}`);
      return HttpResponse.json({
        power_w: [150, 180, 188],
        co2_rate: [],
        start: 1_800_000_000_000,
        step_ms: 900_000,
        nodes: [],
        pue: 1,
        recomputed: false,
        skewed: [],
        tier: "raw",
        totals,
        unreachable: [],
        unsupported: [],
      });
    }),
  );
  const { container } = renderPage(<NodePowerSection node={POWER_NODE} />);
  expect(await screen.findByText("188 W")).toHaveAttribute("data-power-now");
  expect(screen.getByText("RAPL (CPU + memory) · estimated")).toBeInTheDocument();
  expect(screen.getByText("idle 80 W (learned)")).toBeInTheDocument();
  expect(await screen.findByText("No carbon intensity set")).toBeInTheDocument();
  expect(container.querySelector("[data-power-kwh]")).toHaveTextContent("4.50 kWh");
  expect(screen.getByText("90 %")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("radio", { name: "7 days" }));
  await screen.findByRole("radio", { name: "7 days", checked: true });
  expect(ranges).toEqual(expect.arrayContaining(["day n1", "week n1"]));
  await expectNoAxeViolations(container);
});

it("shows the standby band and wakes the node", async () => {
  mockLists({ node: [POWER_NODE] });
  const woken: string[] = [];
  server.use(
    http.post(apiUrl("/nodes/n1/wake"), () => {
      woken.push("n1");
      return HttpResponse.json({ task: "t1" }, { status: 202 });
    }),
  );
  const view = {
    node: "n1",
    name: "node-a",
    phase: "standby" as const,
    by: "dpm" as const,
    since: Math.floor(Date.now() / 1000) - 3 * 3600 - 12 * 60,
    cycles: 1,
    dpm: "auto" as const,
    saved_wh: 0,
    wake: ["wol" as const],
  };
  const { container } = renderPage(<StandbyBand node={POWER_NODE} view={view} />);
  const band = await screen.findByRole("status");
  expect(band).toHaveTextContent("In standby (DPM, 3 h 12 min)");
  await userEvent.click(within(band).getByRole("button", { name: "Wake" }));
  expect(await screen.findByText("Waking node-a.")).toBeInTheDocument();
  expect(woken).toEqual(["n1"]);
  await expectNoAxeViolations(container);
});

it("does not offer waking to someone who cannot", async () => {
  mockLists({ node: [POWER_NODE] });
  const view = {
    node: "n1",
    name: "node-a",
    phase: "wake_failed" as const,
    since: 0,
    cycles: 1,
    dpm: "auto" as const,
    saved_wh: 0,
    wake: [],
    last_error: "no answer from the BMC",
  };
  renderPage(<StandbyBand node={POWER_NODE} view={view} />, {
    as: { ...ADMIN, name: "viewer", role: "viewer" as never },
  });
  const band = await screen.findByRole("status");
  expect(band).toHaveTextContent("Could not wake this node");
  expect(band).toHaveTextContent("no answer from the BMC");
  expect(within(band).queryByRole("button")).not.toBeInTheDocument();
});
