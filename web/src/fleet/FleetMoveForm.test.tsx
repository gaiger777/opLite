// 다른 클러스터로 옮기기 대화상자(계획 90-9): 원격 고르기·맵 기본값·L2·같은 저장소 칩·미리 보기 막힘·꺼서 권함·숨김
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Node, Principal, Vm } from "@/api/types";
import { resetTasks } from "@/tasks/tasks";
import { fleetCluster } from "@/test/fleet";
import { NODE, pool, task, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmMigrateDialog } from "@/vms/VmMigrateDialog";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};

function node(id: string, name: string, features = ["fleet-view", "fleet-migrate"]): Node {
  return { ...NODE, id, name, status: { ...NODE.status, arch: "aarch64", features } };
}
const NODES = [node("n1", "node-a"), node("n2", "node-b")];

const web: Vm = vm("web", "running", {
  spec: {
    ...vm("web", "running").spec,
    disks: [
      { volume: "web-root", bus: "virtio-blk" },
      { volume: "web-data", bus: "virtio-blk" },
    ],
    nics: [
      { network: "lan", model: "virtio", security_groups: ["web"] },
      { network: "app", model: "virtio" },
    ],
  },
});
const VOLUMES = [volume("web-root", "local"), volume("web-data", "nfs")];

/** 원격 b(옮기기를 앎)·old(옛 판)·edge(닿지 않음) */
function fleetWith() {
  const b = fleetCluster("busan", { remote: "b" });
  b.summary!.cluster.features = ["fleet-view", "fleet-migrate"];
  const old = fleetCluster("old-site", { remote: "old" });
  const edge = { ...fleetCluster("edge", { remote: "edge" }), state: "unreachable" as const };
  delete edge.summary;
  return { clusters: [fleetCluster("hub"), b, old, edge], generated_at: Date.now() };
}

