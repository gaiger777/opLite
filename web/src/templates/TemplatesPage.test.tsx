import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Network, Principal, Vm, Volume } from "@/api/types";
import { gpuNode, gpuPool } from "@/gpu/use/fixtures";
import { resetTasks } from "@/tasks/tasks";
import { deployRequests, initialDeploy } from "@/templates/create/deploy";
import { TemplatesPage } from "@/templates/TemplatesPage";
import { openPanel } from "@/test/composer";
import { NODE, pool, task, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmListPage } from "@/vms/VmListPage";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const VIEWER: Principal = {
  user: "00000000-0000-0000-0000-000000000003",
  name: "viewer",
  role: "viewer",
};

const lan = { id: "019a0f3c-0000-7000-8004-000000000001", name: "lan" } as Network;
const dmz = { id: "019a0f3c-0000-7000-8004-000000000002", name: "dmz" } as Network;

function withDisks(v: Vm, disks: string[], template = false): Vm {
  return {
    ...v,
    spec: {
      ...v.spec,
      template,
      disks: disks.map((d, i) => ({ volume: d, bus: "virtio-blk" as const, boot_order: i + 1 })),
      nics: [{ network: "lan", model: "virtio" }],
    },
  };
}

function cloneOf(name: string, base: Volume): Volume {
  const v = volume(name, base.spec.pool);
  return { ...v, spec: { ...v.spec, base: base.id } };
}

const root = volume("tmpl-root", "local");
const tmpl = withDisks(vm("tmpl", "stopped"), ["tmpl-root"], true);
const spare = withDisks(vm("spare", "stopped"), ["spare-root"], true);
const web1 = withDisks(vm("web-1", "running"), ["web-1-root"]);

it("lists templates with their disks, pool and linked clones", async () => {
  mockLists({
    vm: [tmpl, spare, web1, vm("db", "stopped")],
    volume: [root, volume("spare-root", "local"), cloneOf("web-1-root", root)],
    node: [NODE],
  });
  renderPage(<TemplatesPage />);
  const table = await screen.findByRole("table", { name: "Templates" });
  const row = (await within(table).findByRole("link", { name: "tmpl" })).closest("tr")!;
  expect(within(table).queryByText("db")).not.toBeInTheDocument();
  const cells = within(row).getAllByRole("cell");
  expect(cells[1]).toHaveTextContent("tmpl-root");
  expect(cells[2]).toHaveTextContent("local");
  expect(cells[3]).toHaveTextContent("1");
  // 연결 복제가 남은 템플릿은 되돌리거나 지울 수 없다.
  for (const name of ["Convert to VM", "Delete"]) {
    expect(await rowMenuItem("tmpl", name)).toHaveAccessibleDescription(
      "Linked clones remain. Delete or flatten them first.",
    );
  }
  await userEvent.keyboard("{Escape}");
  const other = within(table).getByRole("link", { name: "spare" }).closest("tr")!;
  expect(within(other).getAllByRole("cell")[3]).toHaveTextContent("0");
  expect(await rowMenuItem("spare", "Delete")).not.toHaveAttribute("aria-disabled");
});

