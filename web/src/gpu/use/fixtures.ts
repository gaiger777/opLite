// GPU를 쓰는 화면 시험(계획 94-8b)의 세상: A100(passthrough)·L40S(vGPU) 풀, A100을 가진 GPU 노드, `GET /gpus`의 줄.
import type { Node } from "@/api/types";
import type { GpuPool, GpuRow } from "@/gpu/use/model";
import { NODE } from "@/test/fixtures";

const uuid = (n: number) => `019a0f3c-0000-7000-8094-${String(n).padStart(12, "0")}`;

/** 노드 `id`: 격리된 A100 `count`개(MIG를 켰으면 `mig`) */
export function gpuNode(id: string, name: string, count: number, { mig = false } = {}): Node {
  return {
    ...NODE,
    id,
    name,
    status: {
      ...NODE.status,
      gpus: {
        iommu: { enabled: true, interrupt_remapping: true },
        vfio: true,
        devices: Array.from({ length: count }, (_, i) => ({
          address: `0000:4${i + 1}:00.0`,
          vendor: "nvidia" as const,
          vendor_id: "10de",
          device_id: "20b5",
          model: "NVIDIA A100 80GB PCIe",
          isolation: { state: "isolated" as const },
          ...(mig && { mig: { enabled: true } }),
        })),
      },
    },
  };
}

/** 풀 `name`: 기본은 A100 passthrough(2개 중 1개 씀), `vgpu`면 L40S-4Q 8자리 중 3 */
export function gpuPool(name: string, spec: Partial<GpuPool["spec"]> = {}): GpuPool {
  const mode = spec.mode ?? "passthrough";
  return {
    id: uuid(name.length + name.charCodeAt(0)),
    name,
    revision: 1,
    labels: {},
    spec: { enabled: true, mode, select: { vendor_id: "10de" }, ...spec },
    status: {
      capacity:
        mode === "passthrough"
          ? [{ used: 1, total: 2 }]
          : [{ profile: mode === "vgpu" ? "L40S-4Q" : "3g.40gb", used: 3, total: 8 }],
    },
  };
}

/** `GET /gpus`의 줄: 노드 `node`의 A100 `address`(풀 `pool`, 붙은 VM `vms`) */
export function gpuRow(
  node: string,
  address: string,
  pool?: string,
  vms: string[] = [],
  util?: number,
): GpuRow {
  return {
    node,
    node_name: node === "n1" ? "gpu-a" : node,
    device: {
      address,
      vendor: "nvidia",
      vendor_id: "10de",
      device_id: "20b5",
      model: "NVIDIA A100 80GB PCIe",
      isolation: { state: "isolated" },
    },
    ...(pool && { pool }),
    ...(vms.length > 0 && {
      uses: vms.map((vm, i) => ({
        vm: uuid(100 + i),
        vm_name: vm,
        assignment: { pool: pool ?? "", node, address },
      })),
    }),
    ...(util !== undefined && { sample: { address, util } }),
  };
}
