import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Principal, Vm } from "@/api/types";
import { resetTasks } from "@/tasks/tasks";
import { NODE, pool, poolState, snapshot, task, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { cloneNode } from "@/vms/VmCloneDialog";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmListPage } from "@/vms/VmListPage";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};
const VIEWER: Principal = { ...OPERATOR, name: "viewer", role: "viewer" };

function withDisk(v: Vm): Vm {
  return {
    ...v,
    spec: { ...v.spec, disks: [{ volume: `${v.name}-root`, bus: "virtio-blk", boot_order: 1 }] },
  };
}

const db = withDisk(vm("db", "stopped"));
const web = withDisk(vm("web", "running"));

/** VM 상세 머리의 케밥 메뉴에서 항목을 고른다. */
async function openMenu(name: string) {
  await userEvent.click(await screen.findByRole("button", { name: /^Actions for / }));
  await userEvent.click(screen.getByRole("menuitem", { name }));
}

function openDetail(v: Vm, as = OPERATOR) {
  return renderPage(<VmDetailPage />, { path: "/vms/:name", url: `/vms/${v.name}`, as });
}

/** 보낸 복제 요청의 본문을 모은다. */
function captureClone(v: Vm) {
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl(`/vms/${v.id}/clone`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(task("t1", "vm-clone", v.id), { status: 202 });
    }),
  );
  return bodies;
}

/** 빠른 카드의 칩(이름이 `label:`로 시작)을 눌러 그 칸을 편다. */
async function openChip(dialog: HTMLElement, label: string) {
  await userEvent.click(within(dialog).getByRole("button", { name: new RegExp(`^${label}: `) }));
}

/** 이름 칸(`<VM>-clone`으로 채워 있음)을 비우고 친다. */
async function rename(dialog: HTMLElement, name: string) {
  const field = within(dialog).getByLabelText("New VM name");
  await userEvent.clear(field);
  await userEvent.type(field, name);
}

const options = (select: HTMLElement) =>
  within(select)
    .getAllByRole("option")
    .map((o) => o.textContent);

it("clones a stopped VM's current state from the list menu", async () => {
  mockLists({
    vm: [db, web],
    node: [NODE],
    volume: [volume("db-root", "local")],
    // 복제 Task가 돌 노드(n1)에서 쓸 수 없는 풀은 고를 수 없다.
    "storage-pool": [
      pool("local"),
      pool("fast", { nodes: ["n1"] }),
      pool("far", { nodes: ["n2"] }),
    ],
  });
  const bodies = captureClone(db);
  renderPage(<VmListPage />, { as: OPERATOR });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Clone" }));
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  // 이름은 `<VM>-clone`으로 채워 있고, 원본(꺼진 VM — 지금 상태)과 풀(원본과 같은 풀)은 자동 칩이다.
  expect(await within(dialog).findByLabelText("New VM name")).toHaveValue("db-clone");
  expect(
    within(dialog).getByRole("button", {
      name: "Source: Current state (auto: Takes a snapshot, copies it, removes it)",
    }),
  ).toBeInTheDocument();
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", {
        name: "Storage pool for the disks: Same pool as each source disk (auto: The source pool works on the VM's node)",
      }),
    ).toBeInTheDocument(),
  );
  await openChip(dialog, "Storage pool for the disks");
  const pools = within(dialog).getByLabelText("Storage pool for the disks");
  expect(options(pools)).toEqual(["Same pool as each source disk", "local", "fast"]);

  // 이미 있는 VM 이름은 보내기 전에 알린다.
  await rename(dialog, "web");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "A VM with this name already exists.",
  );
  expect(bodies).toEqual([]);

  await rename(dialog, "db-copy");
  await userEvent.selectOptions(pools, "fast");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(await screen.findByText("Clone db to db-copy")).toBeInTheDocument();
  // 옛 대화상자와 같은 본문(키 차례까지)
  expect(JSON.stringify(bodies)).toBe('[{"name":"db-copy","snapshot":null,"pool":"fast"}]');
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("clones one VM into several with numbered names that are still free", async () => {
  mockLists({
    vm: [db, vm("db-clone-1", "stopped")],
    node: [NODE],
    volume: [volume("db-root", "local")],
    "storage-pool": [pool("local")],
  });
  const bodies = captureClone(db);
  renderPage(<VmListPage />, { as: OPERATOR });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Clone" }));
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  const count = await within(dialog).findByLabelText("Count");
  await userEvent.clear(count);
  await userEvent.type(count, "101");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(within(dialog).getByRole("alert")).toHaveTextContent("Enter a count from 1 to 100.");
  await userEvent.clear(count);
  await userEvent.type(count, "3");
  const name = within(dialog).getByLabelText("New VM name");
  await userEvent.clear(name);
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(within(dialog).getByRole("alert")).not.toHaveTextContent("count");
  expect(bodies).toEqual([]);
  await userEvent.type(name, "db-clone");
  expect(
    within(dialog).getByText("VMs to make: db-clone-2, db-clone-3, db-clone-4"),
  ).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  await waitFor(() =>
    expect(bodies).toEqual([
      { name: "db-clone-2", more: ["db-clone-3", "db-clone-4"], snapshot: null, pool: null },
    ]),
  );
});

