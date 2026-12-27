// 계획 181 화면: 공유 LVM의 NVMe/TCP 접속, LUN 찾기(고르기·빈 LUN에 만들기·노드 준비), 풀 서랍의 경로와 설정
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { listKey } from "@/api/live";
import type { Node } from "@/api/types";
import { PoolsPage } from "@/storage/PoolsPage";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { NODE, pool, poolState, task } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(resetTasks);

const node = (id: string, name: string, extra: Partial<Node["status"]> = {}): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features: ["iscsi-chap", "san-connect"], ...extra },
});

const SCAN = {
  luns: [
    {
      wwid: "uuid.empty",
      size_bytes: 2 ** 40,
      paths: 2,
      product: "Linux",
      content: { kind: "empty" },
      nodes: ["n1", "n2"],
    },
    {
      wwid: "uuid.vg",
      size_bytes: 2 ** 40,
      paths: 1,
      content: { kind: "shared_vg", name: "old-san", uuid: "u" },
      nodes: ["n1"],
    },
    {
      wwid: "uuid.xfs",
      size_bytes: 2 ** 30,
      paths: 1,
      content: { kind: "other", what: "xfs" },
      nodes: ["n1", "n2"],
    },
  ],
  nodes: [
    { id: "n1", name: "node-a", locking: true, initiator: "nqn.host-a" },
    { id: "n2", name: "node-b", locking: false, error: "connect to 10.0.0.5 failed: refused" },
  ],
};

async function openConnection(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  await screen.findByRole("dialog", { name: "Create a storage pool" });
  await choose(user, await openPanel(user, "Kind"), "Shared LVM");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
  return openPanel(user, "Connection details");
}

