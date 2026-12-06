// VMware 이전 작성기(만들기 개편 CX-10 — 옛 `vmware/MigrationWizard` 대신): [연결] → [VM](인벤토리 나무 + 표) → [네트워크]·
// [데이터스토어] 맵 → rail의 미리 확인(지금처럼 초안을 만든다 — POST, 바뀌면 PATCH, 그리고 preflight) → 시작(막힌 VM을 빼는
// PATCH 뒤 start).
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { NewMigrationPage } from "@/migrate/NewMigrationPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose } from "@/test/composer";
import { NODE, pool } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { inventoryOf, invVm, migration, migrationItem, vmwareSource } from "@/test/vmware";

afterEach(() => {
  toast.dismiss();
  sessionStorage.clear();
});

const VC1 = vmwareSource("vc1");
const WEB = invVm("web01", 1, { folder: "DC1/vm/Prod/Web", networks: ["VM Network", "dvpg-web"] });
const DB = invVm("db01", 2, { folder: "DC1/vm/Prod", power: "powered-off", datastores: ["ds2"] });
const APP = invVm("app03", 3, {
  folder: "DC1/vm/Prod",
  networks: ["isolated"],
  datastores: ["ds9"],
});
const WAVE = migration("wave1", 1, { status: { phase: "draft", counts: { draft: 2 } } });

function setup() {
  mockLists({
    network: [
      { id: "net1", name: "lan" },
      { id: "net2", name: "VM Network" },
    ],
    "storage-pool": [pool("fast"), pool("slow")],
    node: [NODE],
  });
  const calls: { method: string; path: string; body: unknown }[] = [];
  const record = async (request: Request) => {
    const url = new URL(request.url);
    calls.push({
      method: request.method,
      path: url.pathname.replace("/api/v1", "") + url.search,
      body: request.method === "GET" ? null : await request.json().catch(() => null),
    });
  };
  server.use(
    http.get(apiUrl("/vmware-sources"), () => HttpResponse.json({ revision: 1, items: [VC1] })),
    http.get(apiUrl("/vmware-migrations"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/vmware-sources/:key/inventory"), async ({ request }) => {
      await record(request);
      return HttpResponse.json(
        inventoryOf(
          [WEB, DB, APP],
          [{ instance_uuid: "5003-3", migration: "old", item: "old-app03" }],
        ),
      );
    }),
    http.post(apiUrl("/vmware-migrations"), async ({ request }) => {
      await record(request);
      return HttpResponse.json(
        {
          migration: WAVE,
          vms: [
            migrationItem("web01", 1, { state: "draft" }),
            migrationItem("db01", 2, { state: "draft" }),
          ],
        },
        { status: 201 },
      );
    }),
    http.post(apiUrl("/vmware-migrations/:key/preflight"), async ({ request }) => {
      await record(request);
      return HttpResponse.json({
        fetched_at: 1,
        vms: [
          {
            item: "wave1-web01",
            ref: "vm-1",
            name: "web01",
            level: "ok",
            problems: [],
            node: "node-a",
          },
          {
            item: "wave1-db01",
            ref: "vm-2",
            name: "db01",
            level: "blocked",
            problems: [
              {
                at: "source",
                code: "vmware_snapshots",
                level: "error",
                message: "consolidate or delete snapshots first",
              },
            ],
          },
        ],
      });
    }),
    http.patch(apiUrl("/vmware-migrations/:key"), async ({ request }) => {
      await record(request);
      return HttpResponse.json({ migration: WAVE, vms: [] });
    }),
    http.post(apiUrl("/vmware-migrations/:key/actions/start"), async ({ request }) => {
      await record(request);
      return HttpResponse.json({
        migration: { ...WAVE, status: { ...WAVE.status, phase: "running" } },
        vms: [],
      });
    }),
  );
  return calls;
}

type User = ReturnType<typeof userEvent.setup>;

function open() {
  return renderPage(<NewMigrationPage />, {
    path: "/migrations/-new",
    url: "/migrations/-new?source=vmware",
  });
}

async function panel(user: User, title: string) {
  await user.click(
    await screen.findByRole("button", { name: new RegExp(`^${title}:`) }, { timeout: 3000 }),
  );
  return screen.findByRole("dialog", { name: new RegExp(`^${title}`) });
}

const apply = (user: User, dialog: HTMLElement) =>
  user.click(within(dialog).getByRole("button", { name: "Apply" }));

