import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Principal, StoragePool, Vm } from "@/api/types";
import { SharesPage } from "@/shares/SharesPage";
import {
  attachErrors,
  managedFs,
  mountCommand,
  type SharedFolder,
  shareErrors,
  shareLimits,
  shareState,
  tagFor,
  usersOf,
  type VmShare,
  vmShareRows,
} from "@/shares/shares";
import VmSharesSection from "@/shares/VmSharesSection";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, pool, task, vm as makeVm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const GIB = 1024 ** 3;
const NODE = {
  ...NODE_FIXTURE,
  status: { ...NODE_FIXTURE.status, features: ["shared-folders"] },
};
const FILES = pool("files", { backend: { kind: "cephfs", fs: "files", user: "orbivisor-fs-1" } });
const NAS = pool("nas", { backend: { kind: "nfs", server: "10.0.0.5", export: "/e" } });
const LOCAL = pool("local");

function share(
  name: string,
  spec: Partial<SharedFolder["spec"]> = {},
  status: Partial<SharedFolder["status"]> = {},
): SharedFolder {
  return {
    id: `019a0f3c-0000-7000-8002-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 7,
    labels: {},
    spec: { pool: "files", ...spec },
    status: { ready: true, deleting: false, ...status },
  } as SharedFolder;
}

function vm(name: string, shares: VmShare[], running?: VmShare[], failed: string[] = []): Vm {
  const v = makeVm(name, running ? "running" : "stopped");
  const hardware = running && { ...v.status.hardware, shares: running };
  return {
    ...v,
    spec: { ...v.spec, shares },
    status: { ...v.status, hardware, failed_shares: failed },
  } as Vm;
}

const DOCS: VmShare = { share: "docs", tag: "docs" };

/** 목록을 주고, 보낸 요청(경로·If-Match·본문)을 모은다 */
function serve(items: SharedFolder[], vms: Vm[], pools: StoragePool[] = [FILES, NAS, LOCAL]) {
  mockLists({ vm: vms, node: [NODE], "storage-pool": pools, folder: [] });
  const sent: { call: string; match: string | null; body: unknown }[] = [];
  const record = async ({ request }: { request: Request }) => {
    const text = await request.text();
    sent.push({
      call: `${request.method} ${new URL(request.url).pathname.replace(/^.*\/api\/v\d+/, "")}`,
      match: request.headers.get("If-Match"),
      body: text === "" ? null : JSON.parse(text),
    });
    return HttpResponse.json(task("t1", "share-create", items[0]?.id ?? "x"), { status: 202 });
  };
  server.use(
    http.get(apiUrl("/shares"), () => HttpResponse.json({ revision: 9, items })),
    http.post(apiUrl("/shares"), record),
    http.patch(apiUrl("/shares/:key"), record),
    http.delete(apiUrl("/shares/:key"), record),
    http.post(apiUrl("/shares/:key/snapshots"), record),
    http.delete(apiUrl("/shares/:key/snapshots/:name"), record),
    http.put(apiUrl("/vms/:key"), async ({ request }) => {
      await record({ request });
      return HttpResponse.json(vms[0]);
    }),
  );
  return sent;
}

it("knows the pools whose limits and snapshots work, like the server", () => {
  expect(managedFs(FILES)).toBe(true);
  expect(managedFs(NAS)).toBe(false);
  const of = (backend: object) => managedFs(pool("x", { backend } as never));
  expect(of({ kind: "cephfs", fs: "files", user: "orbivisor-fs" })).toBe(true);
  expect(of({ kind: "cephfs", fs: "files", user: "orbivisor-fsx" })).toBe(false);
  expect(of({ kind: "cephfs", fs: "files", user: "orbivisor-fs", path: "/a" })).toBe(false);
});

it("checks the limit, the schedule, the tag and the owner before sending", () => {
  const v = { limit: "", scheduled: false, hours: "0", keep: "100" };
  expect(shareErrors(v)).toEqual({});
  expect(Object.values(shareErrors({ ...v, limit: "x", scheduled: true })).filter(Boolean)).toEqual(
    ["shares.errors.limit", "shares.errors.hours", "shares.errors.keep"],
  );
  expect(shareLimits(v)).toEqual({ quota_bytes: null, snapshots: null });
  expect(shareLimits({ limit: "1.5", scheduled: true, hours: "6", keep: "4" })).toEqual({
    quota_bytes: 1.5 * GIB,
    snapshots: { every_hours: 6, keep: 4 },
  });
  const a = { share: "docs", tag: "docs", readOnly: false, mapped: false, uid: "", gid: "" };
  expect(attachErrors(a, [])).toEqual({});
  expect(attachErrors(a, [DOCS]).tag).toBe("shares.errors.tagTaken");
  expect(attachErrors({ ...a, tag: "Docs" }, []).tag).toBe("shares.errors.tag");
  expect(attachErrors({ ...a, mapped: true, uid: "0", gid: "65536" }, []).owner).toBeDefined();
  expect(tagFor("docs", ["docs", "docs-2"])).toBe("docs-3");
  expect(tagFor("a".repeat(60), []).length).toBeLessThanOrEqual(36);
});

it("tells what is attached now from what waits for a power cycle", () => {
  const logs: VmShare = { share: "logs", tag: "logs" };
  const states = (v: Vm) => vmShareRows(v).map((r) => [r.share.share, r.state]);
  expect(states(vm("a", [DOCS]))).toEqual([["docs", "off"]]);
  expect(states(vm("a", [DOCS], [DOCS]))).toEqual([["docs", "attached"]]);
  expect(states(vm("a", [DOCS], [DOCS], ["docs"]))).toEqual([["docs", "failed"]]);
  expect(states(vm("a", [{ ...DOCS, read_only: true }], [DOCS]))).toEqual([["docs", "pending"]]);
  expect(states(vm("a", [DOCS], [logs]))).toEqual([
    ["docs", "pending"],
    ["logs", "detaching"],
  ]);
  expect(usersOf("logs", [vm("a", [DOCS], [logs]), vm("b", [DOCS])]).map((v) => v.name)).toEqual([
    "a",
  ]);
  expect(shareState(share("x", {}, { ready: false }))).toBe("creating");
  expect(shareState(share("x", {}, { ready: false, error: "no" }))).toBe("failed");
  expect(shareState(share("x", {}, { deleting: true }))).toBe("deleting");
});

it("gives the mount command of the guest", () => {
  expect(mountCommand(false, { ...DOCS, read_only: true })).toBe(
    "sudo mkdir -p /mnt/docs && sudo mount -t virtiofs -o ro docs /mnt/docs",
  );
  expect(mountCommand(true, DOCS)).toBe(
    '"C:\\Program Files\\Virtio-Win\\VioFS\\virtiofs.exe" -t docs -m Z:',
  );
});

it("lists the folders and creates one with a limit and a schedule", async () => {
  const docs = share(
    "docs",
    { quota_bytes: 10 * GIB, snapshots: { every_hours: 6, keep: 4 } },
    { used_bytes: 2 * GIB, snapshots: [{ name: "s1", created_at: 1, scheduled: true }] },
  );
  const sent = serve([docs, share("raw", { pool: "nas" })], [vm("web", [DOCS])]);
  const { container } = renderPage(<SharesPage />, { as: ADMIN });
  const user = userEvent.setup();
  const row = (await screen.findByText("docs")).closest("tr")!;
  expect(within(row).getByText("web")).toBeInTheDocument();
  expect(row).toHaveTextContent("2 GiB / 10 GiB");
  expect(row).toHaveTextContent("Every 6 h, keep 4");
  await expectNoAxeViolations(container);

  await user.click(screen.getByRole("button", { name: "Create shared folder" }));
  const sheet = await screen.findByRole("dialog");
  await user.type(within(sheet).getByLabelText("Name"), "media");
  // 제한과 스냅샷이 되는 풀을 먼저 고르고, 로컬 풀은 없다.
  const select = within(sheet).getByLabelText("Storage pool");
  expect(select).toHaveValue("files");
  expect(within(select).queryByRole("option", { name: /local/ })).not.toBeInTheDocument();
  await user.type(within(sheet).getByLabelText("Size limit (GiB)"), "5");
  await user.click(within(sheet).getByRole("checkbox"));
  await expectNoAxeViolations(sheet);
  await user.click(within(sheet).getByRole("button", { name: "Create shared folder" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    call: "POST /shares",
    body: {
      name: "media",
      spec: { pool: "files", quota_bytes: 5 * GIB, snapshots: { every_hours: 24, keep: 7 } },
    },
  });
});

it("sends no limit for a pool that has none and says so", async () => {
  const sent = serve([], [], [NAS]);
  renderPage(<SharesPage />, { as: ADMIN });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Create shared folder" }));
  const sheet = await screen.findByRole("dialog");
  expect(within(sheet).getByText(/supports no size limit or snapshots/)).toBeInTheDocument();
  expect(within(sheet).queryByLabelText("Size limit (GiB)")).not.toBeInTheDocument();
  await user.type(within(sheet).getByLabelText("Name"), "raw");
  await user.click(within(sheet).getByRole("button", { name: "Create shared folder" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toEqual({ name: "raw", spec: { pool: "nas" } });
});

it("leaves a limit alone that was not edited, even when it is shown rounded", async () => {
  const docs = share("docs", { quota_bytes: 2 ** 20 }, { snapshots: [] });
  const sent = serve([docs], []);
  renderPage(<SharesPage />, { as: ADMIN });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Edit/ }));
  expect(await screen.findByLabelText("Size limit (GiB)")).toHaveValue("0.001");
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ body: { snapshots: null } });
  expect(sent[0]!.body).not.toHaveProperty("quota_bytes");
});

it("clears the limit, takes a snapshot and deletes the folder after its name is typed", async () => {
  const docs = share("docs", { quota_bytes: 10 * GIB }, { snapshots: [] });
  const sent = serve([docs], []);
  renderPage(<SharesPage />, { as: ADMIN });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Edit/ }));
  const limit = await screen.findByLabelText("Size limit (GiB)");
  expect(limit).toHaveValue("10");
  await user.clear(limit);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: `PATCH /shares/${docs.id}`,
    match: "7",
    body: { quota_bytes: null, snapshots: null },
  });

  const more = () =>
    screen.findByRole("button", { name: /docs.*actions|actions.*docs|More.*docs/i });
  await user.click(await more());
  await user.click(await screen.findByRole("menuitem", { name: "Snapshots" }));
  await user.click(await screen.findByRole("button", { name: "Take snapshot" }));
  await user.type(await screen.findByLabelText("Name"), "before-cleanup");
  await user.click(screen.getAllByRole("button", { name: "Take snapshot" }).at(-1)!);
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toMatchObject({
    call: `POST /shares/${docs.id}/snapshots`,
    body: { name: "before-cleanup" },
  });
  await user.keyboard("{Escape}");

  await user.click(await more());
  await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  const confirm = within(dialog).getByRole("button", { name: "Delete" });
  expect(confirm).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox"), "docs");
  await user.click(confirm);
  await waitFor(() => expect(sent).toHaveLength(3));
  expect(sent[2]).toMatchObject({ call: `DELETE /shares/${docs.id}`, match: "7" });
});

it("attaches a folder to a VM and names the VMs that already use it", async () => {
  const web = vm("web", [], []);
  const other = vm("db", [DOCS]);
  const sent = serve(
    [share("docs"), share("raw", { pool: "nas" }), share("new", {}, { ready: false })],
    [web, other],
  );
  const { container } = renderPage(<VmSharesSection vm={web} />, { as: ADMIN });
  const user = userEvent.setup();
  expect(await screen.findByText(/VM backups do not include shared folders/)).toBeInTheDocument();
  await user.click(await screen.findByRole("button", { name: "Add shared folder" }));
  const sheet = await screen.findByRole("dialog");
  const select = within(sheet).getByLabelText("Shared folders");
  await within(select).findByRole("option", { name: "docs · files" });
  expect(within(select).queryByRole("option", { name: /new/ })).not.toBeInTheDocument();
  await user.selectOptions(select, "docs");
  expect(within(sheet).getByText(/Already attached to: db/)).toBeInTheDocument();
  expect(within(sheet).getByLabelText("Tag")).toHaveValue("docs");
  expect(within(sheet).queryByLabelText("UID:GID")).not.toBeInTheDocument();
  // NFS는 늘 주인 하나로 보이고 기본은 0:0이다.
  await user.selectOptions(select, "raw");
  expect(within(sheet).getByLabelText("UID:GID")).toHaveValue("0");
  await expectNoAxeViolations(container);
  await user.click(within(sheet).getByRole("checkbox", { name: /Read-only/ }));
  await user.click(within(sheet).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect((sent[0]!.body as { spec: Vm["spec"] }).spec.shares).toEqual([
    { share: "raw", tag: "raw", read_only: true, owner: { uid: 0, gid: 0 } },
  ]);
});

it("shows the state and the mount command, and removes a folder", async () => {
  const web = vm("web", [DOCS], [DOCS], ["docs"]);
  const sent = serve([share("docs")], [web]);
  renderPage(<VmSharesSection vm={web} />, { as: ADMIN });
  const user = userEvent.setup();
  expect(await screen.findByText("Stopped")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Mount command for docs" }));
  expect(await screen.findByText(/mount -t virtiofs docs \/mnt\/docs/)).toBeInTheDocument();
  expect(screen.getByText("docs /mnt/docs virtiofs nofail 0 0")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click(await screen.findByRole("button", { name: "Remove docs" }));
  await user.click(await screen.findByRole("button", { name: "Remove" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect((sent[0]!.body as { spec: Vm["spec"] }).spec.shares).toEqual([]);
});

it("offers nothing to a viewer", async () => {
  const viewer: Principal = { ...ADMIN, role: "viewer" };
  serve([share("docs")], [vm("web", [DOCS])]);
  renderPage(<SharesPage />, { as: viewer });
  expect(await screen.findByText("docs")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create shared folder" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Edit/ })).not.toBeInTheDocument();
});
