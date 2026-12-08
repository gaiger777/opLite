// 계획 94-8a 노드 상세 "GPU" 탭: GPU를 알리는 노드에만 탭, 호스트 사실·점검 표(고칠 명령 복사)·장치마다 차트 넷·MIG 그림·
// vGPU 형식 자리, 노드 GPU 설정(제외·VF — `cluster.admin`만), 점검 오류.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { GPU_NODE, GPU_NODE_B, L40S, ROWS } from "@/gpu/testFixtures";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { expectNoAxeViolations } from "@/test/axe";
import { history, NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const VIEWER = { ...ADMIN, name: "view", role: "viewer" as const };
const GPU_FIELDS = ["util", "mem_util", "fb_used_mib", "fb_total_mib", "temp_c", "power_w"];

const CHECK = {
  items: [
    { item: "iommu", state: "ok", detail: "IOMMU on" },
    {
      item: "vfio",
      state: "fail",
      detail: "vfio-pci module not loaded",
      fix: "modprobe vfio-pci",
    },
  ],
};

function mockNode(node = GPU_NODE) {
  mockLists({ node: [node, GPU_NODE_B] });
  const asked: string[] = [];
  server.use(
    // 머리(admin의 노드 동작)가 읽는다
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        node: "n1",
        leader: "n1",
        members: [],
      }),
    ),
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({
        id: "s",
        name: "cluster",
        revision: 1,
        labels: {},
        spec: {},
        status: {},
      }),
    ),
    http.get(apiUrl("/gpus"), () => HttpResponse.json({ items: ROWS })),
    http.get(apiUrl("/nodes/:key/gpu-check"), () => HttpResponse.json(CHECK)),
    http.get(apiUrl("/metrics/gpu/:key/:address"), ({ params }) => {
      asked.push(`${String(params.key)} ${String(params.address)}`);
      return HttpResponse.json(history(GPU_FIELDS));
    }),
  );
  return asked;
}

it("has a GPU tab only on nodes that report GPUs", async () => {
  mockLists({ node: [NODE] });
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/node-a?tab=gpu" });
  await screen.findByRole("heading", { level: 1, name: "node-a" });
  expect(screen.queryByRole("tab", { name: "GPU" })).not.toBeInTheDocument();
  // 없는 탭 주소는 개요로
  expect(screen.getByRole("tab", { name: "Overview" })).toHaveAttribute("aria-selected", "true");
});

it("shows the host, the readiness check and four charts per device", async () => {
  const asked = mockNode();
  const { container } = renderPage(<NodeDetailPage />, {
    path: "/nodes/:name",
    url: "/nodes/node-a?tab=gpu",
  });
  expect(await screen.findByRole("tab", { name: "GPU" })).toHaveAttribute("aria-selected", "true");
  expect(
    screen
      .getAllByRole("tab")
      .map((tab) => tab.textContent)
      .slice(0, 4),
  ).toEqual(["Overview", "Monitor", "Hardware", "GPU"]);
  expect(await screen.findByText("550.90.07")).toBeInTheDocument();
  const check = await screen.findByRole("list", { name: "Readiness check" });
  expect(within(check).getByText("vfio-pci module not loaded")).toBeInTheDocument();
  expect(within(check).getByText("modprobe vfio-pci")).toBeInTheDocument();
  expect(within(check).getByRole("button", { name: "Copy fix for vfio" })).toBeInTheDocument();
  // 장치마다 구획 하나 · 차트 넷
  const device = screen.getByRole("region", { name: "NVIDIA A100 80GB PCIe · 0000:41:00.0" });
  expect(device).toHaveTextContent("Pool a100");
  for (const title of ["Utilization", "Memory", "Temperature", "Power"]) {
    expect(within(device).getByRole("region", { name: title })).toBeInTheDocument();
  }
  expect(await within(device).findByText("Used, Total")).toBeInTheDocument();
  expect(
    within(device).getByRole("img", {
      name: /^Temperature, last 1 hour: Temperature average 20 °C/,
    }),
  ).toBeInTheDocument();
  await expectNoAxeViolations(container);
  expect([...new Set(asked)]).toEqual(["n1 0000:41:00.0"]);
  // 장치는 하나씩 — 고르면 그 장치의 기록만 묻는다. MIG GPU는 배치 그림과 MIG 바탕 형식 자리
  await userEvent.selectOptions(
    screen.getByLabelText("Device"),
    "0000:42:00.0 · NVIDIA A100 80GB PCIe",
  );
  const mig = await screen.findByRole("region", { name: "NVIDIA A100 80GB PCIe · 0000:42:00.0" });
  expect(
    within(mig).getByRole("img", {
      name: "NVIDIA A100 80GB PCIe 0000:42:00.0: 3g.40gb, 2g.20gb — 5 of 7 slices",
    }),
  ).toBeInTheDocument();
  expect(within(mig).getByText("A100D-3-40C")).toBeInTheDocument();
  await waitFor(() => expect(asked).toContain("n1 0000:42:00.0"));
});

