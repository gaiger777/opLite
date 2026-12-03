// 시험용 오버커밋(계획 86) 값: 노드 한도(`NodeLimits`)·합·미리 보기 답. node-a(n1, 공유 스레드 8)·node-b(n2, 공유 스레드 8)
import type { Node } from "@/api/types";
import type { LimitTotals, NodeLimits, OvercommitPreview } from "@/overcommit/model";
import { NODE } from "@/test/fixtures";

/** 기능 `overcommit`을 아는 노드 */
export const OC_NODE_A: Node = {
  ...NODE,
  status: { ...NODE.status, features: ["overcommit"] },
};
export const OC_NODE_B: Node = {
  ...NODE,
  id: "n2",
  name: "node-b",
  status: { ...NODE.status, features: ["overcommit"] },
};

/** 한도 보기 하나(기본: ×4·×1, 공유 스레드 8 → vCPU 32, 보통 메모리 16 GiB) */
export function limits(part: Partial<NodeLimits> = {}): NodeLimits {
  return {
    cpu_pct: 400,
    memory_pct: 100,
    source: "cluster",
    shared_threads: 8,
    normal_memory_mib: 16384,
    vcpus_allocatable: 32,
    memory_allocatable_mib: 16384,
    vcpus_committed: 3,
    memory_committed_mib: 4096,
    vcpus_defined: 6,
    memory_defined_mib: 8192,
    over_cpu: false,
    over_memory: false,
    ...part,
  };
}

export function totals(part: Partial<LimitTotals> = {}): LimitTotals {
  return {
    nodes: 2,
    shared_threads: 16,
    normal_memory_mib: 32768,
    vcpus_allocatable: 64,
    memory_allocatable_mib: 32768,
    vcpus_committed: 10,
    memory_committed_mib: 8192,
    vcpus_defined: 20,
    memory_defined_mib: 12288,
    over_nodes: 0,
    ...part,
  };
}

/** 한도가 없던 클러스터에 ×4·×1을 제안한 답: node-b가 바로 넘치고(vCPU 40 / 32) 꺼진 VM 하나가 더는 켜지지 않음 */
export const PREVIEW: OvercommitPreview = {
  settings: { cpu_pct: 400, memory_pct: 100 },
  nodes: [
    { id: "n1", node: "node-a", online: true, after: limits() },
    {
      id: "n2",
      node: "node-b",
      online: true,
      after: limits({ vcpus_committed: 40, over_cpu: true }),
    },
  ],
  totals_after: totals({ over_nodes: 1 }),
  over: ["node-b"],
  blocked_vms: [{ id: "v9", name: "big-db", reason: "no node has room" }],
  hidden_vms: 2,
  ha_before: "ok",
  ha_after: "insufficient",
};
