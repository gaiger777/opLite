// Ceph 빠른 카드(CX-11): OSD(디스크 여럿)·풀·클라이언트 — 요청 본문은 옛 대화상자와 같다.
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";
import { toast } from "sonner";

import type { Node } from "@/api/types";
import { ClientsCard, FsCard, OsdCard, PoolCard } from "@/ceph/create/quick";
import { resetTasks } from "@/tasks/tasks";
import { CEPH, CEPH_STATUS, DISKS, NODE, pool, task } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const NODE_B: Node = { ...NODE, id: "n2", name: "node-b" };
const NODE_E: Node = { ...NODE, id: "n5", name: "node-e" };
const NODE_F: Node = { ...NODE, id: "n6", name: "node-f" };
const BY_ID = "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4";

/** `path`에 보낸 본문을 모은다(`fail`번째 요청은 409). */
function accept(path: string, fail?: number) {
  const sent: unknown[] = [];
  let n = 0;
  server.use(
    http.post(apiUrl(path), async ({ request }) => {
      n += 1;
      if (n === fail) {
        return HttpResponse.json(
          { code: "disk_in_use", message: "busy right now" },
          { status: 409 },
        );
      }
      sent.push(await request.json());
      return HttpResponse.json(task(`t-${n}`, "ceph-osd-add", "c1"), { status: 202 });
    }),
  );
  return sent;
}

function osd(fail?: number) {
  mockLists({ node: [NODE, NODE_B] });
  server.use(
    http.get(apiUrl("/nodes/:key/disks"), ({ params }) =>
      HttpResponse.json(params.key === "n1" ? DISKS : [DISKS[1]]),
    ),
  );
  const sent = accept("/ceph/osds", fail);
  const onClose = vi.fn();
  renderPage(<OsdCard onClose={onClose} />);
  return { sent, onClose, user: userEvent.setup() };
}

it("adds OSDs on several disks of a node, erasing one only after its name is typed", async () => {
  const { sent, onClose, user } = osd();
  const card = await screen.findByRole("form", { name: "Add Ceph disks (OSDs)" });
  // 쓰는 중인 디스크는 고를 수 없고 이유를 보인다.
  expect(await within(card).findByRole("checkbox", { name: "/dev/sda" })).toBeDisabled();
  expect(within(card).getByText(/In use — system disk/)).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Choose at least one disk.");
  await user.click(within(card).getByRole("checkbox", { name: "/dev/sdb" }));
  await user.click(within(card).getByRole("checkbox", { name: "/dev/sdc" }));
  expect(
    within(card).getByText(
      "The disk is not empty: gpt partition table, ext4 filesystem. Everything on it is erased.",
    ),
  ).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Type /dev/sdc to erase it.");
  expect(sent).toEqual([]);
  await user.type(within(card).getByLabelText("Type /dev/sdc to erase all data on it"), "sdc");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  // 확인한 디스크는 by-id 경로로 보낸다.
  expect(sent).toEqual([
    { node: "n1", device: BY_ID, wipe: false },
    { node: "n1", device: "/dev/sdc", wipe: true },
  ]);
  expect(await screen.findByText("Add a Ceph OSD on node-a /dev/sdc")).toBeInTheDocument();
});

it("reads the disks of the chosen node", async () => {
  const { user } = osd();
  await screen.findByRole("checkbox", { name: "/dev/sdc" });
  await user.selectOptions(screen.getByLabelText("Node"), "node-b");
  await waitFor(() =>
    expect(screen.queryByRole("checkbox", { name: "/dev/sdc" })).not.toBeInTheDocument(),
  );
  expect(screen.getByRole("checkbox", { name: "/dev/sdb" })).not.toBeChecked();
});

