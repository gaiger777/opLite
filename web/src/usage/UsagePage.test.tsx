import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { Permissions } from "@/auth/permissions";
import { GROUPS, visibleItems } from "@/layout/nav";
import { vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { amounts, head, UNTIL, vmList, vmRow } from "@/test/usage";
import { browserZone, periodQuery, rangeFor } from "@/usage/api";
import { localInput } from "@/usage/UsagePeriodPicker";
import { UsagePage } from "@/usage/UsagePage";

const PROD = "019a0f3c-0000-7000-8007-000000000001";
const WEB_VM = vm("web-01", "running");
const DB_VM = vm("db-01", "running");

/** `/usage/vms` 요청을 모으며 `reply`로 답한다 */
function serveVms(reply: (url: URL) => object) {
  const seen: URL[] = [];
  server.use(
    http.get(apiUrl("/usage/vms"), ({ request }) => {
      const url = new URL(request.url);
      seen.push(url);
      return HttpResponse.json(reply(url));
    }),
  );
  return seen;
}

const web = vmRow("web-01", {
  vm: WEB_VM.id,
  folder_path: "/prod",
  folder: PROD,
  ...amounts({
    running_hours: 62.45,
    running_ms: 224_820_000,
    vcpu_hours_running: 124.9,
    vcpu_hours_allocated: 144.5,
    memory_gib_hours_running: 249.8,
    memory_gib_hours_allocated: 289,
    disk_gib_hours: 1248,
    net_rx_packets: 12_402_113,
    net_tx_packets: 9_104_552,
    net_rx_bytes: 3 * 1024 ** 3,
    net_tx_bytes: 1024 ** 3,
  }),
});
const db = vmRow("db-01", {
  vm: DB_VM.id,
  ...amounts({
    running_hours: 62.45,
    running_ms: 224_820_000,
    coverage: 0.95,
    quality: ["partial", "counter_reset"],
    vcpu_hours_running: 187.35,
  }),
});
const old = vmRow("old-vm", {
  vm: "019a0f3c-0000-7000-8009-000000000003",
  deleted: true,
  ...amounts({ running_hours: 12 }),
});

function page(url = "/usage") {
  mockLists({ vm: [WEB_VM, DB_VM] });
  return renderPage(<UsagePage />, { path: "/usage", url });
}

it("asks this month in the browser time zone and shows the window as absolute times with the year", async () => {
  const seen = serveVms(() => vmList([web, db]));
  page();
  const table = await screen.findByRole("table", { name: "By VM" });
  expect(await within(table).findByRole("link", { name: "web-01" })).toBeInTheDocument();
  expect(seen[0]!.searchParams.get("period")).toBe("this_month");
  expect(seen[0]!.searchParams.get("tz")).toBe(browserZone());
  expect(screen.getByText("2026-12-01 00:00 ~ 2026-12-03 14:27 (Asia/Seoul)")).toBeInTheDocument();
});

it("sends a custom period as from, until and tz", async () => {
  const user = userEvent.setup();
  const seen = serveVms(() => vmList([web]));
  page();
  await screen.findByRole("table", { name: "By VM" });
  await user.selectOptions(screen.getByLabelText("Period"), "custom");
  const from = new Date(2026, 10, 1, 9, 30).getTime();
  const until = new Date(2026, 10, 15, 18, 0).getTime();
  await user.clear(screen.getByLabelText("From"));
  await user.type(screen.getByLabelText("From"), localInput(from));
  await user.clear(screen.getByLabelText("Until"));
  await user.type(screen.getByLabelText("Until"), localInput(until));
  await user.click(screen.getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("period")).toBe("custom"));
  const last = seen.at(-1)!.searchParams;
  expect(last.get("from")).toBe(String(from));
  expect(last.get("until")).toBe(String(until));
  expect(last.get("tz")).toBe(browserZone());
});

it("rejects a custom period that ends before it starts", async () => {
  const user = userEvent.setup();
  serveVms(() => vmList([web]));
  page();
  await screen.findByRole("table", { name: "By VM" });
  await user.selectOptions(screen.getByLabelText("Period"), "custom");
  await user.clear(screen.getByLabelText("Until"));
  await user.type(screen.getByLabelText("Until"), "2020-01-01T00:00");
  expect(screen.getByRole("alert")).toHaveTextContent("The end must be after the start.");
  expect(screen.getByRole("button", { name: "Apply" })).toBeDisabled();
});