it("converts a template back and deletes one after the untemplate task", async () => {
  mockLists({ vm: [spare], volume: [volume("spare-root", "local")], node: [NODE] });
  const done = { ...task("t-un", "vm-untemplate", spare.id) };
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/vms/${spare.id}/template`), () =>
      HttpResponse.json(done, { status: 202 }),
    ),
    // 되돌리기 Task가 끝난 목록
    http.get(apiUrl("/tasks"), () =>
      HttpResponse.json({
        revision: 2,
        items: [{ ...done, status: { state: "succeeded", error: null } }],
      }),
    ),
    http.delete(apiUrl(`/vms/${spare.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<TemplatesPage />);
  const user = userEvent.setup();
  await screen.findByRole("link", { name: "spare" });
  await user.click((await rowMenuItem("spare", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog", { name: "Delete template spare?" });
  await user.type(within(dialog).getByRole("textbox"), "spare");
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(deleted).toBe(true));
});

it("hides template actions from viewers", async () => {
  mockLists({ vm: [tmpl], volume: [root], node: [NODE] });
  renderPage(<TemplatesPage />, { as: VIEWER });
  const table = await screen.findByRole("table", { name: "Templates" });
  await within(table).findByRole("link", { name: "tmpl" });
  expect(within(table).queryByRole("button", { name: "Deploy tmpl" })).not.toBeInTheDocument();
  expect(within(table).queryByRole("button", { name: "Actions for tmpl" })).not.toBeInTheDocument();
});

// 배포는 서버처럼 원본의 vm.clone + 새 VM 폴더의 vm.create만 본다(POST /vms/{key}/clone — authz_routes `Object(Vm, VmClone)`,
// 핸들러 `require_new(VmCreate)`). vm.config가 없으면 되돌리기·지우기는 없다(리뷰 1).
it("offers deploying to users with vm.clone and vm.create but not vm.config", async () => {
  mockLists({ vm: [tmpl], volume: [root], node: [NODE] });
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "vm.clone", "vm.create"],
        root_contents: ["system.read", "vm.clone", "vm.create"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<TemplatesPage />, { as: { ...VIEWER, role: "none" } });
  const table = await screen.findByRole("table", { name: "Templates" });
  await within(table).findByRole("link", { name: "tmpl" });
  expect(await within(table).findByRole("button", { name: "Deploy tmpl" })).toBeVisible();
  expect(within(table).queryByRole("button", { name: "Actions for tmpl" })).not.toBeInTheDocument();
});

/** 보낸 배포 요청의 본문을 모은다. `refuse`번째 요청부터는 409로 거절한다. */
function captureDeploy(refuse = Infinity) {
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl(`/vms/${tmpl.id}/clone`), async ({ request }) => {
      bodies.push(await request.json());
      if (bodies.length >= refuse) {
        return HttpResponse.json({ code: "name_taken", message: "name taken" }, { status: 409 });
      }
      return HttpResponse.json(task(`t${bodies.length}`, "vm-clone", tmpl.id), { status: 202 });
    }),
  );
  return bodies;
}

async function openDeploy() {
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Deploy tmpl" }));
  const dialog = await screen.findByRole("dialog", { name: "Deploy from tmpl" });
  return { user, dialog };
}

type User = ReturnType<typeof userEvent.setup>;