it("shows the check error", async () => {
  mockNode();
  server.use(
    http.get(apiUrl("/nodes/:key/gpu-check"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node-a is offline" },
        { status: 409 },
      ),
    ),
  );
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/node-a?tab=gpu" });
  expect(await screen.findByText(/node-a is offline/)).toBeInTheDocument();
});

it("lets only cluster admins change the node's GPU settings", async () => {
  mockNode();
  renderPage(<NodeDetailPage />, {
    path: "/nodes/:name",
    url: "/nodes/node-a?tab=gpu",
    as: VIEWER,
  });
  await screen.findByRole("list", { name: "Readiness check" });
  expect(screen.queryByRole("button", { name: "GPU settings" })).not.toBeInTheDocument();
});

it("excludes a device and sets VFs with the whole node spec", async () => {
  const user = userEvent.setup();
  mockNode(GPU_NODE_B);
  let body: unknown;
  server.use(
    http.put(apiUrl("/nodes/n2"), async ({ request }) => {
      body = await request.json();
      expect(request.headers.get("If-Match")).toBe("1");
      return HttpResponse.json(GPU_NODE_B);
    }),
  );
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/node-b?tab=gpu" });
  await user.click(await screen.findByRole("button", { name: "GPU settings" }));
  const dialog = await screen.findByRole("dialog", { name: "GPU settings of node-b" });
  const vfs = within(dialog).getByRole("spinbutton", { name: "VFs of 0000:81:00.0 (0–16)" });
  await user.type(vfs, "20");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText("VFs of 0000:81:00.0 must be 0–16.")).toBeInTheDocument();
  await user.clear(vfs);
  await user.type(vfs, "8");
  await user.click(within(dialog).getByRole("checkbox", { name: /0000:81:00\.0/ }));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(body).toEqual({
    labels: {},
    spec: { ...GPU_NODE_B.spec, gpu: { exclude: ["0000:81:00.0"], vfs: { "0000:81:00.0": 8 } } },
  });
});

// 계획 95: HGX 노드의 NVSwitch 수, NPU는 종류와 (모르면) 제조사·PCI id 이름
it("shows NVSwitches and names NPUs", async () => {
  const rngd = {
    ...L40S,
    address: "0000:4e:00.0",
    vendor: "furiosa" as const,
    vendor_id: "1ed2",
    device_id: "0001",
    kind: "npu" as const,
    model: "",
    vgpu_types: [],
  };
  const host = GPU_NODE.status.gpus!;
  mockNode({
    ...GPU_NODE,
    status: {
      ...GPU_NODE.status,
      gpus: {
        ...host,
        devices: [rngd],
        nvswitches: ["0000:05:00.0", "0000:06:00.0", "0000:07:00.0", "0000:08:00.0"],
      },
    },
  });
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/node-a?tab=gpu" });
  expect(await screen.findByText("4 (HGX)")).toBeInTheDocument();
  const npu = await screen.findByRole("region", { name: "FuriosaAI 1ed2:0001 · 0000:4e:00.0" });
  expect(npu).toHaveTextContent("NPU");
});
