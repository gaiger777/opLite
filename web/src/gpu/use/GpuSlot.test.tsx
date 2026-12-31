import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { builtinPrivileges } from "@/auth/permissions";
import { gpuNode, gpuPool, gpuRow } from "@/gpu/use/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { CEPH, LOADS, network, NODE_A, NODE_B } from "@/test/builder";
import { vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BuilderPage } from "@/vmBuilder/BuilderPage";

/** node-a에 A100 두 개 */
const GPU_A: Node = {
  ...NODE_A,
  status: { ...NODE_A.status, gpus: gpuNode("n1", "node-a", 2).status.gpus },
};

/** 빌더의 세상(+ GPU): node-a(GPU)·node-b, 풀 a100(passthrough)·l40s(vGPU). 받은 요청을 `seen`에 적는다. */
function world({
  nodes = [GPU_A, NODE_B],
  pools = [gpuPool("a100"), gpuPool("l40s", { mode: "vgpu" })],
} = {}) {
  const seen: { path: string; body?: unknown }[] = [];
  mockLists({ node: nodes, "storage-pool": [CEPH], network: [network("lan")] });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.get(apiUrl("/gpu-pools"), () => {
      seen.push({ path: "/gpu-pools" });
      return HttpResponse.json({ revision: 1, items: pools });
    }),
    http.get(apiUrl("/node-groups"), () =>
      HttpResponse.json({
        revision: 1,
        items: [{ id: "g1", name: "ml", revision: 1, labels: {}, spec: {}, status: {} }],
      }),
    ),
    http.get(apiUrl("/gpus"), () =>
      HttpResponse.json({
        items: [
          gpuRow("n1", "0000:41:00.0", "a100", ["train"]),
          gpuRow("n1", "0000:42:00.0", "a100"),
        ],
      }),
    ),
    http.post(apiUrl("/simulate"), async ({ request }) => {
      const body = await request.json();
      seen.push({ path: "/simulate", body });
      return HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [
          { add_vms: { placed: [{ node: "n1", node_name: "node-a", vm_name: "sim-vm-1" }] } },
        ],
      });
    }),
    http.post(apiUrl("/vms"), async ({ request }) => {
      seen.push({ path: "/vms", body: await request.json() });
      return HttpResponse.json(vm("ml", "stopped"), { status: 201 });
    }),
  );
  return seen;
}

function open(as = ADMIN) {
  return renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank", as });
}

const gpuButton = () => screen.findByRole("button", { name: /^GPU: / });

afterEach(() => localStorage.clear());

it("asks pool, profile and count, previews the node and sends the GPU request, without axe violations", async () => {
  const seen = world();
  const page = open();
  const user = userEvent.setup();
  const button = await gpuButton();
  expect(button).toHaveAccessibleName("GPU: None · Select to assign a GPU to the VM");
  await user.click(button);
  const dialog = await screen.findByRole("dialog", { name: "GPU" });
  await user.selectOptions(within(dialog).getByLabelText("GPU pool"), "l40s");
  // 프로필은 풀의 자리와 함께, 첫 프로필이 골라진다
  expect(within(dialog).getByLabelText("Profile")).toHaveValue("L40S-4Q");
  expect(within(dialog).getByRole("option", { name: "L40S-4Q — 5 of 8 free" })).toBeInTheDocument();
  await user.selectOptions(within(dialog).getByLabelText("How many"), "2");
  await user.selectOptions(within(dialog).getByLabelText("When its node is drained"), "restart");
  expect(within(dialog).getByText(/shuts down and starts on another node/)).toBeInTheDocument();
  expect(await within(dialog).findByText("Fits: it would start on node-a.")).toBeInTheDocument();
  // 마지막 미리 보기는 지금 고른 것(빈 VM 2 vCPU·2 GiB)으로
  await waitFor(() =>
    expect(seen.filter((r) => r.path === "/simulate").at(-1)?.body).toMatchObject({
      steps: [{ add_vms: { gpus: [{ count: 2 }] } }],
    }),
  );
  expect(seen.filter((r) => r.path === "/simulate").at(-1)?.body).toEqual({
    steps: [
      {
        add_vms: {
          count: 1,
          vcpus: 2,
          memory_mib: 2048,
          gpus: [{ pool: "l40s", profile: "L40S-4Q", count: 2 }],
        },
      },
    ],
    use_load: true,
    readiness: false,
  });
  await expectNoAxeViolations(page.container, { disable: ["region"] });
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  expect(await gpuButton()).toHaveAccessibleName(
    "GPU: L40S-4Q × 2 · The scheduler picks the node and device",
  );
  await user.type(screen.getByLabelText("Name"), "ml");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  const body = seen.find((r) => r.path === "/vms")!.body as { spec: Record<string, unknown> };
  expect(body.spec.gpus).toEqual([{ pool: "l40s", profile: "L40S-4Q", count: 2 }]);
  expect(body.spec.gpu_policy).toBe("restart");
});

