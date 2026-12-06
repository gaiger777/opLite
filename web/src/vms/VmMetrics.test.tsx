import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { history, NODE, vm } from "@/test/fixtures";
import { FLOW_NODE, flows, watch } from "@/test/flows";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";

const FIELDS = [
  "cpu",
  "mem_rss",
  "disk_read",
  "disk_write",
  "disk_read_iops",
  "disk_write_iops",
  "net_rx",
  "net_tx",
];

it("shows the VM's charts in the monitor tab after the overview", async () => {
  const web = vm("web", "running");
  const asked: { key: unknown; range: string | null }[] = [];
  mockLists({ vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), ({ request, params }) => {
      asked.push({ key: params.key, range: new URL(request.url).searchParams.get("range") });
      return HttpResponse.json(history(FIELDS, { approx: true }));
    }),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web" });
  const tabs = await screen.findAllByRole("tab");
  expect(tabs.map((tab) => tab.textContent).slice(0, 3)).toEqual([
    "Overview",
    "Monitor",
    "Hardware",
  ]);
  // 탭을 열기 전에는 묻지 않는다.
  expect(asked).toEqual([]);
  await user.click(screen.getByRole("tab", { name: "Monitor" }));
  const panel = screen.getByRole("tabpanel", { name: "Monitor" });
  expect(
    await within(panel).findByRole("img", { name: /^Memory, last 1 hour: Memory \(RSS\) average/ }),
  ).toBeInTheDocument();
  await user.click(within(panel).getByRole("button", { name: "Show Disk as a table" }));
  expect(within(panel).getByRole("table", { name: "Disk summary" })).toHaveTextContent(
    "SeriesAVGMAXMINp50 ≈p95 ≈Read20 B/s40 B/s5 B/s20 B/s38 B/sWrite",
  );
  await user.click(within(panel).getByRole("radio", { name: "1 year" }));
  expect(await within(panel).findByRole("img", { name: /^CPU, last 1 year:/ })).toBeInTheDocument();
  expect(router.state.location.search).toBe("?tab=monitor&range=year");
  expect(asked).toEqual([
    { key: web.id, range: "hour" },
    { key: web.id, range: "year" },
  ]);
});

it("shows the VM's flows as a third view when the cluster watches flows (plan 89-8)", async () => {
  const web = vm("web", "running");
  mockLists({ vm: [web], node: [FLOW_NODE] });
  const asked: URL[] = [];
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), () => HttpResponse.json(history(FIELDS))),
    http.get(apiUrl("/flow-watches"), () =>
      HttpResponse.json({
        revision: 1,
        // 이 VM을 덮는 관측만 띠에 센다
        items: [
          { ...watch("prod", 3), spec: { ...watch("prod", 3).spec, scope: { vms: [web.id] } } },
          watch("other", 1),
        ],
      }),
    ),
    http.get(apiUrl("/flows/live"), ({ request }) => {
      asked.push(new URL(request.url));
      return HttpResponse.json(
        flows([
          {
            vm: web.id,
            dir: "in",
            peer: "10.0.0.9/32",
            peer_ref: { kind: "vm_hidden" },
            proto: 6,
            port: 22,
            verdict: "deny",
            rule: "default-in",
            count: 5,
            first_ms: 0,
            last_ms: Date.now(),
          },
        ]),
      );
    }),
  );
  const user = userEvent.setup();
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=monitor" });
  const panel = await screen.findByRole("tabpanel", { name: "Monitor" });
  await user.click(await within(panel).findByRole("radio", { name: "Flows" }));
  const table = await within(panel).findByRole("table", { name: "Flows of web" });
  // 한 VM이라 VM 열이 없다
  expect(within(table).queryByRole("columnheader", { name: "VM" })).not.toBeInTheDocument();
  expect(await within(table).findByText("VM you cannot see")).toBeInTheDocument();
  expect(await within(panel).findByText("Watching: 1 — prod ends in 3 days")).toBeInTheDocument();
  expect(within(panel).getByRole("link", { name: "Open in Flows" })).toHaveAttribute(
    "href",
    `/flows?vm=${web.id}`,
  );
  expect(asked.at(-1)!.searchParams.get("vm")).toBe(web.id);
  await user.click(within(panel).getByRole("switch", { name: "Denied only" }));
  await vi.waitFor(() => expect(asked.at(-1)!.searchParams.get("verdict")).toBe("deny,would_deny"));
});

it("keeps the flows view hidden when a node does not know flows", async () => {
  const web = vm("web", "running");
  mockLists({ vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), () => HttpResponse.json(history(FIELDS))),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=monitor&view=flows" });
  const panel = await screen.findByRole("tabpanel", { name: "Monitor" });
  expect(await within(panel).findByRole("img", { name: /^CPU, last 1 hour/ })).toBeInTheDocument();
  expect(within(panel).queryByRole("radio", { name: "Flows" })).not.toBeInTheDocument();
});
