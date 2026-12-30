import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { PoolsPage } from "@/storage/PoolsPage";
import {
  backup,
  CEPH,
  folder,
  folderId,
  NODE,
  pool,
  poolState,
  storeBackup,
  vm,
  volume,
} from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { apiUrl, server } from "@/test/server";

/** 줄의 주 동작 "열기"로 풀 서랍을 열고(탭을 주면 그 탭으로) 서랍을 돌려준다 */
async function openPool(name: string, tab?: string) {
  await userEvent.click(await screen.findByRole("button", { name }));
  const sheet = await screen.findByRole("dialog", { name });
  if (tab) {
    await userEvent.click(within(sheet).getByRole("tab", { name: tab }));
  }
  return sheet;
}

it("lists pools with their state, kind, scope, usage and uses", async () => {
  mockLists({
    "storage-pool": [
      pool("local"),
      pool("busy", { nodes: ["n1"] }),
      pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }),
      pool("tank", { backend: { kind: "zfs", dataset: "tank/opl" } }),
      pool("ceph", { backend: { kind: "rbd", pool: "rbd", namespace: "opl" } }),
      pool("bk", { backups: true, backup_lock_days: 7 }),
      pool("san", {
        backend: {
          kind: "lvm-shared",
          vg: "san",
          iscsi: { portal: "10.0.0.5:3260", target: "iqn.2003-01.org:opl" },
        },
      }),
    ],
    node: [
      {
        ...NODE,
        status: { ...NODE.status, pools: { local: poolState("local"), busy: poolState("busy") } },
      },
    ],
    volume: [volume("disk", "busy")],
  });
  const { container } = renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const local = (await within(table).findByText("local")).closest("tr")!;
  expect(local).toHaveTextContent("Ready");
  expect(local).toHaveTextContent("Directory");
  expect(local).toHaveTextContent("Local · 1 node");
  expect(local).toHaveTextContent("VM disks");
  // 사용은 노드가 알린 값(막대 + 숫자)이다 — 스위치는 줄에 없다(서랍의 설정 탭).
  expect(within(local).getByRole("meter", { name: "local Used" })).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  expect(local).toHaveTextContent("64 / 128 GiB · 50");
  expect(within(table).queryByRole("switch")).toBeNull();
  const busy = within(table).getByText("busy").closest("tr")!;
  expect(busy).toHaveTextContent("1");
  // 지울 수 없는 까닭은 ⋯ 메뉴 항목에 있다.
  const del = await rowMenuItem("busy", "Delete");
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription("Delete its volumes first.");
  expect(await rowMenuItem("local", "Delete")).not.toHaveAttribute("aria-disabled");
  await userEvent.keyboard("{Escape}");
  const fast = within(table).getByText("fast").closest("tr")!;
  expect(fast).toHaveTextContent("LVM-thin");
  expect(fast).toHaveTextContent("Unknown");
  const bk = within(table).getByText("bk").closest("tr")!;
  expect(bk).toHaveTextContent("Backups · 7 d lock");
  expect(bk).not.toHaveTextContent("VM disks");
  const san = within(table).getByText("san").closest("tr")!;
  expect(san).toHaveTextContent("Shared LVM");
  expect(san).toHaveTextContent("Shared · 1 node");
  await expectNoAxeViolations(container);
});

it("shows each node's pool state and space in the drawer and the fullest node in the row", async () => {
  const nas = pool("nas", { backend: { kind: "nfs", server: "fd00::5", export: "/srv/vm" } });
  const b = { ...NODE, id: "n2", name: "node-b" };
  const c = { ...NODE, id: "n3", name: "node-c" };
  // 꺼진 노드는 준비됐다고 알렸어도 오프라인이고 용량을 보이지 않는다.
  const d = {
    ...NODE,
    id: "n0",
    name: "node-d",
    status: {
      ...NODE.status,
      online: false,
      pools: { nas: poolState("nas", { available_bytes: 9 * 1024 ** 3 }) },
    },
  };
  mockLists({
    "storage-pool": [nas, pool("local")],
    node: [
      d,
      {
        ...NODE,
        status: {
          ...NODE.status,
          pools: {
            nas: poolState("nas", { ready: false, error: "access denied by server" }),
            local: poolState("local", { available_bytes: 32 * 1024 ** 3 }),
          },
        },
      },
      {
        ...b,
        status: {
          ...b.status,
          pools: {
            nas: poolState("nas"),
            local: poolState("local", { available_bytes: 96 * 1024 ** 3 }),
          },
        },
      },
      c,
    ],
    volume: [],
  });
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const row = (await within(table).findByText("nas")).closest("tr")!;
  expect(row).toHaveTextContent("Partly ready 1/4");
  expect(row).toHaveTextContent("Shared · 4 nodes");
  // 공유 풀은 첫 준비된 노드의 값 하나다.
  expect(row).toHaveTextContent("64 / 128 GiB");
  // 로컬 풀은 가장 찬 노드의 값과 그 이름
  const local = within(table).getByText("local").closest("tr")!;
  expect(local).toHaveTextContent("96 / 128 GiB");
  expect(local.querySelector('[title="fullest: node-a"]')).not.toBeNull();

  const sheet = await openPool("nas");
  expect(sheet).toHaveTextContent("[fd00::5]:/srv/vm");
  const node = (name: string) => sheet.querySelector(`[data-pool-node="${name}"]`)!;
  expect(node("node-a")).toHaveTextContent("node-a: Not ready");
  expect(node("node-a")).toHaveTextContent("access denied by server");
  expect(node("node-b")).toHaveTextContent("node-b: Ready");
  expect(node("node-b")).toHaveTextContent("64 / 128 GiB");
  expect(node("node-c")).toHaveTextContent("node-c: No status reported yet");
  expect(node("node-d")).toHaveTextContent("node-d: Offline");
  await expectNoAxeViolations(sheet);
});

