import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import { MonitorTab } from "@/lb/monitor/MonitorTab";
import type { LbMetrics } from "@/lb/monitor/monitor";
import { expectNoAxeViolations } from "@/test/axe";
import { lbView } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const LB = lbView("web-lb", {
  network: "t1",
  vip: "10.10.0.50",
  listeners: [{ protocol: "tcp", port: 80 }],
  autoscale: {
    enabled: true,
    source: "s",
    max_clones: 3,
    scale_out: { cpu_percent: 80, minutes: 5 },
    scale_in: { percent: 30, minutes: 10 },
  },
});
const cf = (...avg: number[]) => ({ avg, max: avg });
const METRICS: LbMetrics = {
  tier: "min1",
  step_ms: 60_000,
  start: 0,
  columns: { lb_new: { avg: [1, 3] }, lb_open: { avg: [2, 2] }, lb_in: { avg: [0, 0] } },
  autoscale: { lb_members: cf(1, 2), lb_cpu: cf(90, 95), lb_scale_out: cf(0, 1) },
  members: [
    {
      listener: "tcp/80",
      vm: "v",
      vm_name: "web",
      ip: "10.10.0.2",
      port: 8080,
      new: 3,
      open: 2,
      bytes_in: 1024,
      bytes_out: 2048,
    },
    { listener: "tcp/80", port: 8080, new: 1, open: 0, bytes_in: 0, bytes_out: 0 },
  ],
  unreachable: ["n2"],
  unsupported: [],
};

it("shows traffic, scaling and each target's share in the monitor tab", async () => {
  const user = userEvent.setup();
  mockLists({});
  server.use(
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items: [LB] })),
    http.get(apiUrl("/load-balancers/:key/metrics"), () => HttpResponse.json(METRICS)),
    http.get(apiUrl("/metrics/load-balancers"), () =>
      HttpResponse.json({ start: 0, step_ms: 60_000, items: { [LB.id]: [1, 3] } }),
    ),
  );
  const { container } = renderPage(<LoadBalancersPage />);
  await screen.findByRole("img", { name: /New connections per second of web-lb/ });
  await user.click(screen.getByRole("button", { name: "Open load balancer web-lb" }));
  await user.click(await screen.findByRole("tab", { name: "Monitor" }));

  const table = await screen.findByRole("table", { name: "Each target, last minute" });
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows[0]).toHaveTextContent("75%");
  expect(rows[0]).toHaveTextContent("web");
  expect(rows[1]).toHaveTextContent("A VM you cannot see");
  expect(screen.getByText(/did not answer is missing: n2/)).toBeInTheDocument();
  expect(screen.getByText(/scaled out 1 times/)).toBeInTheDocument();
  expect(screen.getByText(/Above the threshold for 2 min/)).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("adds requests, response codes, response time and failed TLS for the proxy mode only", async () => {
  mockLists({});
  const member = { listener: "tcp/443", ip: "10.10.0.2", port: 8080, open: 1, bytes_in: 0 };
  server.use(
    http.get(apiUrl("/load-balancers/:key/metrics"), () =>
      HttpResponse.json({
        ...METRICS,
        unreachable: [],
        autoscale: undefined,
        columns: {
          ...METRICS.columns,
          lb_requests: { avg: [8, 8] },
          lb_5xx: { avg: [0, 2] },
          lb_response_ms: { avg: [null, 12.5] },
          lb_tls_failed: { avg: [0, 0] },
        },
        members: [
          { ...member, new: 6, bytes_out: 0 },
          { ...member, rule: 2, new: 2, bytes_out: 0 },
        ],
      }),
    ),
  );
  const secure = lbView("secure", {
    network: "t1",
    proxy: {},
    listeners: [{ protocol: "tcp", port: 443, http: {}, tls: { certificates: [] } }],
  });
  const { container, unmount } = renderPage(<MonitorTab lb={secure} />);
  for (const name of ["Requests", "Response codes", "Response time", "Failed TLS connections"]) {
    expect(await screen.findByRole("heading", { name })).toBeInTheDocument();
  }
  const table = await screen.findByRole("table", { name: "Each target, last minute" });
  const rows = within(table).getAllByRole("row");
  expect(rows[0]).toHaveTextContent("Requests or connections/s");
  expect(rows[2]).toHaveTextContent("Rule 2");
  expect(screen.getByText(/never paths or contents/)).toBeInTheDocument();
  await expectNoAxeViolations(container);
  unmount();

  renderPage(<MonitorTab lb={LB} />);
  await screen.findByRole("heading", { name: "New connections" });
  expect(screen.queryByRole("heading", { name: "Requests" })).not.toBeInTheDocument();
});

it("does not say nothing was scaled when a node's record is missing", async () => {
  mockLists({});
  const metrics = (unreachable: string[]) =>
    server.use(
      http.get(apiUrl("/load-balancers/:key/metrics"), () =>
        HttpResponse.json({ ...METRICS, unreachable, autoscale: {} }),
      ),
    );
  metrics(["n2"]);
  const { unmount } = renderPage(<MonitorTab lb={LB} />);
  expect(await screen.findByText(/No scaling events in the records received/)).toBeInTheDocument();
  unmount();
  metrics([]);
  renderPage(<MonitorTab lb={LB} />);
  expect(await screen.findByText(/Nothing was scaled out or in/)).toBeInTheDocument();
});