it("shows why the server refused a disk and retries only the disks not sent", async () => {
  const { sent, onClose, user } = osd(2);
  await user.click(await screen.findByRole("checkbox", { name: "/dev/sdb" }));
  await user.click(screen.getByRole("checkbox", { name: "/dev/sdc" }));
  await user.type(screen.getByLabelText("Type /dev/sdc to erase all data on it"), "/dev/sdc");
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "The disk cannot be used as a Ceph disk (OSD): busy right now",
  );
  expect(sent).toEqual([{ node: "n1", device: BY_ID, wipe: false }]);
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent).toEqual([
    { node: "n1", device: BY_ID, wipe: false },
    { node: "n1", device: "/dev/sdc", wipe: true },
  ]);
});

function poolCard(hosts: number | undefined) {
  mockLists({ "storage-pool": [pool("ceph")] });
  const sent = accept("/ceph/pools");
  renderPage(<PoolCard hosts={hosts} onClose={() => {}} />);
  return { sent, user: userEvent.setup() };
}

it("creates a pool named apart from the others with three copies by default", async () => {
  const { sent, user } = poolCard(4);
  await waitFor(() => expect(screen.getByLabelText("Name")).toHaveValue("ceph-2"));
  expect(screen.getByRole("button", { name: /Copies \(size\).*3/ })).toHaveAccessibleName(
    /4 nodes have Ceph disks/,
  );
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(
    await screen.findByText("Create Ceph pool ceph-2 as storage pool ceph-2 (size 3)"),
  ).toBeInTheDocument();
  expect(sent).toEqual([{ name: "ceph-2", size: 3 }]);
});

it("warns about two copies and sends the Ceph pool name", async () => {
  const { sent, user } = poolCard(2);
  expect(await screen.findByText(/Size 2 can lose data/)).toBeInTheDocument();
  await user.clear(screen.getByLabelText("Name"));
  await user.type(screen.getByLabelText("Name"), "vms");
  await user.click(screen.getByRole("button", { name: /^Ceph pool/ }));
  await user.type(screen.getByLabelText("Ceph pool"), "rbd-vms");
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "vms", size: 2, pool: "rbd-vms" }]));
});

it("asks before keeping a single copy", async () => {
  const { sent, user } = poolCard(1);
  expect(await screen.findByText(/Size 1 keeps a single copy/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Confirm that a single copy has no redundancy.",
  );
  expect(sent).toEqual([]);
  await user.click(screen.getByLabelText("I understand that there is no redundancy"));
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "ceph-2", size: 1 }]));
});

it("follows the host count that arrives after opening until a size is chosen", async () => {
  mockLists({ "storage-pool": [] });
  let arrive: (hosts: number) => void = () => {};
  function Late() {
    const [hosts, setHosts] = useState<number>();
    arrive = setHosts;
    return <PoolCard hosts={hosts} onClose={() => {}} />;
  }
  renderPage(<Late />);
  const user = userEvent.setup();
  const size = await screen.findByRole("button", { name: /^Copies \(size\)/ });
  expect(size).toHaveTextContent("3");
  act(() => arrive(1));
  expect(size).toHaveTextContent("1");
  await user.click(size);
  await user.selectOptions(screen.getByLabelText("Copies (size)"), "2");
  act(() => arrive(3));
  expect(screen.getByRole("button", { name: /^Copies \(size\)/ })).toHaveTextContent("2");
});

it("checks the Ceph pool name before sending", async () => {
  const { sent, user } = poolCard(undefined);
  await user.click(await screen.findByRole("button", { name: /^Ceph pool/ }));
  await user.type(screen.getByLabelText("Ceph pool"), "-bad");
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(screen.getByRole("alert")).toBeInTheDocument();
  expect(sent).toEqual([]);
});

it("installs the client packages on the nodes without daemons, one task each", async () => {
  mockLists({ node: [NODE, NODE_E, NODE_F] });
  const sent = accept("/ceph/clients");
  const onClose = vi.fn();
  renderPage(<ClientsCard ceph={CEPH} onClose={onClose} />);
  const user = userEvent.setup();
  // n1은 데몬이 있다.
  const e = await screen.findByRole("checkbox", { name: "node-e" });
  expect(screen.queryByRole("checkbox", { name: "node-a" })).not.toBeInTheDocument();
  await user.click(e);
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent).toEqual([{ node: "n6" }]);
});

