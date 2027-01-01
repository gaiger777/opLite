import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Vm } from "@/api/types";
import { formatTime } from "@/lib/format";
import { resetTasks } from "@/tasks/tasks";
import { hardware, NODE, pool, replicatedVm, snapshot, task, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmSnapshotDialog } from "@/vms/VmSnapshots";

afterEach(resetTasks);

function withDisk(v: Vm): Vm {
  return {
    ...v,
    spec: { ...v.spec, disks: [{ volume: "web-root", bus: "virtio-blk", boot_order: 1 }] },
  };
}

const web = withDisk(vm("web", "running"));
const base = snapshot("base", web, 1, {
  spec: { description: "fresh install", memory: true },
  status: { vmstate_bytes: 1536 * 1024 ** 2 },
});
const upgraded = snapshot("upgraded", web, 2, { spec: { parent: base.id, memory: true } });
const taking = snapshot("taking", web, 3, {
  spec: { parent: upgraded.id },
  status: { phase: "pending", created_at: null },
});
// 다른 VM의 스냅샷은 보이지 않는다.
const other = snapshot("other", vm("db", "stopped"), 4);

/** "스냅샷 찍기"에 붙은 빠른 카드(조각이 오면) */
async function openCard() {
  const card = await screen.findByRole("dialog", { name: "Take a snapshot of web" });
  await within(card).findByRole("form", { name: "Take a snapshot of web" });
  return card;
}

/** 이름 칸(지금 시각으로 채워 있다)을 바꾼다 */
async function name(card: HTMLElement, value: string) {
  await userEvent.clear(within(card).getByLabelText("Name"));
  await userEvent.type(within(card).getByLabelText("Name"), value);
}

function open(v: Vm, as = ADMIN) {
  return renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: `/vms/${v.name}?tab=snapshots`,
    as,
  });
}

it("shows the VM's snapshots as a tree with the current position", async () => {
  const at = { ...web, status: { ...web.status, snapshot: upgraded.id } };
  mockLists({
    vm: [at],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [taking, other, upgraded, base],
  });
  open(at);
  const table = await screen.findByRole("table", { name: "Snapshots" });
  await within(table).findByText("taking");
  const [, first, second, third] = within(table).getAllByRole("row") as [
    HTMLElement,
    HTMLElement,
    HTMLElement,
    HTMLElement,
  ];
  const rows = [first, second, third];
  // 깊이는 스크린 리더에 부모 이름으로 알리고, 이름과 "현재" 표시는 붙지 않는다.
  expect(rows.map((r) => within(r).getAllByRole("cell")[0]!.textContent)).toEqual([
    "base",
    "upgraded (after base) Current",
    "taking (after upgraded)",
  ]);
  expect(first).toHaveTextContent(formatTime(new Date(1_792_000_000 * 1000), "en"));
  expect(first).toHaveTextContent("Included (1.5 GiB)");
  expect(first).toHaveTextContent("fresh install");
  expect(second).toHaveTextContent("Included");
  expect(third).toHaveTextContent("No");
  // 만드는 중인 스냅샷은 되돌리거나 지울 수 없다.
  expect(third).toHaveTextContent("Creating");
  expect(within(third).getByRole("button", { name: "Revert to taking" })).toBeDisabled();
  expect(within(third).getByRole("button", { name: "Delete snapshot taking" })).toBeDisabled();
  expect(within(first).getByRole("button", { name: "Revert to base" })).toBeEnabled();
});

it("takes a memory snapshot of a running VM and follows its task", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "snapshot-create", web.id), { status: 202 });
    }),
  );
  open(web);
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  // 이름은 지금 시각으로 채워 있다(Enter 한 번이면 찍는다)
  expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toMatch(
    /^\d{8}-\d{4}$/,
  );
  expect(within(dialog).getByLabelText("Include memory")).toBeChecked();
  await name(dialog, "base");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(within(dialog).getByText("This VM already has a snapshot with this name.")).toBeVisible();

  await name(dialog, "before-upgrade");
  await userEvent.type(within(dialog).getByLabelText("Description"), "kernel 6.12");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Take snapshot before-upgrade of web")).toBeInTheDocument();
  expect(body).toEqual({ name: "before-upgrade", description: "kernel 6.12", memory: true });
});

