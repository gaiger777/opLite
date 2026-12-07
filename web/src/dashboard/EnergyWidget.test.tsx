import { screen } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { EnergyWidget } from "@/dashboard/EnergyWidget";
import { DEFAULT_LAYOUT, ENERGY, withEnergy } from "@/dashboard/layout";
import { hasPower } from "@/energy/gate";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const totals = (kwh: number, co2?: number) => ({
  kwh,
  ...(co2 !== undefined && { co2_g: co2 }),
  coverage: 1,
  estimated: false,
  approx: false,
  standby_kwh: 0,
  standby_s: 0,
});

const node = (id: string, name: string, features: string[], source?: string): Node => ({
  ...NODE,
  id,
  name,
  status: {
    ...NODE.status,
    features,
    ...(source && { power: { source: source as never } }),
  },
});

function setup({
  co2 = true,
  dpm,
}: { co2?: boolean; dpm?: { mode: string; standby: number; saved_wh: number } } = {}) {
  const features = dpm ? ["power-metrics", "dpm"] : ["power-metrics"];
  mockLists({
    node: [node("n1", "node-a", features, "bmc_redfish"), node("n2", "node-b", features, "rapl")],
  });
  server.use(
    http.get(apiUrl("/energy"), () =>
      HttpResponse.json({
        power_w: 412.4,
        today: totals(3.2, co2 ? 1357 : undefined),
        month: totals(61.8, co2 ? 26203 : undefined),
        nodes: [
          { node: "n1", name: "node-a", estimated: false, power_w: 300, source: "bmc_redfish" },
          { node: "n2", name: "node-b", estimated: true, power_w: 112.4, source: "rapl" },
        ],
        pue: 1.4,
        standby_nodes: dpm?.standby ?? 0,
        timezone: "UTC",
        ...(co2 && { intensity_g_per_kwh: 424 }),
        unreachable: [],
        unsupported: ["node-c"],
      }),
    ),
    http.get(apiUrl("/energy/history"), () =>
      HttpResponse.json({
        power_w: [400, 410, 412],
        co2_rate: [],
        start: 1_800_000_000_000,
        step_ms: 900_000,
        nodes: [],
        pue: 1.4,
        recomputed: false,
        skewed: [],
        tier: "raw",
        totals: totals(3.2),
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  if (dpm) {
    server.use(
      http.get(apiUrl("/dpm"), () =>
        HttpResponse.json({
          nodes: [],
          saved_wh: dpm.saved_wh,
          settings: { mode: dpm.mode },
          standby: dpm.standby,
        }),
      ),
    );
  }
}

it("shows cluster power, partly estimated sources, PUE, today and this month (plan 93-7)", async () => {
  setup();
  const { container } = renderPage(<EnergyWidget />);
  expect(await screen.findByText("412 W")).toHaveAttribute("data-energy-now");
  expect(screen.getByText("partly estimated")).toBeInTheDocument();
  expect(screen.getByText("× PUE 1.4")).toBeInTheDocument();
  expect(screen.getByText("No power data from node-c")).toBeInTheDocument();
  expect(screen.getByText("Today")).toBeInTheDocument();
  expect(screen.getByText("This month")).toBeInTheDocument();
  // DPM을 모르는 클러스터: DPM 줄도 링크도 없다(`/dpm`을 묻지 않는다 — 묻으면 msw가 실패한다)
  expect(screen.queryByRole("link", { name: "DPM →" })).not.toBeInTheDocument();
  expect(container.querySelector("[data-dpm-line]")).toBeEmptyDOMElement();
  await expectNoAxeViolations(container);
});

it("points to the carbon setting when no intensity is set", async () => {
  setup({ co2: false });
  renderPage(<EnergyWidget />);
  const links = await screen.findAllByRole("link", { name: "Set carbon intensity" });
  expect(links[0]).toHaveAttribute("href", "/settings#card-energy-carbon");
});

it("says DPM is off", async () => {
  setup({ dpm: { mode: "off", standby: 0, saved_wh: 0 } });
  renderPage(<EnergyWidget />);
  expect(await screen.findByText("DPM is off")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "DPM →" })).toHaveAttribute(
    "href",
    "/capacity-planning?tab=power",
  );
});

it("counts standby nodes and the energy saved", async () => {
  setup({ dpm: { mode: "auto", standby: 2, saved_wh: 42_000 } });
  renderPage(<EnergyWidget />);
  expect(await screen.findByText(/^2 nodes in standby · saved about 42/)).toBeInTheDocument();
});

it("puts the card on the home only when a node reads power", () => {
  expect(hasPower([NODE])).toBe(false);
  expect(hasPower([node("n1", "a", [], "model")])).toBe(true);
  const on = withEnergy(DEFAULT_LAYOUT, true);
  expect(on.order).toContain(ENERGY);
  expect(on.order.indexOf(ENERGY)).toBe(on.order.indexOf("capacity") + 1);
  expect(withEnergy(on, false)).toEqual(DEFAULT_LAYOUT);
  expect(withEnergy(DEFAULT_LAYOUT, false)).toBe(DEFAULT_LAYOUT);
});
