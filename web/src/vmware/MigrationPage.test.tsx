import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { REFRESH_ON } from "@/api/live";
import { expectNoAxeViolations } from "@/test/axe";
import { vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { migration, migrationItem, vmwareSource } from "@/test/vmware";
import type { MigrationItem } from "@/vmware/api";
import { MigrationPage } from "@/vmware/MigrationPage";

afterEach(() => toast.dismiss());

const WAVE = migration("wave1", 1, {
  spec: {
    cutover: { shutdown: "guest", shutdown_timeout_s: 300, protect_source: true } as never,
  },
  status: { phase: "running", counts: { syncing: 1, copying: 1, done: 1 } },
});
const TARGET = vm("db01", "running");
const disk = (copied: number, delta?: number) => ({
  key: 2000,
  file: "[ds1] web01/web01-flat.vmdk",
  capacity_bytes: 4 * 1024 ** 3,
  copied_bytes: copied,
  rounds: delta === undefined ? 0 : 2,
  ...(delta === undefined ? {} : { last_delta_bytes: delta }),
});
const WEB = migrationItem("web01", 1, {
  state: "syncing",
  rounds: 2,
  estimate_s: 252,
  next_sync_at: 1_793_764_800,
  disks: [disk(4 * 1024 ** 3, 96 * 1024 ** 2)],
  history: [{ at: 1_793_761_200, event: "round 2: 96 MiB changed" }],
});
const APP = migrationItem("app01", 2, { state: "copying", disks: [disk(1024 ** 3)] });
const DB = migrationItem("db01", 3, {
  state: "done",
  rounds: 3,
  target_vm: TARGET.id,
  source: {
    vm: {
      name: "db01",
      vcpus: 2,
      cores_per_socket: 1,
      memory_mib: 4096,
      firmware: "bios",
      guest_os: "ubuntu64Guest",
      disks: [],
      nics: [],
    },
    host: "esx1.example.com",
    power: "powered-off",
  },
  source_changes: {
    annotation_added: true,
    nics_disconnected: [4000],
    old_annotation: "",
    powered_off_by_us: true,
  },
});

function setup(items: MigrationItem[] = [WEB, APP, DB], plan = WAVE) {
  mockLists({ vm: [TARGET] });
  const posted: { path: string; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/vmware-migrations/:key"), () => HttpResponse.json(plan)),
    http.get(apiUrl("/vmware-vms"), () => HttpResponse.json({ revision: 1, items })),
    http.get(apiUrl("/vmware-sources"), () =>
      HttpResponse.json({ revision: 1, items: [vmwareSource("vc1")] }),
    ),
    http.post(apiUrl("/vmware-vms/:key/:action"), async ({ request, params }) => {
      posted.push({
        path: `${String(params.key)}/${String(params.action)}`,
        body: await request.json().catch(() => null),
      });
      return HttpResponse.json({ item: items[0] });
    }),
  );
  return posted;
}

const open = (as = ADMIN) =>
  renderPage(<MigrationPage />, {
    path: "/vmware-migrations/:name",
    url: "/vmware-migrations/wave1",
    as,
  });

it("shows each VM's state, round, copy bar, last delta and estimated downtime", async () => {
  setup();
  const { container } = open();
  const table = await screen.findByRole("table", { name: "wave1" });
  const web = await within(table).findByRole("row", { name: /web01/ });
  expect(web).toHaveTextContent("Syncing");
  expect(web).toHaveTextContent("96 MiB");
  expect(web).toHaveTextContent("4m 12s");
  const app = within(table).getByRole("row", { name: /app01/ });
  expect(within(app).getByRole("progressbar", { name: "Copy of app01" })).toHaveAttribute(
    "aria-valuenow",
    "25",
  );
  expect(within(table).getByRole("row", { name: /db01/ })).toHaveTextContent("Done");
  expect(within(table).getByRole("link", { name: "db01" })).toHaveAttribute("href", "/vms/db01");
  expect(screen.getByText("Warm migration from vc1")).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("follows watch events: the item list is read again", async () => {
  setup();
  const { queryClient } = open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await within(table).findByRole("row", { name: /web01/ });
  // `LiveProvider`는 vmware-vm 사건이 오면 이 키를 다시 읽는다.
  expect(REFRESH_ON["vmware-vm"]).toEqual([["vmware-vms"]]);
  server.use(
    http.get(apiUrl("/vmware-vms"), () =>
      HttpResponse.json({
        revision: 2,
        items: [
          {
            ...WEB,
            revision: 2,
            status: { ...WEB.status, state: "cutting-over", cutover_step: "final-sync" },
          },
          APP,
          DB,
        ],
      }),
    ),
  );
  await act(() => queryClient.invalidateQueries({ queryKey: REFRESH_ON["vmware-vm"]![0] }));
  await waitFor(() =>
    expect(within(table).getByRole("row", { name: /web01/ })).toHaveTextContent(
      "Cutting over: final sync",
    ),
  );
});

it("cuts over the chosen VMs after showing the downtime and what happens to the source", async () => {
  const user = userEvent.setup();
  const posted = setup();
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await user.click(await within(table).findByRole("checkbox", { name: "Select web01" }));
  await user.click(screen.getByRole("button", { name: "Cut over" }));
  const dialog = screen.getByRole("alertdialog", { name: "Cut over 1 VM?" });
  expect(dialog).toHaveTextContent("about 4m 12s down · last delta 96 MiB");
  expect(dialog).toHaveTextContent("shut down through VMware Tools (waits up to 300 s)");
  expect(dialog).toHaveTextContent("Source NICs stay disconnected at power-on");
  await user.click(within(dialog).getByRole("button", { name: "Cut over" }));
  await waitFor(() => expect(posted).toEqual([{ path: `${WEB.id}/cutover`, body: null }]));
});

it("cannot cut over a VM that is still copying", async () => {
  const user = userEvent.setup();
  setup();
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await user.click(await within(table).findByRole("checkbox", { name: "Select app01" }));
  expect(screen.getByRole("button", { name: "Cut over" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
});

it("reverts a cut-over VM only after its name is typed", async () => {
  const user = userEvent.setup();
  const posted = setup();
  open();
  await user.click(await screen.findByRole("button", { name: "Open db01" }));
  const sheet = screen.getByRole("dialog", { name: "db01" });
  expect(sheet).toHaveTextContent("Disconnected at power-on (protected)");
  await user.click(within(sheet).getByRole("button", { name: "Revert…" }));
  const dialog = screen.getByRole("alertdialog", { name: "Revert db01?" });
  expect(dialog).toHaveTextContent(
    "Data written on the new VM since the cutover is not copied back.",
  );
  const confirm = within(dialog).getByRole("button", { name: "Revert" });
  expect(confirm).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox"), "db01");
  await user.click(confirm);
  await waitFor(() =>
    expect(posted).toEqual([{ path: `${DB.id}/revert`, body: { confirm: "db01" } }]),
  );
});

it("shows the measured downtime of a cut-over VM in the table and the drawer", async () => {
  const user = userEvent.setup();
  const done = migrationItem("db01", 3, {
    ...DB.status,
    cutover_requested_at: 1_793_761_000,
    source_stopped_at: 1_793_761_010,
    downtime_s: 252,
    history: [{ at: 1_793_761_262, event: "cut over; downtime 4m12s" }],
  });
  setup([done]);
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  expect(await within(table).findByRole("row", { name: /db01/ })).toHaveTextContent(
    "4m 12s (actual)",
  );
  await user.click(screen.getByRole("button", { name: "Open db01" }));
  const sheet = screen.getByRole("dialog", { name: "db01" });
  expect(sheet).toHaveTextContent("Downtime4m 12s");
  expect(sheet).toHaveTextContent("Source stopped");
  expect(sheet).toHaveTextContent("Cutover requested");
  expect(within(sheet).getByText("cut over; downtime 4m12s")).toBeInTheDocument();
});

it("cuts over a rolled-back VM again", async () => {
  const user = userEvent.setup();
  const back = migrationItem("web01", 1, { ...WEB.status, state: "rolled-back" });
  const posted = setup([back]);
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await user.click(await within(table).findByRole("checkbox", { name: "Select web01" }));
  await user.click(screen.getByRole("button", { name: "Cut over" }));
  const dialog = screen.getByRole("alertdialog", { name: "Cut over 1 VM?" });
  await user.click(within(dialog).getByRole("button", { name: "Cut over" }));
  await waitFor(() => expect(posted).toEqual([{ path: `${back.id}/cutover`, body: null }]));
});

it("shows why the server blocked a cutover with the problems it found", async () => {
  const user = userEvent.setup();
  setup([WEB]);
  server.use(
    http.post(apiUrl("/vmware-vms/:key/cutover"), () =>
      HttpResponse.json(
        {
          code: "preflight_blocked",
          message: 'vmware-vm "wave1-web01" cannot be cut over: user_snapshots: …',
          details: {
            problems: [
              {
                at: "source",
                code: "user_snapshots",
                level: "error",
                message: "web01 has 1 snapshot; remove it first",
              },
            ],
          },
        },
        { status: 409 },
      ),
    ),
  );
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await user.click(await within(table).findByRole("checkbox", { name: "Select web01" }));
  await user.click(screen.getByRole("button", { name: "Cut over" }));
  const dialog = screen.getByRole("alertdialog", { name: "Cut over 1 VM?" });
  await user.click(within(dialog).getByRole("button", { name: "Cut over" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "web01: The source VM cannot be cut over now: source: web01 has 1 snapshot; remove it first",
  );
});

it("sends the current name of a renamed target VM when reverting", async () => {
  const user = userEvent.setup();
  const posted = setup();
  mockLists({ vm: [{ ...TARGET, name: "db01-new" }] });
  open();
  await user.click(await screen.findByRole("button", { name: "Open db01" }));
  await user.click(
    within(screen.getByRole("dialog", { name: "db01" })).getByRole("button", { name: "Revert…" }),
  );
  const dialog = screen.getByRole("alertdialog", { name: "Revert db01-new?" });
  await user.type(within(dialog).getByRole("textbox"), "db01-new");
  await user.click(within(dialog).getByRole("button", { name: "Revert" }));
  await waitFor(() =>
    expect(posted).toEqual([{ path: `${DB.id}/revert`, body: { confirm: "db01-new" } }]),
  );
});

it("shows the manual steps of a failed rollback and retries the rollback", async () => {
  const user = userEvent.setup();
  const stuck = migrationItem("web01", 1, {
    state: "failed",
    cutover_step: "creating-vm",
    error:
      'rollback failed: PowerOn: timeout. By hand: stop and delete Orbivisor VM "web01", then power on web01 in vCenter',
  });
  const posted = setup([stuck]);
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  const row = await within(table).findByRole("row", { name: /web01/ });
  expect(row).toHaveTextContent("Rollback failed: creating the VM");
  // 오류 글은 자르지 않고 글로 보인다(마우스를 올려야 보이는 title이 아니다 — 계획 77-1 리뷰 I5).
  const error = within(row).getByText(/power on web01 in vCenter/);
  expect(error).toBeVisible();
  expect(error.closest("[title]")).toBeNull();
  await user.click(screen.getByRole("button", { name: "Open web01" }));
  const sheet = screen.getByRole("dialog", { name: "web01" });
  const alert = within(sheet).getByRole("alert");
  expect(alert).toHaveTextContent("The automatic rollback failed. Do these steps by hand");
  expect(alert).toHaveTextContent("power on web01 in vCenter");
  await user.click(within(sheet).getByRole("button", { name: "Retry rollback" }));
  await waitFor(() => expect(posted).toEqual([{ path: `${stuck.id}/retry`, body: null }]));
});

it("shows history, disks and the round in the drawer and retries a failed VM", async () => {
  const user = userEvent.setup();
  const failed = migrationItem("old01", 4, { state: "failed", error: "vmware_stall: no progress" });
  const posted = setup([WEB, failed]);
  open();
  await user.click(await screen.findByRole("button", { name: "Open web01" }));
  const sheet = screen.getByRole("dialog", { name: "web01" });
  expect(within(sheet).getByText("round 2: 96 MiB changed")).toBeInTheDocument();
  expect(within(sheet).getByRole("table", { name: "Disks" })).toHaveTextContent(
    "[ds1] web01/web01-flat.vmdk",
  );
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Open old01" }));
  const other = screen.getByRole("dialog", { name: "old01" });
  expect(within(other).getByRole("alert")).toHaveTextContent("vmware_stall: no progress");
  await user.click(within(other).getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(posted).toEqual([{ path: `${failed.id}/retry`, body: null }]));
});

it("reads items as the server sends them, without the empty lists and zero counts", async () => {
  const user = userEvent.setup();
  // 서버는 빈 목록·0·false·빈 원본 변경을 보내지 않는다(serde skip — 브라우저 E2E가 잡은 깨짐).
  const bare = { ...migrationItem("new01", 5), status: { state: "pending" } } as MigrationItem;
  setup([bare]);
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  expect(await within(table).findByRole("row", { name: /new01/ })).toHaveTextContent("Waiting");
  await user.click(screen.getByRole("button", { name: "Open new01" }));
  expect(screen.getByRole("dialog", { name: "new01" })).toHaveTextContent("Rounds0");
});

it("shows no actions to users who may not create VMs", async () => {
  setup();
  open({ ...ADMIN, role: "viewer" });
  const table = await screen.findByRole("table", { name: "wave1" });
  await within(table).findByRole("row", { name: /web01/ });
  expect(within(table).queryByRole("checkbox")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Pause" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Cut over" })).not.toBeInTheDocument();
  await userEvent.setup().click(screen.getByRole("button", { name: "Open db01" }));
  expect(screen.queryByRole("button", { name: "Revert…" })).not.toBeInTheDocument();
});

it("marks a warm VM whose sync stopped and offers Retry to continue it", async () => {
  const user = userEvent.setup();
  // stop_after_days가 지나면 `syncing`인 채로 다음 동기화가 없다 — 서버의 다시 하기가 잇는다.
  const stopped = migrationItem("old01", 4, {
    state: "syncing",
    rounds: 9,
    warnings: ["synchronization stopped after 14 days without cutover (retry to continue)"],
  });
  const posted = setup([WEB, stopped]);
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  expect(await within(table).findByRole("row", { name: /old01/ })).toHaveTextContent(
    "Sync stopped",
  );
  expect(within(table).getByRole("row", { name: /web01/ })).not.toHaveTextContent("Sync stopped");
  // 도는 동기화에는 다시 하기가 없다(서버가 409로 답한다).
  await user.click(screen.getByRole("button", { name: "Open web01" }));
  expect(
    within(screen.getByRole("dialog", { name: "web01" })).queryByRole("button", { name: "Retry" }),
  ).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Open old01" }));
  await user.click(
    within(screen.getByRole("dialog", { name: "old01" })).getByRole("button", { name: "Retry" }),
  );
  await waitFor(() => expect(posted).toEqual([{ path: `${stopped.id}/retry`, body: null }]));
});

it("cancels every chosen VM even if one fails, then reads the list again", async () => {
  const user = userEvent.setup();
  const posted = setup([WEB, APP]);
  let reads = 0;
  server.use(
    http.get(apiUrl("/vmware-vms"), () => {
      reads++;
      return HttpResponse.json({ revision: 1, items: [WEB, APP] });
    }),
    http.post(apiUrl("/vmware-vms/:key/cancel"), ({ params }) => {
      posted.push({ path: `${String(params.key)}/cancel`, body: null });
      return params.key === APP.id
        ? HttpResponse.json(
            { code: "vmware_vm_state", message: "app01 is finished" },
            { status: 409 },
          )
        : HttpResponse.json({ item: WEB });
    }),
  );
  open();
  const table = await screen.findByRole("table", { name: "wave1" });
  await within(table).findByRole("row", { name: /web01/ });
  await user.click(within(table).getByRole("checkbox", { name: "Select app01" }));
  await user.click(within(table).getByRole("checkbox", { name: "Select web01" }));
  const before = reads;
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  // 확인 단추(뒤쪽) — 앞쪽 "Cancel"은 대화상자를 닫는다.
  const confirm = within(screen.getByRole("alertdialog")).getAllByRole("button", {
    name: "Cancel",
  });
  await user.click(confirm[confirm.length - 1]!);
  // 표 차례(app01 먼저)대로 — app01이 실패해도 web01은 취소한다.
  await waitFor(() =>
    expect(posted.map((p) => p.path)).toEqual([`${APP.id}/cancel`, `${WEB.id}/cancel`]),
  );
  expect(await screen.findByText(/app01 is finished/)).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  expect(reads).toBeGreaterThan(before);
  // 취소한 것은 고른 것에서 빠지고, 실패한 것은 남는다.
  expect(within(table).getByRole("checkbox", { name: "Select web01" })).not.toBeChecked();
  expect(within(table).getByRole("checkbox", { name: "Select app01" })).toBeChecked();
});

/** 루트 `vm.create`는 있고 대상 폴더(루트)에 `vm.power`가 없는 사용자 */
function withoutPower() {
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.read", "vm.create"],
        root_contents: ["system.read", "cluster.read", "vm.create"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
}

it("offers rollback retry and cancel of power-touching VMs only with vm.power on the target folder", async () => {
  // 서버의 `retry_item`·`cancel_item`·`cancel_migration`은 이런 항목에 대상 폴더 vm.create + vm.power를 본다(리뷰 2).
  const user = userEvent.setup();
  const stuck = migrationItem("web01", 1, { state: "failed", cutover_step: "creating-vm" });
  const failed = migrationItem("old01", 4, { state: "failed", error: "vmware_stall: no progress" });
  setup([stuck, failed]);
  withoutPower();
  open();
  await user.click(await screen.findByRole("button", { name: "Open web01" }));
  const sheet = screen.getByRole("dialog", { name: "web01" });
  expect(within(sheet).queryByRole("button", { name: "Retry rollback" })).not.toBeInTheDocument();
  expect(within(sheet).queryByRole("button", { name: "Cancel" })).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  // 전원을 다루지 않는 실패 항목은 루트 vm.create로 된다
  await user.click(screen.getByRole("button", { name: "Open old01" }));
  const other = screen.getByRole("dialog", { name: "old01" });
  expect(within(other).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  expect(within(other).getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  // 고른 것에 전원을 다루는 항목이 있으면 일괄 취소도, 계획 취소도 없다
  await user.click(screen.getByRole("checkbox", { name: "Select web01" }));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Cancel migration" })).not.toBeInTheDocument();
});

it("offers plan cancel without vm.power when no unfinished VM touches power", async () => {
  setup([WEB, APP, DB]);
  withoutPower();
  open();
  await screen.findByRole("table", { name: "wave1" });
  // db01은 done이라 서버가 건너뛴다
  expect(await screen.findByRole("button", { name: "Cancel migration" })).toBeInTheDocument();
});

it("tells what to do with cut-over VMs that a cancelled plan still holds", async () => {
  const user = userEvent.setup();
  const cancelled = migration("wave1", 1, {
    status: { phase: "cancelled", counts: { done: 1, cancelled: 1 } },
  });
  setup([DB, migrationItem("app01", 2, { state: "cancelled" })], cancelled);
  server.use(
    http.delete(apiUrl("/vmware-migrations/:key"), () =>
      HttpResponse.json(
        {
          code: "migration_active",
          message: 'vmware-migration "wave1" is cancelled and db01 is done; cancel it first',
        },
        { status: 409 },
      ),
    ),
  );
  open();
  expect(
    await screen.findByText(
      "1 VM is cut over but not finished. Finalize or revert it before you delete this migration.",
    ),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Delete" }));
  const dialog = screen.getByRole("alertdialog");
  await user.type(within(dialog).getByRole("textbox"), "wave1");
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "Some VMs are not finished. Finalize or revert cut-over VMs and cancel the others, then delete the migration.",
  );
});

it("says in the cancel dialog that cut-over VMs stay to be finalized or reverted", async () => {
  const user = userEvent.setup();
  setup();
  open();
  await user.click(await screen.findByRole("button", { name: "Cancel migration" }));
  expect(screen.getByRole("alertdialog")).toHaveTextContent(
    "VMs already cut over (or cutting over) stay; finalize or revert them afterwards.",
  );
});

it("downloads the report and retries every failed VM at once", async () => {
  const user = userEvent.setup();
  const failed = migrationItem("old01", 4, { state: "failed", error: "boom" });
  setup([WEB, failed]);
  let retried = 0;
  server.use(
    http.post(apiUrl("/vmware-migrations/:key/actions/retry-failed"), () => {
      retried += 1;
      return HttpResponse.json({ retried: ["old01"], skipped: [] });
    }),
  );
  open();
  const report = await screen.findByRole("link", { name: "Report (CSV)" });
  expect(report).toHaveAttribute("href", `/api/v1/vmware-migrations/${WAVE.id}/report?format=csv`);
  await user.click(await screen.findByRole("button", { name: "Retry 1 failed" }));
  await waitFor(() => expect(retried).toBe(1));
  expect(await screen.findByText("Retrying 1 VM(s); 0 skipped.")).toBeInTheDocument();
});

it("offers no bulk retry when nothing failed", async () => {
  setup();
  open();
  await screen.findByRole("button", { name: "Open web01" });
  expect(screen.getByRole("link", { name: "Report (CSV)" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Retry \d+ failed/ })).not.toBeInTheDocument();
});