it("takes only a disk snapshot of a VM whose hardware changed while running", async () => {
  const hot = {
    ...web,
    status: { ...web.status, hardware: hardware({ layout: { vcpus: 4 } }) },
  };
  mockLists({ vm: [hot], node: [NODE], volume: [volume("web-root", "local")] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${hot.id}/snapshots`), async ({ request }) => {
      body = await request.json();
      // 서버는 메모리 없는 스냅샷을 받는다.
      return HttpResponse.json(task("t1", "snapshot-create", hot.id), { status: 202 });
    }),
  );
  open(hot);
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  expect(within(dialog).queryByLabelText("Include memory")).not.toBeInTheDocument();
  expect(within(dialog).getByText(/so the snapshot holds only its disks/)).toBeInTheDocument();
  await name(dialog, "base");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Take snapshot base of web")).toBeInTheDocument();
  expect(body).toEqual({ name: "base", description: "", memory: false });
});

// 목록의 VM은 켤 때 모양이지만 서버가 거절하면(그 사이 핫플러그 Task가 생김 등) 서버의 까닭을 그대로 보인다.
it.each([
  [
    "snapshot_unsupported",
    'VM "web" has hardware changed while running or pending changes; restart it to take a snapshot with memory',
  ],
  [
    "vm_busy",
    'a hardware change of VM "web" is still being applied (task 01a1dbdf-0000-7000-8000-000000000001); try again when it finishes',
  ],
])("shows the server's reason for %s", async (code, message) => {
  mockLists({ vm: [web], node: [NODE], volume: [volume("web-root", "local")] });
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), () =>
      HttpResponse.json({ code, message }, { status: 409 }),
    ),
  );
  open(web);
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  expect(within(dialog).getByLabelText("Include memory")).toBeChecked();
  await name(dialog, "m");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await within(dialog).findByText(message)).toBeInTheDocument();
});

it("offers only a disk snapshot of a stopped VM", async () => {
  const off = withDisk(vm("web", "stopped"));
  mockLists({ vm: [off], node: [NODE], volume: [volume("web-root", "local")] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${off.id}/snapshots`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "snapshot-create", off.id), { status: 202 });
    }),
  );
  open(off);
  expect(await screen.findByText("No snapshots.")).toBeInTheDocument();
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  expect(within(dialog).queryByLabelText("Include memory")).not.toBeInTheDocument();
  await name(dialog, "base");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Take snapshot base of web")).toBeInTheDocument();
  expect(body).toEqual({ name: "base", description: "", memory: false });
  await waitFor(() => expect(screen.getByRole("button", { name: "Take snapshot" })).toHaveFocus());
});

