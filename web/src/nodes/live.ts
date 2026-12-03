// 노드 목록·상세 개요의 "지금" 사용(계획 85-4): 홈 노드 카드와 같은 5초 지표(`/metrics/nodes` — `useNodeLive`)의 마지막 값.
import type { Node } from "@/api/types";
import type { NodeLive, NodeSample } from "@/dashboard/usage";

export interface NodeNow {
  /** CPU 사용(%) */
  cpu: number | null;
  memUsed: number | null;
  memTotal: number | null;
  sample: NodeSample;
}

/**
 * 그 노드의 마지막 점. 오프라인 노드·위트니스·이번에 답하지 않은 노드는 없다(옛 점을 지금 값처럼 보이지 않게).
 */
export function nodeNow(live: NodeLive | undefined, node: Node): NodeNow | undefined {
  if (!live || !node.status.online || node.spec.witness || !live.answered.includes(node.id)) {
    return undefined;
  }
  const sample = live.series[node.id]?.at(-1);
  if (!sample) {
    return undefined;
  }
  return {
    cpu: sample.cpu ?? null,
    memUsed: sample.mem_used_mib ?? null,
    memTotal: sample.mem_total_mib ?? null,
    sample,
  };
}