it("clones a stopped VM with one Enter, keeping the source pool", async () => {
  mockLists({
    vm: [db],
    node: [NODE],
    volume: [volume("db-root", "local")],
    "storage-pool": [pool("local")],
  });
  const bodies = captureClone(db);
  openDetail(db);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  const name = await within(dialog).findByLabelText("New VM name");
  await waitFor(() => expect(name).toHaveFocus());
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByText("Clone db to db-clone")).toBeInTheDocument();
  expect(JSON.stringify(bodies)).toBe('[{"name":"db-clone","snapshot":null,"pool":null}]');
});

it("clones a running VM's current state with one Enter", async () => {
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    "storage-pool": [pool("local")],
    snapshot: [snapshot("base", web, 1)],
  });
  const bodies = captureClone(web);
  openDetail(web);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone web" });
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", {
        name: "Source: Current state (auto: Takes a snapshot, copies it, removes it)",
      }),
    ).toBeVisible(),
  );
  expect(within(dialog).getByText(/gets its IP addresses automatically/)).toBeVisible();
  await waitFor(() => expect(within(dialog).getByLabelText("New VM name")).toHaveFocus());
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByText("Clone web to web-clone")).toBeInTheDocument();
  expect(bodies).toEqual([{ name: "web-clone", snapshot: null, pool: null }]);
});

it("clones a running VM from a chosen snapshot", async () => {
  const base = snapshot("base", web, 1);
  const upgraded = snapshot("upgraded", web, 2, { spec: { parent: base.id } });
  const taking = snapshot("taking", web, 3, { status: { phase: "pending", created_at: null } });
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    "storage-pool": [pool("local")],
    snapshot: [base, upgraded, taking, snapshot("other", db, 4)],
  });
  const bodies = captureClone(web);
  openDetail(web);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone web" });
  await waitFor(() =>
    expect(within(dialog).getByRole("button", { name: /^Source: / })).toBeVisible(),
  );
  await openChip(dialog, "Source");
  const source = within(dialog).getByLabelText("Source");
  // 만드는 중이거나 다른 VM의 스냅샷은 고를 수 없다.
  expect(options(source)).toEqual(["Current state", "Snapshot upgraded", "Snapshot base"]);
  await userEvent.selectOptions(source, base.id);
  await rename(dialog, "web-old");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(await screen.findByText("Clone web to web-old")).toBeInTheDocument();
  expect(bodies).toEqual([{ name: "web-old", snapshot: base.id, pool: null }]);
});

it("keeps a chosen snapshot that goes away and blocks cloning", async () => {
  const base = snapshot("base", web, 1);
  const upgraded = snapshot("upgraded", web, 2, { spec: { parent: base.id } });
  mockLists({
    vm: [web],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [base, upgraded],
  });
  const bodies = captureClone(web);
  const { queryClient } = openDetail(web);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone web" });
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", { name: /^Source: Current state/ }),
    ).toBeInTheDocument(),
  );
  await openChip(dialog, "Source");
  const source = within(dialog).getByLabelText("Source");
  await userEvent.selectOptions(source, base.id);
  await rename(dialog, "web-old");

  // 고른 스냅샷이 지워졌다. 다른 스냅샷으로 바꾸지 않고 까닭을 보인다.
  act(() => queryClient.setQueryData(["list", "snapshot"], { revision: 2, items: [upgraded] }));
  expect(
    await within(dialog).findByText(
      "The chosen snapshot no longer exists or is not ready. Choose another source.",
    ),
  ).toBeVisible();
  expect(source).toHaveValue(base.id);
  expect(within(source).getByRole("option", { selected: true })).toHaveTextContent(
    "Chosen snapshot (no longer available)",
  );
  const submit = within(dialog).getByRole("button", { name: "Clone" });
  await userEvent.click(submit);
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "The chosen snapshot no longer exists or is not ready. Choose another source.",
  );
  expect(bodies).toEqual([]);

  // 다시 고르면 풀린다.
  await userEvent.selectOptions(source, upgraded.id);
  await userEvent.click(submit);
  expect(await screen.findByText("Clone web to web-old")).toBeInTheDocument();
  expect(JSON.stringify(bodies)).toBe(
    `[{"name":"web-old","snapshot":"${upgraded.id}","pool":null}]`,
  );
});

