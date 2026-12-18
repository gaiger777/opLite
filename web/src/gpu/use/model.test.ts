import type { Node, Vm, VmSpec } from "@/api/types";
import { Permissions } from "@/auth/permissions";
import { hasGpus, nodeGpuChip, vmGpuText, vmHasGpu } from "@/gpu/use/gate";
import {
  canUseGpu,
  type GpuDraft,
  gpuCliArgs,
  NO_GPU,
  poolAllowed,
  poolDevices,
  previewOf,
  profilesOf,
  simulateBody,
  withGpu,
} from "@/gpu/use/model";
import { gpuNode, gpuPool, gpuRow } from "@/gpu/use/fixtures";
import { FLEX } from "@/gpu/testFixtures";
import { NODE, vm } from "@/test/fixtures";

const SPEC = { cpu: { cores: 2 }, memory_mib: 2048, machine: "q35" } as VmSpec;
const draft = (patch: Partial<GpuDraft>): GpuDraft => ({ ...NO_GPU, ...patch });

it("leaves the spec untouched without a pool and adds the request, group, policy and guest metrics", () => {
  expect(withGpu(SPEC, undefined)).toBe(SPEC);
  expect(withGpu(SPEC, NO_GPU)).toBe(SPEC);
  expect(withGpu(SPEC, draft({ pool: "a100" }))).toEqual({
    ...SPEC,
    gpus: [{ pool: "a100", count: 1 }],
  });
  expect(
    withGpu(
      { ...SPEC, node: "n1", placement: { pinned: true } },
      draft({
        pool: "l40s",
        profile: "L40S-4Q",
        count: 2,
        device: "0000:41:00.0",
        nodeGroup: "ml",
        groupMode: "soft",
        policy: "restart",
        guestMetrics: true,
      }),
    ),
  ).toEqual({
    ...SPEC,
    node: "n1",
    gpus: [{ pool: "l40s", profile: "L40S-4Q", count: 2, device: "0000:41:00.0" }],
    placement: { pinned: true, node_group: "ml", mode: "soft" },
    gpu_policy: "restart",
    gpu_guest_metrics: true,
  });
  // hard는 서버 기본이라 적지 않는다
  expect(withGpu(SPEC, draft({ pool: "a", nodeGroup: "ml" })).placement).toEqual({
    node_group: "ml",
  });
});

it("simulates one VM without the pinned device and reads the placed node or the refusal", () => {
  expect(simulateBody(draft({ pool: "a100", device: "0000:41:00.0", count: 2 }), 4, 8192)).toEqual({
    steps: [
      { add_vms: { count: 1, vcpus: 4, memory_mib: 8192, gpus: [{ pool: "a100", count: 2 }] } },
    ],
    use_load: true,
    readiness: false,
  });
  expect(simulateBody(draft({ pool: "a100", nodeGroup: "ml" }), 0, 0).steps[0]).toMatchObject({
    add_vms: { vcpus: 1, memory_mib: 1, placement: { node_group: "ml" } },
  });
  const reply = (add: object) =>
    ({ steps: [{ add_vms: { placed: [], ...add } }], revision: 1, scored: true }) as never;
  expect(previewOf(reply({ placed: [{ node: "n1", node_name: "gpu-a", vm_name: "x" }] }))).toEqual({
    node: "gpu-a",
  });
  expect(previewOf(reply({ refused: [{ vm_name: "x", reason: "no GPU room" }] }))).toEqual({
    refused: "no GPU room",
  });
  expect(previewOf(reply({}))).toBeNull();
});

it("lists profiles with room, folds passthrough into one row and falls back to allowed types", () => {
  expect(profilesOf(gpuPool("a100"))).toEqual([{ profile: "", used: 1, total: 2 }]);
  expect(profilesOf(gpuPool("l40s", { mode: "vgpu" }))).toEqual([
    { profile: "L40S-4Q", used: 3, total: 8 },
  ]);
  const bare = gpuPool("mig", { mode: "mig", mig_layout: ["3g.40gb", "3g.40gb"] });
  bare.status = {};
  expect(profilesOf(bare)).toEqual([{ profile: "3g.40gb" }]);
});