function remoteLists() {
  const list = (names: string[]) => () =>
    HttpResponse.json({ revision: 1, items: names.map((name, i) => ({ id: `r${i}`, name })) });
  server.use(
    http.get(apiUrl("/fleet"), () => HttpResponse.json(fleetWith())),
    http.get(apiUrl("/remotes/b/api/storage-pools"), list(["local", "nfs", "ssd"])),
    http.get(apiUrl("/remotes/b/api/networks"), list(["lan", "app-b"])),
    http.get(apiUrl("/remotes/b/api/security-groups"), list(["web"])),
    http.get(apiUrl("/remotes/b/api/folders"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
}

const PREVIEW = {
  target_node: "00000000-0000-0000-0000-0000000000b1",
  target_node_name: "busan-n1",
  disks: [
    { volume: VOLUMES[0]!.id, pool: "local", mode: "copy", bytes: 16 * 1024 ** 3, format: "qcow2" },
    { volume: VOLUMES[1]!.id, pool: "nfs", mode: "shared", bytes: 0, format: "qcow2" },
  ],
  nics: [
    { index: 0, network: "lan", l2: "same", ip_kept: true },
    { index: 1, network: "app-b", l2: "different", ip_kept: true },
  ],
  warnings: ["2 backups stay in hub"],
};

async function openRemote(v: Vm = web) {
  renderPage(<VmMigrateDialog vm={v} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: `Migrate ${v.name}` });
  expect(dialog).not.toHaveAttribute("data-slot", "create-sheet");
  await userEvent.click(await within(dialog).findByRole("radio", { name: "Remote cluster" }));
  // 다른 클러스터 쪽은 칸이 4개를 넘어 옆 서랍이다(이 클러스터 안 옮기기는 대화상자)
  return waitFor(() => {
    const sheet = screen.getByRole("dialog", { name: `Migrate ${v.name}` });
    expect(sheet).toHaveAttribute("data-slot", "create-sheet");
    return sheet;
  });
}

it("picks a remote, maps by name, shows the no-copy and L2 chips and starts a live move", async () => {
  mockLists({
    vm: [web],
    node: NODES,
    volume: VOLUMES,
    "storage-pool": [pool("local"), pool("nfs")],
  });
  remoteLists();
  const previews: { url: URL; body: unknown }[] = [];
  const starts: unknown[] = [];
  server.use(
    http.post(apiUrl(`/vms/${web.id}/fleet-migrate`), async ({ request }) => {
      const url = new URL(request.url);
      const body = await request.json();
      if (url.searchParams.get("dry_run") === "true") {
        previews.push({ url, body });
        return HttpResponse.json(PREVIEW);
      }
      starts.push(body);
      return HttpResponse.json(task("t-fleet", "vm-fleet-migrate", web.id), { status: 202 });
    }),
  );
  const dialog = await openRemote();
  const remote = within(dialog).getByLabelText("Target cluster");
  // 옛 판·닿지 않는 원격은 고를 수 없다
  await waitFor(() =>
    expect(
      within(remote).getByRole("option", { name: "old-site (needs an upgrade for moves)" }),
    ).toBeDisabled(),
  );
  expect(within(remote).getByRole("option", { name: "edge (unreachable)" })).toBeDisabled();
  await userEvent.selectOptions(remote, "b");
  // 같은 이름이 기본, 대상에 없는 이름(app)은 골라야 한다
  expect(await within(dialog).findByLabelText("Target for local")).toHaveValue("local");
  expect(within(dialog).getByLabelText("Target for nfs")).toHaveValue("nfs");
  expect(within(dialog).getByLabelText("Target for lan")).toHaveValue("lan");
  expect(within(dialog).getByLabelText("Target for app")).toHaveValue("");
  expect(within(dialog).getByText(/busan has no item with the same name/)).toBeInTheDocument();
  expect(previews).toEqual([]);
  await userEvent.selectOptions(within(dialog).getByLabelText("Target for app"), "app-b");
  // 미리 보기: 같은 저장소 칩·L2 칩·경고
  expect(await within(dialog).findByText("Same storage — no copy")).toBeInTheDocument();
  expect(within(dialog).getByText(/^Copy 16(\.0)? GiB$/)).toBeInTheDocument();
  expect(within(dialog).getByText("Same L2")).toBeInTheDocument();
  expect(within(dialog).getByText("Different L2")).toBeInTheDocument();
  expect(within(dialog).getByText("2 backups stay in hub")).toBeInTheDocument();
  expect(
    within(dialog).getByText(/^Target node busan-n1 · copies 16(\.0)? GiB$/),
  ).toBeInTheDocument();
  expect(previews.at(-1)!.body).toEqual({ remote: "b", networks: { app: "app-b" } });
  await userEvent.type(within(dialog).getByLabelText("Bandwidth limit (MiB/s)"), "200");
  await waitFor(() => expect(previews.at(-1)!.body).toMatchObject({ bandwidth_mib: 200 }));
  const submit = within(dialog).getByRole("button", { name: "Move live" });
  await waitFor(() => expect(submit).toBeEnabled());
  await userEvent.click(submit);
  expect(await screen.findByText("Move web to busan")).toBeInTheDocument();
  expect(starts).toEqual([{ remote: "b", networks: { app: "app-b" }, bandwidth_mib: 200 }]);
});

it("says whom to ask when the user cannot see the other clusters", async () => {
  mockLists({ vm: [web], node: NODES, volume: VOLUMES, "storage-pool": [pool("local")] });
  // 폴더의 vm.fleet_move만으로는 `/fleet`을 볼 수 없다.
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({ code: "forbidden", message: "cluster.admin is needed" }, { status: 403 }),
    ),
  );
  const dialog = await openRemote();
  expect(
    await within(dialog).findByText(/Ask a cluster administrator to move the VM/),
  ).toBeVisible();
});

it("suggests a powered-off move when the target refuses a live one and sends it with shutdown", async () => {
  mockLists({ vm: [web], node: NODES, volume: VOLUMES, "storage-pool": [] });
  remoteLists();
  const cold: { url: URL; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/remotes/b/api/networks"), () =>
      HttpResponse.json({ revision: 1, items: [{ name: "lan" }, { name: "app" }] }),
    ),
    http.post(apiUrl(`/vms/${web.id}/fleet-migrate`), () =>
      HttpResponse.json(
        {
          code: "remote_rejected",
          message: 'remote cluster "b" refused (migration_incompatible): qemu 9.2 vs 10.0',
          details: { remote: "b", code: "migration_incompatible", message: "qemu 9.2 vs 10.0" },
        },
        { status: 409 },
      ),
    ),
    http.post(apiUrl(`/vms/${web.id}/fleet-move`), async ({ request }) => {
      cold.push({ url: new URL(request.url), body: await request.json() });
      return HttpResponse.json({ ...PREVIEW, warnings: [] });
    }),
  );
  const dialog = await openRemote();
  await userEvent.selectOptions(await within(dialog).findByLabelText("Target cluster"), "b");
  const alert = await within(dialog).findByText("This move can't start");
  expect(
    within(dialog).getByText(
      "The target node runs a different QEMU version, so a live move isn't possible.",
    ),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("button", { name: "Move live" })).toBeDisabled();
  expect(alert).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Cold migrate instead" }));
  expect(within(dialog).getByRole("radio", { name: /^Cold/ })).toBeChecked();
  expect(
    within(dialog).getByText("The VM is running: it is shut down (ACPI) before the move."),
  ).toBeInTheDocument();
  expect(
    await within(dialog).findByText("The target cluster accepts this move."),
  ).toBeInTheDocument();
  expect(cold.at(-1)!.url.searchParams.get("shutdown")).toBe("true");
  expect(cold.at(-1)!.url.searchParams.get("dry_run")).toBe("true");
  // 꺼서 옮기기는 옮긴 뒤 켜기(켜진 VM이면 기본 켬)
  expect(cold.at(-1)!.body).toEqual({ remote: "b", start: true });
  expect(within(dialog).getByRole("button", { name: "Cold migrate" })).toBeEnabled();
});

