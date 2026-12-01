import { screen, waitFor, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import { ForecastWidget } from "@/capacity/ForecastWidget";
import { DrainPreview, NodeFailurePanel } from "@/capacity/NodePanels";
import { expectNoAxeViolations } from "@/test/axe";
import { forecast, REPORT } from "@/test/capacity";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NODE_B = { ...NODE, id: "n2", name: "node-b" };

it("shows four capacity rows with when they fill up and the N+1 chip", async () => {
  server.use(
    http.get(apiUrl("/forecast"), () => HttpResponse.json(forecast())),
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
  );
  const { container } = renderPage(<ForecastWidget />);
  const card = await screen.findByRole("region", { name: "Capacity runway" });
  // CPU·메모리·가장 먼저 차는 풀(local)·vCPU 할당
  const meters = await within(card).findAllByRole("meter");
  expect(meters.map((m) => m.getAttribute("aria-label"))).toEqual([
    "Now CPU used",
    "Now Memory used",
    "Now Storage · local",
    "Now vCPUs allocated",
  ]);
  expect(card).toHaveTextContent("Not growing — no full date");
  expect(card).toHaveTextContent("Full in about 20 days · Dec 21 (Dec 15 – Jan 9)");
  expect(card).toHaveTextContent("Jan 10 at the earliest) · Low confidence");
  expect(
    within(card).getAllByRole("img", { name: /daily values for the last 28 days$/ }),
  ).toHaveLength(4);
  const chip = within(card).getByRole("link", {
    name: /^N\+1 short — 1 VM can't start if node-b fails/,
  });
  expect(chip).toHaveAttribute("href", "/capacity-planning?tab=ha");
  expect(within(card).getByRole("link", { name: "Capacity planning →" })).toHaveAttribute(
    "href",
    "/capacity-planning",
  );
  await expectNoAxeViolations(container);
});

it("says how many more days of data a new cluster needs", async () => {
  renderPage(<ForecastWidget />);
  const card = await screen.findByRole("region", { name: "Capacity runway" });
  expect(await within(card).findAllByText("Needs 7 more days of data")).toHaveLength(3);
  // 리더가 아직 계산하지 않았으면 칩이 없다
  expect(within(card).queryByRole("link", { name: /N\+1/ })).not.toBeInTheDocument();
});

it("asks a mixed-version cluster to upgrade instead of forecasting", async () => {
  server.use(
    http.get(apiUrl("/forecast"), () =>
      HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 }),
    ),
  );
  renderPage(<ForecastWidget />);
  expect(
    await screen.findByText("Upgrade every node to see capacity forecasts and HA readiness."),
  ).toBeVisible();
});

it("tells on the node page what happens if that node fails", async () => {
  mockLists({ node: [NODE, NODE_B] });
  server.use(http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)));
  const { container } = renderPage(<NodeFailurePanel node={NODE_B} />);
  const panel = await screen.findByRole("region", { name: "If this node fails" });
  expect(panel).toHaveTextContent("Short");
  expect(panel).toHaveTextContent("Of 3 HA VMs, 2 start elsewhere and 1 have nowhere to go.");
  expect(panel).toHaveTextContent("db1 — no node can run this VM");
  expect(
    within(panel).getByRole("link", { name: "Details in capacity planning →" }),
  ).toHaveAttribute("href", "/capacity-planning?tab=ha&node=node-b");
  await expectNoAxeViolations(container);
});

it("hides the node panel when the cluster cannot answer", async () => {
  let asked = 0;
  server.use(
    http.get(apiUrl("/ha/readiness"), () => {
      asked += 1;
      return HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 });
    }),
  );
  renderPage(<NodeFailurePanel node={NODE} />);
  await waitFor(() => expect(asked).toBe(1));
  await new Promise((r) => setTimeout(r, 20));
  expect(screen.queryByRole("region", { name: "If this node fails" })).not.toBeInTheDocument();
});

it("previews a drain with where VMs go and what stays", async () => {
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/simulate"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [
          {
            drain: {
              node: "node-a",
              moved: [{ vm: "v1", vm_name: "web1", to: "n2", to_name: "node-b" }],
              blocked: [{ vm_name: "db1", reason: "no other node can run it" }],
            },
          },
        ],
      });
    }),
  );
  renderPage(<DrainPreview node={NODE} />);
  expect(await screen.findByText("Moves 1 VM: web1 → node-b")).toBeVisible();
  expect(screen.getByText("db1")).toBeVisible();
  expect(bodies).toEqual([
    { steps: [{ drain: { node: "node-a" } }], readiness: false, use_load: true },
  ]);
});
