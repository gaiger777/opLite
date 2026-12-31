import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { history, NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { amounts, vmDetail, vmList, vmRow } from "@/test/usage";
import { UsagePage } from "@/usage/UsagePage";
import { VmUsageView } from "@/usage/VmUsageView";
import { VmDetailPage } from "@/vms/VmDetailPage";

const KEY = "019a0f3c-0000-7000-8009-000000000001";

/** `/usage/vms/{key}` 요청을 모으며 답한다 */
function serveVm(reply = () => vmDetail()) {
  const seen: URL[] = [];
  server.use(
    http.get(apiUrl("/usage/vms/:key"), ({ request }) => {
      seen.push(new URL(request.url));
      return HttpResponse.json(reply());
    }),
  );
  return seen;
}

function view() {
  mockLists({});
  return renderPage(<VmUsageView vmKey={KEY} period={{ id: "1w" }} />);
}

it("draws vCPU as stairs with the change marked: who, how and when (with the year)", async () => {
  const user = userEvent.setup();
  const seen = serveVm();
  view();
  const lane = await screen.findByRole("img", { name: /^vCPU: / });
  // 1 → 2 vCPU 3일째, 5일째부터 꺼짐(빗금)
  expect(lane.getAttribute("aria-label")).toBe(
    "vCPU: 1 vCPU from 2026-11-01 00:00 to 2026-11-03 00:00; " +
      "2 vCPU from 2026-11-03 00:00 to 2026-11-05 00:00; " +
      "2 vCPU (powered off) from 2026-11-05 00:00 to 2026-11-08 00:00",
  );
  expect(lane.querySelectorAll("[data-off]")).toHaveLength(1);
  const marker = screen.getByRole("button", {
    name: "Changed 2026-11-03 00:00: vCPU 1 → 2",
  });
  await user.click(marker);
  const card = await screen.findByRole("dialog", { name: "vCPU 1 → 2" });
  expect(card).toHaveTextContent("vCPU 1 → 2");
  expect(card).toHaveTextContent("When2026-11-03 00:00");
  expect(card).toHaveTextContent("Bykim");
  expect(card).toHaveTextContent("HowWeb UI");
  expect(card).toHaveTextContent("019a0f3c-0000-7000-800a-000000000001");
  // 지표와 같은 1주 → 날별 막대(설계 §10.4)
  expect(seen[0]!.searchParams.get("step")).toBe("day");
  expect(seen[0]!.searchParams.get("period")).toBe("1w");
});

it("shows a value pending for the next restart", async () => {
  serveVm();
  view();
  expect(
    await screen.findByRole("img", { name: "Memory on next restart: 4 GiB" }),
  ).toBeInTheDocument();
});

it("switches the network bars between packets and bytes, with exact values on hover", async () => {
  const user = userEvent.setup();
  serveVm();
  view();
  const bars = await screen.findByRole("img", { name: "Network (Packets), 7 intervals (Daily)" });
  const first = bars.querySelector("[data-bar='2026-11-01']")!;
  expect(first.getAttribute("title")).toContain(
    "Received 1,000 packets (1,000) · Sent 500 packets",
  );
  expect(screen.getByText(/Total received 28,000 packets \(28 MiB\)/)).toBeInTheDocument();
  await user.click(screen.getByRole("radio", { name: "Bytes" }));
  const bytes = screen.getByRole("img", { name: "Network (Bytes), 7 intervals (Daily)" });
  expect(bytes.querySelector("[data-bar='2026-11-01']")!.getAttribute("title")).toContain(
    "Received 1 MiB (1,048,576)",
  );
});

it("asks again with the bar step the user picks, and keeps steps that would be too many points off", async () => {
  const user = userEvent.setup();
  const seen = serveVm();
  view();
  await screen.findByRole("img", { name: /^Network/ });
  await user.click(screen.getByRole("radio", { name: "Hourly" }));
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("step")).toBe("hour"));
  const year = vmDetail({ from_ms: 0, until_ms: 365 * 86_400_000 });
  serveVm(() => year);
  mockLists({});
  renderPage(<VmUsageView vmKey={KEY} period={{ id: "1y" }} />);
  await waitFor(() => expect(screen.getAllByRole("radio", { name: "Hourly" })).toHaveLength(2));
  expect(screen.getAllByRole("radio", { name: "Hourly" })[1]).toBeDisabled();
});

it("has the CSV of this VM for the same period and a table view", async () => {
  const user = userEvent.setup();
  serveVm();
  view();
  const csv = await screen.findByRole("link", { name: "Download this VM's usage as CSV" });
  const url = new URL(csv.getAttribute("href")!, window.location.origin);
  expect(url.searchParams.get("kind")).toBe("vm");
  expect(url.searchParams.get("vm")).toBe(KEY);
  expect(url.searchParams.get("period")).toBe("1w");
  expect(url.searchParams.get("step")).toBe("day");
  await user.click(screen.getByText("Show as table"));
  const table = screen.getByRole("table", { name: "Allocation segments" });
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  // 누가 = kim, 무엇으로 = 웹 UI(한 칸에 둘을 다시 쓰지 않는다)
  const changed = within(table).getAllByRole("row")[2]!;
  expect(
    within(changed)
      .getAllByRole("cell")
      .map((c) => c.textContent)
      .slice(-2),
  ).toEqual(["kim", "Web UI"]);
  expect(screen.getByRole("table", { name: "Usage per interval" })).toBeInTheDocument();
});

