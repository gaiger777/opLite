// 계획 91-5 SAN 화면: 풀 만들기 CHAP·추가 포털, 풀 서랍 노드 iSCSI·공유 VG·host_id 겹침, 설정 CHAP·포털 PATCH, 볼륨 형식·qcow2로 복사,
// 스냅샷 예약 미리 보기·507, 백업 안내, fleet 글. 옛 서버(기능 없음)면 새 칸이 없다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node, Vm } from "@/api/types";
import { blockCode } from "@/fleet/model";
import i18n from "@/i18n";
import { PoolsPage } from "@/storage/PoolsPage";
import { VolumesPage } from "@/storage/VolumesPage";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, pool, poolState, task, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";

afterEach(resetTasks);

const FEATURES = ["iscsi-chap", "lvm-shared-qcow2", "lvm-shared-identity"];
const node = (id: string, name: string, extra: Partial<Node["status"]> = {}): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features: FEATURES, ...extra },
});
const NEW = [node("n1", "node-a")];

const iscsiPool = (chap?: { user: string; mutual?: { user: string } }, portals?: string[]) =>
  pool("san", {
    backend: {
      kind: "lvm-shared",
      vg: "san",
      iscsi: {
        portal: "10.0.0.5:3260",
        target: "iqn.2003-01.org:opl",
        ...(portals && { portals }),
        ...(chap && { chap }),
      },
    },
  });

/** 풀 작성기를 열어 공유 LVM·VG·iSCSI 포털·타깃을 채운 연결 창을 돌려준다(적용은 부르는 쪽) */
async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Create a storage pool" }));
  await screen.findByRole("dialog", { name: "Create a storage pool" });
  await choose(user, await openPanel(user, "Kind"), "Shared LVM");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
  const dialog = await openPanel(user, "Connection details");
  await fillIn(user, "Volume group", "san", dialog);
  await user.click(within(dialog).getByRole("checkbox", { name: "Log in to an iSCSI target" }));
  await fillIn(user, "iSCSI portal", "10.0.0.5:3260", dialog);
  await fillIn(user, "iSCSI target", "iqn.2003-01.org:opl", dialog);
  return dialog;
}

const apply = (user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement) =>
  user.click(within(dialog).getByRole("button", { name: "Apply" }));

async function openPool(name: string, tab?: string) {
  await userEvent.click(await screen.findByRole("button", { name }));
  const sheet = await screen.findByRole("dialog", { name });
  if (tab) {
    await userEvent.click(within(sheet).getByRole("tab", { name: tab }));
  }
  return sheet;
}

