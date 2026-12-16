import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { HaSimRequest, HaSimResponse, Node } from "@/api/types";
import { HaPreviewPage } from "@/ha-preview/HaPreviewPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const ha = { fencing: "watchdog" as const, fence_after_secs: 10, recover_after_secs: 22 };
const NODES: Node[] = [
  { ...NODE, id: "1", name: "svc01", status: { ...NODE.status!, ha } },
  { ...NODE, id: "2", name: "svc02", status: { ...NODE.status!, ha } },
];

function answer(req: HaSimRequest): HaSimResponse {
  const fenced = req.overrides?.power_fencing === true;
  return {
    scenario: req.scenario,
    overrides: req.overrides ?? {},
    horizon_secs: 300,
    voters: 2,
    majority: 2,
    quorum_kept: true,
    nodes: [],
    events: [
      { at_secs: 0, kind: "fault", node: "svc02" },
      fenced
        ? { at_secs: 10, kind: "power_off_start", node: "svc02" }
        : { at_secs: 22, kind: "recover", node: "svc02", to: "svc01", vms: ["db"] },
    ],
    vms: [
      {
        vm: "v1",
        name: "db",
        ha: true,
        node: "svc02",
        outcome: "moved",
        end_node: "svc01",
        down_secs: 25,
      },
    ],
    hidden_vms: 0,
    assumptions: {
      election_secs: 5,
      reelection_secs: 2,
      power_off_secs: 3,
      vm_start_secs: 3,
      node_boot_secs: 60,
      acpi_secs: 10,
      daemon_restart_secs: 7,
    },
    warnings: [],
  };
}

function simulate() {
  const seen: HaSimRequest[] = [];
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "1", leader: "1", members: [] }),
    ),
    http.post(apiUrl("/ha/simulate"), async ({ request }) => {
      const body = (await request.json()) as HaSimRequest;
      seen.push(body);
      return HttpResponse.json(answer(body));
    }),
  );
  return seen;
}

it("previews a power loss on a non-leader node and re-runs with a toggle", async () => {
  mockLists({ node: NODES });
  const seen = simulate();
  const { container } = renderPage(<HaPreviewPage />);
  const timeline = await screen.findByRole("list", { name: "Timeline" });
  expect(await within(timeline).findByText("db from svc02 start on svc01.")).toBeInTheDocument();
  expect(seen[0]).toEqual({ scenario: { kind: "power_loss", node: "svc02" }, overrides: {} });
  expect(screen.getByText("Started on svc01 (down 25 s)")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Power loss/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );

  await userEvent.selectOptions(
    screen.getByRole("combobox", { name: "Power fencing (failing node)" }),
    "on",
  );
  expect(
    await screen.findByText("The leader powers off svc02 (power fencing)."),
  ).toBeInTheDocument();
  expect(seen.at(-1)?.overrides).toEqual({ power_fencing: true });

  await userEvent.click(screen.getByRole("button", { name: /Short network cut/ }));
  await waitFor(() =>
    expect(seen.at(-1)?.scenario).toEqual({ kind: "link_cut", node: "svc02", back_after_secs: 5 }),
  );
  await expectNoAxeViolations(container);
});
