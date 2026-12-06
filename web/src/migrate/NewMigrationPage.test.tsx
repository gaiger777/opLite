import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { putResource } from "@/api/optimistic";
import { MIGRATION_DRAFT, NewMigrationPage } from "@/migrate/NewMigrationPage";
import { resetUploads } from "@/storage/upload";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, fillIn } from "@/test/composer";
import { FakeXhr } from "@/test/fakeXhr";
import { fleetCluster } from "@/test/fleet";
import { NODE, pool, remote, vm, vmImport, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { vmwareSource } from "@/test/vmware";

afterEach(() => {
  toast.dismiss();
  sessionStorage.clear();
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

type User = ReturnType<typeof userEvent.setup>;

/** 패널 값 단추(이름 `<제목>: <요약>`) */
const slot = (title: string) =>
  screen.getByRole("button", {
    name: new RegExp(`^${title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}:`),
  });

const esc = (x: string) => x.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** 패널 값 단추를 눌러(작성기 조각을 늦게 받으니 기다린다) 그 고르기 창을 돌려준다 */
async function openPanel(user: User, title: string): Promise<HTMLElement> {
  await user.click(
    await screen.findByRole("button", { name: new RegExp(`^${esc(title)}:`) }, { timeout: 3000 }),
  );
  return screen.findByRole("dialog", { name: new RegExp(`^${esc(title)}`) });
}

async function apply(user: User, dialog: HTMLElement) {
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
}

it("shows the source cards by group on the first panel and switches the composer", async () => {
  const user = userEvent.setup();
  setup();
  const { container, router } = open();
  expect(await screen.findByRole("heading", { level: 1, name: "New migration" })).toBeVisible();
  // 처음에는 고를 수 있는 첫 원본(VMware)
  expect(await screen.findByRole("button", { name: /^Source: VMware vCenter/ })).toBeVisible();
  await expectNoAxeViolations(container);
  const cards = await openPanel(user, "Source");
  const groups = ["Virtualization platforms", "Files", "Orbivisor"].map((name) =>
    within(within(cards).getByRole("listbox", { name }))
      .getAllByRole("option")
      .map(
        (o) =>
          o.querySelector("span.font-medium, span.font-semibold")?.textContent ?? o.textContent,
      ),
  );
  expect(groups.map((g) => g.length)).toEqual([3, 3, 1]);
  expect(within(cards).getByRole("option", { name: /^VMware vCenter/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  // "준비 중" 카드는 고르지 않고 까닭을 말한다
  const proxmox = within(cards).getByRole("option", { name: /^Proxmox VE/ });
  expect(proxmox).toHaveAttribute("aria-disabled", "true");
  expect(proxmox).toHaveTextContent(/Proxmox VE is coming in a later release/);
  // 다른 원본을 고르면 주소(기록을 쌓지 않고 바꿔 씀)와 작성기가 바뀐다
  await choose(user, cards, "Disk image");
  expect(router.state.location.search).toBe("?source=disk");
  expect(router.state.historyAction).toBe("REPLACE");
  expect(await screen.findByRole("button", { name: /^Disk: Choose/ })).toBeVisible();
  expect(screen.getByRole("button", { name: "Create VM" })).toBeInTheDocument();
});

it("dims every source a viewer may not use and says so when none is left", async () => {
  setup();
  open(undefined, { ...ADMIN, role: "viewer" });
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "No source is open to you: each needs a permission you lack.",
  );
});

it("uploads an OVA and matches the target in place", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  const user = userEvent.setup();
  setup();
  server.use(
    http.post(apiUrl("/vm-imports/ova/check"), () => new HttpResponse(null, { status: 204 })),
  );
  const { router, queryClient } = open("ova");
  // 파일을 고르면 창이 닫히고, 고른 파일은 ×로 지울 수 있다
  let file = await openPanel(user, "OVA file");
  await user.upload(within(file).getByLabelText("OVA file"), new File(["ova"], "Old.ova"));
  expect(await screen.findByRole("button", { name: /^OVA file: Old\.ova/ })).toBeVisible();
  file = await openPanel(user, "OVA file");
  await user.click(within(file).getByRole("button", { name: "Remove Old.ova" }));
  expect(await screen.findByRole("button", { name: /^OVA file: Choose/ })).toBeVisible();
  file = await openPanel(user, "OVA file");
  await user.upload(within(file).getByLabelText("OVA file"), new File(["ova"], "Web01.ova"));
  // 파일 이름에서 지은 이름(web01)은 이미 있는 가져오기다
  expect(slot("Name")).toHaveTextContent("web01");
  await user.click(screen.getByRole("button", { name: "Start upload" }));
  // 막는 문제가 있으면 그 패널을 연다
  const name = await screen.findByRole("dialog", { name: /^Name/ });
  expect(within(name).getByText("An import with this name already exists.")).toBeVisible();
  await fillIn(user, "Name", "web02", name);
  await apply(user, name);
  await user.click(screen.getByRole("button", { name: "Start upload" }));
  // 목록으로 나가지 않고 같은 자리에서 다 올리기를 기다린다
  await vi.waitFor(() => expect(router.state.location.search).toBe("?source=ova&import=web02"));
  await vi.waitFor(() =>
    expect(screen.getAllByRole("status").map((x) => x.textContent)).toContainEqual(
      expect.stringMatching(/^Uploading web02/),
    ),
  );
  expect(router.state.location.pathname).toBe("/migrations/-new");
  await vi.waitFor(() => expect(FakeXhr.last).toBeDefined());
  expect(FakeXhr.last!.url).toContain("/vm-imports/ova?name=web02&file_name=Web01.ova");
  // 서버가 풀어 본 가져오기가 오면 대상 작성기
  act(() => putResource(queryClient, "vm-import", vmImport("web02", 2)));
  expect(await screen.findByRole("button", { name: "Import" })).toBeInTheDocument();
  expect(screen.getByText(/Source VM Web 01/)).toBeInTheDocument();
  // 이름은 가져오기 이름, 풀은 가져오기 노드에서 여유 가장 큰 풀(추천값)
  expect(slot("New VM name")).toHaveTextContent("web02");
  expect(slot("Storage pool for the disks")).toHaveTextContent("fast");
  expect(slot("NICs")).toBeInTheDocument();
});

it("connects to ESXi, picks a VM and keeps the password in memory only", async () => {
  const user = userEvent.setup();
  setup();
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/vm-imports/esxi/browse"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({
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
      });
    }),
    http.post(apiUrl("/vm-imports/esxi"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(vmImport("db", 3, { phase: "importing" }), { status: 201 });
    }),
  );
  const { router } = open("esxi");
  const conn = await openPanel(user, "Connection");
  await user.type(within(conn).getByLabelText("Host"), "esxi1.lab");
  await user.type(within(conn).getByLabelText("User"), "root");
  await user.type(within(conn).getByLabelText("Password"), "pw");
  await user.click(within(conn).getByRole("button", { name: "Connect" }));
  await vi.waitFor(() => expect(sent).toHaveLength(1));
  expect(JSON.stringify(sent[0])).toBe(
    '{"host":"esxi1.lab","port":443,"user":"root","password":"pw","datacenter":"ha-datacenter"}',
  );
  const vmDialog = await openPanel(user, "VM");
  await choose(user, vmDialog, "db");
  expect(slot("Name")).toHaveTextContent("db");
  // 탭 초안에는 비밀번호가 없다
  expect(sessionStorage.getItem(MIGRATION_DRAFT)).toContain("esxi1.lab");
  expect(sessionStorage.getItem(MIGRATION_DRAFT)).not.toContain("pw");
  // 원본을 바꿨다 돌아와도 연결(비밀번호 포함)은 메모리에 남는다
  await choose(user, await openPanel(user, "Source"), "Disk image");
  await screen.findByRole("button", { name: /^Disk:/ });
  await choose(user, await openPanel(user, "Source"), "ESXi datastore files");
  expect(await screen.findByRole("button", { name: /^Connection: root@esxi1\.lab/ })).toBeVisible();
  const again = await openPanel(user, "Connection");
  expect(within(again).getByLabelText("Password")).toHaveValue("pw");
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Create import" }));
  await vi.waitFor(() => expect(router.state.location.search).toBe("?source=esxi&import=db"));
  expect(JSON.stringify(sent[1])).toBe(
    '{"name":"db","connection":{"host":"esxi1.lab","port":443,"user":"root","password":"pw","datacenter":"ha-datacenter"},"datastore":"datastore1","vmx":"db/db.vmx"}',
  );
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
  const disks = await openPanel(user, "Disk");
  // 붙은 디스크는 없고, 가져오는 중인 디스크는 고를 수 없다
  expect(within(disks).queryByRole("option", { name: /^busy/ })).not.toBeInTheDocument();
  expect(within(disks).getByRole("option", { name: /^incoming/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(within(disks).getByRole("button", { name: "Upload a disk image" })).toBeInTheDocument();
  await choose(user, disks, "web-disk");
  expect(slot("Name")).toHaveTextContent("web-disk");
  const compute = await openPanel(user, "CPU & memory");
  await fillIn(user, "Memory (MiB)", "4096", compute);
  await apply(user, compute);
  const nics = await openPanel(user, "NICs");
  await user.selectOptions(within(nics).getByLabelText("nic0 network"), "lan");
  await apply(user, nics);
  await user.click(screen.getByRole("button", { name: "Create VM" }));
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/vms/web-disk"));
  // 이전 출처 레이블은 서버가 단다 — 웹은 질의로 알린다
  expect(from).toBe("disk_image");
  expect(JSON.stringify(body)).toBe(
    '{"name":"web-disk","spec":{"cpu":{"sockets":1,"cores":2,"model":"host"},"memory_mib":4096,"firmware":"bios","machine":"q35","disks":[{"volume":"web-disk","bus":"virtio-blk","boot_order":1}],"nics":[{"network":"lan","model":"virtio","mac":null}],"node":null,"power":"running","restart":"never","snapshot_schedule":null,"ha":false}}',
  );
  // 만들면 탭 초안을 지운다
  expect(JSON.parse(sessionStorage.getItem(MIGRATION_DRAFT) ?? "{}")).not.toHaveProperty("disk");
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
  await choose(user, await openPanel(user, "Connection"), "dr");
  const vms = await openPanel(user, "Choose VMs");
  await user.click(await within(vms).findByRole("option", { name: /^web/ }));
  await user.keyboard("{Escape}");
  // 풀과 이름은 추천값(여유 가장 큰 풀, `<원격>-move`)
  expect(slot("Pool")).toHaveTextContent("fast");
  expect(slot("Plan name")).toHaveTextContent("dr-move");
  await user.click(screen.getByRole("button", { name: "Create recovery plan" }));
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/dr-plans/dr-move"));
  expect(from).toBe("orbivisor");
  expect(JSON.stringify(body)).toBe(
    '{"name":"dr-move","spec":{"source":"dr","pool":"fast","rpo_target_secs":86400,"on_timeout":"continue","groups":[{"name":"group-1","wait":"running","timeout_secs":600,"delay_secs":0,"vms":[{"vm":"web"}]}]}}',
  );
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
  const conn = await openPanel(user, "Source connection");
  expect(await within(conn).findByText("No saved vCenter or ESXi connection yet.")).toBeVisible();
  await user.click(within(conn).getByRole("button", { name: "New connection" }));
  const dialog = await screen.findByRole("dialog", { name: "Connect a vCenter or ESXi" });
  await user.type(within(dialog).getByLabelText("Name"), "vc9");
  await user.type(within(dialog).getByLabelText("Host"), "vc9.example.com");
  await user.type(within(dialog).getByLabelText("User"), "migr@vsphere.local");
  await user.type(within(dialog).getByLabelText("Password"), "s3cret-pass");
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
  // 만든 연결을 바로 고른다(onSaved)
  expect(
    await screen.findByRole("button", { name: /^Source connection: vc9 · vc9\.example\.com/ }),
  ).toBeVisible();
});

it("opens the panel an old step address names and tidies the address", async () => {
  setup();
  const { router } = renderPage(<NewMigrationPage />, {
    path: "/migrations/-new",
    url: "/migrations/-new?source=orbivisor&step=connect",
  });
  expect(await screen.findByRole("dialog", { name: /^Connection/ })).toBeVisible();
  await vi.waitFor(() => expect(router.state.location.search).toBe("?source=orbivisor"));
});

it("switches the composer when the address names another source", async () => {
  setup();
  const { router } = open("ova");
  expect(await screen.findByRole("button", { name: /^OVA file:/ })).toBeVisible();
  await act(() => router.navigate("/migrations/-new?source=disk"));
  expect(await screen.findByRole("button", { name: /^Disk:/ })).toBeVisible();
  expect(screen.queryByRole("button", { name: /^OVA file:/ })).not.toBeInTheDocument();
});

it("keeps the draft through a refresh", async () => {
  const user = userEvent.setup();
  setup();
  const first = open("disk");
  await choose(user, await openPanel(user, "Disk"), "web-disk");
  expect(slot("Name")).toHaveTextContent("web-disk");
  first.unmount();
  open("disk");
  expect(await screen.findByRole("button", { name: /^Disk: web-disk/ })).toBeVisible();
  expect(slot("Name")).toHaveTextContent("web-disk");
});

it("says in place when the OVA upload is refused and uploads again", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  const user = userEvent.setup();
  setup();
  server.use(
    http.post(apiUrl("/vm-imports/ova/check"), () =>
      HttpResponse.json({ code: "insufficient_storage", message: "no room" }, { status: 507 }),
    ),
  );
  open("ova");
  const file = await openPanel(user, "OVA file");
  await user.upload(within(file).getByLabelText("OVA file"), new File(["ova"], "Big.ova"));
  await user.click(screen.getByRole("button", { name: "Start upload" }));
  // 끝없이 "올리는 중"이 아니라 까닭과 다시 올리기
  expect(await screen.findByRole("alert")).toHaveTextContent(/^Could not upload big:/);
  await user.click(screen.getByRole("button", { name: "Upload again" }));
  // 이름은 남고 파일은 다시 고른다
  expect(await screen.findByRole("button", { name: /^Name: big/ })).toBeVisible();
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
  const { router } = open("orbivisor");
  // 옮기는 방법은 DR 계획이 기본
  expect(
    await screen.findByRole("button", { name: /^How to move: With a DR plan/ }, { timeout: 3000 }),
  ).toBeVisible();
  await choose(user, await openPanel(user, "How to move"), "Live move");
  await choose(user, await openPanel(user, "Connection"), "dr");
  // 같은 id로 옮기면 풀·계획 이름은 묻지 않는다
  expect(screen.queryByRole("button", { name: /^Pool:/ })).not.toBeInTheDocument();
  // 라이브는 이 클러스터의 실행 중인 VM만
  const list = await openPanel(user, "Choose VMs");
  expect(within(list).getByRole("option", { name: /^web/ })).toBeInTheDocument();
  expect(within(list).queryByRole("option", { name: /^db/ })).not.toBeInTheDocument();
  await choose(user, list, "web");
  await user.click(screen.getByRole("button", { name: "Open the move" }));
  const dialog = await screen.findByRole("dialog", { name: "Migrate web" });
  expect(await within(dialog).findByRole("radio", { name: "Another cluster" })).toBeChecked();
  expect(within(dialog).getByRole("radio", { name: /^Live/ })).toBeChecked();
  await vi.waitFor(() => expect(within(dialog).getByLabelText("Target cluster")).toHaveValue("dr"));
  // 대화상자를 닫으면 옮기기 목록으로
  await user.keyboard("{Escape}");
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/fleet/moves"));
});

it("keeps only the DR plan path without vm.fleet_move or the cluster feature", async () => {
  setup();
  open("orbivisor");
  expect(
    await screen.findByRole("button", { name: /^Connection:/ }, { timeout: 3000 }),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: /^How to move:/ })).not.toBeInTheDocument();
});
