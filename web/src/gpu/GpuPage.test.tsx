// 계획 94-8a GPU 개요: 풀 카드·GPU 표·준비 안 된 노드, 빈 상태·오류, 권한 없는 쓰기 단추 숨김, 풀 지우기 409, 풀 만들기(모델 →
// 미리 보기 → 만들기)와 409 `gpu_device_taken`.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { GpuPage } from "@/gpu/GpuPage";
import { FLEX, GPU_NODE, GPU_NODE_B, POOLS, ROWS } from "@/gpu/testFixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, folderId } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const VIEWER = { ...ADMIN, name: "view", role: "viewer" as const };

function mockGpus(rows = ROWS, pools = POOLS) {
  mockLists({ node: [GPU_NODE, GPU_NODE_B] });
  server.use(
    http.get(apiUrl("/gpus"), () => HttpResponse.json({ items: rows })),
    http.get(apiUrl("/gpu-pools"), () => HttpResponse.json({ revision: 1, items: pools })),
    http.get(apiUrl("/node-groups"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
}

it("shows pool cards, the GPU table and nodes that are not ready", async () => {
  mockGpus();
  const { container } = renderPage(<GpuPage />, { path: "/gpu" });
  expect(await screen.findByRole("heading", { level: 1, name: "GPU" })).toBeInTheDocument();
  const a100 = await screen.findByRole("listitem", { name: "a100" });
  expect(within(a100).getByText("Passthrough")).toBeInTheDocument();
  expect(within(a100).getByText("NVIDIA A100 80GB PCIe · 1 device")).toBeInTheDocument();
  expect(within(a100).getByRole("meter", { name: /a100 Whole device/ })).toHaveAttribute(
    "aria-valuenow",
    "100",
  );
  const l40s = screen.getByRole("listitem", { name: "l40s" });
  expect(within(l40s).getByText("L40S-4Q")).toBeInTheDocument();
  expect(within(l40s).getByText("Ready on 0 of 1 nodes")).toBeInTheDocument();

  const table = screen.getByRole("table", { name: "GPUs" });
  const row = within(table).getByText("0000:41:00.0").closest("tr")!;
  expect(within(row).getByRole("link", { name: "train" })).toHaveAttribute(
    "href",
    "/vms/train?tab=gpu",
  );
  expect(row).toHaveTextContent("87 %");
  expect(row).toHaveTextContent("61 °C");
  expect(row).toHaveTextContent("250.5 W");

  // IOMMU가 꺼진 노드와 풀이 준비되지 않은 노드는 노드 GPU 탭(점검)으로 잇는다
  const notReady = screen.getByRole("heading", { name: "Nodes not ready" }).closest("section")!;
  expect(within(notReady).getByText("IOMMU is off")).toBeInTheDocument();
  expect(
    within(notReady).getByText("Pool l40s: nvidia vGPU manager not found"),
  ).toBeInTheDocument();
  expect(
    within(notReady).getAllByRole("link", { name: "Open GPU check of node-b" })[0],
  ).toHaveAttribute("href", "/nodes/node-b?tab=gpu");
  expect(screen.getByRole("button", { name: "Create pool" })).toBeEnabled();
  // 노드 그룹은 풀 만들기 서랍의 노드 그룹 칸에서 만든다(머리에 따로 두지 않음)
  expect(screen.queryByRole("button", { name: /node group/i })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("shows an empty state when no GPU is found", async () => {
  mockGpus([], []);
  renderPage(<GpuPage />, { path: "/gpu" });
  expect(await screen.findByText("No GPUs found")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /node group/i })).not.toBeInTheDocument();
});

it("shows the server error when the GPU list cannot be read", async () => {
  mockGpus();
  server.use(
    http.get(apiUrl("/gpus"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: 'node "b" lacks gpu' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  expect(await screen.findByText(/node "b" lacks gpu/)).toBeInTheDocument();
});

it("hides write buttons without cluster.admin", async () => {
  mockGpus();
  renderPage(<GpuPage />, { path: "/gpu", as: VIEWER });
  await screen.findByRole("listitem", { name: "a100" });
  expect(screen.queryByRole("button", { name: "Create pool" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create GPU node group" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Edit a100" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Delete a100" })).not.toBeInTheDocument();
});

it("names the VMs that keep a pool from being deleted", async () => {
  const user = userEvent.setup();
  mockGpus();
  server.use(
    http.delete(apiUrl("/gpu-pools/pool-a100"), () =>
      HttpResponse.json(
        { code: "gpu_pool_in_use", message: "x", details: { vms: ["train", "eval"] } },
        { status: 409 },
      ),
    ),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Delete a100" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Delete GPU pool a100?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(
    await within(dialog).findByText(
      "VMs train, eval use this pool. Change or remove their GPUs first.",
    ),
  ).toBeInTheDocument();
});

it("creates a pool from a found model after a preview", async () => {
  const user = userEvent.setup();
  mockGpus();
  const bodies: { dry: boolean; body: unknown }[] = [];
  server.use(
    http.post(apiUrl("/gpu-pools"), async ({ request }) => {
      const dry = new URL(request.url).searchParams.get("dry_run") === "true";
      bodies.push({ dry, body: await request.json() });
      return dry
        ? HttpResponse.json({
            bind: [
              {
                node: "node-a",
                address: "0000:42:00.0",
                functions: ["0000:42:00.0", "0000:42:00.1"],
              },
            ],
            devices: [{ node: "node-a", address: "0000:42:00.0" }],
          })
        : HttpResponse.json({}, { status: 201 });
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Create pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create GPU pool" });
  await user.type(within(dialog).getByLabelText("Name"), "a100-mig");
  await user.click(within(dialog).getByRole("radio", { name: /^MIG/ }));
  await user.selectOptions(
    within(dialog).getByLabelText("GPU or NPU model"),
    "NVIDIA A100 80GB PCIe (10de:20b5) · 2 devices",
  );
  // 찾은 프로필을 누르면 배치에 더한다
  await user.click(within(dialog).getByRole("button", { name: "Add 3g.40gb to the layout" }));
  await user.click(within(dialog).getByRole("button", { name: "Add 2g.20gb to the layout" }));
  expect(within(dialog).getByLabelText("MIG layout per GPU")).toHaveValue("3g.40gb, 2g.20gb");
  expect(
    within(dialog).getByRole("img", { name: /3g\.40gb, 2g\.20gb — 5 of 7 slices/ }),
  ).toBeInTheDocument();
  await user.click(within(dialog).getByRole("checkbox", { name: "A100D-3-40C" }));
  await user.click(within(dialog).getByRole("button", { name: "Preview" }));
  expect(await within(dialog).findByText("1 device on node-a")).toBeInTheDocument();
  expect(within(dialog).getByText("node-a 0000:42:00.0 0000:42:00.1")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  const spec = {
    mode: "mig",
    enabled: true,
    vgpu_types: ["A100D-3-40C"],
    mig_layout: ["3g.40gb", "2g.20gb"],
    select: { vendor_id: "10de", device_ids: ["20b5"] },
  };
  expect(bodies).toEqual([
    { dry: true, body: { name: "a100-mig", spec } },
    { dry: false, body: { name: "a100-mig", spec } },
  ]);
});

it("creates a GPU node group from the pool form and picks it", async () => {
  const user = userEvent.setup();
  mockGpus();
  const created: unknown[] = [];
  server.use(
    http.post(apiUrl("/node-groups"), async ({ request }) => {
      created.push(await request.json());
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Create pool" }));
  const pool = await screen.findByRole("dialog", { name: "Create GPU pool" });
  await user.click(within(pool).getByRole("button", { name: "New node group (automatic GPU)" }));
  const group = await screen.findByRole("dialog", { name: "Create node group" });
  // GPU 자동과 이름 gpu-nodes가 채워져 있다
  expect(within(group).getByLabelText("Name")).toHaveValue("gpu-nodes");
  await user.click(within(group).getByRole("button", { name: "Create" }));
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Create node group" })).not.toBeInTheDocument(),
  );
  expect(created).toEqual([
    expect.objectContaining({ name: "gpu-nodes", spec: expect.objectContaining({ auto_gpu: {} }) }),
  ]);
  expect(within(pool).getByLabelText("Node group")).toHaveValue("gpu-nodes");
});

it("says which pool already has the device", async () => {
  const user = userEvent.setup();
  mockGpus();
  server.use(
    http.put(apiUrl("/gpu-pools/pool-l40s"), () =>
      HttpResponse.json(
        {
          code: "gpu_device_taken",
          message: "x",
          details: { pool: "other", node: "node-b", address: "0000:81:00.0" },
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Edit l40s" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit GPU pool l40s" });
  // 고르던 모델·형식이 채워져 있다
  expect(within(dialog).getByLabelText("GPU or NPU model")).toHaveValue("10de:26b9");
  expect(within(dialog).getByRole("checkbox", { name: "L40S-4Q" })).toBeChecked();
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(
    await within(dialog).findByText(
      "Device 0000:81:00.0 on node node-b is already in GPU pool other.",
    ),
  ).toBeInTheDocument();
});

it("edits the VM folders that may use a pool", async () => {
  const user = userEvent.setup();
  const [a100, l40s] = POOLS;
  mockGpus(ROWS, [
    { ...a100!, spec: { ...a100!.spec, allowed_folders: [folderId("team-a")] } },
    l40s!,
  ]);
  mockLists({
    node: [GPU_NODE, GPU_NODE_B],
    folder: [folder("team-a"), folder("team-b"), folder("lan", "network")],
  });
  let body: { spec: { allowed_folders?: string[] } } | undefined;
  server.use(
    http.put(apiUrl("/gpu-pools/pool-a100"), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json({});
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Edit a100" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit GPU pool a100" });
  const team = await within(dialog).findByRole("group", { name: "VM folders that may use it" });
  expect(within(team).getByRole("checkbox", { name: "/team-a" })).toBeChecked();
  expect(within(team).getByRole("checkbox", { name: "/team-b" })).not.toBeChecked();
  // 네트워크 폴더는 고르지 않는다
  expect(within(team).queryByRole("checkbox", { name: "/lan" })).not.toBeInTheDocument();
  await user.click(within(team).getByRole("checkbox", { name: "/team-b" }));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body?.spec.allowed_folders).toEqual([folderId("team-a"), folderId("team-b")]);
});

it("picks a pool's devices one by one", async () => {
  const user = userEvent.setup();
  mockGpus();
  let body: { spec: Record<string, unknown> } | undefined;
  server.use(
    http.put(apiUrl("/gpu-pools/pool-a100"), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json({});
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Edit a100" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit GPU pool a100" });
  await user.click(within(dialog).getByRole("radio", { name: "Pick devices one by one" }));
  const devices = within(dialog).getByRole("group", { name: "Devices" });
  // 다른 풀의 장치는 어느 풀에 있는지 말한다
  expect(within(devices).getByText("NVIDIA L40S · in pool l40s")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText("Pick at least one device.")).toBeInTheDocument();
  await user.click(within(devices).getByRole("checkbox", { name: /0000:41:00\.0/ }));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body?.spec.select).toBeUndefined();
  expect(body?.spec.devices).toEqual([{ node: "node-a", address: "0000:41:00.0" }]);
});

it("shows the cluster default move policy and lets an admin change it", async () => {
  mockGpus();
  const patches: unknown[] = [];
  const settings = {
    id: "00000000-0000-0000-0000-000000000000",
    name: "cluster",
    revision: 3,
    labels: {},
    spec: { updates: { channel: "stable" } },
    status: {},
  };
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { gpu_policy: string };
      patches.push(body);
      return HttpResponse.json({
        ...settings,
        revision: 4,
        spec: { ...settings.spec, gpu_policy: body.gpu_policy },
      });
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  const select = await screen.findByRole("combobox", { name: "Cluster default" });
  expect(select).toHaveValue("block");
  await userEvent.selectOptions(select, "restart");
  await waitFor(() => expect(patches).toEqual([{ gpu_policy: "restart" }]));
  await waitFor(() => expect(select).toHaveValue("restart"));
  expect(screen.getByText(/starts on another node with room for its GPU/)).toBeInTheDocument();
});

it("shows the cluster default move policy read-only to a viewer", async () => {
  mockGpus();
  server.use(
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({
        id: "00000000-0000-0000-0000-000000000000",
        name: "cluster",
        revision: 3,
        labels: {},
        spec: { gpu_policy: "stop" },
        status: {},
      }),
    ),
  );
  renderPage(<GpuPage />, { path: "/gpu", as: VIEWER });
  const select = await screen.findByRole("combobox", { name: "Cluster default" });
  expect(select).toHaveValue("stop");
  expect(select).toBeDisabled();
});

// 계획 126: Intel Flex(xe)를 vgpu 풀로 — 형식은 VF 몫(수 순)이고 뜻 한 줄을 보인다.
it("creates an Intel SR-IOV vGPU pool from the share types", async () => {
  const user = userEvent.setup();
  mockGpus([...ROWS, { node: "n2", node_name: "node-b", device: FLEX }]);
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/gpu-pools"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  renderPage(<GpuPage />, { path: "/gpu" });
  await user.click(await screen.findByRole("button", { name: "Create pool" }));
  const dialog = await screen.findByRole("dialog", { name: "Create GPU pool" });
  await user.type(within(dialog).getByLabelText("Name"), "flex");
  await user.click(within(dialog).getByRole("radio", { name: /^vGPU/ }));
  expect(
    within(dialog).getByText(/AMD and Intel split the GPU into SR-IOV VFs/),
  ).toBeInTheDocument();
  await user.selectOptions(
    within(dialog).getByLabelText("GPU or NPU model"),
    "Intel Data Center GPU Flex 170 (8086:56c0) · 1 device",
  );
  expect(within(dialog).getByText(/FLEX170-4 = four/)).toBeInTheDocument();
  const names = within(dialog)
    .getAllByRole("checkbox")
    .map((c) => c.getAttribute("aria-label") ?? c.closest("label")?.textContent);
  expect(names.filter((n) => n?.startsWith("FLEX170"))).toEqual([
    "FLEX170-1",
    "FLEX170-2",
    "FLEX170-4",
    "FLEX170-8",
    "FLEX170-16",
  ]);
  await user.click(within(dialog).getByRole("checkbox", { name: "FLEX170-4" }));
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(bodies).toEqual([
    {
      name: "flex",
      spec: {
        mode: "vgpu",
        enabled: true,
        vgpu_types: ["FLEX170-4"],
        select: { vendor_id: "8086", device_ids: ["56c0"] },
      },
    },
  ]);
});