/** 연결 vc1, VM 창에서 `names`를 고르고 창을 닫는다 */
async function pick(user: User, names: string[]) {
  await choose(user, await panel(user, "Source connection"), "vc1");
  const vms = await panel(user, "VMs");
  const table = await within(vms).findByRole("table", { name: "Source VMs" });
  for (const name of names) {
    await user.click(within(table).getByRole("checkbox", { name }));
  }
  await user.keyboard("{Escape}");
}

/** 기본 풀 fast, 이름 wave1 → 미리 확인(초안이 생긴다)까지 */
async function toCheck(user: User, names = ["web01", "db01"]) {
  await pick(user, names);
  const storage = await panel(user, "Datastores");
  await user.selectOptions(within(storage).getByLabelText("Default pool"), "fast");
  await apply(user, storage);
  const name = await panel(user, "Migration plan name");
  await user.clear(within(name).getByLabelText("Migration plan name"));
  await user.type(within(name).getByLabelText("Migration plan name"), "wave1");
  await apply(user, name);
  expect(
    (
      await screen.findAllByText(/^The check saved draft plan wave1/, undefined, { timeout: 3000 })
    )[0],
  ).toBeVisible();
}

const start = () => screen.getByRole("button", { name: "Start migration" });

it("walks connection → tree → mapping → check and starts without the blocked VM", async () => {
  const user = userEvent.setup();
  const calls = setup();
  const { container, router } = open();
  expect(await screen.findByRole("heading", { level: 1, name: "New migration" })).toBeVisible();
  await screen.findByRole("button", { name: /^Source connection:/ }, { timeout: 3000 });
  await expectNoAxeViolations(container);

  await choose(user, await panel(user, "Source connection"), "vc1");
  // 나무 + 표: 폴더를 고르면 그 아래만, 찾기, 이미 다른 계획에 든 VM은 고를 수 없다
  const vms = await panel(user, "VMs");
  const table = await within(vms).findByRole("table", { name: "Source VMs" });
  const tree = within(vms).getByRole("navigation", { name: "Inventory" });
  await user.click(within(tree).getByRole("button", { name: /^Web/ }));
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  await user.click(within(tree).getByRole("button", { name: /^All VMs/ }));
  await user.type(within(vms).getByLabelText("Search"), "app");
  const app = within(table).getByRole("checkbox", { name: "app03" });
  expect(app).toBeDisabled();
  expect(app).toHaveAccessibleDescription("Already in migration old");
  await user.clear(within(vms).getByLabelText("Search"));
  await user.click(within(table).getByRole("checkbox", { name: "Select all shown VMs" }));
  expect(within(vms).getByText("2 selected · 3 shown")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  expect(
    screen.getByRole("button", { name: /^VMs: 2 VMs: db01, web01|^VMs: 2 VMs: web01, db01/ }),
  ).toBeVisible();

  // 맵: 고른 VM이 쓰는 네트워크·데이터스토어만, 같은 이름은 미리 고름
  const networks = await panel(user, "Networks");
  expect(within(networks).getByLabelText("VM Network")).toHaveValue("VM Network");
  expect(within(networks).getByLabelText("dvpg-web")).toHaveValue("");
  expect(within(networks).queryByLabelText("isolated")).not.toBeInTheDocument();
  await user.selectOptions(within(networks).getByLabelText("dvpg-web"), "lan");
  await apply(user, networks);
  const storage = await panel(user, "Datastores");
  expect(within(storage).getByLabelText("ds1")).toBeInTheDocument();
  expect(within(storage).getByLabelText("ds2")).toBeInTheDocument();
  expect(within(storage).queryByLabelText("ds9")).not.toBeInTheDocument();
  await user.selectOptions(within(storage).getByLabelText("ds1"), "fast");
  await user.selectOptions(within(storage).getByLabelText("Default pool"), "slow");
  await apply(user, storage);
  // 계획 이름은 기본값(<연결>-<월일>)
  expect(screen.getByRole("button", { name: /^Migration plan name: vc1-\d{4}/ })).toBeVisible();
  const name = await panel(user, "Migration plan name");
  await user.clear(within(name).getByLabelText("Migration plan name"));
  await user.type(within(name).getByLabelText("Migration plan name"), "wave1");
  await apply(user, name);

  // rail의 미리 확인: 초안을 만들고(지금처럼) 막힌 VM을 알린다
  expect(
    (
      await screen.findAllByText(/^The check saved draft plan wave1/, undefined, { timeout: 3000 })
    )[0],
  ).toBeVisible();
  expect(screen.getAllByText(/^db01 is blocked and is left out/)[0]).toHaveTextContent(
    "consolidate or delete snapshots first",
  );
  const create = calls.find((c) => c.method === "POST" && c.path === "/vmware-migrations");
  expect(JSON.stringify(create?.body)).toBe(
    `{"name":"wave1","source":"${VC1.id}","mode":"warm","rules":{"networks":[{"from":"VM Network","to":"VM Network"},{"from":"dvpg-web","to":"lan"}],"datastores":[{"from":"ds1","to":"fast"}],"default_pool":"slow","folders":{"kind":"flat"},"keep_macs":true,"reserve_ips":true,"start_after":true},"limits":{"max_parallel":4,"max_per_host":2,"max_per_node":2},"sync":{"interval_min":60,"stop_after_days":14},"cutover":{"shutdown":"guest","shutdown_timeout_s":600,"protect_source":true},"vms":[{"ref":"vm-2"},{"ref":"vm-1"}]}`,
  );
  // 확인 패널: VM마다 칩
  const check = await panel(user, "Check");
  const results = within(check).getByRole("table", { name: "Check results" });
  expect(within(results).getByRole("row", { name: /web01/ })).toHaveTextContent("OK");
  expect(within(results).getByRole("row", { name: /db01/ })).toHaveTextContent("Blocked");
  expect(within(check).getByText(/1 blocked VM is left out/)).toBeInTheDocument();
  await user.keyboard("{Escape}");

  await user.click(start());
  await waitFor(() => expect(router.state.location.pathname).toBe("/vmware-migrations/wave1"));
  // 차례: 인벤토리 → 초안 POST → preflight → 막힌 VM 빼기 PATCH → start
  expect(calls.map((c) => `${c.method} ${c.path.replace(WAVE.id, "{id}")}`)).toEqual([
    `GET /vmware-sources/${VC1.id}/inventory`,
    "POST /vmware-migrations",
    "POST /vmware-migrations/{id}/preflight",
    "PATCH /vmware-migrations/{id}",
    "POST /vmware-migrations/{id}/actions/start",
  ]);
  expect(JSON.stringify(calls[2]!.body)).toBe("{}");
  expect(JSON.stringify(calls[3]!.body)).toBe('{"remove_vms":["wave1-db01"]}');
});

it("does not make a draft before every required panel is filled", async () => {
  const user = userEvent.setup();
  const calls = setup();
  open();
  await pick(user, ["web01"]);
  // 데이터스토어 ds1에 풀이 없다 — 초안을 만들지 않는다
  expect(screen.getByRole("button", { name: /^Datastores:/ })).toBeVisible();
  await new Promise((r) => setTimeout(r, 900));
  expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
  await user.click(start());
  expect(await screen.findByRole("dialog", { name: /^Datastores/ })).toBeVisible();
  expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
});

it("updates the draft instead of making another when the VMs change", async () => {
  const user = userEvent.setup();
  const calls = setup();
  open();
  await toCheck(user);
  // db01을 빼면 초안을 바꾼다(새로 만들지 않는다)
  server.use(
    http.get(apiUrl("/vmware-vms"), () =>
      HttpResponse.json({ revision: 1, items: [migrationItem("web01", 1, { state: "draft" })] }),
    ),
  );
  const vms = await panel(user, "VMs");
  await user.click(
    within(await within(vms).findByRole("table", { name: "Source VMs" })).getByRole("checkbox", {
      name: "db01",
    }),
  );
  await user.keyboard("{Escape}");
  await waitFor(() => expect(calls.filter((c) => c.method === "PATCH")).toHaveLength(1), {
    timeout: 3000,
  });
  expect(calls.filter((c) => c.method === "POST" && c.path === "/vmware-migrations")).toHaveLength(
    1,
  );
  expect(JSON.stringify(calls.find((c) => c.method === "PATCH")!.body)).toBe(
    '{"rules":{"networks":[{"from":"VM Network","to":"VM Network"}],"datastores":[],"default_pool":"fast","folders":{"kind":"flat"},"keep_macs":true,"reserve_ips":true,"start_after":true},"limits":{"max_parallel":4,"max_per_host":2,"max_per_node":2},"sync":{"interval_min":60,"stop_after_days":14},"cutover":{"shutdown":"guest","shutdown_timeout_s":600,"protect_source":true},"remove_vms":["vm-2"]}',
  );
  await waitFor(() => expect(calls.filter((c) => c.path.endsWith("/preflight"))).toHaveLength(2));
});

it("says what is wrong when the inventory cannot be read", async () => {
  const user = userEvent.setup();
  setup();
  server.use(
    http.get(apiUrl("/vmware-sources/:key/inventory"), () =>
      HttpResponse.json({ code: "vmware_unreachable", message: "timed out" }, { status: 502 }),
    ),
  );
  open();
  await choose(user, await panel(user, "Source connection"), "vc1");
  const vms = await panel(user, "VMs");
  expect(await within(vms).findByRole("alert")).toHaveTextContent(
    "The VMware server cannot be reached: timed out",
  );
});

it("retries a failed start without removing the blocked VM again", async () => {
  const user = userEvent.setup();
  const calls = setup();
  let starts = 0;
  server.use(
    http.post(apiUrl("/vmware-migrations/:key/actions/start"), async ({ request }) => {
      calls.push({
        method: "POST",
        path: new URL(request.url).pathname.replace("/api/v1", ""),
        body: null,
      });
      starts++;
      return starts === 1
        ? HttpResponse.json({ code: "vmware_unreachable", message: "timed out" }, { status: 502 })
        : HttpResponse.json({
            migration: { ...WAVE, status: { ...WAVE.status, phase: "running" } },
            vms: [],
          });
    }),
  );
  const { router } = open();
  await toCheck(user);
  await user.click(start());
  expect((await screen.findAllByText(/timed out/))[0]).toBeVisible();
  const mark = calls.length;
  await user.click(start());
  await waitFor(() => expect(starts).toBe(2));
  // 이미 뺀 db01을 또 빼지 않는다(서버는 400 vmware_vm_not_found로 답한다)
  expect(calls.slice(mark).map((c) => c.method)).toEqual(["POST"]);
  await waitFor(() => expect(router.state.location.pathname).toBe("/vmware-migrations/wave1"));
});

it("lets the user uncheck the draft's own VMs after reading the inventory again", async () => {
  const user = userEvent.setup();
  setup();
  open();
  await toCheck(user);
  // 초안이 생긴 뒤의 인벤토리는 초안의 VM도 "끝나지 않은 계획에 든 VM"으로 알린다
  server.use(
    http.get(apiUrl("/vmware-sources/:key/inventory"), () =>
      HttpResponse.json(
        inventoryOf(
          [WEB, DB, APP],
          [
            { instance_uuid: "5003-1", migration: "wave1", item: "wave1-web01" },
            { instance_uuid: "5003-2", migration: "wave1", item: "wave1-db01" },
            { instance_uuid: "5003-3", migration: "old", item: "old-app03" },
          ],
        ),
      ),
    ),
  );
  const vms = await panel(user, "VMs");
  await user.click(within(vms).getByRole("button", { name: "Read again" }));
  const table = await within(vms).findByRole("table", { name: "Source VMs" });
  await waitFor(() =>
    expect(within(table).getByRole("checkbox", { name: "app03" })).toBeDisabled(),
  );
  const db = within(table).getByRole("checkbox", { name: "db01" });
  expect(db).toBeEnabled();
  expect(within(table).queryByText("Already in migration wave1")).not.toBeInTheDocument();
  await user.click(db);
  expect(db).not.toBeChecked();
});

it("unselects chosen VMs that are gone from the inventory read again", async () => {
  const user = userEvent.setup();
  setup();
  open();
  await choose(user, await panel(user, "Source connection"), "vc1");
  const vms = await panel(user, "VMs");
  const table = await within(vms).findByRole("table", { name: "Source VMs" });
  await user.click(within(table).getByRole("checkbox", { name: "web01" }));
  await user.click(within(table).getByRole("checkbox", { name: "db01" }));
  expect(within(vms).getByText("2 selected · 3 shown")).toBeInTheDocument();
  server.use(
    http.get(apiUrl("/vmware-sources/:key/inventory"), () =>
      HttpResponse.json(inventoryOf([DB, APP])),
    ),
  );
  await user.click(within(vms).getByRole("button", { name: "Read again" }));
  expect(
    await screen.findByText("1 chosen VM is no longer in the inventory and was unselected."),
  ).toBeInTheDocument();
  expect(within(vms).getByText("1 selected · 2 shown")).toBeInTheDocument();
});
