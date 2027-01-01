// 스냅샷 메뉴: 모든 VM의 스냅샷 목록과 동작, 여러 VM에 함께 두는 예약
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Vm } from "@/api/types";
import { specOf } from "@/snapshots/schedule";
import { SnapshotsPage } from "@/snapshots/SnapshotsPage";
import { browserOffset } from "@/backups/jobs";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, pool, snapshot, task, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(resetTasks);

const NODE = {
  ...NODE_FIXTURE,
  status: { ...NODE_FIXTURE.status, features: ["snapshot-time"] },
};
const withSpec = (v: Vm, spec: Partial<Vm["spec"]>): Vm => ({
  ...v,
  spec: { ...v.spec, ...spec },
});
const disk = (name: string): Partial<Vm["spec"]> => ({
  disks: [{ volume: name, bus: "virtio-blk", boot_order: 1 }],
});
const WEB = withSpec(vm("web", "running"), disk("web-root"));
const DB = withSpec(vm("db", "stopped"), {
  ...disk("db-root"),
  snapshot_schedule: { every: "daily", keep: 3, memory: false },
});
/** 공유 LVM raw 디스크 — 스냅샷을 만들 수 없다 */
const RAW = withSpec(vm("legacy", "stopped"), disk("legacy-root"));
const SHARED = pool("san", { backend: { kind: "lvm-shared", vg: "san" } });
const RAW_ROOT = volume("legacy-root", "san");
const MANUAL = snapshot("before-upgrade", WEB, 1, {
  spec: { description: "kernel 6.12" },
  status: { created_at: 1_792_000_000 },
});
const AUTO = snapshot("auto-20261015-1700", DB, 2, {
  spec: { scheduled: true },
  status: { created_at: 1_792_100_000 },
});

/** 무중단 이중화 VM — 예약도 스냅샷도 막힌다 */
const PAIR = withSpec(vm("pair", "running"), { ft: {} });

function serve(vms: Vm[] = [WEB, DB, RAW, PAIR]) {
  mockLists({
    node: [NODE],
    vm: vms,
    snapshot: [MANUAL, AUTO],
    "storage-pool": [pool("local"), SHARED],
    volume: [
      volume("web-root", "local"),
      volume("db-root", "local"),
      { ...RAW_ROOT, spec: { ...RAW_ROOT.spec, format: "raw" } },
    ],
  });
  const sent: { vm: string; schedule: unknown; match: string | null }[] = [];
  server.use(
    http.put(apiUrl("/vms/:key"), async ({ request, params }) => {
      const body = (await request.json()) as { spec: Vm["spec"] };
      const target = vms.find((v) => v.id === params.key)!;
      sent.push({
        vm: target.name,
        schedule: body.spec.snapshot_schedule,
        match: request.headers.get("If-Match"),
      });
      return HttpResponse.json(target);
    }),
  );
  return sent;
}

const open = (url = "/snapshots") => renderPage(<SnapshotsPage />, { path: "/snapshots", url });
const row = (name: string) => screen.getByText(name).closest("tr")!;

it("lists the snapshots of every VM, newest first, and reverts one", async () => {
  serve();
  const called: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/snapshots/:name/revert"), ({ params }) => {
      called.push(`${String(params.key)}/${String(params.name)}`);
      return HttpResponse.json(task("t1", "snapshot-revert", WEB.id), { status: 202 });
    }),
  );
  const { container } = open();
  await screen.findByText("before-upgrade");
  const names = screen.getAllByRole("row").slice(1);
  expect(names[0]).toHaveTextContent("auto-20261015-1700");
  expect(names[0]).toHaveTextContent("Scheduled");
  expect(names[1]).toHaveTextContent("kernel 6.12");
  expect(within(row("before-upgrade")).getByRole("link", { name: "web" })).toHaveAttribute(
    "href",
    "/vms/web?tab=snapshots",
  );
  await expectNoAxeViolations(container);

  await userEvent.click(
    within(row("before-upgrade")).getByRole("button", { name: /Revert.*before-upgrade/ }),
  );
  const dialog = await screen.findByRole("alertdialog", { name: "Revert web to before-upgrade?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Revert" }));
  await waitFor(() => expect(called).toEqual([`${WEB.id}/${MANUAL.id}`]));
});

it("tells scheduled snapshots from manual ones", async () => {
  serve();
  open("/snapshots?by=manual");
  await screen.findByText("before-upgrade");
  expect(screen.queryByText("auto-20261015-1700")).not.toBeInTheDocument();
});

