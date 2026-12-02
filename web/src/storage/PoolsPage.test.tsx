import { act, screen, waitFor, within } from "@testing-library/react";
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
import { apiUrl, server } from "@/test/server";

it("lists pools with their nodes, space and volumes", async () => {
  mockLists({
    "storage-pool": [
      pool("local"),
      pool("busy", { nodes: ["n1"] }),
      pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }),
      pool("tank", { backend: { kind: "zfs", dataset: "tank/opl" } }),
      pool("ceph", { backend: { kind: "rbd", pool: "rbd", namespace: "opl" } }),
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
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const local = (await within(table).findByText("local")).closest("tr")!;
  expect(local).toHaveTextContent("Directory");
  expect(local).toHaveTextContent("/srv/local");
  expect(local).toHaveTextContent("All nodes");
  expect(local).toHaveTextContent("node-a: Ready");
  // 용량은 노드가 알린 값이다.
  expect(local).toHaveTextContent("64 GiB / 128 GiB");
  const busy = within(table).getByText("busy").closest("tr")!;
  expect(busy).toHaveTextContent("node-a");
  expect(busy).not.toHaveTextContent("All nodes");
  expect(within(busy).getByRole("button", { name: "Delete busy" })).toBeDisabled();
  // 지울 수 없는 이유를 행에 글로 보인다.
  expect(busy).toHaveTextContent("Delete its volumes first.");
  expect(within(local).getByRole("button", { name: "Delete local" })).toBeEnabled();
  expect(local).not.toHaveTextContent("Delete its volumes first.");
  const fast = within(table).getByText("fast").closest("tr")!;
  expect(fast).toHaveTextContent("LVM-thin");
  expect(fast).toHaveTextContent("vg0/tp");
  expect(fast).toHaveTextContent("node-a: No status reported yet");
  const tank = within(table).getByText("tank").closest("tr")!;
  expect(tank).toHaveTextContent("ZFS");
  expect(tank).toHaveTextContent("tank/opl");
  const ceph = within(table).getByText("ceph").closest("tr")!;
  expect(ceph).toHaveTextContent("Ceph RBD");
  expect(ceph).toHaveTextContent("rbd/opl");
  const san = within(table).getByText("san").closest("tr")!;
  expect(san).toHaveTextContent("Shared LVM");
  expect(san).toHaveTextContent("san @ 10.0.0.5:3260 iqn.2003-01.org:opl");
});

it("shows each node's pool state and space", async () => {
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
            local: poolState("local", { available_bytes: 1024 ** 3 }),
          },
        },
      },
      {
        ...b,
        status: {
          ...b.status,
          pools: {
            nas: poolState("nas"),
            local: poolState("local", { available_bytes: 2 * 1024 ** 3 }),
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
  expect(row).toHaveTextContent("NFS");
  expect(row).toHaveTextContent("[fd00::5]:/srv/vm");
  expect(row).toHaveTextContent("node-a: Not ready");
  expect(row).toHaveTextContent("access denied by server");
  expect(row).toHaveTextContent("node-b: Ready");
  expect(row).toHaveTextContent("node-c: No status reported yet");
  expect(row).toHaveTextContent("node-d: Offline");
  // 공유 풀은 첫 준비된 노드의 값 하나다.
  const space = within(row).getAllByRole("cell")[6];
  expect(space).toHaveTextContent(/^64 GiB \/ 128 GiB$/);
  // 로컬 풀은 준비된 노드마다 값을 보인다.
  const local = within(table).getByText("local").closest("tr")!;
  expect(within(local).getAllByRole("cell")[6]).toHaveTextContent(
    "node-a: 1 GiB / 128 GiBnode-b: 2 GiB / 128 GiB",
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
  const local = (await screen.findByText("local")).closest("tr")!;
  expect(within(local).getByRole("button", { name: "Delete local" })).toBeDisabled();
  expect(within(local).getAllByRole("cell").at(-3)).toHaveTextContent("—");
});

it("creates a pool on the chosen nodes", async () => {
  mockLists({ node: [NODE, { ...NODE, id: "n2", name: "node-b" }] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("fast"), { status: 201 });
    }),
  );
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "Fast");
  await userEvent.type(within(dialog).getByLabelText("Directory"), "srv/fast");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByText(/lowercase letters/)).toBeVisible();
  expect(within(dialog).getByText("Enter an absolute path (starting with /).")).toBeVisible();
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "fast");
  await userEvent.clear(within(dialog).getByLabelText("Directory"));
  await userEvent.type(within(dialog).getByLabelText("Directory"), "/srv/fast");
  await userEvent.click(await within(dialog).findByRole("checkbox", { name: "node-b" }));
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  await vi.waitFor(() => expect(body).toBeDefined());
  expect(await screen.findByText("Created storage pool fast.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "fast",
    spec: { backend: { kind: "dir", path: "/srv/fast" }, nodes: ["n2"] },
  });
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "shared");
  await userEvent.type(within(dialog).getByLabelText("Directory"), "/mnt/vm");
  const shared = within(dialog).getByRole("checkbox", { name: "Shared storage" });
  expect(shared).toHaveAccessibleDescription(
    expect.stringContaining(
      "Check when every node sees the same files at this path, such as an NFS share mounted outside Orbivisor.",
    ),
  );
  await userEvent.click(shared);
  // NFS 풀은 늘 공유라 고를 것이 없다.
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "nfs");
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "dir");
  expect(within(dialog).getByRole("checkbox", { name: "Shared storage" })).toBeChecked();
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "nas");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "nfs");
  expect(within(dialog).queryByLabelText("Directory")).not.toBeInTheDocument();
  await userEvent.type(within(dialog).getByLabelText("NFS server"), "[[fd00::5]"); // `[[`는 글자 `[`다.
  await userEvent.type(within(dialog).getByLabelText("Export path"), "srv/vm");
  await userEvent.type(within(dialog).getByLabelText("Mount options (optional)"), "vers=4.2, hard");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  await userEvent.clear(within(dialog).getByLabelText("Mount options (optional)"));
  await userEvent.type(within(dialog).getByLabelText("Mount options (optional)"), "vers=4.2,Exec");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByLabelText("Mount options (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(optionsError),
  );
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("NFS server"));
  await userEvent.type(within(dialog).getByLabelText("NFS server"), "fd00::5");
  await userEvent.clear(within(dialog).getByLabelText("Export path"));
  await userEvent.type(within(dialog).getByLabelText("Export path"), "/srv/vm");
  await userEvent.clear(within(dialog).getByLabelText("Mount options (optional)"));
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "fast");
  await userEvent.click(within(dialog).getByRole("checkbox", { name: "Shared storage" }));
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "lvm-thin");
  expect(within(dialog).getByLabelText("Kind")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Create the volume group and thin pool on each node first. Volumes are raw thin volumes kept on the node that creates them, and their snapshots hold disks only. Needs Linux nodes running as root.",
    ),
  );
  // 노드 로컬 풀이라 공유를 고를 수 없고, 디렉터리·NFS 입력도 없다.
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Directory")).toBeNull();
  expect(within(dialog).queryByLabelText("NFS server")).toBeNull();
  await userEvent.type(within(dialog).getByLabelText("Volume group"), "-vg");
  await userEvent.type(within(dialog).getByLabelText("Thin pool"), "thin pool");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  const nameError =
    "Use 1 to 127 letters, digits, +, _, . or -, not starting with -, snapshot or pvmove. LVM also reserves . and .. and names containing parts like _tdata or _tmeta.";
  expect(within(dialog).getByLabelText("Volume group")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(within(dialog).getByLabelText("Thin pool")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("Volume group"));
  await userEvent.type(within(dialog).getByLabelText("Volume group"), "vg0");
  await userEvent.clear(within(dialog).getByLabelText("Thin pool"));
  await userEvent.type(within(dialog).getByLabelText("Thin pool"), "tp");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "tank");
  await userEvent.click(within(dialog).getByRole("checkbox", { name: "Shared storage" }));
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "zfs");
  expect(within(dialog).getByLabelText("Kind")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Create the dataset on each node first. Volumes are raw zvols kept on the node that creates them, and their snapshots hold disks only. Disks can only revert to their latest snapshot. Needs Linux nodes running as root.",
    ),
  );
  // 노드 로컬 풀이라 공유를 고를 수 없고, 다른 종류의 입력도 없다.
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Directory")).toBeNull();
  expect(within(dialog).queryByLabelText("Volume group")).toBeNull();
  await userEvent.type(within(dialog).getByLabelText("Dataset"), "tank/-opl");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByLabelText("Dataset")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Use a dataset name such as tank/opl, at most 177 characters: parts separated by / with letters, digits, _, ., : or -, none empty, . or .. or starting with -. The pool name comes first and starts with a letter.",
    ),
  );
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("Dataset"));
  await userEvent.type(within(dialog).getByLabelText("Dataset"), "tank/opl");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  // 디렉터리 풀에서 고른 공유는 보내지 않는다.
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "ceph");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "rbd");
  expect(within(dialog).getByLabelText("Kind")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Create the Ceph pool first and put ceph.conf and the keyring on each node. Volumes are raw RBD images that every node of the pool can use, and their snapshots hold disks only. Needs Linux nodes with QEMU's rbd driver (qemu-block-extra) and the rbd command (ceph-common).",
    ),
  );
  // 늘 공유라 고를 것이 없고, 다른 종류의 입력도 없다.
  expect(within(dialog).queryByRole("checkbox", { name: "Shared storage" })).toBeNull();
  expect(within(dialog).queryByLabelText("Directory")).toBeNull();
  expect(within(dialog).queryByLabelText("Dataset")).toBeNull();
  expect(within(dialog).getByLabelText("Ceph user (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      'The Ceph client ID without the "client." prefix. Uses admin if empty.',
    ),
  );
  expect(within(dialog).getByLabelText("ceph.conf path (optional)")).toHaveAccessibleDescription(
    expect.stringContaining("An absolute path on the nodes, /etc/ceph/ceph.conf if empty."),
  );
  // 서버처럼 이름과 conf 경로를 검사한다.
  await userEvent.type(within(dialog).getByLabelText("Ceph pool"), "rbd/opl");
  await userEvent.type(within(dialog).getByLabelText("Namespace (optional)"), "-opl");
  await userEvent.type(within(dialog).getByLabelText("Ceph user (optional)"), "opl user");
  await userEvent.type(within(dialog).getByLabelText("ceph.conf path (optional)"), "ceph.conf");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  const nameError = "Use 1 to 63 letters, digits, _, . or -, not starting with -.";
  expect(within(dialog).getByLabelText("Ceph pool")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(within(dialog).getByLabelText("Namespace (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(within(dialog).getByLabelText("Ceph user (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(nameError),
  );
  expect(within(dialog).getByLabelText("ceph.conf path (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Enter an absolute path (starting with /) without control characters, commas, colons or equals signs.",
    ),
  );
  expect(body).toBeUndefined();
  // 사용자는 `client.` 없이 쓴다.
  await userEvent.clear(within(dialog).getByLabelText("Ceph user (optional)"));
  await userEvent.type(within(dialog).getByLabelText("Ceph user (optional)"), "client.opl");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByLabelText("Ceph user (optional)")).toHaveAccessibleDescription(
    expect.stringContaining(
      'Write the Ceph user without the "client." prefix, for example opl instead of client.opl.',
    ),
  );
  expect(body).toBeUndefined();

  // 선택 입력을 비우면 보내지 않는다.
  await userEvent.clear(within(dialog).getByLabelText("Ceph pool"));
  await userEvent.type(within(dialog).getByLabelText("Ceph pool"), "rbd");
  await userEvent.clear(within(dialog).getByLabelText("Namespace (optional)"));
  await userEvent.clear(within(dialog).getByLabelText("Ceph user (optional)"));
  await userEvent.clear(within(dialog).getByLabelText("ceph.conf path (optional)"));
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Created storage pool ceph.")).toBeInTheDocument();
  // 공유 여부는 서버가 정한다.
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "ceph");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "rbd");
  await userEvent.type(within(dialog).getByLabelText("Ceph pool"), "rbd");
  await userEvent.type(within(dialog).getByLabelText("Namespace (optional)"), "opl");
  await userEvent.type(within(dialog).getByLabelText("Ceph user (optional)"), "opl");
  await userEvent.type(
    within(dialog).getByLabelText("ceph.conf path (optional)"),
    "/etc/ceph/opl.conf",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "san");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "lvm-shared");
  expect(within(dialog).getByLabelText("Kind")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Create the shared volume group (vgcreate --shared) on a LUN every node sees first, and run lvmlockd with sanlock or dlm on each node. Volumes are raw logical volumes that every node of the pool can use, without snapshots. Needs Linux nodes running as root.",
    ),
  );
  // 늘 공유라 고를 것이 없고, 다른 종류의 입력도 없다.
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
  await userEvent.type(within(dialog).getByLabelText("Volume group"), "-san");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByLabelText("Volume group")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Use 1 to 127 letters, digits, +, _, . or -, not starting with -, snapshot or pvmove. LVM also reserves . and .. and names containing parts like _tdata or _tmeta.",
    ),
  );
  expect(body).toBeUndefined();

  // 서버처럼 포털과 타깃을 검사한다.
  await userEvent.click(iscsi);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Host name or IP address with an optional port, such as san.lan:3260 or [fd00::5]:3260.",
    ),
  );
  expect(within(dialog).getByLabelText("iSCSI target")).toHaveAccessibleDescription(
    expect.stringContaining("The target name, such as iqn.2003-01.org.example:storage."),
  );
  await userEvent.type(within(dialog).getByLabelText("iSCSI portal"), "fd00::5");
  await userEvent.type(within(dialog).getByLabelText("iSCSI target"), "IQN.2003-01.org:opl");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("Volume group"));
  await userEvent.type(within(dialog).getByLabelText("Volume group"), "san");
  await userEvent.clear(within(dialog).getByLabelText("iSCSI portal"));
  await userEvent.type(within(dialog).getByLabelText("iSCSI portal"), "[[fd00::5]:3260"); // `[[`는 글자 `[`다.
  await userEvent.clear(within(dialog).getByLabelText("iSCSI target"));
  await userEvent.type(within(dialog).getByLabelText("iSCSI target"), "iqn.2003-01.org:opl");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Created storage pool san.")).toBeInTheDocument();
  // 공유 여부는 서버가 정한다.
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "san");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "lvm-shared");
  await userEvent.type(within(dialog).getByLabelText("Volume group"), "san");
  const iscsi = within(dialog).getByRole("checkbox", { name: "Log in to an iSCSI target" });
  await userEvent.click(iscsi);
  await userEvent.type(within(dialog).getByLabelText("iSCSI portal"), "bad portal");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    /Enter a host name/,
  );
  expect(body).toBeUndefined();
  // iSCSI를 바꾸면 포털·타깃의 오류를 지운다(다시 골라도 남지 않는다).
  await userEvent.click(iscsi);
  await userEvent.click(iscsi);
  expect(within(dialog).getByLabelText("iSCSI portal")).toHaveAccessibleDescription(
    expect.stringContaining(
      "Host name or IP address with an optional port, such as san.lan:3260 or [fd00::5]:3260.",
    ),
  );
  expect(within(dialog).getByLabelText("iSCSI target")).toHaveAccessibleDescription(
    expect.stringContaining("The target name, such as iqn.2003-01.org.example:storage."),
  );
  await userEvent.click(iscsi);
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "nas");
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "nfs");
  await userEvent.type(within(dialog).getByLabelText("NFS server"), "nas.lan");
  await userEvent.type(within(dialog).getByLabelText("Export path"), "/srv/vm");
  await userEvent.type(within(dialog).getByLabelText("Mount options (optional)"), "vers=4.2,hard");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  const { queryClient } = renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "fast");
  await userEvent.type(within(dialog).getByLabelText("Directory"), "/srv/fast");
  await userEvent.click(await within(dialog).findByRole("checkbox", { name: "node-b" }));
  act(() => {
    queryClient.setQueryData(["list", "node"], { revision: 2, items: [NODE] });
  });
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByRole("group", { name: "Nodes" })).toHaveAccessibleDescription(
    expect.stringContaining("The chosen nodes are no longer in the cluster. Choose again."),
  );
  expect(body).toBeUndefined();
  // 빠진 노드는 고른 목록에서도 지웠으므로 다시 보내면 모든 노드의 풀이 된다.
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
  const nodes = within(dialog).getByRole("group", { name: "Nodes" });
  expect(within(nodes).queryByRole("checkbox")).not.toBeInTheDocument();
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
  await userEvent.click(await screen.findByRole("button", { name: "Delete local" }));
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
  await userEvent.click(await screen.findByRole("button", { name: "Delete local" }));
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
  expect(screen.queryByRole("button", { name: "Delete local" })).not.toBeInTheDocument();
  expect(screen.queryByRole("switch")).not.toBeInTheDocument();
  expect(screen.getByText("local").closest("tr")).toHaveTextContent("Node-local");
});