it("says a pool's usage is the whole disk's when pools share a disk", async () => {
  const dev = "/dev/mapper/rl-root";
  mockLists({
    "storage-pool": [pool("local"), pool("bk", { backups: true })],
    node: [
      {
        ...NODE,
        status: {
          ...NODE.status,
          pools: {
            local: poolState("local", { device: dev, data_bytes: 2 * 1024 ** 3 }),
            bk: poolState("bk", { device: dev }),
          },
        },
      },
    ],
  });
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const bk = (await within(table).findByText("bk")).closest("tr")!;
  expect(bk).toHaveTextContent("whole disk");
  // 백업 풀이 VM 디스크 풀과 같은 디스크에 있다
  expect(bk).toHaveTextContent("Backups are on the same disk as VM disks");
  const sheet = await openPool("local");
  expect(sheet).toHaveTextContent(`disk ${dev} · pool data 2 GiB · same disk: bk`);
  expect(sheet.querySelector("[data-disk-note]")).toHaveTextContent(/whole disk's use \(128 GiB\)/);
});

it("opens the drawer from the address, closes it with Back and keeps the list", async () => {
  mockLists({ "storage-pool": [pool("local"), pool("bk")] });
  const { router } = renderPage(<PoolsPage />, {
    path: "/storage-pools",
    url: "/storage-pools?pool=bk&tab=settings",
  });
  const sheet = await screen.findByRole("dialog", { name: "bk" });
  expect(within(sheet).getByRole("tab", { name: "Settings" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  // 바로 연 서랍을 닫으면 주소에서 빠진다(기록을 바꿔 써 "뒤로"가 다시 열지 않는다).
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(router.state.location.search).toBe("");
  // 줄에서 연 서랍은 기록을 하나 더한다 — 뒤로 가기가 닫는다.
  await openPool("local", "Disks");
  expect(router.state.location.search).toBe("?pool=local&tab=disks");
  await act(() => router.navigate(-1));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(router.state.location.search).toBe("");
  expect(screen.getByRole("table", { name: "Storage pools" })).toBeInTheDocument();
});

it("shows the import folder and its files in the drawer overview", async () => {
  // 계획 97: 파일 풀의 import/ — 경로와 노드가 알린 파일 수(디스크·ISO 함께)
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      features: [...(NODE.status.features ?? []), "pool-import-files"],
      pools: {
        local: poolState("local", {
          import_files: [
            { name: "a.qcow2", size_bytes: 1, modified_ms: 1, format: "qcow2" as const },
            { name: "b.iso", size_bytes: 1, modified_ms: 1, format: "iso" as const },
          ],
        }),
      },
    },
  };
  mockLists({ "storage-pool": [pool("local")], node: [node] });
  renderPage(<PoolsPage />, { path: "/storage-pools", url: "/storage-pools?pool=local" });
  const sheet = await screen.findByRole("dialog", { name: "local" });
  expect(await within(sheet).findByText(/\/import · 2 files$/)).toBeInTheDocument();
});

it("lists the pool's disks in the drawer", async () => {
  mockLists({
    "storage-pool": [pool("local"), pool("other")],
    volume: [volume("web-disk", "local"), volume("x", "other")],
    vm: [
      {
        ...vm("web", "running"),
        spec: { ...vm("web", "running").spec, disks: [{ volume: "web-disk", bus: "virtio-blk" }] },
      },
    ],
  });
  renderPage(<PoolsPage />);
  const sheet = await openPool("local", "Disks");
  const disks = await within(sheet).findByRole("table", { name: "Disks of local" });
  expect(disks).toHaveTextContent("web-disk");
  expect(disks).toHaveTextContent("web");
  expect(disks).not.toHaveTextContent("x");
});

/** 만들기 작성기를 연다(서랍) */
async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  return screen.findByRole("dialog", { name: "Create a storage pool" });
}

/** 종류 카드를 고른다 */
async function chooseKind(user: ReturnType<typeof userEvent.setup>, kind: string) {
  await choose(user, await openPanel(user, "Kind"), kind);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
}

/** 이름 창에 이름을 넣고 적용한다 */
async function name(user: ReturnType<typeof userEvent.setup>, value: string) {
  const dialog = await openPanel(user, "Name");
  await fillIn(user, "Name", value, dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
}

/** 연결 창을 열어 칸들을 채운다(적용은 부르는 쪽) */
async function connection(user: ReturnType<typeof userEvent.setup>, fields: [string, string][]) {
  const dialog = await openPanel(user, "Connection details");
  for (const [label, value] of fields) {
    await fillIn(user, label, value, dialog);
  }
  return dialog;
}

const apply = (user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement) =>
  user.click(within(dialog).getByRole("button", { name: "Apply" }));

it("creates a pool on the chosen nodes", async () => {
  mockLists({ node: [NODE, { ...NODE, id: "n2", name: "node-b" }] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("fast"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  // 종류는 디렉터리, 이름은 종류에서 자동(아직 안 쓰는 이름)
  expect(screen.getByRole("button", { name: /^Kind/ })).toHaveAccessibleName("Kind: Directory");
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: local");
  let dialog = await openPanel(user, "Name");
  await fillIn(user, "Name", "Fast", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Name")).toHaveAccessibleDescription(
    expect.stringContaining("lowercase letters"),
  );
  await fillIn(user, "Name", "fast", dialog);
  await apply(user, dialog);
  dialog = await connection(user, [["Directory", "srv/fast"]]);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Directory")).toHaveAccessibleDescription(
    expect.stringContaining("Enter an absolute path (starting with /)."),
  );
  await fillIn(user, "Directory", "/srv/fast", dialog);
  await apply(user, dialog);
  dialog = await openPanel(user, "Nodes");
  await user.click(within(dialog).getByRole("switch", { name: "All" }));
  await user.click(within(dialog).getByRole("option", { name: "node-b" }));
  await user.keyboard("{Escape}");
  expect(screen.getByRole("button", { name: /^Nodes/ })).toHaveAccessibleName("Nodes: node-b");
  expect(body).toBeUndefined();
  await create(user);
  await vi.waitFor(() => expect(body).toBeDefined());
  expect(await screen.findByText("Created storage pool fast.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "fast",
    spec: { backend: { kind: "dir", path: "/srv/fast" }, nodes: ["n2"] },
  });
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("goes to the first problem instead of creating", async () => {
  mockLists({ node: [NODE] });
  const post = vi.fn();
  server.use(http.post(apiUrl("/storage-pools"), post));
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await create(user);
  // 경로가 비었다 — 연결 창이 열리고 그 칸으로
  const dialog = await screen.findByRole("dialog", { name: "Connection details" });
  await waitFor(() => expect(within(dialog).getByLabelText("Directory")).toHaveFocus());
  expect(post).not.toHaveBeenCalled();
});

it("creates a directory pool on shared storage", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("shared"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "shared");
  let dialog = await connection(user, [["Directory", "/mnt/vm"]]);
  const shared = within(dialog).getByRole("checkbox", { name: "Shared storage" });
  expect(shared).toHaveAccessibleDescription(
    expect.stringContaining(
      "Check when every node sees the same files at this path, such as an NFS share mounted outside Orbivisor.",
    ),
  );
  await user.click(shared);
  await apply(user, dialog);
  expect(screen.getByRole("button", { name: /^Connection/ })).toHaveAccessibleName(
    "Connection details: /mnt/vm · Shared storage",
  );
  // NFS 풀은 늘 공유라 고를 것이 없다. 디렉터리로 돌아오면 고른 것이 남는다.
  await chooseKind(user, "NFS");
  dialog = await openPanel(user, "Connection details");
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  await user.keyboard("{Escape}");
  await chooseKind(user, "Directory");
  dialog = await openPanel(user, "Connection details");
  expect(within(dialog).getByRole("checkbox", { name: "Shared storage" })).toBeChecked();
  await user.keyboard("{Escape}");
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "shared",
      spec: { backend: { kind: "dir", path: "/mnt/vm" }, nodes: [], shared: true },
    }),
  );
});

it("creates an NFS pool", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("nas"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await chooseKind(user, "NFS");
  // 이름이 종류를 따라 바뀐다(아직 고치지 않았으면)
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: nfs");
  await name(user, "nas");
  const dialog = await connection(user, [
    ["NFS server", "[[fd00::5]"], // `[[`는 글자 `[`다.
    ["Export path", "srv/vm"],
    ["Mount options (optional)", "vers=4.2, hard"],
  ]);
  expect(within(dialog).queryByLabelText("Directory")).not.toBeInTheDocument();
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("NFS server")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Enter a host name or IP address without spaces, commas, slashes or brackets.",
    ),
  );
  expect(within(dialog).getByLabelText("Export path")).toHaveAccessibleDescription(
    expect.stringContaining("Enter an absolute path (starting with /) without control characters."),
  );
  const optionsError =
    "Separate the options with commas, without spaces. bind, rbind, remount, move, suid, dev, exec, helper, bg and x-* options are not allowed.";
  expect(within(dialog).getByLabelText("Mount options (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(optionsError),
  );
  // 서버처럼 마운트의 성격을 바꾸는 옵션도 받지 않는다.
  await fillIn(user, "Mount options (optional)", "vers=4.2,Exec", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Mount options (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(optionsError),
  );
  await fillIn(user, "NFS server", "fd00::5", dialog);
  await fillIn(user, "Export path", "/srv/vm", dialog);
  await fillIn(user, "Mount options (optional)", "", dialog);
  await apply(user, dialog);
  expect(body).toBeUndefined();
  await create(user);
  expect(await screen.findByText("Created storage pool nas.")).toBeInTheDocument();
  // 옵션을 비우면 보내지 않고, 공유 여부는 서버가 정한다.
  expect(body).toEqual({
    name: "nas",
    spec: { backend: { kind: "nfs", server: "fd00::5", export: "/srv/vm" }, nodes: [] },
  });
});

it("creates an LVM-thin pool", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("fast"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "fast");
  let dialog = await connection(user, [["Directory", "/srv/x"]]);
  await user.click(within(dialog).getByRole("checkbox", { name: "Shared storage" }));
  await apply(user, dialog);
  await chooseKind(user, "LVM-thin");
  dialog = await openPanel(user, "Connection details");
  expect(dialog).toHaveTextContent(
    "Create the volume group and thin pool on each node first. Volumes are raw thin volumes kept on the node that creates them, and their snapshots hold disks only. Needs Linux nodes running as root.",
  );
  // 노드 로컬 풀이라 공유를 고를 수 없고, 디렉터리·NFS 입력도 없다.
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Directory")).toBeNull();
  expect(within(dialog).queryByLabelText("NFS server")).toBeNull();
  await fillIn(user, "Volume group", "-vg", dialog);
  await fillIn(user, "Thin pool", "thin pool", dialog);
  await apply(user, dialog);
  const nameError =
    "Use 1 to 127 letters, digits, +, _, . or -, not starting with -, snapshot or pvmove. LVM also reserves . and .. and names containing parts like _tdata or _tmeta.";
  expect(within(dialog).getByLabelText("Volume group")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(within(dialog).getByLabelText("Thin pool")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  await fillIn(user, "Volume group", "vg0", dialog);
  await fillIn(user, "Thin pool", "tp", dialog);
  await apply(user, dialog);
  expect(body).toBeUndefined();
  await create(user);
  // 디렉터리 풀에서 고른 공유는 보내지 않는다.
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "fast",
      spec: { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" }, nodes: [] },
    }),
  );
});

it("creates a ZFS pool", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("tank"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "tank");
  await chooseKind(user, "ZFS");
  const dialog = await openPanel(user, "Connection details");
  expect(dialog).toHaveTextContent(
    "Create the dataset on each node first. Volumes are raw zvols kept on the node that creates them, and their snapshots hold disks only. Disks can only revert to their latest snapshot. Needs Linux nodes running as root.",
  );
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Volume group")).toBeNull();
  await fillIn(user, "Dataset", "tank/-opl", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Dataset")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Use a dataset name such as tank/opl, at most 177 characters: parts separated by / with letters, digits, _, ., : or -, none empty, . or .. or starting with -. The pool name comes first and starts with a letter.",
    ),
  );
  await fillIn(user, "Dataset", "tank/opl", dialog);
  await apply(user, dialog);
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "tank",
      spec: { backend: { kind: "zfs", dataset: "tank/opl" }, nodes: [] },
    }),
  );
});