it("takes a snapshot of the chosen VM without leaving the page", async () => {
  serve();
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl(`/vms/${WEB.id}/snapshots`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(task("t2", "snapshot-create", WEB.id), { status: 202 });
    }),
  );
  open();
  await screen.findByText("before-upgrade");
  await userEvent.click(screen.getByRole("button", { name: "Take snapshot" }));
  const select = await screen.findByLabelText("VM");
  expect(
    within(select).getByRole("option", { name: "pair — fault tolerance is on" }),
  ).toBeDisabled();
  await userEvent.selectOptions(select, "web");
  const form = await screen.findByRole("form", { name: "Take a snapshot of web" });
  await userEvent.click(within(form).getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(bodies).toHaveLength(1));
});

it("puts one schedule on several VMs and leaves out those that cannot take snapshots", async () => {
  const sent = serve();
  open("/snapshots?tab=schedules");
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("button", { name: "Add schedule" }));
  const sheet = await screen.findByRole("dialog", { name: "Snapshot schedule" });
  expect(
    await within(sheet).findByText(
      /^2 VMs that cannot have snapshots are left out: legacy\(disks without snapshot support\), pair\(fault tolerance is on\)$/,
    ),
  ).toBeVisible();
  expect(within(sheet).queryByRole("option", { name: /legacy/ })).not.toBeInTheDocument();

  // VM을 고르지 않으면 보내지 않는다
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(within(sheet).getByText("Choose at least one VM.")).toBeVisible();
  expect(sent).toEqual([]);

  await userEvent.click(within(sheet).getByRole("option", { name: /^web/ }));
  await userEvent.click(within(sheet).getByRole("option", { name: /^db/ }));
  await userEvent.selectOptions(within(sheet).getByLabelText("Take snapshots"), "weekly");
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(within(sheet).getByText("Choose at least one day.")).toBeVisible();
  await userEvent.click(within(sheet).getByRole("checkbox", { name: "Sun" }));
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sheet).not.toBeInTheDocument());
  const schedule = specOf(
    { every: "weekly", keep: "7", memory: false, at: "02:00", days: ["sun"] },
    browserOffset(),
  );
  expect(sent.sort((a, b) => a.vm.localeCompare(b.vm))).toEqual([
    { vm: "db", schedule, match: "1" },
    { vm: "web", schedule, match: "1" },
  ]);
});

it("keeps only the VMs that failed when some could not be saved", async () => {
  serve();
  server.use(
    http.put(apiUrl(`/vms/${DB.id}`), () =>
      HttpResponse.json({ code: "vm_busy", message: "VM db is busy" }, { status: 409 }),
    ),
  );
  open("/snapshots?tab=schedules");
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("button", { name: "Add schedule" }));
  const sheet = await screen.findByRole("dialog", { name: "Snapshot schedule" });
  await userEvent.click(await within(sheet).findByRole("option", { name: /^web/ }));
  await userEvent.click(within(sheet).getByRole("option", { name: /^db/ }));
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(await within(sheet).findByText(/^Applied to 1\. Not changed — db: /)).toBeVisible();
  expect(within(sheet).getByRole("option", { name: /^web/ })).toHaveAttribute(
    "aria-selected",
    "false",
  );
  expect(within(sheet).getByRole("option", { name: /^db/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

it("shows why the last run failed and deletes a schedule", async () => {
  const failed = {
    ...DB,
    status: { ...DB.status, schedule_error: { code: "vm_busy", message: "VM db is busy" } },
  };
  const sent = serve([WEB, failed]);
  const { container } = open("/snapshots?tab=schedules");
  const line = (await screen.findByRole("link", { name: "db" })).closest("tr")!;
  expect(line).toHaveTextContent("Last run failed");
  expect(line).toHaveTextContent("1 / 3");
  expect(screen.queryByRole("link", { name: "web" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);

  await userEvent.click(within(line).getByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete schedule" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete schedule" }));
  await waitFor(() => expect(sent).toEqual([{ vm: "db", schedule: null, match: "1" }]));
});

it("hides the time while an old node is in the cluster", async () => {
  serve();
  mockLists({
    node: [NODE_FIXTURE],
    vm: [WEB],
    volume: [volume("web-root", "local")],
    "storage-pool": [pool("local")],
  });
  open("/snapshots?tab=schedules");
  await userEvent.click(await screen.findByRole("button", { name: "Add schedule" }));
  const sheet = await screen.findByRole("dialog", { name: "Snapshot schedule" });
  expect(within(sheet).getByLabelText("Take snapshots")).toBeVisible();
  expect(within(sheet).queryByLabelText(/^Time/)).not.toBeInTheDocument();
});