it("connects with NVMe/TCP, makes a volume group on an empty LUN, and creates the pool", async () => {
  mockLists({ node: [node("n1", "node-a"), node("n2", "node-b")] });
  const sent: Record<string, unknown> = {};
  const reply = (path: string, body: object, status = 200) =>
    http.post(apiUrl(path), async ({ request }) => {
      sent[path] = await request.json();
      return HttpResponse.json(body, { status });
    });
  server.use(
    reply("/san/scan", SCAN),
    reply("/san/prepare", task("t1", "san-prepare", "n2"), 202),
    reply("/san/volume-groups", task("t2", "san-volume-group-create", "n1"), 202),
    reply("/storage-pools", pool("san"), 201),
  );
  const user = userEvent.setup();
  const { queryClient } = renderPage(<PoolsPage />);
  const dialog = await openConnection(user);
  await user.click(within(dialog).getByRole("radio", { name: /^NVMe\/TCP/ }));
  // 접속이 틀리면 붙지 않고 칸에 까닭을 보인다.
  await user.click(within(dialog).getByRole("button", { name: "Find LUNs" }));
  expect(within(dialog).getByRole("textbox", { name: "Portals" })).toHaveAccessibleDescription(
    expect.stringContaining("Add at least one portal"),
  );
  expect(sent).toEqual({});
  await user.type(within(dialog).getByRole("textbox", { name: "Portals" }), "10.0.0.5{Enter}");
  await user.type(within(dialog).getByRole("textbox", { name: "Portals" }), "10.0.1.5{Enter}");
  await fillIn(user, "Subsystem name (NQN)", "nqn.2014-08.org.example:s1", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Find LUNs" }));
  const luns = await within(dialog).findByRole("table", { name: "Visible LUNs" });
  const nvme = { portals: ["10.0.0.5", "10.0.1.5"], nqn: "nqn.2014-08.org.example:s1" };
  expect(sent["/san/scan"]).toEqual({ nvme });
  // 담긴 것이 있는 LUN에는 만들기 단추가 없다. 안 보이는 노드를 알린다.
  expect(within(luns).getAllByRole("button", { name: /^Create a volume group/ })).toHaveLength(1);
  expect(within(luns).getByText("Not visible on node-b")).toBeInTheDocument();
  const nodes = within(dialog).getByRole("table", { name: "Nodes" });
  expect(within(nodes).getByText("connect to 10.0.0.5 failed: refused")).toBeInTheDocument();
  await expectNoAxeViolations(dialog);

  await user.click(within(nodes).getByRole("button", { name: "Prepare locking on node-b" }));
  const prepare = await screen.findByRole("dialog", { name: "Prepare locking on node-b?" });
  await user.click(within(prepare).getByRole("button", { name: "Prepare" }));
  await waitFor(() => expect(sent["/san/prepare"]).toEqual({ node: "n2" }));

  await user.click(
    within(luns).getByRole("button", { name: "Create a volume group on LUN uuid.empty" }),
  );
  const make = await screen.findByRole("dialog", { name: "Create volume group" });
  // 준비된 노드만 고를 수 있다.
  expect(within(make).getAllByRole("option")).toHaveLength(1);
  await fillIn(user, "Volume group name", "san", make);
  await user.click(within(make).getByRole("button", { name: "Create volume group" }));
  await waitFor(() =>
    expect(sent["/san/volume-groups"]).toEqual({ node: "n1", wwid: "uuid.empty", vg: "san" }),
  );
  // 끝나기 전에는 이름을 채우지 않는다. 실패하면 까닭을 보이고 창이 남는다.
  const settle = (state: "failed" | "succeeded", error: string | null) => {
    const made = task("t2", "san-volume-group-create", "n1");
    const items = [{ ...made, status: { ...made.status, state, error } }];
    queryClient.setQueryData(listKey("task"), { revision: 2, items });
  };
  expect(within(dialog).getByLabelText("Volume group")).toHaveValue("");
  act(() => settle("failed", "LUN is not empty"));
  expect(await within(make).findByText(/LUN is not empty/)).toBeInTheDocument();
  expect(within(dialog).getByLabelText("Volume group")).toHaveValue("");
  act(() => settle("succeeded", null));
  await user.click(within(make).getByRole("button", { name: "Create volume group" }));
  await waitFor(() => expect(within(dialog).getByLabelText("Volume group")).toHaveValue("san"));
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await create(user);
  await waitFor(() =>
    expect(sent["/storage-pools"]).toMatchObject({
      spec: { backend: { kind: "lvm-shared", vg: "san", nvme } },
    }),
  );
});

it("uses an existing shared volume group, and hides the finder from old clusters", async () => {
  mockLists({ node: [node("n1", "node-a")] });
  server.use(http.post(apiUrl("/san/scan"), () => HttpResponse.json(SCAN)));
  const user = userEvent.setup();
  const { unmount } = renderPage(<PoolsPage />);
  const dialog = await openConnection(user);
  await user.click(within(dialog).getByRole("button", { name: "Find LUNs" }));
  await user.click(
    await within(dialog).findByRole("button", { name: "Choose volume group old-san" }),
  );
  expect(within(dialog).getByLabelText("Volume group")).toHaveValue("old-san");
  unmount();
  mockLists({ node: [node("n1", "node-a", { features: ["iscsi-chap"] })] });
  renderPage(<PoolsPage />);
  const old = await openConnection(user);
  expect(within(old).queryByRole("button", { name: "Find LUNs" })).toBeNull();
  expect(within(old).queryByRole("radio")).toBeNull();
});

it("shows each node's paths and changes the key and the portals", async () => {
  const nvme = {
    portals: ["10.0.0.5", "10.0.1.5"],
    nqn: "nqn.2014-08.org.example:s1",
    auth: { mutual: {} },
  };
  const san = pool("san", { backend: { kind: "lvm-shared", vg: "san", nvme } });
  const state = {
    ...poolState("san"),
    nvme: {
      host_nqn: "nqn.host-a",
      paths: [
        { portal: "10.0.0.5", state: "live" as const },
        { portal: "10.0.1.5", state: "down" as const },
      ],
    },
  };
  mockLists({ node: [node("n1", "node-a", { pools: { san: state } })], "storage-pool": [san] });
  const bodies: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/storage-pools/${san.id}`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(san);
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await user.click(await screen.findByRole("button", { name: "san" }));
  const sheet = await screen.findByRole("dialog", { name: "san" });
  expect(await within(sheet).findByText("10.0.0.5 connected")).toBeInTheDocument();
  expect(within(sheet).getByText("10.0.1.5 down")).toHaveClass("text-warning-fg");
  expect(
    within(sheet).getByRole("button", { name: "Copy the host NQN of node-a" }),
  ).toBeInTheDocument();
  await user.click(within(sheet).getByRole("tab", { name: "Settings" }));
  await user.click(
    await within(sheet).findByRole("button", { name: "Change the NVMe key of san" }),
  );
  const keys = await screen.findByRole("dialog", { name: "NVMe key of san" });
  await fillIn(user, "Node key", "nope", keys);
  await user.click(within(keys).getByRole("button", { name: "Save" }));
  expect(within(keys).getByLabelText("Node key")).toHaveAccessibleDescription(
    expect.stringContaining("Enter the whole key"),
  );
  await fillIn(user, "Node key", "DHHC-1:00:AAAA:", keys);
  await user.click(within(keys).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(bodies).toEqual([{ nvme_auth: { key: "DHHC-1:00:AAAA:" } }]));
  await user.click(await within(sheet).findByRole("button", { name: "Edit the portals of san" }));
  const portals = await screen.findByRole("dialog", { name: "Portals of san" });
  await user.click(within(portals).getByRole("button", { name: "Remove portal 10.0.1.5" }));
  await user.click(within(portals).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(bodies[1]).toEqual({ nvme_portals: ["10.0.0.5"] }));
});
