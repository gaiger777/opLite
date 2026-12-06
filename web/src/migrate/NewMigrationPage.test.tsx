import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { putResource } from "@/api/optimistic";
import { NewMigrationPage } from "@/migrate/NewMigrationPage";
import { resetUploads } from "@/storage/upload";
import { expectNoAxeViolations } from "@/test/axe";
import { FakeXhr } from "@/test/fakeXhr";
import { fleetCluster } from "@/test/fleet";
import { NODE, pool, remote, vm, vmImport, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { vmwareSource } from "@/test/vmware";

afterEach(() => {
  toast.dismiss();
  vi.unstubAllGlobals();
  resetUploads();
});

function setup() {
  mockLists({
    node: [NODE],
    "vm-import": [vmImport("web01", 1)],
    "storage-pool": [pool("fast")],
    network: [{ id: "net1", name: "lan" }],
    volume: [
      volume("web-disk", "fast"),
      volume("incoming", "fast", { phase: "pending" }),
      volume("busy", "fast", { attached_to: "019a0f3c-0000-7000-8000-000000000001" }),
    ],
  });
  server.use(
    http.get(apiUrl("/vmware-sources"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          vmwareSource("vc1"),
          vmwareSource("esx7", 2, {
            status: { error: "connection refused" },
          }),
        ],
      }),
    ),
    http.get(apiUrl("/vmware-migrations"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/remotes"), () => HttpResponse.json({ revision: 1, items: [remote("dr")] })),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
  );
}

function open(source?: string, as = ADMIN) {
  return renderPage(<NewMigrationPage />, {
    path: "/migrations/-new",
    url: source ? `/migrations/-new?source=${source}` : "/migrations/-new",
    as,
  });
}

const current = () => screen.getByRole("listitem", { current: "step" });

it("shows the source cards by group with what the chosen source can do", async () => {
  const user = userEvent.setup();
  setup();
  const { container, router } = open();
  expect(await screen.findByRole("heading", { level: 1, name: "New migration" })).toBeVisible();
  expect(current()).toHaveTextContent("Source");
  const groups = ["Virtualization platforms", "Files", "Orbivisor"].map((name) =>
    within(screen.getByRole("group", { name }))
      .getAllByRole("radio")
      .map((r) => r.querySelector("span.font-semibold")!.textContent),
  );
  expect(groups).toEqual([
    ["VMware vCenter · ESXi", "Proxmox VE", "Microsoft Hyper-V"],
    ["OVA · OVF", "Disk image", "ESXi datastore files"],
    ["Another Orbivisor cluster"],
  ]);
  // 처음에는 고를 수 있는 첫 원본(VMware)이고, 오른쪽에 할 수 있는 일과 저장된 연결(상태)
  expect(screen.getByRole("radio", { name: /VMware vCenter/ })).toBeChecked();
  const summary = screen.getByRole("complementary", { name: "VMware vCenter · ESXi" });
  expect(within(summary).getAllByRole("listitem")[0]).toHaveTextContent(
    "Copies disks ahead while the VM keeps running (warm migration)",
  );
  expect(await within(summary).findByText("vc1")).toBeInTheDocument();
  expect(within(summary).getByText("vc1").closest("li")).toHaveTextContent(
    "vc1.example.com · vSphere 8.0.2Connected",
  );
  expect(within(summary).getByText("esx7").closest("li")).toHaveTextContent("Failed");
  expect(within(summary).getByRole("button", { name: "New connection" })).toBeInTheDocument();
  await expectNoAxeViolations(container);

  // "준비 중" 카드는 고르지 않고 안내만
  await user.click(screen.getByRole("radio", { name: /Proxmox VE/ }));
  expect(screen.getByRole("status")).toHaveTextContent("Proxmox VE is coming in a later release.");
  expect(screen.getByRole("radio", { name: /Proxmox VE/ })).not.toBeChecked();

  // 카드는 한 라디오 묶음: 고른 카드만 Tab에 걸리고, 화살표로 옮겨 고른다(준비 중 카드는 건너뜀)
  expect(screen.getByRole("radiogroup", { name: "Source" })).toBeInTheDocument();
  expect(screen.getByRole("radio", { name: /VMware vCenter/ })).toHaveAttribute("tabindex", "0");
  expect(screen.getByRole("radio", { name: /Proxmox VE/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  screen.getByRole("radio", { name: /VMware vCenter/ }).focus();
  await user.keyboard("{ArrowRight}");
  expect(screen.getByRole("radio", { name: /OVA · OVF/ })).toHaveFocus();
  expect(screen.getByRole("radio", { name: /OVA · OVF/ })).toBeChecked();

  // 다른 원본을 고르면 주소(기록을 쌓지 않고 바꿔 씀)·요약·다음 단계 이름이 바뀐다
  await user.click(screen.getByRole("radio", { name: /Disk image/ }));
  expect(router.state.location.search).toBe("?source=disk");
  expect(router.state.historyAction).toBe("REPLACE");
  expect(screen.getByRole("complementary", { name: "Disk image" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Next: Upload file/ })).toBeEnabled();
});

it("dims every source a viewer may not use and says why", async () => {
  setup();
  open(undefined, { ...ADMIN, role: "viewer" });
  const ova = await screen.findByRole("radio", { name: /OVA · OVF/ });
  await vi.waitFor(() => expect(ova).toHaveAttribute("aria-disabled", "true"));
  expect(ova).toHaveAccessibleDescription(/You lack the permission for this source \(vm\.create\)/);
  expect(screen.getByRole("radio", { name: /Another Orbivisor/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(screen.getByRole("button", { name: /^Next/ })).toBeDisabled();
});

it("uploads an OVA and matches the target inside the wizard", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  const user = userEvent.setup();
  setup();
  server.use(
    http.post(apiUrl("/vm-imports/ova/check"), () => new HttpResponse(null, { status: 204 })),
  );
  const { router, queryClient } = open("ova");
  // 단계 표시는 마법사가 실제로 보이는 단계만
  expect(
    within(await screen.findByRole("list", { name: "Steps" }))
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["1Source", "2Upload file", "3Target mapping"]);
  await user.click(await screen.findByRole("button", { name: /^Next: Upload file/ }));
  expect(current()).toHaveTextContent("Upload file");
  expect(screen.getByRole("heading", { name: "Upload an OVA" })).toBeInTheDocument();
  // 오른쪽 요약은 다음 단계에서도 남는다
  expect(screen.getByRole("complementary", { name: "OVA · OVF" })).toBeInTheDocument();
  // 뒤로 가면 원본 카드
  await user.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByRole("radio", { name: /OVA · OVF/ })).toBeChecked();
  await user.click(screen.getByRole("button", { name: /^Next: Upload file/ }));
  // 고른 파일은 ×로 지울 수 있다(85-6 리뷰 1) — 지우면 다시 고르라고 한다
  await user.upload(screen.getByLabelText("OVA file"), new File(["ova"], "Old.ova"));
  await user.click(screen.getByRole("button", { name: "Remove Old.ova" }));
  expect(screen.queryByText("Old.ova")).not.toBeInTheDocument();
  expect(screen.getByText("Choose a file")).toBeVisible();
  await user.upload(screen.getByLabelText("OVA file"), new File(["ova"], "Web01.ova"));
  await user.click(screen.getByRole("button", { name: /^Start upload/ }));
  expect(screen.getByText("An import with this name already exists.")).toBeVisible();
  await user.clear(screen.getByLabelText("Name"));
  await user.type(screen.getByLabelText("Name"), "web02");
  await user.click(screen.getByRole("button", { name: /^Start upload/ }));
  // 목록으로 나가지 않고 대상 맞추기에서 다 올리기를 기다린다
  expect(current()).toHaveTextContent("Target mapping");
  expect(screen.getByRole("status")).toHaveTextContent(/Uploading web02/);
  expect(router.state.location.pathname).toBe("/migrations/-new");
  await vi.waitFor(() => expect(FakeXhr.last).toBeDefined());
  expect(FakeXhr.last!.url).toContain("/vm-imports/ova?name=web02&file_name=Web01.ova");
  // 서버가 풀어 본 가져오기가 오면 실행 폼
  act(() => putResource(queryClient, "vm-import", vmImport("web02", 2)));
  expect(await screen.findByRole("button", { name: "Import" })).toBeInTheDocument();
  expect(screen.getByText(/Source VM Web 01/)).toBeInTheDocument();
});

it("walks the ESXi steps inside the wizard", async () => {
  const user = userEvent.setup();
  setup();
  server.use(
    http.post(apiUrl("/vm-imports/esxi/browse"), () =>
      HttpResponse.json({
        datastores: [
          {
            name: "datastore1",
            vms: [
              {
                vmx: "db/db.vmx",
                name: "db",
                guest_os: "ubuntu-64",
                vcpus: 2,
                memory_mib: 2048,
                disks: 1,
                locked: false,
                error: null,
              },
            ],
          },
        ],
      }),
    ),
  );
  open("esxi");
  await user.click(await screen.findByRole("button", { name: /^Next: Connection/ }));
  expect(current()).toHaveTextContent("Connection");
  await user.type(screen.getByLabelText("Host"), "esxi1.lab");
  await user.type(screen.getByLabelText("User"), "root");
  await user.click(screen.getByRole("button", { name: /^Connect/ }));
  const table = await screen.findByRole("table", { name: "Virtual machines" });
  expect(current()).toHaveTextContent("Choose VMs");
  await user.click(within(table).getByRole("radio", { name: "db (datastore1)" }));
  await user.click(screen.getByRole("button", { name: /^Next/ }));
  // 이름은 VM 고르기의 끝, 다음은 마법사 안의 대상 맞추기
  expect(current()).toHaveTextContent("Choose VMs");
  expect(screen.getByLabelText("Name")).toHaveValue("db");
  expect(screen.getByRole("button", { name: /^Next: Target mapping/ })).toBeInTheDocument();
  // 아래 "뒤로"는 앞 단계로(VM 목록), 다시 뒤로는 연결, 그다음은 원본 카드
  await user.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByRole("table", { name: "Virtual machines" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByLabelText("Host")).toHaveValue("esxi1.lab");
  await user.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByRole("radio", { name: /ESXi datastore files/ })).toBeChecked();
});

it("makes a VM from an uploaded disk image with filled-in settings", async () => {
  const user = userEvent.setup();
  setup();
  let body: unknown = null;
  let from: string | null = null;
  server.use(
    http.post(apiUrl("/vms"), async ({ request }) => {
      body = await request.json();
      from = new URL(request.url).searchParams.get("migrated_from");
      return HttpResponse.json(vm("web-disk", "running"), { status: 201 });
    }),
  );
  const { router } = open("disk");
  await user.click(await screen.findByRole("button", { name: /^Next: Upload file/ }));
  // 붙은 디스크는 없고, 가져오는 중인 디스크는 고를 수 없다
  const select = screen.getByLabelText("Disk");
  expect(within(select).queryByText(/busy/)).not.toBeInTheDocument();
  expect(within(select).getByRole("option", { name: "incoming (importing…)" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Upload a disk image" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Next: VM settings/ }));
  expect(screen.getByText("Choose a ready disk.")).toBeVisible();
  await user.selectOptions(select, "web-disk");
  await user.click(screen.getByRole("button", { name: /^Next: VM settings/ }));

  expect(current()).toHaveTextContent("VM settings");
  expect(screen.getByLabelText("Name")).toHaveValue("web-disk");
  expect(screen.getByLabelText("vCPUs")).toHaveValue("2");
  await user.selectOptions(screen.getByLabelText("Network"), "lan");
  await user.clear(screen.getByLabelText("Memory (MiB)"));
  await user.type(screen.getByLabelText("Memory (MiB)"), "4096");
  await user.click(screen.getByRole("button", { name: /^Next: Confirm/ }));

  expect(current()).toHaveTextContent("Confirm");
  await user.click(screen.getByRole("button", { name: /^Create VM/ }));
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/vms/web-disk"));
  // 이전 출처 레이블은 서버가 단다 — 웹은 질의로 알린다(리뷰 2 중요 4)
  expect(from).toBe("disk_image");
  expect(body).toMatchObject({
    name: "web-disk",
    spec: {
      cpu: { sockets: 1, cores: 2 },
      memory_mib: 4096,
      firmware: "bios",
      disks: [{ volume: "web-disk", bus: "virtio-blk", boot_order: 1 }],
      nics: [{ network: "lan", model: "virtio" }],
      power: "running",
    },
  });
});

it("makes a recovery plan for VMs of another Orbivisor cluster", async () => {
  const user = userEvent.setup();
  setup();
  let body: unknown = null;
  let from: string | null = null;
  server.use(
    http.get(apiUrl("/remotes/dr/api/vms"), () =>
      HttpResponse.json({ revision: 1, items: [vm("web", "running"), vm("db", "stopped")] }),
    ),
    http.post(apiUrl("/dr-plans"), async ({ request }) => {
      body = await request.json();
      from = new URL(request.url).searchParams.get("migrated_from");
      return HttpResponse.json({ name: "dr-move" }, { status: 201 });
    }),
  );
  const { router } = open("orbivisor");
  const summary = await screen.findByRole("complementary", { name: "Another Orbivisor cluster" });
  expect(await within(summary).findByText("dr")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Next: Connection/ }));
  await user.click(screen.getByRole("button", { name: /^Next: Choose VMs/ }));
  expect(screen.getByText("Choose a remote cluster.")).toBeVisible();
  await user.click(screen.getByRole("radio", { name: /dr/ }));
  await user.click(screen.getByRole("button", { name: /^Next: Choose VMs/ }));
  expect(current()).toHaveTextContent("Choose VMs");
  await user.click(await screen.findByRole("checkbox", { name: /web/ }));
  await user.click(screen.getByRole("button", { name: /^Next: Target mapping/ }));
  expect(screen.getByLabelText("Plan name")).toHaveValue("dr-move");
  await user.click(screen.getByRole("button", { name: /^Next: Confirm/ }));
  expect(screen.getByText("Choose a pool.")).toBeVisible();
  await user.selectOptions(screen.getByLabelText("Pool"), "fast");
  await user.click(screen.getByRole("button", { name: /^Next: Confirm/ }));
  await user.click(screen.getByRole("button", { name: /^Create recovery plan/ }));
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/dr-plans/dr-move"));
  expect(from).toBe("orbivisor");
  expect(body).toMatchObject({
    name: "dr-move",
    spec: { source: "dr", pool: "fast", groups: [{ vms: [{ vm: "web" }] }] },
  });
});

it("moves a VM of this cluster to another Orbivisor with the same id (live or powered off)", async () => {
  const user = userEvent.setup();
  setup();
  const fleetNode = { ...NODE, status: { ...NODE.status, features: ["fleet-migrate"] } };
  const dr = fleetCluster("dr-site", { remote: "dr" });
  dr.summary!.cluster.features = ["fleet-view", "fleet-migrate"];
  mockLists({
    node: [fleetNode],
    vm: [vm("web", "running"), vm("db", "stopped")],
    "storage-pool": [pool("fast")],
  });
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({ clusters: [fleetCluster("lab"), dr], generated_at: Date.now() }),
    ),
    ...["storage-pools", "networks", "security-groups", "folders"].map((path) =>
      http.get(apiUrl(`/remotes/dr/api/${path}`), () =>
        HttpResponse.json({ revision: 1, items: [] }),
      ),
    ),
  );
  open("orbivisor");
  await user.click(await screen.findByRole("button", { name: /^Next: Connection/ }));
  const how = await screen.findByRole("group", { name: "How to move" });
  expect(within(how).getByRole("radio", { name: /^With a DR plan/ })).toBeChecked();
  await user.click(within(how).getByRole("radio", { name: /^Live move/ }));
  await user.click(screen.getByRole("radio", { name: /^dr/ }));
  await user.click(screen.getByRole("button", { name: /^Next: Choose VMs/ }));
  // 라이브는 이 클러스터의 실행 중인 VM만
  const list = await screen.findByRole("group", { name: "VM of this cluster to send to dr" });
  expect(within(list).getByRole("radio", { name: /web/ })).toBeInTheDocument();
  expect(within(list).queryByRole("radio", { name: /db/ })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Open the move" }));
  expect(screen.getByText("Choose the VM to move.")).toBeVisible();
  await user.click(within(list).getByRole("radio", { name: /web/ }));
  await user.click(screen.getByRole("button", { name: "Open the move" }));
  const dialog = await screen.findByRole("dialog", { name: "Migrate web" });
  expect(await within(dialog).findByRole("radio", { name: "Another cluster" })).toBeChecked();
  expect(dialog).toHaveAttribute("data-slot", "create-sheet");
  expect(within(dialog).getByRole("radio", { name: /^Live/ })).toBeChecked();
  await vi.waitFor(() => expect(within(dialog).getByLabelText("Target cluster")).toHaveValue("dr"));
});

it("keeps only the DR plan path without vm.fleet_move or the cluster feature", async () => {
  const user = userEvent.setup();
  setup();
  open("orbivisor");
  await user.click(await screen.findByRole("button", { name: /^Next: Connection/ }));
  await screen.findByRole("radio", { name: /dr/ });
  expect(screen.queryByRole("group", { name: "How to move" })).not.toBeInTheDocument();
});

it("opens the VMware connection dialog from the summary", async () => {
  const user = userEvent.setup();
  setup();
  open("vmware");
  const summary = await screen.findByRole("complementary", { name: "VMware vCenter · ESXi" });
  await user.click(within(summary).getByRole("button", { name: "New connection" }));
  expect(await screen.findByRole("dialog", { name: "Connect a vCenter or ESXi" })).toBeVisible();
});

it("creates a VMware connection in place when there is none, and picks it", async () => {
  const user = userEvent.setup();
  setup();
  let saved = false;
  server.use(
    http.get(apiUrl("/vmware-sources"), () =>
      HttpResponse.json({ revision: 1, items: saved ? [vmwareSource("vc9")] : [] }),
    ),
    http.post(apiUrl("/vmware-sources"), () => {
      saved = true;
      return HttpResponse.json(vmwareSource("vc9"), { status: 201 });
    }),
  );
  open("vmware");
  await user.click(await screen.findByRole("button", { name: /^Next: Connection/ }));
  expect(await screen.findByText("No saved vCenter or ESXi connection yet.")).toBeInTheDocument();
  // 연결이 없으면 다음으로 갈 수 없고, 요약 칸에는 "새 연결"이 겹쳐 있지 않다
  expect(screen.getByRole("button", { name: /^Next: VMs/ })).toBeDisabled();
  expect(
    within(screen.getByRole("complementary")).queryByRole("button", { name: "New connection" }),
  ).toBeNull();
  // 링크로 마법사를 떠나지 않고 같은 자리에서 대화상자
  expect(screen.queryByRole("link", { name: "Source connections" })).not.toBeInTheDocument();
  const form = screen.getByRole("heading", { level: 2, name: "Connection" }).closest("section")!;
  await user.click(within(form as HTMLElement).getByRole("button", { name: "New connection" }));
  const dialog = await screen.findByRole("dialog", { name: "Connect a vCenter or ESXi" });
  await user.type(within(dialog).getByLabelText("Name"), "vc9");
  await user.type(within(dialog).getByLabelText("Host"), "vc9.example.com");
  await user.type(within(dialog).getByLabelText("User"), "migr@vsphere.local");
  await user.type(within(dialog).getByLabelText("Password"), "s3cret-pass");
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
  // 만든 연결을 바로 고른다(onSaved)
  await vi.waitFor(() =>
    expect(screen.getByRole("combobox", { name: "Source connection" })).toHaveValue(
      vmwareSource("vc9").id,
    ),
  );
});

it("starts over from the source cards when the address names another source", async () => {
  const user = userEvent.setup();
  setup();
  const { router } = open("ova");
  await user.click(await screen.findByRole("button", { name: /^Next: Upload file/ }));
  expect(current()).toHaveTextContent("Upload file");
  // 뒤로 가기 등으로 주소의 원본이 바뀌면 앞 원본의 단계가 남지 않는다(리뷰 C4)
  await act(() => router.navigate("/migrations/-new?source=disk"));
  expect(current()).toHaveTextContent("Source");
  expect(screen.getByRole("radio", { name: /Disk image/ })).toBeChecked();
});

it("says in the wizard when the OVA upload is refused and uploads again (review 2)", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  const user = userEvent.setup();
  setup();
  server.use(
    http.post(apiUrl("/vm-imports/ova/check"), () =>
      HttpResponse.json({ code: "insufficient_storage", message: "no room" }, { status: 507 }),
    ),
  );
  open("ova");
  await user.click(await screen.findByRole("button", { name: /^Next: Upload file/ }));
  await user.upload(screen.getByLabelText("OVA file"), new File(["ova"], "Big.ova"));
  await user.clear(screen.getByLabelText("Name"));
  await user.type(screen.getByLabelText("Name"), "big");
  await user.click(screen.getByRole("button", { name: /^Start upload/ }));
  // 끝없이 "올리는 중"이 아니라 마법사 안에 까닭과 다시 올리기
  expect(await screen.findByRole("alert")).toHaveTextContent(/^Could not upload big:/);
  await user.click(screen.getByRole("button", { name: "Upload again" }));
  expect(current()).toHaveTextContent("Upload file");
  expect(screen.getByLabelText("Name")).toHaveValue("big");
});

it("asks before changing the source past the first step and hides it on the last (review 2)", async () => {
  const user = userEvent.setup();
  setup();
  open("disk");
  await user.click(await screen.findByRole("button", { name: /^Next: Upload file/ }));
  const summary = () => screen.getByRole("complementary", { name: "Disk image" });
  // 첫 단계에서는 묻지 않고 돌아간다
  await user.click(within(summary()).getByRole("button", { name: "Change source" }));
  expect(screen.getByRole("radio", { name: /Disk image/ })).toBeChecked();
  await user.click(screen.getByRole("button", { name: /^Next: Upload file/ }));
  await user.selectOptions(screen.getByLabelText("Disk"), "web-disk");
  await user.click(screen.getByRole("button", { name: /^Next: VM settings/ }));
  expect(current()).toHaveTextContent("VM settings");
  await user.click(within(summary()).getByRole("button", { name: "Change source" }));
  const ask = await screen.findByRole("alertdialog", { name: "Change the source?" });
  await user.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(current()).toHaveTextContent("VM settings");
  await user.click(screen.getByRole("button", { name: /^Next: Confirm/ }));
  // 마지막 단계에서는 없다
  expect(current()).toHaveTextContent("Confirm");
  expect(within(summary()).queryByRole("button", { name: "Change source" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Back" }));
  await user.click(within(summary()).getByRole("button", { name: "Change source" }));
  await user.click(
    within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Change source" }),
  );
  expect(await screen.findByRole("radio", { name: /Disk image/ })).toBeChecked();
});