it("creates a Ceph RBD pool", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("ceph"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await chooseKind(user, "Ceph RBD");
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: ceph");
  const dialog = await openPanel(user, "Connection details");
  expect(dialog).toHaveTextContent(
    "Create the Ceph pool first and put ceph.conf and the keyring on each node. Volumes are raw RBD images that every node of the pool can use, and their snapshots hold disks only. Needs Linux nodes with QEMU's rbd driver (qemu-block-extra) and the rbd command (ceph-common).",
  );
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Directory")).toBeNull();
  expect(within(dialog).getByLabelText("Ceph user (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      'The Ceph client ID without the "client." prefix. Uses admin if empty.',
    ),
  );
  expect(within(dialog).getByLabelText("ceph.conf path (optional)")).toHaveAccessibleDescription(
    expect.stringContaining("An absolute path on the nodes, /etc/ceph/ceph.conf if empty."),
  );
  // 서버처럼 이름과 conf 경로를 검사한다.
  await fillIn(user, "Ceph pool", "rbd/opl", dialog);
  await fillIn(user, "Namespace (optional)", "-opl", dialog);
  await fillIn(user, "Ceph user (optional)", "opl user", dialog);
  await fillIn(user, "ceph.conf path (optional)", "ceph.conf", dialog);
  await apply(user, dialog);
  const nameError = "Use 1 to 63 letters, digits, _, . or -, not starting with -.";
  for (const label of ["Ceph pool", "Namespace (optional)", "Ceph user (optional)"]) {
    expect(within(dialog).getByLabelText(label)).toHaveAccessibleDescription(
      expect.stringContaining(nameError),
    );
  }
  expect(within(dialog).getByLabelText("ceph.conf path (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Enter an absolute path (starting with /) without control characters, commas, colons or equals signs.",
    ),
  );
  // 사용자는 `client.` 없이 쓴다.
  await fillIn(user, "Ceph user (optional)", "client.opl", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Ceph user (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      'Write the Ceph user without the "client." prefix, for example opl instead of client.opl.',
    ),
  );
  // 선택 입력을 비우면 보내지 않는다.
  await fillIn(user, "Ceph pool", "rbd", dialog);
  await fillIn(user, "Namespace (optional)", "", dialog);
  await fillIn(user, "Ceph user (optional)", "", dialog);
  await fillIn(user, "ceph.conf path (optional)", "", dialog);
  await apply(user, dialog);
  expect(body).toBeUndefined();
  await create(user);
  expect(await screen.findByText("Created storage pool ceph.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "ceph",
    spec: { backend: { kind: "rbd", pool: "rbd" }, nodes: [] },
  });
});