it("pins a picked device to its node and adds the node group", async () => {
  const seen = world();
  open();
  const user = userEvent.setup();
  await user.click(await gpuButton());
  const dialog = await screen.findByRole("dialog", { name: "GPU" });
  await user.selectOptions(within(dialog).getByLabelText("GPU pool"), "a100");
  expect(within(dialog).queryByLabelText("Profile")).toBeNull();
  expect(within(dialog).getByText("1 of 2 GPUs free")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("radio", { name: /^Pick a device/ }));
  const device = await within(dialog).findByLabelText("Device");
  // 표가 온 뒤라 첫 빈 장치가 골라지지 않았으면 고른다
  await user.selectOptions(device, "n1/0000:42:00.0");
  expect(
    within(dialog).getByRole("option", { name: /0000:41:00\.0 .* in use by train/ }),
  ).toBeInTheDocument();
  await user.selectOptions(within(dialog).getByLabelText("Node group"), "ml");
  await user.click(within(dialog).getByLabelText(/^Prefer the group/));
  // 수동이면 미리 보기를 묻지 않는다(가짜 VM에는 노드가 없다)
  expect(within(dialog).queryByText(/Fits:/)).toBeNull();
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  expect(await gpuButton()).toHaveAccessibleName("GPU: a100 · Pinned to node-a · 0000:42:00.0");
  expect(screen.getByRole("button", { name: /^Placement: node-a/ })).toBeInTheDocument();
  await user.type(screen.getByLabelText("Name"), "ml");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  const spec = (seen.find((r) => r.path === "/vms")!.body as { spec: Record<string, unknown> })
    .spec;
  expect(spec.node).toBe("n1");
  expect(spec.gpus).toEqual([{ pool: "a100", count: 1, device: "0000:42:00.0" }]);
  expect(spec.placement).toEqual({ node_group: "ml", mode: "soft" });
});

it("shows the refusal and a failed preview", async () => {
  world();
  server.use(
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [
          {
            add_vms: {
              placed: [],
              refused: [{ vm_name: "sim-vm-1", reason: "no node has room for GPU pool a100" }],
            },
          },
        ],
      }),
    ),
  );
  open();
  const user = userEvent.setup();
  await user.click(await gpuButton());
  const dialog = await screen.findByRole("dialog", { name: "GPU" });
  await user.selectOptions(within(dialog).getByLabelText("GPU pool"), "a100");
  expect(
    await within(dialog).findByText("No room right now: no node has room for GPU pool a100"),
  ).toBeInTheDocument();
  server.use(
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({ code: "simulation_busy", message: "busy" }, { status: 429 }),
    ),
  );
  await user.selectOptions(within(dialog).getByLabelText("How many"), "2");
  expect(await within(dialog).findByText(/^Couldn't check where it fits:/)).toBeInTheDocument();
});

it("hides the GPU slot without pools, without gpu.use and on clusters without GPUs", async () => {
  // 풀이 없음: 묻지만 칸은 없다
  const seen = world({ pools: [] });
  const first = open();
  await waitFor(() => expect(seen.some((r) => r.path === "/gpu-pools")).toBe(true));
  expect(screen.queryByRole("button", { name: /^GPU: / })).toBeNull();
  first.unmount();
  // gpu.use가 없는 사용자(operator 권한에서 gpu.use만 뺀 역할): 풀을 묻지도 않는다
  const asOperator = world();
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: builtinPrivileges("operator").filter((p) => p !== "gpu.use"),
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  const second = open({ ...ADMIN, role: "operator" });
  await screen.findByRole("button", { name: /^Placement: / });
  expect(screen.queryByRole("button", { name: /^GPU: / })).toBeNull();
  expect(asOperator.some((r) => r.path === "/gpu-pools")).toBe(false);
  second.unmount();
  // GPU를 알린 노드가 없음: 조각도 요청도 없다
  const plain = world({ nodes: [NODE_A, NODE_B] });
  open();
  await screen.findByRole("button", { name: /^Placement: / });
  expect(screen.queryByRole("button", { name: /^GPU: / })).toBeNull();
  expect(plain).toEqual([]);
});

// 계획 126: Intel SR-IOV vGPU 풀 — VF 몫 프로필이 남은 자리와 함께 보이고 같은 청구로 간다.
it("offers the VF share profiles of an Intel vGPU pool with their free slots", async () => {
  const flex = gpuPool("flex", { mode: "vgpu", select: { vendor_id: "8086" } });
  flex.status = {
    capacity: [
      { profile: "FLEX170-4", total: 4, used: 1 },
      { profile: "FLEX170-8", total: 8, used: 0 },
    ],
  };
  const seen = world({ pools: [flex] });
  open();
  const user = userEvent.setup();
  await user.click(await gpuButton());
  const dialog = await screen.findByRole("dialog", { name: "GPU" });
  await user.selectOptions(within(dialog).getByLabelText("GPU pool"), "flex");
  expect(within(dialog).getByLabelText("Profile")).toHaveValue("FLEX170-4");
  expect(
    within(dialog).getByRole("option", { name: "FLEX170-4 — 3 of 4 free" }),
  ).toBeInTheDocument();
  expect(
    within(dialog).getByRole("option", { name: "FLEX170-8 — 8 of 8 free" }),
  ).toBeInTheDocument();
  await user.selectOptions(within(dialog).getByLabelText("Profile"), "FLEX170-8");
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  await user.type(screen.getByLabelText("Name"), "ml");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  const body = seen.find((r) => r.path === "/vms")!.body as { spec: Record<string, unknown> };
  expect(body.spec.gpus).toEqual([{ pool: "flex", profile: "FLEX170-8", count: 1 }]);
});