it("switches vCPU and memory columns between running and allocated", async () => {
  const user = userEvent.setup();
  serveVms(() => vmList([web]));
  page();
  const table = await screen.findByRole("table", { name: "By VM" });
  const row = (await within(table).findByRole("link", { name: "web-01" })).closest("tr")!;
  expect(within(table).getByRole("columnheader", { name: /vCPU-hours \(Running\)/ })).toBeVisible();
  expect(within(row).getByText("124.9")).toBeInTheDocument();
  await user.click(screen.getByRole("radio", { name: "Allocated" }));
  expect(
    await within(table).findByRole("columnheader", { name: /vCPU-hours \(Allocated\)/ }),
  ).toBeVisible();
  expect(within(row).getByText("144.5")).toBeInTheDocument();
  expect(within(row).getByText("289")).toBeInTheDocument();
});

it("shows what the basis means and says why both bases match when every VM ran all along", async () => {
  const hint = /^Running counts vCPU and memory only while the VM ran/;
  serveVms(() =>
    vmList([web], {
      totals: amounts({ vcpu_hours_running: 144.5, vcpu_hours_allocated: 144.5 }),
    }),
  );
  page();
  await screen.findByRole("table", { name: "By VM" });
  const note = screen.getByText(hint);
  expect(note).toBeVisible();
  await waitFor(() =>
    expect(note).toHaveTextContent(
      "Every VM ran for the whole period, so both bases show the same values.",
    ),
  );
  expect(screen.getByRole("radiogroup", { name: "Basis" })).toHaveAccessibleDescription(hint);
});

it("does not claim the bases match when VMs were stopped for a while", async () => {
  serveVms(() =>
    vmList([web], {
      totals: amounts({ vcpu_hours_running: 124.9, vcpu_hours_allocated: 144.5 }),
    }),
  );
  page();
  await screen.findByRole("table", { name: "By VM" });
  expect(screen.getByText(/^Running counts vCPU/)).not.toHaveTextContent("same values");
});

it("groups big numbers with the exact value in the tooltip, and a totals row under the table", async () => {
  serveVms(() =>
    vmList([web, db], {
      total_rows: 2,
      totals: amounts({ running_hours: 124.9, vcpu_hours_running: 312.25, running_ms: 1 }),
    }),
  );
  page();
  const table = await screen.findByRole("table", { name: "By VM" });
  const packets = await within(table).findByText("12.4 M");
  expect(packets).toHaveAttribute("title", "12,402,113");
  const foot = table.querySelector("tfoot")!;
  expect(within(foot).getByText("Total of 2 VMs")).toBeInTheDocument();
  expect(within(foot).getByText("312.3")).toHaveAttribute("title", "312.25");
});

it("warns when coverage is under 99 % and lists the quality flags", async () => {
  const user = userEvent.setup();
  serveVms(() => vmList([web, db]));
  page();
  const warn = await screen.findByRole("button", { name: "Coverage 95 % for db-01" });
  expect(warn).toHaveAttribute("data-coverage-low");
  await user.hover(warn);
  expect((await screen.findAllByText("Measured 95 % of the running time")).length).toBeGreaterThan(
    0,
  );
  expect(screen.getAllByText(/Part of the running time was not measured/).length).toBeGreaterThan(
    0,
  );
  // 덮음 100 %인 줄은 주의가 없다
  expect(screen.queryByRole("button", { name: /Coverage .* for web-01/ })).toBeNull();
});

it("tags deleted VMs and sends the folder chip and the include checks to the server", async () => {
  const user = userEvent.setup();
  mockLists({
    vm: [WEB_VM],
    folder: [
      {
        id: PROD,
        kind: "folder",
        revision: 1,
        labels: {},
        spec: { name: "prod", kind: "vm" },
        status: {},
      } as never,
    ],
  });
  const seen = serveVms((url) =>
    vmList(url.searchParams.get("include")?.includes("deleted") ? [web, old] : [web]),
  );
  renderPage(<UsagePage />, { path: "/usage", url: "/usage" });
  const table = await screen.findByRole("table", { name: "By VM" });
  await user.click(screen.getByRole("checkbox", { name: "Include deleted VMs" }));
  const row = (await within(table).findByText("old-vm")).closest("tr")!;
  expect(within(row).getByText("deleted")).toBeInTheDocument();
  // 지운 VM은 VM 상세로 가는 링크가 아니다
  expect(within(row).queryByRole("link")).toBeNull();
  expect(seen.at(-1)!.searchParams.get("include")).toBe("deleted");
  await user.click(screen.getByRole("checkbox", { name: "Include templates" }));
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("include")).toBe("deleted,templates"));
  await user.click(screen.getByRole("button", { name: "Filter by Folder" }));
  await user.click(await screen.findByRole("button", { name: "/prod" }));
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("folder")).toBe(PROD));
});