it("takes only a disk snapshot of a running VM without disks", async () => {
  const diskless = vm("web", "running");
  mockLists({ vm: [diskless], node: [NODE], volume: [] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${diskless.id}/snapshots`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "snapshot-create", diskless.id), { status: 202 });
    }),
  );
  open(diskless);
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  expect(within(dialog).queryByLabelText("Include memory")).not.toBeInTheDocument();
  await name(dialog, "base");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Take snapshot base of web")).toBeInTheDocument();
  expect(body).toEqual({ name: "base", description: "", memory: false });
});

it("says why a snapshot cannot be taken before the volumes are read", async () => {
  mockLists({ vm: [web], node: [NODE], snapshot: [base] });
  server.use(
    http.get(apiUrl("/volumes"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  open(web);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
  expect(screen.getByRole("button", { name: "Take snapshot" })).toBeDisabled();
});

it("says why a VM with a raw disk cannot take snapshots", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [
      { ...volume("web-root", "local"), spec: { pool: "local", size_bytes: 1, format: "raw" } },
    ],
  });
  open(web);
  expect(
    await screen.findByText(
      "Only VMs whose disks are all qcow2, all in LVM-thin pools, all in ZFS pools, or all in Ceph RBD pools can take snapshots. web-root is raw.",
    ),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Take snapshot" })).not.toBeInTheDocument();
});

const fast = pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } });
const lv = (name: string) => {
  const v = volume(name, "fast");
  return { ...v, spec: { ...v.spec, format: "raw" as const } };
};

it("takes a running VM's snapshot of disks in LVM-thin pools without memory", async () => {
  mockLists({ vm: [web], node: [NODE], volume: [lv("web-root")], "storage-pool": [fast] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "snapshot-create", web.id), { status: 202 });
    }),
  );
  open(web);
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await openCard();
  // LV 스냅샷은 메모리를 담지 못한다(서버가 409).
  expect(within(dialog).queryByLabelText("Include memory")).not.toBeInTheDocument();
  expect(
    within(dialog).getByText(
      "Disks in LVM-thin, ZFS and Ceph RBD pools are saved without memory. A running VM pauses briefly while they are saved.",
    ),
  ).toBeVisible();
  await name(dialog, "base");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Take snapshot base of web")).toBeInTheDocument();
  expect(body).toEqual({ name: "base", description: "", memory: false });
});

it("does not promise memory in the schedule of a VM with disks in LVM-thin pools", async () => {
  const scheduled = {
    ...web,
    spec: { ...web.spec, snapshot_schedule: { every: "daily" as const, keep: 7, memory: true } },
  };
  mockLists({ vm: [scheduled], node: [NODE], volume: [lv("web-root")], "storage-pool": [fast] });
  open(scheduled);
  // 예약 작업이 이런 VM은 메모리 없이 찍는다.
  expect(await screen.findByText("Snapshot schedule: Daily, keep 7")).toBeInTheDocument();
  expect(screen.queryByText(/with memory/)).not.toBeInTheDocument();
});

it("says why a VM mixing snapshot methods cannot take snapshots", async () => {
  const both: Vm = {
    ...web,
    spec: {
      ...web.spec,
      disks: [
        { volume: "web-root", bus: "virtio-blk", boot_order: 1 },
        { volume: "web-data", bus: "virtio-blk", boot_order: null },
      ],
    },
  };
  mockLists({
    vm: [both],
    node: [NODE],
    volume: [volume("web-root", "local"), lv("web-data")],
    "storage-pool": [pool("local"), fast],
  });
  open(both);
  expect(
    await screen.findByText(
      "Only VMs whose disks are all qcow2, all in LVM-thin pools, all in ZFS pools, or all in Ceph RBD pools can take snapshots. This VM mixes them.",
    ),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Take snapshot" })).not.toBeInTheDocument();
});

it("says why a VM with disks in shared LVM pools cannot take snapshots", async () => {
  const shared = volume("web-root", "san");
  const scheduled = {
    ...web,
    spec: { ...web.spec, snapshot_schedule: { every: "daily" as const, keep: 7, memory: true } },
  };
  mockLists({
    vm: [scheduled],
    node: [NODE],
    volume: [{ ...shared, spec: { ...shared.spec, format: "raw" } }],
    "storage-pool": [pool("san", { backend: { kind: "lvm-shared", vg: "san" } })],
  });
  open(scheduled);
  // 공유 LVM 풀의 raw 디스크는 스냅샷이 없다(서버가 409) — qcow2로 복사하면 된다(계획 91).
  expect(
    await screen.findByText(
      "web-root is a raw disk in a shared LVM pool, which can't be snapshotted. Copy it to qcow2 (Volumes › Copy to qcow2) and attach the copy.",
    ),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Take snapshot" })).not.toBeInTheDocument();
  // 예약 요약은 메모리를 말하지 않는다.
  expect(screen.getByText("Snapshot schedule: Daily, keep 7")).toBeInTheDocument();
  expect(screen.queryByText(/with memory/)).not.toBeInTheDocument();
});

it("blocks taking snapshots of a replicated VM and says why", async () => {
  const replicated = replicatedVm("running");
  mockLists({
    vm: [replicated],
    node: [NODE],
    volume: [volume("web-root", "local")],
    "storage-pool": [pool("local")],
  });
  open(replicated);
  const button = await screen.findByRole("button", { name: "Take snapshot" });
  expect(button).toHaveAttribute("aria-disabled", "true");
  expect(button).toHaveAccessibleDescription(
    "This VM is replicated to other nodes. Replicas do not keep snapshots; remove the replication first.",
  );
  await userEvent.click(button);
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("says why a VM with disks in ZFS pools cannot revert to older snapshots", async () => {
  const tank = pool("tank", { backend: { kind: "zfs", dataset: "tank/opl" } });
  const zvol = volume("web-root", "tank");
  const stopped = withDisk(vm("web", "stopped"));
  const first = snapshot("first", stopped, 1);
  const second = snapshot("second", stopped, 2, { spec: { parent: first.id } });
  mockLists({
    vm: [stopped],
    node: [NODE],
    volume: [{ ...zvol, spec: { ...zvol.spec, format: "raw" } }],
    "storage-pool": [tank],
    snapshot: [first, second],
  });
  let reverted = false;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots/${first.id}/revert`), () => {
      reverted = true;
      return HttpResponse.json(task("t1", "snapshot-revert", web.id), { status: 202 });
    }),
  );
  open(stopped);
  // 가장 최근 스냅샷만 되돌릴 수 있고, 막힌 버튼은 이유를 알린다.
  const older = await screen.findByRole("button", { name: "Revert to first" });
  await waitFor(() =>
    expect(older).toHaveAccessibleDescription(
      "Disks in ZFS pools can only revert to their latest snapshot.",
    ),
  );
  expect(older).toHaveAttribute("aria-disabled", "true");
  // 이유는 줄을 바꿔 표를 넓히지 않는다.
  const reason = screen.getByText("Disks in ZFS pools can only revert to their latest snapshot.");
  expect(reason.parentElement).toHaveClass("whitespace-normal", "max-w-xs");
  await userEvent.click(older);
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  expect(reverted).toBe(false);
  const latest = screen.getByRole("button", { name: "Revert to second" });
  expect(latest).toBeEnabled();
  expect(latest).not.toHaveAttribute("aria-disabled");
});