it("creates a Ceph RBD pool with a namespace, user and ceph.conf", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("ceph"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await chooseKind(user, "Ceph RBD");
  const dialog = await connection(user, [
    ["Ceph pool", "rbd"],
    ["Namespace (optional)", "opl"],
    ["Ceph user (optional)", "opl"],
    ["ceph.conf path (optional)", "/etc/ceph/opl.conf"],
  ]);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "ceph",
      spec: {
        backend: {
          kind: "rbd",
          pool: "rbd",
          namespace: "opl",
          user: "opl",
          conf: "/etc/ceph/opl.conf",
        },
        nodes: [],
      },
    }),
  );
});

it("creates a shared LVM pool", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("san"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await chooseKind(user, "Shared LVM");
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: san");
  const dialog = await openPanel(user, "Connection details");
  expect(dialog).toHaveTextContent(
    "Create the shared volume group (vgcreate --shared) on a LUN every node sees first, and run lvmlockd with sanlock or dlm on each node. Volumes are logical volumes that every node of the pool can use — qcow2 with snapshots, or raw. Needs Linux nodes running as root.",
  );
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Thin pool")).toBeNull();
  // iSCSI는 고를 때만 묻는다.
  const iscsi = within(dialog).getByRole("checkbox", { name: "Log in to an iSCSI target" });
  expect(iscsi).toHaveAccessibleDescription(
    expect.stringContaining(
      "Each node logs in to the target before using the volume group. Leave unchecked when the nodes already see the LUN, such as over Fibre Channel.",
    ),
  );
  expect(within(dialog).queryByLabelText("iSCSI portal")).toBeNull();
  await fillIn(user, "Volume group", "-san", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Volume group")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Use 1 to 127 letters, digits, +, _, . or -, not starting with -, snapshot or pvmove. LVM also reserves . and .. and names containing parts like _tdata or _tmeta.",
    ),
  );
  // 서버처럼 포털과 타깃을 검사한다.
  await user.click(iscsi);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Host name or IP address with an optional port, such as san.lan:3260 or [fd00::5]:3260.",
    ),
  );
  expect(within(dialog).getByLabelText("iSCSI target")).toHaveAccessibleDescription(
    expect.stringContaining("The target name, such as iqn.2003-01.org.example:storage."),
  );
  await fillIn(user, "iSCSI portal", "fd00::5", dialog);
  await fillIn(user, "iSCSI target", "IQN.2003-01.org:opl", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Enter a host name or IP address with an optional :port (1–65535), without spaces, commas or slashes. Put IPv6 addresses in brackets, such as [fd00::5]:3260.",
    ),
  );
  expect(within(dialog).getByLabelText("iSCSI target")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Use a target name starting with iqn., eui. or naa., at most 223 characters of lowercase letters, digits, ., : or -.",
    ),
  );
  await fillIn(user, "Volume group", "san", dialog);
  await fillIn(user, "iSCSI portal", "[[fd00::5]:3260", dialog); // `[[`는 글자 `[`다.
  await fillIn(user, "iSCSI target", "iqn.2003-01.org:opl", dialog);
  await apply(user, dialog);
  expect(body).toBeUndefined();
  await create(user);
  expect(await screen.findByText("Created storage pool san.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "san",
    spec: {
      backend: {
        kind: "lvm-shared",
        vg: "san",
        iscsi: { portal: "[fd00::5]:3260", target: "iqn.2003-01.org:opl" },
      },
      nodes: [],
    },
  });
});

it("creates a shared LVM pool without iSCSI, ignoring a portal typed before unchecking", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("san"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await chooseKind(user, "Shared LVM");
  const dialog = await connection(user, [["Volume group", "san"]]);
  const iscsi = within(dialog).getByRole("checkbox", { name: "Log in to an iSCSI target" });
  await user.click(iscsi);
  await fillIn(user, "iSCSI portal", "bad portal", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    /Enter a host name/,
  );
  // iSCSI를 바꾸면 포털·타깃의 오류를 지운다(다시 골라도 남지 않는다).
  await user.click(iscsi);
  await user.click(iscsi);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Host name or IP address with an optional port, such as san.lan:3260 or [fd00::5]:3260.",
    ),
  );
  expect(within(dialog).getByLabelText("iSCSI portal")).not.toHaveAccessibleDescription(
    /Enter a host name/,
  );
  await user.click(iscsi);
  await apply(user, dialog);
  expect(body).toBeUndefined();
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "san",
      spec: { backend: { kind: "lvm-shared", vg: "san" }, nodes: [] },
    }),
  );
});

