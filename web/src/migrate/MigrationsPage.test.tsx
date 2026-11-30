import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { MigrationsPage } from "@/migrate/MigrationsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { esxiImport, NODE, vm, vmImport } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { plan } from "@/test/dr";

/** 계획 실행 하나(시작 시각 `at`) */
const run = (id: string, kind: string, state: string, at: number) => ({
  id: `019a0f3c-0000-7000-8000-${id.padStart(12, "0")}`,
  name: id,
  revision: 1,
  spec: { plan: "p", plan_name: "prod-move", kind, plan_spec: plan().spec, max_parallel: 1 },
  status: { state, started_at: at, steps: [] },
});
import { apiUrl, server } from "@/test/server";
import { migration, vmwareSource } from "@/test/vmware";

const web = vm("web", "stopped");
// 목록은 id(UUIDv7 — 만든 시각이 앞)의 내림차순, 새것부터다. 이 가짜 id들은 시각이 같아 뒤 글자로 정해진다.
const WAVE = migration("wave1", 1, {
  status: { phase: "running", counts: { syncing: 2, done: 1 } },
});
const OVA = vmImport("web01", 2, { phase: "done", vm: web.id });
const ESXI = esxiImport("esxi01", 3, {
  phase: "failed",
  error:
    "the ESXi credentials are no longer on this node (opld restarted or the request was interrupted); create the import again",
});

function setup(migrations = [WAVE], imports = [OVA, ESXI]) {
  mockLists({ "vm-import": imports, vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/vmware-migrations"), () =>
      HttpResponse.json({ revision: 1, items: migrations }),
    ),
    http.get(apiUrl("/vmware-sources"), () =>
      HttpResponse.json({ revision: 1, items: [vmwareSource("vc1")] }),
    ),
  );
}

const names = (table: HTMLElement) =>
  within(table)
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0]!.textContent);

it("lists migrations and imports of every source in one table, newest first", async () => {
  setup();
  const { container } = renderPage(<MigrationsPage />, { path: "/migrations" });
  const table = await screen.findByRole("table", { name: "Migrate & import" });
  await within(table).findByText("wave1");
  expect(names(table)).toEqual(["wave1", "esxi01", "web01"]);
  const wave = within(table).getByText("wave1").closest("tr")!;
  expect(within(wave).getByRole("link", { name: "wave1" })).toHaveAttribute(
    "href",
    "/vmware-migrations/wave1",
  );
  expect(wave).toHaveTextContent("VMware vCenter · ESXivc1 · Warm");
  expect(wave).toHaveTextContent("3");
  expect(wave).toHaveTextContent("2 Syncing · 1 Done");
  const ova = within(table).getByText("web01").closest("tr")!;
  expect(within(ova).getByRole("link", { name: "web01" })).toHaveAttribute(
    "href",
    "/imports/web01",
  );
  expect(ova).toHaveTextContent("OVA · OVFweb01.ova");
  expect(await within(ova).findByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  // ESXi 가져오기의 원본과, 사라진 자격 증명은 할 일로 바꾼 문장
  const esxi = within(table).getByText("esxi01").closest("tr")!;
  expect(esxi).toHaveTextContent("ESXi datastore filesesxi1.lab / datastore1 / esxi01/esxi01.vmx");
  expect(esxi).toHaveTextContent("Delete this import and create it again.");
  expect(screen.getByRole("link", { name: "New migration" })).toHaveAttribute(
    "href",
    "/migrations/-new",
  );
  expect(screen.getByRole("link", { name: "Source connections" })).toHaveAttribute(
    "href",
    "/migrations/sources",
  );
  await expectNoAxeViolations(container);
});

it("filters by source from the address the old pages redirect to", async () => {
  const user = userEvent.setup();
  setup();
  const { router } = renderPage(<MigrationsPage />, {
    path: "/migrations",
    url: "/migrations?source=vmware",
  });
  const table = await screen.findByRole("table", { name: "Migrate & import" });
  await within(table).findByText("wave1");
  expect(names(table)).toEqual(["wave1"]);
  expect(screen.getByRole("button", { name: "VMware" })).toHaveAttribute("aria-pressed", "true");
  await user.click(screen.getByRole("button", { name: "OVA & ESXi imports" }));
  expect(names(table)).toEqual(["esxi01", "web01"]);
  expect(router.state.location.search).toBe("?source=import");
  await user.click(screen.getByRole("button", { name: "All" }));
  expect(names(table)).toHaveLength(3);
  expect(router.state.location.search).toBe("");
});

it("explains an empty list with a new-migration link", async () => {
  setup([], []);
  renderPage(<MigrationsPage />, { path: "/migrations" });
  expect(await screen.findByText("No VMs migrated yet")).toBeVisible();
  expect(
    screen.getByText("Bring VMs in from VMware, OVA files, disk images or another cluster."),
  ).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "New migration" })).toHaveAttribute(
    "href",
    "/migrations/-new",
  );
});

