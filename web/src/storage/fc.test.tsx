// 계획 189 FC SAN 화면: 조닝·매핑이 빠진 노드 짚기, LUN 찾기의 WWPN, 풀 서랍의 FC 경로, 용량 늘리기·LUN 더하기, 노드의 FC 포트
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { SanLunFinder } from "@/storage/create/SanLunFinder";
import { type FcPort, fcGaps, wwpnList } from "@/storage/fc";
import NodeFcSection from "@/storage/NodeFcSection";
import { PoolsPage } from "@/storage/PoolsPage";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, openPanel } from "@/test/composer";
import { NODE, pool, poolState, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(resetTasks);

const T1 = "50:00:00:00:00:00:00:01";
const T2 = "50:00:00:00:00:00:00:02";
const port = (wwpn: string, targets: string[], extra: Partial<FcPort> = {}): FcPort => ({
  wwpn,
  wwnn: wwpn,
  state: "online",
  speed: "32 Gbit",
  targets: targets.map((t) => ({ wwpn: t, state: "online" })),
  ...extra,
});
const node = (id: string, name: string, extra: Partial<Node["status"]> = {}): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features: ["iscsi-chap", "san-connect", "fc-san"], ...extra },
});

it("finds nodes that do not see array ports that others see", () => {
  const gaps = fcGaps([
    { id: "a", name: "a", fc: [port("a1", [T1]), port("a2", [T2])] },
    { id: "b", name: "b", fc: [port("b1", [T1])] },
    { id: "c", name: "c", fc: [port("c1", [])] },
    // 켜진 포트가 없으면 조닝을 따질 수 없고, 목록이 잘렸으면 빠졌는지 알 수 없다.
    { id: "d", name: "d", fc: [port("d1", [], { state: "linkdown" })] },
    { id: "e", name: "e", fc: [port("e1", [T1], { truncated: true })] },
    { id: "f", name: "f" },
  ]);
  expect(Object.fromEntries(gaps)).toEqual({
    a: { none: false, missing: [] },
    b: { none: false, missing: [T2] },
    c: { none: true, missing: [T1, T2] },
    e: { none: false, missing: [] },
  });
  expect(
    wwpnList([
      { id: "a", name: "a", fc: [port("a1", []), port("a2", [])] },
      { id: "f", name: "f" },
    ]),
  ).toBe("a a1\na a2");
});

const LUN = { size_bytes: 2 ** 40, paths: 2 };
const SCAN = {
  luns: [
    { ...LUN, wwid: "naa.both", content: { kind: "empty" }, nodes: ["n1", "n2", "n3"] },
    { ...LUN, wwid: "naa.one", content: { kind: "empty" }, nodes: ["n1"], fc: true },
    {
      ...LUN,
      wwid: "naa.vg",
      content: { kind: "shared_vg", name: "san", uuid: "u1" },
      nodes: ["n1", "n2", "n3"],
      growable_bytes: 2 ** 39,
    },
  ],
  nodes: [
    { id: "n1", name: "node-a", locking: true, fc: [port("a1", [T1]), port("a2", [T2])] },
    { id: "n2", name: "node-b", locking: true, fc: [port("b1", [T1, T2])] },
    {
      id: "n3",
      name: "node-c",
      locking: true,
      fc: [port("c1", [T1]), port("c2", [], { state: "linkdown" })],
    },
  ],
};

it("shows the WWPNs to register, and tells a zoning gap from a mapping gap", async () => {
  mockLists({ node: [node("n1", "node-a")] });
  // iSCSI로 보이는 LUN은 FC의 매핑과 상관없다.
  const iscsi = { ...LUN, wwid: "naa.iscsi", content: { kind: "empty" }, nodes: ["n1", "n3"] };
  const scan = { ...SCAN, luns: [...SCAN.luns, iscsi] };
  server.use(http.post(apiUrl("/san/scan"), () => HttpResponse.json(scan)));
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await user.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  await screen.findByRole("dialog", { name: "Create a storage pool" });
  await choose(user, await openPanel(user, "Kind"), "Shared LVM");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
  const dialog = await openPanel(user, "Connection details");
  await user.click(within(dialog).getByRole("button", { name: "Find LUNs" }));
  const nodes = await within(dialog).findByRole("table", { name: "Nodes" });
  expect(within(nodes).getByRole("button", { name: "Copy WWPN a2 of node-a" })).toBeVisible();
  expect(within(nodes).getByText(`Does not see array port ${T2}`, { exact: false })).toBeVisible();
  expect(within(nodes).getByText("link down")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Copy the WWPNs of all nodes" }));
  expect(await navigator.clipboard.readText()).toBe(
    "node-a a1\nnode-a a2\nnode-b b1\nnode-c c1\nnode-c c2",
  );
  const luns = within(dialog).getByRole("table", { name: "Visible LUNs" });
  expect(within(luns).getByText("Not visible on node-b, node-c")).toBeInTheDocument();
  // node-c는 배열 포트도 하나 빠졌으므로 매핑이 아니라 조닝부터 본다.
  expect(within(luns).getByText(/^node-b sees every array port/)).toBeInTheDocument();
  expect(within(luns).getByText("Can grow by 512 GiB")).toBeInTheDocument();
  await expectNoAxeViolations(dialog);
});

const SAN = pool("san", { backend: { kind: "lvm-shared", vg: "san" } });
const state = (extra = {}) => ({
  ...poolState("san"),
  shared_vg: { uuid: "u1", lock_type: "sanlock" },
  ...extra,
});

async function openSan(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "san" }));
  return screen.findByRole("dialog", { name: "san" });
}