it("toggles the monitor tab between metrics and usage in the address, and back returns", async () => {
  const user = userEvent.setup();
  const web = vm("web", "running");
  mockLists({ vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), () =>
      HttpResponse.json(history(["cpu", "mem_rss", "disk_read", "disk_write", "net_rx", "net_tx"])),
    ),
  );
  serveVm(() => vmDetail({ vm: web.id }));
  const { router } = renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web?tab=monitor",
  });
  const panel = await screen.findByRole("tabpanel", { name: "Monitor" });
  // 지표 보기의 네트워크 차트 머리에 이 기간의 합(장부)과 실제 창 풍선
  const totals = await within(panel).findByText(
    "This period: received 28 K packets · 28 MiB / sent 14 K packets · 28 KiB",
  );
  expect(totals.getAttribute("title")).toMatch(/^From the usage ledger, 2026-11-01 00:00 ~/);
  await user.click(within(panel).getByRole("radio", { name: "Usage" }));
  expect(router.state.location.search).toBe("?tab=monitor&view=usage");
  expect(await within(panel).findByRole("img", { name: /^vCPU: / })).toBeInTheDocument();
  await router.navigate(-1);
  await waitFor(() => expect(router.state.location.search).toBe("?tab=monitor"));
  await waitFor(() =>
    expect(within(panel).getByRole("radio", { name: "Metrics" })).toHaveAttribute(
      "data-state",
      "on",
    ),
  );
  expect(await within(panel).findByText(/^This period: received/)).toBeInTheDocument();
});

it("has no usage toggle or period totals on a server without metering", async () => {
  const web = vm("web", "running");
  mockLists({ vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), () =>
      HttpResponse.json(history(["cpu", "mem_rss", "disk_read", "disk_write", "net_rx", "net_tx"])),
    ),
  );
  // 기본 응답이 404 `metering_unavailable`(`test/server.ts`)
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=monitor" });
  const panel = await screen.findByRole("tabpanel", { name: "Monitor" });
  expect(
    await within(panel).findByRole("img", { name: /^Network, last 1 hour/ }),
  ).toBeInTheDocument();
  await waitFor(() => expect(within(panel).queryByRole("radio", { name: "Usage" })).toBeNull());
  expect(within(panel).queryByText(/This period: received/)).toBeNull();
});

it("opens a deleted VM's usage in a wide drawer from the usage table", async () => {
  const user = userEvent.setup();
  const old = vmRow("old-vm", { vm: KEY, deleted: true, ...amounts({ running_hours: 3 }) });
  mockLists({});
  server.use(http.get(apiUrl("/usage/vms"), () => HttpResponse.json(vmList([old]))));
  serveVm(() => vmDetail({ name: "old-vm", deleted: true }));
  const { router } = renderPage(<UsagePage />, { path: "/usage", url: "/usage?deleted=1" });
  await user.click(await screen.findByRole("button", { name: "old-vm" }));
  const drawer = await screen.findByRole("dialog", { name: "Usage of old-vm" });
  expect(router.state.location.search).toContain(`vm=${KEY}`);
  expect(await within(drawer).findByRole("img", { name: /^vCPU: / })).toBeInTheDocument();
  expect(within(drawer).getByText("A deleted VM — its usage stays in the ledger.")).toBeVisible();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(router.state.location.search).not.toContain("vm="));
});

it("keeps the usage toggle for a VM not in the ledger yet, and hides it on a server without the endpoint", async () => {
  const user = userEvent.setup();
  const web = vm("web", "running");
  mockLists({ vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vms/:key/metrics/history"), () =>
      HttpResponse.json(history(["cpu", "mem_rss", "disk_read", "disk_write", "net_rx", "net_tx"])),
    ),
    // 계량하는 서버에서 막 만든 VM — 장부에 아직 없다
    http.get(apiUrl("/usage/vms/:key"), () =>
      HttpResponse.json({ code: "not_found", message: `vm ${web.id} not found` }, { status: 404 }),
    ),
  );
  const first = renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=monitor" });
  const panel = await screen.findByRole("tabpanel", { name: "Monitor" });
  await user.click(await within(panel).findByRole("radio", { name: "Usage" }));
  expect(await within(panel).findByText("No usage in this period.")).toBeInTheDocument();
  first.unmount();
  // 끝점이 없는 옛 서버(`/api/` 밖으로 떨어진 404)
  server.use(
    http.get(apiUrl("/usage/vms/:key"), ({ request }) =>
      HttpResponse.json(
        { code: "not_found", message: `no API at ${new URL(request.url).pathname}` },
        { status: 404 },
      ),
    ),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=monitor" });
  const old = await screen.findByRole("tabpanel", { name: "Monitor" });
  await within(old).findByRole("img", { name: /^Network, last 1 hour/ });
  await waitFor(() => expect(within(old).queryByRole("radio", { name: "Usage" })).toBeNull());
});