it("says why snapshots wait while the VM is starting", async () => {
  const starting = withDisk(vm("web", "starting"));
  mockLists({
    vm: [starting],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [snapshot("base", starting, 1)],
  });
  open(starting);
  expect(
    await screen.findByText(
      "The VM is starting, stopping or migrating. Snapshots can be taken, reverted and deleted once it settles.",
    ),
  ).toBeVisible();
  expect(screen.getByRole("button", { name: "Take snapshot" })).toBeDisabled();
  expect(await screen.findByRole("button", { name: "Revert to base" })).toBeDisabled();
});

it("waits like the server while the VM has yet to start", async () => {
  // 켜려는데 아직 멈춰 있다(노드가 막 받았거나 내려갔다). 서버는 vm_busy로 거절한다.
  const pending = withDisk(vm("web", "stopped"));
  pending.spec.power = "running";
  mockLists({
    vm: [pending],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [snapshot("base", pending, 1)],
  });
  open(pending);
  expect(
    await screen.findByText(
      "The VM is starting, stopping or migrating. Snapshots can be taken, reverted and deleted once it settles.",
    ),
  ).toBeVisible();
  expect(screen.getByRole("button", { name: "Take snapshot" })).toBeDisabled();
  expect(await screen.findByRole("button", { name: "Revert to base" })).toBeDisabled();
});