it("shows the FC paths of a pool and names the broken one", async () => {
  const fc = [
    { port: "a1", target: T1, state: "live" as const },
    { port: "a2", target: T2, state: "down" as const },
  ];
  mockLists({
    node: [node("n1", "node-a", { pools: { san: state({ fc }) } })],
    "storage-pool": [SAN],
  });
  renderPage(<PoolsPage />);
  const sheet = await openSan(userEvent.setup());
  expect(await within(sheet).findByText("FC paths 1/2")).toBeInTheDocument();
  expect(within(sheet).getByText(`a2 → ${T2} down`)).toHaveClass("text-warning-fg");
});

it("accepts the lost paths of one node after naming them", async () => {
  const lost = { port: "a2", target: T2, state: "down" as const };
  const done = { port: "a3", target: T2, state: "down" as const, accepted: true };
  const live = { port: "a1", target: T1, state: "live" as const };
  mockLists({
    node: [
      node("n1", "node-a", { pools: { san: state({ fc: [live, lost, done] }) } }),
      node("n2", "node-b", { pools: { san: state({ fc: [live, done] }) } }),
    ],
    "storage-pool": [SAN],
  });
  const sent: unknown[] = [];
  let error: string | undefined = "timed out";
  server.use(
    http.post(apiUrl(`/san/volume-groups/${SAN.id}/accept-paths`), async ({ request }) => {
      sent.push(await request.json());
      const paths = error ? [] : [{ port: "a2", target: T2 }];
      return HttpResponse.json({ nodes: [{ id: "n1", name: "node-a", paths, error }] });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  const sheet = await openSan(user);
  expect(await within(sheet).findByText("FC paths 1/2")).toBeInTheDocument();
  expect(within(sheet).getByText("FC paths 1/1")).toBeInTheDocument();
  expect(within(sheet).getAllByText(`a3 → ${T2} down (accepted)`)).toHaveLength(2);
  const buttons = within(sheet).getAllByRole("button", { name: /^Accept the lost paths/ });
  expect(buttons).toHaveLength(1);
  await user.click(buttons[0]!);
  const dialog = await screen.findByRole("dialog", { name: "Accept the lost paths of node-a?" });
  expect(within(dialog).getByText(`a2 → ${T2}`)).toBeInTheDocument();
  expect(within(dialog).queryByText(`a3 → ${T2}`)).toBeNull();
  await expectNoAxeViolations(dialog);
  // 노드가 받아들이지 못하면 까닭을 보이고 열어 둔다.
  await user.click(within(dialog).getByRole("button", { name: "Accept" }));
  expect(await within(dialog).findByText(/timed out/)).toBeInTheDocument();
  error = undefined;
  await user.click(within(dialog).getByRole("button", { name: "Accept" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Accept/ })).toBeNull());
  const asked = { nodes: ["n1"], paths: [{ port: "a2", target: T2 }] };
  expect(sent).toEqual([asked, asked]);
});

it("grows a pool by the enlarged LUN or by an empty LUN that every node sees", async () => {
  const users = ["n1", "n2"].map((id, i) =>
    node(id, `node-${"ab"[i]}`, { pools: { san: state() } }),
  );
  mockLists({ node: users, "storage-pool": [SAN] });
  const sent: [string, unknown][] = [];
  const at = `/san/volume-groups/${SAN.id}`;
  server.use(
    http.post(apiUrl("/san/scan"), async ({ request }) => {
      sent.push(["scan", await request.json()]);
      return HttpResponse.json(SCAN);
    }),
    http.post(apiUrl(`${at}/grow`), () => {
      sent.push(["grow", null]);
      return HttpResponse.json(task("t1", "san-volume-group-grow", SAN.id), { status: 202 });
    }),
    http.post(apiUrl(`${at}/luns`), async ({ request }) => {
      sent.push(["luns", await request.json()]);
      return HttpResponse.json(task("t2", "san-volume-group-extend", SAN.id), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  const sheet = await openSan(user);
  await user.click(within(sheet).getByRole("tab", { name: "Settings" }));
  const open = async () => {
    await user.click(await within(sheet).findByRole("button", { name: "Grow san" }));
    const dialog = await screen.findByRole("dialog", { name: "Grow san" });
    await within(dialog).findByRole("radio", { name: /^Add LUN naa.both/ });
    return dialog;
  };
  const first = await open();
  // 고르기 전에는 보내지 않고, 모든 노드에 보이지 않는 LUN은 고르지 못한다.
  expect(within(first).getByRole("button", { name: "Grow" })).toBeDisabled();
  expect(within(first).getByRole("radio", { name: /^Add LUN naa.one/ })).toBeDisabled();
  expect(within(first).getByText("Not visible on node-b")).toBeInTheDocument();
  await expectNoAxeViolations(first);
  await user.click(within(first).getByRole("radio", { name: /^Use the space added/ }));
  await user.click(within(first).getByRole("button", { name: "Grow" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Grow san" })).toBeNull());
  const second = await open();
  await user.click(within(second).getByRole("radio", { name: /^Add LUN naa.both/ }));
  await user.click(within(second).getByRole("button", { name: "Grow" }));
  await waitFor(() => expect(sent).toHaveLength(4));
  expect(sent).toEqual([
    ["scan", {}],
    ["grow", null],
    ["scan", {}],
    ["luns", { wwid: "naa.both" }],
  ]);
});

it("offers no growth while a node is too old, and says when there is nothing to grow into", async () => {
  const user = userEvent.setup();
  mockLists({
    node: [node("n1", "node-a", { features: ["san-connect"], pools: { san: state() } })],
    "storage-pool": [SAN],
  });
  const { unmount } = renderPage(<PoolsPage />);
  let sheet = await openSan(user);
  await user.click(within(sheet).getByRole("tab", { name: "Settings" }));
  expect(within(sheet).queryByRole("button", { name: "Grow san" })).toBeNull();
  unmount();
  mockLists({
    node: [node("n1", "node-a", { pools: { san: state() } })],
    "storage-pool": [SAN],
  });
  const none = { luns: [], nodes: [{ id: "n1", name: "node-a", locking: true, error: "slow" }] };
  server.use(http.post(apiUrl("/san/scan"), () => HttpResponse.json(none)));
  renderPage(<PoolsPage />);
  sheet = await openSan(user);
  await user.click(within(sheet).getByRole("tab", { name: "Settings" }));
  await user.click(await within(sheet).findByRole("button", { name: "Grow san" }));
  const dialog = await screen.findByRole("dialog", { name: "Grow san" });
  expect(await within(dialog).findByText(/^There is nothing to grow into/)).toBeInTheDocument();
  expect(within(dialog).getByText("node-a: slow")).toBeInTheDocument();
});

it("shows the host NQN next to the WWPNs when the array speaks NVMe", async () => {
  const found = {
    luns: [],
    nodes: [
      { id: "n1", name: "node-a", locking: true, initiator: "nqn.a", fc: [port("a1", [T1])] },
      { id: "n2", name: "node-b", locking: true, fc: [port("b1", [T1])] },
    ],
  };
  server.use(http.post(apiUrl("/san/scan"), () => HttpResponse.json(found)));
  const user = userEvent.setup();
  renderPage(<SanLunFinder vg="" request={() => ({})} onChoose={() => {}} />, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: "Find LUNs" }));
  const rows = within(await screen.findByRole("table", { name: "Nodes" })).getAllByRole("row");
  expect(within(rows[1]!).getByText("nqn.a")).toBeInTheDocument();
  expect(within(rows[1]!).getByText("a1")).toBeInTheDocument();
  expect(within(rows[2]!).getByText("b1")).toBeInTheDocument();
  expect(within(rows[2]!).queryByText("—")).toBeNull();
});

it("lists the FC ports of a node", async () => {
  const fc = [
    port("a1", [T1, T2], {
      targets: [
        { wwpn: T1, state: "online" },
        { wwpn: T2, state: "lost" },
      ],
    }),
    port("a2", [], { state: "linkdown", speed: undefined }),
  ];
  renderPage(<NodeFcSection node={node("n1", "node-a", { san: { locking: true, fc } })} />, {
    as: ADMIN,
  });
  const table = await screen.findByRole("table", { name: "FC ports" });
  expect(within(table).getByText("1/2 connected")).toHaveClass("text-warning-fg");
  expect(within(table).getByText("link down")).toHaveClass("text-warning-fg");
  expect(within(table).getByRole("button", { name: "Copy WWPN a1 of node-a" })).toBeVisible();
});
