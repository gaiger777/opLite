// 계획 94-8a VM 상세 "GPU" 탭: GPU를 청한 VM에만 탭, 청구·할당 표, vGPU 차트, passthrough의 "호스트에서 보이지 않음 — 게스트
// 지표 켜기"와 스위치(VM 설정 권한이 있을 때만), 차트 오류.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Vm } from "@/api/types";
import { GPU_NODE, POOLS } from "@/gpu/testFixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { history, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";

const VIEWER = { ...ADMIN, name: "view", role: "viewer" as const };
const at = (name: string) => ({ path: "/vms/:name", url: `/vms/${name}?tab=gpu` });

function gpuVm(
  name: string,
  extra: { spec?: Partial<Vm["spec"]>; status?: Partial<Vm["status"]> },
) {
  const base = vm(name, "running");
  return {
    ...base,
    spec: { ...base.spec, ...extra.spec },
    status: { ...base.status, ...extra.status },
  };
}

const VGPU = gpuVm("render", {
  spec: { gpus: [{ pool: "l40s", profile: "L40S-4Q", count: 1 }], gpu_policy: "restart" },
  status: {
    gpus: [
      {
        pool: "l40s",
        profile: "L40S-4Q",
        node: "n1",
        address: "0000:81:00.0",
        vgpu: { type_id: "L40S-4Q", uuid: "4b1f0c2e-1111-2222-3333-444455556666" },
      },
    ],
  },
});

const PASSTHROUGH = gpuVm("train", {
  spec: { gpus: [{ pool: "a100", count: 1 }] },
  status: { gpus: [{ pool: "a100", node: "n1", address: "0000:41:00.0" }] },
});

function mockVm(v: Vm) {
  mockLists({ vm: [v], node: [GPU_NODE] });
  const asked: string[] = [];
  server.use(
    http.get(apiUrl("/metrics/vm-gpu/:key"), ({ params }) => {
      asked.push(String(params.key));
      return HttpResponse.json(
        history(["util", "mem_util", "fb_used_mib", "enc_util", "dec_util"]),
      );
    }),
  );
  return asked;
}

it("has no GPU tab for VMs without GPUs", async () => {
  mockVm(vm("web", "running"));
  renderPage(<VmDetailPage />, at("web"));
  await screen.findByRole("heading", { level: 1, name: "web" });
  expect(screen.queryByRole("tab", { name: "GPU" })).not.toBeInTheDocument();
});

it("shows requests, assignments and vGPU charts", async () => {
  const asked = mockVm(VGPU);
  const { container } = renderPage(<VmDetailPage />, at("render"));
  expect(await screen.findByRole("tab", { name: "GPU" })).toHaveAttribute("aria-selected", "true");
  const requests = await screen.findByRole("list", { name: "Requests" });
  expect(within(requests).getByRole("listitem")).toHaveTextContent(
    "l40s · L40S-4Q × 1Device: Automatic",
  );
  expect(
    screen.getByText(/shuts this VM down and starts it on another GPU node/),
  ).toBeInTheDocument();
  const assigned = screen.getByRole("list", { name: "Assigned" });
  expect(within(assigned).getByRole("listitem")).toHaveTextContent(
    "l40s · L40S-4Qnode-a · 0000:81:00.0 · L40S-4Q · 4b1f0c2e",
  );
  const codec = await screen.findByRole("region", { name: "Encoder / decoder" });
  expect(await within(codec).findByText("Encoder, Decoder")).toBeInTheDocument();
  expect(screen.queryByText(/Not visible from the host/)).not.toBeInTheDocument();
  expect(asked).toContain(VGPU.id);
  await expectNoAxeViolations(container);
});

it("asks to turn on guest metrics for passthrough and sends the whole spec", async () => {
  const user = userEvent.setup();
  const asked = mockVm(PASSTHROUGH);
  let body: { spec: Vm["spec"] } | undefined;
  server.use(
    http.put(apiUrl(`/vms/${PASSTHROUGH.id}`), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json(PASSTHROUGH);
    }),
  );
  renderPage(<VmDetailPage />, at("train"));
  expect(
    await screen.findByText("Not visible from the host — turn on guest metrics"),
  ).toBeInTheDocument();
  // 보일 값이 없으면 묻지 않는다
  expect(screen.queryByRole("region", { name: "Utilization" })).not.toBeInTheDocument();
  expect(asked).toEqual([]);
  await user.click(screen.getByRole("switch", { name: "Guest metrics" }));
  await waitFor(() => expect(body?.spec.gpu_guest_metrics).toBe(true));
  expect(body?.spec.gpus).toEqual(PASSTHROUGH.spec.gpus);
});