it("links a live VM to its monitor tab's usage view for the same span", async () => {
  serveVms(() => vmList([web]));
  page("/usage?period=prev_week");
  const link = await screen.findByRole("link", { name: "web-01" });
  expect(link).toHaveAttribute("href", "/vms/web-01?tab=monitor&view=usage&range=week");
  expect(rangeFor({ id: "1h" })).toBe("hour");
  expect(rangeFor({ id: "this_year" })).toBe("year");
});

it("exports exactly the query on screen", async () => {
  const user = userEvent.setup();
  serveVms(() => vmList([web]));
  page("/usage?period=prev_month&deleted=1&q=web");
  await screen.findByRole("table", { name: "By VM" });
  await user.click(screen.getByRole("button", { name: "Export this table" }));
  const csv = await screen.findByRole("menuitem", { name: "CSV" });
  const url = new URL(csv.getAttribute("href")!, window.location.origin);
  expect(url.pathname).toBe("/api/v1/usage/export");
  expect(Object.fromEntries(url.searchParams)).toEqual({
    kind: "vms",
    format: "csv",
    ...periodQuery({ id: "prev_month" }),
    q: "web",
    include: "deleted",
  });
  expect(screen.getByRole("menuitem", { name: "JSON" }).getAttribute("href")).toContain(
    "format=json",
  );
});

it("says how many segments in folders the user cannot see were left out", async () => {
  serveVms(() => vmList([web], { hidden_segments: 3 }));
  page();
  expect(
    await screen.findByText("3 segments in folders you cannot see are left out."),
  ).toBeInTheDocument();
  expect(screen.queryByText("db-01")).toBeNull();
});

it("notes that the current hour is included and not final", async () => {
  serveVms(() => vmList([web], { open: true }));
  page();
  expect(await screen.findByText("Includes the current hour — not final")).toBeInTheDocument();
});

it("explains an old or mixed-version cluster instead of a table", async () => {
  // 기본 응답(`test/server.ts`)이 404 `metering_unavailable`
  page();
  expect(
    await screen.findByText("Metering starts once every node is upgraded."),
  ).toBeInTheDocument();
  expect(screen.queryByRole("table")).toBeNull();
});

it("explains metering that has not started yet", async () => {
  serveVms(() => vmList([], { started_ms: undefined }));
  page();
  expect(await screen.findByText("Usage metering has not started yet")).toBeInTheDocument();
});

it("hides the menu entry while a node does not know metering", () => {
  const vms = GROUPS.find((g) => g.id === "vms")!;
  const admin = Permissions.fromRole("admin");
  const ids = (lacks?: (f: string) => boolean) =>
    visibleItems(vms, {
      has: admin.has.bind(admin),
      reads: admin.reads.bind(admin),
      anywhere: admin.anywhere.bind(admin),
      foldersAllowing: admin.foldersAllowing.bind(admin),
      lacks,
    }).map((i) => i.id);
  expect(ids()).toContain("usage");
  expect(ids((f) => f === "metering")).not.toContain("usage");
  expect(ids(() => false)).toEqual([
    "folders",
    "vms",
    "templates",
    "usage",
    "kubernetes",
    "media",
    "migrate",
  ]);
});

it("keeps the old rows while a new period loads (no flash of an empty table)", async () => {
  const user = userEvent.setup();
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  server.use(
    http.get(apiUrl("/usage/vms"), async ({ request }) => {
      if (new URL(request.url).searchParams.get("period") === "1d") {
        await gate;
        return HttpResponse.json(vmList([db], { from_ms: UNTIL - 86_400_000 }));
      }
      return HttpResponse.json(vmList([web]));
    }),
  );
  page();
  const table = await screen.findByRole("table", { name: "By VM" });
  await within(table).findByRole("link", { name: "web-01" });
  await user.selectOptions(screen.getByLabelText("Period"), "1d");
  // 새 답을 기다리는 동안 옛 줄이 그대로(스켈레톤·빈 표로 바뀌지 않음)
  expect(within(table).getByRole("link", { name: "web-01" })).toBeInTheDocument();
  release();
  expect(await within(table).findByRole("link", { name: "db-01" })).toBeInTheDocument();
});