/** 막힌 카드: 까닭을 보이고 눌러도 보내지 않는다. */
async function expectBusy(v: Vm) {
  const bodies = captureClone(v);
  openDetail(v);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone web" });
  const why = "The VM is starting, stopping or migrating. Try again when it has settled.";
  expect(await within(dialog).findByText(why)).toBeVisible();
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(within(dialog).getByRole("alert")).toHaveTextContent(why);
  expect(bodies).toEqual([]);
}

it("blocks cloning while the VM is starting", async () => {
  const starting = withDisk(vm("web", "starting"));
  mockLists({
    vm: [starting],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [snapshot("base", starting, 1)],
  });
  await expectBusy(starting);
});

it("blocks cloning while a stop has yet to finish", async () => {
  // 정지를 요청했지만 게스트가 아직 꺼지지 않았다(서버의 check_not_busy).
  const halting = withDisk(vm("web", "running"));
  halting.spec.power = "stopped";
  mockLists({
    vm: [halting],
    node: [NODE],
    volume: [volume("web-root", "local")],
    snapshot: [snapshot("base", halting, 1)],
  });
  await expectBusy(halting);
});

it("shows the server's refusal in the dialog", async () => {
  mockLists({ vm: [db], node: [NODE], volume: [volume("db-root", "local")] });
  server.use(
    http.post(apiUrl(`/vms/${db.id}/clone`), () =>
      HttpResponse.json({ code: "vm_busy", message: "busy" }, { status: 409 }),
    ),
  );
  openDetail(db);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  await rename(dialog, "db-copy");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "Another operation on this VM (start, stop, snapshot, revert, clone or migration) is in progress. Try again when it has finished.",
  );
});

it("points at the pool when the VM's node cannot use it", async () => {
  mockLists({
    vm: [db],
    node: [NODE],
    volume: [volume("db-root", "local")],
    "storage-pool": [pool("local"), pool("fast")],
  });
  server.use(
    http.post(apiUrl(`/vms/${db.id}/clone`), () =>
      HttpResponse.json({ code: "pool_not_on_node", message: "elsewhere" }, { status: 409 }),
    ),
  );
  openDetail(db);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  await rename(dialog, "db-copy");
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", { name: /^Storage pool for the disks: / }),
    ).toBeInTheDocument(),
  );
  await openChip(dialog, "Storage pool for the disks");
  const pools = within(dialog).getByLabelText("Storage pool for the disks");
  await waitFor(() => expect(within(pools).getAllByRole("option")).toHaveLength(3));
  await userEvent.selectOptions(pools, "fast");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  // 업로드의 "접속한 노드" 문구가 아니라 VM이 있는 노드를 말한다.
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "That storage pool is not available on the node holding the VM.",
  );
  expect(screen.getByRole("dialog", { name: "Clone db" })).toBeInTheDocument();
});

it("offers only pools ready on the VM's node and points at one that is not", async () => {
  const nas = pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm" } });
  const fast = pool("fast", { backend: { kind: "nfs", server: "fast.lan", export: "/srv/vm" } });
  const here = {
    ...NODE,
    status: {
      ...NODE.status,
      pools: { nas: poolState("nas", { ready: false, error: "down" }), fast: poolState("fast") },
    },
  };
  mockLists({
    vm: [db],
    node: [here],
    volume: [volume("db-root", "local")],
    "storage-pool": [pool("local"), nas, fast],
  });
  // 카드를 연 사이 준비되지 않게 됐다.
  server.use(
    http.post(apiUrl(`/vms/${db.id}/clone`), () =>
      HttpResponse.json({ code: "pool_unavailable", message: "down" }, { status: 409 }),
    ),
  );
  openDetail(db);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  await rename(dialog, "db-copy");
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", { name: /^Storage pool for the disks: / }),
    ).toBeInTheDocument(),
  );
  await openChip(dialog, "Storage pool for the disks");
  const pools = within(dialog).getByLabelText("Storage pool for the disks");
  await waitFor(() =>
    expect(options(pools)).toEqual(["Same pool as each source disk", "local", "fast"]),
  );
  await userEvent.selectOptions(pools, "fast");
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "That storage pool is not ready on the node holding the VM.",
  );
});