it("sends NFS mount options", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("nas"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "nas");
  await chooseKind(user, "NFS");
  const dialog = await connection(user, [
    ["NFS server", "nas.lan"],
    ["Export path", "/srv/vm"],
    ["Mount options (optional)", "vers=4.2,hard"],
  ]);
  await apply(user, dialog);
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "nas",
      spec: {
        backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm", options: "vers=4.2,hard" },
        nodes: [],
      },
    }),
  );
});

// 고른 노드가 모두 빠진 채로 보내면 빈 목록이 되어 모든 노드의 풀이 된다.
it("does not create a pool when the chosen nodes are gone", async () => {
  mockLists({ node: [NODE, { ...NODE, id: "n2", name: "node-b" }] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("fast"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { queryClient } = renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "fast");
  await apply(user, await connection(user, [["Directory", "/srv/fast"]]));
  let dialog = await openPanel(user, "Nodes");
  await user.click(within(dialog).getByRole("switch", { name: "All" }));
  await user.click(within(dialog).getByRole("option", { name: "node-b" }));
  await user.keyboard("{Escape}");
  act(() => {
    queryClient.setQueryData(["list", "node"], { revision: 2, items: [NODE] });
  });
  await create(user);
  expect(await screen.findByRole("group", { name: "Nodes, 1 problem" })).toHaveTextContent(
    "The chosen nodes are no longer in the cluster. Choose again.",
  );
  expect(body).toBeUndefined();
  // 모든 노드로 다시 고르면 만들어진다.
  dialog = await screen.findByRole("dialog", { name: "Nodes" });
  await user.click(within(dialog).getByRole("switch", { name: "All" }));
  await user.keyboard("{Escape}");
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "fast",
      spec: { backend: { kind: "dir", path: "/srv/fast" }, nodes: [] },
    }),
  );
});

it("says when the nodes cannot be read", async () => {
  mockLists({});
  server.use(
    http.get(apiUrl("/nodes"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  const dialog = await openPanel(user, "Nodes");
  expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
  expect(within(dialog).queryByRole("option")).not.toBeInTheDocument();
});

it("fills values from a preset and creates like an existing pool, without its place", async () => {
  const nas = pool("nas", {
    backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm" },
    backups: true,
  });
  mockLists({ node: [NODE], "storage-pool": [nas] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("nas-2"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<PoolsPage />);
  // 프리셋: NFS 공유는 백업도 담는다
  await openCreate(user);
  await user.selectOptions(
    screen.getByRole("combobox", { name: "Preset" }),
    "NFS share (disks, ISO, backups)",
  );
  expect(screen.getByRole("button", { name: /^Kind/ })).toHaveAccessibleName("Kind: NFS");
  expect(screen.getByRole("button", { name: /^Holds/ })).toHaveAccessibleName(
    "Holds: VM disks · ISO images · Backups",
  );
  await expectNoAxeViolations(container, { disable: ["region"] });
  // 바뀐 서랍을 닫으면 버릴지 묻는다
  await user.keyboard("{Escape}");
  await user.click(
    within(await screen.findByRole("alertdialog", { name: "Discard what you entered?" })).getByRole(
      "button",
      { name: "Discard" },
    ),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  // 비슷하게 만들기: 서버·백업은 베끼고 내보내기는 비운다
  await user.click((await rowMenuItem("nas", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create a storage pool" });
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: nas-2");
  expect(screen.getByRole("button", { name: /^Connection/ })).toHaveAccessibleName(
    "Connection details: Choose…",
  );
  await apply(user, await connection(user, [["Export path", "/srv/vm2"]]));
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "nas-2",
      spec: {
        backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm2" },
        nodes: [],
        backups: true,
      },
    }),
  );
});

it("keeps the confirmation open when the pool is still in use", async () => {
  const local = pool("local");
  mockLists({ "storage-pool": [local] });
  server.use(
    http.delete(apiUrl(`/storage-pools/${local.id}`), () =>
      HttpResponse.json({ code: "pool_in_use", message: "in use" }, { status: 409 }),
    ),
  );
  renderPage(<PoolsPage />);
  await screen.findByText("local");
  await userEvent.click((await rowMenuItem("local", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "The pool still has volumes. Delete them first.",
  );
  expect(dialog).toBeVisible();
});

it("deletes an unused pool after confirming", async () => {
  const local = pool("local");
  mockLists({ "storage-pool": [local] });
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/storage-pools/${local.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<PoolsPage />);
  await screen.findByText("local");
  await userEvent.click((await rowMenuItem("local", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Deleted storage pool local.")).toBeInTheDocument();
  expect(deleted).toBe(true);
});

it("hides changes from operators", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  renderPage(<PoolsPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText("local")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create a storage pool" })).not.toBeInTheDocument();
  expect(await rowMenuItem("local", "Delete")).toBeNull();
  await userEvent.keyboard("{Escape}");
  const sheet = await openPool("local", "Settings");
  expect(within(sheet).queryByRole("switch")).not.toBeInTheDocument();
  expect(sheet).toHaveTextContent("Node-local");
});

it("makes a directory pool shared after confirming, only inside the drawer", async () => {
  const local = pool("local");
  mockLists({ "storage-pool": [local] });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/storage-pools/${local.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("local", { shared: true }));
    }),
  );
  renderPage(<PoolsPage />);
  await screen.findByText("local");
  // 줄에는 스위치가 없다
  expect(screen.queryByRole("switch")).toBeNull();
  const sheet = await openPool("local", "Settings");
  const toggle = within(sheet).getByRole("switch", { name: "Shared storage: local" });
  expect(toggle).not.toBeChecked();
  expect(sheet).toHaveTextContent("every node of the pool sees the same files");
  await userEvent.click(toggle);
  const dialog = await screen.findByRole("alertdialog", {
    name: "Make local shared storage?",
  });
  expect(dialog).toHaveTextContent("/srv/local");
  await userEvent.click(within(dialog).getByRole("button", { name: "Make shared" }));
  expect(await screen.findByText("local is now shared storage.")).toBeInTheDocument();
  expect(body).toEqual({ shared: true });
});

it("shows why a shared pool cannot become node-local", async () => {
  const local = pool("local", { shared: true });
  mockLists({ "storage-pool": [local] });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/storage-pools/${local.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        { code: "pool_in_use", message: 'VM "web" is on a different node' },
        { status: 409 },
      );
    }),
  );
  renderPage(<PoolsPage />);
  const sheet = await openPool("local", "Settings");
  const toggle = within(sheet).getByRole("switch", { name: "Shared storage: local" });
  expect(toggle).toBeChecked();
  await userEvent.click(toggle);
  const dialog = await screen.findByRole("alertdialog", { name: "Make local node-local?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Make node-local" }));
  // 지우기의 pool_in_use 문구(볼륨이 남음)가 아니라 이 동작의 문구와 서버가 준 VM 이름
  const alert = await within(dialog).findByRole("alert");
  expect(alert).toHaveTextContent(
    'A VM uses this pool\'s volumes away from the node that created them, or is migrating: VM "web" is on a different node',
  );
  expect(dialog).toBeVisible();
  expect(body).toEqual({ shared: false });
});

// 디렉터리 풀만 공유 여부를 바꿀 수 있다. 다른 풀은 종류가 정한 값을 글로 보인다.
it("shows the sharing of other pools without a switch", async () => {
  mockLists({
    "storage-pool": [
      pool("nas", { backend: { kind: "nfs", server: "nas", export: "/srv/vm" } }),
      pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }),
    ],
  });
  renderPage(<PoolsPage />);
  const sharing = { name: /^Shared storage/ };
  let sheet = await openPool("nas", "Settings");
  expect(sheet).toHaveTextContent("always used by all their nodes");
  expect(within(sheet).queryByRole("switch", sharing)).not.toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  sheet = await openPool("fast", "Settings");
  expect(sheet).toHaveTextContent("Node-local");
  expect(within(sheet).queryByRole("switch", sharing)).not.toBeInTheDocument();
  expect(sheet).toHaveTextContent("Only directory, NFS and CephFS pools hold backups.");
});

it("turns backups on for directory and NFS pools in the drawer", async () => {
  const local = pool("local");
  mockLists({
    "storage-pool": [
      local,
      pool("nas", { backend: { kind: "nfs", server: "nas", export: "/srv/vm" }, backups: true }),
    ],
  });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/storage-pools/${local.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("local", { backups: true }));
    }),
  );
  renderPage(<PoolsPage />);
  let sheet = await openPool("nas", "Settings");
  expect(within(sheet).getByRole("switch", { name: "Store backups: nas" })).toBeChecked();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  sheet = await openPool("local", "Settings");
  const toggle = within(sheet).getByRole("switch", { name: "Store backups: local" });
  expect(toggle).not.toBeChecked();
  await userEvent.click(toggle);
  expect(await screen.findByText("local now stores backups.")).toBeInTheDocument();
  expect(body).toEqual({ backups: true });
});