it("creates an iSCSI pool with mutual CHAP and extra portals, checking them like the server", async () => {
  mockLists({ node: NEW });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("san"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<PoolsPage />);
  const dialog = await openCreate(user);
  // 추가 포털: 꼴·주 포털·겹침을 더할 때 본다, ×로 뺀다(Enter는 창을 적용하지 않고 칩으로 더한다)
  const extra = within(dialog).getByLabelText("Extra portals (multipath)");
  await user.type(extra, "10.0.0.5:3260{Enter}");
  expect(extra).toHaveAccessibleDescription(expect.stringContaining("already the main portal"));
  await user.clear(extra);
  await user.type(extra, "10.0.2.9:3260{Enter}");
  await user.type(extra, "10.0.3.9:3260");
  await user.click(within(dialog).getByRole("button", { name: "Add" }));
  await user.type(extra, "10.0.3.9:3260{Enter}");
  expect(extra).toHaveAccessibleDescription(expect.stringContaining("already in the list"));
  await user.click(within(dialog).getByRole("button", { name: "Remove portal 10.0.3.9:3260" }));
  // CHAP: 비밀 칸은 보이지 않고 브라우저가 채우지 않는다
  await user.click(within(dialog).getByRole("checkbox", { name: "Use CHAP authentication" }));
  const secret = () => within(dialog).getByLabelText("CHAP secret");
  expect(secret()).toHaveAttribute("type", "password");
  expect(secret()).toHaveAttribute("autocomplete", "off");
  await fillIn(user, "CHAP user", "node", dialog);
  await fillIn(user, "CHAP secret", "short", dialog);
  await user.click(within(dialog).getByRole("checkbox", { name: "Mutual CHAP" }));
  await fillIn(user, "Target user", "san", dialog);
  await fillIn(user, "Target secret", "short", dialog);
  await apply(user, dialog);
  expect(secret()).toHaveAccessibleDescription(
    expect.stringContaining("Use 12–255 visible ASCII characters"),
  );
  await fillIn(user, "CHAP secret", "node-secret-1", dialog);
  await fillIn(user, "Target secret", "node-secret-1", dialog);
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("Target secret")).toHaveAccessibleDescription(
    expect.stringContaining("must differ from the CHAP secret"),
  );
  await fillIn(user, "Target secret", "target-secret-2", dialog);
  await expectNoAxeViolations(container);
  await apply(user, dialog);
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: /^Connection details/ })).toBeNull(),
  );
  // 요청 보기는 CHAP 비밀을 가린다
  await user.click(screen.getByRole("button", { name: "View the request" }));
  const code = await screen.findByRole("dialog", { name: "View the request" });
  expect(code).toHaveTextContent('"secret": "***"');
  expect(code).not.toHaveTextContent("node-secret-1");
  expect(code).not.toHaveTextContent("target-secret-2");
  await user.keyboard("{Escape}");
  expect(body).toBeUndefined();
  await create(user);
  expect(await screen.findByText("Created storage pool san.")).toBeInTheDocument();
  expect(JSON.stringify(body)).toBe(
    JSON.stringify({
      name: "san",
      spec: {
        backend: {
          kind: "lvm-shared",
          vg: "san",
          iscsi: {
            portal: "10.0.0.5:3260",
            target: "iqn.2003-01.org:opl",
            portals: ["10.0.2.9:3260"],
            chap: {
              user: "node",
              secret: "node-secret-1",
              mutual: { user: "san", secret: "target-secret-2" },
            },
          },
        },
        nodes: [],
      },
    }),
  );
});