it("shows folder rows as a tree with subfolders folded in", async () => {
  const user = userEvent.setup();
  server.use(
    http.get(apiUrl("/usage/folders"), () =>
      HttpResponse.json({
        ...head(),
        rows: [
          { ...amounts({ running_hours: 100 }), path: "/", deleted: false, vms: 3 },
          {
            ...amounts({ running_hours: 80 }),
            path: "/prod",
            folder: PROD,
            deleted: false,
            vms: 2,
          },
          {
            ...amounts({ running_hours: 30 }),
            path: "/prod/web",
            folder: "019a0f3c-0000-7000-8007-000000000002",
            deleted: false,
            vms: 1,
          },
          {
            ...amounts({ running_hours: 5 }),
            path: "/old",
            folder: "019a0f3c-0000-7000-8007-000000000003",
            deleted: true,
            vms: 1,
          },
        ],
      }),
    ),
  );
  page("/usage?tab=folders");
  const table = await screen.findByRole("table", { name: "By folder" });
  expect(await within(table).findByText("/ (all)")).toBeInTheDocument();
  expect(within(table).getByText("deleted folder")).toBeInTheDocument();
  expect(within(table).getByText("web")).toBeInTheDocument();
  await user.click(within(table).getByRole("button", { name: "Collapse prod" }));
  expect(within(table).queryByText("web")).toBeNull();
  expect(screen.getByText(/A VM that moved during the period is split/)).toBeInTheDocument();
});

it("lists unattached volumes with GiB-hours and a total summed before rounding", async () => {
  server.use(
    http.get(apiUrl("/usage/volumes"), ({ request }) => {
      expect(new URL(request.url).searchParams.get("attached")).toBe("false");
      return HttpResponse.json({
        ...head(),
        rows: [
          {
            volume: "019a0f3c-0000-7000-8002-000000000001",
            name: "spare",
            deleted: false,
            pool: { name: "local" },
            size_bytes: 10 * 1024 ** 3,
            // 0.0004 GiB·시간씩 둘 — 반올림한 값을 더하면 0, 합에서 한 번이면 0.001
            byte_ms: String(Math.round(0.0006 * 1024 ** 3 * 3_600_000)),
            gib_hours: 0.001,
            ms: 3_600_000,
          },
          {
            volume: "019a0f3c-0000-7000-8002-000000000002",
            name: "gone",
            deleted: true,
            pool: { name: "local" },
            size_bytes: 1024 ** 3,
            byte_ms: String(Math.round(0.0006 * 1024 ** 3 * 3_600_000)),
            gib_hours: 0.001,
            ms: 3_600_000,
          },
        ],
      });
    }),
  );
  page("/usage?tab=volumes");
  const table = await screen.findByRole("table", { name: "Unattached volumes" });
  expect(await within(table).findByText("10 GiB")).toBeInTheDocument();
  const foot = table.querySelector("tfoot")!;
  expect(within(foot).getByText("Total")).toBeInTheDocument();
  // 0.0006 + 0.0006 = 0.0012 → 0.001(합에서 한 번 반올림)
  expect(within(foot).getByText("0")).toHaveAttribute("title", "0.001");
});

it("keeps the filter row on an empty table so deleted VMs can be shown (87-7 e2e)", async () => {
  const user = userEvent.setup();
  const seen = serveVms((url) =>
    vmList(url.searchParams.get("include")?.includes("deleted") ? [old] : []),
  );
  page();
  const table = await screen.findByRole("table", { name: "By VM" });
  expect(await within(table).findByText("No VM usage in this period.")).toBeInTheDocument();
  await user.click(screen.getByRole("checkbox", { name: "Include deleted VMs" }));
  expect(await within(table).findByText("old-vm")).toBeInTheDocument();
  expect(seen.at(-1)!.searchParams.get("include")).toBe("deleted");
});