it("says why backups cannot be turned off and keeps the pool while it holds backups", async () => {
  const bk = pool("bk", { backups: true });
  mockLists({
    "storage-pool": [bk],
    volume: [],
    backup: [backup("web-1", vm("web", "stopped"), 1)],
  });
  server.use(
    http.patch(apiUrl(`/storage-pools/${bk.id}`), () =>
      HttpResponse.json(
        { code: "pool_in_use", message: 'pool "bk" holds backups' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<PoolsPage />);
  await screen.findByText("bk");
  await waitFor(async () =>
    expect(await rowMenuItem("bk", "Delete")).toHaveAccessibleDescription(
      "Delete its backups first.",
    ),
  );
  await userEvent.keyboard("{Escape}");
  const sheet = await openPool("bk", "Settings");
  expect(sheet).toHaveTextContent("1 backup");
  await userEvent.click(within(sheet).getByRole("switch", { name: "Store backups: bk" }));
  // 지우기의 pool_in_use 문구(볼륨이 남음)가 아니라 이 동작의 문구
  expect(
    await screen.findByText(/^The pool still holds backups\. Delete them first\. Details: /),
  ).toBeInTheDocument();
});

it("creates a pool that stores backups", async () => {
  mockLists({ node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("bk"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "bk");
  await apply(user, await connection(user, [["Directory", "/srv/bk"]]));
  let dialog = await openPanel(user, "Holds");
  await user.click(within(dialog).getByLabelText("Store backups"));
  await user.keyboard("{Escape}");
  // 블록 풀은 백업을 담지 못하므로 묻지 않는다.
  await chooseKind(user, "LVM-thin");
  dialog = await openPanel(user, "Holds");
  expect(within(dialog).queryByLabelText("Store backups")).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  await chooseKind(user, "Directory");
  await create(user);
  expect(await screen.findByText("Created storage pool bk.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "bk",
    spec: { backend: { kind: "dir", path: "/srv/bk" }, nodes: [], backups: true },
  });
});

it("marks the pools of the Ceph cluster Orbivisor set up", async () => {
  mockLists({
    "storage-pool": [
      pool("vms", {
        backend: { kind: "rbd", pool: "vmpool", user: "orbivisor", conf: CEPH.managed_conf },
      }),
      pool("ext", { backend: { kind: "rbd", pool: "rbd" } }),
    ],
  });
  server.use(http.get(apiUrl("/ceph"), () => HttpResponse.json(CEPH)));
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const managed = (await within(table).findByText("vms")).closest("tr")!;
  expect(await within(managed).findByText("Orbivisor Ceph")).toBeInTheDocument();
  expect(within(table).getByText("ext").closest("tr")).not.toHaveTextContent("Orbivisor Ceph");
});

it("hides pool creation from a folder storage delegator", async () => {
  // 풀 만들기는 노드 자원이라 루트 cluster.admin만(계획 62 리뷰 1). 폴더의 storage.config는 그 폴더 풀만 다룬다.
  const A = folderId("store");
  const mine = { ...pool("p1"), spec: { ...pool("p1").spec, folder: A } };
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: {},
        contents: { [A]: ["system.read", "storage.config"] },
        objects: [],
      }),
    ),
  );
  mockLists({ folder: [folder("store", "storage")], "storage-pool": [mine] });
  renderPage(<PoolsPage />, { path: "/storage-pools", as: { ...ADMIN, role: "none" } });
  await screen.findByText("p1");
  await waitFor(async () => expect(await rowMenuItem("p1", "Delete")).not.toBeNull());
  expect(screen.queryByRole("button", { name: "Create a storage pool" })).not.toBeInTheDocument();
});

it("leaves the shared switch to cluster admins", async () => {
  // 공유 여부 바꾸기는 루트 cluster.admin이다(리뷰 2, 서버와 같다). storage.config만으로는 글로 보인다.
  mockLists({ "storage-pool": [pool("local")], node: [NODE] });
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.read", "storage.config"],
        root_contents: ["system.read", "cluster.read", "storage.config"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<PoolsPage />, { as: { ...ADMIN, role: "operator" } });
  const sheet = await openPool("local", "Settings");
  await waitFor(() =>
    expect(within(sheet).getByRole("switch", { name: "Store backups: local" })).toBeInTheDocument(),
  );
  expect(within(sheet).queryByRole("switch", { name: "Shared storage: local" })).toBeNull();
  expect(sheet).toHaveTextContent("Only cluster administrators change sharing.");
});

// 계획 78: 백업 풀의 잠금 정책은 늘리기만 된다.
it("raises the backup lock policy of a backup pool but never shrinks it", async () => {
  const bk = pool("bk", { backups: true, backup_lock_days: 30 });
  const web = vm("web", "running");
  const now = Math.floor(Date.now() / 1000);
  // 풀 백업 둘(하나는 60일 정책이면 곧바로 잠기고 하나는 너무 옛것), 풀과 상관없는 저장소 백업 하나
  const fresh = backup("web-1", web, 1, { status: { created_at: now - 10 * 86_400 } });
  const old = backup("web-0", web, 2, { status: { created_at: now - 90 * 86_400 } });
  const inStore = storeBackup("web-2", web, 3, "st", { status: { created_at: now } });
  mockLists({ "storage-pool": [bk, pool("local")], backup: [fresh, old, inStore] });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/storage-pools/${bk.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("bk", { backups: true, backup_lock_days: 60 }));
    }),
  );
  renderPage(<PoolsPage />);
  // 백업 풀이 아니면 정책이 없다.
  let sheet = await openPool("local", "Settings");
  expect(within(sheet).queryByRole("button", { name: "Lock policy of local" })).toBeNull();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  sheet = await openPool("bk", "Settings");
  expect(sheet).toHaveTextContent("Locked 30 days");
  await userEvent.click(within(sheet).getByRole("button", { name: "Lock policy of bk" }));
  const dialog = await screen.findByRole("dialog", { name: "Backup lock policy of bk" });
  expect(dialog).toHaveTextContent("Lock policies can only grow.");
  const days = within(dialog).getByLabelText("Backup lock days");
  expect(days).toHaveAttribute("min", "30");
  await userEvent.clear(days);
  await userEvent.type(days, "10");
  expect(within(dialog).getByText("It cannot be shorter than the current 30 days.")).toBeVisible();
  expect(within(dialog).getByRole("button", { name: "Save" })).toBeDisabled();
  await userEvent.clear(days);
  await userEvent.type(days, "60");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  // 되돌릴 수 없으므로 몇 개가 언제까지 잠기는지 보이고 풀 이름을 치게 한다.
  const confirm = await screen.findByRole("alertdialog", {
    name: "Put a 60-day lock policy on bk?",
  });
  expect(confirm).toHaveTextContent("This cannot be undone.");
  expect(confirm).toHaveTextContent(/^.*1 existing backup is locked right away, until .+\./);
  expect(body).toBeUndefined();
  const set = within(confirm).getByRole("button", { name: "Set policy" });
  expect(set).toBeDisabled();
  await userEvent.type(within(confirm).getByLabelText("Type bk to confirm"), "bk");
  await expectNoAxeViolations(confirm);
  await userEvent.click(set);
  await waitFor(() => expect(body).toEqual({ backup_lock_days: 60 }));
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Backup lock policy of bk" })).toBeNull(),
  );
});