it("picks the roomiest pool on the VM's node when the source pool is not there", async () => {
  const big = pool("big", { nodes: ["n1"] });
  const far = pool("far", { nodes: ["n2"] });
  const here = {
    ...NODE,
    status: {
      ...NODE.status,
      pools: {
        local: poolState("local", { available_bytes: 10 * 2 ** 30 }),
        big: poolState("big", { available_bytes: 900 * 2 ** 30 }),
      },
    },
  };
  mockLists({
    vm: [db],
    node: [here],
    // 원본 디스크가 이 노드에서 쓸 수 없는 풀에 있다.
    volume: [volume("db-root", "far")],
    "storage-pool": [pool("local"), big, far],
  });
  const bodies = captureClone(db);
  openDetail(db);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  expect(
    await within(dialog).findByRole("button", {
      name: "Storage pool for the disks: big (auto: The pool with the most free space)",
    }),
  ).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Clone" }));
  await waitFor(() =>
    expect(JSON.stringify(bodies)).toBe('[{"name":"db-clone","snapshot":null,"pool":"big"}]'),
  );
});

it("picks the node like the server's vm_node", () => {
  const free = withDisk(vm("db", "stopped", { spec: { ...db.spec, node: null } }));
  const vols = [volume("db-root", "local", { node: "n3" })];
  // 고정한 노드, 놓인 노드
  expect(cloneNode(db, undefined, "n9")).toBe("n1");
  expect(cloneNode({ ...free, status: { ...free.status, node: "n2" } }, undefined, "n9")).toBe(
    "n2",
  );
  // 첫 디스크 볼륨의 노드. 볼륨 목록을 읽기 전에는 모른다.
  expect(cloneNode(free, vols, "n9")).toBe("n3");
  expect(cloneNode(free, undefined, "n9")).toBeUndefined();
  // 볼륨이 노드에 없거나 디스크가 없으면 접속한 노드(요청을 받는 노드)
  expect(cloneNode(free, [volume("db-root", "local", { node: null })], "n9")).toBe("n9");
  expect(cloneNode({ ...free, spec: { ...free.spec, disks: [] } }, undefined, "n9")).toBe("n9");
  expect(cloneNode(free, [], undefined)).toBeUndefined();
});

it("offers the pools of the connected node when the VM has no node", async () => {
  const free = withDisk(vm("db", "stopped", { spec: { ...db.spec, node: null } }));
  mockLists({
    vm: [free],
    node: [NODE, { ...NODE, id: "n2", name: "node-b" }],
    volume: [volume("db-root", "local", { node: null })],
    "storage-pool": [pool("all"), pool("here", { nodes: ["n2"] }), pool("far", { nodes: ["n1"] })],
  });
  // 접속한 노드는 whoami가 알린다.
  openDetail(free, { ...OPERATOR, node: { id: "n2", name: "node-b" } });
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  await waitFor(() =>
    expect(
      within(dialog).getByRole("button", { name: /^Storage pool for the disks: / }),
    ).toBeInTheDocument(),
  );
  await openChip(dialog, "Storage pool for the disks");
  const pools = within(dialog).getByLabelText("Storage pool for the disks");
  await waitFor(() =>
    expect(options(pools)).toEqual(["Same pool as each source disk", "all", "here"]),
  );
});

it("offers no pools until it knows the node", async () => {
  const free = withDisk(vm("db", "stopped", { spec: { ...db.spec, node: null } }));
  mockLists({ vm: [free], node: [NODE], "storage-pool": [pool("all"), pool("far")] });
  // 볼륨 목록이 오지 않는다.
  server.use(http.get(apiUrl("/volumes"), () => new Promise<never>(() => {})));
  openDetail(free);
  await openMenu("Clone");
  const dialog = await screen.findByRole("dialog", { name: "Clone db" });
  await new Promise((r) => setTimeout(r, 50));
  expect(within(dialog).getByText("Loading…")).toBeInTheDocument();
  await openChip(dialog, "Storage pool for the disks");
  expect(options(within(dialog).getByLabelText("Storage pool for the disks"))).toEqual([
    "Same pool as each source disk",
  ]);
});

it("hides cloning from viewers", async () => {
  const user = userEvent.setup();
  mockLists({ vm: [db], node: [NODE] });
  openDetail(db, VIEWER);
  await screen.findByRole("heading", { name: "db" });
  // viewer의 케밥에는 읽기 항목(원인 찾기 — 계획 138-3, 설정 기록·YAML 내보내기 — 계획 73, 원본 보기 — 계획 85)만 있다.
  await user.click(screen.getByRole("button", { name: "Actions for db" }));
  expect(screen.getAllByRole("menuitem").map((m) => m.textContent)).toEqual([
    "Diagnose",
    "Change history…",
    "Export as YAML",
    "View raw JSON…",
  ]);
  expect(screen.queryByRole("menuitem", { name: "Clone" })).not.toBeInTheDocument();
});