it("sends one-way CHAP without the mutual pair and no portals when none were added", async () => {
  mockLists({ node: NEW });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("san"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  const dialog = await openCreate(user);
  await user.click(within(dialog).getByRole("checkbox", { name: "Use CHAP authentication" }));
  await fillIn(user, "CHAP user", "node", dialog);
  await fillIn(user, "CHAP secret", "node-secret-1", dialog);
  await apply(user, dialog);
  await create(user);
  await waitFor(() =>
    expect(JSON.stringify(body)).toBe(
      JSON.stringify({
        name: "san",
        spec: {
          backend: {
            kind: "lvm-shared",
            vg: "san",
            iscsi: {
              portal: "10.0.0.5:3260",
              target: "iqn.2003-01.org:opl",
              chap: { user: "node", secret: "node-secret-1" },
            },
          },
          nodes: [],
        },
      }),
    ),
  );
});

it("hides CHAP and extra portals while a node doesn't know them (old server)", async () => {
  mockLists({ node: [node("n1", "node-a"), { ...NODE, id: "n2", name: "node-b" }] });
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  const dialog = await openCreate(user);
  expect(within(dialog).queryByLabelText("Extra portals (multipath)")).toBeNull();
  expect(within(dialog).queryByRole("checkbox", { name: "Use CHAP authentication" })).toBeNull();
});

it("copies CHAP users but never secrets into a similar pool", async () => {
  const source = iscsiPool({ user: "node", mutual: { user: "san" } }, ["10.0.2.9:3260"]);
  mockLists({ node: NEW, "storage-pool": [source] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(pool("san-2"), { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<PoolsPage />);
  await user.click((await rowMenuItem("san", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create a storage pool" });
  const dialog = await openPanel(user, "Connection details");
  expect(within(dialog).getByLabelText("CHAP user")).toHaveValue("node");
  expect(within(dialog).getByLabelText("CHAP secret")).toHaveValue("");
  expect(within(dialog).getByLabelText("Target user")).toHaveValue("san");
  expect(within(dialog).getByLabelText("Target secret")).toHaveValue("");
  expect(within(dialog).getByRole("list", { name: "Extra portals (multipath)" })).toHaveTextContent(
    "10.0.2.9:3260",
  );
  await fillIn(user, "Volume group", "san2", dialog);
  // 비밀을 다시 넣기 전에는 적용되지 않는다
  await apply(user, dialog);
  expect(within(dialog).getByLabelText("CHAP secret")).toHaveAccessibleDescription(
    expect.stringContaining("Use 12–255 visible ASCII characters"),
  );
  await fillIn(user, "CHAP secret", "node-secret-1", dialog);
  await fillIn(user, "Target secret", "target-secret-2", dialog);
  await apply(user, dialog);
  await create(user);
  await waitFor(() =>
    expect(body).toMatchObject({
      name: "san-2",
      spec: {
        backend: {
          iscsi: {
            portals: ["10.0.2.9:3260"],
            chap: {
              user: "node",
              secret: "node-secret-1",
              mutual: { user: "san", secret: "target-secret-2" },
            },
          },
        },
      },
    }),
  );
});

it("shows each node's initiator, sessions and volume group with a host_id clash band", async () => {
  const state = (initiator: string, sessions: number, host_id: number) =>
    poolState("san", {
      iscsi: { initiator, sessions },
      shared_vg: { uuid: "Xy12-ab34", lock_type: "sanlock", host_id },
    });
  mockLists({
    "storage-pool": [iscsiPool({ user: "node" })],
    node: [
      node("n1", "node-a", { pools: { san: state("iqn.1994-05.com.redhat:a1", 2, 1) } }),
      node("n2", "node-b", { pools: { san: state("iqn.1994-05.com.redhat:b2", 1, 2) } }),
      node("n3", "node-c", { pools: { san: state("iqn.1994-05.com.redhat:c3", 2, 1) } }),
    ],
    volume: [],
  });
  renderPage(<PoolsPage />);
  const sheet = await openPool("san");
  const facts = (name: string) => sheet.querySelector(`[data-san-node="${name}"]`)!;
  expect(facts("node-a")).toHaveTextContent("Initiatoriqn.1994-05.com.redhat:a1");
  expect(facts("node-a")).toHaveTextContent("2 sessions");
  expect(facts("node-b")).toHaveTextContent("1 session");
  expect(facts("node-a")).toHaveTextContent("VG Xy12-ab34 · lock sanlock · host_id 1");
  expect(
    within(sheet).getByRole("button", { name: "Copy the initiator name of node-b" }),
  ).toBeInTheDocument();
  expect(within(sheet).getByRole("alert")).toHaveTextContent(
    "host_id 1 is used by node-a, node-c on the same volume group.",
  );
  await expectNoAxeViolations(sheet);
});

it("counts sessions against the portals and marks a node with a missing path", async () => {
  const state = (sessions: number) => poolState("san", { iscsi: { initiator: "iqn.x", sessions } });
  mockLists({
    "storage-pool": [iscsiPool(undefined, ["10.0.1.5:3260"])],
    node: [
      node("n1", "node-a", { pools: { san: state(2) } }),
      node("n2", "node-b", { pools: { san: state(1) } }),
    ],
    volume: [],
  });
  renderPage(<PoolsPage />);
  const sheet = await openPool("san");
  const facts = (name: string) => sheet.querySelector(`[data-san-node="${name}"]`)!;
  expect(facts("node-a")).toHaveTextContent("2/2 sessions");
  expect(facts("node-a").querySelector("[data-san-path-missing]")).toBeNull();
  expect(facts("node-b").querySelector("[data-san-path-missing]")).toHaveTextContent(
    "1/2 sessions — a path is missing",
  );
  await expectNoAxeViolations(sheet);
});

it("shows CHAP without any secret and replaces it whole or turns it off without dropping sessions", async () => {
  const san = iscsiPool({ user: "node", mutual: { user: "san" } }, ["10.0.2.9:3260"]);
  mockLists({ "storage-pool": [san], node: NEW, volume: [] });
  const bodies: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/storage-pools/${san.id}`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(san);
    }),
  );
  renderPage(<PoolsPage />);
  const sheet = await openPool("san", "Settings");
  expect(sheet).toHaveTextContent("On · user node · mutual (san)");
  expect(sheet).toHaveTextContent("10.0.2.9:3260");
  expect(sheet.querySelector('input[type="password"]')).toBeNull();

  await userEvent.click(within(sheet).getByRole("button", { name: "Change CHAP of san" }));
  const dialog = await screen.findByRole("dialog", { name: "CHAP for san" });
  // 사용자는 지금 값, 비밀은 늘 빈 칸
  expect(within(dialog).getByLabelText("CHAP user")).toHaveValue("node");
  expect(within(dialog).getByLabelText("CHAP secret")).toHaveValue("");
  expect(within(dialog).getByLabelText("Target user (mutual CHAP, optional)")).toHaveValue("san");
  await userEvent.type(within(dialog).getByLabelText("CHAP secret"), "new-secret-12");
  await userEvent.type(within(dialog).getByLabelText("Target secret"), "target-secret-2");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved CHAP for san.")).toBeInTheDocument();
  expect(bodies).toEqual([
    {
      iscsi_chap: {
        user: "node",
        secret: "new-secret-12",
        mutual: { user: "san", secret: "target-secret-2" },
      },
    },
  ]);

  await userEvent.click(within(sheet).getByRole("button", { name: "Turn off CHAP of san" }));
  const off = await screen.findByRole("alertdialog", { name: "Turn off CHAP for san?" });
  expect(off).toHaveTextContent("Current sessions are not disconnected.");
  await userEvent.click(within(off).getByRole("button", { name: "Turn off" }));
  expect(await screen.findByText("Turned off CHAP for san.")).toBeInTheDocument();
  expect(bodies[1]).toEqual({ iscsi_chap: null });

  await userEvent.click(within(sheet).getByRole("button", { name: "Edit extra portals of san" }));
  const portals = await screen.findByRole("dialog", { name: "Extra portals for san" });
  await userEvent.click(
    within(portals).getByRole("button", { name: "Remove portal 10.0.2.9:3260" }),
  );
  await userEvent.type(
    within(portals).getByLabelText("Extra portals (multipath)"),
    "[[fd00::9]:3260",
  );
  await userEvent.click(within(portals).getByRole("button", { name: "Add" }));
  await userEvent.click(within(portals).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved the portals of san.")).toBeInTheDocument();
  expect(bodies[2]).toEqual({ iscsi_portals: ["[fd00::9]:3260"] });
});

it("only shows CHAP state to non-admins and on old servers", async () => {
  const san = iscsiPool();
  mockLists({ "storage-pool": [san], node: [{ ...NODE }], volume: [] });
  renderPage(<PoolsPage />);
  const sheet = await openPool("san", "Settings");
  expect(sheet).toHaveTextContent("CHAP authentication");
  expect(sheet).toHaveTextContent("Off");
  expect(within(sheet).queryByRole("button", { name: "Change CHAP of san" })).toBeNull();
  expect(within(sheet).queryByRole("button", { name: "Edit extra portals of san" })).toBeNull();
});

it("leaves the settings of other pools as they were", async () => {
  mockLists({ "storage-pool": [pool("local")], node: NEW, volume: [] });
  renderPage(<PoolsPage />);
  const sheet = await openPool("local", "Settings");
  expect(sheet).not.toHaveTextContent("CHAP");
  expect(sheet.querySelector("[data-san-node]")).toBeNull();
});

const sanPool = pool("san", { backend: { kind: "lvm-shared", vg: "san" } });
const sanReady = (features: string[]) => ({
  ...NODE,
  status: { ...NODE.status, features, pools: { san: poolState("san") } },
});

it("makes shared LVM volumes qcow2 by default once every node knows it", async () => {
  mockLists({ "storage-pool": [sanPool], volume: [], node: [sanReady(FEATURES)] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<VolumesPage />);
  // 빈 볼륨 빠른 카드: 공유 LVM 풀이 하나뿐이라 풀은 자동, 형식 칩은 그 풀의 기본(qcow2)
  await user.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  expect(within(card).getByRole("button", { name: /^Format/ })).toHaveAccessibleName(
    expect.stringMatching(/^Format: qcow2/),
  );
  await fillIn(user, "Name", "data", card);
  await user.click(within(card).getByRole("button", { name: /^Format/ }));
  const format = within(card).getByLabelText("Format");
  expect(format).toHaveValue("qcow2");
  expect(format).toHaveAccessibleDescription("qcow2: snapshots, created at once without zeroing.");
  await user.selectOptions(format, "raw");
  expect(format).toHaveAccessibleDescription("raw: no snapshots, a little faster.");
  await user.selectOptions(format, "qcow2");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(JSON.stringify(body)).toBe(
      JSON.stringify({
        name: "data",
        spec: { pool: "san", size_bytes: 16 * 1024 ** 3, format: "qcow2" },
      }),
    ),
  );
});

it("keeps shared LVM volumes raw on an old server", async () => {
  const v = volume("db", "san");
  mockLists({
    "storage-pool": [sanPool],
    volume: [{ ...v, spec: { ...v.spec, format: "raw" } }],
    node: [sanReady([])],
  });
  renderPage(<VolumesPage />);
  await screen.findByText("db");
  expect(await rowMenuItem("db", "Copy to qcow2")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await userEvent.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  await userEvent.click(within(card).getByRole("button", { name: /^Format/ }));
  const format = within(card).getByLabelText("Format");
  expect(format).toHaveValue("raw");
  expect(
    within(format)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["raw"]);
});

const rawSan = (name: string) => {
  const v = volume(name, "san");
  return { ...v, spec: { ...v.spec, format: "raw" as const } };
};
const withDisk = (v: Vm, disk: string): Vm => ({
  ...v,
  spec: { ...v.spec, disks: [{ volume: disk, bus: "virtio-blk", boot_order: 1 }] },
});

it("copies a raw shared LVM volume to qcow2 with the same request as the CLI", async () => {
  mockLists({
    "storage-pool": [sanPool, pool("local")],
    volume: [rawSan("db"), rawSan("busy"), volume("logs", "local")],
    vm: [withDisk(vm("db-vm", "running"), "busy")],
    node: [sanReady(FEATURES)],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  await screen.findByText("logs");
  // qcow2·다른 풀 볼륨에는 없고, 켜진 VM의 디스크는 까닭과 함께 막힌다
  expect(await rowMenuItem("logs", "Copy to qcow2")).toBeNull();
  await userEvent.keyboard("{Escape}");
  expect(await rowMenuItem("busy", "Copy to qcow2")).toHaveAccessibleDescription(
    "Stop the VM using it first.",
  );
  await userEvent.keyboard("{Escape}");
  await userEvent.click((await rowMenuItem("db", "Copy to qcow2"))!);
  const dialog = await screen.findByRole("dialog", { name: "Copy db to qcow2" });
  expect(dialog).toHaveTextContent("attach the copy to the VM in place of db");
  expect(within(dialog).getByLabelText("New volume name")).toHaveValue("db-q");
  await userEvent.click(within(dialog).getByRole("button", { name: "Copy to qcow2" }));
  expect(await screen.findByText("Create volume db-q")).toBeInTheDocument();
  expect(body).toEqual({
    name: "db-q",
    spec: { pool: "san", size_bytes: 16 * 1024 ** 3, format: "qcow2" },
    source: { volume: "db" },
  });
});

it("reclaims the snapshot space of a stopped VM's shared LVM disk", async () => {
  const lists = (features: string[]) =>
    mockLists({
      "storage-pool": [sanPool, pool("local")],
      volume: [volume("db", "san"), volume("busy", "san"), rawSan("raw"), volume("logs", "local")],
      vm: [withDisk(vm("db-vm", "running"), "busy"), withDisk(vm("off", "stopped"), "db")],
      node: [sanReady(features)],
    });
  lists([...FEATURES, "volume-reclaim"]);
  let asked = false;
  server.use(
    http.post(apiUrl(`/volumes/${volume("db", "san").id}/reclaim`), () => {
      asked = true;
      return HttpResponse.json(task("t1", "volume-reclaim", "v1"), { status: 202 });
    }),
  );
  const page = renderPage(<VolumesPage />);
  await screen.findByText("logs");
  for (const other of ["raw", "logs"]) {
    expect(await rowMenuItem(other, "Reclaim snapshot space")).toBeNull();
    await userEvent.keyboard("{Escape}");
  }
  expect(await rowMenuItem("busy", "Reclaim snapshot space")).toHaveAccessibleDescription(
    "Stop the VM using it first.",
  );
  await userEvent.keyboard("{Escape}");
  await userEvent.click((await rowMenuItem("db", "Reclaim snapshot space"))!);
  const dialog = await screen.findByRole("alertdialog", {
    name: "Reclaim snapshot space of volume db?",
  });
  await userEvent.click(within(dialog).getByRole("button", { name: "Reclaim" }));
  expect(await screen.findByText("Reclaim snapshot space of volume db")).toBeInTheDocument();
  expect(asked).toBe(true);
  page.unmount();

  // 옛 노드가 있으면 메뉴에 없다.
  lists(FEATURES);
  renderPage(<VolumesPage />);
  await screen.findByText("logs");
  expect(await rowMenuItem("db", "Reclaim snapshot space")).toBeNull();
});

const web = withDisk(vm("web", "running"), "web-root");
function openVm(v: Vm, tab: string) {
  return renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: `/vms/${v.name}?tab=${tab}`,
    as: ADMIN,
  });
}

it("takes snapshots of shared LVM qcow2 disks and shows the room they reserve", async () => {
  mockLists({
    vm: [web],
    node: [sanReady(FEATURES)],
    volume: [volume("web-root", "san")],
    "storage-pool": [sanPool],
  });
  const previews: { memory: unknown; dry: string | null }[] = [];
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), async ({ request }) => {
      const body = (await request.json()) as { memory?: boolean };
      const dry = new URL(request.url).searchParams.get("dry_run");
      previews.push({ memory: body.memory, dry });
      if (dry) {
        return HttpResponse.json({
          vm: "web",
          memory: !!body.memory,
          reserve_bytes: (body.memory ? 18 : 16) * 1024 ** 3,
          disks: [],
        });
      }
      return HttpResponse.json(
        {
          code: "insufficient_storage",
          message:
            'snapshot needs 18 GiB more in volume group san of storage pool "san" (4 GiB free)',
        },
        { status: 507 },
      );
    }),
  );
  openVm(web, "snapshots");
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await screen.findByRole("dialog", { name: "Take a snapshot of web" });
  expect(
    await within(dialog).findByText("This snapshot reserves 18 GiB more in the volume group."),
  ).toBeInTheDocument();
  await userEvent.click(within(dialog).getByLabelText("Include memory"));
  expect(
    await within(dialog).findByText("This snapshot reserves 16 GiB more in the volume group."),
  ).toBeInTheDocument();
  expect(previews.every((p) => p.dry === "true")).toBe(true);
  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "before");
  await userEvent.click(within(dialog).getByRole("button", { name: /^Create/ }));
  expect(
    await within(dialog).findByText(
      /^The volume group does not have room for this snapshot: snapshot needs 18 GiB more/,
    ),
  ).toBeInTheDocument();
});

it("says when the volume group has no room before taking the snapshot", async () => {
  mockLists({
    vm: [web],
    node: [sanReady(FEATURES)],
    volume: [volume("web-root", "san")],
    "storage-pool": [sanPool],
  });
  server.use(
    http.post(apiUrl(`/vms/${web.id}/snapshots`), () =>
      HttpResponse.json(
        { code: "insufficient_storage", message: "needs 18 GiB, 4 GiB free" },
        { status: 507 },
      ),
    ),
  );
  openVm(web, "snapshots");
  await userEvent.click(await screen.findByRole("button", { name: "Take snapshot" }));
  const dialog = await screen.findByRole("dialog", { name: "Take a snapshot of web" });
  expect(
    await within(dialog).findByText(
      "The volume group does not have room for this snapshot: needs 18 GiB, 4 GiB free",
    ),
  ).toBeInTheDocument();
});

it("recommends a backup store for a running VM with a raw shared LVM disk", async () => {
  const db = withDisk(vm("db", "running"), "db-root");
  mockLists({
    vm: [db],
    node: [sanReady(FEATURES)],
    volume: [rawSan("db-root")],
    "storage-pool": [sanPool, pool("bk", { backups: true })],
    backup: [],
  });
  openVm(db, "backups");
  await userEvent.click(await screen.findByRole("button", { name: "Back up now" }));
  const dialog = await screen.findByRole("dialog", { name: "Back up db" });
  expect(
    await within(dialog).findByText(
      "db-root is a raw disk in a shared LVM pool: a running VM backs up only to a backup store. Choose a store or stop the VM.",
    ),
  ).toBeInTheDocument();
});

it("explains the shared LVM refusals of a move to another cluster", () => {
  const refused = (code: string) => ({
    code: "remote_rejected",
    message: "x",
    details: { remote: "b", code, message: "x" },
  });
  expect(i18n.t(`fleet.move.codes.${blockCode(refused("lock_host_conflict"))}`)).toMatch(
    /same sanlock host_id/,
  );
  expect(i18n.t(`fleet.move.codes.${blockCode({ code: "same_volume_group" })}`)).toMatch(
    /same volume group, but its disks can't be handed over/,
  );
});