it("hides the backup lock policy without backup.lock", async () => {
  const bk = pool("bk", { backups: true, backup_lock_days: 30 });
  mockLists({ "storage-pool": [bk] });
  // storage.config는 있고 backup.lock은 없다(폴더로 물려받은 풀 관리자처럼).
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "storage.config"],
        root_contents: ["storage.config"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<PoolsPage />, { as: { ...ADMIN, role: "operator" } });
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const row = (await within(table).findByText("bk")).closest("tr")!;
  expect(row).toHaveTextContent("Backups · 30 d lock");
  const sheet = await openPool("bk", "Settings");
  // 풀은 바꿀 수 있다(백업 스위치) — 정책 단추만 없다.
  await waitFor(() =>
    expect(within(sheet).getByRole("switch", { name: "Store backups: bk" })).toBeVisible(),
  );
  expect(within(sheet).queryByRole("button", { name: "Lock policy of bk" })).toBeNull();
});

it("shows the permissions of a pool in its drawer to delegators", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  renderPage(<PoolsPage />);
  await screen.findByText("local");
  await userEvent.click((await rowMenuItem("local", "Permissions"))!);
  const sheet = await screen.findByRole("dialog", { name: "local" });
  expect(within(sheet).getByRole("tab", { name: "Permissions" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

// 볼륨 목록을 읽기 전·읽지 못했을 때는 쓰지 않는 풀인지 모른다.
it("does not offer a delete without the volumes", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  server.use(
    http.get(apiUrl("/volumes"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<PoolsPage />);
  await screen.findByText("local");
  const del = await rowMenuItem("local", "Delete");
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription(
    "Can't check this pool's volumes and backups yet, so it can't be deleted.",
  );
});

// 리뷰 1: "디스크 전체"·주의 아이콘은 숫자를 보인 노드(가장 찬 노드)의 것만 말한다.
it("labels the whole disk only when the node whose usage is shown shares it", async () => {
  const dev = "/dev/mapper/rl-root";
  const b = { ...NODE, id: "n2", name: "node-b" };
  mockLists({
    "storage-pool": [pool("local"), pool("bk", { backups: true, nodes: ["n1"] })],
    node: [
      {
        ...NODE,
        status: {
          ...NODE.status,
          pools: {
            local: poolState("local", { device: dev, available_bytes: 100 * 1024 ** 3 }),
            bk: poolState("bk", { device: dev, available_bytes: 100 * 1024 ** 3 }),
          },
        },
      },
      {
        ...b,
        status: {
          ...b.status,
          pools: {
            local: poolState("local", { device: "/dev/sdb1", available_bytes: 8 * 1024 ** 3 }),
          },
        },
      },
    ],
  });
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const local = (await within(table).findByText("local")).closest("tr")!;
  expect((await within(local).findAllByText(/120 \/ 128 GiB/)).length).toBeGreaterThan(0);
  // 가장 찬 노드(node-b)는 디스크를 나눠 쓰지 않는다
  expect(local.querySelector("[data-disk-wide]")).toBeNull();
  const bk = within(table).getByText("bk").closest("tr")!;
  expect(bk.querySelector("[data-disk-wide]")).not.toBeNull();
});

it("sorts the state column by severity", async () => {
  mockLists({
    "storage-pool": [pool("aa"), pool("bb"), pool("cc")],
    node: [
      {
        ...NODE,
        status: {
          ...NODE.status,
          pools: { aa: poolState("aa"), bb: poolState("bb", { ready: false, error: "x" }) },
        },
      },
    ],
  });
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  await within(table).findByText("Not ready");
  await userEvent.click(within(table).getByRole("button", { name: /^State/ }));
  const names = () =>
    within(table)
      .getAllByRole("row")
      .slice(1)
      .map((r) => within(r).getAllByRole("cell")[0]!.textContent);
  // 심각한 차례: 준비됨 < 모름 < 준비 안 됨(이름 차례면 aa·bb·cc다)
  await waitFor(() => expect(names()).toEqual(["bb", "cc", "aa"]));
  await userEvent.click(within(table).getByRole("button", { name: /^State/ }));
  await waitFor(() => expect(names()).toEqual(["aa", "cc", "bb"]));
});

it("clears an address for a pool that does not exist and does not open a later one", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const { router } = renderPage(<PoolsPage />, {
    path: "/storage-pools",
    url: "/storage-pools?pool=gone&tab=settings",
  });
  expect(await screen.findByText("Storage pool gone was not found.")).toBeInTheDocument();
  await waitFor(() => expect(router.state.location.search).toBe(""));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("closes the drawer of a pool deleted while it is open and focuses the list", async () => {
  mockLists({ "storage-pool": [pool("local"), pool("bk")] });
  const { router, queryClient } = renderPage(<PoolsPage />, { path: "/storage-pools" });
  await userEvent.click(await screen.findByRole("button", { name: "bk" }));
  await screen.findByRole("dialog", { name: "bk" });
  act(() =>
    queryClient.setQueryData(["list", "storage-pool"], { revision: 2, items: [pool("local")] }),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(router.state.location.search).toBe("");
  // 알림 없이 닫는다(지운 쪽이 이미 알렸다)
  expect(screen.queryByText("Storage pool bk was not found.")).toBeNull();
  await waitFor(() => expect(screen.getByRole("heading", { name: "Storage pools" })).toHaveFocus());
});

it("returns focus to the opener when Back closes the drawer", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const { router } = renderPage(<PoolsPage />, { path: "/storage-pools" });
  const open = await screen.findByRole("button", { name: "local" });
  await userEvent.click(open);
  await screen.findByRole("dialog", { name: "local" });
  await act(() => router.navigate(-1));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(open).toHaveFocus());
});

it("keeps the row-opened state when the table writes the address, so closing goes back", async () => {
  mockLists({ "storage-pool": [pool("local")] });
  const { router } = renderPage(<PoolsPage />, { path: "/storage-pools" });
  await userEvent.click(await screen.findByRole("button", { name: "local" }));
  await screen.findByRole("dialog", { name: "local" });
  // 서랍이 열린 채 표가 주소를 바꿔 쓴다(정렬) — 서랍을 줄에서 열었다는 기록 상태가 남아야 한다
  fireEvent.click(screen.getByRole("button", { name: /^Name/, hidden: true }));
  await waitFor(() => expect(router.state.location.search).toContain("sort=name"));
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  // 닫기는 "뒤로"였다 — 서랍을 열기 전의 주소
  expect(router.state.location.search).toBe("");
});

/** 계획 127-5: 모든 노드가 `volume-wipe`를 아는 노드 */
const WIPE_NODE = {
  ...NODE,
  status: { ...NODE.status, features: [...(NODE.status.features ?? []), "volume-wipe"] },
};

it("creates a pool that wipes disks on delete, only when every node knows it", async () => {
  mockLists({ node: [WIPE_NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("thin"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  await name(user, "wiped");
  let dialog = await connection(user, [["Directory", "/srv/wiped"]]);
  await apply(user, dialog);
  // 기본은 없음
  expect(screen.getByRole("button", { name: /^Wipe on delete/ })).toHaveAccessibleName(
    "Wipe on delete: None",
  );
  dialog = await openPanel(user, "Wipe on delete");
  expect(dialog).toHaveTextContent("backups, replicas and snapshots are not wiped");
  expect(within(dialog).getByRole("option", { name: /^Discard/ })).toHaveTextContent(
    "Hands the blocks back to the storage.",
  );
  await choose(user, dialog, "Overwrite with zeros");
  expect(screen.getByRole("button", { name: /^Wipe on delete/ })).toHaveAccessibleName(
    "Wipe on delete: Overwrite with zeros",
  );
  await create(user);
  await vi.waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "wiped",
    spec: {
      backend: { kind: "dir", path: "/srv/wiped" },
      nodes: [],
      wipe_on_delete: "zero",
    },
  });
});

it("hides the wipe choice while a node does not know it", async () => {
  mockLists({ node: [NODE] });
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await openCreate(user);
  expect(screen.getByRole("button", { name: /^Kind/ })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Wipe on delete/ })).toBeNull();
});

it("shows and changes the wipe on delete of a pool", async () => {
  mockLists({ "storage-pool": [pool("local", { wipe_on_delete: "zero" })], node: [WIPE_NODE] });
  let body: unknown;
  server.use(
    http.patch(apiUrl("/storage-pools/:key"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("local", { wipe_on_delete: "discard" }));
    }),
  );
  renderPage(<PoolsPage />, { path: "/storage-pools", url: "/storage-pools?pool=local" });
  const sheet = await screen.findByRole("dialog", { name: "local" });
  expect(await within(sheet).findByText("Overwrite with zeros")).toBeInTheDocument();
  await userEvent.click(within(sheet).getByRole("tab", { name: "Settings" }));
  const select = within(sheet).getByRole("combobox", { name: "Wipe on delete" });
  expect(select).toHaveValue("zero");
  await userEvent.selectOptions(select, "discard");
  await vi.waitFor(() => expect(body).toEqual({ wipe_on_delete: "discard" }));
});