it("opens a stopped VM on this cluster with cold migration, and offers only the cold move to another cluster", async () => {
  const off = vm("off", "stopped");
  mockLists({ vm: [off], node: NODES, volume: [], "storage-pool": [] });
  remoteLists();
  renderPage(<VmMigrateDialog vm={off} onClose={() => {}} />);
  // 이 클러스터 안에서도 콜드 마이그레이션할 수 있다
  expect(await screen.findByRole("radio", { name: "This cluster" })).toBeChecked();
  expect(screen.getByRole("radio", { name: /^Live/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: /^Cold/ })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: "Remote cluster" }));
  const dialog = await screen.findByRole("dialog", { name: "Migrate off" });
  await waitFor(() => expect(dialog).toHaveAttribute("data-slot", "create-sheet"));
  expect(within(dialog).getByRole("radio", { name: /^Live/ })).toBeDisabled();
  expect(within(dialog).getByRole("radio", { name: /^Cold/ })).toBeChecked();
});

// 계획 106: 기밀 VM은 라이브로 옮기지 않는다 — 이 클러스터에서도 다른 클러스터로도 콜드 마이그레이션만
it("offers a running confidential VM only the cold move, here and to another cluster", async () => {
  const cvm: Vm = { ...web, spec: { ...web.spec, confidential: "sev-snp" } };
  mockLists({ vm: [cvm], node: NODES, volume: VOLUMES, "storage-pool": [] });
  remoteLists();
  renderPage(<VmMigrateDialog vm={cvm} onClose={() => {}} />);
  expect(await screen.findByRole("radio", { name: "This cluster" })).toBeChecked();
  expect(screen.getByRole("radio", { name: /^Live/ })).toBeDisabled();
  expect(
    screen.getByText("A confidential VM cannot be migrated live. Use cold migration."),
  ).toBeInTheDocument();
  expect(screen.getByRole("radio", { name: /^Cold/ })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: "Remote cluster" }));
  const dialog = await screen.findByRole("dialog", { name: "Migrate web" });
  expect(
    await within(dialog).findByText("A confidential VM cannot move live."),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("radio", { name: /^Live/ })).toBeDisabled();
  expect(within(dialog).getByRole("radio", { name: /^Cold/ })).toBeChecked();
});

it("hides the other cluster without vm.fleet_move or on a cluster that doesn't know moves", async () => {
  mockLists({ vm: [web], node: NODES, volume: VOLUMES, "storage-pool": [] });
  renderPage(<VmMigrateDialog vm={web} onClose={() => {}} />, { as: OPERATOR });
  const dialog = await screen.findByRole("dialog", { name: "Migrate web" });
  await within(dialog).findByLabelText("Target node");
  expect(within(dialog).queryByRole("radio", { name: "Remote cluster" })).not.toBeInTheDocument();
});

it("hides the other cluster while a node lacks the fleet-migrate feature", async () => {
  mockLists({
    vm: [web],
    node: [node("n1", "node-a"), node("n2", "node-b", ["fleet-view"])],
    volume: VOLUMES,
    "storage-pool": [],
  });
  renderPage(<VmMigrateDialog vm={web} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: "Migrate web" });
  await within(dialog).findByLabelText("Target node");
  expect(within(dialog).queryByRole("radio", { name: "Remote cluster" })).not.toBeInTheDocument();
});
