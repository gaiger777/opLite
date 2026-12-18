// GPU 화면 시험(계획 94-8a)의 가짜 자료: A100 두 장(MIG 하나·passthrough 풀 하나)과 L40S 한 장(vGPU)이 있는 노드 둘.
import type { Node } from "@/api/types";
import type { GpuDevice, GpuPool, GpuRow, NodeGpus } from "@/gpu/api";
import type { NodeGroup } from "@/nodeGroups/api";
import { NODE } from "@/test/fixtures";

export const A100: GpuDevice = {
  address: "0000:41:00.0",
  vendor_id: "10de",
  device_id: "20b5",
  vendor: "nvidia",
  model: "NVIDIA A100 80GB PCIe",
  isolation: { state: "isolated" },
  driver: "vfio-pci",
  numa_node: 0,
  iommu_group: 12,
  memory_mib: 81920,
  functions: ["0000:41:00.1"],
};

export const A100_MIG: GpuDevice = {
  ...A100,
  address: "0000:42:00.0",
  driver: "nvidia",
  mig: {
    enabled: true,
    instances: [
      { gi: 1, profile: "3g.40gb", placement: 0 },
      { gi: 2, profile: "2g.20gb", placement: 4 },
    ],
  },
  vgpu_types: [
    {
      id: "700",
      name: "A100D-3-40C",
      framebuffer_mib: 40960,
      max_instances: 2,
      mig_profile: "3g.40gb",
    },
  ],
};

export const L40S: GpuDevice = {
  address: "0000:81:00.0",
  vendor_id: "10de",
  device_id: "26b9",
  vendor: "nvidia",
  model: "NVIDIA L40S",
  isolation: { state: "isolated" },
  driver: "nvidia",
  memory_mib: 46068,
  vfs: { total: 16, enabled: 0 },
  vgpu_types: [
    { id: "100", name: "L40S-4Q", framebuffer_mib: 4096, max_instances: 12 },
    { id: "101", name: "L40S-12Q", framebuffer_mib: 12288, max_instances: 4 },
  ],
};

/** 계획 126: xe에 묶인 Intel Flex 170 — VF 몫 형식(노드가 1·2·4·8·16을 냄) */
export const FLEX: GpuDevice = {
  address: "0000:4d:00.0",
  vendor_id: "8086",
  device_id: "56c0",
  vendor: "intel",
  model: "Intel Data Center GPU Flex 170",
  isolation: { state: "isolated" },
  driver: "xe",
  vfs: { total: 31, enabled: 4 },
  vgpu_types: [1, 2, 4, 8, 16].map((n) => ({
    id: `sriov-${n}`,
    name: `FLEX170-${n}`,
    framebuffer_mib: 16384 / n,
    max_instances: n,
    vfs: n,
  })),
};

const HOST: NodeGpus = {
  iommu: { enabled: true, interrupt_remapping: true },
  vfio: true,
  nvidia: { driver: "550.90.07", vgpu_manager: true, nvml: true, mode: "mdev" },
  devices: [A100, A100_MIG],
};

/** A100 두 장이 있는 노드 */
export const GPU_NODE: Node = {
  ...NODE,
  status: { ...NODE.status, features: ["gpu"], gpus: HOST },
};

/** L40S 한 장, IOMMU가 꺼진 노드 */
export const GPU_NODE_B: Node = {
  ...NODE,
  id: "n2",
  name: "node-b",
  status: {
    ...NODE.status,
    features: ["gpu"],
    gpus: { iommu: { enabled: false, interrupt_remapping: false }, vfio: true, devices: [L40S] },
  },
};

export const ROWS: GpuRow[] = [
  {
    node: "n1",
    node_name: "node-a",
    device: A100,
    pool: "a100",
    uses: [
      {
        vm: "019a0f3c-0000-7000-8000-000000000001",
        vm_name: "train",
        assignment: { pool: "a100", node: "n1", address: A100.address },
      },
    ],
    sample: {
      address: A100.address,
      util: 87,
      mem_util: 40,
      fb_used_mib: 40960,
      fb_total_mib: 81920,
      temp_c: 61,
      power_w: 250.5,
    },
  },
  { node: "n1", node_name: "node-a", device: A100_MIG },
  { node: "n2", node_name: "node-b", device: L40S, pool: "l40s" },
];

export function gpuPool(
  name: string,
  spec: Partial<GpuPool["spec"]>,
  status: GpuPool["status"] = {},
): GpuPool {
  return {
    id: `pool-${name}`,
    name,
    revision: 3,
    labels: {},
    spec: { mode: "passthrough", enabled: true, ...spec },
    status,
  };
}

export const POOLS: GpuPool[] = [
  gpuPool(
    "a100",
    { select: { vendor_id: "10de", device_ids: ["20b5"] } },
    {
      capacity: [{ total: 1, used: 1 }],
      nodes: [{ node: "node-a", devices: [A100.address], ready: true }],
    },
  ),
  gpuPool(
    "l40s",
    { mode: "vgpu", select: { vendor_id: "10de", device_ids: ["26b9"] }, vgpu_types: ["L40S-4Q"] },
    {
      capacity: [{ profile: "L40S-4Q", total: 12, used: 3 }],
      nodes: [
        {
          node: "node-b",
          devices: [L40S.address],
          ready: false,
          error: "nvidia vGPU manager not found",
        },
      ],
    },
  ),
];

export function nodeGroup(
  name: string,
  spec: Partial<NodeGroup["spec"]>,
  members: string[] = [],
): NodeGroup {
  return { id: `group-${name}`, name, revision: 2, labels: {}, spec, status: { members } };
}
