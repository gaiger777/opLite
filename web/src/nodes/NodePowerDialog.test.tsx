import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { NodePowerDialog } from "@/nodes/NodePowerDialog";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const POWER_NODE: Node = {
  ...NODE,
  status: {
    ...NODE.status,
    features: ["power-metrics", "dpm"],
    power: {
      source: "bmc_redfish",
      wol: [
        { iface: "eno1", mac: "3c:ec:ef:12:34:56", supported: true, enabled: true },
        { iface: "eno2", mac: "3c:ec:ef:12:34:57", supported: false, enabled: false },
      ],
    },
  },
};

const view = (verified?: { method: "wol"; at: number; secs: number }) => ({
  node: "n1",
  revision: 7,
  warnings: [],
  spec: { wake: [{ kind: "wol", mac: "3c:ec:ef:12:34:56", iface: "eno1" }], dpm: "auto" },
  status: {
    phase: "active",
    since: 0,
    by: "manual",
    cycles: [],
    last_error: "",
    maintenance_by_power: false,
    task: "",
    test_wake_after_secs: 0,
    ...(verified && { wake_verified: verified }),
  },
});

function setup(saved: object | null) {
  mockLists({ node: [POWER_NODE] });
  const sent: { puts: unknown[]; tests: string[] } = { puts: [], tests: [] };
  let current = saved;
  server.use(
    http.get(apiUrl("/nodes/n1/power"), () => HttpResponse.json({ node: "n1" })),
    http.get(apiUrl("/nodes/n1/power-settings"), () =>
      current
        ? HttpResponse.json(current)
        : HttpResponse.json({ code: "not_found", message: "no settings" }, { status: 404 }),
    ),
    http.put(apiUrl("/nodes/n1/power-settings"), async ({ request }) => {
      const body = await request.json();
      sent.puts.push(body);
      return HttpResponse.json({ ...view(), spec: body });
    }),
    http.post(apiUrl("/nodes/n1/power-test"), ({ request }) => {
      sent.tests.push(new URL(request.url).searchParams.get("wake_after_secs") ?? "");
      current = view({ method: "wol", at: 4_000_000_000, secs: 94 });
      return HttpResponse.json({ task: "t1" }, { status: 202 });
    }),
  );
  return sent;
}

it("fills the MAC from a reported port and saves the wake methods (plan 93-7)", async () => {
  const sent = setup(null);
  const { baseElement } = renderPage(<NodePowerDialog node={POWER_NODE} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: "Power management for node-a" });
  await userEvent.click(await within(dialog).findByRole("button", { name: "Add method" }));
  await userEvent.selectOptions(within(dialog).getByLabelText("Port"), "eno1");
  expect(within(dialog).getByLabelText("MAC address")).toHaveValue("3c:ec:ef:12:34:56");
  expect(
    within(dialog).getByRole("option", { name: /eno2 .* \(no Wake-on-LAN\)/ }),
  ).toBeInTheDocument();
  await userEvent.type(within(dialog).getByLabelText("Standby power (W)"), "9");
  await expectNoAxeViolations(baseElement);
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved the power settings for node-a.")).toBeInTheDocument();
  expect(sent.puts).toEqual([
    { wake: [{ kind: "wol", mac: "3c:ec:ef:12:34:56", iface: "eno1" }], dpm: "auto", standby_w: 9 },
  ]);
});

it("offers the command method only to cluster admins", async () => {
  setup(null);
  renderPage(<NodePowerDialog node={POWER_NODE} onClose={() => {}} />, {
    as: { ...ADMIN, name: "ops", role: "operator" },
  });
  const dialog = await screen.findByRole("dialog");
  await userEvent.click(await within(dialog).findByRole("button", { name: "Add method" }));
  const kinds = within(within(dialog).getByLabelText("Method 1")).getAllByRole("option");
  expect(kinds.map((o) => o.textContent)).toEqual(["Wake-on-LAN", "BMC power on"]);
});

it("runs a wake test after a confirmation and shows that it passed", async () => {
  const sent = setup(view());
  renderPage(<NodePowerDialog node={POWER_NODE} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog");
  expect(
    await within(dialog).findByText(/Wake test not passed — automatic mode will not power it off/),
  ).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Test wake" }));
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "The node will be emptied and powered off, then woken after 60 seconds.",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Start the test" }));
  const result = await within(dialog).findByText("Test passed: woke by Wake-on-LAN in 94 s.");
  expect(result).toHaveAttribute("data-test-result", "passed");
  expect(sent.tests).toEqual(["60"]);
});