it("hides the guest metrics switch without vm.config", async () => {
  mockVm(PASSTHROUGH);
  renderPage(<VmDetailPage />, { ...at("train"), as: VIEWER });
  expect(
    await screen.findByText("Not visible from the host — turn on guest metrics"),
  ).toBeInTheDocument();
  expect(screen.queryByRole("switch", { name: "Guest metrics" })).not.toBeInTheDocument();
});

it("shows the chart error", async () => {
  mockVm(VGPU);
  server.use(
    http.get(apiUrl("/metrics/vm-gpu/:key"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node-a lacks gpu" },
        { status: 409 },
      ),
    ),
  );
  renderPage(<VmDetailPage />, at("render"));
  expect((await screen.findAllByText(/node-a lacks gpu/)).length).toBeGreaterThan(0);
});

function mockPut(v: Vm) {
  const sent: { spec: Vm["spec"] }[] = [];
  server.use(
    http.get(apiUrl("/gpu-pools"), () => HttpResponse.json({ items: POOLS })),
    http.put(apiUrl(`/vms/${v.id}`), async ({ request }) => {
      sent.push((await request.json()) as { spec: Vm["spec"] });
      return HttpResponse.json(v);
    }),
  );
  return sent;
}

it("edits the GPU request and sends the whole spec", async () => {
  const user = userEvent.setup();
  mockVm(VGPU);
  const sent = mockPut(VGPU);
  const { baseElement } = renderPage(<VmDetailPage />, at("render"));
  await user.click(await screen.findByRole("button", { name: "Edit GPU request" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit GPU request" });
  // 지금 청구가 채워져 있다
  expect(await within(dialog).findByRole("combobox", { name: "Pool" })).toHaveValue("l40s");
  expect(within(dialog).getByRole("combobox", { name: "Profile" })).toHaveValue("L40S-4Q");
  expect(within(dialog).getByText(/next start/)).toBeInTheDocument();
  await expectNoAxeViolations(baseElement);
  // passthrough 풀로 바꾸면 프로필 칸이 없다
  await user.selectOptions(within(dialog).getByRole("combobox", { name: "Pool" }), "a100");
  expect(within(dialog).queryByRole("combobox", { name: "Profile" })).not.toBeInTheDocument();
  await user.selectOptions(within(dialog).getByRole("combobox", { name: "Count" }), "2");
  await user.selectOptions(
    within(dialog).getByRole("combobox", { name: "When the node drains" }),
    "stop",
  );
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.spec.gpus).toEqual([{ pool: "a100", count: 2 }]);
  expect(sent[0]?.spec.gpu_policy).toBe("stop");
  expect(sent[0]?.spec.memory_mib).toBe(VGPU.spec.memory_mib);
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("keeps a pinned device while the pool stays and can drop the GPU", async () => {
  const user = userEvent.setup();
  const pinned = gpuVm("pin", {
    spec: { gpus: [{ pool: "a100", count: 1, device: "0000:41:00.0" }] },
  });
  mockVm(pinned);
  const sent = mockPut(pinned);
  renderPage(<VmDetailPage />, at("pin"));
  await user.click(await screen.findByRole("button", { name: "Edit GPU request" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit GPU request" });
  await within(dialog).findByRole("option", { name: /a100/ });
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.spec.gpus).toEqual([{ pool: "a100", count: 1, device: "0000:41:00.0" }]);
  await user.click(screen.getByRole("button", { name: "Edit GPU request" }));
  const again = await screen.findByRole("dialog", { name: "Edit GPU request" });
  await user.selectOptions(within(again).getByRole("combobox", { name: "Pool" }), "");
  await user.click(within(again).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]?.spec.gpus).toEqual([]);
});

it("offers no edit without vm.config", async () => {
  mockVm(VGPU);
  renderPage(<VmDetailPage />, { ...at("render"), as: VIEWER });
  await screen.findByRole("list", { name: "Requests" });
  expect(screen.queryByRole("button", { name: "Edit GPU request" })).not.toBeInTheDocument();
});

it("offers no edit for several requests (made with the CLI)", async () => {
  const two = gpuVm("two", {
    spec: {
      gpus: [
        { pool: "a100", count: 1 },
        { pool: "l40s", profile: "L40S-4Q", count: 1 },
      ],
    },
  });
  mockVm(two);
  renderPage(<VmDetailPage />, at("two"));
  await screen.findByRole("list", { name: "Requests" });
  expect(screen.queryByRole("button", { name: "Edit GPU request" })).not.toBeInTheDocument();
});