it("allows a pool by folder (ancestors too), checks gpu.use and lists free devices", () => {
  const up = (f: string) => (f === "child" ? ["child", "team"] : f ? [f] : []);
  expect(poolAllowed(gpuPool("a"), "", up)).toBe(true);
  const team = gpuPool("a", { allowed_folders: ["team"] });
  expect(poolAllowed(team, "child", up)).toBe(true);
  expect(poolAllowed(team, "", up)).toBe(false);
  expect(poolAllowed(gpuPool("a", { enabled: false }), "", up)).toBe(false);
  expect(canUseGpu(Permissions.fromRole("admin"), "")).toBe(true);
  // 내장 operator에는 gpu.use가 있고 viewer에는 없다(서버 `builtin_privileges`).
  expect(canUseGpu(Permissions.fromRole("operator"), "")).toBe(true);
  expect(canUseGpu(Permissions.fromRole("viewer"), "")).toBe(false);
  const mine = new Permissions({
    all: false,
    root: [],
    root_contents: ["gpu.use"] as never,
    folders: {},
    contents: {},
    objects: [],
  });
  expect(canUseGpu(mine, "")).toBe(true);
  const rows = [
    gpuRow("n1", "0000:41:00.0", "a100"),
    gpuRow("n1", "0000:42:00.0", "a100", ["web"]),
  ];
  expect(poolDevices(rows, "a100").map((r) => r.free)).toEqual([true, false]);
  expect(poolDevices(rows, "other")).toEqual([]);
});

it("writes the CLI GPU flags in the 94-7b grammar", () => {
  expect(gpuCliArgs(undefined)).toEqual([]);
  expect(gpuCliArgs(draft({ pool: "a100" }))).toEqual(["--gpu", "a100"]);
  expect(gpuCliArgs(draft({ pool: "rtx6000" }))).toEqual(["--gpu", "rtx6000x1"]);
  expect(
    gpuCliArgs(
      draft({
        pool: "l40s",
        profile: "L40S-4Q",
        count: 2,
        device: "0000:41:00.0",
        nodeGroup: "ml",
        groupMode: "soft",
        policy: "stop",
        guestMetrics: true,
      }),
    ),
  ).toEqual([
    "--gpu",
    "l40s:L40S-4Qx2@0000:41:00.0",
    "--node-group",
    "ml",
    "--node-group-mode",
    "soft",
    "--gpu-policy",
    "stop",
    "--gpu-guest-metrics",
    "on",
  ]);
});

it("gates GPU cells on data already in the lists and writes short labels", () => {
  expect(hasGpus(undefined)).toBe(false);
  expect(hasGpus([NODE])).toBe(false);
  const node: Node = gpuNode("n1", "gpu-a", 2);
  expect(hasGpus([NODE, node])).toBe(true);
  expect(nodeGpuChip(NODE)).toBe("");
  expect(nodeGpuChip(node)).toBe("2× A100 80GB");
  const mig = gpuNode("n2", "gpu-b", 1, { mig: true });
  expect(nodeGpuChip(mig)).toBe("1× A100 80GB · MIG");
  // 계획 126: VF 몫 형식을 내는 Intel GPU도 vGPU
  const flex: Node = {
    ...NODE,
    status: {
      ...NODE.status,
      gpus: { iommu: { enabled: true, interrupt_remapping: true }, vfio: true, devices: [FLEX] },
    },
  };
  expect(nodeGpuChip(flex)).toBe("1× Flex 170 · vGPU");
  const plain: Vm = vm("plain", "stopped");
  expect(vmHasGpu(plain)).toBe(false);
  const g = vm("ml", "stopped", {
    spec: {
      ...plain.spec,
      gpus: [
        { pool: "l40s", profile: "L40S-4Q", count: 1 },
        { pool: "a100", count: 2 },
      ],
    },
  });
  expect(vmHasGpu(g)).toBe(true);
  expect(vmGpuText(g)).toBe("L40S-4Q, 2× a100");
});