it("lists imports without VMware plans for users who cannot read them and offers no new migration", async () => {
  // 뷰어가 아닌 폴더 사용자: 시스템 읽기가 없어 VMware 계획 목록은 묻지 않는다.
  mockLists({ "vm-import": [OVA], vm: [web], node: [NODE] });
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { "019a0f3c-0000-7000-8009-00000000000a": ["vm.create"] },
        contents: { "019a0f3c-0000-7000-8009-00000000000a": ["vm.create"] },
        objects: [],
      }),
    ),
    http.get(apiUrl("/vmware-migrations"), () => HttpResponse.error()),
  );
  renderPage(<MigrationsPage />, { path: "/migrations", as: { ...ADMIN, role: "operator" } });
  const table = await screen.findByRole("table", { name: "Migrate & import" });
  expect(await within(table).findByText("web01")).toBeInTheDocument();
  await vi.waitFor(() =>
    expect(screen.queryByRole("link", { name: "New migration" })).not.toBeInTheDocument(),
  );
});

it("opens the new-migration wizard from ?create=1", async () => {
  setup();
  const { router } = renderPage(<MigrationsPage />, {
    path: "/migrations",
    url: "/migrations?create=1",
  });
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/migrations/-new"));
});

it("lists VMs made from disk images and plans moving VMs from another cluster (review 1)", async () => {
  const user = userEvent.setup();
  const fromDisk = {
    ...vm("disk-vm", "running"),
    labels: { "orbivisor.io/migrated-from": "disk_image" },
  };
  mockLists({ "vm-import": [], vm: [web, fromDisk], node: [NODE] });
  server.use(
    http.get(apiUrl("/vmware-migrations"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/vmware-sources"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/dr-plans/:key/runs"), () =>
      HttpResponse.json({
        revision: 1,
        items: [run("t1", "test", "failed", 300), run("m1", "failover_planned", "succeeded", 200)],
      }),
    ),
    http.get(apiUrl("/dr-plans"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            ...plan("prod-move"),
            labels: { "orbivisor.io/migrated-from": "orbivisor" },
            status: { ...plan("prod-move").status, run: undefined },
          },
          // 마법사가 만들지 않은 복구 계획은 넣지 않는다
          { ...plan("web-tier"), id: "019a0f3c-0000-7000-8000-0000000000ff" },
        ],
      }),
    ),
  );
  renderPage(<MigrationsPage />, { path: "/migrations" });
  const table = await screen.findByRole("table", { name: "Migrate & import" });
  const remote = (await within(table).findByText("prod-move")).closest("tr")!;
  expect(within(remote).getByRole("link", { name: "prod-move" })).toHaveAttribute(
    "href",
    "/dr-plans/prod-move",
  );
  expect(remote).toHaveTextContent("Another Orbivisor cluster");
  // 상태는 실제 실행으로: 계획된 이전이 끝났으면 "옮김 끝"(시험 실행은 세지 않음)
  expect(await within(remote).findByText("Moved")).toBeInTheDocument();
  const disk = within(table).getByText("disk-vm").closest("tr")!;
  expect(disk).toHaveTextContent("Disk image");
  expect(names(table).sort()).toEqual(["disk-vm", "prod-move"]);
  await user.click(screen.getByRole("button", { name: "Disk images" }));
  expect(names(table)).toEqual(["disk-vm"]);
});