/** 고르기 창의 "적용"을 누르고 창이 닫히기를 기다린다. */
async function apply(user: User, picker: HTMLElement) {
  await user.click(within(picker).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
}

/** 창 안의 칸을 비우고 친다. */
async function retype(user: User, picker: HTMLElement, label: string, value: string) {
  const field = within(picker).getByLabelText(label);
  await user.clear(field);
  if (value) {
    await user.type(field, value);
  }
}

/** 배포 작성기의 "만들기" */
async function deploy(user: User) {
  await user.click(screen.getByRole("button", { name: "Create" }));
}

it("deploys several VMs from a name pattern with overrides", async () => {
  mockLists({
    vm: [tmpl, web1],
    volume: [root, cloneOf("web-1-root", root)],
    node: [NODE],
    network: [lan, dmz],
    "storage-pool": [pool("local")],
  });
  const bodies = captureDeploy();
  renderPage(<TemplatesPage />);
  const { user } = await openDeploy();
  // 디렉터리 풀의 디스크는 연결 복제다.
  let picker = await openPanel(user, "Disk copies");
  expect(within(picker).getByText("Linked clone")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(picker).not.toBeInTheDocument());

  // 이름·개수: `{n}` 미리 보기
  picker = await openPanel(user, "Name and count");
  expect(within(picker).getByLabelText("New VM name")).toHaveValue("tmpl-{n}");
  await retype(user, picker, "New VM name", "web-{{n}");
  await retype(user, picker, "Count", "3");
  await retype(user, picker, "First number", "2");
  expect(within(picker).getByText("VMs: web-2, web-3, web-4")).toBeInTheDocument();
  await apply(user, picker);

  // VM 패널 묶음(빌더와 같은 패널): vCPU·NIC·디스크·첫 부팅
  picker = await openPanel(user, "CPU & memory");
  await user.type(within(picker).getByLabelText("vCPUs"), "4");
  await apply(user, picker);
  picker = await openPanel(user, "NICs");
  await user.selectOptions(within(picker).getByLabelText("nic0 network"), "dmz");
  await apply(user, picker);
  picker = await openPanel(user, "Disks");
  await user.type(within(picker).getByLabelText("disk0 new size (GiB, grow only)"), "8");
  await apply(user, picker);
  // 여러 VM에 같은 호스트 이름은 거절한다.
  picker = await openPanel(user, "First-boot setup");
  await user.click(within(picker).getByLabelText("Set up the guest on first boot (cloud-init)"));
  await user.type(within(picker).getByLabelText("Host name"), "web");
  await apply(user, picker);
  picker = await openPanel(user, "After deploying");
  await user.click(within(picker).getByRole("option", { name: /^Start after deploying/ }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());

  await deploy(user);
  expect(
    (await screen.findAllByText("Enter a size larger than the current size."))[0],
  ).toBeInTheDocument();
  expect(
    screen.getAllByText(
      "Several VMs cannot share one host name. Leave it empty to use the VM names.",
    )[0],
  ).toBeInTheDocument();
  expect(bodies).toEqual([]);

  // 첫 문제(디스크) 창이 열려 있다.
  picker = await screen.findByRole("dialog", { name: /^Disks/ });
  await retype(user, picker, "disk0 new size (GiB, grow only)", "32");
  await apply(user, picker);
  picker = await openPanel(user, "First-boot setup");
  await retype(user, picker, "Host name", "");
  await user.type(within(picker).getByLabelText("User"), "ops");
  await apply(user, picker);
  await deploy(user);
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Deploy from tmpl" })).not.toBeInTheDocument(),
  );
  // 옛 서랍과 같은 본문(키 차례까지), 차례대로 VM마다 하나
  expect(bodies.map((b) => JSON.stringify(b))).toEqual(
    ["web-2", "web-3", "web-4"].map(
      (n) =>
        `{"name":"${n}","vcpus":4,"nics":["dmz"],"disks":[${32 * 1024 ** 3}],"cloud_init":{"user":"ops"},"start":true}`,
    ),
  );
  expect(await screen.findByText("Deploy web-2 from tmpl")).toBeInTheDocument();
});

it("refuses linked clones a disk cannot have and stops after a refused deploy", async () => {
  const san = pool("san", { backend: { kind: "lvm-shared", vg: "vg0" } });
  const sanRoot = {
    ...volume("tmpl-root", "san"),
    spec: { pool: "san", size_bytes: 16 * 1024 ** 3, format: "raw" as const },
  };
  mockLists({
    vm: [tmpl],
    volume: [sanRoot],
    node: [{ ...NODE, status: { ...NODE.status, pools: {} } }],
    network: [lan],
    "storage-pool": [san],
  });
  const bodies = captureDeploy(2);
  renderPage(<TemplatesPage />);
  const { user } = await openDeploy();
  let picker = await openPanel(user, "Disk copies");
  expect(within(picker).getByText(/Cannot be linked — full copy/)).toBeInTheDocument();
  await user.click(within(picker).getByRole("option", { name: /^All linked/ }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
  picker = await openPanel(user, "Name and count");
  await retype(user, picker, "Count", "3");
  await apply(user, picker);
  await deploy(user);
  expect(
    (await screen.findAllByText("Some disks cannot be linked clones."))[0],
  ).toBeInTheDocument();
  expect(bodies).toEqual([]);

  picker = await screen.findByRole("dialog", { name: /^Disk copies/ });
  await user.click(within(picker).getByRole("option", { name: /^Full copies/ }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
  await deploy(user);
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Deploy from tmpl" })).not.toBeInTheDocument(),
  );
  // 둘째가 거절되면 셋째는 보내지 않는다.
  expect(bodies.map((b) => JSON.stringify(b))).toEqual([
    '{"name":"tmpl-1","linked":false}',
    '{"name":"tmpl-2","linked":false}',
  ]);
  expect(await screen.findByText(/Stopped: could not deploy tmpl-2 \(1 more/)).toBeInTheDocument();
});

it("builds the default deploy request like the old drawer", () => {
  // 아무것도 고치지 않으면 이름만 — 템플릿의 풀·노드·크기 그대로
  const w = {
    template: tmpl,
    vms: [tmpl],
    volumes: [root],
    pools: [pool("local")],
    nodes: [NODE],
    networks: [lan],
  };
  const v = { ...initialDeploy(w), count: "2" };
  expect(JSON.stringify(deployRequests(v, w))).toBe('[{"name":"tmpl-1"},{"name":"tmpl-2"}]');
  expect(JSON.stringify(deployRequests({ ...v, mode: "linked", pool: "local" }, w))).toBe(
    '[{"name":"tmpl-1","linked":true,"pool":"local"},{"name":"tmpl-2","linked":true,"pool":"local"}]',
  );
});

it("deploys with another GPU claim or none", async () => {
  const gpuTmpl: Vm = { ...tmpl, spec: { ...tmpl.spec, gpus: [{ pool: "a100", count: 1 }] } };
  mockLists({
    vm: [gpuTmpl],
    volume: [root],
    node: [gpuNode(NODE.id, NODE.name, 2)],
    network: [lan],
    "storage-pool": [pool("local")],
  });
  server.use(
    http.get(apiUrl("/gpu-pools"), () =>
      HttpResponse.json({
        revision: 1,
        items: [gpuPool("a100"), gpuPool("l40s", { mode: "vgpu" })],
      }),
    ),
  );
  const bodies = captureDeploy();
  renderPage(<TemplatesPage />);
  const { user, dialog } = await openDeploy();
  expect(within(dialog).getByText("Same as the template — a100")).toBeInTheDocument();
  const picker = await openPanel(user, "GPU");
  await user.selectOptions(within(picker).getByLabelText("GPU pool"), "l40s");
  expect(within(picker).getByLabelText("Profile")).toHaveValue("L40S-4Q");
  await user.selectOptions(within(picker).getByLabelText("Count"), "2");
  await apply(user, picker);
  await deploy(user);
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(JSON.stringify(bodies[0])).toBe(
    '{"name":"tmpl-1","gpus":[{"pool":"l40s","profile":"L40S-4Q","count":2}]}',
  );

  // GPU 빼기는 빈 목록
  const w = {
    template: gpuTmpl,
    vms: [gpuTmpl],
    volumes: [root],
    pools: [pool("local")],
    nodes: [NODE],
    networks: [lan],
  };
  const v = { ...initialDeploy(w), gpu: { pool: "", profile: "", count: 1 } };
  expect(JSON.stringify(deployRequests(v, w))).toBe('[{"name":"tmpl-1","gpus":[]}]');
});

it("shows templates in the VM list and blocks starting them", async () => {
  mockLists({ vm: [tmpl, web1], volume: [root], node: [NODE] });
  // "템플릿만 보기" 단추는 뺐다(계획 77-6, 템플릿 화면이 따로) — 주소 거름은 그대로다.
  renderPage(<VmListPage />, { url: "/?template=1" });
  const row = (await screen.findByRole("link", { name: "tmpl" })).closest("tr")!;
  expect(within(row).getByText("Template")).toBeInTheDocument();
  const user = userEvent.setup();
  expect(screen.queryByRole("link", { name: "web-1" })).not.toBeInTheDocument();
  await user.click(within(row).getByRole("button", { name: "Actions for tmpl" }));
  expect(await screen.findByRole("menuitem", { name: /^Start/ })).toHaveAccessibleDescription(
    "A template cannot be started, migrated or deleted.",
  );
  expect(screen.getByRole("menuitem", { name: "Deploy" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "Convert to VM" })).toBeInTheDocument();
});

it("converts a stopped VM to a template from its page", async () => {
  const db = withDisks(vm("db", "stopped"), ["db-root"]);
  mockLists({ vm: [db], volume: [volume("db-root", "local")], node: [NODE] });
  let converted = false;
  server.use(
    http.post(apiUrl(`/vms/${db.id}/template`), () => {
      converted = true;
      return HttpResponse.json({ ...db, spec: { ...db.spec, template: true } });
    }),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/db" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Actions for db" }));
  await user.click(screen.getByRole("menuitem", { name: "Convert to template" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Convert db to a template?" });
  await user.click(within(dialog).getByRole("button", { name: "Convert to template" }));
  await waitFor(() => expect(converted).toBe(true));
  expect(await screen.findByText("Converted db to a template.")).toBeInTheDocument();
});

it("adds the guest agent while converting when every node can", async () => {
  const db = withDisks(vm("db", "stopped"), ["db-root"]);
  const node = {
    ...NODE,
    status: { ...NODE.status, features: [...(NODE.status.features ?? []), "guest-tools-inject"] },
  };
  mockLists({ vm: [db], volume: [volume("db-root", "local")], node: [node] });
  let query = "";
  server.use(
    http.post(apiUrl(`/vms/${db.id}/template`), ({ request }) => {
      query = new URL(request.url).search;
      return HttpResponse.json(task("t-tools", "vm-template-tools", db.id), { status: 202 });
    }),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/db" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Actions for db" }));
  await user.click(screen.getByRole("menuitem", { name: "Convert to template" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Convert db to a template?" });
  const box = within(dialog).getByRole("checkbox", { name: "Add the guest agent to the disk" });
  expect(box).not.toBeChecked();
  await user.click(box);
  await user.click(within(dialog).getByRole("button", { name: "Convert to template" }));
  await waitFor(() => expect(query).toBe("?guest_tools=true"));
  expect(screen.queryByText("Converted db to a template.")).not.toBeInTheDocument();
});

it("explains why a running VM cannot become a template", async () => {
  mockLists({ vm: [web1], volume: [cloneOf("web-1-root", root), root], node: [NODE] });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web-1" });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for web-1" }));
  expect(screen.getByRole("menuitem", { name: "Convert to template" })).toHaveAccessibleDescription(
    "Only a stopped VM can become a template.",
  );
  // 연결 복제 디스크의 기반
  expect(await screen.findByText("disk0: linked clone of tmpl-root")).toBeInTheDocument();
});

/** 리뷰 2 웹 I1: vCPU를 덮어쓰면 소켓 1이라 템플릿의 게스트 NUMA 노드 둘은 틀린다 — 보내지 않고 알린다. */
it("checks the template's NUMA nodes against an overridden vCPU count", async () => {
  const numa = {
    ...tmpl,
    spec: {
      ...tmpl.spec,
      cpu: { ...tmpl.spec.cpu, sockets: 2, cores: 2 },
      numa: { nodes: 2 },
    },
  };
  mockLists({
    vm: [numa],
    volume: [root],
    node: [NODE],
    network: [lan, dmz],
    "storage-pool": [pool("local")],
  });
  const bodies = captureDeploy();
  renderPage(<TemplatesPage />);
  const { user } = await openDeploy();
  let picker = await openPanel(user, "CPU & memory");
  await user.type(within(picker).getByLabelText("vCPUs"), "4");
  expect(
    await within(picker).findByText(
      "Choose a node count that divides the number of sockets (1–8).",
    ),
  ).toBeVisible();
  await apply(user, picker);
  await deploy(user);
  expect(bodies).toEqual([]);
  // 노드를 하나로 고르면 보낸다.
  picker = await screen.findByRole("dialog", { name: /^CPU & memory/ });
  await user.selectOptions(within(picker).getByLabelText("Guest NUMA nodes"), "1 NUMA node");
  await apply(user, picker);
  await deploy(user);
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]).toMatchObject({ vcpus: 4, numa: { nodes: 1 } });
});

it("shows how to get a first template when there is none", async () => {
  mockLists({ vm: [web1], volume: [], node: [NODE] });
  renderPage(<TemplatesPage />);
  expect(await screen.findByText("No templates yet")).toBeInTheDocument();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Get one from the image library" })).toHaveAttribute(
    "href",
    "/images",
  );
  expect(screen.getByRole("link", { name: "Turn a VM into a template" })).toHaveAttribute(
    "href",
    "/vms",
  );
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});

it("shows no template buttons to a viewer", async () => {
  mockLists({ vm: [], volume: [], node: [NODE] });
  renderPage(<TemplatesPage />, { as: VIEWER });
  expect(await screen.findByText("No templates yet")).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Get one from the image library" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});