// 계획 130-4: 저장 정책 — 이레이저 코딩을 고르면 복제 수 칩이 사라지고 쓸 수 있는 용량·견디는 장애를 보이며 정책만 보낸다.
it("creates an erasure-coded pool and shows what it costs and survives", async () => {
  mockLists({ "storage-pool": [pool("ceph")] });
  const sent = accept("/ceph/pools");
  const osds = ["a", "b", "c"].map((host, id) => ({
    ...CEPH_STATUS.osds[0]!,
    id,
    host,
    class: "ssd",
    up: true,
    in: true,
    total_bytes: 3 * 2 ** 40,
  }));
  renderPage(<PoolCard hosts={3} osds={osds} onClose={() => {}} />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Layout/ }));
  await user.selectOptions(screen.getByLabelText("Layout"), "2+1");
  expect(screen.queryByRole("button", { name: /^Copies \(size\)/ })).not.toBeInTheDocument();
  expect(screen.getByText("Usable: about 6 TiB (before Ceph's full ratio)")).toBeInTheDocument();
  expect(
    screen.getByText("Keeps working with 0 node(s) down; no data lost with 1 node(s) lost"),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "ceph-2", policy: { ec: { k: 2, m: 1 } } }]));
});

// 계획 194: 파일 시스템 — MDS 노드를 고르지 않으면 서버가 고른다. 노드 하나만 고르면 알린다.
it("creates a file system, with the metadata server nodes chosen or left to the server", async () => {
  mockLists({ node: [NODE, NODE_E, NODE_F], "storage-pool": [] });
  const sent = accept("/ceph/fs");
  renderPage(<FsCard ceph={CEPH} hosts={3} onClose={() => {}} />);
  const user = userEvent.setup();
  const mds = await screen.findByRole("button", { name: /^Metadata servers/ });
  expect(mds).toHaveTextContent("Automatic");
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "files", size: 3 }]));
  await user.click(mds);
  await user.click(screen.getByRole("checkbox", { name: "node-e" }));
  expect(screen.getByText(/With only one MDS/)).toBeInTheDocument();
  await user.click(screen.getByRole("checkbox", { name: "node-f" }));
  expect(screen.queryByText(/With only one MDS/)).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent[1]).toEqual({ name: "files", size: 3, mds: ["n5", "n6"] }));
});

it("limits the file system name so that its Ceph pool names still fit", async () => {
  mockLists({ node: [NODE, NODE_E, NODE_F], "storage-pool": [] });
  const sent = accept("/ceph/fs");
  renderPage(<FsCard ceph={CEPH} hosts={3} onClose={() => {}} />);
  const user = userEvent.setup();
  const name = await screen.findByLabelText("Name");
  await user.clear(name);
  await user.type(name, "f".repeat(59));
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText(/at most 58 characters/)).toBeInTheDocument();
  expect(sent).toEqual([]);
  await user.type(name, "{Backspace}");
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "f".repeat(58), size: 3 }]));
});

it("goes on with a file system that was not finished, on the running metadata servers", async () => {
  mockLists({ node: [NODE, NODE_E], "storage-pool": [pool("files")] });
  const sent = accept("/ceph/fs");
  renderPage(<FsCard ceph={{ ...CEPH, fs: "docs", mds: ["n1"] }} hosts={2} onClose={() => {}} />);
  const user = userEvent.setup();
  expect(await screen.findByLabelText("Name")).toHaveValue("docs");
  expect(screen.queryByRole("button", { name: /^Metadata servers/ })).not.toBeInTheDocument();
  expect(screen.getByText(/With only one MDS/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(sent).toEqual([{ name: "docs", size: 2 }]));
});