it("makes a directory pool shared after confirming", async () => {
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
  const toggle = await screen.findByRole("switch", { name: "Shared storage: local" });
  expect(toggle).not.toBeChecked();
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
  const toggle = await screen.findByRole("switch", { name: "Shared storage: local" });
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

// 디렉터리 풀만 공유 여부를 바꿀 수 있다. 다른 풀과 바꿀 수 없는 사용자에게는 글로만 보인다.
it("shows the sharing of other pools without a switch", async () => {
  mockLists({
    "storage-pool": [
      pool("local"),
      pool("nas", { backend: { kind: "nfs", server: "nas", export: "/srv/vm" } }),
      pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }),
    ],
  });
  renderPage(<PoolsPage />);
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const nas = (await within(table).findByText("nas")).closest("tr")!;
  const sharing = { name: /^Shared storage/ };
  expect(nas).toHaveTextContent("Shared");
  expect(within(nas).queryByRole("switch", sharing)).not.toBeInTheDocument();
  const fast = within(table).getByText("fast").closest("tr")!;
  expect(fast).toHaveTextContent("Node-local");
  expect(within(fast).queryByRole("switch", sharing)).not.toBeInTheDocument();
  expect(within(table).getAllByRole("switch", sharing)).toHaveLength(1);
});

it("turns backups on for directory and NFS pools only", async () => {
  const local = pool("local");
  mockLists({
    "storage-pool": [
      local,
      pool("nas", { backend: { kind: "nfs", server: "nas", export: "/srv/vm" }, backups: true }),
      pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }),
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
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const backups = { name: /^Store backups/ };
  expect(await within(table).findByRole("switch", { name: "Store backups: nas" })).toBeChecked();
  const fast = within(table).getByText("fast").closest("tr")!;
  expect(within(fast).queryByRole("switch", backups)).not.toBeInTheDocument();
  expect(within(table).getAllByRole("switch", backups)).toHaveLength(2);
  const toggle = within(table).getByRole("switch", { name: "Store backups: local" });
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
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const row = (await within(table).findByText("bk")).closest("tr")!;
  expect(await within(row).findByText("1 backup")).toBeInTheDocument();
  expect(within(row).getByRole("button", { name: "Delete bk" })).toBeDisabled();
  await userEvent.click(within(row).getByRole("switch", { name: "Store backups: bk" }));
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
  renderPage(<PoolsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create a storage pool" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "bk");
  await userEvent.type(within(dialog).getByLabelText("Directory"), "/srv/bk");
  await userEvent.click(within(dialog).getByLabelText("Store backups"));
  // 블록 풀은 백업을 담지 못하므로 묻지 않는다.
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "lvm-thin");
  expect(within(dialog).queryByLabelText("Store backups")).not.toBeInTheDocument();
  await userEvent.selectOptions(within(dialog).getByLabelText("Kind"), "dir");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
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
  expect(await screen.findByRole("button", { name: "Delete p1" })).toBeInTheDocument();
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
  expect(await screen.findByText("local")).toBeInTheDocument();
  await waitFor(() =>
    expect(screen.queryByRole("switch", { name: "Shared storage: local" })).not.toBeInTheDocument(),
  );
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
  const table = await screen.findByRole("table", { name: "Storage pools" });
  const row = (await within(table).findByText("bk")).closest("tr")!;
  expect(row).toHaveTextContent("Locked 30 days");
  // 백업 풀이 아니면 정책이 없다.
  expect(within(table).queryByRole("button", { name: "Lock policy of local" })).toBeNull();
  await userEvent.click(within(row).getByRole("button", { name: "Lock policy of bk" }));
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
  expect(row).toHaveTextContent("Locked 30 days");
  // 풀은 바꿀 수 있다(백업 스위치) — 정책 단추만 없다.
  expect(within(row).getByRole("switch", { name: "Store backups: bk" })).toBeVisible();
  expect(within(row).queryByRole("button", { name: "Lock policy of bk" })).toBeNull();
});