it("reverts after warning that the current state is lost", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base, upgraded],
  });
  let reverted = false;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots/${upgraded.id}/revert`), () => {
      reverted = true;
      return HttpResponse.json(task("t1", "snapshot-revert", web.id), { status: 202 });
    }),
  );
  open(web);
  await userEvent.click(await screen.findByRole("button", { name: "Revert to upgraded" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Revert web to upgraded?" });
  expect(dialog).toHaveTextContent("The current state of web is lost.");
  expect(dialog).toHaveTextContent("resumes running from the saved memory");
  await userEvent.click(within(dialog).getByRole("button", { name: "Revert" }));
  expect(await screen.findByText("Revert web to upgraded")).toBeInTheDocument();
  expect(reverted).toBe(true);
  // 연 버튼으로 포커스가 돌아온다.
  const trigger = screen.getByRole("button", { name: "Revert to upgraded" });
  await waitFor(() => expect(trigger).toHaveFocus());
});

it("deletes a snapshot after confirming and shows why it could not", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base],
  });
  server.use(
    http.delete(apiUrl(`/vms/${web.id}/snapshots/${base.id}`), () =>
      HttpResponse.json({ code: "vm_busy", message: "busy" }, { status: 409 }),
    ),
  );
  open(web);
  await userEvent.click(await screen.findByRole("button", { name: "Delete snapshot base" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Delete snapshot base?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "Another operation on this VM (start, stop, snapshot, revert, clone or migration) is in progress. Try again when it has finished.",
  );

  server.use(
    http.delete(apiUrl(`/vms/${web.id}/snapshots/${base.id}`), () =>
      HttpResponse.json(task("t1", "snapshot-delete", web.id), { status: 202 }),
    ),
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Delete snapshot base of web")).toBeInTheDocument();
});

it("shows snapshots without actions to viewers", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base],
  });
  open(web, { ...ADMIN, role: "viewer" });
  expect(await screen.findByText("base")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Take snapshot" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Revert to base" })).not.toBeInTheDocument();
});

it("says why the snapshots could not be read", async () => {
  mockLists({ vm: [web], node: [NODE], volume: [volume("web-root", "local")] });
  server.use(
    http.get(apiUrl("/snapshots"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  open(web);
  const table = await screen.findByRole("table", { name: "Snapshots" });
  expect(
    await within(table).findByText("You do not have permission to do this."),
  ).toBeInTheDocument();
  // 목록을 모르면 이름이 겹치는지 모르므로 만들 수 없다.
  expect(screen.getByRole("button", { name: "Take snapshot" })).toBeDisabled();
});

it("shows the schedule, its last failure and the snapshots it took", async () => {
  const failure =
    'VM "web" is being snapshotted, reverted or cloned; try again when the task has finished';
  const scheduled = {
    ...web,
    spec: { ...web.spec, snapshot_schedule: { every: "daily" as const, keep: 7, memory: true } },
    status: { ...web.status, schedule_error: { code: "vm_busy", message: failure } },
  };
  const auto = snapshot("auto-20261027-0300", web, 5, { spec: { scheduled: true } });
  mockLists({
    vm: [scheduled],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base, auto],
  });
  open(scheduled);
  expect(
    await screen.findByText("Snapshot schedule: Daily, keep 7, with memory"),
  ).toBeInTheDocument();
  // 서버가 남긴 code를 예약 전용 문구로 번역해, 무엇의 실패인지와 함께 보인다. 서버 설명은 "자세히"로 뒤에(계획 77).
  const shown = screen.getByText("Last scheduled snapshot failed:").parentElement;
  expect(shown).toHaveTextContent(
    `Last scheduled snapshot failed: Skipped because the VM was busy; it will try again later. Details: ${failure}`,
  );
  expect(screen.getByRole("link", { name: "Change schedule" })).toHaveAttribute(
    "href",
    "/vms/web/edit?section=schedule",
  );
  const table = screen.getByRole("table", { name: "Snapshots" });
  await within(table).findByText("base");
  const cells = within(table)
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0]!.textContent);
  // 예약으로 만든 스냅샷만 표시한다.
  expect(cells).toEqual(["base", "auto-20261027-0300 Scheduled"]);
});

it("says there is no schedule and lets only writers change it", async () => {
  mockLists({ vm: [web], node: [NODE], volume: [volume("web-root", "local")], snapshot: [] });
  open(web, { ...ADMIN, role: "viewer" });
  expect(await screen.findByText("No snapshot schedule.")).toBeInTheDocument();
  expect(screen.queryByText("Last scheduled snapshot failed:")).not.toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Change schedule" })).not.toBeInTheDocument();
});

it.each([
  // 실패한 Task는 번역 뒤에 Task의 오류를 덧붙인다.
  ["task_failed", "no space left on device", "Task error: no space left on device"],
  // 예약 전용 문구에 서버의 설명(노드 이름)을 넣는다.
  [
    "node_offline",
    'node "node-a" holding VM "web" is offline',
    'Skipped because the VM\'s node is offline (node "node-a" holding VM "web" is offline).',
  ],
  // 예약 전용 문구가 없으면 오류 번역을 쓴다.
  [
    "snapshot_unsupported",
    "raw disks cannot be snapshotted",
    "Only VMs whose disks are all qcow2, all in LVM-thin pools, all in ZFS pools, or all in Ceph RBD pools can take snapshots. Snapshots of disks in LVM-thin, ZFS or Ceph RBD pools cannot include memory, and disks in ZFS pools can only revert to their latest snapshot.",
  ],
  // 번역이 없는 code(옛 문자열을 읽은 unknown 포함)는 서버의 설명을 그대로 보인다.
  ["unknown", "VM busy", "VM busy"],
  ["something_new", "a new failure", "a new failure"],
])("shows the schedule failure %s in the user's language", async (code, message, text) => {
  const failed = {
    ...web,
    spec: { ...web.spec, snapshot_schedule: { every: "hourly" as const, keep: 3, memory: false } },
    status: { ...web.status, schedule_error: { code, message } },
  };
  mockLists({ vm: [failed], node: [NODE], volume: [volume("web-root", "local")] });
  open(failed);
  const shown = (await screen.findByText("Last scheduled snapshot failed:")).parentElement;
  expect(shown).toHaveTextContent(`Last scheduled snapshot failed: ${text}`);
});

it("takes a snapshot with the time as its name in one Enter from outside the tab", async () => {
  mockLists({ vm: [web], node: [NODE], volume: [volume("web-root", "local")], snapshot: [] });
  let body: { name: string } | undefined;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), async ({ request }) => {
      body = (await request.json()) as { name: string };
      return HttpResponse.json(task("t1", "snapshot-create", web.id), { status: 202 });
    }),
  );
  const onClose = vi.fn();
  renderPage(<VmSnapshotDialog vm={web} onClose={onClose} />);
  const dialog = await screen.findByRole("dialog", { name: "Take a snapshot of web" });
  const field = await within(dialog).findByLabelText("Name");
  await waitFor(() => expect(field).toHaveFocus());
  const name = (field as HTMLInputElement).value;
  await userEvent.keyboard("{Enter}");
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(body).toEqual({ name, description: "", memory: true });
  expect(name).toMatch(/^\d{8}-\d{4}$/);
});

it("opens the page of the current snapshot, the newest at the end of a long list", async () => {
  const many = Array.from({ length: 25 }, (_, i) =>
    snapshot(`s${String(i).padStart(2, "0")}`, web, i + 1),
  );
  const at = { ...web, status: { ...web.status, snapshot: many.at(-1)!.id } };
  mockLists({
    vm: [at],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: many,
  });
  open(at);
  const table = await screen.findByRole("table", { name: "Snapshots" });
  expect(await within(table).findByText("s24")).toBeInTheDocument();
  expect(within(table).queryByText("s00")).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Previous" }));
  expect(within(table).getByText("s10")).toBeInTheDocument();
});
